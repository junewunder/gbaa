//! `compare-lift --coverage`: how much of the game its cases run. Each
//! named function's first frame is kept for every case, on the ROM's side.
//! A function is *checked* if a case ran it in a frame before the first
//! that differs or wasn't compared (the lift stopped, or the ROM faulted):
//! from there on the case shows nothing.
//!
//! A function counts by its entry, so one the game runs from a copy in RAM
//! is missed, unless the names map has the copy's functions or a buffer
//! named for it (`IntrMain_Buffer`). Emerald's flash routines, copied to
//! the stack, are missed.
use super::lost::Lost;
use crate::game::{Game, Pad};
use codegen::names::{Item, SourceMap};
use runtime::debug::{Debugger, Watch};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fmt::Write as _,
};

/// How many of the largest unchecked functions are listed.
const LARGEST: usize = 100;

/// The functions coverage counts.
pub struct Named<'a> {
    functions: BTreeMap<u32, &'a Item>,
    /// The function each entry address runs, by key.
    entries: HashMap<u32, u32>,
}

impl<'a> Named<'a> {
    /// Every function of the map but `labels`, places inside a function
    /// that assembly gives a name.
    pub fn new(map: &'a SourceMap, labels: &HashSet<u32>) -> Self {
        let functions: BTreeMap<u32, &Item> = map
            .functions
            .iter()
            .filter(|(key, _)| !labels.contains(key))
            .map(|(&key, item)| (key, item))
            .collect();
        let mut entries: HashMap<u32, u32> = functions.keys().map(|&key| (key, key)).collect();
        let by_name: HashMap<&str, u32> = functions
            .iter()
            .map(|(&key, item)| (item.name.as_str(), key))
            .collect();
        for (&at, buffer) in &map.data {
            if let Some(name) = buffer.name.strip_suffix("_Buffer")
                && let Some(&key) = by_name.get(name)
            {
                entries.entry(at | key & 1).or_insert(key);
            }
        }
        Self { functions, entries }
    }
}

/// The first frame each function ran in, in one case.
#[derive(Default)]
pub struct Ran(HashMap<u32, usize>);

impl Ran {
    /// Run the game's next frame, the case's `frame`th.
    pub fn frame(&mut self, game: &mut Game, lost: &mut Lost, named: &Named, frame: usize) {
        game.run_frame_debug(&mut Eyes {
            ran: self,
            lost,
            named,
            frame,
        });
    }
}

struct Eyes<'a> {
    ran: &'a mut Ran,
    lost: &'a mut Lost,
    named: &'a Named<'a>,
    frame: usize,
}

impl Watch for Eyes<'_> {
    fn access(&mut self, a: runtime::debug::Access) {
        self.lost.access(a);
    }
}

impl Debugger<Pad> for Eyes<'_> {
    fn before(&mut self, game: &mut Game) {
        let key = game.cpu.pc & !1 | u32::from(game.cpu.thumb());
        if let Some(&function) = self.named.entries.get(&key) {
            self.ran.0.entry(function).or_insert(self.frame);
        }
    }
    fn watching(&self) -> bool {
        true
    }
    fn after(&mut self, _: &mut Game) {}
}

/// What all the cases ran.
#[derive(Default)]
pub struct Coverage {
    /// Whether a case checked it, for each function that ran.
    ran: HashMap<u32, bool>,
}

/// A source file's functions.
#[derive(Default)]
struct Tally {
    named: usize,
    ran: usize,
    checked: usize,
    bytes: u64,
    unchecked: u64,
}

impl Coverage {
    /// Join a case whose pictures matched in each frame before `unmatched`.
    pub fn add(&mut self, case: &Ran, unmatched: usize) {
        for (&key, &first) in &case.0 {
            *self.ran.entry(key).or_default() |= first < unmatched;
        }
    }

    /// The whole report. `left_out` is how many functions the map
    /// lists apart (`[missed]`), as nothing in the ROM calls them.
    pub fn report(&self, named: &Named, left_out: usize) -> String {
        let mut all = Tally::default();
        let mut files: BTreeMap<&str, Tally> = BTreeMap::new();
        let mut left = Vec::new();
        for (key, item) in &named.functions {
            let size = item.size.unwrap_or(0);
            let file = item.src.as_deref().or(item.file.as_deref()).unwrap_or("?");
            let ran = self.ran.get(key);
            let checked = ran == Some(&true);
            for t in [&mut all, files.entry(file).or_default()] {
                t.named += 1;
                t.ran += usize::from(ran.is_some());
                t.checked += usize::from(checked);
                t.bytes += size;
                t.unchecked += if checked { 0 } else { size };
            }
            if !checked {
                left.push((size, item.name.as_str(), file, ran.is_some()));
            }
        }
        let mut files: Vec<_> = files.into_iter().collect();
        // Both sorts are stable: ties keep the files' and addresses' order.
        files.sort_by_key(|(_, t)| std::cmp::Reverse(t.unchecked));
        left.sort_by_key(|&(size, ..)| std::cmp::Reverse(size));

        let mut out = format!(
            "coverage: {} of {} named functions checked ({}), {} of {} bytes of code ({})\n",
            all.checked,
            all.named,
            percent(all.checked as u64, all.named as u64),
            all.bytes - all.unchecked,
            all.bytes,
            percent(all.bytes - all.unchecked, all.bytes),
        );
        let _ = writeln!(
            out,
            "  {} more ran only once their case had failed; {left_out} the names map lists as never called are not counted",
            all.ran - all.checked
        );
        out.push_str("\nby source file, most unchecked code first:\n");
        out.push_str("  checked   ran  named  unchecked bytes  file\n");
        for (file, t) in &files {
            let _ = writeln!(
                out,
                "  {:7} {:5} {:6} {:9} {:>6}  {file}",
                t.checked,
                t.ran,
                t.named,
                t.unchecked,
                percent(t.unchecked, t.bytes)
            );
        }
        let shown = left.len().min(LARGEST);
        let _ = writeln!(out, "\nthe {shown} largest functions never checked:");
        for (size, name, file, ran) in left.iter().take(LARGEST) {
            let late = if *ran { "  (ran after a failure)" } else { "" };
            let _ = writeln!(out, "  {size:6}  {name}  {file}{late}");
        }
        out
    }
}

fn percent(part: u64, of: u64) -> String {
    if of == 0 {
        return "-".into();
    }
    format!("{:.1}%", part as f64 * 100.0 / of as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAP: &str = r#"
[map]
rom_sha1 = "00"
[functions]
0x08000100 = { name = "Handler", size = 8, file = "crt0.o" }
0x08000201 = { name = "Small", size = 10, file = "a.o", src = "src/a.c" }
0x08000301 = { name = "Large", size = 90, file = "a.o", src = "src/a.c" }
0x08000321 = { name = "inside", label = true, file = "a.o" }
0x08000401 = { name = "Late", size = 40, file = "b.o", src = "src/b.c" }
[data]
0x03000000 = { name = "Handler_Buffer", size = 8 }
"#;

    fn map() -> SourceMap {
        SourceMap::from_texts("00", &[MAP]).unwrap()
    }

    #[test]
    fn labels_are_left_out_and_a_named_buffer_is_its_function() {
        let map = map();
        let named = Named::new(&map, &HashSet::from([0x0800_0321]));
        assert_eq!(named.functions.len(), 4);
        assert_eq!(named.entries.get(&0x0300_0000), Some(&0x0800_0100));
        assert_eq!(named.entries.get(&0x0800_0321), None);
    }

    #[test]
    fn a_function_is_checked_only_before_its_case_fails() {
        let (small, late) = (0x0800_0201, 0x0800_0401);
        let failing = Ran(HashMap::from([(small, 4), (late, 5)]));
        let mut coverage = Coverage::default();
        coverage.add(&failing, 5);
        assert_eq!(coverage.ran, HashMap::from([(small, true), (late, false)]));
        // A later failure doesn't take back what a case checked.
        coverage.add(&failing, 1);
        assert_eq!(coverage.ran, HashMap::from([(small, true), (late, false)]));
        coverage.add(&Ran(HashMap::from([(late, 900)])), 901);
        assert_eq!(coverage.ran, HashMap::from([(small, true), (late, true)]));
    }

    #[test]
    fn the_report_counts_files_and_lists_the_largest_first() {
        let map = map();
        let named = Named::new(&map, &HashSet::from([0x0800_0321]));
        let mut coverage = Coverage::default();
        let ran = Ran(HashMap::from([(0x0800_0201, 1), (0x0800_0401, 7)]));
        coverage.add(&ran, 7);
        let report = coverage.report(&named, 3);
        let first = "coverage: 1 of 4 named functions checked (25.0%), 10 of 148 bytes";
        assert!(report.starts_with(first), "{report}");
        let at = |text: &str| {
            report
                .find(text)
                .unwrap_or_else(|| panic!("{text}: {report}"))
        };
        assert!(at("90  90.0%  src/a.c") < at("40 100.0%  src/b.c"));
        assert!(at("90  Large  src/a.c\n") < at("40  Late  src/b.c  (ran after a failure)"));
        assert!(!report.contains("Small"), "{report}");
    }

    #[test]
    fn a_frame_records_the_functions_it_enters() {
        // A Thumb function that calls the next, which loops on itself.
        let mut rom = vec![0; 0x400];
        rom[0x200..0x204].copy_from_slice(&[0x00, 0xf0, 0x7e, 0xf8]);
        rom[0x300..0x302].copy_from_slice(&[0xfe, 0xe7]);
        let mut game = crate::game::boot(rom);
        game.cpu.pc = 0x0800_0200;
        game.cpu.cpsr |= 1 << 5;
        let map = map();
        let named = Named::new(&map, &HashSet::new());
        let mut ran = Ran::default();
        let mut lost = Lost::new(game.bus.cart());
        ran.frame(&mut game, &mut lost, &named, 6);
        ran.frame(&mut game, &mut lost, &named, 7);
        assert_eq!(ran.0, HashMap::from([(0x0800_0201, 6), (0x0800_0301, 6)]));
    }
}
