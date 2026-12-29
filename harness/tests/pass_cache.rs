//! Exercise the pipe with a real wf store, including a cancelled publisher.
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};

fn request(state: &Path, name: &str, digest: &str) -> Child {
    Command::new(env!("CARGO_BIN_EXE_gbaa"))
        .args(["--pass-cache", name, digest])
        .env("WF_GBAA_PASS_STATE", state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn publish(mut child: Child, bytes: &[u8], len: u64) -> bool {
    let mut tag = [0];
    child.stdout.as_mut().unwrap().read_exact(&mut tag).unwrap();
    assert_eq!(tag, *b"M");
    let mut input = child.stdin.take().unwrap();
    input.write_all(&len.to_le_bytes()).unwrap();
    input.write_all(bytes).unwrap();
    drop(input);
    child.wait().unwrap().success()
}

#[test]
fn only_complete_results_are_shared_by_pass_and_digest() {
    let tmp = tempfile::tempdir().unwrap();
    wf::add_unit(tmp.path(), "cache test", "", "test").unwrap();
    let pass = |name, key| request(tmp.path(), name, key);
    assert!(!publish(pass("heap", "v1"), b"partial", 20));
    assert!(publish(pass("heap", "v1"), b"\0result", 7));
    assert!(publish(pass("heap", "v2"), b"v2", 2));
    assert!(publish(pass("discovery", "v1"), b"other", 5));
    let hit = pass("heap", "v1").wait_with_output().unwrap();
    assert!(hit.status.success());
    assert_eq!(hit.stdout, b"H\0result");
}
