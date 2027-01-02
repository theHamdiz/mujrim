//! Hands out moves one at a time, most promising first, generating as late as
//! possible because most nodes end after a few moves.

use position::{Kind, List, Move, MoveList, NOISY, Position, QUIET};

use crate::history::{History, QuietOrder, Step};
use crate::tuning as t;

/// Rough values for exchanges, in centipawns.
pub const VALUES: [i32; 6] = [100, 330, 350, 530, 1000, 0];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Remembered,
    PrepareNoisy,
    /// Captures that do not lose material.
    Noisy,
    PrepareQuiet,
    Quiet,
    LosingNoisy,
    Done,
}

pub struct Picker {
    pub stage: Stage,
    remembered: Move,
    moves: MoveList,
    ranks: Ranks,
    losing: List<Move, 64>,
    losing_next: usize,
    /// How much a capture must win to come early.
    threshold: i32,
    skip_quiets: bool,
    /// Distance from the root.
    ply: usize,
    /// Squares from which each kind of piece gives check, once quiet moves came up.
    checks: Option<[u64; 6]>,
}

impl Picker {
    /// `remembered` must be legal or none.
    #[inline(always)]
    pub fn new(remembered: Move, ply: usize) -> Self {
        Self {
            stage: Stage::Remembered,
            remembered,
            moves: MoveList::new(),
            ranks: Ranks::new(),
            losing: List::new(),
            losing_next: 0,
            threshold: 0,
            skip_quiets: false,
            ply,
            checks: None,
        }
    }

    /// Only captures and queen promotions that win at least `threshold`.
    #[inline(always)]
    pub fn winning_captures(remembered: Move, ply: usize, threshold: i32) -> Self {
        Self {
            threshold,
            skip_quiets: true,
            ..Self::new(remembered, ply)
        }
    }

    /// Whether a quiet move attacks the king with the piece that moves.
    pub fn gives_check(&mut self, position: &Position, mv: Move) -> bool {
        let squares = self.checks.get_or_insert_with(|| checks(position));
        position
            .piece_on(mv.from())
            .is_some_and(|piece| squares[piece.kind().index()] & mv.to().bit() != 0)
    }

    pub fn skip_quiets(&mut self) {
        self.skip_quiets = true;
    }

    #[inline]
    pub fn next(
        &mut self,
        position: &Position,
        history: &History,
        steps: &[Step; 4],
    ) -> Option<Move> {
        loop {
            match self.stage {
                Stage::Remembered => {
                    self.stage = Stage::PrepareNoisy;
                    if self.remembered.is_some() {
                        return Some(self.remembered);
                    }
                }
                Stage::PrepareNoisy => {
                    position.generate::<NOISY>(&mut self.moves);
                    for &mv in self.moves.iter() {
                        let captured = position.captured(mv).map_or(0, |kind| VALUES[kind.index()]);
                        let promoted = if mv.promotion() == Some(Kind::Queen) {
                            1000
                        } else {
                            0
                        };
                        self.ranks.push(
                            16 * (captured + promoted)
                                + history.noisy(position, mv) * t::order_noisy() / 1024,
                        );
                    }
                    self.stage = Stage::Noisy;
                }
                Stage::Noisy => {
                    let Some(mv) = self.best() else {
                        self.stage = if self.skip_quiets {
                            Stage::LosingNoisy
                        } else {
                            Stage::PrepareQuiet
                        };
                        continue;
                    };
                    // A capture that has served well may lose a little.
                    let threshold = self.threshold - history.noisy(position, mv).max(0) / 128;
                    if position.exchange_gains(mv, threshold, &VALUES) {
                        return Some(mv);
                    }
                    self.losing.push(mv);
                }
                Stage::PrepareQuiet => {
                    self.moves.clear();
                    self.ranks.clear();
                    position.generate::<QUIET>(&mut self.moves);
                    let order = history.quiet_order(position, steps, self.ply);
                    let checks = *self.checks.get_or_insert_with(|| checks(position));
                    let lures = lures(position);
                    for &mv in self.moves.iter() {
                        let kind = position.piece_on(mv.from()).map_or(5, |p| p.kind().index());
                        let check = checks[kind] & mv.to().bit() != 0
                            && position.exchange_gains(mv, -75, &VALUES);
                        self.ranks.push(
                            quiet_score(position, &order, mv)
                                + i32::from(check) * t::order_check()
                                + i32::from(lures[kind] & mv.to().bit() != 0) * t::order_lure(),
                        );
                    }
                    self.stage = Stage::Quiet;
                }
                Stage::Quiet => {
                    if !self.skip_quiets
                        && let Some(mv) = self.best()
                    {
                        return Some(mv);
                    }
                    self.stage = Stage::LosingNoisy;
                }
                Stage::LosingNoisy => {
                    if let Some(&mv) = self.losing.get(self.losing_next) {
                        self.losing_next += 1;
                        return Some(mv);
                    }
                    self.stage = Stage::Done;
                }
                Stage::Done => return None,
            }
        }
    }

    /// Takes the highest scored move that is left, skipping the remembered one.
    #[inline]
    fn best(&mut self) -> Option<Move> {
        loop {
            let mv = *self.moves.get(self.ranks.take_first()?)?;
            if mv != self.remembered {
                return Some(mv);
            }
        }
    }
}

/// The scores of a list of moves, each with the number of its move in the low
/// byte. The best one is then a plain maximum, which vectors find quickly.
struct Ranks(List<i32, 256>);

impl Ranks {
    const TAKEN: i32 = i32::MIN;

    #[inline(always)]
    fn new() -> Self {
        Self(List::new())
    }

    #[inline(always)]
    fn clear(&mut self) {
        self.0.clear();
    }

    #[inline(always)]
    fn push(&mut self, score: i32) {
        debug_assert!(score.abs() < 1 << 23);
        // Among equals the move generated first wins.
        self.0.push((score << 8) | (255 - self.0.len() as i32));
    }

    /// The number of the move with the highest score. It is not found again.
    #[inline]
    fn take_first(&mut self) -> Option<usize> {
        let best = self
            .0
            .iter()
            .fold(Self::TAKEN, |best, &rank| best.max(rank));
        let number = (255 - (best & 255)) as usize;
        if best == Self::TAKEN {
            return None;
        }
        *self.0.get_mut(number)? = Self::TAKEN;
        Some(number)
    }
}

/// Squares from which each kind of piece attacks the opponent's king.
fn checks(position: &Position) -> [u64; 6] {
    let king = position.king(!position.side());
    let diagonal = position::bishop(king, position.occupied());
    let straight = position::rook(king, position.occupied());
    [
        position::pawn(!position.side(), king),
        position::knight(king),
        diagonal,
        straight,
        diagonal | straight,
        0,
    ]
}

/// Safe squares from which each kind of piece attacks something worth more.
fn lures(position: &Position) -> [u64; 6] {
    let other = !position.side();
    let occupied = position.occupied();
    let around = |targets: u64, attacks: &dyn Fn(position::Square) -> u64| {
        let mut targets = targets;
        let mut squares = 0;
        while targets != 0 {
            squares |= attacks(position::Square::new(targets.trailing_zeros() as usize));
            targets &= targets - 1;
        }
        squares & !position.threats()
    };
    let queens = position.pieces(other, Kind::Queen);
    let rooks = position.pieces(other, Kind::Rook) | queens;
    let pieces = position.color(other) & !position.kind(Kind::Pawn) & !position.kind(Kind::King);
    [
        around(pieces, &|square| position::pawn(other, square)),
        around(rooks, &position::knight),
        around(rooks, &|square| position::bishop(square, occupied)),
        around(queens, &|square| position::rook(square, occupied)),
        0,
        0,
    ]
}

#[inline(always)]
fn quiet_score(position: &Position, order: &QuietOrder, mv: Move) -> i32 {
    let mut score = order.score(mv);
    let Some(kind) = position.piece_on(mv.from()).map(|piece| piece.kind()) else {
        return score;
    };
    // Leave squares where something cheaper attacks the piece, and avoid them.
    let danger = position.threats_below(kind);
    if kind != Kind::Pawn && kind != Kind::King {
        let worth = t::order_escape() * VALUES[kind.index()];
        if danger & mv.from().bit() != 0 {
            score += worth;
        }
        if danger & mv.to().bit() != 0 {
            score -= worth;
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    const FENS: [&str; 4] = [
        position::STARTPOS,
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        "r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq - 0 1",
        "4k3/8/8/8/8/8/4r3/4K3 w - - 0 1",
    ];

    fn drain(mut picker: Picker, position: &Position) -> Vec<Move> {
        let history = History::new();
        let steps = [Step::NONE; 4];
        std::iter::from_fn(|| picker.next(position, &history, &steps)).collect()
    }

    #[test]
    fn moves_come_by_score_and_then_by_age() {
        let mut ranks = Ranks::new();
        let scores = [5, -3, 90_000, 5, -1_000_000, 0, 90_000];
        scores.into_iter().for_each(|score| ranks.push(score));
        let order: Vec<_> = std::iter::from_fn(|| ranks.take_first()).collect();
        assert_eq!(order, [2, 6, 0, 3, 5, 1, 4]);
        ranks.clear();
        assert_eq!(ranks.take_first(), None);
        (0..256).for_each(|_| ranks.push(-1));
        assert!((0..256).all(|number| ranks.take_first() == Some(number)));
    }

    #[test]
    fn every_legal_move_comes_exactly_once_whatever_is_remembered() {
        for fen in FENS {
            let position = Position::from_fen(fen).unwrap();
            let legal = position.legal_moves();
            for &remembered in legal.iter().chain([&Move::NONE]) {
                let picked = drain(Picker::new(remembered, 0), &position);
                assert_eq!(picked.len(), legal.len(), "{fen}");
                assert!(legal.iter().all(|mv| picked.contains(mv)));
                assert!(!remembered.is_some() || picked[0] == remembered);
            }
        }
    }

    #[test]
    fn lures_are_safe_squares_that_attack_something_worth_more() {
        let position = Position::from_fen("3qk3/6p1/8/8/8/8/3N4/4K3 w - - 0 1").unwrap();
        let [_, knight, bishop, rook, queen, king] = lures(&position);
        let has = |squares: u64, name: &str| {
            let file = usize::from(name.as_bytes()[0] - b'a');
            let rank = usize::from(name.as_bytes()[1] - b'1');
            squares & 1 << (8 * rank + file) != 0
        };
        assert!(has(knight, "e6") && has(knight, "c6") && !has(knight, "e4"));
        // The pawn or the queen itself guards these.
        assert!(!has(bishop, "f6") && !has(bishop, "e7") && !has(rook, "d5"));
        assert_eq!((queen, king), (0, 0));
    }

    #[test]
    fn skipping_quiets_still_offers_losing_captures() {
        let position = Position::from_fen(FENS[1]).unwrap();
        let mut picker = Picker::new(Move::NONE, 0);
        picker.skip_quiets();
        let picked = drain(picker, &position);
        let noisy = position
            .legal_moves()
            .iter()
            .filter(|mv| mv.is_noisy())
            .count();
        assert_eq!(picked.len(), noisy);
    }
}
