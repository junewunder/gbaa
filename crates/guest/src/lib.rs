//! What a function printed by the lifter is written with: pointers of 32
//! bits, memory nobody has described, tables, calls by address.
//!
//! An address is the machine's own: the game's memory is where the game has
//! it, and locals whose address is taken are below 4 GB. Arithmetic wraps,
//! as the ARM's does.
//!
//! ```text
//! *p.u16(0x3c) += 1          the u16 0x3c bytes past `p`, a number or a Ptr
//! *p.u32(0x88).u8(4)         followed: a word read is a number
//! *p.nth(i, 0x24).u8(2)      `i` times 0x24 bytes further
//! at(0x08001000)             an address in the ROM
//! D_03001000                 something at a fixed address: a Place
//! x.field.ptr()              the address of what `x.field` is
//! p[i]                       the `T` `i` past the one at `p`
//! table.first()              the address of a table's first element
//! ```
#![no_std]

use core::marker::PhantomData;
use core::mem::size_of;
use core::ops::{Deref, DerefMut, Index, IndexMut};

/// The address of a `T`.
#[repr(transparent)]
pub struct Ptr<T>(u32, PhantomData<*const T>);

/// A `T` in memory. Unlike a [`Ptr`] it stands for what is there, so that
/// `place.u8(4)` is 4 past the address it holds, not 4 past its own.
#[repr(transparent)]
pub struct Place<T>(Ptr<T>);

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
}

impl<T> Deref for Ptr<T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: whoever made it says a `T` is there, as C's code does.
        unsafe { &*(self.0 as usize as *const T) }
    }
}
/// `p[i]` is the `T` `i` further, as in C.
impl<T, I: Int> Index<I> for Ptr<T> {
    type Output = T;
    fn index(&self, i: I) -> &T {
        let p = self.add(i);
        // SAFETY: as above.
        unsafe { &*(p.0 as usize as *const T) }
    }
}
impl<T, I: Int> IndexMut<I> for Ptr<T> {
    fn index_mut(&mut self, i: I) -> &mut T {
        let p = self.add(i);
        // SAFETY: as above; the game has one thread.
        unsafe { &mut *(p.0 as usize as *mut T) }
    }
}
impl<T> DerefMut for Ptr<T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as above; the game has one thread.
        unsafe { &mut *(self.0 as usize as *mut T) }
    }
}

impl<T> Place<T> {
    pub const fn at(a: u32) -> Place<T> {
        Place(Ptr::at(a))
    }
    pub fn ptr(&self) -> Ptr<T> {
        self.0
    }
}
impl<T> Deref for Place<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
impl<T> DerefMut for Place<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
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
impl<T, const OFF: usize> Part<T, OFF> {
    pub fn ptr(&self) -> Ptr<T> {
        Addr::ptr(self).cast::<u8>().add(OFF as u32).cast()
    }
}
impl<T, const OFF: usize> Deref for Part<T, OFF> {
    type Target = T;
    fn deref(&self) -> &T {
        let a = self as *const Self as usize + OFF;
        // SAFETY: what holds it has a `T` there.
        unsafe { &*(a as *const T) }
    }
}
impl<T, const OFF: usize> DerefMut for Part<T, OFF> {
    fn deref_mut(&mut self) -> &mut T {
        let a = self as *mut Self as usize + OFF;
        // SAFETY: as above.
        unsafe { &mut *(a as *mut T) }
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

impl<T, const N: usize> Arr<T, N> {
    pub fn first(&self) -> Ptr<T> {
        self.ptr().cast()
    }
}
impl<T, const N: usize, I: Int> Index<I> for Arr<T, N> {
    type Output = T;
    fn index(&self, i: I) -> &T {
        // SAFETY: C's tables say how long they are only now and then, and
        // its code goes past the end of those that do.
        unsafe { &*element(self.0.as_ptr(), i) }
    }
}
impl<T, const N: usize, I: Int> IndexMut<I> for Arr<T, N> {
    fn index_mut(&mut self, i: I) -> &mut T {
        // SAFETY: as above.
        unsafe { &mut *element(self.0.as_ptr(), i).cast_mut() }
    }
}

fn element<T>(first: *const T, i: impl Int) -> *const T {
    first.wrapping_offset(i.word() as i32 as isize)
}

/// The address of a field, an element or a local.
pub trait Addr: Sized {
    fn ptr(&self) -> Ptr<Self> {
        let a = self as *const Self as usize;
        Ptr::at(u32::try_from(a).expect("an address below 4 GB"))
    }
}
impl<T> Addr for T {}

/// An integer, as the register that holds it.
pub trait Int: Copy {
    fn word(self) -> u32;
}
macro_rules! ints {
    ($($t:ty)*) => { $(impl Int for $t {
        fn word(self) -> u32 {
            self as i32 as u32
        }
    })* };
}
ints!(u8 u16 u32 i8 i16 i32);

/// An address: what is so many bytes past it.
pub trait At: Copy {
    fn address(self) -> u32;
    fn u8(self, off: i32) -> Place<u8> {
        Place::at(self.nth(off, 1))
    }
    fn u16(self, off: i32) -> Place<u16> {
        Place::at(self.nth(off, 1))
    }
    fn u32(self, off: i32) -> Place<u32> {
        Place::at(self.nth(off, 1))
    }
    fn i8(self, off: i32) -> Place<i8> {
        Place::at(self.nth(off, 1))
    }
    fn i16(self, off: i32) -> Place<i16> {
        Place::at(self.nth(off, 1))
    }
    fn i32(self, off: i32) -> Place<i32> {
        Place::at(self.nth(off, 1))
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

/// A local that the code sets before it reads it.
pub fn uninit<T: Copy>() -> T {
    // SAFETY: printed locals are integers, pointers and structs of them, for
    // which zeros are a value.
    unsafe { core::mem::zeroed() }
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
/// A call through an address. The caller has a `call(address, &[u32]) -> u32`.
#[macro_export]
macro_rules! call {
    ($f:expr $(, $a:expr)*) => { call($f, &[$($a),*]) };
}
/// A call to the BIOS, by its number. The caller has a
/// `bios(number, &[u32]) -> u32`.
#[macro_export]
macro_rules! bios {
    ($n:expr $(, $a:expr)*) => { bios($n, &[$($a),*]) };
}
