//! Jump-table switches match on their cases (readable/jump-table-cases):
//! `gbaa-lift` on c-switch (both builds: script_run's and pen_update's
//! switches compile to jump tables), and pen_update's prints as a `match`
//! on `state` whose arms are its eight cases in order, by name. agbcc's build
//! matches every closed table so (the report's `tables_by_case` is its
//! `closed_tables`) and has no arm on a code address; GCC's script_run
//! keeps its table's base in a register from before its loop, which the
//! printer can't tie to case 0, so that one stays on its addresses.
//! Skipped, saying so, where `just c-tests` hasn't built them into
//! `$GBAA_DATA`, so `just check` works on a machine without them.

use std::path::PathBuf;
use std::process::Command;

fn data() -> PathBuf {
    std::env::var_os("GBAA_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".local/share/gbaa")
        })
}

/// Whether `line` is a `match` arm on code addresses (`0x0800….. => {`).
fn code_arm(line: &str) -> bool {
    let Some((pat, _)) = line.trim_start().split_once(" => ") else {
        return false;
    };
    pat.split(" | ").all(|p| {
        p.len() == 10 && p.starts_with("0x08") && p[2..].bytes().all(|b| b.is_ascii_hexdigit())
    })
}

/// Metric `name`'s value in a lift's `report.txt` (`name value` lines).
fn metric(report: &str, name: &str) -> u64 {
    report
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.trim().parse().ok())
        .unwrap_or_else(|| panic!("no {name} in the report"))
}

#[test]
fn code_arm_knows_an_address_from_a_case() {
    assert!(code_arm("        0x080003fd => {"));
    assert!(code_arm("    0x080003c9 | 0x080003ff => { break 'b2; }"));
    assert!(!code_arm("    3 => {"));
    assert!(!code_arm("    0xa..=0x82 => {}"));
}

#[test]
fn jump_tables_match_on_their_cases() {
    for rom in ["c/c-switch-agbcc.gba", "c/c-switch-gcc.gba"] {
        let path = data().join(rom);
        if !path.exists() {
            eprintln!("skipped: no {rom} in $GBAA_DATA (just c-tests)");
            continue;
        }
        let tmp = std::env::temp_dir().join(format!(
            "gbaa-lift-jump-cases-{}-{}",
            std::process::id(),
            rom.trim_start_matches("c/").trim_end_matches(".gba")
        ));
        let out = tmp.join("lift");
        // A small C program: no memory cap needed (analysis::cap).
        let o = Command::new(env!("CARGO_BIN_EXE_gbaa-lift"))
            .env("GBAA_UNCAPPED", "1")
            .arg(&path)
            .arg(&out)
            .output()
            .expect("gbaa-lift runs");
        assert!(
            o.status.success(),
            "{rom}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        let report = std::fs::read_to_string(out.join("report.txt")).unwrap();
        let closed = metric(&report, "closed_tables");
        let by_case = metric(&report, "tables_by_case");
        assert!(
            by_case >= 1 && by_case <= closed,
            "{rom}: {by_case} of {closed}"
        );
        let text = std::fs::read_to_string(out.join("src/main_c.rs")).unwrap();
        if rom.contains("agbcc") {
            assert_eq!(by_case, closed, "{rom}");
            let bad: Vec<&str> = text.lines().filter(|l| code_arm(l)).collect();
            assert!(bad.is_empty(), "{rom}: arms on code addresses: {bad:?}");
        }
        // pen_update's switch on p->state: its arms (those a level in),
        // cases 0 to 7 in order, then the `_` a table's bounds rule out,
        // each by its PenState name (readable/switch-case-names).
        let lines: Vec<&str> = text.lines().collect();
        let at = lines
            .iter()
            .position(|l| l.trim_start() == "match state {")
            .unwrap_or_else(|| panic!("{rom}: no match state"));
        let depth = |l: &str| l.len() - l.trim_start().len();
        let d = depth(lines[at]);
        let arms: Vec<&str> = lines[at + 1..]
            .iter()
            .take_while(|l| depth(l) > d || l.trim().is_empty())
            .filter(|l| depth(l) == d + 4)
            .filter_map(|l| l.trim_start().split_once(" => ").map(|(p, _)| p))
            .collect();
        let want = [
            "PEN_IDLE",
            "PEN_RIGHT",
            "PEN_DOWN",
            "PEN_LEFT",
            "PEN_UP",
            "PEN_ZIGZAG",
            "PEN_SPIRAL",
            "PEN_HOLD",
            "_",
        ];
        assert_eq!(arms, want, "{rom}");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
