//! The pages of `gbaa --pages` with a real wf store: what is kept is found by
//! whoever asks for any of it, a page cut short isn't one, and who comes to a
//! page that is being written waits for it.
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};

fn key(n: u8) -> [u8; 32] {
    [n; 32]
}

fn ask(state: &Path, shelf: &str, how: &str, want: &[u8]) -> Child {
    let mut c = Command::new(env!("CARGO_BIN_EXE_gbaa"))
        .args(["--pages", shelf, how])
        .env("WF_GBAA_PASS_STATE", state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let to = c.stdin.as_mut().unwrap();
    to.write_all(&(want.len() as u64).to_le_bytes()).unwrap();
    want.iter().for_each(|&n| to.write_all(&key(n)).unwrap());
    c
}

/// What it has, and how that ends.
fn told(c: &mut Child) -> (Vec<(u8, String)>, char) {
    let out = c.stdout.as_mut().unwrap();
    let mut all = vec![];
    loop {
        let mut tag = [0];
        out.read_exact(&mut tag).unwrap();
        if tag != *b"+" {
            return (all, tag[0] as char);
        }
        let (mut k, mut n) = ([0; 32], [0; 8]);
        out.read_exact(&mut k).unwrap();
        out.read_exact(&mut n).unwrap();
        let mut v = vec![0; u64::from_le_bytes(n) as usize];
        out.read_exact(&mut v).unwrap();
        all.push((k[0], String::from_utf8(v).unwrap()));
    }
}

fn write(mut c: Child, page: &[(u8, &str)], short: bool) -> bool {
    let mut all = vec![];
    for (k, v) in page {
        all.extend(key(*k));
        all.extend((v.len() as u64).to_le_bytes());
        all.extend(v.as_bytes());
    }
    let mut to = c.stdin.take().unwrap();
    let n = all.len() as u64 + short as u64;
    to.write_all(&n.to_le_bytes()).unwrap();
    to.write_all(&all).unwrap();
    drop(to);
    c.wait().unwrap().success()
}

#[test]
fn pages_are_read_in_turn_and_written_by_one_at_a_time() {
    let tmp = tempfile::tempdir().unwrap();
    let at = tmp.path();
    wf::add_unit(at, "pages test", "", "test").unwrap();
    let ask = |how, want: &[u8]| ask(at, "verdicts/a", how, want);
    let one = |k: u8, v: &str| (k, v.to_string());

    let mut c = ask("now", &[1, 2]);
    assert_eq!(told(&mut c), (vec![], 'M'));
    assert!(!write(c, &[(1, "cut")], true));

    let mut first = ask("wait", &[1, 2]);
    assert_eq!(told(&mut first), (vec![], 'M'));
    // Someone who wants little goes without, and someone who wants much waits.
    assert_eq!(told(&mut ask("now", &[2])), (vec![], 'B'));
    let mut second = ask("wait", &[2, 3]);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(second.try_wait().unwrap(), None);
    assert!(write(first, &[(1, "one"), (2, "")], false));
    assert_eq!(told(&mut second), (vec![one(2, "")], 'M'));
    assert!(write(second, &[(3, "three")], false));

    let (mut all, end) = told(&mut ask("now", &[3, 1]));
    all.sort();
    assert_eq!((all, end), (vec![one(1, "one"), one(3, "three")], 'A'));
    // Another shelf has nothing of this one's.
    let mut other = self::ask(at, "verdicts/b", "now", &[1]);
    assert_eq!(told(&mut other), (vec![], 'M'));
    drop(other.stdin.take());
    assert!(!other.wait().unwrap().success());
}
