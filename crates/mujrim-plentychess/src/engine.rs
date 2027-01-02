use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use adapter::{Adapter, Bench, Tables};
use position::{Move, Position, STARTPOS};

use crate::network::{self, Evaluator};
use crate::search::{Limits, MAX_PLY, Shared, Worker, side_index};
use crate::table::Table;
use crate::time::Budget;

const STACK: usize = 16 << 20;
const BENCH_DEPTH: i32 = 14;
/// Openings, middlegames, endgames and positions with special moves.
const BENCH: [&str; 12] = [
    STARTPOS,
    "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
    "r4rk1/1pp1qppp/p1np1n2/2b1p1B1/2B1P1b1/P1NP1N2/1PP1QPPP/R4RK1 w - - 0 10",
    "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
    "rnbqkb1r/pp2pppp/3p1n2/8/3NP3/8/PPP2PPP/RNBQKB1R w KQkq - 1 5",
    "r1bq1rk1/ppp1npbp/3p1np1/3Pp3/2P1P3/2N2N2/PP2BPPP/R1BQ1RK1 b - - 2 9",
    "2r3k1/1p3pp1/p3p2p/3pP3/3P4/1P3N2/P4PPP/2R3K1 b - - 0 24",
    "8/5pk1/4p1p1/3pP2p/3P1P1P/2r3P1/1R4K1/8 w - - 3 40",
    "8/8/1p1k4/p1p2p2/P1P2P2/1P1K4/8/8 w - - 0 1",
    "4rrk1/pp1n1pp1/q5p1/P1pP4/2n3P1/7P/1P3PB1/R1BQ1RK1 w - - 3 22",
    "3q1rk1/p4pp1/2pb3p/3p4/6Pr/1PNQ4/P1PB1PP1/4RRK1 b - - 0 21",
    "6k1/5pp1/7p/3Q4/8/6PP/1q3PK1/8 b - - 4 45",
];

/// Mujrim's engine for the PlentyChess network.
pub struct PlentyChess {
    position: Position,
    /// Keys of the positions before this one.
    keys: Vec<u64>,
    table: Table,
    endings: Option<Arc<Tables>>,
    workers: Vec<Worker>,
    chess960: bool,
    lines: usize,
}

impl PlentyChess {
    fn think(&mut self, limits: &Limits, stop: &AtomicBool, quiet: bool) -> Move {
        self.table.start_search();
        let shared = Shared {
            table: &self.table,
            endings: self.endings.as_deref(),
            stop,
            done: AtomicBool::new(false),
            nodes: AtomicU64::new(0),
        };
        let (position, keys, chess960) = (&self.position, &self.keys, self.chess960);
        let Some((main, helpers)) = self.workers.split_first_mut() else {
            return Move::NONE;
        };
        std::thread::scope(|scope| {
            for helper in helpers {
                let shared = &shared;
                // When the system has no more threads, the search does with fewer.
                let _ =
                    std::thread::Builder::new()
                        .stack_size(STACK)
                        .spawn_scoped(scope, move || {
                            helper.run(shared, position, keys, limits, false, |_| {});
                        });
            }
            let outcome = main.run(&shared, position, keys, limits, true, |report| {
                if !quiet {
                    adapter::say!("{}", report.to_uci(chess960));
                }
            });
            shared.done.store(true, Ordering::Relaxed);
            outcome.mv
        })
    }
}

impl Adapter for PlentyChess {
    const NAME: &'static str = "Mujrim PlentyChess";
    const AUTHOR: &'static str = "Ahmad Hamdi Emara; network by the PlentyChess authors";
    const NETWORK: &'static str = network::FILE.name;
    const DEFAULT_HASH_MB: usize = 16;
    const MAX_HASH_MB: usize = 1 << 20;
    const OPTIONS: &'static [&'static str] = &["name MultiPV type spin default 1 min 1 max 218"];

    fn new() -> Result<Self, String> {
        Ok(Self {
            position: Position::from_fen(STARTPOS)?,
            keys: Vec::new(),
            table: Table::new(1),
            endings: None,
            workers: vec![Worker::new()?],
            chess960: false,
            lines: 1,
        })
    }

    fn resize_hash(&mut self, megabytes: usize) {
        self.table = Table::new(1);
        self.table = Table::new(megabytes);
    }

    fn set_threads(&mut self, threads: usize) {
        self.workers.truncate(threads.max(1));
        while self.workers.len() < threads {
            // The network was loaded for the first worker, so this cannot fail.
            self.workers.extend(Worker::new());
        }
    }

    fn set_chess960(&mut self, enabled: bool) {
        self.chess960 = enabled;
    }

    fn set_option(&mut self, name: &str, value: &str) {
        if let ("multipv", Ok(lines)) = (name, value.parse::<usize>()) {
            self.lines = lines.clamp(1, 218);
        }
    }

    fn set_tables(&mut self, tables: Option<Arc<Tables>>) {
        self.endings = tables;
    }

    fn table_position(&self) -> Option<&Position> {
        (self.lines == 1).then_some(&self.position)
    }

    fn new_game(&mut self) {
        self.table.clear();
        self.workers.iter_mut().for_each(Worker::forget);
    }

    fn set_position(&mut self, fen: &str, moves: &[&str]) -> Result<(), String> {
        let mut position = Position::from_fen(fen)?;
        let mut keys = Vec::with_capacity(moves.len());
        for name in moves {
            let mv = position
                .parse_move(name)
                .ok_or_else(|| format!("illegal move {name}"))?;
            keys.push(position.key());
            position = position.play(mv, &mut ());
        }
        self.position = position;
        self.keys = keys;
        Ok(())
    }

    fn search(&mut self, limits: &adapter::Limits, stop: &AtomicBool) -> String {
        let deepest = MAX_PLY as u32 - 1;
        let limits = Limits {
            depth: limits.depth.unwrap_or(deepest).clamp(1, deepest) as i32,
            nodes: limits.nodes.unwrap_or(u64::MAX),
            budget: Budget::new(limits, side_index(&self.position)),
            lines: self.lines,
        };
        let chess960 = self.chess960;
        self.think(&limits, stop, false).to_uci(chess960)
    }

    fn evaluate(&self) -> i32 {
        Evaluator::of(&self.position).unwrap_or_default()
    }

    fn perft(&self, depth: u32) -> u64 {
        self.position.perft(depth)
    }

    fn bench(&mut self) -> Bench {
        let stop = AtomicBool::new(false);
        let mut bench = Bench {
            nodes: 0,
            elapsed: Duration::ZERO,
        };
        self.resize_hash(Self::DEFAULT_HASH_MB);
        for fen in BENCH {
            self.new_game();
            self.set_position(fen, &[])
                .expect("the benchmark positions are valid");
            let limits = Limits {
                depth: BENCH_DEPTH,
                nodes: u64::MAX,
                budget: Budget::UNLIMITED,
                lines: 1,
            };
            let started = Instant::now();
            self.think(&limits, &stop, true);
            bench.elapsed += started.elapsed();
            bench.nodes += self.workers[0].nodes();
        }
        bench
    }
}
