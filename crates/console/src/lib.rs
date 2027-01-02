//! The machine under a whole game that the lifter printed. The game's
//! functions are Rust on [`guest::Game`], which has its work RAM; here is
//! what that leaves out: the devices (`runtime::hw`), the BIOS, interrupts,
//! calls by an address, and the program that plays it.
//!
//! ```text
//! src/lib.rs     the machine, its modes and interrupts, and `main`
//! src/calls.rs   calls by an address
//! src/memory.rs  memory, an access at a time
//! src/apart.rs   memory that isn't in one piece, as a reference
//! src/bios.rs    the BIOS's functions
//! src/tasks.rs   tasks, for a game that switches stacks
//! ```

mod apart;
mod bios;
mod calls;
mod memory;
mod tasks;

pub use memory::{ld8, ld16, ld32, st8, st16, st32};
pub use tasks::{task_exit, task_resume, task_yield};

use guest::{Entry, Game, R0, RAM, Ram, Reg, Regs};
use runtime::bus;
use runtime::hw::{self, Exit, Hw, Native};
use std::ops::{Deref, DerefMut};
use std::process::ExitCode;

const EWRAM: usize = 0x4_0000;
const IWRAM: usize = 0x8000;

/// The cartridge's entry, and the stack it starts on.
const START: u32 = 0x0800_0000;
const STACK: u32 = 0x0300_7F00;
/// The interrupt mode's stack as the BIOS leaves it, and what its handler
/// pushes there before the game's.
const IRQ_STACK: u32 = 0x0300_7FA0;
const IRQ_PUSHES: u32 = 24;
/// Where the game puts its interrupt handler.
const IRQ_HANDLER: u32 = 0x0300_7FFC;
/// The CPU's mode of programs, and that of interrupts with more held back.
const SYSTEM: u32 = 0x1F;
const IN_IRQ: u32 = 0x92;

unsafe extern "Rust" {
    /// The cartridge: the program that links this has it.
    #[link_name = "gbaa_rom"]
    safe fn rom() -> &'static [u8];
}

/// Work RAM, which the machine and the game's [`Game`]s all reach.
pub struct Work(*mut Ram);
impl Work {
    /// Its first byte, for who has references into it.
    fn start(&self) -> *mut u8 {
        self.0.cast()
    }
    fn new() -> Self {
        let zeros = vec![0u32; RAM / 4].into_boxed_slice();
        const { assert!(align_of::<Ram>() <= 4 && size_of::<Ram>() == RAM) };
        Work(Box::into_raw(zeros).cast())
    }
}
impl Drop for Work {
    fn drop(&mut self) {
        let all = std::ptr::slice_from_raw_parts_mut(self.0.cast::<u32>(), RAM / 4);
        // SAFETY: `new`'s.
        drop(unsafe { Box::from_raw(all) });
    }
}
impl Deref for Work {
    type Target = [u8; RAM];
    fn deref(&self) -> &Self::Target {
        // SAFETY: it lives as long. A `Game` is used only while no one
        // holds this.
        unsafe { &(*self.0).0 }
    }
}
impl DerefMut for Work {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: as above.
        unsafe { &mut (*self.0).0 }
    }
}

/// All of the machine but the program.
pub struct Machine {
    ram: Work,
    pub hw: Hw<Machine>,
    /// The CPU's mode and whether interrupts are held (bit 7): the low byte
    /// of its status.
    cpsr: u32,
    /// That of who was interrupted.
    spsr: u32,
    /// Each mode's stack: programs', interrupts', the supervisor's, others'.
    stacks: [u32; 4],
    /// The word the BIOS's memory reads as.
    bios_latch: u32,
    /// Where a `SoftReset` starts the program again, while `Err(Exit)`
    /// leaves every function.
    reset: Option<u32>,
    tasks: tasks::Tasks,
    calls: calls::Calls,
}

impl Native for Machine {
    type Host = native_host::AnyHost;
    fn hw(&mut self) -> &mut Hw<Machine> {
        &mut self.hw
    }
    fn irq_masked(&self) -> bool {
        self.cpsr & 0x80 != 0
    }
    fn dma_load(&mut self, a: u32, word: bool) -> u32 {
        if word {
            ld32(self, a & !3)
        } else {
            ld16(self, a & !1)
        }
    }
    fn dma_store(&mut self, a: u32, v: u32, word: bool) {
        if word {
            st32(self, a, v)
        } else {
            st16(self, a, v)
        }
    }
}

impl Machine {
    fn new(host: native_host::AnyHost, calls: calls::Calls) -> Box<Machine> {
        let mut m = Box::new(Machine {
            ram: Work::new(),
            hw: Hw::new(host),
            cpsr: SYSTEM,
            spsr: 0,
            stacks: [STACK, IRQ_STACK, 0x0300_7FE0, 0],
            bios_latch: bus::BIOS_LATCH_AFTER_BOOT,
            reset: None,
            tasks: tasks::Tasks::default(),
            calls,
        });
        m.hw.save = runtime::save::Save::new(runtime::save::Kind::detect(rom()));
        m.hw.gpio = runtime::gpio::Gpio::for_rom(rom());
        m.hw.irq.set_handler(interrupt);
        m.hw.on_frame_end(|m| native_host::record(&m.hw, &m.ram[..]));
        m
    }

    /// Work RAM, the external and then the internal.
    pub fn ram(&mut self) -> &mut [u8; RAM] {
        &mut self.ram
    }

    /// The stack of a mode (the low five bits of a status).
    fn stack(&mut self, mode: u32) -> &mut u32 {
        &mut self.stacks[match mode & 0x1F {
            0x10 | 0x1F => 0,
            0x12 => 1,
            0x13 => 2,
            _ => 3,
        }]
    }

    /// The machine as the game's functions have it, on the stack at `sp`.
    fn game(&mut self, sp: u32) -> Game {
        apart::here(self);
        Game {
            ram: self.ram.0,
            sp,
            host: (&raw mut *self).cast(),
        }
    }
}

/// The machine a [`Game`] is of, while nobody uses that one: where its stack
/// is an interrupt's handler goes on below it.
pub fn theirs(g: &mut Game) -> &mut Machine {
    // SAFETY: `Machine::game` made it from one, which nobody else uses
    // till the function that has this is done.
    let m = unsafe { &mut *g.host.cast::<Machine>() };
    bank_sp(m, g.sp)
}
fn bank_sp(m: &mut Machine, sp: u32) -> &mut Machine {
    *m.stack(m.cpsr) = sp;
    m
}

/// `mrs`: the CPU's status, without its flags.
#[unsafe(no_mangle)]
fn gbaa_cpsr(g: &mut Game) -> u32 {
    theirs(g).cpsr
}
#[unsafe(no_mangle)]
fn gbaa_spsr(g: &mut Game) -> u32 {
    theirs(g).spsr
}
#[unsafe(no_mangle)]
fn gbaa_set_spsr(to: u32, g: &mut Game) {
    theirs(g).spsr = to & 0xFF;
}
/// `msr`: another mode has its own stack; interrupts no longer held back
/// come at once.
#[unsafe(no_mangle)]
fn gbaa_set_cpsr(to: u32, g: &mut Game) {
    apart::forget(g);
    let m = theirs(g);
    let held = m.cpsr & 0x80 != 0;
    m.cpsr = to & 0xFF;
    let sp = *m.stack(to);
    if held && to & 0x80 == 0 {
        hw::irq_release(m);
    }
    g.sp = sp;
}

/// Runs the game's interrupt handler as the BIOS does: in the interrupts'
/// mode, on their stack. All that is as it was after it.
fn interrupt(m: &mut Machine) {
    let handler = ld32(m, IRQ_HANDLER);
    if handler == 0 {
        return;
    }
    let (cpsr, spsr, stacks) = (m.cpsr, m.spsr, m.stacks);
    (m.spsr, m.cpsr) = (cpsr, IN_IRQ);
    m.bios_latch = bus::BIOS_LATCH_IN_IRQ;
    let mut g = m.game(stacks[1].wrapping_sub(IRQ_PUSHES));
    // The flags are those of whatever was interrupted, which the BIOS leaves
    // alone. Nobody knows them here, and a handler has to do with any.
    let flags = [Reg::FlagN, Reg::FlagZ, Reg::FlagC, Reg::FlagV];
    let mut all = flags.map(|f| (f, 0)).to_vec();
    all.push((R0, 0x0400_0000));
    let mut r = Regs::new(handler, &all);
    // A handler doesn't wait, so nothing tells it to stop.
    let _ = guest::enter(handler, &mut r, &mut g);
    if let Some(to) = m.reset {
        panic!("a SoftReset (to {to:#010x}) in an interrupt's handler");
    }
    (m.cpsr, m.spsr, m.stacks) = (cpsr, spsr, stacks);
    m.bios_latch = bus::BIOS_LATCH_AFTER_IRQ;
}

fn stop<T>(r: Result<T, Exit>) -> Result<T, guest::Exit> {
    r.map_err(|_| guest::Exit)
}
#[unsafe(no_mangle)]
fn gbaa_idle(g: &mut Game) -> Result<(), guest::Exit> {
    apart::forget(g);
    stop(hw::idle(theirs(g)))
}
#[unsafe(no_mangle)]
fn gbaa_waited(g: &mut Game) -> Result<(), guest::Exit> {
    apart::forget(g);
    stop(hw::idle_exit(theirs(g)))
}
#[unsafe(no_mangle)]
fn gbaa_spin(g: &mut Game, at: u32) -> Result<(), guest::Exit> {
    apart::forget(g);
    stop(hw::spin_at(theirs(g), at))
}

/// The registers that the BIOS starts the program at `from` with, as the play
/// build's CPU has them (`runtime::machine`'s `boot_cpu`): all are 0 but the
/// carry, which its last comparison set.
fn at_start(from: u32) -> Regs {
    use Reg::*;
    let zero = [
        R0, R1, R2, R3, R4, R5, R6, R7, R8, R9, R10, R11, R12, FlagN, FlagZ, FlagV,
    ];
    let mut all = zero.map(|r| (r, 0)).to_vec();
    all.push((FlagC, 1));
    Regs::new(from, &all)
}

/// Plays a game: its functions, and why those it hasn't aren't there.
pub fn main(name: &str, functions: &[&[Entry]], missing: &[(u32, &'static str)]) -> ExitCode {
    main_with(name, functions, missing, |_| {})
}

/// The same on a machine that `set` has changed before the start: another
/// host (`hw.host`), what is saved, who looks at each frame's end.
pub fn main_with(
    name: &str,
    functions: &[&[Entry]],
    missing: &[(u32, &'static str)],
    set: impl FnOnce(&mut Machine) + Send + 'static,
) -> ExitCode {
    let calls = calls::Calls::new(functions, missing);
    native_host::main(
        name,
        true,
        |host| {
            let mut m = Machine::new(host, calls);
            set(&mut m);
            m
        },
        |m| {
            let mut from = START;
            loop {
                let mut g = m.game(STACK);
                let ended = guest::enter(from, &mut at_start(from), &mut g);
                match m.reset.take() {
                    _ if ended.is_ok() => panic!("the program's start returned"),
                    None => return Err(Exit),
                    Some(to) => from = to,
                }
                (m.cpsr, m.tasks) = (SYSTEM, tasks::Tasks::default());
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        /// The cartridge of every test here that sets no other.
        pub static CART: std::cell::Cell<&'static [u8]> = const { std::cell::Cell::new(&[7; 0x200]) };
    }
    #[unsafe(no_mangle)]
    fn gbaa_rom() -> &'static [u8] {
        CART.get()
    }

    pub fn machine() -> Box<Machine> {
        machine_of(&[])
    }

    fn machine_of(all: &[Entry]) -> Box<Machine> {
        let host = hw::PlatformHost(runtime::platform::Headless);
        Machine::new(
            native_host::AnyHost(Box::new(host)),
            calls::Calls::new(&[all], &[]),
        )
    }

    /// An interrupt's handler has flags, whatever they are, and no other
    /// register that C doesn't pass.
    #[test]
    fn a_handler_has_flags() {
        const HANDLER: u32 = 0x0800_0100;
        let mut m = machine_of(&[(HANDLER, |r, g| {
            for at in [Reg::FlagN, Reg::FlagZ, Reg::FlagC, Reg::FlagV] {
                assert!(r.takes(at) < 2);
            }
            assert_eq!((r.takes(R0), r.get(Reg::R4)), (0x0400_0000, None));
            st32(theirs(g), 0x0300_0000, 1);
            r.gives(&[]);
            Ok(())
        })]);
        st32(&mut m, IRQ_HANDLER, HANDLER);
        interrupt(&mut m);
        assert_eq!(ld32(&mut m, 0x0300_0000), 1);
    }

    /// A start in assembly may read any register: it has what the CPU has.
    #[test]
    fn the_start_has_the_bios_registers() {
        let cpu = runtime::machine::Machine::new(&[0; 0x100], runtime::platform::Headless).cpu;
        let r = at_start(START);
        let all = [
            Reg::R0,
            Reg::R1,
            Reg::R2,
            Reg::R3,
            Reg::R4,
            Reg::R5,
            Reg::R6,
            Reg::R7,
            Reg::R8,
            Reg::R9,
            Reg::R10,
            Reg::R11,
            Reg::R12,
        ];
        assert_eq!(all.map(|at| r.takes(at)), cpu.r[..13]);
        let flags = [Reg::FlagN, Reg::FlagZ, Reg::FlagC, Reg::FlagV];
        let word = flags.iter().fold(0, |w, &at| w << 1 | r.takes(at));
        assert_eq!(word, cpu.cpsr >> 28);
    }
}
