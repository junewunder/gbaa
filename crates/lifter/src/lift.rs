//! A function through the levels, and a whole game to where no rule has
//! more to say.

use crate::facts::{By, Spot, Type};
use crate::game::Game;
use crate::tree::{self, Prog};
use crate::value::{At, Fun, Op, Seen, Sig, Term, To, Why};
use crate::{build, frame, infer, odd, print, simp};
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
    let f = made(g, k, false);
    // Who reads what a call left isn't made from C.
    let left = f.as_ref().map_or(true, |f| {
        let mut all = frame::lacks(g, f).into_iter();
        all.any(|(w, _)| matches!(w, Why::Left(Some(_), _)))
    });
    match left.then(|| made(g, k, true)) {
        Some(Ok(by_hand)) => Ok(by_hand),
        _ => f,
    }
}

fn made(g: &Game, k: u32, by_hand: bool) -> Result<Fun, String> {
    let r = simp::Rules { w: g };
    let sizes = (g.facts.stack(k & !1))
        .filter_map(|(o, t)| Some((-(o as i32), g.size(t.ty.as_ref()?))))
        .collect();
    let mut seen = Seen {
        odd: g.odds.get(&k).cloned().unwrap_or_default(),
        ..Default::default()
    };
    let mut f = loop {
        let mut f = build::build(g, k, by_hand, &seen)?;
        let done = frame::resolve(g, &mut f, &r, &sizes);
        for v in 0..f.ops.len() {
            if let Op::Call(To::Ptr(p), _) = f.ops[v]
                && let Some(to) = f.konst(p).filter(|to| g.sigs.contains_key(to))
                && let Some(&at) = f.at.get(&v)
            {
                f.seen.known.insert(at, to);
            }
        }
        for (why, _) in frame::lacks(g, &f) {
            if let Why::Bios(_, r, at) = why {
                *f.seen.bios.entry(at).or_default() |= r == At::Reg(3);
            }
        }
        // Once the call gives r3, whoever reads it does so by that.
        let live = f.live();
        for v in (0..f.ops.len()).filter(|&v| live[v]) {
            if let Op::Nth(c, 3) = f.ops[v]
                && let Op::Call(To::Swi(_), _) = f.ops[c]
                && let Some(&at) = f.at.get(&c)
            {
                f.seen.bios.insert(at, true);
            }
        }
        if f.seen == seen {
            done?;
            break f;
        }
        seen = f.seen;
    };
    r.induction(&mut f);
    r.flags(&mut f);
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

/// Where it stops, whatever is still new.
const ROUNDS: usize = 80;

impl Game {
    /// Lists the sizes given for locals that the code contradicts.
    fn too_small(&mut self) {
        let all: Vec<(u32, (i32, u32, u32))> = (self.values.iter())
            .filter_map(|(&k, f)| Some((k & !1, f.as_ref().ok()?)))
            .flat_map(|(k, f)| f.small.iter().map(move |&s| (k, s)))
            .collect();
        for (k, (o, given, size)) in all {
            let at = Spot::Stack(k, o.unsigned_abs());
            let but = match given > size {
                true => "the frame has no room for that there",
                false => "the code uses more from there",
            };
            let why = format!("given {given} bytes, but {but}");
            let t = Type {
                c: format!("u8 [{size}]"),
                ty: Some(Ty::Bytes(size)),
            };
            self.facts.say(at, Some(t), By::Rule, &why);
        }
    }

    /// The functions that come out otherwise now: whether an argument is passed
    /// that nothing here set goes by what the callee does with it
    /// ([`crate::unset::uses`]), and that may have been built at the same time.
    fn late(&self) -> Vec<u32> {
        let unsure = |f: &Fun| {
            f.ops.iter().any(|o| {
                let Op::Call(To::Fn(k), args) = o else {
                    return false;
                };
                let unset = |&a: &usize| matches!(f.ops[a], Op::Undef(_));
                args.len() < self.sigs[k].params.len() || args.iter().any(unset)
            })
        };
        let all = self.values.par_iter();
        let all = all.filter_map(|(&k, f)| Some((k, f.as_ref().ok().filter(|f| unsure(f))?)));
        let other = all.filter(|(k, f)| safely(|| settled(self, *k)).as_ref() != Ok(*f));
        other.map(|(k, _)| k).collect()
    }

    /// Runs the rules that carry what one function shows to the others,
    /// until nothing is new. Gives the rounds it took. Where it has to stop
    /// before, [`Game::unsettled`] says so.
    pub fn settle(&mut self) -> usize {
        self.rounds(ROUNDS)
    }

    fn rounds(&mut self, most: usize) -> usize {
        let keys: Vec<u32> = self.blocks.keys().copied().collect();
        let mut redo = keys.clone();
        let mut first = self.sigs.clone();
        // What said something of itself, and what had to take it back: that
        // says nothing any more, so that this ends.
        let (mut told, mut back) = (BTreeSet::new(), BTreeSet::new());
        for round in 1..=most {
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
            // One that only lacks what it is granted next says something again.
            let asks: BTreeSet<u32> = (fs.par_iter())
                .filter(|f| {
                    let granted = |w: &Why| matches!(w, Why::Left(Some(_), _));
                    frame::lacks(self, f).iter().all(|(w, _)| granted(w))
                })
                .map(|f| f.key)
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
                    if told.contains(&k) && !asks.contains(&k) {
                        back.insert(k);
                    }
                    s.params.clone_from(&first[&k].params);
                    self.bits.remove(&k);
                    continue;
                };
                told.insert(k);
                if s.gives.len() == 1 && b != !0 {
                    self.bits.insert(k, b);
                } else {
                    self.bits.remove(&k);
                }
                for (p, r) in s.params.iter_mut().zip(read) {
                    p.bits = r;
                }
                // Nobody said how many it takes: as many as it looks at.
                if !s.given {
                    let c_like = |s: &Sig| At::arg(s.params.len().wrapping_sub(1));
                    while let Some(p) = s.params.last()
                        && !p.read()
                        && p.at == c_like(s)
                    {
                        s.params.pop();
                    }
                }
            }
            let moved = |g: &Game| -> BTreeSet<u32> {
                let all = keys.iter().copied();
                all.filter(|&k| before[&k] != face(g, k)).collect()
            };
            let calls = |f: &Fun, moved: &BTreeSet<u32>| {
                let mut ops = f.ops.iter();
                ops.any(|o| matches!(o, Op::Call(To::Fn(k), _) if moved.contains(k)))
            };
            // One that calls what is called in another way from now on may
            // ask for what it then has no use for.
            let now = moved(self);
            let sure: Vec<&Fun> = (fs.par_iter().copied())
                .filter(|f| !now.contains(&f.key) && !calls(f, &now))
                .collect();
            odd::grant(self, &sure, &mut first);
            let moved = moved(self);
            self.values = values;
            let again = |g: &Game, moved: &BTreeSet<u32>| -> Vec<u32> {
                let to = |f: &Result<Fun, _>| {
                    (f.as_ref()).map_or(!moved.is_empty(), |f: &Fun| calls(f, moved))
                };
                let all = g.values.iter();
                all.filter(|(k, f)| moved.contains(k) || to(f))
                    .map(|(&k, _)| k)
                    .collect()
            };
            redo = again(self, &moved);
            if new == 0 && redo.is_empty() && !self.through {
                // From now on a call passes whatever its callee reads.
                self.through = true;
                redo = again(self, &keys.iter().copied().collect());
            }
            if new == 0 && redo.is_empty() {
                let all = self.values.par_iter().filter_map(|v| v.1.as_ref().ok());
                let all = all.map(|f| odd::left(self, f));
                let all = all.reduce(odd::Asked::default, odd::Asked::or);
                let new = odd::give(self, &all, &mut first);
                redo = again(self, &new);
            }
            if new == 0 && redo.is_empty() {
                redo = self.late();
            }
            if new == 0 && redo.is_empty() {
                let gone = odd::unpassed(self, &mut first);
                redo = again(self, &gone);
            }
            if new == 0 && redo.is_empty() {
                let odd = crate::parity::find(self);
                redo = again(self, &odd);
            }
            if new == 0 && redo.is_empty() {
                self.too_small();
                self.borne = crate::callers::borne(self);
                self.devices = crate::callers::Devices::of(self);
                self.memory = crate::callers::Memory::of(self);
                crate::reach::faces(self);
                return round;
            }
        }
        self.unsettled = Some(redo.len());
        self.too_small();
        self.borne = crate::callers::borne(self);
        self.devices = crate::callers::Devices::of(self);
        self.memory = crate::callers::Memory::of(self);
        crate::reach::faces(self);
        most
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

    /// Rules that are stopped before nothing is new say so.
    #[test]
    fn what_does_not_settle_is_said() {
        let of = |most: usize| {
            let mut g = Game::of(rom(), vec![], Doc::default()).unwrap();
            (g.rounds(most), g.unsettled.is_some())
        };
        assert_eq!(of(1), (1, true));
        let (rounds, stopped) = of(super::ROUNDS);
        assert!(rounds < super::ROUNDS && !stopped, "{rounds}");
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
