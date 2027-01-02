//! What a program says at its end of its loads and stores where it has no
//! memory, through a null pointer too. They do what the play build's do, so
//! nothing stops at one; a wrong address may be behind it, though.

/// How often, and where the first was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nowhere {
    pub times: u64,
    pub first: u32,
    /// The function that the first was in, as its print is called.
    pub function: String,
}

const PREFIX: &str = "gbaa-nowhere";

impl Nowhere {
    /// The line on stderr, without its line end.
    pub fn line(&self) -> String {
        format!(
            "{PREFIX}\t{}\t{:#010x}\t{}",
            self.times, self.first, self.function
        )
    }

    /// The line in a program's stderr, if it has one.
    pub fn find(stderr: &str) -> Option<Nowhere> {
        stderr.lines().rev().find_map(|l| {
            let mut it = l.split('\t');
            (it.next()? == PREFIX).then_some(())?;
            Some(Nowhere {
                times: it.next()?.parse().ok()?,
                first: u32::from_str_radix(it.next()?.strip_prefix("0x")?, 16).ok()?,
                function: it.next()?.into(),
            })
        })
    }
}

#[test]
fn a_line_reads_back() {
    let n = Nowhere {
        times: 12,
        first: 0xE55E_C006,
        function: "Show".into(),
    };
    let all = format!("a word\n{}\nmore\n", n.line());
    assert_eq!(Nowhere::find(&all), Some(n));
    assert_eq!(Nowhere::find("a word\n"), None);
}
