//! Hash table shared by all threads without locks.

use std::sync::atomic::{AtomicU16, AtomicU64, Ordering::Relaxed};

use adapter::memory::{self, Zeroable, Zeroed};
use position::Move;

use crate::search::{MATE_IN_MAX, MAX_PLY};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    None,
    /// The true score is at most the stored one.
    Upper,
    /// The true score is at least the stored one.
    Lower,
    Exact,
}

impl Bound {
    const ALL: [Self; 4] = [Self::None, Self::Upper, Self::Lower, Self::Exact];

    /// Whether the stored `score` settles which side of `limit` the truth is on.
    pub fn proves(self, score: i32, limit: i32) -> bool {
        match self {
            Self::None => false,
            Self::Exact => true,
            Self::Lower => score >= limit,
            Self::Upper => score < limit,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub mv: Move,
    pub score: i32,
    /// Static evaluation before corrections.
    pub eval: i32,
    pub depth: i32,
    pub bound: Bound,
    pub on_line: bool,
}

/// Ages wrap after 32 searches.
const AGES: u8 = 32;

/// Packs an entry into 64 bits: move, score, evaluation, depth, then age (5
/// bits), whether it was on the main line (1) and bound (2).
fn pack(entry: &Entry, age: u8) -> u64 {
    let meta = age << 3 | u8::from(entry.on_line) << 2 | entry.bound as u8;
    u64::from(entry.mv.bits())
        | u64::from(entry.score as i16 as u16) << 16
        | u64::from(entry.eval as i16 as u16) << 32
        | u64::from(entry.depth.clamp(0, 255) as u8) << 48
        | u64::from(meta) << 56
}

fn unpack(data: u64) -> Entry {
    let meta = (data >> 56) as u8;
    Entry {
        mv: Move::from_bits(data as u16),
        score: i32::from((data >> 16) as i16),
        eval: i32::from((data >> 32) as i16),
        depth: i32::from((data >> 48) as u8),
        bound: Bound::ALL[usize::from(meta & 3)],
        on_line: meta & 4 != 0,
    }
}

#[derive(Default)]
#[repr(C, align(32))]
struct Bucket {
    entries: [AtomicU64; 3],
    keys: [AtomicU16; 3],
}

// SAFETY: its fields are atomic numbers.
unsafe impl Zeroable for Bucket {}

pub struct Table {
    buckets: Zeroed<Bucket>,
    age: u8,
}

impl Table {
    pub fn new(megabytes: usize) -> Self {
        let count = (megabytes << 20) / size_of::<Bucket>();
        let buckets = Zeroed::up_to(count);
        Self { buckets, age: 0 }
    }

    pub fn clear(&mut self) {
        self.buckets.clear();
        self.age = 0;
    }

    /// Marks the entries of earlier searches as old.
    pub fn start_search(&mut self) {
        self.age = (self.age + 1) % AGES;
    }

    fn index(&self, key: u64) -> usize {
        ((u128::from(key) * self.buckets.len() as u128) >> 64) as usize
    }

    #[inline]
    pub fn prefetch(&self, key: u64) {
        memory::prefetch(self.buckets.as_ptr().wrapping_add(self.index(key)));
    }

    #[inline]
    pub fn read(&self, key: u64, ply: usize) -> Option<Entry> {
        let bucket = &self.buckets[self.index(key)];
        let slot = bucket
            .keys
            .iter()
            .position(|known| known.load(Relaxed) == key as u16)?;
        let mut entry = unpack(bucket.entries[slot].load(Relaxed));
        if entry.bound == Bound::None && entry.eval == 0 && !entry.mv.is_some() {
            return None;
        }
        entry.score = from_node(entry.score, ply);
        Some(entry)
    }

    pub fn write(&self, key: u64, ply: usize, mut entry: Entry) {
        entry.score = from_root(entry.score, ply);
        let bucket = &self.buckets[self.index(key)];
        let mut slot = 0;
        let mut lowest = i32::MAX;
        for (index, (data, known)) in bucket.entries.iter().zip(&bucket.keys).enumerate() {
            if known.load(Relaxed) == key as u16 {
                slot = index;
                break;
            }
            let data = data.load(Relaxed);
            let age = (data >> 59) as u8;
            let searches_ago = (AGES + self.age - age) % AGES;
            let worth = unpack(data).depth - 6 * i32::from(searches_ago);
            if worth < lowest {
                lowest = worth;
                slot = index;
            }
        }

        let data = bucket.entries[slot].load(Relaxed);
        if bucket.keys[slot].load(Relaxed) == key as u16 {
            let old = unpack(data);
            if !entry.mv.is_some() {
                entry.mv = old.mv;
            }
            // Keep a clearly deeper result of this same search.
            let same_search = (data >> 59) as u8 == self.age;
            let shallower = entry.depth + 4 + 2 * i32::from(entry.on_line) <= old.depth;
            if same_search && shallower && entry.bound != Bound::Exact {
                return;
            }
        }
        // Threads often agree. Writing the same again would only take the cache
        // line away from the others.
        let new = pack(&entry, self.age);
        if new != data {
            bucket.entries[slot].store(new, Relaxed);
        }
        if bucket.keys[slot].load(Relaxed) != key as u16 {
            bucket.keys[slot].store(key as u16, Relaxed);
        }
    }

    /// Share of entries written by the current search, in thousandths.
    pub fn fullness(&self) -> usize {
        let sample = &self.buckets[..self.buckets.len().min(1000)];
        let used = sample
            .iter()
            .flat_map(|bucket| &bucket.entries)
            .filter(|data| {
                let data = data.load(Relaxed);
                data != 0 && (data >> 59) as u8 == self.age
            });
        used.count() * 1000 / (sample.len() * 3)
    }
}

/// Mates are stored as a distance from the position, not from the root.
fn from_root(score: i32, ply: usize) -> i32 {
    match score {
        MATE_IN_MAX.. => score + ply as i32,
        _ if score <= -MATE_IN_MAX => score - ply as i32,
        _ => score,
    }
}

fn from_node(score: i32, ply: usize) -> i32 {
    match score {
        MATE_IN_MAX.. => score - ply as i32,
        _ if score <= -MATE_IN_MAX => score + ply as i32,
        _ => score,
    }
}

const _: () = assert!(size_of::<Bucket>() == 32 && MAX_PLY < 256);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::MATE;

    fn entry(depth: i32, score: i32) -> Entry {
        Entry {
            mv: Move::from_bits(0x1234),
            score,
            eval: -77,
            depth,
            bound: Bound::Lower,
            on_line: true,
        }
    }

    #[test]
    fn entries_survive_storage() {
        let table = Table::new(1);
        for (key, score) in [(1, 0), (u64::MAX, -12_345), (1 << 63 | 5, 999)] {
            table.write(key, 3, entry(17, score));
            assert_eq!(table.read(key, 9), Some(entry(17, score)));
        }
        assert_eq!(table.read(2, 0), None);
    }

    #[test]
    fn a_mate_is_as_far_as_it_is_from_where_it_is_read() {
        let table = Table::new(1);
        // Mate five plies after the node at ply 10.
        table.write(9, 10, entry(4, MATE - 15));
        assert_eq!(table.read(9, 2).unwrap().score, MATE - 7);
        table.write(9, 10, entry(4, -(MATE - 15)));
        assert_eq!(table.read(9, 2).unwrap().score, -(MATE - 7));
    }

    #[test]
    fn shallow_and_old_entries_are_replaced_first() {
        let mut table = Table::new(1);
        // The same bucket: only the low bits differ.
        for (key, depth) in [(1, 20), (2, 3), (3, 15)] {
            table.write(key, 0, entry(depth, 0));
        }
        table.write(4, 0, entry(5, 0));
        assert!(table.read(2, 0).is_none());
        assert!(table.read(1, 0).is_some() && table.read(3, 0).is_some());
        for _ in 0..4 {
            table.start_search();
        }
        table.write(4, 0, entry(5, 0));
        table.write(5, 0, entry(1, 0));
        assert!(
            table.read(3, 0).is_none(),
            "an old deep entry outlived a new one"
        );
        assert!(table.read(4, 0).is_some());
    }

    #[test]
    fn clearing_keeps_the_size() {
        let mut table = Table::new(3);
        let buckets = table.buckets.len();
        table.write(1, 0, entry(1, 1));
        table.clear();
        assert_eq!(table.buckets.len(), buckets);
        assert!(table.read(1, 0).is_none());
    }
}
