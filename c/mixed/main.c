/* One callee updates both a stack word and a global. The two counters
 * must agree after every frame, including across wraparound. */
#include "gba.h"
#include "draw.h"

u32 gCount;
void advance(u32 *count);

void AgbMain(void)
{
    u32 local = 0;

    VIDEO_MODE3_VBLANK_IRQ();
    for (;;) {
        VBlankIntrWait();
        advance(&local);
        advance(&gCount);
        fill_rect(0, 0, 16, 16, local == gCount ? RGB(0, local & 31, 0) : RGB(31, 0, 0));
    }
}
