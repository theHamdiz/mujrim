//! An opening to study: its moves, what usually follows, and what it is about.

use crate::board_marks::{ArrowRole, BoardArrow, MarkColor, arrows_from_uci_pv_offset};
use crate::opening::START_FEN;
use crate::{gambit, names, pgn, played};

/// How far a line goes on after the opening has its name.
const FURTHER: usize = 10;
/// A move that fewer games went on with is no example.
const LEAST_GAMES: u32 = 300;
/// How many moves are shown ahead on the board.
const SHOWN_AHEAD: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lesson {
    /// The name of the opening, or the id of the line of a course.
    pub id: String,
    pub name: String,
    pub eco: String,
    /// Empty when nothing is written down.
    pub about: String,
    pub moves: Vec<String>,
    /// How many of the moves make the opening. The others are the ones that follow most often.
    pub key_ply: usize,
}

impl Lesson {
    /// The lesson about the opening with this name.
    pub fn of(name: &str) -> Option<Self> {
        let named = names::main_line(name)?;
        let mut moves = named.moves().map(str::to_owned).collect::<Vec<_>>();
        let key_ply = moves.len();
        let mut board = named.board();
        for _ in 0..FURTHER {
            let Some(next) = played::moves(&board).next() else {
                break;
            };
            let uci = next.mv.to_string();
            let Some(mv) = pgn::resolve_uci(&board, &uci).filter(|_| next.games >= LEAST_GAMES)
            else {
                break;
            };
            board.make_move(mv);
            moves.push(uci);
        }
        Some(Self {
            id: name.to_owned(),
            name: name.to_owned(),
            eco: named.eco.to_owned(),
            about: gambit::about(name).unwrap_or_default().to_owned(),
            moves,
            key_ply,
        })
    }

    /// The moves that are still to come, numbered as in the line.
    pub fn arrows_from(&self, played: usize) -> Result<Vec<BoardArrow>, String> {
        let (before, rest) = self.moves.split_at(played.min(self.moves.len()));
        if rest.is_empty() {
            return Ok(Vec::new());
        }
        types::init();
        let mut board = types::Board::from_fen(START_FEN)?;
        for uci in before {
            let mv = pgn::resolve_uci(&board, uci).ok_or_else(|| format!("{uci} is illegal"))?;
            board.make_move(mv);
        }
        arrows_from_uci_pv_offset(
            &board.to_fen(),
            rest,
            MarkColor::Orange,
            ArrowRole::Gambit,
            SHOWN_AHEAD,
            Some(&self.name),
            u8::try_from(before.len()).unwrap_or(u8::MAX),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_opening_goes_on_with_what_is_played_most() {
        let lesson = Lesson::of("King's Gambit").expect("a lesson");
        assert_eq!(lesson.moves[..3], ["e2e4", "e7e5", "f2f4"]);
        assert_eq!((lesson.key_ply, lesson.eco.as_str()), (3, "C30"));
        assert!(lesson.moves.len() > 6, "{:?}", lesson.moves);
        assert!(!lesson.about.is_empty());
        assert_eq!(Lesson::of("Nothing"), None);
    }

    #[test]
    fn every_gambit_and_family_can_be_studied() {
        let gambits = gambit::all().iter().map(|gambit| gambit.name);
        let families = names::families().iter().map(|named| named.family());
        for name in gambits.chain(families) {
            let lesson = Lesson::of(name).unwrap_or_else(|| panic!("{name}"));
            for played in 0..=lesson.moves.len() {
                let arrows = lesson.arrows_from(played).expect("legal moves");
                assert_eq!(arrows.is_empty(), played == lesson.moves.len(), "{name}");
            }
        }
    }

    #[test]
    fn arrows_carry_the_number_of_their_move() {
        let lesson = Lesson::of("Italian Game").expect("a lesson");
        let arrows = lesson.arrows_from(2).expect("arrows");
        assert_eq!(arrows[0].step, Some(3));
        assert!(arrows.len() <= SHOWN_AHEAD);
    }
}
