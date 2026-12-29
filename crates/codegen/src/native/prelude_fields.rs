// Typed pointers from the names files (native/lift-typed-access;
// `codegen::native::fields`): what the `t` module's accessors and the
// accesses printed through them need. Written into a lifted crate only
// when its lift has types. A `Ref` here is only a typed address: `get`
// and `set` are `ld*` and `st*` at it, whatever it points at, but `get`
// checks it is aligned as its type is (native/lift-aligned-loads).

/// The `t` module's name for a typed pointer.
pub type Ptr<T> = Ref<T>;

impl<T> Ref<T> {
    pub const fn at(a: u32) -> Ref<T> {
        Ref(a, std::marker::PhantomData)
    }

    /// A field `off` bytes in.
    #[inline(always)]
    pub const fn field<F>(self, off: u32) -> Ref<F> {
        Ref(self.0.wrapping_add(off), std::marker::PhantomData)
    }
}

/// A type the guest lays out: its size there.
pub trait Guest {
    const SIZE: u32;
}
impl Guest for u8 {
    const SIZE: u32 = 1;
}
impl Guest for u16 {
    const SIZE: u32 = 2;
}
impl Guest for u32 {
    const SIZE: u32 = 4;
}
impl Guest for i8 {
    const SIZE: u32 = 1;
}
impl Guest for i16 {
    const SIZE: u32 = 2;
}
impl Guest for i32 {
    const SIZE: u32 = 4;
}
impl<T> Guest for Ref<T> {
    const SIZE: u32 = 4;
}
impl<T: Guest, const N: usize> Guest for [T; N] {
    const SIZE: u32 = T::SIZE * N as u32;
}

impl<T: Guest, const N: usize> Ref<[T; N]> {
    /// `&a[i]`.
    #[inline(always)]
    pub fn idx(self, i: u32) -> Ref<T> {
        Ref(self.0.wrapping_add(i.wrapping_mul(T::SIZE)), std::marker::PhantomData)
    }
}

impl<T: Guest> Ref<T> {
    /// `&p[i]`: the `i`th `T` on from this one.
    #[inline(always)]
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, i: u32) -> Ref<T> {
        Ref(self.0.wrapping_add(i.wrapping_mul(T::SIZE)), std::marker::PhantomData)
    }

    /// `p - i`: the `i`th `T` back from this one.
    #[inline(always)]
    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, i: u32) -> Ref<T> {
        Ref(self.0.wrapping_sub(i.wrapping_mul(T::SIZE)), std::marker::PhantomData)
    }
}

/// A value loaded or stored whole: its bytes.
pub trait Word {
    const BYTES: u32;
}
impl Word for u8 {
    const BYTES: u32 = 1;
}
impl Word for u16 {
    const BYTES: u32 = 2;
}
impl Word for u32 {
    const BYTES: u32 = 4;
}
impl Word for i8 {
    const BYTES: u32 = 1;
}
impl Word for i16 {
    const BYTES: u32 = 2;
}
impl Word for i32 {
    const BYTES: u32 = 4;
}

/// A signed C integer (`s8`, `s16`, `s32`): [`Game::val`] loads it as C
/// reads it, sign-extended to an `i32`.
pub trait Signed: Word {}
impl Signed for i8 {}
impl Signed for i16 {}
impl Signed for i32 {}
impl<T> Word for Ref<T> {
    const BYTES: u32 = 4;
}

#[cold]
#[track_caller]
fn misaligned(a: u32, n: u32) -> ! {
    panic!("typed pointer {a:#010x} to {n} bytes isn't aligned to {n}: a load its C type doesn't explain")
}

/// A bitfield (`T x : N` in C): `N` bits from bit `LO` of the `T` its
/// accessor points at, which loads and stores as that `T`.
pub struct Bits<T, const LO: u32, const N: u32>(pub T);
impl<T: Word, const LO: u32, const N: u32> Word for Bits<T, LO, N> {
    const BYTES: u32 = T::BYTES;
}

impl Game {
    /// `*p`, as `ld8`, `ld16` or `ld32` loads it, `p` checked aligned as
    /// its C type is: the lift prints a typed load without the rotate a
    /// misaligned `ldr` or `ldrh` would give it (native/lift-aligned-loads).
    #[inline(always)]
    #[track_caller]
    pub fn get<T: Word>(&mut self, p: Ref<T>) -> u32 {
        if p.0 & (T::BYTES - 1) != 0 {
            misaligned(p.0, T::BYTES);
        }
        match T::BYTES {
            1 => ld8(self, p.0),
            2 => ld16(self, p.0),
            _ => ld32(self, p.0),
        }
    }

    /// `*p` as C reads a signed field: [`Game::get`]'s bytes sign-extended
    /// to an `i32` (`ldrsb`, `ldrsh`, `ldr`), so a value compared signed
    /// needs no cast (readable/lift-signed-loads, [`Signed`]).
    #[inline(always)]
    #[track_caller]
    pub fn val<T: Signed>(&mut self, p: Ref<T>) -> i32 {
        let v = self.get(p);
        match T::BYTES {
            1 => v as i8 as i32,
            2 => v as i16 as i32,
            _ => v as i32,
        }
    }

    /// `*p = v`, as `st8`, `st16` or `st32` stores it.
    #[inline(always)]
    pub fn set<T: Word>(&mut self, p: Ref<T>, v: u32) {
        match T::BYTES {
            1 => st8(self, p.0, v),
            2 => st16(self, p.0 & !1, v),
            _ => st32(self, p.0 & !3, v),
        }
    }

    /// `p`'s bitfield set to `v` (`x.f = v;`, native/lift-bitfields): a
    /// load of the bytes that hold it, then a store of them with the
    /// field's bits replaced by `v`'s low ones, as the code it stands for
    /// does.
    #[inline(always)]
    pub fn set_bits<T: Word, const LO: u32, const N: u32>(&mut self, p: Ref<Bits<T, LO, N>>, v: u32) {
        let old = self.get(p);
        let mask = (u32::MAX >> (32 - N)) << LO;
        self.set(p, (old & !mask) | ((v << LO) & mask));
    }
}

/// A stack local of a C type, lent to callees (native/lift-stack-typed-locals;
/// `codegen::native::frame::lend`): its `N`
/// bytes as cells, so a `Lent` of it and its own accesses share them, each
/// access one field (`s.get(|s| s.mark())`).
pub struct Local<T, const N: usize>([std::cell::Cell<u8>; N], std::marker::PhantomData<T>);

impl<T, const N: usize> Local<T, N> {
    /// Zeroed, as a frame's bytes the lift doesn't keep start.
    pub fn new() -> Local<T, N> {
        Local::of([0; N])
    }

    /// Of these bytes (a `--shadow-locals` lift's, the frame's).
    pub fn of(b: [u8; N]) -> Local<T, N> {
        Local(b.map(std::cell::Cell::new), std::marker::PhantomData)
    }

    /// Its bytes, for a flush to the frame.
    pub fn bytes(&self) -> [u8; N] {
        std::array::from_fn(|j| self.0[j].get())
    }

    /// A `Lent` of it, `at` bytes in.
    pub fn lend<U>(&self, at: i32) -> Lent<'_, U> {
        Lent::cells(&self.0, at, 0)
    }

    /// A `Lent` of it `at` bytes in, which the frame's bytes from `guest`
    /// shadow.
    pub fn shadow<U>(&self, at: i32, guest: u32) -> Lent<'_, U> {
        Lent::cells(&self.0, at, guest)
    }

    /// The field `f` picks, loaded.
    #[inline(always)]
    pub fn get<F: Word>(&self, f: impl FnOnce(Ref<T>) -> Ref<F>) -> u32 {
        self.lend::<T>(0).ld_local(f(Ref::at(0)).0 as i32, F::BYTES as usize, 0)
    }

    /// The field `f` picks, set to `v`'s low bytes.
    #[inline(always)]
    pub fn set<F: Word>(&self, f: impl FnOnce(Ref<T>) -> Ref<F>, v: u32) {
        self.lend::<T>(0).st_local(f(Ref::at(0)).0 as i32, F::BYTES as usize, v, 0)
    }
}

impl<'a, T> Lent<'a, T> {
    /// The field `f` picks of the `T` it points at, loaded; `func` is the
    /// function, named if it reaches past the local.
    #[inline(always)]
    pub fn get<F: Word>(self, g: &mut Game, f: impl FnOnce(Ref<T>) -> Ref<F>, func: u32) -> u32 {
        self.ld(g, f(Ref::at(0)).0 as i32, F::BYTES as usize, func)
    }

    /// The field `f` picks of the `T` it points at, set to `v`'s low bytes.
    #[inline(always)]
    pub fn set<F: Word>(self, g: &mut Game, f: impl FnOnce(Ref<T>) -> Ref<F>, v: u32, func: u32) {
        self.st(g, f(Ref::at(0)).0 as i32, F::BYTES as usize, v, func)
    }
}
