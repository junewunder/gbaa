//! What to press, in the order it is pressed, and what each frame then
//! holds.
//!
//! `a` taps A (held [`TAP`] frames, let go for [`GAP`]), `right:32` holds
//! Right for 32 frames and goes straight on, `b+right:32` holds both, and
//! `wait:60` presses nothing for 60. `*N` repeats a word: `a*5`. Words
//! are separated by spaces or commas. A session thinks in this order;
//! `--input`'s absolute frames ([`input`]) are worked out from it.

use runtime::io::key;

/// Frames a tap holds its buttons: as long as `--input`'s press.
pub const TAP: usize = netplay::script::HOLD as usize;
/// Frames a tap then lets go: a game that acts on a new press sees two.
pub const GAP: usize = 14;
/// The most frames one step plays: about a minute of the interpreter.
pub const MAX_FRAMES: usize = 20_000;

const BUTTONS: [(&str, u16); 10] = [
    ("a", key::A),
    ("b", key::B),
    ("select", key::SELECT),
    ("start", key::START),
    ("right", key::RIGHT),
    ("left", key::LEFT),
    ("up", key::UP),
    ("down", key::DOWN),
    ("r", key::R),
    ("l", key::L),
];

/// The buttons held in each frame, first to last.
pub fn parse(text: &str) -> Result<Vec<u16>, String> {
    let mut frames = Vec::new();
    let words = text
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|word| !word.is_empty());
    for word in words {
        let bad = |why: &str| {
            format!(
                "bad key {word:?}: {why}. Write a tap as `a`, a hold as `right:32`, two buttons as `b+right:32`, a pause as `wait:60`, a repeat as `a*5`"
            )
        };
        let count = |text: &str| {
            text.parse::<usize>()
                .ok()
                .filter(|n| (1..=MAX_FRAMES).contains(n))
                .ok_or_else(|| bad("a count is a whole number from 1"))
        };
        let (one, times) = match word.split_once('*') {
            Some((one, times)) => (one, count(times)?),
            None => (word, 1),
        };
        let (names, held) = match one.split_once(':') {
            Some((names, held)) => (names, Some(count(held)?)),
            None => (one, None),
        };
        let mut keys = 0;
        if names != "wait" {
            for name in names.split('+') {
                keys |= BUTTONS
                    .iter()
                    .find(|(button, _)| *button == name)
                    .ok_or_else(|| bad("the buttons are a b select start right left up down r l"))?
                    .1;
            }
        }
        if frames.len() + times * held.unwrap_or(TAP + GAP) > MAX_FRAMES {
            return Err(format!(
                "that is more than {MAX_FRAMES} frames: play it in several steps"
            ));
        }
        for _ in 0..times {
            match held {
                Some(held) => frames.extend(std::iter::repeat_n(keys, held)),
                None if keys == 0 => return Err(bad("say how long to wait")),
                None => {
                    frames.extend(std::iter::repeat_n(keys, TAP));
                    frames.extend(std::iter::repeat_n(0, GAP));
                }
            }
        }
    }
    Ok(frames)
}

/// The same presses as `--input` of gbaa-desktop and mgba-dump takes them,
/// `button@frame+frames`, frames counted from 0. Empty when none is held.
pub fn input(frames: &[u16]) -> String {
    let mut presses = Vec::new();
    for (name, bit) in BUTTONS {
        let mut from = None;
        for (at, held) in frames
            .iter()
            .map(|keys| keys & bit != 0)
            .chain([false])
            .enumerate()
        {
            match (held, from) {
                (true, None) => from = Some(at),
                (false, Some(start)) => {
                    presses.push((start, format!("{name}@{start}+{}", at - start)));
                    from = None;
                }
                _ => {}
            }
        }
    }
    presses.sort();
    let words: Vec<String> = presses.into_iter().map(|(_, press)| press).collect();
    words.join(",")
}

/// [`input`] read back: `frames` frames of it.
pub fn from_input(text: &str, frames: usize) -> Result<Vec<u16>, String> {
    if text.is_empty() {
        return Ok(vec![0; frames]);
    }
    let script = netplay::script::Script::parse(text)?;
    Ok((0..frames as u64).map(|at| script.keys(at)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_is_held_and_let_go_and_a_hold_goes_straight_on() {
        let frames = parse("a right:3 wait:2").unwrap();
        assert_eq!(frames.len(), TAP + GAP + 5);
        assert!(frames[..TAP].iter().all(|&k| k == key::A));
        assert!(frames[TAP..TAP + GAP].iter().all(|&k| k == 0));
        assert_eq!(
            frames[TAP + GAP..],
            [key::RIGHT, key::RIGHT, key::RIGHT, 0, 0]
        );
    }

    #[test]
    fn buttons_together_and_repeats() {
        assert_eq!(parse("b+left:2").unwrap(), [key::B | key::LEFT; 2]);
        assert_eq!(parse("a*3").unwrap().len(), 3 * (TAP + GAP));
        assert_eq!(parse("up:2*2, down:1").unwrap().len(), 5);
    }

    #[test]
    fn what_it_cannot_read_says_how_to_write_it() {
        for bad in ["jump", "a:0", "a*0", "wait", "a+", "right:x", "a:99999"] {
            assert!(parse(bad).unwrap_err().contains("`right:32`"), "{bad}");
        }
        assert!(parse("wait:15000*2").unwrap_err().contains("several steps"));
    }

    #[test]
    fn the_presses_read_back_from_input_as_they_were() {
        let frames = parse("a b+right:4 right:2 wait:3 start").unwrap();
        assert_eq!(
            input(&frames),
            "a@0+6,right@20+6,b@20+4,start@29+6".replace("right@20+6,b@20+4", "b@20+4,right@20+6")
        );
        assert_eq!(from_input(&input(&frames), frames.len()).unwrap(), frames);
        assert_eq!(from_input("", 3).unwrap(), [0; 3]);
    }
}
