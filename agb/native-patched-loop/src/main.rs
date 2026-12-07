//! gbaa test ROM for the stage-A lifter (native/lift-patched-iwram-loops):
//! code copied to IWRAM that patches its own instructions before it runs
//! them, as m4a's mixer does in RHH's builds (Emerald Imperium, Emerald
//! Rogue): one of three templates into the slots of a loop in the same
//! function, and a forward or a reverse pair of byte stores into a callee's
//! slots. Its ROM bytes in the slots are `mov r0, r0`, so a lift that runs
//! the copy as the ROM has it (`gbaa-lift --patches-ignored`) draws
//! something else from frame 0.
//!
//! Hand-written in `global_asm!`:
//!
//! - `pl_mix(x, n, out)` (ARM, `.iwram`: agb's start-up copies it to
//!   IWRAM) copies template `x & 3` (3 taken as 1) of `pl_tmpl` over the
//!   two slots of its loop, and `pl_fwd` (or `pl_rev` where bit 2 of `x`
//!   is set) over `pl_dec`'s two, both with `ldm`/`stm` as m4a does. Then
//!   with r4 = x it runs the loop `n` times (r4 += 1, then the slots) and
//!   calls `pl_dec(out + 4, r4)`, and returns r4.
//! - The templates: `r4 = 3 * r4 ^ 0x55`; `r4 = (r4 - 3) ror 3`;
//!   `r4 = (r4 | r4 >> 5) + 0x1100`.
//! - `pl_dec(p, v)` (ARM, IWRAM) sets r12 = v >> 8 and runs its slots:
//!   forward, `strb r1, [r0], #1; strb r12, [r0], #1` stores v's low two
//!   bytes at p and p + 1; reverse, `strb r1, [r0, #-1]!; strb r12,
//!   [r0, #-1]!` at p - 1 and p - 2. Unpatched, its r12 is read by nothing.
//! - `pl_run(x, n, out)` (Thumb), the main loop's way in: Thumb can't
//!   `bl` to ARM code on the ARM7TDMI, so it calls `pl_mix` through
//!   `bx r3` (`pl_via_r3`, agbcc's `_call_via_r3`).
//!
//! Each frame `f` (from 0) the program runs `pl_run(f, 2 + f % 5, BUF)`,
//! BUF two words in RAM, and draws in mode 3 the result as one pixel at
//! (f % 240, f / 240 % 80) and BUF's two words xored as one at
//! (f % 240, 80 + f / 240 % 80), their low 15 bits. What it draws:
//! `SCENE.md`.
#![no_std]
#![no_main]

use core::cell::UnsafeCell;
use core::ptr::{read_volatile, write_volatile};

core::arch::global_asm!(
    ".section .text.native_patched_loop, \"ax\", %progbits",
    ".syntax unified",
    ".balign 4",
    ".thumb",
    // u32 pl_run(u32 x, u32 n, u8 *out)
    ".global pl_run",
    ".type pl_run, %function",
    ".thumb_func",
    "pl_run:",
    "    push {{r4, lr}}",
    "    ldr r3, =pl_mix",
    "    bl pl_via_r3",
    "    pop {{r4}}",
    "    pop {{r1}}",
    "    bx r1",
    ".ltorg",
    // agbcc's _call_via_r3: a call through a function pointer.
    ".thumb_func",
    "pl_via_r3:",
    "    bx r3",
    // In IWRAM (agb's crt0 copies `.iwram` there at start-up).
    ".section .iwram.native_patched_loop, \"ax\", %progbits",
    ".balign 4",
    // A word first, so pl_mix isn't at the copy's start (crt0's copy
    // destination, a ROM word, would be taken for a pointer to it).
    "    .word 0",
    ".arm",
    // u32 pl_mix(u32 x, u32 n, u8 *out)
    ".global pl_mix",
    ".type pl_mix, %function",
    "pl_mix:",
    "    push {{r4-r6, lr}}",
    // The loop's slots: template x & 3, 3 taken as 1.
    "    and r3, r0, #3",
    "    cmp r3, #3",
    "    moveq r3, #1",
    "    adr r12, pl_tmpl",
    "    add r12, r12, r3, lsl #3",
    "    ldm r12, {{r4, r5}}",
    "    adr r12, pl_slot",
    "    stm r12, {{r4, r5}}",
    // pl_dec's slots: forward, or reverse where bit 2 of x is set.
    "    adr r12, pl_fwd",
    "    tst r0, #4",
    "    addne r12, r12, #8",
    "    ldm r12, {{r4, r5}}",
    "    adr r12, pl_dec_slot",
    "    stm r12, {{r4, r5}}",
    "    mov r4, r0",
    "    mov r6, r1",
    "pl_loop:",
    "    add r4, r4, #1",
    "pl_slot:",
    "    mov r0, r0",
    "    mov r0, r0",
    "    subs r6, r6, #1",
    "    bgt pl_loop",
    "    add r0, r2, #4",
    "    mov r1, r4",
    "    bl pl_dec",
    "    mov r0, r4",
    "    pop {{r4-r6, lr}}",
    "    bx lr",
    // The loop's three templates, two instructions each.
    "pl_tmpl:",
    "    add r4, r4, r4, lsl #1",
    "    eor r4, r4, #0x55",
    "    sub r4, r4, #3",
    "    mov r4, r4, ror #3",
    "    orr r4, r4, r4, lsr #5",
    "    add r4, r4, #0x1100",
    // pl_dec's two: forward and reverse.
    "pl_fwd:",
    "    strb r1, [r0], #1",
    "    strb r12, [r0], #1",
    "pl_rev:",
    "    strb r1, [r0, #-1]!",
    "    strb r12, [r0, #-1]!",
    // void pl_dec(u8 *p, u32 v)
    ".global pl_dec",
    ".type pl_dec, %function",
    "pl_dec:",
    "    mov r12, r1, lsr #8",
    "pl_dec_slot:",
    "    mov r0, r0",
    "    mov r0, r0",
    "    bx lr",
    ".thumb",
);

unsafe extern "C" {
    fn pl_run(x: u32, n: u32, out: *mut u8) -> u32;
}

const DISPCNT: *mut u16 = 0x0400_0000 as *mut u16;
const VRAM: *mut u16 = 0x0600_0000 as *mut u16;

/// The bytes `pl_dec` stores, for the native check to compare.
struct Buf(UnsafeCell<[u32; 2]>);

// SAFETY: only the main loop touches it; there are no interrupt handlers.
unsafe impl Sync for Buf {}

static BUF: Buf = Buf(UnsafeCell::new([0; 2]));

#[agb::entry]
fn main(_gba: agb::Gba) -> ! {
    let vblank = agb::interrupt::VBlank::get();
    // SAFETY: DISPCNT is the display's control register: mode 3, BG2 on.
    unsafe { write_volatile(DISPCNT, 0x0403) };
    let mut f: u32 = 0;
    loop {
        // SAFETY: pl_run takes x, n and out in r0-r2, writes two bytes
        // of BUF (at 2..6) and keeps r4-r11 and sp, as AAPCS does.
        let (r, b) = unsafe {
            let p = BUF.0.get();
            let r = pl_run(f, 2 + f % 5, p.cast());
            (r, read_volatile(p))
        };
        let (x, y) = ((f % 240) as usize, (f / 240 % 80) as usize);
        // SAFETY: both pixels are in mode 3's frame buffer, which takes
        // halfword stores.
        unsafe {
            write_volatile(VRAM.add(y * 240 + x), r as u16 & 0x7FFF);
            write_volatile(VRAM.add((80 + y) * 240 + x), (b[0] ^ b[1]) as u16 & 0x7FFF);
        }
        vblank.wait_for_vblank();
        f += 1;
    }
}
