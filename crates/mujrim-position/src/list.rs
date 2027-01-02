use std::mem::MaybeUninit;
use std::ops::{Deref, DerefMut};

/// A list of at most `MOST` items stored in place. Creating one writes nothing,
/// which matters for lists made at every position of a search.
pub struct List<T: Copy, const MOST: usize> {
    items: [MaybeUninit<T>; MOST],
    /// Items below this index are initialised; never above `MOST`.
    len: usize,
}

impl<T: Copy, const MOST: usize> List<T, MOST> {
    #[inline(always)]
    pub const fn new() -> Self {
        Self {
            items: [const { MaybeUninit::uninit() }; MOST],
            len: 0,
        }
    }

    /// Adds an item. A full list drops it, which callers avoid by their choice
    /// of `MOST`.
    #[inline(always)]
    pub fn push(&mut self, item: T) {
        self.push_if(true, item);
    }

    /// Adds the item when `keep` holds, without a jump.
    #[inline(always)]
    pub fn push_if(&mut self, keep: bool, item: T) {
        debug_assert!(!keep || self.len < MOST, "the list is full");
        if let Some(slot) = self.items.get_mut(self.len) {
            slot.write(item);
            self.len += usize::from(keep);
        }
    }

    /// Adds the first `count` of some items, or nothing unless all would fit.
    ///
    /// # Safety
    ///
    /// The first `count` items must be valid, and all must be readable as bytes.
    #[cfg(rays)]
    #[inline(always)]
    pub(crate) unsafe fn extend_from_raw<const N: usize>(
        &mut self,
        items: *const [T; N],
        count: u32,
    ) {
        let room = self.len + N <= MOST && count as usize <= N;
        debug_assert!(room, "the list is full");
        if room {
            // SAFETY: there is room for all, and only valid ones count.
            unsafe {
                let end = self.items.as_mut_ptr().add(self.len);
                end.cast::<[MaybeUninit<T>; N]>()
                    .copy_from_nonoverlapping(items.cast(), 1);
            }
            self.len += count as usize;
        }
    }

    #[inline(always)]
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Keeps the first `len` items.
    #[inline(always)]
    pub fn truncate(&mut self, len: usize) {
        self.len = self.len.min(len);
    }

    #[inline(always)]
    pub fn as_slice(&self) -> &[T] {
        self
    }

    #[inline(always)]
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        self
    }
}

impl<T: Copy, const MOST: usize> Default for List<T, MOST> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const MOST: usize> Clone for List<T, MOST> {
    fn clone(&self) -> Self {
        let mut list = Self::new();
        self.iter().for_each(|&item| list.push(item));
        list
    }
}

impl<T: Copy, const MOST: usize> Deref for List<T, MOST> {
    type Target = [T];

    #[inline(always)]
    fn deref(&self) -> &[T] {
        // SAFETY: the first `len` items were written by `push_if`.
        unsafe { std::slice::from_raw_parts(self.items.as_ptr().cast(), self.len) }
    }
}

impl<T: Copy, const MOST: usize> DerefMut for List<T, MOST> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut [T] {
        // SAFETY: as above, and `self` is borrowed for as long as the slice.
        unsafe { std::slice::from_raw_parts_mut(self.items.as_mut_ptr().cast(), self.len) }
    }
}

impl<'a, T: Copy, const MOST: usize> IntoIterator for &'a List<T, MOST> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_was_pushed_in_order() {
        let mut list = List::<u32, 4>::new();
        assert!(list.is_empty());
        for (item, keep) in [(1, true), (2, false), (3, true), (4, true), (5, true)] {
            list.push_if(keep, item);
        }
        assert_eq!(list[..], [1, 3, 4, 5]);
        list.swap(0, 3);
        assert_eq!(list.clone()[..], [5, 3, 4, 1]);
        list.truncate(3);
        assert_eq!((&list).into_iter().sum::<u32>(), 12);
        list.clear();
        assert!(list.is_empty());
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn a_full_list_drops_items() {
        let mut list = List::<u8, 2>::new();
        (0..9).for_each(|item| list.push(item));
        assert_eq!(list[..], [0, 1]);
    }
}
