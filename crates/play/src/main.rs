//! `gbaa-play`: play a game from the command line and ask it things. It is
//! the hands and eyes of an agent's session (the factory's `play` tools
//! call it), and works as well by hand.
//!
//! A *playthrough* is a name and its numbered steps, kept in
//! `out/play/NAME/`. A step presses buttons in the order given, from the
//! end of any earlier step, and shows the pictures it passed. Every step
//! can be gone back to: play on from step 3 another way, ask step 3 again
//! what wrote a variable, or list the functions step 3 ran that step 2
//! did not. Variables go by the source map's C names (src/expr.rs), so
//! `gPlayerParty[0].level` reads and `gMain.callback2 == CB2_Overworld`
//! stops a step.
//!
//! It runs the interpreter at mGBA's timing, about 200 frames a second, a
//! few times slower while each instruction is watched. Interrupted DMA and
//! BIOS calls write memory without an instruction, so `--writes` says when
//! a change had no writer it could see.

mod bench;
mod book;
mod compare;
mod evidence;
mod expr;
mod game;
mod keys;
mod sheet;

use book::{Book, GameEntry, Step};
use codegen::names::{SourceMap, sha1_hex};
use expr::{Condition, Place, unknown};
use game::{Asked, Game, Seen};
use std::fmt::Write as _;
use std::process::ExitCode;

const USAGE: &str = "\
usage: gbaa-play COMMAND ...

  compare-lift [--game GAME] [--base DIR | --bin PATH] [--jobs N] [--look]
               [--score] [--coverage] [--forms LIST] [--replay NEW] [CASE...]
                               play the cases of crates/play/cases/GAME (default
                               emerald) on its lift (default out/lift-GAME) and
                               the ROM, and compare every picture, every
                               sample of sound and the save chip,
                               N cases at a time (default: what the cores and
                               the memory available allow);
                               --score prints only the last line, the count;
                               --coverage adds the game's functions the cases
                               check, by source file, and the largest they miss;
                               --forms adds what LIST (gbaa-read forms) leaves in
                               today's form and why, and which of the new form
                               no case checks;
                               --replay plays the new lifter's crate beside the
                               lift, and compares all RAM too: a byte may differ
                               only if the ROM has it too or nobody set it there
  sweep [--game GAME] [--base DIR | --bin PATH] [--jobs N] [--look] [NAME...]
                               play all that crates/play/sweeps/GAME.toml
                               lists, each from a start of its own, and compare
                               as compare-lift does: a line each, same,
                               different, stopped or skipped (the ROM didn't get
                               there), then the failures by cause.
                               kirby-nightmare (the default) goes to every room,
                               LEVEL-STAGE-ROOM from 0; emerald goes to every
                               map, GROUP-MAP, and walks a little, uses every
                               item, field-potion, and plays every battle
                               animation, move-tackle or general-mon-hit. NAME
                               is one, or the start of some: 1-2 is a stage, 24
                               a group of maps, battle all items used in battle,
                               status a table.
                               --look adds all that compare-lift says of one
                               that fails, and a picture of each step
  check-mod ID lift|c ATTEMPT  build and check a cut, pret tree or C patch
  bench run NAME [--model MODEL --tokens N --minutes N] [--mods 1,5]
            [--sides lift,c] [--tries N] [--jobs N] [--lift DIR]
            [--stand-in DIR]   sessions that each make one mod from one side,
                               then check-mod on each; goes on with a stopped
                               series (docs/mod-benchmark.md, Running it)
  bench table NAME             the series' results so far, both sides
  bench box DIR CMD...         run CMD as a session would, in its box with
                               DIR as the work folder
  evidence GAME [--out DIR] [--lift DIR] [--jobs N] [CASE...]
                               play the game's cases and write down what each
                               function does in them, with pictures, in
                               out/evidence/GAME (docs/evidence.md)
  games                        the games and their starts
  start NAME GAME [START]      a new playthrough, from reset or a start
  go NAME [--from STEP] [--keys KEYS] [--until CONDITION] [--max FRAMES] ASK...
                               play a step on from STEP (default the last)
  ask NAME [--step STEP] [--read VARIABLE]... ASK...
                               read variables at a step's end, or play the
                               step again to ASK more of it; keeps nothing
  code NAME --step STEP [--not STEP]
                               the functions a step ran that the other
                               (default the one before it) did not
  compare NAME [--step STEP]   compare frame hashes and sample mismatches against mGBA
  route NAME [--step STEP]     the way to a step as a units/ route file
  log NAME                     the steps

  KEYS       `a` taps, `right:32` holds for 32 frames, `b+right:32` both,
             `wait:60`, `a*5` five taps; in the order pressed
  CONDITION  `gMain.callback2 == CB2_Overworld` (== != < > <= >= &): the
             step ends once it holds, or after KEYS and FRAMES (600) more
  ASK        --look N          N pictures evenly apart (default 6)
             --watch VARIABLE  every change of it, with the frame
             --writes VARIABLE the functions that wrote it
             --calls FUNCTION  its calls, arguments and callers
  VARIABLE   `gPlayerParty[0].level`, `gSaveBlock1Ptr->pos.x`, `0x02000000:u16`
";

const LOOK: usize = 6;
const WAIT: usize = 600;
/// Lines of one answer's list: a session reads the answer whole.
const LISTED: usize = 40;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let said = match args.split_first() {
        Some((command, rest)) if command == "compare-lift" => bench::compare::run(rest),
        Some((command, rest)) if command == "sweep" => bench::sweep::run(rest),
        Some((command, rest)) if command == "check-mod" => {
            bench::run(rest).map(|said| (said, true))
        }
        Some((command, rest)) if command == "evidence" => evidence::run(rest)
            .map(|said| (said, true))
            .map_err(Into::into),
        Some((command, rest)) if command == "bench" => bench::series::run(rest),
        _ => run(args).map(|said| (said, true)).map_err(Into::into),
    };
    match said {
        Ok((said, good)) => {
            // `bench box` leaves the talking to its command.
            if !said.is_empty() {
                println!("{}", said.trim_end());
            }
            if good {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(failed) => {
            eprintln!("gbaa-play: {}", failed.why);
            // 75: could not run here, which is no verdict.
            ExitCode::from(if failed.could_not_run { 75 } else { 1 })
        }
    }
}

/// The words after the command: those with no flag, and each flag's values.
struct Args {
    words: Vec<String>,
    flags: Vec<(String, String)>,
}

impl Args {
    fn parse(args: Vec<String>, known: &[&str]) -> Result<Args, String> {
        let mut out = Args {
            words: Vec::new(),
            flags: Vec::new(),
        };
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.strip_prefix("--") {
                Some(flag) if known.contains(&flag) => {
                    let value = args.next().ok_or(format!("--{flag} takes a value"))?;
                    out.flags.push((flag.to_string(), value));
                }
                Some(_) => return Err(format!("{arg} is no flag of this command\n{USAGE}")),
                None => out.words.push(arg),
            }
        }
        Ok(out)
    }

    fn all(&self, flag: &str) -> Vec<String> {
        let of = self.flags.iter().filter(|(name, _)| name == flag);
        of.map(|(_, value)| value.clone()).collect()
    }

    fn one(&self, flag: &str) -> Option<&str> {
        let found = self.flags.iter().rev().find(|(name, _)| name == flag)?;
        Some(&found.1)
    }

    fn number(&self, flag: &str) -> Result<Option<usize>, String> {
        self.one(flag)
            .map(|value| {
                let n = value.parse();
                n.map_err(|_| format!("--{flag} takes a whole number, not {value:?}"))
            })
            .transpose()
    }

    fn word(&self, at: usize) -> Result<&str, String> {
        let word = self.words.get(at).map(String::as_str);
        word.ok_or_else(|| String::from(USAGE))
    }
}

fn run(mut args: Vec<String>) -> Result<String, String> {
    if args.is_empty() || matches!(args[0].as_str(), "help" | "-h" | "--help") {
        return Ok(String::from(USAGE));
    }
    const ASKS: [&str; 4] = ["look", "watch", "writes", "calls"];
    let command = args.remove(0);
    let flags: Vec<&str> = match command.as_str() {
        "games" | "start" | "log" => vec![],
        "go" => [&ASKS[..], &["from", "keys", "until", "max"]].concat(),
        "ask" => [&ASKS[..], &["step", "read"]].concat(),
        "code" => vec!["step", "not"],
        "compare" | "route" => vec!["step"],
        other => return Err(format!("no command {other:?}\n{USAGE}")),
    };
    let args = Args::parse(args, &flags)?;
    let max_words = match command.as_str() {
        "games" => 0,
        "start" => 3,
        _ => 1,
    };
    if args.words.len() > max_words {
        return Err(format!(
            "unexpected argument {:?} for {command}",
            args.words[max_words]
        ));
    }
    match command.as_str() {
        "games" => Ok(list_games()),
        "start" => {
            let start = args.words.get(2).map_or("reset", String::as_str);
            begin(args.word(0)?, args.word(1)?, start)
        }
        "go" => go(&Book::open(args.word(0)?)?, &args),
        "ask" => ask(&Book::open(args.word(0)?)?, &args),
        "code" => code(&Book::open(args.word(0)?)?, &args),
        "compare" => compared(&Book::open(args.word(0)?)?, &args),
        "route" => route(&Book::open(args.word(0)?)?, &args),
        _ => log(&Book::open(args.word(0)?)?),
    }
}

fn list_games() -> String {
    let mut out = String::new();
    for game in book::games() {
        let starts: Vec<&str> = game.start.iter().map(|start| start.name.as_str()).collect();
        let _ = write!(out, "{}: starts reset {}", game.name, starts.join(" "));
        let _ = match (&game.held_out, game.names()) {
            (Some(why), _) => writeln!(out, " ({why})"),
            (None, Some(names)) if names.exists() => writeln!(out),
            (None, _) => writeln!(out, " (no names map on this machine: addresses only)"),
        };
    }
    out
}

fn map_of(game: &GameEntry) -> Result<SourceMap, String> {
    match game.names() {
        Some(names) if names.exists() => {
            let rom = book::read(&game.rom())?;
            SourceMap::load(&sha1_hex(&rom), &[names])
        }
        _ => Ok(SourceMap::default()),
    }
}

/// The game as the playthrough's start puts it, before the start's keys.
pub(crate) fn at_the_start(book: &Book) -> Result<Box<Game>, String> {
    let mut game = game::boot(book::read(&book.game.rom())?);
    if let Some(save) = &book.start.save {
        game::insert_save(&mut game, &book::read(&book::data(save))?);
    }
    if let Some(state) = &book.start.state {
        game::load(&mut game, &book::read(&book::data(state))?)?;
    }
    Ok(game)
}

/// The game as it was at a step's end.
fn at_step(book: &Book, step: usize) -> Result<Box<Game>, String> {
    let mut game = game::boot(book::read(&book.game.rom())?);
    game::load(&mut game, &book.state(step)?)?;
    Ok(game)
}

fn asked(book: &Book, map: &SourceMap, args: &Args) -> Result<Asked, String> {
    let mut asked = Asked {
        watch: args.all("watch"),
        writes: args.all("writes"),
        ..Asked::default()
    };
    if let Some(why) = &book.game.held_out
        && !(args.one("until").is_none()
            && asked.watch.is_empty()
            && asked.writes.is_empty()
            && args.all("calls").is_empty())
    {
        return Err(why.clone());
    }
    for name in args.all("calls") {
        let hex = name.strip_prefix("0x");
        let key = match hex.and_then(|hex| u32::from_str_radix(hex, 16).ok()) {
            Some(key) => key,
            None => {
                let found = expr::named(&map.functions, &name);
                found.ok_or_else(|| unknown(map, &name))?.0
            }
        };
        asked.calls.push((key, name));
    }
    Ok(asked)
}

/// Whether each variable can be read at all, before a long run for it.
fn check(map: &SourceMap, game: &Game, asked: &Asked) -> Result<(), String> {
    for text in asked.watch.iter().chain(&asked.writes) {
        match Place::find(map, game, text) {
            Err(why) if !why.contains("nowhere, now") => return Err(why),
            _ => {}
        }
    }
    asked
        .until
        .as_ref()
        .map_or(Ok(()), |until| until.check(map, game))
}

/// Play, and keep the pictures asked for as one sheet.
fn play(
    game: &mut Game,
    map: &SourceMap,
    keys: &[u16],
    wait: usize,
    look: usize,
    asked: &Asked,
    sheet: &std::path::Path,
) -> Result<(Vec<u16>, Seen, String), String> {
    // A step that ends on a condition ends nobody knows when, so every
    // so many frames are kept and thinned to as many as asked.
    let planned = keys.len() + if asked.until.is_some() { wait } else { 0 };
    let every = planned.div_ceil(240).max(1);
    let wanted = sheet::evenly(look, planned);
    let mut kept = Vec::new();
    let mut last = None;
    let (ran, seen) = game::play(game, map, keys, wait, asked, |n, picture| {
        if wanted.contains(&n) || asked.until.is_some() && n % every == 0 {
            kept.push((n, Box::new(*picture)));
        }
        last = Some((n, Box::new(*picture)));
    })?;
    if let Some(last) = last.filter(|(n, _)| kept.last().is_none_or(|(m, _)| m != n)) {
        kept.push(last);
    }
    let chosen: Vec<_> = sheet::evenly(look.max(1), kept.len())
        .into_iter()
        .map(|n| kept[n - 1].clone())
        .collect();
    if chosen.is_empty() {
        return Ok((ran, seen, String::from("no frame ran")));
    }
    sheet::write(sheet, &chosen)?;
    let full = std::path::absolute(sheet).unwrap_or_else(|_| sheet.to_path_buf());
    let at: Vec<String> = chosen.iter().map(|(n, _)| n.to_string()).collect();
    let said = format!("pictures: {} (frames {})", full.display(), at.join(" "));
    Ok((ran, seen, said))
}

fn listed(out: &mut String, lines: &[String], what: &str) {
    for line in lines.iter().take(LISTED) {
        let _ = writeln!(out, "  {line}");
    }
    if lines.len() > LISTED {
        let _ = writeln!(out, "  … and {} more {what}", lines.len() - LISTED);
    }
}

fn told(asked: &Asked, seen: &Seen) -> String {
    let mut out = String::new();
    if !asked.watch.is_empty() {
        let lines: Vec<String> = seen
            .changes
            .iter()
            .map(|(frame, text, before, after)| {
                format!("frame {frame}: {text}: {before} -> {after}")
            })
            .collect();
        let _ = writeln!(
            out,
            "changes: {}",
            if lines.is_empty() { "none" } else { "" }
        );
        listed(&mut out, &lines, "changes");
    }
    for text in &asked.writes {
        let Some(writers) = seen.writers.get(text) else {
            let _ = writeln!(
                out,
                "writers of {text}: no instruction wrote it (DMA and BIOS copies are not seen)"
            );
            continue;
        };
        let _ = writeln!(out, "writers of {text}:");
        let mut by: Vec<_> = writers.iter().collect();
        by.sort_by_key(|(_, writer)| writer.first_frame);
        let lines: Vec<String> = by
            .iter()
            .map(|(name, writer)| {
                format!(
                    "{name}: {} times from frame {}, last {:#x} by {:#010x}",
                    writer.times, writer.first_frame, writer.last, writer.at
                )
            })
            .collect();
        listed(&mut out, &lines, "writers");
    }
    if !asked.calls.is_empty() {
        let lines: Vec<String> = seen
            .calls
            .iter()
            .map(|(frame, name, r, from)| {
                format!(
                    "frame {frame}: {name}({:#x}, {:#x}, {:#x}, {:#x}) from {from}",
                    r[0], r[1], r[2], r[3]
                )
            })
            .collect();
        let _ = writeln!(out, "calls: {}", if lines.is_empty() { "none" } else { "" });
        listed(&mut out, &lines, "calls");
    }
    out
}

fn picture_hash(game: &Game) -> String {
    format!("{:016x}", game::hash(&game.platform.picture[..]))
}

fn begin(name: &str, game: &str, start: &str) -> Result<String, String> {
    let entry = GameEntry::named(game)?;
    let start = entry.start(start)?;
    let book = Book::create(name, entry, start)?;
    let map = map_of(&book.game)?;
    let mut game = at_the_start(&book)?;
    let keys = keys::parse(&book.start.keys)?;
    let asked = Asked {
        until: match &book.start.until {
            Some(text) => Some(Condition::parse(&map, text)?),
            None => None,
        },
        ..Asked::default()
    };
    let wait = book.start.max.unwrap_or(1200);
    let sheet = book.path(0, ".png");
    let (mut ran, seen, mut pictures) = play(&mut game, &map, &keys, wait, 1, &asked, &sheet)?;
    if let Some(until) = asked.until.as_ref().filter(|_| seen.met.is_none()) {
        return Err(format!(
            "the start {} never came to {:?} in {} frames: {pictures}",
            book.start.name,
            until.text,
            ran.len()
        ));
    }
    if let Some(then) = &book.start.then {
        let keys = keys::parse(then)?;
        let (more, _, last) = play(&mut game, &map, &keys, 0, 1, &Asked::default(), &sheet)?;
        ran.extend(more);
        pictures = last;
    }
    let step = Step {
        from: None,
        keys: book.start.keys.clone(),
        until: book.start.until.clone(),
        input: keys::input(&ran),
        frames: ran.len(),
        hash: picture_hash(&game),
    };
    book.keep(0, &step, &game::state(&mut game))?;
    book.open_for_play()?;
    Ok(format!(
        "{name}: {} from {}, step 0, {} frames in\n{pictures}",
        book.game.name, book.start.name, step.frames
    ))
}

fn go(book: &Book, args: &Args) -> Result<String, String> {
    let from = args.number("from")?.unwrap_or_else(|| book.last());
    let text = args.one("keys").unwrap_or_default();
    let keys = keys::parse(text)?;
    if keys.is_empty() && args.one("until").is_none() {
        return Err(String::from(
            "say what to press (--keys) or what to wait for (--until)",
        ));
    }
    let map = map_of(&book.game)?;
    let mut game = at_step(book, from)?;
    let mut asked = asked(book, &map, args)?;
    asked.until = match args.one("until") {
        Some(text) => Some(Condition::parse(&map, text)?),
        None => None,
    };
    check(&map, &game, &asked)?;
    let n = book.last() + 1;
    let wait = args.number("max")?.unwrap_or(WAIT).min(keys::MAX_FRAMES);
    let look = args.number("look")?.unwrap_or(LOOK).clamp(1, 24);
    let sheet = book.path(n, ".png");
    let (ran, seen, pictures) = play(&mut game, &map, &keys, wait, look, &asked, &sheet)?;
    let step = Step {
        from: Some(from),
        keys: text.to_string(),
        until: asked.until.as_ref().map(|until| until.text.clone()),
        input: keys::input(&ran),
        frames: ran.len(),
        hash: picture_hash(&game),
    };
    book.keep(n, &step, &game::state(&mut game))?;
    let mut out = format!("step {n}, on from step {from}: {} frames", step.frames);
    if let Some(until) = &asked.until {
        let _ = match seen.met {
            Some(frame) => write!(out, ", until {} held after frame {frame}", until.text),
            None => write!(out, ", and {} NEVER held", until.text),
        };
    }
    let _ = write!(out, "\n{pictures}\n{}", told(&asked, &seen));
    Ok(out)
}

fn ask(book: &Book, args: &Args) -> Result<String, String> {
    let n = args.number("step")?.unwrap_or_else(|| book.last());
    let map = map_of(&book.game)?;
    let mut out = String::new();
    let read = args.all("read");
    if !read.is_empty() {
        if let Some(why) = &book.game.held_out {
            return Err(why.clone());
        }
        let game = at_step(book, n)?;
        let _ = writeln!(out, "at the end of step {n}:");
        for text in &read {
            let value = match Place::find(&map, &*game, text) {
                Ok(place) => place.show(&map, &*game),
                Err(why) => why,
            };
            let _ = writeln!(out, "  {text} = {value}");
        }
    }
    let asked = asked(book, &map, args)?;
    let look = args.number("look")?;
    if asked.watch.is_empty() && asked.writes.is_empty() && asked.calls.is_empty() && look.is_none()
    {
        return match out.is_empty() {
            true => Err(String::from(
                "ask something: --read, --watch, --writes, --calls or --look",
            )),
            false => Ok(out),
        };
    }
    let sheet = book.path(n, "-again.png");
    let (seen, pictures) = again(
        book,
        &map,
        n,
        &asked,
        look.unwrap_or(LOOK).clamp(1, 24),
        &sheet,
    )?;
    let _ = write!(out, "step {n} again\n{pictures}\n{}", told(&asked, &seen));
    Ok(out)
}

/// Play step `n` again from where it began.
fn again(
    book: &Book,
    map: &SourceMap,
    n: usize,
    asked: &Asked,
    look: usize,
    sheet: &std::path::Path,
) -> Result<(Seen, String), String> {
    let step = book.step(n)?;
    let mut game = match step.from {
        Some(from) => at_step(book, from)?,
        None => at_the_start(book)?,
    };
    check(map, &game, asked)?;
    let keys = keys::from_input(&step.input, step.frames)?;
    let (_, seen, pictures) = play(&mut game, map, &keys, 0, look, asked, sheet)?;
    let now = picture_hash(&game);
    if now != step.hash {
        return Err(format!(
            "step {n} played again ends on another picture ({now}, was {}): gbaa's code changed since it was played",
            step.hash
        ));
    }
    Ok((seen, pictures))
}

fn code(book: &Book, args: &Args) -> Result<String, String> {
    if let Some(why) = &book.game.held_out {
        return Err(why.clone());
    }
    let n = args.number("step")?.ok_or("say which --step")?;
    let not = match (args.number("not")?, book.step(n)?.from) {
        (Some(not), _) | (None, Some(not)) => not,
        (None, None) => return Err(String::from("step 0 has none before it: say --not STEP")),
    };
    let map = map_of(&book.game)?;
    if map.functions.is_empty() {
        return Err(format!(
            "{} has no names map to know functions by",
            book.game.name
        ));
    }
    let asked = Asked {
        functions: true,
        ..Asked::default()
    };
    let ran = |step: usize| {
        let sheet = book.path(step, "-again.png");
        again(book, &map, step, &asked, 1, &sheet).map(|(seen, _)| seen.functions)
    };
    let (with, without) = (ran(n)?, ran(not)?);
    let lines: Vec<String> = with
        .difference(&without)
        .map(|key| {
            let item = &map.functions[key];
            let file = item.src.as_deref().or(item.file.as_deref()).unwrap_or("");
            format!("{key:#010x} {} {file}", item.name)
        })
        .collect();
    let mut out = format!(
        "step {n} ran {} functions, step {not} {}; {} only step {n} ran:\n",
        with.len(),
        without.len(),
        lines.len()
    );
    // More than a screenful is no answer to read: keep it in a file too.
    if lines.len() > LISTED {
        let path = book.path(n, &format!("-not-{not}.txt"));
        std::fs::write(&path, lines.join("\n")).map_err(|e| format!("{}: {e}", path.display()))?;
        let _ = writeln!(out, "  (all of them: {})", path.display());
    }
    listed(&mut out, &lines, "functions");
    Ok(out)
}

fn compared(book: &Book, args: &Args) -> Result<String, String> {
    let n = args.number("step")?.unwrap_or_else(|| book.last());
    let found = compare::with_mgba(book, n)?;
    let mut out = format!("{} frames up to step {n} against mGBA's: ", found.frames);
    let kinds = [
        (found.shifted, "match within 8 frames"),
        (found.different, "sampled frames differ"),
        (found.rounded, "within one color level per channel"),
        (
            found.unseen,
            "unresolved (sampled at most 200 unmatched frames)",
        ),
    ];
    let said: Vec<String> = kinds
        .iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}"))
        .collect();
    match (said.is_empty(), &found.real) {
        (true, None) => out.push_str("the same all along"),
        (true, _) => {}
        _ => out.push_str(&said.join("; ")),
    }
    let Some((frame, pixels, path)) = &found.real else {
        return Ok(out);
    };
    let path = std::path::absolute(path).unwrap_or_else(|_| path.clone());
    let _ = write!(
        out,
        "\nFirst sampled difference at frame {frame}: {pixels} pixels from the closest mGBA frame.\nours, mGBA's nearest, and where they differ: {}",
        path.display()
    );
    Err(out)
}

fn route(book: &Book, args: &Args) -> Result<String, String> {
    if book.start.save.is_some() || book.start.state.is_some() {
        return Err(String::from(
            "a route file starts from reset or a state it names: play this from reset",
        ));
    }
    let n = args.number("step")?.unwrap_or_else(|| book.last());
    let found = compare::with_mgba(book, n)?;
    let way = book.way_to(n)?;
    let mut held = Vec::new();
    let mut points = String::new();
    for (at, step) in &way {
        held.extend(keys::from_input(&step.input, step.frames)?);
        let frame = held.len();
        if frame == 0 || step.frames == 0 {
            continue;
        }
        let theirs = format!("{:016x}", found.theirs[frame - 1]);
        let _ = write!(
            points,
            "\n# {}\n[[checkpoint]]\nname = \"step-{at}\"\nframe = {frame}\nhash = \"{}\"\n",
            step.keys.replace(['\n', '\r'], " "),
            step.hash
        );
        if theirs != step.hash {
            let _ = write!(
                points,
                "mgba_hash = \"{theirs}\"\nmgba_why = \"TODO: say why, after looking at both\"\n"
            );
        }
    }
    let rom = book.game.rom();
    let home = std::env::var("HOME").unwrap_or_default();
    let rom = rom.to_string_lossy().replace(&home, "$HOME");
    let mut out = format!(
        "# {} by `gbaa-play route`; name the checkpoints.\nrom = {rom:?}\n",
        book.game.name
    );
    let input = keys::input(&held);
    for press in input.split(',').filter(|press| !press.is_empty()) {
        let (button, at) = press.split_once('@').expect("input writes button@");
        let (at, hold) = at.split_once('+').expect("input writes +frames");
        let _ = write!(out, "\n[[press]]\nbutton = \"{button}\"\nat = {at}\n");
        if hold != keys::TAP.to_string() {
            let _ = writeln!(out, "hold = {hold}");
        }
    }
    out.push_str(&points);
    Ok(out)
}

fn log(book: &Book) -> Result<String, String> {
    let mut out = format!("{} from {}\n", book.game.name, book.start.name);
    for n in 0..=book.last() {
        let step = book.step(n)?;
        let from = step
            .from
            .map_or(String::from("start"), |from| format!("from {from}"));
        let _ = write!(out, "{n}: {from}, {} frames: {}", step.frames, step.keys);
        if let Some(until) = &step.until {
            let _ = write!(out, " until {until}");
        }
        out.push('\n');
    }
    Ok(out)
}
