//! A unit's two halves, on two throwaway repos with remotes of their own.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gbaa_factory::mods::{self, Half, Landing, Screen};
use tempfile::TempDir;

const BRANCH: &str = "wf/unit-90";
const TITLE: &str = "Teach the lifter a rule";

fn try_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    match out.status.success() {
        true => Ok(text(&out.stdout)),
        false => Err(text(&out.stderr)),
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    try_git(dir, args).unwrap_or_else(|why| panic!("git {args:?}: {why}"))
}

fn commit(dir: &Path, file: &str, text: &str, message: &str) {
    let path = dir.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
    git(dir, &["add", "--all"]);
    git(dir, &["commit", "-qm", message]);
}

/// The public checkout with the mods repo at `mods`, each with a bare
/// remote, and another clone of the mods repo to move its main with.
struct World {
    _dir: TempDir,
    checkout: PathBuf,
    elsewhere: PathBuf,
    state: PathBuf,
}

impl World {
    fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let top = dir.path().canonicalize().unwrap();
        let clone = |name: &str, to: &Path| {
            let to = to.to_string_lossy();
            git(&top, &["clone", "-q", &format!("{name}.git"), &to]);
            git(Path::new(&*to), &["config", "user.name", "t"]);
            git(Path::new(&*to), &["config", "user.email", "t@t.invalid"]);
        };
        let checkout = top.join("gbaa");
        for (name, at, file) in [
            ("public", checkout.clone(), ".gitignore"),
            ("private", checkout.join("mods"), "game/holes.toml"),
        ] {
            git(
                &top,
                &["init", "-q", "--bare", "-b", "main", &format!("{name}.git")],
            );
            clone(name, &at);
            git(&at, &["checkout", "-q", "-B", "main"]);
            commit(&at, file, "/mods\n", "first");
            git(&at, &["push", "-q", "-u", "origin", "main"]);
        }
        let elsewhere = top.join("elsewhere");
        clone("private", &elsewhere);
        World {
            checkout,
            elsewhere,
            state: top.join("wf"),
            _dir: dir,
        }
    }

    fn lane(&self, attempt: u32, branch: &str) -> PathBuf {
        let tree = self.state.join(format!("work/unit-1-a{attempt}"));
        let at = tree.to_string_lossy();
        if try_git(&self.checkout, &["worktree", "add", "-q", &at, branch]).is_err() {
            git(
                &self.checkout,
                &["worktree", "add", "-q", "-b", branch, &at, "main"],
            );
        }
        assert!(mods::give_own_tree(&self.checkout, &tree).unwrap());
        tree
    }

    fn remove(&self, tree: &Path) {
        git(
            &self.checkout,
            &["worktree", "remove", "--force", &tree.to_string_lossy()],
        );
        assert!(!tree.exists());
    }

    /// Another unit lands in the mods repo.
    fn mods_main_moves(&self, file: &str, text: &str) {
        git(&self.elsewhere, &["pull", "-q"]);
        commit(&self.elsewhere, file, text, "another unit");
        git(&self.elsewhere, &["push", "-q"]);
    }

    fn on_mods_main(&self, file: &str) -> Option<String> {
        git(&self.elsewhere, &["fetch", "-q"]);
        try_git(&self.elsewhere, &["show", &format!("origin/main:{file}")]).ok()
    }

    fn public_lands(&self, tree: &Path) {
        git(tree, &["push", "-q", "origin", "HEAD:main"]);
    }

    fn public_main(&self) -> String {
        git(&self.checkout, &["ls-remote", "origin", "main"])
    }
}

fn write(tree: &Path, file: &str, text: &str) {
    fs::write(tree.join("mods").join(file), text).unwrap();
}

fn head_of(half: Half) -> String {
    match half {
        Half::Ready { head, .. } => head,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_unit_that_changes_both_lands_both() {
    let world = World::new();
    let tree = world.lane(1, BRANCH);
    write(&tree, "game/bench.toml", "case = 1\n");
    commit(&tree, "rule.rs", "fn rule() {}\n", "unit 1: rule");
    // Neither the main checkout nor another lane sees the edit.
    let other = world.lane(2, "wf/unit-91");
    assert!(!world.checkout.join("mods/game/bench.toml").exists());
    assert!(!other.join("mods/game/bench.toml").exists());
    // The public tree stays clean with a work tree inside it.
    assert_eq!(git(&tree, &["status", "--porcelain"]), "");

    world.mods_main_moves("game/other.toml", "theirs\n");
    let Half::Ready { base, head, .. } = mods::ready(&tree, TITLE).unwrap() else {
        panic!("not ready");
    };
    let diff = mods::diff(&tree, &base, &head).unwrap();
    assert!(
        diff.contains("+case = 1") && !diff.contains("theirs"),
        "{diff}"
    );
    assert!(mods::public_changed(&tree).unwrap());

    // Main moves again after the review: the half is rebased onto it.
    world.mods_main_moves("game/third.toml", "third\n");
    head_of(mods::ready_to_land(&tree, TITLE).unwrap());
    assert_eq!(world.on_mods_main("game/bench.toml"), None, "a dry run");
    world.public_lands(&tree);
    let Landing::Pushed { commit } = mods::land(&tree) else {
        panic!("not pushed");
    };
    assert_eq!(world.on_mods_main("game/bench.toml").unwrap(), "case = 1");
    assert_eq!(world.on_mods_main("game/other.toml").unwrap(), "theirs");
    assert_eq!(git(&world.elsewhere, &["rev-parse", "origin/main"]), commit);
    assert_eq!(
        git(
            &world.elsewhere,
            &["log", "-1", "--format=%s", "origin/main"]
        ),
        TITLE
    );
    // The clean main checkout follows, and a replay pushes nothing.
    assert!(world.checkout.join("mods/game/bench.toml").exists());
    assert_eq!(mods::land(&tree), Landing::Nothing);
    assert_eq!(
        git(&world.checkout.join("mods"), &["branch", "--list", BRANCH]),
        ""
    );
    world.remove(&tree);
}

#[test]
fn a_unit_that_changes_only_the_public_half_leaves_mods_alone() {
    let world = World::new();
    let tree = world.lane(1, BRANCH);
    commit(&tree, "rule.rs", "fn rule() {}\n", "unit 1: rule");
    let before = git(&world.checkout.join("mods"), &["rev-parse", "main"]);
    world.mods_main_moves("game/other.toml", "theirs\n");
    // Not even an unreachable mods repo is in its way.
    git(
        &world.checkout.join("mods"),
        &["remote", "set-url", "origin", "/nowhere"],
    );
    assert_eq!(mods::ready(&tree, TITLE).unwrap(), Half::Unchanged);
    world.public_lands(&tree);
    assert_eq!(mods::land(&tree), Landing::Nothing);
    assert_eq!(
        git(&world.checkout.join("mods"), &["rev-parse", "main"]),
        before
    );
    // A lane can start without the remote too.
    let next = world.lane(2, "wf/unit-91");
    assert!(mods::own_tree(&next).is_some());
}

#[test]
fn a_unit_that_changes_only_mods_has_no_public_half() {
    let world = World::new();
    let tree = world.lane(1, BRANCH);
    git(
        &tree,
        &["commit", "-q", "--allow-empty", "-m", "Take the issue"],
    );
    write(&tree, "game/holes.toml", "hole = 2\n");
    head_of(mods::ready(&tree, TITLE).unwrap());
    head_of(mods::ready_to_land(&tree, TITLE).unwrap());
    assert!(!mods::public_changed(&tree).unwrap());
    let public = world.public_main();
    assert!(matches!(mods::land(&tree), Landing::Pushed { .. }));
    assert_eq!(world.on_mods_main("game/holes.toml").unwrap(), "hole = 2");
    assert_eq!(world.public_main(), public);
}

#[test]
fn a_conflict_in_mods_goes_to_the_session_before_the_public_half_lands() {
    let world = World::new();
    let tree = world.lane(1, BRANCH);
    commit(&tree, "rule.rs", "fn rule() {}\n", "unit 1: rule");
    write(&tree, "game/holes.toml", "mine\n");
    head_of(mods::ready(&tree, TITLE).unwrap());
    let public = world.public_main();
    world.mods_main_moves("game/holes.toml", "theirs\n");
    let Half::Stuck { why } = mods::ready_to_land(&tree, TITLE).unwrap() else {
        panic!("landed over a conflict");
    };
    assert!(why.contains("game/holes.toml"), "{why}");
    assert_eq!(world.public_main(), public);
    assert_eq!(world.on_mods_main("game/holes.toml").unwrap(), "theirs");
    // Submitting again without resolving it gets no further.
    let Half::Stuck { why } = mods::ready(&tree, TITLE).unwrap() else {
        panic!("committed conflict markers");
    };
    assert!(why.contains("still hold conflict markers"), "{why}");
    write(&tree, "game/holes.toml", "theirs\nmine\n");
    head_of(mods::ready(&tree, TITLE).unwrap());
    assert!(matches!(mods::land(&tree), Landing::Pushed { .. }));
    assert_eq!(
        world.on_mods_main("game/holes.toml").unwrap(),
        "theirs\nmine"
    );
}

#[test]
fn a_half_that_cannot_follow_its_public_one_is_owed_until_it_lands() {
    let world = World::new();
    let tree = world.lane(1, BRANCH);
    commit(&tree, "rule.rs", "fn rule() {}\n", "unit 1: rule");
    write(&tree, "game/holes.toml", "mine\n");
    head_of(mods::ready(&tree, TITLE).unwrap());
    world.public_lands(&tree);
    // In the moment between the two, another unit takes the same line.
    world.mods_main_moves("game/holes.toml", "theirs\n");
    assert!(matches!(mods::land(&tree), Landing::Failed { .. }));
    assert_eq!(world.on_mods_main("game/holes.toml").unwrap(), "theirs");
    assert!(mods::is_owed(&tree).unwrap());
    assert_eq!(mods::owed(&world.checkout).unwrap(), [BRANCH]);
    world.remove(&tree);

    // As `how_to_finish` says it.
    let land = || mods::land_owed(&world.checkout, &world.state, BRANCH).unwrap();
    assert!(matches!(land(), Landing::Failed { .. }));
    let private = world.checkout.join("mods");
    git(
        &private,
        &["worktree", "add", "-q", "../out/mods-landing", BRANCH],
    );
    let at = world.checkout.join("out/mods-landing");
    assert!(try_git(&at, &["rebase", "origin/main"]).is_err());
    fs::write(at.join("game/holes.toml"), "theirs\nmine\n").unwrap();
    git(&at, &["add", "--all"]);
    git(&at, &["-c", "core.editor=true", "rebase", "--continue"]);
    assert!(matches!(land(), Landing::Pushed { .. }));
    assert_eq!(
        world.on_mods_main("game/holes.toml").unwrap(),
        "theirs\nmine"
    );
    assert!(mods::owed(&world.checkout).unwrap().is_empty());
}

#[test]
fn a_mods_repo_that_refuses_the_push_stops_both_halves() {
    let world = World::new();
    let tree = world.lane(1, BRANCH);
    write(&tree, "game/holes.toml", "mine\n");
    head_of(mods::ready(&tree, TITLE).unwrap());
    git(
        &tree.join("mods"),
        &["remote", "set-url", "--push", "origin", "/nowhere"],
    );
    assert!(mods::ready_to_land(&tree, TITLE).is_err());
}

#[test]
fn uncommitted_work_in_the_main_checkout_is_not_touched() {
    let world = World::new();
    let private = world.checkout.join("mods");
    fs::write(private.join("game/holes.toml"), "june's\n").unwrap();
    let before = git(&private, &["rev-parse", "HEAD"]);
    let tree = world.lane(1, BRANCH);
    let seen = fs::read_to_string(tree.join("mods/game/holes.toml")).unwrap();
    assert_eq!(seen, "/mods\n", "the lane has main's, not june's edits");
    write(&tree, "game/bench.toml", "case = 1\n");
    head_of(mods::ready(&tree, TITLE).unwrap());
    assert!(matches!(mods::land(&tree), Landing::Pushed { .. }));
    assert_eq!(git(&private, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        git(&private, &["status", "--porcelain"]),
        "M game/holes.toml"
    );
    let kept = fs::read_to_string(private.join("game/holes.toml")).unwrap();
    assert_eq!(kept, "june's\n");
}

#[test]
fn the_next_attempt_goes_on_from_what_the_last_one_saved() {
    let world = World::new();
    let first = world.lane(1, BRANCH);
    write(&first, "game/bench.toml", "case = 1\n");
    let said = "I could not finish.";
    assert!(!mods::save_and_screen(&first, TITLE, said).unwrap());
    world.remove(&first);
    let second = world.lane(2, BRANCH);
    let found = fs::read_to_string(second.join("mods/game/bench.toml")).unwrap();
    assert_eq!(found, "case = 1\n");
}

#[test]
fn a_tree_on_no_branch_gets_no_mods_of_its_own() {
    let world = World::new();
    let tree = world.state.join("work/unit-2-a1");
    let at = tree.to_string_lossy();
    git(
        &world.checkout,
        &["worktree", "add", "-q", "--detach", &at, "main"],
    );
    assert!(!mods::give_own_tree(&world.checkout, &tree).unwrap());
    std::os::unix::fs::symlink(world.checkout.join("mods"), tree.join("mods")).unwrap();
    assert_eq!(mods::ready(&tree, TITLE).unwrap(), Half::Unchanged);
    assert_eq!(mods::land(&tree), Landing::Nothing);
}

#[test]
fn a_public_commit_that_quotes_the_private_diff_is_taken_back() {
    let world = World::new();
    let tree = world.lane(1, BRANCH);
    write(
        &tree,
        "game/copy.rs",
        "fn step(player: &mut Player) { player.speed = table[player.gait]; }\n",
    );
    let Half::Ready { base, head, .. } = mods::ready(&tree, TITLE).unwrap() else {
        panic!("not ready");
    };
    let screen = Screen::of(&tree, &base, &head).unwrap();
    let before = git(&tree, &["rev-parse", "HEAD"]);
    commit(
        &tree,
        "rule.rs",
        "fn rule() {}\n",
        "unit 1: a rule and a mod copy",
    );
    assert!(!mods::unquote_commits(&tree, &screen).unwrap());
    let fine = git(&tree, &["rev-parse", "HEAD"]);
    assert_ne!(fine, before);
    let quoting = "unit 1: it now does `player.speed = table[player.gait];`";
    commit(&tree, "rule.rs", "fn rule() { }\n", quoting);
    assert!(mods::unquote_commits(&tree, &screen).unwrap());
    assert_eq!(git(&tree, &["rev-parse", "HEAD"]), fine);
    assert_eq!(git(&tree, &["status", "--porcelain"]), "M  rule.rs");
}

#[test]
fn a_short_private_line_or_a_new_private_file_is_not_said_in_public() {
    let world = World::new();
    commit(&world.checkout, "doc.md", "Edit holes.toml.\n", "a doc");
    commit(&world.checkout, "src/lib.rs", "", "a file");
    git(&world.checkout, &["push", "-q"]);
    let tree = world.lane(1, BRANCH);
    fs::create_dir_all(tree.join("mods/game/deep")).unwrap();
    write(&tree, "game/deep/lib.rs", "");
    write(&tree, "game/secret_case.toml", "");
    write(
        &tree,
        "game/holes.toml",
        "internal_case = 923417\nhp  = 412,\nattempt = 2\nthe end\n",
    );
    let Half::Ready { base, head, .. } = mods::ready(&tree, TITLE).unwrap() else {
        panic!("not ready");
    };
    let screen = Screen::of(&tree, &base, &head).unwrap();
    for said in [
        "It sets `internal_case = 923417`.",
        "It sets `internal_case` to `923417`: internal_case, 923417.",
        "Now hp = 412 there.",
        "I added secret_case.toml.",
        "See mods/game/deep/lib.rs.",
    ] {
        assert!(screen.finds(said), "{said}");
    }
    for said in [
        "In the end, attempt 2 passed.",
        "I edited holes.toml and src/lib.rs.",
        "It now has hp = 4123.",
    ] {
        assert!(!screen.finds(said), "{said}");
    }
    commit(&tree, "rule.rs", "", "unit 1: with secret_case.toml");
    assert!(mods::unquote_commits(&tree, &screen).unwrap());
}

#[test]
fn work_in_mods_that_a_later_round_reverts_is_not_pushed() {
    let world = World::new();
    let tree = world.lane(1, BRANCH);
    commit(&tree, "rule.rs", "fn rule() {}\n", "unit 1: rule");
    write(&tree, "game/bench.toml", "case = 1\n");
    head_of(mods::ready(&tree, TITLE).unwrap());
    fs::remove_file(tree.join("mods/game/bench.toml")).unwrap();
    assert_eq!(mods::ready(&tree, TITLE).unwrap(), Half::Unchanged);
    world.public_lands(&tree);
    world.mods_main_moves("game/other.toml", "theirs\n");
    let before = git(&world.elsewhere, &["rev-parse", "HEAD"]);
    // Nothing to push, so a remote that is down is no debt either.
    let private = world.checkout.join("mods");
    let remote = git(&private, &["remote", "get-url", "origin"]);
    git(&private, &["remote", "set-url", "origin", "/nowhere"]);
    assert_eq!(mods::land(&tree), Landing::Nothing);
    assert!(mods::owed(&world.checkout).unwrap().is_empty());
    git(&private, &["remote", "set-url", "origin", &remote]);
    git(&world.elsewhere, &["fetch", "-q"]);
    assert_eq!(git(&world.elsewhere, &["rev-parse", "origin/main"]), before);
}

#[test]
fn a_pass_is_reused_only_with_the_same_mods() {
    let gate = [wf::Check::Run(gbaa_factory::pret_score_ci())];
    let command = |tree: &str| match mods::keyed(&gate, tree).remove(0) {
        wf::Check::Run(run) => run.command,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        command("abc"),
        ["env", "MODS_TREE=abc", "gbaa", "pret-score-ci"]
    );
    assert_ne!(command("abc"), command("def"));
}
