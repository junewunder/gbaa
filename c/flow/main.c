/* Two early returns, a switch with a shared update, and a search that
 * stops at the first match. The order and number of probes affect the
 * picture even when the chosen colour is the same. */
#include "gba.h"
#include "draw.h"

volatile u32 gProbes;
u32 gFrame;
u32 gShade;

NOINLINE u32 probe(u32 x)
{
    gProbes++;
    return x & 7;
}

NOINLINE u32 choose(u32 x, u32 y)
{
    if ((x & 1) && (probe(y) == 0 || probe(x) == 3))
        return 0;
    switch (x & 7) {
    case 0:
        if (probe(y) == 2)
            return 0;
        /* fall through */
    case 1:
        gShade = y + 2;
        return 1;
    case 4:
        if (y < 8)
            return 0;
        gShade = y - 3;
        return 1;
    default:
        return 2;
    }
}

void AgbMain(void)
{
    u32 i, result;
    VIDEO_MODE3_VBLANK_IRQ();
    for (;;) {
        VBlankIntrWait();
        for (i = 0; i < 8; i++) {
            result = choose(gFrame + i, gFrame & 15);
            if (result == 1)
                break;
            if (!result)
                continue;
            gShade++;
        }
        fill_rect((gFrame & 31) * 7, ((gFrame >> 5) & 15) * 9, 6, 8,
                  RGB(i, gShade & 31, gProbes & 31));
        gFrame++;
    }
}
