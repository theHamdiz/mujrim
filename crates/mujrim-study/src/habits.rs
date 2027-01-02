//! What certain players play in each position, counted from their games.

use types::{Board, Color};

use crate::opening::START_FEN;
use crate::packed::{PackedMove, place_key};
use crate::pgn;
use crate::scouting::{PlayerGame, Record};

/// Later moves are hardly ever seen twice.
const PLIES: usize = 40;

/// How often a player went on with a move from a position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Count {
    place: u64,
    /// The place of the newest of the games, which come the newest first.
    newest: u32,
    record: Record,
    player: u16,
    mv: PackedMove,
}

impl Count {
    fn key(&self) -> (u64, u16, u16) {
        (self.place, self.player, self.mv.bits())
    }
}

/// The moves of some players, sorted by position.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Habits {
    counts: Vec<Count>,
}

/// A move somebody played here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Habit {
    /// In UCI notation.
    pub uci: String,
    pub record: Record,
}

/// What one player did in a position, the most frequent move first and never none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choices {
    /// The place of the player among those that were counted.
    pub player: usize,
    pub habits: Vec<Habit>,
}

impl Choices {
    /// How often the player was here.
    pub fn games(&self) -> u32 {
        self.habits.iter().map(|habit| habit.record.games()).sum()
    }
}

impl Habits {
    /// Counts the games of each player.
    pub fn of(players: &[Vec<PlayerGame>]) -> Self {
        types::init();
        let mut counts = Vec::new();
        for (player, games) in players.iter().enumerate() {
            let Ok(player) = u16::try_from(player) else {
                break;
            };
            for (newest, game) in games.iter().enumerate() {
                add(&mut counts, player, newest as u32, game);
            }
        }
        counts.sort_unstable_by_key(|count| (count.key(), count.newest));
        counts.dedup_by(|next, first| {
            let same = next.key() == first.key();
            if same {
                first.record.join(next.record);
            }
            same
        });
        counts.shrink_to_fit();
        Self { counts }
    }

    /// What the players did here whenever it was their move, in the order in which they were
    /// given.
    pub fn here(&self, board: &Board) -> Vec<Choices> {
        let place = place_key(board);
        let from = self.counts.partition_point(|count| count.place < place);
        let here = self.counts[from..]
            .iter()
            .take_while(|count| count.place == place)
            .collect::<Vec<_>>();
        here.chunk_by(|one, other| one.player == other.player)
            .filter_map(|counts| {
                let mut counts = counts.to_vec();
                counts.sort_by_key(|count| (std::cmp::Reverse(count.record.games()), count.newest));
                let habits = counts
                    .iter()
                    .filter_map(|count| {
                        Some(Habit {
                            uci: count.mv.find(board)?.to_string(),
                            record: count.record,
                        })
                    })
                    .collect::<Vec<_>>();
                (!habits.is_empty()).then(|| Choices {
                    player: usize::from(counts[0].player),
                    habits,
                })
            })
            .collect()
    }
}

fn add(counts: &mut Vec<Count>, player: u16, newest: u32, game: &PlayerGame) {
    let Ok(mut board) = Board::from_fen(START_FEN) else {
        return;
    };
    let own = if game.white {
        Color::White
    } else {
        Color::Black
    };
    let mut record = Record::default();
    record.add(game.outcome);
    for uci in game.moves.iter().take(PLIES) {
        let Some(mv) = pgn::resolve_uci(&board, uci) else {
            return;
        };
        if board.side_to_move == own {
            counts.push(Count {
                place: place_key(&board),
                newest,
                record,
                player,
                mv: PackedMove::new(mv),
            });
        }
        board.make_move(mv);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scouting::{Moves, Outcome};

    fn game(white: bool, outcome: Outcome, moves: &str) -> PlayerGame {
        PlayerGame {
            id: moves.to_owned(),
            white,
            outcome,
            moves: Moves::new(&moves.split(' ').map(str::to_owned).collect::<Vec<_>>()),
            date: String::new(),
            speed: None,
            rating: None,
            on_time: false,
            care: None,
        }
    }

    fn after(moves: &[&str]) -> Board {
        types::init();
        let mut board = Board::from_fen(START_FEN).expect("the start");
        for uci in moves {
            board.make_move(pgn::resolve_uci(&board, uci).expect("a move"));
        }
        board
    }

    #[test]
    fn each_player_is_counted_when_it_is_their_move() {
        let habits = Habits::of(&[
            vec![
                game(true, Outcome::Won, "e2e4 c7c5 g1f3"),
                game(true, Outcome::Drawn, "d2d4 d7d5"),
                game(true, Outcome::Lost, "e2e4 e7e5 f1c4"),
                game(false, Outcome::Won, "e2e4 c7c5"),
            ],
            Vec::new(),
            vec![game(false, Outcome::Won, "e2e4 e7e6")],
        ]);
        let start = habits.here(&after(&[]));
        assert_eq!(start.len(), 1);
        assert_eq!((start[0].player, start[0].games()), (0, 3));
        assert_eq!(start[0].habits[0].uci, "e2e4");
        let record = start[0].habits[0].record;
        assert_eq!((record.wins, record.draws, record.losses), (1, 0, 1));

        let replies = habits.here(&after(&["e2e4"]));
        let told = replies
            .iter()
            .map(|one| (one.player, one.habits[0].uci.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(told, [(0, "c7c5"), (2, "e7e6")]);
        assert!(habits.here(&after(&["a2a3"])).is_empty());
    }

    #[test]
    fn of_two_moves_played_as_often_the_newer_one_counts() {
        let habits = Habits::of(&[vec![
            game(true, Outcome::Won, "g1f3"),
            game(true, Outcome::Won, "c2c4"),
        ]]);
        assert_eq!(habits.here(&after(&[]))[0].habits[0].uci, "g1f3");
    }

    #[test]
    fn the_order_of_the_moves_does_not_matter() {
        let habits = Habits::of(&[vec![game(true, Outcome::Won, "d2d4 g8f6 c2c4 e7e6 b1c3")]]);
        let here = habits.here(&after(&["c2c4", "e7e6", "d2d4", "g8f6"]));
        assert_eq!(here[0].habits[0].uci, "b1c3");
    }
}
