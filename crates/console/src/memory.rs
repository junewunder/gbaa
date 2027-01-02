//! The machine's memory, an access at a time: what isn't work RAM does
//! something, or isn't there.

use crate::{EWRAM, Machine, rom};
use runtime::{bus::Cart, hw};

/// Where a work RAM address is in the machine's: its copies too.
pub fn ram_at(a: u32) -> Option<usize> {
    match a >> 24 {
        2 => Some((a & 0x3_FFFF) as usize),
        3 => Some(EWRAM + (a & 0x7FFF) as usize),
        _ => None,
    }
}

/// The BIOS's size: past it there is no memory.
const BIOS_SIZE: u32 = 0x4000;

/// Code outside the BIOS reads the last opcode fetched from it.
fn bios_read(g: &Machine, a: u32, n: u32) -> u32 {
    match n {
        1 => (g.bios_latch >> ((a & 3) * 8)) & 0xFF,
        2 => (g.bios_latch >> ((a & 2) * 8)) & 0xFFFF,
        _ => g.bios_latch,
    }
}

/// VRAM's offset for `a`, or `None` in the bitmap modes' dead window (the
/// play build's `Bus::vram_offset`).
fn vram_at(g: &Machine, a: u32) -> Option<usize> {
    let o = (a & 0x1_FFFF) as usize;
    if o < 0x1_8000 {
        Some(o)
    } else if o < 0x1_C000 && g.hw.ppu.dispcnt.0 & 7 >= 3 {
        None
    } else {
        Some(o - 0x8000)
    }
}

/// The I/O offset of `a` (`0x0400_0000` on), not wrapped: past 0x3FF
/// the play build maps nothing, so [`io_unused`] takes it.
fn io_at(a: u32) -> u32 {
    a & 0x00FF_FFFF
}

/// I/O offsets the hardware has nothing at, or that the library doesn't
/// keep and the game only writes (a word store's high half): reads give 0,
/// writes go nowhere.
fn io_unused(o: u32) -> bool {
    matches!(
        o,
        0x0056..=0x005E
            | 0x00A8..=0x00AE
            | 0x00E0..=0x00FE
            | 0x0110..=0x011E
            | 0x0206
            | 0x020A
            | 0x020C..=0x02FF
            | 0x0302..
    )
}

fn io_read16(g: &mut Machine, o: u32) -> u32 {
    if io_unused(o) {
        return 0;
    }
    g.hw.read16(o) as u32
}

fn io_write16(g: &mut Machine, o: u32, v: u32) {
    if io_unused(o) {
        return;
    }
    if o == runtime::io::reg::IME {
        return hw::write_ime(g, v as u16);
    }
    // An immediate DMA runs in the store, through the program's memory.
    if (hw::dma_regs::DMA_START..hw::dma_regs::DMA_END).contains(&o) {
        return hw::write_dma(g, o, v as u16);
    }
    hw::write_io(g, o, v as u16);
}

/// A ROM halfword the program loads: the GPIO port's registers once it
/// has taken a store, as runtime::bus's.
fn rom_half(g: &Machine, o: usize) -> u32 {
    g.hw.gpio.read(o).map_or_else(|| rom16(o), u32::from)
}

/// Past its end the bus reads the address.
fn rom16(o: usize) -> u32 {
    match rom().get(o..o + 2) {
        Some(b) => u16::from_le_bytes([b[0], b[1]]) as u32,
        None => (o as u32 >> 1) & 0xFFFF,
    }
}

/// Whether `a` reaches the EEPROM: all of `0D` behind a ROM of up to
/// 16 MB, its last 256 bytes behind a larger one (the play build's
/// `Bus::eeprom_at`).
pub fn eeprom_at(g: &Machine, a: u32) -> bool {
    cart(g).eeprom_at(a)
}

pub fn cart(g: &Machine) -> Cart {
    Cart {
        len: rom().len(),
        eeprom: g.hw.save.kind == runtime::save::Kind::Eeprom,
    }
}

/// What a load gives where there is no memory. The cartridge gives the
/// opcode it fetched last, two after the load's own, and no load here knows
/// its place in the code; nor does the play build's compiled code, whose bus
/// gives this too (`Bus::open_bus` at `Timing::Native`).
const OPEN_BUS: u32 = 0;

pub fn ld8(g: &mut Machine, a: u32) -> u32 {
    if let Some(o) = ram_at(a) {
        return g.ram[o] as u32;
    }
    match a >> 24 {
        4 => (io_read16(g, io_at(a) & !1) >> ((a & 1) * 8)) & 0xFF,
        5 => g.hw.ppu.palette[(a & 0x3FF) as usize] as u32,
        6 => vram_at(g, a).map_or(0, |o| g.hw.ppu.vram[o] as u32),
        7 => g.hw.ppu.oam[(a & 0x3FF) as usize] as u32,
        8..=0xD => {
            let o = (a & 0x1FF_FFFF) as usize;
            (rom_half(g, o & !1) >> ((o & 1) * 8)) & 0xFF
        }
        0 if a < BIOS_SIZE => bios_read(g, a, 1),
        0xE | 0xF => g.hw.save.read(a as u16) as u32,
        _ => OPEN_BUS,
    }
}

pub fn ld16(g: &mut Machine, a: u32) -> u32 {
    if let Some(o) = ram_at(a) {
        return g.ram[o] as u32 | (g.ram[o + 1] as u32) << 8;
    }
    let le = |m: &[u8], o: usize| u16::from_le_bytes([m[o], m[o + 1]]) as u32;
    match a >> 24 {
        4 => io_read16(g, io_at(a) & !1),
        5 => le(&g.hw.ppu.palette, (a & 0x3FE) as usize),
        6 => vram_at(g, a).map_or(0, |o| le(&g.hw.ppu.vram, o)),
        7 => le(&g.hw.ppu.oam, (a & 0x3FE) as usize),
        0xD if eeprom_at(g, a) => g.hw.save.eeprom_status() as u32,
        8..=0xD => rom_half(g, (a & 0x1FF_FFFE) as usize),
        0 if a < BIOS_SIZE => bios_read(g, a, 2),
        // The save has an 8-bit bus: wider loads see the byte repeated.
        0xE | 0xF => g.hw.save.read((a & !1) as u16) as u32 * 0x0101,
        _ => OPEN_BUS,
    }
}

pub fn ld32(g: &mut Machine, a: u32) -> u32 {
    if let Some(o) = ram_at(a) {
        return (0..4).fold(0, |v, i| v | (g.ram[o + i] as u32) << (8 * i));
    }
    match a >> 24 {
        4 => {
            let o = io_at(a) & !3;
            io_read16(g, o) | io_read16(g, o + 2) << 16
        }
        5..=7 => ld16(g, a) | ld16(g, a.wrapping_add(2)) << 16,
        // ROM (the EEPROM answers halfword loads only, as the play build's).
        8..=0xD => {
            rom_half(g, (a & 0x1FF_FFFE) as usize)
                | rom_half(g, (a.wrapping_add(2) & 0x1FF_FFFE) as usize) << 16
        }
        0xE | 0xF => g.hw.save.read((a & !3) as u16) as u32 * 0x0101_0101,
        0 if a < BIOS_SIZE => bios_read(g, a, 4),
        _ => OPEN_BUS,
    }
}

pub fn st8(g: &mut Machine, a: u32, v: u32) {
    let v = v as u8;
    if let Some(o) = ram_at(a) {
        g.ram[o] = v;
        return;
    }
    match a >> 24 {
        // POSTFLG and HALTCNT (only one halts), a sound or timer register: a byte, as the play build's bus.
        4 if io_at(a) & !1 == runtime::io::reg::POSTFLG => hw::write_postflg8(g, io_at(a), v),
        4 if !io_unused(io_at(a) & !1) && hw::write_io8(g, io_at(a), v) => {}
        4 => {
            let o = io_at(a);
            let shift = (o & 1) * 8;
            // IF: a 1 acknowledges, so the other byte writes 0s.
            let keep = if o & !1 == runtime::io::reg::IF || io_unused(o & !1) {
                0
            } else {
                g.hw.raw16(o & !1) as u32 & !(0xFF << shift)
            };
            io_write16(g, o & !1, keep | (v as u32) << shift);
        }
        // Palette and VRAM take a byte store as a halfword of it.
        5 => {
            let o = (a & 0x3FE) as usize;
            g.hw.ppu.palette[o..o + 2].copy_from_slice(&[v, v]);
        }
        6 => {
            let bg_end = if g.hw.ppu.dispcnt.0 & 7 >= 3 {
                0x1_4000
            } else {
                0x1_0000
            };
            if let Some(o) = vram_at(g, a).filter(|&o| o < bg_end) {
                let o = o & !1;
                g.hw.ppu.vram[o..o + 2].copy_from_slice(&[v, v]);
            }
        }
        0xE | 0xF => g.hw.save.write(a as u16, v),
        // OAM ignores byte stores; the BIOS and ROM take none.
        _ => {}
    }
}

pub fn st16(g: &mut Machine, a: u32, v: u32) {
    let b = (v as u16).to_le_bytes();
    if let Some(o) = ram_at(a) {
        (g.ram[o], g.ram[o + 1]) = (b[0], b[1]);
        return;
    }
    match a >> 24 {
        4 => io_write16(g, io_at(a) & !1, v & 0xFFFF),
        5 => {
            let o = (a & 0x3FE) as usize;
            g.hw.ppu.palette[o..o + 2].copy_from_slice(&b);
        }
        6 => {
            if let Some(o) = vram_at(g, a) {
                g.hw.ppu.vram[o..o + 2].copy_from_slice(&b);
            }
        }
        7 => {
            let o = (a & 0x3FE) as usize;
            g.hw.ppu.oam[o..o + 2].copy_from_slice(&b);
        }
        0xD if eeprom_at(g, a) => g.hw.save.eeprom_write(v as u16, 1),
        // The cartridge's GPIO port (its clock), as runtime::bus.
        8 => g.hw.gpio.write(a & 0xFF_FFFE, v as u16),
        // The addressed byte lane at the unaligned address, as runtime::bus;
        // mGBA 0.10.5 drops these stores (units/native-save-600.toml).
        0xE | 0xF => g.hw.save.write(a as u16, b[(a & 1) as usize]),
        _ => {}
    }
}

pub fn st32(g: &mut Machine, a: u32, v: u32) {
    if let Some(o) = ram_at(a) {
        for (i, b) in v.to_le_bytes().into_iter().enumerate() {
            g.ram[o + i] = b;
        }
        return;
    }
    match a >> 24 {
        4 => {
            let o = io_at(a) & !3;
            io_write16(g, o, v & 0xFFFF);
            io_write16(g, o + 2, v >> 16);
        }
        5..=7 => {
            st16(g, a, v & 0xFFFF);
            st16(g, a.wrapping_add(2), v >> 16);
        }
        0xE | 0xF => g.hw.save.write(a as u16, (v >> ((a & 3) * 8)) as u8),
        _ => {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use crate::tests::machine;
    use guest::Game;

    /// What the interpreter's `ldrb`, `ldrh` and `ldr` of `a` give.
    pub fn interpreted(timing: runtime::Timing, latch: u32, a: u32) -> [u32; 3] {
        // Each `r0, [r1]`, and two more for it to fetch.
        const CODE: [u16; 5] = [0x7808, 0x8808, 0x6808, 0x1111, 0x2222];
        static ROM: [u8; 0x200] = {
            // As `gbaa_rom` in every other place.
            let mut rom = [7; 0x200];
            let mut i = 0;
            while i < 2 * CODE.len() {
                rom[0x100 + i] = CODE[i / 2].to_le_bytes()[i % 2];
                i += 1;
            }
            rom
        };
        [0, 2, 4].map(|at| {
            let mut m = runtime::Machine::new(&ROM, runtime::platform::Headless);
            m.set_timing(timing);
            m.bus.bios_latch = latch;
            m.cpu.cpsr |= 0x20;
            (m.cpu.pc, m.cpu.r[1]) = (0x0800_0100 + at, a);
            m.step();
            m.cpu.r[0]
        })
    }

    /// Where there is no memory, or no more of the ROM, loads give what the
    /// interpreter's do in the play build's time, on their alignment and off
    /// it, and so do references; stores do nothing.
    #[test]
    fn no_memory_is_as_the_interpreter_has_it() {
        use guest::Ptr;
        let mut m = machine();
        m.bios_latch = 0xE55E_C002;
        let near = |a: u32| (0..8).map(move |i| a.wrapping_add(i));
        // A pointer made of the BIOS's last opcode, the BIOS's start and end
        // and what is past it, the region after it, one that the sound mixer
        // gets to past a sample's end, and the last address. The cartridge
        // past the ROM's end, in the middle and at the end of each of its
        // three copies.
        let all = [
            0xE55E_C002,
            0,
            0x3FFC,
            0x01FF_FFF0,
            0x1000_0000,
            0x8C86_1550,
            0x0800_01FC,
            0x0886_1550,
            0x09FF_FFFC,
            0x0A00_01FC,
            0x0BFF_FFFC,
            0x0C86_1550,
            0x0DFF_FFF8,
            0xFFFF_FFF8,
        ];
        for a in all.into_iter().flat_map(near) {
            let theirs = interpreted(runtime::Timing::Native, m.bios_latch, a);
            let mut g = m.game(0);
            let ours = |g: &mut Game| {
                let half = Ptr::<[u8; 2]>::at(a & !1).load(g);
                let half = u16::from_le_bytes(half) as u32;
                [
                    Ptr::<u8>::at(a).load(g) as u32,
                    half.rotate_right(8 * (a & 1)),
                    Ptr::<u32>::at(a).load(g),
                ]
            };
            assert_eq!(ours(&mut g), theirs, "at {a:#x}");
            Ptr::<u8>::at(a).store(0x55, &mut g);
            Ptr::<u16>::at(a & !1).store(0x5555, &mut g);
            Ptr::<u32>::at(a & !3).store(0x5555_5555, &mut g);
            assert_eq!(ours(&mut g), theirs, "at {a:#x}, written");
            assert_eq!(g[Ptr::<u8>::at(a)] as u32, theirs[0]);
            assert_eq!(Ptr::<i8>::at(a).load(&mut g), theirs[0] as i8);
            if a.is_multiple_of(4) {
                g[Ptr::<u32>::at(a)] = 0x5555_5555;
                assert_eq!(g[Ptr::<u16>::at(a)] as u32, theirs[1]);
                assert_eq!(g[Ptr::<u32>::at(a)], theirs[2]);
            }
        }
        assert!(m.ram.iter().all(|&b| b == 0));
    }

    /// Each load and store that is for nobody is counted where it is, a null
    /// pointer's too, and what is stored to the cartridge or read past it.
    #[test]
    fn what_goes_nowhere_is_counted() {
        use guest::Ptr;
        use native_record::nowhere::block;
        let mut m = machine();
        let mut g = m.game(0);
        let count = |a: u32| {
            let all = native_host::so_far_nowhere();
            all.0.get(&(block(a), block(a))).map_or(0, |p| p.times)
        };
        // Each where no other test here is.
        for (a, load) in [
            (0x0000_2100, 1),
            (0xE44E_C004, 1),
            (0x0400_7704, 1),
            (0x0977_0000, 1),
            (0x0800_0010, 0),
        ] {
            let had = count(a);
            _ = Ptr::<u8>::at(a).load(&mut g);
            _ = g[Ptr::<[u16; 2]>::at(a)];
            assert_eq!(count(a) - had, 2 * load, "at {a:#x}");
            Ptr::<u8>::at(a).store(1, &mut g);
            if a >> 24 != 4 {
                let had = count(a);
                g[Ptr::<[u16; 2]>::at(a)] = [1, 2];
                assert!(count(a) > had, "at {a:#x}");
            }
            assert!(count(a) > 2 * load, "at {a:#x}");
        }
        // One of many blocks says all of them: who reads only a part is no
        // one to ask.
        _ = g[Ptr::<[u16; 0x180]>::at(0x3300_0000)];
        let all = native_host::so_far_nowhere();
        assert_eq!(all.0[&(0x33_0000, 0x33_0002)].times, 1);
    }

    /// What is not as the cartridge has it: that gives an opcode.
    #[test]
    fn the_cartridge_gives_an_opcode_where_no_memory_is() {
        let exact = interpreted(runtime::Timing::Exact, 0, 0xE55E_C008);
        assert_eq!(exact, [0x08, 0x1111, 0x2222_2222]);
    }
}
