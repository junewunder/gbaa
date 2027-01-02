//! One script drives both machines. The native host returns RAM in guest
//! layout at the end of a batch of keys. The interpreter already exposes it.
use crate::{
    expr::Memory,
    game::{self, Game, Sound},
};
use runtime::{
    bus::{EWRAM_SIZE, IWRAM_SIZE},
    platform::{Frame, HEIGHT, WIDTH},
};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
};

fn offset(addr: u32) -> Option<usize> {
    match addr >> 24 {
        2 => Some(addr as usize % EWRAM_SIZE),
        3 => Some(EWRAM_SIZE + addr as usize % IWRAM_SIZE),
        _ => None,
    }
}

/// The address of a byte of [`Runner::ram`].
pub fn address(offset: usize) -> u32 {
    match offset.checked_sub(EWRAM_SIZE) {
        None => 0x0200_0000 + offset as u32,
        Some(i) => 0x0300_0000 + i as u32,
    }
}

/// MB a host of compare-lift may take. Cases run side by side, so this is
/// what each is counted at; one takes about 35.
pub const COMPARE_MB: u64 = 512;

/// What a host in compare mode says first: host.rs has the same.
const GREETING: &[u8; 16] = b"gbaa-compare 004";

/// Whether a host that said `first` speaks this runner's protocol. One from
/// before there was a greeting starts with its RAM.
fn greets(first: &[u8; 16], path: &Path) -> Result<(), String> {
    if first == GREETING {
        return Ok(());
    }
    Err(format!(
        "{} was built for another version of this command: build it again with --base DIR, its lift's crate",
        path.display()
    ))
}

pub struct Lift {
    child: Child,
    ram: Vec<u8>,
    /// In compare mode, all the save chip holds.
    chip: Vec<u8>,
    edits: Vec<(usize, u8)>,
    picture: Box<Frame>,
    /// In compare mode, the sound of the last frames played.
    sound: Option<Sound>,
    /// The functions that started in the last frames played, by their place
    /// in `build::counting`'s, and how often, if the build counts.
    counts: Option<Vec<(u32, u32)>>,
    /// In compare mode, the lowest sp of a build that keeps it, else the
    /// highest number.
    low_sp: u32,
}

impl Drop for Lift {
    fn drop(&mut self) {
        if let Some(mut input) = self.child.stdin.take() {
            let _ = input.write_all(&0u32.to_le_bytes());
        }
        let _ = self.child.wait();
    }
}

pub enum Runner {
    Lift(Lift),
    C(Box<Game>),
}

impl Memory for Runner {
    fn read8(&self, addr: u32) -> u8 {
        match self {
            Self::C(g) => g.read8(addr),
            Self::Lift(l) => offset(addr).map_or(0, |i| l.ram[i]),
        }
    }
}

impl Runner {
    pub fn start(path: &Path, native: bool, save: &[u8]) -> Result<Self, String> {
        if !native {
            let mut g = game::boot(crate::book::read(path)?);
            game::insert_save(&mut g, save);
            return Ok(Self::C(g));
        }
        // All the benchmark's games are Emerald's.
        if save.len() != runtime::save::SAVE_SIZE {
            return Err(format!(
                "expected a full Emerald save, got {} bytes",
                save.len()
            ));
        }
        Self::lift(path, save, None)
    }

    /// Compare mode reports frame one, before the first key latch, sends
    /// the sound and the save chip beside each picture, and saves the native stop record on
    /// stderr. Benchmark runs keep the original request/reply protocol for
    /// already built binaries. `save` is all its chip holds: the host reads
    /// that much before the first keys.
    pub fn lift(path: &Path, save: &[u8], log: Option<std::fs::File>) -> Result<Self, String> {
        Self::host(path, save, log, false)
    }

    /// [`Runner::lift`] in compare mode, of a build that counts.
    pub fn counting(path: &Path, save: &[u8], log: std::fs::File) -> Result<Self, String> {
        Self::host(path, save, Some(log), true)
    }

    /// An error if `path`, a program built before, has a host that compare
    /// mode can't talk to. One that ends at once, before or after it has read
    /// the save, is left to the cases, which say why.
    pub fn check(path: &Path, save: &[u8]) -> Result<(), String> {
        if !path.is_file() {
            return Err(format!("no program {}", path.display()));
        }
        let log = std::fs::File::create("/dev/null").map_err(|e| e.to_string())?;
        let Ok(mut l) = Self::spawn(path, save, Some(log), false) else {
            return Ok(());
        };
        let first = l.first();
        // It may be sending a frame that nobody will read.
        let _ = l.child.kill();
        first.map_or(Ok(()), |first| greets(&first, path))
    }

    fn host(
        path: &Path,
        save: &[u8],
        log: Option<std::fs::File>,
        count: bool,
    ) -> Result<Self, String> {
        let compare = log.is_some();
        let mut l = Self::spawn(path, save, log, count)?;
        if compare {
            let startup = |e| format!("native startup: {e}");
            let first = l.first().map_err(startup)?;
            greets(&first, path).inspect_err(|_| {
                let _ = l.child.kill();
            })?;
            l.receive().map_err(startup)?;
        }
        Ok(Self::Lift(l))
    }

    fn spawn(
        path: &Path,
        save: &[u8],
        log: Option<std::fs::File>,
        count: bool,
    ) -> Result<Lift, String> {
        let mut cmd = Command::new("systemd-run");
        let compare = log.is_some();
        // The limit is wall time, the interpreter's turns included, and
        // cases that share the cores are slower: leave them room, so that
        // it only ever ends a hang. Emerald's `league`, the longest case,
        // took 9 minutes 17 at a load of 20 on 16 threads.
        let (cap, seconds) = if compare {
            (COMPARE_MB, "1800")
        } else {
            (3 * 1024, "90")
        };
        if let Some(log) = log {
            cmd.env("GBAA_COMPARE", "1").stderr(log);
        }
        if count {
            cmd.env("GBAA_COUNT", "1");
        }
        let mut child = cmd
            .args([
                "--user",
                "--scope",
                "-q",
                "-p",
                "MemorySwapMax=0",
                "-p",
                &format!("MemoryMax={cap}M"),
            ])
            .arg(path)
            .args(["--headless", "--frames", "100000", "--time-limit", seconds])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(save)
            .map_err(|e| e.to_string())?;
        Ok(Lift {
            child,
            ram: vec![0; EWRAM_SIZE + IWRAM_SIZE],
            chip: save.to_vec(),
            edits: vec![],
            picture: Box::new([0; WIDTH * HEIGHT]),
            sound: compare.then(Sound::default),
            counts: count.then(Vec::new),
            low_sp: u32::MAX,
        })
    }

    pub fn write(&mut self, addr: u32, value: u8) -> Result<(), String> {
        let i = offset(addr).ok_or("edits must be in work RAM")?;
        match self {
            Self::C(g) => g.bus.write8(addr, value),
            Self::Lift(l) => {
                l.ram[i] = value;
                l.edits.push((i, value));
            }
        }
        Ok(())
    }

    /// Change a byte of the save chip, by its place in a `.sav`.
    pub fn write_chip(&mut self, at: usize, value: u8) -> Result<(), String> {
        let size = self.chip().len();
        if at >= size {
            return Err(format!("{at:#x} is past the save chip's {size:#x} bytes"));
        }
        match self {
            Self::C(g) => g.bus.save.data[at] = value,
            Self::Lift(l) => {
                l.chip[at] = value;
                l.edits.push((l.ram.len() + at, value));
            }
        }
        Ok(())
    }

    /// What the save chip holds: a `.sav`.
    pub fn chip(&self) -> &[u8] {
        match self {
            Self::C(g) => &g.bus.save.data[..g.bus.save.kind.file_size()],
            Self::Lift(l) => &l.chip,
        }
    }

    /// EWRAM and IWRAM as a lift last sent them, at [`address`].
    pub fn ram(&self) -> &[u8] {
        match self {
            Self::C(_) => unreachable!("only a lift sends its RAM"),
            Self::Lift(l) => &l.ram,
        }
    }

    /// The lowest sp of a lift's frames in IWRAM, if its build keeps that.
    pub fn low_sp(&self) -> u32 {
        match self {
            Self::C(_) => unreachable!("the machine has it"),
            Self::Lift(l) => l.low_sp,
        }
    }

    /// What a build that counts said of the last frames played.
    pub fn counts(&self) -> Option<&[(u32, u32)]> {
        match self {
            Self::C(_) => None,
            Self::Lift(l) => l.counts.as_deref(),
        }
    }

    pub fn picture(&self) -> &Frame {
        match self {
            Self::C(g) => &g.platform.picture,
            Self::Lift(l) => &l.picture,
        }
    }

    /// The sound since this was last asked. None if it isn't kept.
    pub fn take_sound(&mut self) -> Option<Sound> {
        match self {
            Self::C(g) => g.platform.sound.as_mut(),
            Self::Lift(l) => l.sound.as_mut(),
        }
        .map(std::mem::take)
    }

    pub fn play(&mut self, keys: &[u16]) -> Result<(), String> {
        if keys.is_empty() {
            return Ok(());
        }
        match self {
            Self::C(g) => {
                for &k in keys {
                    g.platform.keys = k;
                    g.run_frame();
                    if let Some(fault) = &g.fault {
                        return Err(fault.to_string());
                    }
                }
                Ok(())
            }
            Self::Lift(l) => l.play(keys).map_err(|e| format!("native run: {e}")),
        }
    }
}

impl Lift {
    /// What the host says first in compare mode.
    fn first(&mut self) -> std::io::Result<[u8; 16]> {
        let mut first = [0; 16];
        self.child.stdout.as_mut().unwrap().read_exact(&mut first)?;
        Ok(first)
    }

    fn play(&mut self, keys: &[u16]) -> std::io::Result<()> {
        let input = self.child.stdin.as_mut().unwrap();
        input.write_all(&(keys.len() as u32).to_le_bytes())?;
        input.write_all(&(self.edits.len() as u32).to_le_bytes())?;
        for (index, value) in self.edits.drain(..) {
            input.write_all(&(index as u32).to_le_bytes())?;
            input.write_all(&u32::from(value).to_le_bytes())?;
        }
        input.write_all(
            &keys
                .iter()
                .flat_map(|key| key.to_le_bytes())
                .collect::<Vec<_>>(),
        )?;
        self.receive()
    }

    fn receive(&mut self) -> std::io::Result<()> {
        let out = self.child.stdout.as_mut().unwrap();
        out.read_exact(&mut self.ram)?;
        let mut bytes = vec![0; WIDTH * HEIGHT * 2];
        out.read_exact(&mut bytes)?;
        for (pixel, pair) in self.picture.iter_mut().zip(bytes.as_chunks::<2>().0) {
            *pixel = u16::from_le_bytes(*pair);
        }
        if let Some(sound) = &mut self.sound {
            let mut part = || -> std::io::Result<Vec<u8>> {
                let mut len = [0; 4];
                out.read_exact(&mut len)?;
                let mut bytes = vec![0; u32::from_le_bytes(len) as usize];
                out.read_exact(&mut bytes)?;
                Ok(bytes)
            };
            let (fifo, psg) = (part()?, part()?);
            let fifo = fifo.as_chunks::<2>().0.iter();
            sound.fifo.extend(fifo.map(|&[a, b]| (a as i8, b as i8)));
            let psg = psg.as_chunks::<4>().0.iter();
            sound.psg.extend(
                psg.map(|&[a, b, c, d]| (i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d]))),
            );
            let mut low = [0; 4];
            out.read_exact(&mut low)?;
            self.low_sp = u32::from_le_bytes(low);
        }
        if self.sound.is_some() {
            let mut len = [0; 4];
            out.read_exact(&mut len)?;
            // The whole chip, or nothing if it wasn't written to.
            if u32::from_le_bytes(len) > 0 {
                out.read_exact(&mut self.chip)?;
            }
        }
        if let Some(counts) = &mut self.counts {
            let mut word = || -> std::io::Result<u32> {
                let mut bytes = [0; 4];
                out.read_exact(&mut bytes)?;
                Ok(u32::from_le_bytes(bytes))
            };
            counts.clear();
            for _ in 0..word()? {
                counts.push((word()?, word()?));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_protocols_host_is_talked_to() {
        let path = Path::new("old");
        assert_eq!(greets(GREETING, path), Ok(()));
        // The one before sent its RAM first.
        for first in [&[0; 16], b"gbaa-compare 003"] {
            let why = greets(first, path).unwrap_err();
            assert!(
                why.starts_with("old was built for another version"),
                "{why}"
            );
            assert!(why.contains("--base"), "{why}");
        }
        let why = Runner::check(Path::new("no/such/program"), &[]).unwrap_err();
        assert!(why.contains("no/such/program"), "{why}");
        let said = std::str::from_utf8(GREETING).unwrap();
        assert!(include_str!("host.rs").contains(said));
    }
}
