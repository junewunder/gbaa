use super::*;

const LIFT: &str = "\
use crate::*;

/// Reads {r0}; returns {}.
pub fn UpdateTrack(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> { x_08001851(g, Regs::call(sp, a)) }
pub fn x_08001851(g: &mut Game, s: Regs) -> Result<[u32; 4], Exit> {
    let mut r0 = s.r[0];
    // dwarf r0: var_1
                // src/audio.c:661
                let v2: u32 = r13;

                let v4: u32 = v2;
                // src/audio.c:668
                if v4 == 0 {
                // src/audio.c:661
                r0 = 1;
                }
    Ok([r0, 0, 0, 0])
}
pub fn x_08001bf1(g: &mut Game, s: Regs) -> (u32, u32) { unk_1bf0(g, s.r[13], s.r[0]) }
pub fn unk_1bf0(g: &mut Game, mut r13: u32, p: u32) -> (u32, u32) {
                // src/audio.c:700
    (p, r13)
}
fn helper() -> u32 {
    3
}
";

#[test]
fn a_line_note_is_one_word_that_ends_in_a_line() {
    assert!(is_line_note("    // c/switch/main.c:42"));
    for not in [
        "// sp+8: x",
        "// r4: keyInput",
        "// c/main.c:",
        "c/main.c:42",
    ] {
        assert!(!is_line_note(not), "{not}");
    }
}

#[test]
fn functions_are_named_and_their_lines_counted() {
    let f = fn_lines([LIFT]);
    assert_eq!(
        f,
        vec![
            FnLines {
                name: "UpdateTrack".into(),
                lines: 7,
                source_lines: 2
            },
            FnLines {
                name: "unk_1bf0".into(),
                lines: 1,
                source_lines: 1
            },
        ]
    );
}

#[test]
fn the_median_and_the_worst() {
    let f = |n: &str, l, s| FnLines {
        name: n.into(),
        lines: l,
        source_lines: s,
    };
    let (m, w) = worst(vec![f("a", 4, 1), f("b", 2, 1), f("c", 9, 3), f("d", 1, 1)]);
    assert_eq!(m, 2.5);
    assert_eq!(w[0].name, "a");
    assert_eq!(w[1].name, "c");
    let (m, _) = worst(vec![f("a", 4, 1), f("b", 2, 1), f("c", 9, 3)]);
    assert_eq!(m, 3.0);
}

#[test]
fn the_map_offers() {
    let map = r#"
[map]
rom_sha1 = "x"
[functions]
0x080003a5 = { name = "AgbMain", size = 288 }
0x080004c5 = { name = "Other", size = 20 }
[locals]
0x08000541 = [
  { name = "callback", reg = 0 },
]
0x08000685 = [
  { name = "i", reg = 1 },
  { name = "dmaRegs", reg = 0 },
]
[lines]
0x080003a4 = 90
0x080003aa = 94
[values."ABILITY"]
file = "a.h"
names = [
  { name = "ABILITY_NONE", value = 0 },
  { name = "ABILITY_STENCH", value = 1 },
]
[values."B"]
names = [{ name = "B_X", value = 0 }]
"#;
    assert_eq!(
        offer(map, 7).unwrap(),
        Offer {
            functions: 2,
            lines: 2,
            locals: 3,
            values: 3,
            c_lines: 7
        }
    );
}

#[test]
fn the_report_names_its_functions() {
    let r = "x\nnames (gbaa-lift --names): 2612 of 2624 functions named; 1934 data named\n";
    assert_eq!(functions_named(r), Some((2612, 2624)));
    assert_eq!(functions_named("nothing"), None);
}

fn score(lines: u64, median: f64) -> Score {
    Score {
        name: "g".into(),
        note: "a note".into(),
        lift: [
            ("lines".to_string(), lines),
            ("line_notes".to_string(), 5),
            ("proven_types_agree".to_string(), lines / 10),
            ("proven_types_disagree".to_string(), 2),
            ("proven_types_unproven".to_string(), 8),
        ]
        .into_iter()
        .collect(),
        functions_named: 3,
        functions: 4,
        offer: Offer {
            functions: 4,
            lines: 10,
            locals: 0,
            values: 0,
            c_lines: 50,
        },
        run: String::new(),
        fns_noted: 2,
        median,
        worst: vec![FnLines {
            name: "Worst".into(),
            lines: 9,
            source_lines: 1,
        }],
        results: Results {
            found: 3,
            void: 2,
            void_agree: 1,
            one: 1,
            one_agree: 1,
            several: 1,
            four: 0,
        },
        leftovers: Default::default(),
        new_form: false,
    }
}

/// What no note or count is there for is no number, and no change.
#[test]
fn what_the_new_form_has_none_for_is_not_counted() {
    let kinds = ["casts", "names_off_line"].map(|k| (k.to_string(), Default::default()));
    let mut old = score(100, 2.0);
    old.leftovers.kinds = kinds.into();
    let mut new = old.clone();
    new.new_form = true;
    new.leftovers.kinds.remove("names_off_line");
    let of = |g: &Score| Summary {
        commit: "c".into(),
        game: vec![g.clone()],
    };
    let t = table(&of(&new), Some(&of(&old)));
    let row = |has: &str| t.lines().find(|l| l.contains(has)).unwrap();
    for none in NOT_IN_NEW {
        assert!(row(none).ends_with(NOT_COUNTED), "{t}");
    }
    for counted in ["functions named /", "lines / decomp's C lines"] {
        assert!(!row(counted).contains(NOT_COUNTED), "{t}");
    }
    assert!(row("proven ptr types").ends_with(NOT_COUNTED), "{t}");
    let t = leftover_table(&of(&new), Some(&of(&old)));
    let row = |has: &str| t.lines().find(|l| l.starts_with(has)).unwrap();
    assert!(row("C names held off").ends_with(NOT_COUNTED), "{t}");
    assert!(!row("casts").contains(NOT_COUNTED), "{t}");
    assert!(!leftover_line(&of(&new)).contains("names_off_line"));
    let counts = |g: &Score| {
        let text = toml::to_string(&of(g)).unwrap();
        gate::kind_totals(&text).unwrap().remove("g").unwrap()
    };
    let said = gate::changes("g", &counts(&old), &counts(&new));
    assert!(
        said.ends_with(", names_off_line not counted any more"),
        "{said}"
    );
}

#[test]
fn results_are_scored_against_the_prototypes() {
    let map = r#"
[functions]
0x08000101 = { name = "Draw", proto = "void Draw(u8 x)" }
0x08000201 = { name = "Get", proto = "u16 *Get(void)" }
0x08000301 = { name = "Mix", proto = "void Mix(void)" }
0x08000401 = { name = "Big", proto = "u64 Big(void)" }
0x08000501 = { name = "Lone" }
0x08000601 = { name = "Four", proto = "s32 Four(void)" }
"#;
    let lift = "\
pub fn Draw(g: &mut Game, sp: u32, a0: u32) -> Result<(), Exit> { x_08000101(g, Regs::call(sp, [a0, 0, 0, 0])) }
pub fn x_08000101(g: &mut Game, s: Regs) -> Result<(), Exit> {
}
pub fn Get(g: &mut Game, r13: u32) -> u32 {
}
pub fn Mix(g: &mut Game, r13: u32) -> (u32, u32) {
}
pub fn Big(g: &mut Game, r13: u32) -> (u32, u32) {
}
pub fn Lone(g: &mut Game, r13: u32) -> u32 {
}
pub fn Four(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> { x_08000601(g, Regs::call(sp, a)) }
";
    let r = results(map, [lift]).unwrap();
    assert_eq!(
        r,
        Results {
            found: 5,
            void: 2,
            void_agree: 1,
            one: 2,
            one_agree: 1,
            several: 2,
            four: 1,
        }
    );
}

#[test]
fn the_table_against_another_run() {
    let now = Summary {
        commit: "b".into(),
        game: vec![score(100, 2.0)],
    };
    let was = Summary {
        commit: "a".into(),
        game: vec![score(120, 2.5)],
    };
    let t = table(&now, Some(&was));
    assert!(
        t.contains("lines / decomp's C lines           100 (-20) / 50 (2.00x)"),
        "{t}"
    );
    assert!(
        t.contains("line notes / [lines]               5 (0) / 10 (50.0%)"),
        "{t}"
    );
    assert!(t.contains("2.00 of 2 fns (-0.50)"), "{t}");
    assert!(
        t.contains("built and run                      not run"),
        "{t}"
    );
    assert!(
        t.contains("results void, one / prototypes     1 (0) of 2, 1 (0) of 1 / 3 (66.7%)"),
        "{t}"
    );
    assert!(
        t.contains("proven ptr types: agree/not/none   10 (-2), 2 (0), 8 (0) (50.0%)"),
        "{t}"
    );
    assert!(t.contains("g: a note"), "{t}");
    assert!(t.contains("9.0  Worst (9 lines, 1 source lines)"), "{t}");
}

#[test]
fn the_summary_reads_back() {
    let s = Summary {
        commit: "a".into(),
        game: vec![score(1, 1.5)],
    };
    let t = toml::to_string(&s).unwrap();
    assert_eq!(toml::from_str::<Summary>(&t).unwrap(), s);
}

const LEFT_RUST: &str = "\
    let mut r4: u32 = a0; // r5 in a comment
    let v12: u32 = ld32(g, r4 + 8);
    let p = r4;
    let q: Ref<Sprite> = p;
    let s = \"r6 bank_sp(g, r13)\";
    bank_sp(g, r13);
    let r13 = r13.wrapping_sub(16);
    st16(g, r13 - 4, v12 as u16 as u32);
    l.st8(4, 0, 1);
    'b: {
        match r4 {
            0x08001234 | 0x0800123d => break 'b,
            3 => continue 'b,
            _ => {}
        }
    }
    let t = g.at(q).x;
";

#[test]
fn leftovers_count_in_the_lift() {
    use leftovers::count;
    // reg_locals r4 v12; sp: bank_sp, wrapping_sub, `r13 -`; raw: ld32,
    // l.st8 (st16 at `r13 - 4` a stack slot); labels: 'b:, break 'b,
    // continue 'b; code: two arms; copies: r4 (of a0), p, q; casts: two;
    // copies of a local set once: p, q; the number: the arm's 3.
    assert_eq!(
        count(LEFT_RUST, true),
        [2, 3, 2, 3, 2, 3, 2, 0, 0, 2, 0, 1, 0, 1, 0, 0, 3]
    );
}

const LEFT_C: &str = "\
{
    struct Sprite *sprite = &gSprites[i];
    struct Sprite *other = sprite;
    u16 *p = (u16 *)0x06000000;
    u8 n = (u8)(x + 1);
    s32 size = sizeof(u32);
    int y = (a) - b;
    *(vu16 *)BG_PLTT = 0;
    REG_WAITCNT = 3;
    switch (n)
    {
    case 1:
        goto done;
    default:
        break;
    }
    x = n ? 1 : 2; // 'a
    if (c == 'x')
        y = (struct Sprite *)p;
done:
    return;
}";

#[test]
fn leftovers_count_in_c() {
    use leftovers::count;
    // raw: (u16 *)0x06000000, (vu16 *)BG_PLTT; labels: goto, done:;
    // copies: other; casts: four ((u16 *), (u8), (vu16 *), (struct Sprite *));
    // other copies sprite, set once.
    assert_eq!(
        count(LEFT_C, false),
        [0, 0, 2, 2, 0, 1, 4, 0, 0, 1, 0, 0, 0, 0, 0, 0, 2]
    );
}

#[test]
fn locals_typed_unlike_c() {
    let rust = "pub fn F(g: &mut Game) -> u32 {
    let (mut r0, mut species, mut mon) = (s.r[0], s.r[7], 0u32);
    let mut mode: Ref<[t::Evolution; 5]> = Ref::new(s.r[5]);
    let sprite: u32 = r0;
    let mut buf: Local<[u8; 4], 4> = Local::new();
    let rect: Local<t::Bitmap, 8> = Local::new();
    let i: u32 = 0;
    let n = 3;
}";
    let c = "{
    u8 mode;
    u16 species = 0;
    struct Pokemon *mon = &gPlayerParty[0];
    struct Sprite *sprite;
    u8 buf[4];
    struct Bitmap rect;
    int i, j;
    return;
}";
    // mode a Ref, C's u8; mon and sprite u32, C's pointers; species, buf,
    // rect (a stack object either way) and i agree.
    assert_eq!(leftovers::wrong_types(rust, c), (1, 2));
}

#[test]
fn c_functions_are_found() {
    let src = "\
#include \"global.h\"

static void Foo(u8 taskId);
static const u8 sTable[] = {1, 2};

static void Foo(u8 taskId)
{
    if (taskId)
    {
        x();
    }
}

u32 Bar(u32 a,
        u32 b)
{
    return a;
}

void Baz(void) {
    y();
}
";
    let f = leftovers::c_functions(src);
    let names: Vec<&str> = f.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["Foo", "Bar", "Baz"]);
    assert!(f[0].1.starts_with('{') && f[0].1.ends_with('}'));
    assert!(f[0].1.contains("x();"));
    assert!(f[2].1.contains("y();"));
}

#[test]
fn leftovers_score_against_c() {
    let l = leftovers::Func::body;
    let lift = [
        l("A", "let r0 = 1; let r1 = 2; let x = a as u8;"),
        l("B", "let r0 = 1;"),
        l("Twice", "let r0 = 1;"),
        l("Alone", "let r0 = 1;"),
        l("A", "let r9 = 1;"),
    ];
    let c = [
        l("A", "{ u8 x = (u8)a; }"),
        l("B", "{ }"),
        l("Twice", "{ }"),
        l("Twice", "{ }"),
    ];
    let s = leftovers::score(&lift, &c, &Default::default());
    assert_eq!(s.functions, 2);
    let r = &s.kinds["reg_locals"];
    assert_eq!((r.total, r.fns_with, r.median, r.p90), (3, 2, 1.5, 2.0));
    assert_eq!(r.worst[0].name, "A");
    assert_eq!((r.worst[0].lift, r.worst[0].c), (2, 0));
    let k = &s.kinds["casts"];
    assert_eq!((k.total, k.fns_with), (0, 0));
    assert!(k.worst.is_empty());
}

#[test]
fn leftovers_in_one_line() {
    let l = leftovers::Func::body;
    let mut g = score(10, 1.0);
    g.leftovers = leftovers::score(
        &[l("A", "let r0 = 1; let r1 = 2;")],
        &[l("A", "{ }")],
        &Default::default(),
    );
    let s = Summary {
        commit: "abc".into(),
        game: vec![g],
    };
    let line = leftover_line(&s);
    assert!(
        line.starts_with(
            "pret-score abc: leftovers total/median: g (1 fns) reg_locals 2/2 sp_arith 0/0"
        ),
        "{line}"
    );
    assert!(
        line.ends_with("untyped_ptrs 0/0 decl_then_assign 0/0 reg_params 0/0 stack_slots 0/0 names_off_line 0/0 unnamed_numbers 0/0 code_addr_values 0/0 compiler_shapes 0/0 extra_nesting 0/0\n"),
        "{line}"
    );
}

#[test]
fn leftovers_count_hand_built_refs() {
    use leftovers::count;
    let body = "\
let a: u32 = g.get(Ref::<t::Sprite>::to(r5.wrapping_add(0x2020638), 0x8).anims());
let b: u32 = g.get(Ref::<[[t::Evolution; 5]; 412]>::new(gEvolutionTable).idx(species).idx(i).method());
let c: u32 = g.get(Ref::<[t::Task; 16]>::to((gTasks + 0x8) /* 0x03005e08 */, 0x8).idx(v).data());
let d: Ref<u8> = Ref::new((i << 1).wrapping_add(p));
let e: u32 = g.get(Ref::<t::Task>::to(p, f(x.wrapping_add(1))).func());
";
    // a and d are built by hand; b names its elements, c's sum is a
    // constant's name, e's arithmetic is in the offset.
    assert_eq!(count(body, true)[2], 2);
}

/// One kind's count, lift less C, of a small Rust/C pair.
fn left(kind: &str, rust: &str, c: &str) -> (u64, u64) {
    let k = leftovers::KINDS.iter().position(|k| *k == kind).unwrap();
    (
        leftovers::count(rust, true)[k],
        leftovers::count(c, false)[k],
    )
}

#[test]
fn raw_addr_counts_rom_blobs_and_byte_views() {
    let rust = "\
let a: u32 = ROM_082FA8CC[rix(r7.wrapping_add(0x8611370), 0x82fa8cc, 4, 32)];
let b: u32 = g.get(Ref::<[u8; 512]>::to(mon, 0x3).idx(26));
let c: u32 = g.get(Ref::<[u8; 4]>::new(gBattlerSpriteIds).idx(26));
let d: u32 = g.get(Ref::<[u8; 4]>::new(gBattlerSpriteIds).idx(battler));
";
    let c = "{ a = gBitTable[i]; b = mon->level; c = gBattlerSpriteIds[2]; d = gBattlerSpriteIds[battler]; }";
    // The blob, the cast to bytes and the byte read at a fixed index; d
    // indexes a byte array as C does.
    assert_eq!(left("raw_addr", rust, c), (3, 0));
}

#[test]
fn decl_then_assign_counts_dead_starts_and_copies() {
    let rust = "\
let (mut r0, mut cardTop, mut cardHeight) = (s.r[0], 0u32, 0u32);
let mut n: u32 = 0;
let mut species_info: Ref<t::SpeciesInfo> = Ref::new(0);
let mut k: u32 = 0;
n = r0;
species_info = Ref::new(r0);
k = k.wrapping_add(n);
cardHeight = 3;
l8 = cardTop;
mon = r0;
let mon_copy: u32 = mon;
let v14: u32 = v9;
let v9: u32 = r0;
let w: u32 = n;
";
    let c = "{
    u8 i = 0;
    u8 j = 0;
    struct Pokemon *other = mon;
    i = 3;
    j += i;
    n = 2;
    n = 3;
    w = n;
}";
    // Rust: n, species_info and cardHeight are set before they're read
    // (k is read, cardTop too); mon_copy, v14 and v9 copy a local set
    // once (r0 only by the entry's tuple; w copies n, set twice). C: i
    // (`j += i` reads j).
    assert_eq!(left("decl_then_assign", rust, c), (6, 1));
}

#[test]
fn reg_params_counts_register_names_and_extra_results() {
    use leftovers::{Func, score};
    let f = |name: &str, head: &str| Func {
        name: name.into(),
        head: head.into(),
        body: "{ }".into(),
        file: String::new(),
    };
    let lift = [
        f(
            "A",
            "pub fn A(g: &mut Game, mut r13: u32, mut r0: u32, _: u32, count: u32) -> (u32, u32) {",
        ),
        f(
            "B",
            "pub fn B(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> { x_08000101(g, Regs::call(sp, a)) }",
        ),
        f("C", "pub fn C(g: &mut Game, _: u32, r0: u32) -> u32 {"),
    ];
    let c = [
        f("A", "static void A(struct Task *task, u8 id, u8 count)"),
        f("B", "u16 B(u8 windowId, void (*callback)(u8))"),
        f("C", "u32 C(u8)"),
    ];
    let s = score(&lift, &c, &Default::default());
    let got: Vec<(String, u64)> = s.kinds["reg_params"]
        .worst
        .iter()
        .map(|w| (w.name.clone(), w.left()))
        .collect();
    // A: r0 and _ where C names task and id, two results where C's is
    // void; B: the array of four for C's two, four results for one; C:
    // C's parameter has no name.
    assert_eq!(got, [("B".to_string(), 5), ("A".to_string(), 4)]);
}

#[test]
fn stack_slots_split_from_raw_addr() {
    let rust = "\
st32(g, r13.wrapping_add(0x1cu32) & !3, r0);
let v12: u32 = ld32(g, r13);
let v7: u32 = r13.wrapping_add(0x4);
let v10: u32 = ld8(g, v7);
let v7: u32 = r4;
let v11: u32 = ld8(g, v7);
";
    // Three at r13 + K (v7 its alias until set again); the last is raw.
    assert_eq!(left("stack_slots", rust, "{ }"), (3, 0));
    assert_eq!(left("raw_addr", rust, "{ }"), (1, 0));
}

#[test]
fn names_off_line_counts_names_held_past_their_line() {
    let src: leftovers::Func = leftovers::Func {
        name: "F".into(),
        head: "static bool8 F(struct Task *task)".into(),
        body: "{\n    u32 cardTop, cardBottom;\n    s16 i;\n}".into(),
        file: "src/card.c".into(),
    };
    let lines = "\
    cardTop = task->tCardTop;
    for (; i < (s16)cardBottom;
         i++)
    {
";
    let mut sources = kinds::Sources::new();
    sources.insert(
        "src/card.c".into(),
        lines.lines().map(str::to_string).collect(),
    );
    let body = "\
    task = r0;
    // src/card.c:1
    cardTop = v12;
    // src/card.c:2
    let card_bottom: u32 = r9;
    i = 0;
    cardTop = v23 >> 16;
    r5 = 3;
";
    let lift = leftovers::Func {
        name: "F".into(),
        body: body.into(),
        ..Default::default()
    };
    let s = leftovers::score(&[lift], &[src], &sources);
    // Only cardTop under line 2 (whose statement runs on to line 3, so
    // i and cardBottom are on it); task is moved in from r0, r5 a
    // register.
    assert_eq!(s.kinds["names_off_line"].total, 1);
}

#[test]
fn unnamed_numbers_count_compares_arms_args_returns() {
    let rust = "\
let v1: bool = (v0 as i32) > 5;
let v2: bool = v0 == 1;
match v3 { 7 => {} 2 | 3 => {} _ => {} }
Foo(g, r13, 0x10u32, 0x0u32, 0x08001235u32);
g.set(x, 9);
let v4: u32 = prim::sext(v0, 16);
return Ok(4);
";
    let c = "{ if (x > 5) Foo(16, 0); switch (y) { case 7: break; } return TRUE; }";
    // Rust: 5, the arms' 7, 2 and 3, the argument 0x10, the return's 4 (a
    // method's 9, sext's 16 and a code address left out). C: 5, 16, 7.
    assert_eq!(left("unnamed_numbers", rust, c), (6, 3));
}

#[test]
fn code_addr_values_count_thumb_addresses_and_r14() {
    let rust = "\
CreateTask(g, r13, 0x80fcc89u32, 0x0u32);
let v57: bool = callback == 0x8007429;
r14 = 0x08001000;
let a: u32 = ROM_082FA8CC[rix(r7, 0x82fa8cc, 4, 32)];
match pc { 0x08001235 => {} _ => {} }
";
    // Two Thumb addresses and the return address; the blob's base is
    // data, the arm is code_matches'.
    assert_eq!(left("code_addr_values", rust, "{ }"), (3, 0));
}

#[test]
fn compiler_shapes_count_bottom_tests_and_ranges() {
    let rust = "\
'l6: loop {
    i = i + 1;
    if v51 {
        continue 'l6;
    }
    break 'l6;
}
loop {
    x = 1;
    if !c {
        break;
    }
}
loop {
    if !c {
        break;
    }
    x = 1;
}
match v { 1..=7 | 9..=0xff => {} _ => {} }
for r0 in (0_u32..=0x300).step_by(16) {}
";
    let c = "{ do { x++; } while (x < 3); switch (y) { case 1 ... 7: break; } for (i = 0; i < 3; i++) {} }";
    // Two loops tested at the bottom (the third at the top) and two
    // ranges; C: a do and a range.
    assert_eq!(left("compiler_shapes", rust, c), (4, 2));
}

#[test]
fn nesting_counts_control_flow_not_braces() {
    let depth = |rust, c| left("extra_nesting", rust, c);
    let c = leftovers::c_functions("void f(void) {\n#if 1\nif (a) while (b) g();\n#endif\n}");
    assert_eq!(depth("while a { if b {} }", &c[0].1), (2, 2));
    assert_eq!(
        depth(
            "match a { _ => loop {} }",
            "switch (a) default: while (a) f();"
        ),
        (3, 3)
    );
    let chain = "if (a) f(); else if (b) g(); else h();";
    assert_eq!(depth("if a {} else if b {} else {}", chain), (1, 1));
    assert_eq!(depth("if a {} else { if b {} else {} }", chain), (2, 1));
    assert_eq!(
        depth(
            "if a && { let b = f(); b } { g(); }",
            "if (a) if (b) f(); else g(); else h();"
        ),
        (1, 2)
    );
    assert_eq!(
        depth(
            "match a { 0 => f(), 1 | 2 => { if b {} }, _ => {} }",
            "switch (a) { case 0: break; case 1: case 2: f(); if (b) g(); break; default: h(); }"
        ),
        (3, 3)
    );
    assert_eq!(
        depth(
            "'exit: { 'again: loop { for i in xs { break 'exit; } } }",
            "do for (i=0; i<n; i++) while (f(i)) g(); while (a); if (b) h();"
        ),
        (3, 3)
    );
}

#[test]
fn extra_nesting_clamps_each_function_before_summing() {
    let f = leftovers::Func::body;
    let mut g = score(10, 1.0);
    g.leftovers = leftovers::score(
        &[f("Deep", "if a {} else { if b {} }"), f("Shallow", "f();")],
        &[
            f("Deep", "{ if (a) f(); else if (b) g(); }"),
            f("Shallow", "{ while (a) if (b) f(); }"),
        ],
        &Default::default(),
    );
    let s = Summary {
        commit: "abc".into(),
        game: vec![g],
    };
    let totals = gate::kind_totals(&toml::to_string(&s).unwrap()).unwrap();
    let kinds = &totals["g"].kinds;
    let (base, head, _) = gate::totals(kinds, kinds, &["extra_nesting".into()]).unwrap();
    assert_eq!((base, head), (1, 1));
}

#[test]
fn nesting_selects_one_conditional_header() {
    let depth = |c| left("extra_nesting", "", c).1;
    let shared_body = "\
#ifdef BUGFIX
    if (a)
#else
    if (b)
#endif
        f();
    else
        g();
";
    assert_eq!(depth(shared_body), 1);

    let nested = "\
#ifdef UBFIX
    if (a)
#endif
#ifndef BUGFIX
    #if defined(DEBUG)
        if (b)
    #elif defined(REGION_JP)
        if (c)
    #else
        while (d)
    #endif
#endif
        f();
";
    assert_eq!(depth(nested), 1);

    let first_true = "\
#if 0
    if (a)
#elif !defined(BUGFIX)
    if (b) while (c)
#elif 1
    if (d)
#else
    if (e)
#endif
    f();
";
    assert_eq!(depth(first_true), 2);

    let paired_braces = "\
if (a) {
#ifndef BUGFIX
}
#endif
#ifdef BUGFIX
}
#endif
while (b) if (c) f();
";
    assert_eq!(depth(paired_braces), 2);
}

#[test]
fn nesting_after_statement_macros_without_semicolons() {
    let depth = |c| left("extra_nesting", "", c).1;
    assert_eq!(depth("M(a, b) if (c) { if (d) f(); } else { g(); }"), 2);
    assert_eq!(depth("M(a) for (i = 0; i < n; i++) { if (b) f(); }"), 2);
    assert_eq!(depth("if (a) { if (b) M(c) else f(); }"), 2);
    assert_eq!(depth("if (a) M(b) else while (c) f();"), 2);
    assert_eq!(depth("M(a) do M(b) while (c);"), 1);
    assert_eq!(
        depth("M(a) switch (b) { case 1: M(c) default: if (d) f(); }"),
        3
    );
    assert_eq!(depth("M(if (a) if (b) f();, b[default]) while (c) g();"), 1);
    assert_eq!(depth("else f(); int a[] = {1, 2}; if (c) g();"), 1);
}

/// What the new lifter prints counts as what today's does: an address with an
/// offset, a pointer's type, a register's name, its one result.
#[test]
fn the_new_form_counts_as_the_old() {
    use leftovers::{Func, score, wrong_types};
    let rust = "let mon: Ptr<t::Mon> = p.cast(); let v1: u32 = at(0x0e005555).u8(0).load(g);
        mon.u16(8).store(v1 as u16, g); g[gMain].state.store(shl(v1, 24), g); f(24);";
    assert_eq!(left("raw_addr", rust, "{ }").0, 2);
    assert_eq!(left("unnamed_numbers", rust, "{ }").0, 1);
    assert_eq!(wrong_types(rust, "{ u32 mon; u8 *v1; }"), (1, 1));
    // C's `s16 x;` whose address is taken.
    let x = "let x: Ptr<i16> = g.local(0);";
    assert_eq!(wrong_types(x, "{ s16 x; }"), (0, 0));
    let text = "\
#[stack(0x8)]
pub fn A(a0: u8, str2: Ptr<u8>, g: &mut Game) -> Result<u8, Exit> { // str2: str
    return Ok(0);
}

pub fn B(g: &mut Game) {
    A(1, g);
}
";
    let names: Vec<String> = crate::lift_functions([text])
        .into_iter()
        .map(|f| f.0)
        .collect();
    assert_eq!(names, ["A", "B"]);
    let heads = crate::lift_heads([text]);
    let of = |name: &str, head: &str| Func {
        name: name.into(),
        head: head.into(),
        body: "{ }".into(),
        file: String::new(),
    };
    let lift = [of("A", &heads["A"]), of("B", &heads["B"])];
    let c = [of("A", "u8 A(u8 id, u8 *str)"), of("B", "void B(void)")];
    let s = score(&lift, &c, &Default::default());
    assert_eq!(s.kinds["reg_params"].total, 1);
    let map = "[functions]\n1 = { name = \"A\", proto = \"u8 A(u8)\" }\n2 = { name = \"B\", proto = \"void B(void)\" }\n";
    let r = crate::results(map, [text]).unwrap();
    assert_eq!((r.found, r.void_agree, r.one_agree), (2, 1, 1));
}

/// The lines are both forms', without the stand-ins; a head with no result
/// gives none back, whatever it takes.
#[test]
fn the_new_forms_lines_are_counted() {
    let dir = std::env::temp_dir().join(format!("pret-score-lines-{}", std::process::id()));
    let put = |at: &str, text: &str| {
        let at = dir.join(at);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    };
    let standin = "pub fn A(g: &mut Game) {\n    crate::bridge::enter(g, 0)\n}\n";
    put("src/fns.rs", &format!("{standin}pub fn B() {{\n}}\n"));
    put(
        "game/src/code/a.rs",
        "pub fn A() {\n    b();\n    c();\n}\n",
    );
    assert_eq!(all_lines(&dir, 105).unwrap(), 105);
    put("src/bridge.rs", "");
    assert_eq!(all_lines(&dir, 105).unwrap(), 105 - 3 + 4);
    std::fs::remove_dir_all(&dir).unwrap();

    let map = "[functions]\n0x08000101 = { name = \"A\", proto = \"void A(void)\" }\n";
    for head in ["pub fn A() {", "pub fn A(x: u32, g: &mut Game) {"] {
        let r = results(map, [format!("{head}\n}}\n").as_str()]).unwrap();
        assert_eq!((r.found, r.void_agree), (1, 1), "{head}");
    }
}

#[test]
fn a_stand_in_is_no_code() {
    let text = "pub fn A(g: &mut Game, sp: u32, a: [u32; 4]) -> Result<[u32; 4], Exit> {
    // Calls 0x08000201.
    crate::bridge::enter(g, sp, a, game::entries::e_08000101)
}

pub fn B(g: &mut Game) {
    g.x();
}
";
    let own = crate::without_standins(text);
    assert_eq!(own, "\npub fn B(g: &mut Game) {\n    g.x();\n}\n");
}
