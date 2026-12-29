#include "gba.h"
#include "draw.h"

/* Separate translation unit so both compilers keep the stack arguments. */
void paint(s32 x, s32 y, s32 w, s32 h, const u8 *rgb, u16 *out)
{
    u16 color = RGB(rgb[0], rgb[1], rgb[2]);

    *out = color;
    fill_rect(x, y, w, h, color);
}
