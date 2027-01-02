//! An engine that judges the moves of a game while it is played or looked at, one after another.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use mujrim_protocols::EngineSession;
use mujrim_study::annotation::MoveAnnotation;

use super::review::{self, Evaluation, Look};
use super::{engine_check, logic};

/// How long the engine looks at a position.
const PER_POSITION: Duration = Duration::from_millis(300);
/// It stays this long when there is nothing to judge, and starts again when there is.
const PATIENCE: Duration = Duration::from_secs(20);
const WITHOUT_ENGINE: Duration = Duration::from_secs(3_600);
const HASH_MB: usize = 32;
/// The positions it remembers, a few long games.
const MOST_POSITIONS: usize = 2_000;

/// The moves that wait for a verdict.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Case {
    pub fen: String,
    pub moves: Vec<String>,
    /// Places in `moves`, the most urgent first.
    pub open: Vec<usize>,
}

/// The verdict on the last move of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub fen: String,
    pub moves: Vec<String>,
    pub annotation: MoveAnnotation,
}

#[derive(Default)]
struct Desk {
    case: Option<Case>,
    /// Counts the cases, so that the engine notices a new one.
    number: u64,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    desk: Mutex<Desk>,
    changed: Condvar,
}

impl Shared {
    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.desk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put(&self, change: impl FnOnce(&mut Desk)) {
        let mut desk = self.desk();
        change(&mut desk);
        desk.number += 1;
        self.changed.notify_all();
    }

    /// The next case. `None` when none came for `PATIENCE`, or when the judge has gone home.
    fn next(&self, patience: Duration) -> Option<(u64, Case)> {
        let (mut desk, _) = self
            .changed
            .wait_timeout_while(self.desk(), patience, |desk| {
                desk.case.is_none() && !desk.closed
            })
            .unwrap_or_else(PoisonError::into_inner);
        let number = desk.number;
        desk.case.take().map(|case| (number, case))
    }

    fn has_moved_on(&self, number: u64) -> bool {
        let desk = self.desk();
        desk.closed || desk.number != number
    }
}

/// A judge at work. The engine ends with it.
pub struct Judge {
    shared: Arc<Shared>,
}

impl Judge {
    /// `say` gets every verdict, on the thread of the engine, and at the end the reason why there
    /// are no more, if the engine failed.
    pub fn start(
        engine: &Path,
        mut say: impl FnMut(Result<Verdict, String>) + Send + 'static,
    ) -> Option<Self> {
        let shared = Arc::new(Shared::default());
        let (own, engine) = (shared.clone(), engine.to_owned());
        std::thread::Builder::new()
            .name("mujrim-judge".to_owned())
            .spawn(move || {
                if let Err(reason) = work(&own, &engine, &mut |verdict| say(Ok(verdict))) {
                    say(Err(reason));
                }
            })
            .ok()?;
        Some(Self { shared })
    }

    /// Turns to these moves. What it was judging before does not matter any more.
    pub fn take(&self, case: Case) {
        self.shared.put(|desk| desk.case = Some(case));
    }
}

impl Drop for Judge {
    fn drop(&mut self) {
        self.shared.put(|desk| {
            desk.case = None;
            desk.closed = true;
        });
    }
}

fn work(shared: &Shared, engine: &Path, say: &mut dyn FnMut(Verdict)) -> Result<(), String> {
    types::init();
    let mut known = HashMap::new();
    let mut session: Option<EngineSession> = None;
    loop {
        let patience = if session.is_some() {
            PATIENCE
        } else {
            WITHOUT_ENGINE
        };
        let Some((number, case)) = shared.next(patience) else {
            if shared.desk().closed {
                return Ok(());
            }
            session = None;
            continue;
        };
        if session.is_none() {
            session = Some(engine_check::start(engine, HASH_MB, 1, &review::options())?);
        }
        let Some(session) = session.as_mut() else {
            continue;
        };
        if known.len() > MOST_POSITIONS {
            known.clear();
        }
        let mut look = Look {
            session,
            fen: &case.fen,
            time: PER_POSITION,
            stop: &|| shared.has_moved_on(number),
        };
        for &place in &case.open {
            let Some(moves) = case.moves.get(..=place) else {
                continue;
            };
            let Some(annotation) = judge(&mut look, moves, &mut known)? else {
                break;
            };
            say(Verdict {
                fen: case.fen.clone(),
                moves: moves.to_vec(),
                annotation,
            });
        }
    }
}

/// The verdict on the last of `moves`. `None` when the engine was called away, or when they are
/// no legal line.
fn judge(
    look: &mut Look<'_>,
    moves: &[String],
    known: &mut HashMap<String, Evaluation>,
) -> Result<Option<MoveAnnotation>, String> {
    let Some((played, earlier)) = moves.split_last() else {
        return Ok(None);
    };
    let at = |ply| logic::board_at_ply(look.fen, moves, ply).ok();
    let (Some(mut board), Some(mut next)) = (at(earlier.len()), at(moves.len())) else {
        return Ok(None);
    };
    let Some(mut before) = evaluate(look, &mut board, earlier, known)? else {
        return Ok(None);
    };
    look.find_second(&mut before, &mut board, earlier, played)?;
    if (look.stop)() {
        return Ok(None);
    }
    known.insert(board.to_fen(), before.clone());
    let Some(after) = evaluate(look, &mut next, moves, known)? else {
        return Ok(None);
    };
    let verdict = review::judge_last(look.fen, moves, &before, &after);
    Ok(verdict.map(|verdict| verdict.annotation))
}

fn evaluate(
    look: &mut Look<'_>,
    board: &mut types::Board,
    moves: &[String],
    known: &mut HashMap<String, Evaluation>,
) -> Result<Option<Evaluation>, String> {
    let name = board.to_fen();
    if let Some(evaluation) = known.get(&name) {
        return Ok(Some(evaluation.clone()));
    }
    let found = look.at(board, moves)?;
    if let Some(evaluation) = &found {
        known.insert(name, evaluation.clone());
    }
    Ok(found)
}
