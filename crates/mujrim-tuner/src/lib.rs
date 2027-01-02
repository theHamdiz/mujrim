//! Tunes all search constants of an engine at once by self-play.
//!
//! Every round shifts all constants a little in random directions, plays the
//! shifted engine against its mirror image from the same opening with both
//! colours, and moves the constants towards the winner (simultaneous
//! perturbation, SPSA). Progress is saved after every few rounds, so a run that
//! was interrupted continues where it stopped. A single change is measured with
//! `--match`, which plays two fixed sets of constants against each other, and many
//! changes at once with `--screen`.

mod game;
mod screen;
mod spsa;
mod trial;

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

pub use game::Result as GameResult;
use position::{Move, Position};
use spsa::State;
use trial::{Side, Trial};

/// A search constant and the range it may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parameter {
    pub name: &'static str,
    pub default: i32,
    pub min: i32,
    pub max: i32,
}

/// What a player may spend. It is counted in nodes, so that games do not depend
/// on how busy the machine is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allowance {
    /// About this many for every move.
    Move(u64),
    /// A clock for the whole game that gains the increment with every move.
    Clock { left: u64, increment: u64 },
}

impl Allowance {
    /// Reads a clock like `2000000+20000`.
    fn clock(text: &str) -> Option<Self> {
        let (left, increment) = text.split_once('+')?;
        Some(Self::Clock {
            left: left.parse().ok()?,
            increment: increment.parse().ok()?,
        })
    }

    /// About what a move takes.
    fn usual(self) -> u64 {
        match self {
            Self::Move(nodes) => nodes,
            Self::Clock { left, increment } => left / 40 + increment,
        }
    }

    /// Takes the nodes of a move off the clock. Nothing is left once it runs out.
    fn after(self, nodes: u64) -> Option<Self> {
        match self {
            Self::Move(_) => Some(self),
            Self::Clock { left, increment } => Some(Self::Clock {
                left: left.checked_sub(nodes)? + increment,
                increment,
            }),
        }
    }
}

/// A move with its score for the side to move in centipawns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice {
    pub mv: Move,
    pub score: i32,
    /// What finding it took.
    pub nodes: u64,
}

/// An engine that can play with any values of its constants.
pub trait Player: Sized {
    fn parameters() -> &'static [Parameter];

    fn new() -> std::result::Result<Self, String>;

    /// Starts a new game with these constants, in the order of `parameters`.
    fn start(&mut self, values: &[i32]);

    /// Picks a move. `keys` belong to the earlier positions of the game.
    fn choose(&mut self, position: &Position, keys: &[u64], allowance: Allowance) -> Choice;
}

struct Options {
    state: PathBuf,
    trial: Option<Trial>,
    /// Changes to measure at once.
    screen: Option<Side>,
    pairs: u64,
    allowance: Allowance,
    threads: usize,
    /// Beginnings of the names to tune; the other constants keep their values.
    only: Vec<String>,
}

impl Options {
    const USAGE: &'static str = "\
usage: tune <state.json> [--pairs N] [--nodes N] [--threads N]
       tune <state.json> --show
       tune --match <side>[:<side>] [--pairs N] [--nodes N] [--threads N]
       tune --screen <state.json> <changes> [--pairs N] [--nodes N] [--threads N]
A side is a list like `window=20,fade=200` or `state.json,window=20`; without a
second side, the opponent plays with the defaults. `--clock 2000000+20000` gives
every player nodes for the whole game and for every move, in place of `--nodes`.
`--only time_,window` tunes the constants whose names begin like that.";

    fn parse(arguments: &[String]) -> Option<Self> {
        let (trial, screen, state, rest) = match arguments {
            [first, sides, rest @ ..] if first == "--match" => {
                (Some(Trial::parse(sides)?), None, PathBuf::new(), rest)
            }
            [first, state, changes, rest @ ..] if first == "--screen" => {
                (None, Some(Side::parse(changes)?), state.into(), rest)
            }
            [state, rest @ ..] if !state.starts_with("--") => (None, None, state.into(), rest),
            _ => return None,
        };
        let mut options = Self {
            state,
            trial,
            screen,
            pairs: 50_000,
            allowance: Allowance::Move(8_000),
            threads: std::thread::available_parallelism().map_or(1, usize::from),
            only: Vec::new(),
        };
        for pair in rest.chunks(2) {
            let text = pair.get(1)?;
            match pair[0].as_str() {
                "--clock" => {
                    options.allowance = Allowance::clock(text)?;
                    continue;
                }
                "--only" => {
                    options.only = text.split(',').map(str::to_owned).collect();
                    continue;
                }
                _ => {}
            }
            let value = text.parse::<u64>().ok()?;
            match pair[0].as_str() {
                "--pairs" => options.pairs = value.max(1),
                "--nodes" => options.allowance = Allowance::Move(value.max(1)),
                "--threads" => options.threads = value.clamp(1, 1024) as usize,
                _ => return None,
            }
        }
        Some(options)
    }
}

/// Runs the tuner from command-line arguments.
pub fn run<P: Player>(arguments: &[String]) -> std::result::Result<(), String> {
    let show = arguments.last().is_some_and(|last| last == "--show");
    let arguments = &arguments[..arguments.len() - usize::from(show)];
    let Some(options) = Options::parse(arguments) else {
        return Err(Options::USAGE.to_owned());
    };
    if let Some(trial) = &options.trial {
        return trial::run::<P>(trial, options.pairs, options.allowance, options.threads);
    }
    if let Some(changes) = &options.screen {
        let Options { state, .. } = &options;
        return screen::run::<P>(
            state,
            changes,
            options.pairs,
            options.allowance,
            options.threads,
        );
    }
    let mut state = State::open(&options.state, P::parameters(), options.pairs)?;
    state.tune_only(&options.only)?;
    if show {
        state.print(P::parameters());
        return Ok(());
    }
    println!(
        "{} constants, pair {} of {}, {:?} nodes, {} threads",
        P::parameters().len(),
        state.pairs_done,
        state.pairs_planned,
        options.allowance,
        options.threads
    );
    let shared = Mutex::new(state);
    let started = Instant::now();
    in_parallel(options.threads, &|| work::<P>(&shared, &options, started))?;
    let state = shared.into_inner().map_err(|error| error.to_string())?;
    state.save(&options.state)?;
    state.print(P::parameters());
    Ok(())
}

/// Runs the same work on several threads and returns the first error.
fn in_parallel(
    threads: usize,
    work: &(dyn Fn() -> std::result::Result<(), String> + Sync),
) -> std::result::Result<(), String> {
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                std::thread::Builder::new()
                    .stack_size(32 << 20)
                    .spawn_scoped(scope, work)
                    .map_err(|error| error.to_string())
            })
            .collect();
        for worker in workers {
            worker?
                .join()
                .map_err(|_| "a worker stopped unexpectedly".to_owned())??;
        }
        Ok(())
    })
}

fn work<P: Player>(
    shared: &Mutex<State>,
    options: &Options,
    started: Instant,
) -> std::result::Result<(), String> {
    let mut players = [P::new()?, P::new()?];
    loop {
        let round = {
            let mut state = shared.lock().map_err(|error| error.to_string())?;
            match state.next_round(P::parameters()) {
                Some(round) => round,
                None => return Ok(()),
            }
        };
        let opening = game::opening(round.seed, &mut players[0], &round.plus, options.allowance);
        let mut wins = 0;
        for plus_is_white in [true, false] {
            players[0].start(&round.plus);
            players[1].start(&round.minus);
            wins += game::play(&opening, &mut players, plus_is_white, options.allowance);
        }
        let mut state = shared.lock().map_err(|error| error.to_string())?;
        state.learn(&round, wins, P::parameters());
        if state.pairs_done.is_multiple_of(64) {
            state.save(&options.state)?;
        }
        if state.pairs_done.is_multiple_of(1024) {
            println!(
                "pair {} of {}, {:.0} games a second",
                state.pairs_done,
                state.pairs_planned,
                2.0 * state.pairs_this_run as f64 / started.elapsed().as_secs_f64()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Option<Options> {
        let arguments: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        Options::parse(&arguments)
    }

    #[test]
    fn a_clock_runs_out() {
        let clock = |left| Allowance::Clock { left, increment: 5 };
        assert_eq!(clock(100).after(40), Some(clock(65)));
        assert_eq!(clock(100).after(101), None);
        assert_eq!(Allowance::Move(7).after(99), Some(Allowance::Move(7)));
    }

    #[test]
    fn arguments_name_a_run_or_a_match() {
        let run = parse("run.json --pairs 7").unwrap();
        assert!(run.trial.is_none() && run.pairs == 7);
        let trial = parse("--match window=20:fade=200 --nodes 500").unwrap();
        assert!(trial.trial.is_some() && trial.allowance == Allowance::Move(500));
        let screen = parse("--screen run.json window=20,fade=200 --pairs 9").unwrap();
        assert!(screen.screen.is_some() && screen.pairs == 9);
        let clock = parse("run.json --clock 9000+70 --only time_,window").unwrap();
        let (left, increment) = (9000, 70);
        assert_eq!(clock.allowance, Allowance::Clock { left, increment });
        assert_eq!(clock.only, ["time_", "window"]);
        assert!(parse("run.json --clock 9000").is_none());
        assert!(parse("--screen run.json").is_none());
        assert!(parse("").is_none());
        assert!(parse("--match").is_none());
        assert!(parse("run.json --pears 7").is_none());
    }
}
