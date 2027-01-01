//! `gbaa --pages SHELF wait|now`: many small results in few wf entries, for
//! `gbaa-read`, whose `crates/lifter/src/kept.rs` says what a shelf and its
//! pages are and talks to this through a pipe. Ownership, locking and
//! pruning stay wf's.
//!
//! In: how many keys, and the keys (32 bytes each). Out: `+`, the key, the
//! length and the bytes of each that is there; then `A` if that was all, `B`
//! if someone is writing the next page and we don't wait, or `M`: the page
//! is the caller's, who sends its length and it.
use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;
use wf::{Cache, Entry};

type Error = Box<dyn std::error::Error>;
type Digest = [u8; 32];

pub fn serve() -> ExitCode {
    match exchange() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("gbaa pages: {e}");
            ExitCode::FAILURE
        }
    }
}

fn length(from: &mut impl Read) -> io::Result<u64> {
    let mut n = [0; 8];
    from.read_exact(&mut n)?;
    Ok(u64::from_le_bytes(n))
}

/// Gives what the page has of `want`, which is then wanted no more.
fn give(page: &[u8], want: &mut HashSet<Digest>, out: &mut impl Write) -> Result<(), Error> {
    let mut at = page;
    while !at.is_empty() {
        let (key, rest) = at.split_first_chunk::<32>().ok_or("a page cut short")?;
        let (n, rest) = rest.split_first_chunk::<8>().ok_or("a page cut short")?;
        let n = usize::try_from(u64::from_le_bytes(*n))?;
        let value = rest.get(..n).ok_or("a page cut short")?;
        if want.remove(key) {
            out.write_all(b"+")?;
            out.write_all(key)?;
            out.write_all(&(n as u64).to_le_bytes())?;
            out.write_all(value)?;
        }
        at = &rest[n..];
    }
    Ok(())
}

fn exchange() -> Result<(), Error> {
    let mut args = std::env::args().skip(2);
    let shelf = args.next().ok_or("which shelf?")?;
    let wait = args.next().ok_or("wait or now?")? == "wait";
    let (name, scope) = shelf.split_once('/').ok_or("a shelf is NAME/SCOPE")?;
    let state = std::env::var_os("WF_GBAA_PASS_STATE").ok_or("missing cache location")?;
    let mut input = io::stdin().lock();
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut want = HashSet::new();
    for _ in 0..length(&mut input)? {
        let mut k = [0; 32];
        input.read_exact(&mut k)?;
        want.insert(k);
    }
    let asked = want.len();
    let mut cache = Cache::open(Path::new(&state))?;
    for n in 0_u32.. {
        if want.is_empty() {
            break;
        }
        let key = cache
            .key(&format!("gbaa-{name}"))?
            .value("scope", scope)
            .value("page", n.to_string())
            .build()?;
        let entry = match cache.try_claim(&key)? {
            Some(claim) => cache.entry_from(claim),
            None if !wait => {
                out.write_all(b"B")?;
                out.flush()?;
                return Ok(());
            }
            None => {
                eprintln!("gbaa: waits for someone who is working out the same ({name})");
                cache.entry(&key)?
            }
        };
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("page");
        match entry {
            Entry::Hit(hit) => {
                hit.copy_to(tmp.path())?;
                give(&std::fs::read(path)?, &mut want, &mut out)?;
            }
            Entry::Miss(writer) => {
                eprintln!("gbaa: {name}: {} of {asked} kept", asked - want.len());
                out.write_all(b"M")?;
                out.flush()?;
                let size = length(&mut input)?;
                let file = &mut std::fs::File::create(path)?;
                if io::copy(&mut input.take(size), file)? != size {
                    return Err("an incomplete page".into());
                }
                writer.commit(tmp.path())?;
                return Ok(());
            }
        }
    }
    out.write_all(b"A")?;
    out.flush()?;
    Ok(())
}
