//! Compiled into the generated guest-layout crate. The stock headless
//! host has no cartridge save or way to change RAM between key presses.
//! Use its normal entry point and timeout, with this pad in its place.
use crate::Game;
use runtime::hw::{Exit, Host};
use runtime::platform::{AudioChunk, Frame};
use std::io::{Read, Write};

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

pub fn make(_: native_host::AnyHost) -> Box<Game> {
    if std::env::var_os("GBAA_COMPARE").is_some() {
        SOUND.set(Some(Default::default()));
    }
    let mut g = Game::new(native_host::AnyHost(Box::new(Pad)));
    let size = g.hw.save.kind.file_size();
    std::io::stdin()
        .read_exact(&mut g.hw.save.data[..size])
        .unwrap();
    g.hw.on_frame_end(boundary);
    g
}

// Frame 1 is the first keys latch. After each batch, send the RAM and
// picture, then take the next batch's edits and keys. A zero count ends it.
// In compare mode frame 1 is sent too, and after each picture the sound
// since the last: the FIFOs' bytes and the PSG's, each after its length.
thread_local! {
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
    static SOUND: std::cell::RefCell<Option<(Vec<u8>, Vec<u8>)>> =
        const { std::cell::RefCell::new(None) };
}

fn boundary(g: &mut Game) {
    let frame = g.hw.frames();
    if frame != NEXT.get() {
        return;
    }
    if frame > 1 || SOUND.with_borrow(|s| s.is_some()) {
        let mut out = std::io::BufWriter::with_capacity(80_000, std::io::stdout().lock());
        out.write_all(&g.ram[..]).unwrap();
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
        });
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
        std::process::exit(0);
    }
    NEXT.set(frame + count as u64);
    for _ in 0..word() {
        let offset = word() as usize;
        g.ram[offset] = word() as u8;
    }
}
