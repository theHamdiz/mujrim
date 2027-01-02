//! The interface side of an engine.
//!
//! One thread reads the input and one obeys it. A search runs on the second, so
//! nothing has to be started for a move, while the first can still end it.

use std::fmt::Arguments;
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use position::{Move, Position};
use syzygy::{Ending, MOST_PIECES, Tables};

use crate::limits::MOVE_OVERHEAD;
use crate::{Adapter, Limits};

pub const STARTPOS: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
const SEARCH_STACK: usize = 16 << 20;
const MAX_OVERHEAD_MS: u64 = 5_000;
/// Shown for a win that the endgame tables know.
const TABLE_WIN: i32 = 25_000;
/// No evaluation is greater. Beyond it are wins from the endgame tables and mates.
const MOST: i32 = 20_000;

/// What an interface is told for a score. Each network counts in units of its own, and `pawn` of
/// them are what Stockfish calls 100 centipawns: an even chance to win the game.
pub const fn centipawns(score: i32, pawn: i32) -> i32 {
    if score.abs() > MOST {
        return score;
    }
    (score * 100 + score.signum() * pawn / 2) / pawn
}

const COMMANDS: [&str; 10] = [
    "uci",
    "isready",
    "ucinewgame",
    "setoption",
    "position",
    "go",
    "stop",
    "ponderhit",
    "quit",
    "eval",
];

/// Prints a line for the interface. When nobody listens any more, the end of the
/// input will follow, so a failure is no reason to stop here.
#[macro_export]
macro_rules! say {
    ($($text:tt)*) => { $crate::print_line(format_args!($($text)*)) };
}

pub fn print_line(line: Arguments) {
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}

/// Runs an engine: `bench` as the first argument, otherwise UCI on standard input. Every
/// `--option Name=Value` is set before anything else.
pub fn run<A: Adapter>(arguments: &[String]) {
    let (presets, arguments) = presets(arguments).unwrap_or_else(|error| fail(&error));
    let first = arguments.first().map(String::as_str);
    if first == Some("build") {
        // The best one for this processor has taken over by now, so the installers ask for it.
        match std::env::current_exe() {
            Ok(program) => say!("{}", program.display()),
            Err(error) => fail(&error.to_string()),
        }
        return;
    }
    let bench = first == Some("bench");
    let work = move || {
        if bench {
            let bench = load::<A>().bench();
            say!(
                "Bench: {} nodes {} nps",
                bench.nodes,
                bench.nodes_per_second()
            );
            return;
        }
        let (events, inbox) = channel();
        let session = thread::current();
        // Never joined: after `quit` it may still be blocked on an open input.
        let read = move || read_lines(std::io::stdin().lock(), &events, &session);
        if let Err(error) = thread::Builder::new().spawn(read) {
            fail(&error.to_string());
        }
        Session::<A>::new(inbox, presets).run();
    };
    match thread::Builder::new().stack_size(SEARCH_STACK).spawn(work) {
        Ok(session) => {
            if session.join().is_err() {
                std::process::exit(101);
            }
        }
        Err(error) => fail(&error.to_string()),
    }
}

/// The options among the arguments, and the other arguments.
fn presets(arguments: &[String]) -> Result<(Vec<Preset>, Vec<String>), String> {
    let (mut presets, mut others) = (Vec::new(), Vec::new());
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        if argument != "--option" {
            others.push(argument.clone());
            continue;
        }
        let preset = arguments.next().and_then(|preset| preset.split_once('='));
        let (name, value) = preset.ok_or("--option needs Name=Value")?;
        presets.push((name.to_owned(), value.to_owned()));
    }
    Ok((presets, others))
}

/// What stands before the first `word` that is a word of its own, and what stands after it.
fn split_at_word<'a>(line: &'a str, word: &str) -> (&'a str, &'a str) {
    line.match_indices(word)
        .map(|(at, _)| (&line[..at], &line[at + word.len()..]))
        .find(|(before, after)| {
            before.ends_with(char::is_whitespace)
                && (after.is_empty() || after.starts_with(char::is_whitespace))
        })
        .unwrap_or((line, ""))
}

/// The name of an option and its value.
type Preset = (String, String);

/// Interfaces show standard output; a shell user sees either.
fn fail(error: &str) -> ! {
    say!("info string ERROR {error}");
    std::process::exit(1);
}

fn load<A: Adapter>() -> A {
    let mut engine = A::new().unwrap_or_else(|error| fail(&error));
    engine.resize_hash(A::DEFAULT_HASH_MB);
    engine
}

/// How a search is influenced while it runs.
#[derive(Default)]
struct Reins {
    /// The opponent played the expected move, or `stop` is set as well.
    hit: AtomicBool,
    stop: AtomicBool,
    finished: AtomicBool,
}

enum Event {
    Line(String),
    /// A `go` command, when it was read, and what follows it on the input.
    Go(String, Instant, Arc<Reins>),
}

/// The first word of a line that is a command, and the line from there on, as the protocol asks.
fn command(line: &str) -> Option<(&str, &str)> {
    let mut rest = line.trim();
    loop {
        let word = rest.split_whitespace().next()?;
        if COMMANDS.contains(&word) {
            return Some((word, rest));
        }
        rest = rest[word.len()..].trim_start();
    }
}

fn read_lines(mut input: impl BufRead, events: &Sender<Event>, session: &Thread) {
    let mut last = Arc::new(Reins::default());
    last.finished.store(true, Ordering::Relaxed);
    let end = |reins: &Reins| {
        reins.stop.store(true, Ordering::Release);
        reins.hit.store(true, Ordering::Release);
        session.unpark();
    };
    let mut bytes = Vec::new();
    while matches!(input.read_until(b'\n', &mut bytes), Ok(1..)) {
        let received = Instant::now();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        bytes.clear();
        let Some((word, line)) = command(&text) else {
            continue;
        };
        let searching = !last.finished.load(Ordering::Acquire);
        match word {
            "isready" if searching => {
                say!("readyok");
                continue;
            }
            "ponderhit" => {
                last.hit.store(true, Ordering::Release);
                session.unpark();
                continue;
            }
            // Whatever else arrives has to wait for the search.
            _ => end(&last),
        }
        let event = if word == "go" {
            last = Arc::default();
            Event::Go(line.to_owned(), received, Arc::clone(&last))
        } else {
            Event::Line(line.to_owned())
        };
        if events.send(event).is_err() {
            return;
        }
    }
    end(&last);
}

struct Session<A> {
    /// Loaded when first needed: reading a network can take longer than some
    /// interfaces wait for the answer to `uci`.
    engine: Option<A>,
    /// What to set as soon as it is loaded.
    presets: Vec<Preset>,
    inbox: Receiver<Event>,
    /// See [`Limits::overhead`].
    overhead: Duration,
    tables: Option<Arc<Tables>>,
    /// Where the tables are, and how many pieces they may be asked about.
    table_path: String,
    table_pieces: u32,
}

impl<A: Adapter> Session<A> {
    fn new(inbox: Receiver<Event>, presets: Vec<Preset>) -> Self {
        Self {
            engine: None,
            presets,
            inbox,
            overhead: MOVE_OVERHEAD,
            tables: None,
            table_path: String::new(),
            table_pieces: MOST_PIECES,
        }
    }

    fn engine(&mut self) -> &mut A {
        if self.engine.is_none() {
            self.engine = Some(load());
            for (name, value) in std::mem::take(&mut self.presets) {
                self.set(&name, &value);
            }
        }
        self.engine.get_or_insert_with(load)
    }

    /// Obeys until `quit` or the end of the input.
    fn run(&mut self) {
        while let Ok(event) = self.inbox.recv() {
            match event {
                Event::Line(line) if line == "quit" => return,
                Event::Line(line) => self.obey(&line),
                Event::Go(line, received, reins) => {
                    self.go(&line, received, &reins);
                    reins.finished.store(true, Ordering::Release);
                }
            }
        }
    }

    fn obey(&mut self, line: &str) {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            ["uci", ..] => identify::<A>(),
            ["isready", ..] => {
                self.engine();
                say!("readyok");
            }
            ["ucinewgame", ..] => self.engine().new_game(),
            ["setoption", ..] => self.set_option(line),
            ["position", ref words @ ..] => {
                if let Err(error) = self.set_position(words) {
                    say!("info string ERROR {error}");
                }
            }
            ["eval", ..] => say!("info string eval {}", self.engine().evaluate()),
            _ => {}
        }
    }

    /// Names may come with any spaces between their words. A value is taken as it stands, because
    /// the name of a folder can have two spaces in a row.
    fn set_option(&mut self, line: &str) {
        let (before, value) = split_at_word(line, "value");
        let words: Vec<&str> = before.split_whitespace().collect();
        self.set(&words.get(2..).unwrap_or_default().join(" "), value.trim());
    }

    fn set(&mut self, name: &str, value: &str) {
        let number = value.parse::<usize>();
        match (name.to_ascii_lowercase().as_str(), number) {
            ("clear hash", _) => self.engine().new_game(),
            ("hash", Ok(megabytes)) => self
                .engine()
                .resize_hash(megabytes.clamp(1, A::MAX_HASH_MB)),
            ("threads", Ok(threads)) => self.engine().set_threads(threads.clamp(1, A::MAX_THREADS)),
            ("move overhead", Ok(milliseconds)) => {
                let milliseconds = (milliseconds as u64).min(MAX_OVERHEAD_MS);
                self.overhead = Duration::from_millis(milliseconds);
            }
            ("uci_chess960", _) => self
                .engine()
                .set_chess960(value.eq_ignore_ascii_case("true")),
            ("syzygypath", _) => {
                value.clone_into(&mut self.table_path);
                self.open_tables();
            }
            ("syzygyprobelimit", Ok(pieces)) => {
                self.table_pieces = pieces.min(MOST_PIECES as usize) as u32;
                self.open_tables();
            }
            // Interfaces announce whether they ponder. It changes nothing here.
            ("" | "move overhead" | "ponder", _) => {}
            (name, _) => self.engine().set_option(name, value),
        }
    }

    fn open_tables(&mut self) {
        // The old ones have to be closed first.
        self.engine().set_tables(None);
        self.tables = None;
        if self.table_path.is_empty() || self.table_path == "<empty>" {
            return;
        }
        match Tables::open(&self.table_path, self.table_pieces) {
            Ok(tables) => {
                say!(
                    "info string endgame tables with up to {} pieces",
                    tables.pieces()
                );
                self.tables = Some(Arc::new(tables));
                let tables = self.tables.clone();
                self.engine().set_tables(tables);
            }
            Err(error) => say!("info string ERROR {error}"),
        }
    }

    /// What the tables would play. Where somebody wins there is nothing to add to
    /// it. In a draw the search may still set problems, and is only kept from
    /// losing.
    fn ask_tables(&mut self, limits: &Limits) -> Option<(Vec<Move>, Ending)> {
        let tables = self.tables.clone()?;
        if !limits.search_moves.is_empty() {
            return None;
        }
        tables.line(self.engine().table_position()?)
    }

    fn set_position(&mut self, words: &[&str]) -> Result<(), String> {
        let split = words
            .iter()
            .position(|word| *word == "moves")
            .unwrap_or(words.len());
        let moves = words.get(split + 1..).unwrap_or_default();
        match words[..split] {
            ["startpos"] => self.engine().set_position(STARTPOS, moves),
            ["fen", ref fields @ ..] => self.engine().set_position(&fields.join(" "), moves),
            _ => Err("position needs `startpos` or `fen`".to_owned()),
        }
    }

    fn go(&mut self, line: &str, received: Instant, reins: &Reins) {
        let words: Vec<&str> = line.split_whitespace().skip(1).collect();
        if let ["perft", depth] = words[..] {
            let nodes = self.engine().perft(depth.parse().unwrap_or(1));
            say!("Nodes searched: {nodes}");
            return;
        }
        let mut limits = Limits::parse(words);
        let overhead = self.overhead;
        let known = self.ask_tables(&limits);
        if let Some((line, outcome)) = &known
            && *outcome != Ending::Draw
            && let Some(position) = self.engine().table_position()
        {
            say!("{}", table_report(position, line, *outcome));
            if limits.pondering {
                wait_for(&reins.hit);
            } else if limits.until_stopped {
                wait_for(&reins.stop);
            }
            say!("bestmove {}", line[0].to_uci(false));
            return;
        }
        let engine = self.engine();
        let mut since = received;
        if limits.pondering {
            let free = Limits {
                until_stopped: true,
                ..limits.clone()
            };
            let best = engine.search(&free, &reins.hit);
            wait_for(&reins.hit);
            if reins.stop.load(Ordering::Acquire) {
                say!("bestmove {best}");
                return;
            }
            // The own clock runs from here. What was found is in the hash table,
            // so a new search soon gets as far as the last one.
            since = Instant::now();
        }
        // A first search may have waited for the network.
        limits.overhead = overhead + since.elapsed();
        let mut best = engine.search(&limits, &reins.stop);
        if let (Some((line, _)), Some(tables)) = (&known, &self.tables)
            && let Some(position) = self.engine.as_ref().and_then(A::table_position)
            && loses(tables, position, &best)
        {
            best = line[0].to_uci(false);
        }
        if limits.until_stopped {
            wait_for(&reins.stop);
        }
        say!("bestmove {best}");
    }
}

/// One line of progress for a position that the tables know.
fn table_report(position: &Position, line: &[Move], outcome: Ending) -> String {
    let after = position.play(line[0], &mut ());
    let score = match outcome {
        _ if after.in_check() && after.legal_moves().is_empty() => "mate 1".to_owned(),
        Ending::Win => format!("cp {TABLE_WIN}"),
        Ending::Loss => format!("cp -{TABLE_WIN}"),
        _ => "cp 0".to_owned(),
    };
    let moves: String = line
        .iter()
        .map(|mv| format!(" {}", mv.to_uci(false)))
        .collect();
    format!(
        "info depth 1 seldepth {} multipv 1 score {score} nodes 1 nps 1 tbhits 1 time 0 pv{moves}",
        line.len()
    )
}

/// Whether the tables say that `best` throws a draw away.
fn loses(tables: &Tables, position: &Position, best: &str) -> bool {
    let first = best.split(' ').next().unwrap_or_default();
    position
        .parse_move(first)
        .and_then(|mv| tables.best(&position.play(mv, &mut ())))
        .is_some_and(|(_, outcome)| outcome > Ending::Draw)
}

/// Sleeps until the reader sets `flag`.
fn wait_for(flag: &AtomicBool) {
    while !flag.load(Ordering::Acquire) {
        thread::park();
    }
}

fn identify<A: Adapter>() {
    say!("id name {}", A::NAME);
    say!("id author {}", A::AUTHOR);
    say!(
        "option name Hash type spin default {} min 1 max {}",
        A::DEFAULT_HASH_MB,
        A::MAX_HASH_MB
    );
    say!(
        "option name Threads type spin default 1 min 1 max {}",
        A::MAX_THREADS
    );
    say!(
        "option name Move Overhead type spin default {} min 0 max {MAX_OVERHEAD_MS}",
        MOVE_OVERHEAD.as_millis()
    );
    say!("option name Clear Hash type button");
    say!("option name Ponder type check default false");
    say!("option name UCI_Chess960 type check default false");
    say!("option name SyzygyPath type string default <empty>");
    say!("option name SyzygyProbeLimit type spin default {MOST_PIECES} min 0 max {MOST_PIECES}");
    for option in A::OPTIONS {
        say!("option {option}");
    }
    say!("info string network {}", A::NETWORK);
    say!("uciok");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Bench;
    use std::sync::Mutex;

    /// Refuses to be loaded.
    struct Unloaded;

    /// Writes down what it is asked for, and searches until it is stopped unless
    /// there is a limit.
    struct Diary;

    static DIARY: Mutex<Vec<String>> = Mutex::new(Vec::new());

    macro_rules! adapter {
        ($name:ident, $new:expr, $search:expr) => {
            adapter!($name, $new, $search, |_: &$name| None);
        };
        ($name:ident, $new:expr, $search:expr, $position:expr) => {
            impl Adapter for $name {
                const NAME: &'static str = "Test";
                const AUTHOR: &'static str = "Test";
                const NETWORK: &'static str = "none";
                const DEFAULT_HASH_MB: usize = 1;
                const MAX_HASH_MB: usize = 64;

                fn new() -> Result<Self, String> {
                    $new
                }
                fn resize_hash(&mut self, _: usize) {}
                fn set_threads(&mut self, _: usize) {}
                fn set_tables(&mut self, _: Option<Arc<Tables>>) {}
                fn table_position(&self) -> Option<&Position> {
                    let position: for<'a> fn(&'a $name) -> Option<&'a Position> = $position;
                    position(self)
                }
                fn new_game(&mut self) {}
                fn set_position(&mut self, _: &str, _: &[&str]) -> Result<(), String> {
                    Ok(())
                }
                fn search(&mut self, limits: &Limits, stop: &AtomicBool) -> String {
                    $search(limits, stop)
                }
                fn evaluate(&self) -> i32 {
                    0
                }
                fn perft(&self, _: u32) -> u64 {
                    0
                }
                fn bench(&mut self) -> Bench {
                    unreachable!()
                }
            }
        };
    }

    adapter!(
        Unloaded,
        panic!("the network was loaded"),
        |_: &Limits, _: &AtomicBool| String::new()
    );
    adapter!(Diary, Ok(Diary), |limits: &Limits, stop: &AtomicBool| {
        let free = limits.until_stopped;
        while free && !stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(1));
        }
        let entry = format!("free {free}, clock {}", limits.white.is_some());
        DIARY.lock().unwrap().push(entry);
        String::new()
    });

    /// Always gives the knight away.
    struct Generous(Position);

    adapter!(
        Generous,
        unreachable!(),
        |_: &Limits, _: &AtomicBool| "b3d4 ponder e5d4".to_owned(),
        |engine| Some(&engine.0)
    );

    /// Whoever has the only piece wins.
    fn only_piece_wins(board: &syzygy::Board) -> Option<Ending> {
        let ours = [board.black, board.white][usize::from(board.white_to_move)];
        Some(match (board.white | board.black).count_ones() {
            3 if ours & !board.kings != 0 => Ending::Win,
            3 => Ending::Loss,
            _ => Ending::Draw,
        })
    }

    #[test]
    fn scores_are_told_in_centipawns_and_wins_as_they_are() {
        assert_eq!(centipawns(250, 250), 100);
        assert_eq!(centipawns(-126, 250), -50);
        assert_eq!(centipawns(1, 250), 0);
        assert_eq!(centipawns(MOST, 150), 13_333);
        for known in [TABLE_WIN - 3, 3 - TABLE_WIN] {
            assert_eq!(centipawns(known, 250), known);
        }
        for score in -3_000..3_000 {
            assert!(centipawns(score, 215) <= centipawns(score + 1, 215));
            assert_eq!(centipawns(-score, 215), -centipawns(score, 215));
        }
    }

    #[test]
    fn tables_choose_the_move_when_somebody_wins_and_prevent_losses() {
        let tables = Tables::by_rule(4, only_piece_wins);
        let position = |fen| Position::from_fen(fen).unwrap();
        let won = position("8/8/8/n2k4/8/8/8/R3K3 w - - 0 1");
        let (line, outcome) = tables.line(&won).unwrap();
        assert_eq!(
            (line[0].to_uci(false).as_str(), outcome),
            ("a1a5", Ending::Win)
        );
        let report = table_report(&won, &line, outcome);
        assert!(
            report.contains(" score cp 25000 ") && report.contains(" pv a1a5"),
            "{report}"
        );

        let drawn = position("8/8/8/4k3/8/1N6/8/R3K3 w - - 0 1");
        assert!(!loses(&tables, &drawn, "b3d2"));
        let drawn = position("8/8/8/r3k3/8/1N6/8/4K3 w - - 0 1");
        assert!(loses(&tables, &drawn, "b3d4 ponder e5d4"));
        assert!(!loses(&tables, &drawn, "b3a5") && !loses(&tables, &drawn, "0000"));

        let mut session = Session::<Generous>::new(channel().1, Vec::new());
        session.engine = Some(Generous(won));
        session.tables = Some(Arc::new(tables));
        assert!(session.ask_tables(&Limits::default()).is_some());
        // Somebody who asks about certain moves gets a search.
        let limits = Limits::parse(["searchmoves", "a1a2"]);
        assert!(session.ask_tables(&limits).is_none());
        session.go("go depth 3", Instant::now(), &Reins::default());
    }

    #[test]
    fn missing_tables_are_reported_and_forgotten() {
        let position = Position::from_fen(STARTPOS).unwrap();
        let mut session = Session::<Generous>::new(channel().1, Vec::new());
        session.engine = Some(Generous(position));
        for line in [
            "setoption name SyzygyPath value /no/such folder",
            "setoption name SyzygyProbeLimit value 90",
            "setoption name SyzygyPath value <empty>",
            "setoption name SyzygyPath",
        ] {
            session.obey(line);
            assert!(session.tables.is_none(), "{line}");
        }
        assert_eq!(session.table_pieces, MOST_PIECES);
    }

    #[test]
    fn the_value_of_an_option_keeps_its_spaces() {
        let lines = "so setoption  name  SyzygyPath value /no/value  such/my  value tables \n";
        let session = obey::<Diary>(lines.as_bytes());
        assert_eq!(session.table_path, "/no/value  such/my  value tables");
        let session = obey::<Diary>("setoption name SyzygyPath value\n".as_bytes());
        assert_eq!(session.table_path, "");
    }

    #[test]
    fn options_can_be_arguments() {
        let arguments =
            |text: &[&str]| text.iter().map(|one| (*one).to_owned()).collect::<Vec<_>>();
        let (set, others) =
            presets(&arguments(&["--option", "Like=/a b=c", "bench"])).expect("fine");
        assert_eq!(set, [("Like".to_owned(), "/a b=c".to_owned())]);
        assert_eq!(others, ["bench"]);
        assert!(presets(&arguments(&["--option"])).is_err());
        assert!(presets(&arguments(&["--option", "Like"])).is_err());
        let preset = ("Move Overhead".to_owned(), "70".to_owned());
        let mut session = Session::<Diary>::new(channel().1, vec![preset]);
        session.obey("isready");
        assert_eq!(session.overhead, Duration::from_millis(70));
    }

    /// An input that waits before every line.
    struct Slowly(Vec<&'static str>);

    impl std::io::Read for Slowly {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            thread::sleep(Duration::from_millis(30));
            if self.0.is_empty() {
                return Ok(0);
            }
            let line = self.0.remove(0).as_bytes();
            buffer[..line.len()].copy_from_slice(line);
            Ok(line.len())
        }
    }

    fn obey<A: Adapter>(input: impl BufRead + Send) -> Session<A> {
        let (events, inbox) = channel();
        let session = thread::current();
        thread::scope(|scope| {
            scope.spawn(move || {
                read_lines(input, &events, &session);
            });
            let mut session = Session::<A>::new(inbox, Vec::new());
            session.run();
            session
        })
    }

    #[test]
    fn the_interface_chooses_the_move_overhead() {
        let lines =
            "setoption name Move Overhead value 150\nsetoption name Move Overhead value x\n";
        let session = obey::<Unloaded>(lines.as_bytes());
        assert_eq!(session.overhead, Duration::from_millis(150));
    }

    #[test]
    fn an_engine_introduces_itself_before_loading_its_network() {
        obey::<Unloaded>("uci\nquit\n".as_bytes());
    }

    #[test]
    #[should_panic(expected = "the network was loaded")]
    fn readiness_includes_the_network() {
        obey::<Unloaded>("uci\nisready\nquit\n".as_bytes());
    }

    #[test]
    fn unknown_words_and_unreadable_bytes_are_passed_over() {
        let line = command("joho  setoption name Hash\tvalue 3 \r\n");
        assert_eq!(line, Some(("setoption", "setoption name Hash\tvalue 3")));
        assert_eq!(command("debug on"), None);
        assert_eq!(command(" \r\n"), None);
        let lines = b"\xFF\xFE\n\nsetoption name Move Overhead value 7\n".as_slice();
        let session = obey::<Unloaded>(lines);
        assert_eq!(session.overhead, Duration::from_millis(7));
    }

    #[test]
    fn a_search_ends_with_stop_and_uses_the_clock_after_a_ponderhit() {
        let free = "free true, clock ";
        for (lines, searches) in [
            (
                vec!["go infinite\n", "stop\n"],
                vec![format!("{free}false")],
            ),
            // Nothing has to come after it, not even an end.
            (vec!["go infinite\n"], vec![format!("{free}false")]),
            (
                vec!["go ponder wtime 9 btime 9\n", "isready\n", "stop\n"],
                vec![format!("{free}true")],
            ),
            (
                vec!["go ponder wtime 9 btime 9\n", "ponderhit\n", "quit\n"],
                vec![format!("{free}true"), "free false, clock true".to_owned()],
            ),
            // A hit that comes when nothing is pondered must not end a search.
            (
                vec!["ponderhit\n", "go infinite\n", "ponderhit\n", "stop\n"],
                vec![format!("{free}false")],
            ),
        ] {
            let input = std::io::BufReader::new(Slowly(lines.clone()));
            obey::<Diary>(input);
            assert_eq!(
                std::mem::take(&mut *DIARY.lock().unwrap()),
                searches,
                "{lines:?}"
            );
        }
    }

    #[test]
    fn commands_given_at_once_are_obeyed_in_order() {
        let mut session = obey::<Unloaded>("setoption name Move Overhead value 3".as_bytes());
        assert_eq!(session.overhead, Duration::from_millis(3));
        session.obey("setoption name move overhead value 90000");
        assert_eq!(session.overhead, Duration::from_millis(MAX_OVERHEAD_MS));
        session.obey("setoption");
        session.obey("setoption name Move Overhead");
        session.obey("position");
        assert_eq!(session.overhead, Duration::from_millis(MAX_OVERHEAD_MS));
    }
}
