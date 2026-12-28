/// A named ROM array indexed by a guest word. Scaling an ARM index
/// discards its high bits before the addition, even for an in-bounds load.
pub struct RomTable<T: 'static, const N: usize>(&'static [T; N]);

impl<T, const N: usize> std::ops::Index<u32> for RomTable<T, N> {
    type Output = T;

    fn index(&self, i: u32) -> &T {
        let mask = u32::MAX / std::mem::size_of::<T>() as u32;
        &self.0[(i & mask) as usize]
    }
}
