//! A function through the levels, and a whole game to where no rule has
//! more to say.

use crate::facts::{By, Spot, Type};
use crate::game::Game;
use crate::tree::{self, Prog};
use crate::value::{Fun, Op, Sig, Term, To};
use crate::{build, frame, infer, print, simp};
use codegen::types::Ty;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// The function at `k` as values.
pub fn values(g: &Game, k: u32) -> Result<&Fun, String> {
    let f = g.values.get(&k).ok_or("not settled")?.as_ref()?;
    match frame::holes(g, f) {
        Some(h) => Err(h),
        None => Ok(f),
    }
}

/// The same with the holes left in: a value nothing defines is still there.
fn settled(g: &Game, k: u32) -> Result<Fun, String> {
    let mut f = build::build(g, k)?;
    let r = simp::Rules { w: g };
    let sizes = (g.facts.stack(k & !1))
        .filter_map(|(o, t)| Some((-(o as i32), g.size(t.ty.as_ref()?))))
        .collect();
    frame::resolve(g, &mut f, &r, &sizes)?;
    r.induction(&mut f);
    Ok(f)
}

/// The values, or why not, a panic in a rule included.
fn safely<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let f = std::panic::AssertUnwindSafe(f);
    std::panic::catch_unwind(f).unwrap_or(Err("a rule panicked".into()))
}

/// A function through every level.
pub struct Lifted<'a> {
    pub values: &'a Fun,
    pub tree: Prog,
}

pub fn lift(g: &Game, k: u32) -> Result<Lifted<'_>, String> {
    safely(|| {
        let values = values(g, k)?;
        let tree = tree::program(g, values)?;
        Ok(Lifted { values, tree })
    })
}

pub fn text(g: &Game, l: &Lifted<'_>) -> print::Text {
    print::rust(g, l.values, &l.tree)
}

/// What one function's values say of itself: the bits of its arguments it
/// looks at and those of its result.
fn own(g: &Game, f: &Fun) -> (Vec<u32>, u32) {
    let needed = simp::needed_bits(g, f);
    let mut read = vec![0; f.sig.params.len()];
    for (op, b) in f.ops.iter().zip(needed) {
        if let Op::Param(n) = *op
            && let Some(r) = read.get_mut(n)
        {
            *r |= b;
        }
    }
    let m = simp::maybe_bits(f, &|f, v| g.narrow(f, v));
    let bits = f.live_blocks().fold(0, |s, b| match &f.blocks[b].term {
        Term::Ret(r) => s | r.first().map_or(0, |&v| m[v]),
        _ => s,
    });
    (read, bits)
}

/// What one function's lift depends on in another: how it is called, what
/// bits it gives back, what its arguments and result are, and how far it
/// gets past each argument.
type Face = (Sig, Option<u32>, Vec<Option<Type>>, Option<Vec<u32>>);

fn face(g: &Game, k: u32) -> Face {
    let s = g.sigs[&k].clone();
    let types = (0..s.params.len()).map(|n| g.param(k, n).cloned());
    let types = types.chain([g.returns(k).cloned()]).collect();
    let reach = g.reach.get(&k).cloned();
    (s, g.bits.get(&k).copied(), types, reach)
}

/// How many calls deep an argument is followed ([`frame::reach`]).
const DEEP: usize = 8;

impl Game {
    /// Lists the sizes given for locals that the code contradicts.
    fn too_small(&mut self) {
        let all: Vec<(u32, (i32, u32, u32))> = (self.values.iter())
            .filter_map(|(&k, f)| Some((k & !1, f.as_ref().ok()?)))
            .flat_map(|(k, f)| f.small.iter().map(move |&s| (k, s)))
            .collect();
        for (k, (o, given, size)) in all {
            let at = Spot::Stack(k, o.unsigned_abs());
            let why = format!("given {given} bytes, but the code uses more from there");
            let t = Type {
                c: format!("u8 [{size}]"),
                ty: Some(Ty::Bytes(size)),
            };
            self.facts.say(at, Some(t), By::Rule, &why);
        }
    }

    /// Runs the rules that carry what one function shows to the others,
    /// until nothing is new. Gives the rounds it took.
    pub fn settle(&mut self) -> usize {
        let keys: Vec<u32> = self.blocks.keys().copied().collect();
        let mut redo = keys.clone();
        let first = self.sigs.clone();
        // What said something of itself, and what had to take it back: that
        // says nothing any more, so that this ends.
        let (mut told, mut back) = (BTreeSet::new(), BTreeSet::new());
        for round in 1..=40 {
            let done: Vec<(u32, Result<Fun, String>)> = (redo.par_iter())
                .map(|&k| (k, safely(|| settled(self, k))))
                .collect();
            self.values.extend(done);
            let before: BTreeMap<u32, _> = keys.iter().map(|&k| (k, face(self, k))).collect();
            let values = std::mem::take(&mut self.values);
            let fs: Vec<&Fun> = values.values().flatten().collect();
            // Only a function that is all there shows what it looks at and
            // gives: in one with a hole, what is missing does too.
            let said: BTreeMap<u32, (Vec<u32>, u32)> = (fs.par_iter())
                .filter(|f| !back.contains(&f.key) && frame::missing(self, f).is_none())
                .map(|f| (f.key, own(self, f)))
                .collect();
            // One that passes more of its own argument on to itself gets
            // further every round.
            if round <= DEEP {
                let reach = fs.par_iter().map(|f| (f.key, frame::reach(self, f)));
                self.reach = reach.collect();
            }
            let new = infer::round(self, &fs);
            for &k in &keys {
                let s = self.sigs.get_mut(&k).unwrap();
                let Some((read, b)) = said.get(&k).cloned() else {
                    if told.contains(&k) {
                        back.insert(k);
                    }
                    s.params.clone_from(&first[&k].params);
                    self.bits.remove(&k);
                    continue;
                };
                told.insert(k);
                if s.ret == 1 && b != !0 {
                    self.bits.insert(k, b);
                } else {
                    self.bits.remove(&k);
                }
                for (p, r) in s.params.iter_mut().zip(read) {
                    p.bits = r;
                }
                // Nobody said how many it takes: as many as it looks at.
                if !s.given {
                    while s.params.pop_if(|p| !p.read()).is_some() {}
                }
            }
            let moved: BTreeSet<u32> = (keys.iter().copied())
                .filter(|&k| before[&k] != face(self, k))
                .collect();
            let calls = |f: &Fun| {
                let mut ops = f.ops.iter();
                ops.any(|o| matches!(o, Op::Call(To::Fn(k), _) if moved.contains(k)))
            };
            redo = (values.iter())
                .filter(|(k, f)| moved.contains(k) || f.as_ref().map_or(!moved.is_empty(), calls))
                .map(|(&k, _)| k)
                .collect();
            self.values = values;
            if new == 0 && redo.is_empty() {
                self.too_small();
                self.borne = crate::callers::borne(self);
                self.devices = crate::callers::Devices::of(self);
                self.memory = crate::callers::Memory::of(self);
                crate::reach::faces(self);
                return round;
            }
        }
        self.too_small();
        self.borne = crate::callers::borne(self);
        self.devices = crate::callers::Devices::of(self);
        self.memory = crate::callers::Memory::of(self);
        crate::reach::faces(self);
        40
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::facts::{By, Spot, Thing, file::Doc};
    use crate::game::Game;

    /// A cartridge with two functions, in Thumb:
    ///
    /// ```text
    /// main:  push {r4, lr}        get:  ldr r2, [r0, #4]
    ///        ldr  r4, =0x02000000       add r0, r2, r1
    ///        ldr  r0, [r4]              bx  lr
    ///        mov  r1, #5
    ///        bl   get
    ///        str  r0, [r4, #8]
    /// loop:  b    loop
    /// ```
    fn rom() -> Vec<u8> {
        // ldr r0, [pc]; bx r0; .word main
        let arm = [0xe59f_0000u32, 0xe12f_ff10, 0x0800_000d];
        let thumb = [
            0xb510u16, 0x4c04, 0x6820, 0x2105, 0xf000, 0xf806, 0x60a0, 0xe7fe, 0x46c0, 0x46c0,
            0x0000, 0x0200, // =0x02000000
            0x6842, 0x1850, 0x4770, 0x46c0,
        ];
        let arm = arm.iter().flat_map(|w| w.to_le_bytes());
        let thumb = thumb.iter().flat_map(|h| h.to_le_bytes());
        arm.chain(thumb).chain([0; 64]).collect()
    }

    pub fn settled(facts: &str) -> Game {
        let rom = rom();
        let sha = codegen::names::sha1_hex(&rom);
        let mut d = Doc::default();
        let text = format!("[facts]\nformat = 1\nrom_sha1 = \"{sha}\"\n{facts}");
        d.add("t.toml", &text, &sha);
        let mut g = Game::of(rom, vec![], d).unwrap();
        assert_eq!(g.wrong, Vec::<String>::new());
        g.settle();
        g
    }

    const GET: u32 = 0x0800_0024;
    const A: &str = r#"[struct.A]
size = { is = 16, by = "person" }
field.4.type = { is = "u32", by = "person" }
"#;
    const POINTER: &str = r#"{ is = "struct A *", by = "person" }"#;

    /// Types do go from one function to the other where nobody gave any:
    /// else the test below would hold for a lifter with no rules.
    #[test]
    fn a_type_is_carried_to_where_nobody_gave_one() {
        let g = settled(&format!(
            "{A}[function.0x08000024]\nparam.0.type = {POINTER}"
        ));
        let t = g.ty(Spot::Global(0x0200_0000)).expect("carried");
        assert_eq!(t.c, "struct A *");
        let g = settled(&format!("{A}[global.0x02000000]\ntype = {POINTER}"));
        let t = g.ty(Spot::Param(GET, 0)).expect("carried");
        assert_eq!(t.c, "struct A *");
    }

    /// Whatever the rules see, what was given is there when they are done,
    /// and what they saw is listed.
    #[test]
    fn what_was_given_outlives_every_rule() {
        let given = |is: &str| format!(r#"{{ is = "{is}", by = "agents", sure = 90, why = "w" }}"#);
        let param = format!("{A}[function.0x08000024]\nparam.0.type = ");
        let global = "[global.0x02000000]\ntype = ";
        for is in ["u32", "not known"] {
            let stays = |g: &Game, s: Spot| {
                let said = g.facts.said(&s).unwrap();
                assert_eq!(said.by, By::Agents, "{s}");
                let t = said.is.as_ref().map_or("not known", |t| &t.c);
                assert_eq!(t, is, "{s}");
            };
            let is_it = |g: &Game, s: Spot| {
                stays(g, s.clone());
                let about = format!("{s} type");
                assert!(
                    g.facts.clashes().any(|c| c.about == about),
                    "{s} isn't listed"
                );
            };
            let g = settled(&format!("{param}{POINTER}\n{global}{}", given(is)));
            is_it(&g, Spot::Global(0x0200_0000));
            let g = settled(&format!("{param}{}\n{global}{POINTER}", given(is)));
            is_it(&g, Spot::Param(GET, 0));
            // The result goes to a field that holds a pointer.
            let whole = "[global.0x02000000]\ntype = { is = \"struct B\", by = \"person\" }\n\
                [struct.B]\nsize = { is = 12, by = \"person\" }\nfield.8.type = ";
            let g = settled(&format!(
                "{A}{whole}{POINTER}\n[function.0x08000024]\nreturns = {}",
                given(is)
            ));
            // Where its type isn't known, each constant argument may have
            // its own, and that is no contradiction.
            match is {
                "u32" => is_it(&g, Spot::Returns(GET)),
                _ => stays(&g, Spot::Returns(GET)),
            }
            // A field that a pointer is stored in.
            let g = settled(&format!(
                "{A}{whole}{}\n[function.0x08000024]\nreturns = {POINTER}",
                given(is)
            ));
            // A field not known has no place in the struct to store to.
            let field = Spot::Field("struct B".into(), 8);
            match is {
                "u32" => is_it(&g, field),
                _ => stays(&g, field),
            }
            // One case of a function that returns anything.
            let g = settled(&format!(
                "{A}{whole}{POINTER}\n[function.0x08000024]\n\
                 returns = {{ is = \"void *\", by = \"person\" }}\ncase.1.5.returns = {}",
                given(is)
            ));
            is_it(&g, Spot::Case(GET, 1, 5));
        }
    }

    /// Every kind of fact there is, a person's, where the code would have it
    /// otherwise: it is what the lift goes by, or is listed.
    #[test]
    fn what_a_person_says_holds_or_is_listed() {
        use crate::tree::{Callee, K};
        use codegen::types::Ty;
        let code = [
            0xb510, // f: push {r4, lr}
            0xb082, // sub sp, #8
            0x6844, // ldr r4, [r0, #4]
            0x9400, // str r4, [sp]
            0x4668, // mov r0, sp
            0x2105, // movs r1, #5
            0x4b08, // ldr r3, =0x03000010
            0x681b, // ldr r3, [r3]
            0xf000, 0xf80d, // bl by_r3
            0x2005, // movs r0, #5
            0xf000, 0xf807, // bl g
            0x9901, // ldr r1, [sp, #4]
            0x1840, // adds r0, r0, r1
            0x1900, // adds r0, r0, r4
            0xb002, // add sp, #8
            0xbc10, // pop {r4}
            0xbc02, // pop {r1}
            0x4708, // bx r1
            0x4902, // g: ldr r1, =0x02000000
            0x6808, // ldr r0, [r1]
            0x4770, // bx lr
            0x4718, // by_r3: bx r3
        ];
        const F: u32 = crate::tests::AT;
        const G: u32 = F + 0x28;
        let of = |facts: &str| {
            let mut g = crate::tests::game(&code, &[0x0300_0010, 0x0200_0000], facts);
            g.settle();
            g
        };
        fn var(g: &Game, t: crate::tree::T) -> bool {
            let l = crate::lift::lift(g, F | 1).unwrap();
            l.tree.vars.iter().any(|v| v.t == t)
        }
        fn passed(g: &Game) -> Option<usize> {
            let l = crate::lift::lift(g, F | 1).unwrap();
            let mut n = None;
            crate::shape::walk_all(&l.tree.body, &mut |x| {
                if let K::Call(Callee::Ptr(_), a, _) = &x.k {
                    n = Some(a.len());
                }
            });
            n
        }
        fn field(g: &Game, s: &str, o: u32) -> Option<Ty> {
            let (_, all) = g.map.typed.fields_of(s)?;
            all.iter().find(|f| f.1 == o).map(|f| f.2.clone())
        }
        type Does = fn(&Game) -> bool;
        let (f, g) = (
            format!("[function.{F:#010x}]\n"),
            format!("[function.{G:#010x}]\n"),
        );
        let a =
            format!("{f}param.0.type = {{ is = \"struct A *\", by = \"person\" }}\n[struct.A]\n");
        let of_a = format!("{a}size = {{ is = 16, by = \"person\" }}\n");
        let u = format!(
            "{f}param.0.type = {{ is = \"union U *\", by = \"person\" }}\n\
             [union.U]\nsize = {{ is = 16, by = \"person\" }}\n"
        );
        // Where, what, and what shows that the lift goes by it.
        let all: Vec<(String, &str, &str, Does)> = vec![
            (f.clone(), "name", "\"jump\"", |g| {
                g.name(F | 1).as_deref() == Some("jump")
            }),
            (f.clone(), "about", "\"a b\"", |g| {
                g.facts.about(&Thing::Func(F)).is_some()
            }),
            (f.clone(), "module", "\"m\"", |g| {
                g.facts.name(&Thing::Module(F)) == Some("m")
            }),
            (f.clone(), "takes", "3", |g| {
                g.sigs[&(F | 1)].params.len() == 3
            }),
            (f.clone(), "takes", "0", |g| {
                g.sigs[&(F | 1)].params.is_empty()
            }),
            // Nobody reads the one, and the other is read.
            (f.clone(), "returns", "\"u32\"", |g| {
                g.sigs[&(F | 1)].ret == 1
            }),
            (g.clone(), "returns", "\"void\"", |g| {
                g.sigs[&(G | 1)].ret == 0
            }),
            (f.clone(), "param.0.type", "\"u32\"", |g| {
                g.param(F, 0).unwrap().c == "u32"
            }),
            (f.clone(), "param.0.name", "\"x\"", |g| {
                g.sigs[&(F | 1)].params[0].name == "x"
            }),
            (f.clone(), "local.0x080000d4-r4.type", "\"s16\"", |g| {
                var(g, crate::tree::T::I16)
            }),
            (f.clone(), "local.0x080000d4-r4.name", "\"n\"", |g| {
                let l = crate::lift::lift(g, F | 1).unwrap();
                crate::lift::text(g, &l).text.contains("let n")
            }),
            // It stores more than that there.
            (f.clone(), "stack.0x10.type", "\"u16\"", |_| false),
            (f.clone(), "call.0x080000e0.passes", "1", |g| {
                passed(g) == Some(1)
            }),
            (f.clone(), "call.0x080000e0.passes", "3", |g| {
                passed(g) == Some(3)
            }),
            (g.clone(), "case.0.5.returns", "\"u8\"", |g| {
                g.ty(Spot::Case(G, 0, 5)).is_some_and(|t| t.c == "u8")
            }),
            ("[global.0x02000000]\n".into(), "type", "\"u8\"", |g| {
                g.datum(0x0200_0000) == Some((0x0200_0000, Ty::U8))
            }),
            ("[global.0x02000000]\n".into(), "name", "\"n\"", |g| {
                g.global_name(0x0200_0000).as_deref() == Some("n")
            }),
            // The code loads a word 4 bytes in.
            (a.clone(), "size", "4", |g| {
                g.size(&Ty::Named("struct A".into())) == 4
            }),
            (of_a.clone(), "field.4.type", "\"u8\"", |g| {
                field(g, "struct A", 4) == Some(Ty::U8)
            }),
            (
                format!("{of_a}field.4.type = {{ is = \"u32\", by = \"person\" }}\n"),
                "field.4.name",
                "\"n\"",
                |g| {
                    let all = g.map.typed.fields_of("struct A").unwrap().1;
                    all.iter().any(|f| f.0 == "n")
                },
            ),
            (of_a.clone(), "field.4-3-2.type", "\"u32\"", |g| {
                g.ty(Spot::Bits("struct A".into(), 4, 3, 2)).is_some()
            }),
            (u.clone(), "member.m.type", "\"u8\"", |g| {
                g.ty(Spot::Member("union U".into(), "m".into()))
                    .is_some_and(|t| t.c == "u8")
            }),
            (
                format!("{f}param.0.type = {{ is = \"enum E\", by = \"person\" }}\n[enum.E]\n"),
                "type",
                "\"u8\"",
                |g| {
                    g.size(&Ty::Named("enum E".into())) == 1
                        || g.param(F, 0).unwrap().ty == Some(Ty::U8)
                },
            ),
            (
                format!(
                    "{f}param.0.type = {{ is = \"enum E\", by = \"person\" }}\n[enum.E]\n\
                type = {{ is = \"u8\", by = \"person\" }}\n"
                ),
                "value.5.name",
                "\"GO\"",
                |g| g.value_name("enum E", 5) == Some("GO"),
            ),
            (of_a.clone(), "name", "\"Actor\"", |g| {
                g.type_name("struct A") == Some("Actor")
            }),
        ];
        for (at, what, is, does) in all {
            let g = of(&format!("{at}{what} = {{ is = {is}, by = \"person\" }}\n"));
            let key = what.trim_end_matches(".type");
            let listed = (g.facts.clashes().map(|c| c.to_string()))
                .chain(crate::astray::astray(&g))
                .filter(|l| l.contains(key))
                .collect::<Vec<_>>();
            assert!(does(&g) || !listed.is_empty(), "{at}{what} = {is}");
        }
    }

    #[test]
    fn what_it_takes_and_a_name_outlive_the_rules() {
        let g = settled(
            r#"[function.0x08000024]
name = { is = "unknown", by = "agents", sure = 90, why = "w" }
takes = { is = 3, by = "agents", sure = 90, why = "w" }"#,
        );
        assert_eq!(g.sigs[&(GET | 1)].params.len(), 3);
        assert_eq!(g.facts.name(&Thing::Func(GET)), None);
    }
}
