//! The analyses of today's lift that the factory keeps
//! ([`crate::pass_cache`]), but for discovery, which others use too.
use super::fnref;
use crate::pass_cache::cached;
use analysis::discovery::{Discovery, Overlay};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::Hash;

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
