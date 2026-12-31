//! Runtime evidence for naming (docs/research/naming-from-evidence.md): runs
//! the game in the interpreter and writes, for every function, when it ran,
//! with what, what it returned and what it stored itself.

use crate::world::World;
use runtime::debug::{Access, Watch};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Default)]
struct Seen {
    calls: u32,
    frames: BTreeSet<u32>,
    args: Vec<[u32; 4]>,
    rets: BTreeSet<u32>,
    writes: BTreeMap<u32, (u32, u32)>,
    keys: bool,
    from: BTreeMap<u32, u32>,
}

struct Log(Vec<Access>);
impl Watch for Log {
    fn access(&mut self, a: Access) {
        self.0.push(a);
    }
}

fn keys(script: &str, frame: u32) -> u16 {
    use runtime::io::key;
    let mut k = 0;
    for p in script.split(',').filter(|p| !p.is_empty()) {
        let (name, at) = p.split_once('@').expect("key@frame+frames");
        let (at, n) = at.split_once('+').unwrap_or((at, "4"));
        let (at, n): (u32, u32) = (at.parse().unwrap(), n.parse().unwrap());
        if (at..at + n).contains(&frame) {
            k |= match name {
                "a" => key::A,
                "b" => key::B,
                "start" => key::START,
                "select" => key::SELECT,
                "left" => key::LEFT,
                "right" => key::RIGHT,
                "up" => key::UP,
                "down" => key::DOWN,
                "l" => key::L,
                "r" => key::R,
                _ => panic!("{name}?"),
            };
        }
    }
    k
}

/// `trace FRAMES KEYS OUT`.
pub fn run(w: &World, frames: u32, script: &str, out: &str) {
    let mut m = Box::new(runtime::Machine::new(w.rom, runtime::platform::Headless));
    let entries: BTreeMap<u32, u32> = w.funcs.keys().map(|&k| (k & !1, k)).collect();
    let mut seen: BTreeMap<u32, Seen> = BTreeMap::new();
    let mut stack: Vec<(u32, u32, u32)> = vec![];
    let mut log = Log(vec![]);
    for frame in 0..frames {
        m.bus.io.set_keys(keys(script, frame));
        m.sched.frame_ended = false;
        while !m.sched.frame_ended && m.fault.is_none() {
            if m.sched.halted {
                m.idle();
                continue;
            }
            m.take_irq();
            let pc = m.cpu.pc & !1;
            let r = m.cpu.r;
            while let Some(&(k, lr, sp)) = stack.last() {
                if pc == lr & !1 && r[13] >= sp {
                    let s = seen.get_mut(&k).unwrap();
                    if s.rets.len() < 6 {
                        s.rets.insert(r[0]);
                    }
                    stack.pop();
                } else {
                    break;
                }
            }
            if let Some(&k) = entries.get(&pc)
                && stack.last().is_none_or(|t| t.0 != k || t.1 != r[14])
            {
                let from = stack.last().map(|t| t.0).unwrap_or(0);
                stack.push((k, r[14], r[13]));
                if stack.len() > 200 {
                    stack.remove(0);
                }
                let s = seen.entry(k).or_default();
                s.calls += 1;
                s.frames.insert(frame);
                *s.from.entry(from).or_default() += 1;
                let a = [r[0], r[1], r[2], r[3]];
                if s.args.len() < 4 && !s.args.contains(&a) {
                    s.args.push(a);
                }
            }
            log.0.clear();
            m.step_watched(&mut log);
            if let Some(t) = stack.last() {
                let s = seen.get_mut(&t.0).unwrap();
                for a in &log.0 {
                    if a.write && a.addr >> 24 != 3 || a.write && a.addr < 0x0300_7000 {
                        let e = s.writes.entry(a.addr).or_default();
                        e.0 += 1;
                        e.1 = a.new;
                    }
                    s.keys |= !a.write && a.addr & !1 == 0x0400_0130;
                }
            }
        }
        if let Some(f) = &m.fault {
            println!("stopped at frame {frame}: {f}");
            for (k, lr, sp) in stack.iter().rev().take(8) {
                println!("  in {k:08x} (returns to {lr:08x}, sp {sp:08x})");
            }
            break;
        }
    }
    let mut t = String::new();
    for (k, s) in &seen {
        let mut spans: Vec<(u32, u32)> = vec![];
        for &f in &s.frames {
            match spans.last_mut() {
                Some(x) if f - x.1 <= 2 => x.1 = f,
                _ => spans.push((f, f)),
            }
        }
        write!(
            t,
            "{k:08x}\t{} calls in {} frames; frames ",
            s.calls,
            s.frames.len()
        )
        .unwrap();
        for (a, b) in spans.iter().take(6) {
            write!(t, "{a}-{b} ").unwrap();
        }
        if spans.len() > 6 {
            write!(t, "and {} more spans ", spans.len() - 6).unwrap();
        }
        let n = w.sigs[k].params.len().min(4);
        if n > 0 {
            let a: Vec<String> = s
                .args
                .iter()
                .map(|a| {
                    format!(
                        "({})",
                        a[..n]
                            .iter()
                            .map(|x| format!("{x:#x}"))
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                })
                .collect();
            write!(t, "; called with {}", a.join(" ")).unwrap();
        }
        if w.sigs[k].ret > 0 {
            let a: Vec<String> = s.rets.iter().take(4).map(|x| format!("{x:#x}")).collect();
            write!(t, "; returned {}", a.join(",")).unwrap();
        }
        if s.keys {
            t.push_str("; reads the buttons");
        }
        let mut wr = vec![];
        for (n, lo, hi) in [("palette", 5, 5), ("VRAM", 6, 6), ("OAM", 7, 7)] {
            let v: Vec<u32> = s
                .writes
                .keys()
                .copied()
                .filter(|a| (lo..=hi).contains(&(a >> 24)))
                .collect();
            if !v.is_empty() {
                wr.push(format!("{n} {:#x}..{:#x}", v[0], v[v.len() - 1]));
            }
        }
        for (a, (_, v)) in s.writes.iter().filter(|x| x.0 >> 24 == 4).take(8) {
            wr.push(format!("{a:#x}={v:#x}"));
        }
        let v: Vec<String> = s
            .writes
            .iter()
            .filter(|x| matches!(x.0 >> 24, 2 | 3))
            .take(8)
            .map(|(a, (n, v))| {
                format!(
                    "{a:#x}={v:#x}{}",
                    if *n > 1 {
                        format!(" x{n}")
                    } else {
                        String::new()
                    }
                )
            })
            .collect();
        wr.extend(v);
        if !wr.is_empty() {
            write!(t, "; itself wrote {}", wr.join(", ")).unwrap();
        }
        t.push('\n');
    }
    std::fs::write(out, t).unwrap();
    println!("{} of {} functions ran", seen.len(), entries.len());
}
