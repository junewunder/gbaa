//! What is known about a game beyond its machine code: names, types,
//! layouts, each with who says so.
//!
//! One store, one gate. The names files (a decompilation), the facts files
//! ([`file`], written by people and agents) and the rules
//! ([`crate::infer`]) all put what they know in through [`Facts::say`], and
//! everything else asks [`Facts::ty`] and [`Facts::name`]. So "a rule never
//! overrules a type that was given" is one `match`, here, and not a habit
//! each rule has to keep.

pub mod file;

use codegen::types::Ty;
use std::collections::BTreeMap;
use std::fmt;

/// Who says so, from the least trusted up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum By {
    /// One agent alone, or a rule that isn't sure.
    Guess,
    /// Worked out from the code by a fixed rule.
    Rule,
    /// Agents who worked apart and agreed.
    Agents,
    /// The game's own decompilation.
    Decompilation,
    Person,
}

impl By {
    /// Whether someone gave it: no rule may touch it.
    pub fn given(self) -> bool {
        self > By::Rule
    }
}

impl fmt::Display for By {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            By::Guess => "a guess",
            By::Rule => "a rule",
            By::Agents => "agents",
            By::Decompilation => "the decompilation",
            By::Person => "a person",
        })
    }
}

/// Where in the machine code a value was first put: what a local of a
/// function is known by, whatever the rules make of the function later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Origin {
    /// The instruction, or for a value that joins several the first of the
    /// block they join at.
    pub at: u32,
    pub join: bool,
    pub home: Home,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Home {
    Reg(u8),
    /// The stack word this far below the stack pointer the function was
    /// called with.
    Stack(u32),
}

/// `08002d60-r4`; `08002d60-join-s24` is what the ways into the block at
/// 08002d60 leave in the stack word 24 (decimal) below the frame's top.
impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "0x{:08x}-", self.at)?;
        if self.join {
            f.write_str("join-")?;
        }
        match self.home {
            Home::Reg(r) => write!(f, "r{r}"),
            Home::Stack(o) => write!(f, "s{o}"),
        }
    }
}

impl std::str::FromStr for Origin {
    type Err = String;
    fn from_str(s: &str) -> Result<Origin, String> {
        let bad = || format!("{s} isn't a local (0x08002d60-r4, 0x08002d60-join-r4)");
        let (at, rest) = s.split_once('-').ok_or_else(bad)?;
        let at = file::number(at).ok_or_else(bad)?;
        let (join, home) = match rest.strip_prefix("join-") {
            Some(h) => (true, h),
            None => (false, rest),
        };
        let n = |h: &str| h.parse::<u32>().map_err(|_| bad());
        let home = match home.split_at_checked(1).ok_or_else(bad)? {
            ("r", h) => Home::Reg(n(h)?.try_into().map_err(|_| bad())?),
            ("s", h) => Home::Stack(n(h)?),
            _ => return Err(bad()),
        };
        Ok(Origin { at, join, home })
    }
}

/// A function, by its address without the Thumb bit.
pub type Func = u32;

/// Something that has a type.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Spot {
    Param(Func, usize),
    /// What a function returns.
    Returns(Func),
    /// What it returns where argument `.1` is the constant `.2`: an
    /// allocator by its size, a table of objects by its index.
    Case(Func, usize, u32),
    Global(u32),
    /// A struct's field, by the struct's C name (`struct Actor`) and offset.
    Field(String, u32),
    Local(Func, Origin),
    /// An addressable local, by how far below the frame's top it starts.
    Stack(Func, u32),
}

impl fmt::Display for Spot {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Spot::Param(k, n) => write!(f, "function 0x{k:08x} param.{n}"),
            Spot::Returns(k) => write!(f, "function 0x{k:08x} returns"),
            Spot::Case(k, n, c) => write!(f, "function 0x{k:08x} case.{n}.{c:#x}"),
            Spot::Global(a) => write!(f, "global 0x{a:08x}"),
            Spot::Field(s, o) => write!(f, "{s} field.{o:#x}"),
            Spot::Local(k, o) => write!(f, "function 0x{k:08x} local.{o}"),
            Spot::Stack(k, o) => write!(f, "function 0x{k:08x} stack.{o:#x}"),
        }
    }
}

/// A C type: how it is written, and how it is laid out where that is known
/// (`void *` and a pointer to a struct nobody described are not).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Type {
    pub c: String,
    pub ty: Option<Ty>,
}

impl Type {
    pub fn is_void(&self) -> bool {
        self.c == "void"
    }
    /// What it points at, if it is a pointer to something laid out.
    pub fn to(&self) -> Option<&Ty> {
        match &self.ty {
            Some(Ty::Ptr(t)) => Some(t),
            _ => None,
        }
    }
    /// How many arguments a function it points at takes.
    pub fn takes(&self) -> Option<usize> {
        let a = self.c.split_once("(*)(")?.1.strip_suffix(')')?.trim();
        if a == "void" {
            return Some(0);
        }
        let mut depth = 0;
        let mut n = 1;
        for c in a.chars() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 => n += 1,
                _ => {}
            }
        }
        (!a.is_empty()).then_some(n)
    }
}

/// What someone says a type is; `None`: they looked, and the code doesn't
/// show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    pub is: Option<Type>,
    pub by: By,
    pub why: String,
}

/// Something one source says that another, more or as trusted, doesn't.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Clash {
    pub about: String,
    pub kept: String,
    pub kept_by: By,
    pub other: String,
    pub other_by: By,
    /// Why the other says so.
    pub why: String,
}

impl fmt::Display for Clash {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "{}: {} ({}), but {} says {}",
            self.about, self.kept, self.kept_by, self.other_by, self.other
        )?;
        if !self.why.is_empty() {
            write!(f, ": {}", self.why)?;
        }
        Ok(())
    }
}

/// What came of saying something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    New,
    /// It was known, from someone trusted as much or more.
    Known,
    /// Someone trusted as much or more says otherwise; that stays.
    Refused,
}

/// Something with a name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Thing {
    Func(Func),
    /// The source file a function belongs in.
    Module(Func),
    Spot(Spot),
    /// A struct, union or enum, by the name its uses give it.
    Type(String),
    /// A value of an enum.
    Value(String, u32),
}

impl fmt::Display for Thing {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Thing::Func(k) => write!(f, "function 0x{k:08x} name"),
            Thing::Module(k) => write!(f, "function 0x{k:08x} module"),
            Thing::Spot(s) => write!(f, "{s} name"),
            Thing::Type(s) => write!(f, "{s} name"),
            Thing::Value(s, v) => write!(f, "{s} value.{v} name"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub is: String,
    pub by: By,
    /// 0 to 100.
    pub sure: u8,
}

/// Below this a name is a remark beside the code, not a name in it.
pub const SURE: u8 = 60;

#[derive(Clone, Debug, Default)]
pub struct Facts {
    types: BTreeMap<Spot, Said>,
    names: BTreeMap<Thing, Named>,
    /// A sentence on what something is for.
    pub about: BTreeMap<Thing, String>,
    /// How many arguments a function takes, where someone gave it.
    pub takes: BTreeMap<Func, (usize, By)>,
    /// How many the call through a pointer at this address passes.
    pub passes: BTreeMap<u32, (usize, By)>,
    clashes: BTreeMap<(String, By), Clash>,
}

impl Facts {
    /// The one way in for a type. Whoever is trusted more is kept; of two
    /// trusted alike the first is, and what the other says is listed.
    pub fn say(&mut self, at: Spot, is: Option<Type>, by: By, why: &str) -> Heard {
        let new = Said {
            is,
            by,
            why: why.to_string(),
        };
        let Some(old) = self.types.get(&at) else {
            self.types.insert(at, new);
            return Heard::New;
        };
        let same = old.is == new.is;
        if new.by > old.by {
            let lost = std::mem::replace(self.types.get_mut(&at).unwrap(), new.clone());
            if !same {
                self.clash(at.to_string(), &new, &lost);
            }
            return if same { Heard::Known } else { Heard::New };
        }
        if same {
            return Heard::Known;
        }
        let old = old.clone();
        self.clash(at.to_string(), &old, &new);
        Heard::Refused
    }

    fn clash(&mut self, about: String, kept: &Said, other: &Said) {
        // Two rules that see different things leave it open; that is no
        // news to anyone.
        if !kept.by.given() {
            return;
        }
        let text = |s: &Said| s.is.as_ref().map_or("not known".into(), |t| t.c.clone());
        self.clashes.insert(
            (about.clone(), other.by),
            Clash {
                about,
                kept: text(kept),
                kept_by: kept.by,
                other: text(other),
                other_by: other.by,
                why: other.why.clone(),
            },
        );
    }

    /// The type of something, if anyone says.
    pub fn ty(&self, at: &Spot) -> Option<&Type> {
        self.types.get(at)?.is.as_ref()
    }

    pub fn said(&self, at: &Spot) -> Option<&Said> {
        self.types.get(at)
    }

    /// Whether someone has settled it, if only as not known: nothing to
    /// ask about, and nothing for a rule to fill.
    pub fn settled(&self, at: &Spot) -> bool {
        self.types.get(at).is_some_and(|s| s.by.given())
    }

    pub fn types(&self) -> impl Iterator<Item = (&Spot, &Said)> {
        self.types.iter()
    }

    /// The last global with a type at or before `a`.
    pub fn global_under(&self, a: u32) -> Option<(u32, &Type)> {
        let at = self.types.range(Spot::Global(0)..=Spot::Global(a));
        at.rev().find_map(|(s, t)| match s {
            Spot::Global(g) => Some((*g, t.is.as_ref()?)),
            _ => None,
        })
    }

    /// The types given for a function's locals.
    pub fn locals(&self, k: Func) -> impl Iterator<Item = (Origin, &Type)> {
        let zero = Origin {
            at: 0,
            join: false,
            home: Home::Reg(0),
        };
        self.types
            .range(Spot::Local(k, zero)..Spot::Local(k + 1, zero))
            .filter_map(|(s, t)| match s {
                Spot::Local(_, o) => Some((*o, t.is.as_ref()?)),
                _ => None,
            })
    }

    /// The cases known for a function's result, as (argument, value, type).
    pub fn cases(&self, k: Func) -> impl Iterator<Item = (usize, u32, &Type)> {
        self.types
            .range(Spot::Case(k, 0, 0)..=Spot::Case(k, usize::MAX, u32::MAX))
            .filter_map(|(s, t)| match s {
                Spot::Case(_, n, c) => Some((*n, *c, t.is.as_ref()?)),
                _ => None,
            })
    }

    /// The sizes given for a function's addressable locals.
    pub fn stack(&self, k: Func) -> impl Iterator<Item = (u32, &Type)> {
        self.types
            .range(Spot::Stack(k, 0)..=Spot::Stack(k, u32::MAX))
            .filter_map(|(s, t)| match s {
                Spot::Stack(_, o) => Some((*o, t.is.as_ref()?)),
                _ => None,
            })
    }

    /// The one way in for a name, by the same order of trust.
    pub fn call(&mut self, at: Thing, is: &str, by: By, sure: u8) -> Heard {
        let new = Named {
            is: is.to_string(),
            by,
            sure,
        };
        let Some(old) = self.names.get(&at) else {
            self.names.insert(at, new);
            return Heard::New;
        };
        if old.is == new.is {
            if new.by > old.by {
                self.names.insert(at, new);
            }
            return Heard::Known;
        }
        let (kept, other) = if new.by > old.by {
            (new.clone(), old.clone())
        } else {
            (old.clone(), new.clone())
        };
        if kept.by.given() {
            let about = at.to_string();
            self.clashes.insert(
                (about.clone(), other.by),
                Clash {
                    about,
                    kept: kept.is.clone(),
                    kept_by: kept.by,
                    other: other.is,
                    other_by: other.by,
                    why: String::new(),
                },
            );
        }
        if new.by > old.by {
            self.names.insert(at, new);
            Heard::New
        } else {
            Heard::Refused
        }
    }

    /// Its name, if someone is sure enough of one.
    pub fn name(&self, at: &Thing) -> Option<&str> {
        let n = self.names.get(at)?;
        (n.sure >= SURE).then_some(n.is.as_str())
    }

    /// A name nobody is sure enough of, for a remark.
    pub fn maybe(&self, at: &Thing) -> Option<&Named> {
        self.names.get(at).filter(|n| n.sure < SURE)
    }

    pub fn names(&self) -> impl Iterator<Item = (&Thing, &Named)> {
        self.names.iter()
    }

    /// Where what was given and what something else says don't agree.
    pub fn clashes(&self) -> impl Iterator<Item = &Clash> {
        self.clashes.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(c: &str, ty: Ty) -> Option<Type> {
        Some(Type {
            c: c.into(),
            ty: Some(ty),
        })
    }
    fn spots() -> Vec<Spot> {
        let at = "0x08000010-join-r4".parse().unwrap();
        vec![
            Spot::Param(8, 0),
            Spot::Returns(8),
            Spot::Case(8, 1, 5),
            Spot::Global(0x0200_0000),
            Spot::Field("struct A".into(), 4),
            Spot::Local(8, at),
            Spot::Stack(8, 0x18),
        ]
    }

    /// The failure that asked for this module: three agents rightly called
    /// a counter `u32`, and a rule made it a pointer because 10 is added.
    #[test]
    fn a_rule_never_replaces_what_was_given() {
        let ptr = || t("u8 *", Ty::Ptr(Box::new(Ty::U8)));
        for by in [By::Agents, By::Decompilation, By::Person] {
            for s in spots() {
                for given in [t("u32", Ty::U32), None] {
                    let mut f = Facts::default();
                    f.say(s.clone(), given.clone(), by, "");
                    for rule in [By::Rule, By::Guess] {
                        assert_eq!(f.say(s.clone(), ptr(), rule, "10 is added"), Heard::Refused);
                    }
                    assert_eq!(f.said(&s).unwrap().is, given);
                    assert_eq!(f.said(&s).unwrap().by, by);
                    assert_eq!(f.clashes().count(), 2, "{s}");
                }
            }
        }
    }

    #[test]
    fn what_is_given_replaces_a_rule_whichever_came_first() {
        for s in spots() {
            let mut f = Facts::default();
            f.say(s.clone(), t("u8", Ty::U8), By::Rule, "");
            assert_eq!(
                f.say(s.clone(), t("s8", Ty::I8), By::Agents, ""),
                Heard::New
            );
            assert_eq!(f.ty(&s).unwrap().c, "s8");
            assert_eq!(f.clashes().count(), 1);
        }
    }

    #[test]
    fn a_name_below_the_bar_is_a_remark() {
        let mut f = Facts::default();
        f.call(Thing::Func(8), "jump", By::Agents, 59);
        assert_eq!(f.name(&Thing::Func(8)), None);
        assert_eq!(f.maybe(&Thing::Func(8)).unwrap().is, "jump");
        f.call(Thing::Func(8), "leap", By::Person, 100);
        assert_eq!(f.name(&Thing::Func(8)), Some("leap"));
        f.call(Thing::Func(8), "hop", By::Agents, 100);
        assert_eq!(f.name(&Thing::Func(8)), Some("leap"));
    }

    #[test]
    fn origins_read_back() {
        for s in [
            "0x08002d60-r4",
            "0x08002d60-join-r11",
            "0x08002d60-join-s24",
        ] {
            assert_eq!(s.parse::<Origin>().unwrap().to_string(), s);
        }
        assert!("0x08002d60".parse::<Origin>().is_err());
        assert!("0x08002d60-é".parse::<Origin>().is_err());
    }

    #[test]
    fn a_function_pointers_arguments_are_counted() {
        let n = |c: &str| {
            Type {
                c: c.into(),
                ty: None,
            }
            .takes()
        };
        assert_eq!(n("void (*)(void)"), Some(0));
        assert_eq!(n("u8 (*)(u8, void (*)(u8, u8))"), Some(2));
        assert_eq!(n("void (*)()"), None);
        assert_eq!(n("u8 *"), None);
    }
}
