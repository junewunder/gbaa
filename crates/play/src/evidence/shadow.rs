//! Beside the console's memory, each halfword's origin: the ROM address its
//! value was copied or unpacked from, and who had it put there.

const SIZES: [usize; 5] = [0x4_0000, 0x8000, 0x400, 0x1_8000, 0x400];

/// Where a value came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Src {
    /// The address in ROM of the value, or of the packed data it was in. 0:
    /// it came from no ROM data that we saw.
    pub rom: u32,
    /// 0 for a copy; else one more than its place in the unpacked data.
    pub at: u32,
}

impl Src {
    pub fn known(self) -> bool {
        self.rom != 0
    }

    pub fn packed(self) -> bool {
        self.at != 0
    }

    /// The value `bytes` further in the same data.
    pub fn plus(self, bytes: u32) -> Src {
        match self {
            Src { rom: 0, .. } => self,
            Src { rom, at: 0 } => Src {
                rom: rom + bytes,
                at: 0,
            },
            Src { rom, at } => Src {
                rom,
                at: at + bytes,
            },
        }
    }
}

pub struct Shadow {
    pub src: Vec<Src>,
    /// Who wrote it, a context of the recorder's. 0: nobody yet.
    pub by: Vec<u32>,
}

impl Shadow {
    pub fn new() -> Shadow {
        let size = SIZES.iter().sum::<usize>() / 2;
        Shadow {
            src: vec![Src::default(); size],
            by: vec![0; size],
        }
    }

    /// The place of the halfword at `addr`, in the memories that have one.
    pub fn slot(addr: u32) -> Option<usize> {
        let a = addr as usize;
        let (region, at) = match addr >> 24 {
            2 => (0, a % SIZES[0]),
            3 => (1, a % SIZES[1]),
            5 => (2, a % SIZES[2]),
            // The last 32 KB show twice in each 128.
            6 => (3, {
                let at = a % 0x2_0000;
                if at < SIZES[3] { at } else { at - 0x8000 }
            }),
            7 => (4, a % SIZES[4]),
            _ => return None,
        };
        Some((SIZES[..region].iter().sum::<usize>() + at) / 2)
    }

    /// The origin of the halfword at `addr`, ROM itself included.
    pub fn src(&self, addr: u32) -> Src {
        if (0x08..0x0e).contains(&(addr >> 24)) {
            return Src {
                rom: addr & 0x01ff_fffe | 0x0800_0000,
                at: 0,
            };
        }
        Shadow::slot(addr).map_or(Src::default(), |slot| self.src[slot])
    }

    pub fn by(&self, addr: u32) -> u32 {
        Shadow::slot(addr).map_or(0, |slot| self.by[slot])
    }

    pub fn set(&mut self, addr: u32, src: Src, by: u32) {
        if let Some(slot) = Shadow::slot(addr) {
            self.src[slot] = src;
            self.by[slot] = by;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_memory_has_places_of_its_own_and_its_mirrors_share_them() {
        let firsts = [2, 3, 5, 6, 7].map(|n| Shadow::slot(n << 24).unwrap());
        assert!(firsts.is_sorted_by(|a, b| a < b));
        assert_eq!(Shadow::slot(0x0701_07fe), Shadow::slot(0x0700_03fe));
        assert_eq!(Shadow::slot(0x0601_8000), Shadow::slot(0x0601_0000));
        assert_eq!(Shadow::slot(0x0400_0000), None);
        let last = Shadow::slot(0x0700_03fe).unwrap();
        assert_eq!(last + 1, Shadow::new().src.len());
    }

    #[test]
    fn a_step_on_stays_in_the_same_data() {
        let raw = Shadow::new().src(0x0a00_0100);
        assert_eq!(raw.rom, 0x0800_0100, "the cartridge's other mirrors");
        assert_eq!(raw.plus(2).rom, 0x0800_0102);
        let packed = Src { rom: 8, at: 1 };
        assert_eq!(packed.plus(32), Src { rom: 8, at: 33 });
        assert_eq!(Src::default().plus(2), Src::default());
    }
}
