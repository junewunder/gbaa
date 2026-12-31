//! The lifter: from a function's machine code to Rust a person can read.
//!
//! It goes through levels, each a data type with one job, and each checked
//! against the one it came from before anything is built on it:
//!
//! 1. **Decoded blocks** (`codegen::func`): the instructions, as found.
//! 2. **Values**: what the function computes. No registers, no flags, no
//!    stack pointer; the reads, writes and calls it does, in order.
//! 3. **The program tree**: the same as statements, loops and variables.
//! 4. **The print**: the tree's text. It only prints.
//!
//! Beside them are the **facts** ([`facts`]): what people, decompilations,
//! agents and rules have said about names and types. A level may read the
//! facts; only [`facts::Facts::say`] changes them, and it never lets a
//! rule overrule what was given. No fact changes what a function does, so a
//! wrong one makes a worse print, never a wrong one.

pub mod facts;
