//! Private pipe to a running lifter. Keep cache ownership, locking and
//! pruning in wf without adding the factory as a compiler dependency.
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::ExitCode;
use wf::{Cache, Entry};

pub fn serve() -> ExitCode {
    match exchange() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("gbaa pass cache: {e}");
            ExitCode::FAILURE
        }
    }
}

fn exchange() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(2);
    let name = args.next().ok_or("missing pass")?;
    let digest = args.next().ok_or("missing digest")?;
    if !matches!(
        name.as_str(),
        "discovery" | "patches" | "function-flow" | "heap" | "overlays" | "variants"
    ) {
        return Err("unknown pass".into());
    }
    let state = std::env::var_os("WF_GBAA_PASS_STATE").ok_or("missing cache location")?;
    let mut cache = Cache::open(Path::new(&state))?;
    let key = cache
        .key(&format!("gbaa-{name}"))?
        .value("digest", digest)
        .build()?;
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("result");
    let mut out = io::stdout().lock();
    match cache.entry(&key)? {
        Entry::Hit(hit) => {
            hit.copy_to(tmp.path())?;
            out.write_all(b"H")?;
            io::copy(&mut std::fs::File::open(path)?, &mut out)?;
            eprintln!("gbaa-lift: {name} cache hit");
        }
        Entry::Miss(writer) => {
            out.write_all(b"M")?;
            out.flush()?;
            let mut input = io::stdin().lock();
            let mut size = [0; 8];
            input.read_exact(&mut size)?;
            let size = u64::from_le_bytes(size);
            if io::copy(&mut input.take(size), &mut std::fs::File::create(path)?)? != size {
                return Err("incomplete pass result".into());
            }
            writer.commit(tmp.path())?;
            eprintln!("gbaa-lift: {name} cache miss");
        }
    }
    Ok(())
}
