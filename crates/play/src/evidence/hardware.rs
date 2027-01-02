//! The parts of the console a function can touch, as bits of a [`Parts`].

use runtime::io::reg;

/// A set of [`NAMES`].
pub type Parts = u64;

/// The I/O registers from each offset on, up to the next.
const REGISTERS: [(u32, &str); 24] = [
    (reg::DISPCNT, "DISPCNT"),
    (reg::DISPSTAT, "DISPSTAT"),
    (reg::VCOUNT, "VCOUNT"),
    (reg::BG0CNT, "BGxCNT"),
    (reg::BG0HOFS, "BG scroll"),
    (reg::BG2PA, "BG rotation"),
    (reg::WIN0H, "windows"),
    (reg::MOSAIC, "MOSAIC"),
    (reg::BLDCNT, "blending"),
    (0x060, "sound"),
    (reg::DMA0SAD, "DMA"),
    (reg::TM0CNT_L, "timers"),
    (reg::SIOMULTI0, "link cable"),
    (reg::KEYINPUT, "KEYINPUT"),
    (reg::KEYCNT, "KEYCNT"),
    (reg::RCNT, "link cable"),
    (reg::IE, "interrupts"),
    (reg::WAITCNT, "WAITCNT"),
    (reg::IME, "interrupts"),
    (reg::POSTFLG, "POSTFLG"),
    // What isn't a register, by its first address.
    (0x0500_0000, "palette"),
    (0x0600_0000, "background VRAM"),
    (0x0601_0000, "sprite VRAM"),
    (0x0700_0000, "OAM"),
];
const SAVE: u32 = 24;
/// The BIOS calls that say something, by number.
const BIOS: [(u32, &str); 15] = [
    (0x00, "BIOS reset"),
    (0x01, "BIOS reset"),
    (0x02, "BIOS halt"),
    (0x04, "BIOS wait for interrupt"),
    (0x05, "BIOS wait for V-blank"),
    (0x06, "BIOS divide"),
    (0x07, "BIOS divide"),
    (0x08, "BIOS square root"),
    (0x09, "BIOS arctangent"),
    (0x0a, "BIOS arctangent"),
    (0x0b, "BIOS copy"),
    (0x0c, "BIOS copy"),
    (0x0e, "BIOS rotation"),
    (0x0f, "BIOS rotation"),
    (0x25, "BIOS multiboot"),
];
const UNPACK: u32 = SAVE + 1;
const FIRST_BIOS: u32 = UNPACK + 1;

/// The part at an address, none for RAM and ROM.
pub fn at(addr: u32) -> Parts {
    let key = match addr >> 24 {
        4 => addr & 0xffff,
        5 | 7 => addr & 0xff00_0000,
        6 => addr & 0xff01_0000,
        0xe | 0xf => return 1 << SAVE,
        _ => return 0,
    };
    let after = REGISTERS.partition_point(|(from, _)| *from <= key);
    1 << (after - 1)
}

/// A BIOS call's.
pub fn bios(number: u32) -> Parts {
    if (0x10..=0x18).contains(&number) {
        return 1 << UNPACK;
    }
    let i = BIOS.iter().position(|(n, _)| *n == number);
    i.map_or(0, |i| 1 << (FIRST_BIOS + i as u32))
}

/// Their names, each once.
pub fn names(parts: Parts) -> Vec<&'static str> {
    let mut out: Vec<&str> = Vec::new();
    for bit in (0..64).filter(|bit| parts >> bit & 1 == 1) {
        let name = match bit {
            _ if bit < SAVE => REGISTERS[bit as usize].1,
            SAVE => "save memory",
            UNPACK => "BIOS unpacking",
            _ => BIOS[(bit - FIRST_BIOS) as usize].1,
        };
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_has_the_part_it_is_in() {
        let name = |addr| names(at(addr)).join(" ");
        assert_eq!(name(0x0400_0000), "DISPCNT");
        assert_eq!(name(0x0400_0016), "BG scroll");
        assert_eq!(name(0x0400_00c6), "DMA");
        assert_eq!(name(0x0400_0134), "link cable");
        assert_eq!(name(0x0500_0200), "palette");
        assert_eq!(name(0x0600_ffff), "background VRAM");
        assert_eq!(name(0x0601_7000), "sprite VRAM");
        assert_eq!(name(0x0e00_0000), "save memory");
        assert_eq!(name(0x0300_0000), "");
        assert!(REGISTERS.is_sorted());
    }

    #[test]
    fn two_registers_of_one_name_are_said_once() {
        assert_eq!(
            names(at(0x0400_0128) | at(0x0400_0134) | bios(0x11) | bios(0x25)),
            ["link cable", "BIOS unpacking", "BIOS multiboot"]
        );
        assert_eq!(bios(0x2a), 0);
    }
}
