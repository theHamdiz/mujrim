//! How somebody does with puzzles. Every try is one line at the end of a file, and everything
//! else follows from these lines: the rating, the weak themes, the days and the best rushes.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::puzzles::{Group, PuzzleId, Theme};

/// The rating of somebody who has not solved a puzzle yet.
pub const FIRST_RATING: f64 = 1200.0;
const RATINGS: std::ops::RangeInclusive<f64> = 400.0..=3000.0;
/// Share of a theme's record that stays when a new try comes in, so that old mistakes fade.
const KEPT: f64 = 0.95;
/// Tries of a theme before anything is said about it.
const ENOUGH_TRIES: f64 = 4.0;

/// How puzzles are given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Practice,
    ThreeMinutes,
    FiveMinutes,
    Survival,
}

impl Mode {
    pub const RUSHES: [Self; 3] = [Self::ThreeMinutes, Self::FiveMinutes, Self::Survival];

    const fn letter(self) -> &'static str {
        match self {
            Self::Practice => "p",
            Self::ThreeMinutes => "3",
            Self::FiveMinutes => "5",
            Self::Survival => "s",
        }
    }

    fn of_letter(letter: &str) -> Option<Self> {
        [
            Self::Practice,
            Self::ThreeMinutes,
            Self::FiveMinutes,
            Self::Survival,
        ]
        .into_iter()
        .find(|mode| mode.letter() == letter)
    }
}

/// Something that happened, as one line of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Tried {
        day: u64,
        puzzle: PuzzleId,
        rating: u16,
        themes: u64,
        solved: bool,
        mode: Mode,
    },
    Rush {
        day: u64,
        mode: Mode,
        solved: u32,
    },
}

impl Event {
    pub fn line(&self) -> String {
        match *self {
            Self::Tried {
                day,
                puzzle,
                rating,
                themes,
                solved,
                mode,
            } => format!(
                "try\t{day}\t{}\t{rating}\t{themes:x}\t{}\t{}\n",
                String::from_utf8_lossy(&puzzle),
                u8::from(solved),
                mode.letter(),
            ),
            Self::Rush { day, mode, solved } => {
                format!("rush\t{day}\t{}\t{solved}\n", mode.letter())
            }
        }
    }

    fn read(line: &str) -> Option<Self> {
        let fields = line.split('\t').collect::<Vec<_>>();
        match fields[..] {
            ["try", day, puzzle, rating, themes, solved, mode] => Some(Self::Tried {
                day: day.parse().ok()?,
                puzzle: puzzle.as_bytes().try_into().ok()?,
                rating: rating.parse().ok()?,
                themes: u64::from_str_radix(themes, 16).ok()?,
                solved: solved == "1",
                mode: Mode::of_letter(mode)?,
            }),
            ["rush", day, mode, solved] => Some(Self::Rush {
                day: day.parse().ok()?,
                mode: Mode::of_letter(mode)?,
                solved: solved.parse().ok()?,
            }),
            _ => None,
        }
    }
}

/// What is known about one theme. Both numbers fade with every new try.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Record {
    tries: f64,
    /// Solved puzzles beyond what the rating promised.
    surplus: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    path: PathBuf,
    rating: f64,
    /// Tries that count for the rating.
    rated: u32,
    tried: HashSet<PuzzleId>,
    themes: BTreeMap<Theme, Record>,
    /// Puzzles solved on each day.
    days: BTreeMap<u64, u32>,
    best: BTreeMap<&'static str, u32>,
}

impl Progress {
    /// Reads what there is. A line that a power cut has left unfinished is passed over.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, String> {
        let path = path.into();
        let text = match fs::read(&path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(format!("{} cannot be read: {error}", path.display())),
        };
        let mut progress = Self {
            path,
            rating: FIRST_RATING,
            rated: 0,
            tried: HashSet::new(),
            themes: BTreeMap::new(),
            days: BTreeMap::new(),
            best: BTreeMap::new(),
        };
        for event in text.lines().filter_map(Event::read) {
            progress.add(&event);
        }
        Ok(progress)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Counts an event. Writing it down is left to [`write()`].
    pub fn add(&mut self, event: &Event) {
        match *event {
            Event::Tried {
                day,
                puzzle,
                rating,
                themes,
                solved,
                mode,
            } => {
                self.tried.insert(puzzle);
                *self.days.entry(day).or_default() += u32::from(solved);
                let result = f64::from(u8::from(solved));
                let promised = expected(self.rating, f64::from(rating));
                for theme in Theme::of(themes).filter(|theme| theme.group() != Group::Stage) {
                    let record = self.themes.entry(theme).or_default();
                    record.tries = record.tries * KEPT + 1.0;
                    record.surplus = record.surplus * KEPT + result - promised;
                }
                // Somebody in a hurry is not weaker.
                if mode == Mode::Practice {
                    let step = (120.0 / (1.0 + f64::from(self.rated) / 8.0)).max(16.0);
                    self.rating = (self.rating + step * (result - promised))
                        .clamp(*RATINGS.start(), *RATINGS.end());
                    self.rated += 1;
                }
            }
            Event::Rush { mode, solved, .. } => {
                let best = self.best.entry(mode.letter()).or_default();
                *best = solved.max(*best);
            }
        }
    }

    pub fn rating(&self) -> u16 {
        self.rating.round() as u16
    }

    /// Whether the rating rests on enough puzzles to be shown.
    pub const fn is_rated(&self) -> bool {
        self.rated >= 5
    }

    pub fn has_tried(&self, puzzle: &PuzzleId) -> bool {
        self.tried.contains(puzzle)
    }

    pub fn best(&self, mode: Mode) -> Option<u32> {
        self.best.get(mode.letter()).copied()
    }

    pub fn solved_on(&self, day: u64) -> u32 {
        self.days.get(&day).copied().unwrap_or_default()
    }

    /// Days in a row with a try, up to today. Today may still come.
    pub fn streak(&self, today: u64) -> u32 {
        let last = if self.days.contains_key(&today) {
            Some(today)
        } else {
            today.checked_sub(1)
        };
        let mut streak = 0;
        let mut day = last;
        while let Some(now) = day.filter(|now| self.days.contains_key(now)) {
            streak += 1;
            day = now.checked_sub(1);
        }
        streak
    }

    /// The themes that went worse than the rating promised, the worst one first.
    pub fn weak_themes(&self) -> Vec<Theme> {
        let mut weak = self
            .themes
            .iter()
            .filter(|(_, record)| record.tries >= ENOUGH_TRIES && record.surplus < 0.0)
            .map(|(theme, record)| (*theme, record.surplus / record.tries))
            .filter(|(_, surplus)| *surplus < -0.1)
            .collect::<Vec<_>>();
        weak.sort_by(|(_, one), (_, other)| one.total_cmp(other));
        weak.into_iter().map(|(theme, _)| theme).collect()
    }
}

/// How likely somebody of this rating solves a puzzle.
fn expected(solver: f64, puzzle: f64) -> f64 {
    1.0 / (1.0 + 10f64.powf((puzzle - solver) / 400.0))
}

/// Puts a line at the end of the file, on a line of its own also after a power cut.
pub fn write(path: &Path, event: &Event) -> Result<(), String> {
    let failed = |error: io::Error| format!("{} cannot be written: {error}", path.display());
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(failed)?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)
        .map_err(failed)?;
    let mut line = event.line();
    if file.metadata().map_err(failed)?.len() > 0 {
        let mut last = [0];
        file.seek(SeekFrom::End(-1)).map_err(failed)?;
        file.read_exact(&mut last).map_err(failed)?;
        if last != *b"\n" {
            line.insert(0, '\n');
        }
    }
    file.write_all(line.as_bytes()).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tried(day: u64, rating: u16, theme: &str, solved: bool) -> Event {
        Event::Tried {
            day,
            puzzle: *b"00sHx",
            rating,
            themes: Theme::named(theme).expect("a theme").bit(),
            solved,
            mode: Mode::Practice,
        }
    }

    fn empty() -> Progress {
        Progress::open(format!("/nonexistent-{}/tries.tsv", std::process::id())).expect("empty")
    }

    #[test]
    fn what_is_written_comes_back_also_after_a_power_cut() {
        let folder = std::env::temp_dir().join(format!("mujrim-tries-{}", std::process::id()));
        let path = folder.join("tries.tsv");
        let rush = Event::Rush {
            day: 9,
            mode: Mode::FiveMinutes,
            solved: 21,
        };
        write(&path, &tried(8, 1300, "fork", true)).expect("written");
        fs::write(
            &path,
            [&fs::read(&path).expect("a file")[..], b"try\t9\t00"].concat(),
        )
        .expect("cut off");
        write(&path, &rush).expect("written");
        let progress = Progress::open(&path).expect("read");
        fs::remove_dir_all(&folder).expect("clean up");
        assert!(progress.has_tried(b"00sHx"));
        assert!(!progress.has_tried(b"00sHy"));
        assert_eq!(progress.best(Mode::FiveMinutes), Some(21));
        assert_eq!(progress.best(Mode::Survival), None);
        assert_eq!((progress.solved_on(8), progress.solved_on(9)), (1, 0));
    }

    #[test]
    fn the_rating_finds_the_strength_of_the_solver() {
        let mut progress = empty();
        assert!(!progress.is_rated());
        // Solves everything below 1700 and nothing above.
        for turn in 0..200 {
            let rating = progress.rating().saturating_add(turn % 5 * 40).max(480) - 80;
            progress.add(&tried(1, rating, "pin", rating < 1700));
        }
        let rating = progress.rating();
        assert!((1600..1800).contains(&rating), "{rating}");
    }

    #[test]
    fn a_rush_does_not_change_the_rating() {
        let mut progress = empty();
        progress.add(&Event::Tried {
            day: 1,
            puzzle: *b"abcde",
            rating: 500,
            themes: 0,
            solved: false,
            mode: Mode::Survival,
        });
        assert_eq!(f64::from(progress.rating()), FIRST_RATING);
        assert!(progress.has_tried(b"abcde"));
    }

    #[test]
    fn weak_themes_are_those_that_go_worse_than_expected() {
        let mut progress = empty();
        for _ in 0..8 {
            progress.add(&tried(1, 1200, "fork", true));
            progress.add(&tried(1, 1200, "skewer", false));
        }
        progress.add(&tried(1, 1200, "zugzwang", false));
        let weak = progress.weak_themes();
        assert_eq!(weak, [Theme::named("skewer").expect("a theme")]);
    }

    #[test]
    fn days_in_a_row_wait_for_today() {
        let mut progress = empty();
        for day in [3, 5, 6, 7] {
            progress.add(&tried(day, 1200, "fork", day != 6));
        }
        assert_eq!(progress.streak(7), 3);
        assert_eq!(progress.streak(8), 3);
        assert_eq!(progress.streak(9), 0);
        assert_eq!(empty().streak(0), 0);
    }
}
