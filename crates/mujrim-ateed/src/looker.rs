//! Short looks at all moves of a position, for those who compare moves instead of looking for the
//! best one.

use std::sync::atomic::AtomicBool;

use position::{Color, Kind, Move, Position, Square, Squares};

use crate::search::{Finding, Limits, Report, Shared, Worker};
use crate::table::Table;

/// What a look says about the moves of a position.
#[derive(Debug, Default, Clone)]
pub struct Glance {
    pub scores: Vec<(Move, i32)>,
}

impl Glance {
    pub fn of(&self, mv: Move) -> Option<i32> {
        let found = self.scores.iter().find(|(known, _)| *known == mv);
        found.map(|&(_, score)| score)
    }

    pub fn best(&self) -> Option<i32> {
        self.scores.iter().map(|&(_, score)| score).max()
    }

    fn note(&mut self, mv: Move, score: i32) {
        match self.scores.iter_mut().find(|(known, _)| *known == mv) {
            Some(known) => known.1 = score,
            None => self.scores.push((mv, score)),
        }
    }
}

/// Keeps the latest finding for every move.
pub fn note(found: &mut Vec<Finding>, report: &Report) {
    let finding = Finding::from(report);
    match found.iter_mut().find(|known| known.mv == finding.mv) {
        Some(known) => *known = finding,
        None => found.push(finding),
    }
}

/// Has a search of its own, so that looks neither profit from the main search nor disturb what it
/// remembers.
pub struct Looker {
    worker: Worker,
    table: Table,
}

impl Looker {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            worker: Worker::new()?,
            table: Table::new(2),
        })
    }

    pub fn forget(&mut self) {
        self.table.clear();
        self.worker.forget();
    }

    fn run(
        &mut self,
        position: &Position,
        limits: &Limits,
        stop: &AtomicBool,
        follow: impl FnMut(&Report),
    ) {
        self.table.start_search();
        let shared = Shared::new(&self.table, None, stop);
        let limits = Limits {
            lines: usize::MAX,
            ..limits.clone()
        };
        self.worker
            .run(&shared, position, &[], &limits, true, follow);
    }

    /// Scores for all moves from a search of limited depth.
    pub fn look(
        &mut self,
        position: &Position,
        depth: i32,
        nodes: u64,
        stop: &AtomicBool,
    ) -> Glance {
        let limits = Limits {
            nodes,
            ..Limits::NONE.no_deeper_than(depth)
        };
        let mut found = Vec::new();
        self.run(position, &limits, stop, |report| note(&mut found, report));
        let scores = found.iter().map(|finding| (finding.mv, finding.score));
        Glance {
            scores: scores.collect(),
        }
    }

    /// What one search says at several depths, the lowest first. Nothing that was seen before
    /// counts, so the same position always looks the same.
    pub fn look_at<const LOOKS: usize>(
        &mut self,
        position: &Position,
        depths: [i32; LOOKS],
        limits: &Limits,
        stop: &AtomicBool,
    ) -> [Glance; LOOKS] {
        self.forget();
        let deepest = depths.iter().copied().max().unwrap_or(1);
        let limits = limits.clone().no_deeper_than(deepest);
        let mut looks = [(); LOOKS].map(|()| Glance::default());
        self.run(position, &limits, stop, |report| {
            if let Some(&mv) = report.line.first() {
                for (look, _) in looks
                    .iter_mut()
                    .zip(depths)
                    .filter(|(_, depth)| report.depth <= *depth)
                {
                    look.note(mv, report.score);
                }
            }
        });
        looks
    }

    /// What the last look cost.
    pub fn nodes(&self) -> u64 {
        self.worker.nodes()
    }
}

/// Steps a king needs between two squares.
pub fn distance(one: Square, other: Square) -> i32 {
    let files = one.file().abs_diff(other.file());
    files.max(one.rank().abs_diff(other.rank())) as i32
}

/// Attacks on the squares around the enemy king, heavier for heavy pieces.
pub fn pressure(position: &Position, us: Color) -> i32 {
    let king = position.king(!us);
    let zone = position::king(king) | king.bit();
    let ours = position.color(us) & !position.pieces(us, Kind::King);
    Squares(ours)
        .map(|square| {
            let hits = (position.attacks_from(square) & zone).count_ones() as i32;
            let weight = match position.piece_on(square).map(|piece| piece.kind()) {
                Some(Kind::Queen) => 3,
                Some(Kind::Rook | Kind::Knight | Kind::Bishop) => 2,
                _ => 1,
            };
            hits * weight
        })
        .sum()
}
