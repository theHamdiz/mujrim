//! Moves that are taken back in a game, and the question before a bad one counts.

use std::time::Duration;

use floem::prelude::*;
use mujrim_study::annotation::win_probability;

use crate::app_core::engine::PlayerConfig;
use crate::app_core::game::GameState;
use crate::app_core::logic;
use crate::app_core::settings::Screen;
use crate::app_core::uci_process::{Allowance, EngineSetup, MoveQuery, query_best_move};

use super::confirm::Confirm;
use super::state::{AppHandles, AppState};
use super::{actions, engine, explore};

/// How long the engine looks at the position before the move, and at the one after it.
const LOOKS: Duration = Duration::from_millis(150);
/// How much of the winning chance a move may cost before the app asks about it.
const TOO_MUCH: f64 = 0.2;

/// How many moves are left when the person here takes back their last one.
fn moves_left(state: AppState) -> Option<usize> {
    let board = state.board;
    let moves = board.move_log.with(Vec::len);
    let over = |game: &Option<GameState>| game.as_ref().is_none_or(|game| game.game_over);
    if board.game.with(over) {
        return None;
    }
    // Whatever the board shows, moves are taken from the end of the game.
    let to_move = actions::side_to_move(state)?;
    let person = |side| {
        let player = match side {
            types::Color::White => board.white_player,
            types::Color::Black => board.black_player,
        };
        player.with(|player| *player == PlayerConfig::Human)
    };
    let back = match (person(to_move), person(to_move.opponent())) {
        (true, false) => 2,
        (_, true) => 1,
        (false, false) => return None,
    };
    moves.checked_sub(back)
}

/// Whether a move can be taken back. With clocks it counts as it was made.
pub fn can_take_back(state: AppState) -> bool {
    state.play_clock.with(Option::is_none) && moves_left(state).is_some()
}

pub fn take_back(state: AppState, handles: &AppHandles) {
    let state = state.on(Screen::Play);
    let Some(left) = Effect::untrack(|| can_take_back(state).then(|| moves_left(state)).flatten())
    else {
        return;
    };
    // What the engine is still thinking about does not matter any more.
    actions::stop_engine_search(state, handles);
    state.board.game.update(|game| {
        if let Some(game) = game.as_mut() {
            game.clear_premoves();
        }
    });
    actions::view_ply(state, handles, left);
    state.board.move_log.update(|moves| moves.truncate(left));
    state.board.review_ply.set(None);
    state
        .board
        .status
        .set("The move was taken back.".to_owned());
    actions::persist_active_game(state);
}

/// Lets the engine answer, once it is clear that the last move shall stand.
pub fn go_on(state: AppState, handles: &AppHandles) {
    let wanted = state
        .settings
        .with_untracked(|settings| settings.warn_of_blunders);
    if !wanted
        || state.board.screen != Screen::Play
        || Effect::untrack(|| !can_take_back(state))
        || !faces_an_engine(state)
    {
        engine::maybe_start_engine_turn(state, handles);
        return;
    }
    let Some(judge) = Effect::untrack(|| explore::chosen(state))
        .into_iter()
        .next()
    else {
        engine::maybe_start_engine_turn(state, handles);
        return;
    };
    let fen = state.board.initial_fen.get_untracked();
    let moves = state.board.move_log.get_untracked();
    let (asked, later) = (moves.clone(), handles.clone());
    let started = handles.ask(
        "mujrim-blunder",
        move || chances(&judge.path.to_string_lossy(), &fen, &moves),
        move |found| {
            if state.board.move_log.with_untracked(|now| *now != asked) {
                return;
            }
            match found {
                Ok((before, after)) if before - after >= TOO_MUCH => {
                    state.confirm.set(Some(Confirm::KeepMove { before, after }));
                }
                // Without an answer there is nothing to ask about.
                _ => engine::maybe_start_engine_turn(state, &later),
            }
        },
    );
    if !started {
        engine::maybe_start_engine_turn(state, handles);
    }
}

fn faces_an_engine(state: AppState) -> bool {
    let person = |player: RwSignal<PlayerConfig>| {
        player.with_untracked(|player| *player == PlayerConfig::Human)
    };
    person(state.board.white_player) != person(state.board.black_player)
}

/// The winning chance of the side that moved last, before its move and after it.
fn chances(engine: &str, fen: &str, moves: &[String]) -> Result<(f64, f64), String> {
    let before = moves.len().saturating_sub(1);
    let board = logic::board_at_ply(fen, moves, moves.len())?;
    if logic::ending(&board).is_some() {
        return Err("the game is over".to_owned());
    }
    let setup = EngineSetup {
        hash_mb: 64,
        ..EngineSetup::small(engine)
    };
    let look = |count: usize| {
        let query = MoveQuery {
            fen: fen.to_owned(),
            moves: moves[..count].to_vec(),
            depth: 0,
            time: Allowance::Move(LOOKS),
            ponder: false,
        };
        query_best_move(&setup, &query, |_| ()).map(|found| win_probability(found.score))
    };
    Ok((look(before)?, 1.0 - look(moves.len())?))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app_core::storage::test_support::engine;
    use crate::app_core::uci_process::ExternalEngineProtocol;
    use crate::floem_ui::harness::TestApp;

    /// Answers 1. e4 and finds that 2. Ke2 loses.
    const STRICT: &str = r#"s=0; m=e2e4
while read -r line; do case "$line" in
uci) echo "id name Strict"; echo uciok;;
isready) echo readyok;;
position*e1e2) s=900; m=b8c6;;
position*e7e5) s=20; m=g1f3;;
position*moves*) s=-20; m=e7e5;;
position*) s=20; m=e2e4;;
go*) echo "info depth 3 score cp $s nodes 9 nps 900 pv $m"; echo "bestmove $m";;
quit) exit 0;;
esac; done"#;

    fn against(name: &str) -> TestApp {
        let path = engine(name, STRICT).to_string_lossy().into_owned();
        let mut app = TestApp::open();
        actions::look_for_engines(app.state, &app.handles);
        app.settle();
        let strict = PlayerConfig::engine(path, ExternalEngineProtocol::Uci);
        app.state.next_player(true).set(PlayerConfig::Human);
        app.state.next_player(false).set(strict);
        app.click("Start game");
        app
    }

    fn moves(app: &TestApp) -> Vec<String> {
        app.board(Screen::Play).move_log.get_untracked()
    }

    fn wait(app: &mut TestApp, count: usize) {
        for _ in 0..300 {
            app.settle();
            if moves(app).len() == count {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("{:?} instead of {count} moves", moves(app));
    }

    #[test]
    fn a_move_is_taken_back_with_the_answer_to_it() {
        let mut app = against("strict");
        assert!(!app.offers("Take back"));
        app.play("e2e4");
        wait(&mut app, 2);
        app.click("Take back");
        assert!(moves(&app).is_empty());
        let board = app.board(Screen::Play);
        let white = board.game.with_untracked(|game| {
            game.as_ref()
                .is_some_and(|game| game.board.side_to_move == types::Color::White)
        });
        assert!(white && board.review_ply.with_untracked(Option::is_none));
        app.play("d2d4");
        wait(&mut app, 2);
    }

    #[test]
    fn a_blunder_counts_only_after_a_question() {
        let mut app = against("strict");
        app.state
            .settings
            .update(|settings| settings.warn_of_blunders = true);
        app.play("e2e4");
        wait(&mut app, 2);
        assert!(app.state.confirm.with_untracked(Option::is_none));
        app.play("e1e2");
        assert!(app.shows("Your winning chance falls from 52 % to 4 %."));
        assert_eq!(moves(&app).len(), 3);
        app.click("Take it back");
        assert_eq!(moves(&app), ["e2e4", "e7e5"]);
        app.play("e1e2");
        app.click("Play it");
        wait(&mut app, 4);
    }

    #[test]
    fn two_people_take_back_one_move() {
        let mut app = TestApp::open();
        app.state.next_player(false).set(PlayerConfig::Human);
        app.click("Start game");
        app.play("e2e4");
        app.play("e7e5");
        app.click("Take back");
        assert_eq!(moves(&app), ["e2e4"]);
        app.state
            .play_clock
            .set(crate::app_core::play_clock::PlayTime::OneMinute.clock());
        app.settle();
        assert!(!app.offers("Take back"));
    }

    #[test]
    fn a_move_is_taken_back_while_an_earlier_one_is_on_the_board() {
        use floem::ui_events::keyboard::{Code, NamedKey};
        let mut app = against("strict");
        app.play("e2e4");
        wait(&mut app, 2);
        app.press(NamedKey::ArrowLeft, Code::ArrowLeft);
        app.click("Take back");
        assert!(moves(&app).is_empty());
    }
}
