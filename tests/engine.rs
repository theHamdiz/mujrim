//! Runs `mujrim` with an engine behind it. That engine is this test itself, which becomes
//! `mujrim-hce` when it is asked to, so no other program has to be built first.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

const AS_ENGINE: &str = "MUJRIM_TEST_AS_ENGINE";

fn main() {
    if std::env::var_os(AS_ENGINE).is_some() {
        adapter::run::<hce::Rules>(&[]);
        return;
    }
    let tests: [(&str, fn()); 5] = [
        ("quit ends the engine", quit_ends_the_engine),
        ("the move comes at once", the_move_comes_at_once),
        ("xboard plays and stops", xboard_plays_and_stops),
        ("analyze finds a mate", analyze_finds_a_mate),
        ("a missing engine is an error", a_missing_engine_is_an_error),
    ];
    for (name, test) in tests {
        test();
        println!("{name}: ok");
    }
}

fn mujrim() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_mujrim"));
    command
        .arg("--engine-path")
        .arg(std::env::current_exe().expect("this test has a path"))
        .env(AS_ENGINE, "1")
        .stderr(Stdio::null());
    command
}

struct Session {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Session {
    fn start(arguments: &[&str]) -> Self {
        let mut process = mujrim()
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("mujrim starts");
        Self {
            input: process.stdin.take().expect("stdin is piped"),
            output: BufReader::new(process.stdout.take().expect("stdout is piped")),
            process,
        }
    }

    fn send(&mut self, commands: &str) {
        writeln!(self.input, "{commands}").expect("commands are read");
    }

    fn wait_for(&mut self, prefix: &str) -> String {
        loop {
            let mut line = String::new();
            let read = self.output.read_line(&mut line).expect("output is text");
            assert!(read > 0, "the output ended before {prefix}");
            if line.starts_with(prefix) {
                return line.trim_end().to_owned();
            }
        }
    }

    /// Whether the process ends by itself. The input stays open throughout.
    fn ends(&mut self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Some(status) = self.process.try_wait().expect("status") {
                return status.success();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn quit_ends_the_engine() {
    for commands in ["quit", "position startpos\ngo infinite\nquit"] {
        let mut session = Session::start(&[]);
        session.send("uci");
        assert!(session.wait_for("id name").contains("Mujrim HCE"));
        session.wait_for("uciok");
        session.send(commands);
        assert!(session.ends(), "{commands}");
    }
}

fn the_move_comes_at_once() {
    let mut session = Session::start(&["uci"]);
    session.send("isready");
    session.wait_for("readyok");
    let fastest = (0..20)
        .map(|_| {
            session.send("position startpos");
            let started = Instant::now();
            session.send("go depth 1");
            session.wait_for("bestmove");
            started.elapsed()
        })
        .min()
        .expect("20 searches ran");
    assert!(fastest < Duration::from_millis(20), "{fastest:?}");
}

fn xboard_plays_and_stops() {
    let mut session = Session::start(&["xboard"]);
    session.send("xboard\nprotover 2");
    assert!(session.wait_for("feature").contains("done=1"));
    session.send("new\npost\nsd 4\nusermove e2e4");
    let first = session.wait_for("move ");
    session.send("usermove e4e6");
    assert_eq!(session.wait_for("Illegal"), "Illegal move: e4e6");
    // A search without an end gives its move when it is told to.
    session.send(
        "undo\nundo\nforce\nsd 200\nst 1000\nsetboard 4k3/8/8/8/8/8/4P3/4K3 w - - 0 1\ngo\nping 7",
    );
    session.wait_for("pong 7");
    session.send("?");
    let second = session.wait_for("move ");
    assert_ne!(first, second);
    session.send("force\nsetboard 6k1/5ppp/8/8/8/8/8/R3K3 w - - 0 1\nsd 6\ngo");
    assert_eq!(session.wait_for("move "), "move a1a8");
    assert_eq!(session.wait_for("1-0"), "1-0 {White mates}");
    session.send("quit");
    assert!(session.ends());
}

fn analyze_finds_a_mate() {
    let output = mujrim()
        .args([
            "analyze",
            "-d",
            "4",
            "-f",
            "6k1/5ppp/8/8/8/8/8/R3K3 w - - 0 1",
        ])
        .output()
        .expect("mujrim runs");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(text.contains("Best move: a1a8"), "{text}");
}

fn a_missing_engine_is_an_error() {
    let ended = Command::new(env!("CARGO_BIN_EXE_mujrim"))
        .arg("--engine-path")
        .arg(PathBuf::from("no").join("such").join("engine"))
        .output()
        .expect("mujrim starts");
    assert!(!ended.status.success());
    let said = String::from_utf8_lossy(&ended.stderr);
    assert!(said.contains("engine"), "{said}");
}
