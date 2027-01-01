// The sources that decide how a check is done and what it says: an edit to
// one of these makes every verdict anew. `build.rs` takes this file in too.
// What a check takes from any other file of ours is in each function's key as
// it came out, and a test of `verdicts.rs` holds the two lists to the code.

/// Of `src/`.
const CHECK: &[&str] = &[
    "arm.rs",
    "check.rs",
    "inputs.rs",
    "mem.rs",
    "run.rs",
    "steer.rs",
    "value.rs",
    "verdicts.rs",
    "verdicts/sources.rs",
    "word.rs",
];

/// Of other crates: the interpreter, and how code is decoded to blocks and
/// types are laid out. `unarm` and the rest are in the lock file.
const THEIRS: &[&str] = &[
    "build.rs",
    "Cargo.toml",
    "../../Cargo.lock",
    "../armv4t/Cargo.toml",
    "../armv4t/src",
    "../codegen/src/func.rs",
    "../codegen/src/types.rs",
];
