//! Compare every frame of the stock lift with route-check's native-timing
//! interpreter. Drive both from the ROM even after a difference or stop.
use super::{Value, build, edit, runner::Runner};
use crate::{
    book::{self, GameEntry},
    expr::{Condition, Place},
    game, keys, sheet,
};
use codegen::names::SourceMap;
use native_record::stop::{Stop, Why};
use runtime::platform::{Frame, HEIGHT, WIDTH};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
};

const OUT: &str = "out/compare-lift";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suite {
    #[serde(default)]
    prefix: HashMap<String, Vec<Action>>,
    case: Vec<Route>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Route {
    name: String,
    start: String,
    #[serde(default)]
    before: Vec<String>,
    step: Vec<Action>,
}
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Action {
    keys: String,
    until: Option<String>,
    max: Option<usize>,
    set: BTreeMap<String, Value>,
    expect: Vec<String>,
    read: Vec<String>,
}

#[derive(Debug, PartialEq)]
struct Difference {
    pixels: usize,
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}
fn difference(a: &Frame, b: &Frame) -> Option<Difference> {
    if a == b {
        return None;
    }
    let mut d = Difference {
        pixels: 0,
        left: WIDTH,
        top: HEIGHT,
        right: 0,
        bottom: 0,
    };
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        if x != y {
            let (x, y) = (i % WIDTH, i / WIDTH);
            d.pixels += 1;
            d.left = d.left.min(x);
            d.right = d.right.max(x);
            d.top = d.top.min(y);
            d.bottom = d.bottom.max(y);
        }
    }
    Some(d)
}

// Unlike the mGBA comparison even a one-bit channel change is red.
fn side(file: &Path, n: usize, a: &Frame, b: &Frame) -> Result<(), String> {
    let mut diff = Box::new(*b);
    for ((p, l), r) in diff.iter_mut().zip(a).zip(b) {
        *p = if l != r { 31 } else { (*p >> 2) & 0x1ce7 };
    }
    sheet::write(file, &[(n, Box::new(*a)), (n, Box::new(*b)), (n, diff)])
}

#[derive(Default)]
struct Report {
    frame: usize,
    compared: usize,
    mismatches: usize,
    stretches: usize,
    first: Option<usize>,
    last: Option<usize>,
    peak: Option<Peak>,
    stop: Option<usize>,
}

struct Peak {
    n: usize,
    diff: Difference,
    lift: Box<Frame>,
    rom: Box<Frame>,
}

impl Report {
    // The first frame may have only a few pixels of a sprite on screen.
    fn finish_stretch(&mut self, dir: &Path) -> Result<(), String> {
        if let Some(p) = self.peak.take() {
            let d = p.diff;
            let path = dir.join(format!("peak-{}.png", self.stretches));
            side(&path, p.n, &p.lift, &p.rom)?;
            println!(
                "  through frame {}, peak at {}: {} pixels x {}-{} y {}-{}  {}",
                self.last.unwrap(),
                p.n,
                d.pixels,
                d.left,
                d.right,
                d.top,
                d.bottom,
                path.display()
            );
        }
        Ok(())
    }

    fn count(&mut self, differs: bool) -> bool {
        self.compared += 1;
        if !differs {
            return false;
        }
        self.first.get_or_insert(self.frame);
        self.mismatches += 1;
        let first = self.last != Some(self.frame - 1);
        self.last = Some(self.frame);
        self.stretches += usize::from(first);
        first
    }

    fn compare(&mut self, dir: &Path, lift: &Frame, rom: &Frame) -> Result<(), String> {
        let diff = difference(lift, rom);
        let first = self.count(diff.is_some());
        let Some(d) = diff else {
            return self.finish_stretch(dir);
        };
        if self.stretches <= 3 {
            let n = self.frame;
            if first {
                let file = dir.join(format!("side-{n}.png"));
                side(&file, n, lift, rom)?;
                println!(
                    "  frame {n}: {} pixels x {}-{} y {}-{}  {}",
                    d.pixels,
                    d.left,
                    d.right,
                    d.top,
                    d.bottom,
                    file.display()
                );
            }
            if self.peak.as_ref().is_none_or(|p| d.pixels > p.diff.pixels) {
                self.peak = Some(Peak {
                    n,
                    diff: d,
                    lift: Box::new(*lift),
                    rom: Box::new(*rom),
                });
            }
        }
        Ok(())
    }
}

// SourceMap deliberately skips [missed], where omitted entries are named.
#[derive(Deserialize)]
struct Extra {
    missed: HashMap<String, Missed>,
}
#[derive(Deserialize)]
struct Missed {
    name: String,
}
struct Names {
    map: SourceMap,
    missed: HashMap<u32, String>,
}
impl Names {
    fn load(entry: &GameEntry) -> Result<Self, String> {
        let text =
            fs::read_to_string(entry.names().ok_or("no names")?).map_err(|e| e.to_string())?;
        let extra: Extra = toml::from_str(&text).map_err(|e| e.to_string())?;
        let missed = extra
            .missed
            .into_iter()
            .filter_map(|(addr, m)| {
                Some((
                    u32::from_str_radix(addr.trim_start_matches("0x"), 16).ok()?,
                    m.name,
                ))
            })
            .collect();
        Ok(Self {
            map: crate::map_of(entry)?,
            missed,
        })
    }
    fn name(&self, key: u32) -> String {
        self.map
            .functions
            .get(&key)
            .map(|v| v.name.clone())
            .or_else(|| self.missed.get(&key).cloned())
            .unwrap_or_else(|| format!("{key:#010x}"))
    }
    fn stop(&self, log: &Path, err: &str) -> String {
        let text = fs::read_to_string(log).unwrap_or_default();
        let Some(record) = text.lines().find_map(Stop::parse) else {
            return format!("{err} {}", text.trim());
        };
        let caller = record
            .functions
            .iter()
            .take(3)
            .map(|k| self.name(*k))
            .collect::<Vec<_>>()
            .join(" <- ");
        let why = match record.why {
            Why::Panic(msg) => {
                if let Some(key) = msg
                    .split_once("call or jump to 0x")
                    .and_then(|(_, rest)| u32::from_str_radix(rest.split(',').next()?, 16).ok())
                {
                    format!("{} ({msg})", self.name(key))
                } else {
                    msg
                }
            }
            Why::TimeLimit(t) => format!("time limit {t}s"),
        };
        format!("{why} in {caller}")
    }
}

struct Pair<'a> {
    names: &'a Names,
    dir: PathBuf,
    rom: Runner,
    lift: Option<Runner>,
    report: Report,
}

impl Pair<'_> {
    fn frame(&mut self, keys: Option<u16>) -> Result<(), String> {
        self.report.frame += 1;
        let n = self.report.frame;
        if let Some(k) = keys {
            // Both are paused at VBlank. The ROM has latched the last keys at
            // the end of run_frame. The native host is about to latch them.
            let Runner::C(g) = &mut self.rom else {
                unreachable!()
            };
            g.bus.io.set_keys(k);
            self.rom.play(&[k])?;
            if let Some(lift) = &mut self.lift
                && let Err(e) = lift.play(&[k])
            {
                self.lift = None;
                self.report.stop = Some(n);
                println!(
                    "  STOP frame {n}: {}",
                    self.names.stop(&self.dir.join("native.log"), &e)
                );
            }
        } else {
            self.rom.play(&[0])?;
        }
        if let Some(lift) = &self.lift {
            self.report
                .compare(&self.dir, lift.picture(), self.rom.picture())?;
        }
        Ok(())
    }
    fn play(&mut self, buttons: &str, until: Option<&str>, max: usize) -> Result<(), String> {
        let map = &self.names.map;
        let cond = until.map(|t| Condition::parse(map, t)).transpose()?;
        if let Some(c) = &cond {
            c.check(map, &self.rom)?;
        }
        let wait = if cond.is_some() { max } else { 0 };
        for key in keys::parse(buttons)?
            .into_iter()
            .chain(std::iter::repeat_n(0, wait))
        {
            self.frame(Some(key))?;
            if cond.as_ref().is_some_and(|c| c.holds(map, &self.rom)) {
                return Ok(());
            }
        }
        if let Some(c) = cond {
            return Err(format!("ROM never reached {}", c.text));
        }
        Ok(())
    }
    fn action(&mut self, a: &Action) -> Result<(), String> {
        let map = &self.names.map;
        edit(&mut self.rom, map, &a.set)?;
        if let Some(lift) = &mut self.lift {
            edit(lift, map, &a.set)?;
        }
        self.play(&a.keys, a.until.as_deref(), a.max.unwrap_or(600))?;
        for name in &a.read {
            let p = Place::find(map, &self.rom, name)?;
            println!(
                "  frame {} ROM {name} = {}",
                self.report.frame,
                p.show(map, &self.rom)
            );
        }
        for expect in &a.expect {
            let c = Condition::parse(map, expect)?;
            if !c.holds(map, &self.rom) {
                let p = Place::find(map, &self.rom, &c.left)?;
                return Err(format!(
                    "ROM expected {expect}, got {}",
                    p.show(map, &self.rom)
                ));
            }
        }
        Ok(())
    }
    fn run(
        &mut self,
        start: &book::Start,
        suite: &Suite,
        route: &Route,
        look: bool,
    ) -> Result<(), String> {
        self.frame(None)?;
        self.play(
            &start.keys,
            start.until.as_deref(),
            start.max.unwrap_or(1200),
        )?;
        if let Some(keys) = &start.then {
            self.play(keys, None, 0)?;
        }
        println!("  {} ready frame {}", start.name, self.report.frame);
        let mut actions = Vec::new();
        for prefix in &route.before {
            actions.extend(
                suite
                    .prefix
                    .get(prefix)
                    .ok_or_else(|| format!("no prefix {prefix}"))?,
            );
        }
        actions.extend(&route.step);
        let mut pictures = Vec::new();
        for (i, a) in actions.iter().enumerate() {
            let result = self.action(a);
            if look || result.is_err() {
                pictures.push((self.report.frame, Box::new(*self.rom.picture())));
                if result.is_err() || i + 1 == actions.len() {
                    sheet::write(&self.dir.join("route.png"), &pictures)?;
                }
            }
            result.map_err(|e| format!("step {} frame {}: {e}", i + 1, self.report.frame))?;
        }
        Ok(())
    }
}

// Leave unrelated files alone, including pictures copied out for triage.
fn prepare(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    for f in fs::read_dir(dir)? {
        let f = f?;
        let name = f.file_name();
        let name = name.to_string_lossy();
        if name == "route.png"
            || ["side-", "peak-"].iter().any(|prefix| {
                name.strip_prefix(prefix)
                    .and_then(|s| s.strip_suffix(".png"))
                    .is_some_and(|s| s.parse::<usize>().is_ok())
            })
        {
            fs::remove_file(f.path())?;
        }
    }
    Ok(())
}

pub fn run(args: &[String]) -> Result<String, String> {
    let mut args = args.iter();
    let mut bin = None;
    let mut base = None;
    let mut look = false;
    let mut only = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--look" => look = true,
            "--bin" => bin = Some(PathBuf::from(args.next().ok_or("--bin needs a program")?)),
            "--base" => base = Some(Path::new(args.next().ok_or("--base needs a crate")?)),
            _ if arg.starts_with('-') => return Err(format!("unknown option {arg}")),
            _ => only.push(arg),
        }
    }
    let entry = GameEntry::named("emerald")?;
    let suite: Suite = toml::from_str(
        &fs::read_to_string("mods/emerald/bench/compare.toml").map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    for id in &only {
        if !suite.case.iter().any(|c| c.name == **id) {
            return Err(format!("unknown case {id}"));
        }
    }
    let names = Names::load(&entry)?;
    let bin = match (bin, base) {
        (Some(_), Some(_)) => return Err("choose either --base or --bin".into()),
        (Some(path), None) => path,
        (None, base) => build::stock(base.unwrap_or(Path::new("out/lift-emerald")), &entry)?,
    };
    let rom = Box::leak(book::read(&entry.rom())?.into_boxed_slice());
    let mut spins = Vec::new();
    runtime::spins::listed(&runtime::sha1::sha1(rom), |e| spins.push(e));
    spins.sort_unstable();
    let spins = Box::leak(spins.into_boxed_slice());
    let mut failed = 0;
    let mut total = 0;
    for route in &suite.case {
        let id = &route.name;
        if !only.is_empty() && !only.contains(&id) {
            continue;
        }
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(format!("invalid case name {id}"));
        }
        total += 1;
        println!("{id}");
        let dir = Path::new(OUT).join(id);
        prepare(&dir).map_err(|e| e.to_string())?;
        let start = entry.start(&route.start)?;
        let save = book::read(&book::data(
            start.save.as_deref().ok_or("expected a cartridge save")?,
        ))?;
        let mut g = Box::new(game::Game::new(rom, game::Pad::default()));
        g.set_timing(runtime::Timing::Native);
        g.spin_list = spins;
        game::insert_save(&mut g, &save);
        let log = fs::File::create(dir.join("native.log")).map_err(|e| e.to_string())?;
        let mut report = Report::default();
        let lift = match Runner::lift(&bin, &save, Some(log)) {
            Ok(lift) => Some(lift),
            Err(e) => {
                println!(
                    "  STOP frame 1: {}",
                    names.stop(&dir.join("native.log"), &e)
                );
                report.stop = Some(1);
                None
            }
        };
        let mut pair = Pair {
            names: &names,
            dir,
            rom: Runner::C(g),
            lift,
            report,
        };
        let result = pair.run(&start, &suite, route, look);
        pair.report.finish_stretch(&pair.dir)?;
        let r = &pair.report;
        if let Err(e) = &result {
            println!("  route error: {e}")
        }
        let ok = result.is_ok() && r.stop.is_none() && r.mismatches == 0;
        failed += usize::from(!ok);
        println!(
            "{} {id}: {} frames compared of {}, {} differ in {} stretches, first {}, stop {}",
            if ok { "PASS" } else { "FAIL" },
            r.compared,
            r.frame,
            r.mismatches,
            r.stretches,
            r.first.map_or("-".into(), |f| f.to_string()),
            r.stop.map_or("-".into(), |f| f.to_string())
        );
    }
    let msg = format!("compare-lift: {failed} failed of {total}");
    if failed > 0 || total == 0 {
        Err(msg)
    } else {
        Ok(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_bit_differences_at_the_edges_count() {
        let a = [0; WIDTH * HEIGHT];
        let mut b = a;
        assert_eq!(difference(&a, &b), None);
        b[WIDTH - 1] = 1;
        b[WIDTH * (HEIGHT - 1) + 2] = 1 << 10;
        assert_eq!(
            difference(&a, &b),
            Some(Difference {
                pixels: 2,
                left: 2,
                right: WIDTH - 1,
                top: 0,
                bottom: HEIGHT - 1
            })
        );
    }

    #[test]
    fn one_matching_frame_separates_stretches() {
        let mut report = Report::default();
        let starts = [false, true, true, false, true].map(|diff| {
            report.frame += 1;
            report.count(diff)
        });
        assert_eq!(starts, [false, true, false, false, true]);
        assert_eq!(report.compared, 5);
        assert_eq!(report.first, Some(2));
        assert_eq!(report.mismatches, 3);
        assert_eq!(report.stretches, 2);
    }
}
