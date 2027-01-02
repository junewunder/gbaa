//! Small made-up functions through every level: checked beside the ARM
//! interpreter, and read as they print.

use crate::check::{Level, Said, Verdict};
use crate::expr::to;
use crate::facts::{
    By, Spot,
    file::{Doc, read_type},
};
use crate::game::Game;
use crate::lift::{lift, text};
use crate::mem::Mem;
use crate::print::Text;
use crate::tree::{Callee, K, Place, Root, S, Step, T, X, int, unused};
use crate::value::Bin;
use crate::views::{all, check_tree};
use codegen::names::sha1_hex;
use codegen::types::Ty;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) const AT: u32 = 0x0800_00d0;

/// A ROM that starts the Thumb function `code`, then has `data`, and what
/// a facts file says of it.
pub(crate) fn game(code: &[u16], data: &[u32], facts: &str) -> Game {
    let mut g = unsettled(code, data, facts);
    g.settle();
    g
}

fn unsettled(code: &[u16], data: &[u32], facts: &str) -> Game {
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
    let sha = sha1_hex(&rom);
    let mut doc = Doc::default();
    if !facts.is_empty() {
        let head = format!("[facts]\nformat = 1\nrom_sha1 = \"{sha}\"\n");
        doc.add("a.toml", &(head + facts), &sha);
    }
    let g = Game::of(rom, vec![], doc).unwrap();
    assert_eq!(g.wrong, [""; 0]);
    g
}

/// How it prints, once it has been seen to do what its code does.
fn read(code: &[u16], data: &[u32], facts: &str) -> String {
    read_all(code, data, facts).text
}

fn read_all(code: &[u16], data: &[u32], facts: &str) -> Text {
    checked(&game(code, data, facts))
}

fn checked(g: &Game) -> Text {
    let k = AT | 1;
    let said = all(g, &[k], Level::Tree, 40);
    let t = text(g, &lift(g, k).unwrap());
    // Called through a pointer, what it leaves in r0 could be a result. And a
    // field may be read whole, or twice, where it is none of a device.
    let fine = |t: &String| t.ends_with("returns nothing") || t.ends_with(", in memory");
    let agrees = match &said[0].1 {
        Said::Agrees(_) => true,
        Said::AgreesIf(v) => v.trusts.iter().all(fine),
        _ => false,
    };
    assert!(agrees, "{said:?}\n{}", t.text);
    t
}

/// A count read as signed after it is stored: one `i16`, no casts. The
/// pointer it is under is read again for each use, as C has it.
#[test]
fn a_counter_is_one_signed_variable() {
    let t = read(
        &[
            0x4806, // ldr r0, =0x03000010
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
            0x2000, // end: mov r0, #0
            0x4770, // bx lr
            0x46c0, // nop
        ],
        &[0x0300_0010],
        "",
    );
    assert!(!t.contains(" as "), "{t}");
    assert!(
        t.contains(": i16 = v1.i16(0x3c).load(g) + 1; // 0x080000dc-r0"),
        "{t}"
    );
    assert!(t.contains(" <= 1 {"), "{t}");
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
        "",
    );
    assert_eq!(t.matches("\n    loop {").count(), 2, "{t}");
}

/// Each kind of fact that can't be seen in the types shows as a word.
#[test]
fn every_word_of_the_facts_shows() {
    let Text { text: t, uses, .. } = read_all(
        &[
            0x7941, // ldrb r1, [r0, #5]
            0x2902, // cmp r1, #2
            0xd106, // bne end
            0x2100, // mov r1, #0
            0x7141, // strb r1, [r0, #5]
            0x8901, // ldrh r1, [r0, #8]
            0x8141, // strh r1, [r0, #10]
            0x4a02, // ldr r2, =0x03000010
            0x2103, // mov r1, #3
            0x6011, // str r1, [r2]
            0x4770, // end: bx lr
        ],
        &[0x0300_0010],
        r#"
[function.0x080000d0]
name = { is = "stop_dying", by = "agents", sure = 40, why = "x" }
about = { is = "Lets an actor live on.", by = "agents", sure = 80, why = "x" }
module = { is = "actor.c", by = "agents", sure = 80, why = "x" }
param.0.type = { is = "struct S_1 *", by = "agents", sure = 80, why = "x" }
param.0.name = { is = "whom", by = "agents", sure = 30, why = "x" }
[global.0x03000010]
name = { is = "lives", by = "agents", sure = 30, why = "x" }
about = { is = "Tries left.", by = "agents", sure = 80, why = "x" }
[struct.S_1]
name = { is = "Actor", by = "agents", sure = 80, why = "x" }
about = { is = "Who acts.", by = "agents", sure = 80, why = "x" }
size = { is = 12, by = "agents", sure = 80, why = "x" }
field.5.type = { is = "enum E_1", by = "agents", sure = 80, why = "x" }
field.5.name = { is = "state", by = "agents", sure = 80, why = "x" }
field.5.about = { is = "What it does.", by = "agents", sure = 80, why = "x" }
field.8.type = { is = "not known", by = "agents", sure = 80, why = "x" }
field.8.name = { is = "timer", by = "agents", sure = 80, why = "x" }
field.10.type = { is = "u16", by = "agents", sure = 80, why = "x" }
field.10.name = { is = "before", by = "agents", sure = 20, why = "x" }
[enum.E_1]
type = { is = "u8", by = "agents", sure = 80, why = "x" }
value.0.name = { is = "IDLE", by = "agents", sure = 80, why = "x" }
value.2.name = { is = "DYING", by = "agents", sure = 30, why = "x" }
"#,
    );
    for word in [
        "// in actor.c\n",
        "/// Lets an actor live on.\npub fn f_080000d0(",
        "f_080000d0: stop_dying?",
        "a0: whom?",
        ": Ptr<Actor>, g: &mut Game)",
        "g[a0].state != 2 { // 2: DYING?\n",
        "g[a0].state = IDLE;\n",
        "g[a0.u16(8)]; // Actor.8: timer; Actor.fa: before?\n",
        "g[D_03000010] = 3; // D_03000010: lives?\n",
    ] {
        assert!(t.contains(word), "no {word:?} in\n{t}");
    }
    // These aren't this function's alone: said once for all that are shown.
    let want = [
        "Actor.state: What it does.",
        "Actor: Who acts.",
        "D_03000010: Tries left.",
    ];
    assert!(uses.iter().eq(want), "{uses:?}");
}

/// A local's name that nobody is sure of is a remark too, one they are sure
/// of is its name.
#[test]
fn a_locals_name_shows_by_how_sure_it_is() {
    let code = [
        0x8801, // ldrh r1, [r0]
        0x3101, // add r1, #1
        0x8001, // strh r1, [r0]
        0x8041, // strh r1, [r0, #2]
        0x4770, // bx lr
    ];
    for (sure, want) in [(59, "// 0x080000d2-r1, count?"), (60, "let count: ")] {
        let t = read(
            &code,
            &[],
            &format!(
                "[function.0x080000d0]\nlocal.0x080000d2-r1.name = \
                 {{ is = \"count\", by = \"agents\", sure = {sure}, why = \"x\" }}\n"
            ),
        );
        assert!(t.contains(want), "no {want:?} in\n{t}");
    }
}

/// What reads a counter's old value is printed before its step, whichever
/// the code does first.
#[test]
fn a_counters_old_value_is_read_before_its_step() {
    let t = read(
        &[
            0xb510, // push {r4, lr}
            0x2200, // movs r2, #0
            0x1c03, // adds r3, r0, #0
            0x2900, // cmp r1, #0
            0xd008, // beq end
            0x00d3, // lsls r3, r2, #3
            0x181b, // adds r3, r3, r0
            0x3308, // adds r3, #8
            0x3201, // adds r2, #1
            0x4291, // cmp r1, r2
            0xdd02, // ble end
            0x881c, // ldrh r4, [r3]
            0x2c07, // cmp r4, #7
            0xd1f6, // bne back
            0x885b, // ldrh r3, [r3, #2]
            0x8003, // strh r3, [r0]
            0xbc10, // pop {r4}
            0xbc02, // pop {r1}
            0x4708, // bx r1
        ],
        &[],
        "",
    );
    let (old, step) = (t.find(" << 3) ").or(t.find(" * 8")), t.find(" += 1;"));
    assert!(old.is_some() && old < step, "{t}");
}

/// A sum of shifts: the shift is by the counter before its step, which the
/// code does after it.
#[test]
fn a_shift_by_a_counter_is_before_its_step() {
    let g = game(
        &[
            0xb500, // push {lr}
            0xf000, 0xf807, // bl sum
            0x4902, // ldr r1, =0x02000020
            0x6008, // str r0, [r1]
            0xbc01, // pop {r0}
            0x4700, // bx r0
            0x0000, 0x0020, 0x0200, // the pool
            0x0740, // sum: lsl r0, #29
            0x0f40, // lsr r0, #29
            0x2200, // mov r2, #0
            0x2100, // mov r1, #0
            0x2301, // back: mov r3, #1
            0x408b, // lsl r3, r1
            0x18d2, // add r2, r3
            0x3101, // add r1, #1
            0x4281, // cmp r1, r0
            0xdbf9, // blt back
            0x1c10, // mov r0, r2
            0x4770, // bx lr
        ],
        &[],
        "",
    );
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    assert_eq!(ks.len(), 2);
    for (k, said) in all(&g, &ks, Level::Tree, 40) {
        let t = text(&g, &lift(&g, k).unwrap()).text;
        assert!(matches!(said, Said::Agrees(_)), "{said:?}\n{t}");
        if let Some(shift) = t.find("shl(1u32, i)") {
            assert!(shift < t.find("i += 1").unwrap(), "{t}");
        } else {
            assert_ne!(k, ks[1], "{t}");
        }
    }
}

/// Three words stored, one of them in a global.
/// `[]` alone has no type: `serde_json`, which `kept-results` brings, compares
/// numbers with its own values too.
const NONE: [u32; 0] = [];

const NAMES: &[u16] = &[
    0x6001, // str r1, [r0]
    0x6042, // str r2, [r0, #4]
    0x4b01, // ldr r3, =0x03000010
    0x6018, // str r0, [r3]
    0x4770, // bx lr
    0x0000,
];
const NAMES_FACTS: &str = r#"
[function.0x080000d0]
param.0.name = { is = "state", by = "person" }
param.1.name = { is = "x", by = "person" }
param.2.name = { is = "x", by = "person" }
[global.0x03000010]
type = { is = "u32", by = "person" }
name = { is = "state", by = "person" }
"#;

/// A parameter named as another or as a global gives way, and says what it
/// was named.
#[test]
fn no_two_things_print_alike() {
    let got = read_all(NAMES, &[0x0300_0010], NAMES_FACTS);
    for word in [
        "(state2: u32, x: u32, x2: u32, g: &mut Game) -> u32 { // state2: state; x2: x\n",
        "state2.u32(0).store(x, g);",
        "state2.u32(4).store(x2, g);",
        "g[state] = state2;",
    ] {
        assert!(got.text.contains(word), "no {word:?} in\n{}", got.text);
    }
    assert!(got.faults.is_empty(), "{:?}", got.faults);
}

/// A global where ARM code starts has its own name, not the code's: an ARM
/// function's key is its bare address.
#[test]
fn a_global_where_code_starts_has_its_own_name() {
    let sure = "by = \"agents\", sure = 90, why = \"w\" }";
    let facts = format!(
        "[function.0x080000c0]\nname = {{ is = \"boot\", {sure}\n\
         [global.0x080000c0]\nname = {{ is = \"table\", {sure}\n\
         type = {{ is = \"u32 [4]\", {sure}\n"
    );
    let code = [
        0x4802, // ldr r0, =0x080000c0
        0x0089, // lsl r1, #2
        0x5840, // ldr r0, [r0, r1]
        0x6010, // str r0, [r2]
        0x4770, // bx lr
        0x0000,
    ];
    let got = read_all(&code, &[0x0800_00c0], &facts);
    assert!(got.text.contains("= table[a1]"), "{}", got.text);
}

/// Two that can't give way are told of.
#[test]
fn two_of_one_name_are_seen() {
    let mut g = game(NAMES, &[0x0300_0010], NAMES_FACTS);
    g.sigs.get_mut(&(AT | 1)).unwrap().name = "state".into();
    let got = text(&g, &lift(&g, AT | 1).unwrap());
    assert_eq!(got.faults.len(), 1, "{:?}\n{}", got.faults, got.text);
}

/// A type the code can't hold isn't dropped in silence.
#[test]
fn a_locals_type_that_cannot_be_is_told() {
    let code = [
        0x6801, // ldr r1, [r0]
        0x3101, // add r1, #1
        0x6001, // str r1, [r0]
        0x6041, // str r1, [r0, #4]
        0x4770, // bx lr
    ];
    for (c, none) in [("u8", false), ("s32", true)] {
        let facts = format!(
            "[function.0x080000d0]\nlocal.0x080000d2-r1.type = \
             {{ is = \"{c}\", by = \"person\" }}\n"
        );
        let g = game(&code, &[], &facts);
        let l = lift(&g, AT | 1).unwrap();
        let said = unused(&g, &l);
        assert_eq!(
            said.is_empty(),
            none,
            "{c}: {said:?}\n{}",
            text(&g, &l).text
        );
    }
}

/// A variable one path never sets says so there, and isn't 0.
#[test]
fn what_nothing_sets_is_not_zero() {
    let t = read(
        &[
            0xb082, // sub sp, #8
            0x2900, // cmp r1, #0
            0xd001, // beq on
            0x6802, // ldr r2, [r0]
            0x9200, // str r2, [sp]
            0x6842, // on: ldr r2, [r0, #4]
            0x3201, // add r2, #1
            0x6042, // str r2, [r0, #4]
            0x2900, // cmp r1, #0
            0xd001, // beq end
            0x9b00, // ldr r3, [sp]
            0x6083, // str r3, [r0, #8]
            0xb002, // end: add sp, #8
            0x4770, // bx lr
        ],
        &[],
        "",
    );
    assert!(t.contains(": u32 = uninit();"), "{t}");
}

/// A byte read through a pointer to halves is read as one byte: the pointer
/// may be odd.
#[test]
fn a_byte_is_read_where_it_is() {
    let t = read(
        &[
            0x7801, // ldrb r1, [r0]
            0x7882, // ldrb r2, [r0, #2]
            0x1889, // add r1, r1, r2
            0x7101, // strb r1, [r0, #4]
            0x4770, // bx lr
        ],
        &[],
        "[function.0x080000d0]\nparam.0.type = { is = \"u16 *\", by = \"person\" }\n",
    );
    assert!(t.contains("a0.u8(0).load(g) + a0.u8(2).load(g)"), "{t}");
}

/// An end the compiler shared is where each of its users has it, and no
/// jump out of a block is left.
#[test]
fn a_shared_end_is_written_out() {
    let t = read(
        &[
            0x6801, // ldr r1, [r0]
            0x2900, // cmp r1, #0
            0xdb04, // blt low
            0x2905, // cmp r1, #5
            0xdc04, // bgt high
            0x2201, // mov r2, #1
            0x6042, // str r2, [r0, #4]
            0xe003, // b end
            0x2207, // low: mov r2, #7
            0xe000, // b put
            0x2209, // high: mov r2, #9
            0x6082, // put: str r2, [r0, #8]
            0x68c1, // end: ldr r1, [r0, #12]
            0x3101, // add r1, #1
            0x60c1, // str r1, [r0, #12]
            0x6103, // str r3, [r0, #16]
            0x4770, // bx lr
        ],
        &[],
        "",
    );
    assert!(!t.contains("'l1"), "{t}");
    assert!(
        t.contains("a0.u32(8).store(7, g);") && t.contains("a0.u32(8).store(9, g);"),
        "{t}"
    );
}

/// Tests that load what they look at are one condition.
#[test]
fn tests_that_load_are_joined() {
    let t = read(
        &[
            0x7801, // ldrb r1, [r0]
            0x2900, // cmp r1, #0
            0xd003, // beq end
            0x7841, // ldrb r1, [r0, #1]
            0x2907, // cmp r1, #7
            0xd000, // beq end
            0x7082, // strb r2, [r0, #2]
            0x4770, // end: bx lr
        ],
        &[],
        "",
    );
    assert_eq!(t.matches("if ").count(), 1, "{t}");
}

/// What is read before a call is not printed after it: the call may change
/// it. Here it does.
#[test]
fn a_load_stays_before_a_call() {
    let g = game(
        &[
            0xb500, // push {lr}
            0xf000, 0xf804, // bl q
            0x4913, // ldr r1, =0x02000020
            0x6008, // str r0, [r1]
            0xbc01, // pop {r0}
            0x4700, // bx r0
            0xb530, // q: push {r4, r5, lr}
            0x2800, // cmp r0, #0
            0xd002, // beq other
            0x790c, // ldrb r4, [r1, #4]
            0x794d, // ldrb r5, [r1, #5]
            0xe001, // b both
            0x794c, // ldrb r4, [r1, #5]
            0x790d, // ldrb r5, [r1, #4]
            0x1c08, // adds r0, r1, #0
            0xf000, 0xf812, // bl g
            0x2800, // cmp r0, #0
            0xd10b, // bne no
            0x1c20, // adds r0, r4, #0
            0xf000, 0xf80d, // bl g
            0x2800, // cmp r0, #0
            0xd106, // bne no
            0x1c28, // adds r0, r5, #0
            0xf000, 0xf808, // bl g
            0x2800, // cmp r0, #0
            0xd101, // bne no
            0x2001, // movs r0, #1
            0xe000, // b end
            0x2000, // movs r0, #0
            0xbc30, // pop {r4, r5}
            0xbc02, // pop {r1}
            0x4708, // bx r1
            0x4903, // g: ldr r1, =0x02000010
            0x7108, // strb r0, [r1, #4]
            0x7148, // strb r0, [r1, #5]
            0x6808, // ldr r0, [r1]
            0x4770, // bx lr
            0x0000, 0x0020, 0x0200, 0x0010, 0x0200, // the pool
        ],
        &[],
        "",
    );
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    assert_eq!(ks.len(), 3);
    for (k, said) in all(&g, &ks, Level::Tree, 40) {
        let t = text(&g, &lift(&g, k).unwrap()).text;
        assert!(matches!(said, Said::Agrees(_)), "{said:?}\n{t}");
        // Made-up runs seldom change just these two bytes: by eye as well.
        if let Some(load) = t.rfind(".u8(") {
            let call = t.find("f_08000118(").unwrap();
            assert!(load < call, "{t}");
        }
    }
}

/// Functions that touch memory in every way the print has a word for.
const WAYS: &[u16] = &[
    0xb510, 0x4c0b, 0x1c20, 0xf000, 0xf815, 0x6220, 0x1c20, 0x2103, 0xf000, 0xf81e, 0x2004, 0xf000,
    0xf82a, 0x6260, 0xf000, 0xf839, 0x62a0, 0xf000, 0xf84b, 0x62e0, 0xbc10, 0xbc01, 0x4700, 0x0000,
    0x0100, 0x0200, 0x6901, 0x8f8a, 0x3201, 0x878a, 0x0412, 0x1412, 0x2a05, 0xdd03, 0x2200, 0x878a,
    0x2001, 0x4770, 0x2000, 0x4770, 0x2304, 0x5ec2, 0x1a52, 0x8082, 0x2a00, 0xdc07, 0x2202, 0x7182,
    0x6881, 0x2900, 0xd002, 0x718a, 0x2200, 0x6082, 0x4770, 0xb510, 0x1c04, 0x2100, 0x2200, 0x42a1,
    0xda07, 0x4b16, 0x0088, 0x18c0, 0x8840, 0x1812, 0x3101, 0x42a1, 0xdbf8, 0x1c10, 0xbc10, 0xbc02,
    0x4708, 0xb500, 0xb082, 0x2007, 0x9000, 0x2009, 0x9001, 0x4668, 0xf000, 0xf807, 0x9800, 0x9901,
    0x0209, 0x4308, 0xb002, 0xbc02, 0x4708, 0x6801, 0x6842, 0x6002, 0x6041, 0x4770, 0xb500, 0x4906,
    0x4806, 0x6048, 0x6849, 0x2002, 0xf000, 0xf802, 0xbc02, 0x4708, 0x4708, 0x0000, 0x01b0, 0x0800,
    0x0200, 0x0200, 0x013f, 0x0800, 0x0001, 0x000a, 0x0002, 0x0014, 0x0003, 0x001e, 0x0004, 0x0028,
];
const WAYS_FACTS: &str = r#"
[function.0x08000104]
param.0.type = { is = "struct Actor *", by = "person" }
[function.0x08000120]
param.0.type = { is = "struct Actor *", by = "person" }
param.0.name = { is = "who", by = "person" }
[function.0x0800018c]
call.0x08000198.passes = { is = 1, by = "person" }
[function.0x08000162]
stack.0xc.type = { is = "u32[2]", by = "person" }
[struct.Actor]
size = { is = 20, by = "person" }
field.4.type = { is = "s16", by = "person" }
field.4.name = { is = "health", by = "person" }
field.6.type = { is = "enum State", by = "person" }
field.6.name = { is = "state", by = "person" }
field.8.type = { is = "struct Actor *", by = "person" }
field.8.name = { is = "friend", by = "person" }
[enum.State]
type = { is = "u8", by = "person" }
value.2.name = { is = "DYING", by = "person" }
"#;

/// The print is Rust: `crates/guest` has this one word for word among its
/// tests, where it is compiled, and run on real memory.
#[test]
fn what_is_printed_compiles() {
    let g = game(WAYS, &[], WAYS_FACTS);
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    let said = all(&g, &ks, Level::Tree, 40);
    let agree = said
        .iter()
        .filter(|s| matches!(s.1, Said::Agrees(_) | Said::AgreesIf(_)));
    assert_eq!(agree.count(), ks.len(), "{said:?}");
    let print = |k: &u32| text(&g, &lift(&g, *k).unwrap()).text;
    let t: Vec<String> = ks.iter().map(print).collect();
    let t = t.join("\n");
    let have = include_str!("../../guest/tests/printed/mod.rs");
    assert!(have.ends_with(&format!("// ----\n\n{t}")), "it prints\n{t}");
}

/// A place whose types, as they are declared, put it elsewhere than the
/// tree has it is told of: it may well compile.
#[test]
fn a_place_that_is_elsewhere_is_told() {
    let facts = r#"
[function.0x080000d0]
param.0.type = { is = "struct Pair *", by = "person" }
[struct.Pair]
size = { is = 8, by = "person" }
field.0.type = { is = "u32", by = "person" }
field.4.type = { is = "u32", by = "person" }
"#;
    // ldr r1, [r0, #4]; str r1, [r0]; bx lr
    let g = game(&[0x6841, 0x6001, 0x4770], &[], facts);
    let mut l = lift(&g, AT | 1).unwrap();
    assert!(text(&g, &l).faults.is_empty());
    let mut moved = 0;
    for s in &mut l.tree.body {
        if let S::Store(p, _) = s {
            p.steps = vec![Step::Field("f0".into(), 4)];
            moved += 1;
        }
    }
    assert_eq!(moved, 1);
    let t = text(&g, &l);
    assert_eq!(t.faults.len(), 1, "{:?}\n{}", t.faults, t.text);
}

/// Structs, a union, bitfields, named numbers of two types, a pointer read
/// while it is written through, and a call to what isn't there.
const PARTS: &[u16] = &[
    0xb510, // push {r4, lr}
    0x1c04, // adds r4, r0, #0
    0x6821, // ldr r1, [r4]
    0x0089, // lsls r1, #2
    0x1909, // adds r1, r1, r4
    0x6862, // ldr r2, [r4, #4]
    0x608a, // str r2, [r1, #8]: who.list[who.now] = who.any.word
    0x7d20, // ldrb r0, [r4, #20]
    0x2107, // movs r1, #7
    0x4008, // ands r0, r1
    0x2802, // cmp r0, #2
    0xd102, // bne plain
    0x2003, // movs r0, #3
    0x7560, // strb r0, [r4, #21]: who.state = BUSY
    0xe001, // b end
    0x2000, // plain: movs r0, #0
    0x7560, // strb r0, [r4, #21]
    0x1d20, // end: adds r0, r4, #4
    0x2103, // movs r1, #3
    0xf000, 0xf803, // bl g
    0xbc10, // pop {r4}
    0xbc01, // pop {r0}
    0x4700, // bx r0
    0x0000, // .
    0x8802, // g: ldrh r2, [r0]
    0x3201, // adds r2, #1
    0x8002, // strh r2, [r0]
    0x6041, // str r1, [r0, #4]
    0x4770, // bx lr
];
const PARTS_FACTS: &str = r#"
[function.0x080000d0]
param.0.type = { is = "struct Who *", by = "person" }
param.0.name = { is = "who", by = "person" }
[function.0x08000100]
name = { is = "put", by = "person" }
param.0.type = { is = "union Any *", by = "person" }
param.1.type = { is = "enum State", by = "person" }
[struct.Who]
size = { is = 24, by = "person" }
field.0.type = { is = "u32", by = "person" }
field.0.name = { is = "now", by = "person" }
field.4.type = { is = "union Any", by = "person" }
field.4.name = { is = "any", by = "person" }
field.8.type = { is = "u32[3]", by = "person" }
field.8.name = { is = "list", by = "person" }
field.20-0-3.type = { is = "u8", by = "person" }
field.20-0-3.name = { is = "way", by = "person" }
field.21.type = { is = "enum State", by = "person" }
field.21.name = { is = "state", by = "person" }
[union.Any]
member.word.type = { is = "u32", by = "person" }
member.half.type = { is = "u16", by = "person" }
[enum.State]
type = { is = "u8", by = "person" }
value.3.name = { is = "BUSY", by = "person" }
"#;

fn guest() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../guest")
}

/// The compiler, in a folder of its own that has `guest`.
struct Rust(PathBuf);

impl Rust {
    fn new(name: &str) -> Rust {
        let dir = format!("gbaa-{name}-test-{}", std::process::id());
        let rust = Rust(std::env::temp_dir().join(dir));
        std::fs::create_dir_all(&rust.0).unwrap();
        let of = |name: &str| guest().join("..").join(name).join("src/lib.rs");
        let word = ["--crate-type=proc-macro", "--extern=proc_macro"];
        let macros = [&["--crate-name=guest_macros"], &word[..]].concat();
        assert_eq!(rust.says(&macros, &of("guest-macros")), "");
        let lib = ["--crate-name=guest", "--extern=guest_macros"];
        assert_eq!(rust.says(&[&lib[..], &META].concat(), &of("guest")), "");
        rust
    }

    fn says(&self, args: &[&str], from: &Path) -> String {
        let out = Command::new("rustc")
            .env("RUSTUP_AUTO_INSTALL", "0")
            .args(["--edition=2024", "-L"])
            .arg(&self.0)
            .arg("--out-dir")
            .arg(&self.0)
            .args(args)
            .arg(from)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    /// What is wrong with a game's crate, whose `lib` this is.
    fn wrong(&self, c: &crate::whole::Crate, lib: &str) -> String {
        crate::whole::write(&c.files, &self.0).unwrap();
        let game = ["--crate-name=game", "--extern=guest"];
        self.says(&[&game[..], &META].concat(), &self.0.join(lib))
    }
}

impl Drop for Rust {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const META: [&str; 2] = ["--crate-type=rlib", "--emit=metadata"];

/// A whole game's crate is Rust to the compiler, with all of its functions
/// and with only some.
#[test]
fn a_crate_compiles() {
    let mut g = game(PARTS, &[], PARTS_FACTS);
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    assert_eq!(ks.len(), 2);
    for (k, said) in all(&g, &ks, Level::Tree, 40) {
        // `put` stores all of what is said to be a byte.
        let agrees = matches!(said, Said::Agrees(_) | Said::AgreesIf(_));
        assert!(agrees, "{k:#x}: {said:?}");
    }
    let guest = guest();
    let rust = Rust::new("crate");
    for (ks, missing) in [(&ks[..], 0), (&ks[..1], 1)] {
        let c = crate::whole::whole(&mut g, ks, &guest).unwrap();
        assert_eq!((c.calls.len(), c.missing.len()), (ks.len(), missing));
        let code: String = (c.files.iter())
            .filter(|f| f.0.starts_with("src/code/rom"))
            .map(|f| f.1.as_str())
            .collect();
        for has in [
            "let now: u32 = g[who].now;",
            "g[who].list[now] = *g[any].word;",
            "g[who].way() != 2",
            "g[who].state = BUSY;",
            "= ptr!(who.any);",
            "put(any, BUSY, g)",
        ] {
            assert!(code.contains(has), "no {has:?} in\n{code}");
        }
        assert_eq!(rust.wrong(&c, "src/lib.rs"), "", "{code}");
    }
    // As a program: each by what its registers have, and the one it lacks.
    let c = crate::whole::whole(&mut g, &ks[..1], &guest).unwrap();
    let c = crate::program::program(&g, c, &guest.join(".."), "x");
    assert!(c.files["metrics.toml"].contains("functions = 1\nwritten = 1\nmissing = 1\n"));
    assert!(c.files["Cargo.toml"].contains("name = \"x\""));
    // Another program's `game` isn't this one's.
    assert!(c.files["Cargo.toml"].contains("package = \"x-game\""));
    assert!(c.files["game/Cargo.toml"].contains("name = \"x-game\""));
    let entries = &c.files["game/src/entries.rs"];
    assert!(
        entries.contains(&format!("({:#010x}, |r, g| {{ ", ks[0])),
        "{entries}"
    );
    assert!(
        entries.contains(&format!("({:#010x}, \"", ks[1])),
        "{entries}"
    );
    assert_eq!(rust.wrong(&c, "game/src/lib.rs"), "", "{entries}");
}

/// A call's results are a tuple, whatever the first of them is said to point
/// at: each is read from it, and only then is an address. So it is for two
/// and for three, by name and through a pointer.
#[test]
fn a_call_with_several_results_compiles() {
    let (two, three, put, through) = (28, 32, 26, 24);
    let code = [
        &[0xb500][..], // push {lr}
        &bl(1, two),
        &bl(3, put),
        &[0x4b0f], // ldr r3, =two
        &bl(6, through),
        &bl(8, put),
        &bl(10, three),
        &[0x1889], // adds r1, r1, r2
        &bl(13, put),
        &[0x4b0b], // ldr r3, =three
        &bl(16, through),
        &[0x1889],
        &bl(19, put),
        &[0xbc01, 0x4700, 0x46c0],         // pop {r0}; bx r0
        &[0x4718, 0x46c0],                 // through: bx r3
        &[0x6001, 0x4770],                 // put: str r1, [r0]; bx lr
        &[0x4805, 0x2105, 0x4770, 0x46c0], // two: ldr r0, =pair; movs r1, #5; bx lr
        &[0x4803, 0x2106, 0x2207, 0x4770], // three: and movs r2, #7
    ]
    .concat();
    let key = |at: i32| (AT + 2 * at as u32) | 1;
    let (two, three, put) = (key(two), key(three), key(put));
    let data = [two, three, 0x0300_0010];
    let facts = r#"
[function.0x08000104]
param.0.type = { is = "struct Pair *", by = "person" }
[global.0x03000010]
name = { is = "pair", by = "person" }
type = { is = "struct Pair", by = "person" }
[struct.Pair]
size = { is = 8, by = "person" }
field.0.type = { is = "u32", by = "person" }
field.4.type = { is = "u32", by = "person" }
"#;
    let mut g = game(&code, &data, facts);
    for (k, many) in [(two, 2), (three, 3)] {
        assert_eq!(g.sigs[&k].gives.len(), many);
        // As a rule says it, while it is thought to give one result.
        let t = read_type(&g.map, "struct Pair *").unwrap();
        g.facts.say(Spot::Returns(k & !1), Some(t), By::Rule, "");
    }
    let ks = [AT | 1, put, two, three];
    for (k, said) in all(&g, &ks, Level::Tree, 40) {
        let agrees = matches!(said, Said::Agrees(_) | Said::AgreesIf(_));
        assert!(agrees, "{k:#x}: {said:?}");
    }
    let c = crate::whole::whole(&mut g, &ks, &guest()).unwrap();
    let c = crate::program::program(&g, c, &guest().join(".."), "x");
    let code: String = (c.files.iter())
        .filter(|f| f.0.starts_with("game/src/code/rom"))
        .map(|f| f.1.as_str())
        .collect();
    assert_eq!(code.matches(": (u32, u32) = ").count(), 2, "{code}");
    assert_eq!(code.matches(": (u32, u32, u32) = ").count(), 2, "{code}");
    let rust = Rust::new("results");
    assert_eq!(rust.wrong(&c, "game/src/lib.rs"), "", "{code}");
}

/// A number made one pointer and then another is made that one at once: of
/// the first nobody would know what it points at.
#[test]
fn a_number_is_made_one_pointer() {
    for from in [T::U8, T::I16, T::U32] {
        let x = X {
            k: K::Var(0),
            t: from,
        };
        let once = to(x.clone(), &T::Ptr(Ty::U16));
        assert_eq!(to(to(x, &T::Ptr(Ty::U8)), &T::Ptr(Ty::U16)), once);
    }
}

/// A register that C doesn't pass is never made up: who is called through a
/// pointer asks for it by name, and a call that has nothing for it says so.
#[test]
fn an_odd_register_that_nobody_passes_stops() {
    let ([a, b], [c, d]) = (bl(1, 8), bl(3, 6));
    let code = [
        0xb500, a, b, c, d, 0xbd00, // push {lr}; bl through; bl reads; pop {pc}
        0x4660, 0x4770, // reads: mov r0, r12; bx lr
        0x4700, 0x0000, // through: bx r0
    ];
    let mut g = game(&code, &[], "");
    let guest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../guest");
    let ks = [AT | 1, (AT + 12) | 1];
    let c = crate::whole::whole(&mut g, &ks, &guest).unwrap();
    let c = crate::program::program(&g, c, &guest.join(".."), "x");
    let all: String = c.files.values().map(String::as_str).collect();
    let passes = format!("(unpassed({:#010x}, Reg::R12))", AT + 12);
    assert!(all.contains(&passes), "{all}");
    let entries = &c.files["game/src/entries.rs"];
    assert!(entries.contains("(r.takes(Reg::R12))"), "{entries}");
}

/// What a crate has no more goes, and what is the same isn't written again.
#[test]
fn a_crate_is_written_over_another() {
    let dir = std::env::temp_dir().join(format!("gbaa-write-test-{}", std::process::id()));
    let write = |files: &[(&str, &str)]| {
        let files = files.iter().map(|f| (f.0.into(), f.1.into())).collect();
        crate::whole::write(&files, &dir).unwrap();
    };
    let when = |p: &str| std::fs::metadata(dir.join(p)).map(|m| m.modified().unwrap());
    write(&[
        ("src/code/a.rs", "a"),
        ("src/code/b.rs", "b"),
        ("src/code/c.rs", "c"),
    ]);
    let long_ago = std::time::UNIX_EPOCH;
    for p in ["src/code/a.rs", "src/code/c.rs"] {
        let f = std::fs::File::options()
            .write(true)
            .open(dir.join(p))
            .unwrap();
        f.set_modified(long_ago).unwrap();
    }
    write(&[("src/code/a.rs", "a"), ("src/code/c.rs", "d")]);
    assert_eq!(when("src/code/a.rs").unwrap(), long_ago);
    assert!(when("src/code/b.rs").is_err());
    assert!(when("src/code/c.rs").unwrap() > long_ago);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Numbers that are made another type say their own, where nothing else in
/// the cast does and the compiler would give them the new one.
#[test]
fn numbers_in_a_cast_keep_their_type() {
    // str r1, [r0]; bx lr
    let g = game(&[0x6001, 0x4770], &[], "");
    let l = std::cell::RefCell::new(lift(&g, AT | 1).unwrap());
    let stored = |k: K, from: T, to: T| {
        let mut l = l.borrow_mut();
        let Some(S::Store(_, x)) = l.tree.body.first_mut() else {
            panic!("{:?}", l.tree.body)
        };
        let k = K::Cast(Box::new(X { k, t: from }));
        *x = X { k, t: to };
        text(&g, &l).text
    };
    let of = |c: i32, t: T| {
        let k = K::Int(c as u32);
        Box::new(X { k, t })
    };
    let less = || K::Neg(of(1, T::I32));
    let sum = || K::Bin(Bin::Add, of(-1, T::I32), of(2, T::I32));
    let either = || K::If(of(1, T::Bool), of(-1, T::I32), of(2, T::I32));
    for (k, from, to, want) in [
        (K::Int(!0), T::I32, T::U32, "-1i32 as u32, g"),
        (less(), T::I32, T::U32, "-1i32 as u32, g"),
        (sum(), T::I32, T::U32, "(-1i32 + 2i32) as u32, g"),
        (
            either(),
            T::I32,
            T::U32,
            "(if true { -1i32 } else { 2i32 }) as u32, g",
        ),
        // As a u32 this would be another number.
        (K::Not(of(0, T::U8)), T::U8, T::U32, "!0u8 as u32, g"),
        (K::Int(300), T::U32, T::U8, "300u32 as u8, g"),
        // These are the same whoever says it.
        (K::Int(!0), T::I32, T::I16, "-1 as i16, g"),
        (K::Int(5), T::U8, T::U32, "5 as u32, g"),
    ] {
        let t = stored(k, from, to);
        assert!(t.contains(&format!("({want})")), "no {want:?} in {t}");
    }
}

/// A device's register reads by its name, and is never a reference.
#[test]
fn a_register_has_its_name() {
    let t = read(
        &[
            0x4802, // ldr r0, =0x04000000
            0x8001, // strh r1, [r0]
            0x8881, // ldrh r1, [r0, #4]
            0x8011, // strh r1, [r2]
            0x4770, // bx lr
            0x0000,
        ],
        &[0x0400_0000],
        "",
    );
    assert!(t.contains("REG_DISPCNT.store(a1 as u16, g);"), "{t}");
    assert!(
        t.contains("a2.u16(0).store(REG_DISPSTAT.load(g), g);"),
        "{t}"
    );
}

/// What only looks in the cartridge isn't handed the console.
#[test]
fn a_table_needs_no_console() {
    let by = "by = \"person\" }";
    let facts = format!(
        "[function.0x080000d0]\nreturns = {{ is = \"u32\", {by}\n\
         [global.0x080000c0]\nname = {{ is = \"table\", {by}\ntype = {{ is = \"u32 [4]\", {by}\n"
    );
    // lsl r0, #2; ldr r1, =0x080000c0; ldr r0, [r1, r0]; bx lr
    let t = read(
        &[0x0080, 0x4902, 0x5808, 0x4770, 0, 0],
        &[0x0800_00c0],
        &facts,
    );
    assert!(t.contains("(a0: u32) -> u32 {\n    table[a0]\n}"), "{t}");
}

/// A step of bytes along a pointer to something larger is one of bytes, not
/// of none of the larger.
#[test]
fn a_step_of_bytes_is_of_bytes() {
    let g = game(NAMES, &[0x0300_0010], NAMES_FACTS);
    let mut l = lift(&g, AT | 1).unwrap();
    let to = T::Ptr(Ty::U32);
    l.tree.vars[0].t = to.clone();
    let p = Place {
        root: Root::Ptr(Box::new(X {
            k: K::Var(0),
            t: to,
        })),
        steps: vec![Step::At(int(6), 1)],
        ty: Ty::U8,
        bits: None,
        load: Default::default(),
    };
    l.tree.body = vec![S::Do(crate::tree::address(p))];
    let t = text(&g, &l);
    let want = "state.cast::<u8>().add(6);";
    assert!(t.faults.is_empty() && t.text.contains(want), "{}", t.text);
}

/// What a sum reads before its call is read before it: not `x += f()`, which
/// reads `x` after.
#[test]
fn a_call_is_not_added_in_place() {
    let g = game(NAMES, &[0x0300_0010], NAMES_FACTS);
    let mut l = lift(&g, AT | 1).unwrap();
    let mut added = 0;
    for s in &mut l.tree.body {
        if let S::Store(p, x) = s
            && matches!(p.root, Root::Global(_))
        {
            let old = X {
                k: K::Read(Box::new(p.clone())),
                t: T::U32,
            };
            let call = X {
                k: K::Call(Callee::Fn(AT | 1), vec![], Default::default()),
                t: T::U32,
            };
            let sum = K::Bin(Bin::Add, Box::new(old), Box::new(call));
            *x = X { k: sum, t: T::U32 };
            added += 1;
        }
    }
    let t = text(&g, &l).text;
    assert!(
        added == 1 && t.contains("g[state] = g[state] + f_080000d0("),
        "{t}"
    );
}

/// A function that the checks of waits are about: a loop that looks at a
/// flag, or calls until it is told that it is done.
const LOOKS: &[u16] = &[
    0x6801, // back: ldr r1, [r0]
    0x2900, // cmp r1, #0
    0xd0fc, // beq back
    0x4770, // bx lr
];
const ASKS: &[u16] = &[
    0xb500, // push {lr}
    0xf000, 0xf803, // back: bl done
    0x2800, // cmp r0, #0
    0xd0fb, // beq back
    0xbd00, // pop {pc}
    0x4801, // done: ldr r0, =0x03000010
    0x6800, // ldr r0, [r0]
    0x4770, // bx lr
    0x0000,
];

/// Time passes where a loop goes back to look again, and the program can be
/// told to end there.
#[test]
fn a_loop_that_waits_lets_time_pass() {
    let t = read(LOOKS, &[], "");
    let want = "while a0.u32(0).load(g) == 0 {\n        g.idle()?;\n    }\n    g.waited()?;\n    Ok(a0)\n}";
    assert!(t.contains(want), "{t}");
    let t = read(ASKS, &[0x0300_0010], "");
    assert!(t.contains("g.spin(0x80000d8)?;"), "{t}");
}

/// A loop that also stores as it looks is found by nobody's rule: the game's
/// list has it, or it would wait for ever.
#[test]
fn a_loop_on_the_games_list_lets_time_pass() {
    let code = [
        0x8001, // back: strh r1, [r0]
        0x8842, // ldrh r2, [r0, #2]
        0x2a11, // cmp r2, #17
        0xd9fb, // bls back
        0x4770, // bx lr
    ];
    let with = |listed: &[u32]| {
        let mut g = unsettled(&code, &[], "");
        g.spins = listed.to_vec();
        g.settle();
        g
    };
    let print = |g: &Game| text(g, &lift(g, AT | 1).unwrap()).text;
    let g = with(&[0x0800_00d6]);
    // Few runs: one that goes round to the end of its work is slow.
    let said = all(&g, &[AT | 1], Level::Tree, 2);
    assert!(matches!(said[0].1, Said::Agrees(_)), "{said:?}");
    let t = print(&g);
    assert!(t.contains("g.spin(0x80000d6)?;"), "{t}");
    let t = print(&with(&[]));
    assert!(!t.contains("g.spin("), "{t}");
    // One that is at no such branch would do nothing.
    assert_eq!(crate::waits::no_loop(&g), None);
    for at in [0x0800_00d4, 0x0800_00d8] {
        assert_eq!(crate::waits::no_loop(&with(&[at])), Some(at));
    }
}

/// A loop that only time ends, and that has no wait, is told of.
#[test]
fn a_loop_that_nothing_in_it_ends_is_told() {
    let found = |code: &[u16], listed: &[u32]| {
        let mut g = unsettled(code, &[], "");
        g.spins = listed.to_vec();
        g.settle();
        crate::waits::endless(g.values[&(AT | 1)].as_ref().unwrap())
    };
    let end = [
        0x2a11, // cmp r2, #17
        0xd9fb, // bls back
        0x4770, // bx lr
    ];
    let polls = |store: u16| [&[store, 0x8842], &end[..]].concat();
    // back: strh r1, [r0]; ldrh r2, [r0, #2]
    assert_eq!(found(&polls(0x8001), &[]), [AT]);
    assert_eq!(found(&polls(0x8001), &[AT + 6]), NONE);
    // strh r1, [r0, #2]: what it reads next.
    assert_eq!(found(&polls(0x8041), &[]), NONE);
    // strh r1, [r1]: through another pointer.
    assert_eq!(found(&polls(0x8009), &[]), [AT]);
    // A flag in RAM, and a store through a pointer; then one to that flag.
    let flag = |store: u16| {
        let start = [0x2203, 0x0612]; // movs r2, #3; lsls r2, #24
        let back = [
            store, 0x88d3, // ldrh r3, [r2, #6]
            0x2b11, // cmp r3, #17
            0xd9fb, // bls back
            0x4770,
        ];
        [&start[..], &back].concat()
    };
    assert_eq!(found(&flag(0x8001), &[]), [AT + 4]);
    assert_eq!(found(&flag(0x80d1), &[]), NONE); // strh r1, [r2, #6]
    // Through a pointer that is read anew for the store and for the look.
    let anew = |from: u16| {
        let start = [0x2203, 0x0612]; // movs r2, #3; lsls r2, #24
        let back = [
            0x6813, 0x8019, // ldr r3, [r2]; strh r1, [r3]
            from, 0x881b, // ldr r3, [r2] or [r0]; ldrh r3, [r3]
            0x2b11, // cmp r3, #17
            0xd9f9, // bls back
            0x4770,
        ];
        [&start[..], &back].concat()
    };
    assert_eq!(found(&anew(0x6813), &[]), NONE);
    assert_eq!(found(&anew(0x6803), &[]), [AT + 4]);
    // strh r1, [r0]; ldrh r2, [r0, #2]; gather it in r3, or add it up.
    let gathers = |op: u16| [0x2300, 0x8001, 0x8842, op, 0x2b00, 0xd0fa, 0x4770];
    assert_eq!(found(&gathers(0x4313), &[]), [AT + 2]); // orrs r3, r2
    assert_eq!(found(&gathers(0x4053), &[]), [AT + 2]); // eors r3, r2
    assert_eq!(found(&gathers(0x189b), &[]), NONE); // adds r3, r3, r2
    // Two ways round, with a wait on one.
    let two = [
        0x8001, // back: strh r1, [r0]
        0x8842, // ldrh r2, [r0, #2]
        0x2a11, // cmp r2, #17
        0xd9fb, // bls back
        0x8883, // ldrh r3, [r0, #4]
        0x2b00, // cmp r3, #0
        0xd0f8, // beq back
        0x4770, // bx lr
    ];
    assert_eq!(found(&two, &[AT + 6]), [AT]);
    assert_eq!(found(&two, &[AT + 12]), [AT]);
    assert_eq!(found(&two, &[AT + 6, AT + 12]), NONE);
    // A whole game's: it has no way out, and the wait may be in what it calls.
    let game = |call: [u16; 2]| {
        let code = [
            0xb510, 0x2404, 0x0624, // push {r4, lr}; movs r4, #4; lsls r4, #24
            call[0], call[1], // back: bl there
            0x88e2,  // ldrh r2, [r4, #6]
            0x2a11,  // cmp r2, #17
            0xd9fa,  // bls back
            0xe7f9,  // b back
            0x4770,  // there: bx lr
        ];
        found(&code, &[AT + 16])
    };
    assert_eq!(game([0xf000, 0xf804]), NONE);
    assert_eq!(game([0x46c0, 0x46c0]), [AT + 6]);
    // Looked at once before it, and no more at what was read then.
    let first = [
        0x8842, // ldrh r2, [r0, #2]
        0xe001, // b test
        0x8001, // back: strh r1, [r0]
        0x8842, // ldrh r2, [r0, #2]
        0x2a11, // test: cmp r2, #17
        0xd9fb, // bls back
        0x4770, // bx lr
    ];
    assert_eq!(found(&first, &[]).len(), 1);
    // One that goes along, and one that counts, too, as it waits.
    let along = [
        0x8001, // back: strh r1, [r0]
        0x8842, // ldrh r2, [r0, #2]
        0x3004, // adds r0, #4
        0x2a11, // cmp r2, #17
        0xd9fa, // bls back
        0x4770, // bx lr
    ];
    assert_eq!(found(&along, &[]), NONE);
    let counts = [
        0x8001, // back: strh r1, [r0]
        0x3b01, // subs r3, #1
        0xd002, // beq end
        0x8842, // ldrh r2, [r0, #2]
        0x2a11, // cmp r2, #17
        0xd9f9, // bls back
        0x4770, // end: bx lr
    ];
    let code = [&[0x2309], &counts[..]].concat(); // movs r3, #9
    assert_eq!(found(&code, &[]), NONE);
    // It calls as it waits: for a line, or for what the call may change.
    let calls = |high: u16| {
        let nops = [0x46c0; 64]; // longer than the rule's loops
        let code = [
            0xb510,        // push {r4, lr}
            0x2400 | high, // movs r4, #high
            0x0624,        // lsls r4, #24
            0xf000,
            0xf845, // back: bl there
            0x88e2, // ldrh r2, [r4, #6]
            0x2a11, // cmp r2, #17
        ];
        let end = [
            0xd9ba, // bls back
            0xbd10, // pop {r4, pc}
            0x46c0, 0x4770, // there: bx lr
        ];
        [&code[..], &nops, &end].concat()
    };
    assert_eq!(found(&calls(4), &[]).len(), 1);
    assert_eq!(found(&calls(3), &[]), NONE);
}

/// The check sees a wait that is gone.
#[test]
fn a_lost_wait_differs() {
    fn without(s: &mut Vec<S>, lost: &mut usize) {
        s.retain(|s| {
            let wait = matches!(s, S::Do(x) if matches!(x.k, K::Call(Callee::Wait(..), ..)));
            *lost += wait as usize;
            !wait
        });
        for s in s {
            if let S::Loop(_, a) | S::While(_, _, a) = s {
                without(a, lost);
            }
        }
    }
    for (code, data) in [(LOOKS, 0), (ASKS, 0x0300_0010)] {
        let g = game(code, &[data], "");
        let mut l = lift(&g, AT | 1).unwrap();
        let differs = |tree: &crate::tree::Prog| {
            let mut mem = Mem::new(g.rom);
            let of = (l.values, tree);
            let v = check_tree(&g, of, &mut mem, 20, 1, &mut |c, m, i| c.tree(m, i));
            v.wrong
        };
        assert_eq!(differs(&l.tree), None);
        let mut lost = 0;
        without(&mut l.tree.body, &mut lost);
        assert!(lost > 0);
        assert!(differs(&l.tree).is_some());
    }
}

/// A wait for a device's own count is over when time has passed, however
/// often the count looks the same: no run of it is taken to have no end.
#[test]
fn a_wait_for_a_register_has_an_end() {
    let code = [
        0x4902, // ldr r1, =0x04000006
        0x8808, // back: ldrh r0, [r1]
        0x28a0, // cmp r0, #160
        0xd1fc, // bne back
        0x4770, // bx lr
        0x0000, //
    ];
    let g = game(&code, &[0x0400_0006], "");
    let said = all(&g, &[AT | 1], Level::Tree, 40);
    let fine = matches!(said[0].1, Said::Agrees(_) | Said::AgreesIf(_));
    assert!(fine, "{said:?}");
}

/// Adds one to a word and gives it: what two calls do shows in which comes
/// first.
const NEXT: [u16; 6] = [
    0x4902, // ldr r1, =0x03000010
    0x6808, // ldr r0, [r1]
    0x3001, // adds r0, #1
    0x6008, // str r0, [r1]
    0x4770, // bx lr
    0x0000,
];

/// Two calls that are compared stay in their order, whichever way the
/// comparison is said.
#[test]
fn a_comparison_keeps_its_calls_in_order() {
    for skip in [0xd902, 0xd802, 0xd302, 0xd202] {
        let code = [
            0xb510, // push {r4, lr}
            0x2800, // cmp r0, #0
            0xd009, // beq end
            0xf000, 0xf80b, // bl next
            0x1c04, // adds r4, r0, #0
            0xf000, 0xf808, // bl next
            0x4284, // cmp r4, r0
            skip,   // bls, bhi, bcc or bcs end
            0x2000, // movs r0, #0
            0x4905, // ldr r1, =0x03000010
            0x6008, // str r0, [r1]
            0xbc10, // end: pop {r4}
            0xbc01, // pop {r0}
            0x4700, // bx r0
        ];
        read(&[&code[..], &NEXT].concat(), &[0x0300_0010], "");
    }
}

/// A word read before a call is read before it, also where what the call
/// gave has a name before both are used.
#[test]
fn a_read_stays_before_a_call_with_a_name() {
    let code = [
        0xb530, // push {r4, r5, lr}
        0x4c0b, // ldr r4, =0x03000010
        0x6824, // ldr r4, [r4]
        0xf000, 0xf80d, // bl next
        0x1c05, // adds r5, r0, #0
        0x062d, // lsls r5, r5, #24
        0x0e2d, // lsrs r5, r5, #24
        0x1c29, // adds r1, r5, #0
        0x1c20, // adds r0, r4, #0
        0xf000, 0xf804, // bl less
        0x4068, // eors r0, r5
        0xbc30, // pop {r4, r5}
        0xbc02, // pop {r1}
        0x4708, // bx r1
        0x1a40, // less: subs r0, r0, r1
        0x4770, // bx lr
    ];
    read(&[&code[..], &NEXT].concat(), &[0x0300_0010], "");
}

/// What is read through a pointer only where there is something to do isn't
/// read before the loop that finds there is nothing.
#[test]
fn a_loop_not_entered_reads_nothing() {
    let t = read(
        &[
            0x6801, // ldr r1, [r0]
            0x2900, // cmp r1, #0
            0xd007, // beq end
            0x6842, // ldr r2, [r0, #4]
            0x6812, // ldr r2, [r2]
            0x2300, // movs r3, #0
            0x6082, // back: str r2, [r0, #8]
            0x3301, // adds r3, #1
            0x6801, // ldr r1, [r0]
            0x428b, // cmp r3, r1
            0xd3fa, // bcc back
            0x60c0, // end: str r0, [r0, #12]
            0x4770, // bx lr
        ],
        &[],
        "",
    );
    let (test, read) = (t.find("if ").unwrap(), t.find("u32(4)").unwrap());
    assert!(test < read, "{t}");
}

/// The ARM code is stopped in a long loop. What ours does after it, as the
/// ARM code would have, is no difference.
#[test]
fn a_long_loop_hides_no_fault() {
    let code = [
        0xb500, // push {lr}
        0xf000, 0xf807, // bl next
        0x4807, // ldr r0, =31000
        0x3801, // back: subs r0, #1
        0xd1fd, // bne back
        0x2001, // movs r0, #1
        0x8800, // ldrh r0, [r0]
        0xbc02, // pop {r1}
        0x4708, // bx r1
    ];
    read(&[&code[..], &NEXT].concat(), &[0x0300_0010, 31_000], "");
}

/// Who has the address of one local may reach the next: both are where the
/// machine has them.
#[test]
fn locals_lie_together() {
    let t = read(
        &[
            0xb500, // push {lr}
            0xb082, // sub sp, #8
            0x9000, // str r0, [sp]
            0x466b, // mov r3, sp
            0x1d1b, // adds r3, r3, #4
            0x701a, // strb r2, [r3]
            0x2001, // movs r0, #1
            0x4001, // ands r1, r0
            0x545a, // strb r2, [r3, r1]
            0x4668, // mov r0, sp
            0xf000, 0xf805, // bl more
            0x466b, // mov r3, sp
            0x7918, // ldrb r0, [r3, #4]
            0xb002, // add sp, #8
            0xbc02, // pop {r1}
            0x4708, // bx r1
            0x6801, // more: ldr r1, [r0]
            0x3101, // adds r1, #1
            0x6001, // str r1, [r0]
            0x4770, // bx lr
        ],
        &[],
        "",
    );
    assert_eq!(t.matches("= g.local(").count(), 2, "{t}");
    assert!(!t.contains("uninit()"), "{t}");
}

/// Numbers added are their sum, which their type can hold.
#[test]
fn a_sum_of_numbers_is_a_number() {
    let t = read(
        &[
            0x2800, // cmp r0, #0
            0xd001, // beq one
            0x2080, // movs r0, #128
            0xe000, // b end
            0x2084, // one: movs r0, #132
            0x2190, // end: movs r1, #0x90
            0x0209, // lsls r1, #8
            0x1840, // adds r0, r0, r1
            0x0400, // lsls r0, #16
            0x0c00, // lsrs r0, #16
            0x4770, // bx lr
        ],
        &[],
        "[function.0x080000d0]\nreturns = { is = \"u16\", by = \"person\" }\n",
    );
    assert!(!t.contains(" - ") && !t.contains(" + "), "{t}");
}

/// What agrees only if something is right is sure of it where a person said
/// it, and not where it is a guess.
#[test]
fn a_guess_is_not_sure() {
    // ldr r0, =0x03000010; movs r1, #0; str r1, [r0]; bx lr
    let clears = [0x4801, 0x2100, 0x6001, 0x4770, 0x0000, 0x0000];
    let sure = |facts: &str| {
        let g = game(&clears, &[0x0300_0010], facts);
        match &all(&g, &[AT | 1], Level::Tree, 40)[0].1 {
            Said::AgreesIf(v) => v.sure,
            s => panic!("{s:?}"),
        }
    };
    let void =
        |by: &str| format!("[function.0x080000d0]\nreturns = {{ is = \"void\", by = \"{by}\" }}\n");
    assert!(sure(&void("person")));
    assert!(!sure(&void("agents\", sure = 90, why = \"x")));
    // Where nobody says so and it may be called through a pointer, it isn't
    // guessed: what is left in r0 is given.
    let g = game(&clears, &[0x0300_0010], "");
    assert!(g.held.contains(&(AT | 1)));
    assert_eq!(g.sigs[&(AT | 1)].gives, [crate::value::At::Reg(0)]);
    let said = &all(&g, &[AT | 1], Level::Tree, 40)[0].1;
    assert!(matches!(said, Said::Agrees(_)), "{said:?}");
}

/// A word at every second byte is the CPU's to load: off a multiple of 4 it
/// comes turned, and no reference goes there.
#[test]
fn a_word_off_its_alignment_is_loaded() {
    let facts = r#"
[global.0x03000010]
name = { is = "colors", by = "person" }
type = { is = "u16 [8]", by = "person" }
"#;
    for (shift, has) in [(0x0040, ".load(g)"), (0x0080, "g[colors")] {
        let t = read(
            &[
                shift,  // lsls r0, r0, #1 or #2
                0x4902, // ldr r1, =0x03000010
                0x5808, // ldr r0, [r1, r0]
                0x211f, // movs r1, #31
                0x4008, // ands r0, r1
                0x4770, // bx lr
            ],
            &[0x0300_0010],
            facts,
        );
        assert!(t.contains(has), "{t}");
    }
}

/// Whether something is so is 0 or 1, which as an index shows no alignment.
#[test]
fn a_truth_value_is_no_multiple() {
    let facts = r#"
[global.0x03000010]
name = { is = "colors", by = "person" }
type = { is = "u16 [8]", by = "person" }
"#;
    let t = read(
        &[
            0x1a40, // subs r0, r0, r1
            0x4241, // negs r1, r0
            0x4148, // adcs r0, r1: whether it was 0
            0x0040, // lsls r0, r0, #1
            0x4901, // ldr r1, =0x03000010
            0x5808, // ldr r0, [r1, r0]
            0x4770, // bx lr
            0x46c0, //
        ],
        &[0x0300_0010],
        facts,
    );
    assert!(t.contains(".load(g)") && !t.contains("g["), "{t}");
}

/// `bl` at halfword `at` of a program to halfword `to`.
pub(crate) fn bl(at: i32, to: i32) -> [u16; 2] {
    let off = to - at - 2;
    [
        0xf000 | (off >> 11) as u16 & 0x7ff,
        0xf800 | off as u16 & 0x7ff,
    ]
}

/// Where `-abs(x)` is returned on each way by itself, a minus of a minus is
/// nothing.
#[test]
fn minus_twice_is_nothing() {
    let code = [
        0x2800, 0xdd04, // cmp r0, #0; ble other
        0x1c08, 0x2900, 0xda06, 0xe004, 0x46c0, // movs r0, r1; if r1 >= 0 return; b neg
        0x1c08, 0x2900, 0xda00, // other: movs r0, r1; cmp r1, #0; bge neg
        0x4240, 0x4240, 0x4770, 0x46c0, // negs r0, r0; neg: negs r0, r0; bx lr
    ];
    let t = read(&code, &[], "");
    assert!(!t.contains("--") && t.contains("return -("), "{t}");
    assert!(t.contains("return a1;"), "{t}");
}

/// What a prototype or a fact says a function returns has as many words in
/// both, and who is trusted is right.
#[test]
fn a_result_has_as_many_words_as_who_is_trusted_says() {
    // ldr r1, [r0]; str r1, [r0, #4]; adds r0, r1, #1; bx lr
    let code = [0x6801, 0x6041, 0x1c48, 0x4770];
    let says = |c: &str, by: &str| {
        let fact = format!("[function.0x{AT:08x}]\nreturns = {{ is = \"{c}\", by = \"{by}\" }}\n");
        let g = game(&code, &[], &fact);
        (g.words(AT | 1), g.sigs[&(AT | 1)].gives.len())
    };
    for wide in ["u64", "signed long long", "unsigned long long int"] {
        assert_eq!(says(wide, "person"), (Some(2), 2), "{wide}");
    }
    assert_eq!(says("u32", "person"), (Some(1), 1));
    assert_eq!(says("void", "person"), (Some(0), 0));
}

/// A pointer to a struct that is stepped along in halves of its words is at
/// no such struct: what is there is loaded, also when it goes on from there
/// in whole ones.
#[test]
fn a_struct_stepped_through_is_loaded() {
    let two = r#"
[function.0x080000d0]
param.0.type = { is = "struct Two *", by = "person" }
[struct.Two]
size = { is = 8, by = "person" }
field.0.type = { is = "u16", by = "person" }
field.4.type = { is = "u32", by = "person" }
"#;
    let walk = [
        0x2200, // movs r2, #0
        0x8803, // back: ldrh r3, [r0]
        0x18d2, // adds r2, r2, r3
        0x3002, // adds r0, #2
        0x3901, // subs r1, #1
        0x2900, // cmp r1, #0
        0xdaf9, // bge back
    ];
    let end = [0x1c10, 0x4770]; // adds r0, r2, #0; bx lr
    let loads = |code: &[u16], facts: &str| {
        let t = read(code, &[], facts);
        assert!(t.contains(".load(g)") && !t.contains("g["), "{t}");
    };
    loads(&[&walk[..], &end].concat(), two);
    // And on by 8 from there, n being how far it is to the first.
    let on = |n: u16| {
        let on = [
            0x3000 | n, // adds r0, #n
            0x2105,     // movs r1, #5
            0x8803,     // back: ldrh r3, [r0]
            0x18d2,     // adds r2, r2, r3
            0x3008,     // adds r0, #8
            0x3901,     // subs r1, #1
            0x2900,     // cmp r1, #0
            0xdaf9,     // bge back
        ];
        [&walk[..], &on, &end].concat()
    };
    for n in [8, 6] {
        loads(&on(n), two);
    }
    // The same through an array in a struct.
    let out = two.replace("struct Two *", "struct Out *")
        + r#"
[struct.Out]
size = { is = 72, by = "person" }
field.0.type = { is = "u16", by = "person" }
field.4.type = { is = "u32", by = "person" }
field.8.type = { is = "struct Two [8]", by = "person" }
"#;
    loads(&on(6), &out);
}

/// Nor is a reference to a bitfield there: the number it is in is loaded.
#[test]
fn a_bitfield_stepped_through_is_loaded() {
    let facts = r#"
[function.0x080000d0]
param.0.type = { is = "struct Two *", by = "person" }
[struct.Two]
size = { is = 8, by = "person" }
field.0-0-3.name = { is = "low", by = "person" }
field.0-0-3.type = { is = "u16", by = "person" }
field.4.type = { is = "u32", by = "person" }
"#;
    let t = read(
        &[
            0x8803, // back: ldrh r3, [r0]
            0x2207, // movs r2, #7
            0x4393, // bics r3, r2
            0x2201, // movs r2, #1
            0x4313, // orrs r3, r2
            0x8003, // strh r3, [r0]
            0x3002, // adds r0, #2
            0x3901, // subs r1, #1
            0x2900, // cmp r1, #0
            0xdaf5, // bge back
            0x2000, // movs r0, #0
            0x4770, // bx lr
        ],
        &[],
        facts,
    );
    assert!(t.contains("with_bits(") && !t.contains("g["), "{t}");
    let t = read(
        &[
            0x2200, // movs r2, #0
            0x8803, // back: ldrh r3, [r0]
            0x075b, // lsls r3, r3, #29
            0x0f5b, // lsrs r3, r3, #29
            0x18d2, // adds r2, r2, r3
            0x3002, // adds r0, #2
            0x3901, // subs r1, #1
            0x2900, // cmp r1, #0
            0xdaf7, // bge back
            0x1c10, // adds r0, r2, #0
            0x4770, // bx lr
        ],
        &[],
        facts,
    );
    assert!(t.contains("bits(") && !t.contains("g["), "{t}");
}

/// An element found with what only the console can load is loaded alone, and
/// not its row: the index after it may go past that.
#[test]
fn an_element_is_loaded_alone() {
    let t = read(
        &[
            0x7800, // ldrb r0, [r0]
            0x0082, // lsls r2, r0, #2
            0x1810, // adds r0, r2, r0
            0x4a02, // ldr r2, =0x03000010
            0x1810, // adds r0, r2, r0
            0x5c40, // ldrb r0, [r0, r1]
            0x4770, // bx lr
            0x0000, // .
        ],
        &[0x0300_0010],
        "[global.0x03000010]\ntype = { is = \"u8 [4][5]\", by = \"person\" }\n",
    );
    assert!(t.contains(".load(g)][a1]).load(g)"), "{t}");
}

const ROWS: &str = r#"
[function.0x080000d0]
param.0.type = { is = "struct Row *", by = "person" }
[struct.Row]
size = { is = 12, by = "person" }
field.0.type = { is = "u8", by = "person" }
field.4.type = { is = "s16 [4]", by = "person" }
"#;

/// A byte read from a wider field of an element is the field, cut short; one
/// where no field is known is so far into the element.
#[test]
fn what_an_index_finds_is_in_an_element() {
    let at = |load: u16, scale: &[u16]| {
        let code = [
            &[0x8081], // strh r1, [r0, #4]: so a0 is the pointer
            scale,
            &[
                0x1840, // adds r0, r0, r1
                load, 0x4770, // bx lr
            ],
        ];
        read(&code.concat(), &[], ROWS)
    };
    // lsls r2, r1, #1; adds r1, r2, r1; lsls r1, #2
    let by_12 = [0x004a, 0x1851, 0x0089];
    // ldrb r0, [r0, #6]
    let t = at(0x7980, &by_12);
    assert!(t.contains("g[a0.add(a1)].f4[1] as u8"), "{t}");
    // ldrb r0, [r0, #7]; ldrb r0, [r0, #2]
    let t = at(0x79c0, &by_12);
    assert!(t.contains("g[a0.add(a1).u8(7)]"), "{t}");
    let t = at(0x7880, &by_12);
    assert!(t.contains("g[a0.add(a1).u8(2)]"), "{t}");
    // Nothing has elements of 1 byte, and no row is 8: lsls r1, #3.
    let t = at(0x7980, &[]);
    assert!(t.contains("g[a0.nth(a1, 1).u8(6)]"), "{t}");
    let t = at(0x7880, &[0x00c9]);
    assert!(t.contains("g[a0.nth(a1, 8).u8(2)]"), "{t}");
}

/// A byte is read through its wider field only where the code is sure to
/// read or write as much there, or so far from it, each time it gets there.
#[test]
fn a_wider_field_is_read_where_it_is_sure_to_be_aligned() {
    let facts = ROWS.replace("s16 [4]", "u16");
    let whole = |code: &[u16]| {
        let g = game(code, &[], &facts);
        let said = all(&g, &[AT | 1], Level::Tree, 24);
        assert!(!matches!(said[0].1, Said::Differs(_)), "{said:?}");
        let t = text(&g, &lift(&g, AT | 1).unwrap()).text;
        assert_ne!(t.contains(".u8(4)"), t.contains(".f4 as u8"), "{t}");
        t.contains(".f4 as u8")
    };
    // ldrh r2, [r0, #4] before it, or after; ldrb r0, [r0, #4]
    assert!(whole(&[0x8882, 0x8002, 0x7900, 0x4770]));
    assert!(whole(&[0x7901, 0x8882, 0x1888, 0x4770]));
    assert!(!whole(&[0x7900, 0x4770]));
    // Before a loop without end, and before one that may be: ldrb r2, [r0, #4];
    // strb r2, [r0]; then b .
    assert!(!whole(&[0x7902, 0x7002, 0xe7fe]));
    // back: ldrb r3, [r0, #1]; cmp r3, #0; bne back; strh r1, [r0, #4]
    assert!(!whole(&[
        0x7902, 0x7002, 0x7843, 0x2b00, 0xd1fc, 0x8081, 0x4770
    ]));
    // The same with the store in the loop.
    assert!(whole(&[
        0x7902, 0x7002, 0x8081, 0x7843, 0x2b00, 0xd1fb, 0x4770
    ]));
    let either = |then: &[u16], other: &[u16], end: &[u16]| {
        let skip = 0xd100 | then.len() as u16; // bne other
        let over = 0xe000 | (other.len() as u16 - 1); // b end
        // movs r2, #0; movs r3, #0; cmp r1, #0
        let code = [
            &[0x2200, 0x2300, 0x2900, skip][..],
            then,
            &[over],
            other,
            end,
        ];
        whole(&code.concat())
    };
    // ldrh on one way, ldrb on the other: nobody knows of that one.
    assert!(!either(&[0x8883], &[0x7902], &[0x18d0, 0x4770]));
    // On both ways before it, then on one only.
    let byte = [0x7902, 0x18d0, 0x4770]; // ldrb r2, [r0, #4]; adds r0, r2, r3
    assert!(either(&[0x8883], &[0x8103], &byte));
    assert!(!either(&[0x8883], &[0x3301], &byte));
    // ldrh r3, [r0, #3] and more: another step off.
    assert!(!whole(&[0x1cc1, 0x880b, 0x7900, 0x4770]));
    // The next time round it is another: what is read there is no proof.
    let round = [
        0x2300, // movs r3, #0
        0x7902, // back: ldrb r2, [r0, #4]
        0x189b, // adds r3, r3, r2
        0x3002, // adds r0, #2
        0x3901, // subs r1, #1
        0xd1fa, // bne back
        0x8880, // ldrh r0, [r0, #4]
        0x4770, // bx lr
    ];
    assert!(!whole(&round));
}

/// Bits are set in a field also where its byte keeps the lowest, and where
/// the field's own bits are what it is set by: unless something else may
/// have been stored since those were read.
#[test]
fn bits_are_set_by_their_field() {
    let facts = r#"
[function.0x080000d0]
param.0.type = { is = "struct Two *", by = "person" }
[struct.Two]
size = { is = 4, by = "person" }
field.0-0-4.name = { is = "low", by = "person" }
field.0-0-4.type = { is = "u8", by = "person" }
field.0-4-4.name = { is = "high", by = "person" }
field.0-4-4.type = { is = "u8", by = "person" }
field.1-2-1.name = { is = "hidden", by = "person" }
field.1-2-1.type = { is = "u8", by = "person" }
"#;
    let high = [
        0x7802, // ldrb r2, [r0]
        0x0109, // lsls r1, #4
        0x230f, // movs r3, #15
        0x401a, // ands r2, r3
        0x430a, // orrs r2, r1
        0x7002, // strb r2, [r0]
        0x4770, // bx lr
    ];
    let t = read(&high, &[], facts);
    assert!(t.contains("g[a0].set_high(a1"), "{t}");
    let turn = |between: u16| {
        let code = [
            0x7842, // ldrb r2, [r0, #1]
            between, 0x0753, // lsls r3, r2, #29
            0x0fdb, // lsrs r3, #31
            0x2101, // movs r1, #1
            0x404b, // eors r3, r1
            0x009b, // lsls r3, #2
            0x21fb, // movs r1, #0xfb
            0x400a, // ands r2, r1
            0x431a, // orrs r2, r3
            0x7042, // strb r2, [r0, #1]
            0x4770, // bx lr
        ];
        read(&code, &[], facts)
    };
    let t = turn(0x0000);
    assert!(
        t.contains("g[a0].set_hidden(") && t.contains("g[a0].hidden()"),
        "{t}"
    );
    // strb r1, [r1]: who knows where that is.
    let t = turn(0x7009);
    assert!(!t.contains("hidden("), "{t}");
}

/// A loop with two ways in and two round keeps for its caller what it has.
/// It is written from one of them: the other gets what is from there to the
/// head once more, in front of it. That load is then no more often, or in
/// another order, than in the code.
#[test]
fn a_loop_with_two_ways_in_is_written_from_one() {
    let t = read(
        &[
            0xb510, // push {r4, lr}
            0x2300, // movs r3, #0
            0x2900, // cmp r1, #0
            0xd005, // beq m
            0x3301, // l: adds r3, #1
            0x4293, // cmp r3, r2
            0xda05, // bge end
            0x5cc4, // ldrb r4, [r0, r3]
            0x2c00, // cmp r4, #0
            0xd0f9, // beq l
            0x5cc4, // m: ldrb r4, [r0, r3]
            0x2c05, // cmp r4, #5
            0xdbf6, // blt l
            0x1c18, // end: adds r0, r3, #0
            0xbc10, // pop {r4}
            0xbc02, // pop {r1}
            0x4708, // bx r1
        ],
        &[],
        "",
    );
    let want = "\
pub fn f_080000d0(a0: u32, a1: u32, a2: u32, g: &mut Game) -> u32 {
    let mut v1: i32; // 0x080000d8-join-r3
    if a1 == 0 {
        v1 = 0;
        if a0.nth(v1, 1).u8(0).load(g) >= 5 {
            return v1 as u32;
        }
    } else {
        v1 = 0;
    }
    let mut v2: i32; // 0x080000ea-r0
    loop {
        v2 = v1 + 1;
        if a2 as i32 <= v2 {
            break;
        }
        if a0.nth(v1, 1).u8(1).load(g) == 0 {
            v1 = v2;
        } else {
            v1 = v2;
            if a0.nth(v1, 1).u8(0).load(g) >= 5 {
                return v1 as u32;
            }
        }
    }
    v2 as u32
}
";
    assert_eq!(t, want);
}

#[test]
fn an_address_past_an_arrays_end_is_the_arrays() {
    // Two words filled by a call, one of them read back from the end, which
    // is where the function keeps its caller's r4.
    let code = [
        0xb510, // push {r4, lr}
        0xb082, // sub sp, #8
        0x2401, // movs r4, #1
        0x4004, // ands r4, r0
        0x3401, // adds r4, #1
        0x4668, // mov r0, sp
        0xf000, 0xf808, // bl 1f
        0x00a0, // lsls r0, r4, #2
        0xa902, // add r1, sp, #8
        0x1a09, // subs r1, r1, r0
        0x6808, // ldr r0, [r1]
        0xb002, // add sp, #8
        0xbc10, // pop {r4}
        0xbc02, // pop {r1}
        0x4708, // bx r1
        0x2107, // 1: movs r1, #7
        0x6001, // str r1, [r0]
        0x2109, // movs r1, #9
        0x6041, // str r1, [r0, #4]
        0x4770, // bx lr
    ];
    let t = read(&code, &[], "");
    assert!(t.contains("Arr<u8, 8>> = g.local(0);"), "{t}");
    assert!(t.contains("(buf.first().addr() + 8 - ("), "{t}");
}

/// A `bl` to inside its own function, which a jump too far for a `b` is,
/// makes no function of where it goes: not where another such piece goes back
/// from either, which seen alone calls it.
#[test]
fn a_far_jump_stays_in_its_function() {
    let code = [
        0xb510, // push {r4, lr}
        0x2400, // movs r4, #0
        0x1824, // 1: adds r4, r4, r0
        0x3801, // subs r0, #1
        0x2800, // cmp r0, #0
        0xd001, // beq 2f
        0xf000, 0xf804, // bl 3f
        0x1c20, // 2: adds r0, r4, #0
        0xbc10, // pop {r4}
        0xbc02, // pop {r1}
        0x4708, // bx r1
        0x3402, // 3: adds r4, #2
        0xf7ff, 0xfff3, // bl 1b
    ];
    let g = game(&code, &[], "");
    for at in [AT + 4, AT + 24] {
        assert!(!g.blocks.contains_key(&(at | 1)), "{at:#x}");
    }
    let t = checked(&g).text;
    assert!(t.contains("loop") || t.contains("while"), "{t}");
}

/// A table's index that is loaded again after its check has the limit of the
/// first, if the word is as it was; that it is, is told.
#[test]
fn an_index_loaded_again_has_its_limit() {
    let code = [
        0x4a05, // ldr r2, =0x02000000
        0x6811, // ldr r1, [r2]
        0x2901, // cmp r1, #1
        0xd805, // bhi 1f
        0x6810, // ldr r0, [r2]
        0x0080, // lsls r0, r0, #2
        0x4903, // ldr r1, =the table
        0x1840, // adds r0, r0, r1
        0x6800, // ldr r0, [r0]
        0x4687, // mov pc, r0
        0x4770, // 1: bx lr
        0x0000,
    ];
    let at = AT + 2 * code.len() as u32;
    let data = [0x0200_0000, at + 8, AT + 20, AT + 20];
    let g = game(&code, &data, "");
    let l = lift(&g, AT | 1).unwrap();
    let is = crate::tables::INDEX;
    assert!(l.values.assumed.contains(is));
    let said = all(&g, &[AT | 1], Level::Tree, 40);
    let rests = |v: &Verdict| v.trusts == [is];
    assert!(
        matches!(&said[0].1, Said::AgreesIf(v) if rests(v)),
        "{said:?}"
    );
}

/// Of a table's ways out, too, the one that no index leads to is told, though
/// the code there ran.
#[test]
fn a_tables_way_no_run_took_is_told() {
    let code = [
        0x280f, // cmp r0, #15
        0xd808, // bhi 1f
        0x4340, // muls r0, r0
        0x2203, // movs r2, #3
        0x4010, // ands r0, r2: 0 or 1
        0x0080, // lsls r0, r0, #2
        0x4a02, // ldr r2, =the table
        0x1880, // adds r0, r0, r2
        0x6800, // ldr r0, [r0]
        0x4687, // mov pc, r0
        0x2005, // movs r0, #5
        0x4770, // 1: bx lr
    ];
    let at = AT + 2 * code.len() as u32;
    let g = game(&code, &[at + 4, AT + 20, AT + 20, AT + 22, AT + 20], "");
    let said = all(&g, &[AT | 1], Level::Tree, 40);
    let Said::Agrees(v) = &said[0].1 else {
        panic!("{said:?}");
    };
    assert!(v.unreached.is_empty(), "{v:?}");
    assert_eq!(v.untaken.iter().collect::<Vec<_>>(), [&(AT + 18, AT + 22)]);
}

/// A table is as long as the check before its jump says, not one of the same
/// word on some other way.
#[test]
fn a_tables_limit_is_the_check_before_it() {
    let code = [
        0x4a0a, // ldr r2, =0x02000000
        0x2800, // cmp r0, #0
        0xd004, // beq 1f
        0x6811, // ldr r1, [r2]
        0x2907, // cmp r1, #7
        0xd80b, // bhi 2f
        0x2003, // movs r0, #3
        0x4770, // bx lr
        0x6811, // 1: ldr r1, [r2]
        0x2901, // cmp r1, #1
        0xd806, // bhi 2f
        0x6810, // ldr r0, [r2]
        0x0080, // lsls r0, r0, #2
        0x4905, // ldr r1, =the table
        0x1840, // adds r0, r0, r1
        0x6800, // ldr r0, [r0]
        0x4687, // mov pc, r0
        0x46c0, 0x4770, // 2: bx lr
        0x2009, // movs r0, #9
        0x4770, // bx lr
        0x0000,
    ];
    let at = AT + 2 * code.len() as u32;
    let g = game(&code, &[0x0200_0000, at + 8, AT + 36, AT + 38], "");
    let said = all(&g, &[AT | 1], Level::Tree, 40);
    let Said::AgreesIf(v) = &said[0].1 else {
        panic!("{said:?}");
    };
    assert_eq!(v.trusts, [crate::tables::INDEX]);
    assert!(v.unreached.is_empty() && v.untaken.is_empty(), "{v:?}");
}

/// A variable that not every way sets: the code goes on with what its caller
/// had in r4, which is nobody's, and whatever comes of it is no fault.
#[test]
fn a_variable_not_set_on_some_way_is_told() {
    // push {r4, lr}; cmp r0, #0; beq 1f; movs r4, #1; 1: `then`;
    // pop {r4}; pop {r1}; bx r1
    let code = |then: &[u16]| {
        let all = [
            &[0xb510, 0x2800, 0xd000, 0x2401],
            then,
            &[0xbc10, 0xbc02, 0x4708],
        ];
        all.concat()
    };
    // r1 = 0x02000000
    let base = [0x2102, 0x0609];
    // [r1] = r4
    let kept = [&base[..], &[0x600c]].concat();
    // [r1, #8] = [r1, r4 & 3] & 1, a byte: two words out of four do the same.
    let found = [0x2203, 0x4014, 0x5d08, 0x2201, 0x4010, 0x7208];
    let found = [&base[..], &found].concat();
    // r0 = [r1]; [r1] = r4 where r0 isn't 0: another r0 than where r4 is set.
    let other = [&base[..], &[0x6808, 0x2800, 0xd000, 0x600c]].concat();
    for (then, out) in [(kept, true), (found, true), (other, true)] {
        let g = game(&code(&then), &[], "");
        let said = all(&g, &[AT | 1], Level::Tree, 40);
        let Said::AgreesIf(v) = &said[0].1 else {
            panic!("{said:?}");
        };
        assert_eq!(v.trusts, ["0x080000d8-join-r4 is set wherever it is used"]);
        assert_eq!(v.not_set.is_some_and(|n| n > 0), out, "{v:?}");
        let t = text(&g, &lift(&g, AT | 1).unwrap()).text;
        assert!(t.contains("= uninit();"), "{t}");
    }
    // [r1] = r4 where r0 isn't 0, as where r4 is set: no way leads from where
    // it isn't to there. And the same by r3, which is 1 there, and else 0.
    let set = code(&[&base[..], &[0x2800, 0xd000, 0x600c]].concat());
    let by_flag = [
        0xb510, 0x2300, 0x2800, 0xd001, 0x2401, 0x2301, 0x2102, 0x0609, 0x2b00, 0xd000, 0x600c,
        0xbc10, 0xbc02, 0x4708,
    ];
    for code in [&set[..], &by_flag] {
        let g = game(code, &[], "");
        let said = all(&g, &[AT | 1], Level::Tree, 40);
        assert!(matches!(said[0].1, Said::Agrees(_)), "{said:?}");
    }
    // push {r4, lr}; 1: cmp r1, r0; bne 2f; r4 = r1; 2: r1 -= 1; cmp r1, #0;
    // bne 1b; r0 = r4; pop {r4}; pop {r1}; bx r1: set in a loop, or not.
    let sought = [
        0xb510, 0x4281, 0xd100, 0x1c0c, 0x3901, 0x2900, 0xd1f9, 0x1c20, 0xbc10, 0xbc02, 0x4708,
    ];
    let g = game(&sought, &[], "");
    let t = text(&g, &lift(&g, AT | 1).unwrap()).text;
    assert!(t.contains("= uninit();"), "{t}");
    // r0 = r4; bx lr. And push {r4, lr}; 1: stm r1!, {r0}; r4 -= 1;
    // cmp r4, #0; bne 1b; pop {r4}; pop {r0}; bx r0. Who reads r4 was given
    // it, but not who puts it by first: that is a local.
    let count = [
        0xb510, 0xc101, 0x3c01, 0x2c00, 0xd1fb, 0xbc10, 0xbc01, 0x4700,
    ];
    let g = game(&[0x1c20, 0x4770], &[], "");
    let t = text(&g, &lift(&g, AT | 1).unwrap()).text;
    assert!(t.contains("(r4: u32)"), "{t}");
    let g = game(&count, &[], "");
    let t = text(&g, &lift(&g, AT | 1).unwrap()).text;
    assert!(!t.contains("r4: u32") && t.contains("uninit()"), "{t}");
}

/// The short way to tell an address in memory says what the long one does,
/// of whatever an address can be made of.
#[test]
fn an_address_is_judged_the_same_in_few_steps() {
    use crate::inputs::Rng;
    use crate::value::{Bin, Op, Where};
    let g = crate::lift::tests::settled("");
    let empty = crate::lift::values(&g, 0x0800_000d).unwrap();
    let mut seen = std::collections::BTreeMap::new();
    for seed in 0..3000 {
        let (mut r, mut f) = (Rng(seed), empty.clone());
        f.ops = [
            0,
            1,
            0x40,
            0x0200_0000,
            0x0400_0000,
            0x0800_1000,
            0x0d00_0000,
        ]
        .map(Op::Const)
        .into();
        f.ops.extend([
            Op::Sp(-8),
            Op::Param(0),
            Op::Undef(crate::value::Why::Said("")),
        ]);
        for _ in 0..12 {
            let n = f.ops.len();
            let [a, b, c] = [(); 3].map(|()| r.below(n));
            f.add(match r.below(8) {
                0..3 => Op::Bin(Bin::Add, a, b),
                3 => Op::Bin(Bin::Sub, a, b),
                4 => Op::Copy(a),
                5 => Op::Sel(c, a, b),
                6 => Op::Bin(Bin::And, a, b),
                // Some round a loop.
                _ => Op::Phi(vec![(0, a), (1, r.below(n + 1))]),
            });
        }
        for v in 0..f.ops.len() {
            let all = f.in_memory(v, &|_, _| Where::Unknown);
            let few = f.by_itself(v, 8);
            assert!(few.is_none_or(|w| w == all), "{seed}: {few:?}, not {all:?}");
            *seen.entry((few.is_some(), all)).or_insert(0) += 1;
        }
    }
    assert!(
        seen.len() == 6 && seen.values().all(|&n| n > 100),
        "{seen:?}"
    );
}

/// Code that is copied to work RAM and jumped to with the frame as it is goes
/// on there, and is the function's own; m4a's mixer is like that.
#[test]
fn a_jump_to_a_copy_goes_on_there() {
    let code = [
        0xb510, 0xb082, // push {r4, lr}; sub sp, #8
        0x9000, 0x4c0a, // str r0, [sp]; ldr r4, =the copy's source
        0x1c20, 0x490a, // adds r0, r4, #0; ldr r1, =where it goes
        0x4a0a, 0xdf0b, // ldr r2, =8 halves; swi 0x0b (CpuSet)
        0x9800, 0x1c41, // ldr r0, [sp]; adds r1, r0, #1
        0x9101, 0x4b09, // str r1, [sp, #4]; ldr r3, =there, in Thumb
        0x4718, 0x46c0, // bx r3; nop
        // What is copied: ldr r0, [sp]; ldr r1, [sp, #4]; cmp r0, #3; bhi 1f;
        // adds r0, r1; 1: add sp, #8; pop {r4, pc}; nop
        0x9800, 0x9901, 0x2803, 0xd800, 0x1840, 0xb002, 0xbd10, 0x46c0, 0x0000, 0x0000,
    ];
    let from = AT + 28;
    let of = |what: &str| format!("{what}, by = \"person\" }}\n");
    let facts = format!("[function.{AT:#010x}]\n")
        + &of("takes = { is = 1")
        + &of("returns = { is = \"u32\"");
    let g = game(&code, &[from, 0x0300_1000, 8, 0x0300_1001], &facts);
    // Where the cartridge has it, it is nobody's.
    assert!(
        !g.blocks.contains_key(&(from | 1)),
        "{:x?}",
        g.blocks.keys()
    );
    let l = lift(&g, AT | 1).unwrap();
    let t = text(&g, &l).text;
    assert!(!t.contains("call("), "{t}");
    let said = all(&g, &[AT | 1], Level::Tree, 40);
    let Said::Agrees(v) = &said[0].1 else {
        panic!("{said:?} {t}");
    };
    assert!(v.unreached.is_empty(), "{v:?} {t}");
}

/// Who is called from there can't write over it.
#[test]
fn a_callee_that_writes_over_a_copy_is_told() {
    let skips = |to: u32| {
        let code = [
            0xb510, 0xb082, // push {r4, lr}; sub sp, #8
            0x9000, 0x4c0a, // str r0, [sp]; ldr r4, =the copy's source
            0x1c20, 0x490a, // adds r0, r4, #0; ldr r1, =where it goes
            0x4a0a, 0xdf0b, // ldr r2, =8 halves; swi 0x0b (CpuSet)
            0x4b0a, 0x490b, // ldr r3, =there, in Thumb; ldr r1, =`to`
            0x4718, 0x46c0, 0x46c0, 0x46c0, // bx r3; nops
            // What is copied: ldr r0, [sp]; bl 1f; add sp, #8; pop {r4, pc};
            // 1: strh r0, [r1]; bx lr; nop
            0x9800, 0xf000, 0xf802, 0xb002, 0xbd10, 0x8008, 0x4770, 0x46c0, 0x0000, 0x0000,
        ];
        let g = game(&code, &[AT + 28, 0x0300_1000, 8, 0x0300_1001, to], "");
        match all(&g, &[AT | 1], Level::Tree, 40).remove(0).1 {
            Said::Agrees(v) | Said::AgreesIf(v) => v.skips,
            s => panic!("{s:?}"),
        }
    };
    let told = |to| skips(to).keys().any(|w| w.contains("writes over the code"));
    assert!(!told(0x0300_2000) && told(0x0300_1000));
}

/// What code in work RAM calls there is a function of its own.
#[test]
fn what_a_copy_calls_is_a_function() {
    let code = [
        0xb510, 0xb082, // push {r4, lr}; sub sp, #8
        0x9000, 0x4c0a, // str r0, [sp]; ldr r4, =the copy's source
        0x1c20, 0x490a, // adds r0, r4, #0; ldr r1, =where it goes
        0x4a0a, 0xdf0b, // ldr r2, =8 halves; swi 0x0b (CpuSet)
        0x4b0a, 0x4718, // ldr r3, =there, in Thumb; bx r3
        0x46c0, 0x46c0, 0x46c0, 0x46c0, // nops
        // What is copied: ldr r0, [sp]; bl 1f; add sp, #8; pop {r4, pc};
        // 1: adds r0, #5; bx lr; nop
        0x9800, 0xf000, 0xf802, 0xb002, 0xbd10, 0x3005, 0x4770, 0x46c0, 0x0000, 0x0000,
    ];
    let from = AT + 28;
    let g = game(&code, &[from, 0x0300_1000, 8, 0x0300_1001], "");
    let f = 0x0300_100b;
    assert!(g.blocks.contains_key(&f));
    let said = all(&g, &[AT | 1], Level::Tree, 40);
    let Said::Agrees(v) = &said[0].1 else {
        panic!("{said:?}");
    };
    assert!(v.unreached.is_empty(), "{v:?}");
    assert_eq!(
        text(&g, &lift(&g, AT | 1).unwrap())
            .text
            .matches("call(")
            .count(),
        0
    );
}

/// And so is what it calls through a register.
#[test]
fn what_a_copy_calls_by_its_address_is_a_function() {
    let code = [
        0xb510, 0xb082, // push {r4, lr}; sub sp, #8
        0x9000, 0x4c0a, // str r0, [sp]; ldr r4, =the copy's source
        0x1c20, 0x490a, // adds r0, r4, #0; ldr r1, =where it goes
        0x4a0a, 0xdf0b, // ldr r2, =20 halves; swi 0x0b (CpuSet)
        0x4b0a, 0x4718, // ldr r3, =there, in ARM; bx r3
        0x46c0, 0x46c0, 0x46c0, 0x46c0, // nops
    ];
    let there: [u32; 10] = [
        0xe59d_0000, // ldr r0, [sp]
        0xe59f_c018, // ldr r12, =1f
        0xe1a0_e00f, // mov lr, pc
        0xe12f_ff1c, // bx r12
        0xe28d_d008, // add sp, sp, #8
        0xe8bd_4010, // pop {r4, lr}
        0xe12f_ff1e, // bx lr
        0xe280_0005, // 1: add r0, r0, #5
        0xe12f_ff1e, // bx lr
        0x0300_101c,
    ];
    let halves = there.iter().flat_map(|w| [*w as u16, (w >> 16) as u16]);
    // The words that it loads come first.
    let mut code: Vec<u16> = code.into_iter().chain([0; 18]).collect();
    let from = AT + 2 * code.len() as u32;
    let words = [from, 0x0300_1000, 20, 0x0300_1000];
    for (i, w) in words.iter().enumerate() {
        let o = 24 + 2 * i;
        (code[o], code[o + 1]) = (*w as u16, (w >> 16) as u16);
    }
    code.extend(halves);
    let g = game(&code, &[], "");
    assert!(
        g.blocks.contains_key(&0x0300_101c),
        "{:x?}",
        g.blocks.keys()
    );
    let said = all(&g, &[AT | 1], Level::Tree, 40);
    let (Said::Agrees(v) | Said::AgreesIf(v)) = &said[0].1 else {
        panic!("{said:?}");
    };
    assert!(v.unreached.is_empty(), "{v:?}");
}

/// Code that is changed before it runs isn't what the cartridge has, and
/// what is printed is that.
#[test]
fn who_writes_over_a_copys_code_is_refused() {
    let code = [
        0xb510, 0xb082, // push {r4, lr}; sub sp, #8
        0x9000, 0x4c0a, // str r0, [sp]; ldr r4, =the copy's source
        0x1c20, 0x490a, // adds r0, r4, #0; ldr r1, =where it goes
        0x4a0a, 0xdf0b, // ldr r2, =8 halves; swi 0x0b (CpuSet)
        0x490b, 0x800c, // ldr r1, =`to`; strh r4, [r1]
        0x4b09, 0x4718, // ldr r3, =there, in Thumb; bx r3
        0x46c0, 0x46c0, // nops
        // What is copied: ldr r0, [sp]; add sp, #8; pop {r4, pc}; nops
        0x9800, 0xb002, 0xbd10, 0x46c0, 0x46c0, 0x46c0, 0x46c0, 0x46c0, 0x0000, 0x0000,
    ];
    let why = |to: u32| {
        let g = game(&code, &[AT + 28, 0x0300_1000, 8, 0x0300_1001, to], "");
        lift(&g, AT | 1).err().unwrap_or_default()
    };
    assert_eq!(why(0x0300_1002), "writes over the code at 0x03001002");
    assert_eq!(
        why(AT + 2),
        format!("writes over the code at {:#010x}", AT + 2)
    );
    assert!(!why(0x0300_2000).contains("writes over"));
}

/// A BIOS call changes what the BIOS's memory reads as, and a division is
/// printed as no call.
#[test]
fn reads_of_the_bios_are_refused_where_it_divides() {
    let why = |swi: u16| {
        // movs r0, #8; movs r1, #2; `swi`; movs r1, #0; ldr r0, [r1]; bx lr
        let code = [0x2008, 0x2102, swi, 0x2100, 0x6808, 0x4770];
        lift(&game(&code, &[], ""), AT | 1)
            .err()
            .unwrap_or_default()
    };
    assert!(why(0xdf06).starts_with("reads the BIOS's memory"));
    assert_eq!(why(0x46c0), "");
}

/// Code that only such a table leads to is found with it.
#[test]
fn a_tables_own_targets_are_blocks() {
    let code = [
        0x4a06, // ldr r2, =0x02000000
        0x6811, // ldr r1, [r2]
        0x2901, // cmp r1, #1
        0xd805, // bhi 1f
        0x6810, // ldr r0, [r2]
        0x0080, // lsls r0, r0, #2
        0x4904, // ldr r1, =the table
        0x1840, // adds r0, r0, r1
        0x6800, // ldr r0, [r0]
        0x4687, // mov pc, r0
        0x4770, // 1: bx lr
        0x2009, // movs r0, #9
        0x4770, // bx lr
        0x0000,
    ];
    let at = AT + 2 * code.len() as u32;
    let g = game(&code, &[0x0200_0000, at + 8, AT + 20, AT + 22], "");
    assert!(!g.blocks.contains_key(&(AT + 23)));
    let said = all(&g, &[AT | 1], Level::Tree, 40);
    let Said::AgreesIf(v) = &said[0].1 else {
        panic!("{said:?}");
    };
    assert_eq!(v.trusts, [crate::tables::INDEX]);
    assert!(v.unreached.is_empty() && v.untaken.is_empty(), "{v:?}");
}

/// It agrees, and its print says what was checked.
fn agrees(code: &[u16], data: &[u32], facts: &str) {
    let g = game(code, data, facts);
    let said = &all(&g, &[AT | 1], Level::Tree, 20)[0].1;
    assert!(matches!(said, Said::Agrees(_)), "{said:?}");
    let faults = text(&g, &lift(&g, AT | 1).unwrap()).faults;
    assert!(faults.is_empty(), "{faults:?}");
}

#[test]
fn a_join_read_before_it_has_a_variable_is_no_fault() {
    let code = [
        0x2100, // movs r1, #0
        0x2200, // movs r2, #0
        0x2900, // loop: cmp r1, #0
        0xd105, // bne out
        0x0093, // lsls r3, r2, #2
        0x4903, // ldr r1, =0x03000010
        0x58c9, // ldr r1, [r1, r3]
        0x3201, // adds r2, #1
        0x2a04, // cmp r2, #4
        0xd1f7, // bne loop
        0x1c08, // out: adds r0, r1, #0
        0x4770, // bx lr
    ];
    let facts = "[global.0x03000010]\ntype = { is = \"u8 *[4]\", by = \"person\" }\n";
    agrees(&code, &[0x0300_0010], facts);
}

#[test]
fn a_sum_is_compared_with_nothing() {
    let code = |x: u16, y: u16| {
        [
            0x2100, // movs r1, #0
            x,      // ldrsh r1, [r0, r1]
            0x2202, // movs r2, #2
            y,      // ldrsh r2, [r0, r2]
            0x42d1, // cmn r1, r2
            0xdc01, // bgt more
            0x2000, // movs r0, #0
            0x4770, // bx lr
            0x2001, // more: movs r0, #1
            0x4770, // bx lr
        ]
    };
    agrees(&code(0x5e41, 0x5e82), &[], "");
    // ldr r1, [r0]; ldr r2, [r0, #4]: no `i32` is the smallest's negative, so
    // the flags are worked out.
    agrees(&code(0x6801, 0x6842), &[], "");
}

/// How `code` prints where a table of bytes is at 0x02000000, which is a flag
/// too, and a step of a sum in a register's high half.
fn beside_a_heap(code: &[u16], returns: &str) -> String {
    let said = "by = \"person\" }\n";
    let facts = format!(
        "[global.0x02000000]\nname = {{ is = \"heap\", {said}type = {{ is = \"u8[0x1c000]\", {said}\
         [function.0x080000d0]\nreturns = {{ is = \"{returns}\", {said}"
    );
    read(code, &[0x0200_0000, 0x0300_0010], &facts)
}

#[test]
fn a_number_is_not_named_as_an_address() {
    // ((r0 << 20) + 0x02000000 | (r0 << 28) + 0xa0000000) >> 16
    let sum = [
        0x0501, 0x2280, 0x0492, 0x1889, 0x0700, 0x22a0, 0x0612, 0x1880, 0x4308, 0x0c00, 0x4770,
    ];
    // ldr r0, [r0]; r0 & 0x02000000, as it is, and then compared with that
    let flag = [0x6800, 0x2180, 0x0489, 0x4008, 0x4770];
    let both = [
        0x6800, 0x2180, 0x0489, 0x4008, 0x4288, 0xd001, 0x2000, 0x4770, 0x2001, 0x4770,
    ];
    // *r0 |= 0x02000000
    let set = [0x6801, 0x2280, 0x0492, 0x4311, 0x6001, 0x4770];
    for code in [&sum[..], &flag, &both, &set] {
        let t = beside_a_heap(code, "u32");
        assert!(!t.contains("heap"), "{t}");
        assert!(t.contains("0x200"), "{t}");
    }
}

#[test]
fn an_address_keeps_its_name() {
    // r1 = 0x02000000, then ..
    let after = |rest: &[u16]| [&[0x2180, 0x0489][..], rest].concat();
    let all = [
        // r0 + r1 & !3, loaded from: movs r2, #3; bics r0, r2; ldr r0, [r0]
        after(&[0x1840, 0x2203, 0x4390, 0x6800, 0x4770]),
        // (r0 + r1) | 1, loaded from: movs r2, #1; orrs r0, r2; ldrb r0, [r0]
        after(&[0x1840, 0x2201, 0x4310, 0x7800, 0x4770]),
        // stored: str r1, [r0]
        after(&[0x6001, 0x4770]),
        // stored with more: adds r1, #8; str r1, [r0, #4]
        after(&[0x3108, 0x6041, 0x4770]),
        // the low half stored: strh r1, [r0]
        after(&[0x8001, 0x4770]),
        // given back: adds r0, r1, #0
        after(&[0x1c08, 0x4770]),
        // compared: cmp r0, r1; bne; 1, 0
        after(&[0x4288, 0xd101, 0x2001, 0x4770, 0x2000, 0x4770]),
        // passed: push {lr}; adds r0, r1, #0; bl 1f; pop {r1}; bx r1;
        // 1: ldrb r0, [r0]; bx lr
        [
            0xb500, 0x2180, 0x0489, 0x1c08, 0xf000, 0xf802, 0xbc02, 0x4708, 0x7800, 0x4770,
        ]
        .to_vec(),
    ];
    for code in all {
        for returns in ["u8 *", "u32"] {
            let t = beside_a_heap(&code, returns);
            assert!(t.contains("heap"), "{t}");
        }
    }
}

/// A word that is passed may be an address, whatever C calls it, and a
/// function's is one; less than a word is none.
#[test]
fn what_is_passed_as_a_word_keeps_its_name() {
    // push {lr}; ldr r0, =what; bl 1f; pop {r1}; bx r1; nop; nop; 1: adds r0, #1;
    // bx lr
    let code = [
        0xb500, 0x4804, 0xf000, 0xf804, 0xbc02, 0x4708, 0x46c0, 0x46c0, 0x1c40, 0x4770,
    ];
    let print = |what: u32, is: &str| {
        let facts = format!(
            "[global.0x02000000]\nname = {{ is = \"heap\", by = \"person\" }}\n\
             type = {{ is = \"u8[0x1c000]\", by = \"person\" }}\n\
             [function.0x080000e0]\nparam.0.type = {{ is = \"{is}\", by = \"person\" }}\n"
        );
        let t = game(&code, &[what], &facts);
        text(&t, &lift(&t, AT | 1).unwrap()).text
    };
    assert!(print(0x0200_0000, "u32").contains("heap"));
    assert!(print(0x0200_0000, "u8 *").contains("heap"));
    assert!(!print(0x0200_0000, "u16").contains("heap"));
    for is in ["void (*)(void)", "u32", "u16"] {
        assert!(print(AT | 1, is).contains("func!("));
    }
}
