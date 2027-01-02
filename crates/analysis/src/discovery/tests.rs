//! Hand-assembled ROMs, one per discovery rule.

use super::*;

const B: u32 = ROM_BASE;

/// A ROM being assembled. Addresses are offsets from the start of ROM.
struct Asm(Vec<u8>);

impl Asm {
    fn new() -> Asm {
        Asm(vec![0xff; 0x800])
    }

    fn h(&mut self, at: u32, v: u16) -> &mut Self {
        self.0[at as usize..at as usize + 2].copy_from_slice(&v.to_le_bytes());
        self
    }

    fn w(&mut self, at: u32, v: u32) -> &mut Self {
        self.0[at as usize..at as usize + 4].copy_from_slice(&v.to_le_bytes());
        self
    }

    /// Thumb `bl`.
    fn bl(&mut self, at: u32, to: u32) -> &mut Self {
        let off = to as i32 - (at as i32 + 4);
        self.h(at, 0xf000 | ((off >> 12) as u16 & 0x7ff));
        self.h(at + 2, 0xf800 | ((off >> 1) as u16 & 0x7ff))
    }

    /// Thumb `b<cond>`: 1 is `ne`.
    fn bcond(&mut self, at: u32, cond: u16, to: u32) -> &mut Self {
        let off = (to as i32 - (at as i32 + 4)) / 2;
        self.h(at, 0xd000 | cond << 8 | (off as u16 & 0xff))
    }

    /// The ROM entry: ARM code that calls the Thumb function at `main`
    /// through `mov lr, pc; bx r0`, then loops.
    fn entry(&mut self, main: u32) -> &mut Self {
        self.w(0x0, 0xe59f_0008) // ldr r0, [pc, #8]
            .w(0x4, 0xe1a0_e00f) // mov lr, pc
            .w(0x8, 0xe12f_ff10) // bx r0
            .w(0xc, 0xeaff_fffe) // b .
            .w(0x10, B + main + 1)
    }

    fn run(&self) -> Discovery {
        discover(self.0.clone())
    }
}

fn thumb(off: u32) -> u32 {
    B + off + 1
}

#[test]
fn descent_follows_calls_from_the_entry() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: push {lr}; bl leaf; pop {pc}
        .h(0x100, 0xb500)
        .bl(0x102, 0x200)
        .h(0x106, 0xbd00)
        // leaf: bx lr
        .h(0x200, 0x4770);
    let d = a.run();
    let want = [
        (B, Evidence::Confirmed),
        (thumb(0x100), Evidence::Confirmed),
        (thumb(0x200), Evidence::Confirmed),
    ];
    assert_eq!(d.funcs.into_iter().collect::<Vec<_>>(), want);
    // The entry's literal pool is data, and isn't decoded as code.
    assert!(d.data.contains(&(B + 0x10, B + 0x14)));
    assert!(!d.code.contains_key(&(B + 0x10)));
    assert_eq!(d.code[&(B + 0x102)].size, 4);
}

#[test]
fn pointer_scan_takes_validated_candidates() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770) // main: bx lr
        // A leaf nothing calls: movs r0, #1; bx lr.
        .h(0x300, 0x2001)
        .h(0x302, 0x4770)
        // Text that would pop the caller's frame: pop {r0-r7, pc}.
        .h(0x340, 0xbdff)
        // A table of function pointers next to one already found.
        .w(0x400, thumb(0x100))
        .w(0x404, thumb(0x300))
        .w(0x408, thumb(0x340));
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x300)), Some(&Evidence::Scanned));
    assert!(!d.funcs.contains_key(&thumb(0x340)));
    assert_eq!(d.code[&(B + 0x302)].evidence, Evidence::Scanned);
    assert_eq!(d.scan.accepted, 1);
}

#[test]
fn pointer_scan_takes_a_struct_table_of_pointer_pairs() {
    // c/fnptr's sObjOps as modern GCC builds it: structs of two function
    // pointers and a word of data, the leaves with no push.
    let leaf = |a: &mut Asm, at: u32| {
        a.h(at, 0x2001).h(at + 2, 0x4770); // movs r0, #1; bx lr
    };
    let table = |pair: bool| {
        let mut a = Asm::new();
        a.entry(0x100).h(0x100, 0x4770);
        leaf(&mut a, 0x300);
        leaf(&mut a, 0x320);
        leaf(&mut a, 0x340);
        a.w(0x400, if pair { thumb(0x300) } else { 0 })
            .w(0x404, thumb(0x320))
            .w(0x408, 8)
            .w(0x40c, thumb(0x100))
            .w(0x410, thumb(0x340))
            .w(0x414, 8);
        a.run()
    };
    let d = table(true);
    for f in [0x300, 0x320, 0x340] {
        assert_eq!(d.funcs.get(&thumb(f)), Some(&Evidence::Scanned), "0x{f:x}");
    }
    // Two words from a start, but with nothing beside it: no table.
    let d = table(false);
    assert!(!d.funcs.contains_key(&thumb(0x320)));
    assert_eq!(d.funcs.get(&thumb(0x340)), Some(&Evidence::Scanned));
}

#[test]
fn pointer_scan_takes_a_column_of_struct_records() {
    // Amazing Mirror's intro records: a handler, then three words of data;
    // a leaf handler with no push has a start one record on and another
    // two records on.
    let table = |second: bool| {
        let mut a = Asm::new();
        a.entry(0x100).h(0x100, 0x4770);
        a.h(0x300, 0x2001).h(0x302, 0x4770); // movs r0, #1; bx lr
        a.h(0x340, 0xb500).h(0x342, 0xbd00); // push {lr}; pop {pc}
        for (r, f) in [(0, thumb(0x300)), (1, thumb(0x100)), (2, thumb(0x340))] {
            let f = if r == 2 && !second { 0 } else { f };
            a.w(0x400 + 16 * r, f)
                .w(0x404 + 16 * r, 0)
                .w(0x408 + 16 * r, 8)
                .w(0x40c + 16 * r, 0);
        }
        a.run()
    };
    assert_eq!(
        table(true).funcs.get(&thumb(0x300)),
        Some(&Evidence::Scanned)
    );
    // One start a record away is no column.
    assert!(!table(false).funcs.contains_key(&thumb(0x300)));
}

#[test]
fn pointer_scan_takes_a_column_of_two_word_records() {
    // WarioWare's tables of empty callbacks: a handler, then one word of
    // data; a leaf `bx lr` has a start one record on and another two
    // records on.
    let table = |second: bool| {
        let mut a = Asm::new();
        a.entry(0x100).h(0x100, 0x4770);
        a.h(0x300, 0x4770); // bx lr
        a.h(0x340, 0xb500).h(0x342, 0xbd00); // push {lr}; pop {pc}
        for (r, f) in [(0, thumb(0x300)), (1, thumb(0x100)), (2, thumb(0x340))] {
            let f = if r == 2 && !second { 0 } else { f };
            a.w(0x400 + 8 * r, f).w(0x404 + 8 * r, 8);
        }
        a.run()
    };
    assert_eq!(
        table(true).funcs.get(&thumb(0x300)),
        Some(&Evidence::Scanned)
    );
    // One start a record away is no column.
    assert!(!table(false).funcs.contains_key(&thumb(0x300)));
}

#[test]
fn pointer_scan_takes_a_table_whose_base_code_loads() {
    // c/list's kActs as modern GCC builds it: a table of Thumb pointers to
    // leaves with no push, indexed from its base, which code loads.
    let table = |loaded: bool| {
        let mut a = Asm::new();
        a.entry(0x100)
            .h(0x100, 0x4900) // ldr r1, [pc, #0]
            .h(0x102, 0x4770) // bx lr
            .w(0x104, if loaded { B + 0x400 } else { 0x0601_0000 });
        for (i, f) in [0x300, 0x320, 0x340].into_iter().enumerate() {
            a.h(f, 0x2001 + i as u16).h(f + 2, 0x4770); // movs r0, #n; bx lr
            a.w(0x400 + 4 * i as u32, thumb(f));
        }
        a.run()
    };
    let d = table(true);
    for f in [0x300, 0x320, 0x340] {
        assert_eq!(d.funcs.get(&thumb(f)), Some(&Evidence::Scanned), "0x{f:x}");
    }
    // The same table with no code loading its base: nothing.
    let d = table(false);
    for f in [0x300, 0x320, 0x340] {
        assert!(!d.funcs.contains_key(&thumb(f)), "0x{f:x}");
    }
}

#[test]
fn pointer_scan_takes_a_lone_pool_getter() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770)
        // ldr r0, [pc, #0]; bx lr; .word 0x06010000: one word in data
        // points at it, with nothing found beside it.
        .h(0x300, 0x4800)
        .h(0x302, 0x4770)
        .w(0x304, 0x0601_0000)
        // movs r0, #0; bx lr: a function's tail as often as a getter.
        .h(0x340, 0x2000)
        .h(0x342, 0x4770)
        .w(0x400, 0)
        .w(0x404, thumb(0x300))
        .w(0x408, 0)
        .w(0x40c, thumb(0x340))
        .w(0x410, 0);
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x300)), Some(&Evidence::Scanned));
    assert!(d.data.contains(&(B + 0x304, B + 0x308)));
    assert!(!d.funcs.contains_key(&thumb(0x340)));
}

#[test]
fn pointer_scan_rejects_an_unbalanced_body() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770)
        // push {lr}; add sp, #8; pop {pc}: returns with sp 8 above entry.
        .h(0x300, 0xb500)
        .h(0x302, 0xb002)
        .h(0x304, 0xbd00)
        .w(0x400, thumb(0x100))
        .w(0x404, thumb(0x300));
    assert!(!a.run().funcs.contains_key(&thumb(0x300)));
}

#[test]
fn pointer_scan_rejects_a_shift_by_32() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770)
        // movs r0, #1; lsrs r0, r5, #32 (a ROM pointer's upper half); bx lr.
        .h(0x300, 0x2001)
        .h(0x302, 0x0828)
        .h(0x304, 0x4770)
        // The same with a real shift: lsrs r0, r5, #1.
        .h(0x340, 0x2001)
        .h(0x342, 0x0868)
        .h(0x344, 0x4770)
        // Both beside a function found already.
        .w(0x400, thumb(0x300))
        .w(0x404, thumb(0x100))
        .w(0x408, thumb(0x340));
    let d = a.run();
    assert!(!d.funcs.contains_key(&thumb(0x300)));
    assert_eq!(d.funcs.get(&thumb(0x340)), Some(&Evidence::Scanned));
}

#[test]
fn pointer_scan_rejects_a_block_transfer_of_no_registers() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770)
        // push {lr}; ldmia r4!, {} (text bytes 0x00 0xcc); pop {pc}.
        .h(0x300, 0xb500)
        .h(0x302, 0xcc00)
        .h(0x304, 0xbd00)
        // The same with a register in the list: ldmia r4!, {r0}.
        .h(0x340, 0xb500)
        .h(0x342, 0xcc01)
        .h(0x344, 0xbd00)
        // Both beside a function found already.
        .w(0x400, thumb(0x300))
        .w(0x404, thumb(0x100))
        .w(0x408, thumb(0x340));
    let d = a.run();
    assert!(!d.funcs.contains_key(&thumb(0x300)));
    assert_eq!(d.funcs.get(&thumb(0x340)), Some(&Evidence::Scanned));
}

#[test]
fn pointer_scan_rejects_a_bx_to_a_shifted_register() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770)
        // Emerald Rogue's battle script decoded as Thumb: strb r4, [r7,
        // #24]; lsls r1, r6, #4; lsls r1, r1, #6; movs r6, #198; bx r1.
        .h(0x300, 0x763c)
        .h(0x302, 0x0131)
        .h(0x304, 0x0189)
        .h(0x306, 0x26c6)
        .h(0x308, 0x4708)
        // The same with the jump's target loaded: ldr r1, [r1, #0].
        .h(0x340, 0x763c)
        .h(0x342, 0x0131)
        .h(0x344, 0x6809)
        .h(0x346, 0x26c6)
        .h(0x348, 0x4708)
        // Both beside a function found already.
        .w(0x400, thumb(0x300))
        .w(0x404, thumb(0x100))
        .w(0x408, thumb(0x340));
    let d = a.run();
    assert!(!d.funcs.contains_key(&thumb(0x300)));
    assert_eq!(d.funcs.get(&thumb(0x340)), Some(&Evidence::Scanned));
}

#[test]
fn pointer_scan_rejects_a_bx_through_an_entry_register() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770)
        // Emerald's battle script at 0x082db591 decoded as Thumb: lsls r0,
        // r1, #12; subs r1, #2; movs r0, r4; bx r2, r2 as it came.
        .h(0x300, 0x0308)
        .h(0x302, 0x3902)
        .h(0x304, 0x0020)
        .h(0x306, 0x4710)
        // The same with the jump's target loaded: ldr r2, [r2, #0].
        .h(0x340, 0x0308)
        .h(0x342, 0x3902)
        .h(0x344, 0x6812)
        .h(0x346, 0x4710)
        // WarioWare's byte table decoded as Thumb, through a high register:
        // ldrb r0, [r1, #3]; ldrb r0, [r5, #1]; lsls r0, r5, #1; movs r1,
        // r0; bx r9, r9 as it came.
        .h(0x380, 0x78c8)
        .h(0x382, 0x7868)
        .h(0x384, 0x0068)
        .h(0x386, 0x0001)
        .h(0x388, 0x4748)
        // The same with r9 set first: mov r9, r0.
        .h(0x3c0, 0x78c8)
        .h(0x3c2, 0x7868)
        .h(0x3c4, 0x4681)
        .h(0x3c6, 0x0001)
        .h(0x3c8, 0x4748)
        // All beside a function found already.
        .w(0x400, thumb(0x300))
        .w(0x404, thumb(0x100))
        .w(0x408, thumb(0x340))
        .w(0x40c, thumb(0x380))
        .w(0x410, thumb(0x3c0));
    let d = a.run();
    assert!(!d.funcs.contains_key(&thumb(0x300)));
    assert_eq!(d.funcs.get(&thumb(0x340)), Some(&Evidence::Scanned));
    assert!(!d.funcs.contains_key(&thumb(0x380)));
    assert_eq!(d.funcs.get(&thumb(0x3c0)), Some(&Evidence::Scanned));
}

#[test]
fn pointer_scan_rejects_an_embedded_gba_image() {
    // An ARM candidate, `b` over a header to `bx lr`, beside a function
    // found already.
    let image = |logo: bool| {
        let mut a = Asm::new();
        a.entry(0x100)
            .h(0x100, 0x4770)
            .w(0x500, 0xea00_002e)
            .w(0x5c0, 0xe12f_ff1e)
            .w(0x600, B + 0x500)
            .w(0x604, thumb(0x100));
        if logo {
            // The 156 bytes after its first word are the ROM's own header
            // logo's (here whatever 0x04 holds).
            let h = a.0[4..4 + 156].to_vec();
            a.0[0x504..0x504 + 156].copy_from_slice(&h);
        }
        a.run()
    };
    assert_eq!(
        image(false).funcs.get(&(B + 0x500)),
        Some(&Evidence::Scanned)
    );
    assert!(!image(true).funcs.contains_key(&(B + 0x500)));
}

#[test]
fn scanned_code_reaching_an_undefined_insn_is_data() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: push {lr}; bl trap; pop {pc}. A confirmed function may
        // hold a trap.
        .h(0x100, 0xb500)
        .bl(0x102, 0x180)
        .h(0x106, 0xbd00)
        // trap: udf
        .h(0x180, 0xde00)
        // A scanned candidate that jumps into ARM-decoded data: movs r1,
        // #0; movs r2, #0; ldr r0, =data; bx r0.
        .h(0x300, 0x2100)
        .h(0x302, 0x2200)
        .h(0x304, 0x4801)
        .h(0x306, 0x4700)
        .w(0x30c, B + 0x340)
        // data: mov r0, #1; then an undefined word that isn't a trap.
        .w(0x340, 0xe3a0_0001)
        .w(0x344, 0xe600_0010)
        // A scanned candidate calling a function that never returns into
        // data: push {lr}; bl stop; pop {pc}. stop: movs r0, #1; udf.
        .h(0x380, 0xb500)
        .bl(0x382, 0x3c0)
        .h(0x386, 0xbd00)
        .h(0x3c0, 0x2001)
        .h(0x3c2, 0xde00)
        .w(0x400, thumb(0x100))
        .w(0x404, thumb(0x300))
        .w(0x408, thumb(0x380));
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x180)), Some(&Evidence::Confirmed));
    assert!(!d.funcs.contains_key(&thumb(0x300)));
    assert!(!d.funcs.contains_key(&(B + 0x340)) && !d.entries.contains_key(&(B + 0x340)));
    assert!(!d.code.contains_key(&(B + 0x344)));
    assert_eq!(d.undefined, 2);
    // What a function calls is a function, whatever follows its call.
    assert_eq!(d.funcs.get(&thumb(0x380)), Some(&Evidence::Scanned));
    assert_eq!(d.funcs.get(&thumb(0x3c0)), Some(&Evidence::Scanned));
}

#[test]
fn far_jump_bl_is_not_a_call() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: push {r4, lr}; cmp r0, #0; bne 1f; bl tail; 1: movs r0, #1;
        // tail: pop {r4, pc}
        .h(0x100, 0xb510)
        .h(0x102, 0x2800)
        .bcond(0x104, 1, 0x10a)
        .bl(0x106, 0x10c)
        .h(0x10a, 0x2001)
        .h(0x10c, 0xbd10);
    let d = a.run();
    assert!(d.rec.far_jumps.contains(&(B + 0x106)));
    assert!(!d.funcs.contains_key(&thumb(0x10c)));
    assert!(d.code.contains_key(&(B + 0x10c)));
}

#[test]
fn modern_gcc_cold_blocks_are_the_callers() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: movs r3, #180; push {r4, lr}; cmp r0, #0; bge 1f; bl cold1;
        // 1: cmp r0, #1; bne 2f; bl cold2; 2: movs r0, #0; b 3f;
        // cold1: movs r0, r4; bl die; 3: pop {r4, pc};
        // cold2: movs r0, r4; bl die
        .h(0x100, 0x23b4)
        .h(0x102, 0xb510)
        .h(0x104, 0x2800)
        .bcond(0x106, 0xa, 0x10c)
        .bl(0x108, 0x118)
        .h(0x10c, 0x2801)
        .bcond(0x10e, 1, 0x114)
        .bl(0x110, 0x120)
        .h(0x114, 0x2000)
        .h(0x116, 0xe002) // b 0x11e
        .h(0x118, 0x0020)
        .bl(0x11a, 0x126)
        .h(0x11e, 0xbd10)
        .h(0x120, 0x0020)
        .bl(0x122, 0x126)
        // die: movs r1, #5; push {r4, lr}; b .
        .h(0x126, 0x2105)
        .h(0x128, 0xb510)
        .h(0x12a, 0xe7fe);
    let d = a.run();
    // The push comes second, so main still has a prologue; cold1 is
    // inside its code and cold2 right after it, and neither returns.
    assert!(d.rec.far_jumps.contains(&(B + 0x108)));
    assert!(d.rec.far_jumps.contains(&(B + 0x110)));
    assert!(!d.funcs.contains_key(&thumb(0x118)), "{:x?}", d.funcs);
    assert!(!d.funcs.contains_key(&thumb(0x120)), "{:x?}", d.funcs);
    assert!(d.code.contains_key(&(B + 0x118)) && d.code.contains_key(&(B + 0x120)));
    // A function with a prologue of its own stays one, wherever it is.
    assert!(!d.rec.far_jumps.contains(&(B + 0x11a)));
    assert!(!d.rec.far_jumps.contains(&(B + 0x122)));
    assert_eq!(d.funcs.get(&thumb(0x126)), Some(&Evidence::Confirmed));
}

#[test]
fn a_run_of_cold_blocks_after_a_function_is_all_its_own() {
    let mut a = Asm::new();
    // main: movs r3, #180; push {r4, lr}; six of `cmp r0, #k; bne 1f;
    // bl cold_k; 1:`; movs r0, #0; pop {r4, pc}; then the six blocks, each
    // `movs r0, r4; bl die`, found one a rerun.
    a.entry(0x100).h(0x100, 0x23b4).h(0x102, 0xb510);
    for k in 0..6 {
        let (at, cold) = (0x104 + 8 * k, 0x138 + 6 * k);
        a.h(at, 0x2800 | k as u16)
            .bcond(at + 2, 1, at + 8)
            .bl(at + 4, cold)
            .h(cold, 0x0020)
            .bl(cold + 2, 0x200);
    }
    a.h(0x134, 0x2000)
        .h(0x136, 0xbd10)
        // die: push {r4, lr}; b .
        .h(0x200, 0xb510)
        .h(0x202, 0xe7fe);
    let d = a.run();
    for k in 0..6 {
        assert!(d.rec.far_jumps.contains(&(B + 0x108 + 8 * k)), "block {k}");
        assert!(!d.funcs.contains_key(&thumb(0x138 + 6 * k)), "block {k}");
    }
    assert!(d.funcs.contains_key(&thumb(0x200)));
}

/// main: `push {r4, lr}; cmp r0, #0; bne 1f; bl next; 1: pop {r4, pc}`,
/// with the function `next` right after it, never returning.
fn main_then(next: &[u16]) -> Discovery {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0xb510)
        .h(0x102, 0x2800)
        .bcond(0x104, 1, 0x10a)
        .bl(0x106, 0x10c)
        .h(0x10a, 0xbd10);
    for (k, &h) in next.iter().enumerate() {
        a.h(0x10c + 2 * k as u32, h);
    }
    a.run()
}

#[test]
fn a_variadic_function_after_its_caller_is_its_own() {
    // push {r0-r3}; push {r4, lr}; b .
    let d = main_then(&[0xb40f, 0xb510, 0xe7fe]);
    assert!(!d.rec.far_jumps.contains(&(B + 0x106)));
    assert!(d.funcs.contains_key(&thumb(0x10c)), "{:x?}", d.funcs);
}

#[test]
fn a_lone_idle_loop_after_its_caller_is_its_own() {
    // b .
    let d = main_then(&[0xe7fe]);
    assert!(!d.rec.far_jumps.contains(&(B + 0x106)));
    assert!(d.funcs.contains_key(&thumb(0x10c)), "{:x?}", d.funcs);
}

#[test]
fn bl_to_a_bx_stub_calls_the_register() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: push {lr}; ldr r3, =callee; bl stub; pop {pc}
        .h(0x100, 0xb500)
        .h(0x102, 0x4b02) // ldr r3, [pc, #8] -> 0x10c
        .bl(0x104, 0x180)
        .h(0x108, 0xbd00)
        .h(0x10a, 0x46c0)
        .w(0x10c, thumb(0x200))
        .h(0x180, 0x4718) // stub: bx r3
        .h(0x200, 0x4770); // callee: bx lr
    let d = a.run();
    assert!(d.funcs.contains_key(&thumb(0x200)), "{:x?}", d.funcs);
    assert!(!d.funcs.contains_key(&thumb(0x180)));
}

#[test]
fn starts_file_is_the_accuracy_check_format() {
    let mut a = Asm::new();
    a.entry(0x100).h(0x100, 0x4770);
    let f = a.run().starts_file();
    let lines: Vec<&str> = f.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(
        lines,
        ["0x08000000  # confirmed", "0x08000101  # confirmed"]
    );
}

#[test]
fn one_extent_per_address() {
    let mut d = Driver::new(
        Program::new(vec![0; 0x100], Vec::new(), Vec::new()),
        vec![ROM_BASE],
    );
    for k in [(B + 0x40, false), (B + 0x40, true), (B + 0x80, true)] {
        d.roots.insert(k, Kind::Func);
    }
    // A capped root bounds nothing.
    d.roots.insert((B + 0x60, true), Kind::Func);
    d.capped.insert((B + 0x60, true));
    let f = d.extents();
    assert_eq!(
        f.iter().map(|f| (f.start, f.end)).collect::<Vec<_>>(),
        [(B + 0x40, B + 0x80), (B + 0x80, B + 0x100)]
    );
}

#[test]
fn mode_switch_inside_a_function_is_an_entry() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: adr r1, 1f; bx r1; .align; 1: (ARM) bx lr
        .h(0x100, 0xa100) // add r1, pc, #0 -> 0x104
        .h(0x102, 0x4708) // bx r1 (ARM, bit 0 clear)
        .w(0x104, 0xe12f_ff1e); // bx lr
    let d = a.run();
    assert_eq!(d.entries.get(&(B + 0x104)), Some(&Evidence::Confirmed));
    assert!(!d.funcs.contains_key(&(B + 0x104)));
    assert!(d.code.contains_key(&(B + 0x104)));
}

#[test]
fn scanned_evidence_leaves_confirmed_code_alone() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: push {lr}; cmp r0, #1; bhi 1f; lsls r0, #2; ldr r1, =table;
        // adds r0, r1; ldr r0, [r0]; mov pc, r0; 1: pop {pc}
        .h(0x100, 0xb500)
        .h(0x102, 0x2801)
        .h(0x104, 0xd806) // bhi 0x114
        .h(0x106, 0x0080)
        .h(0x108, 0x4901) // ldr r1, [pc, #4] -> 0x110
        .h(0x10a, 0x1840)
        .h(0x10c, 0x6800)
        .h(0x10e, 0x4687)
        .w(0x110, B + 0x118)
        .h(0x114, 0xbd00)
        .w(0x118, thumb(0x140))
        .w(0x11c, thumb(0x150))
        // Dead code inside main that passes validation: movs r0, #1; bx lr.
        .h(0x130, 0x2001)
        .h(0x132, 0x4770)
        // The two cases: pop {pc}.
        .h(0x140, 0xbd00)
        .h(0x150, 0xbd00)
        // Before main, a leaf whose load reads main's first case as a
        // pool: ldr r0, [pc, #0xbc] -> 0x140; bx lr.
        .h(0x80, 0x482f)
        .h(0x82, 0x4770)
        // A table pointing at both, next to main.
        .w(0x400, thumb(0x130))
        .w(0x404, thumb(0x100))
        .w(0x408, thumb(0x80));
    let d = a.run();
    // The scan takes both: a false start inside main, and a bogus pool
    // over main's first case.
    assert_eq!(d.funcs.get(&thumb(0x130)), Some(&Evidence::Scanned));
    assert_eq!(d.funcs.get(&thumb(0x80)), Some(&Evidence::Scanned));
    // main's extent still holds its cases, and descent still reaches them.
    assert_eq!(d.tables(), 1, "{:x?}", d.rec.jumps);
    for case in [0x140, 0x150] {
        assert_eq!(d.code[&(B + case)].evidence, Evidence::Confirmed);
    }
    assert!(!d.funcs.contains_key(&thumb(0x140)));
}

#[test]
fn a_start_its_function_runs_into_is_not_a_start() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770) // main: bx lr
        // A function whose push comes after two instructions (modern
        // GCC): movs r1, #0; movs r2, #0; push {lr}; movs r0, #1; pop {pc}.
        .h(0x300, 0x2100)
        .h(0x302, 0x2200)
        .h(0x304, 0xb500)
        .h(0x306, 0x2001)
        .h(0x308, 0xbd00)
        // A leaf that loads the function's address: ldr r0, [pc, #4]; bx lr.
        .h(0x500, 0x4801)
        .h(0x502, 0x4770)
        .w(0x508, thumb(0x300))
        // A table holding main and the leaf, and a stray word pointing at
        // the push.
        .w(0x400, thumb(0x100))
        .w(0x404, thumb(0x500))
        .w(0x600, thumb(0x304));
    let d = a.run();
    // The stray start is taken first; the true one, loaded by the leaf
    // the same batch found, runs into it, and it stops being a start.
    assert_eq!(d.funcs.get(&thumb(0x300)), Some(&Evidence::Scanned));
    assert!(!d.funcs.contains_key(&thumb(0x304)), "{:x?}", d.funcs);
    assert!(d.entries.contains_key(&thumb(0x304)));
    assert_eq!(d.scan.batches, 3);
}

#[test]
fn scanned_start_leaves_a_confirmed_entry_an_entry() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: adr r1, 1f; bx r1; ...; 1: (ARM) bx lr
        .h(0x100, 0xa107) // add r1, pc, #28 -> 0x120
        .h(0x102, 0x4708)
        // Dead code between the bx and its target: movs r0, #1; bx lr.
        .h(0x110, 0x2001)
        .h(0x112, 0x4770)
        .w(0x120, 0xe12f_ff1e)
        .w(0x400, thumb(0x110))
        .w(0x404, thumb(0x100));
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x110)), Some(&Evidence::Scanned));
    assert_eq!(d.entries.get(&(B + 0x120)), Some(&Evidence::Confirmed));
    assert!(!d.funcs.contains_key(&(B + 0x120)), "{:x?}", d.funcs);
}

#[test]
fn new_data_over_a_jump_target_redoes_the_jump() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: push {lr}; bl leaf; ldr r1, =arm; bx r1
        .h(0x100, 0xb500)
        .bl(0x102, 0x200)
        .h(0x106, 0x4901) // ldr r1, [pc, #4] -> 0x10c
        .h(0x108, 0x4708)
        .h(0x10a, 0x46c0)
        .w(0x10c, B + 0x300)
        // leaf: ldr r0, [pc, #0xfc] -> 0x300; bx lr. Its pool is the jump's
        // target, found only after main's first analysis.
        .h(0x200, 0x483f)
        .h(0x202, 0x4770)
        .w(0x300, 0xe12f_ff1e);
    let d = a.run();
    assert!(
        d.data
            .iter()
            .any(|&(lo, hi)| (lo..hi).contains(&(B + 0x300)))
    );
    // main read the target only to check it decodes: the check is redone.
    assert!(
        matches!(d.rec.jumps[&(B + 0x108)], JumpRes::Rejected(_)),
        "{:x?}",
        d.rec.jumps
    );
}

/// The entry with `set_lr` before its `bx r0`, and whether discovery has
/// code at the `bx`'s return site (0xc) and whether it took the `bx` for
/// a jump.
fn entry_bx_after(set_lr: u32) -> (bool, bool) {
    let mut a = Asm::new();
    a.entry(0x100).w(0x4, set_lr).h(0x100, 0x4770); // main: bx lr
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x100)), Some(&Evidence::Confirmed));
    (
        d.code.contains_key(&(B + 0xc)),
        d.rec.jumps.contains_key(&(B + 0x8)),
    )
}

#[test]
fn bx_after_lr_set_to_its_return_site_is_a_call() {
    // `mov lr, pc` and agbcc's IRQ wrapper's `add lr, pc, #0` both leave
    // lr at the address after the `bx`: a call, and the code after it is
    // the same function's.
    for set_lr in [0xe1a0_e00f, 0xe28f_e000] {
        assert_eq!(entry_bx_after(set_lr), (true, false), "{set_lr:#x}");
    }
    // A tail jump: the instruction before doesn't set lr (`mov r12, pc`),
    // or sets it somewhere else (`add lr, pc, #4`, `add lr, r1, #0`).
    // Nothing follows it.
    for other in [0xe1a0_c00f, 0xe28f_e004, 0xe281_e000] {
        assert_eq!(entry_bx_after(other), (false, true), "{other:#x}");
    }
}

#[test]
fn nothing_follows_a_call_that_never_returns() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: push {lr}; bl die; then what would pop the caller's frame.
        .h(0x100, 0xb500)
        .bl(0x102, 0x200)
        .h(0x106, 0xbdff)
        .h(0x200, 0xe7fe); // die: b .
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x200)), Some(&Evidence::Confirmed));
    assert!(!d.code.contains_key(&(B + 0x106)));
}

#[test]
fn bl_into_the_callers_own_span_is_a_jump() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: push {r4, lr}; cmp r0, #0; bne 1f; bl cold; nop;
        // cold: bl die; udf; nop; 1: pop {r4, pc}
        .h(0x100, 0xb510)
        .h(0x102, 0x2800)
        .h(0x104, 0xd106) // bne 0x114
        .bl(0x106, 0x10c)
        .h(0x10a, 0x46c0)
        .bl(0x10c, 0x200)
        .h(0x110, 0xde00)
        .h(0x112, 0x46c0)
        .h(0x114, 0xbd10)
        .h(0x200, 0xe7fe); // die: b .
    let d = a.run();
    // LLVM's long branch to a cold block: the block never returns, so only
    // its place inside main says it is main's.
    assert!(d.rec.far_jumps.contains(&(B + 0x106)));
    assert!(!d.funcs.contains_key(&thumb(0x10c)), "{:x?}", d.funcs);
    assert_eq!(d.code[&(B + 0x10c)].evidence, Evidence::Confirmed);
    assert!(d.funcs.contains_key(&thumb(0x200)));
}

#[test]
fn crt0_copies_and_jumps_over_its_pool() {
    let mut a = Asm::new();
    // agb's crt0: CpuSet a section out of ROM, then ldr r3, =main; bx r3.
    a.w(0x00, 0xe59f_0010) // ldr r0, [pc, #16] -> 0x18
        .w(0x04, 0xe59f_1010) // ldr r1, [pc, #16] -> 0x1c
        .w(0x08, 0xe59f_2010) // ldr r2, [pc, #16] -> 0x20
        .w(0x0c, 0xef0b_0000) // swi 0x0b (CpuSet)
        .w(0x10, 0xe59f_300c) // ldr r3, [pc, #12] -> 0x24
        .w(0x14, 0xe12f_ff13) // bx r3
        .w(0x18, B + 0x300)
        .w(0x1c, 0x0300_0000)
        .w(0x20, 0x0400_0004) // 4 words
        .w(0x24, thumb(0x100))
        .h(0x100, 0x4770);
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x100)), Some(&Evidence::Confirmed));
    assert!(d.entries.is_empty(), "{:x?}", d.entries);
    // Nothing runs what was copied.
    assert!(d.copied_code().is_empty());
    assert_eq!(
        d.copies.iter().copied().collect::<Vec<_>>(),
        [(B + 0x300, 0x0300_0000, 16)]
    );
    assert!(
        d.data
            .iter()
            .any(|&(lo, hi)| lo <= B + 0x300 && B + 0x310 <= hi)
    );
}

#[test]
fn extra_starts_are_confirmed_and_cut_a_copy_source() {
    let mut a = Asm::new();
    // crt0_copies_and_jumps_over_its_pool's crt0, copying 4 words from
    // 0x300; a run saw calls to 0x308 (inside the copy's source: m4a's
    // `SoundMainRAM` copy reads past its end) and to 0x400, which nothing
    // in ROM points at.
    a.w(0x00, 0xe59f_0010)
        .w(0x04, 0xe59f_1010)
        .w(0x08, 0xe59f_2010)
        .w(0x0c, 0xef0b_0000)
        .w(0x10, 0xe59f_300c)
        .w(0x14, 0xe12f_ff13)
        .w(0x18, B + 0x300)
        .w(0x1c, 0x0300_0000)
        .w(0x20, 0x0400_0004)
        .w(0x24, thumb(0x100))
        .h(0x100, 0x4770)
        .h(0x308, 0x2001) // movs r0, #1
        .h(0x30a, 0x4770) // bx lr
        .h(0x400, 0x2002) // movs r0, #2
        .h(0x402, 0x4770); // bx lr
    let plain = a.run();
    assert!(!plain.funcs.contains_key(&thumb(0x308)));
    assert!(!plain.funcs.contains_key(&thumb(0x400)));
    let d = discover_with(a.0.clone(), &[thumb(0x308), thumb(0x400)]);
    for f in [thumb(0x100), thumb(0x308), thumb(0x400)] {
        assert_eq!(d.funcs.get(&f), Some(&Evidence::Confirmed), "{f:x}");
    }
    assert!(d.code.contains_key(&(B + 0x30a)));
    assert!(d.code.contains_key(&(B + 0x402)));
    assert!(d.data.contains(&(B + 0x300, B + 0x308)), "{:x?}", d.data);
    // The copy itself is unchanged.
    assert_eq!(
        d.copies.iter().copied().collect::<Vec<_>>(),
        [(B + 0x300, 0x0300_0000, 16)]
    );
}

#[test]
fn a_bl_into_a_copy_source_cuts_it() {
    let mut a = Asm::new();
    // crt0_copies_and_jumps_over_its_pool's crt0, copying 4 words from
    // 0x300, and main calls 0x308 in ROM: the copy's length reads on into
    // ROM code (Kirby & the Amazing Mirror's heap allocator).
    a.w(0x00, 0xe59f_0010)
        .w(0x04, 0xe59f_1010)
        .w(0x08, 0xe59f_2010)
        .w(0x0c, 0xef0b_0000)
        .w(0x10, 0xe59f_300c)
        .w(0x14, 0xe12f_ff13)
        .w(0x18, B + 0x300)
        .w(0x1c, 0x0300_0000)
        .w(0x20, 0x0400_0004)
        .w(0x24, thumb(0x100))
        // main: push {lr}; bl 0x308; pop {pc}
        .h(0x100, 0xb500)
        .bl(0x102, 0x308)
        .h(0x106, 0xbd00)
        .h(0x308, 0x2001) // movs r0, #1
        .h(0x30a, 0x4770); // bx lr
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x308)), Some(&Evidence::Confirmed));
    assert!(d.code.contains_key(&(B + 0x106)), "the call returns");
    assert!(d.code.contains_key(&(B + 0x30a)));
    assert!(d.data.contains(&(B + 0x300, B + 0x308)), "{:x?}", d.data);
    assert!(!d.code.contains_key(&(B + 0x300)));
    assert_eq!(
        d.copies.iter().copied().collect::<Vec<_>>(),
        [(B + 0x300, 0x0300_0000, 16)]
    );
}

/// crt0_copies_and_jumps_over_its_pool's crt0, copying 4 words from 0x300
/// to IWRAM; main at 0x100.
fn copy_crt0(a: &mut Asm) -> &mut Asm {
    a.w(0x00, 0xe59f_0010)
        .w(0x04, 0xe59f_1010)
        .w(0x08, 0xe59f_2010)
        .w(0x0c, 0xef0b_0000)
        .w(0x10, 0xe59f_300c)
        .w(0x14, 0xe12f_ff13)
        .w(0x18, B + 0x300)
        .w(0x1c, 0x0300_0000)
        .w(0x20, 0x0400_0004)
        .w(0x24, thumb(0x100))
}

#[test]
fn a_bl_to_a_stub_in_a_copy_source_returns() {
    let mut a = Asm::new();
    // m4a's SoundMain: a `bl` to the `bx r3` stub its SoundMainRAM copy
    // ends in, then a constant jump into the copy.
    copy_crt0(&mut a)
        // main: push {lr}; ldr r3, =callee; bl stub; ldr r3, =0x03000001; bx r3
        .h(0x100, 0xb500)
        .h(0x102, 0x4b02) // ldr r3, [pc, #8] -> 0x10c
        .bl(0x104, 0x30c)
        .h(0x108, 0x4b01) // ldr r3, [pc, #4] -> 0x110
        .h(0x10a, 0x4718) // bx r3
        .w(0x10c, thumb(0x200))
        .w(0x110, 0x0300_0001)
        .h(0x200, 0x4770) // callee: bx lr
        .h(0x300, 0x4770) // the copy's code: bx lr
        .h(0x30c, 0x4718); // stub: bx r3
    let d = a.run();
    assert!(d.code.contains_key(&(B + 0x10a)), "the call returns");
    assert_eq!(
        d.rec.jumps.get(&(B + 0x10a)),
        Some(&JumpRes::Ram(0x0300_0001))
    );
    assert!(d.funcs.contains_key(&thumb(0x200)), "the stub calls r3");
    assert!(!d.funcs.contains_key(&thumb(0x30c)), "the stub stays out");
    assert!(d.data.contains(&(B + 0x300, B + 0x30c)), "{:x?}", d.data);
    assert!(d.ram_entries.contains(&0x0300_0001));
    let ov = overlays(&a.0, &d);
    assert!(ov[0].disc.funcs.contains_key(&0x0300_0001));
}

#[test]
fn a_veneers_b_into_a_copy_source_cuts_it() {
    let mut a = Asm::new();
    // Kirby: Nightmare in Dream Land: main calls a veneer (bx pc; nop; b)
    // into ARM code the copy's length reads on into. The function before
    // the veneer ends in `pop {pc}`, which isn't the veneer's return.
    copy_crt0(&mut a)
        // main: push {lr}; bl veneer; pop {pc}
        .h(0x100, 0xb500)
        .bl(0x102, 0x180)
        .h(0x106, 0xbd00)
        .h(0x17e, 0xbd00) // pop {pc}
        .h(0x180, 0x4778) // veneer: bx pc
        .h(0x182, 0x46c0) // nop
        .w(0x184, 0xea00_005f) // b 0x308
        .w(0x308, 0xe12f_ff1e); // bx lr
    let d = a.run();
    assert!(d.code.contains_key(&(B + 0x106)), "the call returns");
    assert!(d.code.contains_key(&(B + 0x184)));
    assert!(d.code.contains_key(&(B + 0x308)));
    assert!(!d.code[&(B + 0x308)].thumb);
    assert!(d.data.contains(&(B + 0x300, B + 0x308)), "{:x?}", d.data);
}

#[test]
fn pointer_scan_takes_an_endless_task() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770) // main: bx lr
        // A task run as a coroutine: push {lr}; loop: bl yield; b loop.
        .h(0x300, 0xb500)
        .h(0x302, 0x2000) // movs r0, #0
        .h(0x304, 0x2101) // movs r1, #1
        .bl(0x306, 0x380)
        .h(0x30a, 0xe7fc) // b 0x306
        .h(0x380, 0x4770) // yield: bx lr
        // The same loop without the push: not taken.
        .h(0x340, 0x2000)
        .h(0x342, 0x2101)
        .bl(0x344, 0x380)
        .h(0x348, 0xe7fc) // b 0x344
        // One word points at each, beside nothing found (Kirby: Nightmare
        // in Dream Land's table of (kind, task) pairs); the second sits
        // next to main's start.
        .w(0x400, 0)
        .w(0x404, thumb(0x300))
        .w(0x408, 0)
        .w(0x40c, thumb(0x100))
        .w(0x410, thumb(0x340));
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x300)), Some(&Evidence::Scanned));
    assert!(d.code.contains_key(&(B + 0x30a)));
    assert!(!d.funcs.contains_key(&thumb(0x340)));
}

#[test]
fn pointer_scan_takes_an_endless_task_that_calls_at_once() {
    // push {lr}; loop: bl yield; movs r0, #1; bl yield; then back, or not.
    let task = |a: &mut Asm, at: u32, last: u16| {
        a.h(at, 0xb500)
            .bl(at + 2, 0x380)
            .h(at + 6, 0x2001)
            .bl(at + 8, 0x380)
            .h(at + 12, last);
    };
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770) // main: bx lr
        .h(0x380, 0x4770); // yield: bx lr
    task(&mut a, 0x300, 0xe7f9); // b 0x302
    task(&mut a, 0x340, 0xde00); // undefined: what follows the calls isn't code
    a.w(0x400, 0).w(0x404, thumb(0x300)).w(0x408, 0);
    a.w(0x40c, 0).w(0x410, thumb(0x340)).w(0x414, 0);
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x300)), Some(&Evidence::Scanned));
    assert!(d.code.contains_key(&(B + 0x30c)));
    assert!(!d.funcs.contains_key(&thumb(0x340)));
}

#[test]
fn pointer_scan_takes_a_pooled_task_that_switches_after_a_call() {
    // A task (Kirby: Nightmare in Dream Land's 0x08034a89): push {r4, lr};
    // bl setup; then a switch, `ldr r0, [r1]; mov pc, r0`, its only way
    // on. The switch follows a call, so it is soft: taken when code loads
    // the task from a pool, not for a stray word.
    let task = |a: &mut Asm, at: u32| {
        a.h(at, 0xb510)
            .h(at + 2, 0x2000) // movs r0, #0
            .h(at + 4, 0x2101) // movs r1, #1
            .bl(at + 6, 0x380)
            .h(at + 10, 0x6808) // ldr r0, [r1]
            .h(at + 12, 0x4687); // mov pc, r0
    };
    let mut a = Asm::new();
    a.entry(0x100)
        // main: ldr r0, [pc, #4] (the pool word at 0x108); bx lr
        .h(0x100, 0x4801)
        .h(0x102, 0x4770)
        .w(0x108, thumb(0x300))
        .h(0x380, 0x4770); // setup: bx lr
    task(&mut a, 0x300);
    task(&mut a, 0x340);
    // A word in data points at the second, beside nothing found.
    a.w(0x400, 0).w(0x404, thumb(0x340)).w(0x408, 0);
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x300)), Some(&Evidence::Scanned));
    assert!(!d.funcs.contains_key(&thumb(0x340)));
}

#[test]
fn a_leaf_inside_the_callers_span_is_still_called() {
    let mut a = Asm::new();
    a.entry(0x100)
        // main: push {r4, lr}; cmp r0, #0; bne 1f; bl leaf; pop {r4, pc};
        // leaf: movs r0, #1; bx lr; 1: movs r0, #2; pop {r4, pc}
        .h(0x100, 0xb510)
        .h(0x102, 0x2800)
        .h(0x104, 0xd104) // bne 0x110
        .bl(0x106, 0x10c)
        .h(0x10a, 0xbd10)
        .h(0x10c, 0x2001)
        .h(0x10e, 0x4770)
        .h(0x110, 0x2002)
        .h(0x112, 0xbd10);
    let d = a.run();
    assert!(!d.rec.far_jumps.contains(&(B + 0x106)));
    assert_eq!(d.funcs.get(&thumb(0x10c)), Some(&Evidence::Confirmed));
    assert!(d.code.contains_key(&(B + 0x10a)));
}

#[test]
fn code_copied_to_iwram_is_discovered_where_it_runs() {
    let mut a = Asm::new();
    // crt0: CpuSet 8 words from 0x300 to IWRAM, install the IRQ handler
    // at its start, then ldr r3, =main; bx r3.
    a.w(0x00, 0xe59f_0020) // ldr r0, [pc, #32] -> 0x28
        .w(0x04, 0xe59f_1020) // ldr r1, [pc, #32] -> 0x2c
        .w(0x08, 0xe59f_2020) // ldr r2, [pc, #32] -> 0x30
        .w(0x0c, 0xef0b_0000) // swi 0x0b (CpuSet)
        .w(0x10, 0xe59f_101c) // ldr r1, [pc, #28] -> 0x34
        .w(0x14, 0xe59f_001c) // ldr r0, [pc, #28] -> 0x38
        .w(0x18, 0xe581_0000) // str r0, [r1]
        .w(0x1c, 0xe59f_3018) // ldr r3, [pc, #24] -> 0x3c
        .w(0x20, 0xe12f_ff13) // bx r3
        .w(0x28, B + 0x300)
        .w(0x2c, 0x0300_0000)
        .w(0x30, 0x0400_0008)
        .w(0x34, 0x0300_7ffc)
        .w(0x38, 0x0300_0000)
        .w(0x3c, thumb(0x100))
        // main: push {lr}; ldr r3, =0x03000010; bl stub; pop {pc}
        .h(0x100, 0xb500)
        .h(0x102, 0x4b02) // ldr r3, [pc, #8] -> 0x10c
        .bl(0x104, 0x180)
        .h(0x108, 0xbd00)
        .h(0x10a, 0x46c0)
        .w(0x10c, 0x0300_0010)
        .h(0x180, 0x4718) // stub: bx r3
        // The copy: the IRQ handler (bx lr), a data word, and an ARM
        // function at +0x10: b 1f; 1: bx lr.
        .w(0x300, 0xe12f_ff1e)
        .w(0x304, 0xdead_beef)
        .w(0x310, 0xea00_0000)
        .w(0x318, 0xe12f_ff1e);
    let d = a.run();
    assert_eq!(
        d.ram_entries.iter().copied().collect::<Vec<_>>(),
        [0x0300_0000, 0x0300_0010]
    );
    // The word stored to the IRQ vector is the IRQ wrapper.
    assert_eq!(
        d.irq_handlers.iter().copied().collect::<Vec<_>>(),
        [0x0300_0000]
    );
    // ROM discovery is as it was: the stub isn't a function.
    assert!(!d.funcs.contains_key(&thumb(0x180)));
    let ov = overlays(&a.0, &d);
    assert_eq!(ov.len(), 1);
    let o = &ov[0];
    assert_eq!((o.src, o.dst, o.len), (B + 0x300, 0x0300_0000, 32));
    assert_eq!(o.rom_addr(0x0300_0018), B + 0x318);
    let funcs: Vec<u32> = o.disc.funcs.keys().copied().collect();
    assert_eq!(funcs, [0x0300_0000, 0x0300_0010]);
    let code: Vec<u32> = o.disc.code.keys().copied().collect();
    assert_eq!(code, [0x0300_0000, 0x0300_0010, 0x0300_0018]);
    // Where the ROM has them it is data, till someone says that it is code.
    let copied = d.copied_code();
    assert_eq!(copied, [B + 0x300, B + 0x310]);
    assert!(d.data.contains(&(B + 0x300, B + 0x320)), "{:x?}", d.data);
    let d = discover_with(a.0.clone(), &copied);
    for f in copied {
        assert_eq!(d.funcs.get(&f), Some(&Evidence::Confirmed), "{f:x}");
    }
    assert!(d.code.contains_key(&(B + 0x318)));
    assert!(!d.code.contains_key(&(B + 0x304)));
    assert!(d.copied_code().is_empty());
}

#[test]
fn pointer_scan_takes_m4a_command_routines() {
    let b = |at: u32, to: u32| 0xe000 | ((to as i32 - (at as i32 + 4)) >> 1) as u16 & 0x7ff;
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770) // main: bx lr
        // ply_*: mov r12, lr; bl helper; strb r3, [r1, #29]; bx r12.
        .h(0x300, 0x46f4)
        .bl(0x302, 0x380)
        .h(0x306, 0x774b)
        .h(0x308, 0x4760)
        // The same without the copy of lr: its `bx r12` returns nowhere.
        .h(0x320, 0x2000) // movs r0, #0
        .bl(0x322, 0x380)
        .h(0x326, 0x774b)
        .h(0x328, 0x4760)
        // A command that only branches into another (`ply_patt` into
        // `ply_goto`): movs r2, #0; b main.
        .h(0x340, 0x2200)
        .h(0x342, b(0x342, 0x100))
        .h(0x380, 0x2301) // helper: movs r3, #1
        .h(0x382, 0x4770) // bx lr
        // m4a's `MPlayJumpTable`, read only as its RAM copy.
        .w(0x400, thumb(0x100))
        .w(0x404, thumb(0x300))
        .w(0x408, thumb(0x340))
        .w(0x40c, thumb(0x320));
    let d = a.run();
    assert_eq!(d.funcs.get(&thumb(0x300)), Some(&Evidence::Scanned));
    assert_eq!(d.funcs.get(&thumb(0x340)), Some(&Evidence::Scanned));
    assert!(!d.funcs.contains_key(&thumb(0x320)));
}

#[test]
fn script_pointers_need_a_neighbour_and_a_function_boundary() {
    for offset in 1..=3 {
        let mut a = Asm::new();
        a.entry(0x100)
            .h(0x100, 0x4770) // bx lr
            .h(0x102, 0) // alignment
            .h(0x104, 0xb500) // push {lr}
            .h(0x106, 0xbd00) // pop {pc}
            .h(0x180, 0xb500)
            .h(0x182, 0xbd00)
            .w(0x400 + offset, thumb(0x104))
            .w(0x410 + offset, thumb(0x180));
        assert!(!a.run().funcs.contains_key(&thumb(0x104)));
        a.w(0x421, thumb(0x100));
        let d = a.run();
        assert_eq!(d.funcs.get(&thumb(0x104)), Some(&Evidence::Scanned));
        assert!(!d.funcs.contains_key(&thumb(0x180)));
    }
}

#[test]
fn a_script_pointer_into_thumb_padding_cannot_hide_an_aligned_callback() {
    for padding in [0, 0x46c0] {
        let mut a = Asm::new();
        a.entry(0x100)
            .h(0x100, 0x4770)
            .h(0x102, padding)
            .h(0x104, 0x4770)
            .w(0x401, thumb(0x100))
            .w(0x407, thumb(0x102))
            .w(0x440, thumb(0x104));
        let d = a.run();
        assert!(!d.funcs.contains_key(&thumb(0x102)));
        assert!(d.funcs.contains_key(&thumb(0x104)));
    }
}

#[test]
fn isolated_aligned_callback_after_a_pool_needs_no_prologue() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4800) // ldr r0, [pc]
        .h(0x102, 0x4770)
        .w(0x104, 42)
        .h(0x108, 0x4770)
        .w(0x400, thumb(0x108));
    assert_eq!(a.run().funcs.get(&thumb(0x108)), Some(&Evidence::Scanned));
}

#[test]
fn script_pointer_requires_valid_code_even_after_a_call() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770)
        .h(0x102, 0xb500)
        .bcond(0x104, 1, 0x10c)
        .bl(0x106, 0x100)
        .h(0x10a, 0x0800) // implausible shift by 32
        .h(0x10c, 0xbd00)
        .w(0x401, thumb(0x100))
        .w(0x407, thumb(0x102));
    assert!(!a.run().funcs.contains_key(&thumb(0x102)));
    a.h(0x10a, 0x2001);
    assert!(a.run().funcs.contains_key(&thumb(0x102)));
}

#[test]
fn a_script_can_name_the_function_after_an_unreached_helper() {
    let mut a = Asm::new();
    a.entry(0x100)
        .h(0x100, 0x4770)
        .h(0x102, 0)
        .h(0x104, 0x4800) // helper loads the word after its return
        .h(0x106, 0x4770)
        .w(0x108, 42)
        .h(0x10c, 0xb500)
        .bl(0x10e, 0x104)
        .h(0x112, 0xbd00)
        .w(0x400, thumb(0x102)) // would decode through the padding
        .w(0x451, thumb(0x100))
        .w(0x457, thumb(0x10c));
    let d = a.run();
    assert!(!d.funcs.contains_key(&thumb(0x102)));
    assert!(d.funcs.contains_key(&thumb(0x10c)));
    assert!(d.funcs.contains_key(&thumb(0x104)));
}

/// A branch no path takes is told from one into what was taken for data.
#[test]
fn a_branch_cut_short_is_recorded() {
    let run = |cmp: u16, literal: bool| {
        let mut a = Asm::new();
        a.entry(0x100)
            // main: ldr r1, [pc, #12] (x's word) or movs r1, #0; movs or ldrb r0
            .h(0x100, if literal { 0x4903 } else { 0x2100 })
            .h(0x102, cmp)
            .h(0x104, 0x2800) // cmp r0, #0
            .bcond(0x106, 0, 0x110) // beq x
            .h(0x108, 0x4770) // bx lr
            .h(0x110, 0x2001) // x: movs r0, #1
            .h(0x112, 0x4770); // bx lr
        a.run()
    };
    let x = thumb(0x110);
    // movs r0, #1: never equal to 0.
    let d = run(0x2001, false);
    assert!(d.never(x) && !d.cut.contains(&x));
    // ldrb r0, [r0]: it may be.
    let d = run(0x7800, false);
    assert!(d.code.contains_key(&(x & !1)) && !d.never(x));
    // The same, and x is a literal.
    let d = run(0x7800, true);
    assert!(!d.code.contains_key(&(x & !1)) && !d.never(x));
    assert!(d.cut.contains(&x));
    let d = run(0x2001, true);
    assert!(d.never(x));
}
