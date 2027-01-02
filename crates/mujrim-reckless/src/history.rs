//! What earlier parts of the search learned about moves and evaluations.

use adapter::memory::{Zeroable, ZeroedBox};
use position::{Color, Kind, Move, Piece, Position};

use crate::tuning as t;

/// Move scores stay within this distance of zero.
pub const LIMIT: i32 = 16_384;
const NEAR_ROOT: usize = 4;
const PAWN_BUCKETS: usize = 1024;
const CORRECTION_BUCKETS: usize = 16_384;
const CORRECTION_LIMIT: i32 = 1024;

/// Moves towards `bonus`, by less the closer the value already is to the limit.
fn learn<const LIMIT: i32>(value: &mut i16, bonus: i32) {
    let bonus = bonus.clamp(-LIMIT, LIMIT);
    let old = i32::from(*value);
    *value = (old + bonus - old * bonus.abs() / LIMIT) as i16;
}

type PieceTo<T> = [[T; 64]; 12];

/// A piece and where it went, naming the table that follows such a move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step(u16);

impl Step {
    /// A passed turn or no earlier move. It shares the table of an impossible
    /// step, a white pawn on a1.
    pub const NONE: Self = Self(0);

    pub fn new(position: &Position, mv: Move) -> Self {
        let piece = position.piece_on(mv.from()).unwrap_or(Piece::WhitePawn);
        Self((piece.index() * 64 + mv.to().index()) as u16)
    }

    const fn index(self) -> usize {
        self.0 as usize % 768
    }
}

pub struct History {
    /// By side, whether origin and destination are attacked, and the move.
    quiet: [[[[i16; 4096]; 2]; 2]; 2],
    /// By moving piece, destination, whether it is attacked, and captured kind.
    noisy: PieceTo<[[i16; 6]; 2]>,
    /// By an earlier step, then the current one.
    following: [[i16; 768]; 768],
    /// By pawn structure, then piece and destination.
    pawns: [[i16; 768]; PAWN_BUCKETS],
    /// By distance from the root, for this search only.
    near_root: [[i16; 4096]; NEAR_ROOT],
    corrections: [Corrections; 2],
    following_correction: [[i16; 768]; 768],
}

/// How far the static evaluation was off, by features of the position.
struct Corrections {
    pawns: [i16; CORRECTION_BUCKETS],
    pieces: [[i16; CORRECTION_BUCKETS]; 2],
}

/// How many plies back a move influences the choice of the current one.
pub const FOLLOWS: [usize; 4] = [1, 2, 4, 6];
// SAFETY: its fields are numbers.
unsafe impl Zeroable for History {}

/// The rows of the tables that rate the quiet moves of one position.
pub struct QuietOrder<'a> {
    position: &'a Position,
    /// By whether origin and destination are attacked.
    quiet: &'a [[[i16; 4096]; 2]; 2],
    pawns: &'a [i16; 768],
    following: [&'a [i16; 768]; 4],
    near_root: Option<&'a [i16; 4096]>,
    weights: [i32; 4],
    root_weight: i32,
}

impl QuietOrder<'_> {
    #[inline(always)]
    pub fn score(&self, mv: Move) -> i32 {
        let [_, from, to, squares] = History::quiet_slot(self.position, mv);
        let step = Step::new(self.position, mv).index();
        let mut score = i32::from(self.quiet[from][to][squares]) * t::order_quiet();
        score += i32::from(self.pawns[step]) * t::order_pawns();
        for (row, weight) in self.following.iter().zip(self.weights) {
            score += i32::from(row[step]) * weight;
        }
        if let Some(near) = self.near_root {
            score += i32::from(near[squares]) * self.root_weight;
        }
        score / 256
    }
}

impl History {
    pub fn new() -> ZeroedBox<Self> {
        ZeroedBox::new()
    }

    fn quiet_slot(position: &Position, mv: Move) -> [usize; 4] {
        let threats = position.threats();
        let attacked = |bit: u64| usize::from(threats & bit != 0);
        [
            position.side().index(),
            attacked(mv.from().bit()),
            attacked(mv.to().bit()),
            mv.from_to(),
        ]
    }

    /// Prepares the ordering of quiet moves.
    #[inline]
    pub fn quiet_order<'a>(
        &'a self,
        position: &'a Position,
        steps: &[Step; 4],
        ply: usize,
    ) -> QuietOrder<'a> {
        QuietOrder {
            position,
            quiet: &self.quiet[position.side().index()],
            pawns: &self.pawns[position.pawn_key() as usize % PAWN_BUCKETS],
            following: steps.map(|step| &self.following[step.index()]),
            near_root: self.near_root.get(ply),
            weights: [
                t::order_last(),
                t::order_own(),
                t::order_fourth(),
                t::order_sixth(),
            ],
            root_weight: t::order_root() / (1 + ply as i32),
        }
    }

    /// Starts a new search from another root.
    pub fn forget_root(&mut self) {
        self.near_root.as_flattened_mut().fill(0);
    }

    /// Lets what was learned about quiet moves weigh less, in 1024ths.
    pub fn fade(&mut self, share: i32) {
        let quiet = self.quiet.as_flattened_mut().as_flattened_mut();
        for value in quiet.as_flattened_mut() {
            *value = (i32::from(*value) * (1024 - share) / 1024) as i16;
        }
    }

    /// Learns about an earlier quiet move of `side`, which was made while the
    /// opponent `attacked` these squares.
    pub fn learn_simple(&mut self, side: Color, mv: Move, attacked: u64, bonus: i32) {
        let slot = |bit: u64| usize::from(attacked & bit != 0);
        let table = &mut self.quiet[side.index()];
        let table = &mut table[slot(mv.from().bit())][slot(mv.to().bit())];
        learn::<LIMIT>(&mut table[mv.from_to()], bonus);
    }

    /// Judges how promising a quiet move is, for pruning and reductions.
    #[inline]
    pub fn quiet_merit(&self, position: &Position, mv: Move, steps: &[Step; 4]) -> i32 {
        let [side, from, to, squares] = Self::quiet_slot(position, mv);
        let step = Step::new(position, mv).index();
        i32::from(self.quiet[side][from][to][squares])
            + i32::from(self.following[steps[0].index()][step])
            + i32::from(self.following[steps[1].index()][step])
    }

    fn noisy_slot(position: &Position, mv: Move) -> [usize; 4] {
        let piece = position.piece_on(mv.from()).unwrap_or(Piece::WhitePawn);
        // A king is never captured, so its slot serves promotions.
        let captured = position.captured(mv).unwrap_or(Kind::King);
        let attacked = position.threats() & mv.to().bit() != 0;
        [
            piece.index(),
            mv.to().index(),
            usize::from(attacked),
            captured.index(),
        ]
    }

    #[inline]
    pub fn noisy(&self, position: &Position, mv: Move) -> i32 {
        let [piece, to, attacked, captured] = Self::noisy_slot(position, mv);
        i32::from(self.noisy[piece][to][attacked][captured])
    }

    pub fn learn_noisy(&mut self, position: &Position, mv: Move, bonus: i32) {
        let [piece, to, attacked, captured] = Self::noisy_slot(position, mv);
        learn::<LIMIT>(&mut self.noisy[piece][to][attacked][captured], bonus);
    }

    pub fn learn_quiet(
        &mut self,
        position: &Position,
        mv: Move,
        steps: &[Step; 4],
        ply: usize,
        bonus: i32,
    ) {
        let [side, from, to, squares] = Self::quiet_slot(position, mv);
        if let Some(near) = self.near_root.get_mut(ply) {
            learn::<LIMIT>(&mut near[squares], bonus);
        }
        learn::<LIMIT>(&mut self.quiet[side][from][to][squares], bonus);
        let step = Step::new(position, mv);
        let pawns = position.pawn_key() as usize % PAWN_BUCKETS;
        learn::<LIMIT>(&mut self.pawns[pawns][step.index()], bonus);
        self.learn_following(step, steps, bonus);
    }

    pub fn learn_following(&mut self, step: Step, steps: &[Step; 4], bonus: i32) {
        for earlier in steps {
            if *earlier != Step::NONE {
                learn::<LIMIT>(&mut self.following[earlier.index()][step.index()], bonus);
            }
        }
    }

    /// What to add to the static evaluation.
    #[inline]
    pub fn correction(&self, position: &Position, steps: &[Step; 4]) -> i32 {
        let table = &self.corrections[position.side().index()];
        let slot = |key: u64| key as usize % CORRECTION_BUCKETS;
        let sum = t::correct_pawns() * i32::from(table.pawns[slot(position.pawn_key())])
            + t::correct_pieces()
                * (i32::from(table.pieces[0][slot(position.non_pawn_key(Color::White))])
                    + i32::from(table.pieces[1][slot(position.non_pawn_key(Color::Black))]))
            + t::correct_steps()
                * i32::from(self.following_correction[steps[1].index()][steps[0].index()])
            + t::correct_far()
                * i32::from(self.following_correction[steps[2].index()][steps[0].index()]);
        sum / 1024
    }

    pub fn learn_correction(
        &mut self,
        position: &Position,
        steps: &[Step; 4],
        depth: i32,
        error: i32,
    ) {
        let bonus = (error * depth * t::correct_rate() / 1024)
            .clamp(-CORRECTION_LIMIT / 4, CORRECTION_LIMIT / 4);
        let table = &mut self.corrections[position.side().index()];
        let slot = |key: u64| key as usize % CORRECTION_BUCKETS;
        let keys = [Color::White, Color::Black].map(|color| slot(position.non_pawn_key(color)));
        learn::<CORRECTION_LIMIT>(&mut table.pawns[slot(position.pawn_key())], bonus);
        learn::<CORRECTION_LIMIT>(&mut table.pieces[0][keys[0]], bonus);
        learn::<CORRECTION_LIMIT>(&mut table.pieces[1][keys[1]], bonus);
        // Without a last move the slot would be shared by both sides.
        if steps[0] != Step::NONE {
            let following = &mut self.following_correction[steps[1].index()][steps[0].index()];
            learn::<CORRECTION_LIMIT>(following, bonus);
            let following = &mut self.following_correction[steps[2].index()][steps[0].index()];
            learn::<CORRECTION_LIMIT>(following, bonus);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learning_never_leaves_the_limits() {
        let mut value = 0;
        for bonus in [50_000, 9_000, 16_384, 16_384, -1, 16_384] {
            learn::<LIMIT>(&mut value, bonus);
            assert!(i32::from(value).abs() <= LIMIT);
        }
        assert!(i32::from(value) > LIMIT * 9 / 10);
        for _ in 0..100 {
            learn::<LIMIT>(&mut value, -4_000);
        }
        assert!(i32::from(value) < -LIMIT * 9 / 10);
    }

    #[test]
    fn a_rewarded_move_outranks_the_others() {
        let mut history = History::new();
        let position = Position::from_fen(position::STARTPOS).unwrap();
        let steps = [Step::NONE; 4];
        let good = position.parse_move("g1f3").unwrap();
        history.learn_quiet(&position, good, &steps, 0, 1_000);
        let order = history.quiet_order(&position, &steps, 0);
        for &mv in position.legal_moves().iter().filter(|&&mv| mv != good) {
            assert!(order.score(mv) < order.score(good));
        }
    }

    #[test]
    fn an_earlier_move_is_learned_for_the_attacks_it_met_and_fades() {
        let mut history = History::new();
        let position = Position::from_fen(position::STARTPOS).unwrap();
        let steps = [Step::NONE; 4];
        let mv = position.parse_move("g1f3").unwrap();
        history.learn_simple(Color::White, mv, mv.to().bit(), 1_000);
        // Nothing attacks f3 now, so this is another situation.
        assert_eq!(history.quiet_merit(&position, mv, &steps), 0);
        history.learn_simple(Color::White, mv, 0, 1_000);
        let merit = history.quiet_merit(&position, mv, &steps);
        assert!(merit > 0);
        history.fade(512);
        assert_eq!(history.quiet_merit(&position, mv, &steps), merit / 2);
    }

    #[test]
    fn a_capture_on_an_attacked_square_has_a_value_of_its_own() {
        let mut history = History::new();
        let [free, guarded] = ["8", "2p5"].map(|rank| {
            Position::from_fen(&format!("4k3/{rank}/3p4/8/8/8/8/3RK3 w - - 0 1")).unwrap()
        });
        let mv = free.parse_move("d1d6").unwrap();
        history.learn_noisy(&guarded, mv, 1_000);
        assert!(history.noisy(&guarded, mv) > 0);
        assert_eq!(history.noisy(&free, mv), 0);
    }

    #[test]
    fn corrections_follow_the_error() {
        let mut history = History::new();
        let position = Position::from_fen(position::STARTPOS).unwrap();
        let steps = [Step::NONE; 4];
        for _ in 0..50 {
            history.learn_correction(&position, &steps, 10, 60);
        }
        assert!(history.correction(&position, &steps) > 30);
        // The other side has its own values.
        assert_eq!(history.correction(&position.pass(), &steps), 0);
    }
}
