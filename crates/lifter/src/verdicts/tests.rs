use super::*;
use crate::facts::Spot;
use crate::lift::tests::settled;
use crate::tree::Prog;
use crate::value::{Bin, Fun, Op, V};
use crate::view::{View, World};

const MAIN: u32 = 0x0800_000d;
const GET: u32 = 0x0800_0025;

/// Every key there is, and the shelf's name.
fn keys(g: &Game, level: Level) -> (String, BTreeMap<u32, Rests>) {
    let ks: Vec<u32> = g.blocks.keys().copied().collect();
    (shelf(g, RUNS), rests(g, &ks, level))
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
            g(|g| {
                g.sigs
                    .get_mut(&GET)
                    .unwrap()
                    .gives
                    .push(crate::value::At::Reg(1))
            }),
            CALLED,
        ),
        (
            "the same by the code",
            g(|g| {
                g.code
                    .get_mut(&GET)
                    .unwrap()
                    .gives
                    .push(crate::value::At::Reg(1))
            }),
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
            ITSELF,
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
            NONE,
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
    // What a field is called is for the reader.
    let called = |name: &str| {
        let field = format!(
            "field.0x4.type = {{ is = \"u32\", by = \"person\" }}\n\
             field.0x4.name = {{ is = \"{name}\", by = \"person\" }}"
        );
        let facts = with(16, "person", &field);
        let g = settled(&facts);
        let text = crate::lift::text(&g, &crate::lift::lift(&g, GET).unwrap()).text;
        assert!(text.contains(name), "{text}");
        key(&facts)
    };
    assert_eq!(called("health"), called("armour"));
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
fn levels_and_runs_are_kept_apart() {
    let g = settled("");
    assert_ne!(shelf(&g, 16), shelf(&g, 40));
    let of = |level| rests(&g, &[GET], level)[&GET].key.clone();
    assert_ne!(of(Level::Values), of(Level::Tree));
}

/// A change of the tree alone is seen, though the values are the same.
#[test]
fn a_tree_is_in_its_key() {
    let g = settled("");
    let l = crate::lift::lift(&g, MAIN).unwrap();
    let key = |p: &Prog| of(&views::view(&g, l.values, Some(p)));
    let (is, mut q) = (key(&l.tree), l.tree.clone());
    q.name = "other".into();
    q.vars.iter_mut().for_each(|v| v.name += "x");
    assert_eq!(key(&q), is);
    for change in [
        |p: &mut Prog| _ = p.body.pop(),
        |p: &mut Prog| p.moved.loads = true,
        |p: &mut Prog| p.ret = Some(crate::word::T::U8),
        |p: &mut Prog| _ = p.moved.unless.insert(Spot::Global(0x0200_0000)),
    ] {
        let mut q = l.tree.clone();
        change(&mut q);
        assert_ne!(key(&q), is);
    }
}

/// What a check says goes by nothing that was checked before it in the same
/// memory, or with it.
#[test]
fn a_verdict_is_the_same_alone_and_among_others() {
    let g = settled("");
    let say = |ks: &[u32]| -> Vec<String> {
        let all = views::each(&g, ks, Level::Tree, RUNS);
        all.iter().map(|s| format!("{:?}", s.said)).collect()
    };
    let (main, get) = (say(&[MAIN]), say(&[GET]));
    assert_eq!(say(&[MAIN, GET]), [&main[..], &get].concat());
    // One after the other in one memory, whatever the last one left there.
    let all = views::whole(&g);
    let mut room = check::Room::default();
    let mut next = |k: u32, level, runs| {
        let w = World::new(&all, &g.devices.words);
        let v = views::at(&g, k, level).unwrap();
        format!("{:?}", check::one(&w, &v, runs, &mut room))
    };
    for (level, runs) in [(Level::Tree, 1), (Level::Values, 40), (Level::Tree, 200)] {
        next(MAIN, level, runs);
        assert_eq!(next(GET, Level::Tree, RUNS), get[0]);
        next(GET, level, runs);
        assert_eq!(next(MAIN, Level::Tree, RUNS), main[0]);
    }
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
    let all = views::all(&g, &ks, Level::Tree, RUNS);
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

/// Each function's view and what is said of it, made anew.
struct Fresh {
    whole: Key,
    view: View,
    words: Words,
    kept: Kept,
}

fn fresh(g: &Game) -> Vec<Fresh> {
    let ks: Vec<u32> = g.blocks.keys().copied().collect();
    let all = views::each(g, &ks, Level::Tree, 6);
    let all = ks.iter().zip(all).filter_map(|(&k, kept)| {
        Some(Fresh {
            whole: of(&views::whole(g)),
            view: views::at(g, k, Level::Tree).ok()?,
            words: g.devices.words.clone(),
            kept,
        })
    });
    all.collect()
}

/// One of `all` that would have got a verdict made for another before it that
/// isn't its own, by what `less` leaves in a view; and how often one got
/// another's.
fn stale(all: &[Fresh], less: impl Fn(&mut View)) -> (Option<String>, usize) {
    let (mut had, mut again): (BTreeMap<_, Vec<&Kept>>, _) = (BTreeMap::new(), 0);
    for f in all {
        let mut v = f.view.clone();
        less(&mut v);
        let kept = had.entry((f.whole, of(&v))).or_default();
        let good = kept.iter().find(|k| holds(&k.asked, &f.words));
        let Some(good) = good else {
            kept.push(&f.kept);
            continue;
        };
        again += 1;
        let (was, now) = (format!("{:?}", good.said), format!("{:?}", f.kept.said));
        if was != now {
            return (Some(format!("{:#x}: {was}\nnow {now}", v.fun.key)), again);
        }
    }
    (None, again)
}

/// A device's address in a word of RAM is gone by where a check asks for that
/// word, and nowhere else.
#[test]
fn a_word_with_a_device_is_noted_where_it_is_asked_for() {
    use crate::check::tests::{Bl, H, code, told, two_ways};
    // q loads through what the word at 0x02000008 holds
    let main = vec![H(0xb500), H(0x2000), Bl(1), H(0xe7fe)];
    let q = two_ways(code(&[0x2102, 0x0609, 0x6889]));
    let last = code(&[0x4a02, 0x7110, 0x7150, 0x6810, 0x4770, 0, 0x0010, 0x0200]);
    let (mut g, _) = told(&[main, q, code(&[0x4770]), last], |_| String::new());
    let ks: Vec<u32> = g.blocks.keys().copied().collect();
    let each = |g: &Game| views::each(g, &ks, Level::Tree, RUNS);
    let was = each(&g);
    let asked: BTreeSet<u32> = was.iter().flat_map(|k| k.asked.keys().copied()).collect();
    assert!(!asked.is_empty());
    for at in asked.into_iter().chain([0x0203_0000]) {
        g.devices.words = [(at, [0x0400_0000].into())].into();
        for (was, now) in was.iter().zip(each(&g)) {
            let good = holds(&was.asked, &g.devices.words);
            assert_eq!(good, !was.asked.contains_key(&at));
            assert!(holds(&now.asked, &g.devices.words));
            if good {
                assert_eq!(format!("{:?}", was.said), format!("{:?}", now.said));
            }
        }
    }
}

/// Two that were kept by a key that left something out.
#[test]
fn what_others_pass_and_who_says_so_is_gone_by() {
    use crate::check::tests::{Bl, H, code, told, two_ways};
    let of = |by: &str| format!("by = \"{by}\", sure = 90, why = \"w\" }}\n");
    let a = |by: &str| {
        "[struct.A]\nsize = { is = 16, by = \"person\" }\nfield.4.type = { is = \"u8\", "
            .to_string()
            + &of(by)
            + "field.5.type = { is = \"u8\", "
            + &of(by)
    };
    // q(0, h()); b .
    let main = || {
        let mut f = vec![H(0xb500), Bl(4), H(0x1c01), H(0x2000)];
        f.extend([Bl(1), H(0xe7fe)]);
        f
    };
    let h = || code(&[0x2002, 0x0600, 0x4770]);
    let g = || code(&[0x4a02, 0x7110, 0x7150, 0x6810, 0x4770, 0, 0x0010, 0x0200]);
    let see = |void: &str, by: &str| {
        let game = [main(), two_ways(vec![]), code(&[0x4770]), g(), h()];
        let (g, _) = told(&game, |k| {
            let (q, h) = (k[1], k[4]);
            let t = format!("[function.0x{q:08x}]\nparam.1.type = {{ is = \"struct A *\", ");
            let void = void.replace('@', &format!("[function.0x{h:08x}]\nreturns"));
            t + &of(by) + &a("person") + &void
        });
        fresh(&g)
    };
    let void = "@ = { is = \"void\", by = \"person\" }\n";
    let all = [
        see("", "person"),
        see(void, "person"),
        see(void, "agents"),
        see("", "agents"),
    ];
    let said = |n: usize| {
        all[n]
            .iter()
            .map(|x| format!("{:?}", x.kept.said))
            .collect::<Vec<_>>()
    };
    assert_ne!(said(0), said(1));
    assert_ne!(said(1), said(2));
    let all: Vec<Fresh> = all.into_iter().flatten().collect();
    assert_eq!(stale(&all, |_| {}).0, None);
    // What was left out of the key then.
    let given = |v: &mut View| {
        v.given.iter_mut().for_each(|g| g.memory = false);
        v.tree.as_mut().unwrap().moved = Default::default();
    };
    assert_ne!(stale(&all, given).0, None);
}

/// Facts of every kind, with any value, said by anyone of anything: wherever
/// the key is one that was seen, so is the verdict.
#[test]
fn no_change_of_the_facts_leaves_a_verdict_that_is_out_of_date() {
    use crate::inputs::Rng;
    let types = [
        "u8",
        "s8",
        "u16",
        "s16",
        "u32",
        "void",
        "void *",
        "u8 *",
        "s16 *",
        "struct A *",
        "struct B *",
        "struct A",
        "struct A *[4]",
        "bool8",
        "not known",
    ];
    let places = [
        "[@F]\nparam.0.type",
        "[@F]\nparam.1.type",
        "[@Q]\nparam.0.type",
        "[@Q]\nparam.1.type",
        "[@Q]\nreturns",
        "[@G]\nreturns",
        "[@A]\nreturns",
        "[@A]\nparam.0.type",
        "[@J]\nreturns",
        "[@J]\nparam.0.type",
        "[@J]\nparam.1.type",
        "[global.0x02000000]\ntype",
        "[global.0x02000004]\ntype",
        "[global.0x02000008]\ntype",
        "[global.0x03000000]\ntype",
        "[global.0x03000010]\ntype",
        "[@F]\nlocal.0x08000038-r4.type",
    ];
    let counts = ["[@F]\ntakes", "[@Q]\ntakes", "[@J]\ntakes", "[@A]\ntakes"];
    let fields = ["type", "name"];
    let by = ["person", "decompilation", "agents", "guess"];
    let facts = |r: &mut Rng| {
        let who = |r: &mut Rng| format!("by = \"{}\", sure = 90, why = \"w\" }}\n", r.one(&by));
        let mut all = BTreeMap::new();
        for _ in 0..1 + r.below(3) {
            let is = format!(" = {{ is = \"{}\", ", r.one(&types));
            all.insert(r.one(&places).to_string(), is + &who(r));
        }
        if r.below(3) == 0 {
            let is = format!(" = {{ is = {}, ", r.below(4));
            all.insert(r.one(&counts).to_string(), is + &who(r));
        }
        for s in ["A", "B"] {
            let size = 16 + 16 * r.below(2);
            all.insert(
                format!("[struct.{s}]\nsize"),
                format!(" = {{ is = {size}, ") + &who(r),
            );
            for o in [0, 4, 8] {
                let (what, t) = (r.one(&fields), r.one(&types));
                let is = if what == "name" { "n" } else { t };
                let at = format!("[struct.{s}]\nfield.{o}.{what}");
                all.insert(at, format!(" = {{ is = \"{is}\", ") + &who(r));
            }
        }
        // A table is written once.
        let mut tables: BTreeMap<String, String> = BTreeMap::new();
        for (at, is) in all {
            let (table, what) = at.split_once('\n').unwrap();
            *tables.entry(table.into()).or_default() += &format!("{what}{is}");
        }
        let text = tables.iter().map(|(t, is)| format!("{t}\n{is}"));
        text.collect::<String>()
    };
    // The same few again and again, and one thing other in many.
    let mut r = Rng(5);
    let mut all = vec![String::new()];
    for _ in 0..12 {
        let f = facts(&mut r);
        for (a, b) in [("person", "agents"), ("agents", "person"), ("= 16", "= 32")] {
            all.push(f.replacen(a, b, 1));
        }
        all.push(f);
    }
    let all: Vec<_> = (all.par_iter())
        .flat_map_iter(|f| fresh(&crate::stated::with(f)))
        .collect();
    let (wrong, again) = stale(&all, |_| {});
    assert_eq!(wrong, None);
    // Else this would show nothing: keys do come again, and one that leaves
    // something out is caught.
    assert!(again > 50, "{again}");
    type Less = fn(&mut View);
    let less: [(&str, Less); 2] = [
        ("who says so", |v| v.trust.clear()),
        ("types of others", |v| v.faces.clear()),
    ];
    for (what, less) in less {
        assert_ne!(stale(&all, less).0, None, "{what}");
    }
}
