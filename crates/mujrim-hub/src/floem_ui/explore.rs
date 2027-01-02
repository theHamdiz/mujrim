//! The engines of the analysis board: starting and stopping them, and showing what they think.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use floem::prelude::*;
use floem::reactive::Effect;
use mujrim_study::board_marks::{ArrowRole, BoardArrow, MarkColor, arrows_from_uci_pv};

use crate::app_core::engine::QuickTournamentEngine;
use crate::app_core::engine_check::EngineHealth;
use crate::app_core::live_analysis::{Analyst, EngineView, LiveAnalysis, Phase, Resources};
use crate::app_core::logic;
use crate::app_core::settings::Screen;

use super::actions;
use super::develop;
use super::remote;
use super::state::{AppHandles, AppState};

/// How many moves of a line can be shown and pressed.
pub const LINE_MOVES: usize = 10;
pub const MOST_LINES: i32 = 5;

const LOOK_EVERY: Duration = Duration::from_millis(150);

#[derive(Clone, Copy)]
pub struct ExploreState {
    pub running: RwSignal<bool>,
    pub views: RwSignal<Vec<EngineView>>,
    /// How many of its best moves each engine shows.
    pub lines: RwSignal<i32>,
    /// The version of `views`.
    version: RwSignal<u64>,
    /// Whether somebody asks the engines for news again and again.
    asks: RwSignal<bool>,
}

impl ExploreState {
    pub fn new(lines: i32) -> Self {
        Self {
            running: RwSignal::new(false),
            views: RwSignal::new(Vec::new()),
            lines: RwSignal::new(lines.clamp(1, 5)),
            version: RwSignal::new(0),
            asks: RwSignal::new(false),
        }
    }
}

pub type LiveHandle = Rc<RefCell<Option<LiveAnalysis>>>;

/// Every engine that can be chosen. Those that failed their check stay in the list, with the
/// reason beside them.
pub fn roster(state: AppState) -> Vec<Analyst> {
    state.installed.with(|installed| {
        let analyst = |engine: &QuickTournamentEngine| Analyst {
            name: engine.name.clone(),
            path: engine.path.clone(),
        };
        installed.engines.iter().map(analyst).collect()
    })
}

/// The engines that take part: the ones the person chose, or else the first that works.
pub fn chosen(state: AppState) -> Vec<Analyst> {
    let wanted = state
        .settings
        .with(|settings| settings.analysis_engines.clone());
    let roster = roster(state);
    let picked: Vec<Analyst> = roster
        .iter()
        .filter(|engine| {
            wanted
                .iter()
                .any(|path| engine.path.as_os_str() == path.as_str())
        })
        .cloned()
        .collect();
    if !picked.is_empty() {
        return picked;
    }
    let works = |engine: &&Analyst| {
        state
            .engine_health
            .with(|known| !matches!(known.get(&engine.path), Some(EngineHealth::Failed(_))))
    };
    roster
        .iter()
        .find(works)
        .or(roster.first())
        .cloned()
        .into_iter()
        .collect()
}

pub fn choose(state: AppState, handles: &AppHandles, engine: &Analyst, on: bool) {
    let mut chosen: Vec<String> = chosen(state)
        .into_iter()
        .filter(|other| other.path != engine.path)
        .map(|other| other.path.to_string_lossy().into_owned())
        .collect();
    if on {
        chosen.push(engine.path.to_string_lossy().into_owned());
    }
    if chosen.is_empty() {
        state
            .on(Screen::Analysis)
            .board
            .status
            .set("At least one engine takes part. Switch another one on first.".to_owned());
        return;
    }
    actions::update_settings(state, |settings| settings.analysis_engines = chosen);
    restart(state, handles);
}

/// Changes how the engines search, and lets running ones start again with it.
pub fn configure(state: AppState, handles: &AppHandles, change: impl FnOnce()) {
    change();
    restart(state, handles);
}

fn restart(state: AppState, handles: &AppHandles) {
    if state.explore.running.get_untracked() {
        start(state, handles);
    }
}

pub fn toggle(state: AppState, handles: &AppHandles) {
    if state.explore.running.get_untracked() {
        stop(state, handles);
    } else {
        start(state, handles);
    }
}

pub fn start(state: AppState, handles: &AppHandles) {
    let state = state.on(Screen::Analysis);
    let board = state.board;
    if remote::engines_rest(state) {
        board.status.set(remote::ENGINES_REST.to_owned());
        return;
    }
    let engines = chosen(state);
    if engines.is_empty() {
        board.status.set(
            "No engine is installed. The Engines page of Develop shows where they belong."
                .to_owned(),
        );
        return;
    }
    if board.editing.get_untracked() {
        actions::finish_edit(state);
        if board.editing.get_untracked() {
            return;
        }
    }
    let Some(fen) = shown_fen(state) else {
        return;
    };
    let cfg = state.engine_cfg.get_untracked().within_limits();
    let live = LiveAnalysis::start(
        engines,
        Resources {
            hash_mb: cfg.hash_mb as usize,
            threads: cfg.threads as usize,
            lines: state.explore.lines.get_untracked().clamp(1, MOST_LINES) as usize,
        },
        fen,
    );
    board.status.set(String::new());
    *handles.live.borrow_mut() = Some(live);
    state.explore.version.set(0);
    state.explore.running.set(true);
    if !state.explore.asks.get_untracked() {
        state.explore.asks.set(true);
        tick(state, handles.clone());
    }
}

/// Ends the engines. What they found stays on the screen.
pub fn stop(state: AppState, handles: &AppHandles) {
    let _ = handles.live.borrow_mut().take();
    state.explore.running.set(false);
}

fn shown_fen(state: AppState) -> Option<String> {
    state
        .board
        .game
        .with(|game| game.as_ref().map(|game| game.board.to_fen()))
}

/// Points the engines at the position on the analysis board whenever it changes.
pub fn follow_board(state: AppState, handles: AppHandles) {
    let state = state.on(Screen::Analysis);
    Effect::new(move |_| {
        if state.board.editing.get() {
            stop(state, &handles);
            return;
        }
        if let (Some(fen), Some(live)) = (shown_fen(state), handles.live.borrow().as_ref()) {
            live.look_at(&fen);
        }
    });
}

fn tick(state: AppState, handles: AppHandles) {
    Timer::after(LOOK_EVERY, move || {
        if !state.is_shown() {
            // Nobody sees it, and other engines may need the processor.
            stop(state, &handles);
        }
        if !state.explore.running.get_untracked() {
            state.explore.asks.set(false);
            return;
        }
        let news = handles
            .live
            .borrow()
            .as_ref()
            .and_then(|live| live.news(state.explore.version.get_untracked()));
        if let Some((version, views)) = news {
            state.explore.version.set(version);
            show(state, views);
        }
        tick(state, handles);
    });
}

fn show(state: AppState, views: Vec<EngineView>) {
    let fen = state
        .board
        .game
        .with_untracked(|game| game.as_ref().map(|game| game.board.to_fen()))
        .unwrap_or_default();
    let all_failed = views
        .iter()
        .all(|view| matches!(view.phase, Phase::Failed(_)));
    if let Some(best) = views
        .iter()
        .find(|view| view.fen == fen)
        .and_then(|view| view.lines.first())
    {
        develop::set(state.board.eval_bar_fen, fen.clone());
        develop::set(state.board.eval_bar_cp, Some(best.score));
    }
    state.board.draw_engine_arrows(&arrows(&views, &fen));
    state.explore.views.set(views);
    if all_failed {
        state.explore.running.set(false);
    }
}

/// The best move of every engine, and the other choices of the first one.
fn arrows(views: &[EngineView], fen: &str) -> Vec<BoardArrow> {
    let mut arrows: Vec<BoardArrow> = Vec::new();
    for (slot, view) in views.iter().enumerate().filter(|(_, view)| view.fen == fen) {
        let shown = if slot == 0 { view.lines.len() } else { 1 };
        for (rank, line) in view.lines.iter().take(shown).enumerate() {
            let role = if rank == 0 {
                ArrowRole::EngineBest
            } else {
                ArrowRole::EngineAlternate
            };
            let color = MarkColor::for_engine_index(slot);
            for arrow in
                arrows_from_uci_pv(fen, &line.moves, color, role, 1, None).unwrap_or_default()
            {
                if !arrows
                    .iter()
                    .any(|known| (known.from, known.to) == (arrow.from, arrow.to))
                {
                    // One move each: there is no order to number.
                    arrows.push(BoardArrow {
                        step: None,
                        ..arrow
                    });
                }
            }
        }
    }
    arrows
}

/// The first moves of a line as they are written, with their numbers: "14. Nf3", "Nc6".
pub fn line_text(fen: &str, moves: &[String]) -> Vec<String> {
    let Ok(mut board) = types::Board::from_fen(fen) else {
        return Vec::new();
    };
    let mut words = Vec::new();
    for (index, uci) in moves.iter().take(LINE_MOVES).enumerate() {
        let san = mujrim_study::pgn::uci_to_san(&board, uci);
        let white = board.side_to_move == types::Color::White;
        if logic::apply_uci_move(&mut board, uci).is_err() {
            break;
        }
        let number = logic::move_number(fen, index);
        words.push(if white {
            format!("{number}. {san}")
        } else if index == 0 {
            format!("{number}… {san}")
        } else {
            san
        });
    }
    words
}

/// Plays the first `count` moves of a line an engine shows.
pub fn play_line(state: AppState, handles: &AppHandles, engine: usize, line: usize, count: usize) {
    let state = state.on(Screen::Analysis);
    let Some((fen, moves)) = state.explore.views.with_untracked(|views| {
        let view = views.get(engine)?;
        let moves = &view.lines.get(line)?.moves;
        Some((view.fen.clone(), moves.get(..count)?.to_vec()))
    }) else {
        return;
    };
    let board = state.board;
    if board
        .game
        .with_untracked(|game| game.as_ref().map(|game| game.board.to_fen()) != Some(fen))
    {
        board
            .status
            .set("The board has moved on. Press a move of the new lines.".to_owned());
        return;
    }
    let ply = board.shown_ply();
    let mut whole = board.move_log.with_untracked(|moves| moves[..ply].to_vec());
    whole.extend(moves);
    let end = whole.len();
    show_line(state, handles, whole, end);
}

/// Shows another line from the same start, after `ply` of its moves.
pub fn show_line(state: AppState, handles: &AppHandles, line: Vec<String>, ply: usize) {
    match state.board.switch_to(line, ply) {
        Ok(()) => actions::view_ply(state, handles, ply),
        Err(error) => state.board.status.set(error),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use floem::ui_events::keyboard::{Code, Key, Modifiers, NamedKey};

    use super::*;
    use crate::app_core::storage::test_support::{KNIGHTS, engine};
    use crate::floem_ui::harness::{DEFAULT_SIZE, TestApp};
    use mujrim_study::opening::START_FEN;

    /// Shows the answers to 1. e4 and 1. d4, and thinks until it is stopped.
    const ADVISER: &str = r#"while read -r line; do case "$line" in
uci) echo "id name Adviser"; echo "option name MultiPV type spin default 1 min 1 max 9"; echo uciok;;
isready) echo readyok;;
position*" b "*) m="e7e5 g1f3"; n="c7c5";;
position*) m="e2e4 e7e5 g1f3"; n="d2d4";;
"go depth 1") echo "bestmove ${m%% *}";;
go*) echo "info depth 9 multipv 1 score cp 31 nodes 9 nps 1200000 pv $m"
echo "info depth 9 multipv 2 score cp 24 nodes 9 nps 1200000 pv $n"
read -r line; echo "bestmove ${m%% *}";;
quit) exit 0;;
esac; done"#;

    fn app() -> TestApp {
        engine("adviser", ADVISER);
        let mut app = TestApp::open_with(DEFAULT_SIZE, |_, _| ());
        app.click("Analysis");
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
    fn lines_that_arrive_and_grow_move_nothing_below_them() {
        let mut app = app();
        app.click("Start engine");
        let below = app.find("Moves");
        assert!(below.is_some());
        wait(&mut app, "lines appear", |app| app.shows("1. d4"));
        assert_eq!(app.find("Moves"), below, "lines have come");
        app.state.explore.views.update(|views| {
            for view in views.iter_mut() {
                for line in &mut view.lines {
                    let first = line.moves[0].clone();
                    line.moves = vec![first; 40];
                }
            }
        });
        app.settle();
        assert_eq!(app.find("Moves"), below, "a long line");
    }

    #[test]
    fn the_engine_follows_the_board_until_it_is_stopped() {
        let mut app = app();
        assert!(app.shows("Start engine"));
        app.click("Start engine");
        wait(&mut app, "lines appear", |app| app.shows("1. d4"));
        assert!(app.shows("+0.31") && app.shows("+0.24"));
        assert!(app.shows("adviser"));
        app.play("e2e4");
        wait(&mut app, "lines for Black appear", |app| {
            app.shows("1… e5") && app.shows("-0.31")
        });
        app.click("Stop engine");
        assert!(app.handles.live.borrow().is_none());
        assert!(app.shows("Start engine"));
        assert!(app.shows("1… e5"), "what it found stays");
    }

    #[test]
    fn a_move_of_a_line_can_be_pressed_and_no_move_is_lost() {
        let mut app = app();
        app.play("d2d4");
        app.press(NamedKey::ArrowLeft, Code::ArrowLeft);
        app.click("Start engine");
        wait(&mut app, "lines appear", |app| app.shows("2. Nf3"));
        app.click("2. Nf3");
        let board = app.board(Screen::Analysis);
        assert_eq!(board.move_log.get_untracked(), ["e2e4", "e7e5", "g1f3"]);
        assert_eq!(board.other_lines.get_untracked(), [["d2d4"]]);
        app.scroll_to(floem::kurbo::Point::new(1090.0, 500.0), "1. d4");
        app.click("1. d4");
        assert_eq!(board.move_log.get_untracked(), ["d2d4"]);
        assert_eq!(board.other_lines.with_untracked(Vec::len), 1);
    }

    #[test]
    fn space_starts_and_stops_and_leaving_stops() {
        let mut app = app();
        let space = |app: &mut TestApp| {
            app.window
                .key_press(Key::Character(" ".into()), Code::Space, Modifiers::empty());
            app.settle();
        };
        app.play("e2e4");
        space(&mut app);
        assert!(app.state.explore.running.get_untracked());
        space(&mut app);
        assert!(!app.state.explore.running.get_untracked());
        space(&mut app);
        app.click("Home");
        app.settle();
        assert!(!app.state.explore.running.get_untracked());
        assert!(app.handles.live.borrow().is_none());
    }

    #[test]
    fn stepping_takes_the_arrows_of_the_last_position_away() {
        let mut app = app();
        app.play("e2e4");
        app.click("Start engine");
        let arrows = |app: &TestApp| {
            app.board(Screen::Analysis).game.with_untracked(|game| {
                let game = game.as_ref().expect("a board");
                game.overlay_arrows
                    .iter()
                    .filter(|arrow| arrow.role == ArrowRole::EngineBest)
                    .map(|arrow| arrow.from.to_string())
                    .collect::<Vec<_>>()
            })
        };
        wait(&mut app, "an arrow appears", |app| arrows(app) == ["e7"]);
        app.click("Stop engine");
        app.press(NamedKey::ArrowLeft, Code::ArrowLeft);
        assert!(arrows(&app).is_empty());
    }

    #[test]
    fn one_timer_asks_however_often_the_engine_starts() {
        let mut app = app();
        for _ in 0..3 {
            app.click("Start engine");
            assert!(app.state.explore.asks.get_untracked());
            app.click("Stop engine");
        }
        app.click("Start engine");
        wait(&mut app, "lines appear", |app| app.shows("1. d4"));
        app.click("Stop engine");
        app.window.advance_clock(Duration::from_secs(1));
        assert!(!app.state.explore.asks.get_untracked());
    }

    #[test]
    fn a_missing_engine_is_explained() {
        let mut app = TestApp::open();
        app.click("Analysis");
        app.click("Start engine");
        assert!(
            app.shows(
                "No engine is installed. The Engines page of Develop shows where they belong."
            )
        );
        assert!(!app.state.explore.running.get_untracked());
    }

    #[test]
    fn lines_are_numbered_from_their_position() {
        types::init();
        let moves = |line: &[&str]| line.iter().map(|uci| (*uci).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            line_text(START_FEN, &moves(&["e2e4", "e7e5", "g1f3"])),
            ["1. e4", "e5", "2. Nf3"]
        );
        let black = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 7";
        assert_eq!(
            line_text(black, &moves(&["e7e5", "g1f3"])),
            ["7… e5", "8. Nf3"]
        );
        assert!(line_text(START_FEN, &moves(&["e2e5"])).is_empty());
        let atomic = format!("atomic {black}");
        assert_eq!(line_text(&atomic, &moves(&["e7e5"])), ["7… e5"]);
    }

    /// The list of engines stays what it was until the search beside the window is done.
    #[test]
    fn engines_come_and_go_while_the_app_is_open() {
        let mut app = TestApp::open();
        assert!(chosen(app.state).is_empty());
        let path = engine("newcomer", KNIGHTS);
        actions::look_for_engines(app.state, &app.handles);
        assert!(app.state.looks_for_engines.get_untracked());
        assert!(chosen(app.state).is_empty());
        app.settle();
        assert_eq!(chosen(app.state)[0].path, path);
        app.click("Analysis");
        std::fs::remove_file(path).expect("the engine goes");
        app.click("Play");
        assert!(chosen(app.state).is_empty());
    }
}
