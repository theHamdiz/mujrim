use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use ateed::network::Weights;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use mujrim_distill::stream::{Finder, Ledger, Stream};
use mujrim_distill::{drill, model, rules, stream, train};
use updater::corpus;

fn main() -> ExitCode {
    match run(&command().get_matches()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn command() -> Command {
    let data = Arg::new("data")
        .long("data")
        .value_name("DIR")
        .default_value(corpus::CORPUS_DIR)
        .value_parser(value_parser!(PathBuf))
        .help("Where `mujrim train corpus` puts its files");
    let threads = Arg::new("threads")
        .long("threads")
        .default_value("12")
        .value_parser(value_parser!(usize))
        .help("Threads that prepare positions");
    let run = Arg::new("run")
        .required(true)
        .value_parser(value_parser!(PathBuf))
        .help("Directory of the training run");
    Command::new("mujrim-distill")
        .about("Trains the Ateed network on positions scored by a stronger teacher")
        .subcommand_required(true)
        .subcommand(
            Command::new("train")
                .about("Starts a run, or continues it after its last checkpoint")
                .arg(run)
                .arg(
                    Arg::new("superbatches")
                        .long("superbatches")
                        .default_value("100")
                        .value_parser(value_parser!(usize))
                        .help("Length of a new run, in units of 100 million positions"),
                )
                .arg(
                    Arg::new("from")
                        .long("from")
                        .value_name("CHECKPOINT")
                        .value_parser(value_parser!(PathBuf))
                        .help("Weights that a new run begins with"),
                )
                .arg(
                    Arg::new("peak-rate")
                        .long("peak-rate")
                        .value_parser(value_parser!(f32))
                        .help("Highest learning rate of a new run"),
                )
                .arg(
                    Arg::new("seed")
                        .long("seed")
                        .value_parser(value_parser!(u64))
                        .help("Picks other positions than runs with another number"),
                )
                .args([data.clone(), threads.clone()]),
        )
        .subcommand(
            Command::new("test")
                .about("Measures networks on positions that new runs never train on")
                .arg(
                    Arg::new("networks")
                        .required(true)
                        .num_args(1..)
                        .value_parser(value_parser!(PathBuf))
                        .help("Network files"),
                )
                .args([data.clone(), threads.clone()]),
        )
        .subcommand(
            Command::new("rules")
                .about("Fits the points of the hand-written evaluation of mujrim-hce")
                .arg(
                    Arg::new("source")
                        .required(true)
                        .value_parser(value_parser!(PathBuf))
                        .help("The file to write: crates/mujrim-hce/src/weights.rs"),
                )
                .arg(
                    Arg::new("positions")
                        .long("positions")
                        .default_value("30000000")
                        .value_parser(value_parser!(usize))
                        .help("How many positions to fit to"),
                )
                .arg(
                    Arg::new("rounds")
                        .long("rounds")
                        .default_value("4")
                        .value_parser(value_parser!(usize))
                        .help("How often to use each of them"),
                )
                .arg(
                    Arg::new("afresh")
                        .long("afresh")
                        .action(ArgAction::SetTrue)
                        .help("Begins with the material alone"),
                )
                .args([data.clone(), threads.clone()]),
        )
        .subcommand(
            Command::new("data")
                .about("Measures how fast positions can be prepared")
                .args([data.clone(), threads.clone()]),
        )
        .subcommand(drill_command().args([data, threads]))
}

fn number(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .value_parser(value_parser!(u64).range(1..))
        .help(help)
}

fn engine(name: &'static str, help: &'static str) -> Arg {
    Arg::new(name)
        .long(name)
        .value_name("ENGINE")
        .value_parser(value_parser!(PathBuf))
        .help(help)
}

fn drill_command() -> Command {
    Command::new("drill")
        .about("Lets a network learn from its games against stronger engines, or goes on with it")
        .arg(
            Arg::new("folder")
                .required(true)
                .value_parser(value_parser!(PathBuf))
                .help("Directory of the drill"),
        )
        .arg(
            Arg::new("student")
                .long("student")
                .value_name("CHECKPOINT")
                .value_parser(value_parser!(PathBuf))
                .help("The checkpoint to improve"),
        )
        .arg(
            engine(
                "teacher",
                "An engine to play against; give it again for more",
            )
            .action(ArgAction::Append),
        )
        .arg(engine(
            "judge",
            "The engine that scores the positions [default: the first teacher]",
        ))
        .arg(engine(
            "stranger",
            "An engine that teaches nothing, for the last check",
        ))
        .arg(number("games", "Games to play and learn from"))
        .arg(number("play-nodes", "Nodes for a move of these games"))
        .arg(number("judge-nodes", "Nodes for the score of a position"))
        .arg(number(
            "match-games",
            "Most games between the old and the new network",
        ))
        .arg(number("match-nodes", "Nodes for a move of these"))
        .arg(number(
            "stranger-games",
            "Games of each network in the last check",
        ))
        .arg(number(
            "seed",
            "Picks other openings than drills with another number",
        ))
}

fn finder(args: &ArgMatches) -> Finder {
    let directory = args.get_one::<PathBuf>("data").cloned().unwrap_or_default();
    Arc::new(move || {
        let files = corpus::ready_files(&directory);
        files.into_iter().map(|(path, _)| path).collect()
    })
}

fn run(args: &ArgMatches) -> Result<(), String> {
    let (name, args) = args.subcommand().ok_or("a command is needed")?;
    let threads = *args.get_one::<usize>("threads").unwrap_or(&1);
    if name == "data" {
        return measure(finder(args), threads);
    }
    if name == "test" {
        let networks = args.get_many::<PathBuf>("networks").unwrap_or_default();
        return test(networks, &finder(args)(), threads);
    }
    if name == "rules" {
        return fit_rules(args, threads);
    }
    let stop = stop_on_signal()?;
    if name == "drill" {
        return run_drill(args, threads, &stop);
    }
    let directory = args.get_one::<PathBuf>("run").ok_or("a run is needed")?;
    let plan = train::plan(directory, &new_plan(args))?;
    train::train(directory, &plan, finder(args), threads, &stop)
}

/// Set by the first Ctrl-C, or by a signal that asks the program to end.
fn stop_on_signal() -> Result<Arc<AtomicBool>, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    ctrlc::set_handler(move || {
        if flag.swap(true, Ordering::Relaxed) {
            std::process::exit(130);
        }
        eprintln!("Stopping as soon as everything is saved. Once more to stop at once.");
    })
    .map_err(|error| error.to_string())?;
    Ok(stop)
}

fn new_drill(args: &ArgMatches) -> drill::Plan {
    let path = |name| args.get_one::<PathBuf>(name).cloned();
    let usual = drill::Plan::default();
    let number = |name, usual| args.get_one::<u64>(name).copied().unwrap_or(usual);
    drill::Plan {
        student: path("student").unwrap_or_default(),
        teachers: args
            .get_many("teacher")
            .map(|engines| engines.cloned().collect())
            .unwrap_or_default(),
        judge: path("judge"),
        stranger: path("stranger"),
        seed: number("seed", usual.seed),
        games: number("games", usual.games),
        play_nodes: number("play-nodes", usual.play_nodes),
        judge_nodes: number("judge-nodes", usual.judge_nodes),
        match_games: number("match-games", usual.match_games),
        match_nodes: number("match-nodes", usual.match_nodes),
        stranger_games: number("stranger-games", usual.stranger_games),
        ..usual
    }
}

fn run_drill(args: &ArgMatches, threads: usize, stop: &AtomicBool) -> Result<(), String> {
    let folder = args
        .get_one::<PathBuf>("folder")
        .ok_or("a folder is needed")?;
    let plan = drill::plan(folder, || new_drill(args))?;
    let say = |line: &str| println!("{line}");
    let Some(verdict) = drill::run(folder, &plan, finder(args), threads, stop, &say)? else {
        println!("Stopped. The same command continues.");
        return Ok(());
    };
    if let Some(score) = verdict.duel {
        println!(
            "New against old: {:+.1} Elo ({:+.1} to {:+.1}) after {} games",
            score.elo, score.low, score.high, score.games
        );
    }
    match (verdict.reason, verdict.network) {
        (Some(reason), _) => println!("The new network was not kept: {reason}."),
        (None, Some(network)) => println!("The new network is better: {}", network.display()),
        (None, None) => println!("The new network is better."),
    }
    Ok(())
}

/// What a new run does. One that exists already keeps its own plan.
fn new_plan(args: &ArgMatches) -> train::Plan {
    let mut wanted = train::Plan {
        test_files: finder(args)(),
        start: args.get_one("from").cloned(),
        ..train::Plan::default()
    };
    if let Some(&seed) = args.get_one("seed") {
        wanted.stream.seed = seed;
    }
    if let Some(&rate) = args.get_one("peak-rate") {
        wanted.peak_rate = rate;
    }
    if let Some(&superbatches) = args.get_one("superbatches") {
        wanted.superbatches = superbatches;
    }
    wanted
}

/// Fits the hand-written evaluation and writes its points as source.
fn fit_rules(args: &ArgMatches, threads: usize) -> Result<(), String> {
    let path = args
        .get_one::<PathBuf>("source")
        .ok_or("a file is needed")?;
    let wanted = *args.get_one::<usize>("positions").unwrap_or(&0);
    let settings = train::Plan::default();
    let stream = Stream::new(settings.stream, threads, finder(args), None)?;
    let mut records = Vec::with_capacity(wanted);
    stream::run(stream, &Ledger::default(), |block| {
        records.extend_from_slice(&block[..block.len().min(wanted - records.len())]);
        println!("{:.1} million positions", records.len() as f64 / 1e6);
        records.len() >= wanted
    })?;
    let plan = rules::Plan {
        rounds: *args.get_one("rounds").unwrap_or(&1),
        threads,
        rate: 2.0,
        result_share: settings.result_share,
        afresh: args.get_flag("afresh"),
    };
    let text = rules::fit(&records, &plan, |line| println!("{line}"));
    std::fs::write(path, text).map_err(|error| format!("{}: {error}", path.display()))
}

/// Prints the error of every network on every file, in thousandths.
fn test<'a>(
    networks: impl Iterator<Item = &'a PathBuf>,
    files: &[PathBuf],
    threads: usize,
) -> Result<(), String> {
    let plan = train::Plan::default();
    let mut parts = Vec::new();
    for file in files {
        let positions = stream::held_out(&plan.stream, file, train::TEST_POSITIONS)?;
        println!(
            "{:3}  {:7}  {}",
            parts.len() + 1,
            positions.len(),
            file.display()
        );
        parts.push(positions);
    }
    for path in networks {
        let named = |error: String| format!("{}: {error}", path.display());
        let content = std::fs::read(path).map_err(|error| named(error.to_string()))?;
        let weights = Weights::from_bytes(&content).map_err(named)?;
        let errors: Vec<_> = parts
            .iter()
            .map(|part| 1e3 * model::error(&weights, part, plan.result_share, threads))
            .collect();
        let columns: String = errors.iter().map(|error| format!("{error:7.3}")).collect();
        println!("{columns}  {}", path.display());
    }
    Ok(())
}

/// Prepares batches as training would and throws them away.
fn measure(find: Finder, threads: usize) -> Result<(), String> {
    use bullet_trainer::run::{DefaultDevice, HostPool};

    let plan = train::Plan::default();
    let start = Instant::now();
    let stream = Stream::new(plan.stream, threads, find, None)?;
    println!("Files opened after {:.1} s", start.elapsed().as_secs_f64());
    let mapper = model::mapper(plan.result_share);
    let device = DefaultDevice::new(0).map_err(|error| format!("{error:?}"))?;
    let pool = HostPool::new(device);
    let half = u8::try_from(threads / 2).unwrap_or(u8::MAX).max(1);
    let (mut blocks, mut count, mut mapping) = (0, 0, 0.0);
    let start = Instant::now();
    let mut result = Ok(());
    stream::run(stream, &Ledger::default(), |records| {
        let mapped = Instant::now();
        for batch in records.chunks_exact(plan.batch_size) {
            if let Err(error) = mapper.map(&pool, batch, Default::default(), half) {
                result = Err(format!("{error:?}"));
                return true;
            }
        }
        mapping += mapped.elapsed().as_secs_f64();
        count += records.len();
        blocks += 1;
        println!(
            "block {blocks}: {:.1} million positions; {:.2} million a second, inputs alone {:.2}",
            records.len() as f64 / 1e6,
            count as f64 / 1e6 / start.elapsed().as_secs_f64(),
            count as f64 / 1e6 / mapping
        );
        blocks == 4
    })?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(line: &str) -> train::Plan {
        let words = [
            "mujrim-distill",
            "train",
            "run",
            "--data",
            "/no/such/folder",
        ];
        let words = words.into_iter().chain(line.split_whitespace());
        let matches = command().get_matches_from(words);
        new_plan(matches.subcommand().unwrap().1)
    }

    #[test]
    fn a_drill_takes_several_teachers() {
        let line = "mujrim-distill drill folder --student best --teacher one --teacher two \
                    --stranger three --games 50 --seed 9";
        let matches = command().get_matches_from(line.split_whitespace());
        let plan = new_drill(matches.subcommand().unwrap().1);
        let paths = |names: &[&str]| -> Vec<PathBuf> { names.iter().map(PathBuf::from).collect() };
        assert_eq!(plan.teachers, paths(&["one", "two"]));
        assert_eq!(plan.stranger, Some(PathBuf::from("three")));
        assert_eq!((plan.games, plan.seed), (50, 9));
        assert_eq!(plan.judge_nodes, drill::Plan::default().judge_nodes);
    }

    #[test]
    fn options_change_the_plan_of_a_new_run() {
        command().debug_assert();
        let usual = train::Plan::default();
        assert_eq!(plan("").stream.seed, usual.stream.seed);
        let plan = plan("--seed 7 --superbatches 3 --peak-rate 0.25 --from old");
        assert_eq!((plan.stream.seed, plan.superbatches), (7, 3));
        assert!((plan.peak_rate - 0.25).abs() < 1e-6);
        assert_eq!(plan.start, Some(PathBuf::from("old")));
    }
}
