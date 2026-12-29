//! The factory can reuse individual analyses across edits to the printer.
//! The helper holds wf's per-key claim until we send a complete result.
//! A standalone lift, a diagnostic run, or an unavailable helper computes
//! normally. The pass implementations are fingerprinted by build.rs.
use super::fnref;
use analysis::discovery::{self, Discovery, Overlay};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::io::{Read, Write};
use std::process::{Command, Stdio};

pub(super) struct Digest(blake3::Hasher);
impl Hasher for Digest {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }
    fn finish(&self) -> u64 {
        u64::from_le_bytes(self.0.finalize().as_bytes()[..8].try_into().unwrap())
    }
}

pub(super) fn cached<T: serde::Serialize + serde::de::DeserializeOwned>(
    name: &str,
    version: &str,
    inputs: impl FnOnce(&mut Digest),
    run: impl FnOnce() -> T,
) -> T {
    let Some(helper) = std::env::var_os("WF_GBAA_PASS_CACHE") else {
        return run();
    };
    let mut hash = Digest(blake3::Hasher::new());
    version.hash(&mut hash);
    inputs(&mut hash);
    let key = hash.0.finalize().to_hex();
    let mut child = match Command::new(helper)
        .args(["--pass-cache", name, &key])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(e) => {
            eprintln!("gbaa-lift: {name} cache unavailable: {e}");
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
            eprintln!("gbaa-lift: could not cache {name}");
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
    eprintln!("gbaa-lift: {name} cache unavailable, recomputing");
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

pub(super) fn patches(rom: &[u8], copies: &[Overlay]) -> BTreeMap<u32, (bool, BTreeSet<u32>)> {
    let frames = crate::patches::FRAMES;
    if copies.is_empty() {
        return BTreeMap::new();
    }
    cached(
        "patches",
        env!("PATCHES_VERSION"),
        |h| {
            (rom, frames).hash(h);
            for o in copies {
                (o.src, o.dst, o.len).hash(h);
            }
        },
        || crate::patches::seen(rom, copies, frames),
    )
}

pub(super) fn flow(
    rom: &[u8],
    all: &BTreeSet<u32>,
    disc: &Discovery,
    ins: &[fnref::FnIn],
    copies: &[(u32, u32, u32)],
    known: fnref::Program,
) -> fnref::Flow {
    let img = FnImage {
        rom,
        all: all.iter().copied().collect(),
        disc,
    };
    let run = || fnref::follow(ins, &img, copies, known);
    if std::env::vars_os().any(|(k, _)| k.as_encoded_bytes().starts_with(b"GBAA_FNREF_")) {
        return run();
    }
    cached(
        "function-flow",
        env!("FLOW_VERSION"),
        |h| {
            (rom, all, ins, copies, known).hash(h);
            // FnImage consults exactly the instruction starts and lengths.
            for (&at, c) in &disc.code {
                (at, c.size).hash(h);
            }
        },
        run,
    )
}

/// The program's bytes, for [`fnref`].
struct FnImage<'a> {
    rom: &'a [u8],
    all: std::collections::HashSet<u32, fnref::Fx>,
    disc: &'a Discovery,
}

impl fnref::Image for FnImage<'_> {
    fn is_fn(&self, v: u32) -> bool {
        self.all.contains(&v)
    }
    fn word(&self, a: u32) -> Option<u32> {
        let o = a.checked_sub(0x0800_0000)? as usize & !3;
        let b = self.rom.get(o..o + 4)?;
        Some(u32::from_le_bytes(b.try_into().unwrap()))
    }
    fn bound(&self, a: u32) -> u32 {
        self.disc
            .code
            .range(a + 1..)
            .next()
            .map_or(0x0800_0000 + self.rom.len() as u32, |(k, _)| *k)
    }
    fn code_at(&self, a: u32) -> bool {
        self.disc
            .code
            .range(..=a)
            .next_back()
            .is_some_and(|(k, c)| a - k < c.size)
    }
}
