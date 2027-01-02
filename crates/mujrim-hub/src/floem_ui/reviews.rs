//! Reviewing the game on the Review board: an engine looks at every position, and the moves get
//! their verdicts while it goes on.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use floem::prelude::*;
use types::Square;

use crate::app_core::engine_check;
use crate::app_core::review::{self, Bench, Evaluation, GameReview, JudgedMove, Pace};
use crate::app_core::settings::Screen;
use crate::app_core::tournament_setup::duration_text;

use super::actions;
use super::explore;
use super::remote;
use super::state::{AppHandles, AppState};

const LOOK_EVERY: Duration = Duration::from_millis(200);

#[derive(Clone, Copy)]
pub struct ReviewState {
    /// The list of games is shown instead of the game.
    pub choosing: RwSignal<bool>,
    pub pace: RwSignal<Pace>,
    pub running: RwSignal<bool>,
    pub review: RwSignal<GameReview>,
    pub verdicts: RwSignal<Vec<JudgedMove>>,
    /// What went wrong, or what was done last.
    pub notice: RwSignal<String>,
}

impl ReviewState {
    pub fn new(pace: Pace) -> Self {
        Self {
            choosing: RwSignal::new(true),
            pace: RwSignal::new(pace),
            running: RwSignal::new(false),
            review: RwSignal::new(GameReview::default()),
            verdicts: RwSignal::new(Vec::new()),
            notice: RwSignal::new(String::new()),
        }
    }
}

/// A review an engine is working on.
pub struct RunningReview {
    stop: Arc<AtomicBool>,
    found: Arc<Mutex<Found>>,
    fen: String,
    moves: Vec<String>,
    review: GameReview,
    /// Stands after the last move that has its verdict.
    bench: Option<Bench>,
}

#[derive(Default)]
struct Found {
    evaluations: Vec<Evaluation>,
    ended: Option<Result<(), String>>,
}

pub type ReviewHandle = Rc<RefCell<Option<RunningReview>>>;

impl RunningReview {
    /// Keeps what was found, whatever happens to the engine. A second review that was stopped
    /// early does not replace a longer one, which is returned.
    fn save(&self) -> Result<Option<GameReview>, String> {
        let found = self.review.evaluations.len();
        let before = GameReview::load(&self.fen, &self.moves);
        if let Some(before) = before.filter(|before| before.evaluations.len() > found) {
            return Ok(Some(before));
        }
        if found == 0 {
            return Ok(None);
        }
        self.review.save(&self.fen, &self.moves).map(|()| None)
    }
}

impl Drop for RunningReview {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Shows what is known about the game that was just put on the Review board.
pub fn opened(
    state: AppState,
    handles: &AppHandles,
    then: impl FnOnce(AppState, &AppHandles) + 'static,
) {
    let state = state.on(Screen::Review);
    stop(state, handles);
    show(state, GameReview::default());
    state.reviews.notice.set(String::new());
    state.reviews.choosing.set(false);
    let game = game_here(state);
    let (fen, moves) = game.clone();
    let shown = handles.clone();
    handles.later(
        move || GameReview::load(&fen, &moves),
        move |saved| {
            if game_here(state) != game || state.reviews.running.get_untracked() {
                return;
            }
            if let Some(saved) = saved {
                show(state, saved);
            }
            then(state, &shown);
        },
    );
}

/// The start and the moves of the game on the Review board.
fn game_here(state: AppState) -> (String, Vec<String>) {
    (
        state.board.initial_fen.get_untracked(),
        state.board.move_log.get_untracked(),
    )
}

/// Shows a review, and gives back where the moves it does not know yet can be judged.
fn show(state: AppState, review: GameReview) -> Option<Bench> {
    let (fen, moves) = game_here(state);
    let mut bench = Bench::at(&fen);
    let verdicts = bench.as_mut().map_or_else(Vec::new, |bench| {
        bench.go_on(&moves, &review.evaluations, 0)
    });
    let mut marks = state.board.known_marks(&fen, &moves);
    let mut scores = vec![None; moves.len()];
    for (ply, verdict) in verdicts.iter().enumerate() {
        marks[ply] = Some(verdict.annotation);
        scores[ply] = Some(verdict.after);
    }
    state.board.move_annotations.set(marks);
    state.board.analysis_scores.set(scores);
    state.reviews.verdicts.set(verdicts);
    state.reviews.review.set(review);
    bench
}

/// Shows what the engine has found since the last look.
fn add(state: AppState, running: &mut RunningReview, news: Vec<Evaluation>) {
    running.review.evaluations.extend(news.iter().cloned());
    let done = state.reviews.verdicts.with_untracked(Vec::len);
    let verdicts = running.bench.as_mut().map_or_else(Vec::new, |bench| {
        bench.go_on(&running.moves, &running.review.evaluations, done)
    });
    if !verdicts.is_empty() {
        state.board.move_annotations.update(|marks| {
            for (mark, verdict) in marks.iter_mut().skip(done).zip(&verdicts) {
                *mark = Some(verdict.annotation);
            }
        });
        state.board.analysis_scores.update(|scores| {
            for (score, verdict) in scores.iter_mut().skip(done).zip(&verdicts) {
                *score = Some(verdict.after);
            }
        });
        state
            .reviews
            .verdicts
            .update(|known| known.extend(verdicts));
    }
    state
        .reviews
        .review
        .update(|review| review.evaluations.extend(news));
}

/// Whether every move of the game has its verdict.
pub fn is_complete(state: AppState) -> bool {
    let moves = state.board.move_log.with(Vec::len);
    moves > 0 && state.reviews.verdicts.with(Vec::len) == moves
}

/// Reviews the game on the board. A review that was stopped goes on where it ended, a complete
/// one starts again.
pub fn start(state: AppState, handles: &AppHandles) {
    let state = state.on(Screen::Review);
    let moves = state.board.move_log.get_untracked();
    if moves.is_empty() || state.reviews.running.get_untracked() {
        return;
    }
    if remote::engines_rest(state) {
        let notice = remote::ENGINES_REST.to_owned();
        return state.reviews.notice.set(notice);
    }
    let Some(engine) = explore::chosen(state).into_iter().next() else {
        state.reviews.notice.set(
            "No engine is installed. The Engines page of Develop shows where they belong."
                .to_owned(),
        );
        return;
    };
    let mut review = state.reviews.review.get_untracked();
    if review.engine != engine.name || is_complete(state) {
        review = GameReview {
            engine: engine.name.clone(),
            evaluations: Vec::new(),
        };
    }
    let known = review.evaluations.len();
    let fen = state.board.initial_fen.get_untracked();
    let (hash_mb, threads) = state
        .engine_cfg
        .with_untracked(|cfg| (cfg.hash_mb as usize, cfg.threads as usize));
    let pace = state.reviews.pace.get_untracked().per_position();
    let stop = Arc::new(AtomicBool::new(false));
    let found = Arc::new(Mutex::new(Found::default()));
    let worker = std::thread::Builder::new()
        .name("mujrim-review".to_owned())
        .spawn({
            let (stop, found) = (stop.clone(), found.clone());
            let (fen, moves) = (fen.clone(), moves.clone());
            move || {
                let lock = || found.lock().unwrap_or_else(PoisonError::into_inner);
                let ended = engine_check::start(&engine.path, hash_mb, threads, &review::options())
                    .and_then(|mut session| {
                        review::evaluate_game(
                            &mut session,
                            &fen,
                            &moves,
                            known,
                            pace,
                            &stop,
                            |evaluation| lock().evaluations.push(evaluation),
                        )
                    });
                lock().ended = Some(ended);
            }
        });
    if let Err(error) = worker {
        state
            .reviews
            .notice
            .set(format!("The review could not start: {error}"));
        return;
    }
    let bench = show(state, review.clone());
    let current = stop.clone();
    *handles.review.borrow_mut() = Some(RunningReview {
        stop,
        found,
        fen,
        moves,
        review,
        bench,
    });
    state.reviews.notice.set(String::new());
    state.reviews.running.set(true);
    tick(state, handles.clone(), current);
}

/// Ends the review and keeps the verdicts it has.
pub fn stop(state: AppState, handles: &AppHandles) {
    let Some(running) = handles.review.borrow_mut().take() else {
        return;
    };
    let state = state.on(Screen::Review);
    state.reviews.running.set(false);
    running.stop.store(true, Ordering::Relaxed);
    let game = (running.fen.clone(), running.moves.clone());
    handles.later(
        move || running.save(),
        move |saved| match saved {
            Ok(Some(before)) => {
                if game_here(state) == game && !state.reviews.running.get_untracked() {
                    show(state, before);
                }
            }
            Ok(None) => {}
            Err(error) => state.reviews.notice.set(error),
        },
    );
}

/// Looks for news of the review with this flag, until it ends or another one takes its place.
fn tick(state: AppState, handles: AppHandles, current: Arc<AtomicBool>) {
    Timer::after(LOOK_EVERY, move || {
        let ended = {
            let mut running = handles.review.borrow_mut();
            let Some(running) = running
                .as_mut()
                .filter(|running| Arc::ptr_eq(&running.stop, &current))
            else {
                return;
            };
            let (news, ended) = {
                let mut found = running.found.lock().unwrap_or_else(PoisonError::into_inner);
                (std::mem::take(&mut found.evaluations), found.ended.take())
            };
            if !news.is_empty() {
                add(state, running, news);
            }
            ended
        };
        match ended {
            None => tick(state, handles, current),
            Some(result) => {
                stop(state, &handles);
                if let Err(error) = result {
                    let reason = mujrim_study::tournament::short_reason(&error);
                    state.reviews.notice.set(format!(
                        "The engine stopped: {reason}. The verdicts so far are kept. Start the \
                         review again, or choose another engine in Analysis."
                    ));
                }
            }
        }
    });
}

/// What the review thinks of the position after `ply` moves, for White.
pub fn score_at(state: AppState, ply: usize) -> Option<i32> {
    state
        .reviews
        .review
        .with_untracked(|review| review.evaluations.get(ply).map(|seen| seen.score))
}

/// "Move 18 of 64 · about 20 s left"
pub fn progress_text(state: AppState) -> String {
    let moves = state.board.move_log.with(Vec::len);
    let done = state.reviews.review.with(|review| review.done(moves));
    let left = state.reviews.pace.get().per_position() * (moves - done) as u32;
    format!(
        "Move {done} of {moves} · about {} left",
        duration_text(left)
    )
}

/// The squares that show why the move on the board was weak. Only the Review screen has them.
pub fn broken_squares(state: AppState) -> Vec<Square> {
    if state.board.screen != Screen::Review {
        return Vec::new();
    }
    let ply = state.board.review_ply.get();
    let ply = ply.unwrap_or_else(|| state.board.move_log.with(Vec::len));
    state
        .reviews
        .verdicts
        .with(|verdicts| {
            let verdict = ply.checked_sub(1).and_then(|index| verdicts.get(index));
            let broken = verdict.and_then(|verdict| verdict.broken.as_ref());
            broken.map(|broken| broken.squares.clone())
        })
        .unwrap_or_default()
}

/// The half moves that were mistakes or blunders, counted from 1.
pub fn costly(state: AppState) -> Vec<usize> {
    state.reviews.verdicts.with(|verdicts| {
        verdicts
            .iter()
            .enumerate()
            .filter(|(_, verdict)| verdict.is_costly())
            .map(|(index, _)| index + 1)
            .collect()
    })
}

/// Goes to the next mistake after the move on the board, or the one before it. After the last one
/// comes the first again.
pub fn step_to_mistake(state: AppState, handles: &AppHandles, forward: bool) {
    let shown = state.board.shown_ply();
    let costly = costly(state);
    let target = if forward {
        costly.iter().find(|ply| **ply > shown).or(costly.first())
    } else {
        costly
            .iter()
            .rev()
            .find(|ply| **ply < shown)
            .or(costly.last())
    };
    if let Some(ply) = target {
        actions::view_ply(state, handles, *ply);
    }
}

/// Turns the mistakes of the game into puzzles for Learn.
pub fn practise(state: AppState, handles: &AppHandles) {
    let added = {
        let mut training = handles.training.borrow_mut();
        let Some(store) = training.as_mut() else {
            state
                .reviews
                .notice
                .set("The puzzle collection could not be opened.".to_owned());
            return;
        };
        state.reviews.verdicts.with_untracked(|verdicts| {
            verdicts
                .iter()
                .filter(|verdict| verdict.is_costly())
                .try_fold(0, |added, verdict| {
                    store
                        .add(verdict.puzzle())
                        .map(|new| added + usize::from(new))
                })
        })
    };
    actions::refresh_training_due(state, handles);
    state.reviews.notice.set(match added {
        Ok(0) => "These mistakes are in Learn already.".to_owned(),
        Ok(1) => "One puzzle was added to Learn.".to_owned(),
        Ok(count) => format!("{count} puzzles were added to Learn."),
        Err(error) => format!("The puzzles could not be saved: {error}"),
    });
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app_core::storage::test_support::engine;
    use crate::floem_ui::harness::{DEFAULT_SIZE, TestApp, library};
    use floem::kurbo::Point;
    use mujrim_study::board_marks::ArrowRole;

    /// Finds 1. f3 e5 2. g4 the losing moves they are.
    const JUDGE: &str = r#"while read -r line; do case "$line" in
uci) echo "id name Judge"; echo uciok;;
isready) echo readyok;;
position*"f2f3 e7e5 g2g4") s="mate 1"; m=d8h4;;
position*"f2f3 e7e5") s="cp -30"; m=g1h3;;
position*"f2f3") s="cp 20"; m=e7e5;;
position*) s="cp 30"; m=e2e4;;
go*) DELAY echo "info depth 8 score $s nodes 9 nps 900 pv $m"; echo "bestmove $m";;
quit) exit 0;;
esac; done"#;

    fn app(delay: &str) -> TestApp {
        engine("judge", &JUDGE.replace("DELAY", delay));
        let mut app = TestApp::open_with(DEFAULT_SIZE, |_, _| {
            library()
                .import_pgn_text(
                    "[White \"Ada\"]\n[Black \"Bo\"]\n[Result \"0-1\"]\n\n1. f3 e5 2. g4 Qh4# 0-1\n",
                )
                .expect("import");
        });
        app.click("Review");
        app.click("Ada – Bo");
        app
    }

    fn wait(app: &mut TestApp, what: &str, done: impl Fn(&TestApp) -> bool) {
        for _ in 0..300 {
            app.settle();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("{what}; the window shows {:?}", app.texts());
    }

    #[test]
    fn a_review_finds_the_blunder_and_is_kept() {
        let mut app = app("");
        assert!(app.shows("Review game"));
        app.click("Review game");
        wait(&mut app, "the review ends", |app| {
            !app.state.reviews.running.get_untracked()
                && app.state.reviews.verdicts.with_untracked(Vec::len) == 4
        });
        assert!(app.shows("Clown (blunder)"), "{:?}", app.texts());
        assert!(app.shows("Checkmate."));
        // The report opens at its top, where the accuracy is.
        assert!(app.shows("accuracy"));
        let panel = Point::new(DEFAULT_SIZE.0 - 150.0, 640.0);
        app.scroll_to(panel, "Practise in Learn");
        app.click("Next mistake");
        let board = app.board(Screen::Review);
        assert_eq!(board.review_ply.get_untracked(), Some(3));
        assert!(app.shows("2. g4 · Clown (blunder)"));
        assert!(app.shows("Nh3 was better. This allows mate in 1."));
        // The principle that it broke, and the squares that show it.
        assert!(app.shows("This allows Qh4#."), "{:?}", app.texts());
        assert!(app.shows("Principles to work on") && app.shows("White 1"));
        let title = app.labels("See their checks first");
        assert!(title.iter().all(|it| app.window_rect(*it).width() > 60.0));
        let review = app.state.on(Screen::Review);
        assert_eq!(broken_squares(review), [Square::H4, Square::E1]);
        app.click("Show the better move");
        assert_eq!(board.review_ply.get_untracked(), Some(2));
        let arrows = board.game.with_untracked(|game| {
            let arrows = &game.as_ref().expect("a game").overlay_arrows;
            arrows
                .iter()
                .filter(|arrow| arrow.role == ArrowRole::EngineBest)
                .map(|arrow| format!("{}{}", arrow.from, arrow.to))
                .collect::<Vec<_>>()
        });
        assert_eq!(arrows, ["g1h3"]);
        app.window.scroll_down(panel.x, panel.y, -4_000.0);
        app.settle();
        app.click("Moves");
        assert!(!app.shows("Costly moves"));
        assert!(app.shows("Import / Export"), "{:?}", app.texts());
        app.click("Report");
        app.scroll_to(panel, "Practise in Learn");

        app.click("Practise in Learn");
        assert!(app.shows("One puzzle was added to Learn."));
        assert!(
            app.state
                .training_due
                .with_untracked(|due| { due.iter().any(|item| item.puzzle.solution == ["g1h3"]) })
        );

        // It is still there when the game is opened again.
        app.click("All games");
        app.click("Ada – Bo");
        assert_eq!(app.state.reviews.verdicts.with_untracked(Vec::len), 4);
        assert!(app.shows("Review again"));
    }

    #[test]
    fn a_stopped_review_keeps_its_verdicts_and_goes_on() {
        let mut app = app("sleep 0.3;");
        app.click("Review game");
        wait(&mut app, "the first verdicts appear", |app| {
            app.state.reviews.verdicts.with_untracked(Vec::len) >= 1
        });
        app.click("Stop review");
        let kept = app.state.reviews.verdicts.with_untracked(Vec::len);
        assert!((1..4).contains(&kept), "{kept}");
        assert!(app.shows("Go on with the review"));
        app.click("Go on with the review");
        wait(&mut app, "the review ends", |app| {
            !app.state.reviews.running.get_untracked()
                && app.state.reviews.verdicts.with_untracked(Vec::len) == 4
        });
        // Another look that ends early does not lose what is known.
        app.click("Review again");
        app.click("Stop review");
        assert_eq!(app.state.reviews.verdicts.with_untracked(Vec::len), 4);
    }

    #[test]
    fn pressing_the_graph_shows_the_move() {
        let mut app = app("");
        app.click("Review game");
        wait(&mut app, "the review ends", |app| {
            !app.state.reviews.running.get_untracked()
        });
        let graph = app.window_rect(app.labels("Score graph")[0]);
        app.click_at(Point::new(graph.x0 + 2.0, graph.center().y));
        assert_eq!(
            app.board(Screen::Review).review_ply.get_untracked(),
            Some(1)
        );
    }

    #[test]
    fn without_an_engine_the_review_says_what_is_missing() {
        let mut app = app("");
        std::fs::remove_file(crate::app_core::storage::engine_dirs()[0].join("judge"))
            .expect("the test engine");
        actions::look_for_engines(app.state, &app.handles);
        app.settle();
        app.click("Review game");
        assert!(
            app.shows(
                "No engine is installed. The Engines page of Develop shows where they belong."
            )
        );
    }
}
