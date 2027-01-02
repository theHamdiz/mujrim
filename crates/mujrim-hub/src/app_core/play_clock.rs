//! The clocks of a game on the Play board.

use mujrim_protocols::ClockLimit;
use mujrim_study::scouting::Speed;
use types::{Board, Color, Piece};

/// The time each player has for a game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PlayTime {
    /// People take the time they want, and engines have some seconds for each move.
    #[default]
    NoClock,
    OneMinute,
    TwoPlusOne,
    ThreePlusTwo,
    FiveMinutes,
    FivePlusThree,
    TenMinutes,
    FifteenPlusTen,
    ThirtyMinutes,
}

impl PlayTime {
    pub const ALL: [Self; 9] = [
        Self::NoClock,
        Self::OneMinute,
        Self::TwoPlusOne,
        Self::ThreePlusTwo,
        Self::FiveMinutes,
        Self::FivePlusThree,
        Self::TenMinutes,
        Self::FifteenPlusTen,
        Self::ThirtyMinutes,
    ];

    /// Minutes for the game and seconds more for each move.
    const fn minutes_and_seconds(self) -> Option<(u64, u64)> {
        Some(match self {
            Self::NoClock => return None,
            Self::OneMinute => (1, 0),
            Self::TwoPlusOne => (2, 1),
            Self::ThreePlusTwo => (3, 2),
            Self::FiveMinutes => (5, 0),
            Self::FivePlusThree => (5, 3),
            Self::TenMinutes => (10, 0),
            Self::FifteenPlusTen => (15, 10),
            Self::ThirtyMinutes => (30, 0),
        })
    }

    /// What people call games with this clock.
    pub fn speed(self) -> Option<Speed> {
        let (minutes, seconds) = self.minutes_and_seconds()?;
        Some(Speed::of_clock(minutes as f64 * 60.0, seconds as f64))
    }

    /// The clock for a game at this speed.
    pub const fn of_speed(speed: Speed) -> Self {
        match speed {
            Speed::Bullet => Self::OneMinute,
            Speed::Blitz => Self::ThreePlusTwo,
            Speed::Rapid => Self::TenMinutes,
            Speed::Classical => Self::ThirtyMinutes,
            Speed::Correspondence => Self::NoClock,
        }
    }

    pub fn clock(self) -> Option<PlayClock> {
        self.minutes_and_seconds()
            .map(|(minutes, seconds)| PlayClock {
                white_ms: minutes * 60_000,
                black_ms: minutes * 60_000,
                increment_ms: seconds * 1_000,
                runs_since: None,
            })
    }
}

impl std::fmt::Display for PlayTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.minutes_and_seconds() {
            None => f.write_str("No clock"),
            Some((minutes, 0)) => write!(f, "{minutes} min"),
            Some((minutes, seconds)) => write!(f, "{minutes} min + {seconds} s a move"),
        }
    }
}

/// Moves that are made before the clocks begin, one for each side.
const FREE_MOVES: usize = 2;

/// What both players have left. Moments are milliseconds since 1970.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlayClock {
    pub white_ms: u64,
    pub black_ms: u64,
    pub increment_ms: u64,
    /// Since when the clock of the side to move runs. `None` while it stands still.
    #[serde(skip)]
    pub runs_since: Option<u64>,
}

impl PlayClock {
    fn stored(&mut self, side: Color) -> &mut u64 {
        match side {
            Color::White => &mut self.white_ms,
            Color::Black => &mut self.black_ms,
        }
    }

    /// What `side` has left while `mover` is to move.
    pub fn left(mut self, side: Color, mover: Color, now: u64) -> u64 {
        let spent = match self.runs_since {
            Some(since) if side == mover => now.saturating_sub(since),
            _ => 0,
        };
        self.stored(side).saturating_sub(spent)
    }

    /// Lets the clock of the side to move run, once both sides have made their free move.
    pub fn run(&mut self, moves_made: usize, now: u64) {
        if self.runs_since.is_none() && moves_made >= FREE_MOVES {
            self.runs_since = Some(now);
        }
    }

    /// Stops the clock of the side to move.
    pub fn stand(&mut self, mover: Color, now: u64) {
        let left = self.left(mover, mover, now);
        *self.stored(mover) = left;
        self.runs_since = None;
    }

    /// `mover` made a move, the `moves_made`th of the game.
    pub fn moved(&mut self, mover: Color, moves_made: usize, now: u64) {
        let ran = self.runs_since.is_some();
        self.stand(mover, now);
        if ran {
            let increment = self.increment_ms;
            *self.stored(mover) += increment;
        }
        self.run(moves_made, now);
    }

    /// The clocks as an engine is told about them.
    pub fn limit(self, mover: Color, now: u64) -> ClockLimit {
        ClockLimit {
            white_ms: self.left(Color::White, mover, now),
            black_ms: self.left(Color::Black, mover, now),
            white_inc_ms: self.increment_ms,
            black_inc_ms: self.increment_ms,
        }
    }
}

/// The result of a game in which the time of `side` ran out. A player with nothing but the king
/// cannot win it.
pub fn result_on_time(board: &Board, side: Color) -> &'static str {
    let winner = side.opponent();
    let bare = Piece::ALL
        .into_iter()
        .all(|piece| piece == Piece::King || board.piece_bb(piece, winner) == 0)
        // In most variants a king alone can still win.
        && board.game().is_none();
    match (bare, winner) {
        (true, _) => "1/2-1/2",
        (false, Color::White) => "1-0",
        (false, Color::Black) => "0-1",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_move_of_each_side_is_free() {
        let mut clock = PlayTime::ThreePlusTwo.clock().expect("a clock");
        clock.run(0, 1_000);
        assert_eq!(clock.left(Color::White, Color::White, 90_000), 180_000);
        clock.moved(Color::White, 1, 90_000);
        clock.moved(Color::Black, 2, 95_000);
        assert_eq!((clock.white_ms, clock.black_ms), (180_000, 180_000));
        assert_eq!(clock.left(Color::White, Color::White, 100_000), 175_000);
        assert_eq!(clock.left(Color::Black, Color::White, 100_000), 180_000);
        clock.moved(Color::White, 3, 100_000);
        assert_eq!(clock.white_ms, 177_000);
        let limit = clock.limit(Color::Black, 101_000);
        assert_eq!((limit.white_ms, limit.black_ms), (177_000, 179_000));
        assert_eq!(limit.black_inc_ms, 2_000);
    }

    #[test]
    fn a_standing_clock_keeps_its_time() {
        let mut clock = PlayTime::OneMinute.clock().expect("a clock");
        clock.run(2, 0);
        clock.stand(Color::White, 20_000);
        assert_eq!(clock.left(Color::White, Color::White, 500_000), 40_000);
        clock.run(2, 500_000);
        assert_eq!(clock.left(Color::White, Color::White, 541_000), 0);
        assert!(PlayTime::NoClock.clock().is_none());
    }

    #[test]
    fn a_bare_king_does_not_win_on_time() {
        types::init();
        let board = Board::from_fen("8/8/8/4k3/8/8/4P3/4K3 w - - 0 1").expect("a position");
        assert_eq!(result_on_time(&board, Color::White), "1/2-1/2");
        assert_eq!(result_on_time(&board, Color::Black), "1-0");
    }

    #[test]
    fn times_have_names_of_their_own() {
        let names = PlayTime::ALL.map(|time| time.to_string());
        assert_eq!(names[3], "3 min + 2 s a move");
        assert_eq!(
            names.iter().collect::<std::collections::HashSet<_>>().len(),
            names.len()
        );
    }
}
