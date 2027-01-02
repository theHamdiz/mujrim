#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

//! Keeps Mujrim up to date from its releases on GitHub.
//!
//! Commands:
//! - `check`   says whether there is a newer release
//! - `update`  puts the newest release in the place of this one
//! - `install` and `uninstall` put a package that was unpacked on this computer and take it off
//! - `engines` lists the engines of other authors and downloads their newest releases
//! - `nnue` and `syzygy` download networks and endgame tables

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, Command};
use mujrim_updater::packages;
use mujrim_updater::setup::Places;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    let matches = Command::new("Mujrim Updater")
        .version(VERSION)
        .author("Ahmad Hamdi Emara")
        .about("Keeps Mujrim up to date from its releases on GitHub")
        .subcommand(Command::new("check").about("Say whether there is a newer release"))
        .subcommand(
            Command::new("update")
                .about("Put the newest release in the place of this one")
                .arg(
                    Arg::new("dir")
                        .short('d')
                        .long("dir")
                        .help("Folder of the package (default: the one this program is in)"),
                ),
        )
        .subcommand(
            Command::new("install")
                .about("Put an unpacked release on this computer, for this person only")
                .arg(
                    Arg::new("package")
                        .required(true)
                        .help("The unpacked folder"),
                )
                .arg(
                    Arg::new("dir")
                        .short('d')
                        .long("dir")
                        .required(true)
                        .help("Where it should go"),
                ),
        )
        .subcommand(
            Command::new("uninstall")
                .about("Take Mujrim off this computer. Asks about games and settings")
                .arg(
                    Arg::new("all")
                        .long("all")
                        .action(ArgAction::SetTrue)
                        .conflicts_with("keep")
                        .help("Delete games, settings and downloads as well, without a question"),
                )
                .arg(
                    Arg::new("keep")
                        .long("keep")
                        .action(ArgAction::SetTrue)
                        .help("Keep games, settings and downloads, without a question"),
                )
                .arg(
                    Arg::new("dir")
                        .short('d')
                        .long("dir")
                        .help("Folder of the package (default: the one this program is in)"),
                ),
        )
        .subcommand(
            Command::new("engines")
                .about("Download the newest engines of other authors. Without a name it lists them")
                .arg(
                    Arg::new("wanted")
                        .num_args(0..)
                        .help("Names, numbers of the list, or 'all'"),
                ),
        )
        .subcommand(
            Command::new("syzygy")
                .about("Download Syzygy endgame tablebases")
                .arg(
                    Arg::new("pieces")
                        .short('p')
                        .long("pieces")
                        .help("Max pieces: 5 (~939 MiB), 6 (~149 GiB), 7 (~16.7 TiB)")
                        .default_value("5")
                        .value_parser(["5", "6", "7"]),
                )
                .arg(
                    Arg::new("dir")
                        .short('d')
                        .long("dir")
                        .help("Output directory (default: ./syzygy/)")
                        .default_value(mujrim_updater::syzygy::DEFAULT_SYZYGY_DIR),
                ),
        )
        .subcommand(
            Command::new("nnue")
                .about("Download NNUE neural network weights")
                .arg(
                    Arg::new("network")
                        .short('n')
                        .long("network")
                        .help("Specific network to download (or 'all'/'list')")
                        .default_value("all"),
                )
                .arg(
                    Arg::new("dir")
                        .short('d')
                        .long("dir")
                        .help("Output directory (default: ./nnue/)")
                        .default_value(mujrim_updater::nnue::DEFAULT_NNUE_DIR),
                ),
        )
        .get_matches();

    match matches.subcommand() {
        Some(("update", sub)) => finish(cmd_update(folder(sub))),
        Some(("install", sub)) => {
            let package = sub.get_one::<String>("package").map(PathBuf::from);
            finish(cmd_install(&package.unwrap_or_default(), folder(sub)));
        }
        Some(("uninstall", sub)) => {
            let everything = match (sub.get_flag("all"), sub.get_flag("keep")) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            };
            finish(cmd_uninstall(folder(sub), everything));
        }
        Some(("engines", sub)) => {
            let wanted = sub.get_many::<String>("wanted").unwrap_or_default();
            let wanted: Vec<_> = wanted.map(String::as_str).collect();
            finish(cmd_engines(&wanted.join(" ")));
        }
        Some(("syzygy", sub)) => {
            let pieces = sub.get_one::<String>("pieces").unwrap();
            let dir = sub.get_one::<String>("dir").unwrap();
            cmd_syzygy(pieces, dir);
        }
        Some(("nnue", sub)) => {
            let network = sub.get_one::<String>("network").unwrap();
            let dir = sub.get_one::<String>("dir").unwrap();
            cmd_nnue(network, dir);
        }
        _ => finish(cmd_check()),
    }
}

/// The folder that was named, or the one this program lies in.
fn folder(of: &clap::ArgMatches) -> Result<PathBuf, String> {
    of.get_one::<String>("dir")
        .map(PathBuf::from)
        .or_else(packages::home)
        .ok_or_else(|| {
            "This program did not come with a release. Name the folder of one with --dir."
                .to_owned()
        })
}

fn finish(result: Result<(), String>) {
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn cmd_install(package: &Path, home: Result<PathBuf, String>) -> Result<(), String> {
    let home = home?;
    let done = Places::of_this_person()?.install(package, &home, VERSION)?;
    for remark in &done.remarks {
        eprintln!("{remark}");
    }
    println!("Mujrim {VERSION} is in {}", home.display());
    if !done.commands.is_empty() {
        println!("Commands: {}", done.commands.join(", "));
        let path = std::env::var_os("PATH").unwrap_or_default();
        if !std::env::split_paths(&path).any(|folder| folder == done.folder) {
            println!(
                "They are in {}, which is not in your PATH.",
                done.folder.display()
            );
        }
    }
    Ok(())
}

/// Fetches the engines that are asked for, or lists those there are.
fn cmd_engines(wanted: &str) -> Result<(), String> {
    use mujrim_updater::engines::{self, Outcome};

    let folder = Places::of_this_person()?.engines();
    let chosen = engines::chosen(wanted)?;
    if chosen.is_empty() {
        for (at, engine) in engines::offered().enumerate() {
            let here = engine
                .installed(&folder)
                .map_or_else(String::new, |known| format!(", here: {}", known.release));
            println!(
                "{:>2}  {:<12} {:>3} MB  {}{here}",
                at + 1,
                engine.name,
                engine.megabytes,
                engine.licence
            );
        }
        return Ok(());
    }
    let shows_progress = std::io::stderr().is_terminal();
    let never = std::sync::atomic::AtomicBool::new(false);
    let mut missing = Vec::new();
    for engine in chosen {
        println!(
            "Downloading {}, about {} MB, from github.com/{}",
            engine.name, engine.megabytes, engine.repository
        );
        let mut last = None;
        let on_progress = |done: u64, all: Option<u64>| {
            let percent = all.map(|all| done.saturating_mul(100) / all.max(1));
            if shows_progress && percent != last {
                last = percent;
                eprint!("\r{} %", percent.unwrap_or_default());
            }
        };
        let outcome = engine.fetch(&folder, on_progress, &never);
        if shows_progress {
            eprint!("\r");
        }
        match outcome {
            Ok(Outcome::Fetched(new)) => println!("{} is here: {}", engine.name, new.release),
            Ok(Outcome::Current(new)) => {
                println!("{} is the newest already: {}", engine.name, new.release);
            }
            Err(error) => {
                eprintln!("{error}");
                missing.push(engine.name);
            }
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let names = missing.join(" ");
    Err(format!(
        "Did not arrive: {names}. To try again: mujrim-updater engines {names}"
    ))
}

/// Without an answer in `everything` it asks whether games and settings should go as well.
fn cmd_uninstall(home: Result<PathBuf, String>, everything: Option<bool>) -> Result<(), String> {
    let home = home?;
    let remove = |everything| -> Result<String, String> {
        let left = Places::of_this_person()?.remove(&home, everything)?;
        let mut text = "Mujrim is gone.".to_owned();
        if !left.is_empty() {
            text.push_str(" Your own files are still in:");
        }
        for path in left {
            text.push_str(&format!("\n{}", path.display()));
        }
        Ok(text)
    };
    let answer = match everything {
        Some(everything) => remove(everything),
        // There is nothing to ask about, and the error says so.
        None if !packages::is_installed(&home) => remove(false),
        None => match asked(QUESTION) {
            Some(everything) => {
                let answer = remove(everything);
                // Whoever was asked in a window reads the answer in one.
                #[cfg(windows)]
                mujrim_updater::windows::tell(answer.as_deref().unwrap_or_else(|error| error));
                answer
            }
            None => Ok("Nothing was removed.".to_owned()),
        },
    };
    println!("{}", answer?);
    Ok(())
}

const QUESTION: &str = "Delete your games, settings and downloads as well?";

/// The answer of the person, or `None` when they would rather keep Mujrim. This program has no
/// terminal on Windows, where the settings start it.
#[cfg(windows)]
fn asked(question: &str) -> Option<bool> {
    use mujrim_updater::windows::{Answer, ask};

    match ask(&format!("Mujrim will be removed. {question}")) {
        Answer::Yes => Some(true),
        Answer::No => Some(false),
        Answer::Cancel => None,
    }
}

/// The answer of the person. The input may be a script, so the terminal itself is asked, and
/// without one everything is kept.
#[cfg(unix)]
fn asked(question: &str) -> Option<bool> {
    use std::io::{BufRead, BufReader};

    let terminal = std::fs::File::options()
        .read(true)
        .write(true)
        .open("/dev/tty");
    let Ok(mut terminal) = terminal else {
        return Some(false);
    };
    let mut answer = String::new();
    let _ = write!(terminal, "{question} [y/N] ");
    let _ = BufReader::new(terminal).read_line(&mut answer);
    Some(matches!(answer.trim(), "y" | "Y" | "yes" | "Yes"))
}

fn cmd_syzygy(pieces: &str, dir: &str) {
    use mujrim_updater::syzygy::*;

    let piece_set = match pieces {
        "6" => SyzygyPieceSet::Extended,
        "7" => SyzygyPieceSet::Full,
        _ => SyzygyPieceSet::Standard,
    };

    let dest = std::path::PathBuf::from(dir);

    println!("╔══════════════════════════════════════╗");
    println!("║   Syzygy Tablebase Downloader        ║");
    println!("╚══════════════════════════════════════╝");
    println!();
    println!("  Piece set:   {} ", piece_set);
    println!("  Destination: {}", dest.display());

    let tables = table_names(piece_set);
    println!(
        "  Tables:      {} ({} files)",
        tables.len(),
        tables.len() * 2
    );
    println!();

    let progress: Option<ProgressCallback> =
        Some(Box::new(|idx, total, name, status| match status {
            DownloadStatus::Skipped => println!("  [{idx}/{total}] skip {name}"),
            DownloadStatus::Downloading => print!("  [{idx}/{total}] downloading {name} ..."),
            DownloadStatus::Done => println!(" done"),
            DownloadStatus::Failed(e) => println!(" FAILED: {e}"),
        }));

    match download_tables(&dest, piece_set, progress) {
        Ok(summary) => {
            println!();
            println!("  ✓ Download complete!");
            println!("    Downloaded: {}", summary.downloaded);
            println!("    Skipped:    {}", summary.skipped);
            println!("    Failed:     {}", summary.failed);

            let usage = disk_usage(&dest);
            let usage_mb = usage as f64 / (1024.0 * 1024.0);
            println!("    Disk usage: {:.1} MB", usage_mb);
            println!("    Path:       {}", summary.target_dir.display());
            println!();
            println!(
                "  To use: setoption name SyzygyPath value {}",
                dest.display()
            );
        }
        Err(e) => {
            eprintln!("  ✗ Download failed: {e}");
        }
    }
}

fn cmd_nnue(network: &str, dir: &str) {
    use mujrim_updater::nnue::*;

    let dest = std::path::PathBuf::from(dir);

    println!("╔══════════════════════════════════════╗");
    println!("║   NNUE Network Downloader            ║");
    println!("╚══════════════════════════════════════╝");
    println!();

    if network == "list" {
        println!("  Available NNUE networks:");
        println!();
        for (i, net) in NETWORKS.iter().enumerate() {
            let size_mb = net.approx_size as f64 / (1024.0 * 1024.0);
            let installed = dest.join(net.filename).exists();
            let marker = if installed { "✓" } else { " " };
            println!(
                "  {marker} [{i}] {:<20} ({:<30}  ~{:.1} MB)",
                net.name, net.architecture, size_mb
            );
            println!("        Engine: {}  File: {}", net.engine, net.filename);
        }
        println!();

        let files = list_network_files(&dest);
        if !files.is_empty() {
            let usage = disk_usage(&dest);
            let usage_mb = usage as f64 / (1024.0 * 1024.0);
            println!(
                "  Installed in {}: {} files ({:.1} MB)",
                dest.display(),
                files.len(),
                usage_mb
            );
        } else {
            println!("  No networks installed in {}", dest.display());
        }
        println!();
        println!("  To download all: mujrim-updater nnue");
        println!("  To download one: mujrim-updater nnue -n \"Akimbo 1024\"");
        return;
    }

    println!("  Destination: {}", dest.display());
    println!();

    if network == "all" {
        println!("  Downloading all {} networks...", NETWORKS.len());
        println!();

        let progress: Option<ProgressCallback> = Some(Box::new(|name, status| match status {
            DownloadStatus::Skipped => println!("  ⊘ {name} (already exists)"),
            DownloadStatus::Downloading(size) => {
                let mb = size as f64 / (1024.0 * 1024.0);
                print!("  ↓ {name} (~{:.1} MB) ...", mb);
            }
            DownloadStatus::Done => println!(" ✓"),
            DownloadStatus::Failed(e) => println!(" ✗ {e}"),
        }));

        match download_all(&dest, progress) {
            Ok(summary) => {
                println!();
                println!("  ✓ Download complete!");
                println!("    Downloaded: {}", summary.downloaded);
                println!("    Failed:     {}", summary.failed);

                let usage = disk_usage(&dest);
                let usage_mb = usage as f64 / (1024.0 * 1024.0);
                println!("    Disk usage: {:.1} MB", usage_mb);
                println!("    Path:       {}", summary.target_dir.display());
            }
            Err(e) => {
                eprintln!("  ✗ Download failed: {e}");
            }
        }
    } else {
        // Find matching network by name (case-insensitive partial match)
        let net = NETWORKS.iter().find(|n| {
            n.name.to_lowercase().contains(&network.to_lowercase())
                || n.filename.to_lowercase().contains(&network.to_lowercase())
        });

        match net {
            Some(net_info) => {
                let size_mb = net_info.approx_size as f64 / (1024.0 * 1024.0);
                println!(
                    "  Network: {} ({}, ~{:.1} MB)",
                    net_info.name, net_info.architecture, size_mb
                );
                println!();

                let progress: Option<ProgressCallback> =
                    Some(Box::new(|name, status| match status {
                        DownloadStatus::Skipped => println!("  ⊘ {name} (already exists)"),
                        DownloadStatus::Downloading(_) => print!("  ↓ Downloading {name} ..."),
                        DownloadStatus::Done => println!(" ✓"),
                        DownloadStatus::Failed(e) => println!(" ✗ {e}"),
                    }));

                match download_network(net_info, &dest, progress.as_ref()) {
                    Ok(_) => {
                        println!();
                        println!("  ✓ Saved to: {}/{}", dest.display(), net_info.filename);
                        println!(
                            "  To use: setoption name EvalFile value {}/{}",
                            dest.display(),
                            net_info.filename
                        );
                    }
                    Err(e) => {
                        eprintln!("  ✗ Download failed: {e}");
                    }
                }
            }
            None => {
                eprintln!("  ✗ Unknown network: {network}");
                eprintln!("  Use 'mujrim-updater nnue -n list' to see available networks.");
            }
        }
    }
}

fn cmd_check() -> Result<(), String> {
    let newest = packages::newest()?;
    if newest.is_newer_than(VERSION) {
        println!("Mujrim {} is out, and this is {VERSION}.", newest.version);
        println!("Install it with: mujrim-updater update");
    } else {
        println!("Mujrim {VERSION} is the newest release.");
    }
    Ok(())
}

fn cmd_update(home: Result<PathBuf, String>) -> Result<(), String> {
    let home = home?;
    let newest = packages::newest()?;
    if !newest.is_newer_than(VERSION) {
        println!("Mujrim {VERSION} is the newest release.");
        return Ok(());
    }
    let was_installed = packages::is_installed(&home);
    println!("Downloading {}", newest.file);
    let mut shown = None;
    let places = Places::of_this_person()?;
    let replaced = packages::install(&newest, &home, places.data(), |bytes, total| {
        let percent = total.map(|total| bytes * 100 / total.max(1));
        if percent != shown {
            shown = percent;
            print!("\r{} %", percent.unwrap_or(0));
            // Progress that cannot be shown stops nothing.
            let _ = std::io::stdout().flush();
        }
    })?;
    println!();
    // A package that was only unpacked somewhere stays as unknown to the system as it was.
    if was_installed {
        let done = places.make_known(&home, &newest.version)?;
        for remark in &done.remarks {
            eprintln!("{remark}");
        }
    }
    println!(
        "Mujrim {} is in {} ({replaced} files). Start the app again to use it.",
        newest.version,
        home.display()
    );
    Ok(())
}
