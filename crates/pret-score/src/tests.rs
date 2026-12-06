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
    }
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
    // st16, l.st8; labels: 'b:, break 'b, continue 'b; code: two arms;
    // copies: r4 (of a0), p, q; casts: two.
    assert_eq!(count(LEFT_RUST, true), [2, 3, 3, 3, 2, 3, 2, 0, 0]);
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
    // copies: other; casts: four ((u16 *), (u8), (vu16 *), (struct Sprite *)).
    assert_eq!(count(LEFT_C, false), [0, 0, 2, 2, 0, 1, 4, 0, 0]);
}

#[test]
fn locals_typed_unlike_c() {
    let rust = "pub fn F(g: &mut Game) -> u32 {
    let (mut r0, mut species, mut mon) = (s.r[0], s.r[7], 0u32);
    let mut mode: Ref<[t::Evolution; 5]> = Ref::new(s.r[5]);
    let sprite: u32 = r0;
    let mut buf: Local<[u8; 4], 4> = Local::new();
    let i: u32 = 0;
    let n = 3;
}";
    let c = "{
    u8 mode;
    u16 species = 0;
    struct Pokemon *mon = &gPlayerParty[0];
    struct Sprite *sprite;
    u8 buf[4];
    int i, j;
    return;
}";
    // mode a Ref, C's u8; mon and sprite u32, C's pointers; species, buf
    // and i agree.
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
    let l = |n: &str, b: &str| (n.to_string(), b.to_string());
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
    let s = leftovers::score(&lift, &c);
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
    let l = |n: &str, b: &str| (n.to_string(), b.to_string());
    let mut g = score(10, 1.0);
    g.leftovers = leftovers::score(&[l("A", "let r0 = 1; let r1 = 2;")], &[l("A", "{ }")]);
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
        line.ends_with("casts 0/0 wrong_types 0/0 untyped_ptrs 0/0\n"),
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
