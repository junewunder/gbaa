//! Which functions wrote a field along a route (`gbaa-lift ROM --find
//! FIELD --route ROUTE --frames A-B`, `just lift-find`; unit
//! `native/lift-find-on-route`): the lift's list of a busy field's
//! writers ([`super::find_field`]) is every function that may store it
//! (Amazing Mirror's `xspeed`: 1,139), where a mod wants the one that
//! did while the game did the thing it changes.
//!
//! The route's presses ([`route::Route`]) play in the interpreter
//! (`--timing instant`, as the play builds run it) up to frame A; from A
//! through B every CPU store that overlaps one of the field's places in
//! RAM ([`super::find_field::places`]: the typed globals' and the datum
//! of that name) is caught ([`runtime::debug`]'s watch, as a Lua
//! `emu:setWatchpoint` is) with the instruction's address, `lr` and the
//! values. Each store's address is named by the function the lift built
//! around it ([`super::Lifted::spans`]), its source line and the path of
//! the place it hit. A field reached only through a pointer no global
//! holds (a heap object's) has no place to watch; DMA and the BIOS calls
//! aren't seen.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use runtime::debug::{Access, Debugger, Watch};
use runtime::platform::Frame;
use runtime::{Machine, Platform, Timing};

/// The route's keys, by the frame they show in (as `gbaa-desktop
/// --headless --input` gives them: the script's frame `n - 1` at the
/// `n`th present).
struct Keys {
    script: netplay::script::Script,
    shown: u64,
}

impl Platform for Keys {
    fn present(&mut self, _: &Frame) {
        self.shown += 1;
    }

    fn keys(&mut self) -> u16 {
        self.script.keys(self.shown.saturating_sub(1))
    }
}

/// One store on the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Store {
    /// The frame it ran in, counting from 1 (as a route's frames).
    pub frame: u64,
    /// The storing instruction's address.
    pub pc: u32,
    pub lr: u32,
    pub addr: u32,
    pub width: u32,
    pub old: u32,
    pub new: u32,
}

/// Catches the stores that overlap `places` (`[lo, hi)`, sorted by lo).
struct Catch<'a> {
    places: &'a [(u32, u32)],
    longest: u32,
    frame: u64,
    pc: u32,
    lr: u32,
    out: Vec<Store>,
}

impl Watch for Catch<'_> {
    fn access(&mut self, a: Access) {
        if !a.write {
            return;
        }
        let i = self
            .places
            .partition_point(|&(lo, _)| lo < a.addr.saturating_sub(self.longest));
        let hit = self.places[i..]
            .iter()
            .take_while(|&&(lo, _)| lo < a.addr + a.width)
            .any(|&(lo, hi)| a.addr < hi && lo < a.addr + a.width);
        if hit {
            self.out.push(Store {
                frame: self.frame,
                pc: self.pc,
                lr: self.lr,
                addr: a.addr,
                width: a.width,
                old: a.old,
                new: a.new,
            });
        }
    }
}

impl<P: Platform> Debugger<P> for Catch<'_> {
    fn before(&mut self, m: &mut Machine<P>) {
        self.pc = m.cpu.pc & if m.cpu.thumb() { !1 } else { !3 };
        self.lr = m.cpu.r[14];
    }

    fn watching(&self) -> bool {
        true
    }

    fn after(&mut self, _: &mut Machine<P>) {}
}

/// Play `input` (`--input`'s presses) on `rom` in the interpreter through
/// frame `to`, and return each store from frame `from` on that overlaps
/// one of `places` (`[lo, hi)` guest ranges).
pub fn watch(
    rom: &'static [u8],
    input: &str,
    from: u64,
    to: u64,
    places: &[(u32, u32)],
) -> Result<Vec<Store>, String> {
    let script = netplay::script::Script::parse(input)?;
    let mut m = Box::new(Machine::new(rom, Keys { script, shown: 0 }));
    m.set_timing(Timing::Instant);
    let mut sorted = places.to_vec();
    sorted.sort_unstable();
    let mut c = Catch {
        places: &sorted,
        longest: sorted.iter().map(|&(lo, hi)| hi - lo).max().unwrap_or(0),
        frame: 0,
        pc: 0,
        lr: 0,
        out: Vec::new(),
    };
    for f in 1..=to {
        c.frame = f;
        if f < from {
            m.run_frame();
        } else {
            m.run_frame_debug(&mut c);
        }
        if let Some(e) = &m.fault {
            return Err(format!("the interpreter stopped in frame {f}: {e:?}"));
        }
    }
    Ok(c.out)
}

/// The function of `spans` (the lift's blocks: first instruction, end,
/// key) whose block holds `pc`; the first, where blocks of several do.
fn func_at(spans: &BTreeMap<u32, Vec<(u32, u32)>>, pc: u32) -> Option<u32> {
    spans
        .range(..=pc)
        .rev()
        .take(64)
        .flat_map(|(_, v)| v)
        .find(|&&(end, _)| pc < end)
        .map(|&(_, k)| k)
}

/// `width` bytes of `v` as a signed number.
fn signed(v: u32, width: u32) -> i64 {
    match width {
        1 => v as u8 as i8 as i64,
        2 => v as u16 as i16 as i64,
        _ => v as i32 as i64,
    }
}

/// One writer's stores, for the report.
#[derive(Default)]
struct Writer {
    stores: usize,
    frames: (u64, u64),
    lines: BTreeSet<String>,
    callers: BTreeSet<String>,
    /// Each change (old to new, signed), the first few in order.
    changes: Vec<(i64, i64)>,
    values: BTreeSet<i64>,
}

/// How many changes a writer's line shows.
const CHANGES: usize = 4;

/// What [`report`] needs to name things.
pub struct Naming<'a> {
    pub names: &'a super::find_field::Names<'a>,
    /// The lift's blocks ([`super::Lifted::spans`]).
    pub spans: &'a [(u32, u32, u32)],
    /// The field's places: `[lo, hi)` and path.
    pub places: &'a [(u32, u32, String)],
}

/// `stores` as `gbaa-lift --find --route` prints them: by place (its
/// path), each function that wrote it, with its source lines, how many
/// stores in which frames, the first changes and the values written, and
/// the function `lr` was in (its caller, where it hadn't called out).
pub fn report(field: &str, at: &str, stores: &[Store], n: &Naming) -> String {
    let mut spans: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
    for &(lo, end, k) in n.spans {
        spans.entry(lo).or_default().push((end, k));
    }
    let fn_name = |k: u32| {
        n.names
            .fns
            .get(&k)
            .cloned()
            .unwrap_or_else(|| format!("f_{:08x}", k & !1))
    };
    let path_of = |a: u32, w: u32| {
        n.places
            .iter()
            .filter(|(lo, hi, _)| a < *hi && *lo < a + w)
            .map(|(_, _, p)| p.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    };
    // By path, by function key (`u32::MAX`: none built there).
    let mut by: BTreeMap<String, BTreeMap<u32, Writer>> = BTreeMap::new();
    for s in stores {
        let k = func_at(&spans, s.pc).unwrap_or(u32::MAX);
        let w = by
            .entry(path_of(s.addr, s.width))
            .or_default()
            .entry(k)
            .or_default();
        if w.stores == 0 {
            w.frames.0 = s.frame;
        }
        w.stores += 1;
        w.frames.1 = s.frame;
        let entry = k & !1;
        w.lines.insert(
            n.names
                .lines
                .range(..=s.pc)
                .next_back()
                .filter(|&(&a, _)| a >= entry && k != u32::MAX)
                .map_or_else(|| format!("{:#010x}", s.pc), |(_, l)| l.clone()),
        );
        let caller = (s.lr & !1).wrapping_sub(2);
        if let Some(c) = func_at(&spans, caller).filter(|&c| c != k) {
            w.callers.insert(fn_name(c));
        }
        let (old, new) = (signed(s.old, s.width), signed(s.new, s.width));
        if old != new && w.changes.len() < CHANGES {
            w.changes.push((old, new));
        }
        w.values.insert(new);
    }
    let fns: BTreeSet<u32> = by.values().flat_map(|m| m.keys().copied()).collect();
    let mut s = String::new();
    writeln!(
        s,
        "{field} {at}: {} stores by {} functions",
        stores.len(),
        fns.len()
    )
    .unwrap();
    for (path, writers) in &by {
        writeln!(s, "{path}:").unwrap();
        for (&k, w) in writers {
            let name = match k {
                u32::MAX => "(no lifted function)".to_string(),
                k => format!("{} ({k:#010x})", fn_name(k)),
            };
            let lines: Vec<&str> = w.lines.iter().map(String::as_str).collect();
            let changes: Vec<String> = w.changes.iter().map(|(a, b)| format!("{a}->{b}")).collect();
            let lo = w.values.first().copied().unwrap_or(0);
            let hi = w.values.last().copied().unwrap_or(0);
            write!(
                s,
                "  {name}: {}; {} stores, frames {}-{}; wrote {}",
                lines.join(", "),
                w.stores,
                w.frames.0,
                w.frames.1,
                match lo == hi {
                    true => format!("{lo}"),
                    false => format!("{lo}..{hi} ({} values)", w.values.len()),
                }
            )
            .unwrap();
            if !changes.is_empty() {
                write!(s, ", first changes {}", changes.join(" ")).unwrap();
            }
            if !w.callers.is_empty() {
                let c: Vec<&str> = w.callers.iter().map(String::as_str).collect();
                write!(s, "; lr in {}", c.join(", ")).unwrap();
            }
            s.push('\n');
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_writers_by_place_and_function() {
        let data = BTreeMap::new();
        let lines = BTreeMap::from([(0x0800_0104, "src/walk.c:9".to_string())]);
        let fns = BTreeMap::from([
            (0x0800_0101, "Accel".to_string()),
            (0x0800_0201, "Walk".to_string()),
        ]);
        let names = super::super::find_field::Names {
            data: &data,
            types: None,
            lines: &lines,
            fns: &fns,
        };
        let spans = [
            (0x0800_0100, 0x0800_0120, 0x0800_0101),
            (0x0800_0200, 0x0800_0220, 0x0800_0201),
        ];
        let places = [
            (0x0200_0050, 0x0200_0052, "gKirbys[0].xspeed".to_string()),
            (0x0200_0150, 0x0200_0152, "gKirbys[1].xspeed".to_string()),
        ];
        let st = |frame, pc, lr, addr, old, new| Store {
            frame,
            pc,
            lr,
            addr,
            width: 2,
            old,
            new,
        };
        let stores = [
            // Accel, called from Walk (lr after its bl).
            st(10, 0x0800_0106, 0x0800_0209, 0x0200_0050, 0, 18),
            st(11, 0x0800_0106, 0x0800_0209, 0x0200_0050, 18, 36),
            st(12, 0x0800_0106, 0x0800_0209, 0x0200_0050, 36, 36),
            // A negative halfword, in no lifted function.
            st(12, 0x0300_0010, 0, 0x0200_0150, 0, 0xfff0),
        ];
        let r = report(
            "xspeed",
            "frames 10-12",
            &stores,
            &Naming {
                names: &names,
                spans: &spans,
                places: &places,
            },
        );
        assert_eq!(
            r,
            "xspeed frames 10-12: 4 stores by 2 functions\n\
             gKirbys[0].xspeed:\n  Accel (0x08000101): src/walk.c:9; 3 stores, frames 10-12; \
             wrote 18..36 (2 values), first changes 0->18 18->36; lr in Walk\n\
             gKirbys[1].xspeed:\n  (no lifted function): 0x03000010; 1 stores, frames 12-12; \
             wrote -16, first changes 0->-16\n"
        );
    }
}
