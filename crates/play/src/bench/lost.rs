//! The ROM's loads and stores that are for nobody, and the lift's against them.
//! A print reads a thing twice or not at all where nothing else can tell, and a
//! struct at once, so the counts may differ, but not where they are: a wrong
//! address is one that the ROM has nothing at.
use crate::game::{Game, Pad};
use native_record::nowhere::{Nowhere, block};
use runtime::{
    bus::Cart,
    debug::{Access, Debugger, Watch},
};
use std::collections::BTreeMap;

/// So many times the ROM's in one place are more than a print makes of the
/// same.
const FAR_MORE: u64 = 4;

/// The ROM's, by [`block`].
pub struct Lost {
    cart: Cart,
    at: BTreeMap<u32, u64>,
}

impl Lost {
    pub fn new(cart: Cart) -> Self {
        let at = BTreeMap::new();
        Self { cart, at }
    }

    /// Runs the game's next frame.
    pub fn frame(&mut self, game: &mut Game) {
        game.run_frame_debug(self);
    }

    pub fn times(&self) -> u64 {
        self.at.values().sum()
    }

    /// Where the lift has far more of them than the ROM, in words.
    pub fn against(&self, lift: &Nowhere) -> Vec<String> {
        let more = lift.0.iter().filter_map(|(&(from, to), p)| {
            let rom: u64 = self.at.range(from..=to).map(|b| b.1).sum();
            (p.times > FAR_MORE * rom).then(|| {
                let (times, first, function) = (p.times, p.first, &p.function);
                format!("{times} times near {first:#010x}, first in {function}, the ROM {rom}")
            })
        });
        more.collect()
    }
}

impl Watch for Lost {
    fn access(&mut self, a: Access) {
        if self.cart.lost(a.addr, a.width, a.write) {
            *self.at.entry(block(a.addr)).or_default() += 1;
        }
    }
}

impl Debugger<Pad> for Lost {
    fn before(&mut self, _: &mut Game) {}
    fn watching(&self) -> bool {
        true
    }
    fn after(&mut self, _: &mut Game) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use native_record::nowhere::Place;

    fn lost(all: &[(u32, usize, bool)]) -> Lost {
        let mut lost = Lost::new(Cart {
            len: 0x1000,
            eeprom: false,
        });
        for &(addr, times, write) in all {
            for _ in 0..times {
                lost.access(Access {
                    write,
                    addr,
                    width: 4,
                    old: 0,
                    new: 0,
                });
            }
        }
        lost
    }

    fn lift(all: &[(u32, u32, u64)]) -> Nowhere {
        let place = |&(first, to, times): &(u32, u32, u64)| {
            let function = "Show".into();
            let place = Place {
                times,
                first,
                function,
            };
            ((block(first), block(to)), place)
        };
        Nowhere(all.iter().map(place).collect())
    }

    /// The total would let the wrong one pass.
    #[test]
    fn each_place_is_held_against_the_roms() {
        let rom = lost(&[(0, 50, false), (0x200, 1, false)]);
        assert_eq!(rom.times(), 51);
        assert!(
            rom.against(&lift(&[(4, 4, 200), (0x204, 0x204, 4)]))
                .is_empty()
        );
        let wrong = rom.against(&lift(&[(4, 4, 50), (0xE55E_C006, 0xE55E_C006, 1)]));
        let why = "1 times near 0xe55ec006, first in Show, the ROM 0";
        assert_eq!(wrong, [why]);
        assert_eq!(rom.against(&lift(&[(4, 4, 201)])).len(), 1);
        assert_eq!(rom.against(&lift(&[(0x204, 0x204, 5)])).len(), 1);
        // A struct that is read at once, of which the ROM loads some.
        assert!(rom.against(&lift(&[(0x104, 0x304, 4)])).is_empty());
    }

    #[test]
    fn the_cartridge_and_the_registers_end_somewhere() {
        let all = [
            (0x0800_0FFC, 1, false),
            (0x0800_1000, 1, false),
            (0x0800_0200, 1, true),
            (0x0400_0200, 1, true),
            (0x0400_0800, 1, true),
            (0x0300_0000, 1, true),
        ];
        let at: Vec<u32> = lost(&all).at.into_keys().collect();
        assert_eq!(at, [0x4_0008, 0x8_0002, 0x8_0010]);
    }
}
