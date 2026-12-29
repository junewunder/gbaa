#include "gba.h"
#include "draw.h"

void paint(s32 x, s32 y, s32 w, s32 h, const u8 *rgb, u16 *out);

NOINLINE void draw_pair(u32 n)
{
    u8 rgb[3];
    u16 color;

    rgb[0] = 31;
    rgb[1] = (n >> 4) & 31;
    rgb[2] = 7;
    paint(80, 64, 32, 32, rgb, &color);
    fill_rect(128, 64, 32, 32, color);
}

void AgbMain(void)
{
    u32 frame = 0;

    VIDEO_MODE3_VBLANK_IRQ();
    for (;;) {
        VBlankIntrWait();
        draw_pair(frame++);
    }
}
