//! The games that can be played: chess, Chess960 and the variants with rules of their own.

use std::fmt::{Display, Formatter};

use types::{Board, Variant, chess960_start};

/// Positions of Chess960 are numbered from 0 to 959.
const SHUFFLES: u16 = 960;
/// The number under which the pieces stand as in chess.
const USUAL: u16 = 518;

/// A number by chance, but never the one that only gives chess.
const fn shuffle(chance: u16) -> u16 {
    let number = chance % (SHUFFLES - 1);
    if number < USUAL { number } else { number + 1 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameKind {
    Rules(Variant),
    Chess960,
}

impl Default for GameKind {
    fn default() -> Self {
        Self::Rules(Variant::Standard)
    }
}

impl Display for GameKind {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl GameKind {
    pub const ALL: [Self; 9] = [
        Self::Rules(Variant::Standard),
        Self::Chess960,
        Self::Rules(Variant::Crazyhouse),
        Self::Rules(Variant::KingOfTheHill),
        Self::Rules(Variant::ThreeCheck),
        Self::Rules(Variant::Antichess),
        Self::Rules(Variant::Atomic),
        Self::Rules(Variant::Horde),
        Self::Rules(Variant::RacingKings),
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Rules(Variant::Standard) => "Chess",
            Self::Rules(variant) => variant.label(),
            Self::Chess960 => "Chess960",
        }
    }

    /// The game that is played on a board.
    pub fn of(board: &Board) -> Self {
        if board.is_chess960() {
            Self::Chess960
        } else {
            Self::Rules(board.variant())
        }
    }

    /// Reads what [`Display`] writes, and the names that other programs use.
    pub fn named(name: &str) -> Option<Self> {
        let shown = Self::ALL.into_iter().find(|kind| {
            let label = kind.to_string();
            label.eq_ignore_ascii_case(name.trim())
        });
        shown.or_else(|| name.parse().ok().map(Self::Rules))
    }

    /// What is different from chess, in a sentence.
    pub const fn about(self) -> &'static str {
        match self {
            Self::Rules(variant) => variant.about(),
            Self::Chess960 => {
                "The pieces of the first row stand in one of 960 orders. The rest is chess."
            }
        }
    }

    /// The position a game begins with. `number` is that of Chess960, or any if there is none.
    pub fn start(self, number: Option<u16>) -> String {
        match self {
            Self::Rules(variant) => Board::start(variant).to_fen(),
            Self::Chess960 => chess960_start(number.unwrap_or_else(|| shuffle(rand::random()))),
        }
    }

    /// A position to try an engine out with.
    pub fn sample(self) -> String {
        self.start(Some(0))
    }
}

/// Reads the number of a position of Chess960. Nothing stands for any.
pub fn read_number(text: &str) -> Result<Option<u16>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let number = text.parse().ok().filter(|number| *number < SHUFFLES);
    number
        .map(Some)
        .ok_or_else(|| "The positions of Chess960 have the numbers 0 to 959.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_game_has_a_name_a_sentence_and_a_start() {
        types::init();
        for kind in GameKind::ALL {
            assert_eq!(GameKind::named(&kind.to_string()), Some(kind));
            assert!(kind.about().ends_with('.') || kind == GameKind::default());
            let board = Board::from_fen(&kind.start(None)).expect("a position");
            assert!(board.verdict().is_none(), "{kind}");
            let variant = match kind {
                GameKind::Rules(variant) => variant,
                GameKind::Chess960 => Variant::Standard,
            };
            assert_eq!(board.variant(), variant);
        }
        assert!(
            Board::from_fen(&GameKind::Chess960.sample())
                .expect("a position")
                .is_chess960()
        );
        assert_eq!(GameKind::named("3check"), GameKind::named("Three-check"));
        assert_eq!(GameKind::named("bughouse"), None);
    }

    #[test]
    fn chance_gives_every_position_but_the_usual_one() {
        let given = (0..SHUFFLES - 1)
            .map(shuffle)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(given.len(), usize::from(SHUFFLES) - 1);
        assert!(!given.contains(&USUAL) && given.contains(&(SHUFFLES - 1)));
        assert!(shuffle(u16::MAX) < SHUFFLES);
    }

    #[test]
    fn a_position_of_chess960_is_chosen_by_its_number() {
        assert_eq!(read_number(" "), Ok(None));
        assert_eq!(read_number("518"), Ok(Some(518)));
        assert!(read_number("960").is_err() && read_number("-1").is_err());
        let usual = GameKind::Chess960.start(Some(518));
        assert_eq!(usual, mujrim_study::opening::START_FEN);
    }
}
