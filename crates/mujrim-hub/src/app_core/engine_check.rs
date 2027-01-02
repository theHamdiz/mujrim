//! Starts an engine once to see whether it answers, loads its network and finds a move.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use mujrim_protocols::{
    AdvertisedUciOption, EngineOptions, EngineSession, Household, ProtocolKind, SearchRequest,
    parse_uci_option_line,
};

use super::{logic, uci_process};

const PATIENCE: Duration = Duration::from_secs(20);

/// How long an engine thinks when its speed is measured.
const SPEED_TEST: Duration = Duration::from_secs(2);

/// What a working engine says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// From its start to its first move.
    pub took: Duration,
    /// Its name with the version, as it gives them.
    pub name: String,
    /// The file of its network. Empty if it is built in and the engine does not name it.
    pub network: String,
    /// The CPU level of the program that ran in the end. Empty if the engine comes in one build.
    pub build: &'static str,
}

/// What is known about an engine file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineHealth {
    Waiting,
    Checking,
    /// It found a move.
    Ready(Facts),
    Failed(String),
}

impl EngineHealth {
    pub fn text(&self) -> String {
        match self {
            Self::Waiting => "Waiting for its check".to_owned(),
            Self::Checking => "Checking…".to_owned(),
            Self::Ready(facts) => format!("Ready in {} ms", facts.took.as_millis().max(1)),
            Self::Failed(reason) => format!("Does not work: {reason}"),
        }
    }

    pub const fn is_settled(&self) -> bool {
        matches!(self, Self::Ready(_) | Self::Failed(_))
    }
}

/// Runs the engine the way an event does.
pub fn check(engine: &Path) -> EngineHealth {
    let started = Instant::now();
    match start_small(engine).and_then(|session| first_move(engine, session)) {
        Ok(build) => {
            let took = started.elapsed();
            let said = introduction(engine).unwrap_or_default();
            EngineHealth::Ready(Facts {
                took,
                name: said.name,
                network: said.network,
                build,
            })
        }
        Err(reason) => {
            // The engine knows best what it is missing.
            let said = introduction(engine).and_then(|said| said.error);
            EngineHealth::Failed(
                said.unwrap_or_else(|| mujrim_study::tournament::short_reason(&reason).to_owned()),
            )
        }
    }
}

/// Whether an engine finds a move with the table and the threads of an event.
pub fn check_for_event(engine: &Path, hash_mb: usize, threads: usize) -> Result<(), String> {
    first_move(engine, start(engine, hash_mb, threads, &[])?).map(|_| ())
}

/// Positions a second on one thread, from the starting position.
pub fn speed(engine: &Path) -> Result<u64, String> {
    let mut session = start_small(engine)?;
    let found = session.search(&SearchRequest {
        movetime: Some(SPEED_TEST),
        ..SearchRequest::depth_only(mujrim_study::opening::START_FEN.to_owned(), 0)
    })?;
    if found.nps > 0 {
        return Ok(found.nps);
    }
    let seconds = SPEED_TEST.as_secs();
    (found.nodes > 0)
        .then(|| found.nodes / seconds)
        .ok_or_else(|| "it does not report its speed".to_owned())
}

fn first_move(engine: &Path, mut session: EngineSession) -> Result<&'static str, String> {
    let start = mujrim_study::opening::START_FEN.to_owned();
    let found = session.search(&SearchRequest::depth_only(start.clone(), 1))?;
    types::init();
    let mut board = types::Board::from_fen(&start)?;
    logic::apply_uci_move(&mut board, &found.best_move)
        .map_err(|_| format!("it answered “{}” instead of a move", found.best_move))?;
    Ok(running_build(engine, session.process_id()))
}

/// A portable build may have started a faster one in its place, which Linux tells.
fn running_build(engine: &Path, process: u32) -> &'static str {
    let program = std::fs::read_link(format!("/proc/{process}/exe")).unwrap_or_default();
    match program.extension().and_then(|level| level.to_str()) {
        Some("avx512") => "AVX-512",
        Some("avx2") => "AVX2",
        _ if engine.with_extension("avx2").is_file() => "portable",
        _ => "",
    }
}

/// What an engine says about itself before it plays.
#[derive(Debug, Default, PartialEq, Eq)]
struct Introduction {
    name: String,
    network: String,
    error: Option<String>,
}

fn introduction(engine: &Path) -> Option<Introduction> {
    ask(engine).map(|answer| parse_introduction(&answer))
}

/// The network an engine says it plays with, and its file if it is not built in.
pub fn network(engine: &Path) -> (String, Option<PathBuf>) {
    let named = introduction(engine).unwrap_or_default().network;
    let file = (!named.is_empty())
        .then(|| {
            // Engines look around their real place, not around a link to them.
            let place = engine.canonicalize().unwrap_or_else(|_| engine.to_owned());
            uci_process::resource_directories(&place, "nnue")
                .into_iter()
                .chain(place.parent().map(Path::to_path_buf))
                .map(|folder| folder.join(&named))
                .find(|file| file.is_file())
        })
        .flatten();
    (named, file)
}

/// The options an engine says it has.
pub fn options(engine: &Path) -> Result<Vec<AdvertisedUciOption>, String> {
    let answer = ask(engine).ok_or("the engine could not be started")?;
    if !answer.lines().any(|line| line.trim() == "uciok") {
        return Err("the engine did not answer as UCI engines do".to_owned());
    }
    Ok(answer
        .lines()
        .filter_map(|line| parse_uci_option_line(line.trim()))
        .collect())
}

/// Everything an engine prints between its start and being ready.
fn ask(engine: &Path) -> Option<String> {
    let (path, args) = logic::resolve_tournament_engine_launch(engine).ok()?;
    let mut command = Command::new(path);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut engine = Household::spawn(&mut command).ok()?;
    let mut output = engine.child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = output.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    let mut input = engine.child.stdin.take()?;
    let _ = input.write_all(b"uci\nisready\nquit\n");
    let started = Instant::now();
    while matches!(engine.child.try_wait(), Ok(None)) && started.elapsed() <= PATIENCE {
        std::thread::sleep(Duration::from_millis(5));
    }
    engine.end();
    reader.join().ok()
}

fn parse_introduction(answer: &str) -> Introduction {
    let after = |start: &str| {
        answer
            .lines()
            .find_map(|line| line.trim().strip_prefix(start))
            .map(|rest| rest.trim().to_owned())
    };
    let option = |name: &str| {
        let line = after(&format!("option name {name} "))?;
        let (_, value) = line.split_once(" default ")?;
        let value = value.trim();
        (!value.is_empty() && !value.starts_with('<')).then(|| value.to_owned())
    };
    let network = after("info string network ")
        .or_else(|| option("EvalFile"))
        .or_else(|| option("WeightsFile"))
        .unwrap_or_default();
    Introduction {
        name: after("id name ").unwrap_or_default(),
        network,
        error: after("info string ERROR "),
    }
}

/// An engine with little memory and one thread, ready to search.
fn start_small(engine: &Path) -> Result<EngineSession, String> {
    start(engine, 16, 1, &[])
}

/// An engine ready to search. It ends with the thread that calls this.
pub fn start(
    engine: &Path,
    hash_mb: usize,
    threads: usize,
    more_options: &[(String, String)],
) -> Result<EngineSession, String> {
    let (path, args) = logic::resolve_tournament_engine_launch(engine)?;
    let mut session = EngineSession::spawn_configured(
        &path,
        &args,
        ProtocolKind::Uci,
        Some(uci_process::memory_limit(hash_mb)),
        Some(PATIENCE),
    )?;
    let mut custom = uci_process::uci_resource_options(&path, false, None);
    custom.extend_from_slice(more_options);
    session.configure(&EngineOptions {
        hash_mb: Some(hash_mb),
        threads: Some(threads),
        own_book: Some(false),
        custom,
    })?;
    Ok(session)
}

#[cfg(test)]
mod introduction_tests {
    use super::parse_introduction;

    #[test]
    fn the_network_is_the_one_the_engine_names() {
        let read = |answer| {
            let said = parse_introduction(answer);
            format!("{}|{}", said.name, said.network)
        };
        assert_eq!(
            read("id name Rk 2\ninfo string network v60-7f.nnue\nuciok\n"),
            "Rk 2|v60-7f.nnue"
        );
        assert_eq!(
            read("id name Fish 18\noption name EvalFile type string default nn-1c.nnue\nuciok"),
            "Fish 18|nn-1c.nnue"
        );
        assert_eq!(
            read("id name X\noption name EvalFile type string default <internal>\n"),
            "X|"
        );
        assert_eq!(read("Error"), "|");
        let missing = "uciok\ninfo string ERROR network a.nnue was not found";
        assert_eq!(
            parse_introduction(missing).error.as_deref(),
            Some("network a.nnue was not found")
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app_core::storage::test_support::script;

    #[test]
    fn an_engine_that_moves_is_ready() {
        let engine = script(
            "ready-engine",
            r#"while read -r line; do case "$line" in
uci) echo "id name Probe"; echo uciok;;
isready) echo readyok;;
go*) echo "info depth 1 score cp 10 nodes 20 nps 1000 pv e2e4"; echo "bestmove e2e4";;
quit) exit 0;;
esac; done"#,
        );
        assert!(matches!(check(&engine), EngineHealth::Ready(_)));
    }

    #[test]
    fn an_engine_without_its_network_says_why() {
        let engine = script(
            "netless-engine",
            r#"while read -r line; do case "$line" in
uci) echo uciok;;
isready) echo "no network file found" >&2; exit 1;;
esac; done"#,
        );
        let health = check(&engine);
        assert!(health.text().starts_with("Does not work: "), "{health:?}");
        assert!(health.is_settled());
        let missing = check(Path::new("/no/such/engine"));
        assert!(missing.text().contains("/no/such/engine"), "{missing:?}");
    }

    #[test]
    fn an_engine_without_a_legal_move_does_not_work() {
        let engine = script(
            "lost-engine",
            r#"while read -r line; do case "$line" in
uci) echo uciok;;
isready) echo readyok;;
go*) echo "bestmove 0000";;
esac; done"#,
        );
        assert_eq!(
            check(&engine).text(),
            "Does not work: it answered “0000” instead of a move"
        );
    }
}
