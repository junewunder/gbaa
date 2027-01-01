//! What the factory's cache keeps of what this tool works out, many things
//! at a time. A wf entry takes a hundredth of a second to look up and a game
//! has thousands of functions, so an entry here is a *page*: what one run
//! made, each thing under its own key. A shelf's pages are numbered, and
//! whoever asks reads them in turn until it has all it wants. At the first
//! page that isn't there it has wf's claim to write that one, and makes what
//! is missing; others who come to that page meanwhile wait, and then find it.
//!
//! So a page's own key says nothing of what is in it. What does is the key of
//! each thing: it has to have all that the thing goes by, but for what the
//! shelf's name has for all of them.
//!
//! The helper's side is `harness/src/pages.rs`.

use codegen::pass_cache::factory;
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

pub type Key = [u8; 32];

/// Makes what wasn't there, in the order it is asked for.
pub type Make<'a, K, T> = &'a mut dyn FnMut(&[K]) -> Result<Vec<T>, String>;

/// The most that goes in one page: what a run that is stopped loses.
const PAGE: usize = 1000;
/// Who wants no more than this makes it rather than wait for someone who is
/// at a whole game.
const FEW: usize = 64;

/// What one who wants only a few things does if someone is at the page.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Few {
    /// Makes them: each costs little, and the page may take long.
    Make,
    /// Waits: they are most likely the same.
    Wait,
}

/// What came of asking.
enum Answer {
    /// There is no more to be had, and why not.
    None(&'static str),
    All,
    /// The next page is ours to write.
    Ours(std::process::Child),
}

/// What is there of `want` on the shelf `shelf`; the rest is made by `make`,
/// in the order of the keys it gets, and kept.
pub fn get<T: Serialize + DeserializeOwned>(
    shelf: &str,
    want: &[Key],
    few: Few,
    make: Make<Key, T>,
) -> Result<BTreeMap<Key, T>, String> {
    let mut have: BTreeMap<Key, T> = BTreeMap::new();
    let mut cached = factory().is_some();
    loop {
        let missing = |have: &BTreeMap<Key, T>| -> Vec<Key> {
            let mut seen = std::collections::BTreeSet::new();
            let new = |k: &&Key| !have.contains_key(*k) && seen.insert(**k);
            want.iter().filter(new).copied().collect()
        };
        let mut left = missing(&have);
        if left.is_empty() {
            return Ok(have);
        }
        let mut page = None;
        if cached {
            match ask(shelf, &left, few, &mut have) {
                Ok(Answer::All) => {}
                Ok(Answer::Ours(c)) => page = Some(c),
                Ok(Answer::None(why)) => {
                    eprintln!("gbaa-read: nothing kept of this: {why}");
                    cached = false;
                }
                Err(e) => {
                    eprintln!("gbaa-read: the cache is no use, computing: {e}");
                    cached = false;
                }
            }
            left = missing(&have);
            if left.is_empty() {
                // Or what was kept couldn't be read.
                continue;
            }
            // Something was there that isn't what it should be.
            cached &= page.is_some();
        }
        if page.is_some() {
            left.truncate(PAGE);
        }
        let made = make(&left)?;
        if let Some(c) = page
            && let Err(e) = write(c, &left, &made)
        {
            eprintln!("gbaa-read: couldn't keep it: {e}");
            cached = false;
        }
        have.extend(left.into_iter().zip(made));
    }
}

fn ask<T: DeserializeOwned>(
    shelf: &str,
    want: &[Key],
    few: Few,
    have: &mut BTreeMap<Key, T>,
) -> Result<Answer, String> {
    let f = factory().ok_or("no factory")?;
    let say = |e: std::io::Error| e.to_string();
    let mut c = Command::new(&f.program)
        .args(["--pages", shelf])
        .arg(match few {
            Few::Make if want.len() <= FEW => "now",
            _ => "wait",
        })
        .env("WF_GBAA_PASS_STATE", &f.state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(say)?;
    let to = c.stdin.as_mut().unwrap();
    to.write_all(&(want.len() as u64).to_le_bytes())
        .and_then(|()| to.write_all(want.as_flattened()))
        .and_then(|()| to.flush())
        .map_err(say)?;
    let mut from = std::io::BufReader::new(c.stdout.take().unwrap());
    let mut tag = [0];
    loop {
        from.read_exact(&mut tag).map_err(say)?;
        match &tag {
            b"+" => {
                let (mut k, mut n) = (Key::default(), [0; 8]);
                from.read_exact(&mut k).map_err(say)?;
                from.read_exact(&mut n).map_err(say)?;
                let mut v = vec![0; u64::from_le_bytes(n) as usize];
                from.read_exact(&mut v).map_err(say)?;
                if let Ok(v) = postcard::from_bytes(&v) {
                    have.insert(k, v);
                }
            }
            b"A" => {
                let _ = c.wait();
                return Ok(Answer::All);
            }
            b"B" => {
                let _ = c.wait();
                return Ok(Answer::None("someone else is at it, and this is soon done"));
            }
            b"M" => return Ok(Answer::Ours(c)),
            _ => return Err("it says what it shouldn't".into()),
        }
    }
}

/// Fills a page. What is cut short is no page.
fn write<T: Serialize>(mut c: std::process::Child, keys: &[Key], made: &[T]) -> Result<(), String> {
    let mut all = vec![];
    for (k, v) in keys.iter().zip(made) {
        let v = postcard::to_allocvec(v).map_err(|e| e.to_string())?;
        all.extend(k);
        all.extend((v.len() as u64).to_le_bytes());
        all.extend(v);
    }
    let mut to = c.stdin.take().unwrap();
    to.write_all(&(all.len() as u64).to_le_bytes())
        .and_then(|()| to.write_all(&all))
        .map_err(|e| e.to_string())?;
    drop(to);
    match c.wait() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(s.to_string()),
        Err(e) => Err(e.to_string()),
    }
}
