use position::{Color, Position, STARTPOS};

use crate::spsa::mix;
use crate::{Allowance, Player};

/// Longest game before it counts as a draw.
const MOST_PLIES: usize = 400;
const RANDOM_PLIES: u64 = 8;
/// Openings must be roughly balanced, in centipawns.
const BALANCED: i32 = 150;

/// Wins minus losses, from the first player's side.
pub type Result = i32;

/// A random but balanced opening position.
pub fn opening<P: Player>(
    seed: u64,
    judge: &mut P,
    values: &[i32],
    allowance: Allowance,
) -> Position {
    let nodes = Allowance::Move(allowance.usual());
    let mut random = seed;
    loop {
        random = mix(random);
        let Some(position) = random_line(random) else {
            continue;
        };
        judge.start(values);
        if judge.choose(&position, &[], nodes).score.abs() <= BALANCED {
            return position;
        }
    }
}

fn random_line(seed: u64) -> Option<Position> {
    let mut random = seed;
    let mut position = Position::from_fen(STARTPOS).ok()?;
    for _ in 0..RANDOM_PLIES + seed % 2 {
        let moves = position.legal_moves();
        random = mix(random);
        let mv = moves.get((random % moves.len().max(1) as u64) as usize)?;
        position = position.play(*mv, &mut ());
    }
    (!position.legal_moves().is_empty()).then_some(position)
}

/// Whether the position has occurred twice before, or cannot be won any more.
fn is_draw(position: &Position, keys: &[u64]) -> bool {
    let repeated = keys.iter().filter(|&&key| key == position.key()).count() >= 2;
    repeated || position.halfmoves() >= 100 || position.is_dead_draw()
}

/// Plays one game and returns +1, 0 or -1 for the first player.
pub fn play<P: Player>(
    opening: &Position,
    players: &mut [P; 2],
    first_is_white: bool,
    allowance: Allowance,
) -> Result {
    let mut position = *opening;
    let mut keys = Vec::with_capacity(MOST_PLIES);
    let mut left = [allowance; 2];
    // Plies in a row with a decisive score for White, or for Black if negative.
    let (mut decided, mut level) = (0i32, 0);
    for ply in 0..MOST_PLIES {
        let white = position.side() == Color::White;
        let first_to_move = white == first_is_white;
        if position.legal_moves().is_empty() {
            return match (position.in_check(), first_to_move) {
                (false, _) => 0,
                (true, true) => -1,
                (true, false) => 1,
            };
        }
        if is_draw(&position, &keys) {
            return 0;
        }
        let player = usize::from(!first_to_move);
        let choice = players[player].choose(&position, &keys, left[player]);
        let Some(rest) = left[player].after(choice.nodes) else {
            return if first_to_move { -1 } else { 1 };
        };
        left[player] = rest;
        let score = if white { choice.score } else { -choice.score };
        decided = match score {
            700.. => decided.max(0) + 1,
            ..=-700 => decided.min(0) - 1,
            _ => 0,
        };
        level = if ply > 60 && score.abs() <= 5 {
            level + 1
        } else {
            0
        };
        if decided.abs() >= 5 {
            return if (decided > 0) == first_is_white {
                1
            } else {
                -1
            };
        }
        if level >= 10 {
            return 0;
        }
        keys.push(position.key());
        position = position.play(choice.mv, &mut ());
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Choice, Parameter};
    use position::Move;

    const MOVE: Allowance = Allowance::Move(1);

    /// Takes the most valuable piece, or moves at random.
    struct Greedy(bool, u64);

    impl Player for Greedy {
        fn parameters() -> &'static [Parameter] {
            &[Parameter {
                name: "greedy",
                default: 0,
                min: 0,
                max: 1,
            }]
        }

        fn new() -> std::result::Result<Self, String> {
            Ok(Self(false, 3))
        }

        fn start(&mut self, values: &[i32]) {
            self.0 = values[0] == 1;
        }

        fn choose(&mut self, position: &Position, _: &[u64], _: Allowance) -> Choice {
            self.1 = mix(self.1);
            let moves = position.legal_moves();
            let value = |mv: &Move| position.captured(*mv).map_or(0, |kind| 1 + kind.index());
            let mv = if self.0 {
                *moves.iter().max_by_key(|mv| value(mv)).unwrap()
            } else {
                moves[self.1 as usize % moves.len()]
            };
            let material = |color| {
                let count =
                    |(kind, worth)| position.pieces(color, kind).count_ones() as i32 * worth;
                use position::Kind::{Bishop, Knight, Pawn, Queen, Rook};
                [
                    (Pawn, 100),
                    (Knight, 300),
                    (Bishop, 300),
                    (Rook, 500),
                    (Queen, 900),
                ]
                .map(count)
                .iter()
                .sum::<i32>()
            };
            Choice {
                mv,
                score: material(position.side()) - material(!position.side()),
                nodes: 1,
            }
        }
    }

    #[test]
    fn the_better_player_wins_with_both_colours() {
        let mut players = [Greedy(true, 1), Greedy(false, 2)];
        let mut result = 0;
        for seed in 0..40 {
            let opening = opening(seed, &mut Greedy(false, 5), &[0], MOVE);
            players[0].start(&[1]);
            players[1].start(&[0]);
            result += play(&opening, &mut players, seed % 2 == 0, MOVE);
        }
        assert!(result > 25, "{result}");
        players[0].start(&[0]);
        players[1].start(&[1]);
        let opening = opening(7, &mut Greedy(false, 5), &[0], MOVE);
        assert!(play(&opening, &mut players, true, MOVE) <= 0);
        // The clock of the player who moves first runs out first.
        let clock = Allowance::Clock {
            left: 3,
            increment: 0,
        };
        let first_is_white = opening.side() == Color::White;
        assert_eq!(play(&opening, &mut players, first_is_white, clock), -1);
    }
}
