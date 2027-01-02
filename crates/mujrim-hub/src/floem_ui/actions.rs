//! Side-effecting UI actions shared by Floem screens and chrome.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use floem::event::EventPropagation;
use floem::prelude::{Effect, SignalGet, SignalTrack, SignalUpdate, SignalWith, Timer};
use floem::ui_events::keyboard::{Key, KeyboardEvent, NamedKey};
use mujrim_study::database::{GameQuery, StudyDatabase};
use mujrim_study::game_export::{self, GameExportFormat, GameRecord};
use mujrim_study::move_tree::{MoveNode, MoveTree};
use mujrim_study::pgn::ParsedGame;
use mujrim_study::reading::{self, Part};
use mujrim_study::study_doc::{self, Chapter, Study};
use types::{Color, Move, Piece, Square};

use crate::app_core::ateed_resume::ActiveAteedJob;
use crate::app_core::audio::SfxKind;
use crate::app_core::background;
use crate::app_core::engine::{GameMode, PlayerConfig};
use crate::app_core::feature::Feature;
use crate::app_core::game::{GameState, Release};
use crate::app_core::game_kind::read_number;
use crate::app_core::game_resume::ActiveGameCheckpoint;
use crate::app_core::hub::{self, CoinFlipState};
use crate::app_core::installed::Installed;
use crate::app_core::layout;
use crate::app_core::live_analysis;
use crate::app_core::logic;
use crate::app_core::match_controller;
use crate::app_core::motion;
use crate::app_core::play_clock::{PlayClock, result_on_time};
use crate::app_core::settings::{self, AppSettings, Screen, StudyTab};
use crate::app_core::today;
use crate::app_core::tournament_live::now_unix_ms;
use crate::app_core::uci_process::{self, ExternalEngineProtocol};

use super::confirm::Confirm;
use super::coursebook;
use super::develop;
use super::endings;
use super::engine;
use super::events;
use super::explore;
use super::files;
use super::lichess;
use super::likeness;
use super::music;
use super::openings;
use super::practice;
use super::readiness;
use super::remote;
use super::reviews;
use super::second_thoughts;
use super::servers;
use super::session::{BoardSession, GameInfo};
use super::state::{AppHandles, AppState};

/// Starts a new game, but asks first when that would lose one that can still go on.
pub fn ask_for_new_game(state: AppState, handles: &AppHandles) {
    let board = state.on(Screen::Play).board;
    let playing = board.move_log.with_untracked(|moves| !moves.is_empty())
        && board
            .game
            .with_untracked(|game| game.as_ref().is_some_and(|game| !game.game_over));
    if playing || state.game_resume_prompt.with_untracked(Option::is_some) {
        state.confirm.set(Some(Confirm::ReplaceGame));
    } else {
        readiness::start(state, handles);
    }
}

/// Starts at once. [`readiness::start`] makes sure first that the engines can play.
pub fn new_game(state: AppState, handles: &AppHandles) {
    let state = state.on(Screen::Play);
    types::init();
    uci_process::cancel_all_pondering();
    crate::app_core::engine::stop_builtin_search();
    let mut generation = state.game_generation.get_untracked();
    let mut searching = state.searching.get_untracked();
    let mut retries = state.engine_retries.get_untracked();
    match_controller::bump_generation(&mut generation, &mut searching, &mut retries);
    state.game_generation.set(generation);
    state.searching.set(searching);
    state.engine_retries.set(retries);

    let mut white = state.next_player(true).get_untracked();
    let mut black = state.next_player(false).get_untracked();
    let mut flipped = false;
    let mut status = "New game.".to_owned();
    if matches!(state.selected_mode.get_untracked(), GameMode::HumanVsEngine)
        && let CoinFlipState::Done { heads } = state.coin_flip.get_untracked()
    {
        let assigned = hub::apply_coin_flip(heads, white, black);
        white = assigned.white;
        black = assigned.black;
        flipped = assigned.flip_board;
        status = assigned.status.to_owned();
    }
    state.next_player(true).set(white.clone());
    state.next_player(false).set(black.clone());
    state.board.white_player.set(white.clone());
    state.board.black_player.set(black.clone());
    readiness::forget_others(state);

    let kind = state.game_kind.get_untracked();
    let number = read_number(&state.chess960_number.get_untracked()).unwrap_or_default();
    let start = kind.start(number);
    let board = types::Board::from_fen(&start).expect("the first position of a game");
    let mut game = GameState::new(board);
    let settings = state.settings.get_untracked();
    if flipped
        || (settings.auto_flip_black
            && matches!(black, PlayerConfig::Human)
            && !matches!(white, PlayerConfig::Human))
    {
        game.flipped = true;
    }
    if settings.auto_flip_black
        && matches!(white, PlayerConfig::Human)
        && !matches!(black, PlayerConfig::Human)
    {
        game.flipped = false;
    }
    state.board.clear();
    state.board.info.set(Some(play_info(state)));
    state.board.game.set(Some(game));
    state.board.initial_fen.set(start);
    state.board.explain_marks.set(Vec::new());
    state.game_resume_prompt.set(None);
    state.play_setup.set(false);
    state.screen.set(Screen::Play);
    state.board.status.set(status);
    state.play_clock.set(settings.play_time.clock());
    save_game_now(state);
    let handles = handles.clone();
    Timer::after(Duration::from_millis(0), move || {
        engine::maybe_start_engine_turn(state, &handles);
    });
}

/// Changes the clocks of the game on the Play board, which are given the side to move and the
/// number of moves that were made.
fn with_clock(state: AppState, change: impl FnOnce(&mut PlayClock, Color, usize)) {
    if state.board.screen != Screen::Play || state.play_clock.with_untracked(Option::is_none) {
        return;
    }
    let mover = Effect::untrack(|| side_to_move(state));
    let made = state.board.move_log.with_untracked(Vec::len);
    state.play_clock.update(|clock| {
        if let (Some(clock), Some(mover)) = (clock.as_mut(), mover) {
            change(clock, mover, made);
        }
    });
}

/// The side to move at the end of the game, whatever the board shows.
pub fn side_to_move(state: AppState) -> Option<Color> {
    let begins = state.board.initial_fen.with(|fen| {
        types::Board::from_fen(fen)
            .ok()
            .map(|board| board.side_to_move)
    })?;
    let made = state.board.move_log.with(Vec::len);
    Some(if made % 2 == 0 {
        begins
    } else {
        begins.opponent()
    })
}

/// A move was added to the game.
fn press_clock(state: AppState) {
    let now = now_unix_ms();
    with_clock(state, |clock, mover, made| {
        clock.moved(mover.opponent(), made, now);
    });
}

/// Lets the clock of the side to move run again after a pause.
pub fn run_clock(state: AppState) {
    let now = now_unix_ms();
    with_clock(state, |clock, _, made| clock.run(made, now));
}

/// Ends the game when the time of the side to move is over.
pub fn watch_clock(state: AppState, handles: &AppHandles) {
    let state = state.on(Screen::Play);
    let over = |game: &Option<GameState>| game.as_ref().is_none_or(|game| game.game_over);
    let (Some(clock), Some(mover)) = (
        state.play_clock.get_untracked(),
        Effect::untrack(|| side_to_move(state)),
    ) else {
        return;
    };
    if clock.runs_since.is_none()
        || clock.left(mover, mover, now_unix_ms()) > 0
        || state.board.game.with_untracked(over)
    {
        return;
    }
    return_to_end(state);
    stop_engine_search(state, handles);
    let result = state.board.game.with_untracked(|game| {
        game.as_ref()
            .map_or("*", |game| result_on_time(&game.board, mover))
    });
    state.board.game.update(|game| {
        if let Some(game) = game.as_mut() {
            give_up_board(game);
        }
    });
    let side = if mover == Color::White {
        "White"
    } else {
        "Black"
    };
    let end = if result == "1/2-1/2" {
        format!("{side} ran out of time, but there is nothing left to win with. A draw.")
    } else {
        format!("{side} ran out of time.")
    };
    state.board.status.set(end);
    music::play_sound(state, handles, SfxKind::Resign);
    finish_play_game(state, handles, result);
}

/// How long a move of a game may wait for its place on the disk.
const GAME_PAUSE: Duration = Duration::from_millis(1_500);

/// Saves the game on the Play board soon, and a finished one at once.
pub fn persist_active_game(state: AppState) {
    if state.board.screen != Screen::Play {
        return;
    }
    let over = |game: &Option<GameState>| game.as_ref().is_some_and(|game| game.game_over);
    if state.board.game.with_untracked(over) {
        save_game_now(state);
    } else {
        state
            .game_save
            .ask(GAME_PAUSE, move || save_game_now(state));
    }
}

/// Saves the game on the Play board without waiting.
pub fn save_game_now(state: AppState) {
    let state = state.on(Screen::Play);
    state.game_save.take();
    let Some(game) = state.board.game.get_untracked() else {
        return;
    };
    let white = state.board.white_player.get_untracked();
    let black = state.board.black_player.get_untracked();
    let mut checkpoint = ActiveGameCheckpoint::capture(
        GameMode::of(&white, &black),
        &white,
        &black,
        &state.board.initial_fen.get_untracked(),
        &state.board.move_log.get_untracked(),
        game.flipped,
        game.game_over,
    );
    checkpoint.clock = state.play_clock.get_untracked();
    background::later(move || checkpoint.save());
}

/// The game on the Play board, as the library and the panel name it.
fn play_info(state: AppState) -> GameInfo {
    let (white, black) = (
        state.board.white_player.get_untracked(),
        state.board.black_player.get_untracked(),
    );
    let two_people = white == PlayerConfig::Human && black == PlayerConfig::Human;
    let settings = state.settings.get_untracked();
    let installed = state.installed.get_untracked();
    let name = |player: &PlayerConfig, color: &str| {
        logic::player_name(
            player,
            if two_people {
                color
            } else {
                settings.own_name()
            },
            &installed.bundled,
        )
    };
    GameInfo {
        white: name(&white, "White"),
        black: name(&black, "Black"),
        event: "Casual game".to_owned(),
        date: logic::pgn_date(logic::today_day()),
        result: "*".to_owned(),
    }
}

/// Notes how the game on the Play board ended and keeps it in the library.
fn finish_play_game(state: AppState, handles: &AppHandles, result: &str) {
    if state.board.screen != Screen::Play {
        return;
    }
    persist_active_game(state);
    state.board.info.update(|info| {
        if let Some(info) = info.as_mut() {
            result.clone_into(&mut info.result);
        }
    });
    if state.board.move_log.with_untracked(Vec::is_empty) {
        return;
    }
    let said = state.board.status.get_untracked();
    keep_in_library(state, handles, move |saved| {
        state.board.status.update(|status| match saved {
            Ok(()) if *status == said => {
                status.push_str(" It is saved with your games in Review.");
            }
            Ok(()) => {}
            Err(error) => *status = error,
        });
    });
}

pub fn keep_in_library(
    state: AppState,
    handles: &AppHandles,
    then: impl FnOnce(Result<(), String>) + 'static,
) {
    let record = current_record(state);
    let save = move |library: &mut StudyDatabase| {
        logic::save_game(library, &record)
            .map(|_| ())
            .map_err(|error| format!("The game could not be saved: {error}"))
    };
    handles.library(save, then);
}

pub fn offer_crash_resume(state: AppState, handles: &AppHandles) {
    let left = || (ActiveGameCheckpoint::load(), ActiveAteedJob::load());
    handles.later(left, move |(game, job)| {
        match game {
            Some(game) if game.is_resumable() => {
                state.game_resume_prompt.set(Some(game));
                state
                    .board
                    .status
                    .set("Your last game was interrupted. Resume it or discard it.".to_owned());
            }
            Some(_) => background::later(ActiveGameCheckpoint::clear),
            None => {}
        }
        if job.is_some() {
            state.ateed.resume_prompt.set(job);
        }
    });
    events::refresh_history(state, handles, |state| {
        let nothing_open = state.current_tournament_id.with_untracked(Option::is_none);
        if nothing_open && state.left_event.with_untracked(Option::is_some) {
            events::offer_interrupted(state);
        }
    });
}

pub fn resume_paused_game(state: AppState, handles: &AppHandles) {
    let state = state.on(Screen::Play);
    let Some(checkpoint) = state
        .game_resume_prompt
        .get_untracked()
        .or_else(ActiveGameCheckpoint::load)
    else {
        return;
    };
    let mut game = match logic::replay_study_game(&checkpoint.initial_fen, &checkpoint.moves) {
        Ok(game) => game,
        Err(error) => {
            // The file stays until somebody discards it.
            return state
                .board
                .status
                .set(format!("The interrupted game cannot go on: {error}"));
        }
    };
    state.game_resume_prompt.set(None);
    state.selected_mode.set(checkpoint.parsed_mode());
    for (white, player) in [
        (true, checkpoint.parsed_white()),
        (false, checkpoint.parsed_black()),
    ] {
        state.next_player(white).set(player.clone());
        let on_board = if white {
            state.board.white_player
        } else {
            state.board.black_player
        };
        on_board.set(player);
    }
    game.flipped = checkpoint.flipped;
    game.game_over = checkpoint.game_over;
    state.board.game.set(Some(game));
    state.board.move_log.set(checkpoint.moves.clone());
    state.board.initial_fen.set(checkpoint.initial_fen.clone());
    state.play_clock.set(checkpoint.clock);
    run_clock(state);
    state.board.info.set(Some(play_info(state)));
    state.play_setup.set(false);
    state.screen.set(Screen::Play);
    state
        .board
        .status
        .set("Restored the interrupted game. The current turn will be played again.".to_owned());
    persist_active_game(state);
    if !checkpoint.game_over {
        let handles = handles.clone();
        Timer::after(Duration::from_millis(0), move || {
            engine::maybe_start_engine_turn(state, &handles);
        });
    }
}

pub fn discard_paused_game(state: AppState) {
    state.game_save.take();
    state.game_resume_prompt.set(None);
    background::later(ActiveGameCheckpoint::clear);
    state
        .board
        .status
        .set("Interrupted game discarded.".to_owned());
}

pub fn start_coin_flip(state: AppState) {
    use rand::RngExt;
    let heads = rand::rng().random_bool(0.5);
    state.coin_flip.set(CoinFlipState::Flipping);
    Timer::after(Duration::from_millis(1500), move || {
        state.coin_flip.set(CoinFlipState::Done { heads });
        state.board.status.set(if heads {
            "Heads. You play White.".to_owned()
        } else {
            "Tails. You play Black.".to_owned()
        });
    });
}

/// Nothing more can be played: what was begun on the board is let go of.
fn give_up_board(game: &mut GameState) {
    game.clear_premoves();
    game.deselect();
    game.game_over = true;
}

/// Ends the game against the side that gives up: the person when they play an
/// engine, otherwise whoever is to move. Two engines are only stopped.
pub fn resign(state: AppState, handles: &AppHandles) {
    let over = |game: &Option<GameState>| game.as_ref().is_none_or(|game| game.game_over);
    if state.board.game.with_untracked(over) {
        return;
    }
    return_to_end(state);
    let side_to_move = state
        .board
        .game
        .with_untracked(|game| game.as_ref().map(|game| game.board.side_to_move));
    let loser = match (
        player_is_human(state, Color::White),
        player_is_human(state, Color::Black),
    ) {
        (true, false) => Some(Color::White),
        (false, true) => Some(Color::Black),
        (true, true) => side_to_move,
        (false, false) => None,
    };
    stop_engine_search(state, handles);
    state.board.game.update(|game| {
        if let Some(game) = game.as_mut() {
            give_up_board(game);
        }
    });
    let (result, status) = match loser {
        Some(Color::White) => ("0-1", "White resigned."),
        Some(Color::Black) => ("1-0", "Black resigned."),
        None => ("*", "Game stopped without a result."),
    };
    state.board.status.set(status.to_owned());
    if loser.is_some() {
        music::play_sound(state, handles, SfxKind::Resign);
    }
    finish_play_game(state, handles, result);
}

/// Review and Tournaments show games that are already played or belong to engines.
fn takes_moves(state: AppState) -> bool {
    !matches!(state.board.screen, Screen::Review | Screen::Tournaments)
}

pub fn on_board_press(state: AppState, handles: &AppHandles, square: Square) {
    if !takes_moves(state) || practice::waits(state) {
        return;
    }
    if state.board.editing.get_untracked() {
        if state.board.tray_piece.get_untracked().is_some() {
            place_edit_piece(state, handles, square);
            return;
        }
        let Some(mut game) = state.board.game.get_untracked() else {
            return;
        };
        game.begin_drag(square);
        state.board.game.set(Some(game));
        return;
    }
    let Some(mut game) = state.board.game.get_untracked() else {
        return;
    };
    if game.game_over {
        return;
    }
    if state.board.review_ply.get_untracked().is_some() {
        if state.board.screen.holds_a_game() {
            return;
        }
        if Effect::untrack(|| is_judged(state)) {
            let words = "Go to the last move to play on.";
            return state.board.status.set(words.to_owned());
        }
    }
    if !state.board.screen.is_for_practice() {
        game.clear_drawings();
    }
    match hand(state, &game) {
        Some(side) => game.press(square, side),
        None => game.deselect(),
    }
    state.board.game.set(Some(game));
}

/// Whether the next move on the board is an answer, which belongs to the end of the line.
fn is_judged(state: AppState) -> bool {
    practice::is_open(state) || endings::is_open(state) || coursebook::judges_moves(state)
}

/// Whose pieces the person can take up: those of the side to move when it is theirs, and their
/// own for a premove while the opponent thinks.
fn hand(state: AppState, game: &GameState) -> Option<Color> {
    let turn = game.board.side_to_move;
    if player_is_human(state, turn) {
        return Some(turn);
    }
    let premoves = state
        .settings
        .with_untracked(|settings| settings.premoves_enabled);
    (premoves && player_is_human(state, turn.opponent())).then_some(turn.opponent())
}

/// Lets go of a piece over a square, or outside the board.
pub fn on_board_release(state: AppState, handles: &AppHandles, square: Option<Square>) {
    if !takes_moves(state) {
        return;
    }
    let Some(mut game) = state.board.game.get_untracked() else {
        return;
    };
    if state.board.editing.get_untracked() {
        let from = game.drag_from;
        let drag = game.end_drag();
        state.board.game.set(Some(game));
        match (drag, square, from) {
            (Some((from, _)), Some(square), _) => move_edit_piece(state, handles, from, square),
            // Off the board means off the position.
            (_, None, Some(from)) => move_edit_piece(state, handles, from, from),
            _ => {}
        }
        return;
    }
    if game.game_over {
        return;
    }
    let Some(square) = square else {
        game.drag_from = None;
        game.drag_over = None;
        state.board.game.set(Some(game));
        return;
    };
    let (from, dropped) = match game.release(square) {
        Release::Go { from, dropped } => (from, dropped),
        Release::Drop(_) => {
            if let Some(mv) = game.try_drop(square) {
                state.board.game.set(Some(game));
                apply_played_move(state, handles, mv, false, true);
            }
            return;
        }
        Release::Nothing => {
            state.board.game.set(Some(game));
            return;
        }
    };
    let turn = game.board.side_to_move;
    if !player_is_human(state, turn) {
        let several = state
            .settings
            .with_untracked(|settings| settings.multi_premoves);
        game.queue_premove(square, turn.opponent(), several);
        let count = game.premove_queue.len();
        state.board.game.set(Some(game));
        state.board.status.set(premoves_text(count));
        return;
    }
    let asks = state
        .settings
        .with_untracked(|settings| !settings.always_queen);
    if asks && game.promotes(square) {
        game.promoting = Some((from, square));
        state.board.game.set(Some(game));
        return;
    }
    state.board.game.set(Some(game));
    play_from_hand(state, handles, square, Piece::Queen, dropped);
}

/// Takes a piece out of the hand, or puts it back when it was taken already.
pub fn take_from_hand(state: AppState, piece: Piece) {
    let yours = state.board.game.with_untracked(|game| {
        game.as_ref().is_some_and(|game| {
            !game.game_over && hand(state, game) == Some(game.board.side_to_move)
        })
    });
    if !yours || !takes_moves(state) || state.board.review_ply.get_untracked().is_some() {
        return;
    }
    state.board.game.update(|game| {
        if let Some(game) = game.as_mut() {
            if game.dropping == Some(piece) {
                game.deselect();
            } else {
                game.take_from_hand(piece);
            }
        }
    });
}

fn premoves_text(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => "One premove is waiting. A right click takes it back.".to_owned(),
        count => format!("{count} premoves are waiting. A right click takes them back."),
    }
}

/// Plays the chosen piece to `target`.
fn play_from_hand(
    state: AppState,
    handles: &AppHandles,
    target: Square,
    promotion: Piece,
    dropped: bool,
) {
    let Some(mut game) = state.board.game.get_untracked() else {
        return;
    };
    let side = game.board.side_to_move;
    let captured = game
        .board
        .piece_on(target)
        .is_some_and(|(_, color)| color != side);
    if let Some(mv) = game.try_move(target, promotion) {
        state.board.game.set(Some(game));
        apply_played_move(state, handles, mv, captured, dropped);
    }
}

/// Finishes a promotion with the chosen piece, or takes the pawn back without one.
pub fn promote(state: AppState, handles: &AppHandles, piece: Option<Piece>) {
    let asked = state.board.game.with_untracked(|game| {
        let game = game.as_ref()?;
        Some((game.promoting?.1, game.game_over))
    });
    let Some((target, over)) = asked else {
        return;
    };
    match piece.filter(|_| !over) {
        Some(piece) => play_from_hand(state, handles, target, piece, true),
        None => state.board.game.update(|game| {
            if let Some(game) = game.as_mut() {
                game.deselect();
            }
        }),
    }
}

/// Takes all premoves back. `false` when there were none.
pub fn cancel_premoves(state: AppState) -> bool {
    let waiting = state.board.game.with_untracked(|game| {
        game.as_ref()
            .is_some_and(|game| !game.premove_queue.is_empty())
    });
    if waiting {
        state.board.game.update(|game| {
            if let Some(game) = game.as_mut() {
                game.clear_premoves();
            }
        });
        state.board.status.set("Premoves taken back.".to_owned());
    }
    waiting
}

/// Puts the board back on the last move. Stepping through a game leaves it on an earlier one,
/// where the next move of the game does not belong.
pub fn return_to_end(state: AppState) {
    if state.board.review_ply.get_untracked().is_none() {
        return;
    }
    let moves = state.board.move_log.get_untracked();
    if let Ok(board) = logic::board_at_ply(
        &state.board.initial_fen.get_untracked(),
        &moves,
        moves.len(),
    ) {
        state.board.review_ply.set(None);
        state.board.game.update(|game| {
            if let Some(game) = game.as_mut() {
                game.board = board;
            }
        });
    }
}

pub fn apply_engine_move(
    state: AppState,
    handles: &AppHandles,
    mv: Move,
    ponder: Option<(Square, Square)>,
) {
    return_to_end(state);
    let slide = state.board.game.with_untracked(|game| {
        game.as_ref()
            .and_then(|gs| motion::move_slide(&gs.board, mv))
    });
    state.board.game.update(|game| {
        if let Some(game) = game.as_mut() {
            let answers = game.board.side_to_move.opponent();
            game.last_move_squares = motion::touched(mv);
            game.board.make_move(mv);
            if player_is_human(state, answers) {
                game.keep_selection(answers);
            } else {
                game.deselect();
            }
            game.game_over = game.board.is_game_over();
            game.refresh_move_overlays(ponder, &[]);
        }
    });
    state.board.append(mv.to_uci());
    press_clock(state);
    let shown_in = show_slide(state, handles, slide);
    persist_active_game(state);
    if state
        .board
        .game
        .with_untracked(|game| game.as_ref().is_some_and(|game| game.game_over))
    {
        let (result, words) = play_result(state);
        state.board.status.set(words);
        finish_play_game(state, handles, result);
    }
    let waiting = state.board.game.with_untracked(|game| {
        game.as_ref()
            .is_some_and(|game| !game.premove_queue.is_empty())
    });
    if waiting {
        let handles = handles.clone();
        // The opponent's move is seen first, but costs hardly any time.
        let shown_in = shown_in.min(Duration::from_millis(150));
        Timer::after(shown_in, move || play_premove(state, &handles));
    }
}

/// The result of the game on the board and a sentence about it.
fn play_result(state: AppState) -> (&'static str, String) {
    let ending = state
        .board
        .game
        .with_untracked(|game| logic::ending(&game.as_ref()?.board));
    ending.map_or_else(
        || ("*", "The game ended without a result.".to_owned()),
        |(result, words)| (result, format!("{words}.")),
    )
}

fn apply_played_move(
    state: AppState,
    handles: &AppHandles,
    mv: Move,
    captured: bool,
    dropped: bool,
) {
    let captured = captured || mv.is_capture();
    let (gives_check, is_won) = state.board.game.with_untracked(|game| {
        game.as_ref().map_or((false, false), |gs| {
            let check = gs.board.is_in_check(gs.board.side_to_move);
            (check, logic::is_won(&gs.board))
        })
    });
    if is_won {
        music::play_sound(state, handles, SfxKind::Checkmate);
    } else {
        play_move_sfx(state, handles, mv, captured, gives_check);
    }
    state.board.append(mv.to_uci());
    press_clock(state);
    record_study_move(state, handles, &mv.to_uci());
    let slide = state.board.game.with_untracked(|game| {
        game.as_ref()
            .and_then(|gs| motion::move_slide_after(&gs.board, mv))
            .map(|slide| motion::MoveSlide { dropped, ..slide })
    });
    show_slide(state, handles, slide);
    overlay_last_move(state);
    if state.board.screen.is_for_practice() {
        openings::show_arrows(state);
        practice::played(state, handles);
        if state.board.screen == Screen::Learn {
            endings::played(state, handles);
            coursebook::played(state, handles);
        }
        return;
    }
    match state.board.screen {
        Screen::Lichess => return lichess::moved(state, handles, &mv.to_uci()),
        Screen::Servers => return servers::moved(state, handles, &mv.to_uci()),
        _ => {}
    }
    persist_active_game(state);
    if state
        .board
        .game
        .with_untracked(|g| g.as_ref().is_some_and(|g| g.game_over))
    {
        let (result, words) = play_result(state);
        state.board.status.set(words);
        finish_play_game(state, handles, result);
        return;
    }
    second_thoughts::go_on(state, handles);
}

pub fn play_move_sfx(
    state: AppState,
    handles: &AppHandles,
    mv: Move,
    captured: bool,
    gives_check: bool,
) {
    music::play_sound(
        state,
        handles,
        SfxKind::from_move(mv, captured, gives_check),
    );
}

fn overlay_last_move(state: AppState) {
    state.board.game.update(|game| {
        if let Some(game) = game.as_mut() {
            game.refresh_move_overlays(None, &[]);
        }
    });
}

/// Plays the premove that is next, now that the opponent has moved.
fn play_premove(state: AppState, handles: &AppHandles) {
    let Some(mut game) = state.board.game.get_untracked() else {
        return;
    };
    if game.game_over
        || game.premove_queue.is_empty()
        || state.board.review_ply.get_untracked().is_some()
        || !player_is_human(state, game.board.side_to_move)
    {
        return;
    }
    let next = game.next_premove();
    let waiting = game.premove_queue.len();
    let Some(mv) = next else {
        state.board.game.set(Some(game));
        state
            .board
            .status
            .set("Your premove was no longer possible.".to_owned());
        return;
    };
    let captured = logic::takes(&game.board, mv);
    let side = game.board.side_to_move;
    let held = (game.selected_square, game.drag_from, game.drag_over);
    game.play(mv);
    (game.selected_square, game.drag_from, game.drag_over) = held;
    game.keep_selection(side);
    state.board.game.set(Some(game));
    state.board.status.set(premoves_text(waiting));
    apply_played_move(state, handles, mv, captured, false);
}

fn player_is_human(state: AppState, color: Color) -> bool {
    matches!(
        match color {
            Color::White => state.board.white_player.get_untracked(),
            Color::Black => state.board.black_player.get_untracked(),
        },
        PlayerConfig::Human
    )
}

/// The game on the board as a PGN file.
pub fn pgn_text(state: AppState) -> String {
    let games = [current_record(state)];
    let pgn = game_export::encode_games(&games, GameExportFormat::Pgn).unwrap_or_default();
    String::from_utf8(pgn).unwrap_or_default()
}

pub fn export_pgn(state: AppState) {
    if floem::Clipboard::set_contents(pgn_text(state)).is_ok() {
        state
            .board
            .status
            .set("PGN copied to clipboard.".to_owned());
    }
}

pub fn export_board(state: AppState, handles: &AppHandles, format: GameExportFormat) {
    files::save_records(
        state,
        handles,
        vec![current_record(state)],
        format,
        "mujrim-game",
        "Game exported",
    );
}

/// Saves the games of the event on the screen.
pub fn export_results(state: AppState, handles: &AppHandles, format: GameExportFormat) {
    let records = events::records(state);
    if records.is_empty() {
        state
            .tournament_status
            .set("There is nothing to save yet: no game of this event has finished.".to_owned());
        return;
    }
    files::save_records(
        state,
        handles,
        records,
        format,
        "mujrim-tournament",
        "Tournament exported",
    );
}

/// The game on this board under its players' names.
fn current_record(state: AppState) -> GameRecord {
    let info = state
        .board
        .info
        .get_untracked()
        .unwrap_or_else(|| GameInfo {
            white: "White".to_owned(),
            black: "Black".to_owned(),
            ..GameInfo::default()
        });
    let result = if info.result.is_empty() {
        "*"
    } else {
        &info.result
    };
    let mut record = logic::current_game_record(
        &info.white,
        &info.black,
        &info.event,
        "",
        &state.board.initial_fen.get_untracked(),
        &state.board.move_log.get_untracked(),
        result,
    );
    record.date = info.date;
    record.signs = state.board.move_annotations.get_untracked();
    record
}

pub fn save_to_library(state: AppState, handles: &AppHandles) {
    if state.board.move_log.with_untracked(Vec::is_empty) {
        state
            .board
            .status
            .set("There are no moves to save yet.".to_owned());
        return;
    }
    keep_in_library(state, handles, move |saved| {
        state.board.status.set(match saved {
            Ok(()) => "Saved with your games in Review.".to_owned(),
            Err(error) => error,
        });
    });
    refresh_study(state, handles);
}

/// Shows the game on this board in `screen`, which keeps a copy of its own.
fn show_game_in(state: AppState, screen: Screen) -> Option<AppState> {
    let target = state.open(screen);
    match target.board.show_game_of(state.board) {
        Ok(()) => {
            target.board.status.set(String::new());
            Some(target)
        }
        Err(error) => {
            target.board.status.set(error);
            None
        }
    }
}

/// Opens the position on this board in Analysis and starts its engines.
pub fn explore_position(state: AppState, handles: &AppHandles) {
    if let Some(analysis) = show_game_in(state, Screen::Analysis) {
        explore::start(analysis, handles);
    }
}

/// Opens the game on this board in Review and starts the review, if there is none yet.
pub fn review_this_game(state: AppState, handles: &AppHandles) {
    if let Some(review) = show_game_in(state, Screen::Review) {
        refresh_study(review, handles);
        reviews::opened(review, handles, |review, handles| {
            if !reviews::is_complete(review) {
                reviews::start(review, handles);
            }
        });
    }
}

pub fn open_review(state: AppState, handles: &AppHandles) {
    refresh_study(state.open(Screen::Review), handles);
}

pub fn pick_eval_file(state: AppState, handles: &AppHandles) {
    let on_done = handles
        .ui_scope
        .create_sender(move |path: Option<PathBuf>| {
            if let Some(path) = path {
                state
                    .engine_cfg
                    .update(|cfg| cfg.eval_file = Some(path.to_string_lossy().into_owned()));
            }
        });
    std::thread::spawn(move || {
        on_done(rfd::FileDialog::new().pick_file());
    });
}

pub fn clear_eval_file(state: AppState) {
    state.engine_cfg.update(|cfg| cfg.eval_file = None);
}

pub fn refresh_study(state: AppState, handles: &AppHandles) {
    let asked = state.study_query.get_untracked();
    let query = GameQuery {
        text: Some(asked.clone()).filter(|text| !text.trim().is_empty()),
        ..GameQuery::default()
    };
    let find = move |library: &mut StudyDatabase| {
        let mut games = library.search(&query);
        logic::newest_first(&mut games);
        Ok(games)
    };
    handles.library(find, move |found| match found {
        // Somebody who types on has asked for something else by now.
        Ok(games) if state.study_query.with_untracked(|query| *query == asked) => {
            state.study_results.set(games.into());
        }
        Ok(_) => {}
        Err(error) => state.board.status.set(error),
    });
}

/// Looks through the own games for the plan of the day.
pub fn refresh_own_games(state: AppState, handles: &AppHandles) {
    let names = state.settings.with_untracked(today::own_names);
    let day = logic::today_day();
    let known = state.own_games_from.get_untracked();
    handles.library(
        move |library| {
            let now = today::Source::of(library, names, day);
            Ok((known.as_ref() != Some(&now)).then(|| (now.find(library), now)))
        },
        move |found| {
            if let Ok(Some((games, source))) = found {
                state.own_games.set(games);
                state.own_games_from.set(Some(source));
            }
        },
    );
}

pub fn load_library_game(state: AppState, handles: &AppHandles, id: String) {
    let state = state.on(Screen::Review);
    let shown = handles.clone();
    let show = move |loaded: Result<ParsedGame, String>| {
        let opened = loaded.and_then(|game| {
            let info = GameInfo::from(&game.metadata);
            let end = game.moves.len();
            state.board.show_line(game.initial_fen, game.moves, end)?;
            state.board.take_signs(game.signs);
            Ok(info)
        });
        match opened {
            Ok(info) => {
                state.screen.set(Screen::Review);
                state.board.status.set(String::new());
                state.board.info.set(Some(info));
                reviews::opened(state, &shown, |_, _| ());
                sync_move_note(state, &shown);
            }
            Err(error) => state.board.status.set(error),
        }
    };
    handles.library(move |library| library.load_game(&id), show);
}

pub fn refresh_training_due(state: AppState, handles: &AppHandles) {
    let due = handles
        .training
        .borrow()
        .as_ref()
        .map(|store| store.due(logic::today_day()))
        .unwrap_or_default();
    state.training_due.set(due);
}

/// Plays a move of the opening explorer on its board.
pub fn study_opening_move(state: AppState, uci: String) {
    let state = state.open(Screen::Repertoire);
    let Some(mut game) = state.board.game.get_untracked() else {
        return;
    };
    match logic::apply_uci_move(&mut game.board, &uci) {
        Ok(mv) => {
            game.last_move_squares = motion::touched(mv);
            game.deselect();
            state.board.append(uci);
            state.board.game.set(Some(game));
            state.board.active_puzzle.set(None);
            state.board.status.set(String::new());
            overlay_last_move(state);
        }
        Err(error) => state.board.status.set(error),
    }
}

pub fn start_edit(state: AppState) {
    if let Some(game) = state.board.game.get_untracked() {
        state.board.edit_fen.set(game.board.to_fen());
    }
    state.board.editing.set(true);
    state.board.status.set(
        "Drag a piece to move it, press it to remove it, or choose one below and press a square."
            .to_owned(),
    );
}

pub fn copy_fen(state: AppState) {
    let Some(fen) = current_position_fen(state) else {
        return;
    };
    state
        .board
        .status
        .set(match floem::Clipboard::set_contents(fen) {
            Ok(()) => "The position is on the clipboard.".to_owned(),
            Err(_) => "The clipboard could not be reached.".to_owned(),
        });
}

/// Ends editing. A position that cannot come up in a game stays in the editor, with the reason.
pub fn finish_edit(state: AppState) {
    let Some(game) = state.board.game.get_untracked() else {
        return;
    };
    if let Err(reason) = logic::check_setup(&game.board) {
        state.board.status.set(reason.to_owned());
        return;
    }
    let mut board = game.board;
    board.castling_rights &= possible_castling(&board);
    let flipped = game.flipped;
    set_up(state, board, flipped);
    state.board.editing.set(false);
    state.board.tray_piece.set(None);
    state.board.status.set(String::new());
}

pub fn set_tray_piece(state: AppState, piece: types::Piece, color: types::Color) {
    state.board.tray_piece.set(Some((piece, color)));
}

pub fn apply_edit_fen(state: AppState, handles: &AppHandles) {
    types::init();
    match types::Board::from_fen(&state.board.edit_fen.get_untracked()) {
        Ok(board) => {
            if let Err(reason) = logic::check_setup(&board) {
                state.board.status.set(reason.to_owned());
                return;
            }
            commit_edited_board(state, handles, board);
            finish_edit(state);
        }
        Err(error) => state
            .board
            .status
            .set(format!("This is not a position in FEN: {error}")),
    }
}

pub fn clear_edit_board(state: AppState, handles: &AppHandles) {
    types::init();
    start_edit(state);
    match types::Board::from_fen("8/8/8/8/8/8/8/8 w - - 0 1") {
        Ok(board) => {
            state.board.edit_fen.set(board.to_fen());
            commit_edited_board(state, handles, board);
        }
        Err(error) => state.board.status.set(error),
    }
}

pub fn startpos_edit(state: AppState, handles: &AppHandles) {
    types::init();
    let board = types::Board::new();
    state.board.edit_fen.set(board.to_fen());
    commit_edited_board(state, handles, board);
}

pub fn place_edit_piece(state: AppState, handles: &AppHandles, square: Square) {
    let Some(mut game) = state.board.game.get_untracked() else {
        return;
    };
    if let Some((piece, color)) = state.board.tray_piece.get_untracked() {
        if let Some((existing, existing_color)) = game.board.piece_on(square) {
            game.board.remove_piece(existing, existing_color, square);
        }
        game.board.put_piece(piece, color, square);
    } else if let Some((existing, existing_color)) = game.board.piece_on(square) {
        game.board.remove_piece(existing, existing_color, square);
    }
    commit_edited_board(state, handles, game.board);
}

pub fn move_edit_piece(state: AppState, handles: &AppHandles, from: Square, to: Square) {
    let Some(mut game) = state.board.game.get_untracked() else {
        return;
    };
    let Some((piece, color)) = game.board.piece_on(from) else {
        return;
    };
    game.board.remove_piece(piece, color, from);
    if from != to {
        if let Some((existing, existing_color)) = game.board.piece_on(to) {
            game.board.remove_piece(existing, existing_color, to);
        }
        game.board.put_piece(piece, color, to);
    }
    commit_edited_board(state, handles, game.board);
}

fn commit_edited_board(state: AppState, handles: &AppHandles, board: types::Board) {
    let _ = handles;
    let flipped = state
        .board
        .game
        .with_untracked(|game| game.as_ref().is_some_and(|game| game.flipped));
    set_up(state, board, flipped);
}

/// Starts a new line from this position.
fn set_up(state: AppState, board: types::Board, flipped: bool) {
    let fen = board.to_fen();
    state.board.clear();
    state.board.initial_fen.set(fen.clone());
    state.board.edit_fen.set(fen);
    let mut game = GameState::new(board);
    game.flipped = flipped;
    state.board.game.set(Some(game));
}

/// The castling rights for which king and rook are in place.
fn possible_castling(board: &types::Board) -> u8 {
    use types::board::{
        BLACK_KING_CASTLE, BLACK_QUEEN_CASTLE, WHITE_KING_CASTLE, WHITE_QUEEN_CASTLE,
    };
    [
        (WHITE_KING_CASTLE, types::Color::White, 7, 0),
        (WHITE_QUEEN_CASTLE, types::Color::White, 0, 0),
        (BLACK_KING_CASTLE, types::Color::Black, 7, 7),
        (BLACK_QUEEN_CASTLE, types::Color::Black, 0, 7),
    ]
    .into_iter()
    .filter(|(_, color, rook, rank)| {
        let stands = |file, piece| {
            board.piece_on(types::Square::from_file_rank(file, *rank)) == Some((piece, *color))
        };
        stands(4, types::Piece::King) && stands(*rook, types::Piece::Rook)
    })
    .fold(0, |rights, (right, ..)| rights | right)
}

pub fn set_edit_side(state: AppState, handles: &AppHandles, color: types::Color) {
    patch_edit_board(state, handles, |board| board.side_to_move = color);
}

pub fn toggle_edit_castle(state: AppState, handles: &AppHandles, right: u8) {
    let possible = state.board.game.with_untracked(|game| {
        game.as_ref()
            .is_some_and(|game| possible_castling(&game.board) & right != 0)
    });
    if !possible {
        state.board.status.set(
            "The king and this rook have to stand on their first squares to castle.".to_owned(),
        );
        return;
    }
    patch_edit_board(state, handles, |board| board.castling_rights ^= right);
}

pub fn cycle_edit_ep(state: AppState, handles: &AppHandles) {
    patch_edit_board(state, handles, |board| {
        let rank = if board.side_to_move == types::Color::White {
            5
        } else {
            2
        };
        board.en_passant = match board.en_passant {
            None => Some(types::Square::from_file_rank(0, rank)),
            Some(square) if square.file() < 7 => {
                Some(types::Square::from_file_rank(square.file() + 1, rank))
            }
            Some(_) => None,
        };
    });
}

fn patch_edit_board(state: AppState, handles: &AppHandles, patch: impl FnOnce(&mut types::Board)) {
    let Some(game) = state.board.game.get_untracked() else {
        return;
    };
    let mut board = game.board;
    patch(&mut board);
    match types::Board::from_fen(&board.to_fen()) {
        Ok(board) => commit_edited_board(state, handles, board),
        Err(error) => state.board.status.set(error),
    }
}

pub fn highlight_explain(state: AppState, squares: Vec<Square>) {
    state.board.explain_marks.set(squares);
}

pub fn view_ply(state: AppState, handles: &AppHandles, ply: usize) {
    // They belong to the position that is left.
    state.board.explain_marks.set(Vec::new());
    let fen = state.board.initial_fen.get_untracked();
    let moves = state.board.move_log.get_untracked();
    match reached(&fen, &moves, ply) {
        Ok((board, last)) => {
            let before = state
                .board
                .review_ply
                .get_untracked()
                .unwrap_or(moves.len());
            state
                .board
                .review_ply
                .set(settings::review_cursor_for_view(ply, moves.len()));
            let mut slide = step_slide(&board, last.as_ref(), moves.get(ply), before, ply);
            let last_move = last.as_ref().map(|(_, mv)| motion::touched(*mv));
            let over = is_over(&board);
            state.board.game.update(|game| {
                if let Some(game) = game.as_mut() {
                    game.board = board;
                    game.last_move_squares = last_move.unwrap_or_default();
                    game.deselect();
                    // A game may also have ended with a resignation.
                    if !state.board.screen.holds_a_game() {
                        game.game_over = over;
                    }
                    game.refresh_move_overlays(None, &[]);
                }
            });
            state.board.status.set(if ply >= moves.len() {
                String::new()
            } else {
                place_text(last.as_ref())
            });
            if !sync_study_view(state, ply) && !coursebook::stepped(state, ply) {
                sync_move_note(state, handles);
            }
            openings::show_arrows(state);
            if let Some(slide) = slide.as_mut().filter(|slide| !slide.undone) {
                let honour = state.board.verdict().map(|(_, it)| state.honour_of(it));
                slide.leaps = honour.filter(|honour| honour.is_scene());
            }
            if let Some(sound) = slide.as_ref().map(step_sound) {
                music::play_sound(state, handles, sound);
            }
            show_slide(state, handles, slide);
        }
        Err(error) => state
            .board
            .status
            .set(format!("Could not navigate: {error}")),
    }
}

/// The position after `ply` moves, and the last of them with the position before it.
type Reached = (types::Board, Option<(types::Board, Move)>);

fn reached(fen: &str, moves: &[String], ply: usize) -> Result<Reached, String> {
    let Some(last) = ply.checked_sub(1) else {
        return logic::board_at_ply(fen, moves, 0).map(|board| (board, None));
    };
    let before = logic::board_at_ply(fen, moves, last)?;
    let uci = moves
        .get(last)
        .ok_or_else(|| format!("the game has only {} moves", moves.len()))?;
    let mut board = before.clone();
    let mv = logic::apply_uci_move(&mut board, uci)?;
    Ok((board, Some((before, mv))))
}

/// Whether the rules end the game here. A board that is set up may still lack a king, and then
/// they say nothing.
fn is_over(board: &types::Board) -> bool {
    let has_rules = board.game().is_some() || logic::has_both_kings(board);
    has_rules && board.clone().is_game_over()
}

/// What is heard when a game is stepped through.
fn step_sound(slide: &motion::MoveSlide) -> SfxKind {
    match slide {
        slide if slide.leaps.is_some() => SfxKind::Leap,
        slide if slide.mate => SfxKind::Checkmate,
        slide if slide.checked.is_some() => SfxKind::Check,
        slide if slide.rook_to.is_some() => SfxKind::Castle,
        slide if slide.promoted.is_some() => SfxKind::Promote,
        slide if slide.strikes() => SfxKind::Capture,
        _ => SfxKind::Move,
    }
}

/// Shows a move on the board, with the sounds of a mate at their moments.
pub fn show_slide(
    state: AppState,
    handles: &AppHandles,
    slide: Option<motion::MoveSlide>,
) -> Duration {
    let manner = state.manner();
    if let Some(slide) = slide.filter(|slide| slide.mate)
        && state.settings.with_untracked(|settings| settings.celebrate)
    {
        let beats = slide.mate_beats(manner);
        for (beat, sound) in beats.into_iter().zip([SfxKind::KingFalls, SfxKind::Crown]) {
            let handles = handles.clone();
            Timer::after(Duration::from_millis(beat as u64), move || {
                // Whoever has moved on does not hear it any more.
                let still = state.board.motions.with_untracked(|motions| {
                    motions.iter().any(|running| {
                        !running.past
                            && matches!(&running.motion, motion::Motion::Move(now) if *now == slide)
                    })
                });
                if still {
                    music::play_sound(state, &handles, sound);
                }
            });
        }
    }
    engine::begin_slide(state, slide)
}

/// The move between two neighbouring places of a game. Going back shows it backwards.
fn step_slide(
    board: &types::Board,
    last: Option<&(types::Board, Move)>,
    next: Option<&String>,
    before: usize,
    after: usize,
) -> Option<motion::MoveSlide> {
    if after == before + 1 {
        let (start, mv) = last?;
        motion::move_slide(start, *mv)
    } else if before == after + 1 {
        let mv = logic::apply_uci_move(&mut board.clone(), next?).ok()?;
        motion::move_slide(board, mv)?.backwards()
    } else {
        None
    }
}

/// Marks the last move as wrong, until it is taken back.
pub fn refuse_last_move(state: AppState, handles: &AppHandles) {
    let to = state.board.game.with_untracked(|game| {
        let squares = &game.as_ref()?.last_move_squares;
        squares.iter().copied().find(|square| {
            game.as_ref()
                .is_some_and(|game| game.board.piece_on(*square).is_some())
        })
    });
    state.board.refused.set(to);
    music::play_sound(state, handles, SfxKind::Refused);
}

/// Lets the last move of a line glide back, and forgets it.
pub fn take_back_last(state: AppState, handles: &AppHandles) {
    state.board.refused.set(None);
    let count = state.board.move_log.with_untracked(Vec::len);
    let Some(left) = count.checked_sub(1) else {
        return;
    };
    view_ply(state, handles, left);
    state.board.move_log.update(|moves| moves.truncate(left));
    state.board.review_ply.set(None);
    state.board.status.set(String::new());
}

/// Which move the board shows: "After 7… Nf6".
fn place_text(last: Option<&(types::Board, Move)>) -> String {
    last.and_then(|(before, mv)| {
        let words = explore::line_text(&before.to_fen(), &[mv.to_uci()]);
        words.first().map(|word| format!("After {word}"))
    })
    .unwrap_or_else(|| "Before the first move".to_owned())
}

pub fn flip_board(state: AppState) {
    state.board.game.update(|game| {
        if let Some(game) = game.as_mut() {
            game.flipped = !game.flipped;
        }
    });
}

pub fn navigate_board_ply(state: AppState, handles: &AppHandles, nav: logic::BoardPlyNav) {
    if state.board.game.get_untracked().is_none() && state.board.move_log.get_untracked().is_empty()
    {
        return;
    }
    let len = state.board.move_log.get_untracked().len();
    let current = state.board.review_ply.get_untracked().unwrap_or(len);
    view_ply(state, handles, nav.target(current, len));
}

pub fn handle_board_key(
    state: AppState,
    handles: &AppHandles,
    event: &KeyboardEvent,
) -> EventPropagation {
    if !event.modifiers.is_empty() {
        return EventPropagation::Continue;
    }
    if event.key == Key::Named(NamedKey::Escape) && give_up_input(state) {
        return EventPropagation::Stop;
    }
    if matches!(&event.key, Key::Character(key) if key.eq_ignore_ascii_case("f")) {
        flip_board(state);
        return EventPropagation::Stop;
    }
    if state.board.screen == Screen::Analysis
        && matches!(&event.key, Key::Character(key) if key == " ")
    {
        explore::toggle(state, handles);
        return EventPropagation::Stop;
    }
    let nav = match event.key {
        Key::Named(NamedKey::ArrowLeft) => logic::BoardPlyNav::Prev,
        Key::Named(NamedKey::ArrowRight) => logic::BoardPlyNav::Next,
        Key::Named(NamedKey::ArrowUp) => logic::BoardPlyNav::First,
        Key::Named(NamedKey::ArrowDown) => logic::BoardPlyNav::Last,
        _ => return EventPropagation::Continue,
    };
    navigate_board_ply(state, handles, nav);
    EventPropagation::Stop
}

/// Escape takes back what has been begun on the board. `false` when there was nothing.
fn give_up_input(state: AppState) -> bool {
    if cancel_premoves(state) {
        return true;
    }
    let begun = state.board.game.with_untracked(|game| {
        game.as_ref()
            .is_some_and(|game| game.selected_square.is_some())
    });
    if begun {
        state.board.game.update(|game| {
            if let Some(game) = game.as_mut() {
                game.deselect();
            }
        });
    }
    begun
}

pub fn try_board_mark_click(
    state: AppState,
    handles: &AppHandles,
    local_x: f64,
    local_y: f64,
) -> bool {
    let Some(game) = state.board.game.get_untracked() else {
        return false;
    };
    let sq = state.board.geom.get_untracked().square() as f32;
    if let Some(step) = crate::app_core::arrows::hit_step_badge(
        &game.overlay_arrows,
        local_x as f32,
        local_y as f32,
        sq,
        game.flipped,
        state
            .settings
            .with_untracked(|settings| settings.arrow_shape),
    ) {
        view_ply(state, handles, usize::from(step));
        return true;
    }
    false
}

/// Whether this page of Learn owns the board.
fn learn_page_is(state: AppState, tab: StudyTab) -> bool {
    state.board.screen == Screen::Learn
        && state
            .settings
            .with_untracked(|settings| settings.study_page() == tab)
}

pub fn refresh_saved_lines(state: AppState, handles: &AppHandles) {
    handles.library(
        |library| library.list_lines(),
        move |lines| {
            if let Ok(lines) = lines {
                state.saved_lines.set(lines);
            }
        },
    );
}

/// Saves the line on the board, in place of the one that is open if there is one.
pub fn save_preparation(state: AppState, handles: &AppHandles) {
    let name = state.line_name.get_untracked();
    let name = if name.trim().is_empty() {
        "Untitled line".to_owned()
    } else {
        name
    };
    let line = logic::save_current_line(
        name,
        state.prep_side.get_untracked(),
        state.board.initial_fen.get_untracked(),
        state.board.move_log.get_untracked(),
        state.prep_notes.get_untracked(),
    );
    let line = match line {
        Ok(line) => line,
        Err(error) => return state.board.status.set(error),
    };
    let saved = format!("“{}” is saved.", line.name);
    let id = line.id.clone();
    let open = state.line_open.get_untracked();
    // A line with another name or other moves has another id.
    let before = open.clone().filter(|before| *before != id);
    // Another line may be begun or opened before this one is written.
    state.line_open.set(Some(id.clone()));
    handles.library(
        move |library| {
            library.save_line(&line)?;
            before.map_or(Ok(()), |before| library.delete_line(&before))
        },
        move |result| {
            let is_open = |now: &Option<String>| now.as_ref() == Some(&id);
            if result.is_err() && state.line_open.with_untracked(is_open) {
                state.line_open.set(open);
            }
            state.board.status.set(result.err().unwrap_or(saved));
        },
    );
    refresh_saved_lines(state, handles);
}

/// The next line that is saved is a new one.
pub fn new_preparation(state: AppState, handles: &AppHandles) {
    let start = mujrim_study::opening::START_FEN.to_owned();
    if let Err(error) = state.board.show_line(start, Vec::new(), 0) {
        return state.board.status.set(error);
    }
    view_ply(state, handles, 0);
    state.line_name.set(String::new());
    state.prep_notes.set(String::new());
    state.line_open.set(None);
}

pub fn load_preparation(state: AppState, handles: &AppHandles, id: String) {
    let state = state.on(Screen::Repertoire);
    let line = state
        .saved_lines
        .get_untracked()
        .into_iter()
        .find(|line| line.id == id);
    let Some(line) = line else {
        refresh_saved_lines(state, handles);
        state
            .board
            .status
            .set("That preparation is no longer available.".to_owned());
        return;
    };
    let end = line.moves.len();
    match state.board.show_line(line.initial_fen, line.moves, end) {
        Ok(()) => {
            state
                .board
                .face(line.side == mujrim_study::opening::PrepSide::White);
            state.board.status.set(String::new());
            state.line_open.set(Some(line.id));
            state.line_name.set(line.name);
            state.prep_notes.set(line.notes);
            state.prep_side.set(line.side);
            state.screen.set(Screen::Repertoire);
        }
        Err(error) => state.board.status.set(error),
    }
}

pub fn refresh_studies(state: AppState, handles: &AppHandles) {
    handles.library(
        |library| library.list_studies(),
        move |studies| {
            if let Ok(studies) = studies {
                state.studies.set(studies);
            }
        },
    );
}

pub fn export_lichess_study(state: AppState, handles: &AppHandles) {
    let Some(id) = state.board.active_study_id.get_untracked() else {
        state.board.status.set("Open a study first.".to_owned());
        return;
    };
    let written = look_at_study(state, &id, |study| {
        let pgn = mujrim_study::lichess_study::export_study(study);
        (study.title.clone(), pgn)
    });
    let Some((title, pgn)) = written else {
        no_such_study(state);
        return;
    };
    let _ = floem::Clipboard::set_contents(pgn.clone());
    let handles = handles.clone();
    let suggested = format!(
        "lichess_study_{}.pgn",
        title
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
            .collect::<String>()
    );
    let on_done =
        handles
            .ui_scope
            .create_sender(move |written: Option<std::io::Result<PathBuf>>| {
                state.board.status.set(match written {
                    Some(Ok(path)) => format!("Exported study to {}.", path.display()),
                    Some(Err(error)) => format!("Could not export: {error}"),
                    None => "Study PGN copied to the clipboard.".to_owned(),
                });
            });
    std::thread::spawn(move || {
        let path = rfd::FileDialog::new()
            .add_filter("PGN", &["pgn"])
            .set_file_name(&suggested)
            .save_file();
        on_done(path.map(|path| std::fs::write(&path, &pgn).map(|()| path)));
    });
}

pub fn load_study_chapter(state: AppState, chapter_id: String) {
    let Some(study_id) = state.board.active_study_id.get_untracked() else {
        return;
    };
    let chapter = look_at_study(state, &study_id, |study| {
        let mut chapters = study.chapters.iter();
        chapters.find(|chapter| chapter.id == chapter_id).cloned()
    });
    if let Some(chapter) = chapter.flatten() {
        apply_chapter(state, &chapter);
        state
            .board
            .status
            .set(format!("Chapter '{}'.", chapter.title));
    }
}

pub fn create_study(state: AppState, handles: &AppHandles) {
    create_study_with(state, handles, None);
}

/// Begins a study with the line in its first chapter, which is then the one on the board.
fn create_study_with(state: AppState, handles: &AppHandles, line: Option<(String, MoveTree)>) {
    let title = state.study_title.get_untracked();
    let title = if title.trim().is_empty() {
        "Untitled study".to_owned()
    } else {
        title
    };
    let from_board = line.is_some();
    handles.library(
        move |library| {
            // One that cannot be read is not in the list, and must not be replaced.
            let title = study_doc::free_title(&title, |title| {
                library.has_study(&Study::new(title).id).unwrap_or_default()
            });
            let mut study = Study::new(title);
            if let (Some((fen, tree)), Some(first)) = (line, study.chapters.first_mut()) {
                first.start_fen = fen;
                first.tree = tree;
            }
            library.save_study(&study).map(|()| study)
        },
        move |study| match study {
            Ok(study) => {
                let saved = format!("Saved '{}'.", study.title);
                let first = study.chapters.first().cloned();
                show_study(state, study);
                match first {
                    Some(first) if from_board => {
                        state.board.active_chapter_id.set(Some(first.id));
                        follow_mainline(state);
                    }
                    Some(first) => apply_chapter(state, &first),
                    None => {}
                }
                state.board.status.set(saved);
            }
            Err(error) => state.board.status.set(error),
        },
    );
}

/// The moves on the board are the main line of the chapter now.
fn follow_mainline(state: AppState) {
    state.board.study_path.set(vec![0; state.board.shown_ply()]);
}

pub fn add_study_chapter(state: AppState, handles: &AppHandles) {
    let Some(id) = state.board.active_study_id.get_untracked() else {
        state.board.status.set("Open a study first.".to_owned());
        return;
    };
    let Some(mut study) = look_at_study(state, &id, Study::clone) else {
        no_such_study(state);
        return;
    };
    let title = state.chapter_title.get_untracked();
    let title = if title.trim().is_empty() {
        format!("Chapter {}", study.chapters.len() + 1)
    } else {
        title
    };
    let fen = logic::displayed_study_fen(
        &state.board.initial_fen.get_untracked(),
        &state.board.move_log.get_untracked(),
        state.board.review_ply.get_untracked(),
        state
            .board
            .game
            .get_untracked()
            .map(|game| game.board.to_fen()),
    );
    let chapter = |title: &str| Chapter::new(title, fen.as_str(), MoveTree::default());
    let title = study_doc::free_title(&title, |title| {
        let id = chapter(title).id;
        study.chapters.iter().any(|chapter| chapter.id == id)
    });
    let chapter = chapter(&title);
    study.chapters.push(chapter);
    persist_study(state, handles, study);
}

/// Puts the moves of the board into the open chapter, but asks first when more than moves is lost.
pub fn ask_to_replace_chapter(state: AppState, handles: &AppHandles) {
    match active_chapter(state).filter(|chapter| has_notes(&chapter.tree)) {
        Some(chapter) => state
            .confirm
            .set(Some(Confirm::ReplaceChapter(chapter.title))),
        None => save_chapter_from_board(state, handles),
    }
}

/// Whether a chapter holds more than one line of bare moves.
fn has_notes(tree: &MoveTree) -> bool {
    let mut next = tree.children.as_slice();
    while let [node] = next {
        let bare = node.comment.is_empty()
            && node.nag.is_none()
            && node.glyphs.is_empty()
            && node.shapes.is_empty();
        if !bare {
            return true;
        }
        next = &node.children;
    }
    !next.is_empty()
}

pub fn save_chapter_from_board(state: AppState, handles: &AppHandles) {
    let fen = state.board.initial_fen.get_untracked();
    let moves = state.board.move_log.get_untracked();
    let tree = match MoveTree::from_mainline(&fen, &moves) {
        Ok(tree) => tree,
        Err(error) => {
            state.board.status.set(error);
            return;
        }
    };
    let Some(id) = state.board.active_study_id.get_untracked() else {
        create_study_with(state, handles, Some((fen, tree)));
        return;
    };
    let changed = change_chapter(state, handles, &id, |chapter| {
        chapter.start_fen.clone_from(&fen);
        chapter.tree = tree.clone();
        Ok(())
    });
    if changed {
        follow_mainline(state);
        return;
    }
    let Some(mut study) = look_at_study(state, &id, Study::clone) else {
        no_such_study(state);
        return;
    };
    let title = state.chapter_title.get_untracked();
    study.chapters.push(Chapter::new(title, fen, tree));
    persist_study(state, handles, study);
}

pub fn load_study(state: AppState, handles: &AppHandles, id: String) {
    let opened = look_at_study(state, &id, |study| {
        (study.title.clone(), study.chapters.first().cloned())
    });
    let Some((title, first)) = opened else {
        refresh_studies(state, handles);
        no_such_study(state);
        return;
    };
    state.board.active_study_id.set(Some(id));
    state.study_title.set(title.clone());
    if let Some(chapter) = first {
        apply_chapter(state, &chapter);
    }
    state.board.status.set(format!("Opened '{title}'."));
}

pub fn delete_study(state: AppState, handles: &AppHandles, id: String) {
    let gone = id.clone();
    handles.library(
        move |library| library.delete_study(&id),
        move |result| {
            if let Err(error) = result {
                state.board.status.set(error);
                return;
            }
            if state.board.active_study_id.get_untracked().as_ref() == Some(&gone) {
                state.board.active_study_id.set(None);
                state.board.active_chapter_id.set(None);
            }
            state.board.status.set("Deleted study.".to_owned());
        },
    );
    refresh_studies(state, handles);
}

/// The moves of the open chapter as they are read.
pub fn study_parts(state: AppState) -> Vec<Part> {
    active_chapter(state).map_or_else(Vec::new, |chapter| reading::parts(&chapter.tree))
}

pub fn jump_study_path(state: AppState, path: Vec<usize>) {
    let Some(chapter) = active_chapter(state) else {
        return;
    };
    match show_branch(state, &chapter.tree, &path) {
        Ok(()) => {
            if let Some(node) = chapter.tree.node_at(&path) {
                state.board.move_note.set(node.comment.clone());
            }
            apply_study_shapes(state, &chapter, &path);
            state.board.study_path.set(path);
        }
        Err(error) => state.board.status.set(error),
    }
}

/// Puts the moves that lead to `path` on the board, with their signs.
pub fn show_branch(state: AppState, tree: &MoveTree, path: &[usize]) -> Result<(), String> {
    let (mut moves, mut signs) = (Vec::new(), Vec::new());
    let mut children = &tree.children;
    for &index in path {
        let node = children.get(index).ok_or("This move is gone.")?;
        moves.push(node.uci.clone());
        signs.push(node.verdict());
        children = &node.children;
    }
    let end = moves.len();
    state.board.show_line(tree.start_fen.clone(), moves, end)?;
    state.board.take_signs(signs);
    Ok(())
}

pub fn record_study_move(state: AppState, handles: &AppHandles, uci: &str) {
    if !learn_page_is(state, StudyTab::Studies) {
        return;
    }
    let Some(id) = state.board.active_study_id.get_untracked() else {
        return;
    };
    let before = state.board.study_path.get_untracked();
    let mut path = None;
    change_chapter(state, handles, &id, |chapter| {
        path = Some(chapter.tree.play_uci(&before, uci)?);
        Ok(())
    });
    if let Some(path) = path {
        state.board.study_path.set(path);
    }
}

fn no_such_study(state: AppState) {
    let gone = "That study is no longer available.".to_owned();
    state.board.status.set(gone);
}

fn look_at_study<T>(state: AppState, id: &str, look: impl FnOnce(&Study) -> T) -> Option<T> {
    state
        .studies
        .with_untracked(|studies| studies.iter().find(|study| study.id == id).map(look))
}

/// Changes the open chapter, or the first one when none is open, and saves it alone. False if the
/// study has no such chapter.
fn change_chapter(
    state: AppState,
    handles: &AppHandles,
    study_id: &str,
    change: impl FnOnce(&mut Chapter) -> Result<(), String>,
) -> bool {
    let open = state.board.active_chapter_id.get_untracked();
    let mut changed = None;
    state.studies.update(|studies| {
        let study = studies.iter_mut().find(|study| study.id == study_id);
        changed = study.and_then(|study| {
            let title = study.title.clone();
            let chapter = match &open {
                Some(id) => study.chapters.iter_mut().find(|chapter| chapter.id == *id),
                None => study.chapters.first_mut(),
            }?;
            Some(change(chapter).map(|()| (title, chapter.clone())))
        });
    });
    let (title, chapter) = match changed {
        None => return false,
        Some(Ok(changed)) => changed,
        Some(Err(error)) => {
            state.board.status.set(error);
            return true;
        }
    };
    if open.is_none() {
        state.board.active_chapter_id.set(Some(chapter.id.clone()));
    }
    let study_id = study_id.to_owned();
    let shown = handles.clone();
    handles.library(
        move |library| library.save_chapter(&study_id, &chapter),
        move |result| told_of_saving(state, &shown, result, format!("Saved '{title}'.")),
    );
    true
}

fn told_of_saving(
    state: AppState,
    handles: &AppHandles,
    result: Result<(), String>,
    saved: String,
) {
    if result.is_err() {
        refresh_studies(state, handles);
    }
    state.board.status.set(result.err().unwrap_or(saved));
}

/// Opens a study as it is now. The next move already builds on it, so this does not wait for the
/// disk.
fn show_study(state: AppState, study: Study) {
    let chapters = &study.chapters;
    state.board.active_chapter_id.update(|open| {
        let known = chapters
            .iter()
            .any(|chapter| Some(&chapter.id) == open.as_ref());
        if let Some(first) = chapters.first().filter(|_| !known) {
            *open = Some(first.id.clone());
        }
    });
    state.board.active_study_id.set(Some(study.id.clone()));
    state.studies.update(
        |studies| match studies.iter_mut().find(|known| known.id == study.id) {
            Some(known) => *known = study,
            None => studies.insert(0, study),
        },
    );
}

fn persist_study(state: AppState, handles: &AppHandles, study: Study) {
    show_study(state, study.clone());
    let saved = format!("Saved '{}'.", study.title);
    let shown = handles.clone();
    handles.library(
        move |library| library.save_study(&study),
        move |result| told_of_saving(state, &shown, result, saved),
    );
}

fn apply_chapter(state: AppState, chapter: &Chapter) {
    state.board.active_chapter_id.set(Some(chapter.id.clone()));
    state.chapter_title.set(chapter.title.clone());
    state.board.study_path.set(Vec::new());
    let shown = state
        .board
        .show_line(chapter.start_fen.clone(), chapter.tree.mainline(), 0);
    match shown {
        Ok(()) => {
            state.board.take_signs(chapter.tree.mainline_signs());
            let black = chapter.orientation.eq_ignore_ascii_case("black");
            state.board.face(!black);
            sync_study_view(state, 0);
        }
        Err(error) => state.board.status.set(error),
    }
}

fn apply_study_shapes(state: AppState, chapter: &mujrim_study::study_doc::Chapter, path: &[usize]) {
    let mut encoded = Vec::new();
    if path.is_empty() {
        let (_, shapes) = mujrim_study::move_tree::extract_comment_shapes(&chapter.chapter_notes);
        encoded.extend(shapes);
    } else if let Some(node) = chapter.tree.node_at(path) {
        encoded.extend(node.shapes.iter().cloned());
    }
    let (arrows, circles) = mujrim_study::lichess_study::shapes_to_marks(&encoded);
    state.board.explain_marks.set(circles);
    if let Some(mut game) = state.board.game.get_untracked() {
        game.arrows = arrows;
        state.board.game.set(Some(game));
    }
}

fn sync_study_view(state: AppState, ply: usize) -> bool {
    if !learn_page_is(state, StudyTab::Studies) {
        return false;
    }
    let Some(chapter) = active_chapter(state) else {
        return false;
    };
    let path = state
        .board
        .move_log
        .with_untracked(|moves| tree_path(&chapter.tree.children, &moves[..ply.min(moves.len())]));
    state.board.study_path.set(path.clone());
    if path.is_empty() {
        state.board.move_note.set(chapter.chapter_notes.clone());
        apply_study_shapes(state, &chapter, &[]);
    } else if let Some(node) = chapter.tree.node_at(&path) {
        state.board.move_note.set(node.comment.clone());
        apply_study_shapes(state, &chapter, &path);
    }
    true
}

/// Where these moves are in the tree, as far as they are in it.
pub fn tree_path(mut children: &[MoveNode], moves: &[String]) -> Vec<usize> {
    let mut path = Vec::new();
    for uci in moves {
        let Some(index) = children.iter().position(|node| node.uci == *uci) else {
            break;
        };
        path.push(index);
        children = &children[index].children;
    }
    path
}

/// Puts the chapter on the board that was open before.
pub fn show_active_chapter(state: AppState) {
    if let Some(chapter) = active_chapter(state) {
        apply_chapter(state, &chapter);
    }
}

fn active_chapter(state: AppState) -> Option<Chapter> {
    let study_id = state.board.active_study_id.get_untracked()?;
    let chapter_id = state.board.active_chapter_id.get_untracked();
    let chapter = look_at_study(state, &study_id, |study| {
        let chapters = &study.chapters;
        let open = chapters
            .iter()
            .find(|chapter| Some(&chapter.id) == chapter_id.as_ref());
        open.or_else(|| chapters.first()).cloned()
    });
    chapter.flatten()
}

pub fn delete_preparation(state: AppState, handles: &AppHandles, id: String) {
    if state
        .line_open
        .with_untracked(|open| open.as_ref() == Some(&id))
    {
        state.line_open.set(None);
    }
    handles.library(
        move |library| library.delete_line(&id),
        move |result| {
            let done = "Deleted preparation.".to_owned();
            state.board.status.set(result.err().unwrap_or(done));
        },
    );
    refresh_saved_lines(state, handles);
}

pub fn shutdown_ui_resources(state: AppState, handles: &AppHandles) {
    events::leave(state.on(Screen::Tournaments), handles);
    lichess::leave(handles);
    servers::leave(handles);
    explore::stop(state, handles);
    reviews::stop(state, handles);
    if crate::app_core::ateed_studio::live_cli_pid().is_some() {
        // The job keeps its sidecar and is offered again at the next start.
        let _ = crate::app_core::ateed_studio::signal_live_cli(
            crate::app_core::ateed_studio::CliProcessSignal::Stop,
        );
    }
    likeness::stop(state);
    develop::end_download(state);
    close_every_engine();
    crate::app_core::likeness::finish();
    coursebook::save(state, handles);
    write_what_waits(state);
}

/// Writes every change that waits for its moment to be saved.
pub fn write_what_waits(state: AppState) {
    if state.game_save.take() {
        save_game_now(state);
    }
    state.save_settings_now();
    background::finish();
}

/// Ends all engine processes, whichever part of the app started them.
fn close_every_engine() {
    // Tests share one process, and the window of one must not end the engines of another.
    if cfg!(test) {
        return;
    }
    uci_process::cancel_all_pondering();
    uci_process::shutdown_external_engines();
    mujrim_protocols::kill_all_engine_processes();
}

pub fn stop_engine_search(state: AppState, handles: &AppHandles) {
    let now = now_unix_ms();
    with_clock(state.on(Screen::Play), |clock, mover, _| {
        clock.stand(mover, now)
    });
    if state.board.screen == Screen::Play {
        save_game_now(state);
    }
    uci_process::cancel_all_pondering();
    crate::app_core::engine::stop_builtin_search();
    let mut generation = state.game_generation.get_untracked();
    let mut searching = state.searching.get_untracked();
    let mut retries = state.engine_retries.get_untracked();
    match_controller::bump_generation(&mut generation, &mut searching, &mut retries);
    state.game_generation.set(generation);
    state.searching.set(searching);
    state.engine_retries.set(retries);
    handles
        .telemetry(state)
        .set(crate::app_core::engine::TelemetrySnapshot::from_label(
            "Search stopped.",
        ));
    state.board.status.set("Search stopped.".to_owned());
}

pub fn save_move_note(state: AppState, handles: &AppHandles) {
    let note = state.board.move_note.get_untracked();
    if learn_page_is(state, StudyTab::Studies)
        && let Some(id) = state.board.active_study_id.get_untracked()
    {
        let path = state.board.study_path.get_untracked();
        let of_chapter = change_chapter(state, handles, &id, |chapter| {
            if path.is_empty() {
                chapter.chapter_notes.clone_from(&note);
                Ok(())
            } else {
                chapter.tree.set_comment(&path, note.clone())
            }
        });
        if of_chapter {
            return;
        }
    }
    let Some(fen) = current_position_fen(state) else {
        state
            .board
            .status
            .set("Load a position before adding a note.".to_owned());
        return;
    };
    let done = if note.trim().is_empty() {
        "Note cleared."
    } else {
        "Note saved on this move."
    };
    handles.library(
        move |library| library.upsert_move_note(&fen, &note),
        move |result| {
            let text = result.err().unwrap_or_else(|| done.to_owned());
            state.board.status.set(text);
        },
    );
}

/// Shows the note on the position that the board came to.
fn sync_move_note(state: AppState, handles: &AppHandles) {
    let Some(fen) = current_position_fen(state) else {
        state.board.move_note.set(String::new());
        return;
    };
    let of = fen.clone();
    handles.library(
        move |library| library.load_move_note(&fen),
        move |note| {
            if current_position_fen(state).as_ref() == Some(&of) {
                let note = note.ok().flatten().unwrap_or_default();
                state.board.move_note.set(note);
            }
        },
    );
}

/// The position that the board shows.
fn current_position_fen(state: AppState) -> Option<String> {
    let shown = |game: &Option<GameState>| game.as_ref().map(|game| game.board.to_fen());
    state.board.game.with_untracked(shown).or_else(|| {
        let fen = state.board.initial_fen.get_untracked();
        let moves = state.board.move_log.get_untracked();
        let board = logic::board_at_ply(&fen, &moves, state.board.shown_ply());
        board.ok().map(|board| board.to_fen())
    })
}

/// Tells in Options which tables and networks are on this computer.
pub fn refresh_updater_status(state: AppState, handles: &AppHandles) {
    super::downloads::refresh_engines(state, handles);
    let (tables, networks) = (state.tables_download, state.networks_download);
    handles.ask("mujrim-installed", installed_downloads, move |found| {
        for (download, text) in [tables, networks].into_iter().zip(found) {
            if !download.running.get_untracked() {
                download.text.set(text);
            }
        }
    });
}

/// What is there of the tables and of the networks.
fn installed_downloads() -> [String; 2] {
    let folder = updater::syzygy::default_syzygy_path();
    let (wdl, dtz) = updater::syzygy::check_installed(&folder);
    let tables = match wdl + dtz {
        0 => "No tables are installed.".to_owned(),
        files => format!("{files} files in {}.", folder.display()),
    };
    let folder = updater::nnue::default_nnue_path();
    let installed = updater::nnue::check_installed(&folder)
        .iter()
        .filter(|(_, status)| *status != updater::nnue::NetStatus::Missing)
        .count();
    let networks = format!(
        "{installed} of {} networks in {}.",
        updater::nnue::NETWORKS.len(),
        folder.display()
    );
    [tables, networks]
}

/// Whether scores and lines of engines may be seen on this board. A person playing an engine does
/// not want its advice, unless they ask for it.
pub fn shows_engine_help(state: AppState) -> bool {
    // Nobody gets help on a server, and a game there can be reviewed when it is over.
    if remote::is_remote(state.board.screen) || remote::engines_rest(state) {
        return false;
    }
    if state.board.screen.is_for_practice() {
        // Neither does somebody who is solving a puzzle.
        return !practice::is_open(state)
            && !endings::is_open(state)
            && !coursebook::is_task_open(state);
    }
    if state.board.screen != Screen::Play
        || state
            .settings
            .with(|settings| settings.engine_help_in_games)
    {
        return true;
    }
    let person = [state.board.white_player, state.board.black_player]
        .iter()
        .any(|player| player.with(|player| *player == PlayerConfig::Human));
    let over = state
        .board
        .game
        .with(|game| game.as_ref().is_some_and(|game| game.game_over));
    !person || over
}

pub fn apply_play_thinking_overlays(state: AppState, handles: &AppHandles) {
    let state = state.on(Screen::Play);
    if !state.searching.get_untracked() {
        return;
    }
    let pv = handles.telemetry(state).with(|now| now.pv.clone());
    if pv.is_empty() || !shows_engine_help(state) {
        return;
    }
    show_thinking(state.board, &pv);
}

/// Draws the first moves of the line an engine thinks about.
pub fn show_thinking(board: BoardSession, pv: &[String]) {
    let Some(fen) = board
        .game
        .with_untracked(|game| game.as_ref().map(|game| game.board.to_fen()))
    else {
        return;
    };
    let arrows = mujrim_study::board_marks::arrows_from_uci_pv(
        &fen,
        pv,
        mujrim_study::board_marks::MarkColor::Green,
        mujrim_study::board_marks::ArrowRole::EngineBest,
        4,
        Some("PV"),
    )
    .unwrap_or_default();
    board.draw_engine_arrows(&arrows);
}

/// Reads everything that decides what the evaluation bar shows, for an effect that follows it.
pub fn track_eval_bar(state: AppState) {
    let state = state.on(state.screen.get());
    state.settings.track();
    state.board.game.track();
    state.board.editing.track();
    state.board.eval_bar_fen.track();
    state.board.review_ply.track();
    state.explore.running.track();
    shows_engine_help(state);
    state.shows(Feature::EvalBar);
    if state.board.screen == Screen::Tournaments {
        events::shows_grid(state);
        state.tournament_snapshot.track();
        state.focused_live_key.track();
    }
}

/// Scores the position on the board in front.
pub fn refresh_eval_bar(state: AppState, handles: &AppHandles) {
    let state = state.on(state.screen.get_untracked());
    if events::shows_grid(state) || state.board.editing.get_untracked() {
        return;
    }
    if !shows_engine_help(state) || !state.shows(Feature::EvalBar) {
        // Nobody sees the score, and the engine of the game needs the processor.
        return;
    }
    if state.board.screen == Screen::Analysis && state.explore.running.get_untracked() {
        // The bar shows what the analysis finds.
        return;
    }
    let fen = current_eval_fen(state);
    let engine_id = state
        .settings
        .with_untracked(|settings| settings.eval_bar_engine.clone());
    let asked_before = state
        .board
        .eval_bar_engine
        .with_untracked(|asked| *asked == engine_id);
    if fen.is_empty() || (asked_before && fen == state.board.eval_bar_fen.get_untracked()) {
        return;
    }
    state.board.eval_bar_engine.set(engine_id.clone());
    state.board.eval_bar_fen.set(fen.clone());
    // What is still looked for belongs to another position.
    let eval_generation = state.board.eval_bar_gen.get_untracked().saturating_add(1);
    state.board.eval_bar_gen.set(eval_generation);
    if state.board.screen == Screen::Review
        && let Some(score) = reviews::score_at(state, state.board.shown_ply())
    {
        state.board.eval_bar_cp.set(Some(score));
        return;
    }
    let path = state
        .installed
        .with_untracked(|installed| installed.path_of(&engine_id).map(Path::to_path_buf));
    let on_done = handles.ui_scope.create_sender(move |score: Option<i32>| {
        if state.board.eval_bar_gen.get_untracked() == eval_generation {
            state.board.eval_bar_cp.set(score);
        }
    });
    std::thread::Builder::new()
        .name("mujrim-eval-bar".to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            types::init();
            on_done(search_eval_bar_cp(&fen, path.as_deref()));
        })
        .ok();
}

fn current_eval_fen(state: AppState) -> String {
    if state.board.screen == Screen::Tournaments {
        let focused = state.focused_live_key.get_untracked();
        let live = state.tournament_snapshot.with_untracked(|snap| {
            let live = layout::select_live_game(&snap.live_games, focused.as_deref())?;
            logic::replay_study_game(&live.initial_fen, &live.moves).ok()
        });
        if let Some(game) = live {
            return game.board.to_fen();
        }
    }
    state.board.game.with_untracked(|game| {
        game.as_ref()
            .map(|game| game.board.to_fen())
            .unwrap_or_default()
    })
}

/// The score of `fen` for White. Engines give theirs for the side to move.
fn search_eval_bar_cp(fen: &str, path: Option<&Path>) -> Option<i32> {
    let mut board = types::Board::from_fen(fen).ok()?;
    if let Some(score) = live_analysis::final_score(&mut board) {
        return Some(score);
    }
    Some(for_white(board.side_to_move, search_score(fen, path)?))
}

fn for_white(side_to_move: types::Color, score: i32) -> i32 {
    match side_to_move {
        types::Color::White => score,
        types::Color::Black => -score,
    }
}

fn search_score(fen: &str, path: Option<&Path>) -> Option<i32> {
    let path = path
        .map(Path::to_owned)
        .or_else(crate::app_core::engine::discover_default_engine)?;
    let setup = uci_process::EngineSetup::small(path.to_str()?);
    let query = uci_process::MoveQuery {
        fen: fen.to_owned(),
        moves: Vec::new(),
        depth: 12,
        time: uci_process::Allowance::Move(Duration::from_millis(250)),
        ponder: false,
    };
    let found = uci_process::query_best_move(&setup, &query, |_| {}).ok()?;
    Some(found.score)
}

/// Reads `text` aloud. Without a voice the line under the board says so.
pub fn speak(state: AppState, text: &str) {
    if let Err(error) = crate::app_core::speech::say(text) {
        state.board.status.set(error);
    }
}

pub fn update_settings(state: AppState, patch: impl FnOnce(&mut AppSettings)) {
    let turned = state
        .settings
        .with_untracked(|settings| settings.auto_flip_black);
    state.settings.update(patch);
    state.persist_settings();
    let (premoves, turns) = state
        .settings
        .with_untracked(|settings| (settings.premoves_enabled, settings.auto_flip_black));
    let person = |color| player_is_human(state, color);
    // A board that somebody turned by hand stays as it is when other things are set.
    let black_below = (turns && !turned && person(Color::White) != person(Color::Black))
        .then(|| person(Color::Black));
    let changes = state.board.game.with_untracked(|game| {
        game.as_ref().is_some_and(|game| {
            (!premoves && !game.premove_queue.is_empty())
                || black_below.is_some_and(|flipped| flipped != game.flipped)
        })
    });
    if !changes {
        return;
    }
    state.board.game.update(|game| {
        let Some(game) = game.as_mut() else {
            return;
        };
        if !premoves {
            game.clear_premoves();
        }
        if let Some(flipped) = black_below {
            game.flipped = flipped;
        }
    });
}

/// Brings the list of engines up to date beside the window: they come and go on disk.
pub fn look_for_engines(state: AppState, handles: &AppHandles) {
    if state.looks_for_engines.get_untracked() {
        return;
    }
    let on_done = handles.ui_scope.create_sender(move |found: Installed| {
        state.looks_for_engines.set(false);
        if state.installed.with_untracked(|known| **known != found) {
            state.installed.set(Arc::new(found));
        }
    });
    let started = background::beside("mujrim-engines", move || on_done(Installed::find()));
    state.looks_for_engines.set(started);
}

pub fn select_mode(state: AppState, mode: GameMode) {
    state.selected_mode.set(mode);
    let (white, black) = state
        .installed
        .with_untracked(|installed| logic::players_for_detected_engines(mode, &installed.engines));
    state.next_player(true).set(white);
    state.next_player(false).set(black);
    state.coin_flip.set(CoinFlipState::Idle);
}

pub fn pick_external_engine(
    state: AppState,
    handles: &AppHandles,
    white: bool,
    protocol: ExternalEngineProtocol,
) {
    let on_done = handles
        .ui_scope
        .create_sender(move |path: Option<PathBuf>| {
            let Some(path) = path else {
                return;
            };
            let player = PlayerConfig::engine(path.to_string_lossy().into_owned(), protocol);
            state.next_player(white).set(player);
        });
    std::thread::spawn(move || {
        on_done(rfd::FileDialog::new().pick_file());
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::acclaim::Honour;
    use crate::floem_ui::harness::TestApp;
    use mujrim_study::annotation::MoveAnnotation;

    /// 1. e4 e5 2. Qh5 Nc6 3. Bc4 Nf6 4. Qxf7#, with the verdict `annotation` on every move.
    fn judged(app: &TestApp, annotation: MoveAnnotation) -> AppState {
        let state = app.state.on(Screen::Analysis);
        let moves = ["e2e4", "e7e5", "d1h5", "b8c6", "f1c4", "g8f6", "h5f7"];
        state.board.move_log.set(moves.map(str::to_owned).to_vec());
        let verdicts = vec![Some(annotation); moves.len()];
        state.board.move_annotations.set(verdicts);
        view_ply(state, &app.handles, 2);
        state
    }

    fn running(state: AppState) -> motion::MoveSlide {
        state.board.motions.with_untracked(|motions| {
            let mut slides = motions.iter().filter_map(|running| match running.motion {
                motion::Motion::Move(slide) if !running.past => Some(slide),
                _ => None,
            });
            slides.next_back().expect("a move on its way")
        })
    }

    #[test]
    fn a_sigma_move_leaps_when_a_game_is_stepped_through() {
        let app = TestApp::open();
        let state = judged(&app, MoveAnnotation::Sigma);
        view_ply(state, &app.handles, 3);
        assert_eq!(running(state).leaps, Some(Honour::Sigma));
        assert_eq!(step_sound(&running(state)), SfxKind::Leap);
        // Going back is an ordinary move.
        view_ply(state, &app.handles, 2);
        assert!(running(state).undone && running(state).leaps.is_none());

        let ordinary = judged(&app, MoveAnnotation::Alpha);
        view_ply(ordinary, &app.handles, 3);
        assert_eq!(running(ordinary).leaps, None);
        assert_eq!(step_sound(&running(ordinary)), SfxKind::Move);
    }

    #[test]
    fn celebrations_can_be_switched_off() {
        let app = TestApp::open();
        let state = judged(&app, MoveAnnotation::Omega);
        state.settings.update(|settings| settings.celebrate = false);
        view_ply(state, &app.handles, 3);
        assert_eq!(running(state).leaps, None);
        assert_eq!(state.honour_of(MoveAnnotation::Omega), Honour::Badge);
    }

    #[test]
    fn the_last_move_of_a_game_has_its_verdict_too() {
        let app = TestApp::open();
        let state = judged(&app, MoveAnnotation::Omega);
        view_ply(state, &app.handles, 6);
        view_ply(state, &app.handles, 7);
        let (square, verdict) = state.board.verdict().expect("a verdict");
        assert_eq!((square, verdict), (Square::F7, MoveAnnotation::Omega));
        let slide = running(state);
        assert!(slide.mate && slide.leaps == Some(Honour::Omega));
        let [falls, crowned] = slide.mate_beats(state.manner());
        assert!(falls < crowned && crowned < slide.lasts(state.manner()));
    }

    #[test]
    fn a_mated_king_loses_the_eval_bar() {
        types::init();
        let white_mated = "rnb1kbnr/pppp1ppp/4p3/8/6Pq/5P2/PPPPP2P/RNBQKBNR w KQkq - 1 3";
        let black_mated = "R5k1/5ppp/8/8/8/8/8/6K1 b - - 0 1";
        assert_eq!(
            search_eval_bar_cp(white_mated, None),
            Some(-crate::app_core::score::MATE)
        );
        assert_eq!(
            search_eval_bar_cp(black_mated, None),
            Some(crate::app_core::score::MATE)
        );
    }

    #[test]
    fn the_eval_bar_takes_whites_side() {
        assert_eq!(for_white(types::Color::White, 80), 80);
        assert_eq!(for_white(types::Color::Black, 80), -80);
    }

    #[test]
    fn editor_requires_both_kings() {
        types::init();
        let missing = types::Board::from_fen("8/8/8/8/8/8/8/4K3 w - - 0 1").expect("fen");
        assert!(!logic::has_both_kings(&missing));
        let ok = types::Board::from_fen("4k3/8/8/8/8/8/8/4K3 w - - 0 1").expect("fen");
        assert!(logic::has_both_kings(&ok));
    }

    fn two_people(moves: &[&str]) -> (TestApp, AppState) {
        let mut app = TestApp::open();
        for white in [true, false] {
            app.state.next_player(white).set(PlayerConfig::Human);
        }
        app.start_unchecked();
        for uci in moves {
            app.play(uci);
        }
        let state = app.state.on(Screen::Play);
        (app, state)
    }

    fn back(app: &mut TestApp) {
        app.press(
            floem::ui_events::keyboard::NamedKey::ArrowLeft,
            floem::ui_events::keyboard::Code::ArrowLeft,
        );
    }

    #[test]
    fn what_is_set_up_for_the_next_game_leaves_this_one_alone() {
        let mut app = TestApp::open();
        app.start_unchecked();
        app.play("e2e4");
        let state = app.state.on(Screen::Play);
        let black = state.board.black_player.get_untracked();
        assert_ne!(black, PlayerConfig::Human);
        app.click("New game");
        select_mode(state, GameMode::HumanVsHuman);
        assert_eq!(
            state.next_player(false).get_untracked(),
            PlayerConfig::Human
        );
        assert_eq!(state.board.black_player.get_untracked(), black);
        save_game_now(state);
        background::finish();
        let saved = ActiveGameCheckpoint::load().expect("a saved game");
        assert_eq!(saved.parsed_black(), black);
    }

    #[test]
    fn a_game_that_cannot_be_read_stays_until_it_is_discarded() {
        let broken = ActiveGameCheckpoint {
            moves: vec!["e2e5".to_owned()],
            ..ActiveGameCheckpoint::default()
        };
        broken.save();
        let app = TestApp::open();
        let state = app.state.on(Screen::Play);
        assert!(state.game_resume_prompt.with_untracked(Option::is_some));
        resume_paused_game(state, &app.handles);
        let status = state.board.status.get_untracked();
        assert!(status.starts_with("The interrupted game cannot go on"));
        assert!(state.game_resume_prompt.with_untracked(Option::is_some));
        background::finish();
        assert_eq!(ActiveGameCheckpoint::load(), Some(broken));
    }

    #[test]
    fn a_game_given_up_takes_the_waiting_promotion_along() {
        let (mut app, state) = two_people(&[]);
        let start = "7k/P7/8/8/8/8/8/K7 w - - 0 1".to_owned();
        state.board.show_line(start, Vec::new(), 0).expect("a game");
        for square in ["a7", "a8"] {
            app.click_at(app.square(square));
        }
        let asks = || {
            let game = state.board.game.get_untracked();
            game.is_some_and(|game| game.promoting.is_some())
        };
        assert!(asks());
        resign(state, &app.handles);
        assert!(!asks());
        // A late answer changes nothing.
        state.board.game.update(|game| {
            let game = game.as_mut().expect("a game");
            game.promoting = Some((Square::A7, Square::A8));
        });
        promote(state, &app.handles, Some(Piece::Queen));
        assert!(!asks() && state.board.move_log.with_untracked(Vec::is_empty));
    }

    #[test]
    fn who_resigns_is_to_move_at_the_end_and_not_on_the_board() {
        let (mut app, state) = two_people(&["e2e4"]);
        back(&mut app);
        assert!(state.board.review_ply.get_untracked().is_some());
        resign(state, &app.handles);
        assert_eq!(state.board.status.get_untracked(), "Black resigned.");
    }

    #[test]
    fn a_running_game_is_written_once_in_a_while_and_a_finished_one_at_once() {
        let (mut app, _) = two_people(&["e2e4"]);
        let saved = || {
            background::finish();
            ActiveGameCheckpoint::load().map_or(0, |saved| saved.moves.len())
        };
        assert_eq!(saved(), 0);
        app.play("e7e5");
        app.window.advance_clock(GAME_PAUSE);
        assert_eq!(saved(), 2);
        app.play("g1f3");
        assert_eq!(saved(), 2);
        drop(app);
        assert_eq!(saved(), 3, "closing the window writes the rest");
    }

    #[test]
    fn a_game_thrown_away_is_not_written_later() {
        let (mut app, state) = two_people(&["e2e4"]);
        discard_paused_game(state);
        app.window.advance_clock(GAME_PAUSE);
        background::finish();
        assert_eq!(ActiveGameCheckpoint::load(), None);
    }

    #[test]
    fn settings_are_written_once_and_only_when_they_changed() {
        let mut app = TestApp::open();
        let before = app.saved_settings();
        let path = AppSettings::config_path();
        let written = || {
            let file = std::fs::metadata(&path).expect("the settings");
            file.modified().expect("a time")
        };
        let first = written();
        for name in ["Sa", "Sam"] {
            update_settings(app.state, |settings| settings.player_name = name.to_owned());
        }
        background::finish();
        assert_eq!(AppSettings::load().player_name, before.player_name);
        app.window.advance_clock(Duration::from_secs(1));
        background::finish();
        assert_eq!(AppSettings::load().player_name, "Sam");
        let second = written();
        assert!(second > first);
        update_settings(app.state, |_| ());
        app.saved_settings();
        assert_eq!(written(), second);
    }

    #[test]
    fn a_board_without_kings_can_be_stepped_through() {
        let app = TestApp::open();
        let state = app.state.on(Screen::Analysis);
        let empty = "8/8/8/8/8/8/8/8 w - - 0 1";
        state.board.initial_fen.set(empty.to_owned());
        state.board.move_log.set(Vec::new());
        view_ply(state, &app.handles, 0);
        let over = state
            .board
            .game
            .with_untracked(|game| game.as_ref().is_some_and(|game| game.game_over));
        assert!(!over);
    }

    #[test]
    fn a_new_study_takes_every_move() {
        let mut app = TestApp::open();
        app.click("Learn");
        app.click("Studies");
        let state = app.state.on(Screen::Learn);
        let line = || active_chapter(state).expect("a chapter").tree.mainline();
        let play = |app: &TestApp, uci: &str| {
            state.board.append(uci.to_owned());
            record_study_move(state, &app.handles, uci);
        };
        state.study_title.set("First".to_owned());
        create_study(state, &app.handles);
        app.settle();
        play(&app, "e2e4");
        play(&app, "e7e5");
        assert_eq!(line(), ["e2e4", "e7e5"]);
        state.study_title.set("Second".to_owned());
        create_study(state, &app.handles);
        app.settle();
        assert_eq!(state.board.shown_ply(), 0, "its board is empty");
        play(&app, "d2d4");
        assert_eq!(line(), ["d2d4"]);

        state.board.active_study_id.set(None);
        state.study_title.set("Third".to_owned());
        save_chapter_from_board(state, &app.handles);
        app.settle();
        assert_eq!(line(), ["d2d4"], "what stood on the board");
        play(&app, "d7d5");
        assert_eq!(line(), ["d2d4", "d7d5"]);
    }

    #[test]
    fn a_chapter_with_notes_is_replaced_only_after_a_question() {
        let mut app = TestApp::open();
        app.click("Learn");
        app.click("Studies");
        let state = app.state.on(Screen::Learn);
        state.study_title.set("Mine".to_owned());
        create_study(state, &app.handles);
        app.settle();
        add_study_chapter(state, &app.handles);
        app.settle();
        let tree = || active_chapter(state).expect("a chapter").tree;
        let bare = MoveTree::from_mainline(mujrim_study::opening::START_FEN, &["e2e4".to_owned()])
            .expect("a move");
        let mut noted = bare.clone();
        noted.children[0].comment = "Best by test.".to_owned();
        assert!(has_notes(&noted) && !has_notes(&bare));
        let study = state.board.active_study_id.get_untracked().expect("open");
        assert!(change_chapter(state, &app.handles, &study, |chapter| {
            chapter.tree = noted.clone();
            Ok(())
        }));
        app.settle();
        ask_to_replace_chapter(state, &app.handles);
        app.settle();
        assert_eq!(tree(), noted);
        app.click("Keep it");
        assert_eq!(tree(), noted);
        ask_to_replace_chapter(state, &app.handles);
        app.settle();
        app.click("Replace them");
        assert_ne!(tree(), noted);
    }

    #[test]
    fn a_line_begun_while_another_is_saved_does_not_replace_it() {
        let mut app = TestApp::open();
        app.click("Repertoire");
        app.click("My lines");
        let state = app.state.on(Screen::Repertoire);
        for (name, uci) in [("First", "e2e4"), ("Second", "d2d4")] {
            new_preparation(state, &app.handles);
            state.line_name.set(name.to_owned());
            state.board.append(uci.to_owned());
            save_preparation(state, &app.handles);
        }
        new_preparation(state, &app.handles);
        for _ in 0..3 {
            app.settle();
        }
        assert!(state.line_open.with_untracked(Option::is_none));
        assert_eq!(state.saved_lines.with_untracked(Vec::len), 2);
    }

    #[test]
    fn a_reviewed_score_is_not_replaced_by_an_older_search() {
        let app = TestApp::open();
        app.state.screen.set(Screen::Review);
        let state = app.state.on(Screen::Review);
        let moves = vec!["e2e4".to_owned()];
        let start = mujrim_study::opening::START_FEN.to_owned();
        state.board.show_line(start, moves, 1).expect("a game");
        let review = crate::app_core::review::GameReview {
            engine: "x".to_owned(),
            evaluations: vec![crate::app_core::review::Evaluation::default(); 2],
        };
        state.reviews.review.set(review);
        state.board.eval_bar_fen.set(String::new());
        let older = state.board.eval_bar_gen.get_untracked();
        refresh_eval_bar(state, &app.handles);
        assert_eq!(state.board.eval_bar_cp.get_untracked(), Some(0));
        assert!(state.board.eval_bar_gen.get_untracked() > older);
    }

    #[test]
    fn arrows_that_are_there_are_not_drawn_again() {
        let (_app, state) = two_people(&[]);
        let drawn = floem::reactive::RwSignal::new(0);
        Effect::new(move |_| {
            state.board.game.track();
            drawn.update(|count| *count += 1);
        });
        let pv = ["e2e4", "e7e5"].map(str::to_owned);
        let before = drawn.get_untracked();
        show_thinking(state.board, &pv);
        let once = drawn.get_untracked();
        assert!(once > before);
        show_thinking(state.board, &pv);
        assert_eq!(drawn.get_untracked(), once);
    }
}
