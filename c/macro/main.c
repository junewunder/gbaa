/* c/macro (c/README.md, c/macro/SCENE.md): one macro inlined at many
 * sites and a near miss of it, for the lifter's helpers declared by
 * example (native/lift-helper-match; helpers/c-macro-<cc>.toml). ITEM_OF,
 * a task's item by its slot, is inlined in five functions; ITEM_OF_LOW,
 * the same with another mask, in one. Every slot is under 32, so both
 * name the same item. */
#include "gba.h"
#include "draw.h"

#define NTASKS 6
#define SIZE 8

typedef struct {
    u16 flags;
    u16 slot;
} Task;

typedef struct {
    s16 x, y;
    s16 dx, dy;
} Item;

Task gTasks[NTASKS];
Item gItems[64] EWRAM;
u32 gFrame;

#define ITEM_OF(t) (&gItems[(t)->slot & 0x3f])
#define ITEM_OF_LOW(t) (&gItems[(t)->slot & 0x1f])

NOINLINE void item_init(Task *t, s32 i)
{
    Item *it = ITEM_OF(t);
    it->x = 10 + i * 36;
    it->y = 8 + i * 22;
    it->dx = 1 + (i & 1);
    it->dy = 2 - (i & 1);
}

NOINLINE void item_move(Task *t)
{
    Item *it = ITEM_OF(t);
    it->x += it->dx;
    it->y += it->dy;
}

NOINLINE void item_bounce(Task *t)
{
    Item *it = ITEM_OF(t);
    if (it->x <= 0 || it->x + SIZE >= SCREEN_W)
        it->dx = -it->dx;
    if (it->y <= 0 || it->y + SIZE >= SCREEN_H)
        it->dy = -it->dy;
}

NOINLINE void item_erase(Task *t)
{
    Item *it = ITEM_OF(t);
    fill_rect(it->x, it->y, SIZE, SIZE, 0);
}

NOINLINE void item_draw(Task *t, u16 color)
{
    Item *it = ITEM_OF(t);
    fill_rect(it->x, it->y, SIZE, SIZE, color);
}

/* The near miss: ITEM_OF_LOW, a mask of 0x1f, not 0x3f. */
NOINLINE void item_mark(Task *t)
{
    Item *it = ITEM_OF_LOW(t);
    plot(it->x + SIZE / 2, it->y + SIZE / 2, RGB(31, 31, 31));
}

void AgbMain(void)
{
    s32 i;

    VIDEO_MODE3_VBLANK_IRQ();
    for (i = 0; i < NTASKS; i++) {
        gTasks[i].slot = 3 + i * 5;
        item_init(&gTasks[i], i);
    }
    for (;;) {
        VBlankIntrWait();
        for (i = 0; i < NTASKS; i++)
            item_erase(&gTasks[i]);
        for (i = 0; i < NTASKS; i++) {
            item_move(&gTasks[i]);
            item_bounce(&gTasks[i]);
            item_draw(&gTasks[i], RGB(4 + i * 5, 31 - i * 4, 10 + i * 3));
            item_mark(&gTasks[i]);
        }
        gFrame++;
    }
}
