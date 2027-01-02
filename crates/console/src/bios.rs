//! The BIOS's functions, as the play build's do them: their registers as
//! they leave them, and their time.

use crate::memory::{ld8, ld16, ld32, st8, st16, st32};
use crate::{EWRAM, IWRAM, Machine, bank_sp, theirs};
use guest::Game;
use runtime::hw::{self, Exit};

fn four(args: &[u32]) -> [u32; 4] {
    let junk = u32::from_le_bytes(guest::JUNK);
    std::array::from_fn(|i| args.get(i).copied().unwrap_or(junk))
}

#[unsafe(no_mangle)]
fn gbaa_bios(n: u8, args: &[u32], g: &mut Game) -> guest::Left {
    let g = theirs(g);
    let mut r = four(args);
    match n {
        0x01 => register_ram_reset(g, r[0]),
        0x06 => r[0] = hw::bios::div(r[0] as i32, r[1] as i32).0 as u32,
        0x08 => r[0] = hw::bios::sqrt(r[0]),
        0x0A => {
            let (angle, r1) = hw::bios::arc_tan2_of(r[0] as i32, r[1] as i32);
            (r[0], r[1], r[3]) = (angle as u32, r1.map_or(r[1], |a| a as u32), 0x170);
        }
        0x0E | 0x0F => affine_set(g, &mut r, n == 0x0E),
        0x13 => huff(g, &mut r),
        0x14 | 0x15 => rl(g, &mut r, n == 0x15),
        0x19 => sound_bias(g, r[0]),
        0x1F => {
            let x = ld32(g, r[0].wrapping_add(4) & !3);
            r[0] = hw::bios::midi_key2freq(x, r[1], r[2]);
        }
        // The BIOS's sound driver, which nobody has: as in the play build,
        // nothing.
        n if runtime::bios::call::SOUND_DRIVER.contains(&n) => {}
        _ => panic!("BIOS call {n:#x}"),
    }
    done(g);
    r.into()
}

#[unsafe(no_mangle)]
fn gbaa_long_bios(n: u8, args: &[u32], g: &mut Game) -> Result<guest::Left, guest::Exit> {
    let sp = g.sp;
    let g = theirs(g);
    let mut r = four(args);
    let end = match n {
        0x00 => soft_reset(g),
        0x02 | 0x03 => hw::halt(g),
        0x04 => intr_wait(g, sp, r[0] != 0, r[1]).map(|x| r[0] = x),
        0x05 => intr_wait(g, sp, true, 1).map(|x| (r[0], r[1]) = (x, 1)),
        0x0B => cpu_set(g, sp, &mut r),
        0x0C => cpu_fast_set(g, sp, &mut r),
        0x11 | 0x12 => lz77(g, sp, &mut r, n == 0x12),
        // MultiBoot fails at once: nobody is there.
        0x25 => {
            r[0] = 1;
            Ok(())
        }
        _ => panic!("BIOS call {n:#x}"),
    };
    end.map_err(|_| guest::Exit)?;
    done(g);
    Ok(r.into())
}

/// A BIOS call has returned: its memory reads as the opcode after that.
fn done(g: &mut Machine) {
    g.bios_latch = runtime::bus::BIOS_LATCH_AFTER_SWI;
}

/// `IntrWait` (r0: discard old flags, r1: the interrupts to wait for), as
/// the play build's BIOS does it: the flags at `0x0300_7FF8` the game's
/// handler sets, `IME` forced on (straight to `Hw`: the BIOS runs with I
/// set, so it releases nothing), halted until one in `mask` is set. r0.
pub fn intr_wait(g: &mut Machine, sp: u32, discard: bool, mask: u32) -> Result<u32, Exit> {
    const BIOS_IF: u32 = 0x0300_7FF8;
    const IME: u32 = runtime::io::reg::IME;
    let mut check = !discard;
    if discard {
        let f = ld16(g, BIOS_IF);
        st16(g, BIOS_IF, f & !mask);
        g.hw.write16(IME, 1);
    }
    loop {
        if check {
            g.hw.write16(IME, 0);
            let f = ld16(g, BIOS_IF);
            let hit = f & mask;
            if hit != 0 {
                st16(g, BIOS_IF, f ^ hit);
            }
            g.hw.write16(IME, 1);
            if hit != 0 {
                return Ok(hit);
            }
        }
        check = true;
        bank_sp(g, sp);
        hw::halt(g)?;
    }
}

/// `CpuSet` (r0 source, r1 destination, r2 count and mode), as the play
/// build's: the copy or fill, its registers as it leaves them, and its
/// time ([`hw::spend`]).
pub fn cpu_set(g: &mut Machine, sp: u32, r: &mut [u32; 4]) -> Result<(), Exit> {
    if r[0] < 0x0200_0000 {
        return Ok(());
    }
    let count = r[2] & 0x1F_FFFF;
    let fill = r[2] & 1 << 24 != 0;
    let word = r[2] & 1 << 26 != 0;
    let cycles = hw::bios::cpu_set_cycles(g.hw.waitcnt, r[0], r[1], r[2]);
    if word {
        let fill_word = if fill {
            let v = ld32(g, r[0] & !3);
            r[0] = r[0].wrapping_add(4);
            Some(v)
        } else {
            None
        };
        for _ in 0..count {
            let v = match fill_word {
                Some(v) => v,
                None => {
                    let v = ld32(g, r[0] & !3);
                    r[0] = r[0].wrapping_add(4);
                    v
                }
            };
            st32(g, r[1] & !3, v);
            r[1] = r[1].wrapping_add(4);
        }
    } else {
        let (src, dst) = (r[0] & !1, r[1] & !1);
        for i in 0..count {
            let v = ld16(g, if fill { src } else { src.wrapping_add(2 * i) });
            st16(g, dst.wrapping_add(2 * i), v);
        }
    }
    r[3] = 0x170;
    hw::spend(bank_sp(g, sp), cycles)
}

/// `BgAffineSet` (r0: 20-byte sources, r1: 16-byte destinations, r2:
/// count; `bg`) or `ObjAffineSet` (r0: 8-byte sources, r1: destination,
/// r2: count, r3: the stride between pa-pd), as the play build's: r0 and
/// r1 past the last entry, r2 -1 or one less than a negative count.
pub fn affine_set(g: &mut Machine, r: &mut [u32; 4], bg: bool) {
    let h = |g: &mut Machine, a: u32| ld16(g, a & !1) as i16 as i32;
    let (mut src, mut dst) = (r[0], r[1]);
    for _ in 0..(r[2] as i32).max(0) {
        if bg {
            let (ox, oy) = (
                ld32(g, src & !3) as i32,
                ld32(g, src.wrapping_add(4) & !3) as i32,
            );
            let [cx, cy, sx, sy] = [8, 10, 12, 14].map(|o| h(g, src.wrapping_add(o)));
            let angle = h(g, src.wrapping_add(16)) as u16;
            let (m, x, y) = hw::bios::bg_affine(ox, oy, cx, cy, sx, sy, angle);
            for (k, v) in m.into_iter().enumerate() {
                st16(g, dst.wrapping_add(2 * k as u32) & !1, v as u16 as u32);
            }
            st32(g, dst.wrapping_add(8) & !3, x as u32);
            st32(g, dst.wrapping_add(12) & !3, y as u32);
            (src, dst) = (src.wrapping_add(20), dst.wrapping_add(16));
        } else {
            let [sx, sy, angle] = [0, 2, 4].map(|o| h(g, src.wrapping_add(o)));
            for v in hw::bios::obj_affine(sx, sy, angle as u16) {
                st16(g, dst & !1, v as u16 as u32);
                dst = dst.wrapping_add(r[3]);
            }
            src = src.wrapping_add(8);
        }
    }
    r[0] = src;
    r[1] = dst;
    r[2] = (r[2] as i32).min(0).wrapping_sub(1) as u32;
}

/// `CpuFastSet` (r0 source, r1 destination, r2 word count and fill), as
/// the play build's: eight words at a time, its registers as it leaves
/// them (r2 as given: the SWI dispatcher restores it), and its time.
pub fn cpu_fast_set(g: &mut Machine, sp: u32, r: &mut [u32; 4]) -> Result<(), Exit> {
    if r[0] < 0x0200_0000 {
        return Ok(());
    }
    let fill = r[2] & 1 << 24 != 0;
    let cycles = hw::bios::cpu_fast_set_cycles(g.hw.waitcnt, r[0], r[1], r[2]);
    r[3] = r[2] << 12;
    let end = r[1].wrapping_add((r[2] & 0x1F_FFFF) * 4);
    if fill {
        r[3] = ld32(g, r[0] & !3);
    }
    while (r[1] as i32) < (end as i32) {
        for k in 0..8 {
            if !fill {
                let v = ld32(g, r[0] & !3);
                r[0] = r[0].wrapping_add(4);
                if k == 0 {
                    r[3] = v;
                }
                st32(g, r[1] & !3, v);
            } else {
                st32(g, r[1] & !3, r[3]);
            }
            r[1] = r[1].wrapping_add(4);
        }
    }
    hw::spend(bank_sp(g, sp), cycles)
}

/// A decompressor's byte out at `*d`: stored (WRAM), or held until its
/// odd partner comes and the two stored as a halfword (VRAM).
fn unpack_put(g: &mut Machine, d: &mut u32, half: &mut u32, b: u32, vram: bool) {
    if !vram {
        st8(g, *d, b);
    } else if *d & 1 != 0 {
        st16(g, *d ^ 1, *half | b << 8);
    } else {
        *half = b;
    }
    *d = d.wrapping_add(1);
}

/// `LZ77UnCompWram` (`vram` false) or `Vram` (r0 source, r1
/// destination), as the play build's: a back-reference reads the output
/// as it stands; r0 and r1 end past the data, r3 0; and its time. That
/// depends on where the `swi` is if the prefetch buffer is on, by its part of
/// the memory alone: the library's calls are in the cartridge.
pub fn lz77(g: &mut Machine, sp: u32, r: &mut [u32; 4], vram: bool) -> Result<(), Exit> {
    if r[0] & 0x0E00_0000 == 0 {
        return Ok(());
    }
    let w = g.hw.waitcnt;
    let cycles =
        hw::bios::lz77_cycles(w, crate::START, true, r[0], r[1], vram, |a| ld8(g, a) as u8);
    let mut remaining = ld32(g, r[0] & !3) >> 8;
    let (mut s, mut d, mut half) = (r[0].wrapping_add(4), r[1], 0);
    'blocks: while remaining > 0 {
        let flags = ld8(g, s);
        s = s.wrapping_add(1);
        for bit in (0..8).rev() {
            if remaining == 0 {
                break 'blocks;
            }
            if flags >> bit & 1 != 0 {
                let block = ld8(g, s) << 8 | ld8(g, s.wrapping_add(1));
                s = s.wrapping_add(2);
                let mut from = d.wrapping_sub((block & 0xFFF) + 1);
                for _ in 0..(block >> 12) + 3 {
                    let b = ld8(g, from);
                    unpack_put(g, &mut d, &mut half, b, vram);
                    from = from.wrapping_add(1);
                    remaining = remaining.saturating_sub(1);
                }
            } else {
                let b = ld8(g, s);
                s = s.wrapping_add(1);
                unpack_put(g, &mut d, &mut half, b, vram);
                remaining -= 1;
            }
        }
    }
    (r[0], r[1], r[3]) = (s, d, 0);
    hw::spend(bank_sp(g, sp), cycles)
}

/// `RLUnCompWram` (`vram` false) or `Vram` (r0 source, r1 destination),
/// as the play build's: padded with zeros to a multiple of 4 bytes; r0
/// and r1 end past the data. It takes no time (the play build's stalls
/// are the copies' and LZ77's).
pub fn rl(g: &mut Machine, r: &mut [u32; 4], vram: bool) {
    if r[0] & 0x0E00_0000 == 0 {
        return;
    }
    let mut remaining = ld32(g, r[0] & !3) >> 8;
    let mut padding = (4u32.wrapping_sub(remaining) & 3) as i32;
    let (mut s, mut d, mut half) = (r[0].wrapping_add(4), r[1], 0);
    while remaining > 0 {
        let flag = ld8(g, s);
        s = s.wrapping_add(1);
        let (run, n) = match flag & 0x80 != 0 {
            true => (Some(ld8(g, s)), (flag & 0x7F) + 3),
            false => (None, flag + 1),
        };
        s = s.wrapping_add(run.is_some() as u32);
        for _ in 0..n.min(remaining) {
            let b = run.unwrap_or_else(|| ld8(g, s));
            s = s.wrapping_add(run.is_none() as u32);
            unpack_put(g, &mut d, &mut half, b, vram);
            remaining -= 1;
        }
    }
    if vram && d & 1 != 0 {
        padding -= 1;
        d = d.wrapping_add(1);
    }
    while padding > 0 {
        let n = if vram { 2 } else { 1 };
        if vram {
            st16(g, d, 0)
        } else {
            st8(g, d, 0)
        }
        padding -= n;
        d = d.wrapping_add(n as u32);
    }
    (r[0], r[1]) = (s, d);
}

/// `HuffUnComp` (r0 source, r1 destination), as the play build's
/// (`runtime::bios::decomp::huffman`): 4- or 8-bit symbols (other widths
/// do nothing), the output a word at a time; r0 and r1 end past the data.
/// It takes no time (the play build's is its entry's).
pub fn huff(g: &mut Machine, r: &mut [u32; 4]) {
    let mut src = r[0] & !3;
    if src & 0x0E00_0000 == 0 {
        return;
    }
    let header = ld32(g, src);
    let mut remaining = (header >> 8) as i32;
    let width = match header & 0xF {
        0 => 8,
        w => w,
    };
    if 32 % width != 0 || width == 1 {
        return;
    }
    let root = src.wrapping_add(5);
    src = root.wrapping_add(ld8(g, src.wrapping_add(4)) << 1 | 1);
    let mut dst = r[1];
    let (mut at, mut node) = (root, ld8(g, root));
    let (mut word, mut filled) = (0u32, 0);
    while remaining > 0 {
        let bits = ld32(g, src & !3);
        src = src.wrapping_add(4);
        for i in 0..32 {
            if remaining <= 0 {
                break;
            }
            let right = bits << i & 0x8000_0000 != 0;
            let child = (at & !1).wrapping_add((node & 0x3F) * 2 + 2) + right as u32;
            if node & if right { 0x40 } else { 0x80 } == 0 {
                at = child;
                node = ld8(g, at);
                continue;
            }
            word |= (ld8(g, child) & ((1 << width) - 1)) << filled;
            filled += width;
            (at, node) = (root, ld8(g, root));
            if filled == 32 {
                st32(g, dst, word);
                dst = dst.wrapping_add(4);
                remaining -= 4;
                (word, filled) = (0, 0);
            }
        }
    }
    (r[0], r[1]) = (src, dst);
}

/// `RegisterRamReset` (r0: what to reset), as the play build's
/// (`runtime::bios::register_ram_reset`): `DISPCNT` forced blank, then
/// each part flagged zeroed, the registers as stores so the library sees
/// them. IWRAM's top 0x200 bytes are kept. It takes no time (the play
/// build's is its entry's).
pub fn register_ram_reset(g: &mut Machine, flags: u32) {
    st16(g, 0x0400_0000, 0x80);
    let ram = |g: &mut Machine, lo: usize, hi: usize| (lo..hi).for_each(|o| g.ram[o] = 0);
    if flags & 0x01 != 0 {
        ram(g, 0, EWRAM);
    }
    if flags & 0x02 != 0 {
        ram(g, EWRAM, EWRAM + 0x7E00);
    }
    if flags & 0x04 != 0 {
        g.hw.ppu.palette.fill(0);
    }
    if flags & 0x08 != 0 {
        g.hw.ppu.vram.fill(0);
    }
    if flags & 0x10 != 0 {
        g.hw.ppu.oam.fill(0);
    }
    if flags & 0x40 != 0 {
        // The sound channels, SOUNDCNT_L/H/X and wave RAM; SOUNDBIAS.
        for o in [
            0x60, 0x62, 0x64, 0x68, 0x6C, 0x70, 0x72, 0x74, 0x78, 0x7C, 0x80, 0x82, 0x84,
        ] {
            st16(g, 0x0400_0000 + o, 0);
        }
        for o in (0x90..0xA0).step_by(2) {
            st16(g, 0x0400_0000 + o, 0);
        }
        st16(g, 0x0400_0088, 0x200);
    }
    if flags & 0x20 != 0 {
        // SIOCNT, SIOMLT_SEND, JOYCNT, JOY_RECV, JOY_TRANS; RCNT.
        for o in [0x128, 0x12A, 0x140, 0x150, 0x152, 0x154, 0x156] {
            st16(g, 0x0400_0000 + o, 0);
        }
        st16(g, 0x0400_0134, 0x8000);
    }
    if flags & 0x80 != 0 {
        // Display, DMA, timers (the affine backgrounds the identity),
        // then IE, IF (all acknowledged), WAITCNT and IME.
        let display = (0x004..=0x054).step_by(2);
        let dma = (0x0B0..0x0E0).step_by(2);
        let timers = (0x100..0x110).step_by(2);
        for o in display.chain(dma).chain(timers) {
            let identity = matches!(o, 0x20 | 0x26 | 0x30 | 0x36);
            st16(g, 0x0400_0000 + o, if identity { 0x100 } else { 0 });
        }
        for (o, v) in [(0x200, 0), (0x202, 0xFFFF), (0x204, 0), (0x208, 0)] {
            st16(g, 0x0400_0000 + o, v);
        }
    }
}

/// `SoftReset`, as the play build's (`runtime::bios::soft_reset`): IWRAM's
/// top 0x200 bytes (the stacks, the IRQ handler's pointer) cleared, then
/// the program restarts in system mode at the cartridge's entry, or at
/// EWRAM's start if the byte at `0x0300_7FFA` was non-zero, the BIOS
/// region reading as after boot. The restart is `main`'s: this returns
/// `Err(Exit)` with [`Machine::reset`] set, which every frame passes up as it
/// would a stop. It takes no time.
pub fn soft_reset(g: &mut Machine) -> Result<(), Exit> {
    let to_ram = ld8(g, 0x0300_7FFA) != 0;
    (EWRAM + 0x7E00..EWRAM + IWRAM).for_each(|o| g.ram[o] = 0);
    g.bios_latch = runtime::bus::BIOS_LATCH_AFTER_BOOT;
    g.reset = Some(if to_ram { 0x0200_0000 } else { 0x0800_0000 });
    Err(Exit)
}

/// `SoundBias` (r0: 0 for level 0, else 0x200), as the play build's: the
/// level (`SOUNDBIAS` bits 0-9) set at once, the upper bits kept.
pub fn sound_bias(g: &mut Machine, level: u32) {
    const SOUNDBIAS: u32 = 0x0400_0000 + runtime::io::reg::SOUNDBIAS;
    let old = ld16(g, SOUNDBIAS);
    st16(
        g,
        SOUNDBIAS,
        old & !0x3FF | if level == 0 { 0 } else { 0x200 },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::machine;

    /// With the prefetch buffer on, a call from the cartridge takes another
    /// time than one from the BIOS would.
    #[test]
    fn unpacking_takes_the_time_of_a_call_from_the_cartridge() {
        const SRC: u32 = 0x0200_0000;
        const DST: u32 = 0x0200_1000;
        const PREFETCH: u16 = 0x4017;
        let mut m = machine();
        m.hw.waitcnt = PREFETCH;
        // 16 bytes as they are: a header, and zeros before each eight.
        st32(&mut m, SRC, 16 << 8 | 0x10);
        let bytes: Vec<u8> = m.ram[..64].to_vec();
        let takes = |at| {
            let byte = |a: u32| bytes[(a - SRC) as usize];
            hw::bios::lz77_cycles(PREFETCH, at, true, SRC, DST, false, byte)
        };
        assert_ne!(takes(0x080c_0000), takes(0));
        let from = m.hw.now();
        lz77(&mut m, crate::STACK, &mut [SRC, DST, 0, 0], false).unwrap();
        assert_eq!(m.hw.now() - from, u64::from(takes(0x080c_0000)));
    }
}
