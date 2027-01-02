/* c-hw (c/hw/SCENE.md): the hardware a game drives at once, for the native
 * check of the merge gate. A sprite the pad moves over a scrolling
 * background; the PSG's square channels, their registers copied by DMA at
 * each V-blank; and both FIFOs fed by DMA from double buffers a timer's IRQ
 * swaps and refills, as a software mixer (m4a's, agb's) does. */
#include "gba.h"

#define REG32(a) (*(volatile u32 *)(a))
#define REG_BG0CNT REG16(0x04000008)
#define REG_BG0HOFS REG16(0x04000010)
#define REG_BG0VOFS REG16(0x04000012)
#define REG_SOUND1CNT_L 0x04000060
#define REG_SOUNDCNT_L REG16(0x04000080)
#define REG_SOUNDCNT_H REG16(0x04000082)
#define REG_SOUNDCNT_X REG16(0x04000084)
#define REG_FIFO_A 0x040000A0
#define REG_FIFO_B 0x040000A4
#define REG_DMA1 0x040000BC
#define REG_DMA2 0x040000C8
#define REG_DMA3 0x040000D4
#define REG_TM0CNT_L REG16(0x04000100)
#define REG_TM0CNT_H REG16(0x04000102)
#define REG_TM1CNT_L REG16(0x04000104)
#define REG_TM1CNT_H REG16(0x04000106)
#define REG_KEYINPUT REG16(0x04000130)
#define IRQ_VECTOR REG32(0x03007FFC)
#define OBJ_PALETTE ((volatile u16 *)0x05000200)
#define OAM ((volatile u16 *)0x07000000)

#define IRQ_VBLANK 1
#define IRQ_TIMER1 (1 << 4)

#define KEY_A 1
#define KEY_B 2
#define KEY_RIGHT (1 << 4)
#define KEY_LEFT (1 << 5)
#define KEY_UP (1 << 6)
#define KEY_DOWN (1 << 7)

#define WORLD 1024
#define SIZE 16
#define MAP_BLOCK 31

/* DMA control: on, at V-blank, words; on, at the FIFO's request, words,
 * repeating, the destination fixed. */
#define DMA_VBLANK 0x9400
#define DMA_FIFO 0xB640

/* Samples a buffer holds: timer 1's IRQ comes after each. */
#define LEN 256
#define RESTART 0x8000
#define STOP 0x4000

/* What DMA3 copies to 0x04000060-0x04000083 at a V-blank. */
struct SoundRow {
    u16 sweep, duty1, freq1, pad1;
    u16 duty2, pad2, freq2, pad3;
    u32 waveNoise[4];
    u16 cntL, cntH;
};

/* One change of the score: at `frame` of its 128. */
struct Note {
    u8 frame, channel;
    u16 sweep, duty, freq;
};

struct Hero {
    s32 x, y, camX, camY;
    u16 left, bank, last;
};

void hw_irq(void);

s8 gBuf[2][2][LEN];
struct SoundRow gRow;
struct Hero gHero;
u32 gFrames;
u32 gSwaps, gPhaseA, gPhaseB;
u32 gNext;

static const u16 sBgColors[2][6] = {
    { 0x001F, 0x03E0, 0x7C00, 0x7FFF, 0x1084, 0x03FF },
    { 0x7C1F, 0x7FE0, 0x0210, 0x4210, 0x0C63, 0x2A0A }
};
static const u16 sRing[3] = { 0x03FF, 0x7C1F, 0x7FE0 };
static const u16 sBlink[4] = { 0x7FFF, 0x5294, 0x318C, 0x5294 };

/* Both channels: held and falling notes, sweeps up (till it overflows) and
 * down, a length that runs out, a DAC switched off. */
static const struct Note sScore[] = {
    { 2, 2, 0x00, 0xF080, 1792 | RESTART },
    { 10, 1, 0x00, 0xC240, 1728 | RESTART },
    { 20, 2, 0x00, 0xF080, 1536 },
    { 30, 1, 0x23, 0xF080, 1024 | RESTART },
    { 45, 1, 0x1A, 0x49C0, 1800 | RESTART },
    { 55, 2, 0x00, 0xF03C, 1792 | STOP | RESTART },
    { 60, 1, 0x00, 0xA080, 1664 | RESTART },
    { 62, 2, 0x00, 0x9340, 1856 | RESTART },
    { 80, 1, 0x00, 0x0980, 1920 | RESTART },
    { 90, 2, 0x00, 0x0180, 1856 | RESTART },
    { 95, 1, 0x39, 0xD060, 2000 | STOP | RESTART },
    { 105, 2, 0x00, 0x84C0, 1920 | RESTART }
};
#define NOTES (sizeof(sScore) / sizeof(sScore[0]))

/* The next 256 samples into half `half` of both buffers: on A a sawtooth
 * whose step changes with each buffer, on B a square whose period does. */
NOINLINE void fill(u32 half)
{
    u32 a = gPhaseA, b = gPhaseB;
    u32 step = 2 + (gSwaps & 3);
    u32 period = 32 + 8 * (gSwaps & 3);
    u32 i;

    for (i = 0; i < LEN; i++) {
        a += step;
        if (++b >= period)
            b = 0;
        gBuf[0][half][i] = (s8)((a & 127) - 64);
        gBuf[1][half][i] = b < period / 2 ? 40 : -40;
    }
    gPhaseA = a;
    gPhaseB = b;
}

/* A FIFO's DMA channel aimed at `src`: off first, so it latches. */
NOINLINE void latch(u32 dma, const s8 *src, u32 fifo)
{
    REG16(dma + 10) = 0;
    REG32(dma) = (u32)src;
    REG32(dma + 4) = fifo;
    REG16(dma + 10) = DMA_FIFO;
}

/* hw_irq's: what it acknowledged. At timer 1's, a half has played: play
 * the other and refill it. */
void on_irq(u32 due)
{
    u32 played;

    if (due & IRQ_VBLANK)
        gFrames++;
    if (due & IRQ_TIMER1) {
        played = gSwaps & 1;
        latch(REG_DMA1, gBuf[0][played ^ 1], REG_FIFO_A);
        latch(REG_DMA2, gBuf[1][played ^ 1], REG_FIFO_B);
        gSwaps++;
        fill(played);
    }
}

/* Two words by hand in each FIFO before its DMA, then the clocks. A wrong
 * first word is heard and seen nowhere else: FIFO A's is the planted store
 * (crates/lift-check/programs.toml). */
NOINLINE void sound_init(void)
{
    fill(0);
    fill(1);
    gRow.cntL = 0x77 | 1 << 8 | 1 << 9 | 1 << 12;
    gRow.cntH = 2 | 1 << 2 | 1 << 3 | 1 << 9 | 1 << 12;
    REG_SOUNDCNT_X = 0x80;
    REG_SOUNDCNT_L = gRow.cntL;
    /* A to the left, B to the right, both on timer 0, both reset. */
    REG_SOUNDCNT_H = gRow.cntH | 1 << 11 | 1 << 15;
    REG32(REG_FIFO_A) = 0x10203040;
    REG32(REG_FIFO_A) = 0x40302010;
    REG32(REG_FIFO_B) = 0x20202020;
    REG32(REG_FIFO_B) = 0xE0E0E0E0;
    latch(REG_DMA1, gBuf[0][0], REG_FIFO_A);
    latch(REG_DMA2, gBuf[1][0], REG_FIFO_B);
    /* Timer 1 counts timer 0's overflows, one every 1024 cycles. Its first
     * period is 8 longer, so each swap falls between two refills. */
    REG_TM1CNT_L = 0x10000 - LEN - 8;
    REG_TM1CNT_H = 0x80 | 0x40 | 0x04;
    REG_TM1CNT_L = 0x10000 - LEN;
    REG_TM0CNT_L = 0x10000 - 1024;
    REG_TM0CNT_H = 0x80;
}

/* The score's row for the next V-blank, and DMA3 set to copy it then. */
NOINLINE void sound_step(u32 frame)
{
    const struct Note *n;

    gRow.freq1 &= ~RESTART;
    gRow.freq2 &= ~RESTART;
    frame &= 127;
    if (frame == 0)
        gNext = 0;
    if (gNext < NOTES && sScore[gNext].frame == frame) {
        n = &sScore[gNext++];
        if (n->channel == 1) {
            gRow.sweep = n->sweep;
            gRow.duty1 = n->duty;
            gRow.freq1 = n->freq;
        } else {
            gRow.duty2 = n->duty;
            gRow.freq2 = n->freq;
        }
    }
    /* The PSG at 100%, then 50%, then 25%; the speakers' volumes swapped. */
    if (frame == 60)
        gRow.cntL = 0x73 | 3 << 8 | 3 << 12;
    if (frame == 70)
        gRow.cntH = (gRow.cntH & ~3) | 1;
    if (frame == 76)
        gRow.cntH &= ~3;
    if (frame == 84)
        gRow.cntH = (gRow.cntH & ~3) | 2;
    REG32(REG_DMA3) = (u32)&gRow;
    REG32(REG_DMA3 + 4) = REG_SOUND1CNT_L;
    REG32(REG_DMA3 + 8) = (u32)DMA_VBLANK << 16 | sizeof(gRow) / 4;
}

static u32 bg_pixel(u32 t, u32 x, u32 y)
{
    if (t == 1)
        return ((x + y) & 6) == 0 ? 1 : ((x + y) & 4) ? 2 : 3;
    if (t == 2)
        return x == 0 || y == 0 ? 4 : 5;
    return x == 5 && y == 2 ? 4 : 6;
}

static u32 obj_pixel(s32 x, s32 y)
{
    s32 dx = 2 * x - 15, dy = 2 * y - 15;
    s32 r = dx * dx + dy * dy;

    if ((x == 10 || x == 11) && (y == 5 || y == 6))
        return 3;
    if (r < 36)
        return 2;
    return r >= 100 && r < 196 ? 1 : 0;
}

/* Tiles 1-3 and the map over them; the sprite's four tiles, a ring, a
 * centre and an eye; the palettes; the other sprites hidden. */
NOINLINE void video_init(void)
{
    u32 i, j, t, x, y, v;
    volatile u16 *to;

    for (i = 0; i < 6; i++) {
        BG_PALETTE[1 + i] = sBgColors[0][i];
        BG_PALETTE[17 + i] = sBgColors[1][i];
    }
    BG_PALETTE[0] = 0x2108;
    for (i = 0; i < 3; i++) {
        OBJ_PALETTE[i * 16 + 1] = sRing[i];
        OBJ_PALETTE[i * 16 + 3] = 0x0421;
    }
    for (i = 0; i < 48; i++) {
        v = 0;
        for (j = 0; j < 4; j++)
            v |= bg_pixel(1 + (i >> 4), (i & 1) * 4 + j, (i & 15) >> 1) << (4 * j);
        VRAM[16 + i] = v;
    }
    for (i = 0; i < 64; i++) {
        t = i >> 4;
        x = (t & 1) * 8 + (i & 1) * 4;
        y = (t >> 1) * 8 + ((i & 15) >> 1);
        v = 0;
        for (j = 0; j < 4; j++)
            v |= obj_pixel(x + j, y) << (4 * j);
        VRAM[0x8000 + 16 + i] = v;
    }
    to = VRAM + MAP_BLOCK * 0x400;
    for (i = 0; i < 0x400; i++) {
        x = i & 31;
        y = i >> 5;
        v = 1 + ((x * 3 + y) & 3);
        if (v == 4)
            v = 2;
        if (((x + y) & 3) == 0)
            v |= 1 << 10;
        to[i] = v | (((x >> 3) + (y >> 3)) & 1) << 12;
    }
    for (i = 0; i < 128; i++)
        OAM[i * 4] = 1 << 9;
}

NOINLINE s32 clamp(s32 v, s32 hi)
{
    if (v < 0)
        return 0;
    return v > hi ? hi : v;
}

/* The camera after the hero: it keeps them `lo`-`hi` from its edge. */
NOINLINE s32 follow(s32 cam, s32 p, s32 lo, s32 hi)
{
    if (p - cam > hi)
        return p - hi;
    if (p - cam < lo)
        return p - lo;
    return cam;
}

NOINLINE void hero_move(struct Hero *h, u32 keys)
{
    s32 speed = keys & KEY_B ? 2 : 1;

    if (keys & KEY_RIGHT) {
        h->x += speed;
        h->left = 0;
    }
    if (keys & KEY_LEFT) {
        h->x -= speed;
        h->left = 1;
    }
    if (keys & KEY_DOWN)
        h->y += speed;
    if (keys & KEY_UP)
        h->y -= speed;
    h->x = clamp(h->x, WORLD - SIZE);
    h->y = clamp(h->y, WORLD - SIZE);
    h->camX = clamp(follow(h->camX, h->x, 64, 160), WORLD - SCREEN_W);
    h->camY = clamp(follow(h->camY, h->y, 40, 104), WORLD - SCREEN_H);
    if ((keys & KEY_A) && !(h->last & KEY_A))
        h->bank = h->bank == 2 ? 0 : h->bank + 1;
    h->last = keys;
}

NOINLINE void hero_draw(const struct Hero *h)
{
    REG_BG0CNT = MAP_BLOCK << 8;
    REG_BG0HOFS = h->camX;
    REG_BG0VOFS = h->camY;
    OAM[0] = (h->y - h->camY) & 0xFF;
    OAM[1] = ((h->x - h->camX) & 0x1FF) | (h->left ? 1 << 12 : 0) | 1 << 14;
    OAM[2] = 1 | h->bank << 12;
    OBJ_PALETTE[h->bank * 16 + 2] = sBlink[(gFrames >> 4) & 3];
    REG_DISPCNT = 1 << 6 | 1 << 8 | 1 << 12;
}

void AgbMain(void)
{
    u32 frame = 0;

    gHero.x = 112;
    gHero.y = 72;
    video_init();
    IRQ_VECTOR = (u32)hw_irq;
    REG_DISPSTAT = 1 << 3;
    REG_IE = IRQ_VBLANK | IRQ_TIMER1;
    REG_IME = 1;
    /* From a V-blank on, so the clocks start at the same line in any
     * emulator. */
    VBlankIntrWait();
    sound_init();
    for (;;) {
        sound_step(++frame);
        VBlankIntrWait();
        hero_move(&gHero, ~REG_KEYINPUT & 0x3FF);
        hero_draw(&gHero);
    }
}
