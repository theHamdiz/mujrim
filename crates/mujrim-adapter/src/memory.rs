//! Large zeroed memory on large pages, and files used as they are.
//!
//! Networks and hash tables are read at random. With ordinary pages of 4 KiB
//! most of those reads first have to look up where the page is.

use std::fs::File;
use std::io;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::ptr::NonNull;

/// # Safety
/// All bytes zero must be a valid value of the type.
pub unsafe trait Zeroable: Send {}

/// # Safety
/// Any bytes must be a valid value of the type.
pub unsafe trait Plain: Zeroable {}

/// Asks for the memory at `place` ahead of its use. It may lie anywhere: nothing is read.
#[inline(always)]
pub fn prefetch<T>(place: *const T) {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: SSE is part of x86-64, and a prefetch never faults.
    unsafe {
        use std::arch::x86_64::{_MM_HINT_T0, _mm_prefetch};
        _mm_prefetch::<_MM_HINT_T0>(place.cast());
    }
    #[cfg(target_arch = "aarch64")]
    // SAFETY: a prefetch never faults and changes nothing that a program can see.
    unsafe {
        std::arch::asm!(
            "prfm pldl1keep, [{place}]",
            place = in(reg) place,
            options(readonly, nostack, preserves_flags),
        );
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    let _ = place;
}

/// A value whose bytes are the content of a file. Processes that open the same
/// file share its memory, which leaves more of the processor's cache to each.
///
/// Replace such a file by renaming another over it. Whoever writes into it
/// changes the value in running programs.
pub struct Mapped<T> {
    #[cfg(unix)]
    start: NonNull<T>,
    #[cfg(not(unix))]
    copy: ZeroedBox<T>,
}

#[cfg(unix)]
// SAFETY: it is only ever read.
unsafe impl<T: Sync> Send for Mapped<T> {}
#[cfg(unix)]
// SAFETY: as above.
unsafe impl<T: Sync> Sync for Mapped<T> {}

impl<T: Plain> Mapped<T> {
    /// Fails when the file has another size than the type.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let (expected, found) = (size_of::<T>() as u64, file.metadata()?.len());
        if found != expected {
            let message = format!("it has {found} bytes instead of {expected}");
            return Err(io::Error::new(io::ErrorKind::InvalidData, message));
        }
        Self::map(file)
    }

    #[cfg(unix)]
    fn map(file: File) -> io::Result<Self> {
        use std::os::fd::AsRawFd;

        const {
            assert!(size_of::<T>() > 0 && align_of::<T>() <= 4096);
        }
        // SAFETY: a new mapping touches no existing memory.
        let start = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size_of::<T>(),
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if start == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let start = NonNull::new(start.cast()).ok_or(io::ErrorKind::OutOfMemory)?;
        Ok(Self { start })
    }

    #[cfg(not(unix))]
    fn map(mut file: File) -> io::Result<Self> {
        let mut copy = ZeroedBox::<T>::new();
        // SAFETY: any bytes are a valid value.
        let bytes = unsafe {
            std::slice::from_raw_parts_mut((&raw mut *copy).cast::<u8>(), size_of::<T>())
        };
        io::Read::read_exact(&mut file, bytes)?;
        Ok(Self { copy })
    }
}

impl<T> Deref for Mapped<T> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        #[cfg(unix)]
        // SAFETY: the mapping has the size of the value, starts at a page, and
        // stays until it is dropped.
        unsafe {
            self.start.as_ref()
        }
        #[cfg(not(unix))]
        &self.copy
    }
}

#[cfg(unix)]
impl<T> Drop for Mapped<T> {
    fn drop(&mut self) {
        // SAFETY: exactly what `mmap` returned, and only once.
        unsafe { libc::munmap(self.start.as_ptr().cast(), size_of::<T>()) };
    }
}

/// A slice that starts as zeros. Its memory is claimed when it is made, as a
/// search that has to wait for it loses time on the clock.
pub struct Zeroed<T> {
    region: Region,
    count: usize,
    values: PhantomData<T>,
}

// SAFETY: it owns its values, like a boxed slice.
unsafe impl<T: Send> Send for Zeroed<T> {}
// SAFETY: as above.
unsafe impl<T: Sync> Sync for Zeroed<T> {}

const LARGE_PAGE: usize = 2 << 20;

/// Bytes for which a thread of its own is worth starting.
const CLEARED_BY_ONE: usize = 64 << 20;
const MOST_CLEARING: usize = 16;

/// How many of `count` values of a size to ask for. Linux promises more memory
/// than it has and ends some program when it cannot keep that, so a request that
/// goes too far is cut to three quarters of what is free.
fn fitting(count: usize, size: usize, free: Option<usize>) -> usize {
    let most = free.map_or(usize::MAX, |bytes| bytes / 4 * 3 / size.max(1));
    if free.is_some_and(|bytes| count.saturating_mul(size) > bytes / 16 * 15) {
        count.min(most)
    } else {
        count
    }
}

/// Bytes that can be claimed without driving other programs out of memory.
fn free_memory() -> Option<usize> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let content = std::fs::read_to_string("/proc/meminfo").ok()?;
    let (_, rest) = content.split_once("MemAvailable:")?;
    let kilobytes: usize = rest.split_whitespace().next()?.parse().ok()?;
    kilobytes.checked_mul(1024)
}

fn threads_for(bytes: usize) -> usize {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    (bytes / CLEARED_BY_ONE).clamp(1, threads.min(MOST_CLEARING))
}

fn zero<T: Zeroable>(values: &mut [T]) {
    // SAFETY: all bytes zero are valid values, and there is nothing to drop.
    unsafe { values.as_mut_ptr().write_bytes(0, values.len()) };
}

impl<T: Zeroable> Zeroed<T> {
    /// # Panics
    /// When the system has not enough memory.
    pub fn new(count: usize) -> Self {
        Self::try_new(count)
            .unwrap_or_else(|| panic!("no memory for {count} values of {} bytes", size_of::<T>()))
    }

    fn try_new(count: usize) -> Option<Self> {
        const {
            assert!(align_of::<T>() <= LARGE_PAGE);
            assert!(!std::mem::needs_drop::<T>());
        }
        let bytes = count.checked_mul(size_of::<T>()).filter(|&bytes| bytes > 0);
        Some(Self {
            region: Region::new(bytes?)?,
            count,
            values: PhantomData,
        })
    }

    /// At most `count` zeros, or fewer when the system has less memory to give.
    ///
    /// # Panics
    /// When there is no memory for a single one.
    pub fn up_to(count: usize) -> Self {
        let mut less = fitting(count, size_of::<T>(), free_memory());
        while less > 1 {
            if let Some(values) = Self::try_new(less) {
                if less < count {
                    let megabytes = (less * size_of::<T>()) >> 20;
                    crate::say!("info string there is memory for {megabytes} MB only");
                }
                return values;
            }
            less /= 2;
        }
        Self::new(1)
    }

    /// Starts again with zeros. Large ones are cleared by several threads.
    pub fn clear(&mut self) {
        let threads = threads_for(self.count * size_of::<T>());
        let size = self.count.div_ceil(threads).max(1);
        let all_started = std::thread::scope(|scope| {
            let mut parts = self.chunks_mut(size);
            let first = parts.next();
            let started = parts.map(|part| {
                let thread = std::thread::Builder::new();
                thread.spawn_scoped(scope, || zero(part)).is_ok()
            });
            let failed = started.filter(|started| !started).count();
            first.map(zero);
            failed == 0
        });
        if !all_started {
            zero(self);
        }
    }
}

impl<T> Deref for Zeroed<T> {
    type Target = [T];

    #[inline(always)]
    fn deref(&self) -> &[T] {
        // SAFETY: the region holds this many values, zeroed when it was made.
        unsafe { std::slice::from_raw_parts(self.region.start.cast().as_ptr(), self.count) }
    }
}

impl<T> DerefMut for Zeroed<T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut [T] {
        // SAFETY: as above, and `self` is borrowed for as long.
        unsafe { std::slice::from_raw_parts_mut(self.region.start.cast().as_ptr(), self.count) }
    }
}

/// One large value that starts as zeros.
pub struct ZeroedBox<T>(Zeroed<T>);

impl<T: Zeroable> ZeroedBox<T> {
    /// # Panics
    /// When the system has not enough memory.
    #[must_use]
    pub fn new() -> Self {
        Self(Zeroed::new(1))
    }

    /// Starts again with zeros.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl<T: Zeroable> Default for ZeroedBox<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Deref for ZeroedBox<T> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        // SAFETY: there is one value, zeroed when it was made.
        unsafe { self.0.region.start.cast().as_ref() }
    }
}

impl<T> DerefMut for ZeroedBox<T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as above, and `self` is borrowed for as long.
        unsafe { self.0.region.start.cast().as_mut() }
    }
}

/// Zeroed bytes aligned to a large page.
struct Region {
    start: NonNull<u8>,
    #[cfg(unix)]
    mapping: (NonNull<u8>, usize),
    #[cfg(not(unix))]
    layout: std::alloc::Layout,
}

#[cfg(unix)]
impl Region {
    fn new(bytes: usize) -> Option<Self> {
        let bytes = bytes.checked_next_multiple_of(LARGE_PAGE)?;
        // One page more than needed leaves room to align the start.
        let length = bytes.checked_add(LARGE_PAGE)?;
        // SAFETY: a new private mapping touches no existing memory.
        let mapping = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                length,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        if mapping == libc::MAP_FAILED {
            return None;
        }
        let mapping = NonNull::new(mapping.cast::<u8>())?;
        // SAFETY: the offset is less than a large page, which was added above.
        let start = unsafe { mapping.add(mapping.align_offset(LARGE_PAGE)) };
        #[cfg(target_os = "linux")]
        // SAFETY: the range lies inside the mapping. This is only advice, and
        // without large pages or with memory
        // that is claimed later everything works the same.
        unsafe {
            libc::madvise(start.as_ptr().cast(), bytes, libc::MADV_HUGEPAGE);
        }
        #[cfg(target_os = "linux")]
        claim(start, bytes);
        Some(Self {
            start,
            mapping: (mapping, length),
        })
    }
}

/// Has the system hand out the pages now, large regions by several threads.
#[cfg(target_os = "linux")]
fn claim(start: NonNull<u8>, bytes: usize) {
    let start = start.as_ptr() as usize;
    let part = bytes
        .div_ceil(threads_for(bytes))
        .next_multiple_of(LARGE_PAGE);
    std::thread::scope(|scope| {
        for offset in (0..bytes).step_by(part) {
            let length = part.min(bytes - offset);
            // SAFETY: the range lies inside a mapping of the caller. Where this
            // fails, pages are handed out on first use as usual.
            let claim = move || unsafe {
                let start = (start + offset) as *mut libc::c_void;
                libc::madvise(start, length, libc::MADV_POPULATE_WRITE);
            };
            if offset + length < bytes {
                // Without another thread the part is claimed on first use.
                let _ = std::thread::Builder::new().spawn_scoped(scope, claim);
            } else {
                claim();
            }
        }
    });
}

#[cfg(unix)]
impl Drop for Region {
    fn drop(&mut self) {
        // SAFETY: exactly what `mmap` returned, and only once.
        unsafe { libc::munmap(self.mapping.0.as_ptr().cast(), self.mapping.1) };
    }
}

#[cfg(not(unix))]
impl Region {
    fn new(bytes: usize) -> Option<Self> {
        let layout = std::alloc::Layout::from_size_align(bytes, 4096).ok()?;
        // SAFETY: the size is not zero.
        let start = NonNull::new(unsafe { std::alloc::alloc_zeroed(layout) })?;
        Some(Self { start, layout })
    }
}

#[cfg(not(unix))]
impl Drop for Region {
    fn drop(&mut self) {
        // SAFETY: allocated with this layout, and freed only once.
        unsafe { std::alloc::dealloc(self.start.as_ptr(), self.layout) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // SAFETY: zero is a number.
    unsafe impl Zeroable for u64 {}
    // SAFETY: all bytes are a number.
    unsafe impl Plain for u64 {}

    #[test]
    fn a_mapped_file_is_the_value_even_after_it_was_replaced() {
        let path = std::env::temp_dir().join(format!("mujrim-mapped-{}", std::process::id()));
        let other = path.with_extension("new");
        std::fs::write(&path, 7u64.to_ne_bytes()).unwrap();
        let first = Mapped::<u64>::open(&path).unwrap();
        std::fs::write(&other, 9u64.to_ne_bytes()).unwrap();
        std::fs::rename(&other, &path).unwrap();
        let second = Mapped::<u64>::open(&path).unwrap();
        assert_eq!((*first, *second), (7, 9));
        std::fs::write(&path, "short").unwrap();
        let error = Mapped::<u64>::open(&path).err().unwrap().to_string();
        assert!(error.contains("5 bytes instead of 8"), "{error}");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn memory_starts_and_restarts_as_zeros() {
        for count in [1, 1000, (5 << 20) / 8, (150 << 20) / 8 + 3] {
            let mut values = Zeroed::<u64>::new(count);
            assert_eq!(values.len(), count);
            assert!(values.iter().all(|&value| value == 0));
            values.fill(7);
            assert!(values.iter().all(|&value| value == 7));
            values.clear();
            assert_eq!(values.len(), count);
            assert!(values.iter().all(|&value| value == 0));
        }
    }

    #[test]
    fn a_single_value_is_used_like_a_box() {
        let mut value = ZeroedBox::<u64>::new();
        *value += 3;
        assert_eq!(*value, 3);
        value.clear();
        assert_eq!(*value, 0);
    }

    #[test]
    #[should_panic(expected = "no memory")]
    fn impossible_sizes_are_refused() {
        Zeroed::<u64>::new(usize::MAX / 4);
    }

    #[test]
    fn a_request_beyond_the_memory_gets_what_there_is() {
        assert_eq!(Zeroed::<u64>::up_to(1000).len(), 1000);
        assert_eq!(Zeroed::<u64>::up_to(0).len(), 1);
        #[cfg(target_os = "linux")]
        assert!(free_memory().is_some());
        assert_eq!(fitting(100, 8, None), 100);
        assert_eq!(fitting(100, 8, Some(1600)), 100);
        assert_eq!(fitting(1000, 8, Some(1600)), 150);
        assert_eq!(fitting(usize::MAX, 8, Some(1600)), 150);
    }
}
