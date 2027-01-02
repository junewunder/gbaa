//! What a program says at its end of its loads and stores where nobody has
//! them, through a null pointer too ([`runtime::bus::Cart::lost`]). They do
//! what the play build's do, so nothing stops at one; a wrong address may be
//! behind it, though.
//!
//! [`runtime::bus::Cart::lost`]: ../../runtime/bus/struct.Cart.html

use std::collections::BTreeMap;

/// The addresses told apart: 256 of them are one.
pub fn block(a: u32) -> u32 {
    a >> 8
}

/// How often, by the first and the last [`block`] asked for at once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Nowhere(pub BTreeMap<(u32, u32), Place>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub times: u64,
    pub first: u32,
    /// The function that the first was in, as its print is called.
    pub function: String,
}

const PREFIX: &str = "gbaa-nowhere";

impl Nowhere {
    pub fn times(&self) -> u64 {
        self.0.values().map(|p| p.times).sum()
    }

    /// Its lines on stderr, one for each place.
    pub fn lines(&self) -> String {
        let line = |(&(from, to), p): (&(u32, u32), &Place)| {
            format!(
                "{PREFIX}\t{from:#x}\t{to:#x}\t{}\t{:#010x}\t{}\n",
                p.times, p.first, p.function
            )
        };
        self.0.iter().map(line).collect()
    }

    /// Those in a program's stderr.
    pub fn find(stderr: &str) -> Nowhere {
        let hex = |s: &str| u32::from_str_radix(s.strip_prefix("0x")?, 16).ok();
        let place = |l: &str| {
            let mut it = l.split('\t');
            (it.next()? == PREFIX).then_some(())?;
            let of = (hex(it.next()?)?, hex(it.next()?)?);
            let place = Place {
                times: it.next()?.parse().ok()?,
                first: hex(it.next()?)?,
                function: it.next()?.into(),
            };
            Some((of, place))
        };
        Nowhere(stderr.lines().filter_map(place).collect())
    }
}

#[test]
fn its_lines_read_back() {
    let place = |times, first, function: &str| Place {
        times,
        first,
        function: function.into(),
    };
    let n = Nowhere(BTreeMap::from([
        ((0, 0), place(3, 4, "Hide")),
        ((0xE5_5EC0, 0xE5_5EC1), place(12, 0xE55E_C006, "Show")),
    ]));
    let all = format!("a word\n{}more\n", n.lines());
    assert_eq!(Nowhere::find(&all), n);
    assert_eq!(Nowhere::find("a word\n"), Nowhere::default());
}
