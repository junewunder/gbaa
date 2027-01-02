//! Keep only the recompiler's output in wf (`gbaa-read` keeps its own).
//! Cargo owns the compiled program and checks its runtime, toolchain and
//! flags on every use. A private staging directory keeps session edits and
//! Cargo.lock out of the published entry.

use crate::commands::{Done, Failed, Repo, code_of, failed};
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use wf::{Cache, Entry, Key};

fn error(e: impl std::fmt::Display) -> Failed {
    failed(1, format!("generated crate cache: {e}"))
}

const PROGRAM: &str = "gbaa-recompile";

struct Inputs<'a> {
    repo: &'a Repo,
    rom: &'a Path,
    flags: &'a [OsString],
}

impl Inputs<'_> {
    fn key(&self, cache: &Cache) -> Result<Key, Failed> {
        let repo = self.repo;
        let mut key = cache
            .key(PROGRAM)
            .map_err(error)?
            .file(repo.bin(PROGRAM))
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
        key.build().map_err(error)
    }

    fn generate(&self, out: &Path) -> Result<i32, Failed> {
        code_of(
            self.repo
                .capped("8G", self.repo.bin(PROGRAM))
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
                    return Ok(code);
                }
                // wf checks declared files again on commit. Also catch a
                // previously absent implicit input.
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
        install(&stage, &dest).map_err(error)?;
        eprintln!(
            "{} cache {} {:.3}s",
            key.name(),
            if hit { "hit" } else { "miss" },
            started.elapsed().as_secs_f64()
        );
        Ok(0)
    }
}

pub(crate) fn play(repo: &Repo, rom: &Path, out: &Path, name: &str) -> Done {
    let flags = ["--timing", "native", "--name", name].map(OsString::from);
    let code = Inputs {
        repo,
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
fn install(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    let lock = fs::File::open(dst)?;
    lock.lock()?;
    if fs::read_dir(dst)?.next().is_some()
        && !fs::read_to_string(dst.join("Cargo.toml"))
            .is_ok_and(|t| t.starts_with("# Generated by gbaa-recompile"))
    {
        return Err(std::io::Error::other(format!(
            "{} isn't a generated play crate",
            dst.display()
        )));
    }
    copy_changed(src, dst)?;
    // Match codegen::emit::Files::prune. In particular an old src/bin
    // can otherwise make Cargo build programs the new crate never wrote.
    for dir in ["src", "base", "parts", "modded"] {
        let old = dst.join(dir);
        if old.is_dir() && !old.is_symlink() {
            prune(&src.join(dir), &old)?;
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
        for path in ["target/release/gbaa-recompile", "game.gba"] {
            let full = repo.root.join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, path).unwrap();
        }
        fs::create_dir_all(repo.root.join("crates")).unwrap();
        (tmp, repo)
    }

    #[test]
    fn a_change_of_the_recompiler_or_the_rom_makes_a_new_key() {
        let (_tmp, repo) = fixture();
        let cache = Cache::open(&repo.state_dir).unwrap();
        let key = || {
            Inputs {
                repo: &repo,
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
        fs::write(repo.bin("gbaa-recompile"), "new recompiler").unwrap();
        let updated = key();
        assert_ne!(updated, original);
        fs::write(repo.root.join("game.gba"), "new ROM").unwrap();
        assert_ne!(key(), updated);
    }

    #[test]
    fn a_failed_recompile_leaves_no_entry() {
        let (_tmp, repo) = fixture();
        let tool = repo.bin("gbaa-recompile");
        fs::write(&tool, "#!/bin/sh\necho run >>calls\nexit 7\n").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        for _ in 0..2 {
            let ended = play(&repo, Path::new("game.gba"), Path::new("out/test"), "game");
            assert_eq!(ended.unwrap_err().code, 7);
        }
        assert_eq!(
            fs::read_to_string(repo.root.join("calls")).unwrap(),
            "run\nrun\n"
        );
    }

    #[test]
    fn concurrent_requests_generate_once_and_restore_edits_preserving_other_mtimes() {
        let (_tmp, repo) = fixture();
        let tool = repo.bin("gbaa-recompile");
        fs::write(
            &tool,
            r#"#!/bin/sh
set -eu
echo run >>calls
mkdir -p "$2/src"
echo '# Generated by gbaa-recompile' >"$2/Cargo.toml"
echo play >"$2/src/main.rs"
echo metrics >"$2/metrics.toml"
"#,
        )
        .unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        let run = |out: &str| {
            play(&repo, Path::new("game.gba"), Path::new(out), "game").unwrap();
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
        assert_eq!(fs::read_to_string(src).unwrap(), "play\n");
        assert!(!repo.root.join("out/one/src/stale.rs").exists());
        assert_eq!(fs::metadata(metrics).unwrap().modified().unwrap(), mtime);
        assert_eq!(
            fs::read_to_string(repo.root.join("calls")).unwrap(),
            "run\n"
        );
    }
}
