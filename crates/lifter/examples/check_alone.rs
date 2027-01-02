//! The files that do a check, and nothing else of the lifter: this builds only
//! if what they use of ours is in them. `build.rs` reads the list from here,
//! and every kept verdict goes by all of it (`src/view.rs`). If one of them
//! needs something of another file, put what it found in the `View`, or the
//! file here. It does nothing when run.
// Of what nobody outside sees, clippy says more.
#![allow(dead_code, clippy::enum_variant_names)]

#[path = "../src/arm.rs"]
mod arm;
#[path = "../src/carried.rs"]
mod carried;
#[path = "../src/check.rs"]
mod check;
#[path = "../src/inputs.rs"]
mod inputs;
#[path = "../src/lent.rs"]
mod lent;
#[path = "../src/mem.rs"]
mod mem;
#[path = "../src/prog.rs"]
mod prog;
#[path = "../src/run.rs"]
mod run;
#[path = "../src/steer.rs"]
mod steer;
#[path = "../src/value.rs"]
mod value;
#[path = "../src/view.rs"]
mod view;
#[path = "../src/word.rs"]
mod word;

fn main() {}
