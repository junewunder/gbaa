//! Small made-up functions through every level: checked beside the ARM
//! interpreter, and read as they print.

use crate::check::{Level, Said, all};
use crate::facts::file::Doc;
use crate::game::Game;
use crate::lift::{lift, text};
use crate::mem::Mem;

const AT: u32 = 0x0800_00d0;

/// A ROM that starts the Thumb function `code`, then has `data`.
fn game(code: &[u16], data: &[u32]) -> Game {
    let mut rom = vec![0u8; 0x400];
    let mut put = |at: usize, b: &[u8]| rom[at..at + b.len()].copy_from_slice(b);
    // b 0x080000c0; there: ldr r0, [pc]; bx r0; the function's address.
    put(0, &0xea00_002eu32.to_le_bytes());
    for (i, w) in [0xe59f_0000, 0xe12f_ff10, AT | 1].iter().enumerate() {
        put(0xc0 + 4 * i, &u32::to_le_bytes(*w));
    }
    let mut at = (AT & 0xffff) as usize;
    for h in code {
        put(at, &h.to_le_bytes());
        at += 2;
    }
    at = at.next_multiple_of(4);
    for w in data {
        put(at, &w.to_le_bytes());
        at += 4;
    }
    let mut g = Game::of(rom, vec![], Doc::default()).unwrap();
    g.settle();
    g
}

/// How it prints, once it has been seen to do what its code does.
fn read(code: &[u16], data: &[u32]) -> String {
    let g = game(code, data);
    let k = AT | 1;
    let said = all(&g, &[k], Level::Tree, 40, &Mem::new(g.rom));
    let t = text(&g, &lift(&g, k).unwrap());
    assert!(matches!(said[0].1, Said::Agrees(_)), "{said:?}\n{t}");
    t
}

/// A count read as signed after it is stored: one `i16`, no casts. The
/// pointer it is under is read again for each use, as C has it.
#[test]
fn a_counter_is_one_signed_variable() {
    let t = read(
        &[
            0x4805, // ldr r0, =0x03000010
            0x6801, // ldr r1, [r0]
            0x8f88, // ldrh r0, [r1, #0x3c]
            0x3001, // add r0, #1
            0x8788, // strh r0, [r1, #0x3c]
            0x0400, // lsl r0, #16
            0x1400, // asr r0, #16
            0x2801, // cmp r0, #1
            0xdd01, // ble end
            0x2007, // mov r0, #7
            0x87c8, // strh r0, [r1, #0x3e]
            0x4770, // end: bx lr
        ],
        &[0x0300_0010],
    );
    assert!(!t.contains(" as "), "{t}");
    assert!(
        t.contains(": i16 = *value.i16(0x3c) + 1; // 0x080000dc-r0"),
        "{t}"
    );
    assert!(t.contains("> 1 {"), "{t}");
}

/// Stages that each wait in a loop and never come back stand one after
/// another.
#[test]
fn stages_are_flat() {
    let t = read(
        &[
            0x8801, // one: ldrh r1, [r0]
            0x3101, // add r1, #1
            0x8001, // strh r1, [r0]
            0x2905, // cmp r1, #5
            0xd9fa, // bls one
            0x8841, // two: ldrh r1, [r0, #2]
            0x3101, // add r1, #1
            0x8041, // strh r1, [r0, #2]
            0x2905, // cmp r1, #5
            0xd9fa, // bls two
            0x8081, // strh r1, [r0, #4]
            0x4770, // bx lr
        ],
        &[],
    );
    assert_eq!(t.matches("\n    loop {").count(), 2, "{t}");
}
