//! Durable puzzle library and spaced-repetition progress.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::training::{Puzzle, ReviewSchedule};

const STORE_FILE: &str = "training.tsv";
const BACKUP_FILE: &str = ".training.tsv.backup";
const LIST_SEPARATOR: char = '\u{1f}';

#[derive(Clone, Debug, PartialEq)]
pub struct TrainingItem {
    pub puzzle: Puzzle,
    pub schedule: ReviewSchedule,
}

impl TrainingItem {
    /// Whether it has not been tried yet.
    pub const fn is_new(&self) -> bool {
        self.schedule.due_day == 0
    }
}

/// Writes the store down as it was at some moment.
pub type Save = Box<dyn FnOnce() -> Result<(), String> + Send>;

pub struct TrainingStore {
    root: PathBuf,
    items: BTreeMap<String, TrainingItem>,
    save: Box<dyn Fn(Save) -> Result<(), String>>,
}

impl TrainingStore {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, String> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(&root)
            .map_err(|error| format!("failed to create training database: {error}"))?;
        let mut store = Self {
            root,
            items: BTreeMap::new(),
            save: Box::new(|save| save()),
        };
        store.recover_interrupted_commit()?;
        store.load()?;
        Ok(store)
    }

    /// Hands everything to be saved to `save`, which may do it on another thread. It has to keep
    /// the order.
    pub fn save_with(&mut self, save: impl Fn(Save) -> Result<(), String> + 'static) {
        self.save = Box::new(save);
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Adds a puzzle. False if it is in the store already.
    pub fn add(&mut self, puzzle: Puzzle) -> Result<bool, String> {
        self.add_all([puzzle]).map(|added| added > 0)
    }

    /// Adds the puzzles that are not in the store yet, and tells how many those were.
    pub fn add_all(&mut self, puzzles: impl IntoIterator<Item = Puzzle>) -> Result<usize, String> {
        let mut added = BTreeMap::new();
        for puzzle in puzzles {
            if self.items.contains_key(&puzzle.id) {
                continue;
            }
            puzzle.validate()?;
            let schedule = ReviewSchedule::default();
            added.insert(puzzle.id.clone(), TrainingItem { puzzle, schedule });
        }
        if added.is_empty() {
            return Ok(0);
        }
        let ids = added.keys().cloned().collect::<Vec<_>>();
        self.items.append(&mut added);
        if let Err(error) = self.persist() {
            for id in &ids {
                self.items.remove(id);
            }
            return Err(error);
        }
        Ok(ids.len())
    }

    /// What is to be done on this day: first the repetitions, the oldest one leading, then the
    /// new puzzles from easy to hard.
    pub fn due(&self, today: u64) -> Vec<TrainingItem> {
        let mut due = self
            .items
            .values()
            .filter(|item| item.schedule.is_due(today))
            .cloned()
            .collect::<Vec<_>>();
        due.sort_by_key(|item| (item.is_new(), item.schedule.due_day, item.puzzle.rating));
        due
    }

    /// Drops the puzzles that nobody has tried and that are not `kept`.
    pub fn drop_untried(&mut self, kept: impl Fn(&Puzzle) -> bool) -> Result<usize, String> {
        let before = self.items.clone();
        self.items
            .retain(|_, item| !item.is_new() || kept(&item.puzzle));
        let dropped = before.len() - self.items.len();
        if dropped > 0
            && let Err(error) = self.persist()
        {
            self.items = before;
            return Err(error);
        }
        Ok(dropped)
    }

    pub fn get(&self, id: &str) -> Option<&TrainingItem> {
        self.items.get(id)
    }

    pub fn review(&mut self, id: &str, grade: u8, today: u64) -> Result<ReviewSchedule, String> {
        let item = self
            .items
            .get_mut(id)
            .ok_or_else(|| format!("puzzle '{id}' is not in the training database"))?;
        let previous = item.schedule;
        item.schedule = item.schedule.review(grade, today);
        let schedule = item.schedule;
        if let Err(error) = self.persist() {
            self.items
                .get_mut(id)
                .expect("reviewed puzzle exists")
                .schedule = previous;
            return Err(error);
        }
        Ok(schedule)
    }

    /// Earlier versions put the old file aside while they wrote the new one. When the power went,
    /// the new one could be missing or empty.
    fn recover_interrupted_commit(&self) -> Result<(), String> {
        let path = self.root.join(STORE_FILE);
        let backup = self.root.join(BACKUP_FILE);
        let holds_nothing = |path: &Path| fs::metadata(path).is_ok_and(|file| file.len() == 0);
        if (!path.exists() || holds_nothing(&path)) && backup.exists() {
            fs::rename(&backup, &path)
                .map_err(|error| format!("failed to recover training database: {error}"))?;
        } else if path.exists() && backup.exists() {
            fs::remove_file(backup)
                .map_err(|error| format!("failed to remove stale training backup: {error}"))?;
        }
        Ok(())
    }

    fn load(&mut self) -> Result<(), String> {
        let path = self.root.join(STORE_FILE);
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("failed to read training database: {error}")),
        };
        for (index, line) in contents.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let item = decode_item(line)
                .map_err(|error| format!("invalid training row {}: {error}", index + 1))?;
            item.puzzle.validate().map_err(|error| {
                format!(
                    "invalid training puzzle '{}' at row {}: {error}",
                    item.puzzle.id,
                    index + 1
                )
            })?;
            self.items.insert(item.puzzle.id.clone(), item);
        }
        Ok(())
    }

    fn persist(&self) -> Result<(), String> {
        let mut contents = String::new();
        for item in self.items.values() {
            contents.push_str(&encode_item(item));
            contents.push('\n');
        }
        let root = self.root.clone();
        (self.save)(Box::new(move || commit(&root, &contents)))
    }
}

fn commit(root: &Path, contents: &str) -> Result<(), String> {
    crate::durable::atomic_write_text(&root.join(STORE_FILE), contents)
        .map_err(|error| format!("failed to save the training database: {error}"))
}

fn encode_item(item: &TrainingItem) -> String {
    let puzzle = &item.puzzle;
    let schedule = item.schedule;
    [
        escape(&puzzle.id),
        escape(&puzzle.fen),
        escape(&puzzle.solution.join(&LIST_SEPARATOR.to_string())),
        escape(&puzzle.themes.join(&LIST_SEPARATOR.to_string())),
        puzzle.rating.to_string(),
        schedule.repetitions.to_string(),
        schedule.interval_days.to_string(),
        schedule.ease_factor.to_string(),
        schedule.due_day.to_string(),
    ]
    .join("\t")
}

fn decode_item(row: &str) -> Result<TrainingItem, String> {
    let fields = row.split('\t').collect::<Vec<_>>();
    if fields.len() != 9 {
        return Err(format!("expected 9 fields, found {}", fields.len()));
    }
    let solution = unescape(fields[2])?;
    let themes = unescape(fields[3])?;
    Ok(TrainingItem {
        puzzle: Puzzle {
            id: unescape(fields[0])?,
            fen: unescape(fields[1])?,
            solution: split_values(&solution),
            themes: split_values(&themes),
            rating: parse_field(fields[4], "rating")?,
        },
        schedule: ReviewSchedule {
            repetitions: parse_field(fields[5], "repetitions")?,
            interval_days: parse_field(fields[6], "interval")?,
            ease_factor: parse_field(fields[7], "ease factor")?,
            due_day: parse_field(fields[8], "due day")?,
        },
    })
}

fn split_values(value: &str) -> Vec<String> {
    if value.is_empty() {
        Vec::new()
    } else {
        value.split(LIST_SEPARATOR).map(str::to_owned).collect()
    }
}

fn parse_field<T: std::str::FromStr>(value: &str, name: &str) -> Result<T, String>
where
    T::Err: std::fmt::Display,
{
    value
        .parse()
        .map_err(|error| format!("invalid {name} '{value}': {error}"))
}

fn escape(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('\t', "%09")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn unescape(value: &str) -> Result<String, String> {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            output.push(bytes[index]);
            index += 1;
            continue;
        }
        let code = bytes
            .get(index + 1..index + 3)
            .ok_or_else(|| "truncated escape".to_owned())?;
        let code = std::str::from_utf8(code).map_err(|error| error.to_string())?;
        output.push(u8::from_str_radix(code, 16).map_err(|error| error.to_string())?);
        index += 3;
    }
    String::from_utf8(output).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temporary_store() -> PathBuf {
        std::env::temp_dir().join(format!(
            "mujrim-training-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn puzzle(id: &str, rating: u32) -> Puzzle {
        Puzzle {
            id: id.to_owned(),
            fen: crate::opening::START_FEN.to_owned(),
            solution: vec!["e2e4".to_owned(), "e7e5".to_owned()],
            themes: vec!["development".to_owned()],
            rating,
        }
    }

    #[test]
    fn saving_can_be_left_to_somebody_else() {
        let root = temporary_store();
        let (give, saves) = std::sync::mpsc::channel();
        let mut store = TrainingStore::open(&root).unwrap();
        store.save_with(move |save| give.send(save).map_err(|error| error.to_string()));
        store.add(puzzle("starter", 900)).unwrap();
        store.review("starter", 5, 100).unwrap();
        assert!(TrainingStore::open(&root).unwrap().is_empty());
        std::thread::spawn(move || saves.try_iter().for_each(|save| save().unwrap()))
            .join()
            .unwrap();
        let read = TrainingStore::open(&root).unwrap();
        assert_eq!(read.get("starter"), store.get("starter"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn puzzles_and_progress_survive_reopen() {
        let root = temporary_store();
        {
            let mut store = TrainingStore::open(&root).unwrap();
            assert!(store.add(puzzle("starter", 900)).unwrap());
            assert!(!store.add(puzzle("starter", 900)).unwrap());
            let schedule = store.review("starter", 5, 100).unwrap();
            assert_eq!(schedule.due_day, 101);
        }
        let store = TrainingStore::open(&root).unwrap();
        assert_eq!(store.len(), 1);
        assert_eq!(store.get("starter").unwrap().schedule.repetitions, 1);
        assert!(store.due(100).is_empty());
        assert_eq!(store.due(101)[0].puzzle.id, "starter");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repetitions_come_before_new_puzzles_and_easy_ones_before_hard_ones() {
        let root = temporary_store();
        let mut store = TrainingStore::open(&root).unwrap();
        let added = store
            .add_all([
                puzzle("hard", 1800),
                puzzle("easy", 800),
                puzzle("known", 2000),
                puzzle("easy", 800),
            ])
            .unwrap();
        assert_eq!(added, 3, "the same puzzle is added once");
        assert_eq!(store.add_all([puzzle("hard", 1800)]).unwrap(), 0);
        store.review("known", 1, 9).unwrap();
        let order = |day| {
            store
                .due(day)
                .into_iter()
                .map(|item| item.puzzle.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(order(9), ["easy", "hard"]);
        assert_eq!(order(10), ["known", "easy", "hard"]);
        assert!(store.get("easy").unwrap().is_new());
        assert!(!store.get("known").unwrap().is_new());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_wrong_puzzle_adds_nothing() {
        let root = temporary_store();
        let mut store = TrainingStore::open(&root).unwrap();
        let wrong = Puzzle {
            solution: vec!["e2e5".to_owned()],
            ..puzzle("wrong", 800)
        };
        assert!(store.add_all([puzzle("right", 800), wrong]).is_err());
        assert!(store.is_empty());
        assert!(store.review("missing", 5, 0).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn corrupt_rows_are_rejected() {
        assert!(decode_item("too\tfew").is_err());
        assert!(unescape("bad%2").is_err());
    }

    #[test]
    fn interrupted_replacement_recovers_backup() {
        let root = temporary_store();
        {
            let mut store = TrainingStore::open(&root).unwrap();
            store.add(puzzle("recover", 1200)).unwrap();
        }
        fs::rename(root.join(STORE_FILE), root.join(BACKUP_FILE)).unwrap();
        let recovered = TrainingStore::open(&root).unwrap();
        assert!(recovered.get("recover").is_some());
        assert!(root.join(STORE_FILE).exists());
        assert!(!root.join(BACKUP_FILE).exists());

        drop(recovered);
        fs::rename(root.join(STORE_FILE), root.join(BACKUP_FILE)).unwrap();
        fs::write(root.join(STORE_FILE), "").unwrap();
        let mut recovered = TrainingStore::open(&root).unwrap();
        assert!(recovered.get("recover").is_some());

        // Nothing is left behind by a save, and the file is never away.
        recovered.add(puzzle("next", 1300)).unwrap();
        let files = fs::read_dir(&root).unwrap().flatten();
        let files = files.map(|file| file.file_name()).collect::<Vec<_>>();
        assert_eq!(files, [STORE_FILE]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_puzzles_that_nobody_tried_are_dropped() {
        let root = temporary_store();
        let mut store = TrainingStore::open(&root).unwrap();
        for id in ["tried", "untried", "kept"] {
            store.add(puzzle(id, 900)).unwrap();
        }
        store.review("tried", 0, 1).unwrap();
        assert_eq!(store.drop_untried(|one| one.id == "kept").unwrap(), 1);
        drop(store);
        let store = TrainingStore::open(&root).unwrap();
        let left = ["tried", "untried", "kept"].map(|id| store.get(id).is_some());
        assert_eq!(left, [true, false, true]);
        std::fs::remove_dir_all(root).unwrap();
    }
}
