//! Cuts of a lifted crate made and put back without the lifter: the crate
//! holds every function as printed, so a cut is a function's block of
//! text (`codegen::native::cut` has the format), and building one is
//! putting the edited block in the original's place in a copy.
use codegen::{
    names::sha1_hex,
    native::{Holes, cut},
};
use std::{collections::BTreeMap, fs, path::Path};

/// Cut texts by function key, or a crate's replacements: (print, edit).
pub type Edits = Vec<(String, String)>;

fn at<T>(path: &Path, result: std::io::Result<T>) -> Result<T, String> {
    result.map_err(|e| format!("{}: {e}", path.display()))
}

/// Write a file unless it already says this: a new time on an unchanged
/// source makes cargo build the whole crate again, which takes minutes.
pub fn put(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(());
    }
    at(path, fs::write(path, bytes))
}

/// The function `name` in a module's text: its key and its whole block,
/// from the blank line before it to the one after.
fn block(module: &str, name: &str) -> Option<(u32, String)> {
    let head = format!("pub fn {name}(");
    let block = module
        .split("\n\n")
        .find(|b| b.lines().any(|l| l.starts_with(&head)))?;
    let entry = block.lines().find_map(|l| l.strip_prefix("pub fn x_"))?;
    let key = u32::from_str_radix(entry.get(..8)?, 16).ok()?;
    Some((key, block.trim_end_matches('\n').to_string() + "\n"))
}

/// Cut functions of the crate at `base` into the mod at `dir`. One that is
/// already cut is left as it is, edits and all. Says what it did.
pub fn cut(base: &Path, dir: &Path, names: &[String]) -> Result<String, String> {
    let old = cut::CutMod::load(dir)?.unwrap_or_default();
    let mut modules = Vec::new();
    for file in at(base, fs::read_dir(base.join("src")))? {
        let path = at(base, file)?.path();
        modules.push(at(&path, fs::read_to_string(&path))?);
    }
    let (mut texts, mut said) = (BTreeMap::new(), String::new());
    for name in names {
        let file = dir.join("src").join(format!("{name}.rs"));
        if old.funcs.values().any(|n| n == name) {
            said += &format!("{} was cut before: left as it is\n", file.display());
            continue;
        }
        let (key, text) = modules
            .iter()
            .find_map(|m| block(m, name))
            .ok_or_else(|| format!("no function {name} in {}/src", base.display()))?;
        texts.insert(key, text);
        said += &format!("{}\n", file.display());
    }
    if !texts.is_empty() {
        let rom = base.join("rom.gba");
        cut::cut(dir, &texts, &sha1_hex(&at(&rom, fs::read(&rom))?), "")?;
    }
    Ok(said)
}

/// The edits of the mod at `attempt`, checked to be cuts of the crate at
/// `base`.
pub fn read(base: &Path, attempt: &Path) -> Result<Edits, String> {
    let manifest = attempt.join("replace.toml");
    let holes = Holes::parse(&at(&manifest, fs::read_to_string(&manifest))?)?;
    let (cuts, orig) = cut::read_files(&manifest, &holes.cut_files)?;
    let rom = base.join("rom.gba");
    if cuts.is_empty() || holes.cut_rom != Some(sha1_hex(&at(&rom, fs::read(&rom))?)) {
        return Err("expected cuts of this ROM".into());
    }
    let mut edits = Vec::new();
    for (key, text) in cuts {
        let path = orig.get(&key).ok_or("cut needs orig/")?;
        let original = at(path, fs::read_to_string(path))?;
        let (_, body) = original.split_once("\n\n").ok_or("no cut header")?;
        if cut::with_head(body) != original || !body.contains(&format!("pub fn x_{key:08x}(")) {
            return Err(format!("invalid original cut {key:#x}"));
        }
        edits.push((body.to_string(), text));
    }
    Ok(edits)
}

/// Copy the crate at `base` to `dir` with the edits in place, and `each`
/// applied to every source, which it gets by file name. Cargo.toml is the
/// caller's to write.
pub fn copy(
    base: &Path,
    dir: &Path,
    mut edits: Edits,
    each: &dyn Fn(&str, String) -> Result<String, String>,
) -> Result<(), String> {
    at(dir, fs::create_dir_all(dir.join("src")))?;
    for file in ["rom.gba", "build.rs", "pcs.txt"] {
        let from = base.join(file);
        put(&dir.join(file), &at(&from, fs::read(&from))?)?;
    }
    for file in at(base, fs::read_dir(base.join("src")))? {
        let file = at(base, file)?;
        let mut src = at(&file.path(), fs::read_to_string(file.path()))?;
        edits.retain(|(body, text)| {
            if !src.contains(body) {
                return true;
            }
            src = src.replacen(body, text, 1);
            false
        });
        src = each(&file.file_name().to_string_lossy(), src)?;
        put(&dir.join("src").join(file.file_name()), src.as_bytes())?;
    }
    if !edits.is_empty() {
        return Err("original cut differs from supplied stock lift".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_goes_back_in_its_functions_place() {
        let root = std::env::temp_dir().join(format!("gbaa-cuts-{}", std::process::id()));
        let (base, dir, out) = (root.join("lift"), root.join("mod"), root.join("out"));
        fs::create_dir_all(base.join("src")).unwrap();
        for file in ["rom.gba", "build.rs", "pcs.txt", "src/main.rs"] {
            fs::write(base.join(file), "x").unwrap();
        }
        let module = "use crate::*;\n\n\
            pub fn x_08000101(g: &mut Game, s: Regs) -> u32 { One(g, s.r[13]) }\n\
            pub fn One(g: &mut Game, r13: u32) -> u32 {\n    return 1;\n}\n\n\
            pub fn x_08000201(g: &mut Game, s: Regs) -> u32 { OneMore(g, s.r[13]) }\n\
            pub fn OneMore(g: &mut Game, r13: u32) -> u32 {\n    return One(g, r13);\n}\n";
        fs::write(base.join("src/a.rs"), module).unwrap();
        let names = |n: &str| vec![n.to_string()];
        assert!(cut(&base, &dir, &names("On")).is_err());
        for name in ["OneMore", "One"] {
            cut(&base, &dir, &names(name)).unwrap();
            let file = dir.join(format!("src/{name}.rs"));
            let text = fs::read_to_string(&file).unwrap();
            fs::write(&file, text.replace("return ", "return 1 + ")).unwrap();
        }
        // A second cut must not lose the edit.
        cut(&base, &dir, &names("One")).unwrap();
        copy(&base, &out, read(&base, &dir).unwrap(), &|_, src| Ok(src)).unwrap();
        let built = fs::read_to_string(out.join("src/a.rs")).unwrap();
        assert!(built.contains("    return 1 + 1;\n"), "{built}");
        assert!(built.contains("    return 1 + One(g, r13);\n"), "{built}");
        // Another print of the function: the cut is not of this crate.
        fs::write(
            base.join("src/a.rs"),
            module.replace("return 1", "return 2"),
        )
        .unwrap();
        assert!(copy(&base, &out, read(&base, &dir).unwrap(), &|_, src| Ok(src)).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
