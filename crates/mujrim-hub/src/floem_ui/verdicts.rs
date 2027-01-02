//! The signs on moves while they are played: an engine beside the board judges the moves of the
//! analysis, of games between engines and of finished games. Any engine can do it.

use std::cell::{OnceCell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};

use floem::prelude::*;
use floem::reactive::{ChannelSignal, Effect};

use crate::app_core::engine::cores;
use crate::app_core::judge::{Case, Judge, Verdict};
use crate::app_core::settings::Screen;

use super::state::{AppHandles, AppState};
use super::{actions, events, explore};

#[derive(Default)]
pub struct Bench {
    sitting: Option<Sitting>,
    asked: Case,
    /// An engine that did not work is not asked again until another one is chosen.
    failed: Option<PathBuf>,
}

/// An engine that judges the moves of one board.
struct Sitting {
    judge: Judge,
    screen: Screen,
    engine: PathBuf,
    /// The place in the line that the board shows.
    shown: usize,
}

pub type JudgeHandle = Rc<RefCell<Bench>>;

/// What an engine says, with the board it judges and its file.
type News = (Screen, PathBuf, Result<Verdict, String>);

/// Hands what the engines say to the boards.
fn hear(state: AppState, handles: &AppHandles) -> Sender<News> {
    let (told, news) = mpsc::channel();
    let scope = handles.ui_scope;
    let news = scope.enter(|| ChannelSignal::new(news));
    let judge = handles.judge.clone();
    scope.create_effect(move |_| {
        news.with(|news: &Option<News>| match news {
            Some((screen, _, Ok(verdict))) => show(state.on(*screen), verdict),
            Some((_, engine, Err(_))) => {
                let mut bench = judge.borrow_mut();
                // One that was replaced may fail without harm to the present one.
                let sits = bench
                    .sitting
                    .as_ref()
                    .is_some_and(|now| now.engine == *engine);
                if sits {
                    bench.sitting = None;
                    bench.failed = Some(engine.clone());
                }
            }
            None => {}
        });
    });
    told
}

/// Keeps the moves of the board in sight judged.
pub fn follow(state: AppState, handles: AppHandles) {
    let told = OnceCell::new();
    Effect::new(move |_| {
        let wanted = wanted(state);
        let mut bench = handles.judge.borrow_mut();
        let Some((screen, engine, case, shown)) = wanted else {
            *bench = Bench::default();
            return;
        };
        if bench.failed.as_ref() == Some(&engine) {
            return;
        }
        let sits = |now: &Sitting| now.engine == engine && now.screen == screen;
        if !bench.sitting.as_ref().is_some_and(sits) {
            if case.open.is_empty() {
                return;
            }
            let told = told.get_or_init(|| hear(state, &handles)).clone();
            let say = {
                let engine = engine.clone();
                move |said| {
                    // The window may be gone.
                    let _ = told.send((screen, engine.clone(), said));
                }
            };
            bench.asked = Case::default();
            bench.sitting = Judge::start(&engine, say).map(|judge| Sitting {
                judge,
                screen,
                engine,
                shown,
            });
        } else if let Some(now) = &bench.sitting {
            // Every verdict brings this here again, and the engine already knows the rest.
            let asked = &bench.asked;
            let known = asked.fen == case.fen && asked.moves == case.moves && now.shown == shown;
            if known && case.open.iter().all(|place| asked.open.contains(place)) {
                return;
            }
        }
        if let Some(now) = bench.sitting.as_mut() {
            now.shown = shown;
            now.judge.take(case.clone());
            bench.asked = case;
        }
    });
}

/// The moves that should have a sign and have none, the nearest to the one on the board first.
fn wanted(state: AppState) -> Option<(Screen, PathBuf, Case, usize)> {
    let screen = state.screen.get();
    let state = state.on(screen);
    let board = state.board;
    let judged = match screen {
        Screen::Analysis => state.explore.running.get(),
        Screen::Play => judges_games(state) && !state.play_setup.get(),
        Screen::Tournaments => {
            judges_games(state) && !state.event_setup.get() && !events::shows_grid(state)
        }
        _ => false,
    };
    if !judged || board.editing.get() || !actions::shows_engine_help(state) {
        return None;
    }
    let fen = board.initial_fen.get();
    // What a move is worth in a variant is another matter.
    if types::split_fen(&fen).0 != types::Variant::Standard {
        return None;
    }
    let engine = explore::chosen(state).into_iter().next()?.path;
    let moves = board.move_log.get();
    let shown = board.review_ply.get().unwrap_or(moves.len());
    let mut open: Vec<usize> = board.move_annotations.with(|marks| {
        let has_none = |place: &usize| marks.get(*place).copied().flatten().is_none();
        (0..moves.len()).filter(has_none).collect()
    });
    open.sort_by_key(|place| (place + 1).abs_diff(shown));
    Some((screen, engine, Case { fen, moves, open }, shown))
}

/// Whether the person wants it, and a core is free beside the engines that play on clocks.
fn judges_games(state: AppState) -> bool {
    let busy = match state.board.screen {
        Screen::Tournaments => state
            .event_rules
            .with(|rules| rules.engine_threads as usize),
        _ => state.engine_cfg.with(|config| config.threads as usize),
    };
    state.settings.with(|settings| settings.judge_games) && cores() > busy
}

fn show(state: AppState, verdict: &Verdict) {
    let board = state.board;
    let same = board.initial_fen.with_untracked(|fen| *fen == verdict.fen)
        && board
            .move_log
            .with_untracked(|moves| moves.starts_with(&verdict.moves));
    let Some(place) = verdict.moves.len().checked_sub(1).filter(|_| same) else {
        return;
    };
    board.move_annotations.update(|marks| {
        if marks.len() <= place {
            marks.resize(place + 1, None);
        }
        marks[place] = marks[place].or(Some(verdict.annotation));
    });
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Duration;

    use mujrim_study::annotation::MoveAnnotation;

    use super::*;
    use crate::app_core::engine::PlayerConfig;
    use crate::app_core::storage::test_support::engine;
    use crate::floem_ui::harness::TestApp;

    /// Knows only one line. After 1. e4 e5 2. Qh5 Nc6 3. Bc4 Nf6 it finds the mate, and thinks
    /// little of everything else White could do there.
    const ONE_LINE: &str = r#"s=0; m=e2e4
while read -r line; do case "$line" in
uci) echo "id name Plain"; echo uciok;;
isready) echo readyok;;
position*g8f6) s=900; m=h5f7;;
position*g8f6\ *) s=40; m=a7a6;;
position*f1c4) s=0; m=g7g6;;
position*b8c6) s=0; m=f1c4;;
position*d1h5) s=0; m=b8c6;;
position*e7e5) s=0; m=d1h5;;
position*e2e4) s=0; m=e7e5;;
position*) s=0; m=e2e4;;
go*) echo "info depth 3 score cp $s nodes 9 nps 900 pv $m"; echo "bestmove $m";;
quit) exit 0;;
esac; done"#;

    fn with_engine(name: &str) -> TestApp {
        engine(name, ONE_LINE);
        let mut app = TestApp::open();
        actions::look_for_engines(app.state, &app.handles);
        app.settle();
        app
    }

    fn wait(app: &mut TestApp, screen: Screen, count: usize) -> Vec<Option<MoveAnnotation>> {
        for _ in 0..400 {
            app.settle();
            let marks = app.board(screen).move_annotations.get_untracked();
            if marks.iter().flatten().count() >= count {
                return marks;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let marks = app.board(screen).move_annotations.get_untracked();
        panic!("{marks:?} instead of {count} signs");
    }

    #[test]
    fn moves_on_the_analysis_board_get_their_signs_from_any_engine() {
        let mut app = with_engine("plain");
        app.state.screen.set(Screen::Analysis);
        app.settle();
        for uci in ["e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g8f6"] {
            app.play(uci);
        }
        assert!(app.handles.judge.borrow().sitting.is_none());
        explore::start(app.state, &app.handles);
        let marks = wait(&mut app, Screen::Analysis, 6);
        assert_eq!(marks[5], Some(MoveAnnotation::Blunder));
        assert_eq!(marks[0], Some(MoveAnnotation::Best));
        app.play("h5f7");
        let marks = wait(&mut app, Screen::Analysis, 7);
        // The engine names no second line, so the other moves were tried one by one.
        assert_eq!(marks[6], Some(MoveAnnotation::Alpha));
        explore::stop(app.state, &app.handles);
        app.settle();
        assert!(app.handles.judge.borrow().sitting.is_none());
    }

    #[test]
    fn a_game_of_a_person_gets_its_signs_when_it_is_over() {
        let mut app = with_engine("plain");
        let board = app.state.board;
        for white in [true, false] {
            app.state.next_player(white).set(PlayerConfig::Human);
        }
        app.click("Start game");
        for uci in ["e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g8f6"] {
            app.play(uci);
        }
        assert!(app.handles.judge.borrow().sitting.is_none());
        assert_eq!(board.move_annotations.get_untracked(), [None; 6]);
        app.play("h5f7");
        let marks = wait(&mut app, Screen::Play, 7);
        assert_eq!(marks[6], Some(MoveAnnotation::Alpha));

        // Not for somebody who switched it off.
        app.state
            .settings
            .update(|settings| settings.judge_games = false);
        app.settle();
        assert!(app.handles.judge.borrow().sitting.is_none());
    }

    #[test]
    fn an_engine_that_fails_is_not_asked_again() {
        let broken = "read -r line; echo nonsense; exit 1";
        let path = engine("broken", broken);
        let mut app = TestApp::open();
        actions::look_for_engines(app.state, &app.handles);
        app.state.screen.set(Screen::Analysis);
        app.settle();
        app.play("e2e4");
        app.state.explore.running.set(true);
        for _ in 0..300 {
            app.settle();
            if app.handles.judge.borrow().failed.as_ref() == Some(&path) {
                app.play("e7e5");
                assert!(app.handles.judge.borrow().sitting.is_none());
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the engine still counts as one that works");
    }

    #[test]
    fn signs_go_to_the_board_that_is_in_front() {
        let mut app = with_engine("plain");
        let play = app.board(Screen::Play);
        for white in [true, false] {
            app.state.next_player(white).set(PlayerConfig::Human);
        }
        app.click("Start game");
        for uci in ["e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g8f6", "h5f7"] {
            app.play(uci);
        }
        wait(&mut app, Screen::Play, 7);
        app.state.screen.set(Screen::Analysis);
        app.settle();
        app.play("e2e4");
        explore::start(app.state, &app.handles);
        wait(&mut app, Screen::Analysis, 1);
        let sits = || {
            let bench = app.handles.judge.borrow();
            bench.sitting.as_ref().map(|sitting| sitting.screen)
        };
        assert_eq!(sits(), Some(Screen::Analysis));
        play.move_annotations.set(vec![None; 7]);
        app.state.screen.set(Screen::Play);
        wait(&mut app, Screen::Play, 7);
    }

    #[test]
    fn a_late_failure_does_not_end_the_engine_that_sits_now() {
        let mut app = with_engine("plain");
        app.state.screen.set(Screen::Analysis);
        app.settle();
        app.play("e2e4");
        explore::start(app.state, &app.handles);
        wait(&mut app, Screen::Analysis, 1);
        let told = hear(app.state, &app.handles);
        let gone = PathBuf::from("gone");
        told.send((Screen::Analysis, gone, Err("it ended".to_owned())))
            .expect("somebody listens");
        for _ in 0..20 {
            app.settle();
            std::thread::sleep(Duration::from_millis(5));
        }
        let bench = app.handles.judge.borrow();
        assert!(bench.sitting.is_some() && bench.failed.is_none());
    }
}
