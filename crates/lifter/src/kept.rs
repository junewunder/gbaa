//! What the factory's cache keeps of what this tool works out, each thing
//! under its own key: wf's `kept_results`, which starts the harness for it.
//!
//! The key of a thing has to have all that the thing goes by, but for what
//! the shelf's name has for all of them.

use codegen::pass_cache::factory;
use kept_results::{Harness, Results};
use serde::{Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;

pub type Key = [u8; 32];

/// Makes what wasn't there, in the order it is asked for. It is called more
/// than once if that is much: what a run has made by then, a stop leaves.
pub type Make<'a, K, T> = &'a mut dyn FnMut(&[K]) -> Result<Vec<T>, String>;

/// What one who wants only a few things does if someone is making others of
/// the same shelf.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Few {
    /// Makes them: each costs little, and the others may take long.
    Make,
    /// Waits: they are most likely the same.
    Wait,
}

/// What is there of `want` on the shelf `shelf`; the rest is made by `make`,
/// in the order of the keys it gets, and kept.
pub fn get<T: Serialize + DeserializeOwned>(
    shelf: &str,
    want: &[Key],
    few: Few,
    make: Make<Key, T>,
) -> Result<BTreeMap<Key, T>, String> {
    let (name, scope) = shelf.split_once('/').ok_or("a shelf is NAME/SCOPE")?;
    let harness = factory().map_or_else(Harness::none, |f| {
        Harness::program(".", &f.program).state_dir(&f.state)
    });
    let mut results = Results::named(&format!("gbaa-{name}")).value("scope", scope);
    if few == Few::Wait {
        results = results.waits_for_another();
    }
    let got = results
        .each(&harness, want, |keys| make(&keys))
        .map_err(|e| e.to_string())?;
    if let (Some(why), Some(_)) = (got.not_kept, factory()) {
        eprintln!("gbaa-read: not all of this is kept: {why}");
    }
    Ok(want.iter().copied().zip(got.results).collect())
}
