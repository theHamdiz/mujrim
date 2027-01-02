//! How fast a game is. Most people play another chess in two minutes than in half an hour.

use std::time::Duration;

/// Moves that a game is thought to have when its clock is weighed, as the servers do it.
const MOVES: u32 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speed {
    Bullet,
    Blitz,
    Rapid,
    Classical,
}

impl Speed {
    pub const COUNT: usize = Self::ALL.len();
    pub const ALL: [Self; 4] = [Self::Bullet, Self::Blitz, Self::Rapid, Self::Classical];

    pub const fn word(self) -> &'static str {
        match self {
            Self::Bullet => "bullet",
            Self::Blitz => "blitz",
            Self::Rapid => "rapid",
            Self::Classical => "classical",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        let mut all = Self::ALL.into_iter();
        all.find(|speed| speed.word().eq_ignore_ascii_case(word))
    }

    /// Interfaces take a little off the clock for the way, which counts as a second here.
    fn of(whole: Duration) -> Self {
        match whole.as_millis().div_ceil(1_000) {
            0..180 => Self::Bullet,
            180..480 => Self::Blitz,
            480..1_500 => Self::Rapid,
            _ => Self::Classical,
        }
    }

    /// What the clock says about a game in which the side to move has made this many moves. None
    /// without one: a time for each move is set for engines, and no person plays by it.
    pub fn of_clock(limits: &adapter::Limits, side: usize, made: usize) -> Option<Self> {
        let clock = [limits.white, limits.black][side & 1]?;
        // Late in a game some of the time is gone. The clock is thought to have run evenly.
        let left = MOVES - (made as u32).min(MOVES * 3 / 4);
        let first = clock.remaining.saturating_mul(MOVES) / left;
        Some(Self::of(
            first.saturating_add(clock.increment.saturating_mul(MOVES)),
        ))
    }

    /// How far apart two are.
    pub const fn steps_to(self, other: Self) -> usize {
        (self as usize).abs_diff(other as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock(seconds: u64, step: u64) -> adapter::Limits {
        let clock = adapter::Clock {
            remaining: Duration::from_secs(seconds),
            increment: Duration::from_secs(step),
        };
        adapter::Limits {
            white: Some(clock),
            ..adapter::Limits::default()
        }
    }

    #[test]
    fn a_clock_says_how_fast_a_game_is() {
        for (seconds, step, wanted) in [
            (60, 0, Speed::Bullet),
            (60, 1, Speed::Bullet),
            (180, 0, Speed::Blitz),
            (180, 2, Speed::Blitz),
            (300, 3, Speed::Blitz),
            (600, 0, Speed::Rapid),
            (900, 10, Speed::Rapid),
            (1_800, 20, Speed::Classical),
        ] {
            let limits = clock(seconds, step);
            assert_eq!(Speed::of_clock(&limits, 0, 0), Some(wanted), "{seconds}");
            assert_eq!(Speed::of_clock(&limits, 1, 0), None);
        }
        // Lichess bots are told a little less than there is.
        let mut short = clock(180, 0);
        short.white.as_mut().expect("a clock").remaining -= Duration::from_millis(300);
        assert_eq!(Speed::of_clock(&short, 0, 0), Some(Speed::Blitz));
        // Three minutes at the start, two of which are gone after 26 moves.
        assert_eq!(Speed::of_clock(&clock(63, 0), 0, 26), Some(Speed::Blitz));
        let each = adapter::Limits {
            move_time: Some(Duration::from_secs(1)),
            ..adapter::Limits::default()
        };
        assert_eq!(Speed::of_clock(&each, 0, 0), None);
        assert_eq!(
            Speed::of_clock(&adapter::Limits::default(), 0, 0),
            None,
            "an analysis"
        );
    }

    #[test]
    fn speeds_are_read_by_their_names() {
        for speed in Speed::ALL {
            assert_eq!(Speed::parse(speed.word()), Some(speed));
        }
        assert_eq!(Speed::parse("Auto"), None);
        assert_eq!(Speed::Bullet.steps_to(Speed::Rapid), 2);
    }
}
