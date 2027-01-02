//! `mujrim train`: the commands for training data.

use std::any::Any;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

use clap::builder::ValueParser;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use trainer::config::{self, DatagenConfig, LabelConfig, SelfplayConfig};
use trainer::dataset::{self, relocate_datagen_output};
use trainer::formats::DatasetFormat;
use trainer::progress::{JobProgress, REPORT_INTERVAL, emit_progress};
use trainer::{catalog, corpus, datagen, ingest, uci_selfplay};

fn option(name: &'static str, value: &'static str, help: &'static str) -> Arg {
    Arg::new(name).long(name).value_name(value).help(help)
}

fn number(
    name: &'static str,
    parser: impl Into<ValueParser>,
    default: &'static str,
    help: &'static str,
) -> Arg {
    option(name, "N", help)
        .value_parser(parser.into())
        .default_value(default)
}

fn output(help: &'static str) -> Arg {
    option("output", "PATH", help).short('o')
}

fn engine() -> Arg {
    option(
        "engine",
        "PATH",
        "The UCI engine, for example an official Stockfish",
    )
    .required(true)
}

fn format() -> Arg {
    option("format", "text|plain|binpack", "How positions are written")
        .value_parser(DatasetFormat::parse)
        .default_value("text")
}

fn hash() -> Arg {
    number(
        "hash",
        value_parser!(u32),
        "16",
        "Megabytes of hash for each engine",
    )
}

pub fn command() -> Command {
    Command::new("train")
        .about("Training data: self-play, downloads, decoding and mixing")
        .subcommand_required(true)
        .subcommand(
            Command::new("datagen")
                .about("Let our own engine play itself and add the positions to a file")
                .arg(
                    number(
                        "games",
                        value_parser!(u64),
                        "1",
                        "Play no more games than this",
                    )
                    .short('g'),
                )
                .arg(
                    option("positions", "N", "Stop after this many new positions")
                        .value_parser(value_parser!(u64)),
                )
                .arg(
                    number(
                        "depth",
                        value_parser!(i32).range(1..),
                        "6",
                        "Depth of every search",
                    )
                    .short('d'),
                )
                .arg(output("The file that grows").default_value("gendata/data.txt"))
                .arg(format()),
        )
        .subcommand(
            Command::new("fetch")
                .about("Download a data set, unpack and decode it")
                .arg(option("id", "ID", "An id of `mujrim train catalog`"))
                .arg(option(
                    "url",
                    "URL",
                    "The file, needed where the id stands for a whole folder",
                ))
                .arg(output("Where to, continued if it is there in part")),
        )
        .subcommand(passed_on(
            "network",
            "Train the Ateed network, or go on with a run (`mujrim-distill train`)",
        ))
        .subcommand(passed_on(
            "drill",
            "Let a trained network learn from stronger engines (`mujrim-distill drill`)",
        ))
        .subcommand(Command::new("catalog").about("List the data sets that `fetch` knows"))
        .subcommand(
            Command::new("corpus")
                .about("Show or grow the training data scored by Leela")
                .arg(
                    option("stage", "N", "Download every stage up to N")
                        .value_parser(value_parser!(usize))
                        .conflicts_with("next"),
                )
                .arg(
                    Arg::new("next")
                        .long("next")
                        .action(ArgAction::SetTrue)
                        .help("Download the next stage, which about doubles the data"),
                )
                .arg(
                    Arg::new("verify")
                        .long("verify")
                        .action(ArgAction::SetTrue)
                        .help("Check the SHA-256 of every file"),
                )
                .arg(option("dir", "DIR", "Where the files are").default_value(corpus::CORPUS_DIR)),
        )
        .subcommand(
            Command::new("decode")
                .about("Unpack and decode a file into positions to train on")
                .arg(
                    option(
                        "input",
                        "PATH",
                        "Text, plain, MJBP or PGN, also as gz or zst",
                    )
                    .short('i')
                    .required(true),
                )
                .arg(output("The positions").default_value("data.txt"))
                .arg(format()),
        )
        .subcommand(
            Command::new("merge")
                .about("Mix several files in the given proportions")
                .arg(
                    option("data", "PATH[,PATH]", "The files")
                        .short('d')
                        .required(true),
                )
                .arg(
                    option("mix", "W[,W]", "A weight for each of them, 1 if left out")
                        .default_value(""),
                )
                .arg(number("seed", value_parser!(u64), "1", "Seed of the order"))
                .arg(output("The mixture").default_value("mix.txt"))
                .arg(format()),
        )
        .subcommand(
            Command::new("selfplay")
                .about("Let a UCI engine play itself and add the positions to a file")
                .arg(engine())
                .arg(number(
                    "positions",
                    value_parser!(u64),
                    "2000000",
                    "Stop after this many quiet positions",
                ))
                .arg(number(
                    "nodes",
                    value_parser!(u64),
                    "8000",
                    "Nodes for each move",
                ))
                .arg(
                    option(
                        "workers",
                        "N",
                        "Engines at the same time, half the processors and at most 8 if left out",
                    )
                    .value_parser(value_parser!(usize)),
                )
                .arg(output("The file that grows").default_value("gendata/phase1.txt"))
                .arg(hash())
                .arg(number(
                    "random-plies-min",
                    value_parser!(u32),
                    "8",
                    "Fewest random moves at the start",
                ))
                .arg(number(
                    "random-plies-max",
                    value_parser!(u32),
                    "12",
                    "Most random moves at the start",
                )),
        )
        .subcommand(
            Command::new("label")
                .about("Let a UCI engine score the first moves of a game, or simple tactics")
                .arg(engine())
                .arg(option("suite", "startpos|tactics", "What to score").default_value("startpos"))
                .arg(number(
                    "nodes",
                    value_parser!(u64),
                    "12000",
                    "Nodes for each position",
                ))
                .arg(number(
                    "plies",
                    value_parser!(u32),
                    "2",
                    "How many moves from the start",
                ))
                .arg(output("The positions, in gendata if left out"))
                .arg(hash()),
        )
        .subcommand(
            Command::new("compact")
                .about("Join files of `datagen`, without broken lines and repeated positions")
                .arg(
                    option("data", "PATH[,PATH]", "The files")
                        .short('d')
                        .required(true),
                )
                .arg(output("The clean file").default_value("gendata/data.txt")),
        )
}

/// A command that the trainer carries out. It is a program of its own, built for a GPU.
fn passed_on(name: &'static str, about: &'static str) -> Command {
    Command::new(name).about(about).disable_help_flag(true).arg(
        Arg::new("arguments")
            .num_args(0..)
            .trailing_var_arg(true)
            .allow_hyphen_values(true)
            .value_parser(value_parser!(OsString))
            .help("Passed on as they are; --help lists them"),
    )
}

/// The trainer beside this program or among the runs, and otherwise wherever the shell finds it.
fn trainer_in(folders: &[PathBuf]) -> PathBuf {
    let name = format!("mujrim-distill{}", std::env::consts::EXE_SUFFIX);
    let known = folders.iter().map(|folder| folder.join(&name));
    known
        .into_iter()
        .find(|path| path.is_file())
        .unwrap_or_else(|| name.into())
}

fn pass_on(command: &str, given: &ArgMatches) -> Result<(), String> {
    let beside = std::env::current_exe().ok();
    let beside = beside.as_deref().and_then(Path::parent);
    let places = beside.map(Path::to_path_buf).into_iter();
    let places: Vec<_> = places.chain([PathBuf::from("gendata/ateed")]).collect();
    let trainer = trainer_in(&places);
    let mut call = std::process::Command::new(&trainer);
    call.arg(command)
        .args(given.get_many::<OsString>("arguments").unwrap_or_default());
    become_program(call).map_err(|error| {
        format!(
            "{} could not start ({error}). Build it for your GPU and put it beside mujrim",
            trainer.display()
        )
    })
}

/// The program takes the place of this one, so that Ctrl-C reaches it alone and it can save.
#[cfg(unix)]
fn become_program(mut call: std::process::Command) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    Err(call.exec())
}

#[cfg(not(unix))]
fn become_program(mut call: std::process::Command) -> std::io::Result<()> {
    let status = call.status()?;
    std::process::exit(status.code().unwrap_or(1));
}

/// A value that is required or has a default.
fn value<T: Any + Clone + Send + Sync>(from: &ArgMatches, name: &str) -> T {
    from.get_one::<T>(name)
        .cloned()
        .expect("clap fills in what was left out")
}

fn text<'a>(from: &'a ArgMatches, name: &str) -> Option<&'a str> {
    from.get_one::<String>(name).map(String::as_str)
}

pub fn run(arguments: &ArgMatches) -> Result<(), String> {
    let (name, arguments) = arguments.subcommand().expect("clap asks for a command");
    run_command(name, arguments).map_err(|error| format!("{name} failed: {error}"))
}

fn run_command(name: &str, given: &ArgMatches) -> Result<(), String> {
    match name {
        "datagen" => {
            datagen::generate_data(&DatagenConfig {
                num_games: value(given, "games"),
                num_positions: given.get_one("positions").copied(),
                depth: value(given, "depth"),
                output_path: relocate_datagen_output(&value::<String>(given, "output")),
                format: value::<DatasetFormat>(given, "format").name().to_owned(),
                ..DatagenConfig::default()
            })
            .map_err(|error| error.to_string())?;
        }
        "fetch" => {
            let (url, file) =
                catalog::resolve_fetch_url(text(given, "id"), text(given, "url").unwrap_or(""))?;
            let output = text(given, "output").unwrap_or(&file);
            let report = dataset::fetch_dataset(&url, Path::new(output))?;
            println!(
                "{} positions in {}",
                report.positions,
                report.ready_path.display()
            );
        }
        "catalog" => {
            for offer in catalog::DATASETS {
                println!(
                    "{}\t{}\t{}\t{}",
                    offer.id,
                    offer.kind.as_str(),
                    offer.filename,
                    offer.notes
                );
            }
        }
        "corpus" => run_corpus(given)?,
        "network" => pass_on("train", given)?,
        "drill" => pass_on("drill", given)?,
        "decode" => {
            let output: String = value(given, "output");
            let positions = ingest::decode_to_new(
                Path::new(&value::<String>(given, "input")),
                Path::new(&output),
                value(given, "format"),
            )?;
            println!("{positions} positions in {output}");
        }
        "merge" => {
            let output: String = value(given, "output");
            let positions = ingest::merge_to_new(
                &value::<String>(given, "data"),
                &value::<String>(given, "mix"),
                value(given, "seed"),
                Path::new(&output),
                value(given, "format"),
            )?;
            println!("{positions} positions in {output}");
        }
        "selfplay" => {
            let config = SelfplayConfig {
                engine_path: value(given, "engine"),
                positions: value(given, "positions"),
                nodes: value(given, "nodes"),
                workers: given
                    .get_one("workers")
                    .copied()
                    .unwrap_or_else(config::default_selfplay_workers),
                output_path: relocate_datagen_output(&value::<String>(given, "output")),
                hash_mb: value(given, "hash"),
                random_plies_min: value(given, "random-plies-min"),
                random_plies_max: value(given, "random-plies-max"),
                ..SelfplayConfig::default()
            };
            let report = uci_selfplay::generate_selfplay(&config)?;
            println!(
                "{} positions of {} games in {}: {} repeated, {} games left out, White {}, drawn {}, Black {}",
                report.written,
                report.games,
                config.output_path,
                report.duplicates,
                report.skipped_games,
                report.white,
                report.draw,
                report.black
            );
        }
        "label" => {
            let suite: String = value(given, "suite");
            let usual = format!("gendata/{suite}-suite.txt");
            let config = LabelConfig {
                engine_path: value(given, "engine"),
                nodes: value(given, "nodes"),
                plies: value(given, "plies"),
                output_path: relocate_datagen_output(text(given, "output").unwrap_or(&usual)),
                hash_mb: value(given, "hash"),
                suite,
                ..LabelConfig::default()
            };
            let written = uci_selfplay::label_opening_root(&config)?;
            println!("{written} positions in {}", config.output_path);
        }
        "compact" => {
            let data: String = value(given, "data");
            let output = relocate_datagen_output(&value::<String>(given, "output"));
            let inputs: Vec<_> = data
                .split(',')
                .map(str::trim)
                .filter(|path| !path.is_empty())
                .map(Path::new)
                .collect();
            let report = dataset::compact_datagen_files(&inputs, Path::new(&output))?;
            println!(
                "{} of {} positions in {output}: {} repeated, {} broken, White {}, drawn {}, Black {}",
                report.written,
                report.read,
                report.duplicates,
                report.invalid,
                report.white,
                report.draw,
                report.black
            );
        }
        other => unreachable!("{other} has no command"),
    }
    Ok(())
}

/// Shows, grows or verifies the staged training data.
fn run_corpus(args: &clap::ArgMatches) -> Result<(), String> {
    let dir = std::path::Path::new(
        args.get_one::<String>("dir")
            .map_or(corpus::CORPUS_DIR, String::as_str),
    );
    if args.get_flag("verify") {
        let corrupt = corpus::corrupt_files(dir)?;
        if corrupt.is_empty() {
            println!("{} files match", corpus::ready_files(dir).len());
            return Ok(());
        }
        let names: Vec<_> = corrupt
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        return Err(format!("corrupt files:\n{}", names.join("\n")));
    }

    let target = if args.get_flag("next") {
        Some((corpus::completed_stages(dir) + 1).min(corpus::STAGES.len()))
    } else {
        args.get_one::<usize>("stage").copied()
    };
    if let Some(stage) = target {
        let mut last = Instant::now();
        corpus::fetch_through(
            dir,
            stage,
            |bytes, total| {
                if last.elapsed() >= REPORT_INTERVAL || bytes == total {
                    emit_progress(&JobProgress::fetch(bytes, Some(total)));
                    last = Instant::now();
                }
            },
            |note| eprintln!("{note}"),
        )?;
    }

    let completed = corpus::completed_stages(dir);
    for (index, files) in corpus::STAGES.iter().enumerate() {
        let ready = files.iter().filter(|file| file.is_ready(dir)).count();
        println!(
            "stage {}\t{}/{} files\t{:.0} GB in total{}",
            index + 1,
            ready,
            files.len(),
            corpus::stage_bytes(index + 1) as f64 / 1e9,
            if index < completed { "\tready" } else { "" }
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_left_out_has_a_value() {
        command().debug_assert();
        for line in [
            &["train", "datagen"][..],
            &["train", "merge", "-d", "a,b"],
            &["train", "selfplay", "--engine", "e"],
            &["train", "label", "--engine", "e"],
        ] {
            let matches = command().try_get_matches_from(line).unwrap();
            let (name, given) = matches.subcommand().unwrap();
            match name {
                "datagen" => assert_eq!(value::<u64>(given, "games"), 1),
                "merge" => assert_eq!(value::<u64>(given, "seed"), 1),
                "selfplay" => assert_eq!(value::<u64>(given, "nodes"), 8_000),
                _ => assert_eq!(value::<u32>(given, "plies"), 2),
            }
        }
    }

    #[test]
    fn the_trainer_gets_its_words_as_they_are() {
        let line = [
            "train",
            "drill",
            "gendata/drills/first",
            "--teacher",
            "sf",
            "--help",
        ];
        let matches = command().try_get_matches_from(line).unwrap();
        let (name, given) = matches.subcommand().unwrap();
        let words: Vec<_> = given.get_many::<OsString>("arguments").unwrap().collect();
        assert_eq!(name, "drill");
        assert_eq!(words, line[2..].iter().collect::<Vec<_>>());

        let folder = std::env::temp_dir().join(format!("mujrim-trainer-{}", std::process::id()));
        let missing = trainer_in(std::slice::from_ref(&folder));
        assert_eq!(missing.components().count(), 1, "left to the shell");
        std::fs::create_dir_all(&folder).unwrap();
        let there = folder.join(&missing);
        std::fs::write(&there, "").unwrap();
        let found = trainer_in(&[folder.join("elsewhere"), folder.clone()]);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, there);
    }

    #[test]
    fn nonsense_is_refused_and_not_replaced() {
        for line in [
            &["train"][..],
            &["train", "emit-ateed"],
            &["train", "datagen", "--games", "many"],
            &["train", "decode", "-i", "a", "--format", "book"],
            &["train", "corpus", "--stage", "1", "--next"],
        ] {
            assert!(command().try_get_matches_from(line).is_err(), "{line:?}");
        }
    }
}
