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
//! 4. **The print** ([`print`]): the tree's text. It only prints.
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
//! [`game::Game`] is where a level asks about anything outside the function
//! it has: another function's signature, a global, a type.
//! [`lift`] runs them.

pub mod arm;
pub mod astray;
pub mod book;
pub mod build;
pub mod check;
pub mod expr;
pub mod facts;
pub mod faults;
pub mod frame;
pub mod game;
pub mod infer;
pub mod inputs;
pub mod lift;
pub mod mem;
pub mod print;
pub mod proto;
pub mod prove;
pub mod run;
pub mod shape;
pub mod simp;
pub mod steer;
pub mod stuck;
#[cfg(test)]
mod tests;
pub mod tree;
pub mod value;
