//! Endings on the Learn board, played out against an engine.

use floem::prelude::*;
use mujrim_study::endings::Ending;
use mujrim_study::pgn::resolve_uci;
use types::Color;

use crate::app_core::endings::{self, Record, Records};
use crate::app_core::engine::PlayerConfig;
use crate::app_core::logic;
use crate::app_core::settings::{Screen, StudyTab};
use crate::app_core::uci_process::ExternalEngineProtocol;

use super::state::{AppHandles, AppState};
use super::{actions, explore, learn, practice};

#[derive(Clone, Copy)]
pub struct EndingState {
    pub open: RwSignal<Option<&'static Ending>>,
    /// Whether the goal was reached, once that is clear.
    pub reached: RwSignal<Option<bool>>,
    /// Why the engine does not answer.
    pub problem: RwSignal<String>,
    pub records: RwSignal<Records>,
}

impl EndingState {
    pub fn new() -> Self {
        Self {
            open: RwSignal::new(None),
            reached: RwSignal::new(None),
            problem: RwSignal::new(String::new()),
            records: RwSignal::new(Records::new()),
        }
    }

    pub fn record(self, ending: &Ending) -> Record {
        self.records
            .with(|records| records.get(ending.id).copied().unwrap_or_default())
    }
}

pub fn refresh(state: AppState, handles: &AppHandles) {
    handles.later(endings::records, move |records| {
        state.endings.records.set(records);
    });
}

/// Whether an ending is being played, so that nothing may give the moves away.
pub fn is_open(state: AppState) -> bool {
    state.board.screen == Screen::Learn
        && state.settings.with(|settings| settings.study_page()) == StudyTab::Endings
        && state.endings.open.with(Option::is_some)
        && state.endings.reached.with(Option::is_none)
}

/// Puts an ending on the board. The side to move is the person's, the other one the engine's.
pub fn open(state: AppState, handles: &AppHandles, ending: &'static Ending) {
    let state = state.on(Screen::Learn);
    practice::leave(state);
    learn::set_tab(state, StudyTab::Endings);
    let here = state.endings;
    here.problem.set(String::new());
    let Some(engine) = Effect::untrack(|| explore::chosen(state))
        .into_iter()
        .next()
    else {
        here.problem.set(
            "No engine is installed to play against. The Engines page of Develop shows where \
             they belong."
                .to_owned(),
        );
        return;
    };
    let white = ending.side() == Color::White;
    let path = engine.path.to_string_lossy();
    let opponent = PlayerConfig::engine(path, ExternalEngineProtocol::Uci);
    let (own, other) = (PlayerConfig::Human, opponent);
    let (white_player, black_player) = if white { (own, other) } else { (other, own) };
    state.board.white_player.set(white_player);
    state.board.black_player.set(black_player);
    here.open.set(Some(ending));
    show(state, handles, ending, Vec::new());
    state.board.face(white);
}

fn show(state: AppState, handles: &AppHandles, ending: &Ending, moves: Vec<String>) {
    state.endings.reached.set(None);
    let all = moves.len();
    match state.board.show_line(ending.fen.to_owned(), moves, all) {
        Ok(()) => actions::view_ply(state, handles, all),
        Err(error) => state.endings.problem.set(error),
    }
}

/// From the start once more.
pub fn again(state: AppState, handles: &AppHandles) {
    if let Some(ending) = state.endings.open.get_untracked() {
        show(state.on(Screen::Learn), handles, ending, Vec::new());
    }
}

/// Takes back the last own move with the answer to it.
pub fn take_back(state: AppState, handles: &AppHandles) {
    let state = state.on(Screen::Learn);
    let Some(ending) = state.endings.open.get_untracked() else {
        return;
    };
    let mut moves = state.board.move_log.get_untracked();
    // Own moves have even places.
    moves.truncate(moves.len().saturating_sub(1) / 2 * 2);
    show(state, handles, ending, moves);
}

/// The board belongs to both hands again.
pub fn leave(state: AppState) {
    let state = state.on(Screen::Learn);
    if state.endings.open.with_untracked(Option::is_none) {
        return;
    }
    state.endings.open.set(None);
    state.endings.reached.set(None);
    state.board.white_player.set(PlayerConfig::Human);
    state.board.black_player.set(PlayerConfig::Human);
}

/// Judges the position after a move of either side, and asks the engine when it is its turn.
pub fn played(state: AppState, handles: &AppHandles) {
    let here = state.endings;
    let Some(ending) = here.open.get_untracked() else {
        return;
    };
    if here.reached.with_untracked(Option::is_some) {
        return;
    }
    let moves = state.board.move_log.get_untracked();
    let board = state
        .board
        .game
        .with_untracked(|game| game.as_ref().map(|game| game.board.clone()));
    let Some(board) = board else { return };
    if let Some(reached) = ending.judge(&board, moves.len().div_ceil(2)) {
        here.reached.set(Some(reached));
        state.board.game.update(|game| {
            if let Some(game) = game.as_mut() {
                game.clear_premoves();
                game.game_over = true;
            }
        });
        handles.later(
            move || endings::note(ending, reached),
            move |noted| match noted {
                Ok(records) => here.records.set(records),
                Err(error) => here
                    .problem
                    .set(format!("The result could not be saved: {error}")),
            },
        );
        return;
    }
    if board.side_to_move != ending.side() {
        ask(state, handles, ending, moves);
    }
}

fn ask(state: AppState, handles: &AppHandles, ending: &'static Ending, moves: Vec<String>) {
    let here = state.endings;
    let player = if ending.side() == Color::White {
        state.board.black_player
    } else {
        state.board.white_player
    };
    let PlayerConfig::External { path, .. } = player.get_untracked() else {
        return;
    };
    here.problem.set(String::new());
    let (asked, shown) = (moves.clone(), handles.clone());
    let work = move || endings::reply(path.as_ref(), ending, moves);
    let started = handles.ask("mujrim-ending", work, move |answer| {
        let same = here.open.get_untracked() == Some(ending)
            && state.board.move_log.with_untracked(|now| *now == asked);
        if !same {
            return;
        }
        let mv = answer.and_then(|uci| {
            let board = logic::board_at_ply(ending.fen, &asked, asked.len())?;
            resolve_uci(&board, &uci).ok_or_else(|| format!("it gave the illegal move {uci}"))
        });
        match mv {
            Ok(mv) => {
                actions::apply_engine_move(state, &shown, mv, None);
                let check = state.board.game.with_untracked(|game| {
                    let board = game.as_ref().map(|game| &game.board);
                    board.is_some_and(|board| board.is_in_check(board.side_to_move))
                });
                actions::play_move_sfx(state, &shown, mv, mv.is_capture(), check);
                played(state, &shown);
            }
            Err(error) => here.problem.set(format!("The engine stopped: {error}")),
        }
    });
    if !started {
        here.problem
            .set("The system has no thread left for the engine.".to_owned());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app_core::endings::test_support::CARELESS;
    use crate::app_core::storage::test_support::engine;
    use crate::floem_ui::harness::TestApp;

    fn app() -> TestApp {
        let mut app = TestApp::open();
        actions::look_for_engines(app.state, &app.handles);
        app.settle();
        app.click("Learn");
        app.click("Endings");
        app
    }

    #[test]
    fn an_ending_is_played_out_against_an_engine() {
        engine("careless", CARELESS);
        let mut app = app();
        assert!(app.shows("0 of 26 reached."));
        let ending = mujrim_study::endings::find("wrong-bishop").expect("an ending");
        open(app.state, &app.handles, ending);
        app.settle();
        let board = app.board(Screen::Learn);
        app.play("g8h8");
        assert_eq!(board.move_log.get_untracked(), ["g8h8", "h5h6"]);
        assert!(!actions::shows_engine_help(board_state(&app)));
        app.click("Take back");
        assert!(board.move_log.with_untracked(Vec::is_empty));
        for own in ["g8h8", "h8g8", "g8h8"] {
            app.play(own);
        }
        assert!(app.shows("Held. That is a draw."));
        assert!(actions::shows_engine_help(board_state(&app)));
        app.click("All endings");
        assert!(app.shows("1 of 26 reached."));
        assert_eq!(board.black_player.get_untracked(), PlayerConfig::Human);
        assert_eq!(board.white_player.get_untracked(), PlayerConfig::Human);
    }

    #[test]
    fn an_ending_goes_on_from_its_last_move_only() {
        use floem::ui_events::keyboard::{Code, NamedKey};
        engine("careless", CARELESS);
        let mut app = app();
        let ending = mujrim_study::endings::find("wrong-bishop").expect("an ending");
        open(app.state, &app.handles, ending);
        app.settle();
        app.play("g8h8");
        app.press(NamedKey::ArrowUp, Code::ArrowUp);
        // The same move again is no answer to what the engine has played since.
        app.play("g8h8");
        let board = app.board(Screen::Learn);
        assert_eq!(board.review_ply.get_untracked(), Some(0));
        assert_eq!(board.move_log.get_untracked(), ["g8h8", "h5h6"]);
    }

    #[test]
    fn another_page_gives_the_board_back() {
        engine("careless", CARELESS);
        let mut app = app();
        app.click("Mate with two rooks");
        assert!(app.shows("Win: give mate."));
        app.click("Studies");
        let board = app.board(Screen::Learn);
        assert!(app.state.endings.open.with_untracked(Option::is_none));
        assert_eq!(board.black_player.get_untracked(), PlayerConfig::Human);
    }

    #[test]
    fn without_an_engine_the_page_says_so() {
        let mut app = app();
        app.click("Mate with two rooks");
        assert!(app.shows("No engine is installed"));
        assert!(app.state.endings.open.with_untracked(Option::is_none));
    }

    fn board_state(app: &TestApp) -> AppState {
        app.state.on(Screen::Learn)
    }
}
