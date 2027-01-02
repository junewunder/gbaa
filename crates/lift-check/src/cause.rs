//! Failures grouped by what they have in common, so that one mistake of the
//! lifter's in many programs reads as one line.

use regex::Regex;
use std::sync::LazyLock;

/// route-check's reason in its output: its `FAIL:` line's, or the whole of
/// its `could not run` line.
pub fn of_route(said: &str) -> &str {
    let why = |l| match str::split_once(l, ": FAIL: ") {
        Some((_, why)) => Some(why),
        None => l.contains(": could not run: ").then_some(l),
    };
    said.lines()
        .find_map(why)
        .unwrap_or("no verdict: it crashed, or was not over in time")
}

/// A failure without what is its program's own: names of files and functions,
/// frames, addresses and values.
fn cause(program: &str, why: &str) -> String {
    static OWN: LazyLock<[(Regex, &str); 6]> = LazyLock::new(|| {
        [
            (r"^.*\bpanic=(.*?)(?: \(in [^)]*\))?\)?$", "stops: $1"),
            (r"(which isn't printed): [^:]+:", "$1:"),
            (r" \((?:out|target)/[^)]*\)", ""),
            (r"\bf_[0-9a-f]{8}\b", "f_…"),
            (r"\b0x[0-9a-fA-F]+\b", "0x…"),
            (r"\b\d+\b", "N"),
        ]
        .map(|(own, all)| (Regex::new(own).expect("a valid regex"), all))
    });
    let why = why.replace(program, "<program>");
    OWN.iter().fold(why, |why, (own, all)| {
        own.replace_all(&why, *all).into_owned()
    })
}

/// The failures (program, why) by cause, most programs first.
pub fn by_cause<'a>(failed: &[(&'a str, String)]) -> Vec<(String, Vec<&'a str>)> {
    let mut groups: Vec<(String, Vec<&str>)> = Vec::new();
    for (program, why) in failed {
        let cause = cause(program, why);
        match groups.iter_mut().find(|(c, _)| *c == cause) {
            Some((_, programs)) => programs.push(program),
            None => groups.push((cause, vec![program])),
        }
    }
    groups.sort_by_key(|(_, programs)| std::cmp::Reverse(programs.len()));
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_mistake_in_several_programs_is_one_cause() {
        let ram = |program: &str, frame: u32, at: &str| {
            format!(
                "plays differently (out/lift-check/{program}.route.txt): frame {frame}: IWRAM byte \
                 {at}: play 0x05, native 0x06; 3 bytes differ in IWRAM"
            )
        };
        let io = "frame 2: I/O byte 0x04000000: play 0x40, native 0x00 (DISPCNT)";
        let failed = [
            ("c-jump-gcc", io.to_string()),
            ("affine", ram("affine", 12, "0x03001530")),
            ("native-dma", ram("native-dma", 40, "0x03000010")),
        ];
        let groups = by_cause(&failed);
        assert_eq!(groups[0].1, ["affine", "native-dma"]);
        assert_eq!(
            groups[0].0,
            "plays differently: frame N: IWRAM byte 0x…: play 0x…, native 0x…; N bytes differ in \
             IWRAM"
        );
        assert!(groups[1].0.ends_with("(DISPCNT)"));
    }

    #[test]
    fn a_stop_is_its_panic() {
        let stop = "target/x/gbaa-native-c-switch exited with an error (out/x/native.log: \
                    native-stop:\tframes=62\tasked=600\tat=crates/console/src/calls.rs:68\t\
                    panic=a call of 0x08000369, which isn't printed: main_cb_run: a stack \
                    argument no call takes (in AgbMain))";
        assert_eq!(
            cause("c-switch", stop),
            "stops: a call of 0x…, which isn't printed: a stack argument no call takes"
        );
    }

    #[test]
    fn the_reason_is_the_line_that_fails() {
        let said = "native x: not compared 0x03007e00\nnative x: FAIL: frame 2: EWRAM\n";
        assert_eq!(of_route(said), "frame 2: EWRAM");
        let said = "native x: could not run: out/x/play.rec: missing\n";
        assert_eq!(of_route(said), said.trim_end());
        assert_eq!(
            of_route("usage\n"),
            "no verdict: it crashed, or was not over in time"
        );
    }
}
