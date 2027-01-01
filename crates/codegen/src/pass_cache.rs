//! The factory can reuse individual analyses across edits to what comes
//! after them. The helper holds wf's per-key claim until we send a complete
//! result. A program run by itself, a diagnostic run, or an unavailable
//! helper computes normally. The pass implementations are fingerprinted by
//! build.rs. Both lifters, the recompiler and the route checker use it.
use analysis::discovery::{self, Discovery};
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// The program that has the cache, and the state directory it is in.
pub struct Factory {
    pub program: PathBuf,
    pub state: PathBuf,
}

static FACTORY: OnceLock<Option<Factory>> = OnceLock::new();

/// Where the cache is: what the factory said when it started this program,
/// or what [`look`] found.
pub fn factory() -> Option<&'static Factory> {
    FACTORY.get_or_init(told).as_ref()
}

fn told() -> Option<Factory> {
    let of = |name| Some(PathBuf::from(std::env::var_os(name)?));
    Some(Factory {
        program: of("WF_GBAA_PASS_CACHE")?,
        state: of("WF_GBAA_PASS_STATE")?,
    })
}

/// Finds the factory of the checkout `root`, if nobody has said which: for
/// a tool that people and agents run by hand, from any worktree. Without
/// one, everything is computed.
pub fn look(root: &Path) {
    let _ = FACTORY.set(told().or_else(|| found(root)));
}

/// Computes everything from now on.
pub fn off() {
    let _ = FACTORY.set(None);
}

fn found(root: &Path) -> Option<Factory> {
    let git = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .ok()?;
    let common = PathBuf::from(String::from_utf8(git.stdout).ok()?.trim());
    let main = common.parent()?;
    let state = main.join(".wf");
    if !state.join("state.db").is_file() {
        return None;
    }
    // A worktree's own build knows what that worktree's tools ask for. But
    // the state is the main checkout's: no build with another wf opens it.
    let wf = |dir: &Path| {
        let lock = std::fs::read_to_string(dir.join("harness/Cargo.lock")).ok()?;
        let from = lock.split("name = \"wf\"\n").nth(1)?;
        Some(from.split("\n\n").next()?.to_string())
    };
    let ours = wf(root).is_some_and(|ours| Some(ours) == wf(main));
    let program = [(root, ours), (main, true)]
        .into_iter()
        .find_map(|(dir, may)| {
            let p = dir.join("harness/target/release/gbaa");
            (may && p.is_file()).then_some(p)
        })?;
    Some(Factory { program, state })
}

pub struct Digest(blake3::Hasher);
impl Hasher for Digest {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }
    fn finish(&self) -> u64 {
        u64::from_le_bytes(self.0.finalize().as_bytes()[..8].try_into().unwrap())
    }
}

pub fn cached<T: serde::Serialize + serde::de::DeserializeOwned>(
    name: &str,
    version: &str,
    inputs: impl FnOnce(&mut Digest),
    run: impl FnOnce() -> T,
) -> T {
    let Some(factory) = factory() else {
        return run();
    };
    let mut hash = Digest(blake3::Hasher::new());
    version.hash(&mut hash);
    inputs(&mut hash);
    let key = hash.0.finalize().to_hex();
    let mut child = match Command::new(&factory.program)
        .args(["--pass-cache", name, &key])
        .env("WF_GBAA_PASS_STATE", &factory.state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(e) => {
            eprintln!("gbaa: {name} cache unavailable: {e}");
            return run();
        }
    };
    let mut output = child.stdout.take().unwrap();
    let mut tag = [0];
    let _ = output.read_exact(&mut tag);
    if tag == *b"M" {
        let value = run();
        // Length framing keeps a cancelled lift from publishing a partial result.
        let mut input = child.stdin.take().unwrap();
        let sent = postcard::to_allocvec(&value).is_ok_and(|bytes| {
            input
                .write_all(&(bytes.len() as u64).to_le_bytes())
                .and_then(|_| input.write_all(&bytes))
                .is_ok()
        });
        drop(input);
        let ok = child.wait().is_ok_and(|s| s.success());
        if !ok || !sent {
            eprintln!("gbaa: could not cache {name}");
        }
        return value;
    }
    drop(child.stdin.take());
    let mut data = Vec::new();
    let read = output.read_to_end(&mut data);
    let ok = child.wait().is_ok_and(|s| s.success());
    if tag == *b"H"
        && ok
        && read.is_ok()
        && let Ok(value) = postcard::from_bytes(&data)
    {
        return value;
    }
    eprintln!("gbaa: {name} cache unavailable, recomputing");
    run()
}

pub fn discover(rom: &[u8], roots: &[u32]) -> Discovery {
    let run = || discovery::discover_with(rom.to_vec(), roots);
    if std::env::var_os("GBAA_DISC_LOG").is_some() {
        return run();
    }
    cached(
        "discovery",
        env!("DISCOVERY_VERSION"),
        |h| (rom, roots).hash(h),
        run,
    )
}
