//! What a benchmark session sees: a folder with one side's source, and a
//! box (bubblewrap) holding that folder, the system's programs and the
//! side's toolchain. Nothing else of this machine is in it: not the home
//! folder, this repo or the mods, nor the other side. It has no network but
//! a way to the model's API, which [`serve`] keeps to that one host.
use super::build::{self, Failed};
use crate::book::data;
use play::cuts::{self, put};
use serde::{Deserialize, Serialize};
use std::{
    env, fs, io,
    io::{Read, Write},
    net::{Shutdown, TcpStream},
    os::unix::fs::PermissionsExt,
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process::Command,
    thread,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Lift,
    C,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Lift => "lift",
            Side::C => "c",
        }
    }

    /// GB its box may take. Rebuilding the lift after a cut peaks at 9; it
    /// was killed at 7.
    pub fn gb(self) -> u64 {
        match self {
            Side::Lift => 12,
            Side::C => 4,
        }
    }

    /// The side whose folder `work` is.
    fn of(work: &Path) -> Side {
        match work.join("lift").exists() {
            true => Side::Lift,
            false => Side::C,
        }
    }

    pub fn named(name: &str) -> Result<Side, String> {
        match name {
            "lift" => Ok(Side::Lift),
            "c" => Ok(Side::C),
            _ => Err(format!("a side is lift or c, not {name:?}")),
        }
    }
}

/// The one host a box reaches.
const API: &str = "api.anthropic.com:443";
/// The crates of ours a lifted crate runs on; its host is a stand-in.
const LIBRARY: [&str; 2] = ["armv4t", "runtime"];

fn done(cmd: &mut Command) -> Result<(), String> {
    match cmd.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{cmd:?}: {status}")),
        Err(e) => Err(format!("{cmd:?}: {e}")),
    }
}

fn at<T>(path: &Path, result: io::Result<T>) -> Result<T, String> {
    result.map_err(|e| format!("{}: {e}", path.display()))
}

/// Copy a folder with its times, sharing the blocks where the disk can.
pub fn copy(from: &Path, to: &Path) -> Result<(), String> {
    done(
        Command::new("cp")
            .args(["-a", "--reflink=auto"])
            .arg(from)
            .arg(to),
    )
}

fn script(path: &Path, text: &str) -> Result<(), String> {
    put(path, text.as_bytes())?;
    at(
        path,
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)),
    )
}

/// Our crates take their version and edition from this repo's workspace,
/// which the folder doesn't have.
fn alone(cargo: &str) -> String {
    cargo
        .replace("version.workspace = true", "version = \"0.1.0\"")
        .replace("edition.workspace = true", "edition = \"2024\"")
}

/// The lift's Cargo.toml with the folder's own library, and a profile that
/// builds as quickly as the check's.
fn lift_manifest(cargo: &str) -> Result<String, String> {
    let name = build::crate_name(cargo)?;
    let kind = name
        .strip_prefix("gbaa-native-")
        .ok_or("not a lift's crate")?;
    let mut out = String::new();
    for line in cargo.lines() {
        match line.split_once(" = { path = \"") {
            Some((library, _)) => {
                out += &format!("{library} = {{ path = \"/work/lib/{library}\" }}")
            }
            None => out += line,
        }
        out.push('\n');
    }
    Ok(build::profiled(&out, kind))
}

/// Make the folder of `side` at `dir`, all but the task: `lift` is the
/// stock lift. Builds it once in its box, so that a session's first build
/// takes as long as its later ones.
pub fn folder(side: Side, dir: &Path, lift: &Path, io: &Path) -> Result<(), Failed> {
    at(dir, fs::create_dir_all(dir))?;
    script(&dir.join("build"), "#!/bin/sh\nexec /opt/solver/build\n")?;
    match side {
        Side::Lift => {
            put(&dir.join("README.md"), include_bytes!("solver/lift.md"))?;
            let cut = "#!/bin/sh\ncd /work && exec /opt/solver/gbaa-mod cut \"$@\"\n";
            script(&dir.join("cut"), cut)?;
            let to = dir.join("lift");
            cuts::copy(lift, &to, Vec::new(), &|main| Ok(main.into()))?;
            let manifest = lift.join("Cargo.toml");
            let manifest = lift_manifest(&at(&manifest, fs::read_to_string(&manifest))?)?;
            put(&to.join("Cargo.toml"), manifest.as_bytes())?;
            let lock = Path::new("Cargo.lock");
            put(&to.join("Cargo.lock"), &at(lock, fs::read(lock))?)?;
            let library = dir.join("lib");
            at(
                &library,
                fs::create_dir_all(library.join("native-host/src")),
            )?;
            for name in LIBRARY {
                copy(&Path::new("crates").join(name), &library)?;
                let path = library.join(name).join("Cargo.toml");
                put(
                    &path,
                    alone(&at(&path, fs::read_to_string(&path))?).as_bytes(),
                )?;
            }
            let host = "[package]\nname = \"native-host\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
                        [dependencies]\nruntime = { path = \"../runtime\" }\n";
            put(&library.join("native-host/Cargo.toml"), host.as_bytes())?;
            let source = include_bytes!("solver/native_host.rs");
            put(&library.join("native-host/src/lib.rs"), source)?;
        }
        Side::C => {
            put(&dir.join("README.md"), include_bytes!("solver/c.md"))?;
            // Neither its history nor the other compiler's build.
            done(
                Command::new("rsync")
                    .args(["-a", "--exclude=/.git*", "--exclude=/pokeemerald_modern.*"])
                    .arg("--exclude=/build/modern")
                    .arg(data("src/pokeemerald").join("."))
                    .arg(dir.join("pokeemerald")),
            )?;
        }
    }
    room(side)?;
    let status = boxed(dir, io, &[], &["/work/build".into()])?
        .status()
        .map_err(|e| format!("bwrap: {e}"))?;
    if !status.success() {
        return Err(format!("the {} side doesn't build unedited: {status}", side.name()).into());
    }
    Ok(())
}

/// A program built beside this one.
fn sibling(name: &str) -> Result<PathBuf, String> {
    let path = env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name(name);
    if !path.exists() {
        return Err(format!("no {}: build all of `-p play`", path.display()));
    }
    Ok(path)
}

/// Whether there is memory for one more box now.
pub fn room(side: Side) -> Result<(), Failed> {
    let (available, need) = (build::available_mb()? / 1024, side.gb() + 3);
    if available < need {
        let why = format!("only {available} GB available, need {need} GB; try again later");
        return Err(Failed::could_not_run(why));
    }
    Ok(())
}

/// The box around `cmd`, with `work` as /work. `io` is a folder outside it
/// for the build log and the way out, and `also` more to show it, read-only.
pub fn boxed(
    work: &Path,
    io: &Path,
    also: &[(PathBuf, &str)],
    cmd: &[String],
) -> Result<Command, Failed> {
    at(io, fs::create_dir_all(io))?;
    let side = Side::of(work);
    let mut out = Command::new("systemd-run");
    // Nothing of this environment goes in, but what systemd-run needs and
    // bwrap then drops.
    out.env_clear().env("PATH", "/usr/bin");
    const OURS: [&str; 2] = ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"];
    out.envs(
        OURS.iter()
            .filter_map(|name| Some((name, env::var_os(name)?))),
    );
    out.args(["--user", "--scope", "-q", "-p", "MemorySwapMax=0", "-p"])
        .arg(format!("MemoryMax={}G", side.gb()))
        .args([
            "bwrap",
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
        ])
        .args(["--ro-bind", "/usr", "/usr", "--tmpfs", "/usr/local"])
        .args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"])
        .args(["--dir", "/home/solver", "--hostname", "solver"]);
    for name in ["bin", "sbin", "lib", "lib64"] {
        out.args(["--symlink", &format!("usr/{name}"), &format!("/{name}")]);
    }
    for name in [
        "alternatives",
        "crypto-policies",
        "ld.so.cache",
        "pki",
        "ssl",
    ] {
        let path = format!("/etc/{name}");
        out.args(["--ro-bind-try", &path, &path]);
    }
    // Files made for it. The account has no name of ours.
    let id = fs::metadata(io).map_err(|e| e.to_string())?;
    let (uid, gid) = {
        use std::os::unix::fs::MetadataExt;
        (id.uid(), id.gid())
    };
    let passwd = format!("solver:x:{uid}:{gid}::/home/solver:/bin/bash\n");
    put(&io.join("passwd"), passwd.as_bytes())?;
    script(&io.join("build"), include_str!("solver/build.sh"))?;
    let log = io.join("builds.log");
    at(&log, fs::File::create(&log))?;
    let mut bind = |how: &str, from: &Path, to: &str| -> Result<(), String> {
        // bwrap follows no link of ours, and wants a whole path.
        out.arg(how).arg(at(from, from.canonicalize())?).arg(to);
        Ok(())
    };
    bind("--ro-bind", &io.join("passwd"), "/etc/passwd")?;
    bind("--ro-bind", &io.join("build"), "/opt/solver/build")?;
    bind("--bind", &log, "/opt/solver/builds.log")?;
    bind(
        "--ro-bind",
        &sibling("gbaa-solver-relay")?,
        "/opt/solver/relay",
    )?;
    // The machine's build slots (scripts/build-lock).
    let slots = env::var("GBAA_BUILD_SLOTS")
        .ok()
        .and_then(|n| n.parse().ok());
    for i in 1..=slots.unwrap_or(3) {
        let lock = match i {
            1 => String::from("/tmp/gbaa-build.lock"),
            i => format!("/tmp/gbaa-build.lock.{i}"),
        };
        let lock = Path::new(&lock);
        at(
            lock,
            fs::File::options().create(true).append(true).open(lock),
        )?;
        bind("--bind", lock, &format!("/opt/solver/lock.{i}"))?;
    }
    bind("--bind", work, "/work")?;
    if side == Side::Lift {
        bind("--ro-bind", &work.join("lift"), "/work/lift")?;
        bind("--ro-bind", &work.join("lib"), "/work/lib")?;
        bind("--ro-bind", &sibling("gbaa-mod")?, "/opt/solver/gbaa-mod")?;
        let rust = Command::new("rustc")
            .env("RUSTUP_AUTO_INSTALL", "0")
            .args(["--print", "sysroot"])
            .output();
        let rust = rust.map_err(|e| format!("rustc: {e}"))?.stdout;
        let rust = String::from_utf8_lossy(&rust);
        bind("--ro-bind", Path::new(rust.trim()), "/opt/rust")?;
        let cargo = env::var_os("CARGO_HOME").map(PathBuf::from);
        let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
        let crates = cargo.unwrap_or(home.join(".cargo")).join("registry");
        bind("--ro-bind", &crates, "/home/solver/.cargo/registry")?;
    }
    if side == Side::C {
        let arm = data("toolchains/arm-gnu-toolchain-15.2.rel1-x86_64-arm-none-eabi");
        bind("--ro-bind", &arm, "/opt/arm")?;
    }
    for (from, to) in also {
        bind("--ro-bind", from, to)?;
    }
    let socket = io.join("api.sock");
    let _ = fs::remove_file(&socket);
    let listener = at(&socket, UnixListener::bind(&socket))?;
    let refused = io.join("refused.log");
    thread::spawn(move || serve(&listener, API, &refused));
    bind("--bind", &socket, "/opt/solver/api.sock")?;
    for name in OURS {
        out.args(["--unsetenv", name]);
    }
    for (name, value) in [
        ("HOME", "/home/solver"),
        ("USER", "solver"),
        ("LANG", "C.UTF-8"),
        ("SHELL", "/bin/bash"),
        ("PATH", "/usr/bin"),
        ("HTTPS_PROXY", "http://127.0.0.1:3128"),
    ] {
        out.args(["--setenv", name, value]);
    }
    out.args([
        "--chdir",
        "/work",
        "/opt/solver/relay",
        "/opt/solver/api.sock",
    ])
    .args(cmd);
    Ok(out)
}

/// The outside end of a box's one way out: an HTTPS proxy that connects to
/// `host` and nothing else. It writes the first line of what it refuses to
/// `refused`.
fn serve(listener: &UnixListener, host: &'static str, refused: &Path) {
    for inside in listener.incoming().flatten() {
        let refused = refused.to_path_buf();
        thread::spawn(move || {
            let _ = connect(&inside, host, &refused);
        });
    }
}

fn connect(mut inside: &UnixStream, host: &str, refused: &Path) -> io::Result<()> {
    let (mut head, mut byte) = (Vec::new(), [0]);
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 8192 || inside.read(&mut byte)? == 0 {
            return Ok(());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head);
    let first = head.lines().next().unwrap_or_default();
    if !first.starts_with(&format!("CONNECT {host} ")) {
        let mut log = fs::File::options()
            .create(true)
            .append(true)
            .open(refused)?;
        writeln!(log, "{first}")?;
        return inside.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
    }
    let outside = TcpStream::connect(host)?;
    inside.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?;
    let (from, to) = (outside.try_clone()?, inside.try_clone()?);
    thread::spawn(move || {
        let _ = io::copy(&mut &from, &mut &to);
        let _ = to.shutdown(Shutdown::Write);
    });
    io::copy(&mut inside, &mut &outside)?;
    outside.shutdown(Shutdown::Write)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lifts_manifest_names_only_the_folders_library() {
        let made = lift_manifest(
            "name = \"gbaa-native-emerald\"\n[dependencies]\n\
             runtime = { path = \"/home/someone/gbaa/crates/runtime\" }\ncorosensei = \"0.3.4\"\n",
        )
        .unwrap();
        assert!(made.contains("runtime = { path = \"/work/lib/runtime\" }\ncorosensei"));
        assert!(!made.contains("/home"), "{made}");
        assert!(made.contains("[profile.release.package.gbaa-native-emerald]"));
    }

    #[test]
    fn the_way_out_goes_to_one_host() {
        let dir = env::temp_dir().join(format!("gbaa-way-out-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // Stands for the API: says one line to whoever connects.
        let api = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host: &'static str = api.local_addr().unwrap().to_string().leak();
        thread::spawn(move || {
            for mut stream in api.incoming().flatten() {
                let _ = stream.write_all(b"hello");
            }
        });
        let (socket, refused) = (dir.join("s"), dir.join("refused.log"));
        let listener = UnixListener::bind(&socket).unwrap();
        let log = refused.clone();
        thread::spawn(move || serve(&listener, host, &log));
        let ask = |line: &str| {
            let mut stream = UnixStream::connect(&socket).unwrap();
            stream
                .write_all(format!("{line}\r\n\r\n").as_bytes())
                .unwrap();
            stream.shutdown(Shutdown::Write).unwrap();
            let mut said = String::new();
            stream.read_to_string(&mut said).unwrap();
            said
        };
        let said = ask(&format!("CONNECT {host} HTTP/1.1"));
        assert!(said.contains(" 200 ") && said.ends_with("hello"), "{said}");
        for line in [
            "CONNECT example.com:443 HTTP/1.1".to_string(),
            format!("CONNECT {host}.example.com HTTP/1.1"),
            format!("GET http://{host}/ HTTP/1.1"),
        ] {
            assert!(ask(&line).contains(" 403 "), "{line}");
        }
        assert_eq!(fs::read_to_string(refused).unwrap().lines().count(), 3);
        fs::remove_dir_all(dir).unwrap();
    }
}
