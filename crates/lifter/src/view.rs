//! All that a check is given: of the whole game ([`World`]) and of the function
//! it checks ([`View`]).
//!
//! A kept verdict ([`crate::verdicts`]) is only good if its key has all it
//! went by, and a key written by hand as a list of that goes wrong, in
//! silence, each time the check asks for something new. So it isn't written.
//! The check never has the [`crate::game`] or the facts, only these two; they
//! hold nothing but data; and the key is all of both, by `derive(Hash)`.
//! What isn't here can't be read, and what is here can't be left out.
//!
//! One thing is not in the key, for it changes when any function does and few
//! checks go by it: which words of RAM hold a device's address. It can only
//! be asked word by word ([`World::word`]), and each question is noted with
//! its answer. A kept verdict is good while all of those are still so
//! ([`holds`]).
//!
//! The same of the code. A check is done by the files that
//! `examples/check_alone.rs` lists, and by no others of ours: that example is
//! those files and nothing else, so it doesn't build if one of them uses
//! anything of another. `build.rs` takes the list from there.
//!
//! What only a reader needs (names of functions, arguments and locals) is
//! left empty here: no verdict says it, so none has to be made again for it.

use crate::arm::Code;
use crate::check::Trust;
use crate::prog::S;
use crate::value::{At, Bin, Fun};
use crate::word::T;
use codegen::types::Ty;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// The words of RAM that hold a device's address, and which.
pub type Words = BTreeMap<u32, BTreeSet<u32>>;

/// What a check asks of a game beyond its function.
pub struct World<'a> {
    all: &'a Whole,
    words: &'a Words,
    asked: RefCell<Words>,
}

impl<'a> World<'a> {
    pub fn new(all: &'a Whole, words: &'a Words) -> World<'a> {
        World {
            all,
            words,
            asked: RefCell::default(),
        }
    }
    /// The devices whose address the word at `a` may hold.
    pub fn word(&self, a: u32) -> Option<&BTreeSet<u32>> {
        let is = self.words.get(&a);
        let mut asked = self.asked.borrow_mut();
        asked
            .entry(a)
            .or_insert_with(|| is.cloned().unwrap_or_default());
        is
    }
    /// What was asked, with the answers: of a word that holds none, nothing.
    pub fn asked(self) -> Words {
        self.asked.into_inner()
    }
}

/// Whether all that was `asked` would be answered the same by `now`.
pub fn holds(asked: &Words, now: &Words) -> bool {
    let none = BTreeSet::new();
    (asked.iter()).all(|(a, is)| now.get(a).unwrap_or(&none) == is)
}

impl std::ops::Deref for World<'_> {
    type Target = Whole;
    fn deref(&self) -> &Whole {
        self.all
    }
}

/// What is so of the whole game by its code alone: in the key of every
/// verdict, so nothing belongs here that an edit of a rule or a fact changes.
#[derive(Hash)]
pub struct Whole {
    pub rom: &'static [u8],
    pub functions: BTreeMap<u32, Any>,
}

/// What may be asked of any function there is: a pointer may lead to it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Any {
    /// Whether it can be called, and whether its code is known.
    pub called: bool,
    pub code: bool,
    /// The register it gives its result in.
    pub result: usize,
    /// Those of r0-r3 and r12 it leaves alone.
    pub kept: Vec<usize>,
    /// The division it does.
    pub divides: Option<Bin>,
}

impl Whole {
    pub fn is(&self, k: u32) -> bool {
        self.functions.get(&k).is_some_and(|f| f.called)
    }
    pub fn has_code(&self, k: u32) -> bool {
        self.functions.get(&k).is_some_and(|f| f.code)
    }
    pub fn result(&self, k: u32) -> usize {
        self.functions.get(&k).map_or(0, |f| f.result)
    }
    pub fn kept(&self, k: u32) -> &[usize] {
        self.functions.get(&k).map_or(&[], |f| &f.kept)
    }
    pub fn division(&self, k: u32) -> Option<Bin> {
        self.functions.get(&k)?.divides
    }
}

/// A type someone says something has.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Typed {
    /// As C.
    pub c: String,
    pub ty: Option<Ty>,
    /// How big what it points to is, and where the game has such things: each
    /// place, how many in a row and how far apart.
    pub size: u32,
    pub have: Vec<(u32, u32, u32)>,
}

impl Typed {
    pub fn is_void(&self) -> bool {
        self.c == "void"
    }
    pub fn to(&self) -> Option<&Ty> {
        match &self.ty {
            Some(Ty::Ptr(t)) => Some(t),
            _ => None,
        }
    }
}

/// How a function is called: where it finds each argument, the bits of it that
/// it looks at, and where it leaves what it gives.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Called {
    pub at: Vec<At>,
    pub bits: Vec<u32>,
    pub gives: Vec<At>,
}

/// What is asked of the function that is checked, and of each it calls by
/// name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Face {
    /// As we call it, and as its code alone shows.
    pub sig: Option<Called>,
    pub code: Option<Called>,
    pub params: Vec<Option<Typed>>,
    pub returns: Option<Typed>,
    /// The bits its result can have, where not all.
    pub gives: Option<u32>,
    /// Whether nobody reads its result.
    pub unread: bool,
    /// Whether it has a check of its own that bears this out.
    pub converted: bool,
}

/// What the function that is checked is known to be given.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Given {
    /// Its type is what all callers bear out.
    pub borne: bool,
    /// It is no device's address.
    pub memory: bool,
    /// The devices some caller gives it the address of.
    pub devices: BTreeSet<u32>,
}

/// Something written in the facts: in words, and who wrote it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Told {
    pub say: String,
    /// The decompilation or a person.
    pub sure: bool,
    /// From the facts files, which someone here can mend.
    pub ours: bool,
}

/// One function.
#[derive(Clone, Debug, Hash)]
pub struct View {
    pub fun: Fun,
    /// Its blocks as values, before any rule has been at them.
    pub raw: Fun,
    pub arm: Code,
    /// Which of its values nothing may have set.
    pub unset: Vec<bool>,
    /// The variables that may be read where nothing set them.
    pub not_set: BTreeSet<String>,
    /// What it does with what nothing set, and whether that is what a function
    /// it calls by name gives.
    pub junk: Vec<(bool, String)>,
    /// The registers of r0-r3 that come to such a place as they came.
    pub came: BTreeSet<u8>,
    /// The arguments that nothing set, by the call and their number, of which
    /// the callee makes nothing with what else it is given.
    pub idle: BTreeSet<(u32, usize)>,
    /// Whether it may be called through a pointer.
    pub held: bool,
    /// And makes nothing for r0: that what it leaves there is a leftover is for
    /// the verdict of who reads it to say.
    pub silent: bool,
    /// How many arguments its calls through a pointer pass, where there may be
    /// more; each with whether the decompilation or a person says so.
    pub cut: Vec<(bool, String)>,
    /// Of its calls through a pointer that is loaded from a table in the
    /// cartridge, whom that has.
    pub tables: BTreeMap<u32, BTreeSet<u32>>,
    /// How many of its calls go through a pointer to where nobody knows.
    pub blind: usize,
    /// The stretches of its frame its callees can get at, if all are known.
    pub lent: Option<Vec<Range<i32>>>,
    /// Its own, and of each it calls by name.
    pub faces: BTreeMap<u32, Face>,
    pub given: Vec<Given>,
    /// What is written in the facts that bears on it.
    pub trust: BTreeMap<Trust, Told>,
    /// If its tree is what is checked.
    pub tree: Option<Tree>,
    /// Those it calls that have no check of their own, and that a check of it
    /// tries first; of them, whether some value of theirs is missing.
    pub tried: BTreeMap<u32, View>,
    pub missing: bool,
}

impl View {
    pub fn param(&self, k: u32, n: usize) -> Option<&Typed> {
        self.faces.get(&k)?.params.get(n)?.as_ref()
    }
    pub fn returns(&self, k: u32) -> Option<&Typed> {
        self.faces.get(&k)?.returns.as_ref()
    }
    pub fn own(&self) -> Option<&Face> {
        self.faces.get(&self.fun.key)
    }
    pub fn borne(&self, n: usize) -> bool {
        self.given.get(n).is_some_and(|g| g.borne)
    }
}

/// What a run of a program tree needs of it.
#[derive(Clone, Debug, Hash)]
pub struct Tree {
    /// Each variable's type, and which argument it starts as.
    pub vars: Vec<(T, Option<usize>)>,
    /// Where each local that has an address is.
    pub objs: Vec<i32>,
    /// Those of them whose address goes somewhere.
    pub lent: BTreeSet<usize>,
    pub ret: bool,
    pub body: Vec<S>,
    /// Of each place ([`crate::prog::places`]).
    pub places: Vec<Placed>,
    pub moved: Moves,
}

#[derive(Clone, Debug, Hash)]
pub struct Placed {
    /// How big what it is in is.
    pub size: u32,
    /// Whether the print has a reference there.
    pub referred: bool,
    /// How many elements each array has that a step of it goes into, by the
    /// step, if it is in a local that is a variable of the print's.
    pub arrays: Vec<Option<u32>>,
}

/// What a program does in another order than its code, or not as often, for
/// all that is known: as `Moved` has it.
#[derive(Clone, Debug, Default, Hash)]
pub struct Moves {
    pub any: bool,
    pub calls: bool,
    pub past: bool,
    pub loads: bool,
    /// What has to be in memory, and whether someone sure says what it is.
    pub unless: Vec<(bool, String)>,
}
