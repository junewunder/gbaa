//! What a kept verdict rests on besides its function: the code that runs a
//! check, as it is compiled into this program (`src/verdicts.rs`). Reading
//! the sources when the tool runs could key an old program by new code.
use std::{env, fs, path::Path, process::Command};

include!("src/verdicts/sources.rs");

fn add(h: &mut blake3::Hasher, path: &Path) {
    if path.is_dir() {
        let all = fs::read_dir(path).unwrap();
        let mut all: Vec<_> = all.map(|e| e.unwrap().path()).collect();
        all.sort();
        all.iter().for_each(|p| add(h, p));
    } else {
        let text = fs::read(path).unwrap();
        h.update(path.as_os_str().as_encoded_bytes());
        h.update(&[0]);
        h.update(blake3::hash(&text).as_bytes());
    }
}

fn main() {
    let mut h = blake3::Hasher::new();
    let rustc = Command::new(env::var_os("RUSTC").unwrap())
        .arg("-vV")
        .output()
        .unwrap();
    assert!(rustc.status.success());
    h.update(&rustc.stdout);
    for name in ["TARGET", "CARGO_ENCODED_RUSTFLAGS", "PROFILE", "OPT_LEVEL"] {
        h.update(env::var(name).unwrap().as_bytes());
        h.update(&[0]);
    }
    let ours = CHECK.iter().map(|f| format!("src/{f}"));
    for path in ours.chain(THEIRS.iter().map(|f| f.to_string())) {
        println!("cargo:rerun-if-changed={path}");
        add(&mut h, Path::new(&path));
    }
    println!("cargo:rustc-env=CHECK_VERSION={}", h.finalize());
}
