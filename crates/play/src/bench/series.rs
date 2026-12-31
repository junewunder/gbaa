//! `gbaa-play bench`: a series of sessions in which a model makes a mod
//! from one side's source, each judged by `check-mod` (docs/mod-benchmark.md,
//! "Running it"). A series is a folder, `out/mod-bench/series/NAME/`:
//!
//! ```text
//! series.toml            what was asked for
//! base/                  the stock lift it began with, for check-mod
//! sides/lift/, sides/c/  the folder each session gets a copy of
//! tries/1-lift-2/        a try: transcript, build log, check log, the mod
//! results/1-lift-2.toml  its result, once there is one
//! ```
//!
//! All of it holds game code or may, so it stays in out/.
use super::{
    MODS,
    build::{self, Failed},
    mod_dir,
    solver::{self, Side},
};
use play::cuts;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::HashMap,
    env,
    fmt::Write as _,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, mpsc},
    thread,
    time::{Duration, Instant, SystemTime},
};

/// What a series is. Its results can only be compared if the model, the
/// limits and the source stay the same, so those are set once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Settings {
    model: String,
    /// The most a session may use, as [`Tokens::total`] counts.
    tokens: u64,
    minutes: u64,
    /// A folder whose `run MOD SIDE TRY` works in place of the model.
    stand_in: Option<PathBuf>,
    mods: Vec<String>,
    sides: Vec<Side>,
    tries: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Tokens {
    input: u64,
    output: u64,
    cache_write: u64,
    cache_read: u64,
}

impl Tokens {
    /// All but the tokens read again from the cache, which grow with the
    /// number of turns and would drown the rest.
    fn total(&self) -> u64 {
        self.input + self.output + self.cache_write
    }

    fn each(self, other: Tokens, f: fn(u64, u64) -> u64) -> Tokens {
        Tokens {
            input: f(self.input, other.input),
            output: f(self.output, other.output),
            cache_write: f(self.cache_write, other.cache_write),
            cache_read: f(self.cache_read, other.cache_read),
        }
    }

    fn of(usage: &Value, names: [&str; 4]) -> Tokens {
        let [input, output, cache_write, cache_read] =
            names.map(|name| usage[name].as_u64().unwrap_or(0));
        Tokens {
            input,
            output,
            cache_write,
            cache_read,
        }
    }
}

const USAGE: [&str; 4] = [
    "input_tokens",
    "output_tokens",
    "cache_creation_input_tokens",
    "cache_read_input_tokens",
];
const MODEL_USAGE: [&str; 4] = [
    "inputTokens",
    "outputTokens",
    "cacheCreationInputTokens",
    "cacheReadInputTokens",
];

/// Counts a session's tokens from its events as they come (`claude -p
/// --output-format stream-json --include-partial-messages`).
#[derive(Default)]
struct Meter {
    /// By message: one is told in several events, each with all so far.
    messages: HashMap<String, Tokens>,
    now: String,
    /// The session's own last word: whether it went well, and its count.
    end: Option<(Result<(), String>, Tokens)>,
}

impl Meter {
    fn hear(&mut self, event: &Value) {
        let (kind, message) = match event["type"].as_str() {
            Some("stream_event") => (event["event"]["type"].as_str(), &event["event"]),
            kind => (kind, event),
        };
        let usage = match kind {
            Some("message_start" | "assistant") => {
                let message = &message["message"];
                self.now = message["id"].as_str().unwrap_or_default().into();
                &message["usage"]
            }
            Some("message_delta") => &message["usage"],
            Some("result") => {
                let mut tokens = Tokens::of(&event["usage"], USAGE);
                // Every model the session used, not only the one named.
                if let Some(models) = event["modelUsage"].as_object() {
                    let all = models.values().map(|u| Tokens::of(u, MODEL_USAGE));
                    let all = all.fold(Tokens::default(), |a, b| a.each(b, |a, b| a + b));
                    tokens = tokens.each(all, u64::max);
                }
                let said = match event["is_error"].as_bool() {
                    Some(true) => Err(event["result"].as_str().unwrap_or("an error").into()),
                    _ => Ok(()),
                };
                self.end = Some((said, tokens));
                return;
            }
            _ => return,
        };
        let seen = self.messages.entry(self.now.clone()).or_default();
        *seen = seen.each(Tokens::of(usage, USAGE), u64::max);
    }

    fn tokens(&self) -> Tokens {
        let all = self.messages.values();
        let seen = all.fold(Tokens::default(), |a, b| a.each(*b, |a, b| a + b));
        self.end
            .as_ref()
            .map_or(seen, |(_, t)| t.each(seen, u64::max))
    }
}

/// What the build log says (solver/build.sh).
#[derive(Debug, Default, PartialEq)]
struct Builds {
    count: u32,
    failed: u32,
    /// Seconds spent waiting for this machine's other builds.
    queued: u64,
}

impl Builds {
    fn read(log: &str, now: u64) -> Builds {
        /// A wait nobody ended was killed: it must not stop the clock.
        const LONGEST: u64 = 30 * 60;
        let mut out = Builds::default();
        let (mut waiting, mut good) = (None, 0);
        for line in log.lines() {
            let mut words = line.split(' ');
            let (what, time) = (words.next(), words.next().and_then(|t| t.parse().ok()));
            let Some(time) = time else { continue };
            if let Some(from) = waiting.take() {
                out.queued += LONGEST.min(time - u64::min(from, time));
            }
            match what {
                Some("queue") => waiting = Some(time),
                Some("start") => out.count += 1,
                Some("end") => good += u32::from(words.next() == Some("0")),
                _ => {}
            }
        }
        if let Some(from) = waiting {
            out.queued += LONGEST.min(now.saturating_sub(from));
        }
        out.failed = out.count - good;
        out
    }

    fn now(path: &Path) -> Builds {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let log = fs::read_to_string(path).unwrap_or_default();
        Builds::read(&log, now.map_or(0, |t| t.as_secs()))
    }
}

/// How a session went, whatever it made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Session {
    /// `itself`, or the limit that stopped it: `tokens` or `time`.
    ended: String,
    /// The program that ran the model.
    client: String,
    /// Its time, without `queued`.
    seconds: u64,
    /// Seconds it waited for this machine's other builds.
    queued: u64,
    builds: u32,
    failed_builds: u32,
    tokens: Tokens,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Verdict {
    passed: bool,
    /// The step that failed: `build`, or a case of the check and its step.
    failed: Option<String>,
    why: Option<String>,
}

/// One try's file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Outcome {
    #[serde(rename = "mod")]
    id: String,
    side: Side,
    #[serde(rename = "try")]
    number: u32,
    verdict: Verdict,
    session: Session,
}

fn at<T>(path: &Path, result: std::io::Result<T>) -> Result<T, String> {
    result.map_err(|e| format!("{}: {e}", path.display()))
}

fn load<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let text = at(path, fs::read_to_string(path))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Written whole or not at all: the file is what says a step is done.
fn store<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = toml::to_string(value).map_err(|e| e.to_string())?;
    let new = path.with_extension("new");
    at(&new, fs::write(&new, text))?;
    at(path, fs::rename(&new, path))
}

fn clear(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        at(dir, fs::remove_dir_all(dir))?;
    }
    Ok(())
}

/// Run a session to its end or a limit, keeping what it says in
/// `dir/transcript.jsonl`. An error is a session that couldn't run.
fn session(
    mut cmd: Command,
    dir: &Path,
    settings: &Settings,
    client: String,
) -> Result<Session, Failed> {
    let no_verdict = |why: String| {
        let why = format!("{why} (see {})", dir.display());
        Err(Failed::could_not_run(why))
    };
    let errors = dir.join("session.err");
    let transcript = dir.join("transcript.jsonl");
    let mut transcript = at(&transcript, fs::File::create(&transcript))?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(at(&errors, fs::File::create(&errors))?)
        .spawn()
        .map_err(|e| format!("cannot start a session: {e}"))?;
    let lines = BufReader::new(child.stdout.take().unwrap());
    let (send, heard) = mpsc::channel();
    thread::spawn(move || {
        for line in lines.split(b'\n').map_while(Result::ok) {
            let _ = send.send(String::from_utf8_lossy(&line).into_owned());
        }
    });
    let (log, start) = (dir.join("io/builds.log"), Instant::now());
    let limit = Duration::from_secs(60 * settings.minutes);
    let (mut meter, mut stopped, mut killed) = (Meter::default(), None, false);
    let (mut silent, mut gone) = (false, None);
    // Until it is gone: a result, or the end of what it says, can come from
    // a program that then hangs.
    let status = loop {
        if silent {
            thread::sleep(Duration::from_millis(50));
        } else {
            match heard.recv_timeout(Duration::from_millis(500)) {
                Ok(line) => {
                    let event = serde_json::from_str(&line).unwrap_or(Value::Null);
                    meter.hear(&event);
                    // The pieces of a message come again as the whole of it.
                    if event["type"] != "stream_event" {
                        writeln!(transcript, "{line}").map_err(|e| e.to_string())?;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => silent = true,
            }
        }
        if gone.is_none() {
            let status = child.try_wait().map_err(|e| e.to_string())?;
            gone = status.map(|status| (status, Instant::now()));
        }
        // One that failed says nothing about the mod, whatever it used.
        let failed = matches!(meter.end, Some((Err(_), _)));
        let late = || {
            start.elapsed() > limit
                && start.elapsed() > limit + Duration::from_secs(Builds::now(&log).queued)
        };
        let reached = if killed {
            None
        } else if !failed && meter.tokens().total() > settings.tokens {
            Some("tokens")
        } else if gone.is_none() && late() {
            Some("time")
        } else {
            None
        };
        if reached.is_some() {
            // bwrap: all in its box go with it.
            child.kill().map_err(|e| e.to_string())?;
            killed = true;
            stopped = reached.filter(|_| !failed);
        }
        // What it said last may still be on its way, but not for long.
        if let Some((status, since)) = gone
            && (silent || since.elapsed() > Duration::from_secs(5))
        {
            break status;
        }
    };
    let builds = Builds::now(&log);
    let ended = match (stopped, &meter.end) {
        (Some(limit), _) => limit,
        (None, Some((Ok(()), _))) => "itself",
        (None, Some((Err(why), _))) => return no_verdict(format!("the session failed: {why}")),
        (None, None) => return no_verdict(format!("the session ended with no result: {status}")),
    };
    Ok(Session {
        ended: ended.into(),
        client,
        seconds: start.elapsed().as_secs().saturating_sub(builds.queued),
        queued: builds.queued,
        builds: builds.count,
        failed_builds: builds.failed,
        tokens: meter.tokens(),
    })
}

/// The same words for both sides, and nothing on how it is judged.
fn prompt(task: &str) -> String {
    format!(
        "Make this change to the game in this folder:\n\n{}\n\n\
         README.md says how the source is laid out and how to build it. \
         Nobody can answer questions, so decide what is unclear yourself. \
         Finish the whole change, and make sure that the game builds with ./build.",
        task.trim()
    )
}

const TOOLS: &str = "Bash,Read,Edit,Write,Glob,Grep";

/// The model's command in the box.
fn claude(model: &str, prompt: &str) -> Vec<String> {
    let mut cmd: Vec<String> = [
        "/opt/solver/claude",
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        // No web tools, and no agents, whose tokens come late. Named again
        // as allowed: with the key kept from its commands (`solve`), claude
        // takes no --permission-mode and would refuse them all.
        "--tools",
        TOOLS,
        "--allowedTools",
        TOOLS,
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--no-session-persistence",
        "--model",
    ]
    .map(String::from)
    .into();
    cmd.extend([model.into(), "--".into(), prompt.into()]);
    cmd
}

/// Where the API key may be. Only one is passed on.
const KEYS: [&str; 2] = ["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY"];

fn client() -> Result<PathBuf, String> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .find_map(|dir| dir.join("claude").canonicalize().ok())
        .ok_or_else(|| "no `claude` in PATH".into())
}

/// What `check-mod` said, or none if it reached no verdict.
fn verdict(code: Option<i32>, said: &str, id: &str, side: Side) -> Option<Verdict> {
    if code == Some(0) {
        return Some(Verdict {
            passed: true,
            failed: None,
            why: None,
        });
    }
    let mark = format!("FAIL {id} {} / ", side.name());
    let (_, fail) = said.split_once(&mark).filter(|_| code == Some(1))?;
    let (name, why) = fail.split_once(": ")?;
    let step = why
        .split_once(": ")
        .filter(|(step, _)| step.starts_with("step "));
    let (failed, why) = match step {
        Some((step, why)) => (format!("{name}, {step}"), why),
        None => (name.into(), why),
    };
    Some(Verdict {
        passed: false,
        failed: Some(failed),
        why: Some(why.trim().into()),
    })
}

struct Series {
    dir: PathBuf,
    settings: Settings,
}

impl Series {
    fn dir(name: &str) -> Result<PathBuf, String> {
        let fits = |c: char| c.is_ascii_alphanumeric() || c == '-';
        // Short, as a socket's whole path must be.
        if name.is_empty() || name.len() > 30 || !name.chars().all(fits) {
            return Err(format!(
                "a series' name is up to 30 letters, digits and -, not {name:?}"
            ));
        }
        Ok(Path::new(build::OUT).join("series").join(name))
    }

    fn result(&self, id: &str, side: Side, number: u32) -> PathBuf {
        let name = format!("{id}-{}-{number}.toml", side.name());
        self.dir.join("results").join(name)
    }

    /// The tries without a result, both sides of every mod once before any
    /// again: a series stopped early still compares them.
    fn left(&self) -> Vec<(&str, Side, u32)> {
        let mut left = Vec::new();
        for number in 1..=self.settings.tries {
            for id in &self.settings.mods {
                for &side in &self.settings.sides {
                    if !self.result(id, side, number).exists() {
                        left.push((id.as_str(), side, number));
                    }
                }
            }
        }
        left
    }

    /// The source both sides start from, made once: a later lift or an
    /// edited tree doesn't change a series that has begun.
    /// Only under [`begin`]'s lock.
    fn prepare(&self, lift: &Path) -> Result<(), Failed> {
        let (base, new) = (self.dir.join("base"), self.dir.join("new"));
        if self.settings.sides.contains(&Side::Lift) && !base.exists() {
            clear(&new)?;
            cuts::copy(lift, &new, Vec::new(), &|main| Ok(main.into()))?;
            cuts::put(
                &new.join("Cargo.toml"),
                &crate::book::read(&lift.join("Cargo.toml"))?,
            )?;
            at(&base, fs::rename(&new, &base))?;
        }
        at(&self.dir, fs::create_dir_all(self.dir.join("sides")))?;
        for side in &self.settings.sides {
            let dir = self.dir.join("sides").join(side.name());
            if !dir.exists() {
                println!("making the {} side's folder", side.name());
                clear(&new)?;
                solver::folder(*side, &new, &base, &self.dir.join("io"))?;
                at(&dir, fs::rename(&new, &dir))?;
            }
        }
        Ok(())
    }

    /// Do what is left of one try. Another process may be at it: then
    /// there is nothing to do here.
    fn attempt(&self, id: &str, side: Side, number: u32) -> Result<(), Failed> {
        let name = format!("{id}-{}-{number}", side.name());
        let dir = self.dir.join("tries").join(&name);
        at(&dir, fs::create_dir_all(self.dir.join("tries")))?;
        let lock = dir.with_extension("lock");
        let lock = at(&lock, fs::File::create(&lock))?;
        let result = self.result(id, side, number);
        if lock.try_lock().is_err() || result.exists() {
            return Ok(());
        }
        let (work, ended) = (dir.join("work"), dir.join("session.toml"));
        if !ended.exists() {
            clear(&dir)?;
            at(&dir, fs::create_dir_all(&dir))?;
            store(&ended, &self.solve(id, side, number, &dir)?)?;
        }
        let session: Session = load(&ended)?;
        println!("{name}: checking");
        let verdict = self.check(id, side, &dir)?;
        let said = match &verdict.failed {
            None => "passed".into(),
            Some(step) => format!("failed at {step}"),
        };
        println!("{name}: {said}, {} tokens", session.tokens.total());
        let outcome = Outcome {
            id: id.into(),
            side,
            number,
            verdict,
            session,
        };
        store(&result, &outcome)?;
        // The mod itself was kept beside it.
        clear(&work)?;
        Ok(())
    }

    fn solve(&self, id: &str, side: Side, number: u32, dir: &Path) -> Result<Session, Failed> {
        solver::room(side)?;
        let work = dir.join("work");
        solver::copy(&self.dir.join("sides").join(side.name()), &work)?;
        let task = mod_dir(id)?.join("task.txt");
        let task = at(&task, fs::read_to_string(&task))?;
        cuts::put(&work.join("TASK.txt"), task.as_bytes())?;
        println!("{id}-{}-{number}: a session starts", side.name());
        let (also, words, client) = match &self.settings.stand_in {
            Some(folder) => {
                let run = ["/opt/stand-in/run", id, side.name(), &number.to_string()];
                let words = run.map(String::from).to_vec();
                ((folder.clone(), "/opt/stand-in"), words, "stand-in".into())
            }
            None => {
                let client = client()?;
                let version = client.file_name().unwrap_or_default().to_string_lossy();
                let version = format!("claude {version}");
                let words = claude(&self.settings.model, &prompt(&task));
                ((client, "/opt/solver/claude"), words, version)
            }
        };
        let mut cmd = solver::boxed(&work, &dir.join("io"), &[also], &words)?;
        if self.settings.stand_in.is_none() {
            let key = KEYS
                .iter()
                .find_map(|name| Some((name, env::var_os(name)?)));
            let (name, key) = key.ok_or("no API key")?;
            cmd.env(name, key)
                // Its commands don't see the key, with which they could
                // ask the API for a web search. (It leaves some empty
                // files, such as package.json, in /work.)
                .env("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB", "1")
                .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
                .env("DISABLE_AUTOUPDATER", "1")
                // A build may wait long for its turn.
                .env("BASH_DEFAULT_TIMEOUT_MS", "2400000")
                .env("BASH_MAX_TIMEOUT_MS", "2400000");
        }
        session(cmd, dir, &self.settings, client)
    }

    fn check(&self, id: &str, side: Side, dir: &Path) -> Result<Verdict, Failed> {
        let work = dir.join("work");
        let attempt = match side {
            Side::Lift => {
                let (made, kept) = (work.join("mod"), dir.join("mod"));
                if !made.join("replace.toml").exists() {
                    return Ok(Verdict {
                        passed: false,
                        failed: Some("build".into()),
                        why: Some("nothing was cut".into()),
                    });
                }
                clear(&kept)?;
                solver::copy(&made, &kept)?;
                kept
            }
            Side::C => {
                // To read afterwards: the check takes the whole tree.
                let diff = Command::new("diff")
                    .args(["-ruN", "--exclude=build", "--exclude=pokeemerald.*"])
                    .arg(self.dir.join("sides/c/pokeemerald"))
                    .arg(work.join("pokeemerald"))
                    .output();
                let diff = diff.map_err(|e| format!("diff: {e}"))?.stdout;
                cuts::put(&dir.join("mod.diff"), &diff)?;
                work.join("pokeemerald")
            }
        };
        let output = Command::new(env::current_exe().map_err(|e| e.to_string())?)
            .args(["check-mod", id, side.name()])
            .arg(attempt)
            .env("GBAA_BENCH_BASE", self.dir.join("base"))
            .output()
            .map_err(|e| format!("check-mod: {e}"))?;
        let said = [output.stdout, output.stderr].concat();
        cuts::put(&dir.join("check.log"), &said)?;
        let said = String::from_utf8_lossy(&said);
        verdict(output.status.code(), &said, id, side).ok_or_else(|| {
            let last = said.lines().last().unwrap_or_default();
            Failed::could_not_run(format!("check-mod reached no verdict: {last}"))
        })
    }

    fn outcomes(&self) -> Result<Vec<Outcome>, String> {
        let Ok(files) = fs::read_dir(self.dir.join("results")) else {
            return Ok(Vec::new());
        };
        let files = files.flatten().map(|file| file.path());
        let mut all = files
            .filter(|path| path.extension().is_some_and(|e| e == "toml"))
            .map(|path| load(&path))
            .collect::<Result<Vec<Outcome>, _>>()?;
        all.sort_by_key(|o| (number_first(&o.id), o.side, o.number));
        Ok(all)
    }
}

/// 2 before 10, and the lettered mods last.
fn number_first(id: &str) -> (u32, String) {
    (id.parse().unwrap_or(u32::MAX), id.into())
}

fn median(mut values: Vec<u64>) -> Option<u64> {
    values.sort_unstable();
    let middle = values.len() / 2;
    match values.len() {
        0 => None,
        n if n % 2 == 1 => Some(values[middle]),
        _ => Some((values[middle - 1] + values[middle]) / 2),
    }
}

/// Both sides of each mod, then of all: tries passed, what a passing try
/// took (medians), and where the others failed.
fn table(settings: &Settings, all: &[Outcome]) -> String {
    let mut out = format!(
        "{}: up to {} tokens and {} minutes a try\n\n\
         mod   side  passed  tokens  cached  minutes  builds  failed at\n",
        settings.model, settings.tokens, settings.minutes
    );
    let mut row = |name: &str, side: Side, of: &[&Outcome]| {
        let passed: Vec<_> = of.iter().filter(|o| o.verdict.passed).collect();
        let took = |f: fn(&Session) -> u64| {
            let middle = median(passed.iter().map(|o| f(&o.session)).collect());
            middle.map_or("-".into(), |n| n.to_string())
        };
        let mut failed: Vec<String> = Vec::new();
        for o in of {
            let limit = match o.session.ended.as_str() {
                "itself" => String::new(),
                limit => format!(" (out of {limit})"),
            };
            if let Some(step) = &o.verdict.failed {
                failed.push(format!("{step}{limit}"));
            }
        }
        let _ = writeln!(
            out,
            "{name:<5} {:<5} {:>6}  {:>6}  {:>6}  {:>7}  {:>6}  {}",
            side.name(),
            format!("{}/{}", passed.len(), of.len()),
            took(|s| s.tokens.total()),
            took(|s| s.tokens.cache_read),
            took(|s| s.seconds.div_ceil(60)),
            took(|s| s.builds.into()),
            failed.join("; ")
        );
    };
    let mut ids: Vec<&str> = settings.mods.iter().map(String::as_str).collect();
    ids.extend(all.iter().map(|o| o.id.as_str()));
    ids.sort_by_key(|id| number_first(id));
    ids.dedup();
    for (name, only) in ids.iter().map(|id| (*id, Some(*id))).chain([("all", None)]) {
        for side in [Side::Lift, Side::C] {
            let these = all.iter().filter(|o| o.side == side);
            let these: Vec<_> = these.filter(|o| only.is_none_or(|id| id == o.id)).collect();
            row(name, side, &these);
        }
    }
    out + "\nTokens, minutes and builds are the median passing try's. Tokens leave out\n\
           those read from the cache, which `cached` counts.\n"
}

/// The flags of `bench run` over what the series already is.
fn settings(old: Option<Settings>, args: &crate::Args) -> Result<Settings, String> {
    let list = |flag: &str| {
        args.one(flag)
            .map(|value| value.split(',').map(String::from).collect::<Vec<_>>())
    };
    let need = |flag: &str| format!("a new series needs --{flag}");
    let number = |flag: &str| Ok::<_, String>(args.number(flag)?.map(|n| n as u64));
    let stand_in = args.one("stand-in").map(PathBuf::from);
    let mut new = match old.clone() {
        Some(old) => old,
        None => Settings {
            model: match (&stand_in, args.one("model")) {
                (Some(_), None) => "stand-in".into(),
                (_, model) => model.ok_or_else(|| need("model"))?.into(),
            },
            tokens: number("tokens")?.ok_or_else(|| need("tokens"))?,
            minutes: number("minutes")?.ok_or_else(|| need("minutes"))?,
            stand_in: stand_in.clone(),
            mods: tasks()?,
            sides: vec![Side::Lift, Side::C],
            tries: 3,
        },
    };
    let same = args.one("model").is_none_or(|m| m == new.model)
        && number("tokens")?.is_none_or(|n| n == new.tokens)
        && number("minutes")?.is_none_or(|n| n == new.minutes)
        && (stand_in.is_none() || stand_in == new.stand_in)
        && (old.is_none() || args.one("lift").is_none());
    if !same {
        return Err(
            "the model, limits and lift of a series are set when it begins: \
                    start another under a new name"
                .into(),
        );
    }
    if let Some(mods) = list("mods") {
        new.mods = mods;
    }
    if let Some(sides) = list("sides") {
        new.sides = sides
            .iter()
            .map(|s| Side::named(s))
            .collect::<Result<_, _>>()?;
    }
    if let Some(tries) = args.number("tries")? {
        new.tries = tries as u32;
    }
    for id in &new.mods {
        let task = mod_dir(id)?.join("task.txt");
        if !task.exists() {
            return Err(format!("mod {id} has no {}", task.display()));
        }
    }
    Ok(new)
}

/// Every mod with a task.
fn tasks() -> Result<Vec<String>, String> {
    let root = Path::new(MODS);
    let mut ids: Vec<String> = at(root, fs::read_dir(root))?
        .flatten()
        .filter(|dir| dir.path().join("task.txt").exists())
        .map(|dir| dir.file_name().to_string_lossy().into_owned())
        .collect();
    ids.sort_by_key(|id| number_first(id));
    Ok(ids)
}

/// Read, decide and write a series' settings with no other process between,
/// so that two that start it at once agree. The lock lasts as long as the
/// file returned.
fn begin(
    dir: &Path,
    decide: impl FnOnce(Option<Settings>) -> Result<Settings, Failed>,
) -> Result<(Settings, fs::File), Failed> {
    at(dir, fs::create_dir_all(dir.join("results")))?;
    let lock = dir.join("series.lock");
    let turn = at(
        &lock,
        fs::File::create(&lock).and_then(|f| f.lock().map(|()| f)),
    )?;
    let file = dir.join("series.toml");
    let old = file.exists().then(|| load(&file)).transpose()?;
    let settings = decide(old)?;
    store(&file, &settings)?;
    Ok((settings, turn))
}

/// Whether a session of this series could run now, and how many at once.
fn ready(settings: &Settings) -> Result<usize, Failed> {
    if settings.stand_in.is_none() {
        client()?;
        if KEYS.iter().all(|name| env::var_os(name).is_none()) {
            let why = format!("a session needs {} or {}", KEYS[0], KEYS[1]);
            return Err(Failed::could_not_run(
                why + ": `claude setup-token` makes the first",
            ));
        }
    }
    // Each session is counted at the larger side's.
    let largest = settings.sides.iter().max_by_key(|side| side.gb());
    let largest = *largest.ok_or("no side to run")?;
    solver::room(largest)?;
    let fit = (build::available_mb()? / 1024).saturating_sub(3) / largest.gb();
    Ok(fit.max(1) as usize)
}

fn go(name: &str, args: &crate::Args) -> Result<(String, bool), Failed> {
    let dir = Series::dir(name)?;
    let mut jobs = args.number("jobs")?.unwrap_or(1);
    let (settings, turn) = begin(&dir, |old| {
        let settings = settings(old, args)?;
        jobs = jobs.clamp(1, ready(&settings)?);
        Ok(settings)
    })?;
    let series = Series { dir, settings };
    series.prepare(Path::new(args.one("lift").unwrap_or("out/lift-emerald")))?;
    drop(turn);
    let mut left = series.left();
    left.reverse();
    let (left, trouble) = (Mutex::new(left), Mutex::new(None));
    thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| {
                loop {
                    let next = left.lock().unwrap().pop();
                    let Some((id, side, number)) = next else {
                        break;
                    };
                    if let Err(e) = series.attempt(id, side, number) {
                        // Likely the next one's trouble too, such as no
                        // memory or a used up account.
                        let name = format!("{id}-{}-{number}", side.name());
                        trouble.lock().unwrap().get_or_insert(Failed {
                            why: format!("stopped at {name}: {}. Run it again to go on", e.why),
                            could_not_run: true,
                        });
                        left.lock().unwrap().clear();
                    }
                }
            });
        }
    });
    if let Some(trouble) = trouble.into_inner().unwrap() {
        return Err(trouble);
    }
    Ok((table(&series.settings, &series.outcomes()?), true))
}

/// `bench box DIR CMD...`: to look at what a session sees.
fn look(work: &Path, cmd: &[String]) -> Result<(String, bool), Failed> {
    let io = Path::new(build::OUT).join(format!("box-{}", std::process::id()));
    let status = solver::boxed(work, &io, &[], cmd).and_then(|mut cmd| {
        let status = cmd.status();
        status.map_err(|e| format!("bwrap: {e}").into())
    });
    clear(&io)?;
    Ok((String::new(), status?.success()))
}

pub fn run(args: &[String]) -> Result<(String, bool), Failed> {
    const FLAGS: [&str; 9] = [
        "model", "tokens", "minutes", "mods", "sides", "tries", "jobs", "lift", "stand-in",
    ];
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words[..] {
        ["run", name, ..] => {
            let args = crate::Args::parse(args[2..].to_vec(), &FLAGS)?;
            if let Some(word) = args.words.first() {
                return Err(format!("unexpected argument {word:?}").into());
            }
            go(name, &args)
        }
        ["table", name] => {
            let dir = Series::dir(name)?;
            let settings = load(&dir.join("series.toml"))?;
            let series = Series { dir, settings };
            Ok((table(&series.settings, &series.outcomes()?), true))
        }
        ["box", work, _, ..] => look(Path::new(work), &args[2..]),
        _ => Err("bench run NAME ... | bench table NAME | bench box DIR CMD...".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked() -> Settings {
        Settings {
            model: "m".into(),
            tokens: 1000,
            minutes: 1,
            stand_in: None,
            mods: vec!["2".into(), "10".into()],
            sides: vec![Side::Lift, Side::C],
            tries: 2,
        }
    }

    fn outcome(id: &str, side: Side, number: u32, failed: Option<&str>, tokens: u64) -> Outcome {
        Outcome {
            id: id.into(),
            side,
            number,
            verdict: Verdict {
                passed: failed.is_none(),
                failed: failed.map(String::from),
                why: None,
            },
            session: Session {
                ended: "itself".into(),
                client: "x".into(),
                seconds: 61,
                queued: 0,
                builds: 3,
                failed_builds: 1,
                tokens: Tokens {
                    input: tokens,
                    cache_read: 7,
                    ..Tokens::default()
                },
            },
        }
    }

    fn folder(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("gbaa-{name}-{}", std::process::id()));
        fs::create_dir_all(dir.join("io")).unwrap();
        dir
    }

    fn hear(meter: &mut Meter, line: &str) {
        meter.hear(&serde_json::from_str(line).unwrap());
    }

    #[test]
    fn a_message_told_in_pieces_counts_once() {
        let mut meter = Meter::default();
        for id in ["a", "b"] {
            let start = format!(
                r#"{{"message":{{"id":"{id}","usage":{{"input_tokens":100,"cache_creation_input_tokens":50,"cache_read_input_tokens":7,"output_tokens":1}}}},"type":"KIND"}}"#
            );
            let event = start.replace("KIND", "message_start");
            hear(
                &mut meter,
                &format!(r#"{{"type":"stream_event","event":{event}}}"#),
            );
            hear(&mut meter, &start.replace("KIND", "assistant"));
            hear(
                &mut meter,
                r#"{"type":"stream_event","event":{"type":"message_delta","usage":{"output_tokens":40}}}"#,
            );
            hear(&mut meter, r#"{"type":"user","message":{"id":"z"}}"#);
        }
        let seen = meter.tokens();
        assert_eq!((seen.total(), seen.cache_read), (2 * 190, 14));
        // Its own count has what no event showed: here, another model's.
        hear(
            &mut meter,
            r#"{"type":"result","is_error":false,"usage":{"input_tokens":200,"output_tokens":80,"cache_creation_input_tokens":100},"modelUsage":{"m":{"inputTokens":200,"outputTokens":80,"cacheCreationInputTokens":100},"n":{"inputTokens":5}}}"#,
        );
        assert_eq!(meter.tokens().total(), 385);
        assert_eq!(meter.end.unwrap().0, Ok(()));
    }

    #[test]
    fn builds_are_counted_and_their_wait_is_not_the_sessions() {
        let log = "queue 100 \nstart 160 \nend 200 101\nqueue 210 \nstart 210 \nend 220 0\n";
        let all = |count, failed, queued| Builds {
            count,
            failed,
            queued,
        };
        assert_eq!(Builds::read(log, 300), all(2, 1, 60));
        // Waiting now; then a wait that was killed.
        let waits = format!("{log}queue 280 \n");
        assert_eq!(Builds::read(&waits, 300), all(2, 1, 80));
        assert_eq!(Builds::read(&waits, 100_000), all(2, 1, 60 + 1800));
        // A build killed as it ran didn't build.
        assert_eq!(Builds::read("queue 1 \nstart 1 \n", 9), all(1, 1, 0));
    }

    #[test]
    fn only_check_mods_own_words_are_a_verdict() {
        let read = |code, said| verdict(Some(code), said, "1", Side::Lift);
        assert!(read(0, "PASS 1 lift").unwrap().passed);
        let failed = |said| read(1, said).unwrap().failed.unwrap();
        let case = "PASS 1 lift / control\ngbaa-play: FAIL 1 lift / indoors: step 2: expected a";
        assert_eq!(failed(case), "indoors, step 2");
        assert_eq!(
            failed("gbaa-play: FAIL 1 lift / build: cargo: 101"),
            "build"
        );
        // No memory, or another trouble of the machine's.
        assert_eq!(read(75, "gbaa-play: FAIL 1 lift / build: only 2 GB"), None);
        assert_eq!(read(1, "gbaa-play: no such file"), None);
        assert_eq!(verdict(None, case, "1", Side::Lift), None);
    }

    #[test]
    fn a_session_ends_by_itself_or_at_a_limit() {
        let dir = folder("session");
        let run = |script: &str, minutes: u64| {
            let mut cmd = Command::new("bash");
            // `exec`: killing the shell must end what holds the pipe.
            cmd.args(["-c", script]);
            let settings = Settings { minutes, ..asked() };
            session(cmd, &dir, &settings, "x".into())
        };
        let uses = |n: u32| {
            format!(
                r#"echo '{{"type":"assistant","message":{{"id":"{n}","usage":{{"output_tokens":{n}}}}}}}';"#
            )
        };
        let end = r#"echo '{"type":"result","is_error":false}'"#;
        let good = run(&format!("{}{end}", uses(900)), 1).unwrap();
        assert_eq!((&*good.ended, good.tokens.total()), ("itself", 900));
        let long = format!("{}{}exec sleep 60", uses(900), uses(200));
        let over = run(&long, 1).unwrap();
        assert_eq!((&*over.ended, over.tokens.total()), ("tokens", 1100));
        assert_eq!(run("exec sleep 60", 0).unwrap().ended, "time");
        // Over only by its own last count.
        let last = r#"echo '{"type":"result","is_error":false,"usage":{"output_tokens":1100}}'"#;
        let over = run(&format!("{}{last}", uses(900)), 1).unwrap();
        assert_eq!((&*over.ended, over.tokens.total()), ("tokens", 1100));
        // Done, but it doesn't leave: with its output open, then closed.
        for hang in ["exec sleep 60", "exec sleep 60 >&-"] {
            let begun = Instant::now();
            assert_eq!(run(&format!("{end}; {hang}"), 0).unwrap().ended, "time");
            assert!(begun.elapsed() < Duration::from_secs(20));
        }
        // These say nothing about the mod.
        let error = r#"echo '{"type":"result","is_error":true,"result":"usage limit"}'"#;
        for script in [error, "exit 3"] {
            assert!(run(script, 1).unwrap_err().could_not_run);
        }
        assert!(run(&format!("{error}; exec sleep 60"), 0).is_err());
        let error = run(error, 1).unwrap_err().why;
        assert!(error.contains("usage limit"), "{error}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_stopped_series_goes_on_with_what_is_left() {
        let dir = folder("series");
        fs::create_dir_all(dir.join("results")).unwrap();
        let series = Series {
            dir: dir.clone(),
            settings: asked(),
        };
        assert_eq!(series.left().len(), 8);
        let done = outcome("2", Side::C, 1, Some("build"), 5);
        store(&series.result("2", Side::C, 1), &done).unwrap();
        let left = series.left();
        assert_eq!(left[..2], [("2", Side::Lift, 1), ("10", Side::Lift, 1)]);
        assert_eq!(left.len(), 7);
        // A finished try is neither run nor written again.
        series.attempt("2", Side::C, 1).unwrap();
        assert!(!dir.join("tries/2-c-1").exists());
        assert_eq!(series.outcomes().unwrap(), [done]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_begun_series_keeps_its_model_and_limits() {
        let ask = |line: &str| {
            let words = line.split_whitespace().map(String::from).collect();
            let flags = ["model", "tokens", "minutes", "tries", "lift", "stand-in"];
            let mut old = asked();
            // Their tasks are private, so not in every checkout.
            old.mods.clear();
            settings(Some(old), &crate::Args::parse(words, &flags).unwrap())
        };
        assert_eq!(ask("").unwrap().tries, 2);
        assert_eq!(ask("--model m --tokens 1000 --tries 5").unwrap().tries, 5);
        for other in [
            "--model n",
            "--tokens 2",
            "--minutes 2",
            "--lift x",
            "--stand-in x",
        ] {
            assert!(ask(other).is_err(), "{other}");
        }
    }

    #[test]
    fn two_that_begin_a_series_at_once_agree() {
        let dir = folder("begin");
        let begin_as = |model: &str| {
            begin(&dir, |old| {
                // Long enough for the other to come between.
                thread::sleep(Duration::from_millis(100));
                match old {
                    Some(old) if old.model != model => Err("another model".into()),
                    _ => Ok(Settings {
                        model: model.into(),
                        ..asked()
                    }),
                }
            })
            .map(|(settings, _)| settings.model)
        };
        let made: Vec<_> = thread::scope(|scope| {
            let all = ["a", "b"].map(|model| scope.spawn(|| begin_as(model)));
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let won: Vec<_> = made.into_iter().flatten().collect();
        let kept: Settings = load(&dir.join("series.toml")).unwrap();
        assert_eq!(won, [kept.model]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_table_has_both_sides_of_each_mod() {
        let all = [
            outcome("2", Side::Lift, 1, None, 100),
            outcome("2", Side::Lift, 2, Some("indoors, step 2"), 900),
            outcome("2", Side::C, 1, None, 50),
            outcome("10", Side::Lift, 1, None, 300),
        ];
        let table = table(&asked(), &all);
        let rows: Vec<String> = table
            .lines()
            .skip(3)
            .take(6)
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect();
        assert_eq!(
            rows,
            [
                "2 lift 1/2 100 7 2 3 indoors, step 2",
                "2 c 1/1 50 7 2 3",
                "10 lift 1/1 300 7 2 3",
                "10 c 0/0 - - - -",
                "all lift 2/3 200 7 2 3 indoors, step 2",
                "all c 1/1 50 7 2 3",
            ]
        );
    }

    #[test]
    fn a_session_is_not_told_that_it_is_judged() {
        let told = [
            prompt("Task."),
            include_str!("solver/lift.md").into(),
            include_str!("solver/c.md").into(),
        ];
        for text in told {
            let text = text.to_lowercase();
            for word in ["benchmark", "check-mod", "judge", "hidden", "tests", "gbaa"] {
                assert!(!text.contains(word), "{word}");
            }
        }
    }
}
