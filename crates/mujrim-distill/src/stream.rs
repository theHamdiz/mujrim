//! The endless, shuffled stream of training positions.
//!
//! Chunks from all files are visited in random order. A block of them is
//! decoded, thinned out and shuffled as a whole. Everything follows from the
//! seed and a [`Cursor`], so a stopped run goes on with the next position.

use std::collections::VecDeque;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};

use serde::{Deserialize, Serialize};

use crate::binpack::{self, Chunk, Sample};
use crate::random::Random;
use crate::record::{Record, SIZE};

/// Scores with this value mark positions that are not meant for training.
const SKIPPED: i16 = 32002;
/// Openings repeat too often to teach much.
const FIRST_PLY: u16 = 16;
/// Parts of a block that are shuffled on their own, for speed.
const PILES: usize = 64;
/// Chunks looked at to learn how common each number of pieces is.
const SURVEYED: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub seed: u64,
    pub chunks_per_block: usize,
    /// Share of the usable positions to train on. Neighbours in a game are
    /// alike, so a small share of much data is better than all of little.
    pub keep: f32,
    /// One of this many chunks is never trained on, but tells how the network
    /// does on positions it has not seen. Zero holds back none.
    #[serde(default)]
    pub held_out: u64,
    /// Whether positions that stand alone in a file, not in a game with their
    /// neighbours, are all used.
    #[serde(default)]
    pub all_single: bool,
    /// Positions that are mixed into those of the files.
    #[serde(default)]
    pub lessons: Option<Lessons>,
}

/// A file of records, and how much of the stream comes from it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lessons {
    pub file: PathBuf,
    pub share: f32,
}

impl Lessons {
    /// Puts them between `records`. Which ones and where depends only on `random`.
    fn mix(&self, lessons: &[Record], records: &mut Vec<Record>, mut random: Random) {
        let count = records.len() as f32 * self.share / (1.0 - self.share);
        records.reserve_exact(count as usize);
        for _ in 0..count as usize {
            let lesson = lessons[random.below(lessons.len())];
            let place = random.below(records.len() + 1);
            records.push(lesson);
            let last = records.len() - 1;
            records.swap(place, last);
        }
    }
}

/// Reads a file of records.
pub fn records(path: &Path) -> Result<Vec<Record>, String> {
    let named = |error: &str| format!("{}: {error}", path.display());
    let content = std::fs::read(path).map_err(|error| named(&error.to_string()))?;
    let (parts, rest) = content.as_chunks::<SIZE>();
    let records: Option<Vec<_>> = parts.iter().map(Record::from_bytes).collect();
    records
        .filter(|_| rest.is_empty())
        .ok_or_else(|| named("these are no positions"))
}

impl Settings {
    /// Depends only on the chunk, so every run holds back the same ones.
    fn holds_out(&self, chunk: Chunk) -> bool {
        self.held_out > 0
            && Random::new(&[chunk.offset, u64::from(chunk.len)])
                .next()
                .is_multiple_of(self.held_out)
    }
}

/// The next position of the stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    /// Files of the current pass, which new files do not change.
    pub files: Vec<PathBuf>,
    pub pass: u64,
    pub block: usize,
    /// Positions of the block that were already used.
    pub used: usize,
}

/// A quiet position the network can learn from.
fn usable(sample: &Sample) -> bool {
    sample.score != SKIPPED
        && sample.ply >= FIRST_PLY
        && !sample.mv.is_noisy()
        && !sample.position.in_check()
}

/// Finds the files that can be trained on now.
pub type Finder = Arc<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

pub struct Stream {
    settings: Settings,
    threads: usize,
    find: Finder,
    cursor: Cursor,
    order: Vec<(usize, Chunk)>,
    chances: [f32; 33],
    lessons: Vec<Record>,
}

impl Stream {
    /// Starts at `cursor`, or at the beginning of a first pass.
    pub fn new(
        settings: Settings,
        threads: usize,
        find: Finder,
        cursor: Option<Cursor>,
    ) -> Result<Self, String> {
        if settings.chunks_per_block == 0 || !(0.0..=1.0).contains(&settings.keep) {
            return Err("blocks need chunks, and the kept share is between 0 and 1".to_owned());
        }
        let lessons = match &settings.lessons {
            Some(lessons) if !(0.0..0.9).contains(&lessons.share) => {
                return Err("lessons can be at most nine tenths of the positions".to_owned());
            }
            Some(lessons) => records(&lessons.file)?,
            None => Vec::new(),
        };
        if settings.lessons.is_some() && lessons.is_empty() {
            return Err("there are no lessons to mix in".to_owned());
        }
        let cursor = cursor.unwrap_or_else(|| Cursor {
            files: find(),
            pass: 0,
            block: 0,
            used: 0,
        });
        let mut stream = Self {
            settings,
            threads: threads.max(1),
            find,
            cursor,
            order: Vec::new(),
            chances: [0.0; 33],
            lessons,
        };
        stream.open()?;
        Ok(stream)
    }

    /// Prepares the pass the cursor is in.
    fn open(&mut self) -> Result<(), String> {
        self.order.clear();
        for (index, path) in self.cursor.files.iter().enumerate() {
            let named = |error| format!("{}: {error}", path.display());
            let chunks = binpack::chunks(path).map_err(named)?;
            self.order.extend(
                chunks
                    .into_iter()
                    .filter(|&chunk| !self.settings.holds_out(chunk))
                    .map(|chunk| (index, chunk)),
            );
        }
        if self.order.is_empty() {
            return Err("there are no training files yet".to_owned());
        }
        Random::new(&[self.settings.seed, self.cursor.pass]).shuffle(&mut self.order);
        self.chances = self.survey()?;
        Ok(())
    }

    /// How likely a position with each number of pieces is to be kept. The files
    /// hold far more openings than anything else, so those are kept more rarely.
    fn survey(&self) -> Result<[f32; 33], String> {
        let step = self.order.len().div_ceil(SURVEYED);
        let sampled: Vec<_> = self.order.iter().step_by(step).copied().collect();
        let counts = self.each_chunk(&sampled, |_, content| {
            let mut counts = [0u64; 33];
            binpack::decode(content, |sample| {
                if usable(sample) && !(self.settings.all_single && sample.alone) {
                    counts[sample.position.occupied().count_ones() as usize] += 1;
                }
            })?;
            Ok(counts)
        })?;
        let mut total = [0u64; 33];
        for counts in counts {
            total
                .iter_mut()
                .zip(counts)
                .for_each(|(sum, count)| *sum += count);
        }
        Ok(chances(&total, self.settings.keep))
    }

    /// Runs `work` on every chunk with all threads. Results keep their order.
    fn each_chunk<T: Send>(
        &self,
        chunks: &[(usize, Chunk)],
        work: impl Fn(Chunk, &[u8]) -> Result<T, String> + Sync,
    ) -> Result<Vec<T>, String> {
        let next = AtomicUsize::new(0);
        let results = std::thread::scope(|scope| {
            let worker = || -> Result<Vec<(usize, T)>, String> {
                let mut content = Vec::new();
                let mut done = Vec::new();
                // Seeking moves a file's only position, so each worker has its own.
                let mut open = Vec::new();
                open.resize_with(self.cursor.files.len(), || None);
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&(file, chunk)) = chunks.get(index) else {
                        return Ok(done);
                    };
                    let path = &self.cursor.files[file];
                    let named = |error: String| {
                        format!("{} at byte {}: {error}", path.display(), chunk.offset)
                    };
                    let handle = match &mut open[file] {
                        Some(handle) => handle,
                        closed => {
                            closed.insert(File::open(path).map_err(|e| named(e.to_string()))?)
                        }
                    };
                    binpack::read(handle, chunk, &mut content).map_err(|e| named(e.to_string()))?;
                    done.push((index, work(chunk, &content).map_err(named)?));
                }
            };
            let workers: Vec<_> = (0..self.threads).map(|_| scope.spawn(worker)).collect();
            workers
                .into_iter()
                .map(|worker| worker.join().map_err(|_| "a reader stopped".to_owned())?)
                .collect::<Result<Vec<_>, String>>()
        })?;
        let mut results: Vec<_> = results.into_iter().flatten().collect();
        results.sort_unstable_by_key(|&(index, _)| index);
        Ok(results.into_iter().map(|(_, result)| result).collect())
    }

    /// The rest of the current block and where it starts. Moves on to the next.
    pub fn next_block(&mut self) -> Result<(Cursor, Vec<Record>), String> {
        let size = self.settings.chunks_per_block;
        if self.cursor.block * size >= self.order.len() {
            self.cursor.pass += 1;
            self.cursor.block = 0;
            self.cursor.files = (self.find)();
            self.open()?;
        }
        let start = self.cursor.clone();
        let from = start.block * size;
        let chunks = &self.order[from..(from + size).min(self.order.len())];
        let seed = |number: u64, part: u64| {
            Random::new(&[
                self.settings.seed,
                start.pass,
                start.block as u64,
                number,
                part,
            ])
        };

        let settings = &self.settings;
        let piles = self.each_chunk(chunks, |chunk, content| {
            let mut random = seed(chunk.offset, u64::from(chunk.len));
            let mut piles = vec![Vec::new(); PILES];
            binpack::decode(content, |sample| {
                let chance = self.chances[sample.position.occupied().count_ones() as usize];
                let all = settings.all_single && sample.alone;
                if usable(sample) && (all || random.chance(chance)) {
                    piles[random.below(PILES)].push(Record::new(sample));
                }
            })?;
            Ok(piles)
        })?;

        let count = piles.iter().flatten().map(Vec::len).sum();
        let mut records = Vec::with_capacity(count);
        let mut ends = Vec::with_capacity(PILES);
        for pile in 0..PILES {
            piles
                .iter()
                .for_each(|chunk| records.extend_from_slice(&chunk[pile]));
            ends.push(records.len());
        }
        drop(piles);
        let mut parts = Vec::with_capacity(PILES);
        let mut rest = &mut records[..];
        let mut begin = 0;
        for (number, end) in ends.into_iter().enumerate() {
            let (part, after) = rest.split_at_mut(end - begin);
            parts.push((number, part));
            (rest, begin) = (after, end);
        }
        let per_thread = PILES.div_ceil(self.threads);
        std::thread::scope(|scope| {
            for parts in parts.chunks_mut(per_thread) {
                scope.spawn(move || {
                    for (number, part) in parts {
                        // Beyond the numbers chunk offsets and lengths can form.
                        seed(u64::MAX, *number as u64).shuffle(part);
                    }
                });
            }
        });

        if let Some(lessons) = &self.settings.lessons {
            lessons.mix(&self.lessons, &mut records, seed(u64::MAX, u64::MAX));
        }
        self.cursor.block += 1;
        self.cursor.used = 0;
        records.drain(..start.used.min(records.len()));
        Ok((start, records))
    }
}

/// Usable positions of one file that no run trains on, at most `most` of them.
/// The same file always gives the same ones.
pub fn held_out(settings: &Settings, file: &Path, most: usize) -> Result<Vec<Record>, String> {
    let named = |error: String| format!("{}: {error}", file.display());
    let mut chunks = binpack::chunks(file).map_err(|e| named(e.to_string()))?;
    chunks.retain(|&chunk| settings.holds_out(chunk));
    let handle = File::open(file).map_err(|e| named(e.to_string()))?;
    let (mut content, mut records) = (Vec::new(), Vec::new());
    for chunk in chunks {
        binpack::read(&handle, chunk, &mut content).map_err(|e| named(e.to_string()))?;
        binpack::decode(&content, |sample| {
            if usable(sample) {
                records.push(Record::new(sample));
            }
        })
        .map_err(named)?;
    }
    Random::new(&[records.len() as u64]).shuffle(&mut records);
    records.truncate(most);
    Ok(records)
}

/// Evens out the numbers of pieces while keeping `keep` of all positions, as far
/// as no chance exceeds one.
fn chances(counts: &[u64; 33], keep: f32) -> [f32; 33] {
    let total = counts.iter().sum::<u64>().max(1) as f32;
    // Middlegames matter most; endings and openings at least a third as much.
    let wanted = |pieces: usize| {
        let distance = (pieces as f32 - 18.0) / 14.0;
        1.0 - 0.65 * (distance * distance).min(1.0)
    };
    let ratio: [f32; 33] = std::array::from_fn(|pieces| match counts[pieces] {
        0 => 0.0,
        count => wanted(pieces) * total / count as f32,
    });
    let mut scale = keep / ratio.iter().copied().fold(f32::MIN_POSITIVE, f32::max);
    // The kept share grows with the scale; find it by halving.
    let share = |scale: f32| {
        let kept = ratio
            .iter()
            .zip(counts)
            .map(|(ratio, &count)| (ratio * scale).min(1.0) * count as f32);
        kept.sum::<f32>() / total
    };
    let (mut low, mut high) = (0.0, scale);
    while share(high) < keep && high < 1e6 {
        high *= 2.0;
    }
    for _ in 0..40 {
        scale = (low + high) / 2.0;
        if share(scale) < keep {
            low = scale
        } else {
            high = scale
        }
    }
    ratio.map(|ratio| (ratio * scale).min(1.0))
}

/// Remembers which position of the training run belongs to which cursor.
#[derive(Clone, Default)]
pub struct Ledger(Arc<Mutex<VecDeque<(u64, Cursor)>>>);

impl Ledger {
    fn record(&self, position: u64, cursor: Cursor) {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        entries.push_back((position, cursor));
    }

    /// The cursor after `count` positions. Earlier ones are forgotten.
    pub fn after(&self, count: u64) -> Option<Cursor> {
        let mut entries = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        while entries.get(1).is_some_and(|&(start, _)| start <= count) {
            entries.pop_front();
        }
        let (start, cursor) = entries.front()?;
        let mut cursor = cursor.clone();
        cursor.used += usize::try_from(count.checked_sub(*start)?).ok()?;
        Some(cursor)
    }
}

/// Hands blocks to `each` until it returns true, preparing the next one in the
/// meantime.
pub fn run(
    mut stream: Stream,
    ledger: &Ledger,
    mut each: impl FnMut(&[Record]) -> bool,
) -> Result<(), String> {
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            loop {
                let block = stream.next_block();
                let failed = block.is_err();
                if sender.send(block).is_err() || failed {
                    break;
                }
            }
        });
        let mut handed = 0;
        let mut empty = 0;
        for block in receiver {
            let (cursor, records) = block?;
            empty = if records.is_empty() { empty + 1 } else { 0 };
            if empty > 100 {
                return Err("the files hold no usable positions".to_owned());
            }
            ledger.record(handed, cursor);
            handed += records.len() as u64;
            if each(&records) {
                break;
            }
        }
        Ok(())
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::binpack::tests::{random_game, write_file, write_game};

    fn temporary(name: &str) -> PathBuf {
        let name = format!("mujrim-stream-{name}-{}", std::process::id());
        let directory = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    /// Writes a file of ten chunks and returns its path.
    pub fn sample_file(directory: &Path, number: u64) -> PathBuf {
        let path = directory.join(format!("{number}.binpack"));
        let chunks: Vec<Vec<u8>> = (0..10)
            .map(|chunk| {
                let seeds = (1..12).map(|game| 1 + game + 100 * chunk + 10_000 * number);
                seeds
                    .flat_map(|seed| write_game(&random_game(position::STARTPOS, seed)))
                    .collect()
            })
            .collect();
        write_file(&path, &chunks);
        path
    }

    fn settings() -> Settings {
        Settings {
            seed: 5,
            chunks_per_block: 3,
            keep: 0.5,
            held_out: 0,
            all_single: false,
            lessons: None,
        }
    }

    fn collect(stream: Stream, ledger: &Ledger, count: usize) -> Vec<Record> {
        let mut records = Vec::new();
        run(stream, ledger, |block| {
            records.extend_from_slice(block);
            records.len() >= count
        })
        .unwrap();
        records.truncate(count);
        records
    }

    #[test]
    fn a_stopped_run_goes_on_with_the_next_position() {
        let directory = temporary("resume");
        let files = vec![sample_file(&directory, 1), sample_file(&directory, 2)];
        let find: Finder = Arc::new(move || files.clone());
        let open =
            |threads, cursor| Stream::new(settings(), threads, find.clone(), cursor).unwrap();
        // Long enough to enter a second pass.
        let ledger = Ledger::default();
        let whole = collect(open(3, None), &ledger, 12_000);
        assert!(ledger.after(11_999).unwrap().pass > 0);
        for stop in [0, 1, 777, 5_000, 11_000] {
            let ledger = Ledger::default();
            collect(open(1, None), &ledger, 12_000);
            let cursor = ledger.after(stop).unwrap();
            let cursor = serde_json::from_str(&serde_json::to_string(&cursor).unwrap()).unwrap();
            let rest = collect(open(4, Some(cursor)), &Ledger::default(), 500);
            let stop = stop as usize;
            assert!(rest[..] == whole[stop..stop + 500], "stopped after {stop}");
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn new_files_join_the_next_pass() {
        let directory = temporary("grow");
        let first = sample_file(&directory, 1);
        let second = sample_file(&directory, 2);
        let calls = AtomicUsize::new(0);
        let find: Finder = Arc::new(move || match calls.fetch_add(1, Ordering::Relaxed) {
            0 => vec![first.clone()],
            _ => vec![first.clone(), second.clone()],
        });
        let mut stream = Stream::new(settings(), 2, find, None).unwrap();
        let files: Vec<_> = (0..8)
            .map(|_| stream.next_block().unwrap().0)
            .map(|cursor| (cursor.pass, cursor.files.len()))
            .collect();
        assert_eq!(files[..5], [(0, 1), (0, 1), (0, 1), (0, 1), (1, 2)]);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn held_out_chunks_are_never_trained_on() {
        let directory = temporary("held");
        let file = sample_file(&directory, 1);
        let settings = Settings {
            held_out: 2,
            keep: 1.0,
            ..settings()
        };
        let held = held_out(&settings, &file, usize::MAX).unwrap();
        assert_eq!(held, held_out(&settings, &file, usize::MAX).unwrap());
        assert_eq!(held_out(&settings, &file, 5).unwrap().len(), 5);

        let everything = Settings {
            held_out: 1,
            ..settings.clone()
        };
        let all = held_out(&everything, &file, usize::MAX).unwrap().len();
        let files = vec![file];
        let mut stream = Stream::new(settings, 2, Arc::new(move || files.clone()), None).unwrap();
        let mut trained = Vec::new();
        loop {
            let (cursor, records) = stream.next_block().unwrap();
            if cursor.pass > 0 {
                break;
            }
            trained.extend(records);
        }
        assert!(!held.is_empty() && !trained.is_empty());
        assert!(held.len() + trained.len() <= all);
        // Random games share openings, but hardly any later position.
        let same = held.iter().filter(|held| trained.contains(held)).count();
        assert!(same * 20 < held.len(), "{same} of {}", held.len());
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn lessons_are_mixed_in_and_a_stopped_run_repeats_none() {
        let directory = temporary("lessons");
        let files = vec![sample_file(&directory, 1)];
        let sample = Sample {
            position: position::Position::from_fen("8/8/4k3/8/3K4/8/4P3/8 w - - 0 1").unwrap(),
            mv: position::Move::NONE,
            score: 123,
            result: 1,
            ply: 90,
            alone: true,
        };
        let lesson = Record::new(&sample);
        let path = directory.join("lessons.bin");
        std::fs::write(&path, lesson.to_bytes()).unwrap();
        assert_eq!(records(&path).unwrap(), [lesson]);
        let settings = Settings {
            lessons: Some(Lessons {
                file: path.clone(),
                share: 0.25,
            }),
            ..settings()
        };
        let find: Finder = Arc::new(move || files.clone());
        let open = |cursor| Stream::new(settings.clone(), 2, find.clone(), cursor).unwrap();
        let (start, block) = open(None).next_block().unwrap();
        let mixed = block.iter().filter(|record| **record == lesson).count();
        let share = mixed as f32 / block.len() as f32;
        assert!((share - 0.25).abs() < 0.02, "{share}");
        // They lie everywhere, not at the end.
        let half = &block[..block.len() / 2];
        let early = half.iter().filter(|record| **record == lesson).count();
        assert!(
            early * 4 > mixed && early * 4 < mixed * 3,
            "{early} of {mixed}"
        );
        let middle = Cursor { used: 7, ..start };
        assert_eq!(open(Some(middle)).next_block().unwrap().1, block[7..]);

        std::fs::write(&path, [0; 33]).unwrap();
        assert!(records(&path).is_err());
        std::fs::write(&path, []).unwrap();
        assert!(Stream::new(settings.clone(), 1, find.clone(), None).is_err());
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn missing_files_are_an_error() {
        let find: Finder = Arc::new(Vec::new);
        assert!(Stream::new(settings(), 1, find, None).is_err());
    }

    #[test]
    fn rare_piece_counts_are_kept_more_often() {
        let mut counts = [0; 33];
        counts[32] = 8_000;
        counts[18] = 1_000;
        counts[6] = 1_000;
        let chances = chances(&counts, 0.2);
        assert!(chances[18] > chances[6] && chances[6] > chances[32]);
        let kept: f32 = chances.iter().zip(counts).map(|(c, n)| c * n as f32).sum();
        assert!((kept / 10_000.0 - 0.2).abs() < 0.01, "{kept}");
    }
}
