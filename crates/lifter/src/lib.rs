//! The lifter: from a function's machine code to Rust a person can read.
//!
//! It goes through levels, each a data type with one job, and each checked
//! against the ARM code before anything is built on it:
//!
//! 1. **Decoded blocks** (`codegen::func`): the instructions, as found.
//! 2. **Values** ([`value::Fun`]): what the function computes. No
//!    registers, no flags, no stack pointer; the reads, writes and calls it
//!    does, in order. [`build`] makes them from the blocks, [`frame`] takes
//!    the stack apart, [`simp`] has the rules that make them fewer.
//! 3. **The program tree** ([`tree::Prog`]): the same as statements, loops
//!    and variables with types. Every choice is made here ([`shape`] for
//!    the loops and branches).
//!    [`reach`] says how each place in memory is got at, and who is handed
//!    the console for it.
//! 4. **The print** ([`print`]): the tree's text. It only prints.
//!
//! [`whole`] makes a Rust crate of a game's print, for the compiler to read
//! ([`consts`] has the types its named numbers get).
//!
//! [`check`] runs a level on made-up [`inputs`] beside the ARM interpreter
//! ([`arm`]);
//! [`prove`] asks a solver about the small loop-free ones.
//!
//! Beside them are the [`facts`]: what people, decompilations, agents and
//! rules have said about names and types, all in one store. Levels read
//! them; [`facts::Facts::say`] alone changes them, and never lets a rule
//! overrule what was given. A fact changes how a
//! function prints. Where one also changes what it does (a narrow type, a
//! count of arguments, `void`), the check says that it agrees only if the
//! fact is right.
//!
//! **What a narrow argument means.** `a0: u8` says that the function looks
//! at the low 8 bits of that register and no others. It doesn't say that
//! its callers clear the rest: compilers of the time left that to the
//! function called, so the ARM code often passes a word with more in it,
//! and the print's `x as u8` at the call is where those bits go. (`i8` is
//! the same 8 bits, read with their sign.) So the check
//!
//! - compares an argument only on the bits the function called looks at, by
//!   its own code and not by the type it was given;
//! - gives a function arguments with anything in the upper bits, whatever
//!   their types say. One that looks at a bit its type leaves out differs
//!   then, and so does a call that cuts such a bit off: it "agrees if" the
//!   type is right, and the verdict names it.
//!
//! **What a function takes and gives.** A [`value::Sig`] is a list of places
//! for each ([`value::At`]: a register, a flag, a word of the stack). From C
//! they are r0-r3 and the stack, and r0. Code written by hand, and the
//! compiler's own helpers, take and leave other registers and flags too, and
//! more than one: [`odd`] finds which. They are arguments and results like
//! the rest, in the order of the lists. What a call gives is then a value of
//! several words ([`word::T::Words`]), a tuple in the print, over which a line
//! says where each is: `// in: r0, r4; out: r2, r3`. A register that is put by
//! on the stack and read all the same is no argument, but a local that nothing
//! set.
//!
//! [`game::Game`] is where a level asks about anything outside the function
//! it has: another function's signature, a global, a type.
//! [`lift`] runs them.

pub mod arm;
pub mod astray;
pub mod book;
pub mod bridge;
pub mod build;
pub mod callers;
pub mod carried;
pub mod check;
pub mod consts;
pub mod expr;
pub mod facts;
pub mod faults;
pub mod forms;
pub mod frame;
pub mod game;
pub mod infer;
pub mod inputs;
pub mod kept;
mod left;
pub mod lent;
pub mod lift;
pub mod mem;
pub mod mode;
pub mod odd;
pub mod order;
pub mod print;
pub mod prog;
pub mod program;
pub mod proto;
pub mod prove;
pub mod reach;
pub mod run;
pub mod shape;
pub mod simp;
#[cfg(test)]
mod stated;
pub mod steer;
pub mod stuck;
pub mod tables;
#[cfg(test)]
mod tests;
pub mod text;
pub mod tree;
pub mod unset;
pub mod value;
pub mod verdicts;
pub mod view;
pub mod views;
pub mod waits;
pub mod whole;
pub mod word;
