//! A small made-up game through the whole of it: made, built and run.

use super::{Asked, F, Host, RAM, Said, make, now, one, run, whole_of};
use crate::tests::{AT, bl, game};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A local that a callee writes, a table in a loop, a narrow result, a wait,
/// and a register read back.
const CODE: &[u16] = &[
    0xb510, // push {r4, lr}
    0xb082, // sub sp, #8
    0x0004, // movs r4, r0
    0x9400, // str r4, [sp]
    0x4668, // mov r0, sp
    0x2103, // movs r1, #3
    0xf000, 0xf80e, // bl sum
    0xf000, 0xf822, // bl ask
    0xf000, 0xf826, // bl copy
    0x4668, // mov r0, sp
    0xf000, 0xf817, // bl half
    0x9901, // ldr r1, [sp, #4]
    0x1808, // adds r0, r1, r0
    0xb002, // add sp, #8
    0xbc10, // pop {r4}
    0xbc02, // pop {r1}
    0x4708, // bx r1
    0x46c0, // .
    0xb530, // sum: push {r4, r5, lr}
    0x2200, // movs r2, #0
    0x2300, // movs r3, #0
    0x4c10, // ldr r4, =table
    0x428a, // cmp r2, r1
    0xda04, // bge end
    0x5ca5, // next: ldrb r5, [r4, r2]
    0x195b, // adds r3, r5
    0x3201, // adds r2, #1
    0x428a, // cmp r2, r1
    0xdbfa, // blt next
    0x6043, // end: str r3, [r0, #4]
    0xbc30, // pop {r4, r5}
    0xbc02, // pop {r1}
    0x4708, // bx r1
    0x46c0, // .
    0x8800, // half: ldrh r0, [r0]
    0x3001, // adds r0, #1
    0x0400, // lsls r0, #16
    0x1400, // asrs r0, #16
    0x4770, // bx lr
    0x46c0, // .
    0x4907, // ask: ldr r1, =0x03000010
    0x7808, // back: ldrb r0, [r1]
    0x2800, // cmp r0, #0
    0xd0fc, // beq back
    0x4770, // bx lr
    0x0000, // .
    0x4907, // copy: ldr r1, =0x040000d4
    0x6008, // str r0, [r1]
    0x2203, // movs r2, #3
    0x608a, // str r2, [r1, #8]
    0x688a, // ldr r2, [r1, #8]
    0x4770, // bx lr
    0x0000, 0x0000, // .
];
const DATA: &[u32] = &[
    0x0800_014c,
    0x0300_0010,
    0x0807_0605,
    0x0c0b_0a09,
    0x0400_00d4,
];
const SUM: u32 = 0x0800_00fc;
const HALF: u32 = 0x0800_011c;
const ASK: u32 = 0x0800_0128;
const COPY: u32 = 0x0800_0134;

/// The crates are built where the workspace's are, so that what doesn't
/// change is built once.
fn place() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.join("../../target/text-test")
}

fn verdicts(dir: &Path) -> BTreeMap<u32, String> {
    let to = dir.join("verdicts.txt");
    let asked = Asked {
        rom: &dir.join("rom.gba"),
        names: &dir.join("names"),
        facts: None,
        runs: 12,
        to: &to,
    };
    run(dir, Command::new(env!("CARGO")), "dev", &asked).unwrap();
    let said = std::fs::read_to_string(&to).unwrap();
    let line = |l: &str| {
        let (k, v) = l.split_once(' ').unwrap();
        let k = u32::from_str_radix(k.strip_prefix("0x").unwrap(), 16);
        (k.unwrap(), v.to_string())
    };
    said.lines().map(line).collect()
}

/// What is printed does what its tree does, and each of these misprints is
/// seen, in the function it is in and no other.
#[test]
fn a_misprint_differs() {
    let dir = place();
    std::fs::create_dir_all(dir.join("names")).unwrap();
    let mut g = game(CODE, DATA, "");
    std::fs::write(dir.join("rom.gba"), g.rom).unwrap();
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    make(&mut g, &ks, &dir).unwrap();
    let said = verdicts(&dir);
    assert_eq!(said.len(), 5, "{said:?}");
    assert!(said.values().all(|v| v.starts_with("same ")), "{said:?}");

    let code = dir.join("game/src/code/rom_08000000.rs");
    let was = std::fs::read_to_string(&code).unwrap();
    let mut t = was.clone();
    for (old, new) in [
        ("first(), 3, g)", "first(), 2, g)"),
        ("i += 1;", "i += 2;"),
        ("a0.i16(0)", "a0.u16(0)"),
        ("        g.idle()?;\n", ""),
        ("    REG_DMA3CNT.load(g);\n", ""),
    ] {
        assert_eq!(t.matches(old).count(), 1, "{old} in\n{was}");
        t = t.replace(old, new);
    }
    std::fs::write(&code, t).unwrap();
    let said = verdicts(&dir);
    for (k, why) in [
        (AT, "call 0 (0x80000fd) has"),
        (SUM, "its end finds"),
        (HALF, "returns"),
        (ASK, ""),
        (COPY, "doesn't use 0x40000dc"),
    ] {
        let v = &said[&k];
        assert!(v.starts_with(&format!("differs: {why}")), "{k:#x}: {v}");
    }
}

/// The function that is printed wrong, the misprint, and what is said.
type Wrong<'a> = (u32, (&'a str, &'a str), &'a str);

/// Loops without end, which only their calls and what they do with devices
/// show: a print that hangs before one, crashes, or does less isn't the same,
/// nor is one that comes back.
#[test]
fn a_loop_without_end_shows_what_it_does() {
    let code: &[u16] = &[
        0xb500, // push {lr}
        0x2801, // cmp r0, #1
        0xd003, // beq a
        0xdc04, // bgt b
        0xf000, 0xf808, // bl calls
        0x46c0, // .
        0xf000, 0xf80b, // a: bl looks
        0xf000, 0xf80f, // b: bl rests
        0xbc01, // pop {r0}
        0x4700, // bx r0
        0x46c0, // .
        0xb500, // calls: push {lr}
        0xf000, 0xf80b, // l: bl g
        0xf000, 0xf80d, // bl h
        0xe7fa, // b l
        0x2104, // looks: movs r1, #4
        0x0609, // lsls r1, #24
        0x1c1a, // l: adds r2, r3, #0
        0x88cb, // ldrh r3, [r1, #6]
        0xe7fc, // b l
        0x46c0, // .
        0xe7fe, // rests: b rests
        0x46c0, // .
        0x2003, // g: movs r0, #3
        0x0600, // lsls r0, #24
        0x6001, // str r1, [r0]
        0x4770, // bx lr
        0x4770, // h: bx lr
        0x46c0, // .
    ];
    let (calls, looks, rests) = (AT + 28, AT + 40, AT + 52);
    let dir = place().with_file_name("text-endless");
    std::fs::create_dir_all(dir.join("names")).unwrap();
    let mut g = game(code, &[], "");
    std::fs::write(dir.join("rom.gba"), g.rom).unwrap();
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    make(&mut g, &ks, &dir).unwrap();
    let said = verdicts(&dir);
    assert_eq!(said.len(), 6, "{said:?}");
    assert!(said.values().all(|v| v.starts_with("same ")), "{said:?}");
    assert!(said[&calls].contains("of them till the tree was stopped"));

    let at = dir.join("game/src/code/rom_08000000.rs");
    let was = std::fs::read_to_string(&at).unwrap();
    let l = "loop { crate::heard::tick();";
    let hangs = format!("loop {{ crate::heard::tick(); }}\n{l}");
    let (crashes, ends) = (format!("unreachable!(); {l}"), format!("{l} break;"));
    let late = format!("let mut n = 0;\n{l} n += 1; if n > 150_000 {{ break; }}");
    let read = "REG_VCOUNT.load(g);";
    let first: [Wrong; 3] = [
        (calls, (l, &hangs), "stays in a loop"),
        (looks, (l, &ends), "doesn't use 0x4000006"),
        (rests, (l, &ends), "comes back where the tree"),
    ];
    let then: [Wrong; 2] = [
        (calls, (l, &crashes), "makes 0 calls"),
        (looks, (l, &late), "goes on, and the tree stays"),
    ];
    let last: [Wrong; 1] = [(looks, (read, ""), "doesn't use 0x4000006")];
    for all in [&first[..], &then, &last] {
        let mut t = was.clone();
        for (k, (old, new), _) in all {
            let from = t.find(&format!("fn t_f_{k:08x}(")).unwrap();
            let to = from + t[from..].find(old).expect(old);
            t.replace_range(to..to + old.len(), new);
        }
        std::fs::write(&at, t).unwrap();
        let said = verdicts(&dir);
        for (k, (_, new), why) in all {
            let v = &said[k];
            assert!(v.starts_with(&format!("differs: {why}")), "{new}: {v}");
        }
    }
}

/// Registers and flags that C has no place for are handed on in the print as
/// they are in the tree.
#[test]
fn what_c_has_no_place_for_is_printed() {
    let (add, two, high) = (bl(2, 16), bl(4, 18), bl(7, 22));
    let code = [
        0xb510, // push {r4, lr}
        0x2405, // movs r4, #5
        add[0], add[1], //
        two[0], two[1], //
        0x18d0, // adds r0, r2, r3
        high[0], high[1], //
        0xd201,  // bcs x
        0x2001,  // movs r0, #1
        0xe000,  // b y
        0x2002,  // x: movs r0, #2
        0xbc10,  // y: pop {r4}
        0xbc02,  // pop {r1}
        0x4708,  // bx r1
        0x1900,  // add: adds r0, r0, r4
        0x4770,  // bx lr
        0x1c42,  // two: adds r2, r0, #1
        0x1c83,  // adds r3, r0, #2
        0x4770,  // bx lr
        0x46c0,  // .
        0x2809,  // high: cmp r0, #9
        0x4770,  // bx lr
    ];
    let dir = place().with_file_name("text-odd");
    std::fs::create_dir_all(dir.join("names")).unwrap();
    let mut g = game(&code, &[], "");
    std::fs::write(dir.join("rom.gba"), g.rom).unwrap();
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    make(&mut g, &ks, &dir).unwrap();
    let said = verdicts(&dir);
    assert_eq!(said.len(), 4, "{said:?}");
    assert!(said.values().all(|v| v.starts_with("same ")), "{said:?}");
    let at = dir.join("game/src/code/rom_08000000.rs");
    let mut t = std::fs::read_to_string(&at).unwrap();
    for l in ["r0, r4; out: r0", "r0; out: r2, r3", "r0; out: flag_c"] {
        assert_eq!(
            t.matches(&format!("// in: {l}\n")).count(),
            1,
            "{l} in\n{t}"
        );
    }
    for (old, new) in [(", 5)", ", 6)"), ("a0 + 2)", "a0 + 3)"), ("> 8", "<= 8")] {
        assert_eq!(t.matches(old).count(), 1, "{old} in\n{t}");
        t = t.replace(old, new);
    }
    std::fs::write(&at, t).unwrap();
    let said = verdicts(&dir);
    for (k, why) in [(AT, "call 0"), (AT + 36, "returns"), (AT + 44, "returns")] {
        let v = &said[&k];
        assert!(v.starts_with(&format!("differs: {why}")), "{k:#x}: {v}");
    }
    // Who calls one that isn't printed does so by its registers: what it
    // passes in them and what it makes of theirs is compared too.
    let mut g = game(&code, &[], "");
    make(&mut g, &[AT | 1], &dir).unwrap();
    let externs = std::fs::read_to_string(dir.join("game/src/externs.rs")).unwrap();
    assert_eq!(externs.matches("call_with(").count(), 3, "{externs}");
    let said = verdicts(&dir);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[&AT].starts_with("same "), "{said:?}");
    let t = std::fs::read_to_string(&at).unwrap();
    for (old, new, why) in [
        ("a0, 5,", "a0, 6,", "call 0"),
        (".0 + ", ".0 - ", "call 2"),
        ("g) != 0", "g) == 0", "returns"),
    ] {
        assert_eq!(t.matches(old).count(), 1, "{old} in\n{t}");
        std::fs::write(&at, t.replace(old, new)).unwrap();
        let v = &verdicts(&dir)[&AT];
        assert!(v.starts_with(&format!("differs: {why}")), "{old}: {v}");
    }
}

/// A start-up of two stacks, a handler that calls in another mode and one that
/// holds interrupts back, its status asked for where it is set, do with the
/// CPU what their trees do, and what they do with it is looked at.
#[test]
fn modes_are_printed() {
    let arm = |all: &[u32]| -> Vec<u16> {
        let all = all.iter().flat_map(|w| [*w as u16, (*w >> 16) as u16]);
        [0x4778, 0x46c0].into_iter().chain(all).collect() // bx pc; nop
    };
    let handler = arm(&[
        0xe14f_0000, // mrs r0, spsr
        0xe92d_4001, // push {r0, lr}
        0xe321_f01f, // msr cpsr_c, #0x1f
        0xe92d_4000, // push {lr}
        0xe3a0_0007, // mov r0, #7
        0xeb00_0004, // bl f
        0xe8bd_4000, // pop {lr}
        0xe321_f092, // msr cpsr_c, #0x92
        0xe8bd_4001, // pop {r0, lr}
        0xe169_f000, // msr spsr_fc, r0
        0xe12f_ff1e, // bx lr
        0xe3a0_1403, // f: mov r1, #0x03000000
        0xe581_0000, // str r0, [r1]
        0xe12f_ff1e, // bx lr
    ]);
    let start = arm(&[
        0xe321_f0d3, // msr cpsr_c, #0xd3
        0xe3a0_db19, // mov sp, #0x6400
        0xe321_f01f, // msr cpsr_c, #0x1f
        0xe3a0_db17, // mov sp, #0x5c00
        0xeaff_fffe, // b to itself
    ]);
    let holds = arm(&[
        0xe150_0001, // cmp r0, r1
        0xe10f_2000, // mrs r2, cpsr
        0xe382_2080, // orr r2, r2, #0x80
        0xe129_f002, // msr cpsr_fc, r2
        0xe12f_ff1e, // bx lr
    ]);
    let second = 10 + handler.len();
    let third = second + start.len();
    let calls = [bl(1, third as i32), bl(3, 10), bl(5, second as i32)].concat();
    // push {lr}; bl holds; bl handler; bl start; pop {r0}; bx r0; nop
    let code = [&[0xb500], &calls[..], &[0xbc01, 0x4700, 0x46c0]].concat();
    let code = [&code[..], &handler, &start, &holds].concat();
    let dir = place().with_file_name("text-modes");
    std::fs::create_dir_all(dir.join("names")).unwrap();
    let mut g = game(&code, &[], "");
    std::fs::write(dir.join("rom.gba"), g.rom).unwrap();
    let at = [10, second, third].map(|i| AT + 4 + 2 * i as u32);
    make(&mut g, &at, &dir).unwrap();
    let said = verdicts(&dir);
    assert_eq!(said.len(), 3);
    assert!(said.values().all(|v| v.starts_with("same ")), "{said:?}");
    let to = dir.join("game/src/code/rom_08000000.rs");
    let was = std::fs::read_to_string(&to).unwrap();
    assert!(was.contains("set_cpsr(cpsr(g) | "), "{was}");
    for (k, old, new, why) in [
        (at[0], "g.sp = v2 - 4", "g.sp = v2 - 8", "call 1"),
        (at[0], "set_cpsr(0x92, g)", "set_cpsr(0x12, g)", "call 2"),
        (at[0], "set_spsr(v1, g)", "set_spsr(5, g)", "leaves the CPU"),
        (at[1], "g.sp = 0x5c00", "g.sp = 0x5800", "call 2"),
    ] {
        assert_eq!(was.matches(old).count(), 1, "{old} in\n{was}");
        std::fs::write(&to, was.replace(old, new)).unwrap();
        let v = &verdicts(&dir)[&k];
        assert!(v.starts_with(&format!("differs: {why}")), "{new}: {v}");
    }
}

/// A program that has only its stack pointer.
struct Bare;

impl Host for Bare {
    type Console = u32;
    type Exit = ();
    fn new(_: *mut [u8; RAM], sp: u32) -> u32 {
        sp
    }
    fn sp(g: &mut u32) -> &mut u32 {
        g
    }
}

/// A print that goes on where the tree's run has long ended is wrong, and so
/// is one that was wrong before its work ran out.
#[test]
fn a_print_that_goes_on_and_on_differs() {
    fn tire() {
        // SAFETY: as in `Now::get`.
        let m = unsafe { &mut *now().mem };
        m.work = m.most;
    }
    // adds r0, #5; bx lr
    let g = game(&[0x3005, 0x4770], &[], "");
    let w = whole_of(&g);
    let said = |f: F<Bare>| {
        let (mut m, mut ram) = (crate::mem::Mem::new(g.rom), Box::new([0; RAM]));
        one::<Bare>((&g, &w), AT | 1, f, 12, &mut m, &mut ram)
    };
    let right = said(|a, _| Ok(vec![a[0].wrapping_add(5)]));
    assert!(matches!(right, Said::Same(6.., 0, _)), "{right:?}");
    assert!(matches!(said(|a, _| Ok(vec![a[0]])), Said::Differs(_)));
    let on = said(|a, _| {
        tire();
        Ok(vec![a[0].wrapping_add(5)])
    });
    assert!(
        matches!(&on, Said::Differs(w) if w.contains("twice the work")),
        "{on:?}"
    );
    // Nor may it stay in a loop where the tree comes back, whatever it takes.
    let stays = said(|_, _| {
        loop {
            crate::text::tick();
        }
    });
    assert!(
        matches!(&stays, Said::Differs(w) if w.contains("Steps where the tree goes on")),
        "{stays:?}"
    );
    let wrong = said(|a, _| {
        tire();
        Ok(vec![a[0]])
    });
    assert!(
        matches!(&wrong, Said::Differs(w) if w.contains("returns")),
        "{wrong:?}"
    );
}

/// Where the tree was stopped in a long loop, the print is stopped after more
/// rounds of it: that it did more work says nothing.
#[test]
fn a_print_may_go_further_in_a_loop_that_was_cut() {
    // push {r4, lr}; r4 = r0; bl g; movs r1, #0x40; lsls r1, #12;
    // l: str r1, [r4]; subs r1, #1; bne l; pop {r4}; pop {r0}; bx r0; g: bx lr
    let code = [
        0xb510, 0x1c04, 0xf000, 0xf808, 0x2140, 0x0309, 0x6021, 0x3901, 0xd1fc, 0xbc10, 0xbc01,
        0x4700, 0x4770,
    ];
    let g = game(&code, &[], "");
    let w = whole_of(&g);
    let (mut m, mut ram) = (crate::mem::Mem::new(g.rom), Box::new([0; RAM]));
    let on: F<Bare> = |_, _| {
        crate::text::hook((AT + 24) | 1, &[]);
        // SAFETY: as in `Now::get`.
        let m = unsafe { &mut *now().mem };
        m.work = m.most;
        loop {
            crate::text::tick();
        }
    };
    let said = one::<Bare>((&g, &w), AT | 1, on, 2, &mut m, &mut ram);
    // Nor is anything seen past there.
    assert!(matches!(said, Said::Same(n, of, _) if n == of), "{said:?}");
}

/// In a loop without end the print does nothing that the tree doesn't, however
/// late it starts to.
#[test]
fn a_print_that_does_more_in_an_endless_loop_differs() {
    // movs r1, #4; lsls r1, #24; l: adds r2, r3, #0; ldrh r3, [r1, #6]; b l
    let g = game(&[0x2104, 0x0609, 0x1c1a, 0x88cb, 0xe7fc], &[], "");
    let w = whole_of(&g);
    let said = |f: F<Bare>| {
        let (mut m, mut ram) = (crate::mem::Mem::new(g.rom), Box::new([0; RAM]));
        one::<Bare>((&g, &w), AT | 1, f, 2, &mut m, &mut ram)
    };
    let right: F<Bare> = |_, _| loop {
        crate::text::tick();
        crate::text::load(0x0400_0006, 2);
    };
    let said_right = said(right);
    assert!(matches!(said_right, Said::Same(_, 0, _)), "{said_right:?}");
    let more: F<Bare> = |_, _| {
        let mut n = 0;
        loop {
            n += 1;
            crate::text::tick();
            crate::text::load(0x0400_0006, 2);
            if n > 150_000 {
                crate::text::store(0x0400_0004, 2, 8);
            }
        }
    };
    let said_more = said(more);
    assert!(
        matches!(&said_more, Said::Differs(w) if w.contains("uses 0x4000004")),
        "{said_more:?}"
    );
}

/// An address that is only worked out is the print's as it is the tree's,
/// however far off: no run with one is left out.
#[test]
fn an_address_far_off_is_compared() {
    // lsls r1, #2; adds r0, #8; adds r0, r1; bx lr
    let code = [0x0089, 0x3008, 0x1840, 0x4770];
    let facts = format!(
        "[function.{AT:#010x}]\nparam.0.type = {{ is = \"struct Who *\", by = \"person\" }}\n\
         [struct.Who]\nsize = {{ is = 24, by = \"person\" }}\n\
         field.8.type = {{ is = \"u32[3]\", by = \"person\" }}\n\
         field.8.name = {{ is = \"list\", by = \"person\" }}\n"
    );
    let mut g = game(&code, &[], &facts);
    let (mut m, mut ram) = (crate::mem::Mem::new(g.rom), Box::new([0; RAM]));
    let w = whole_of(&g);
    let f: F<Bare> = |a, _| {
        let off = a[1].wrapping_mul(4).wrapping_add(8);
        Ok(vec![a[0].wrapping_add(off)])
    };
    let said = one::<Bare>((&g, &w), AT | 1, f, 12, &mut m, &mut ram);
    assert!(
        matches!(&said, Said::Same(1.., 0, out) if out.is_empty()),
        "{said:?}"
    );
    let c = crate::whole::whole(&mut g, &[AT | 1], Path::new("guest")).unwrap();
    assert!(c.files.values().any(|t| t.contains("ptr!(a0.list[a1])")));
}
