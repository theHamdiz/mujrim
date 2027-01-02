//! What may draw somebody to a move, as numbers.

use position::{Color, Kind, Move, Position, Square};

use crate::looker::{Glance, distance, pressure};
use crate::picker::VALUES;

/// How deep the looks go that the scores come from. Weak players see what the first one sees, and
/// good ones more of the last.
pub const DEPTHS: [i32; 3] = [1, 3, 6];
const LOOKS: usize = DEPTHS.len();
const PHASES: usize = 3;
const KINDS: usize = 6;
const FILES: usize = 8;

const LOSS: usize = 0;
const BEST: usize = LOSS + LOOKS * PHASES;
const ROOT: usize = BEST + LOOKS;
const INTO_ATTACK: usize = ROOT + 1;
const OUT_OF_ATTACK: usize = INTO_ATTACK + 1;
const KIND: usize = OUT_OF_ATTACK + 1;
const CAPTURE: usize = KIND + KINDS * PHASES;
const PRIZE: usize = CAPTURE + 1;
const RECAPTURE: usize = PRIZE + 1;
const TRADE_AHEAD: usize = RECAPTURE + 1;
const TRADE_BEHIND: usize = TRADE_AHEAD + 1;
const QUEENS_OFF: usize = TRADE_BEHIND + 1;
const CHECK: usize = QUEENS_OFF + 1;
const CASTLE_SHORT: usize = CHECK + 1;
const CASTLE_LONG: usize = CASTLE_SHORT + 1;
const PROMOTION: usize = CASTLE_LONG + 1;
const PAWN: usize = PROMOTION + 1;
const TWO_STEPS: usize = PAWN + FILES;
const FORWARD: usize = TWO_STEPS + 1;
const BACKWARD: usize = FORWARD + 1;
const FAR: usize = BACKWARD + 1;
const CENTRE: usize = FAR + 1;
const PRESSURE: usize = CENTRE + 1;
const AGAIN: usize = PRESSURE + 1;
const UNDONE: usize = AGAIN + 1;
const DEVELOPS: usize = UNDONE + 1;
const NEAR_LAST: usize = DEVELOPS + 1;
/// From here on there is a number for every kind of piece on every square, which leaves and which
/// arrives.
pub const SQUARES: usize = NEAR_LAST + 1;
const ARRIVES: usize = SQUARES;
const LEAVES: usize = ARRIVES + KINDS * 64;
pub const COUNT: usize = LEAVES + KINDS * 64;

/// The ones that are not nothing, with their places.
pub type Features = Vec<(u16, f32)>;

/// The chance to win that a score stands for.
pub fn chance(score: i32) -> f32 {
    1.0 / (1.0 + (-score as f32 / 200.0).exp())
}

/// A position as somebody finds it who has to move.
#[derive(Clone, Copy)]
pub struct Moment {
    pub position: Position,
    /// The last move of the same side, and the answer to it.
    pub last: [Move; 2],
}

impl Moment {
    fn phase(&self) -> usize {
        let pawns = self.position.kind(Kind::Pawn);
        match (self.position.occupied() & !pawns).count_ones() {
            13.. => 0,
            7..=12 => 1,
            _ => 2,
        }
    }

    /// Every move with what may draw somebody to it, and what it costs by the deepest look.
    pub fn options(&self, looks: &[Glance; LOOKS]) -> Vec<(Move, Features, f32)> {
        let best = looks.each_ref().map(|look| look.best().unwrap_or(0));
        let phase = self.phase();
        let legal = self.position.legal_moves();
        legal
            .iter()
            .map(|&mv| {
                let mut features = Features::with_capacity(20);
                let mut loss = 0.0;
                for (at, look) in looks.iter().enumerate() {
                    // A look that was cut short says nothing about some moves.
                    let score = look.of(mv).unwrap_or(best[at] - 100);
                    loss = (chance(best[at]) - chance(score)).max(0.0);
                    push(&mut features, LOSS + at * PHASES + phase, -10.0 * loss);
                    push(&mut features, BEST + at, f32::from(score >= best[at]));
                }
                push(&mut features, ROOT, -loss.sqrt());
                self.describe(mv, phase, best[LOOKS - 1], &mut features);
                (mv, features, loss)
            })
            .collect()
    }

    fn describe(&self, mv: Move, phase: usize, score: i32, features: &mut Features) {
        let mut say = |at: usize, value: f32| push(features, at, value);
        let position = &self.position;
        let (us, from, to) = (position.side(), mv.from(), mv.to());
        let Some(kind) = position.piece_on(from).map(|piece| piece.kind()) else {
            return;
        };
        let next = position.play(mv, &mut ());
        say(KIND + kind.index() * PHASES + phase, 1.0);
        let seen = |square: Square| match us {
            Color::White => square.index(),
            Color::Black => square.flip_rank().index(),
        };
        say(ARRIVES + kind.index() * 64 + seen(to), 1.0);
        say(LEAVES + kind.index() * 64 + seen(from), 1.0);
        say(
            INTO_ATTACK,
            f32::from(position.threats_below(kind) & to.bit() != 0),
        );
        say(
            OUT_OF_ATTACK,
            f32::from(position.threats() & from.bit() != 0),
        );
        say(CHECK, f32::from(next.in_check()));
        say(PROMOTION, f32::from(mv.promotion().is_some()));
        let [own, answer] = self.last;
        if let Some(taken) = position.captured(mv) {
            let worth = |kind: Kind| VALUES[kind.index()] as f32 / 300.0;
            say(CAPTURE, 1.0);
            say(PRIZE, worth(taken));
            say(RECAPTURE, f32::from(answer.is_some() && answer.to() == to));
            let even = (worth(taken) - worth(kind)).abs() < 0.4 && kind != Kind::Pawn;
            say(TRADE_AHEAD, f32::from(even && score > 100));
            say(TRADE_BEHIND, f32::from(even && score < -100));
            let queens = kind == Kind::Queen && taken == Kind::Queen;
            say(QUEENS_OFF, f32::from(queens));
        }
        if mv.is_castling() {
            let short = next.king(us).file() > from.file().min(5);
            say(if short { CASTLE_SHORT } else { CASTLE_LONG }, 1.0);
            return;
        }
        let rank = |square: Square| match us {
            Color::White => square.rank() as f32,
            Color::Black => 7.0 - square.rank() as f32,
        };
        let ahead = rank(to) - rank(from);
        say(FORWARD, ahead.max(0.0) / 3.0);
        say(BACKWARD, (-ahead).max(0.0) / 3.0);
        say(FAR, distance(from, to) as f32 / 4.0);
        say(CENTRE, (off_centre(from) - off_centre(to)) / 2.0);
        if kind == Kind::Pawn {
            say(PAWN + from.file(), 1.0);
            say(TWO_STEPS, f32::from(ahead > 1.0));
        } else if phase == 0 && rank(from) == 0.0 && matches!(kind, Kind::Knight | Kind::Bishop) {
            say(DEVELOPS, 1.0);
        }
        let more = pressure(&next, us) - pressure(position, us);
        say(PRESSURE, more as f32 / 5.0);
        if own.is_some() && own.to() == from {
            say(AGAIN, 1.0);
            say(UNDONE, f32::from(own.from() == to));
        }
        if answer.is_some() {
            say(NEAR_LAST, distance(answer.to(), to) as f32 / 4.0);
        }
    }
}

fn push(features: &mut Features, at: usize, value: f32) {
    if value != 0.0 {
        features.push((at as u16, value));
    }
}

/// Steps from the four squares in the middle, in the worse direction.
fn off_centre(square: Square) -> f32 {
    let off = |line: usize| (line as f32 - 3.5).abs() - 0.5;
    off(square.file()).max(off(square.rank()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(fen: &str, last: [&str; 2]) -> Vec<(String, Features)> {
        let position = Position::from_fen(fen).expect("a position");
        // The squares are all that is asked of these.
        let last = last.map(|name| {
            let square = |at| Square::parse(&name[at]).expect("a square");
            position.move_between(square(0..2), square(2..4), None)
        });
        let looks = [(); LOOKS].map(|()| Glance::default());
        let all = Moment { position, last }.options(&looks);
        all.into_iter()
            .map(|(mv, features, _)| (mv.to_uci(false), features))
            .collect()
    }

    fn value(all: &[(String, Features)], name: &str, at: usize) -> f32 {
        let (_, features) = all.iter().find(|(known, _)| known == name).expect(name);
        let found = features.iter().find(|(place, _)| usize::from(*place) == at);
        found.map_or(0.0, |&(_, value)| value)
    }

    #[test]
    fn moves_are_described_by_what_they_do() {
        // The bishop was on b5 a move ago, and the knight has just taken on e4.
        let fen = "r1bqkb1r/pppp1ppp/2n5/4p3/B3n3/3P1N2/PPP2PPP/RNBQK2R w KQkq - 0 5";
        let all = options(fen, ["b5a4", "f6e4"]);
        for (name, at, wanted) in [
            ("d3e4", CAPTURE, 1.0),
            ("d3e4", RECAPTURE, 1.0),
            ("a4c6", CAPTURE, 1.0),
            ("a4c6", RECAPTURE, 0.0),
            ("a4b5", UNDONE, 1.0),
            ("a4b3", AGAIN, 1.0),
            ("a4b3", UNDONE, 0.0),
            ("e1g1", CASTLE_SHORT, 1.0),
            ("h2h4", TWO_STEPS, 1.0),
            ("h2h4", PAWN + 7, 1.0),
            ("b1c3", DEVELOPS, 1.0),
            ("f3e5", INTO_ATTACK, 0.0),
        ] {
            assert_eq!(value(&all, name, at), wanted, "{name}, {at}");
        }
        assert!(value(&all, "b1c3", CENTRE) > 0.0);
    }

    #[test]
    fn both_sides_are_described_alike() {
        let white = options("4k3/p6p/8/8/3n4/2P5/P6P/3QK3 w - - 0 1", ["d2d1", "e6d4"]);
        let black = options("3qk3/p6p/2p5/3N4/8/8/P6P/4K3 b - - 0 1", ["d7d8", "e3d5"]);
        assert_eq!(white.len(), black.len());
        let turned = |name: &str| {
            let flip = |c: char| match c {
                '1'..='8' => char::from(b'1' + b'8' - c as u8),
                c => c,
            };
            name.chars().map(flip).collect::<String>()
        };
        for (name, features) in white {
            let (_, other) = black
                .iter()
                .find(|(known, _)| *known == turned(&name))
                .expect("the same move");
            assert_eq!(&features, other, "{name}");
        }
    }

    #[test]
    fn every_number_has_its_place() {
        assert!(COUNT <= usize::from(u16::MAX));
        assert!((chance(0) - 0.5).abs() < 1e-6 && chance(400) > 0.85);
    }
}
