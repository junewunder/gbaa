//! A playthrough held against mGBA: the same presses from the same start,
//! picture by picture, and the first one mGBA draws nothing like.

use crate::book::{Book, data};
use crate::game::hash;
use crate::{keys, sheet};
use runtime::platform::{Frame, HEIGHT, WIDTH};
use std::path::{Path, PathBuf};
use std::process::Command;

/// How far apart in time a picture still counts as the same one: a scene's
/// load can take a frame more or less than mGBA's, and a few loads add up.
const NEAR: usize = 8;
/// Pictures looked at, evenly through the run, when no hash of mGBA's near
/// them is theirs.
const LOOKED_AT: usize = 200;

pub struct Compared {
    pub frames: usize,
    /// Frames whose picture mGBA draws too, but up to [`NEAR`] frames away.
    pub shifted: usize,
    /// Frames only a blend's rounding from one of mGBA's near them.
    pub rounded: usize,
    /// Frames between the pictures looked at: nobody saw those.
    pub unseen: usize,
    pub different: usize,
    /// The first picture mGBA draws nothing like near then, by how many
    /// pixels, and where to see both.
    pub real: Option<(usize, usize, PathBuf)>,
    /// mGBA's hash of each frame, from the first.
    pub theirs: Vec<u64>,
}

fn mgba(book: &Book, input: &str, frames: usize, more: &[&str]) -> Result<(), String> {
    let program = "target/release/mgba-dump";
    let mut run = Command::new(program);
    run.arg(book.game.rom())
        .args(["--frames", &frames.to_string()]);
    if !input.is_empty() {
        run.args(["--input", input]);
    }
    if let Some(save) = &book.start.save {
        run.arg("--save").arg(data(save));
    }
    if let Some(state) = &book.start.state {
        run.arg("--state").arg(data(state));
    }
    let done = run.args(more).output().map_err(|e| {
        format!("{program}: {e}. Build it with `cargo build --release -p mgba-dump` (scripts/fetch-mgba.sh gets mGBA)")
    })?;
    if done.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&done.stderr);
    Err(format!("mGBA's run failed: {}", said.trim()))
}

fn hashes(text: &str) -> Result<Vec<u64>, String> {
    text.lines()
        .map(|line| {
            let word = line.rsplit(' ').next().unwrap_or_default();
            u64::from_str_radix(word, 16).map_err(|e| format!("mGBA's hashes: {line:?}: {e}"))
        })
        .collect()
}

fn picture(path: &Path) -> Result<Box<Frame>, String> {
    let why = |e: String| format!("{}: {e}", path.display());
    let file = std::fs::File::open(path).map_err(|e| why(e.to_string()))?;
    let mut png = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .map_err(|e| why(e.to_string()))?;
    let mut bytes = vec![0; 3 * WIDTH * HEIGHT];
    png.next_frame(&mut bytes).map_err(|e| why(e.to_string()))?;
    let five = |byte: u8| u16::from(byte >> 3);
    let pixels: Vec<u16> = bytes
        .as_chunks::<3>()
        .0
        .iter()
        .map(|rgb| five(rgb[0]) | five(rgb[1]) << 5 | five(rgb[2]) << 10)
        .collect();
    pixels
        .into_boxed_slice()
        .try_into()
        .map_err(|_| why(String::from("not a frame's size")))
}

/// Pixels more than one step apart in a channel. One step is mGBA's own
/// rounding of a blend or a fade (memory/mgba-blend-quirks.md).
fn apart(ours: &Frame, theirs: &Frame) -> usize {
    ours.iter()
        .zip(theirs)
        .filter(|&(&a, &b)| sheet::differs(a, b))
        .count()
}

/// The frames, from 1, no further than [`NEAR`] from frame `n` of `of`.
fn near(n: usize, of: usize) -> std::ops::RangeInclusive<usize> {
    n.saturating_sub(NEAR).max(1)..=(n + NEAR).min(of)
}

/// How a frame's hash stands to mGBA's.
#[derive(Debug, PartialEq)]
enum Stands {
    Same,
    Shifted,
    /// None near it is the same: it takes a look.
    Apart,
}

fn stands(n: usize, ours: u64, theirs: &[u64]) -> Stands {
    if theirs.get(n - 1) == Some(&ours) {
        Stands::Same
    } else if near(n, theirs.len()).any(|m| theirs[m - 1] == ours) {
        Stands::Shifted
    } else {
        Stands::Apart
    }
}

pub fn with_mgba(book: &Book, step: usize) -> Result<Compared, String> {
    let way = book.way_to(step)?;
    let mut held = Vec::new();
    for (_, step) in &way {
        held.extend(keys::from_input(&step.input, step.frames)?);
    }
    if held.is_empty() {
        return Err("play a frame before comparing or exporting a route".into());
    }
    let input = keys::input(&held);
    let dir = book.path(step, "-mgba");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let list = dir.join("hashes.txt");
    let as_text = |path: &Path| path.to_string_lossy().into_owned();
    mgba(
        book,
        &input,
        held.len(),
        &["--frame-hashes", &as_text(&list)],
    )?;
    let text = std::fs::read_to_string(&list).map_err(|e| format!("{}: {e}", list.display()))?;
    let theirs = hashes(&text)?;
    if theirs.len() != held.len() {
        return Err(format!(
            "mGBA returned {} frames, expected {}",
            theirs.len(),
            held.len()
        ));
    }

    // Ours from the start again: it also proves the steps join up.
    let mut game = crate::at_the_start(book)?;
    let mut checkpoints = way
        .iter()
        .filter(|(_, step)| step.frames > 0)
        .scan(0, |end, (n, step)| {
            *end += step.frames;
            Some((*end, *n, &step.hash))
        })
        .peekable();
    let (mut shifted, mut rounded, mut unseen) = (0, 0, 0);
    // Sample by time. Identical pictures far apart can have different
    // neighbours in mGBA, so never reuse another frame's verdict.
    let every = held.len().div_ceil(LOOKED_AT);
    let mut looks: Vec<(usize, Box<Frame>)> = Vec::new();
    for (i, &held) in held.iter().enumerate() {
        game.platform.keys = held;
        game.run_frame();
        let picture = &game.platform.picture;
        let ours = hash(&picture[..]);
        if let Some((_, n, want)) = checkpoints.next_if(|(end, ..)| *end == i + 1)
            && format!("{ours:016x}") != *want
        {
            return Err(format!(
                "step {n} replayed from reset ends on a different picture ({ours:016x}, was {want}). Start a new playthrough"
            ));
        }
        match stands(i + 1, ours, &theirs) {
            Stands::Same => {}
            Stands::Shifted => shifted += 1,
            Stands::Apart if looks.last().is_none_or(|(at, _)| at + every <= i + 1) => {
                looks.push((i + 1, picture.clone()));
            }
            Stands::Apart => unseen += 1,
        }
    }
    let mut different = 0;
    let mut real: Option<(usize, usize, PathBuf)> = None;
    if !looks.is_empty() {
        let mut at: Vec<usize> = looks
            .iter()
            .flat_map(|(n, _)| near(*n, held.len()))
            .collect();
        at.sort_unstable();
        at.dedup();
        let list: Vec<String> = at.iter().map(usize::to_string).collect();
        let to = as_text(&dir);
        let frames = at.last().copied().unwrap_or(1);
        let more = ["--dump-at", &list.join(","), "--dump-dir", &to];
        mgba(book, &input, frames, &more)?;
    }
    for (n, ours) in &looks {
        let n = *n;
        let mut nearest: Option<(usize, usize, Box<Frame>)> = None;
        for m in near(n, held.len()) {
            let theirs = picture(&dir.join(format!("frame-{m}.png")))?;
            let pixels = apart(ours, &theirs);
            if nearest.as_ref().is_none_or(|(least, ..)| pixels < *least) {
                nearest = Some((pixels, m, theirs));
            }
        }
        let (pixels, m, theirs) = nearest.expect("a frame is near itself");
        if pixels == 0 {
            rounded += 1;
            continue;
        }
        different += 1;
        if real.is_none() {
            let path = dir.join(format!("ours-mgba-difference-{n}.png"));
            let difference = sheet::difference(&theirs, ours);
            sheet::write(&path, &[(n, ours.clone()), (m, theirs), (n, difference)])?;
            real = Some((n, pixels, path));
        }
    }
    Ok(Compared {
        frames: held.len(),
        shifted,
        rounded,
        unseen,
        different,
        real,
        theirs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_a_few_frames_off_is_only_shifted() {
        let theirs = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        assert_eq!(stands(2, 2, &theirs), Stands::Same);
        assert_eq!(stands(1, 4, &theirs), Stands::Shifted);
        assert_eq!(stands(6, 3, &theirs), Stands::Shifted);
        assert_eq!(stands(1, 11, &theirs), Stands::Apart);
        assert_eq!(stands(6, 12, &theirs), Stands::Apart);
    }

    #[test]
    fn a_blends_rounding_is_no_difference() {
        let ours = [0b00101_00101_00101; WIDTH * HEIGHT];
        let mut theirs = ours;
        theirs[0] = 0b00110_00101_00100;
        assert_eq!(apart(&ours, &theirs), 0);
        theirs[1] = 0b00111_00101_00101;
        assert_eq!(apart(&ours, &theirs), 1);
    }

    #[test]
    fn mgbas_list_of_hashes_reads() {
        assert_eq!(
            hashes("frame 1 hash 00ff\nframe 2 hash 1\n").unwrap(),
            [255, 1]
        );
        assert!(hashes("frame 1 hash x").is_err());
    }
}
