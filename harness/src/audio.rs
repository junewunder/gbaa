//! Capture once and diagnose the first difference, in FIFO records (A,B)
//! or PSG samples (little-endian stereo i16). Frame numbers here start at 0.
use gbaa_factory::commands::{self, Done, Failed, Repo, run};
use std::{fs, path::Path, process::Command};
use wf::anyhow::{Context, Result, ensure};

const CYCLES: usize = 280896;

#[derive(Default)]
struct Log {
    counts: Vec<usize>,
    swaps: Vec<usize>,
    restarts: Vec<usize>,
}

impl Log {
    fn parse(text: &str) -> Result<Self> {
        let mut log = Self::default();
        for line in text.lines() {
            let mut words = line.split_whitespace().skip(1);
            log.counts
                .push(words.next().context("missing frame count")?.parse()?);
            for mark in words {
                if let Some(n) = mark.strip_prefix('s') {
                    log.swaps.push(n.parse()?);
                }
                if let Some(n) = mark.strip_prefix('r') {
                    log.restarts.push(n.parse()?);
                }
            }
        }
        Ok(log)
    }

    fn frame(&self, record: usize) -> usize {
        let mut end = 0;
        self.counts
            .iter()
            .position(|n| {
                end += n;
                record < end
            })
            .unwrap_or(self.counts.len())
    }
}

// Try offsets up to about four frames, preferring the smallest on ties.
fn shift(a: &[[u8; 2]], b: &[[u8; 2]], record: usize) -> Option<(isize, usize, usize)> {
    let mut best = None;
    for offset in (0isize..=1300).flat_map(|i| [-i, i]) {
        let start = record + (-offset).max(0) as usize;
        let other = record + offset.max(0) as usize;
        let len = a[other.min(a.len())..]
            .iter()
            .zip(&b[start.min(b.len())..])
            .take_while(|(x, y)| x == y)
            .count();
        if len > 1000 && best.is_none_or(|(_, _, n)| len > n) {
            best = Some((offset, start, len));
        }
    }
    best
}

fn fifo(a: &[u8], b: &[u8], left: &Log, right: &Log, mgba: bool) -> Result<()> {
    ensure!(
        a.len().is_multiple_of(2) && b.len().is_multiple_of(2),
        "partial FIFO record"
    );
    if a == b {
        println!("FIFO matches ({} records)", a.len() / 2);
        return Ok(());
    }
    let i = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let rec = i / 2;
    let log = if mgba { right } else { left };
    let detail = match (a.get(i), b.get(i)) {
        (Some(x), Some(y)) => format!(
            "FIFO {}: {x:02x} vs {y:02x}",
            if i % 2 == 0 { 'A' } else { 'B' }
        ),
        _ => format!(
            "one stream ends: {} vs {} records",
            a.len() / 2,
            b.len() / 2
        ),
    };
    println!(
        "first difference at record {rec}, frame {} ({detail})",
        log.frame(rec)
    );
    for (what, marks) in [("swap", &log.swaps), ("restart", &log.restarts)] {
        if let Some(mark) = marks.iter().rev().find(|&&n| n <= rec) {
            println!("{} records after last {what}", rec - mark);
        }
    }
    if let Some(&near) = log.swaps.iter().min_by_key(|n| rec.abs_diff(**n)) {
        println!(
            "nearest swap at {near} ({:+} records)",
            rec as isize - near as isize
        );
    }
    if let Some((f, (x, y))) = left
        .counts
        .iter()
        .zip(&right.counts)
        .enumerate()
        .find(|(_, (x, y))| x != y)
    {
        println!("first count difference at frame {f}: {x} vs {y}");
    }
    if mgba && let Some((offset, start, len)) = shift(a.as_chunks().0, b.as_chunks().0, rec) {
        println!(
            "mGBA record k{offset:+} matches ours k for {len} records from k={start} through {}",
            start + len - 1
        );
    }
    wf::anyhow::bail!("FIFO streams differ")
}

fn psg(a: &[u8], b: &[u8]) -> Result<()> {
    ensure!(
        a.len().is_multiple_of(4) && b.len().is_multiple_of(4),
        "partial PSG sample"
    );
    let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
    let mut differences = a.iter().zip(b).enumerate().filter(|(_, (x, y))| x != y);
    if let Some((i, _)) = differences.next() {
        let stereo =
            |[l, h, r, s]: [u8; 4]| (i16::from_le_bytes([l, h]), i16::from_le_bytes([r, s]));
        for j in i.saturating_sub(3)..(i + 4).min(a.len()).min(b.len()) {
            println!("{j}: mGBA {:?}, ours {:?}", stereo(a[j]), stereo(b[j]));
        }
        wf::anyhow::bail!(
            "PSG first differs at sample {i} (frame ~{}), {} differing samples in overlap",
            i * 512 / CYCLES,
            1 + differences.count()
        );
    }
    ensure!(
        a.len() == b.len(),
        "PSG lengths differ: {} vs {}",
        a.len(),
        b.len()
    );
    println!("PSG matches ({} samples)", a.len());
    Ok(())
}

fn inspect(dir: &Path, mgba: bool, frames: usize) -> Result<()> {
    let (a, b) = if mgba {
        ("mgba", "ours")
    } else {
        ("audio-interp", "audio-recompiled")
    };
    println!("Comparing {a} vs {b}");
    let read = |name: &str, ext: &str| {
        let path = dir.join(format!("{name}.{ext}"));
        fs::read(&path).with_context(|| path.display().to_string())
    };
    let text =
        |name: &str, ext: &str| -> Result<String> { Ok(String::from_utf8(read(name, ext)?)?) };
    let log = |name: &str| -> Result<Log> {
        let log = Log::parse(&text(name, "log")?)?;
        ensure!(
            log.counts.len() == frames,
            "{name}: expected {frames} frames, got {}",
            log.counts.len()
        );
        Ok(log)
    };
    let (left, right) = (log(a)?, log(b)?);
    fifo(&read(a, "fifo")?, &read(b, "fifo")?, &left, &right, mgba)?;
    let summary = |name: &str| -> Result<String> {
        let txt = text(name, "txt")?;
        ensure!(
            txt.lines().any(|l| l == "audio dropped 0"),
            "{name}: samples dropped or missing count"
        );
        if mgba {
            ensure!(
                txt.lines().any(|l| l == "audio psg dropped 0"),
                "PSG samples dropped or missing count"
            );
        }
        Ok(txt
            .lines()
            .find(|l| l.starts_with("audio ") && l.contains(" records hash "))
            .context("missing audio hash")?
            .to_owned())
    };
    if mgba {
        summary(b)?;
        return psg(&read(a, "psg")?, &read(b, "psg")?);
    }
    let hash = summary(a)?;
    ensure!(hash == summary(b)?, "audio hashes or record counts differ");
    let err = text(a, "err")?;
    let period: usize = err
        .split_once("period ")
        .context("no sample period")?
        .1
        .split(')')
        .next()
        .unwrap_or_default()
        .parse()?;
    ensure!(
        period != 0 && CYCLES.is_multiple_of(period),
        "sample period {period} does not divide a frame. Use mgba-audio-diff for fractional samples per frame"
    );
    let expected = CYCLES / period;
    for (name, log) in [(a, left), (b, right)] {
        for (frame, n) in log.counts.iter().enumerate().skip(10) {
            ensure!(
                *n == expected,
                "{name} frame {frame}: {n} samples, expected {expected}"
            );
        }
    }
    println!("{hash}, no drops, {expected} samples per frame from frame 10");
    Ok(())
}

fn build_oracle(repo: &Repo) -> Done {
    run(&mut repo.plain("scripts/fetch-mgba.sh"))?;
    run(&mut repo.cargo(&[
        "build",
        "-q",
        "--release",
        "-p",
        "mgba-dump",
        "-p",
        "desktop",
    ]))?;
    Ok(())
}

/// Start both emulators after the first VBlank so boot timing cannot
/// shift the streams. The default PSG runs end on the same sample grid.
pub fn suite(repo: &Repo, only: Option<&str>, frames: Option<usize>) -> Done {
    build_oracle(repo)?;
    for (name, default) in [
        ("psg-square", 119),
        ("psg-wave-noise", 119),
        ("direct-sound", 299),
    ] {
        if only.is_some_and(|selected| selected != name) {
            continue;
        }
        let rom = repo.data.join(format!("agb/{name}.gba"));
        if !rom.is_file() {
            return Err(Failed {
                code: 2,
                why: format!("missing {}, run just agb-tests", rom.display()),
            });
        }
        let dir = repo.root.join("out").join(name);
        fs::create_dir_all(&dir).map_err(|e| Failed {
            code: 1,
            why: e.to_string(),
        })?;
        let state = dir.join("frame1.ss");
        println!("{name}");
        run(repo
            .plain(repo.bin("mgba-dump"))
            .arg(&rom)
            .args(["--frames", "1", "--save-state"])
            .arg(&state))?;
        capture_and_check(repo, &rom, frames.unwrap_or(default), true, Some(&state))?;
    }
    Ok(())
}

pub fn check(repo: &Repo, rom: &Path, frames: usize, mgba: bool, state: Option<&Path>) -> Done {
    if mgba {
        build_oracle(repo)?;
    }
    capture_and_check(repo, rom, frames, mgba, state)
}

fn capture_and_check(
    repo: &Repo,
    rom: &Path,
    frames: usize,
    mgba: bool,
    state: Option<&Path>,
) -> Done {
    let name = rom
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
        .to_ascii_lowercase();
    let fail = |why: String| Failed { code: 1, why };
    if name.is_empty() || frames == 0 {
        return Err(fail("need a ROM name and positive frame count".into()));
    }
    let dir = repo
        .root
        .join(if mgba { "out/mgba-audio-diff" } else { "out" })
        .join(&name);
    fs::create_dir_all(&dir).map_err(|e| fail(e.to_string()))?;
    let capture = |mut cmd: Command, label: &str| -> Done {
        cmd.arg(rom).arg("--frames").arg(frames.to_string());
        if let Some(state) = state {
            cmd.arg("--state").arg(state);
        }
        for (flag, ext) in [
            ("--fifo-dump", "fifo"),
            ("--audio-log", "log"),
            ("--psg-dump", "psg"),
        ] {
            if mgba || ext != "psg" {
                cmd.arg(flag).arg(dir.join(format!("{label}.{ext}")));
            }
        }
        if label != "mgba" {
            cmd.args(["--headless", "--timing", "exact", "--audio-hash"]);
            if label == "audio-interp" {
                cmd.arg("--interp");
            }
            let file = |ext: &str| {
                fs::File::create(dir.join(format!("{label}.{ext}")))
                    .map_err(|e| fail(e.to_string()))
            };
            cmd.stdout(file("txt")?).stderr(file("err")?);
        }
        run(&mut cmd).map_err(|mut e| {
            e.why.push_str(&format!(" (outputs in {})", dir.display()));
            e
        })
    };
    if mgba {
        capture(repo.plain(repo.bin("mgba-dump")), "mgba")?;
        capture(repo.plain(repo.bin("gbaa-desktop")), "ours")?;
    } else {
        commands::recompile(repo, rom, &dir, &["--timing", "exact"], None)?;
        commands::build_recompiled(repo, &dir, None, commands::gen_need_gib())?;
        for label in ["audio-recompiled", "audio-interp"] {
            capture(
                repo.capped("3G", format!("target/recompiled/release/gbaa-{name}")),
                label,
            )?;
        }
    }
    inspect(&dir, mgba, frames).map_err(|e| fail(format!("{}: {e:#}", dir.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn boundaries_and_marks() {
        let log = Log::parse("0 2 s1\n1 0\n2 1 r2\n").unwrap();
        assert_eq!((log.frame(1), log.frame(2), log.frame(3)), (0, 2, 3));
        assert_eq!(log.swaps, [1]);
        assert_eq!(log.restarts, [2]);
    }
    #[test]
    fn shifts_in_either_direction() {
        let a: Vec<_> = (0u16..1400).map(u16::to_le_bytes).collect();
        assert_eq!(shift(&a, &a[7..], 0), Some((7, 0, 1393)));
        assert_eq!(shift(&a[7..], &a, 0), Some((-7, 7, 1393)));
    }
    #[test]
    fn truncated_or_changed_samples_fail() {
        assert!(psg(&[0; 4], &[0; 4]).is_ok());
        assert!(psg(&[0; 4], &[1; 4]).is_err());
        assert!(psg(&[0; 4], &[]).is_err());
        assert!(psg(&[0; 3], &[0; 3]).is_err());
        let log = Log::default();
        assert!(fifo(&[0; 2], &[0, 1], &log, &log, false).is_err());
    }
}
