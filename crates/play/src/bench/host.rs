//! Compiled into a lift's program, in place of its own host: the stock
//! headless one has no cartridge save or way to change RAM between key
//! presses. `build.rs` adds what a `Game` is there, its `ram`, the lowest sp of its
//! frames if the build keeps that, and `RAN`: how often each function started,
//! where the build counts.
use runtime::hw::{Exit, Host};
use runtime::platform::{AudioChunk, Frame};
use std::io::{Read, Write};
use std::sync::atomic::Ordering::Relaxed;

struct Pad;

impl Host for Pad {
    fn present(&mut self, _: &Frame) -> Result<(), Exit> {
        Ok(())
    }

    // Kept as bytes for the reply, in compare mode only.
    fn audio(&mut self, chunk: &AudioChunk<'_>) {
        SOUND.with_borrow_mut(|sound| {
            let Some((fifo, psg)) = sound else { return };
            for &(a, b) in chunk.fifo {
                fifo.extend([a as u8, b as u8]);
            }
            for &(l, r) in chunk.psg {
                psg.extend(l.to_le_bytes());
                psg.extend(r.to_le_bytes());
            }
        });
    }

    fn keys(&mut self) -> u16 {
        let mut bytes = [0; 2];
        std::io::stdin().read_exact(&mut bytes).unwrap();
        u16::from_le_bytes(bytes)
    }
}

/// The first bytes sent in compare mode, before the game starts, so that
/// the runner knows a host that speaks another protocol. Change its number
/// with the protocol, here and in runner.rs.
const GREETING: &[u8; 16] = b"gbaa-compare 004";

/// Puts this host in the machine, before its start.
pub fn set(g: &mut Game) {
    if std::env::var_os("GBAA_COMPARE").is_some() {
        SOUND.set(Some(Default::default()));
        let mut out = std::io::stdout().lock();
        out.write_all(GREETING).unwrap();
        out.flush().unwrap();
    }
    g.hw.host = native_host::AnyHost(Box::new(Pad));
    let size = g.hw.save.kind.file_size();
    std::io::stdin()
        .read_exact(&mut g.hw.save.data[..size])
        .unwrap();
    COUNT.set(std::env::var_os("GBAA_COUNT").is_some());
    g.hw.on_frame_end(boundary);
}

// Frame 1 is the first keys latch. After each batch, send the RAM and
// picture, then take the next batch's edits and keys. A zero count ends it.
// In compare mode frame 1 is sent too, and after each picture the sound
// since the last: the FIFOs' bytes and the PSG's, each after its length, and
// the lowest sp so far.
// Then the save chip if the game wrote to it since the last, after its length,
// which is zero otherwise. An edit past the RAM's end is to the chip.
// A build that counts then sends how many functions started since the last,
// and the place and count of each.
thread_local! {
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
    static SOUND: std::cell::RefCell<Option<(Vec<u8>, Vec<u8>)>> =
        const { std::cell::RefCell::new(None) };
    static COUNT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn boundary(g: &mut Game) {
    let frame = g.hw.frames();
    if frame != NEXT.get() {
        return;
    }
    if frame > 1 || SOUND.with_borrow(|s| s.is_some()) {
        let mut out = std::io::BufWriter::with_capacity(80_000, std::io::stdout().lock());
        out.write_all(&ram(g)[..]).unwrap();
        for pixel in g.hw.frame() {
            out.write_all(&pixel.to_le_bytes()).unwrap();
        }
        SOUND.with_borrow_mut(|sound| {
            let Some((fifo, psg)) = sound else { return };
            for bytes in [fifo, psg] {
                out.write_all(&(bytes.len() as u32).to_le_bytes()).unwrap();
                out.write_all(bytes).unwrap();
                bytes.clear();
            }
            out.write_all(&low_sp().to_le_bytes()).unwrap();
        });
        if SOUND.with_borrow(|s| s.is_some()) {
            let save = &mut g.hw.save;
            let size = if save.dirty { save.kind.file_size() } else { 0 };
            save.dirty = false;
            out.write_all(&(size as u32).to_le_bytes()).unwrap();
            out.write_all(&save.data[..size]).unwrap();
        }
        if COUNT.get() {
            let all: Vec<(u32, u32)> = (0..)
                .zip(RAN)
                .map(|(i, n)| (i, n.swap(0, Relaxed)))
                .filter(|(_, n)| *n > 0)
                .collect();
            out.write_all(&(all.len() as u32).to_le_bytes()).unwrap();
            for (i, n) in all {
                out.write_all(&i.to_le_bytes()).unwrap();
                out.write_all(&n.to_le_bytes()).unwrap();
            }
        }
        out.flush().unwrap();
    }
    let mut input = std::io::stdin().lock();
    let mut word = || {
        let mut bytes = [0; 4];
        input.read_exact(&mut bytes).unwrap();
        u32::from_le_bytes(bytes)
    };
    let count = word();
    if count == 0 {
        native_host::say_nowhere();
        std::process::exit(0);
    }
    NEXT.set(frame + count as u64);
    for _ in 0..word() {
        let offset = word() as usize;
        let value = word() as u8;
        let size = ram(g).len();
        match offset.checked_sub(size) {
            None => ram(g)[offset] = value,
            Some(i) => g.hw.save.data[i] = value,
        }
    }
}
