use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use adapter::{Adapter, Bench, Tables};
use position::{Move, Position, STARTPOS};
use variants::Variant;

use crate::likeness::{self, Double, Speed};
use crate::looker::note;
use crate::network::{self, Evaluator};
use crate::personality::{self, Performer, Personality};
use crate::search::{Finding, Limits, MAX_PLY, Report, Shared, Worker, elect, side_index};
use crate::table::Table;
use crate::time::Budget;
use crate::variant::{self, Player};

pub const STACK: usize = 16 << 20;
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

/// The engine for our own network.
pub struct Ateed {
    position: Position,
    /// Keys of the positions before this one.
    keys: Vec<u64>,
    table: Table,
    endings: Option<Arc<Tables>>,
    workers: Vec<Worker>,
    chess960: bool,
    lines: usize,
    /// Nobody, unless the interface asked for a personality.
    performer: Option<Performer>,
    /// Who plays when the interface asked for the likeness of a person.
    double: Option<Double>,
    /// The speed it was asked to play like, in place of the one of the clock.
    speed: Option<Speed>,
    /// The last move of the side to move, and the answer to it.
    last: [Move; 2],
    /// Who plays when the interface asked for a variant.
    other: Option<Player>,
}

impl Ateed {
    /// Returns the best move and, if known, the answer to expect.
    fn think(&mut self, limits: &Limits, stop: &AtomicBool, quiet: bool) -> [Move; 2] {
        self.think_and(limits, stop, quiet, |_| {})
    }

    /// The same with somebody who follows the reports of the main thread.
    fn think_and(
        &mut self,
        limits: &Limits,
        stop: &AtomicBool,
        quiet: bool,
        mut follow: impl FnMut(&Report),
    ) -> [Move; 2] {
        self.table.start_search();
        let shared = Shared::new(&self.table, self.endings.as_deref(), stop);
        let (position, keys, chess960) = (&self.position, &self.keys, self.chess960);
        let Some((main, helpers)) = self.workers.split_first_mut() else {
            return [Move::NONE; 2];
        };
        let started = Instant::now();
        let mut shown = Move::NONE;
        let mut findings = std::thread::scope(|scope| {
            let shared = &shared;
            let help =
                |helper: &'_ mut Worker| helper.run(shared, position, keys, limits, false, |_| {});
            // When the system has no more threads, the search does with fewer.
            let running: Vec<_> = helpers
                .iter_mut()
                .filter_map(|helper| {
                    let thread = std::thread::Builder::new().stack_size(STACK);
                    thread.spawn_scoped(scope, move || help(helper)).ok()
                })
                .collect();
            let first = main.run(shared, position, keys, limits, true, |report| {
                follow(report);
                if report.index == 0 {
                    shown = report.line.first().copied().unwrap_or(Move::NONE);
                }
                if !quiet {
                    adapter::say!("{}", report.to_uci(chess960));
                }
            });
            shared.done.store(true, Ordering::Relaxed);
            let mut findings = vec![first];
            findings.extend(running.into_iter().filter_map(|thread| thread.join().ok()));
            findings
        });
        // With several lines, the main thread knows them all and has shown them.
        let elected = if limits.lines == 1 {
            elect(&findings)
        } else {
            0
        };
        let best = findings.swap_remove(elected);
        if best.mv != shown && !quiet {
            // The last line shown should be the one that is played.
            let report = Report {
                depth: best.depth.max(1),
                deepest: best.deepest,
                index: 0,
                score: best.score,
                nodes: shared.nodes.load(Ordering::Relaxed),
                elapsed: started.elapsed(),
                fullness: self.table.fullness(),
                line: &best.line,
            };
            adapter::say!("{}", report.to_uci(chess960));
        }
        [best.mv, self.expected_answer(&best)]
    }

    /// Searches like plain Ateed first. Then a personality may take another move
    /// that it likes better, if that holds in a search of its own.
    fn perform(
        &mut self,
        performer: &mut Performer,
        limits: Limits,
        stop: &AtomicBool,
    ) -> [Move; 2] {
        let personality = performer.personality;
        let started = Instant::now();
        // An analysis is about the position and not about style, and has no end
        // after which anything could be compared.
        if !limits.is_limited() || limits.mate.is_some() {
            return self.think(&limits, stop, false);
        }
        let ahead = personality == Personality::Sabik;
        if ahead && let Some(mv) = performer.premove(&self.position) {
            adapter::say!("info string Sabik had settled {}", mv.to_uci(self.chess960));
            self.settle(performer, &limits, mv, started, stop);
            return [mv, Move::NONE];
        }
        let mut best = None;
        let search = limits.share(0.6);
        let moves = self.think_and(&search, stop, false, |report| {
            if report.index == 0 {
                best = Some(Finding::from(report));
            }
        });
        if ahead {
            self.settle(performer, &limits, moves[0], started, stop);
            return moves;
        }
        // A better move that was found at the last moment has no score yet.
        let Some(best) = best.filter(|best| best.mv == moves[0]) else {
            return moves;
        };
        let nodes = self.workers[0].nodes();
        let candidates = performer.candidates(&self.position, &best, stop);
        if candidates.is_empty() {
            return moves;
        }
        // What the search learned lets the others be compared quickly.
        let comparison = Limits {
            lines: candidates.len(),
            moves: candidates,
            ..limits.share(0.25).no_deeper_than(best.depth)
        };
        let mut found = Vec::new();
        self.think_and(&comparison, stop, true, |report| {
            note(&mut found, report);
        });
        let Some(wish) = performer.choose(&self.position, &best, found, nodes / 5, stop) else {
            return moves;
        };
        let mut held = None;
        let trial = Limits {
            moves: vec![wish.mv],
            ..limits.share(0.15).no_deeper_than(best.depth)
        };
        let [mv, answer] = self.think_and(&trial, stop, true, |report| {
            held = Some(Finding::from(report));
        });
        let Some(held) = held.filter(|held| personality.accepts(&best, held)) else {
            return moves;
        };
        let report = Report {
            depth: held.depth,
            deepest: held.deepest,
            index: 0,
            score: held.score,
            nodes,
            elapsed: started.elapsed(),
            fullness: self.table.fullness(),
            line: &held.line,
        };
        adapter::say!("{}", report.to_uci(self.chess960));
        adapter::say!("info string {personality:?}: {}", wish.reason);
        [mv, answer]
    }

    /// Plays what the person would.
    fn stand_in(
        &self,
        double: &mut Double,
        limits: &Limits,
        stop: &AtomicBool,
    ) -> Option<[Move; 2]> {
        let started = Instant::now();
        let picked = double.choose(&self.position, self.last, self.speed, limits, stop)?;
        let report = Report {
            depth: picked.depth,
            deepest: picked.depth as usize,
            index: 0,
            score: picked.score,
            nodes: picked.nodes,
            elapsed: started.elapsed(),
            fullness: 0,
            line: &[picked.mv],
        };
        adapter::say!("{}", report.to_uci(self.chess960));
        adapter::say!(
            "info string {} plays this {:.0} times in 100 ({}), and was here {} times",
            double.name(),
            100.0 * picked.chance,
            double.pace(self.speed),
            picked.met
        );
        Some([picked.mv, Move::NONE])
    }

    /// Lets Sabik settle its next move before the opponent has seen this one.
    fn settle(
        &self,
        performer: &mut Performer,
        limits: &Limits,
        mv: Move,
        started: Instant,
        stop: &AtomicBool,
    ) {
        if mv.is_some() {
            let next = self.position.play(mv, &mut ());
            let time = limits.budget.usual().unwrap_or(Duration::from_secs(1));
            performer.settle(&next, limits.nodes.min(600_000), started + time, stop);
        }
    }

    /// The second move of the line, or else what the table remembers.
    fn expected_answer(&self, best: &Finding) -> Move {
        if let Some(&answer) = best.line.get(1) {
            return answer;
        }
        if !best.mv.is_some() {
            return Move::NONE;
        }
        let next = self.position.play(best.mv, &mut ());
        self.table
            .read(next.key(), 1)
            .map(|entry| entry.mv)
            .filter(|&mv| next.is_legal(mv))
            .unwrap_or(Move::NONE)
    }
}

impl Adapter for Ateed {
    const NAME: &'static str = "Mujrim Ateed";
    const AUTHOR: &'static str = "Ahmad Hamdi Emara";
    const NETWORK: &'static str = network::FILE;
    const DEFAULT_HASH_MB: usize = 16;
    const MAX_HASH_MB: usize = 1 << 20;
    const OPTIONS: &'static [&'static str] = &[
        "name MultiPV type spin default 1 min 1 max 218",
        personality::OPTION,
        likeness::OPTION,
        likeness::SPEED_OPTION,
        variant::OPTION,
    ];

    fn new() -> Result<Self, String> {
        Ok(Self {
            position: Position::from_fen(STARTPOS)?,
            keys: Vec::new(),
            table: Table::new(1),
            endings: None,
            workers: vec![Worker::new()?],
            chess960: false,
            lines: 1,
            performer: None,
            double: None,
            speed: None,
            last: [Move::NONE; 2],
            other: None,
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
        match (name, value.parse::<usize>()) {
            ("multipv", Ok(lines)) => self.lines = lines.clamp(1, 218),
            ("personality", _) => {
                self.performer = Personality::parse(value).and_then(|one| Performer::new(one).ok());
            }
            ("likeness", _) => {
                self.double = None;
                if !value.is_empty() && value != "<empty>" {
                    match Double::open(value) {
                        Ok(double) => self.double = Some(double),
                        Err(error) => {
                            // Full strength in the name of a person would be a lie.
                            adapter::say!("info string ERROR {error}");
                            std::process::exit(1);
                        }
                    }
                }
            }
            ("likenessspeed", _) => self.speed = Speed::parse(value),
            ("uci_variant", _) => match value.parse::<Variant>() {
                Ok(asked) => {
                    let asked = Some(asked).filter(|asked| *asked != Variant::Standard);
                    if self.other.as_ref().map(Player::variant) != asked {
                        self.table.clear();
                        self.other = asked.map(Player::new);
                    }
                }
                Err(error) => adapter::say!("info string ERROR {error}"),
            },
            _ => {}
        }
    }

    fn set_tables(&mut self, tables: Option<Arc<Tables>>) {
        self.endings = tables;
    }

    /// Neither a personality nor a person always wants what is best, and variants
    /// have rules of their own.
    fn table_position(&self) -> Option<&Position> {
        let plain = self.performer.is_none()
            && self.double.is_none()
            && self.other.is_none()
            && self.lines == 1;
        plain.then_some(&self.position)
    }

    fn new_game(&mut self) {
        self.table.clear();
        if let Some(player) = &mut self.other {
            player.new_game();
        }
        self.workers.iter_mut().for_each(Worker::forget);
        if let Some(performer) = &mut self.performer {
            performer.forget();
        }
        if let Some(double) = &mut self.double {
            double.new_game();
        }
    }

    fn set_position(&mut self, fen: &str, moves: &[&str]) -> Result<(), String> {
        if let Some(player) = &mut self.other {
            return player.set_position(fen, moves);
        }
        let mut position = Position::from_fen(fen)?;
        let mut keys = Vec::with_capacity(moves.len());
        let mut last = [Move::NONE; 2];
        for name in moves {
            let mv = position
                .parse_move(name)
                .ok_or_else(|| format!("illegal move {name}"))?;
            keys.push(position.key());
            last = [last[1], mv];
            position = position.play(mv, &mut ());
        }
        self.position = position;
        self.keys = keys;
        self.last = last;
        Ok(())
    }

    fn search(&mut self, limits: &adapter::Limits, stop: &AtomicBool) -> String {
        if let Some(player) = &mut self.other {
            let amount = [self.workers.len(), self.lines];
            return player.search(limits, &mut self.table, amount, self.chess960, stop);
        }
        if let Some(double) = &mut self.double {
            double.hear(limits, side_index(&self.position), self.keys.len() / 2);
        }
        let deepest = MAX_PLY as u32 - 1;
        let names = limits.search_moves.iter();
        let limits = Limits {
            depth: limits.depth.unwrap_or(deepest).clamp(1, deepest) as i32,
            nodes: limits.nodes.unwrap_or(u64::MAX),
            budget: Budget::new(limits, side_index(&self.position)),
            lines: self.lines,
            mate: limits.mate.map(|moves| moves as i32),
            moves: names
                .filter_map(|name| self.position.parse_move(name))
                .collect(),
        };
        // An analysis is about the position and not about a person.
        let person = if limits.is_limited() {
            self.double.take()
        } else {
            None
        };
        if let Some(mut double) = person {
            let moves = self.stand_in(&mut double, &limits, stop);
            self.double = Some(double);
            if let Some([best, _]) = moves {
                return best.to_uci(self.chess960);
            }
        }
        let [best, answer] = match self.performer.take() {
            None => self.think(&limits, stop, false),
            Some(mut performer) => {
                let moves = self.perform(&mut performer, limits, stop);
                self.performer = Some(performer);
                moves
            }
        };
        let mut text = best.to_uci(self.chess960);
        if answer.is_some() {
            text += " ponder ";
            text += &answer.to_uci(self.chess960);
        }
        text
    }

    fn evaluate(&self) -> i32 {
        if let Some(player) = &self.other {
            return player.evaluate();
        }
        Evaluator::of(&self.position).unwrap_or_default()
    }

    fn perft(&self, depth: u32) -> u64 {
        match &self.other {
            Some(player) => player.perft(depth),
            None => self.position.perft(depth),
        }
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
                ..Limits::NONE
            };
            let started = Instant::now();
            self.think(&limits, &stop, true);
            bench.elapsed += started.elapsed();
            bench.nodes += self.workers[0].nodes();
        }
        bench
    }
}
