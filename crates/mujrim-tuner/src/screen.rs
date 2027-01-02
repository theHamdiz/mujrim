//! Measures many changes at once.
//!
//! In every pair of games one side plays with a random half of the changes and
//! the other side with the remaining ones. Each change is then judged by all
//! games, as precisely as if they had been played for it alone.

use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::spsa::{mix, save};
use crate::trial::{Score, Side};
use crate::{Allowance, Parameter, Player, game};

/// A saved measurement, which can be continued.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Screen {
    changes: Vec<(String, i32)>,
    /// Rounds handed out, which can be more than were finished.
    issued: u64,
    /// Results of the side that had each change.
    scores: Vec<Score>,
}

impl Screen {
    fn open(path: &Path, changes: &[(String, i32)]) -> Result<Self, String> {
        let new = Self {
            changes: changes.to_vec(),
            issued: 0,
            scores: vec![Score::default(); changes.len()],
        };
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(new),
            Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
        };
        let saved: Self = serde_json::from_str(&text)
            .map_err(|error| format!("{} is damaged: {error}", path.display()))?;
        if saved.changes != new.changes || saved.scores.len() != new.scores.len() {
            return Err(format!("{} measures other changes", path.display()));
        }
        Ok(saved)
    }

    fn pairs(&self) -> u64 {
        self.scores.first().map_or(0, Score::pairs)
    }

    /// `wins` is wins minus losses of the side that had the `first` changes.
    fn learn(&mut self, first: &[bool], wins: i32) {
        for (score, &had) in self.scores.iter_mut().zip(first) {
            score.add(if had { wins } else { -wins });
        }
    }

    fn print(&self) {
        println!("after {} games:", 2 * self.pairs());
        let mut order: Vec<_> = self.changes.iter().zip(&self.scores).collect();
        order.sort_by(|(_, one), (_, other)| other.elo().0.total_cmp(&one.elo().0));
        for ((name, value), score) in order {
            let (elo, error) = score.elo();
            println!("{elo:+6.1} ± {error:.1}  {name}={value}");
        }
    }
}

/// Which changes the first side gets in a round.
fn draw(seed: u64, count: usize) -> Vec<bool> {
    let mut state = seed;
    (0..count)
        .map(|_| {
            state = mix(state);
            state & 1 == 1
        })
        .collect()
}

/// The defaults with all changes that `chosen` allows.
fn values(
    parameters: &[Parameter],
    changes: &[(usize, i32)],
    chosen: impl Fn(usize) -> bool,
) -> Vec<i32> {
    let mut values: Vec<_> = parameters.iter().map(|known| known.default).collect();
    for (number, &(index, value)) in changes.iter().enumerate() {
        if chosen(number) {
            values[index] = value;
        }
    }
    values
}

pub fn run<P: Player>(
    path: &Path,
    side: &Side,
    pairs: u64,
    allowance: Allowance,
    threads: usize,
) -> Result<(), String> {
    let parameters = P::parameters();
    let changes = side.changes(parameters)?;
    let screen = Mutex::new(Screen::open(path, &side.changes)?);
    let work = || {
        let mut players = [P::new()?, P::new()?];
        loop {
            let round = {
                let mut screen = screen.lock().map_err(|error| error.to_string())?;
                if screen.issued >= pairs {
                    return Ok(());
                }
                screen.issued += 1;
                screen.issued
            };
            let seed = mix(round ^ 0x5C4E_E000_0000);
            let first = draw(seed, changes.len());
            let with = values(parameters, &changes, |number| first[number]);
            let without = values(parameters, &changes, |number| !first[number]);
            let opening = game::opening(seed, &mut players[1], &without, allowance);
            let mut wins = 0;
            for first_is_white in [true, false] {
                players[0].start(&with);
                players[1].start(&without);
                wins += game::play(&opening, &mut players, first_is_white, allowance);
            }
            let mut screen = screen.lock().map_err(|error| error.to_string())?;
            screen.learn(&first, wins);
            if screen.pairs().is_multiple_of(256) {
                save(path, &*screen)?;
            }
            if screen.pairs().is_multiple_of(5000) {
                screen.print();
            }
        }
    };
    crate::in_parallel(threads, &work)?;
    let screen = screen.into_inner().map_err(|error| error.to_string())?;
    save(path, &screen)?;
    screen.print();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_are_told_apart() {
        let changes: Vec<_> = (0..12).map(|number| (format!("c{number}"), 1)).collect();
        let path = Path::new("/no/such/directory/screen.json");
        let mut screen = Screen::open(path, &changes).unwrap();
        // Only the third change helps and only the sixth one hurts.
        for round in 0..20_000 {
            let seed = mix(round);
            let first = draw(seed, changes.len());
            let luck = mix(seed ^ 77) % 100;
            let sign = |had: bool| if had { 1 } else { -1 };
            let strength = 50 + 6 * sign(first[2]) - 6 * sign(first[5]);
            screen.learn(&first, if luck < strength as u64 { 1 } else { -1 });
        }
        for (number, score) in screen.scores.iter().enumerate() {
            let (elo, error) = score.elo();
            match number {
                2 => assert!(elo > 2.0 * error, "{elo} ± {error}"),
                5 => assert!(elo < -2.0 * error, "{elo} ± {error}"),
                _ => assert!(elo.abs() < 2.0 * error, "{number}: {elo} ± {error}"),
            }
        }
    }

    #[test]
    fn a_saved_measurement_continues_only_with_the_same_changes() {
        let name = format!("mujrim-screen-{}.json", std::process::id());
        let path = std::env::temp_dir().join(name);
        let changes = [("a".to_owned(), 1), ("b".to_owned(), 2)];
        let mut screen = Screen::open(&path, &changes).unwrap();
        screen.learn(&[true, false], 2);
        save(&path, &screen).unwrap();
        assert_eq!(Screen::open(&path, &changes).unwrap(), screen);
        assert!(Screen::open(&path, &changes[..1]).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn both_sides_share_the_changes() {
        let parameters = ["a", "b"].map(|name| Parameter {
            name,
            default: 5,
            min: 0,
            max: 9,
        });
        let first = draw(3, 2);
        let with = values(&parameters, &[(0, 7), (1, 8)], |number| first[number]);
        let without = values(&parameters, &[(0, 7), (1, 8)], |number| !first[number]);
        assert_eq!(with[0] + without[0], 12);
        assert_eq!(with[1] + without[1], 13);
    }
}
