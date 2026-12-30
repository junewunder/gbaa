//! A unit's half in the private mods repo: a work tree of its own at `mods`
//! in the lane, on a branch named as the unit's public one, made one commit
//! on the mods repo's main and pushed there once the public half has landed.
//!
//! The tree lies inside the lane's (git ignores `/mods`), so a sandboxed
//! session can write in it. Its git folder stays in the main checkout's
//! `mods/.git`, so the harness commits, never the session.
//!
//! Nothing here may end up on the public repo: what [`Half::Stuck`] and the
//! errors say can name private files, so it goes to a session or to the
//! lane's log.

use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde::{Deserialize, Serialize};
use wf::Check;

pub const MODS: &str = "mods";
const MAIN: &str = "refs/remotes/origin/main";
/// Which commit a conflicting half was before the harness put it on main.
const BEFORE_CONFLICT: &str = "refs/gbaa/before-conflict/";
/// Halves whose public half has landed and which could not follow it.
const OWED: &str = "refs/gbaa/owed/";
const PUSH_TRIES: u32 = 5;

/// What a unit holds in the mods repo, once its session is done.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "half", rename_all = "snake_case")]
pub enum Half {
    /// Nothing, or `mods` is the main checkout's.
    Unchanged,
    /// One commit, `head`, on the mods repo's main at `base`. `tree` names
    /// its files.
    Ready {
        base: String,
        head: String,
        tree: String,
    },
    /// The session has something to put right first.
    Stuck { why: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "landed", rename_all = "snake_case")]
pub enum Landing {
    Nothing,
    Pushed { commit: String },
    Failed { why: String },
}

fn output(dir: &Path, args: &[&str]) -> Result<Output, String> {
    let mut command = Command::new("git");
    // A hook or a session may have pointed git at the public repo.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_PREFIX",
    ] {
        command.env_remove(name);
    }
    command
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .output()
        .map_err(|error| format!("git {}: {error}", args.join(" ")))
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = output(dir, args)?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if out.status.success() {
        return Ok(stdout);
    }
    Err(format!(
        "git {} in {} failed ({}): {stdout}\n{}",
        args.join(" "),
        dir.display(),
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    ))
}

/// A git command that answers yes with 0 and no with 1.
fn asks(dir: &Path, args: &[&str]) -> Result<bool, String> {
    let out = output(dir, args)?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!(
            "git {} in {} failed ({}): {}",
            args.join(" "),
            dir.display(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

fn is_in(dir: &Path, commit: &str, of: &str) -> Result<bool, String> {
    asks(dir, &["merge-base", "--is-ancestor", commit, of])
}

fn has_ref(dir: &Path, name: &str) -> Result<bool, String> {
    asks(dir, &["show-ref", "--verify", "--quiet", name])
}

/// The branch a tree is on, or none when it is detached.
fn branch_of(dir: &Path) -> Option<String> {
    git(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok()
}

/// Lanes share one mods repo: two fetches at once fail on each other's locks.
fn hold(dir: &Path) -> Result<File, String> {
    let common = common_dir(dir)?;
    let path = common.join("gbaa-units.lock");
    let file = File::create(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    file.lock()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(file)
}

fn common_dir(dir: &Path) -> Result<PathBuf, String> {
    git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map(PathBuf::from)
}

fn fetch(dir: &Path) -> Result<(), String> {
    git(dir, &["fetch", "--quiet", "origin"]).map(drop)
}

/// The unit's own work tree of the mods repo, or none when `mods` is a link
/// to the main checkout's (a detached tree, a unit begun before this).
pub fn own_tree(tree: &Path) -> Option<PathBuf> {
    let mods = tree.join(MODS);
    let own = mods
        .symlink_metadata()
        .is_ok_and(|found| found.file_type().is_dir())
        && mods.join(".git").is_file();
    own.then_some(mods)
}

/// Gives a unit's lane its own work tree of the mods repo, on a branch named
/// as the lane's. False when the lane should link to the main checkout's
/// instead: a tree on no branch measures and lands nothing.
pub fn give_own_tree(checkout: &Path, tree: &Path) -> Result<bool, String> {
    let main = checkout.join(MODS);
    if own_tree(tree).is_some() {
        return Ok(true);
    }
    if !main.join(".git").exists() || tree.join(MODS).symlink_metadata().is_ok() {
        return Ok(false);
    }
    let Some(branch) = branch_of(tree) else {
        return Ok(false);
    };
    let _held = hold(&main)?;
    // A unit that never touches mods/ must not wait for its remote: landing
    // fetches again and fails if it cannot.
    if let Err(why) = fetch(&main) {
        if !has_ref(&main, MAIN)? {
            return Err(why);
        }
        eprintln!("gbaa: the mods repo's main is as last fetched: {why}");
    }
    git(&main, &["worktree", "prune"])?;
    let to = tree.join(MODS);
    let to = to.to_string_lossy();
    if has_ref(&main, &format!("refs/heads/{branch}"))? {
        // An earlier attempt's tree that was kept still holds the branch.
        if let Some(old) = tree_on(&main, &branch)? {
            let lanes = old.parent().and_then(Path::parent).map(Path::to_owned);
            if lanes != tree.parent().and_then(|dir| dir.canonicalize().ok()) {
                return Err(format!(
                    "the mods repo's branch {branch} is checked out at {}, which is no lane's",
                    old.display()
                ));
            }
            save(&old, &format!("Work left on {branch}"))?;
            git(
                &main,
                &["worktree", "remove", "--force", &old.to_string_lossy()],
            )?;
        }
        git(&main, &["worktree", "add", "--quiet", &to, &branch])?;
    } else {
        git(
            &main,
            &[
                "worktree",
                "add",
                "--quiet",
                "--no-track",
                "-b",
                &branch,
                &to,
                MAIN,
            ],
        )?;
    }
    Ok(true)
}

fn tree_on(main: &Path, branch: &str) -> Result<Option<PathBuf>, String> {
    let listed = git(main, &["worktree", "list", "--porcelain"])?;
    let on = format!("branch refs/heads/{branch}");
    let mut at = None;
    for line in listed.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            at = Some(PathBuf::from(path));
        } else if line == on {
            return Ok(at);
        }
    }
    Ok(None)
}

/// Commits what lies in the mods tree on its branch, so that no edit goes
/// with the lane's tree when wf removes it.
pub fn save(mods: &Path, title: &str) -> Result<(), String> {
    if branch_of(mods).is_none() {
        return Err(String::from(
            "mods/ is on no branch (a rebase under way, or a detached HEAD). Finish or abort it and go back to the unit's branch",
        ));
    }
    git(mods, &["add", "--all"])?;
    if !git(mods, &["status", "--porcelain"])?.is_empty() {
        git(mods, &["commit", "--quiet", "--message", title])?;
    }
    Ok(())
}

/// [`save`] for a lane's tree whose session is not done, and whether `said`
/// repeats what the unit holds there. False if it has no mods tree.
pub fn save_and_screen(tree: &Path, title: &str, said: &str) -> Result<bool, String> {
    let Some(mods) = own_tree(tree) else {
        return Ok(false);
    };
    save(&mods, title)?;
    let start = git(&mods, &["merge-base", "HEAD", MAIN])?;
    Ok(Screen::of(tree, &start, "HEAD")?.finds(said))
}

/// Commits the unit's edits and puts them, as one commit, on the mods repo's
/// main as it now is. On a conflict the tree is left on main with the
/// conflict markers in its files, for a session to resolve: it can edit them
/// where it could not run a rebase.
pub fn ready(tree: &Path, title: &str) -> Result<Half, String> {
    let Some(mods) = own_tree(tree) else {
        return Ok(Half::Unchanged);
    };
    if let Err(why) = save(&mods, title) {
        return Ok(Half::Stuck { why });
    }
    let _held = hold(&mods)?;
    onto_main(&mods, title)
}

/// [`ready`] again just before the public half lands, and whether the mods
/// repo takes a push from here. What the checks left in the tree is not the
/// session's work and was not reviewed, so tracked files go back.
pub fn ready_to_land(tree: &Path, title: &str) -> Result<Half, String> {
    let Some(mods) = own_tree(tree) else {
        return Ok(Half::Unchanged);
    };
    git(&mods, &["reset", "--quiet", "--hard"])?;
    let _held = hold(&mods)?;
    let half = onto_main(&mods, title)?;
    if matches!(half, Half::Ready { .. }) {
        git(
            &mods,
            &[
                "push",
                "--quiet",
                "--dry-run",
                "origin",
                "HEAD:refs/heads/main",
            ],
        )?;
    }
    Ok(half)
}

fn onto_main(mods: &Path, title: &str) -> Result<Half, String> {
    let start = git(mods, &["merge-base", "HEAD", MAIN])?;
    if asks(mods, &["diff", "--quiet", &start, "HEAD"])? {
        // Work that a later round reverted: its commits would still be pushed.
        git(mods, &["reset", "--quiet", "--soft", &start])?;
        return Ok(Half::Unchanged);
    }
    if let Some(why) = markers_left(mods, &start)? {
        return Ok(Half::Stuck { why });
    }
    fetch(mods)?;
    let start = git(mods, &["merge-base", "HEAD", MAIN])?;
    if git(mods, &["rev-list", "--count", &format!("{start}..HEAD")])? != "1" {
        git(mods, &["reset", "--quiet", "--soft", &start])?;
        git(mods, &["commit", "--quiet", "--message", title])?;
    }
    if !is_in(mods, MAIN, "HEAD")? && git(mods, &["rebase", "--quiet", MAIN]).is_err() {
        return conflicted(mods);
    }
    if asks(mods, &["diff", "--quiet", MAIN, "HEAD"])? {
        git(mods, &["reset", "--quiet", "--soft", MAIN])?;
        return Ok(Half::Unchanged);
    }
    Ok(Half::Ready {
        base: git(mods, &["rev-parse", MAIN])?,
        head: git(mods, &["rev-parse", "HEAD"])?,
        tree: git(mods, &["rev-parse", "HEAD^{tree}"])?,
    })
}

/// Files in which the unit's change adds a conflict's outer markers. Not
/// `git diff --check`, which takes a heading underlined with ======= for one.
fn markers_left(mods: &Path, start: &str) -> Result<Option<String>, String> {
    let diff = git(
        mods,
        &["diff", "--no-ext-diff", "--no-color", start, "HEAD"],
    )?;
    let mut file = "";
    let mut left = Vec::new();
    for line in diff.lines() {
        if let Some(name) = line.strip_prefix("+++ ") {
            file = name;
        } else if (line.starts_with("+<<<<<<< ") || line.starts_with("+>>>>>>> "))
            && left.last() != Some(&file)
        {
            left.push(file);
        }
    }
    Ok((!left.is_empty()).then(|| {
        format!(
            "files in mods/ still hold conflict markers. Resolve them:\n{}",
            left.join("\n")
        )
    }))
}

fn conflicted(mods: &Path) -> Result<Half, String> {
    git(mods, &["rebase", "--abort"])?;
    let branch = branch_of(mods).ok_or("mods/ is on no branch after a rebase was aborted")?;
    let work = git(mods, &["rev-parse", "HEAD"])?;
    git(
        mods,
        &["update-ref", &format!("{BEFORE_CONFLICT}{branch}"), &work],
    )?;
    git(mods, &["reset", "--quiet", "--hard", MAIN])?;
    let picked = output(mods, &["cherry-pick", "--no-commit", &work])?;
    let files = git(mods, &["diff", "--name-only", "--diff-filter=U"])?;
    if files.is_empty() {
        return Err(format!(
            "{work} neither rebases onto the mods repo's main nor conflicts with it: {}",
            String::from_utf8_lossy(&picked.stderr).trim()
        ));
    }
    Ok(Half::Stuck {
        why: format!(
            "the work in mods/ conflicts with the mods repo's main. mods/ now holds main with this unit's work ({work}) applied and conflict markers left in these files. Edit each one, keep what both sides meant, and leave the commit to the harness:\n{files}"
        ),
    })
}

/// The unit's change to the mods repo, for the reviewer.
pub fn diff(tree: &Path, base: &str, head: &str) -> Result<String, String> {
    let Some(mods) = own_tree(tree) else {
        return Ok(String::new());
    };
    git(&mods, &["diff", "--no-ext-diff", "--no-color", base, head])
}

/// Pushes the unit's commit to the mods repo's main, rebasing it if main has
/// moved. A second call finds it there and pushes nothing. The caller has
/// seen the public half land, so a failure is recorded as owed.
pub fn land(tree: &Path) -> Landing {
    match own_tree(tree) {
        Some(mods) => land_at(&mods),
        None => Landing::Nothing,
    }
}

fn land_at(mods: &Path) -> Landing {
    let branch = branch_of(mods);
    match push(mods) {
        Ok(pushed) => {
            if let Some(branch) = &branch
                && let Err(why) = forget(mods, branch)
            {
                eprintln!("gbaa: {branch} stays in the mods repo after its landing: {why}");
            }
            let Some(commit) = pushed else {
                return Landing::Nothing;
            };
            match follow(mods) {
                Ok(None) => {}
                Ok(Some(why)) | Err(why) => {
                    eprintln!("gbaa: the main checkout's mods/ was left as it is: {why}");
                }
            }
            Landing::Pushed { commit }
        }
        Err(why) => {
            if let Some(branch) = branch
                && let Err(error) = git(mods, &["update-ref", &format!("{OWED}{branch}"), "HEAD"])
            {
                eprintln!("gbaa: could not record that {branch} is owed: {error}");
            }
            Landing::Failed { why }
        }
    }
}

fn push(mods: &Path) -> Result<Option<String>, String> {
    let _held = hold(mods)?;
    // Nothing of its own, so the remote need not answer.
    if is_in(mods, "HEAD", MAIN)? {
        return Ok(None);
    }
    let mut refused = String::new();
    for _ in 0..PUSH_TRIES {
        fetch(mods)?;
        if !is_in(mods, MAIN, "HEAD")?
            && let Err(why) = git(mods, &["rebase", "--quiet", MAIN])
        {
            // A dirty tree is refused before a rebase begins.
            let _ = output(mods, &["rebase", "--abort"]);
            return Err(why);
        }
        let head = git(mods, &["rev-parse", "HEAD"])?;
        if is_in(mods, &head, MAIN)? {
            return Ok(Some(head));
        }
        match git(mods, &["push", "--quiet", "origin", "HEAD:refs/heads/main"]) {
            Ok(_) => return Ok(Some(head)),
            Err(why) => refused = why,
        }
    }
    Err(format!("pushed {PUSH_TRIES} times: {refused}"))
}

/// Drops a landed unit's branch, so that a reopened one starts from main.
fn forget(mods: &Path, branch: &str) -> Result<(), String> {
    git(mods, &["switch", "--quiet", "--detach"])?;
    for name in [
        format!("refs/heads/{branch}"),
        format!("{OWED}{branch}"),
        format!("{BEFORE_CONFLICT}{branch}"),
    ] {
        git(mods, &["update-ref", "-d", &name])?;
    }
    Ok(())
}

/// Moves the main checkout's `mods/` up to the mods repo's main, or says why
/// it was not touched.
fn follow(mods: &Path) -> Result<Option<String>, String> {
    let common = common_dir(mods)?;
    let main = common.parent().ok_or("the mods repo has no checkout")?;
    if !git(main, &["status", "--porcelain"])?.is_empty() {
        return Ok(Some(String::from("it has uncommitted work")));
    }
    if branch_of(main).as_deref() != Some("main") {
        return Ok(Some(String::from("it is not on main")));
    }
    if !is_in(main, "HEAD", MAIN)? {
        return Ok(Some(String::from("it has commits that are not pushed")));
    }
    git(main, &["merge", "--quiet", "--ff-only", MAIN])?;
    Ok(None)
}

/// Whether this lane's branch holds a half whose public half has landed.
pub fn is_owed(tree: &Path) -> Result<bool, String> {
    let Some(mods) = own_tree(tree) else {
        return Ok(false);
    };
    match branch_of(&mods) {
        Some(branch) => has_ref(&mods, &format!("{OWED}{branch}")),
        None => Ok(false),
    }
}

/// The branches in the main checkout's mods repo that are owed.
pub fn owed(checkout: &Path) -> Result<Vec<String>, String> {
    let main = checkout.join(MODS);
    let listed = git(&main, &["for-each-ref", "--format=%(refname)", OWED])?;
    Ok(listed
        .lines()
        .filter_map(|name| name.strip_prefix(OWED))
        .map(str::to_owned)
        .collect())
}

/// `gbaa land-mods BRANCH`: lands an owed half whose lane is gone.
pub fn land_owed(checkout: &Path, state_dir: &Path, branch: &str) -> Result<Landing, String> {
    let main = checkout.join(MODS);
    if !has_ref(&main, &format!("{OWED}{branch}"))? {
        return Err(format!(
            "{branch} is not owed: its public half has not landed, or its mods half has"
        ));
    }
    git(&main, &["worktree", "prune"])?;
    if let Some(at) = tree_on(&main, branch)? {
        if at.join(".git").is_dir() {
            return Err(format!(
                "{branch} is checked out in the main checkout's mods/: switch that back to main first"
            ));
        }
        return Ok(land_at(&at));
    }
    std::fs::create_dir_all(state_dir)
        .map_err(|error| format!("{}: {error}", state_dir.display()))?;
    let lane = tempfile::tempdir_in(state_dir).map_err(|error| error.to_string())?;
    let at = lane.path().join(MODS);
    let at = at.to_string_lossy();
    git(&main, &["worktree", "add", "--quiet", &at, branch])?;
    let landing = land(lane.path());
    git(&main, &["worktree", "remove", "--force", &at])?;
    Ok(landing)
}

/// How a person finishes a half that did not follow its public one. It names
/// no private file, since the factory may show a unit's ending on GitHub.
pub fn how_to_finish(branch: &str) -> String {
    format!(
        "In the main checkout, run `gbaa land-mods {branch}`: it tries again and prints what stands in the way. If that is a conflict, run `git -C mods worktree add ../out/mods-landing {branch}`, then in out/mods-landing `git rebase origin/main`, resolve it, and run `gbaa land-mods {branch}` once more. Then close the issue if it is still open and drop the unit: working it again would redo landed work."
    )
}

/// The checks, keyed by the mods tree they read. wf reuses a pass by name,
/// command and the public tree, which a change to mods/ leaves as it was.
pub fn keyed(checks: &[Check], tree: &str) -> Vec<Check> {
    let mut checks = checks.to_vec();
    for check in &mut checks {
        if let Check::Run(run) = check {
            // Not GBAA_…: pret-gate takes those for an experiment.
            let key = [String::from("env"), format!("MODS_TREE={tree}")];
            run.command.splice(0..0, key);
        }
    }
    checks
}

const RUN: usize = 5;

fn words(text: &str) -> Vec<&str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .collect()
}

/// What a unit's public words may not repeat of its private half.
pub struct Screen {
    diff: String,
    /// The changed files, each by its name or, if a public file has that
    /// name too, by its path. Those the public repo already names are left out.
    files: Vec<String>,
}

impl Screen {
    pub fn of(tree: &Path, base: &str, head: &str) -> Result<Screen, String> {
        let mut screen = Screen {
            diff: diff(tree, base, head)?,
            files: Vec::new(),
        };
        let Some(mods) = own_tree(tree) else {
            return Ok(screen);
        };
        let changed = git(
            &mods,
            &["diff", "--name-only", "--no-renames", "-z", base, head],
        )?;
        let public = git(tree, &["ls-tree", "-r", "--name-only", "-z", MAIN])?;
        let public: HashSet<&str> = public.split('\0').map(file_name).collect();
        for path in changed.split('\0').filter(|path| !path.is_empty()) {
            let name = file_name(path);
            for known_as in [name, path] {
                let is_public = public.contains(known_as)
                    || asks(tree, &["grep", "-qwF", "-e", known_as, MAIN])?;
                if !is_public {
                    screen.files.push(known_as.to_owned());
                    break;
                }
            }
        }
        Ok(screen)
    }

    pub fn finds(&self, said: &str) -> bool {
        self.files.iter().any(|file| holds(said, file)) || quotes(&self.diff, said)
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Whether `text` holds `part`, not inside a longer word.
fn holds(text: &str, part: &str) -> bool {
    let in_word = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(part).any(|(at, _)| {
        !text[..at].ends_with(in_word) && !text[at + part.len()..].starts_with(in_word)
    })
}

/// Whether `said` repeats the private diff: five words in a row of a changed
/// line, all the words of a shorter line that has something to it, or a short
/// line such as `name = 12` as it is written.
fn quotes(diff: &str, said: &str) -> bool {
    let one_spaced = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let verbatim = one_spaced(said);
    let said = words(said);
    let runs: Vec<HashSet<&[&str]>> = (0..=RUN)
        .map(|n| match n {
            0 => HashSet::new(),
            n => said.windows(n).collect(),
        })
        .collect();
    diff.lines()
        .filter(|line| !line.starts_with("--- ") && !line.starts_with("+++ "))
        .filter_map(|line| line.strip_prefix(['+', '-']))
        .any(|text| {
            let line = words(text);
            if line.len() >= RUN {
                return line.windows(RUN).any(|run| runs[RUN].contains(run));
            }
            if line.len() < 2 {
                return false;
            }
            let size: usize = line.iter().map(|word| word.len()).sum();
            // Two plain words, or two without their punctuation, are as
            // likely to be anyone's prose.
            let telling = line.len() > 2 || text.contains(|c: char| c == '_' || c.is_numeric());
            if size >= 16 && telling && runs[line.len()].contains(line.as_slice()) {
                return true;
            }
            let text = one_spaced(text);
            let text = text.trim_end_matches([',', ';', '{', ' ']);
            let is_code = text.contains(|c: char| !(c.is_alphanumeric() || c == '_' || c == ' '));
            size >= 5 && is_code && holds(&verbatim, text)
        })
}

/// Takes back the public commits from the first whose message repeats the
/// private half, and leaves their changes in the tree for the harness to
/// commit again. True if there was one. Commits already pushed stay.
pub fn unquote_commits(tree: &Path, private: &Screen) -> Result<bool, String> {
    let commits = git(
        tree,
        &["rev-list", "--reverse", "HEAD", "--not", "--remotes=origin"],
    )?;
    for commit in commits.lines() {
        let message = git(tree, &["log", "-1", "--format=%B", commit])?;
        if private.finds(&message) {
            git(tree, &["reset", "--quiet", "--soft", &format!("{commit}^")])?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the unit's branch changes any public file. Claiming an issue
/// makes an empty commit, so counting commits would not say.
pub fn public_changed(tree: &Path) -> Result<bool, String> {
    Ok(!asks(tree, &["diff", "--quiet", "origin/main...HEAD"])?)
}
