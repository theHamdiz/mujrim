//! Engines that keep thinking about the position on the analysis board until they are stopped.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use mujrim_protocols::{SearchInfo, SearchRequest};

use super::{engine_check, score};

/// Deeper than any engine gets, so that it only ends when it is told to.
const NO_LIMIT: i32 = 120;
/// The number of the position of an analysis that has ended.
const ENDED: u64 = u64::MAX;

/// An engine that takes part, with the name the person knows it by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Analyst {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resources {
    pub hash_mb: usize,
    pub threads: usize,
    /// How many of the best moves each engine shows.
    pub lines: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Thinking,
    /// It has nothing left to look for in this position.
    Finished,
    Failed(String),
}

/// A line an engine expects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineLine {
    /// For White.
    pub score: i32,
    pub depth: i32,
    pub moves: Vec<String>,
}

/// What one engine thinks at the moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineView {
    pub name: String,
    /// The position the lines belong to.
    pub fen: String,
    pub phase: Phase,
    pub nps: u64,
    pub lines: Vec<EngineLine>,
}

impl EngineView {
    fn new(name: String) -> Self {
        Self {
            name,
            fen: String::new(),
            phase: Phase::Starting,
            nps: 0,
            lines: Vec::new(),
        }
    }

    pub fn depth(&self) -> i32 {
        self.lines.first().map_or(0, |line| line.depth)
    }

    fn take(&mut self, info: &SearchInfo, black_to_move: bool) {
        let for_white = |score: i32| if black_to_move { -score } else { score };
        let mut found: Vec<_> = info
            .multipv_lines
            .iter()
            .filter(|line| !line.pv.is_empty())
            .collect();
        found.sort_by_key(|line| line.multipv);
        if !found.is_empty() {
            self.lines = found
                .into_iter()
                .map(|line| EngineLine {
                    score: for_white(line.score),
                    depth: line.depth,
                    moves: line.pv.clone(),
                })
                .collect();
        } else if !info.pv.is_empty() {
            self.lines = vec![EngineLine {
                score: for_white(info.score),
                depth: info.depth,
                moves: info.pv.clone(),
            }];
        }
        self.nps = info.nps;
    }

    /// Its speed as "1.2 M pos/s".
    pub fn speed_text(&self) -> String {
        match self.nps {
            0 => String::new(),
            nps if nps >= 1_000_000 => format!("{:.1} M pos/s", nps as f64 / 1e6),
            nps if nps >= 1_000 => format!("{} k pos/s", nps / 1_000),
            nps => format!("{nps} pos/s"),
        }
    }
}

struct Shared {
    /// The position to look at, and its number.
    position: Mutex<(u64, String)>,
    moved: Condvar,
    number: AtomicU64,
    views: Mutex<Vec<EngineView>>,
    /// Counts the changes of `views`.
    version: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn update(&self, engine: usize, change: impl FnOnce(&mut EngineView)) {
        change(&mut lock(&self.views)[engine]);
        self.version.fetch_add(1, Ordering::Release);
    }

    fn go_to(&self, number: impl FnOnce(u64) -> u64, fen: String) {
        let mut position = lock(&self.position);
        *position = (number(position.0), fen);
        self.number.store(position.0, Ordering::Release);
        self.moved.notify_all();
    }

    /// Waits for a position other than `seen`. `None` when the analysis has ended.
    fn next(&self, seen: u64) -> Option<(u64, String)> {
        let position = self
            .moved
            .wait_while(lock(&self.position), |position| position.0 == seen)
            .unwrap_or_else(PoisonError::into_inner);
        (position.0 != ENDED).then(|| position.clone())
    }
}

/// A running analysis. Its engines end with it.
pub struct LiveAnalysis {
    shared: Arc<Shared>,
}

impl LiveAnalysis {
    pub fn start(analysts: Vec<Analyst>, resources: Resources, fen: String) -> Self {
        let shared = Arc::new(Shared {
            position: Mutex::new((1, fen)),
            moved: Condvar::new(),
            number: AtomicU64::new(1),
            views: Mutex::new(
                analysts
                    .iter()
                    .map(|analyst| EngineView::new(analyst.name.clone()))
                    .collect(),
            ),
            version: AtomicU64::new(1),
        });
        for (slot, analyst) in analysts.into_iter().enumerate() {
            let own = shared.clone();
            // An engine ends with the thread that started it, so each has one of its own.
            let started = std::thread::Builder::new()
                .name("mujrim-analysis".to_owned())
                .spawn(move || {
                    if let Err(reason) = think(&own, slot, &analyst, resources) {
                        let reason = mujrim_study::tournament::short_reason(&reason).to_owned();
                        own.update(slot, |view| view.phase = Phase::Failed(reason));
                    }
                });
            if let Err(error) = started {
                shared.update(slot, |view| view.phase = Phase::Failed(error.to_string()));
            }
        }
        Self { shared }
    }

    /// Turns to another position.
    pub fn look_at(&self, fen: &str) {
        if lock(&self.shared.position).1 != fen {
            self.shared
                .go_to(|number| number.wrapping_add(1), fen.to_owned());
        }
    }

    /// What the engines think, if that changed since `version`.
    pub fn news(&self, version: u64) -> Option<(u64, Vec<EngineView>)> {
        let now = self.shared.version.load(Ordering::Acquire);
        (now != version).then(|| (now, lock(&self.shared.views).clone()))
    }
}

impl Drop for LiveAnalysis {
    fn drop(&mut self) {
        self.shared.go_to(|_| ENDED, String::new());
    }
}

fn think(
    shared: &Shared,
    slot: usize,
    analyst: &Analyst,
    resources: Resources,
) -> Result<(), String> {
    let mut session = engine_check::start(
        &analyst.path,
        resources.hash_mb,
        resources.threads,
        &[("MultiPV".to_owned(), resources.lines.to_string())],
    )?;
    types::init();
    let mut seen = 0;
    while let Some((number, fen)) = shared.next(seen) {
        seen = number;
        let mut board = types::Board::from_fen(&fen)?;
        let is_over = final_score(&mut board).is_some();
        shared.update(slot, |view| {
            view.fen.clone_from(&fen);
            view.lines.clear();
            view.phase = if is_over {
                Phase::Finished
            } else {
                Phase::Thinking
            };
        });
        if is_over {
            continue;
        }
        let black_to_move = board.side_to_move == types::Color::Black;
        session.search_interruptible_with_info(
            &SearchRequest::depth_only(fen, NO_LIMIT),
            || shared.number.load(Ordering::Acquire) != number,
            |info| shared.update(slot, |view| view.take(info, black_to_move)),
        )?;
        if shared.number.load(Ordering::Acquire) == number {
            shared.update(slot, |view| view.phase = Phase::Finished);
        }
    }
    Ok(())
}

/// Whether the engines want the same move. Empty for fewer than two of them.
pub fn agreement(views: &[EngineView]) -> String {
    let wishes: Vec<(&str, String)> = views
        .iter()
        .filter_map(|view| {
            let best = view.lines.first()?.moves.first()?;
            let board = types::Board::from_fen(&view.fen).ok()?;
            Some((
                view.name.as_str(),
                mujrim_study::pgn::uci_to_san(&board, best),
            ))
        })
        .collect();
    let [(_, first), others @ ..] = wishes.as_slice() else {
        return String::new();
    };
    if others.is_empty() {
        String::new()
    } else if others.iter().all(|(_, wish)| wish == first) {
        let count = if others.len() == 1 {
            "Both".to_owned()
        } else {
            format!("All {}", others.len() + 1)
        };
        format!("{count} engines prefer {first}.")
    } else {
        let list: Vec<_> = wishes
            .iter()
            .map(|(name, wish)| format!("{name} {wish}"))
            .collect();
        format!("The engines disagree: {}.", list.join(", "))
    }
}

/// The score of a position in which the game has ended.
pub fn final_score(board: &mut types::Board) -> Option<i32> {
    // A draw by repetition or by the count of moves can still be looked at.
    if board.game().is_none() && !board.generate_legal_moves().is_empty() {
        return None;
    }
    let end = board.verdict()?;
    Some(match end.winner.map(types::color_of) {
        None => 0,
        Some(types::Color::White) => score::MATE,
        Some(types::Color::Black) => -score::MATE,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::app_core::storage::test_support::script;
    use mujrim_study::opening::START_FEN;

    /// Thinks until it is stopped, and says how often it was asked.
    const THINKER: &str = r#"asked=0
while read -r line; do case "$line" in
uci) echo "option name MultiPV type spin default 1 min 1 max 9"; echo uciok;;
isready) echo readyok;;
go*) asked=$((asked + 1))
echo "info depth 5 multipv 2 score cp 10 nodes 9 nps 2500000 pv d2d4"
echo "info depth 6 multipv 1 score cp $asked nodes 9 nps 2500000 pv e2e4 e7e5";;
stop) echo "bestmove e2e4";;
quit) exit 0;;
esac; done"#;

    const BLACK_TO_MOVE: &str = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";

    fn start(engines: &[(&str, &str)]) -> LiveAnalysis {
        let analysts = engines
            .iter()
            .map(|(name, body)| Analyst {
                name: (*name).to_owned(),
                path: script(name, body),
            })
            .collect();
        let resources = Resources {
            hash_mb: 16,
            threads: 1,
            lines: 2,
        };
        LiveAnalysis::start(analysts, resources, START_FEN.to_owned())
    }

    fn wait(live: &LiveAnalysis, done: impl Fn(&[EngineView]) -> bool) -> Vec<EngineView> {
        for _ in 0..500 {
            let (_, views) = live.news(0).expect("a first version");
            if done(&views) {
                return views;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("{:?}", live.news(0));
    }

    #[test]
    fn an_engine_goes_on_until_the_position_changes() {
        let live = start(&[("thinker", THINKER)]);
        let views = wait(&live, |views| views[0].lines.len() == 2);
        assert_eq!(views[0].phase, Phase::Thinking);
        assert_eq!(views[0].lines[0].moves, ["e2e4", "e7e5"]);
        assert_eq!(views[0].lines[1].score, 10);
        assert_eq!(views[0].speed_text(), "2.5 M pos/s");

        live.look_at(BLACK_TO_MOVE);
        let views = wait(&live, |views| {
            views[0].fen == BLACK_TO_MOVE && views[0].lines.len() == 2
        });
        assert_eq!(views[0].lines[0].score, -2, "scores are for White");
    }

    #[test]
    fn a_finished_game_has_nothing_to_search() {
        let live = start(&[("thinker", THINKER)]);
        let mated = "rnb1kbnr/pppp1ppp/4p3/8/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 1 3";
        live.look_at(mated);
        let views = wait(&live, |views| views[0].fen == mated);
        assert_eq!(views[0].phase, Phase::Finished);
        let mut board = types::Board::from_fen(mated).expect("a position");
        assert_eq!(final_score(&mut board), Some(-score::MATE));
        assert_eq!(final_score(&mut types::Board::new()), None);
    }

    #[test]
    fn a_failing_engine_says_why_and_the_others_go_on() {
        let live = start(&[
            ("broken", "echo no network >&2; exit 3"),
            ("thinker", THINKER),
        ]);
        let views = wait(&live, |views| {
            matches!(views[0].phase, Phase::Failed(_)) && !views[1].lines.is_empty()
        });
        let Phase::Failed(reason) = &views[0].phase else {
            panic!("the first engine failed");
        };
        assert!(!reason.is_empty());
    }

    #[test]
    fn agreement_needs_the_same_move() {
        types::init();
        let view = |name: &str, best: &str| EngineView {
            fen: START_FEN.to_owned(),
            lines: vec![EngineLine {
                score: 0,
                depth: 1,
                moves: vec![best.to_owned()],
            }],
            ..EngineView::new(name.to_owned())
        };
        let [a, b, c] = [view("A", "e2e4"), view("B", "e2e4"), view("C", "g1f3")];
        assert_eq!(agreement(std::slice::from_ref(&a)), "");
        assert_eq!(
            agreement(&[a.clone(), b.clone()]),
            "Both engines prefer e4."
        );
        assert_eq!(
            agreement(&[a, b, c]),
            "The engines disagree: A e4, B e4, C Nf3."
        );
    }
}
