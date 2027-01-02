//! Games that are played somewhere else, on Lichess or a chess server, and shown on the board of
//! their page.

use std::time::Duration;

use floem::prelude::*;
use types::{Board, Color};

use crate::app_core::audio::SfxKind;
use crate::app_core::engine::PlayerConfig;
use crate::app_core::lichess::Step;
use crate::app_core::logic;
use crate::app_core::settings::Screen;

use super::session::{BoardSession, GameInfo};
use super::state::{AppHandles, AppState};
use super::{actions, explore, music, players, reviews};

pub const ENGINES_REST: &str = "Engines rest while you play on a server.";

/// Where a game stands over there.
pub struct Standing<'a> {
    pub start: &'a str,
    pub moves: &'a [String],
    pub info: GameInfo,
}

/// Whether the games of a page are played somewhere else.
pub const fn is_remote(screen: Screen) -> bool {
    matches!(screen, Screen::Lichess | Screen::Servers)
}

/// Whether a person is playing the game on the board of this page.
pub fn is_playing_on(state: AppState, screen: Screen) -> bool {
    match screen {
        Screen::Lichess => state.lichess.is_playing(),
        Screen::Servers => state.servers.is_playing(),
        _ => false,
    }
}

/// Whether engines have to rest: nobody may have their help there, with a clock or without one.
/// A game without a clock can be closed, and then they work again.
pub fn engines_rest(state: AppState) -> bool {
    state.lichess.is_playing() || state.servers.is_playing()
}

/// Ends what engines do for the person once a game over there is on the board.
pub fn rest_engines(state: AppState, handles: &AppHandles) {
    if Effect::untrack(|| engines_rest(state)) {
        explore::stop(state, handles);
        reviews::stop(state, handles);
        players::stop_engine(state);
    }
}

/// Whether the clocks of such a game have to be drawn again and again.
pub fn clock_runs(state: AppState, screen: Screen) -> bool {
    match screen {
        Screen::Lichess => state.lichess.clock_runs(),
        Screen::Servers => state.servers.clock_runs(),
        _ => false,
    }
}

/// What a side has left on the board of this page, in milliseconds.
pub fn time_left(state: AppState, side: Color) -> Option<u64> {
    let left: Option<Duration> = match state.board.screen {
        Screen::Lichess => state.lichess.time_left(side),
        Screen::Servers => state.servers.time_left(side),
        _ => None,
    };
    u64::try_from(left?.as_millis()).ok()
}

pub fn clear(board: BoardSession) {
    board.game.set(None);
    board.move_log.set(Vec::new());
    board.review_ply.set(None);
    board.info.set(None);
    board.status.set(String::new());
}

/// Sets a game up that comes to the board.
pub fn begin(board: BoardSession, me: Option<Color>, standing: Standing<'_>) {
    let seat = |color| {
        if me == Some(color) {
            PlayerConfig::Human
        } else {
            PlayerConfig::Remote
        }
    };
    board.white_player.set(seat(Color::White));
    board.black_player.set(seat(Color::Black));
    put_anew(board, standing);
}

/// Sets the game up as it is over there.
pub fn put_anew(board: BoardSession, standing: Standing<'_>) {
    let (moves, ply) = (standing.moves.to_vec(), standing.moves.len());
    if let Err(error) = board.show_line(standing.start.to_owned(), moves, ply) {
        board.status.set(error);
    }
    board.info.set(Some(standing.info));
}

/// Brings the board to where the game is. `sent` is the own move that is not confirmed yet.
pub fn bring_up(
    state: AppState,
    handles: &AppHandles,
    sent: RwSignal<Option<String>>,
    standing: Standing<'_>,
) {
    let board = state.board;
    let waiting = sent.get_untracked();
    let step = board
        .move_log
        .with_untracked(|moves| Step::between(moves, standing.moves, waiting.as_deref()));
    if !matches!(step, Step::Wait) {
        sent.set(None);
    }
    match step {
        Step::Wait | Step::Nothing => {}
        Step::Anew => put_anew(board, standing),
        Step::Play(uci) => {
            actions::return_to_end(state);
            let mv = board.game.with_untracked(|shown| {
                let mut position = shown.as_ref()?.board.clone();
                logic::apply_uci_move(&mut position, &uci).ok()
            });
            match mv {
                Some(mv) => actions::apply_engine_move(state, handles, mv, None),
                None => put_anew(board, standing),
            }
        }
    }
}

/// How a game over there ended.
pub struct Ending<'a> {
    pub words: String,
    pub result: &'a str,
    /// The last position.
    pub last: &'a Board,
    pub own: bool,
    /// Whether it belongs into the library.
    pub counts: bool,
}

pub fn finish(state: AppState, handles: &AppHandles, ending: Ending<'_>) {
    let board = state.board;
    board.game.update(|shown| {
        if let Some(shown) = shown.as_mut() {
            shown.game_over = true;
            shown.clear_premoves();
            shown.deselect();
        }
    });
    board.info.update(|info| {
        if let Some(info) = info.as_mut() {
            ending.result.clone_into(&mut info.result);
        }
    });
    board.status.set(ending.words);
    if ending.own && !logic::is_won(ending.last) {
        music::play_sound(state, handles, SfxKind::Resign);
    }
    if ending.counts {
        actions::keep_in_library(state, handles, move |saved| {
            if let Err(error) = saved {
                board.status.set(error);
            }
        });
    }
}
