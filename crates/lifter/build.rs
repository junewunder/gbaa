//! What a kept verdict rests on besides what the check is given: the code
//! that runs a check, as it is compiled into this program (`src/view.rs`).
//! Reading the sources when the tool runs could key an old program by new
//! code.
use std::{env, fs, path::Path, process::Command};

/// The files that do it, and nothing else.
const ALONE: &str = "examples/check_alone.rs";

/// Besides those: the interpreter, and how types are laid out. `unarm` and
/// the rest are in the lock file.
const THEIRS: &[&str] = &[
    "build.rs",
    "Cargo.toml",
    // How it is compiled.
    "../../Cargo.toml",
    "../../.cargo/config.toml",
    "../../Cargo.lock",
    "../armv4t/Cargo.toml",
    "../armv4t/src",
    "../codegen/src/types.rs",
];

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

/// What is right after each `of` in the code of `text`, remarks left out.
fn after<'a>(text: &'a str, of: &str) -> Vec<&'a str> {
    let code = text.lines().map(|l| l.split("//").next().unwrap());
    let all = code.flat_map(|l| l.split(of).skip(1).collect::<Vec<_>>());
    let word = |s: &'a str| {
        let end = s.find(|c: char| c != '_' && !c.is_alphanumeric());
        &s[..end.unwrap_or(s.len())]
    };
    all.map(word).collect()
}

/// The words of the code of `text`, remarks left out.
fn words(text: &str) -> impl Iterator<Item = &str> {
    let code = text.lines().map(|l| l.split("//").next().unwrap());
    code.flat_map(|l| l.split(|c: char| c != '_' && !c.is_alphanumeric()))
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
    let list = fs::read_to_string(ALONE).unwrap();
    let files: Vec<&str> = after(&list, "#[path = \"../src/");
    assert!(files.len() > 5, "{ALONE} lists no files");
    // Those of this repo that no verdict goes by: the lock file says nothing
    // of what is in them.
    let all = fs::read_to_string("Cargo.toml").unwrap();
    let ours = all.lines().filter(|l| l.contains("path = \"../"));
    let crates: Vec<&str> = ours
        .map(|l| l.split('=').next().unwrap().trim())
        .filter(|c| !["armv4t", "codegen"].contains(c))
        .collect();
    assert!(crates.contains(&"analysis"), "how are crates listed?");
    // That example finds these too, but only when it is built.
    for f in &files {
        let text = fs::read_to_string(format!("src/{f}.rs")).unwrap();
        for m in after(&text, "crate::") {
            assert!(files.contains(&m), "{f}.rs uses crate::{m}: see {ALONE}");
        }
        for m in after(&text, "codegen::") {
            assert_eq!(m, "types", "{f}.rs uses codegen::{m}: see build.rs");
        }
        for c in &crates {
            let used = words(&text).any(|w| w == *c);
            assert!(!used, "{f}.rs uses the crate {c}: see build.rs");
        }
    }
    let ours = files.iter().map(|f| format!("src/{f}.rs"));
    let all = ours.chain(THEIRS.iter().map(|f| f.to_string()));
    for path in all.chain([ALONE.to_string()]) {
        println!("cargo:rerun-if-changed={path}");
        add(&mut h, Path::new(&path));
    }
    println!("cargo:rustc-env=CHECK_VERSION={}", h.finalize());
}
