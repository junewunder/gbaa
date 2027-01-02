//! What a function printed by the lifter is written with. `g`, the last
//! argument of whoever needs it, is the console: its memory, its devices and
//! the game's stack. An address is the machine's own; arithmetic wraps, as
//! the ARM's does.
//!
//! ```text
//! g[who].health              what is at a pointer, in work RAM
//! g[D_03001000] += 1         a global is the pointer to it
//! sTable[i]                  a table in the cartridge: no console needed
//! p.load(g)                  what may be anywhere, a device too
//! p.store(5, g)
//! REG_DISPCNT.load(g)        a device's register
//! who.add(i)                 the pointer `i` further
//! ptr!(who.list[i])          the address of a part of what `who` is at
//! p.u16(0x3c)                that of the u16 0x3c bytes past a Ptr or a number
//! p.nth(i, 0x24).u8(2)       `i` times 0x24 bytes further
//! at(0x08001000)             an address by its number
//! g.local(8)                 the local 8 bytes up this function's stack
//! ```
#![no_std]

use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::ops::{Deref, DerefMut, Index, IndexMut};

pub use guest_macros::stack;

mod regs;
pub use regs::*;

/// The console of a printed game. Its work RAM is at `ram` while this is in
/// use; `host` is for whoever links the game (crates/console), who has the
/// rest of the machine.
pub struct Game {
    pub ram: *mut Ram,
    /// The lowest address of the game's stack in use.
    pub sp: u32,
    pub host: *mut (),
}

/// That the program was told to end: everyone gives it to their caller.
#[derive(Debug)]
pub struct Exit;

/// r0-r3.
pub type Left = (u32, u32, u32, u32);

/// A BIOS function by its result: most who call one read no more.
pub fn bios(n: u8, args: &[u32], g: &mut Game) -> u32 {
    bios_left(n, args, g).0
}
pub fn long_bios(n: u8, args: &[u32], g: &mut Game) -> Result<u32, Exit> {
    Ok(long_bios_left(n, args, g)?.0)
}

unsafe extern "Rust" {
    /// The cartridge, from a multiple of 4.
    #[link_name = "gbaa_rom"]
    safe fn rom() -> &'static [u8];
    /// What is at `a`, not all of it in one work RAM or off its alignment, to
    /// read `n` bytes of: a program reads a struct in the cartridge, or
    /// through a null pointer.
    #[link_name = "gbaa_far"]
    safe fn far(g: &Game, a: u32, n: usize, to: To) -> *const u8;
    /// The same to write, which may be for nothing.
    #[link_name = "gbaa_far_mut"]
    safe fn far_mut(g: &mut Game, a: u32, n: usize, to: To) -> *mut u8;
    /// The CPU's loads and stores of 1, 2 or 4 bytes, outside work RAM or
    /// off their alignment: a store drops the address's low bits, and a load
    /// comes turned, two bytes as the four of a register.
    #[link_name = "gbaa_load"]
    safe fn load(g: &mut Game, a: u32, n: u32) -> u32;
    #[link_name = "gbaa_store"]
    safe fn store(g: &mut Game, a: u32, n: u32, x: u32);
    #[link_name = "gbaa_idle"]
    safe fn idle(g: &mut Game) -> Result<(), Exit>;
    #[link_name = "gbaa_waited"]
    safe fn waited(g: &mut Game) -> Result<(), Exit>;
    #[link_name = "gbaa_spin"]
    safe fn spin(g: &mut Game, at: u32) -> Result<(), Exit>;
    /// Calls the function at `f`, which [`Regs::takes`] and [`Regs::gives`].
    #[link_name = "gbaa_enter"]
    pub safe fn enter(f: u32, r: &mut Regs, g: &mut Game) -> Result<(), Exit>;
    /// The function at an address, called by C's rules: its result, if it
    /// has one.
    #[link_name = "gbaa_call"]
    pub safe fn call(f: u32, args: &[u32], g: &mut Game) -> Result<u32, Exit>;
    /// The BIOS function of a number, done at once or while time passes, and
    /// what it leaves in r0-r3. Of one of these that it leaves as it was, and
    /// that isn't among `args`, nobody is to read it here.
    #[link_name = "gbaa_bios"]
    pub safe fn bios_left(n: u8, args: &[u32], g: &mut Game) -> Left;
    #[link_name = "gbaa_long_bios"]
    pub safe fn long_bios_left(n: u8, args: &[u32], g: &mut Game) -> Result<Left, Exit>;
    /// The low byte of the CPU's status: its mode, and what it holds back.
    #[link_name = "gbaa_cpsr"]
    pub safe fn cpsr(g: &mut Game) -> u32;
    /// Another mode has a stack of its own, which is then [`Game::sp`]; and an
    /// interrupt that is no longer held back comes at once.
    #[link_name = "gbaa_set_cpsr"]
    pub safe fn set_cpsr(to: u32, g: &mut Game);
    /// The same byte of who was interrupted.
    #[link_name = "gbaa_spsr"]
    pub safe fn spsr(g: &mut Game) -> u32;
    #[link_name = "gbaa_set_spsr"]
    pub safe fn set_spsr(to: u32, g: &mut Game);
}

impl Game {
    #[inline]
    fn ram(&self) -> &Ram {
        // SAFETY: whoever made this says so.
        unsafe { &*self.ram }
    }
    #[inline]
    fn ram_mut(&mut self) -> &mut Ram {
        // SAFETY: as above.
        unsafe { &mut *self.ram }
    }
    /// Time passes: round again in a loop that only looks, and out of it.
    pub fn idle(&mut self) -> Result<(), Exit> {
        idle(self)
    }
    pub fn waited(&mut self) -> Result<(), Exit> {
        waited(self)
    }
    /// Round again in the loop that branches back at `at`, which may be
    /// waiting through what it calls.
    pub fn spin(&mut self, at: u32) -> Result<(), Exit> {
        spin(self, at)
    }
    /// The local `n` bytes up from the stack's lowest address.
    pub fn local<T>(&mut self, n: u32) -> Ptr<T> {
        Ptr::at(self.sp.wrapping_add(n))
    }
}

impl<T> Index<Ptr<T>> for Game {
    type Output = T;
    #[inline]
    fn index(&self, p: Ptr<T>) -> &T {
        let at: *const T = match in_ram::<T>(p.0) {
            // SAFETY: `in_ram`.
            Some(o) => unsafe { self.ram().0.as_ptr().add(o).cast() },
            None => far(self, p.0, size_of::<T>(), To::a::<T>()).cast(),
        };
        // SAFETY: all of a `T` is there, and any bytes are a printed type's.
        unsafe { &*at }
    }
}
impl<T> IndexMut<Ptr<T>> for Game {
    #[inline]
    fn index_mut(&mut self, p: Ptr<T>) -> &mut T {
        let at: *mut T = match in_ram::<T>(p.0) {
            // SAFETY: `in_ram`.
            Some(o) => unsafe { self.ram_mut().0.as_mut_ptr().add(o).cast() },
            None => far_mut(self, p.0, size_of::<T>(), To::a::<T>()).cast(),
        };
        // SAFETY: as above.
        unsafe { &mut *at }
    }
}

const EWRAM: usize = 0x4_0000;
pub const RAM: usize = EWRAM + 0x8000;

/// Work RAM: the 256 KB at 0x02000000, then the 32 KB at 0x03000000.
#[repr(C, align(4))]
pub struct Ram(pub [u8; RAM]);

/// Where `a` is in [`Ram`], if all of a `T` can be there.
fn in_ram<T>(a: u32) -> Option<usize> {
    let (o, end) = match a >> 24 {
        2 => (a as usize % EWRAM, EWRAM),
        3 => (EWRAM + a as usize % (RAM - EWRAM), RAM),
        _ => return None,
    };
    (o + size_of::<T>() <= end && (a as usize).is_multiple_of(align_of::<T>())).then_some(o)
}

/// What a reference is to. Off its alignment the CPU's loads of a word and of
/// a half come turned, each in its way, so that one of a struct there is only
/// right where that is the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    /// One number of its size, or a pointer.
    Unsigned,
    Signed,
    /// Anything else, of this alignment.
    Many(usize),
}
impl To {
    #[cold]
    #[inline(never)]
    fn a<T>() -> To {
        match core::any::type_name::<T>() {
            "u8" | "u16" | "u32" => To::Unsigned,
            "i8" | "i16" | "i32" => To::Signed,
            n if n.starts_with("guest::Ptr<") => To::Unsigned,
            _ => To::Many(align_of::<T>()),
        }
    }
    /// Whether `a` is on the alignment of one of these, of `n` bytes.
    pub fn lies(self, a: u32, n: usize) -> bool {
        (a as usize).is_multiple_of(match self {
            To::Many(align) => align,
            _ => n,
        })
    }
}

/// Why the program stops at a load of two bytes at an odd address: the CPU
/// turns them in all of a register, `x`, of which a half has no room for the
/// top. Where that is 0 nothing is lost.
#[cold]
pub fn turned(a: u32, x: u32) -> impl core::fmt::Display {
    struct Turned(u32, u32);
    impl core::fmt::Display for Turned {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            let Turned(a, x) = self;
            write!(
                f,
                "2 bytes at {a:#010x}, which is odd: the CPU has {x:#010x}, no half"
            )
        }
    }
    Turned(a, x)
}

/// The address of a `T`.
#[repr(transparent)]
pub struct Ptr<T>(u32, PhantomData<*const T>);

/// A table in the cartridge, which never changes.
pub struct Data<T>(Ptr<T>);

/// `N` of `T` in a row, with an index of any integer type.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arr<T, const N: usize>(pub [T; N]);

impl<T> Clone for Ptr<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Ptr<T> {}
impl<T> PartialEq for Ptr<T> {
    fn eq(&self, o: &Self) -> bool {
        self.0 == o.0
    }
}
impl<T> PartialOrd for Ptr<T> {
    fn partial_cmp(&self, o: &Self) -> Option<core::cmp::Ordering> {
        self.0.partial_cmp(&o.0)
    }
}

impl<T> Ptr<T> {
    pub const NULL: Ptr<T> = Ptr::at(0);
    pub const fn at(a: u32) -> Ptr<T> {
        Ptr(a, PhantomData)
    }
    pub fn addr(self) -> u32 {
        self.0
    }
    pub fn cast<U>(self) -> Ptr<U> {
        Ptr::at(self.0)
    }
    /// `i` elements further.
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, i: impl Int) -> Ptr<T> {
        Ptr::at(self.nth(i, size_of::<T>() as i32))
    }
    /// Itself, as [`Data::ptr`].
    pub fn ptr(self) -> Ptr<T> {
        self
    }
    /// The pointer to a field: as far from this one as `of` finds it in
    /// something laid out as what is here. See [`ptr!`].
    pub fn field<U>(self, of: impl FnOnce(&T) -> *const U) -> Ptr<U> {
        const { assert!(size_of::<T>() <= EWRAM) };
        // SAFETY: what is printed is integers and structs of them, for which
        // zeros are a value. Only the distance from it is looked at.
        let some = unsafe { &*SOME.as_ptr().cast::<T>() };
        let off = of(some).addr().wrapping_sub((&raw const *some).addr());
        Ptr::at(self.0.wrapping_add(off as u32))
    }
}
static SOME: [u64; EWRAM / 8] = [0; EWRAM / 8];

/// What an index goes into, and where in a `Self` that is.
pub trait Row {
    type Of;
    const OFF: usize;
}
impl<T, const N: usize> Row for Arr<T, N> {
    type Of = T;
    const OFF: usize = 0;
}
impl<T, const N: usize, const OFF: usize> Row for Part<Arr<T, N>, OFF> {
    type Of = T;
    const OFF: usize = OFF;
}
impl<R: Row> Ptr<R> {
    /// The pointer to an element, whatever the index: nothing is asked of
    /// what is there.
    pub fn element(self, i: impl Int) -> Ptr<R::Of> {
        Ptr::at(self.0.wrapping_add(R::OFF as u32)).add(i)
    }
}
impl<T, const OFF: usize> Ptr<Part<T, OFF>> {
    pub fn whole(self) -> Ptr<T> {
        Ptr::at(self.0.wrapping_add(OFF as u32))
    }
}

impl<T: Copy> Ptr<T> {
    /// What is there, wherever that is.
    #[inline]
    pub fn load(self, g: &mut Game) -> T {
        if let Some(o) = in_ram::<T>(self.0) {
            // SAFETY: `in_ram`, and any bytes are a printed type's.
            return unsafe { *g.ram().0.as_ptr().add(o).cast::<T>() };
        }
        const { assert!(cfg!(target_endian = "little")) };
        match size_of::<T>() {
            // Anything else than a number is its bytes.
            n @ (1 | 2 | 4) if n == align_of::<T>() || self.0.is_multiple_of(n as u32) => {
                let mut x = load(g, self.0, n as u32);
                // Two bytes with their sign at an odd address are the one
                // byte there, with its.
                if n == 2 && self.0 & 1 != 0 && core::any::type_name::<T>() == "i16" {
                    x = x as i8 as i32 as u32;
                } else if n == 2 {
                    assert!(x >> 16 == 0, "{}", turned(self.0, x));
                }
                // SAFETY: as above, of its low bytes.
                unsafe { *(&raw const x).cast::<T>() }
            }
            n => unsafe { far(g, self.0, n, To::Many(1)).cast::<T>().read_unaligned() },
        }
    }
    #[inline]
    pub fn store(self, x: T, g: &mut Game) {
        if let Some(o) = in_ram::<T>(self.0) {
            // SAFETY: as in `load`.
            unsafe { *g.ram_mut().0.as_mut_ptr().add(o).cast::<T>() = x };
            return;
        }
        const { assert!(size_of::<T>() <= 4) };
        let mut w = 0u32;
        // SAFETY: as in `load`.
        unsafe { *(&raw mut w).cast::<T>() = x };
        let n = size_of::<T>();
        if n != align_of::<T>() && !self.0.is_multiple_of(n as u32) {
            // SAFETY: as in `load`.
            return unsafe {
                far_mut(g, self.0, n, To::Many(1))
                    .cast::<T>()
                    .write_unaligned(x)
            };
        }
        store(g, self.0, n as u32, w);
    }
}

impl<T> Data<T> {
    pub const fn at(a: u32) -> Self {
        Data(Ptr::at(a))
    }
    pub fn ptr(self) -> Ptr<T> {
        self.0
    }
}
impl<T, const N: usize> Data<Arr<T, N>> {
    /// That of its first element.
    pub fn first(self) -> Ptr<T> {
        self.0.first()
    }
}
impl<T> Deref for Data<T> {
    type Target = T;
    fn deref(&self) -> &T {
        let o = self.0.0 as usize % 0x200_0000;
        let all = &rom()[o..o + size_of::<T>()];
        assert!(o.is_multiple_of(align_of::<T>()));
        // SAFETY: it is all there, and any bytes are a printed type's.
        unsafe { &*all.as_ptr().cast() }
    }
}

/// The lowest that a frame in IWRAM began, for who compares RAM: a frame is
/// opened whole as its function starts, so this can be lower than the ROM's.
#[cfg(feature = "fill")]
pub static LOW_SP: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(u32::MAX);

/// Some of the game's stack, till this is dropped.
pub struct Frame<'a>(&'a mut Game, u32);
impl<'a> Frame<'a> {
    #[inline]
    pub fn new(g: &'a mut Game, bytes: u32) -> Self {
        g.sp = g.sp.wrapping_sub(bytes);
        #[cfg(feature = "fill")]
        if g.sp >= 0x0300_0000 {
            LOW_SP.fetch_min(g.sp, core::sync::atomic::Ordering::Relaxed);
        }
        #[cfg(feature = "fill")]
        for a in 0..bytes {
            let at = g.sp.wrapping_add(a);
            if let Some(o) = in_ram::<u8>(at) {
                g.ram_mut().0[o] = JUNK[a as usize % 4];
            }
        }
        Frame(g, bytes)
    }
}
impl Drop for Frame<'_> {
    #[inline]
    fn drop(&mut self) {
        self.0.sp = self.0.sp.wrapping_add(self.1);
    }
}
impl Deref for Frame<'_> {
    type Target = Game;
    fn deref(&self) -> &Game {
        self.0
    }
}
impl DerefMut for Frame<'_> {
    fn deref_mut(&mut self) -> &mut Game {
        self.0
    }
}

/// The address of a part of what is at a pointer: `ptr!(who.list[i])`, and
/// `ptr!(*any.half)` of what shares its bytes ([`Part`]). It wraps, as every
/// address does.
#[macro_export]
macro_rules! ptr {
    (@ $p:expr;) => { $p };
    (@ $p:expr; $(. $field:ident)+ $([$($i:tt)+] $($part:tt)*)?) => {
        $crate::ptr!(@ $p.field(|x| &raw const x $(. $field)+); $([$($i)+] $($part)*)?)
    };
    (@ $p:expr; [$i:expr] $($part:tt)*) => { $crate::ptr!(@ $p.element($i); $($part)*) };
    (* $p:tt $($part:tt)+) => { $crate::ptr!(@ $p.ptr(); $($part)+).whole() };
    ($p:tt $($part:tt)+) => { $crate::ptr!(@ $p.ptr(); $($part)+) };
}

/// What of a struct or union is `OFF` bytes from its start, where others
/// are too: it takes no room, and goes before what does.
#[repr(transparent)]
pub struct Part<T, const OFF: usize>(PhantomData<*const T>);

impl<T, const OFF: usize> Clone for Part<T, OFF> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T, const OFF: usize> Copy for Part<T, OFF> {}
impl<T, const OFF: usize> Deref for Part<T, OFF> {
    type Target = T;
    fn deref(&self) -> &T {
        let a = (&raw const *self).cast::<u8>().wrapping_add(OFF);
        // SAFETY: what holds it has a `T` there.
        unsafe { &*a.cast() }
    }
}
impl<T, const OFF: usize> DerefMut for Part<T, OFF> {
    fn deref_mut(&mut self) -> &mut T {
        let a = (&raw mut *self).cast::<u8>().wrapping_add(OFF);
        // SAFETY: as above.
        unsafe { &mut *a.cast() }
    }
}

/// What a bitfield is set to, of which it keeps its low bits.
pub trait Bits {
    fn bits(self) -> u32;
}
impl<T: Int> Bits for T {
    fn bits(self) -> u32 {
        self.word()
    }
}
impl Bits for bool {
    fn bits(self) -> u32 {
        self as u32
    }
}
/// The `n` bits of `unit` from bit `lo`.
pub fn bits(unit: impl Int, lo: u32, n: u32) -> u32 {
    unit.word() << (32 - lo - n) >> (32 - n)
}
/// `unit` with those set to `to`.
pub fn with_bits(unit: impl Int, lo: u32, n: u32, to: impl Bits) -> u32 {
    let mask = !0 >> (32 - n) << lo;
    unit.word() & !mask | to.bits() << lo & mask
}

impl<T, const N: usize> Ptr<Arr<T, N>> {
    /// That of its first element.
    pub fn first(self) -> Ptr<T> {
        self.cast()
    }
}
impl<T, const N: usize, I: Int> Index<I> for Arr<T, N> {
    type Output = T;
    #[inline]
    fn index(&self, i: I) -> &T {
        let n = i.word() as usize;
        match self.0.get(n) {
            Some(x) => x,
            // SAFETY: as `past` says.
            None => unsafe { &*past(self.0.as_ptr().cast_mut(), n, false) },
        }
    }
}
impl<T, const N: usize, I: Int> IndexMut<I> for Arr<T, N> {
    #[inline]
    fn index_mut(&mut self, i: I) -> &mut T {
        let n = i.word() as usize;
        let first = self.0.as_mut_ptr();
        match n < N {
            // SAFETY: it is one of them, or as `past` says.
            true => unsafe { &mut *first.add(n) },
            false => unsafe { &mut *past(first, n, true) },
        }
    }
}

unsafe extern "Rust" {
    /// The `n` bytes that are `off` bytes from `first`, which is in memory of
    /// this thread's console or in what it lent: further in the same, or what
    /// the machine has so far from there, to read or to write.
    #[link_name = "gbaa_past"]
    safe fn beyond(first: *mut u8, off: isize, n: usize, to: To, write: bool) -> *mut u8;
}

/// What is `i` elements from a table's first, and not in the table: C says
/// how long its tables are only now and then, and its code goes past the end
/// of those that do.
#[cold]
#[inline(never)]
fn past<T>(first: *mut T, i: usize, write: bool) -> *mut T {
    let off = i as u32 as i32 as isize * size_of::<T>() as isize;
    beyond(first.cast(), off, size_of::<T>(), To::a::<T>(), write).cast()
}

/// An integer, as the register that holds it.
pub trait Int: Copy {
    const SIGNED: bool;
    fn word(self) -> u32;
    /// The low bits of `x`.
    fn of(x: u32) -> Self;
}
macro_rules! ints {
    ($($t:ty)*) => { $(impl Int for $t {
        const SIGNED: bool = <$t>::MIN != 0;
        fn word(self) -> u32 {
            self as i32 as u32
        }
        fn of(x: u32) -> Self {
            x as $t
        }
    })* };
}
ints!(u8 u16 u32 i8 i16 i32);

/// An address: what is so many bytes past it.
pub trait At: Copy {
    fn address(self) -> u32;
    fn u8(self, off: i32) -> Ptr<u8> {
        Ptr::at(self.nth(off, 1))
    }
    fn u16(self, off: i32) -> Ptr<u16> {
        Ptr::at(self.nth(off, 1))
    }
    fn u32(self, off: i32) -> Ptr<u32> {
        Ptr::at(self.nth(off, 1))
    }
    fn i8(self, off: i32) -> Ptr<i8> {
        Ptr::at(self.nth(off, 1))
    }
    fn i16(self, off: i32) -> Ptr<i16> {
        Ptr::at(self.nth(off, 1))
    }
    fn i32(self, off: i32) -> Ptr<i32> {
        Ptr::at(self.nth(off, 1))
    }
    /// `i` times `size` bytes further.
    fn nth(self, i: impl Int, size: i32) -> u32 {
        let off = i.word().wrapping_mul(size as u32);
        self.address().wrapping_add(off)
    }
}
impl At for u32 {
    fn address(self) -> u32 {
        self
    }
}
impl At for i32 {
    fn address(self) -> u32 {
        self as u32
    }
}
impl<T> At for Ptr<T> {
    fn address(self) -> u32 {
        self.0
    }
}

/// An address by its number.
pub const fn at(a: u32) -> u32 {
    a
}

/// What is where nobody set anything.
pub const JUNK: [u8; 4] = 0xbad0_0bad_u32.to_le_bytes();

/// A local that the code sets before it reads it, or an argument that nobody
/// set: who does read it gets nothing that would do by chance.
pub fn uninit<T: Copy>() -> T {
    let mut x = MaybeUninit::<T>::zeroed();
    // Nothing else printed has a value that isn't one.
    if core::any::type_name::<T>() != "bool" {
        for k in 0..size_of::<T>() {
            // SAFETY: it is in `x`.
            unsafe { x.as_mut_ptr().cast::<u8>().add(k).write(JUNK[k % 4]) };
        }
    }
    // SAFETY: printed locals are integers, pointers and structs of them, for
    // which any bytes are a value.
    unsafe { x.assume_init() }
}

/// The ARM's arithmetic where Rust's is another: a shift by as many bits as
/// there are, or more, and a division by 0, which gives 0.
pub fn shl<T: Int>(a: T, n: impl Int) -> T {
    T::of(a.word().checked_shl(n.word() & 0xff).unwrap_or(0))
}
pub fn shr<T: Int>(a: T, n: impl Int) -> T {
    let (a, n) = (a.word(), n.word() & 0xff);
    T::of(match T::SIGNED {
        true => (a as i32 >> n.min(31)) as u32,
        false => a.checked_shr(n).unwrap_or(0),
    })
}
pub fn div<T: Int>(a: T, b: T) -> T {
    let (a, b) = (a.word(), b.word());
    T::of(match T::SIGNED {
        _ if b == 0 => 0,
        true => (a as i32).wrapping_div(b as i32) as u32,
        false => a / b,
    })
}
pub fn rem<T: Int>(a: T, b: T) -> T {
    let (a, b) = (a.word(), b.word());
    T::of(match T::SIGNED {
        _ if b == 0 => 0,
        true => (a as i32).wrapping_rem(b as i32) as u32,
        false => a % b,
    })
}

/// The high word of a product.
pub trait MulHi {
    fn mul_hi(self, by: Self) -> Self;
}
impl MulHi for u32 {
    fn mul_hi(self, by: u32) -> u32 {
        ((self as u64 * by as u64) >> 32) as u32
    }
}
impl MulHi for i32 {
    fn mul_hi(self, by: i32) -> i32 {
        ((self as i64 * by as i64) >> 32) as i32
    }
}
pub fn mul_hi<T: MulHi>(a: T, b: T) -> T {
    a.mul_hi(b)
}

/// A function's address. The caller has a `functions`, with a module of each
/// function's name that says it.
#[macro_export]
macro_rules! func {
    ($f:ident) => {
        functions::$f::AT
    };
}
