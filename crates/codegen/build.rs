//! Bind cached analysis results to the implementation compiled into this
//! binary. Reading sources at lift time could key an old binary by new code.
use std::{env, fs, path::Path, process::Command};

fn add(h: &mut blake3::Hasher, path: &Path) {
    if path.is_dir() {
        let mut paths: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        paths.sort();
        for file in paths {
            add(h, &file);
        }
    } else {
        h.update(path.as_os_str().as_encoded_bytes());
        h.update(&[0]);
        h.update(blake3::hash(&fs::read(path).unwrap()).as_bytes());
    }
}

fn fingerprint(h: &mut blake3::Hasher, paths: &[&str]) {
    for path in paths {
        println!("cargo:rerun-if-changed={path}");
        add(h, Path::new(path));
    }
}

fn main() {
    let mut base = blake3::Hasher::new();
    let rustc = Command::new(env::var_os("RUSTC").unwrap())
        .arg("-vV")
        .output()
        .unwrap();
    assert!(rustc.status.success());
    base.update(&rustc.stdout);
    for name in [
        "TARGET",
        "CARGO_ENCODED_RUSTFLAGS",
        "PROFILE",
        "OPT_LEVEL",
        "DEBUG",
    ] {
        base.update(env::var(name).unwrap().as_bytes());
        base.update(&[0]);
    }
    fingerprint(
        &mut base,
        &[
            "build.rs",
            "Cargo.toml",
            "../../Cargo.lock",
            "../../Cargo.toml",
            "src/pass_cache.rs",
            "../armv4t/Cargo.toml",
            "../armv4t/src",
            "../analysis/Cargo.toml",
            "../analysis/src",
            "../runtime/Cargo.toml",
            "../runtime/src",
            "../runtime/spins.toml",
        ],
    );
    println!("cargo:rustc-env=DISCOVERY_VERSION={}", base.finalize());
    let mut patches = base.clone();
    fingerprint(
        &mut patches,
        &["src/native/pass_cache.rs", "src/patches.rs"],
    );
    println!("cargo:rustc-env=PATCHES_VERSION={}", patches.finalize());
    fingerprint(
        &mut base,
        &[
            "src/native/pass_cache.rs",
            "src/native/fnref.rs",
            "src/native/frame.rs",
        ],
    );
    println!("cargo:rustc-env=FLOW_VERSION={}", base.finalize());
}
