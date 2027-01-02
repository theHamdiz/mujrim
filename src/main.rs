#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

//! `mujrim`, the program for the command line. Our engines are programs of their own, which this
//! one finds: without a command it becomes the engine that `--backend` names and speaks UCI.

#[cfg(feature = "mimalloc")]
use mimalloc::MiMalloc;

#[cfg(feature = "mimalloc")]
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

mod backend;
mod commands;
#[cfg(feature = "trainer")]
mod training;
mod xboard;

use std::path::PathBuf;

use clap::{Arg, Command, builder::PossibleValuesParser, value_parser};

use backend::Backend;

fn depth(default: &'static str) -> Arg {
    Arg::new("depth")
        .short('d')
        .long("depth")
        .value_name("DEPTH")
        .value_parser(value_parser!(i32).range(1..))
        .default_value(default)
}

fn fen() -> Arg {
    Arg::new("fen")
        .short('f')
        .long("fen")
        .value_name("FEN")
        .help("The position, the start of a game if left out")
}

fn command() -> Command {
    let command = Command::new("mujrim")
        .version(env!("CARGO_PKG_VERSION"))
        .author("Ahmad Hamdi Emara")
        .about("The Mujrim chess engines on the command line")
        .arg(
            Arg::new("backend")
                .long("backend")
                .value_parser(PossibleValuesParser::new(backend::names()))
                .default_value(backend::DEFAULT)
                .global(true)
                .help("The engine to use"),
        )
        .arg(
            Arg::new("engine-path")
                .long("engine-path")
                .value_name("PATH")
                .value_parser(value_parser!(PathBuf))
                .global(true)
                .help("Any UCI engine, in place of the one that --backend names"),
        )
        .subcommand(Command::new("uci").about("Be the engine and speak UCI (the default)"))
        .subcommand(Command::new("xboard").about("Speak XBoard for programs without UCI"))
        .subcommand(
            Command::new("play")
                .about("Play against the engine")
                .arg(depth("5")),
        )
        .subcommand(
            Command::new("analyze")
                .about("Analyze a position")
                .arg(fen().required(true))
                .arg(depth("10")),
        )
        .subcommand(
            Command::new("perft")
                .about("Count the positions after every sequence of moves")
                .arg(depth("5"))
                .arg(fen()),
        )
        .subcommand(
            Command::new("bench")
                .about("Solve the 24 positions of the Bratko-Kopec test")
                .arg(depth("16"))
                .arg(
                    Arg::new("time")
                        .short('t')
                        .long("time")
                        .value_name("MS")
                        .value_parser(value_parser!(u64))
                        .help("Milliseconds for each position, in place of a depth"),
                ),
        );
    #[cfg(feature = "trainer")]
    let command = command.subcommand(training::command());
    command
}

fn run() -> Result<(), String> {
    types::init();
    let matches = command().get_matches();
    let backend = || {
        Backend::find(
            matches
                .get_one::<String>("backend")
                .map_or(backend::DEFAULT, String::as_str),
            matches
                .get_one::<PathBuf>("engine-path")
                .map(PathBuf::as_path),
        )
    };
    match matches.subcommand() {
        Some(("xboard", _)) => xboard::run(&backend()?),
        Some(("play", sub)) => commands::play(&backend()?, sub.get_one("depth").copied().unwrap()),
        Some(("analyze", sub)) => commands::analyze(
            &backend()?,
            sub.get_one::<String>("fen").unwrap(),
            sub.get_one("depth").copied().unwrap(),
        ),
        Some(("perft", sub)) => commands::perft(
            sub.get_one::<i32>("depth").unwrap().unsigned_abs(),
            sub.get_one::<String>("fen").map(String::as_str),
        ),
        Some(("bench", sub)) => commands::bench(
            &backend()?,
            sub.get_one("depth").copied().unwrap(),
            sub.get_one("time").copied(),
        ),
        #[cfg(feature = "trainer")]
        Some(("train", sub)) => training::run(sub),
        _ => backend()?.hand_over(),
    }
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_is_well_formed() {
        command().debug_assert();
    }

    #[test]
    fn a_command_takes_the_engine_before_or_after_it() {
        for line in [
            ["mujrim", "--backend", "ateed", "bench"],
            ["mujrim", "bench", "--backend", "ateed"],
        ] {
            let matches = command().try_get_matches_from(line).unwrap();
            assert_eq!(matches.get_one::<String>("backend").unwrap(), "ateed");
        }
        assert!(
            command()
                .try_get_matches_from(["mujrim", "--backend", "native"])
                .is_err()
        );
        assert!(
            command()
                .try_get_matches_from(["mujrim", "bench", "-d", "0"])
                .is_err()
        );
    }
}
