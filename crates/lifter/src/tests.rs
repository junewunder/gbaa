//! Small made-up functions through every level: checked beside the ARM
//! interpreter, and read as they print.

use crate::check::{Level, Said, all};
use crate::facts::file::Doc;
use crate::game::Game;
use crate::lift::{lift, text};
use crate::mem::Mem;
use crate::print::Text;
use codegen::names::sha1_hex;

const AT: u32 = 0x0800_00d0;

/// A ROM that starts the Thumb function `code`, then has `data`, and what
/// a facts file says of it.
fn game(code: &[u16], data: &[u32], facts: &str) -> Game {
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
    let mut g = Game::of(rom, vec![], doc).unwrap();
    assert_eq!(g.wrong, [""; 0]);
    g.settle();
    g
}

/// How it prints, once it has been seen to do what its code does.
fn read(code: &[u16], data: &[u32], facts: &str) -> String {
    read_all(code, data, facts).text
}

fn read_all(code: &[u16], data: &[u32], facts: &str) -> Text {
    let g = game(code, data, facts);
    let k = AT | 1;
    let said = all(&g, &[k], Level::Tree, 40, &Mem::new(g.rom));
    let t = text(&g, &lift(&g, k).unwrap());
    let agrees = matches!(said[0].1, Said::Agrees(_));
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
        t.contains(": i16 = *v1.i16(0x3c) + 1; // 0x080000dc-r0"),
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
    let Text { text: t, uses } = read_all(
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
        ": Ptr<Actor>)",
        "a0.state == 2 { // 2: DYING?\n",
        "a0.state = IDLE;\n",
        "a0.u16(8); // Actor.8: timer; Actor.fa: before?\n",
        "D_03000010 = 3; // D_03000010: lives?\n",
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
    let said = all(&g, &ks, Level::Tree, 40, &Mem::new(g.rom));
    let agree = said.iter().filter(|s| matches!(s.1, Said::Agrees(_)));
    assert_eq!(agree.count(), ks.len(), "{said:?}");
    let print = |k: &u32| text(&g, &lift(&g, *k).unwrap()).text;
    let t: Vec<String> = ks.iter().map(print).collect();
    let t = t.join("\n");
    let have = include_str!("../../guest/tests/printed/mod.rs");
    assert!(have.ends_with(&format!("// ----\n\n{t}")), "it prints\n{t}");
}
