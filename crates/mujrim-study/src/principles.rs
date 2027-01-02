//! The principles of good play, and which of them a weak move broke. A principle is only named
//! when the board shows it: what hangs, what was there to take, who is still at home.

use types::{Color, Move, Piece, Square};

use crate::exchange::{PAWN, gains, in_danger, value, value_on};
use crate::explain::{
    self, Step, attackers, from_centre, is_ending, is_passed, mate_in_one, may_castle, named,
    own_rank,
};
use crate::pgn::uci_to_san;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Principle {
    SeeTheirMate,
    LookForMate,
    LeaveNothingHanging,
    TakeWhatIsFree,
    SeeTheDoubleAttack,
    LookForTheDoubleAttack,
    KeepThePawnsByTheKing,
    BringTheKingToSafety,
    KeepTheQueenHome,
    MoveEachPieceOnce,
    DevelopBeforePawns,
    TakeTheCentre,
    KnightsToTheMiddle,
    RooksToOpenFiles,
    UseTheKing,
    PushPassedPawns,
    TradeWhenAhead,
    KeepPiecesWhenBehind,
}

impl Principle {
    pub const ALL: [Self; 18] = [
        Self::SeeTheirMate,
        Self::LookForMate,
        Self::LeaveNothingHanging,
        Self::TakeWhatIsFree,
        Self::SeeTheDoubleAttack,
        Self::LookForTheDoubleAttack,
        Self::KeepThePawnsByTheKing,
        Self::BringTheKingToSafety,
        Self::KeepTheQueenHome,
        Self::MoveEachPieceOnce,
        Self::DevelopBeforePawns,
        Self::TakeTheCentre,
        Self::KnightsToTheMiddle,
        Self::RooksToOpenFiles,
        Self::UseTheKing,
        Self::PushPassedPawns,
        Self::TradeWhenAhead,
        Self::KeepPiecesWhenBehind,
    ];

    /// The principle in a few words.
    pub const fn title(self) -> &'static str {
        match self {
            Self::SeeTheirMate => "See their checks first",
            Self::LookForMate => "Look at every check",
            Self::LeaveNothingHanging => "Leave nothing hanging",
            Self::TakeWhatIsFree => "Take what is free",
            Self::SeeTheDoubleAttack => "Watch for double attacks",
            Self::LookForTheDoubleAttack => "Attack two things at once",
            Self::KeepThePawnsByTheKing => "Keep the pawns by your king",
            Self::BringTheKingToSafety => "Castle early",
            Self::KeepTheQueenHome => "Don't bring the queen out early",
            Self::MoveEachPieceOnce => "Develop before you attack",
            Self::DevelopBeforePawns => "Pieces before side pawns",
            Self::TakeTheCentre => "Fight for the centre",
            Self::KnightsToTheMiddle => "Knights belong near the middle",
            Self::RooksToOpenFiles => "Put rooks on open files",
            Self::UseTheKing => "Use the king in the ending",
            Self::PushPassedPawns => "Push passed pawns",
            Self::TradeWhenAhead => "Trade pieces when ahead",
            Self::KeepPiecesWhenBehind => "Keep pieces when behind",
        }
    }

    /// Why it holds and what to do about it.
    pub const fn lesson(self) -> &'static str {
        match self {
            Self::SeeTheirMate => {
                "Before you move, go through every check the other side will have."
            }
            Self::LookForMate => {
                "Checks leave few answers. Look at all of them before anything else."
            }
            Self::LeaveNothingHanging => {
                "Before you let go of a piece, ask what can be taken after the move."
            }
            Self::TakeWhatIsFree => "After every move of the other side, ask what it left behind.",
            Self::SeeTheDoubleAttack => {
                "Look for squares from which one piece would attack two of yours."
            }
            Self::LookForTheDoubleAttack => {
                "One move can save only one piece. Look for moves that attack two."
            }
            Self::KeepThePawnsByTheKing => {
                "Pawns never move back. Each step in front of the king leaves holes."
            }
            Self::BringTheKingToSafety => {
                "A king in the middle is in the way and in danger. Castle before the files open."
            }
            Self::KeepTheQueenHome => {
                "An early queen gets chased, and the other side develops while it runs."
            }
            Self::MoveEachPieceOnce => {
                "In the opening, bring out a new piece with each move. Attack when all are there."
            }
            Self::DevelopBeforePawns => {
                "Moves with the side pawns bring nothing into play. Knights and bishops come first."
            }
            Self::TakeTheCentre => {
                "Pieces reach everything from the middle. Pawns on d4, e4, d5 and e5 win it."
            }
            Self::KnightsToTheMiddle => {
                "A knight at the edge reaches half as many squares as one in the middle."
            }
            Self::RooksToOpenFiles => "A rook behind its own pawns does nothing. Give it a file.",
            Self::UseTheKing => {
                "With few pieces left the king is strong. Walk it to the middle or to the pawns."
            }
            Self::PushPassedPawns => {
                "Each step makes a passed pawn more dangerous and ties down a piece."
            }
            Self::TradeWhenAhead => {
                "With more pieces, every trade makes the rest count more. Keep the pawns."
            }
            Self::KeepPiecesWhenBehind => {
                "With fewer pieces, trades help the other side. Keep the game full of threats."
            }
        }
    }
}

/// A principle that a move broke: how, and the squares that show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breach {
    pub principle: Principle,
    pub text: String,
    pub squares: Vec<Square>,
}

/// What an engine knows about a weak move.
#[derive(Clone, Copy, Debug, Default)]
pub struct Judgement {
    /// What it would have played.
    pub better: Option<Move>,
    /// What it answers.
    pub answer: Option<Move>,
    /// Whether mate can be forced against the move, and could not before.
    pub allows_mate: bool,
    /// Whether a mate was there and is gone.
    pub misses_mate: bool,
}

/// The most important principle that a weak move broke, or nothing when none explains it.
pub fn broken<'a>(step: &'a Step, known: Judgement) -> Option<Breach> {
    if step.before.game().is_some() {
        return None;
    }
    let case = Case {
        step,
        known,
        side: step.side(),
        piece: step.piece(),
        better: known
            .better
            .filter(|better| *better != step.played)
            .map(|better| Step::new(&step.before, better, None)),
    };
    // What decides the game at once comes first, then the opening, then the rest.
    let checks: [fn(&Case<'a>) -> Option<Breach>; 18] = [
        Case::their_mate,
        Case::missed_mate,
        Case::hanging,
        Case::left_untaken,
        Case::their_double_attack,
        Case::missed_double_attack,
        Case::pawns_by_the_king,
        Case::unsafe_king,
        Case::early_queen,
        Case::moved_again,
        Case::side_pawn,
        Case::knight_at_the_edge,
        Case::centre,
        Case::rook_without_a_file,
        Case::idle_king,
        Case::waiting_pawn,
        Case::no_trade,
        Case::wrong_trade,
    ];
    checks.iter().find_map(|check| check(&case))
}

struct Case<'a> {
    step: &'a Step,
    known: Judgement,
    side: Color,
    piece: Piece,
    /// The better move, played instead.
    better: Option<Step>,
}

impl Case<'_> {
    fn answer(&self) -> Option<(Step, String)> {
        let answer = Step::new(&self.step.after, self.known.answer?, None);
        let san = answer.san();
        Some((answer, san))
    }

    fn their_mate(&self) -> Option<Breach> {
        let after = &self.step.after;
        let king = after.king_square(self.side);
        if let Some(mate) = mate_in_one(after) {
            let san = uci_to_san(after, &mate.to_uci());
            let text = format!("This allows {san}.");
            return breach(Principle::SeeTheirMate, text, [mate.to, king]);
        }
        let (answer, san) = self.answer().filter(|_| self.known.allows_mate)?;
        let text = format!("{san} leads to mate by force.");
        breach(Principle::SeeTheirMate, text, [answer.played.to, king])
    }

    fn missed_mate(&self) -> Option<Breach> {
        let better = self.better.as_ref()?;
        let at_once = better.after.clone().is_checkmate();
        if !at_once && !(self.known.misses_mate && better.after.in_check()) {
            return None;
        }
        let san = better.san();
        let text = if at_once {
            format!("{san} was there.")
        } else {
            format!("{san} leads to mate by force.")
        };
        let king = better.after.king_square(self.side.opponent());
        breach(Principle::LookForMate, text, [better.played.to, king])
    }

    /// Something can be taken after the move, and the answer takes it.
    fn hanging(&self) -> Option<Breach> {
        let (step, after) = (self.step, &self.step.after);
        let answer = self.known.answer?;
        // What the move itself won pays for part of it.
        let won = value_on(&step.before, step.played.to);
        let loss = gains(after)
            .into_iter()
            .find(|gain| gain.by.to == answer.to && answer.is_capture())
            .filter(|gain| gain.worth - won >= 2 * PAWN)?;
        let square = loss.by.to;
        let san = uci_to_san(after, &answer.to_uci());
        let was_attacked = in_danger(&step.before)
            .iter()
            .any(|gain| gain.by.to == square);
        let what = named(after, square);
        let text = if square == step.played.to {
            format!("{san} takes {what}, and it costs more than it gives.")
        } else if was_attacked {
            format!(
                "{} was attacked, and the move does nothing about it.",
                explain::capital(&what)
            )
        } else {
            format!("The move lets go of {what}.")
        };
        let squares = [square, answer.from];
        breach(Principle::LeaveNothingHanging, text, squares)
    }

    fn left_untaken(&self) -> Option<Breach> {
        let better = self.better.as_ref()?;
        let free = gains(&self.step.before)
            .into_iter()
            .find(|gain| gain.by.to == better.played.to && better.played.is_capture())
            .filter(|gain| gain.worth >= 2 * PAWN)?;
        if self.step.played.to == free.by.to {
            return None;
        }
        let text = format!(
            "{} wins {}.",
            better.san(),
            named(&self.step.before, free.by.to)
        );
        let squares = [free.by.to, better.played.from];
        breach(Principle::TakeWhatIsFree, text, squares)
    }

    fn their_double_attack(&self) -> Option<Breach> {
        let (answer, san) = self.answer()?;
        let targets = answer.forked();
        // The move has to be what made it possible.
        let old = crate::exchange::passed(&self.step.before)
            .and_then(|next| explain::find(&next, &answer.played.to_uci()).map(|mv| (next, mv)))
            .is_some_and(|(next, mv)| Step::new(&next, mv, None).forked() == targets);
        if targets.len() < 2 || old {
            return None;
        }
        let names = explain::listed(
            &targets
                .iter()
                .map(|square| named(&answer.after, *square))
                .collect::<Vec<_>>(),
        );
        let text = format!("{san} attacks {names}.");
        let squares: Vec<Square> = std::iter::once(answer.played.to).chain(targets).collect();
        breach(Principle::SeeTheDoubleAttack, text, squares)
    }

    fn missed_double_attack(&self) -> Option<Breach> {
        let better = self.better.as_ref()?;
        let targets = better.forked();
        if targets.len() < 2 {
            return None;
        }
        let names = explain::listed(
            &targets
                .iter()
                .map(|square| named(&better.after, *square))
                .collect::<Vec<_>>(),
        );
        let text = format!("{} attacks {names}.", better.san());
        let squares: Vec<Square> = std::iter::once(better.played.to).chain(targets).collect();
        breach(Principle::LookForTheDoubleAttack, text, squares)
    }

    fn pawns_by_the_king(&self) -> Option<Breach> {
        let (before, played) = (&self.step.before, self.step.played);
        let king = before.king_square(self.side);
        if self.piece != Piece::Pawn
            || played.is_capture()
            || is_ending(before)
            || own_rank(king, self.side) > 1
        {
            return None;
        }
        let castled = king.file() >= 6 || king.file() <= 2;
        let beside = played.from.file().abs_diff(king.file()) <= 1;
        let early = before.fullmove_number <= 12;
        let in_front = own_rank(played.from, self.side) <= 2;
        if castled && beside && in_front {
            let text = format!("The king on {king} loses cover.");
            return breach(Principle::KeepThePawnsByTheKing, text, [king, played.from]);
        }
        if !castled && early && played.from.file() == 5 && own_rank(played.from, self.side) == 1 {
            let text = "The f-pawn opens the way to the king, which has not castled.";
            return breach(Principle::KeepThePawnsByTheKing, text, [king, played.from]);
        }
        None
    }

    fn unsafe_king(&self) -> Option<Breach> {
        let before = &self.step.before;
        let king = before.king_square(self.side);
        if !may_castle(before, self.side) || is_ending(before) || self.step.played.is_castling() {
            return None;
        }
        let text = if self.piece == Piece::King && !before.in_check() {
            "After this the king can never castle.".to_owned()
        } else if self.better.as_ref()?.played.is_castling() {
            format!("The king is still on {king}, and castling was possible.")
        } else {
            return None;
        };
        breach(Principle::BringTheKingToSafety, text, [king])
    }

    /// Knights and bishops that have not moved yet.
    fn at_home(&self) -> Vec<Square> {
        let rank = if self.side == Color::White { 0 } else { 7 };
        [
            (1, Piece::Knight),
            (2, Piece::Bishop),
            (5, Piece::Bishop),
            (6, Piece::Knight),
        ]
        .into_iter()
        .map(|(file, piece)| (Square::from_file_rank(file, rank), piece))
        .filter(|(square, piece)| {
            self.step.before.piece_of_color_on(*square, self.side) == Some(*piece)
        })
        .map(|(square, _)| square)
        .collect()
    }

    /// The pieces still at home, when the opening is not over and the better move would have
    /// brought something into play.
    fn undeveloped(&self, least: usize) -> Option<Vec<Square>> {
        let early = self.step.before.fullmove_number <= 12 && !self.step.before.in_check();
        let home = self.at_home();
        let better = self.better.as_ref()?;
        let develops = home.contains(&better.played.from) || better.played.is_castling();
        (early && home.len() >= least && develops).then_some(home)
    }

    fn early_queen(&self) -> Option<Breach> {
        let home = self.at_home();
        let quiet = !self.step.played.is_capture() && self.step.before.fullmove_number <= 10;
        if self.piece != Piece::Queen || home.len() < 3 || !quiet || self.step.before.in_check() {
            return None;
        }
        let text = format!("{} are still at home.", counted(home.len()));
        breach(Principle::KeepTheQueenHome, text, home)
    }

    fn moved_again(&self) -> Option<Breach> {
        let home = self.undeveloped(2)?;
        let from = self.step.played.from;
        let minor = matches!(self.piece, Piece::Knight | Piece::Bishop);
        if !minor || home.contains(&from) || self.step.played.is_capture() {
            return None;
        }
        let text = format!(
            "The {} moves again while {} are still at home.",
            explain::name(self.piece),
            counted(home.len()).to_lowercase()
        );
        breach(Principle::MoveEachPieceOnce, text, home)
    }

    fn side_pawn(&self) -> Option<Breach> {
        let home = self.undeveloped(2)?;
        let played = self.step.played;
        let side_file = matches!(played.from.file(), 0 | 1 | 6 | 7);
        if self.piece != Piece::Pawn || !side_file || played.is_capture() {
            return None;
        }
        let text = format!("{} are still at home.", counted(home.len()));
        breach(Principle::DevelopBeforePawns, text, home)
    }

    fn knight_at_the_edge(&self) -> Option<Breach> {
        let to = self.step.played.to;
        let edge = matches!(to.file(), 0 | 7) || matches!(to.rank(), 0 | 7);
        if self.piece != Piece::Knight || !edge || self.step.played.is_capture() {
            return None;
        }
        let reach = types::board::attack_tables::knight_attacks(to.index()).count_ones();
        let text = format!("From {to} the knight reaches only {reach} squares.");
        breach(Principle::KnightsToTheMiddle, text, [to])
    }

    fn centre(&self) -> Option<Breach> {
        let better = self.better.as_ref()?;
        let to = better.played.to;
        let centre = matches!(to, Square::D4 | Square::E4 | Square::D5 | Square::E5);
        let played = self.step.played.to;
        let has_it = self.piece == Piece::Pawn && from_centre(played) == 0;
        if self.step.before.fullmove_number > 12
            || !centre
            || has_it
            || better.piece() != Piece::Pawn
        {
            return None;
        }
        let text = format!("{} takes a share of the centre.", better.san());
        breach(Principle::TakeTheCentre, text, [to])
    }

    fn rook_without_a_file(&self) -> Option<Breach> {
        let better = self.better.as_ref()?;
        let to = better.played.to;
        let file = 0x0101_0101_0101_0101_u64 << to.file();
        let pawns = better.after.piece_bb(Piece::Pawn, Color::White)
            | better.after.piece_bb(Piece::Pawn, Color::Black);
        let moved = better.played.from.file() != to.file();
        if better.piece() != Piece::Rook || !moved || pawns & file != 0 {
            return None;
        }
        let text = format!("{} takes the open {}-file.", better.san(), to.file_char());
        breach(Principle::RooksToOpenFiles, text, [better.played.from, to])
    }

    fn idle_king(&self) -> Option<Breach> {
        let better = self.better.as_ref()?;
        let (from, to) = (better.played.from, better.played.to);
        let nearer = from_centre(to) < from_centre(from);
        if !is_ending(&self.step.before)
            || better.piece() != Piece::King
            || self.step.before.in_check()
            || !nearer
        {
            return None;
        }
        let text = format!("{} brings the king closer.", better.san());
        breach(Principle::UseTheKing, text, [from, to])
    }

    fn waiting_pawn(&self) -> Option<Breach> {
        let better = self.better.as_ref()?;
        let (from, to) = (better.played.from, better.played.to);
        if better.piece() != Piece::Pawn || !is_passed(&self.step.before, from, self.side) {
            return None;
        }
        let text = format!(
            "The pawn on {from} has a free way, and {} uses it.",
            better.san()
        );
        breach(Principle::PushPassedPawns, text, [from, to])
    }

    /// How much more the side has than the other one.
    fn lead(&self) -> i32 {
        let all = |side| {
            [
                Piece::Pawn,
                Piece::Knight,
                Piece::Bishop,
                Piece::Rook,
                Piece::Queen,
            ]
            .into_iter()
            .map(|piece| self.step.before.piece_count(piece, side) as i32 * value(piece))
            .sum::<i32>()
        };
        all(self.side) - all(self.side.opponent())
    }

    fn no_trade(&self) -> Option<Breach> {
        let better = self.better.as_ref()?;
        let taken = trades(better)?;
        if self.lead() < 250 || trades(self.step).is_some() {
            return None;
        }
        let text = format!(
            "You are ahead, and {} trades {}s.",
            better.san(),
            explain::name(taken)
        );
        breach(Principle::TradeWhenAhead, text, [better.played.to])
    }

    fn wrong_trade(&self) -> Option<Breach> {
        let taken = trades(self.step)?;
        if self.lead() > -250 || self.step.takes_back() {
            return None;
        }
        let text = format!("You are behind, and this trades {}s.", explain::name(taken));
        breach(Principle::KeepPiecesWhenBehind, text, [self.step.played.to])
    }
}

/// The piece that is traded by a move that takes one of about the same worth.
fn trades(step: &Step) -> Option<Piece> {
    let (taken, side) = step.before.piece_on(step.played.to)?;
    let even = (value(taken) - value(step.piece())).abs() <= 50;
    let answered = !attackers(&step.after, step.played.to, side).is_empty();
    (taken != Piece::Pawn && even && answered).then_some(taken)
}

fn counted(pieces: usize) -> &'static str {
    match pieces {
        2 => "Two pieces",
        3 => "Three pieces",
        _ => "All four knights and bishops",
    }
}

fn breach(
    principle: Principle,
    text: impl Into<String>,
    squares: impl Into<Vec<Square>>,
) -> Option<Breach> {
    Some(Breach {
        principle,
        text: text.into(),
        squares: squares.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opening::START_FEN;

    /// The principle that the last of `moves` broke, and how.
    fn told(fen: &str, moves: &str, better: &str, answer: &str) -> Option<(Principle, String)> {
        let moves: Vec<String> = moves.split_whitespace().map(str::to_owned).collect();
        let step = Step::last_of(fen, &moves).expect("legal moves");
        let known = Judgement {
            better: explain::find(&step.before, better),
            answer: explain::find(&step.after, answer),
            ..Judgement::default()
        };
        broken(&step, known).map(|breach| {
            assert!(!breach.squares.is_empty());
            (breach.principle, breach.text)
        })
    }

    #[test]
    fn what_decides_at_once_comes_first() {
        for (moves, better, answer, principle, text) in [
            (
                "f2f3 e7e5 g2g4",
                "g1h3",
                "d8h4",
                Principle::SeeTheirMate,
                "This allows Qh4#.",
            ),
            (
                "f2f3 e7e5 g2g4 b8c6",
                "d8h4",
                "g1h3",
                Principle::LookForMate,
                "Qh4# was there.",
            ),
            (
                "e2e4 e7e5 g1f3 b8c6 f3e5",
                "f1b5",
                "c6e5",
                Principle::LeaveNothingHanging,
                "Nxe5 takes the knight on e5, and it costs more than it gives.",
            ),
            (
                "e2e4 e7e5 d1h5 g7g6 a2a3",
                "h5f3",
                "g6h5",
                Principle::LeaveNothingHanging,
                "The queen on h5 was attacked, and the move does nothing about it.",
            ),
            (
                "e2e4 e7e5 d1h5 g7g6 h5f3 a7a6 a2a3 d8g5 h2h3",
                "d2d4",
                "b8c6",
                Principle::TakeTheCentre,
                "d4 takes a share of the centre.",
            ),
        ] {
            let found = told(START_FEN, moves, better, answer);
            assert_eq!(found, Some((principle, text.to_owned())), "{moves}");
        }
    }

    #[test]
    fn openings_have_their_own_principles() {
        for (moves, better, principle) in [
            ("e2e4 e7e5 d1h5", "g1f3", Principle::KeepTheQueenHome),
            (
                "e2e4 e7e5 g1f3 b8c6 f1c4 h7h6",
                "g8f6",
                Principle::DevelopBeforePawns,
            ),
            (
                "e2e4 e7e5 g1f3 b8c6 f1c4 g8f6 f3g1",
                "b1c3",
                Principle::MoveEachPieceOnce,
            ),
            (
                "e2e4 e7e5 g1f3 b8c6 f1c4 f8c5 e1e2",
                "e1g1",
                Principle::BringTheKingToSafety,
            ),
            ("e2e4 e7e5 g1h3", "g1f3", Principle::KnightsToTheMiddle),
            (
                "e2e4 e7e5 g1f3 f7f6",
                "b8c6",
                Principle::KeepThePawnsByTheKing,
            ),
        ] {
            let found = told(START_FEN, moves, better, "").map(|found| found.0);
            assert_eq!(found, Some(principle), "{moves}");
        }
    }

    #[test]
    fn later_parts_of_the_game_have_theirs() {
        for (fen, played, better, answer, principle) in [
            (
                "4k3/8/8/8/8/3P4/8/4K3 w - - 0 40",
                "d3d4",
                "e1e2",
                "e8e7",
                Principle::UseTheKing,
            ),
            (
                "4k3/8/8/3P4/8/8/8/4K3 w - - 0 40",
                "e1d1",
                "d5d6",
                "e8e7",
                Principle::PushPassedPawns,
            ),
            (
                "r3k2r/ppp2ppp/8/8/4N3/8/PPP2PPP/R3K2R b - - 0 15",
                "h7h6",
                "a8d8",
                "e4c5",
                Principle::RooksToOpenFiles,
            ),
            (
                "3r2k1/5ppp/8/8/8/5N2/5PPP/3R2K1 w - - 0 30",
                "f3e5",
                "d1d8",
                "d8d1",
                Principle::SeeTheirMate,
            ),
            (
                "1r1q2k1/5ppp/8/8/8/5N2/5PPP/1R1Q1RK1 w - - 0 30",
                "g1h1",
                "d1d8",
                "b8b1",
                Principle::TradeWhenAhead,
            ),
        ] {
            let found = told(fen, played, better, answer).map(|found| found.0);
            assert_eq!(found, Some(principle), "{fen}");
        }
    }

    #[test]
    fn a_fork_is_named_on_both_sides() {
        let fen = "r3k3/8/8/3N4/8/8/8/4K3 w - - 0 1";
        let missed = told(fen, "e1e2", "d5c7", "a8a2");
        assert_eq!(
            missed,
            Some((
                Principle::LookForTheDoubleAttack,
                "Nc7+ attacks the king on e8 and the rook on a8.".to_owned()
            ))
        );
        let fen = "r7/4k3/8/3N4/8/8/8/4K3 b - - 0 1";
        let allowed = told(fen, "e7e8", "e7d6", "d5c7");
        assert_eq!(allowed.map(|it| it.0), Some(Principle::SeeTheDoubleAttack));
    }

    #[test]
    fn nothing_is_made_up() {
        assert_eq!(told(START_FEN, "e2e4", "d2d4", "e7e5"), None);
        // A quiet move in a quiet position, where nothing explains the difference.
        let fen = "2r2rk1/1p3pp1/p2p1n1p/4p3/4P3/P1N1BP2/1PP3PP/2R2RK1 w - - 0 20";
        assert_eq!(told(fen, "c1d1", "f1d1", "f8d8"), None);
    }

    #[test]
    fn every_principle_has_its_own_words() {
        let mut titles: Vec<_> = Principle::ALL.iter().map(|it| it.title()).collect();
        titles.sort_unstable();
        titles.dedup();
        assert_eq!(titles.len(), Principle::ALL.len());
        for principle in Principle::ALL {
            assert!(principle.lesson().ends_with('.'));
            assert!(principle.title().len() <= 34, "{}", principle.title());
        }
    }
}
