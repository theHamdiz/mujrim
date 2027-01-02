//! A [`Thinker`] that asks any UCI engine.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::{Choice, Thinker, Turn};
use mujrim_protocols::{
    ClockLimit, EngineOptions, EngineSession, ProtocolKind, SearchInfo, SearchRequest, SearchStep,
};

/// An engine that says nothing for so long is broken, unless it has a search to do.
const START_LIMIT: Duration = Duration::from_secs(60);
const LOOK_UP: Duration = Duration::from_millis(50);
/// The depth that a search is given when nothing limits it.
const DEEPEST: i32 = 64;

/// When an engine gives a game up, or takes a draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Giving {
    /// It resigns below this score in hundredths of a pawn, after so many such moves in a row.
    pub resign_below: Option<(i32, u32)>,
    /// It takes a draw when neither side is ahead by more, from this move on.
    pub draw_within: Option<(i32, usize)>,
}

impl Default for Giving {
    fn default() -> Self {
        Self {
            resign_below: Some((-900, 4)),
            draw_within: Some((15, 40)),
        }
    }
}

/// An engine and how it plays.
#[derive(Clone, Debug)]
pub struct UciEngine {
    pub path: PathBuf,
    pub args: Vec<String>,
    pub options: EngineOptions,
    /// In bytes.
    pub memory_limit: Option<u64>,
    /// Thinks while the opponent does.
    pub ponder: bool,
    /// The time that a move takes to Lichess and back, which the engine is not told about.
    pub margin: Duration,
    /// For a move of a game without clocks.
    pub without_clock: Duration,
    /// Limits for a weaker player, beside the clock.
    pub depth: Option<i32>,
    pub nodes: Option<u64>,
    pub giving: Giving,
}

impl UciEngine {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            args: Vec::new(),
            options: EngineOptions::default(),
            memory_limit: None,
            ponder: false,
            margin: Duration::from_millis(300),
            without_clock: Duration::from_secs(5),
            depth: None,
            nodes: None,
            giving: Giving::default(),
        }
    }

    /// Starts the engine for one game.
    pub fn start(&self) -> Result<UciThinker, String> {
        let mut session = EngineSession::spawn_configured(
            &self.path,
            &self.args,
            ProtocolKind::Uci,
            self.memory_limit,
            Some(START_LIMIT),
        )?;
        let mut options = self.options.clone();
        if self.ponder {
            options
                .custom
                .push(("Ponder".to_owned(), "true".to_owned()));
        }
        session.configure(&options)?;
        session.new_game()?;
        Ok(UciThinker {
            engine: self.clone(),
            session,
            reply: None,
            pondering: None,
            losing: 0,
        })
    }

    fn request(&self, turn: &Turn) -> SearchRequest {
        let left = |time: Duration| {
            // Something is left even when the margin is not.
            let time = time.saturating_sub(self.margin).max(time / 10);
            u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
        };
        let increment = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        let clock = turn.clock.map(|clock| ClockLimit {
            white_ms: left(clock.white),
            black_ms: left(clock.black),
            white_inc_ms: increment(clock.white_increment),
            black_inc_ms: increment(clock.black_increment),
        });
        SearchRequest {
            fen: turn.start.clone(),
            moves: turn.moves.clone(),
            depth: self.depth.unwrap_or(DEEPEST),
            movetime: clock.is_none().then_some(self.without_clock),
            node_limit: self.nodes,
            clock,
        }
    }
}

/// A running engine that plays one game.
pub struct UciThinker {
    engine: UciEngine,
    session: EngineSession,
    /// The answer it expects to its last move.
    reply: Option<String>,
    /// The moves up to the position that it thinks about ahead.
    pondering: Option<Vec<String>>,
    /// Its own moves in a row with a hopeless score.
    losing: u32,
}

impl UciThinker {
    fn decide(&mut self, turn: &Turn, info: &SearchInfo) -> Result<Choice, String> {
        if info.best_move.is_empty() || info.best_move == "(none)" || info.best_move == "0000" {
            return Err("it found no move".to_owned());
        }
        let giving = self.engine.giving;
        if let Some((below, moves)) = giving.resign_below {
            self.losing = if info.score <= below {
                self.losing + 1
            } else {
                0
            };
            if self.losing >= moves.max(1) {
                return Ok(Choice::Resign);
            }
        }
        if let Some((within, from)) = giving.draw_within
            && turn.draw_offered
            && turn.moves.len() / 2 >= from
            && info.score.abs() <= within
        {
            return Ok(Choice::Draw);
        }
        Ok(Choice::plain(info.best_move.clone()))
    }
}

impl Thinker for UciThinker {
    fn think(&mut self, turn: &Turn, stop: &AtomicBool) -> Result<Choice, String> {
        match self.pondering.take() {
            Some(moves) if moves == turn.moves => self.session.ponder_hit()?,
            other => {
                if other.is_some() {
                    self.session.stop_search()?;
                }
                self.session.start_search(&self.engine.request(turn))?;
            }
        }
        // A clock ends a search that hangs. Without one this does.
        let until = turn
            .clock
            .is_none()
            .then(|| Instant::now() + self.engine.without_clock + START_LIMIT);
        let info = loop {
            if stop.load(Ordering::Relaxed) {
                self.session.stop_search()?;
                return Err("it was stopped".to_owned());
            }
            match self.session.poll_search_step()? {
                SearchStep::Pending if until.is_some_and(|until| until < Instant::now()) => {
                    return Err("it does not answer".to_owned());
                }
                SearchStep::Pending => self.session.wait_for_output(LOOK_UP),
                SearchStep::Info(_) => {}
                SearchStep::Done(info) => break info,
            }
        };
        self.reply.clone_from(&info.ponder_move);
        self.decide(turn, &info)
    }

    fn ponder(&mut self, turn: &Turn) {
        if !self.engine.ponder || self.pondering.is_some() {
            return;
        }
        let Some(reply) = self.reply.take() else {
            return;
        };
        let mut moves = turn.moves.clone();
        moves.push(reply);
        let ahead = Turn {
            moves,
            side: turn.side.opponent(),
            ..turn.clone()
        };
        // Without it the engine thinks when its turn comes.
        if self
            .session
            .start_ponder(&self.engine.request(&ahead))
            .is_ok()
        {
            self.pondering = Some(ahead.moves);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Clock;
    use types::Color;

    fn turn(moves: &str, clock: bool) -> Turn {
        let time = Duration::from_secs;
        Turn {
            start: types::Board::new().to_fen(),
            moves: moves.split_whitespace().map(str::to_owned).collect(),
            side: Color::White,
            clock: clock.then(|| Clock {
                white: time(60),
                black: Duration::from_millis(200),
                white_increment: time(2),
                black_increment: time(2),
                seen: Instant::now(),
                running: None,
            }),
            draw_offered: false,
        }
    }

    #[test]
    fn the_engine_is_told_about_less_time_than_there_is() {
        let engine = UciEngine::new("x");
        let request = engine.request(&turn("", true));
        let clock = request.clock.unwrap();
        assert_eq!((clock.white_ms, clock.black_ms), (59_700, 20));
        assert_eq!(request.movetime, None);
        let request = engine.request(&turn("", false));
        assert_eq!(request.movetime, Some(engine.without_clock));
    }

    /// An engine as a script, which writes down what it is told.
    #[cfg(unix)]
    mod with_a_script {
        use super::*;
        use crate::keyring::tests::Folder;
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        fn engine(folder: &Folder, score: i32) -> UciEngine {
            let path = folder.0.join("engine.sh");
            let script = format!(
                "#!/bin/sh\nwhile read -r line; do\n echo \"$line\" >> '{}'\n case \"$line\" in\n\
                 uci) echo 'option name Ponder type check default false'; echo uciok ;;\n\
                 isready) echo readyok ;;\n\
                 'go ponder'*) ;;\n\
                 go*|ponderhit|stop) echo 'info depth 1 score cp {score} nodes 1 pv e2e4'; \
                 echo 'bestmove e2e4 ponder e7e5' ;;\n\
                 quit) exit ;;\n esac\ndone\n",
                folder.0.join("told").display()
            );
            let fresh = folder.0.join("fresh");
            fs::write(&fresh, script).unwrap();
            fs::set_permissions(&fresh, fs::Permissions::from_mode(0o755)).unwrap();
            fs::rename(&fresh, &path).unwrap();
            UciEngine {
                ponder: true,
                ..UciEngine::new(path)
            }
        }

        fn told(folder: &Folder) -> String {
            fs::read_to_string(folder.0.join("told")).unwrap()
        }

        #[test]
        fn it_moves_and_thinks_ahead() {
            let folder = Folder::new();
            let mut thinker = engine(&folder, 20).start().unwrap();
            let go_on = AtomicBool::new(false);
            let choice = thinker.think(&turn("", true), &go_on);
            assert_eq!(choice, Ok(Choice::plain("e2e4")));
            thinker.ponder(&turn("e2e4", true));
            thinker.think(&turn("e2e4 e7e5", true), &go_on).unwrap();
            thinker.ponder(&turn("e2e4 e7e5 e2e4", true));
            thinker
                .think(&turn("e2e4 e7e5 e2e4 a7a6", true), &go_on)
                .unwrap();
            let told = told(&folder);
            assert!(told.contains("setoption name Ponder value true"));
            assert!(told.contains("moves e2e4 e7e5\ngo ponder wtime 59700"));
            let order: Vec<&str> = told
                .lines()
                .filter(|line| {
                    ["go", "ponderhit", "stop"]
                        .iter()
                        .any(|word| line.starts_with(word))
                })
                .map(|line| line.split(" wtime").next().unwrap())
                .collect();
            assert_eq!(
                order,
                ["go", "go ponder", "ponderhit", "go ponder", "stop", "go"]
            );
        }

        #[test]
        fn it_gives_up_what_is_lost_and_takes_a_draw() {
            let folder = Folder::new();
            let go_on = AtomicBool::new(false);
            let mut lost = engine(&folder, -2000);
            lost.giving.resign_below = Some((-900, 2));
            let mut thinker = lost.start().unwrap();
            let first = thinker.think(&turn("", true), &go_on);
            assert_eq!(first, Ok(Choice::plain("e2e4")));
            assert_eq!(thinker.think(&turn("", true), &go_on), Ok(Choice::Resign));

            let mut equal = engine(&folder, 0);
            equal.giving.draw_within = Some((15, 1));
            let mut thinker = equal.start().unwrap();
            let offered = Turn {
                draw_offered: true,
                ..turn("e2e4 e7e5", true)
            };
            assert_eq!(thinker.think(&offered, &go_on), Ok(Choice::Draw));
        }
    }
}
