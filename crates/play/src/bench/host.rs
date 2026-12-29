//! Compiled into the generated guest-layout crate. The stock headless
//! host has no cartridge save or way to change RAM between key presses.
//! Use its normal entry point and timeout, with this pad in its place.
use crate::Game;
use runtime::hw::{Exit, Host};
use runtime::platform::Frame;
use std::io::{Read, Write};

struct Pad;

impl Host for Pad {
    fn present(&mut self, _: &Frame) -> Result<(), Exit> {
        Ok(())
    }

    fn keys(&mut self) -> u16 {
        let mut bytes = [0; 2];
        std::io::stdin().read_exact(&mut bytes).unwrap();
        u16::from_le_bytes(bytes)
    }
}

pub fn make(_: native_host::AnyHost) -> Box<Game> {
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
thread_local! {
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

fn boundary(g: &mut Game) {
    let frame = g.hw.frames();
    if frame != NEXT.get() {
        return;
    }
    if frame > 1 || std::env::var_os("GBAA_FIRST_FRAME").is_some() {
        let mut out = std::io::BufWriter::with_capacity(80_000, std::io::stdout().lock());
        out.write_all(&g.ram[..]).unwrap();
        for pixel in g.hw.frame() {
            out.write_all(&pixel.to_le_bytes()).unwrap();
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
        std::process::exit(0);
    }
    NEXT.set(frame + count as u64);
    for _ in 0..word() {
        let offset = word() as usize;
        g.ram[offset] = word() as u8;
    }
}
