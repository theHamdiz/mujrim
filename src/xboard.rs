//! Speaks XBoard (CECP) with a program that shows a board, and UCI with the engine behind it.

use std::io::{BufRead, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use mujrim_protocols::{
    ClockLimit, EngineOptions, EngineSearchState, EngineSession, SearchInfo, SearchRequest,
    SearchStep,
};
use types::{Board, Color};

use crate::backend::Backend;

const HASH_MB: usize = 64;
/// How often a running search is asked for news.
const TICK: Duration = Duration::from_millis(5);
/// Deeper than any search gets.
const NO_LIMIT: i32 = 200;

pub fn run(backend: &Backend) -> Result<(), String> {
    let engine = backend.start(HASH_MB, 1)?;
    let (sender, commands) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    Translator {
        engine,
        game: Game::default(),
        purpose: Purpose::Nothing,
        options: EngineOptions {
            hash_mb: Some(HASH_MB),
            threads: Some(1),
            ..EngineOptions::default()
        },
        shows_thinking: false,
    }
    .run(&commands)
}

/// The position with the way to it, whose turn it is to think and how long.
struct Game {
    start: String,
    board: Board,
    moves: Vec<String>,
    /// The side the engine plays. None while it only watches.
    engine_side: Option<Color>,
    limits: Limits,
}

impl Default for Game {
    fn default() -> Self {
        let board = Board::new();
        Self {
            start: board.to_fen(),
            board,
            moves: Vec::new(),
            engine_side: Some(Color::Black),
            limits: Limits::default(),
        }
    }
}

impl Game {
    fn set_board(&mut self, fen: &str) -> Result<(), String> {
        self.board = Board::from_fen(fen)?;
        self.start = fen.to_owned();
        self.moves.clear();
        Ok(())
    }

    /// Whether the move was legal, and so was played.
    fn play(&mut self, name: &str) -> bool {
        let legal = self.board.generate_legal_moves();
        let Some(&mv) = legal.iter().find(|mv| mv.to_uci() == name) else {
            return false;
        };
        self.board.make_move(mv);
        self.moves.push(name.to_owned());
        true
    }

    fn take_back(&mut self, count: usize) -> Result<(), String> {
        let mut moves = std::mem::take(&mut self.moves);
        moves.truncate(moves.len().saturating_sub(count));
        let start = self.start.clone();
        self.set_board(&start)?;
        for name in moves {
            self.play(&name);
        }
        Ok(())
    }

    fn engine_is_to_move(&self) -> bool {
        self.engine_side == Some(self.board.side_to_move)
    }

    /// How XBoard is told that the game has ended here.
    fn result(&mut self) -> Option<&'static str> {
        if !self.board.is_game_over() {
            return None;
        }
        Some(match (self.board.is_checkmate(), self.board.side_to_move) {
            (true, Color::White) => "0-1 {Black mates}",
            (true, Color::Black) => "1-0 {White mates}",
            (false, _) => "1/2-1/2 {Draw}",
        })
    }

    fn request(&self) -> SearchRequest {
        let Limits {
            own,
            other,
            increment,
            each_move,
            depth,
        } = self.limits;
        let (white, black) = match self.board.side_to_move {
            Color::White => (own, other),
            Color::Black => (other, own),
        };
        SearchRequest {
            fen: self.start.clone(),
            moves: self.moves.clone(),
            depth: depth.unwrap_or(NO_LIMIT),
            movetime: each_move,
            node_limit: None,
            clock: Some(ClockLimit {
                white_ms: white.as_millis() as u64,
                black_ms: black.as_millis() as u64,
                white_inc_ms: increment.as_millis() as u64,
                black_inc_ms: increment.as_millis() as u64,
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Limits {
    /// What is left on the clock of the engine, and of the other side.
    own: Duration,
    other: Duration,
    increment: Duration,
    each_move: Option<Duration>,
    depth: Option<i32>,
}

impl Default for Limits {
    fn default() -> Self {
        let five_minutes = Duration::from_secs(300);
        Self {
            own: five_minutes,
            other: five_minutes,
            increment: Duration::ZERO,
            each_move: None,
            depth: None,
        }
    }
}

impl Limits {
    /// `level MOVES BASE INCREMENT`, with the base in minutes or minutes:seconds and the increment in
    /// seconds.
    fn level(&mut self, arguments: &[&str]) -> Option<()> {
        let &[_, base, increment] = arguments else {
            return None;
        };
        let (minutes, seconds) = base.split_once(':').unwrap_or((base, "0"));
        let base = minutes.parse::<u64>().ok()? * 60 + seconds.parse::<u64>().ok()?;
        self.increment = Duration::try_from_secs_f64(increment.parse().ok()?).ok()?;
        self.own = Duration::from_secs(base);
        self.other = self.own;
        self.each_move = None;
        Some(())
    }
}

/// What a search is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Nothing,
    Move,
    Analysis,
}

struct Translator {
    engine: EngineSession,
    game: Game,
    purpose: Purpose,
    options: EngineOptions,
    shows_thinking: bool,
}

impl Translator {
    fn run(mut self, commands: &Receiver<String>) -> Result<(), String> {
        loop {
            let line = if self.engine.search_state() == EngineSearchState::Idle {
                match commands.recv() {
                    Ok(line) => line,
                    Err(_) => return Ok(()),
                }
            } else {
                self.listen()?;
                match commands.recv_timeout(TICK) {
                    Ok(line) => line,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return Ok(()),
                }
            };
            if !self.obey(line.trim())? {
                return Ok(());
            }
        }
    }

    /// Passes on what the running search has to say.
    fn listen(&mut self) -> Result<(), String> {
        loop {
            match self.engine.poll_search_step()? {
                SearchStep::Pending => return Ok(()),
                SearchStep::Info(info) if self.shows_thinking && !info.pv.is_empty() => {
                    say(&thinking(&info));
                }
                SearchStep::Info(_) => {}
                SearchStep::Done(info) => return self.answer(&info),
            }
        }
    }

    fn answer(&mut self, info: &SearchInfo) -> Result<(), String> {
        let purpose = std::mem::replace(&mut self.purpose, Purpose::Nothing);
        if purpose == Purpose::Move && self.game.play(&info.best_move) {
            say(&format!("move {}", info.best_move));
            if let Some(result) = self.game.result() {
                say(result);
            }
        }
        Ok(())
    }

    /// Ends a search whose result nobody wants any more.
    fn give_up(&mut self) -> Result<(), String> {
        self.purpose = Purpose::Nothing;
        if self.engine.search_state() != EngineSearchState::Idle {
            self.engine.stop_search()?;
        }
        Ok(())
    }

    /// Starts to think about the new position if somebody waits for it.
    fn go_on(&mut self, analyzing: bool) -> Result<(), String> {
        if self.game.result().is_some() {
            return Ok(());
        }
        if analyzing {
            self.purpose = Purpose::Analysis;
            let request = SearchRequest {
                movetime: None,
                clock: None,
                depth: NO_LIMIT,
                ..self.game.request()
            };
            self.engine.start_search(&request)
        } else if self.game.engine_is_to_move() {
            self.purpose = Purpose::Move;
            self.engine.start_search(&self.game.request())
        } else {
            Ok(())
        }
    }

    /// Changes the position. An analysis goes on with the new one.
    fn change(
        &mut self,
        change: impl FnOnce(&mut Game) -> Result<(), String>,
    ) -> Result<(), String> {
        let analyzing = self.purpose == Purpose::Analysis;
        self.give_up()?;
        if let Err(error) = change(&mut self.game) {
            say(&error);
        }
        self.go_on(analyzing)
    }

    /// Whether to go on after this command.
    fn obey(&mut self, line: &str) -> Result<bool, String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some((&command, arguments)) = words.split_first() else {
            return Ok(true);
        };
        let number = arguments
            .first()
            .and_then(|number| number.parse::<u64>().ok());
        let limits = &mut self.game.limits;
        match (command, number) {
            ("quit", _) => return Ok(false),
            ("protover", _) => say(FEATURES),
            ("ping", _) => say(&format!("pong {}", arguments.join(" "))),
            ("new", _) => {
                self.give_up()?;
                self.engine.new_game()?;
                self.game = Game::default();
            }
            ("force", _) => {
                self.give_up()?;
                self.game.engine_side = None;
            }
            ("result", _) => {
                self.give_up()?;
                self.game.engine_side = None;
            }
            ("go", _) => {
                self.give_up()?;
                self.game.engine_side = Some(self.game.board.side_to_move);
                self.go_on(false)?;
            }
            ("playother", _) => {
                self.give_up()?;
                self.game.engine_side = Some(self.game.board.side_to_move.opponent());
            }
            ("analyze", _) => {
                self.give_up()?;
                self.game.engine_side = None;
                self.go_on(true)?;
            }
            ("exit", _) => self.give_up()?,
            // The move it has found so far.
            ("?", _) if self.purpose == Purpose::Move => {
                let info = self.engine.stop_search()?;
                self.answer(&info)?;
            }
            ("setboard", _) => {
                let fen = arguments.join(" ");
                self.change(|game| {
                    game.set_board(&fen)
                        .map_err(|error| format!("Error (invalid FEN): {error}"))
                })?;
            }
            ("undo", _) => self.change(|game| game.take_back(1))?,
            ("remove", _) => self.change(|game| game.take_back(2))?,
            ("usermove", _) => self.user_move(arguments.first().copied().unwrap_or_default())?,
            ("level", _) if limits.level(arguments).is_none() => {
                say(&format!("Error (bad time control): {line}"));
            }
            ("st", Some(seconds)) => limits.each_move = Some(Duration::from_secs(seconds.max(1))),
            ("sd", Some(depth)) => limits.depth = i32::try_from(depth).ok(),
            ("time", Some(hundredths)) => limits.own = Duration::from_millis(hundredths * 10),
            ("otim", Some(hundredths)) => limits.other = Duration::from_millis(hundredths * 10),
            ("memory", Some(megabytes)) => {
                self.options.hash_mb = usize::try_from(megabytes).ok();
                self.give_up()?;
                self.engine.configure(&self.options)?;
            }
            ("cores", Some(threads)) => {
                self.options.threads = usize::try_from(threads).ok();
                self.give_up()?;
                self.engine.configure(&self.options)?;
            }
            ("post", _) => self.shows_thinking = true,
            ("nopost", _) => self.shows_thinking = false,
            // Old programs send a move without a word in front.
            _ if types::Move::from_uci(command).is_some() => self.user_move(command)?,
            _ => {}
        }
        Ok(true)
    }

    fn user_move(&mut self, name: &str) -> Result<(), String> {
        self.change(|game| {
            if game.play(name) {
                Ok(())
            } else {
                Err(format!("Illegal move: {name}"))
            }
        })
    }
}

const FEATURES: &str = "feature myname=\"Mujrim 1.0.0\" setboard=1 ping=1 usermove=1 time=1 \
    analyze=1 memory=1 smp=1 colors=0 sigint=0 sigterm=0 done=1";

/// A line of the search: depth, score, time in hundredths of a second, nodes and moves.
fn thinking(info: &SearchInfo) -> String {
    format!(
        "{} {} {} {} {}",
        info.depth,
        info.score,
        info.time_ms / 10,
        info.nodes,
        info.pv.join(" ")
    )
}

fn say(line: &str) {
    let mut output = std::io::stdout().lock();
    // Whoever closed the output also closes the input, which ends the loop.
    let _ = writeln!(output, "{line}").and_then(|()| output.flush());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(moves: &[&str]) -> Game {
        types::init();
        let mut game = Game::default();
        for name in moves {
            assert!(game.play(name), "{name}");
        }
        game
    }

    #[test]
    fn a_time_control_sets_both_clocks() {
        let mut limits = Limits::default();
        limits.level(&["40", "2:30", "1.5"]).unwrap();
        assert_eq!(limits.own, Duration::from_secs(150));
        assert_eq!(limits.other, limits.own);
        assert_eq!(limits.increment, Duration::from_millis(1500));
        for wrong in [&["40", "5"][..], &["40", "x", "0"], &["40", "5", "-1"]] {
            assert!(limits.level(wrong).is_none(), "{wrong:?}");
        }
    }

    #[test]
    fn the_engine_gets_the_clock_of_its_side() {
        let mut game = game(&["e2e4"]);
        game.limits.own = Duration::from_secs(10);
        game.limits.other = Duration::from_secs(20);
        assert!(game.engine_is_to_move());
        let clock = game.request().clock.unwrap();
        assert_eq!((clock.white_ms, clock.black_ms), (20_000, 10_000));
        assert_eq!(game.request().moves, ["e2e4"]);
    }

    #[test]
    fn moves_are_taken_back_one_by_one_and_never_too_many() {
        let mut game = game(&["e2e4", "e7e5", "g1f3"]);
        game.take_back(2).unwrap();
        assert_eq!(game.moves, ["e2e4"]);
        assert_eq!(game.board.side_to_move, Color::Black);
        game.take_back(5).unwrap();
        assert!(game.moves.is_empty());
        assert_eq!(game.board.to_fen(), game.start);
    }

    #[test]
    fn only_a_legal_move_or_position_changes_the_game() {
        let mut game = game(&[]);
        assert!(!game.play("e2e5"));
        assert!(game.set_board("nothing").is_err());
        assert_eq!(game.board.to_fen(), game.start);
    }

    #[test]
    fn checkmate_ends_the_game_with_its_winner() {
        assert_eq!(
            game(&["f2f3", "e7e5", "g2g4", "d8h4"]).result(),
            Some("0-1 {Black mates}")
        );
        assert_eq!(game(&["e2e4"]).result(), None);
    }
}
