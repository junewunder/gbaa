//! The printed Rust, compiled, run beside the ARM code. The guest's memory
//! is mapped at its own addresses and the code runs on a stack below 4 GB,
//! so that a pointer to a local is 32 bits. Every function runs in a
//! process of its own: a wild access ends only that.

use crate::check::{Bad, Checker, End, Event, Input, Rng, SP, Trace, differ};
use crate::emit;
use crate::mem::{Mem, REGIONS};
use crate::tree::{Facts, Prog};
use crate::value::{Fun, W};
use crate::world::World;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CString, c_char, c_int, c_void};
use std::io::Write;

unsafe extern "C" {
    fn mmap(
        a: *mut c_void,
        n: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        off: i64,
    ) -> *mut c_void;
    fn dlopen(p: *const c_char, f: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, n: *const c_char) -> *mut c_void;
    fn fork() -> c_int;
    fn waitpid(p: c_int, s: *mut c_int, o: c_int) -> c_int;
    fn _exit(c: c_int) -> !;
    fn alarm(s: u32) -> u32;
    fn pthread_attr_init(a: *mut u64) -> c_int;
    fn pthread_attr_setstack(a: *mut u64, p: *mut c_void, n: usize) -> c_int;
    fn pthread_create(
        t: *mut u64,
        a: *const u64,
        f: extern "C" fn(*mut c_void) -> *mut c_void,
        x: *mut c_void,
    ) -> c_int;
    fn pthread_join(t: u64, r: *mut *mut c_void) -> c_int;
}

const STACK: usize = 0x2000_0000;
const STACK_SIZE: usize = 64 << 20;

/// Compiles all it can; what the compiler refuses is left out and counted.
fn build(w: &World, facts: &Facts, ps: &[(Fun, Prog)], dir: &std::path::Path) -> BTreeSet<u32> {
    let mut mods = BTreeMap::new();
    let mut types = BTreeSet::new();
    for (f, p) in ps {
        let (s, t) = emit::module(w, facts, f, p);
        mods.insert(f.key, s);
        types.extend(t);
    }
    let all = mods.len();
    let mut first: BTreeMap<String, usize> = BTreeMap::new();
    let mut out = String::new();
    for round in 0..8 {
        emit::write(w, dir, &mods, &types, (facts, &ps[0].0, &ps[0].1));
        let r = std::process::Command::new("cargo")
            .args(["build", "--release", "--message-format=short"])
            .current_dir(dir)
            .env("CARGO_BUILD_JOBS", "6")
            .output()
            .expect("cargo");
        if r.status.success() {
            break;
        }
        let e = String::from_utf8_lossy(&r.stderr).into_owned();
        let mut bad = BTreeSet::new();
        for l in e.lines().filter(|l| l.contains("error")) {
            if let Some(k) = l
                .strip_prefix("src/f_")
                .and_then(|l| u32::from_str_radix(&l[..8], 16).ok())
            {
                if bad.insert(k) {
                    let m = l
                        .split("error")
                        .nth(1)
                        .unwrap_or("")
                        .chars()
                        .take(60)
                        .collect();
                    *first.entry(m).or_default() += 1;
                }
                out.push_str(&format!("{} {l}\n", w.name(k).unwrap_or_default()));
            } else {
                out.push_str(&format!("{l}\n"));
            }
        }
        if bad.is_empty() {
            std::fs::write(dir.join("errors.txt"), &out).unwrap();
            panic!("round {round}: errors in no function: see errors.txt");
        }
        for k in bad {
            mods.remove(&k);
        }
    }
    std::fs::write(dir.join("errors.txt"), &out).unwrap();
    println!("{all} printed, {} compile", mods.len());
    let mut first: Vec<_> = first.into_iter().collect();
    first.sort_by_key(|x| std::cmp::Reverse(x.1));
    for (m, n) in first.iter().take(12) {
        println!("  {n:5} {m}");
    }
    mods.into_keys().collect()
}

struct Ctx {
    c: *const Checker<'static>,
    mem: *mut Mem,
    i: *const Input,
    t: Trace,
    reference: *const Vec<Event>,
    /// Stack objects both sides know: the guest's address, ours, size.
    win: Vec<(u32, u32, u32)>,
    bad: Option<Bad>,
}
static mut CTX: Option<Ctx> = None;

fn low(a: u32) -> bool {
    (STACK..STACK + STACK_SIZE).contains(&(a as usize))
}

/// What the code wrote, into the model.
unsafe fn pull(m: &mut Mem, win: &[(u32, u32, u32)]) {
    for (r, (at, n)) in REGIONS.iter().enumerate() {
        let real = unsafe { std::slice::from_raw_parts(*at as usize as *const u8, *n as usize) };
        if real == &m.ram[r][..] {
            continue;
        }
        for (k, page) in real.chunks(256).enumerate() {
            let o = k * 256;
            if page != &m.ram[r][o..o + page.len()] {
                for (j, &b) in page.iter().enumerate() {
                    if m.ram[r][o + j] != b {
                        m.put(at + (o + j) as u32, b);
                    }
                }
            }
        }
    }
    for &(s, a, n) in win {
        for o in 0..n {
            let b = unsafe { *((a + o) as usize as *const u8) };
            if m.get(s + o) != b {
                m.put(s + o, b);
            }
        }
    }
}

/// What a callee wrote, back.
unsafe fn push(m: &Mem, from: usize, win: &[(u32, u32, u32)]) {
    for &(a, _) in &m.undo[from..] {
        if REGIONS.iter().any(|(s, n)| (*s..s + n).contains(&a)) {
            unsafe { *(a as usize as *mut u8) = m.get(a) };
        }
        for &(s, x, n) in win {
            if (s..s + n).contains(&a) {
                unsafe { *((x + a - s) as usize as *mut u8) = m.get(a) };
            }
        }
    }
}

extern "C" fn host(to: u32, a: *const u32, n: u32, stop: *mut u32) -> u32 {
    let x = unsafe { (*(&raw mut CTX)).as_mut().unwrap() };
    let mut args = unsafe { std::slice::from_raw_parts(a, n as usize) }.to_vec();
    let c = unsafe { &*x.c };
    let k = x.t.events.len();
    if let Some(e) = unsafe { &*x.reference }.get(k) {
        for (v, r) in args.iter_mut().zip(&e.args) {
            if low(*v) && (SP - 0x800..SP).contains(r) {
                let off = *r as i32 - SP as i32;
                let end =
                    c.f.objs
                        .iter()
                        .find(|o| (o.off..o.off + o.size as i32).contains(&off))
                        .map_or(4, |o| o.off + o.size as i32 - off) as u32;
                if !x.win.contains(&(*r, *v, end)) {
                    x.win.retain(|w| w.0 != *r);
                    x.win.push((*r, *v, end));
                }
                *v = *r;
            }
        }
    }
    let m = unsafe { &mut *x.mem };
    unsafe { pull(m, &x.win) };
    let from = m.undo.len();
    match c.answer(&mut x.t, m, unsafe { &*x.i }, to, args, SP) {
        Ok((r, _)) => {
            unsafe { push(m, from, &x.win) };
            r
        }
        Err(e) => {
            x.bad = Some(e);
            unsafe { *stop = 1 };
            0
        }
    }
}

type Entry = unsafe extern "C" fn(*const u32, *mut u32) -> u32;
struct Job {
    f: Entry,
    params: Vec<u32>,
    ret: u32,
    how: u32,
}
extern "C" fn thread(j: *mut c_void) -> *mut c_void {
    let j = unsafe { &mut *(j as *mut Job) };
    j.how = unsafe { (j.f)(j.params.as_ptr(), &mut j.ret) };
    std::ptr::null_mut()
}

fn image(base: &Mem) {
    for (r, (at, n)) in REGIONS.iter().enumerate() {
        unsafe {
            std::ptr::copy_nonoverlapping(
                base.ram[r].as_ptr(),
                *at as usize as *mut u8,
                *n as usize,
            )
        };
    }
}

fn one(
    w: &World,
    f: &Fun,
    base: &mut Mem,
    runs: usize,
    entry: Entry,
    said: &mut dyn FnMut(String),
) {
    let mut c = Checker::new(w, f);
    let mut r = Rng(1 ^ f.key as u64);
    let (mut good, mut skipped, mut oob) = (0, 0, 0);
    let mut attr = [0u64; 16];
    unsafe {
        pthread_attr_init(attr.as_mut_ptr());
        pthread_attr_setstack(attr.as_mut_ptr(), STACK as *mut c_void, STACK_SIZE);
    }
    for n in 0..runs {
        let i = c.input(&mut r, base, n % 4 == 3);
        base.loads = (n < 40).then(Vec::new);
        base.strayed.set(false);
        let a = c.reference(base, &i);
        let strayed = base.strayed.get();
        let loads = base.loads.take();
        base.reset();
        if let Ok(a) = &a
            && !strayed
        {
            // Said first: if this one dies, the run is known.
            said(format!("died run {n}"));
            c.enter(base, &i);
            image(base);
            let ctx = Ctx {
                c: (&raw const c).cast(),
                mem: base,
                i: &i,
                t: c.trace(),
                reference: &a.0.events,
                win: vec![],
                bad: None,
            };
            unsafe { *(&raw mut CTX) = Some(ctx) };
            let mut j = Job {
                f: entry,
                params: i.params.clone(),
                ret: 0,
                how: 0,
            };
            let mut t = 0u64;
            unsafe {
                assert_eq!(
                    pthread_create(&mut t, attr.as_ptr(), thread, (&raw mut j).cast()),
                    0
                );
                pthread_join(t, std::ptr::null_mut());
            }
            let x = unsafe { (*(&raw mut CTX)).take().unwrap() };
            match j.how {
                0 => {
                    unsafe { pull(base, &x.win) };
                    let mem = base.changed(x.t.from, &c.skip());
                    let ret = if f.sig.ret == 1 { vec![j.ret] } else { vec![] };
                    if let Some(d) = differ(a, &(x.t, End { ret, mem })) {
                        said(format!("WRONG run {n}: {d}"));
                        base.reset();
                        return;
                    }
                    good += 1;
                }
                // An index past its array, which C reads anyway.
                2 => oob += 1,
                _ => skipped += 1,
            }
            base.reset();
        } else {
            skipped += 1;
        }
        if let Some(l) = loads {
            for (a, w) in l {
                let stack = (0x0300_6000..0x0300_7f00).contains(&a);
                if (0x0200_0000..0x0800_0000).contains(&a) && !stack && c.hot.len() < 200 {
                    c.hot.insert((a, w));
                }
            }
        }
    }
    said(format!("ok {good} {oob} {skipped}"));
}

pub fn check(w: &World, facts: &Facts, ps: &[(Fun, Prog)], mut base: Mem, runs: usize) {
    let dir = std::path::absolute("out/lab/rust").unwrap();
    let have = build(w, facts, ps, &dir);
    let ps: Vec<&(Fun, Prog)> = ps.iter().filter(|p| have.contains(&p.0.key)).collect();
    // Memory where the guest has it.
    let map = |a: usize, n: usize, prot: c_int| unsafe {
        let p = mmap(
            a as *mut c_void,
            n.next_multiple_of(4096),
            prot,
            0x02 | 0x20 | 0x10_0000,
            -1,
            0,
        );
        assert_eq!(p as usize, a, "mapping {a:#x}");
    };
    for (a, n) in REGIONS {
        map(a as usize, n as usize, 3);
    }
    map(0x0800_0000, w.rom.len(), 3);
    unsafe { std::ptr::copy_nonoverlapping(w.rom.as_ptr(), 0x0800_0000 as *mut u8, w.rom.len()) };
    map(STACK, STACK_SIZE, 3);
    let lib = CString::new(dir.join("target/release/libprinted.so").to_str().unwrap()).unwrap();
    let h = unsafe { dlopen(lib.as_ptr(), 2) };
    assert!(!h.is_null(), "dlopen");
    let sym = |n: &str| {
        let n = CString::new(n).unwrap();
        unsafe { dlsym(h, n.as_ptr()) }
    };
    let set: extern "C" fn(extern "C" fn(u32, *const u32, u32, *mut u32) -> u32) =
        unsafe { std::mem::transmute(sym("set_host")) };
    set(host);
    let log = dir.join("runs.txt");
    let _ = std::fs::remove_file(&log);
    std::fs::File::create(&log).unwrap();
    let _ = std::io::stdout().flush();
    let workers = 10;
    let mut kids = vec![];
    for k in 0..workers {
        let p = unsafe { fork() };
        if p != 0 {
            kids.push(p);
            continue;
        }
        for (f, _) in ps.iter().skip(k).step_by(workers).map(|p| (&p.0, &p.1)) {
            let q = unsafe { fork() };
            if q == 0 {
                unsafe { alarm(20) };
                let entry: Entry = unsafe { std::mem::transmute(sym(&format!("t_{:08x}", f.key))) };
                let mut o = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
                one(w, f, &mut base, runs, entry, &mut |s| {
                    let _ = o.write_all(format!("{:08x} {s}\n", f.key).as_bytes());
                });
                unsafe { _exit(0) };
            }
            let mut s = 0;
            unsafe { waitpid(q, &mut s, 0) };
        }
        unsafe { _exit(0) };
    }
    for p in kids {
        let mut s = 0;
        unsafe { waitpid(p, &mut s, 0) };
    }
    // The last word on each.
    let mut last: BTreeMap<u32, String> = BTreeMap::new();
    for l in std::fs::read_to_string(&log).unwrap().lines() {
        if let Some((k, s)) = l.split_once(' ')
            && let Ok(k) = u32::from_str_radix(k, 16)
        {
            last.insert(k, s.to_string());
        }
    }
    let (mut ok, mut wrong, mut died, mut none, mut total, mut past) = (0, 0, 0, 0, 0, 0);
    for (k, s) in &last {
        let n = w.name(*k).unwrap_or_default();
        if let Some(r) = s.strip_prefix("ok ") {
            let v: Vec<usize> = r.split(' ').map(|x| x.parse().unwrap()).collect();
            total += v[0];
            past += v[1];
            if v[0] > 0 {
                ok += 1
            } else {
                none += 1
            }
            if last.len() < 40 {
                println!(
                    "ok    {n}: {} runs, {} past an array's end, {} skipped",
                    v[0], v[1], v[2]
                );
            }
        } else {
            if s.starts_with("died") {
                died += 1
            } else {
                wrong += 1
            }
            println!("{n}: {s}");
        }
    }
    println!(
        "{} functions: {ok} agree, {wrong} differ, {died} died, {none} no run compared; {total} runs, {past} stopped at an index past an array's end",
        last.len()
    );
    let _ = W::B;
}
