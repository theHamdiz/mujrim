//! A clock for a game on a real board, and what a game is worth in rating points.

use mujrim_study::rating::expected_score;
use types::Color;

use super::play_clock::{PlayClock, PlayTime};

/// Both clocks run from the first press on.
const AT_ONCE: usize = 2;

/// Two clocks side by side. Each player presses their own and starts the other one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableClock {
    pub time: PlayTime,
    clock: PlayClock,
    /// Whose clock runs, or would run if it did not pause. None before the first press.
    mover: Option<Color>,
    moves: [u32; 2],
}

impl TableClock {
    /// None for a game without a clock.
    pub fn new(time: PlayTime) -> Option<Self> {
        Some(Self {
            time,
            clock: time.clock()?,
            mover: None,
            moves: [0; 2],
        })
    }

    pub fn left(&self, side: Color, now: u64) -> u64 {
        let mover = self.mover.unwrap_or(Color::White);
        self.clock.left(side, mover, now)
    }

    pub fn moves(&self, side: Color) -> u32 {
        self.moves[side as usize]
    }

    /// The side whose clock runs.
    pub fn running(&self) -> Option<Color> {
        self.mover.filter(|_| self.clock.runs_since.is_some())
    }

    pub const fn has_begun(&self) -> bool {
        self.mover.is_some()
    }

    /// The side that has no time left.
    pub fn lost(&self, now: u64) -> Option<Color> {
        [Color::White, Color::Black]
            .into_iter()
            .find(|side| self.left(*side, now) == 0)
    }

    /// `side` presses its clock. Returns whether that did anything.
    pub fn press(&mut self, side: Color, now: u64) -> bool {
        if self.lost(now).is_some() || self.running().is_none() && self.has_begun() {
            return false;
        }
        match self.mover {
            None => {
                // Whoever presses first has the other one begin.
                self.mover = Some(side.opponent());
                self.clock.run(AT_ONCE, now);
            }
            Some(mover) if mover == side => {
                self.clock.moved(side, AT_ONCE, now);
                self.moves[side as usize] += 1;
                self.mover = Some(side.opponent());
            }
            Some(_) => return false,
        }
        true
    }

    /// Stops the clocks, or lets them run again.
    pub fn pause(&mut self, now: u64) {
        let Some(mover) = self.mover.filter(|_| self.lost(now).is_none()) else {
            return;
        };
        if self.clock.runs_since.is_some() {
            self.clock.stand(mover, now);
        } else {
            self.clock.run(AT_ONCE, now);
        }
    }

    /// Keeps the clock at nothing once the time is up, so that nothing runs any more.
    pub fn stop_when_lost(&mut self, now: u64) -> bool {
        let (Some(mover), Some(_)) = (self.running(), self.lost(now)) else {
            return false;
        };
        self.clock.stand(mover, now);
        true
    }
}

/// How fast a rating changes, as FIDE has it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Pace {
    /// From 2400 on.
    Slow,
    #[default]
    Usual,
    /// The first 30 games, and players under 18.
    Fast,
}

impl Pace {
    pub const ALL: [Self; 3] = [Self::Slow, Self::Usual, Self::Fast];

    const fn points(self) -> f64 {
        match self {
            Self::Slow => 10.0,
            Self::Usual => 20.0,
            Self::Fast => 40.0,
        }
    }
}

impl std::fmt::Display for Pace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.points())
    }
}

/// What a game between two ratings is worth.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Worth {
    /// The score to expect, from 0 to 1.
    pub expected: f64,
    pub win: f64,
    pub draw: f64,
    pub loss: f64,
}

impl Worth {
    /// FIDE counts a difference of more than 400 points as 400.
    pub fn of(own: f64, other: f64, pace: Pace) -> Self {
        let other = other.clamp(own - 400.0, own + 400.0);
        let expected = expected_score(own, other);
        let change = |score: f64| pace.points() * (score - expected);
        Self {
            expected,
            win: change(1.0),
            draw: change(0.5),
            loss: change(0.0),
        }
    }
}

/// A rating somebody typed.
pub fn rating_of(text: &str) -> Option<f64> {
    let rating = text.trim().parse::<u16>().ok()?;
    (100..=4000).contains(&rating).then(|| f64::from(rating))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_player_starts_the_clock_of_the_other() {
        let mut clock = TableClock::new(PlayTime::ThreePlusTwo).expect("a clock");
        assert!(clock.running().is_none());
        assert!(clock.press(Color::Black, 1_000));
        assert_eq!(clock.running(), Some(Color::White));
        assert_eq!(clock.left(Color::White, 11_000), 170_000);
        assert!(!clock.press(Color::Black, 11_000), "it is not running");
        assert!(clock.press(Color::White, 11_000));
        assert_eq!(clock.left(Color::White, 20_000), 172_000);
        assert_eq!(clock.left(Color::Black, 20_000), 171_000);
        assert_eq!(
            (clock.moves(Color::White), clock.moves(Color::Black)),
            (1, 0)
        );
    }

    #[test]
    fn a_pause_costs_no_time_and_the_end_stays() {
        let mut clock = TableClock::new(PlayTime::OneMinute).expect("a clock");
        clock.pause(5);
        assert!(!clock.has_begun());
        clock.press(Color::Black, 0);
        clock.pause(20_000);
        assert!(clock.running().is_none());
        assert!(!clock.press(Color::White, 30_000));
        assert_eq!(clock.left(Color::White, 90_000), 40_000);
        clock.pause(90_000);
        assert!(!clock.stop_when_lost(129_000));
        assert!(clock.stop_when_lost(130_000));
        assert_eq!(clock.lost(130_000), Some(Color::White));
        assert!(!clock.press(Color::White, 131_000));
        assert_eq!(TableClock::new(PlayTime::NoClock), None);
    }

    #[test]
    fn a_game_is_worth_what_fide_says() {
        let even = Worth::of(1500.0, 1500.0, Pace::Usual);
        assert_eq!((even.win, even.draw, even.loss), (10.0, 0.0, -10.0));
        let strong = Worth::of(1500.0, 2300.0, Pace::Fast);
        assert!((strong.expected - 1.0 / 11.0).abs() < 1e-9);
        assert!((strong.win - 36.36).abs() < 0.01);
        assert_eq!(rating_of(" 1850 "), Some(1850.0));
        assert_eq!(rating_of("12"), None);
        assert_eq!(rating_of("old"), None);
    }
}
