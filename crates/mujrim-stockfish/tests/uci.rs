//! Drives the built binary the way a chess interface does.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

const PATIENCE: Duration = Duration::from_secs(20);

struct Engine {
    process: Child,
    input: ChildStdin,
    lines: Receiver<String>,
}

impl Engine {
    fn start() -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_mujrim-sf"))
            .env(
                "MUJRIM_NNUE",
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../networks/nn-1a298aa575a0.nnue"
                ),
            )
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

#[test]
fn plays_from_a_position_with_moves() {
    let mut engine = Engine::start();
    engine.send("uci");
    assert_eq!(engine.wait_for("id name"), "id name Mujrim Stockfish");
    assert!(
        engine
            .wait_for("info string network")
            .contains("nn-1a298aa575a0")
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
    assert_eq!(engine.wait_for("bestmove").split_whitespace().count(), 2);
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
