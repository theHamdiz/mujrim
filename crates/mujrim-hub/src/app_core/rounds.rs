//! One set of puzzles, solved round after round until the answers come at once.

use std::path::PathBuf;
use std::time::Duration;

use mujrim_study::durable;
use mujrim_study::puzzles::{self, PuzzleId, Wanted};
use mujrim_study::training::Puzzle;
use serde::{Deserialize, Serialize};

use super::practice::Tried;
use super::tournament_setup::duration_text;

pub const SIZES: [usize; 3] = [20, 50, 100];
/// A break is not time that was spent on a puzzle.
const LONGEST: Duration = Duration::from_secs(180);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Round {
    pub day: u64,
    pub ms: u64,
    pub solved: usize,
}

impl Round {
    fn time(self) -> String {
        duration_text(Duration::from_millis(self.ms))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Set {
    puzzles: Vec<String>,
    /// Finished rounds, oldest first.
    pub rounds: Vec<Round>,
    /// How many puzzles of this round are done.
    pub done: usize,
    now: Round,
}

impl Set {
    /// Puzzles up to the level of the one who solves them, none of which they have tried.
    pub fn choose(size: usize, tried: &Tried, own: u16, seed: u64) -> Self {
        let own = own.clamp(800, 2600);
        let mut given: Vec<PuzzleId> = Vec::with_capacity(size);
        for place in 0..size as u64 {
            let found = [own - 400..=own, 0..=u16::MAX]
                .into_iter()
                .find_map(|rating| {
                    let wanted = Wanted {
                        theme: None,
                        opening: None,
                        rating,
                    };
                    let seed = seed.wrapping_add(place.wrapping_mul(0x9e37_79b9_7f4a_7c15));
                    puzzles::bundled().pick(&wanted, seed, |id| given.contains(id) || tried.has(id))
                });
            let Some(found) = found else { break };
            given.push(found.id);
        }
        let puzzles = given
            .iter()
            .map(|id| String::from_utf8_lossy(id).into_owned())
            .collect();
        Self {
            puzzles,
            ..Self::default()
        }
    }

    pub fn size(&self) -> usize {
        self.puzzles.len()
    }

    /// The puzzle that is next.
    pub fn next(&self) -> Option<Puzzle> {
        let id = self.puzzles.get(self.done)?;
        Some(puzzles::bundled().find(id)?.puzzle())
    }

    /// Enters how the next puzzle went. Returns the round if this was its end.
    pub fn answer(&mut self, solved: bool, took: Duration, today: u64) -> Option<Round> {
        if self.done >= self.size() {
            return None;
        }
        self.done += 1;
        self.now.day = today;
        self.now.ms += took.min(LONGEST).as_millis() as u64;
        self.now.solved += usize::from(solved);
        if self.done < self.size() {
            return None;
        }
        let round = std::mem::take(&mut self.now);
        self.rounds.push(round);
        self.done = 0;
        Some(round)
    }

    /// Whether anything would be lost with this set.
    pub fn has_begun(&self) -> bool {
        self.done > 0 || !self.rounds.is_empty()
    }

    /// "Round 2: 14 of 50."
    pub fn place(&self) -> String {
        format!(
            "Round {}: {} of {}.",
            self.rounds.len() + 1,
            self.done,
            self.size()
        )
    }

    /// What the last round was like, and how it compares with the one before it.
    pub fn last(&self) -> Option<String> {
        let (&last, before) = self.rounds.split_last()?;
        let text = format!(
            "Last round: {} of {} in {}",
            last.solved,
            self.size(),
            last.time()
        );
        Some(match before.last() {
            Some(before) if before.ms > last.ms => {
                let saved = Duration::from_millis(before.ms - last.ms);
                format!("{text}, {} faster than before.", duration_text(saved))
            }
            Some(before) => format!("{text}. The one before took {}.", before.time()),
            None => format!("{text}."),
        })
    }
}

fn file() -> PathBuf {
    super::storage::data_dir().join("training").join("set.json")
}

pub fn load() -> Option<Set> {
    let set: Set = serde_json::from_str(&durable::read_text(&file())?).ok()?;
    set.next().is_some().then_some(set)
}

pub fn save(set: &Set) -> Result<(), String> {
    // A set that is here and cannot be read is put aside.
    durable::read_to_change::<Option<Set>>(&file())?;
    let text = serde_json::to_string(set).map_err(|error| error.to_string())?;
    durable::atomic_write_text(&file(), &text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::practice;
    use std::collections::HashSet;

    fn set(size: usize) -> Set {
        let (store, progress) = (practice::collection(), practice::progress());
        let (store, progress) = (store.expect("a store"), progress.expect("a file"));
        let tried = Tried {
            progress: &progress,
            store: &store,
        };
        Set::choose(size, &tried, 1500, 7)
    }

    #[test]
    fn a_set_has_different_puzzles_up_to_the_own_level() {
        let set = set(50);
        assert_eq!(set.size(), 50);
        assert_eq!(set.puzzles.iter().collect::<HashSet<_>>().len(), 50);
        for id in &set.puzzles {
            let rating = puzzles::bundled().find(id).expect("a puzzle").rating;
            assert!((1100..=1500).contains(&rating), "{rating}");
        }
    }

    #[test]
    fn rounds_follow_each_other_and_are_compared() {
        let mut set = set(2);
        let first = set.next().expect("a puzzle").id;
        let minute = Duration::from_secs(60);
        assert_eq!(set.answer(true, minute, 9), None);
        assert_eq!(set.place(), "Round 1: 1 of 2.");
        assert_ne!(set.next().expect("a puzzle").id, first);
        // A long break counts as three minutes.
        let round = set.answer(false, minute * 600, 9).expect("the end");
        assert_eq!((round.solved, round.ms), (1, 240_000));
        assert_eq!(set.last().expect("a round"), "Last round: 1 of 2 in 4 min.");
        assert_eq!(set.next().expect("a puzzle").id, first);
        set.answer(true, minute, 10);
        set.answer(true, minute, 10);
        assert_eq!(
            set.last().expect("a round"),
            "Last round: 2 of 2 in 2 min, 2 min faster than before."
        );
        save(&set).expect("saved");
        assert_eq!(load(), Some(set));
    }
}
