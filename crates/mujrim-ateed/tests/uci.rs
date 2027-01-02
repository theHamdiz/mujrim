//! Drives the built binary the way a chess interface does.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use mujrim_ateed::network::Weights;

const PATIENCE: Duration = Duration::from_secs(20);

/// A file with a network that calls every position equal.
fn network() -> &'static Path {
    static FILE: OnceLock<PathBuf> = OnceLock::new();
    FILE.get_or_init(|| {
        // Cargo makes this folder only when it builds the test.
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
        std::fs::create_dir_all(folder).unwrap();
        let path = folder.join("equal.nnue");
        std::fs::write(&path, Weights::zeroed().as_bytes()).unwrap();
        path
    })
}

struct Engine {
    process: Child,
    input: ChildStdin,
    lines: Receiver<String>,
}

impl Engine {
    fn start() -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mujrim-ateed"));
        command.env("MUJRIM_NNUE", network());
        Self::run(&mut command)
    }

    fn run(command: &mut Command) -> Self {
        let mut process = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        Self {
            input: process.stdin.take().unwrap(),
            process,
            lines,
        }
    }

    fn send(&mut self, commands: &str) {
        writeln!(self.input, "{commands}").unwrap();
    }

    fn wait_for(&self, prefix: &str) -> String {
        loop {
            let line = self.lines.recv_timeout(PATIENCE).expect(prefix);
            if line.starts_with(prefix) {
                return line;
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[cfg(feature = "embedded-network")]
#[test]
fn plays_with_the_network_inside_it() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mujrim-ateed"));
    command
        .env_remove("MUJRIM_NNUE")
        .current_dir(env!("CARGO_TARGET_TMPDIR"));
    let mut engine = Engine::run(&mut command);
    // The equal network of the other tests would call this even.
    engine
        .send("position fen rnb1kbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1\ngo depth 4");
    let line = engine.wait_for("info depth 4");
    let score = line.split("score cp ").nth(1).unwrap().split(' ').next();
    assert!(score.unwrap().parse::<i32>().unwrap() > 300, "{line}");
    engine.wait_for("bestmove");
}

#[test]
fn plays_from_a_position_with_moves() {
    let mut engine = Engine::start();
    engine.send("uci");
    assert_eq!(engine.wait_for("id name"), "id name Mujrim Ateed");
    assert!(
        engine
            .wait_for("info string network")
            .contains("ateed.nnue")
    );
    engine.wait_for("uciok");
    engine.send("setoption name Threads value 2\nsetoption name Hash value 8\nisready");
    engine.wait_for("readyok");
    // Fool's mate, one move before the end.
    engine.send("position startpos moves f2f3 e7e5 g2g4\ngo depth 6");
    assert!(engine.wait_for("info depth 6").contains("score mate 1 "));
    assert_eq!(engine.wait_for("bestmove"), "bestmove d8h4");
}

#[test]
fn answers_during_an_infinite_search_and_stops_on_request() {
    let mut engine = Engine::start();
    engine.send("position startpos\ngo infinite\nisready");
    engine.wait_for("readyok");
    engine.wait_for("info depth 5");
    engine.send("stop");
    assert!(matches!(
        engine
            .wait_for("bestmove")
            .split_whitespace()
            .collect::<Vec<_>>()[..],
        ["bestmove", _] | ["bestmove", _, "ponder", _]
    ));
    engine.send("quit");
    assert!(engine.process.wait().unwrap().success());
}

#[test]
fn holds_the_answer_of_a_finished_infinite_search() {
    let mut engine = Engine::start();
    engine.send("position startpos\ngo infinite depth 1\nisready");
    engine.wait_for("info depth 1");
    std::thread::sleep(Duration::from_millis(100));
    engine.send("isready");
    engine.wait_for("readyok");
    let early = engine
        .lines
        .try_iter()
        .any(|line| line.starts_with("bestmove"));
    assert!(!early);
    engine.send("stop");
    engine.wait_for("bestmove");
}

#[test]
fn reports_a_finished_game_and_a_bad_position() {
    let mut engine = Engine::start();
    engine.send("position startpos moves f2f3 e7e5 g2g4 d8h4\ngo depth 3");
    assert_eq!(engine.wait_for("bestmove"), "bestmove 0000");
    engine.send("position fen nonsense");
    engine.wait_for("info string ERROR");
}

#[test]
fn castles_in_chess960_notation() {
    let mut engine = Engine::start();
    engine.send("setoption name UCI_Chess960 value true");
    engine.send("position fen 4k3/8/8/8/8/8/8/1R2K1R1 w GB - 0 1 moves e1g1 e8e7\ngo depth 4");
    engine.wait_for("bestmove");
}

/// Every variant is played by its own rules, and chess comes back after it.
#[test]
fn plays_the_variants() {
    let mut engine = Engine::start();
    engine.send("uci");
    let offered = engine.wait_for("option name UCI_Variant");
    let wins = [
        // The queen blows up the king beside the pawn that she takes.
        (
            "atomic",
            "fen rnbqkbnr/pppp1ppp/8/8/8/8/PPP1PPPP/RNBQKBNR w KQkq - 0 1",
            &["d1d7"][..],
        ),
        (
            "kingofthehill",
            "fen 7k/8/8/8/8/3K4/8/8 w - - 0 1",
            &["d3d4"],
        ),
        (
            "racingkings",
            "fen 8/K7/8/8/8/8/k7/8 w - - 0 1",
            &["a7a8", "a7b8"],
        ),
        (
            "3check",
            "fen 7k/8/8/8/8/8/8/R3K3 w - - 1+3 0 1",
            &["a1h1", "a1a8"],
        ),
        (
            "crazyhouse",
            "fen 7k/5p1p/5K2/8/8/8/8/8[Q] w - - 0 1",
            &["Q@g7"],
        ),
        // The only piece is given away, and that wins.
        ("antichess", "fen 8/1p6/8/8/8/8/8/R7 w - - 0 1", &["a1a6"]),
    ];
    for (variant, position, expected) in wins {
        assert!(offered.contains(&format!(" var {variant}")), "{offered}");
        engine.send(&format!("setoption name UCI_Variant value {variant}"));
        engine.send(&format!("position {position}\ngo depth 4"));
        let found = engine.wait_for("bestmove");
        let found = found.split(' ').nth(1).expect("a move");
        assert!(expected.contains(&found), "{variant}: {found}");
    }
    engine.send("setoption name UCI_Variant value horde\nposition startpos\ngo depth 3");
    assert!(engine.wait_for("bestmove").len() > "bestmove ".len());
    engine.send("setoption name UCI_Variant value chess");
    engine.send("position fen R6k/8/6K1/8/8/8/8/8 b - - 0 1\ngo depth 2");
    assert_eq!(engine.wait_for("bestmove"), "bestmove 0000");
}

#[test]
fn ponders_until_the_expected_move_is_played() {
    let mut engine = Engine::start();
    engine.send("position startpos moves e2e4\ngo ponder wtime 300 btime 300");
    engine.wait_for("info depth 3");
    std::thread::sleep(Duration::from_millis(400));
    let early = engine
        .lines
        .try_iter()
        .any(|line| line.starts_with("bestmove"));
    assert!(!early);
    let started = std::time::Instant::now();
    engine.send("ponderhit");
    engine.wait_for("bestmove");
    assert!(started.elapsed() < Duration::from_millis(300));
}

#[test]
fn a_node_limit_holds_for_all_threads_together() {
    let mut engine = Engine::start();
    engine.send("setoption name Threads value 4\nposition startpos\ngo nodes 60000");
    let mut nodes = 0;
    loop {
        let line = engine.wait_for("");
        if line.starts_with("bestmove") {
            break;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        if let Some(at) = words.iter().position(|word| *word == "nodes") {
            nodes = words[at + 1].parse().unwrap();
        }
    }
    // Each thread counts in steps of 1,024.
    assert!((1..=60_000 + 4 * 1_024).contains(&nodes), "{nodes}");
}

#[test]
fn survives_what_no_interface_should_send() {
    let mut engine = Engine::start();
    for line in [
        "setoption name Hash value -1",
        "setoption name Hash value 99999999999999999999999",
        "setoption name Threads value 0",
        "setoption name MultiPV value 0",
        "setoption",
        "position",
        "position fen",
        "position fen 8/8/8/8/8/8/8/8 w - - 0 1",
        "position startpos moves e2e5",
        "go nodes 0",
        "go depth -4",
        "go movetime 0",
        "go wtime -50 btime -50",
        "go wtime 99999999999999999 btime 1 movestogo 0",
        "stop",
        "ponderhit",
        "go searchmoves e2e5 depth 2",
        "go mate 0 depth 3",
        "\u{0}\u{fffd} joho",
    ] {
        engine.send(line);
    }
    engine.send("setoption name Hash value 1\nposition startpos\ngo depth 3\nisready");
    engine.wait_for("readyok");
    engine.send("quit");
    assert!(engine.process.wait().unwrap().success());
}

/// The moves and node counts of a few searches with a fixed number of nodes.
fn games(engine: &mut Engine) -> Vec<String> {
    let mut answers = Vec::new();
    engine.send("ucinewgame");
    for moves in ["e2e4", "e2e4 e7e5 g1f3", "d2d4 d7d5 c2c4 e7e6"] {
        engine.send(&format!("position startpos moves {moves}\ngo nodes 20000"));
        loop {
            let line = engine.wait_for("");
            let last = line.starts_with("bestmove");
            let words = line.split_whitespace();
            let timeless = words.take_while(|word| *word != "nps").collect::<Vec<_>>();
            answers.push(timeless.join(" "));
            if last {
                break;
            }
        }
    }
    answers
}

#[test]
fn a_personality_leaves_no_trace_in_plain_ateed() {
    let mut plain = Engine::start();
    let expected = games(&mut plain);
    let mut changed = Engine::start();
    for name in ["Jinn", "Almas", "Shaheen", "Salam", "Hala", "Sabik"] {
        changed.send(&format!("setoption name Personality value {name}"));
        let played = games(&mut changed);
        let moves = played.iter().filter(|line| line.starts_with("bestmove"));
        assert_eq!(moves.count(), 3, "{name}");
    }
    changed.send("setoption name Personality value Ateed");
    assert_eq!(games(&mut changed), expected);
}

/// The installers ask for it, to keep the one build that suits the computer.
#[test]
fn names_the_build_that_runs() {
    let program = env!("CARGO_BIN_EXE_mujrim-ateed");
    let output = Command::new(program)
        .arg("build")
        .output()
        .expect("it runs");
    let named = String::from_utf8(output.stdout).expect("a path");
    assert_eq!(
        std::fs::canonicalize(named.trim_end()).expect("a file"),
        std::fs::canonicalize(program).expect("a file")
    );
}

/// It would play at full strength in the name of somebody else.
#[test]
fn a_likeness_that_cannot_be_read_does_not_play() {
    let old = Path::new(env!("CARGO_TARGET_TMPDIR")).join("old.likeness");
    std::fs::write(&old, "Mujrim likeness 1\nname Ada\n").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_mujrim-ateed"));
    command.env("MUJRIM_NNUE", network());
    command.args(["--option", &format!("Likeness={}", old.display())]);
    let mut engine = Engine::run(&mut command);
    let _ = writeln!(engine.input, "uci\nisready\ngo depth 1");
    let said: Vec<String> = engine.lines.iter().collect();
    assert!(
        said.iter()
            .any(|line| line.contains("ERROR") && line.contains("Make it again")),
        "{said:?}"
    );
    assert!(!said.iter().any(|line| line.starts_with("bestmove")));
    assert!(!engine.process.wait().unwrap().success());
}
