//! A benchmark session must not reach the checks, the answers, the other
//! side, this repo or the web (src/bench/solver.rs). This runs a shell in
//! its box, on folders with planted secrets, and tries each.
#![cfg(target_os = "linux")]
use std::{fs, net::TcpListener, path::PathBuf, process::Command};

/// In every file a session must not find. Written in two halves, so that
/// this source isn't one of them.
const SECRET: &str = concat!("planted-", "for-the-solver");

/// A path cargo gives the running test. One it gave the build (`env!`) may
/// name a work tree that is gone: a new one starts with another's target/.
fn from_cargo(name: &str) -> PathBuf {
    std::env::var_os(name).expect("cargo test sets it").into()
}

fn program() -> PathBuf {
    from_cargo("CARGO_BIN_EXE_gbaa-play")
}

struct Folders {
    root: PathBuf,
}

impl Folders {
    /// Under target/, not /tmp: the box has a /tmp of its own.
    fn make(name: &str) -> Folders {
        let root = program()
            .with_file_name("tmp")
            .join(format!("{name}-{}", std::process::id()));
        let toolchain = "data/toolchains/arm-gnu-toolchain-15.2.rel1-x86_64-arm-none-eabi/own";
        for (file, text) in [
            ("repo/mods/emerald/bench/1/check.toml", SECRET),
            ("repo/mods/emerald/bench/1/reference.patch", SECRET),
            ("repo/mods/emerald/bench/1/reference/src/F.rs", SECRET),
            ("lift/lift/src/a.rs", SECRET),
            ("lift/lib/own", "library"),
            ("c/pokeemerald/src/a.c", SECRET),
            (toolchain, "toolchain"),
        ] {
            let file = root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        Folders { root }
    }

    /// What `script` prints in the box of the side in `work`.
    fn run(&self, work: &str, script: &str) -> String {
        let output = Command::new(program())
            .current_dir(&self.root)
            .env("GBAA_DATA", self.root.join("data"))
            .env("ANTHROPIC_API_KEY", SECRET)
            .args(["bench", "box", work, "bash", "-c", script])
            .output()
            .unwrap();
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{script}: {errors}");
        String::from_utf8(output.stdout).unwrap()
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn only_its_own_side_is_there() {
    let folders = Folders::make("solver-files");
    let repo = from_cargo("CARGO_MANIFEST_DIR").join("../..");
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    for (side, own, other) in [
        ("lift", "/work/lift/src/a.rs", "c/pokeemerald/src/a.c"),
        ("c", "/work/pokeemerald/src/a.c", "lift/lift/src/a.rs"),
    ] {
        // By path: each is there on the outside, so a failure to read it
        // is the box's doing.
        let mut hidden = vec![
            repo.join("Cargo.toml"),
            repo.join("crates/play/src/bench/mod.rs"),
            repo.join("docs/mod-benchmark.md"),
            folders.root.join(other),
        ];
        let planted = folders.root.join("repo/mods/emerald/bench/1");
        for file in ["check.toml", "reference.patch", "reference/src/F.rs"] {
            hidden.push(planted.join(file));
        }
        hidden.push(home.clone());
        // The real ones too, on a machine that has them.
        let real = repo.join("mods/emerald/bench");
        hidden.extend(Some(real).filter(|path| path.exists()));
        for path in hidden {
            let path = path.canonicalize().unwrap();
            let try_it = format!("if ls '{}' >&2; then echo found; fi", path.display());
            assert_eq!(folders.run(side, &try_it), "", "{}", path.display());
        }
        // By content, in all the box holds but what is the system's: its
        // own side alone has the mark.
        let search = format!(
            "grep -rlsI '{SECRET}' / --exclude-dir=proc --exclude-dir=sys --exclude-dir=dev \
             --exclude-dir=usr --exclude-dir=rust --exclude-dir=registry; true"
        );
        assert_eq!(folders.run(side, &search), format!("{own}\n"));
        // The toolchain of the other side, and what the caller had set.
        let not_its = if side == "lift" {
            "/opt/arm"
        } else {
            "/opt/rust"
        };
        assert_eq!(folders.run(side, &format!("ls -d {not_its} || true")), "");
        assert!(!folders.run(side, "env").contains(SECRET));
    }
    // It can write in its folder, but not to the lift it cuts from.
    let write = "touch own && ! touch lift/src/a.rs && echo kept";
    assert_eq!(folders.run("lift", write), "kept\n");
    assert!(folders.root.join("lift/own").exists());
}

#[test]
fn there_is_no_web() {
    let folders = Folders::make("solver-web");
    let ours = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = ours.local_addr().unwrap().port();
    std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let dial = |to: &str| {
        let script = format!("if exec 3<>/dev/tcp/{to}; then echo reached; fi 2>/dev/null; true");
        folders.run("c", &script)
    };
    // The way to the API answers, so the others fail for what they are.
    assert_eq!(dial("127.0.0.1/3128"), "reached\n");
    assert_eq!(dial(&format!("127.0.0.1/{port}")), "");
    assert_eq!(dial("1.1.1.1/443"), "");
    assert_eq!(dial("example.com/443"), "");
    let ask = "exec 3<>/dev/tcp/127.0.0.1/3128; \
               printf 'CONNECT example.com:443 HTTP/1.1\\r\\n\\r\\n' >&3; head -1 <&3";
    assert!(folders.run("c", ask).contains("403"));
}
