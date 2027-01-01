//! Keep only the generator's output in wf. Cargo owns the two compiled
//! programs and checks their runtime, toolchain and flags on every use.
//! A private staging directory keeps session edits, Cargo.lock, and the
//! first-stop additions to metrics and report out of the published entry.

use crate::commands::{Done, Failed, Repo, code_of, failed, run};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use wf::{Cache, Entry, Key};

fn error(e: impl std::fmt::Display) -> Failed {
    failed(1, format!("generated crate cache: {e}"))
}

#[derive(Clone, Copy, PartialEq)]
enum Generator {
    Lift,
    Play,
}

impl Generator {
    fn program(self) -> &'static str {
        match self {
            Self::Lift => "gbaa-lift",
            Self::Play => "gbaa-recompile",
        }
    }
}

/// Lifts with functions of the new lifter's.
const LIFT: &str = "scripts/lift";

/// Every top-level TOML of `dir`, if it is there, in filename order.
fn tomls(dir: &Path) -> Result<Vec<PathBuf>, Failed> {
    if !dir.try_exists().map_err(error)? {
        return Ok(Vec::new());
    }
    let mut files = fs::read_dir(dir)
        .map_err(error)?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(error)?;
    files.retain(|file| file.extension().is_some_and(|ext| ext == "toml"));
    files.sort();
    Ok(files)
}

struct Inputs<'a> {
    repo: &'a Repo,
    generator: Generator,
    rom: &'a Path,
    flags: &'a [OsString],
}

impl Inputs<'_> {
    fn key(&self, cache: &Cache) -> Result<Key, Failed> {
        let repo = self.repo;
        let mut key = cache
            .key(self.generator.program())
            .map_err(error)?
            .file(repo.bin(self.generator.program()))
            // Generated manifests contain absolute paths to the runtime crates.
            .sees(repo.root.join("crates").canonicalize().map_err(error)?)
            .file(repo.root.join(self.rom));
        for flag in self.flags {
            key = key.value("arg", flag.as_encoded_bytes());
        }
        // Experimental analysis switches can alter the generated code.
        for switch in [
            "GBAA_ARM_VALUES",
            "GBAA_BARE_NOTES",
            "GBAA_COLLAPSE",
            "GBAA_FNREF_HEAP",
            "GBAA_FNREF_LIVE",
            "GBAA_FNREF_OFF",
            "GBAA_FNREF_RAM",
            "GBAA_JOINS",
            "GBAA_PARAM_COPIES",
            "GBAA_UNREAD_COPIES",
        ] {
            if let Some(value) = std::env::var_os(switch) {
                key = key.value(switch, value.as_encoded_bytes());
            }
        }
        if self.generator == Generator::Lift {
            for [flag, value] in self.flags.as_chunks::<2>().0 {
                if flag != "--name" {
                    key = key.file(repo.root.join(value));
                }
                // The new lifter reads the facts beside its list.
                if flag == "--forms" {
                    let facts = repo.root.join(value).with_file_name("facts");
                    key = key.sees(&facts);
                    for file in tomls(&facts)? {
                        key = key.sees(&file).file(file);
                    }
                }
            }
            if self.forms() {
                let bin = repo.bin("gbaa-read");
                key = key.file(bin).file(repo.root.join(LIFT));
            }
            let bars = repo.root.join("crates/codegen/lift-check.toml");
            if bars.try_exists().map_err(error)? {
                key = key.file(bars);
            }
            // SourceMap::load also looks up a character table by ROM hash.
            // The table index is compiled into the lifter. Include all the
            // small external tables it can name, even for games without one.
            let index = repo.root.join("crates/codegen/text-tables.toml");
            let tables: toml::Table = fs::read_to_string(&index)
                .map_err(error)?
                .parse()
                .map_err(error)?;
            key = key.file(index);
            for game in tables
                .get("game")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
            {
                let table = game
                    .get("table")
                    .and_then(toml::Value::as_str)
                    .ok_or_else(|| error("missing text table path"))?;
                let path = repo.root.join(&repo.data).join(table);
                if path.try_exists().map_err(error)? {
                    key = key.sees(&path).file(path);
                }
            }
            // names::files_for reads every top-level TOML in filename order.
            // Hash each file separately so a symlink's target bytes count.
            for dir in [repo.data.join("names"), repo.root.join("names")] {
                let dir = repo.root.join(dir);
                key = key.sees(&dir);
                for map in tomls(&dir)? {
                    key = key.sees(&map).file(map);
                }
            }
        }
        key.build().map_err(error)
    }

    /// Whether some functions are the new lifter's.
    fn forms(&self) -> bool {
        self.flags.iter().any(|f| f == "--forms")
    }

    fn generate(&self, out: &Path) -> Result<i32, Failed> {
        let program = match self.forms() {
            true => self.repo.root.join(LIFT),
            false => self.repo.bin(self.generator.program()),
        };
        let cap = if self.generator == Generator::Lift {
            "16G"
        } else {
            "8G"
        };
        code_of(
            self.repo
                .capped(cap, program)
                .env(
                    "WF_GBAA_PASS_CACHE",
                    std::env::current_exe().map_err(error)?,
                )
                .env("WF_GBAA_PASS_STATE", &self.repo.state_dir)
                .arg(self.rom)
                .arg(out)
                .args(self.flags),
        )
    }

    fn cached(&self, out: &Path) -> Result<i32, Failed> {
        // A cached crate cannot reproduce trace output. The generator
        // can still reuse passes other than the one being inspected.
        if std::env::vars_os().any(|(k, _)| {
            k.to_str().is_some_and(|k| {
                k.starts_with("GBAA_")
                    && [
                        "_LOG", "_WHY", "_DEBUG", "_TRACE", "_WATCH", "_GAINS", "_CELL",
                    ]
                    .iter()
                    .any(|suffix| k.ends_with(suffix))
            })
        }) {
            return self.generate(out);
        }
        let started = std::time::Instant::now();
        let mut cache = Cache::open(&self.repo.state_dir).map_err(error)?;
        let key = self.key(&cache)?;
        let parent = self.repo.root.join("out");
        fs::create_dir_all(&parent).map_err(error)?;
        let tmp = tempfile::tempdir_in(parent).map_err(error)?;
        // The recompiler takes the package name from the last component.
        let stage = tmp.path().join(
            out.file_name()
                .ok_or_else(|| error("missing output name"))?,
        );
        let dest = self.repo.root.join(out);
        let hit = match cache.entry(&key).map_err(error)? {
            Entry::Hit(hit) => {
                hit.copy_to(&stage).map_err(error)?;
                true
            }
            Entry::Miss(writer) => {
                let code = self.generate(&stage)?;
                if code != 0 {
                    // Failed lifts also write a diagnostic crate. Preserve
                    // that contract without publishing a failed generation.
                    if !stage.join("Cargo.toml").is_file() {
                        return Err(failed(
                            code,
                            format!(
                                "{} exited {code} before writing a crate",
                                self.generator.program()
                            ),
                        ));
                    }
                    install(&stage, &dest, self.generator).map_err(error)?;
                    return Ok(code);
                }
                // wf checks declared files again on commit. Also catch a
                // new names file or a previously absent implicit input.
                if self
                    .key(&Cache::open(&self.repo.state_dir).map_err(error)?)?
                    .hex()
                    != key.hex()
                {
                    return Err(error("inputs changed during generation"));
                }
                writer.commit(&stage).map_err(error)?;
                false
            }
        };
        install(&stage, &dest, self.generator).map_err(error)?;
        eprintln!(
            "{} cache {} {:.3}s",
            key.name(),
            if hit { "hit" } else { "miss" },
            started.elapsed().as_secs_f64()
        );
        Ok(0)
    }
}

pub(crate) fn lift(repo: &Repo, rom: &Path, out: &Path, flags: &[OsString]) -> Result<i32, Failed> {
    let inputs = Inputs {
        repo,
        generator: Generator::Lift,
        rom,
        flags,
    };
    if inputs.forms() {
        run(&mut repo.cargo(&[
            "build",
            "-q",
            "--release",
            "-p",
            "lifter",
            "--bin",
            "gbaa-read",
        ]))?;
    }
    // Only the normal checks' flags are pure and exhaustively keyed here.
    // Custom runs can cut mods, inspect other files, or write no crate.
    let (pairs, rest) = flags.as_chunks::<2>();
    if !rest.is_empty()
        || pairs.iter().any(|p| {
            !matches!(
                p[0].to_str(),
                Some("--name" | "--holes" | "--helpers" | "--protos" | "--bars" | "--forms")
            )
        })
        || !pairs.iter().any(|p| p[0] == "--name")
        || out.file_name().is_none()
    {
        return inputs.generate(out);
    }
    inputs.cached(out)
}

pub(crate) fn play(repo: &Repo, rom: &Path, out: &Path, name: &str) -> Done {
    let flags = ["--timing", "native", "--name", name].map(OsString::from);
    let code = Inputs {
        repo,
        generator: Generator::Play,
        rom,
        flags: &flags,
    }
    .cached(out)?;
    if code == 0 {
        Ok(())
    } else {
        Err(failed(code, format!("gbaa-recompile exited {code}")))
    }
}

// Match the generators' write-if-changed behavior. wf copies to a clean
// directory, but replacing an unchanged src/ would force a full cargo build.
fn install(src: &Path, dst: &Path, generator: Generator) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    let lock = fs::File::open(dst)?;
    lock.lock()?;
    if generator == Generator::Play
        && fs::read_dir(dst)?.next().is_some()
        && !fs::read_to_string(dst.join("Cargo.toml"))
            .is_ok_and(|t| t.starts_with("# Generated by gbaa-recompile"))
    {
        return Err(std::io::Error::other(format!(
            "{} isn't a generated play crate",
            dst.display()
        )));
    }
    copy_changed(src, dst)?;
    if generator == Generator::Play {
        // Match codegen::emit::Files::prune. In particular an old src/bin
        // can otherwise make Cargo build programs the new crate never wrote.
        for dir in ["src", "base", "parts", "modded"] {
            let old = dst.join(dir);
            if old.is_dir() && !old.is_symlink() {
                prune(&src.join(dir), &old)?;
            }
        }
    }
    // The new lifter's functions, or none any more.
    if src.join("game/src").is_dir() {
        prune(&src.join("game/src"), &dst.join("game/src"))?;
    } else if generator == Generator::Lift && dst.join("game/standins.toml").is_file() {
        fs::remove_dir_all(dst.join("game"))?;
    }
    if generator == Generator::Lift && src.join("src").is_dir() {
        for entry in fs::read_dir(dst.join("src"))? {
            let entry = entry?;
            if entry.path().extension() == Some(OsStr::new("rs"))
                && !src.join("src").join(entry.file_name()).try_exists()?
            {
                fs::remove_file(entry.path())?;
            }
        }
    }
    Ok(())
}

fn prune(src: &Path, dst: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(dst)? {
        let entry = entry?;
        let current = src.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            prune(&current, &entry.path())?;
            if fs::read_dir(entry.path())?.next().is_none() {
                fs::remove_dir(entry.path())?;
            }
        } else if !current.try_exists()? {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn copy_changed(src: &Path, dst: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        if entry.file_name() == wf::COPIED_KEY_FILE {
            continue;
        }
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            if to.is_symlink() {
                return Err(std::io::Error::other(format!(
                    "{} is a symlink",
                    to.display()
                )));
            }
            fs::create_dir_all(&to)?;
            copy_changed(&entry.path(), &to)?;
        } else {
            let bytes = fs::read(entry.path())?;
            if !to.is_symlink() && fs::read(&to).is_ok_and(|old| old == bytes) {
                continue;
            }
            let tmp = tempfile::NamedTempFile::new_in(dst)?;
            fs::write(tmp.path(), bytes)?;
            tmp.persist(to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fixture() -> (tempfile::TempDir, Repo) {
        let tmp = tempfile::tempdir().unwrap();
        let mut repo = Repo::at(tmp.path());
        repo.data = tmp.path().join("data");
        repo.uncapped = true;
        wf::add_unit(&repo.state_dir, "cache test", "", "test").unwrap();
        for path in [
            "crates/codegen/lift-check.toml",
            "target/release/gbaa-lift",
            "target/release/gbaa-recompile",
            "game.gba",
            "mods/game/holes.toml",
            "mods/game/helpers.toml",
            "mods/game/protos.toml",
            "mods/game/bars.toml",
            "mods/game/forms.txt",
            "mods/game/facts/a.toml",
            "target/release/gbaa-read",
            "scripts/lift",
            "data/names/map.toml",
            "data/charmap.txt",
            "names/map.toml",
        ] {
            let full = repo.root.join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, path).unwrap();
        }
        fs::write(
            repo.root.join("crates/codegen/text-tables.toml"),
            "[[game]]\ntable = 'charmap.txt'",
        )
        .unwrap();
        (tmp, repo)
    }

    #[test]
    fn all_inputs_invalidate_a_lift() {
        let (_tmp, repo) = fixture();
        let cache = Cache::open(&repo.state_dir).unwrap();
        let key = |name: &str| {
            let mut flags = crate::commands::lift_files(&repo.root, "game", &[]);
            flags.extend(["--name".into(), name.into()]);
            Inputs {
                repo: &repo,
                generator: Generator::Lift,
                rom: Path::new("game.gba"),
                flags: &flags,
            }
            .key(&cache)
            .unwrap()
            .hex()
            .to_string()
        };
        let original = key("game");
        assert_ne!(key("another"), original);
        for path in [
            "crates/codegen/lift-check.toml",
            "target/release/gbaa-lift",
            "game.gba",
            "mods/game/holes.toml",
            "mods/game/helpers.toml",
            "mods/game/protos.toml",
            "mods/game/bars.toml",
            "mods/game/forms.txt",
            "mods/game/facts/a.toml",
            "target/release/gbaa-read",
            "scripts/lift",
            "data/names/map.toml",
            "data/charmap.txt",
            "names/map.toml",
        ] {
            let full = repo.root.join(path);
            fs::write(&full, "changed").unwrap();
            assert_ne!(key("game"), original, "{path}");
            fs::write(full, path).unwrap();
            assert_eq!(key("game"), original);
        }
        fs::remove_file(repo.root.join("mods/game/bars.toml")).unwrap();
        assert_ne!(key("game"), original);
        fs::write(repo.root.join("mods/game/bars.toml"), "mods/game/bars.toml").unwrap();
        fs::rename(
            repo.root.join("names/map.toml"),
            repo.root.join("names/other.toml"),
        )
        .unwrap();
        assert_ne!(key("game"), original);
    }

    #[test]
    fn play_tracks_the_generator_and_rom_but_not_lift_inputs() {
        let (_tmp, repo) = fixture();
        let cache = Cache::open(&repo.state_dir).unwrap();
        let key = || {
            Inputs {
                repo: &repo,
                generator: Generator::Play,
                rom: Path::new("game.gba"),
                flags: &[
                    "--timing".into(),
                    "native".into(),
                    "--name".into(),
                    "game-play".into(),
                ],
            }
            .key(&cache)
            .unwrap()
            .hex()
            .to_owned()
        };
        let original = key();
        fs::write(repo.bin("gbaa-lift"), "new lifter").unwrap();
        fs::write(repo.root.join("mods/game/holes.toml"), "new holes").unwrap();
        assert_eq!(key(), original);
        fs::write(repo.bin("gbaa-recompile"), "new recompiler").unwrap();
        let updated = key();
        assert_ne!(updated, original);
        fs::write(repo.root.join("game.gba"), "new ROM").unwrap();
        assert_ne!(key(), updated);
    }

    #[test]
    fn a_lift_in_todays_form_alone_takes_the_new_ones_away() {
        let tmp = tempfile::tempdir().unwrap();
        let put = |at: &str| {
            let at = tmp.path().join(at);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, "").unwrap();
        };
        let [new, old, dst] = ["new", "old", "dst"].map(|d| tmp.path().join(d));
        for at in [
            "new/src/bridge.rs",
            "new/game/standins.toml",
            "new/game/src/a.rs",
            "old/src/main.rs",
        ] {
            put(at);
        }
        install(&new, &dst, Generator::Lift).unwrap();
        assert!(dst.join("game/src/a.rs").is_file());
        install(&old, &dst, Generator::Lift).unwrap();
        assert!(!dst.join("game").exists() && !dst.join("src/bridge.rs").exists());
        // One that isn't ours stays.
        put("dst/game/mine");
        install(&old, &dst, Generator::Lift).unwrap();
        assert!(dst.join("game/mine").is_file());
    }

    #[test]
    fn failed_lifts_leave_diagnostics_but_no_entry() {
        let (_tmp, repo) = fixture();
        let tool = repo.bin("gbaa-lift");
        fs::write(
            &tool,
            r#"#!/bin/sh
set -eu
mkdir -p "$2"
echo run >>calls
echo crate >"$2/Cargo.toml"
echo failure >"$2/report.txt"
exit 7
"#,
        )
        .unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..2 {
            let code = lift(
                &repo,
                Path::new("game.gba"),
                Path::new("out/test"),
                &["--name".into(), "game".into()],
            )
            .unwrap();
            assert_eq!(code, 7);
        }
        assert_eq!(
            fs::read_to_string(repo.root.join("calls")).unwrap(),
            "run\nrun\n"
        );
        assert_eq!(
            fs::read_to_string(repo.root.join("out/test/report.txt")).unwrap(),
            "failure\n"
        );
    }

    #[test]
    fn concurrent_requests_generate_once_and_restore_edits_preserving_other_mtimes() {
        let (_tmp, repo) = fixture();
        let tool = repo.bin("gbaa-lift");
        fs::write(
            &tool,
            r#"#!/bin/sh
set -eu
echo run >>calls
mkdir -p "$2/src"
echo lift >"$2/src/main.rs"
echo metrics >"$2/metrics.toml"
"#,
        )
        .unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        let run = |out: &str| {
            let code = lift(
                &repo,
                Path::new("game.gba"),
                Path::new(out),
                &["--name".into(), "game".into()],
            )
            .unwrap();
            assert_eq!(code, 0);
        };
        std::thread::scope(|scope| {
            scope.spawn(|| run("out/one"));
            scope.spawn(|| run("out/two"));
        });
        let src = repo.root.join("out/one/src/main.rs");
        let metrics = repo.root.join("out/one/metrics.toml");
        let mtime = fs::metadata(&metrics).unwrap().modified().unwrap();
        fs::write(&src, "edited").unwrap();
        fs::write(src.with_file_name("stale.rs"), "stale").unwrap();
        run("out/one");
        assert_eq!(fs::read_to_string(src).unwrap(), "lift\n");
        assert!(!repo.root.join("out/one/src/stale.rs").exists());
        assert_eq!(fs::metadata(metrics).unwrap().modified().unwrap(), mtime);
        assert_eq!(
            fs::read_to_string(repo.root.join("calls")).unwrap(),
            "run\n"
        );
    }
}
