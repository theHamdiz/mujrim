use std::fmt;
use std::str::FromStr;

use position::{Color, Kind};

use crate::position::Position;

/// The four squares in the middle.
const HILL: u64 = 0x0000_0018_1800_0000;
const LAST_RANK: u64 = 0xFF << 56;

/// Chess and its variants, as Lichess has them. Chess960 is chess with another start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Variant {
    #[default]
    Standard,
    Crazyhouse,
    KingOfTheHill,
    ThreeCheck,
    Antichess,
    Atomic,
    Horde,
    RacingKings,
}

impl Variant {
    pub const ALL: [Self; 8] = [
        Self::Standard,
        Self::Crazyhouse,
        Self::KingOfTheHill,
        Self::ThreeCheck,
        Self::Antichess,
        Self::Atomic,
        Self::Horde,
        Self::RacingKings,
    ];

    /// The value of the UCI option `UCI_Variant`.
    pub const fn uci(self) -> &'static str {
        match self {
            Self::Standard => "chess",
            Self::Crazyhouse => "crazyhouse",
            Self::KingOfTheHill => "kingofthehill",
            Self::ThreeCheck => "3check",
            Self::Antichess => "antichess",
            Self::Atomic => "atomic",
            Self::Horde => "horde",
            Self::RacingKings => "racingkings",
        }
    }

    /// The value of the PGN tag `Variant`.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Crazyhouse => "Crazyhouse",
            Self::KingOfTheHill => "King of the Hill",
            Self::ThreeCheck => "Three-check",
            Self::Antichess => "Antichess",
            Self::Atomic => "Atomic",
            Self::Horde => "Horde",
            Self::RacingKings => "Racing Kings",
        }
    }

    /// How it is won, for somebody who knows chess.
    pub const fn about(self) -> &'static str {
        match self {
            Self::Standard => "The game as everybody knows it.",
            Self::Crazyhouse => {
                "Pieces you take change sides. Drop them on the board in place of a move."
            }
            Self::KingOfTheHill => "Checkmate wins, and so does a king on d4, e4, d5 or e5.",
            Self::ThreeCheck => "Checkmate wins, and so does the third check.",
            Self::Antichess => {
                "Lose all your pieces, or have no move, to win. Taking is a duty, and the king is \
                 a piece like the others."
            }
            Self::Atomic => {
                "Every capture blows up the pieces around it, except pawns. Blow up the king to \
                 win."
            }
            Self::Horde => "White has 36 pawns and no king. Black wins by taking all of them.",
            Self::RacingKings => "The first king on the eighth rank wins. No check is allowed.",
        }
    }
}

impl fmt::Display for Variant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label())
    }
}

impl FromStr for Variant {
    type Err = String;

    /// Takes the names that engines, Lichess and Chess.com use.
    fn from_str(name: &str) -> Result<Self, String> {
        let plain: String = name
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|letter| letter.to_ascii_lowercase())
            .collect();
        Ok(match plain.as_str() {
            "chess" | "standard" | "normal" | "chess960" | "fischerandom" | "fischerrandom"
            | "fromposition" => Self::Standard,
            "crazyhouse" | "zh" => Self::Crazyhouse,
            "kingofthehill" | "koth" => Self::KingOfTheHill,
            "3check" | "threecheck" | "threechecks" => Self::ThreeCheck,
            "antichess" | "giveaway" => Self::Antichess,
            "atomic" => Self::Atomic,
            "horde" => Self::Horde,
            "racingkings" | "racing" => Self::RacingKings,
            _ => return Err(format!("{name:?} is not a variant this program knows")),
        })
    }
}

/// How a game ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Checkmate,
    Stalemate,
    BareKings,
    KingOnTheHill,
    ThirdCheck,
    KingBlownUp,
    /// All pieces given away.
    NothingLeft,
    /// No move, where that wins.
    NoMove,
    HordeTaken,
    RaceWon,
    RaceDrawn,
    FiftyMoves,
    Repetition,
}

impl Ending {
    /// What goes after "White wins" or "Draw".
    pub const fn text(self) -> &'static str {
        match self {
            Self::Checkmate => "by checkmate",
            Self::Stalemate => "by stalemate",
            Self::BareKings => "with too few pieces to win",
            Self::KingOnTheHill => "with the king on the hill",
            Self::ThirdCheck => "by the third check",
            Self::KingBlownUp => "by blowing up the king",
            Self::NothingLeft => "with no pieces left",
            Self::NoMove => "without a move",
            Self::HordeTaken => "by taking the horde",
            Self::RaceWon => "in the race",
            Self::RaceDrawn => "as both kings arrived",
            Self::FiftyMoves => "by the fifty-move rule",
            Self::Repetition => "by repetition",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// Nobody in a draw.
    pub winner: Option<Color>,
    pub how: Ending,
}

impl Verdict {
    pub(crate) const fn won(winner: Color, how: Ending) -> Self {
        Self {
            winner: Some(winner),
            how,
        }
    }

    pub(crate) const fn drawn(how: Ending) -> Self {
        Self { winner: None, how }
    }
}

/// What a variant does differently. The defaults are those of chess.
pub trait Rules: Copy + Default + Send + Sync + 'static {
    const VARIANT: Variant;
    /// Whether the king may not be left where it can be taken.
    const ROYAL: bool = true;
    const CASTLING: bool = true;
    /// Whether captured pieces can be dropped.
    const DROPS: bool = false;
    const EXPLOSIONS: bool = false;
    const MUST_CAPTURE: bool = false;
    const COUNTS_CHECKS: bool = false;
    /// Whether a move may give check.
    const MAY_CHECK: bool = true;
    const FIFTY_MOVES: bool = true;
    /// Whether bare kings are a draw.
    const KINGS_DRAW: bool = true;

    /// The end of the game that the pieces alone show, without a look at the moves.
    fn decided(_: &Position) -> Option<Verdict> {
        None
    }
}

macro_rules! variants {
    ($($name:ident { $($body:tt)* })+) => {
        $(
            #[derive(Clone, Copy, Debug, Default)]
            pub struct $name;

            impl Rules for $name {
                const VARIANT: Variant = Variant::$name;
                $($body)*
            }
        )+
    };
}

variants! {
    Standard {}

    Crazyhouse {
        const DROPS: bool = true;
        const FIFTY_MOVES: bool = false;
        const KINGS_DRAW: bool = false;
    }

    KingOfTheHill {
        const KINGS_DRAW: bool = false;

        fn decided(position: &Position) -> Option<Verdict> {
            let winner = !position.side();
            (position.pieces(winner, Kind::King) & HILL != 0)
                .then_some(Verdict::won(winner, Ending::KingOnTheHill))
        }
    }

    ThreeCheck {
        const COUNTS_CHECKS: bool = true;

        fn decided(position: &Position) -> Option<Verdict> {
            let winner = !position.side();
            (position.checks(winner) >= 3).then_some(Verdict::won(winner, Ending::ThirdCheck))
        }
    }

    Antichess {
        const ROYAL: bool = false;
        const CASTLING: bool = false;
        const MUST_CAPTURE: bool = true;
        const KINGS_DRAW: bool = false;

        fn decided(position: &Position) -> Option<Verdict> {
            let side = position.side();
            (position.color(side) == 0).then_some(Verdict::won(side, Ending::NothingLeft))
        }
    }

    Atomic {
        const EXPLOSIONS: bool = true;

        fn decided(position: &Position) -> Option<Verdict> {
            let side = position.side();
            (position.pieces(side, Kind::King) == 0)
                .then_some(Verdict::won(!side, Ending::KingBlownUp))
        }
    }

    Horde {
        const KINGS_DRAW: bool = false;

        fn decided(position: &Position) -> Option<Verdict> {
            (position.color(Color::White) == 0)
                .then_some(Verdict::won(Color::Black, Ending::HordeTaken))
        }
    }

    RacingKings {
        const CASTLING: bool = false;
        const MAY_CHECK: bool = false;
        const KINGS_DRAW: bool = false;

        fn decided(position: &Position) -> Option<Verdict> {
            let there = |color| position.pieces(color, Kind::King) & LAST_RANK != 0;
            match (there(Color::White), there(Color::Black)) {
                (true, true) => Some(Verdict::drawn(Ending::RaceDrawn)),
                (false, true) => Some(Verdict::won(Color::Black, Ending::RaceWon)),
                // Black, who began later, may still draw with the next move.
                (true, false) if !position.can_arrive::<Self>() => {
                    Some(Verdict::won(Color::White, Ending::RaceWon))
                }
                _ => None,
            }
        }
    }
}

/// Runs the expression with `$rules` standing for the rules of a variant.
#[macro_export]
macro_rules! with_rules {
    ($variant:expr, $rules:ident => $work:expr) => {
        match $variant {
            $crate::Variant::Standard => {
                type $rules = $crate::Standard;
                $work
            }
            $crate::Variant::Crazyhouse => {
                type $rules = $crate::Crazyhouse;
                $work
            }
            $crate::Variant::KingOfTheHill => {
                type $rules = $crate::KingOfTheHill;
                $work
            }
            $crate::Variant::ThreeCheck => {
                type $rules = $crate::ThreeCheck;
                $work
            }
            $crate::Variant::Antichess => {
                type $rules = $crate::Antichess;
                $work
            }
            $crate::Variant::Atomic => {
                type $rules = $crate::Atomic;
                $work
            }
            $crate::Variant::Horde => {
                type $rules = $crate::Horde;
                $work
            }
            $crate::Variant::RacingKings => {
                type $rules = $crate::RacingKings;
                $work
            }
        }
    };
}
