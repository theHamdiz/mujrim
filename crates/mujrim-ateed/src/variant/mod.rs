//! Chess variants. They have the clock, the table and the protocol of Ateed, and their own
//! search and judgement, as the network has seen nothing but chess.

mod judge;
mod search;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use variants::{Game, Move, Variant, start_of, with_rules};

use crate::search::{MATE, MATE_IN_MAX, MAX_PLY};
use crate::table::Table;
use crate::time::Budget;
use search::{Found, Limits, Shared, Worker};

/// The UCI option, with the names that other programs use.
pub const OPTION: &str = "name UCI_Variant type combo default chess var chess var crazyhouse var \
                          kingofthehill var 3check var antichess var atomic var horde var \
                          racingkings";

const STACK: usize = 16 << 20;

/// An engine for one variant.
pub struct Player {
    game: Game,
    keys: Vec<u64>,
    workers: Vec<Worker>,
}

impl Player {
    pub fn new(variant: Variant) -> Self {
        Self {
            game: Game::new(variant),
            keys: Vec::new(),
            workers: Vec::new(),
        }
    }

    pub const fn variant(&self) -> Variant {
        self.game.variant()
    }

    pub fn new_game(&mut self) {
        self.workers.iter_mut().for_each(Worker::forget);
    }

    pub fn perft(&self, depth: u32) -> u64 {
        self.game.perft(depth)
    }

    /// Leaves the previous position in place when the new one is invalid.
    pub fn set_position(&mut self, fen: &str, moves: &[&str]) -> Result<(), String> {
        let variant = self.variant();
        // The interface says `startpos` for every variant.
        let fen = if fen == position::STARTPOS {
            start_of(variant)
        } else {
            fen
        };
        let mut game = Game::from_fen(variant, fen)?;
        let mut keys = Vec::with_capacity(moves.len());
        for name in moves {
            let mv = game
                .find_uci(name)
                .ok_or_else(|| format!("illegal move {name}"))?;
            keys.push(game.position().key());
            game = game.play(mv);
        }
        (self.game, self.keys) = (game, keys);
        Ok(())
    }

    /// The value of the position for the side to move.
    pub fn evaluate(&self) -> i32 {
        with_rules!(self.variant(), R => judge::judge::<R>(self.game.position()))
    }

    /// Prints what it finds and returns the best move, and the answer it expects.
    pub fn search(
        &mut self,
        limits: &adapter::Limits,
        table: &mut Table,
        [threads, lines]: [usize; 2],
        chess960: bool,
        stop: &AtomicBool,
    ) -> String {
        let deepest = MAX_PLY as u32 - 1;
        let limits = Limits {
            depth: limits.depth.unwrap_or(deepest).clamp(1, deepest) as i32,
            nodes: limits.nodes.unwrap_or(u64::MAX),
            budget: Budget::new(limits, self.game.side().index()),
            lines,
            mate: limits.mate.map(|moves| moves as i32),
            moves: limits
                .search_moves
                .iter()
                .filter_map(|name| self.game.find_uci(name))
                .collect(),
        };
        table.start_search();
        let table = &*table;
        let best = self.think(
            &limits,
            table,
            threads,
            stop,
            |index, found, nodes, time| {
                let line = describe(index, found, nodes, time, table.fullness(), chess960);
                adapter::say!("{line}");
            },
        );
        let move_at = |at: usize| best.line.get(at).copied().unwrap_or(Move::NONE);
        let mut text = move_at(0).to_uci(chess960);
        if move_at(1).is_some() {
            text += " ponder ";
            text += &move_at(1).to_uci(chess960);
        }
        text
    }

    fn think(
        &mut self,
        limits: &Limits,
        table: &Table,
        threads: usize,
        stop: &AtomicBool,
        report: impl FnMut(usize, &Found, u64, Duration),
    ) -> Found {
        self.workers.resize_with(threads.max(1), Worker::default);
        let (position, keys) = (*self.game.position(), &self.keys);
        let shared = Shared {
            table,
            stop,
            done: AtomicBool::new(false),
            nodes: AtomicU64::new(0),
        };
        let Some((main, helpers)) = self.workers.split_first_mut() else {
            return Found::default();
        };
        let lines = with_rules!(self.game.variant(), R => std::thread::scope(|scope| {
            for helper in helpers {
                let (shared, position) = (&shared, &position);
                let thread = std::thread::Builder::new().stack_size(STACK);
                // When the system has no more threads, the search does with fewer.
                let _ = thread.spawn_scoped(scope, move || {
                    helper.run::<R>(shared, position, keys, limits, false, |_, _, _, _| {});
                });
            }
            let lines = main.run::<R>(&shared, &position, keys, limits, true, report);
            shared.done.store(true, Ordering::Relaxed);
            lines
        }));
        lines.into_iter().next().unwrap_or_default()
    }
}

/// The `info` line for what a search found.
fn describe(
    index: usize,
    found: &Found,
    nodes: u64,
    time: Duration,
    fullness: usize,
    chess960: bool,
) -> String {
    let score = if found.score.abs() < MATE_IN_MAX {
        format!("cp {}", found.score)
    } else {
        let plies = MATE - found.score.abs();
        format!("mate {}", (plies + 1) / 2 * found.score.signum())
    };
    let line: String = found
        .line
        .iter()
        .map(|mv| format!(" {}", mv.to_uci(chess960)))
        .collect();
    let speed = (nodes as f64 / time.as_secs_f64().max(1e-6)) as u64;
    format!(
        "info depth {} seldepth {} multipv {} score {score} nodes {nodes} nps {speed} \
         hashfull {fullness} time {} pv{line}",
        found.depth,
        found.deepest + 1,
        index + 1,
        time.as_millis(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(nodes: u64) -> Limits {
        Limits {
            depth: 60,
            nodes,
            budget: Budget::UNLIMITED,
            lines: 1,
            mate: None,
            moves: Vec::new(),
        }
    }

    fn best(variant: Variant, fen: &str, nodes: u64) -> (String, i32) {
        let mut player = Player::new(variant);
        player.set_position(fen, &[]).unwrap();
        let stop = AtomicBool::new(false);
        let found = player.think(&limits(nodes), &Table::new(4), 1, &stop, |_, _, _, _| {});
        (found.line[0].to_uci(false), found.score)
    }

    #[test]
    fn wins_are_found_in_every_variant() {
        for (variant, fen, wanted) in [
            (
                Variant::Standard,
                "6k1/5ppp/8/8/8/8/8/R3K3 w - - 0 1",
                "a1a8",
            ),
            (
                Variant::KingOfTheHill,
                "4k3/pppp4/8/8/8/2K5/8/8 w - - 0 1",
                "c3d4",
            ),
            (
                Variant::ThreeCheck,
                "4k3/pppp4/8/8/8/8/8/K6R w - - 1+3 0 1",
                // On the eighth rank or on the file of the king.
                "h1",
            ),
            (
                Variant::Atomic,
                "rnbqkbnr/pppppppp/8/6N1/8/8/PPPPPPPP/RNBQKB1R w KQkq - 0 1",
                "g5f7",
            ),
            (
                Variant::Crazyhouse,
                "6k1/5ppp/8/8/8/8/8/4K3[R] w - - 0 1",
                "R@",
            ),
            (Variant::RacingKings, "8/K7/8/8/8/8/7k/8 w - - 0 1", "a7"),
            (Variant::Antichess, "8/8/8/8/1p6/8/P7/8 w - - 0 1", "a2a3"),
            (Variant::Horde, "4k3/8/8/8/8/8/r7/P7 b - - 0 1", "a2a1"),
        ] {
            let (mv, score) = best(variant, fen, 200_000);
            assert!(mv.starts_with(wanted), "{variant}: {mv}");
            assert!(score > MATE_IN_MAX, "{variant}: {score}");
        }
    }

    /// Plays both sides from the start and returns who won, if the game ended.
    fn play(variant: Variant, nodes: [u64; 2]) -> Option<position::Color> {
        let table = [Table::new(4), Table::new(4)];
        let mut players = [Player::new(variant), Player::new(variant)];
        let mut game = Game::new(variant);
        let mut keys = Vec::new();
        for turn in 0..300 {
            if let Some(verdict) = game.verdict() {
                return verdict.winner;
            }
            let key = game.position().key();
            if keys.iter().filter(|&&known| known == key).count() > 1 {
                return None;
            }
            let player = &mut players[turn % 2];
            (player.game, player.keys) = (game, keys.clone());
            let stop = AtomicBool::new(false);
            let found = player.think(
                &limits(nodes[turn % 2]),
                &table[turn % 2],
                1,
                &stop,
                |_, _, _, _| {},
            );
            let mv = found.line[0];
            assert!(
                game.legal_moves().contains(&mv),
                "{variant}: {mv:?} in {}",
                game.to_fen()
            );
            keys.push(key);
            game = game.play(mv);
        }
        None
    }

    #[test]
    fn whole_games_are_legal_and_thinking_longer_wins() {
        for variant in Variant::ALL {
            let mut points = 0;
            for (nodes, sign) in [([20_000, 300], 1), ([300, 20_000], -1)] {
                points += sign
                    * play(variant, nodes).map_or(0, |winner| {
                        if winner == position::Color::White {
                            1
                        } else {
                            -1
                        }
                    });
            }
            assert!(points > 0, "{variant}: {points}");
        }
    }

    #[test]
    fn several_lines_and_several_threads_work() {
        let mut player = Player::new(Variant::Crazyhouse);
        let stop = AtomicBool::new(false);
        let mut seen = Vec::new();
        let limits = Limits {
            lines: 3,
            ..limits(60_000)
        };
        player.think(&limits, &Table::new(4), 3, &stop, |index, found, _, _| {
            if found.depth == 3 {
                seen.push((index, found.line[0]));
            }
        });
        seen.dedup_by_key(|(_, mv)| *mv);
        assert_eq!(
            seen.iter().map(|(index, _)| *index).collect::<Vec<_>>(),
            [0, 1, 2]
        );
    }

    #[test]
    fn a_node_limit_holds() {
        let mut player = Player::new(Variant::Atomic);
        let stop = AtomicBool::new(false);
        let mut most = 0;
        player.think(
            &limits(5_000),
            &Table::new(1),
            1,
            &stop,
            |_, _, nodes, _| {
                most = nodes;
            },
        );
        assert!((1..=5_000 + 1_024).contains(&most), "{most}");
    }
}
