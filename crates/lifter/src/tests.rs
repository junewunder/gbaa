//! Small made-up functions through every level: checked beside the ARM
//! interpreter, and read as they print.

use crate::bridge::bridge;
use crate::check::{Level, Said};
use crate::facts::file::Doc;
use crate::game::Game;
use crate::lift::{lift, text};
use crate::mem::Mem;
use crate::print::Text;
use crate::tree::{Callee, K, Place, Root, S, Step, T, X, int, unused};
use crate::value::Bin;
use crate::views::{all, check_tree};
use codegen::names::sha1_hex;
use codegen::types::Ty;
use std::collections::BTreeSet;
use std::path::Path;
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
        "",
    );
    assert!(!t.contains(" as "), "{t}");
    assert!(
        t.contains(": i16 = v1.i16(0x3c).load(g) + 1; // 0x080000dc-r0"),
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
        "g[a0].state == 2 { // 2: DYING?\n",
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
        "(state2: u32, x: u32, x2: u32, g: &mut Game) { // state2: state; x2: x\n",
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
    let guest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../guest");
    let dir = std::env::temp_dir().join(format!("gbaa-crate-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rustc = |args: &[&str], from: &Path| {
        let out = Command::new("rustc")
            .env("RUSTUP_AUTO_INSTALL", "0")
            .args(["--edition=2024", "-L"])
            .arg(&dir)
            .arg("--out-dir")
            .arg(&dir)
            .args(args)
            .arg(from)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    const META: [&str; 2] = ["--crate-type=rlib", "--emit=metadata"];
    let of = |name: &str| guest.join("..").join(name).join("src/lib.rs");
    let word = ["--crate-type=proc-macro", "--extern=proc_macro"];
    let wrong = rustc(
        &[&["--crate-name=guest_macros"], &word[..]].concat(),
        &of("guest-macros"),
    );
    assert_eq!(wrong, "");
    let wrong = rustc(
        &[&["--crate-name=guest", "--extern=guest_macros"], &META[..]].concat(),
        &of("guest"),
    );
    assert_eq!(wrong, "");
    let lr: BTreeSet<u32> = [ks[1]].into();
    for (ks, missing, lr) in [
        (&ks[..], 0, BTreeSet::new()),
        (&ks[..1], 1, BTreeSet::new()),
        (&ks[..1], 1, lr),
    ] {
        let c = bridge(&mut g, ks, &guest, &lr).unwrap();
        assert_eq!(c.files.contains_key("src/returns.rs"), !lr.is_empty());
        assert_eq!((c.calls.len(), c.missing.len()), (ks.len(), missing));
        // What isn't here is in their table, as they are told.
        let told = c.files["standins.toml"].contains("// Calls 0x");
        assert_eq!(told, missing == 1);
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
        crate::whole::write(&c.files, &dir).unwrap();
        let wrong = rustc(
            &[&["--crate-name=game", "--extern=guest"], &META[..]].concat(),
            &dir.join("src/lib.rs"),
        );
        assert_eq!(wrong, "", "{code}");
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
    crate::whole::write(&c.files, &dir).unwrap();
    let wrong = rustc(
        &[&["--crate-name=game", "--extern=guest"], &META[..]].concat(),
        &dir.join("game/src/lib.rs"),
    );
    assert_eq!(wrong, "", "{entries}");
    std::fs::remove_dir_all(&dir).unwrap();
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
    let want = "while a0.u32(0).load(g) == 0 {\n        g.idle()?;\n    }\n    g.waited()?;\n    Ok(())\n}";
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

/// A build takes what agrees, and not what agrees only if a guess is right.
#[test]
fn only_what_agrees_is_taken() {
    let form = |code: &[u16], facts: &str| {
        let g = game(code, &[0x0300_0010], facts);
        crate::forms::forms(&g, &[AT | 1], 40, &Default::default())[0]
            .stays
            .clone()
    };
    // adds r0, #1; bx lr
    assert_eq!(form(&[0x3001, 0x4770], ""), None);
    // ldr r0, =0x03000010; movs r1, #0; str r1, [r0]; bx lr
    let clears = [0x4801, 0x2100, 0x6001, 0x4770, 0x0000, 0x0000];
    let why = form(&clears, "");
    assert_eq!(why.as_deref(), Some("agrees only if a guess is right"));
    let void = |by: &str| {
        let sure = if by == "person" {
            ""
        } else {
            ", sure = 90, why = \"x\""
        };
        format!("[function.0x080000d0]\nreturns = {{ is = \"void\", by = \"{by}\"{sure} }}\n")
    };
    assert_eq!(form(&clears, &void("person")), None);
    let why = form(&clears, &void("agents"));
    assert_eq!(why.as_deref(), Some("agrees only if a guess is right"));
}

/// Who reads a register as it came needs all its callers in today's form,
/// which hands it on.
#[test]
fn who_hands_a_register_on_stays() {
    let code = [
        0xb500, // push {lr}
        0xf000, 0xf802, // bl middle
        0xbc01, // pop {r0}
        0x4700, // bx r0
        0xb500, // middle: push {lr}
        0xf000, 0xf802, // bl reads
        0xbc01, // pop {r0}
        0x4700, // bx r0
        0x4801, // reads: ldr r0, =0x03000010
        0x6007, // str r7, [r0]
        0x4770, // bx lr
        0x0000, //
    ];
    let g = game(&code, &[0x0300_0010], "");
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    let all = crate::forms::forms(&g, &ks, 20, &Default::default());
    let why: Vec<_> = all.iter().map(|f| f.stays.as_deref()).collect();
    let between = Some("is between a register and who reads it as it came");
    assert_eq!(why, [between; 3]);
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

/// Nor is a result in r3, which only code written by hand has, one that a
/// function in the new form gives.
#[test]
fn what_gives_more_than_r0_stays() {
    let code = [
        0xb500, // push {lr}
        0xf000, 0xf803, // bl next
        0x1c18, // adds r0, r3, #0
        0xbc02, // pop {r1}
        0x4708, // bx r1
        0x680b, // next: ldr r3, [r1]
        0x4770, // bx lr
    ];
    let g = game(&code, &[], "");
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    let all = crate::forms::forms(&g, &ks, 20, &Default::default());
    let next = all.last().unwrap().stays.as_deref();
    assert_eq!(next, Some("is called for more than a result in r0"));
}

/// Neither do those it calls in turn or goes on in, or whose reader has
/// another fault; and a register goes down through what isn't converted.
#[test]
fn registers_are_followed_all_the_way() {
    let stay = |code: &[u16]| {
        let g = game(code, &[0x0300_0010], "");
        let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
        let all = crate::forms::forms(&g, &ks, 20, &Default::default());
        let taken = all.iter().filter(|f| f.stays.is_none()).map(|f| f.k);
        assert_eq!(taken.collect::<Vec<_>>(), [0; 0]);
    };
    // r3, by a call in between.
    stay(&[
        0xb500, 0xf000, 0xf803, // push {lr}; bl mid
        0x1c18, 0xbc02, 0x4708, // adds r0, r3, #0; pop {r1}; bx r1
        0xb500, 0xf000, 0xf802, // mid: push {lr}; bl inner
        0xbc02, 0x4708, // pop {r1}; bx r1
        0x680b, 0x4770, // inner: ldr r3, [r1]; bx lr
    ]);
    // r3, by a jump in between.
    stay(&[
        0xb500, 0xf000, 0xf805, // push {lr}; bl mid
        0x1c18, 0xbc02, 0x4708, // adds r0, r3, #0; pop {r1}; bx r1
        0x46c0, 0x46c0, //
        0x3101, 0xe003, // mid: adds r1, #1; b inner
        0xb500, 0xf000, 0xf801, 0xbd00, // push {lr}; bl inner; pop {pc}
        0x680b, 0x4770, // inner: ldr r3, [r1]; bx lr
    ]);
    // r3, read by what has another fault first.
    stay(&[
        0xb500, 0xf000, 0xf804, // push {lr}; bl next
        0x1c18, 0xdf06, 0xbc02, 0x4708, // adds r0, r3, #0; swi 6; pop {r1}; bx r1
        0x46c0, //
        0x680b, 0x4770, // next: ldr r3, [r1]; bx lr
    ]);
    // r7, through what isn't converted.
    stay(&[
        0xb500, 0xf000, 0xf802, 0xbc01, 0x4700, // push {lr}; bl mid; pop {r0}; bx r0
        0xb500, 0xdf06, 0xf000, 0xf803, 0xbc01, 0x4700, // mid: push {lr}; swi 6; bl reads; ..
        0x46c0, //
        0x4801, 0x6007, 0x4770, 0x0000, // reads: ldr r0, [pc, #4]; str r7, [r0]; bx lr
    ]);
    // r12.
    stay(&[
        0xb500, 0xf000, 0xf802, 0xbc01, 0x4700, // push {lr}; bl mid; pop {r0}; bx r0
        0xb500, 0xf000, 0xf802, 0xbc01, 0x4700, // mid: push {lr}; bl reads; pop {r0}; bx r0
        0x4801, 0x4661, 0x6001, 0x4770, // reads: ldr r0, [pc, #4]; mov r1, r12; str r1, [r0]
    ]);
}

/// Which functions of a program stay, from the first on.
fn staying(code: &[u16], data: &[u32], facts: &str) -> Vec<bool> {
    let g = game(code, data, facts);
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    let all = crate::forms::forms(&g, &ks, 20, &Default::default());
    all.iter().map(|f| f.stays.is_some()).collect()
}

/// What reads a register that a call left stays, as does who left it, also
/// where it is so on one path only, or only passed on.
#[test]
fn what_reads_a_register_a_call_left_stays() {
    let one_path = [
        0xb510, // push {r4, lr}
        0x1c0c, // adds r4, r1, #0
        0x2305, // movs r3, #5
        0x2800, // cmp r0, #0
        0xd001, // beq over
        0xf000, 0xf803, // bl sets
        0x6023, // over: str r3, [r4]
        0xbd10, // pop {r4, pc}
        0x46c0, // nop
        0x680b, // sets: ldr r3, [r1]
        0x4770, // bx lr
    ];
    assert_eq!(staying(&one_path, &[], ""), [true, true]);
    let passed = [
        0xb500, // push {lr}
        0xf000, 0xf803, // bl sets
        0xf000, 0xf804, // bl uses
        0xbd00, // pop {pc}
        0x680b, // sets: ldr r3, [r1]
        0x4770, // bx lr
        0x46c0, // nop
        0x6003, // uses: str r3, [r0]
        0x4770, // bx lr
    ];
    assert_eq!(staying(&passed, &[], "")[..2], [true, true]);
    // Past one that leaves it alone.
    let past = [
        0xb500, // push {lr}
        0xf000, 0xf805, // bl sets
        0xf000, 0xf805, // bl other
        0x1c18, // adds r0, r3, #0
        0xbc02, // pop {r1}
        0x4708, // bx r1
        0x680b, // sets: ldr r3, [r1]
        0x4770, // bx lr
        0x3001, // other: adds r0, #1
        0x4770, // bx lr
    ];
    assert_eq!(staying(&past, &[], "")[..2], [true, true]);
    // By a stub, to an address the code has.
    let stub = [
        0xb510, // push {r4, lr}
        0x4c03, // ldr r4, =sets
        0xf000, 0xf806, // bl stub
        0x1c18, // adds r0, r3, #0
        0xbc10, // pop {r4}
        0xbc02, // pop {r1}
        0x4708, // bx r1
        0x00ed, 0x0800, // sets
        0x4720, // stub: bx r4
        0x46c0, 0x46c0, 0x46c0, // nop
        0x680b, // sets: ldr r3, [r1]
        0x4770, // bx lr
        0xb500, // push {lr}
        0xf7ff, 0xfffb, // bl sets
        0xbd00, // pop {pc}
    ];
    assert_eq!(staying(&stub, &[], "")[..2], [true, true]);
}

/// `bl` at halfword `at` of a program to halfword `to`.
pub(crate) fn bl(at: i32, to: i32) -> [u16; 2] {
    let off = to - at - 2;
    [
        0xf000 | (off >> 11) as u16 & 0x7ff,
        0xf800 | off as u16 & 0x7ff,
    ]
}

/// Nor is a register of a call through a pointer, of the BIOS's division, or
/// of code written by hand, or the flags, ever junk where it is read.
#[test]
fn what_else_a_call_leaves_stays() {
    let d = 0x0300_0000;
    // By a pointer nobody knows: ldr r1, [r0]; adds r0, #1; bx lr.
    let [a, b] = bl(3, 10);
    let by_pointer = [
        0xb510, // push {r4, lr}
        0x4c07, // ldr r4, =held
        0x6824, // ldr r4, [r4]
        a, b,      // bl stub
        0x1840, // adds r0, r0, r1
        0xbc10, // pop {r4}
        0xbc02, // pop {r1}
        0x4708, // bx r1
        0x46c0, // nop
        0x4720, // stub: bx r4
        0x46c0, // nop
        0x6801, // held: ldr r1, [r0]
        0x3001, // adds r0, #1
        0x4770, // bx lr
        0x46c0, // nop
    ];
    let data = [AT + 36, AT + 25];
    assert!(staying(&by_pointer, &data, "").iter().all(|x| *x));
    // The division's r3, passed on.
    for swi in [0xdf06, 0xdf07] {
        let ([a, b], [c, d]) = (bl(1, 6), bl(3, 8));
        let code = [
            0xb500, a, b, c, d,      // push {lr}; bl divides; bl uses
            0xbd00, // pop {pc}
            swi, 0x4770, // divides: swi 6; bx lr
            0x6003, 0x4770, // uses: str r3, [r0]; bx lr
        ];
        assert_eq!(staying(&code, &[], "")[..2], [true, true]);
    }
    // The flags: adds r0, #1; cmp r0, #5; bx lr.
    let [a, b] = bl(1, 8);
    let flags = [
        0xb500, a, b,      // push {lr}; bl compares
        0xd001, // beq over
        0x4b03, // ldr r3, =0x03000000
        0x6018, // str r0, [r3]
        0xbd00, // over: pop {pc}
        0x46c0, // nop
        0x3001, 0x2805, 0x4770, 0x46c0,
    ];
    assert_eq!(staying(&flags, &[d, d], ""), [true, true]);
    // One that unconverted code reads after its own use: movs r3, #5;
    // str r3, [r1]; bx lr.
    let ([a, b], [c, e]) = (bl(1, 7), bl(3, 10));
    let by_hand = [
        0xb500, a, b, c, e,      // push {lr}; bl first; bl uses
        0xbd00, // pop {pc}
        0x46c0, // nop
        0x2305, 0x600b, 0x4770, // first
        0x6003, // uses: str r3, [r0]
        0x2103, 0xdf30, 0x4770, // movs r1, #3; swi 0x30; bx lr
    ];
    assert_eq!(staying(&by_hand, &[], "")[..2], [true, true]);
}

/// It is followed through what comes in between: a tail jump, another call, a
/// wrapper. What C has no way to ask for is scratch.
#[test]
fn what_a_call_left_is_followed() {
    let d = 0x0300_0000;
    // A wrapper that ends in a jump by a pointer: ldr r3, =held; ldr r3, [r3];
    // bx r3. The held one: ldr r1, [r0]; adds r0, #1; bx lr.
    let [a, b] = bl(1, 6);
    let tail = [
        0xb500, a, b, 0x1840, // push {lr}; bl wrapper; adds r0, r0, r1
        0xbd00, 0x46c0, // pop {pc}
        0x4b01, 0x681b, 0x4718, 0x46c0, 0x46c0, 0x46c0, // wrapper
        0x6801, 0x3001, 0x4770, 0x46c0, // held
    ];
    assert!(staying(&tail, &[AT + 36, AT + 25], "").iter().all(|x| *x));
    // What a call by a pointer left, given to one that is known.
    let ([a, b], [c, e]) = (bl(3, 12), bl(5, 14));
    let given = [
        0xb510, 0x4c09, 0x6824, // push {r4, lr}; ldr r4, =held; ldr r4, [r4]
        a, b, c, e, // bl stub; bl uses
        0xbc10, 0xbc02, 0x4708, 0x46c0, 0x46c0, // pop {r4}; pop {r1}; bx r1
        0x4720, 0x46c0, // stub: bx r4
        0x6001, 0x4770, // uses: str r1, [r0]; bx lr
        0x6801, 0x3001, 0x4770, 0x46c0, // held
    ];
    assert!(staying(&given, &[AT + 44, AT + 33], "")[2]);
    // Two words of which the maker looks at the second, by a wrapper.
    let ([a, b], [c, e], [f, h]) = (bl(1, 6), bl(3, 14), bl(7, 10));
    let two = [
        0xb500, a, b, c, e, 0xbd00, // push {lr}; bl wrapper; bl uses; pop {pc}
        0xb500, f, h, 0xbd00, // wrapper: push {lr}; bl makes; pop {pc}
        0x6801, 0x6041, // makes: ldr r1, [r0]; str r1, [r0, #4]
        0x1c48, 0x4770, // adds r0, r1, #1; bx lr
        0x1840, 0x4b01, 0x6018, 0x4770, // uses: adds r0, r0, r1; ..
    ];
    assert_eq!(staying(&two, &[d, d], "")[..3], [true; 3]);
    // Flags that the next one leaves alone: adds r0, #1; cmp r0, #5; bx lr.
    let ([a, b], [c, e]) = (bl(1, 10), bl(3, 14));
    let flags = [
        0xb500, a, b, c, e, // push {lr}; bl compares; bl moves
        0xd001, 0x4b04, 0x6018, // beq over; ldr r3, =0x03000000; str r0, [r3]
        0xbd00, 0x46c0, // over: pop {pc}
        0x3001, 0x2805, 0x4770, 0x46c0, // compares
        0x4680, 0x4770, // moves: mov r8, r0; bx lr
    ];
    assert_eq!(staying(&flags, &[d, d], "")[..2], [true, true]);
    // A struct copied by words, then a call by a pointer with an argument.
    let ([a, b], [c, e]) = (bl(1, 10), bl(6, 14));
    let copies = [
        0xb500, a, b, // push {lr}; bl copies
        0x4a06, 0x6812, 0x2001, // ldr r2, =0x03000000; ldr r2, [r2]; movs r0, #1
        c, e, 0xbd00, 0x46c0, // bl stub; pop {pc}
        0xc908, 0xc008, 0x4770, 0x46c0, // ldm r1!, {r3}; stm r0!, {r3}; bx lr
        0x4710, 0x46c0, // stub: bx r2
    ];
    assert!(!staying(&copies, &[d, d], "")[1]);
}

/// So is an argument that goes on into RAM, or that is passed by one that isn't
/// converted; and two words of a result, whatever is said of the arguments.
#[test]
fn what_a_call_left_is_followed_where_code_ends() {
    let d = 0x0300_0100;
    let ([a, b], [c, e]) = (bl(1, 6), bl(3, 8));
    let ram = [
        0xb500, a, b, c, e, 0xbd00, // push {lr}; bl first; bl goes_on; pop {pc}
        0x680b, 0x4770, // first: ldr r3, [r1]; bx lr
        0x4a01, 0x4710, 0x46c0, 0x46c0, // goes_on: ldr r2, =d; bx r2
    ];
    assert!(staying(&ram, &[d, d], "")[1]);
    // A branch past every value there is goes nowhere.
    let tree = [
        0xb500, a, b, c, e, 0xbd00, // push {lr}; bl first; bl tests; pop {pc}
        0x680b, 0x4770, // first: ldr r3, [r1]; bx lr
        0x7800, 0x2801, 0xd005, // tests: ldrb r0, [r0]; cmp r0, #1; beq out
        0x2801, 0xdc03, 0x2800, 0xd001, // cmp r0, #1; bgt out; cmp r0, #0; beq out
        0xe001, 0x46c0, // b on; nop
        0x4770, 0x46c0, // out: bx lr; nop
        0x4770, // on: bx lr
    ];
    assert!(!staying(&tree, &[], "")[1]);
    // A call that the BIOS doesn't have keeps the caller from being converted.
    let ([a, b], [c, e]) = (bl(1, 8), bl(3, 12));
    let divides = [
        0xb500, a, b, c, e, // push {lr}; bl first; bl uses
        0x2103, 0xdf30, 0xbd00, // movs r1, #3; swi 0x30; pop {pc}
        0x2205, 0x600a, 0x4770, 0x46c0, // first: movs r2, #5; str r2, [r1]; bx lr
        0x6002, 0x4770, // uses: str r2, [r0]; bx lr
    ];
    assert!(staying(&divides, &[], "")[1]);
    // Two words that are looked at too, to a call by a pointer.
    let ([a, b], [c, e]) = (bl(1, 10), bl(5, 14));
    let two = [
        0xb500, a, b, // push {lr}; bl makes
        0x4a05, 0x6812, c, e, 0xbd00, 0x46c0, 0x46c0, // ldr r2, =d; ldr r2, [r2]; bl stub
        0x6801, 0x6041, 0x1c48, 0x4770, // makes: ldr r1, [r0]; str r1, [r0, #4]; ..
        0x4710, 0x46c0, // stub: bx r2
    ];
    let says = |what: &str| format!("[function.0x{:08x}]\n{what}, by = \"person\" }}\n", AT + 20);
    for (what, stays) in [
        ("takes = { is = 1", true),
        ("returns = { is = \"u32\"", false),
    ] {
        assert_eq!(staying(&two, &[d, d], &says(what))[1], stays, "{what}");
    }
}

/// A branch to where discovery has data may be taken: only one that no path
/// takes goes nowhere.
#[test]
fn a_branch_into_data_may_be_taken() {
    let [a, b] = bl(1, 32);
    // push {lr}; bl reads; pop {r1}; mov lr, r1; bx pc; nop
    let code = [0xb500, a, b, 0xbc02, 0x468e, 0x46c0, 0x4778, 0x46c0];
    let arm = |reads: u32| {
        [
            0xe92d_4010, // push {r4, lr}
            0xe1a0_4000, // mov r4, r0
            0xeb00_0005, // bl first
            0xe350_0000, // cmp r0, #0
            0x0a00_0001, // beq x
            0xe8bd_4010, // on: pop {r4, lr}
            0xe12f_ff1e, // bx lr
            0xe584_1000, // x: str r1, [r4]
            0xeaff_fffb, // b on
            0xe590_1000, // first: ldr r1, [r0]
            0xe12f_ff1e, // bx lr
            0xe1a0_0000, // nop
            0x46c0_4778, // reads: bx pc; nop
            reads,
            0xe12f_ff1e, // bx lr
        ]
    };
    // mov r0, #0, or ldr r0, =x
    for reads in [0xe3a0_0000, 0xe51f_0020] {
        let g = game(&code, &arm(reads), "");
        assert!(
            crate::left::left(&g, &Default::default())
                .gives
                .contains(&(AT + 52)),
            "{reads:#x}"
        );
    }
}

/// Who calls one that leaves r4 changed counts on it all the same, so it
/// stays; its own side of a test on r4 would never be reached.
#[test]
fn who_calls_one_that_changes_r4_stays() {
    let [a, b] = bl(2, 12);
    let code = [
        0xb510, 0x2400, a, b, // push {r4, lr}; movs r4, #0; bl sets4
        0x2c00, 0xd101, // cmp r4, #0; bne x
        0x2001, 0xbd10, 0x2002, 0xbd10, // movs r0, #1; pop; x: movs r0, #2; pop
        0x46c0, 0x46c0, // nop
        0x2401, 0x4770, // sets4: movs r4, #1; bx lr
    ];
    assert_eq!(staying(&code, &[], ""), [true, true]);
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

/// Code written by hand passes on what a call through a pointer left. One made
/// from C that only hands it to a call through a pointer doesn't read it; one
/// that stores it does.
#[test]
fn what_is_only_handed_on_is_not_read() {
    let held = |first: u16| {
        let ([a, b], [c, e], [x, y]) = (bl(4, 10), bl(6, 14), bl(17, 12));
        let code = [
            0xb510, 0xdf06, 0x4c09,
            0x6824, // push {r4, lr}; swi 6; ldr r4, =held; ldr r4, [r4]
            a, b, c, e, 0xbd10, 0x46c0, // bl stub; bl uses; pop {r4, pc}
            0x4720, 0x46c0, // stub: bx r4
            0x4710, 0x46c0, // by r2: bx r2
            0xb500, first, 0x6802, x, y,
            0xbd00, // uses: push {lr}; ..; ldr r2, [r0]; bl by r2; pop {pc}
            0x680b, 0x4770, // held: ldr r3, [r1]; bx lr
        ];
        let data = [AT + 48, (AT + 40) | 1];
        let g = game(&code, &data, "");
        crate::left::left(&g, &Default::default())
            .gives
            .contains(&((AT + 40) | 1))
    };
    assert!(!held(0x46c0)); // nop
    assert!(held(0x6003)); // str r3, [r0]
}

/// The same where its summary stopped before it knew, where it isn't converted
/// for another reason, and where it is one of two that are called.
#[test]
fn who_may_call_one_that_changes_r4_stays() {
    let returns = format!("[function.0x{AT:08x}]\nreturns = {{ is = \"u32\", by = \"person\" }}\n");
    let first = |code: &[u16], data: &[u32]| staying(code, data, &returns)[0];
    let [a, b] = bl(2, 12);
    let calls = |callee: &[u16]| {
        let code = [
            0xb510, 0x2400, a, b, // push {r4, lr}; movs r4, #0; bl callee
            0x2c00, 0xd101, // cmp r4, #0; bne x
            0x2001, 0xbd10, 0x2002, 0xbd10, // movs r0, #1; pop; x: movs r0, #2; pop
            0x46c0, 0x46c0, // nop
        ];
        [&code, callee].concat()
    };
    assert!(first(&calls(&[0x2401, 0x4700]), &[])); // movs r4, #1; bx r0
    let arm = [
        0xe3a0_4001, // mov r4, #1
        0x0590_1000, // ldreq r1, [r0]
        0xe12f_ff1e, // bx lr
        0xe1a0_0000, // nop
    ];
    assert!(first(&calls(&[0x4778, 0x46c0]), &arm)); // bx pc; nop
    let [a, b] = bl(1, 6);
    let drops = [
        0x0590_1000, // ldreq r1, [r0]
        0xe24d_d004, // sub sp, sp, #4
        0xe12f_ff1e, // bx lr
        0xe1a0_0000, // nop
    ];
    // push {lr}; bl; add sp, #4; movs r0, #1; pop {pc}; bx pc; nop
    let code = [0xb500, a, b, 0xb001, 0x2001, 0xbd00, 0x4778, 0x46c0];
    assert!(first(&code, &drops));
    let [a, b] = bl(6, 14);
    let two = [
        0xb510, 0x2400, 0x4908, // push {r4, lr}; movs r4, #0; ldr r1, =sets4
        0x2800, 0xd000, 0x4907, // cmp r0, #0; beq over; ldr r1, =leaf
        a, b, // over: bl stub
        0x2c00, 0xd101, // cmp r4, #0; bne x
        0x2001, 0xbd10, 0x2002, 0xbd10, // movs r0, #1; pop; x: movs r0, #2; pop
        0x4708, 0x46c0, // stub: bx r1
        0x2401, 0x4770, // sets4: movs r4, #1; bx lr
        0x4770, 0x46c0, // leaf: bx lr
    ];
    assert!(first(&two, &[(AT + 32) | 1, (AT + 36) | 1]));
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

/// What a call by a pointer may change: all, where one it may be to isn't
/// known; and a BIOS call, what it works with.
#[test]
fn what_is_changed_is_all_that_may_be() {
    let arm = [
        0xe92d_4010, // push {r4, lr}
        0xe59f_4020, // ldr r4, =a
        0xe350_0000, // cmp r0, #0
        0x059f_401c, // ldreq r4, =0x03000100
        0xeb00_0001, // bl stub
        0xe8bd_4010, // pop {r4, lr}
        0xe12f_ff1e, // bx lr
        0xe12f_ff14, // stub: bx r4
        0xe1a0_0000, // nop
        0xe280_0001, // a: add r0, r0, #1
        0xe12f_ff1e, // bx lr
        AT + 4 + 9 * 4,
        0x0300_0100,
        0xe1a0_0000, // nop
    ];
    let more = 1 << 1 | 1 << 2 | 1 << 3 | 1 << 12;
    let either = crate::left::changed(&game(&[0x4778, 0x46c0], &arm, ""));
    assert_eq!(either[&(AT + 4)] & more, more);
    let copies = crate::left::changed(&game(&[0xdf0b, 0x4770], &[], "")); // swi 0x0b; bx lr
    assert_eq!(copies[&(AT + 1)] & more, 0b1110);
}

/// A register that a function leaves alone is there after it: its caller may
/// have put it there.
#[test]
fn a_register_left_alone_is_as_it_came() {
    let [a, b] = bl(2, 6);
    // push {lr}; movs r1, #5; bl adds; str r1, [r0]; pop {pc}
    // adds: adds r0, #4; bx lr
    let code = [0xb500, 0x2105, a, b, 0x6001, 0xbd00, 0x3004, 0x4770];
    let mut g = game(&code, &[], "");
    let guest = std::path::PathBuf::from("../guest");
    let c = crate::bridge::bridge(&mut g, &[AT + 13], &guest, &[].into()).unwrap();
    let entries = &c.files["src/entries.rs"];
    assert!(entries.contains("Ok([r, a[1], a[2], a[3]])"), "{entries}");
}

/// A stub's register that only some paths set again is to either.
#[test]
fn a_call_by_either_of_two_addresses_is_of_both() {
    let arm = [
        0xe92d_4010, // push {r4, lr}
        0xe59f_4024, // ldr r4, =a
        0xe350_0000, // cmp r0, #0
        0x059f_4020, // ldreq r4, =b
        0xeb00_0002, // bl stub
        0xe080_0001, // add r0, r0, r1
        0xe8bd_4010, // pop {r4, lr}
        0xe12f_ff1e, // bx lr
        0xe12f_ff14, // stub: bx r4
        0xe590_1000, // a: ldr r1, [r0]
        0xe12f_ff1e, // bx lr
        0xe1a0_0000, // nop
        AT + 4 + 9 * 4,
        AT + 4 + 15 * 4,
        0xe1a0_0000, // nop
        0xe590_1004, // b: ldr r1, [r0, #4]
        0xe12f_ff1e, // bx lr
    ];
    // bx pc; nop; and there is the ARM code.
    let g = game(&[0x4778, 0x46c0], &arm, "");
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    let all = crate::forms::forms(&g, &ks, 20, &Default::default());
    // Of the first nobody asks more than its result.
    for f in &all[1..] {
        assert!(f.stays.is_some(), "{:#x}", f.k);
    }
}

/// One that is passed on where the one before used it for itself is junk in
/// C too: a prototype that is too wide, an argument left out.
#[test]
fn scratch_passed_on_is_no_result() {
    let code = [
        0xb500, // push {lr}
        0xf000, 0xf803, // bl first
        0xf000, 0xf804, // bl uses
        0xbd00, // pop {pc}
        0x2305, // first: movs r3, #5
        0x600b, // str r3, [r1]
        0x4770, // bx lr
        0x6003, // uses: str r3, [r0]
        0x4770, // bx lr
    ];
    assert!(!staying(&code, &[], "")[1]);
}

/// What an unconverted one calls for its result alone is taken.
#[test]
fn a_result_in_r0_is_no_more() {
    let g = game(
        &[
            0xb500, // push {lr}
            0xf000, 0xf806, // bl next
            0x2103, // movs r1, #3
            0x2200, // movs r2, #0
            0x2300, // movs r3, #0
            0xdf30, // swi 0x30
            0xbc02, // pop {r1}
            0x4708, // bx r1
            0x3001, // next: adds r0, #1
            0x4770, // bx lr
        ],
        &[],
        "",
    );
    let ks: Vec<u32> = g.blocks.keys().copied().filter(|k| *k >= AT).collect();
    let all = crate::forms::forms(&g, &ks, 20, &Default::default());
    let stays: Vec<bool> = all.iter().map(|f| f.stays.is_some()).collect();
    assert_eq!(stays, [true, false]);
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

/// What the holes file of today's lift lets load from where nothing is
/// stays there.
#[test]
fn what_loads_from_nowhere_stays() {
    // ldr r0, [r0]; bx lr
    let g = game(&[0x6800, 0x4770], &[], "");
    for (at, stays) in [(AT, true), (AT + 8, false)] {
        let holes = crate::forms::Told {
            open: [at].into(),
            ..Default::default()
        };
        let form = &crate::forms::forms(&g, &[AT | 1], 20, &holes)[0];
        assert_eq!(form.stays.is_some(), stays, "{:?}", form.stays);
    }
}

/// What the run of the print found to differ stays, and what nobody ran.
#[test]
fn what_differs_in_print_stays() {
    // adds r0, #1; bx lr
    let g = game(&[0x3001, 0x4770], &[], "");
    for (said, stays) in [
        ("same 12", false),
        ("differs: returns 1, not 2", true),
        ("unseen: takes too long", true),
    ] {
        let mut told = crate::forms::Told::default();
        let print = crate::forms::print_of(&g, AT | 1).unwrap();
        told.read_text(&format!("0x080000d0 {print} {said}\n"))
            .unwrap();
        let form = &crate::forms::forms(&g, &[AT | 1], 20, &told)[0];
        assert_eq!(form.stays.is_some(), stays, "{said}: {:?}", form.stays);
    }
    for bad in ["same 12", "0x080000d0 same 12"] {
        assert!(crate::forms::Told::default().read_text(bad).is_err());
    }
    // Said of the print it had before an edit.
    let mut told = crate::forms::Told::default();
    let old = crate::forms::print_of(&game(&[0x3002, 0x4770], &[], ""), AT | 1).unwrap();
    told.read_text(&format!("0x080000d0 {old} same 12\n"))
        .unwrap();
    let edited = &crate::forms::forms(&g, &[AT | 1], 20, &told)[0];
    assert_eq!(edited.stays.as_deref(), Some("nobody ran its text"));
    // A file that says nothing of it, and none.
    let mut told = crate::forms::Told::default();
    let none = &crate::forms::forms(&g, &[AT | 1], 20, &told)[0];
    assert_eq!(none.unseen, ["nobody ran its text"]);
    told.read_text("").unwrap();
    let empty = &crate::forms::forms(&g, &[AT | 1], 20, &told)[0];
    assert!(empty.stays.is_some());
    // b .
    let g = game(&[0xe7fe, 0x46c0], &[], "");
    let ever = &crate::forms::forms(&g, &[AT | 1], 20, &Default::default())[0];
    assert!(
        ever.unseen.iter().any(|u| u == "never comes back"),
        "{:?}",
        ever.stays
    );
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
    assert_eq!(staying(&code, &[0x0300_0010], facts), [false]);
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
    assert_eq!(staying(&code(0x5e41, 0x5e82), &[], ""), [false]);
    // ldr r1, [r0]; ldr r2, [r0, #4]: no `i32` is the smallest's negative, so
    // the flags are worked out.
    assert_eq!(staying(&code(0x6801, 0x6842), &[], ""), [false]);
}

/// A struct for one field of it where not all of it is in one memory.
#[test]
fn a_struct_past_the_end_of_a_memory_is_what_is_there() {
    let (_, from) =
        (crate::bridge::THEIRS.split_once("/// What was read where no memory")).unwrap();
    let (it, _) = from
        .split_once("#[unsafe(no_mangle)]\nfn gbaa_load(")
        .unwrap();
    let around = r#"
use std::cell::RefCell;
use std::collections::HashMap;
mod runtime { pub mod gpio { pub const DATA: u32 = 0xC4; pub const CONTROL: u32 = 0xC8; } }
static ROM: [u8; 0x200] = [7; 0x200];
struct Game { bios_latch: u32 }
struct New { host: *mut () }
/// Each byte tells where it is, and from 0x06010000 each word.
fn ld8(_: &mut Game, a: u32) -> u32 {
    match a >> 24 {
        0 => 0xEE,
        3 => a & 0x7FFF,
        6 if a >= 0x0601_0000 => a >> 2 >> (8 * (a & 3)),
        _ => a + 1,
    }
}
fn main() {
    let mut host = Game { bios_latch: 0x01020304 };
    let mut g = New { host: (&raw mut host).cast() };
    let bytes = |p: *const u8, n: usize| unsafe { std::slice::from_raw_parts(p, n) }.to_vec();
    for n in [4, 7744, 0x4000, 2] {
        let all = bytes(gbaa_far(&g, 0, n), n);
        assert!((0..n).all(|i| all[i] == 4 - i as u8 % 4));
        assert_eq!(bytes(gbaa_far_mut(&mut g, 0, n), n), all);
    }
    assert_eq!(bytes(gbaa_far(&g, 0x0800_0100, 8), 8), [7; 8]);
    assert_eq!(bytes(gbaa_far(&g, 0x0800_01FE, 4), 4), [0xFF, 0, 1, 2]);
    assert_eq!(bytes(gbaa_far(&g, 0x0800_00C6, 2), 2), [0xC7, 0xC8]);
    assert_eq!(bytes(gbaa_far(&g, 0x0300_7FFE, 4), 4), [0xFE, 0xFF, 0, 1]);
    std::panic::set_hook(Box::new(|_| {}));
    let mut stops = |a: u32, n: usize, write: bool| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match write {
            true => drop(gbaa_far_mut(&mut g, a, n)),
            false => drop(gbaa_far(&g, a, n)),
        })).is_err()
    };
    assert!(stops(0x0400_0000, 4, false) && stops(0x3FFC, 8, false));
    assert!(stops(0x0300_7FFE, 4, true) && stops(0x0800_00C4, 2, true));
    assert!(!stops(0x0800_0100, 8, true));
    drop(std::panic::take_hook());
    // Each read is asked for while those around it are held: as printed
    // `g[p].list[g[q].i]` is.
    let g = &g;
    let at = |a: u32| &g[Ptr::<List<4>>(a, PhantomData)];
    let big = |a: u32| &g[Ptr::<List<7744>>(a, PhantomData)];
    let most = |a: u32| &g[Ptr::<List<0x4000>>(a, PhantomData)];
    assert_eq!(at(0x0600_0040).0[at(0x0700_0000).0[1] as usize], 0x43);
    assert_eq!(at(0x0600_0040).0[big(0x0500_0001).0[0] as usize], 0x43);
    assert_eq!(at(0x0600_0040).0[big(0x0500_0000).0[most(0x0700_0000).0[0] as usize] as usize], 0x43);
    let held = [at(0x0600_0010), at(0x0600_0020), at(0x0600_0030)];
    (0..300).for_each(|i| assert_eq!(big(0x0600_0000 + i % 9).0[0] as u32, 1 + i % 9));
    assert_eq!(held.map(|l| l.0[0]), [0x11, 0x21, 0x31]);
    // They are kept once each, and for no longer than they can be held.
    let kept = || APART.with_borrow(|a| a.0.len());
    assert!((12..24).contains(&kept()), "{}", kept());
    forget(&mut New { host: g.host });
    assert_eq!(kept(), 0);
    // Many words, each another: one more is found without a look at all
    // those before it.
    let start = std::time::Instant::now();
    (0..0xC000).for_each(|i| drop(gbaa_far(g, 0x0601_0000 + 4 * i, 4)));
    assert_eq!(kept(), 0xC000);
    assert!(start.elapsed().as_millis() < 1000, "{:?}", start.elapsed());
}
use std::marker::PhantomData;
struct Ptr<T>(u32, PhantomData<T>);
struct List<const N: usize>([u8; N]);
impl<T> std::ops::Index<Ptr<T>> for New {
    type Output = T;
    fn index(&self, p: Ptr<T>) -> &T { unsafe { &*gbaa_far(self, p.0, size_of::<T>()).cast() } }
}
"#;
    let dir = std::env::temp_dir().join(format!("gbaa-far-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("far.rs"), format!("// {it}{around}")).unwrap();
    let mut rustc = Command::new("rustc");
    rustc.env("RUSTUP_AUTO_INSTALL", "0");
    rustc.args([
        "--edition=2024",
        "-Adropping_copy_types",
        "-o",
        "far",
        "far.rs",
    ]);
    assert!(rustc.current_dir(&dir).status().unwrap().success());
    assert!(Command::new(dir.join("far")).status().unwrap().success());
    std::fs::remove_dir_all(&dir).unwrap();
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

/// Facts are told apart by what their files say, and nothing else there.
#[test]
fn a_list_says_with_what_facts_it_was_made() {
    use crate::forms::{NO_FACTS, facts_of};
    let dir = std::env::temp_dir().join(format!("gbaa-facts-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let put = |n: &str, t: &str| std::fs::write(dir.join(n), t).unwrap();
    let of = || facts_of(Some(&dir)).unwrap();
    put("notes.md", "a");
    assert_eq!((&*of(), &*facts_of(None).unwrap()), (NO_FACTS, NO_FACTS));
    put("a.toml", "a");
    let a = of();
    put("notes.md", "b");
    assert!(a == of() && a != NO_FACTS);
    put("a.toml", "b");
    assert_ne!(a, of());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A list is what was written or it is refused, and one that no longer passes
/// is left out of it, by name.
#[test]
fn a_list_older_than_the_lifter_is_held_to_it() {
    use crate::forms::{listed, still};
    let list = "facts: 12ab\n0x08000100 A: new 0123456789abcdef\n\
                0x08000110 B: new unrun (x, y)\n0x08000120 C: newer: no\n";
    let new = [(0x0800_0100, "0123456789abcdef"), (0x0800_0110, "unrun")];
    let new = new.map(|(k, p)| (k, p.to_string())).into();
    assert_eq!(listed(list).unwrap(), ("12ab", new));
    assert!(listed("0x08000100 A: new unrun\n").is_err());
    for bad in [
        "",
        "0x08000120 C: calls one\n",
        "0x08000100 A: new unrun\n0x0800",
        "0x08000100 A: new unrun\nB: new unrun\n",
        "0x08000100 A: new unrun\n0x08000110 B new unrun\n",
        // Which print was run has to be said.
        "0x08000100 A: new\n",
        "0x08000100 A: new (x)\n",
        "0x08000100 A: new 0123\n",
    ] {
        assert!(listed(&format!("facts: none\n{bad}")).is_err(), "{bad:?}");
    }
    // adds r0, #1; bx lr
    let g = game(&[0x3001, 0x4770], &[], "");
    let list = |ks: &[u32], print: &str| ks.iter().map(|&k| (k, print.to_string())).collect();
    let own = crate::forms::print_of(&g, AT | 1).unwrap();
    let of = |ks: &[u32]| still(&g, &list(ks, &own), &Default::default());
    assert_eq!(of(&[AT]), (vec![AT | 1], vec![]));
    // One that nobody ran has no print to hold it to, until someone does.
    let unrun = list(&[AT], "unrun");
    let (take, not) = still(&g, &unrun, &Default::default());
    assert!(take.is_empty() && not[0].1 == "nobody ran its text");
    let ran = crate::forms::Told {
        text: Some([(AT, (own.clone(), "same 1".to_string()))].into()),
        ..Default::default()
    };
    assert_eq!(still(&g, &unrun, &ran), (vec![AT | 1], vec![]));
    let gone = (AT + 0x100, "no function is there".to_string());
    assert_eq!(of(&[AT, AT + 0x100]), (vec![AT | 1], vec![gone]));
    // What is known by now and wasn't when the list was made.
    let told = crate::forms::Told {
        text: Some([(AT, (String::new(), "same 1".to_string()))].into()),
        ..Default::default()
    };
    let (take, not) = still(&g, &list(&[AT], "unrun"), &told);
    assert_eq!((take.len(), not.len()), (0, 1));
    // The print that was run, and the one it had before an edit.
    let print = |x: u16| crate::forms::print_of(&game(&[x, 0x4770], &[], ""), AT | 1).unwrap();
    let of = |x: u16| still(&g, &list(&[AT], &print(x)), &Default::default());
    assert_eq!(of(0x3001), (vec![AT | 1], vec![]));
    let (take, not) = of(0x3002);
    assert!(take.is_empty() && not[0].1.starts_with("its text was never run"));
}

/// Whom it lends a local to that isn't on the list stays in today's form, so
/// it does too.
#[test]
fn what_lends_to_one_that_is_not_listed_stays() {
    use crate::forms::{forms, listed, still};
    // f: push {lr}; sub sp, #4; mov r0, sp; bl g; ldr r0, [sp];
    // add sp, #4; pop {r1}; bx r1; g: movs r1, #7; str r1, [r0]; bx lr
    let code = [
        0xb500, 0xb081, 0x4668, 0xf000, 0xf805, 0x9800, 0xb001, 0xbc02, 0x4708, 0x46c0, 0x2107,
        0x6001, 0x4770,
    ];
    let g = game(&code, &[], "");
    let ks = vec![AT | 1, (AT + 20) | 1];
    assert!(ks.iter().all(|k| g.blocks.contains_key(k)));
    let line = |f: &crate::forms::Form| format!("{:#010x} A: {}\n", f.k & !1, crate::forms::how(f));
    let ran = |k: &u32| {
        let print = crate::forms::print_of(&g, *k).unwrap();
        (k & !1, (print, "same 1".to_string()))
    };
    let told = crate::forms::Told {
        text: Some(ks.iter().map(ran).collect()),
        ..Default::default()
    };
    let all: Vec<String> = forms(&g, &ks, 20, &told).iter().map(line).collect();
    let of = |lines: &[String]| {
        let list = format!("facts: none\n{}", lines.concat());
        still(&g, &listed(&list).unwrap().1, &Default::default())
    };
    assert_eq!(of(&all), (ks.clone(), vec![]));
    assert_eq!(of(&all[1..]).0, ks[1..]);
    let (take, not) = of(&all[..1]);
    assert!(take.is_empty(), "{take:?}");
    assert_eq!(not[0].1, "calls one that borrows its caller's local");
}

/// What `scripts/lift` makes of their crate and ours is one that cargo builds
/// where it lies. The two programs are made-up ones that copy what is there.
#[test]
fn a_lift_with_our_crate_in_it_is_one_cargo_builds() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("gbaa-lift-test-{}", std::process::id()));
    let ours = bridge(
        &mut game(&[0x1840, 0x4770], &[], ""),
        &[AT | 1],
        &repo.join("crates/guest"),
        &[].into(),
    );
    crate::whole::write(&ours.unwrap().files, &dir.join("ours")).unwrap();
    let put = |at: &str, text: &str| {
        let at = dir.join(at);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    };
    put("theirs/src/main.rs", "fn main() {}\n");
    let theirs = "[package]\nname = \"theirs\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
                  [workspace]\n\n[dependencies]\n\n[features]\nguest-pc = []\n";
    put("theirs/Cargo.toml", theirs);
    // bridge ROM --forms LIST --out OUT/game, then ROM OUT --replace FILE.
    let copy = "#!/bin/sh\nhere=$(dirname \"$0\")/../..\n";
    put(
        "target/release/gbaa-read",
        &format!("{copy}mkdir -p \"$6\"; cp -r \"$here\"/ours/. \"$6\"\n"),
    );
    put(
        "target/release/gbaa-lift",
        &format!(
            "{copy}[ -z \"$DIE\" ] || exit 9\nmkdir -p \"$2\"; cp -r \"$here\"/theirs/. \"$2\"\n"
        ),
    );
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::copy(repo.join("scripts/lift"), dir.join("scripts/lift")).unwrap();
    let run = |cmd: &str| {
        let mut sh = Command::new("sh");
        let out = sh.current_dir(&dir).args(["-c", cmd]).output().unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{cmd}: {said}");
    };
    run("chmod +x target/release/*; mkdir out; scripts/lift rom out --forms list");
    let builds = || {
        for of in ["out", "out/game"] {
            run(&format!(
                "cargo metadata --offline --no-deps --format-version 1 --manifest-path {of}/Cargo.toml"
            ));
        }
    };
    builds();
    // Over itself, what is added is there once.
    let main = || std::fs::read_to_string(dir.join("out/src/main.rs")).unwrap();
    run("scripts/lift rom out --forms list");
    builds();
    assert_eq!(main().matches("mod bridge;").count(), 1);
    // One that stops before it writes leaves nothing to build.
    run("! DIE=1 scripts/lift rom out --forms list && ! test -e out/Cargo.toml");
    // A list and replacements of one's own can't be had together.
    run("! scripts/lift rom two --forms list --replace mine && ! test -e two");
    // In today's form again, ours is gone; a folder that isn't ours is not.
    run("scripts/lift rom out --forms list && rm out/src/bridge.rs && scripts/lift rom out");
    run("! test -e out/game && mkdir out/game && scripts/lift rom out && test -e out/game");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// One that reads where its caller goes on is told, at each call, what the
/// machine has in lr.
#[test]
fn who_reads_where_its_caller_goes_on_is_told() {
    let ([a, b], [c, d], [e, f]) = (bl(4, 14), bl(7, 14), bl(10, 14));
    let code = [
        0xb510, // push {r4, lr}
        0x1c04, // adds r4, r0, #0
        0xd002, // beq over
        0x2001, a, b, // movs r0, #1; bl y
        0x2002, c, d, // over: movs r0, #2; bl y
        0x2003, e, f, // movs r0, #3; bl y
        0xbd10, 0x46c0, // pop {r4, pc}
        0x4901, 0x6008, 0x4770, 0x46c0, // y: ldr r1, =0x03000010; str r0, [r1]; bx lr
    ];
    let (mut g, y) = (game(&code, &[0x0300_0010], ""), (AT + 28) | 1);
    let c = bridge(&mut g, &[AT | 1], Path::new("guest"), &[y].into()).unwrap();
    let dir = std::env::temp_dir().join(format!("gbaa-lr-test-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    crate::whole::write(&c.files, &dir).unwrap();
    // The console and the rest are another's.
    let game = "pub use crate::{code::*, externs::*};\npub use words::stack;\npub struct Exit;\n\
                use crate::real::vec::Vec;\n\
                #[derive(Default)]\npub struct Game { pub lr: u32, pub calls: Vec<(u32, u32)> }\n\
                pub fn call(_: u32, a: &[u32], g: &mut Game) -> Result<u32, Exit> {\n    \
                g.calls.push((a[0], g.lr));\n    Ok(0)\n}\n";
    std::fs::write(dir.join("src/game.rs"), game).unwrap();
    let main = format!(
        "#![no_std] // as the game's crate\nextern crate std as real;\n\
         mod code;\nmod externs;\nmod game;\nmod returns;\n\
         mod entries {{ pub const JUNK: [u32; 4] = [9; 4]; }}\n\
         #[unsafe(no_mangle)]\nfn gbaa_goes_on(at: u32, g: &mut game::Game) {{ g.lr = at; }}\n\
         fn main() {{\n    let mut g = game::Game::default();\n    \
         _ = code::f_{AT:08x}(1, &mut g);\n    _ = code::f_{AT:08x}(0, &mut g);\n    \
         externs::f_{:08x}(4, &mut g);\n    real::println!(\"{{:x?}}\", g.calls);\n}}\n",
        AT + 28
    );
    std::fs::write(dir.join("src/main.rs"), main).unwrap();
    // The files stay as they were written, so what they name is here.
    let word = "extern crate proc_macro;\nuse proc_macro::TokenStream;\n\
                #[proc_macro_attribute]\n\
                pub fn stack(_: TokenStream, f: TokenStream) -> TokenStream { f }\n";
    std::fs::write(dir.join("words.rs"), word).unwrap();
    let rustc = |args: &[&str]| {
        let mut rustc = Command::new("rustc");
        rustc.env("RUSTUP_AUTO_INSTALL", "0").current_dir(&dir);
        rustc.args(["--edition=2024", "-Awarnings", "-L", "."]);
        let out = rustc.args(args).output().unwrap();
        match out.status.success() {
            true => String::new(),
            false => String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    };
    assert_eq!(rustc(&["--crate-type=proc-macro", "words.rs"]), "");
    let build = || rustc(&["--extern=words", "-o", "told", "src/main.rs"]);
    assert_eq!(build(), "");
    let out = Command::new(dir.join("told")).output().unwrap();
    let [one, two, three] = [12, 18, 24].map(|n| (AT + n) | 1);
    let want = [(1, one), (2, two), (3, three), (2, two), (3, three), (4, 9)];
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("{want:x?}")
    );
    // A line more above two calls that are as far apart as that: the first
    // would be told where the second goes on.
    for f in std::fs::read_dir(dir.join("src/code")).unwrap() {
        let f = f.unwrap().path();
        let t = std::fs::read_to_string(&f).unwrap();
        std::fs::write(f, format!("// A remark.\n{t}")).unwrap();
    }
    let why = build();
    assert!(why.contains("was edited: have gbaa-read write"), "{why}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// One that goes on in such a one by a jump, where no call says from where,
/// stays. It alone: who calls it properly is still told.
#[test]
fn who_jumps_to_one_that_reads_where_it_was_called_stays() {
    use crate::forms::{Told, forms};
    let [a, b] = bl(7, 12);
    let code = [
        0x3001, 0xe009, // jumps: adds r0, #1; b y
        0x46c0, 0x46c0, 0x46c0, 0x46c0, // nop
        0xb500, a, b, 0xbd00, // calls: push {lr}; bl y; pop {pc}
        0x46c0, 0x46c0, // nop
        0x4901, 0x6008, 0x4770, 0x46c0, // y: ldr r1, =0x03000010; str r0, [r1]; bx lr
    ];
    let mut g = game(&code, &[0x0300_0010, (AT + 12) | 1], "");
    let (jumps, calls, y) = (AT | 1, (AT + 12) | 1, (AT + 24) | 1);
    let told = Told {
        standins: [(y, Some(1))].into(),
        lr: [y].into(),
        ..Default::default()
    };
    let all = forms(&g, &[jumps, calls], 20, &told);
    let why = "goes on in one that reads where it was called, and no call says";
    assert_eq!(all[0].stays.as_deref(), Some(why));
    assert_eq!(all[1].stays, None);
    let c = bridge(&mut g, &[calls], Path::new("guest"), &told.lr).unwrap();
    assert!(c.files["src/returns.rs"].contains(&format!("{:#010x}", (AT + 18) | 1)));
}

/// Of a stand-in its Rust says what it reads, and no fact: what it gives back
/// as it came isn't read.
#[test]
fn a_stand_ins_rust_says_what_it_reads() {
    use crate::forms::reads_of;
    let of = |body: &str| reads_of(&format!("pub fn f(a: [u32; 4]) -> R {{\n{body}\n}}"));
    for (body, reads) in [
        ("Ok(a)", Some(0)),
        ("Ok([0, a[1], a[2], a[3]])", Some(0)),
        ("Ok([a[1], a[1], a[2], a[3]])", Some(2)),
        (
            "st32(g, 4, a[0]); // and a[3]\nOk([a[0], 0, 0, g.a])",
            Some(1),
        ),
        ("go(g, [a[0], a[1], 0, 0])", Some(3)),
        ("let b = a; Ok(b)", None),
        ("Ok([a[n], 0, 0, 0])", None),
        ("let (ea, a_) = (1, 2); Ok([ea, a_, a[0xf], 0])", None),
        ("let (ea, a_) = (1, 2); Ok([ea, a_, 0, 0])", Some(0)),
    ] {
        assert_eq!(of(body), reads, "{body}");
    }
}

/// What a call left for one with a stand-in matters if that reads it; what
/// agents say of its arguments isn't counted on, and a call that passes it
/// fewer stays.
#[test]
fn what_a_stand_in_reads_counts() {
    let ([a, b], [c, d]) = (bl(1, 8), bl(3, 10));
    let code = [
        0xb500, a, b, c, d, 0x2000, 0xbd00,
        0x46c0, // push {lr}; bl sets; bl y; movs r0, #0; pop {pc}
        0x680b, 0x4770, // sets: ldr r3, [r1]; bx lr
        0x4685, 0x4710, 0x46c0, 0x46c0, // y: mov sp, r0; bx r2
    ];
    let y = AT + 20;
    let stays = |by: &str, takes: usize, reads: Option<u32>| {
        let fact = format!(
            "[function.{y:#010x}]\ntakes = {{ is = {takes}, by = {by} }}\n\
             returns = {{ is = \"void\", by = \"person\" }}\n"
        );
        let g = game(&code, &[], &fact);
        let told = crate::forms::Told {
            standins: [(y | 1, reads)].into(),
            ..Default::default()
        };
        let all = crate::forms::forms(&g, &[AT | 1, (AT + 16) | 1], 16, &told);
        all.into_iter().map(|f| f.stays).collect::<Vec<_>>()
    };
    let (person, agents) = ("\"person\"", "\"agents\", sure = 95, why = \"x\"");
    // It reads no r3: nobody is asked.
    assert_eq!(stays(agents, 1, Some(0b0001)), [None, None]);
    // It does.
    let more = |s: Vec<Option<String>>| s.iter().all(|s| s.is_some());
    assert!(more(stays(person, 4, Some(0b1000))));
    // Nobody can tell from its Rust: only a person is believed.
    assert_eq!(stays(person, 1, None), [None, None]);
    assert!(more(stays(agents, 1, None)));
    // No r1 is passed, and it reads one.
    let fewer = stays(person, 1, Some(0b0011));
    assert_eq!(
        fewer[0].as_deref(),
        Some("passes a stand-in fewer than it reads")
    );
}

/// What one call through a pointer leaves and another may read is told of,
/// with both calls: of the function both are in, or if that stays of who
/// leaves it. Not where all that the second may be is known and reads none.
#[test]
fn what_a_pointers_call_leaves_for_another_is_told() {
    let ([a, b], [c, e], [x, y]) = (bl(4, 10), bl(6, 14), bl(17, 12));
    let code = [
        0xb510, 0xdf06, 0x4c0b, 0x6824, // push {r4, lr}; swi 6; ldr r4, =held; ldr r4, [r4]
        a, b, c, e, 0xbd10, 0x46c0, // bl stub; bl uses; pop {r4, pc}
        0x4720, 0x46c0, // stub: bx r4
        0x4710, 0x46c0, // by r2: bx r2
        0xb500, 0x46c0, 0x6802, x, y,
        0xbd00, // uses: push {lr}; ldr r2, [r0]; bl by r2; pop {pc}
        0x680b, 0x4770, // held: ldr r3, [r1]; bx lr
        0x6003, 0x4770, // end: str r3, [r0]; bx lr
    ];
    let data = [AT + 52, (AT + 40) | 1, (AT + 44) | 1];
    let g = game(&code, &data, "");
    let all = crate::forms::forms(&g, &[AT | 1, (AT + 40) | 1], 16, &Default::default());
    assert!(all[0].stays.is_some());
    assert_eq!(all[1].stays, None);
    let note = format!(
        "what the call at {:#010x} leaves in r1 to r3 is there at the one at {:#010x}",
        AT + 10,
        AT + 14
    );
    assert!(all[1].unseen.contains(&note), "{:?}", all[1].unseen);
}

/// The same with the second by an index from a table: what it names is asked
/// whether it reads the register, also where the table is an argument.
#[test]
fn a_tables_functions_are_asked_what_they_read() {
    let told = |end: u16, entry: u32| {
        let ([a, b], [c, e]) = (bl(4, 18), bl(9, 18));
        let code = [
            0xb510, 0x1c0c, 0x6842, 0x46c0, // push {r4, lr}; r4 = r1; ldr r2, [r0, #4]; nop
            a, b, // bl by r2
            0x00a4, 0x4a09, 0x58a2, // lsls r4, #2; ldr r2, =table; ldr r2, [r4, r2]
            c, e, 0x2000, 0xbc10, 0xbc02,
            0x4708, // bl by r2; r0 = 0; pop {r4}; pop {r1}; bx r1
            0x46c0, 0x46c0, 0x46c0, // nop
            0x4710, 0x46c0, // by r2: bx r2
            0x680b, 0x4770, // held: ldr r3, [r1]; bx lr
            end, 0x4770, // end: str r3, [r0], or r0; bx lr
        ];
        let at = AT + 2 * code.len() as u32;
        let data = [at + 8, at + 12, (AT + 40) | 1, (AT + 44) | 1, entry, 0];
        // What is next is somebody's.
        let next = format!(
            "[global.{:#010x}]\ntype = {{ is = \"u32\", by = \"person\" }}\n",
            at + 20
        );
        let g = game(&code, &data, &next);
        let all = crate::forms::forms(&g, &[AT | 1], 16, &Default::default());
        assert_eq!(all[0].stays, None);
        let notes = all[0]
            .unseen
            .iter()
            .filter(|u| u.contains(" is there at the one at "));
        (notes.count(), crate::callers::holes(&g))
    };
    let end = (AT + 44) | 1;
    assert_eq!(told(0x6003, end).0, 1);
    assert_eq!(told(0x6000, end), (0, Default::default()));
    // An entry that is no function known may be anything.
    let (notes, holes) = told(0x6000, 0x0800_0301);
    assert_eq!(notes, 1);
    assert_eq!(holes.into_values().collect::<Vec<_>>(), [[AT + 64]]);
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
    let is = "the index of a table is as it was when it was checked";
    assert!(l.values.assumed.contains(is));
    let said = all(&g, &[AT | 1], Level::Tree, 40);
    assert!(matches!(said[0].1, Said::Agrees(_)), "{said:?}");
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
    let Said::Agrees(v) = &said[0].1 else {
        panic!("{said:?}");
    };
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
        let all = crate::forms::forms(&g, &[AT | 1], 40, &Default::default());
        let stays = all[0].stays.as_deref();
        assert_eq!(stays, Some("uses what not every way sets"));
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
        let all = crate::forms::forms(&g, &[AT | 1], 40, &Default::default());
        assert_eq!(all[0].stays, None);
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
    let l = lift(&g, AT | 1).unwrap();
    let t = text(&g, &l).text;
    assert!(!t.contains("call("), "{t}");
    let said = all(&g, &[AT | 1], Level::Tree, 40);
    let Said::Agrees(v) = &said[0].1 else {
        panic!("{said:?} {t}");
    };
    assert!(v.unreached.is_empty(), "{v:?} {t}");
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
    let Said::Agrees(v) = &said[0].1 else {
        panic!("{said:?}");
    };
    assert!(v.unreached.is_empty() && v.untaken.is_empty(), "{v:?}");
}
