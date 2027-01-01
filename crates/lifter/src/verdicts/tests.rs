use super::*;
use crate::facts::Spot;
use crate::lift::tests::settled;
use crate::value::{Bin, Op, V};

const MAIN: u32 = 0x0800_000d;
const GET: u32 = 0x0800_0025;

/// Every key there is, and the shelf's name.
fn keys(g: &Game, level: Level) -> (String, BTreeMap<u32, Rests>) {
    let ks: Vec<u32> = g.blocks.keys().copied().collect();
    (shelf(g, level, RUNS), rests(g, &ks, level))
}

/// Which of the two functions have another key after `change`, and whether
/// the shelf is another.
fn changed(level: Level, change: impl FnOnce(&mut Game)) -> (bool, bool, bool) {
    let mut g = settled("");
    let (shelf, was) = keys(&g, level);
    change(&mut g);
    let (now, is) = keys(&g, level);
    let of = |k: u32| was[&k].key.as_ref().unwrap() != is[&k].key.as_ref().unwrap();
    (of(MAIN), of(GET), shelf != now)
}

fn values_of(g: &mut Game, k: u32) -> &mut Fun {
    g.values.get_mut(&k).unwrap().as_mut().unwrap()
}

const NONE: (bool, bool, bool) = (false, false, false);
const SHELF: (bool, bool, bool) = (false, false, true);
const CALLED: (bool, bool, bool) = (true, true, false);
const CALLER: (bool, bool, bool) = (true, false, false);
const ITSELF: (bool, bool, bool) = (false, true, false);

#[test]
fn whatever_a_verdict_goes_by_makes_another_key() {
    type Change = Box<dyn FnOnce(&mut Game)>;
    let of = |k: u32, f: fn(&mut Fun)| -> Change { Box::new(move |g| f(values_of(g, k))) };
    let g = |f: fn(&mut Game)| -> Change { Box::new(f) };
    let facts = |f: &'static str| -> Change { Box::new(move |g| *g = settled(f)) };
    for (what, change, which) in [
        ("nothing", g(|_| {}), NONE),
        (
            "an operation",
            of(MAIN, |f| {
                let five = f.ops.iter_mut().find(|o| **o == Op::Const(5));
                *five.unwrap() = Op::Const(6);
            }),
            CALLER,
        ),
        (
            "an operation of a callee's",
            of(GET, |f| {
                let add = |o: &&mut Op| matches!(o, Op::Bin(Bin::Add, ..));
                let add: Option<(V, V)> = match f.ops.iter_mut().rev().find(add) {
                    Some(Op::Bin(o, a, b)) => {
                        *o = Bin::Sub;
                        Some((*a, *b))
                    }
                    _ => None,
                };
                add.unwrap();
            }),
            ITSELF,
        ),
        (
            "where one is from",
            of(MAIN, |f| f.at.values_mut().for_each(|a| *a += 2)),
            CALLER,
        ),
        (
            "code written by hand",
            of(GET, |f| f.by_hand = true),
            ITSELF,
        ),
        ("a name", of(MAIN, |f| f.sig.name = "other".into()), NONE),
        (
            "the bits looked at",
            g(|g| g.sigs.get_mut(&GET).unwrap().params[1].bits = 0xff),
            CALLED,
        ),
        (
            "the name of an argument",
            g(|g| g.sigs.get_mut(&GET).unwrap().params[1].name = "n".into()),
            NONE,
        ),
        (
            "a count that was given",
            g(|g| g.sigs.get_mut(&GET).unwrap().given = true),
            CALLED,
        ),
        (
            "words given back",
            g(|g| g.sigs.get_mut(&GET).unwrap().ret = 2),
            CALLED,
        ),
        (
            "the same by the code",
            g(|g| g.code.get_mut(&GET).unwrap().ret = 2),
            CALLED,
        ),
        (
            "bits given back",
            g(|g| _ = g.bits.insert(GET, 0xff)),
            CALLED,
        ),
        (
            "whether a result is read",
            g(|g| _ = g.held.insert(GET)),
            NONE,
        ),
        (
            "that all callers bear it out",
            g(|g| _ = g.borne.insert((GET, 1))),
            ITSELF,
        ),
        (
            "a device it is given",
            g(|g| _ = g.devices.params.insert((GET, 0), [0x0400_0000].into())),
            ITSELF,
        ),
        (
            "a device in a word",
            g(|g| _ = g.devices.words.insert(0x0200_0000, [0x0400_0000].into())),
            SHELF,
        ),
        (
            "what is known to be memory",
            g(|g| {
                _ = g
                    .memory
                    .params
                    .insert((GET, 0), crate::value::Where::Memory)
            }),
            ITSELF,
        ),
        (
            "a division",
            g(|g| _ = g.divides.insert(GET, Bin::UDiv)),
            SHELF,
        ),
        (
            "the ROM",
            g(|g| {
                let mut rom = g.rom.to_vec();
                *rom.last_mut().unwrap() = 1;
                g.rom = Box::leak(rom.into_boxed_slice());
            }),
            SHELF,
        ),
        (
            "a type of a result",
            facts("[function.0x08000024]\nreturns = { is = \"u8\", by = \"person\" }"),
            CALLED,
        ),
        (
            "a global that isn't of theirs",
            facts("[global.0x03001000]\nname = { is = \"x\", by = \"person\" }"),
            NONE,
        ),
    ] {
        let now = changed(Level::Values, change);
        assert_eq!(now, which, "{what}");
    }
}

/// Who says so is in the verdict, how big what it is given a pointer to is
/// decides what a made-up callee writes, and so do other objects of the type.
#[test]
fn what_is_said_of_a_type_is_in_the_key() {
    let key = |facts: &str| {
        let all = keys(&settled(facts), Level::Tree).1;
        (
            all[&MAIN].key.clone().unwrap(),
            all[&GET].key.clone().unwrap(),
        )
    };
    let with = |size: u32, by: &str, more: &str| {
        let sure = if by == "person" {
            ""
        } else {
            ", sure = 90, why = \"w\""
        };
        format!(
            "[struct.A]\nsize = {{ is = {size}, by = \"person\" }}\n{more}\n[function.0x08000024]\n\
             param.0.type = {{ is = \"struct A *\", by = \"{by}\"{sure} }}"
        )
    };
    let plain = key(&with(16, "person", ""));
    assert_eq!(plain, key(&with(16, "person", "")));
    let big = key(&with(64, "person", ""));
    assert!(plain.0 != big.0 && plain.1 != big.1);
    let takes = |by: &str| {
        let sure = if by == "person" {
            ""
        } else {
            ", sure = 90, why = \"w\""
        };
        key(&format!(
            "[function.0x08000024]\ntakes = {{ is = 2, by = \"{by}\"{sure} }}"
        ))
    };
    let (person, agents) = (takes("person"), takes("agents"));
    assert!(person.0 != agents.0 && person.1 != agents.1);
    let mut g = settled(&with(16, "person", ""));
    let was = keys(&g, Level::Tree).1;
    assert_eq!(was[&MAIN].key, Ok(plain.0));
    let t = g.param(GET, 0).unwrap().to().unwrap().clone();
    assert_eq!(g.objects(&t), []);
    g = settled(&with(
        16,
        "person",
        "[global.0x02000100]\ntype = { is = \"struct A\", by = \"person\" }",
    ));
    let has = !g.objects(&t).is_empty();
    assert_eq!(keys(&g, Level::Tree).1[&GET].key != was[&GET].key, has);
}

#[test]
fn levels_and_runs_have_a_shelf_each() {
    let g = settled("");
    let all: BTreeSet<String> = [
        shelf(&g, Level::Tree, 16),
        shelf(&g, Level::Tree, 40),
        shelf(&g, Level::Values, 16),
    ]
    .into();
    assert_eq!(all.len(), 3);
    let (v, t) = (
        rests(&g, &[GET], Level::Values),
        rests(&g, &[GET], Level::Tree),
    );
    assert_ne!(v[&GET].key, t[&GET].key);
}

/// A change of the tree alone is seen, though the values are the same.
#[test]
fn a_tree_is_in_its_key() {
    let g = settled("");
    let p = crate::lift::lift(&g, MAIN).unwrap().tree;
    let of = |p: &Prog| {
        let mut out = Digest::default();
        tree(&g, p, &mut out).unwrap();
        out.key()
    };
    let (is, mut q) = (of(&p), p.clone());
    q.name = "other".into();
    q.vars.iter_mut().for_each(|v| v.name += "x");
    assert_eq!(of(&q), is);
    for change in [
        |p: &mut Prog| _ = p.body.pop(),
        |p: &mut Prog| p.moved.loads = true,
        |p: &mut Prog| p.ret = Some(crate::word::T::U8),
        |p: &mut Prog| _ = p.moved.unless.insert(Spot::Global(0x0200_0000)),
    ] {
        let mut q = p.clone();
        change(&mut q);
        assert_ne!(of(&q), is);
    }
}

/// What a check says goes by nothing that was checked before it in the same
/// memory, or with it.
#[test]
fn a_verdict_is_the_same_alone_and_among_others() {
    let g = settled("");
    let base = Mem::new(g.rom);
    let say = |ks: &[u32], base: &Mem| -> Vec<String> {
        let all = check::alone(&g, ks, Level::Tree, RUNS, base);
        all.iter().map(|s| format!("{s:?}")).collect()
    };
    let (main, get) = (say(&[MAIN], &base), say(&[GET], &base));
    assert_eq!(say(&[MAIN, GET], &base), [&main[..], &get].concat());
    let mut used = base.clone();
    (used.salt, used.work, used.most) = (77, 1 << 40, 1 << 40);
    (used.touched, used.astray) = (true, true);
    used.shut.insert(0x0100_0000);
    assert_eq!(say(&[GET, MAIN], &used), [&get[..], &main].concat());
}

#[test]
fn heads_are_put_on_what_is_shown_and_the_game_is_asked_for_if_need_be() {
    let b = Book::print(&settled(""));
    let heads = |at: &[usize]| {
        let (mut b, mut g) = (b.clone(), None);
        head(&mut b, at, &mut g, || Ok(settled(""))).unwrap();
        let pages = b.pages.iter().enumerate();
        let with = pages.filter(|(_, p)| p.text.starts_with("// agrees"));
        (with.map(|x| x.0).collect::<Vec<_>>(), g.is_some())
    };
    let last = b.pages.len() - 1;
    assert_eq!(heads(&[last]), (vec![last], true));
    assert_eq!(heads(&[]), (vec![], false));
    // As the check that keeps nothing says it.
    let g = settled("");
    let ks: Vec<u32> = g.blocks.keys().copied().collect();
    let all = check::all(&g, &ks, Level::Tree, RUNS, &Mem::new(g.rom));
    let (mut b, every) = (b.clone(), (0..=last).collect::<Vec<_>>());
    head(&mut b, &every, &mut None, || Ok(settled(""))).unwrap();
    for (p, (_, s)) in b.pages.iter().zip(all) {
        let name = |k: u32| g.name(k).unwrap();
        if !matches!(s, Said::NotConverted(_)) {
            assert_eq!(
                p.text.lines().next().unwrap(),
                format!("// {}", s.line(&name))
            );
        }
    }
}

/// What the sources of the check ask of files that aren't among them. Each
/// is in the key as it came out; where, is beside it. If this fails, the
/// check has come to go by something else: put that in [`runs`], [`face`],
/// [`tree`] or [`shelf`] first, and then here.
const ASKED: &[&str] = &[
    // `runs`, by `Checker::made`.
    "build::build",
    "frame::uses",
    "frame::unset",
    "waits::all",
    // `runs`.
    "frame::lent",
    // `face`, and of a callee that isn't converted `key`.
    "lift::values",
    "frame::missing",
    // `key`.
    "lift::lift",
    // `tree`, by `in_memory` and `referred`.
    "print::spell",
    "reach::Way",
    // Types, whose fields are written out where they are in a key.
    "facts::By",
    "facts::Func",
    "facts::Spot",
    "facts::Type",
    "facts::Origin",
    "game::Game",
    "tree::Prog",
    "tree::Callee",
    "tree::K",
    "tree::Place",
    "tree::Root",
    "tree::S",
    "tree::Step",
    "tree::X",
];

/// The same of what they ask of the [`Game`].
const OF_GAME: &[&str] = &[
    "bits", "blocks", "borne", "code", "ctx", "datum", "devices", "division", "facts", "kept",
    "memory", "objects", "param", "result", "returns", "sigs", "size", "slots", "unread", "values",
    "who",
];

/// The code of `text`: no remarks.
fn code(text: &str) -> String {
    let code = |l: &str| l.split("//").next().unwrap_or("").to_string() + "\n";
    text.lines().map(code).collect()
}

fn word(s: &str) -> &str {
    let end = s.find(|c: char| c != '_' && !c.is_alphanumeric());
    &s[..end.unwrap_or(s.len())]
}

#[test]
fn what_the_check_asks_of_others_is_known() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (mut asked, mut of_game) = (BTreeSet::new(), BTreeSet::new());
    for f in CHECK.iter().filter(|f| !f.starts_with("verdicts")) {
        let text = code(&std::fs::read_to_string(src.join(f)).unwrap());
        for (at, _) in text.match_indices("crate::") {
            let rest = &text[at + 7..];
            let file = word(rest);
            if CHECK.contains(&&*format!("{file}.rs")) || file == "verdicts" {
                continue;
            }
            let of = &rest[file.len()..].trim_start_matches(':');
            let all = match of.strip_prefix('{') {
                Some(list) => list.split('}').next().unwrap(),
                None => word(of),
            };
            let all = all.split(',').map(str::trim).filter(|a| !a.is_empty());
            asked.extend(all.map(|a| format!("{file}::{a}")));
        }
        // A width is a `w` too, and so is what a call gave a `g`.
        let not = [
            "bytes", "mask", "id", "run", "p", "clone", "puts", "r0", "r1", "to",
        ];
        for v in ["w.", "g."] {
            for (at, _) in text.match_indices(v) {
                let before = text[..at].chars().next_back();
                let of = word(&text[at + 2..]);
                let own = before.is_some_and(|c| c == '_' || c.is_alphanumeric());
                if !own && !of.is_empty() && !not.contains(&of) && of.parse::<u32>().is_err() {
                    of_game.insert(of.to_string());
                }
            }
        }
        // What `values` and `tree` leave out.
        if *f != "value.rs" {
            for out in [".origin", ".fired", ".small", ".assumed", ".name"] {
                let used = |l: &str| l.contains(out) && !l.contains(&format!("{out}("));
                assert_eq!(text.lines().find(|l| used(l)), None, "{f} uses {out}");
            }
        }
    }
    let known = |all: &[&str]| -> BTreeSet<String> { all.iter().map(|a| a.to_string()).collect() };
    assert_eq!(asked, known(ASKED));
    assert_eq!(of_game, known(OF_GAME));
    for f in THEIRS {
        assert!(src.join("..").join(f).exists(), "{f}");
    }
}
