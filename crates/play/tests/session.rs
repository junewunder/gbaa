//! An isolated playthrough using a tiny ARM program, with no external data.
use std::{fs, process::Command};

#[test]
fn branch_and_replay_a_store() {
    let root = std::env::temp_dir().join(format!("gbaa-play-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    // mov r0, #0x02000000; mov r1, #42; str r1, [r0]; b .
    let mut rom = vec![0u8; 256];
    for (dest, op) in rom.as_chunks_mut::<4>().0.iter_mut().zip([
        0xe3a00402u32,
        0xe3a0102a,
        0xe5801000,
        0xeafffffe,
    ]) {
        dest.copy_from_slice(&op.to_le_bytes());
    }
    fs::write(root.join("Pokemon - Emerald Version.gba"), rom).unwrap();
    // Asked for as the test runs: lanes share built binaries, and a path
    // compiled in names the lane that built this one.
    let program = std::env::var_os("CARGO_BIN_EXE_gbaa-play").expect("cargo test sets it");
    let play = |args: &[&str]| {
        let output = Command::new(&program)
            .current_dir(&root)
            .env("GBAA_ROMS", &root)
            .env("GBAA_DATA", &root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    play(&["start", "demo", "emerald"]);
    let first = play(&["go", "demo", "--keys", "a", "--until", "0x02000000 == 42"]);
    assert!(first.contains("held after frame 1"), "{first}");
    play(&["go", "demo", "--from", "0", "--keys", "wait:2"]);
    let replay = play(&[
        "ask",
        "demo",
        "--step",
        "1",
        "--read",
        "0x02000000",
        "--writes",
        "0x02000000",
    ]);
    assert!(
        replay.contains("= 42") && replay.contains("0x08000008"),
        "{replay}"
    );
    let log = play(&["log", "demo"]);
    assert!(
        log.contains("2: from 0") && !log.contains("3: from"),
        "{log}"
    );
    assert!(root.join("out/play/demo/1.png").exists());
    fs::remove_dir_all(root).unwrap();
}
