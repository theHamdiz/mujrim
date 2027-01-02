//! Starts, follows, stores and reopens engine events.

use std::path::PathBuf;
use std::sync::PoisonError;
use std::time::Duration;

use floem::prelude::{SignalGet, SignalUpdate, SignalWith, Timer};
use mujrim_study::game_export::GameRecord;
use mujrim_study::tournament_store::StoredTournament;

use crate::app_core::audio::SfxKind;
use crate::app_core::background;
use crate::app_core::engine::QuickTournamentEngine;
use crate::app_core::events;
use crate::app_core::layout;
use crate::app_core::logic;
use crate::app_core::settings::Screen;
use crate::app_core::tournament_arena;
use crate::app_core::tournament_live::{
    self, EventPhase, LiveGameBoard, LiveTournamentHandle, LiveTournamentSnapshot, PlayedGame,
};
use crate::app_core::tournament_results;
use crate::app_core::tournament_resume::ActiveTournamentCheckpoint;
use crate::app_core::tournament_setup::{SavedSetup, TournamentSetup};
use crate::app_core::uci_process;

use super::actions::{self, apply_engine_move, play_move_sfx};
use super::music;
use super::session::GameInfo;
use super::state::{AppHandles, AppState};

fn roster(state: AppState) -> Vec<QuickTournamentEngine> {
    state
        .installed
        .with_untracked(|installed| installed.engines.clone())
}

/// Whether the event shows all its boards at once instead of one game.
pub fn shows_grid(state: AppState) -> bool {
    if state.board.screen != Screen::Tournaments
        || state.selected_tournament_game_id.get().is_some()
    {
        return false;
    }
    let boards = state.event_rules.with(|rules| rules.concurrency);
    let focused = state.focused_live_key.get();
    state.tournament_snapshot.with(|snap| {
        snap.phase().is_live()
            && layout::is_arena_mode(boards, &snap.live_games)
            && !focused.is_some_and(|key| snap.live_games.iter().any(|game| game.game_key == key))
    })
}

/// Shows the event screen: the event that is open, one that can go on, or the setup.
pub fn open_screen(state: AppState, handles: &AppHandles) {
    let state = state.open(Screen::Tournaments);
    state.event_news.set(false);
    refresh_history(state, handles, |_| ());
    if state
        .tournament_snapshot
        .with_untracked(|snap| snap.phase())
        == EventPhase::None
        && !offer_interrupted(state)
    {
        open_setup(state, handles);
    }
}

/// Shows the event that was left before its end, if there is one.
pub fn offer_interrupted(state: AppState) -> bool {
    let history = state.tournament_history.get_untracked();
    let resumable = |event: &&StoredTournament| {
        event.status.is_resumable() && event.games.len() < logic::planned_tournament_games(event)
    };
    let last = state.left_event.get_untracked();
    let event = history
        .iter()
        .filter(|event| last.as_ref() == Some(&event.id))
        .chain(&history)
        .find(resumable);
    let Some(event) = event else {
        return false;
    };
    show_event(state, event.clone());
    true
}

/// Opens the setup of a new event. The event on the screen stays as it is.
pub fn open_setup(state: AppState, handles: &AppHandles) {
    let engines = roster(state);
    let installed = |path: &PathBuf| {
        engines
            .iter()
            .any(|engine| logic::engine_is_selected(std::slice::from_ref(path), &engine.path))
    };
    state.tournament_setup.update(|setup| {
        setup.completed_pairings.clear();
        setup.selected_engine_paths.retain(installed);
        if setup.selected_engine_paths.is_empty() {
            setup.selected_engine_paths = logic::default_tournament_engine_paths(&engines);
        }
        setup.sanitize_for_gui();
    });
    state.tournament_status.set(String::new());
    state.event_setup.set(true);
    super::engine_checks::check_all(state, handles, engines);
}

/// A new event for the best engines of the one on the screen, with the same settings.
pub fn set_up_follow_up(state: AppState, handles: &AppHandles, size: usize) {
    let names = state
        .tournament_snapshot
        .with_untracked(|snap| tournament_results::follow_up_names(&snap.standings, size));
    let known = roster(state);
    let mut setup = state.event_rules.get_untracked();
    let paths = names
        .iter()
        .filter_map(|name| logic::engine_path_for_name(name, &setup.selected_engine_paths, &known))
        .collect::<Vec<_>>();
    if paths.len() < names.len() {
        state.tournament_status.set(
            "Some of these engines are no longer installed. Choose the field in the setup."
                .to_owned(),
        );
        return;
    }
    let name = tournament_results::follow_up_event_name(&setup.event, size);
    tournament_results::apply_field(&mut setup, name.clone(), paths);
    state.tournament_event.set(name);
    state.tournament_site.set(setup.site.clone());
    state.tournament_setup.set(setup);
    open_setup(state, handles);
}

/// Starts the event that is set up.
pub fn start(state: AppState, handles: &AppHandles) {
    let mut setup = state.tournament_setup.get_untracked();
    let name = state.tournament_event.get_untracked().trim().to_owned();
    setup.event = if name.is_empty() {
        TournamentSetup::default().event
    } else {
        name
    };
    setup.site = state.tournament_site.get_untracked().trim().to_owned();
    setup.completed_pairings.clear();
    setup.sanitize_for_gui();
    let taken = |id: &str| {
        state
            .tournament_history
            .with_untracked(|events| events.iter().any(|event| event.id == id))
    };
    play(state, handles, events::new_id(taken), setup, None);
}

/// Goes on with the event on the screen. Its finished games stay.
pub fn resume_interrupted(state: AppState, handles: &AppHandles) {
    let gone = "This event is no longer in the library. Start a new one.";
    let Some(id) = state.current_tournament_id.get_untracked() else {
        state.tournament_status.set(gone.to_owned());
        return;
    };
    load_event(state, handles, id, move |handles, stored| match stored {
        Some(stored) => go_on_with(state, handles, stored),
        None => state.tournament_status.set(gone.to_owned()),
    });
}

fn go_on_with(state: AppState, handles: &AppHandles, mut stored: StoredTournament) {
    let setup = match events::to_go_on(&mut stored, &roster(state)) {
        Ok(setup) => setup,
        Err(missing) => {
            state.tournament_status.set(missing);
            return;
        }
    };
    play(state, handles, stored.id.clone(), setup, Some(stored));
}

fn play(
    state: AppState,
    handles: &AppHandles,
    id: String,
    setup: TournamentSetup,
    resumed: Option<StoredTournament>,
) {
    let state = state.on(Screen::Tournaments);
    if state
        .tournament_snapshot
        .with_untracked(|snap| snap.running)
    {
        state
            .tournament_status
            .set("An event is running. Stop it before starting another one.".to_owned());
        return;
    }
    if game_needs_engines(state) {
        return;
    }
    let engines = match events::field(&setup, &roster(state)) {
        Ok(engines) => engines,
        Err(missing) => {
            state.tournament_status.set(missing);
            return;
        }
    };
    if state.event_waits.get_untracked() {
        return;
    }
    state.event_waits.set(true);
    state
        .tournament_status
        .set("Checking the engines. The event starts by itself.".to_owned());
    let field = engines
        .iter()
        .map(|engine| (engine.name.clone(), engine.path.clone()))
        .collect::<Vec<_>>();
    let (hash_mb, threads) = (setup.hash_mb as usize, setup.engine_threads as usize);
    let check = move || events::unfit(&field, hash_mb, threads);
    let handles_after = handles.clone();
    let started = handles.ask("mujrim-event-check", check, move |problem| {
        state.event_waits.set(false);
        match problem {
            Some(problem) => state.tournament_status.set(problem),
            None => begin(state, &handles_after, id, setup, engines, resumed),
        }
    });
    if !started {
        state.event_waits.set(false);
    }
}

/// Starts an event whose engines have shown that they can play it.
fn begin(
    state: AppState,
    handles: &AppHandles,
    id: String,
    setup: TournamentSetup,
    engines: Vec<QuickTournamentEngine>,
    resumed: Option<StoredTournament>,
) {
    if game_needs_engines(state) {
        return;
    }
    uci_process::cancel_all_pondering();
    uci_process::shutdown_external_engines();

    let handle = events::prepare(&setup, &engines, resumed.as_ref());
    let snap = handle.clone_snapshot();
    show(state, &id, &setup, &snap);
    // Several boards need the room. The results come back when the event is over.
    let phone = layout::is_pocket(state.window_size.get_untracked().width);
    state.dock_open.set(setup.concurrency <= 1 && !phone);
    state.announced_played_games.set(snap.played_games.len());
    let _ = state
        .board
        .show_line(mujrim_study::opening::START_FEN.to_owned(), Vec::new(), 0);
    state.screen.set(Screen::Tournaments);
    store(state, handles, &snap);
    *handles.tournament.borrow_mut() = Some(handle.clone());
    let folder = logic::tournament_checkpoint_dir(setup.format, &id);
    let worker = std::thread::Builder::new()
        .name("mujrim-tournament-ui".to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn({
            let handle = handle.clone();
            move || {
                let plays = handle.clone();
                background::in_any_case(
                    || {
                        logic::run_quick_tournament(engines, setup, plays, folder);
                    },
                    || {
                        break_off(
                            &handle,
                            "The event broke off. It can be resumed.".to_owned(),
                        )
                    },
                );
            }
        });
    if let Err(error) = worker {
        break_off(
            &handle,
            format!("The event could not start: {error}. Try again."),
        );
    }
    follow(state, handles.clone());
}

/// Nobody plays the event any more.
fn break_off(handle: &LiveTournamentHandle, why: String) {
    let mut snap = handle
        .snapshot
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    snap.running = false;
    snap.paused = true;
    snap.status_line = why;
}

/// Says so when an engine thinks in the game on Play, which an event would cut short.
fn game_needs_engines(state: AppState) -> bool {
    let thinks = state.searching.get_untracked();
    if thinks {
        state.tournament_status.set(
            "An engine is thinking in the game on Play. Wait for its move or stop it, then start \
             the event."
                .to_owned(),
        );
    }
    thinks
}

/// Puts an event on the screen in place of the one before.
fn show(state: AppState, id: &str, rules: &TournamentSetup, snap: &LiveTournamentSnapshot) {
    state.current_tournament_id.set(Some(id.to_owned()));
    state.event_rules.set(rules.clone());
    state.selected_tournament_game_id.set(None);
    state.focused_live_key.set(None);
    state.event_pair.set(None);
    state.tournament_ui_fingerprint.set(0);
    state.tournament_heavy_fingerprint.set(0);
    state.arena_slots.set(Vec::new());
    state.board.eval_bar_fen.set(String::new());
    state.tournament_status.set(snap.status_line.clone());
    state.tournament_snapshot.set(snap.clone());
    refresh_arena_slots(state, snap);
    state.event_setup.set(false);
}

fn follow(state: AppState, handles: AppHandles) {
    Timer::after(Duration::from_millis(250), move || {
        if follow_once(state, &handles) {
            follow(state, handles);
        }
    });
}

/// Brings the screen up to date with the running event. False once it is over.
fn follow_once(state: AppState, handles: &AppHandles) -> bool {
    let Some(handle) = handles.tournament.borrow().clone() else {
        return false;
    };
    // The games wait for the lock, so what is new is copied and then shown.
    let (snap, boards, results) = {
        let snap = match handle.snapshot.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let boards = tournament_live::arena_fingerprint(&snap);
        let results = tournament_live::heavy_fingerprint(&snap);
        if boards == state.tournament_ui_fingerprint.get_untracked()
            && results == state.tournament_heavy_fingerprint.get_untracked()
            && snap.running
        {
            return true;
        }
        (snap.clone(), boards, results)
    };
    if boards != state.tournament_ui_fingerprint.get_untracked() {
        state.tournament_ui_fingerprint.set(boards);
        refresh_arena_slots(state, &snap);
        state.tournament_status.set(snap.status_line.clone());
        state
            .tournament_snapshot
            .update(|shown| shown.copy_arena_from(&snap));
        if !shows_grid(state) {
            sync_board(state, handles, &snap);
        }
    }
    if results != state.tournament_heavy_fingerprint.get_untracked() {
        state.tournament_heavy_fingerprint.set(results);
        state.tournament_snapshot.set(snap.clone());
        store(state, handles, &snap);
        announce(state, handles, &snap);
    }
    if !snap.running {
        *handles.tournament.borrow_mut() = None;
        state.dock_open.set(true);
    }
    snap.running
}

fn refresh_arena_slots(state: AppState, snap: &LiveTournamentSnapshot) {
    let boards = state.event_rules.with_untracked(|rules| rules.concurrency);
    let next = tournament_arena::stable_arena_slots(
        &snap.live_games,
        boards.max(1) as usize,
        &state.arena_slots.get_untracked(),
    );
    state.arena_slots.set(next);
}

/// Shows the chosen game of the event on its board, or else a live one.
pub fn sync_board(state: AppState, handles: &AppHandles, snap: &LiveTournamentSnapshot) {
    if let Some(id) = state.selected_tournament_game_id.get_untracked()
        && let Some(played) = snap.game(id)
        && show_played_game(state, played)
    {
        return;
    }
    let focused = state.focused_live_key.get_untracked();
    let Some(live) = layout::select_live_game(&snap.live_games, focused.as_deref()) else {
        if !snap.running
            && let Some(played) = snap.played_games.last()
        {
            show_played_game(state, played);
        }
        return;
    };
    let stepped_back = state.board.review_ply.get_untracked().is_some();
    let previous = state.board.move_log.get_untracked();
    let another_start = state.board.initial_fen.get_untracked() != live.initial_fen;
    if let Some(uci) = logic::next_incremental_uci(&previous, &live.moves)
        && !another_start
    {
        if stepped_back {
            // Someone is looking at an earlier move. The line grows behind their back.
            state.board.move_log.update(|moves| moves.push(uci));
            state
                .board
                .move_annotations
                .update(|items| items.push(None));
        } else {
            play_live_move(state, handles, &uci);
        }
    } else if previous != live.moves || another_start {
        let scores = state.board.analysis_scores.get_untracked();
        let same_game = !another_start && live.moves.starts_with(&previous);
        let end = live.moves.len();
        if state
            .board
            .show_line(live.initial_fen.clone(), live.moves.clone(), end)
            .is_ok()
            && same_game
        {
            state.board.analysis_scores.set(scores);
        }
    }
    let info = GameInfo {
        white: live.white.clone(),
        black: live.black.clone(),
        event: state
            .event_rules
            .with_untracked(|rules| rules.event.clone()),
        ..GameInfo::default()
    };
    if state
        .board
        .info
        .with_untracked(|shown| shown.as_ref() != Some(&info))
    {
        state.board.info.set(Some(info));
    }
    if state.board.review_ply.get_untracked().is_none() {
        show_thinking(state, handles, live);
    }
    let mut scores = state.board.analysis_scores.get_untracked();
    layout::extend_histogram(&mut scores, live.moves.len(), live.score_cp);
    state.board.analysis_scores.set(scores);
}

/// Puts a finished game of the event on its board, unless it is there already.
fn show_played_game(state: AppState, played: &PlayedGame) -> bool {
    let shown = state.board.game.with_untracked(Option::is_some)
        && state
            .board
            .move_log
            .with_untracked(|moves| *moves == played.moves)
        && state
            .board
            .initial_fen
            .with_untracked(|fen| *fen == played.initial_fen);
    let info = GameInfo {
        white: played.white.clone(),
        black: played.black.clone(),
        event: state
            .event_rules
            .with_untracked(|rules| rules.event.clone()),
        result: played.result_label().to_owned(),
        ..GameInfo::default()
    };
    let shown = shown
        || state
            .board
            .show_line(
                played.initial_fen.clone(),
                played.moves.clone(),
                played.moves.len(),
            )
            .is_ok();
    if shown {
        state.board.info.set(Some(info));
    }
    shown
}

/// Opens a finished game of the event.
pub fn choose_game(state: AppState, id: usize) {
    let shown = state.tournament_snapshot.with_untracked(|snap| {
        snap.game(id)
            .is_some_and(|played| show_played_game(state, played))
    });
    if shown {
        state.focused_live_key.set(None);
        state.selected_tournament_game_id.set(Some(id));
    } else {
        state
            .tournament_status
            .set("The moves of this game could not be read.".to_owned());
    }
}

/// Opens one of the running games.
pub fn watch_game(state: AppState, handles: &AppHandles, game_key: String) {
    state.selected_tournament_game_id.set(None);
    state.focused_live_key.set(Some(game_key));
    let snap = state.tournament_snapshot.get_untracked();
    sync_board(state, handles, &snap);
}

/// Leaves a single game for what the event is doing now.
pub fn back_to_live(state: AppState, handles: &AppHandles) {
    state.selected_tournament_game_id.set(None);
    state.focused_live_key.set(None);
    if !shows_grid(state) {
        let snap = state.tournament_snapshot.get_untracked();
        sync_board(state, handles, &snap);
    }
}

fn play_live_move(state: AppState, handles: &AppHandles, uci: &str) {
    let found = state.board.game.with_untracked(|game| {
        let mut board = game.as_ref()?.board.clone();
        let mv = board
            .generate_legal_moves()
            .into_iter()
            .copied()
            .find(|candidate| candidate.to_uci() == uci)?;
        let captured = logic::takes(&board, mv);
        board.make_move(mv);
        let check = board.is_in_check(board.side_to_move);
        Some((mv, captured, check, logic::is_won(&board)))
    });
    let Some((mv, captured, check, mate)) = found else {
        return;
    };
    if state.is_shown() {
        if mate {
            music::play_sound(state, handles, SfxKind::Checkmate);
        } else {
            play_move_sfx(state, handles, mv, captured, check);
        }
    }
    apply_engine_move(state, handles, mv, None);
}

fn show_thinking(state: AppState, handles: &AppHandles, live: &LiveGameBoard) {
    let line = live
        .multipv_lines
        .first()
        .map(|line| &line.pv)
        .filter(|pv| !pv.is_empty())
        .unwrap_or(&live.pv);
    actions::show_thinking(state.board, line);
    let found = crate::app_core::engine::TelemetrySnapshot {
        depth: live.depth,
        score_cp: live.score_cp,
        nodes: live.nodes,
        pv: live.pv.clone(),
        multipv_lines: live
            .multipv_lines
            .iter()
            .map(|line| (line.multipv, line.score_cp, line.pv.clone()))
            .collect(),
        label: format!("{} vs {}", live.white, live.black),
        ..Default::default()
    };
    let telemetry = handles.telemetry(state);
    if telemetry.with_untracked(|now| *now != found) {
        telemetry.set(found);
    }
}

pub fn pause(state: AppState, handles: &AppHandles) {
    control(state, handles, LiveTournamentHandle::request_pause);
}

pub fn go_on(state: AppState, handles: &AppHandles) {
    control(state, handles, LiveTournamentHandle::request_resume);
}

/// Ends the event. Its finished games stay.
pub fn stop(state: AppState, handles: &AppHandles) {
    control(state, handles, LiveTournamentHandle::request_cancel);
}

/// Gives up one running game. The others play on.
pub fn stop_game(state: AppState, handles: &AppHandles, game_key: &str) {
    control(state, handles, |handle| {
        if !handle.stop_game(game_key)
            && let Ok(mut snap) = handle.snapshot.lock()
        {
            snap.status_line = "That game had already ended.".to_owned();
        }
    });
}

fn control(state: AppState, handles: &AppHandles, apply: impl FnOnce(&LiveTournamentHandle)) {
    let Some(handle) = handles.tournament.borrow().clone() else {
        return;
    };
    apply(&handle);
    let snap = handle.clone_snapshot();
    state.tournament_status.set(snap.status_line.clone());
    refresh_arena_slots(state, &snap);
    store(state, handles, &snap);
    state.tournament_snapshot.set(snap);
}

/// The game to give up when only one is on the screen.
pub fn watched_game(state: AppState) -> Option<String> {
    if state.selected_tournament_game_id.get().is_some() || shows_grid(state) {
        return None;
    }
    let focused = state.focused_live_key.get();
    state.tournament_snapshot.with(|snap| {
        layout::select_live_game(&snap.live_games, focused.as_deref())
            .filter(|_| snap.running && !snap.stopping)
            .map(|game| game.game_key.clone())
    })
}

/// Writes the running event down and leaves it, because the window is closing.
pub fn leave(state: AppState, handles: &AppHandles) {
    // Nothing follows the event from here on, so it stays stored as one to go on with.
    let Some(handle) = handles.tournament.borrow_mut().take() else {
        return;
    };
    handle.request_pause();
    let snap = handle.clone_snapshot();
    if snap.running {
        store(state, handles, &snap);
    }
    // The engines are about to be closed, and that is not a forfeit.
    handle
        .cancel
        .store(true, std::sync::atomic::Ordering::Release);
}

/// Keeps the event in the library, and remembers it as the one to go on with after a crash.
fn store(state: AppState, handles: &AppHandles, snap: &LiveTournamentSnapshot) {
    let Some(id) = state.current_tournament_id.get_untracked() else {
        return;
    };
    let rules = state.event_rules.get_untracked();
    let snap = snap.clone();
    let on_done = handles.ui_scope.create_sender(move |saved| match saved {
        Ok(Some(event)) => note_in_history(state, event),
        Ok(None) => {}
        Err(error) => state
            .tournament_status
            .set(format!("The event could not be saved: {error}")),
    });
    background::with_library(move |library| {
        on_done(events::store(library, &id, &rules, &snap));
    });
}

/// Brings one line of the list of events up to date.
fn note_in_history(state: AppState, mut event: StoredTournament) {
    state.tournament_history.update(|events| {
        match events.iter_mut().find(|known| known.id == event.id) {
            Some(known) => {
                event.setup = event.setup.take().or_else(|| known.setup.take());
                *known = event;
            }
            None => events.insert(0, event),
        }
    });
}

fn announce(state: AppState, handles: &AppHandles, snap: &LiveTournamentSnapshot) {
    let heard = state.announced_played_games.get_untracked();
    for game in snap.played_games.iter().skip(heard) {
        if state.is_shown()
            && let Ok(board) = logic::replay_study_game(&game.initial_fen, &game.moves)
            && let Some(kind) = crate::app_core::audio::game_end_sfx(&board.board, game.white_score)
            && kind != SfxKind::Checkmate
        {
            music::play_sound(state, handles, kind);
        }
    }
    state.announced_played_games.set(snap.played_games.len());
    if !snap.running {
        if snap.finished {
            music::play_sound(state, handles, SfxKind::TournamentOver);
        }
        state.event_news.set(!state.is_shown());
    }
}

pub fn delete_event(state: AppState, handles: &AppHandles, id: &str) {
    let shown = state.current_tournament_id.get_untracked().as_deref() == Some(id);
    if shown
        && state
            .tournament_snapshot
            .with_untracked(|snap| snap.running)
    {
        state
            .tournament_status
            .set("This event is running. Stop it before deleting it.".to_owned());
        return;
    }
    let Some(event) = state
        .tournament_history
        .with_untracked(|events| events.iter().find(|event| event.id == id).cloned())
    else {
        return;
    };
    let event_format = event.format;
    let folder = logic::tournament_checkpoint_dir(event_format, id);
    let on_done = {
        let (handles, id) = (handles.clone(), id.to_owned());
        handles
            .clone()
            .ui_scope
            .create_sender(move |deleted: Result<Option<String>, String>| {
                let left = match deleted {
                    Ok(left) => left,
                    Err(error) => {
                        state
                            .tournament_status
                            .set(format!("The event could not be deleted: {error}"));
                        return;
                    }
                };
                state
                    .tournament_history
                    .update(|events| events.retain(|known| known.id != id));
                if state.current_tournament_id.get_untracked().as_deref() == Some(id.as_str()) {
                    state.current_tournament_id.set(None);
                    state.tournament_snapshot.set(Default::default());
                    state.arena_slots.set(Vec::new());
                    state.selected_tournament_game_id.set(None);
                    state.board.clear();
                    open_setup(state, &handles);
                }
                state.tournament_status.set(match left {
                    Some(error) => format!("Its files stay in {}: {error}", folder.display()),
                    None => format!("“{}” was deleted.", event.name),
                });
            })
    };
    let id = id.to_owned();
    background::with_library(move |library| {
        on_done(events::delete(library, &id, event_format));
    });
}

/// Reads the list of events again, with what their files hold beyond the library, and does
/// `then` when it is there.
pub fn refresh_history(
    state: AppState,
    handles: &AppHandles,
    then: impl FnOnce(AppState) + 'static,
) {
    let running = state
        .tournament_snapshot
        .with_untracked(|snap| snap.running)
        .then(|| state.current_tournament_id.get_untracked())
        .flatten();
    let on_done = {
        handles.ui_scope.create_sender(
            move |(history, left): (Option<Vec<StoredTournament>>, _)| {
                if let Some(history) = history {
                    state.tournament_history.set(history);
                }
                state.left_event.set(left);
                then(state);
            },
        )
    };
    background::with_library(move |library| {
        let history = library.map(|library| events::read_history(library, running.as_deref()));
        on_done((
            history,
            ActiveTournamentCheckpoint::load().map(|left| left.id),
        ));
    });
}

/// Reads an event from the library and hands it to `then`.
fn load_event(
    state: AppState,
    handles: &AppHandles,
    id: String,
    then: impl FnOnce(&AppHandles, Option<StoredTournament>) + 'static,
) {
    let on_done = {
        let (handles, id) = (handles.clone(), id.clone());
        handles
            .clone()
            .ui_scope
            .create_sender(move |mut event: Option<StoredTournament>| {
                if let Some(event) = event.as_mut().filter(|event| event.setup.is_none()) {
                    event.setup = state.tournament_history.with_untracked(|events| {
                        events
                            .iter()
                            .find(|known| known.id == id)
                            .and_then(|known| known.setup.clone())
                    });
                }
                then(&handles, event);
            })
    };
    background::with_library(move |library| {
        on_done(library.and_then(|library| events::read_event(library, &id)));
    });
}

/// Opens an event of the history.
pub fn open_event(state: AppState, handles: &AppHandles, id: &str) {
    if state.current_tournament_id.get_untracked().as_deref() == Some(id) {
        state.event_setup.set(false);
        return;
    }
    if state
        .tournament_snapshot
        .with_untracked(|snap| snap.running)
    {
        state
            .tournament_status
            .set("An event is running. Other events open once it has ended.".to_owned());
        return;
    }
    load_event(state, handles, id.to_owned(), move |_, event| {
        // Another event can have begun while this one was read.
        if state
            .tournament_snapshot
            .with_untracked(|snap| snap.running)
        {
            return;
        }
        match event {
            Some(event) => show_event(state, event),
            None => state
                .tournament_status
                .set("This event could not be read from the library.".to_owned()),
        }
    });
}

fn show_event(state: AppState, mut event: StoredTournament) {
    let state = state.on(Screen::Tournaments);
    let mut rules = TournamentSetup::default();
    if let Some(saved) = event.setup.as_deref().and_then(SavedSetup::parse) {
        saved.apply(&mut rules);
    }
    let problem = logic::restore_setup_from_event(&mut rules, &mut event, &roster(state)).err();
    let mut snap = LiveTournamentSnapshot::default();
    logic::seed_live_snapshot_from_stored(&mut snap, &event, rules.games_per_encounter);
    show(state, &event.id, &rules, &snap);
    if snap.phase() == EventPhase::Interrupted {
        state.tournament_status.set(problem.unwrap_or_else(|| {
            "This event was left before its end. Resume it to play the rest.".to_owned()
        }));
    }
    match snap.played_games.last() {
        Some(game) if show_played_game(state, game) => {}
        _ => state.board.clear(),
    }
}

/// The games of the event on the screen, for a file.
pub fn records(state: AppState) -> Vec<GameRecord> {
    let rules = state.event_rules.get_untracked();
    state.tournament_snapshot.with_untracked(|snap| {
        logic::tournament_records(&rules.event, &rules.site, &snap.played_games, &[])
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app_core::storage::test_support::{KNIGHTS, engine};
    use crate::floem_ui::harness::{DEFAULT_SIZE, TestApp};

    /// Answers like [`KNIGHTS`], but takes its time.
    fn slow_knights() -> String {
        KNIGHTS.replace("go*) ", "go*) sleep 0.5; ")
    }

    /// Plays the first move at once and thinks for long after it, so that no game ends early.
    fn thoughtful_knights() -> String {
        KNIGHTS.replace("go*) ", "go*) [ $n = 0 ] || sleep 5; ")
    }

    fn app_with(names: &[&str], body: &str) -> TestApp {
        for name in names {
            engine(name, body);
        }
        let mut app = TestApp::open_with(DEFAULT_SIZE, |_, _| ());
        app.click("Tournaments");
        app.state.tournament_setup.update(|setup| {
            setup.varied_openings = false;
            setup.selected_engine_paths = names
                .iter()
                .map(|name| crate::app_core::storage::engine_dirs()[0].join(name))
                .collect();
        });
        app.settle();
        app
    }

    fn wait(app: &mut TestApp, what: &str, done: impl Fn(&TestApp) -> bool) {
        for _ in 0..600 {
            app.settle();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("{what}; the window shows {:?}", app.texts());
    }

    /// Closes the window during an event and waits for its engines to end.
    fn close(mut app: TestApp) {
        let event = app.handles.tournament.borrow().clone().expect("an event");
        leave(app.state.on(Screen::Tournaments), &app.handles);
        wait(&mut app, "the engines stop", |_| {
            !event.clone_snapshot().running
        });
        // The match in progress writes its last line after that.
        std::thread::sleep(Duration::from_millis(300));
    }

    fn phase(app: &TestApp) -> EventPhase {
        app.state
            .tournament_snapshot
            .with_untracked(LiveTournamentSnapshot::phase)
    }

    #[test]
    fn an_event_runs_from_its_setup_to_the_games_of_a_pair() {
        let mut app = app_with(&["ada", "bo", "cy"], KNIGHTS);
        wait(&mut app, "every engine is checked", |app| {
            app.texts()
                .iter()
                .filter(|text| text.starts_with("Ready in"))
                .count()
                == 3
        });
        assert!(
            app.texts()
                .iter()
                .any(|text| text.starts_with("6 games, about "))
        );
        app.click("Start event");
        wait(&mut app, "the event ends", |app| {
            phase(app) == EventPhase::Finished
        });
        assert!(app.shows("6 games"));
        assert!(app.shows("Finished"));
        assert_eq!(app.find_all("½ ½").len(), 6, "{:?}", app.texts());
        app.click("½ ½");
        assert!(
            app.texts()
                .iter()
                .any(|text| text.starts_with("2 games of ")),
            "{:?}",
            app.texts()
        );
        app.click("Round 1");
        assert!(app.shows("Review this game"));
        app.click("Show all games");
        app.click("Review this game");
        assert_eq!(app.state.screen.get_untracked(), Screen::Review);
        assert!(
            app.board(Screen::Review)
                .move_log
                .with_untracked(|moves| moves.len() >= 8)
        );
    }

    #[test]
    fn an_event_waits_for_the_engine_of_a_game() {
        let mut app = app_with(&["ada", "bo"], KNIGHTS);
        app.state.searching.set(true);
        app.click("Start event");
        let status = app.state.tournament_status.get_untracked();
        assert!(status.starts_with("An engine is thinking"), "{status}");
        assert!(app.handles.tournament.borrow().is_none());
        app.state.searching.set(false);
        app.click("Start event");
        wait(&mut app, "the event is played", |app| {
            phase(app) == EventPhase::Finished
        });
    }

    #[test]
    fn a_broken_engine_is_named_before_the_event_starts() {
        let mut app = app_with(&["ada", "bad"], KNIGHTS);
        engine("bad", "exit 3");
        app.click("Check again");
        wait(&mut app, "the check fails", |app| {
            app.texts()
                .iter()
                .any(|text| text.starts_with("Does not work"))
        });
        assert!(app.shows("One of the chosen engines does not work here. Switch it off to start."));
        app.click("Start event");
        assert_eq!(phase(&app), EventPhase::None);
    }

    #[test]
    fn an_engine_that_cannot_play_with_the_settings_of_an_event_is_named() {
        // Works with a small table only.
        let fussy = KNIGHTS
            .replace(
                "echo uciok;;",
                "echo 'option name Hash type spin default 16 min 1 max 999'; echo uciok;;",
            )
            .replace(
                "quit)",
                "*'Hash value 64') echo 'info string ERROR not enough memory'; exit 1;;\nquit)",
            );
        let mut app = app_with(&["ada", "fussy"], KNIGHTS);
        engine("fussy", &fussy);
        app.state
            .tournament_setup
            .update(|setup| setup.hash_mb = 64);
        app.click("Start event");
        wait(&mut app, "the event is refused", |app| {
            app.texts().iter().any(|text| {
                text.contains("cannot play this event") && text.contains("not enough memory")
            })
        });
        assert_eq!(phase(&app), EventPhase::None);
        app.state
            .tournament_setup
            .update(|setup| setup.hash_mb = 16);
        app.click("Start event");
        wait(&mut app, "the event is played", |app| {
            phase(app) == EventPhase::Finished
        });
    }

    #[test]
    fn an_event_stops_after_a_yes_and_keeps_its_place_in_the_list() {
        let mut app = app_with(&["ada", "bo"], &thoughtful_knights());
        app.click("Start event");
        wait(&mut app, "a move is played", |app| {
            app.shows("Pause")
                && app
                    .board(Screen::Tournaments)
                    .move_log
                    .with_untracked(|moves| !moves.is_empty())
        });
        app.click("Pause");
        assert_eq!(phase(&app), EventPhase::Paused);
        app.click("Resume");
        assert_eq!(phase(&app), EventPhase::Running);
        app.click("Stop…");
        assert_eq!(
            phase(&app),
            EventPhase::Running,
            "nothing happens before the yes"
        );
        app.click("Stop the event");
        wait(&mut app, "the event stops", |app| {
            phase(app) == EventPhase::Stopped
        });
        assert!(app.shows("New event"));
        let known = app.state.tournament_history.with_untracked(|events| {
            events
                .iter()
                .map(|event| event.id.clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(known.len(), 1);
        app.state
            .confirm
            .set(Some(super::super::confirm::Confirm::DeleteEvent {
                id: known[0].clone(),
                name: "it".to_owned(),
            }));
        app.settle();
        app.click("Keep it");
        assert_eq!(app.state.tournament_history.with_untracked(Vec::len), 1);
        delete_event(app.state.on(Screen::Tournaments), &app.handles, &known[0]);
        app.settle();
        assert!(app.state.tournament_history.with_untracked(Vec::is_empty));
        assert!(app.state.event_setup.get_untracked());
    }

    #[test]
    fn an_event_left_open_goes_on_without_losing_or_repeating_games() {
        let mut app = app_with(&["ada", "bo", "cy"], &slow_knights());
        app.click("Start event");
        wait(&mut app, "a pairing ends", |app| {
            app.state
                .tournament_snapshot
                .with_untracked(|snap| snap.played_games.len() >= 3)
        });
        close(app);

        let mut app = TestApp::open_with(DEFAULT_SIZE, |_, _| ());
        app.click("Tournaments");
        assert_eq!(phase(&app), EventPhase::Interrupted, "{:?}", app.texts());
        app.click("Resume event");
        wait(&mut app, "the event ends", |app| {
            phase(app) == EventPhase::Finished
        });
        app.state.tournament_snapshot.with_untracked(|snap| {
            assert_eq!(snap.unique_played_count(), snap.played_games.len());
            assert!(snap.standings.iter().all(|row| row.played == 4), "{snap:?}");
        });
    }

    #[test]
    fn boards_are_as_large_as_the_window_allows() {
        for (size, sides) in [
            (
                (900.0, 600.0),
                [(2, 205.0), (4, 150.0), (8, 112.0), (16, 112.0)],
            ),
            (
                (1280.0, 850.0),
                [(2, 390.0), (4, 280.0), (8, 188.0), (16, 115.0)],
            ),
            (
                (1920.0, 1080.0),
                [(2, 620.0), (4, 380.0), (8, 290.0), (16, 180.0)],
            ),
        ] {
            let mut app = TestApp::open_with(size, |_, _| ());
            app.click("Tournaments");
            for (boards, least) in sides {
                app.state
                    .event_rules
                    .update(|rules| rules.concurrency = boards);
                app.state
                    .tournament_snapshot
                    .update(|snap| snap.running = true);
                app.state.arena_slots.set(Vec::new());
                app.state.dock_open.set(false);
                app.state.event_setup.set(false);
                app.settle();
                let sizes = app.boards();
                let (width, height) = sizes[0];
                assert_eq!(sizes.len(), boards as usize);
                assert!(sizes.iter().all(|size| *size == (width, height)));
                assert!(
                    width == height && width >= least,
                    "{boards} boards at {size:?} are {width} px"
                );
            }
        }
    }

    #[test]
    fn four_games_at_a_time_stand_two_by_two_and_one_can_be_opened() {
        let mut app = app_with(&["ada", "bo", "cy", "di"], &thoughtful_knights());
        app.state.tournament_setup.update(|setup| {
            setup.games_per_encounter = 2;
            setup.concurrency = 4;
        });
        app.click("Start event");
        let boards = app
            .state
            .event_rules
            .with_untracked(|rules| rules.concurrency) as usize;
        if boards < 4 {
            return; // A computer with few cores plays fewer games at a time.
        }
        wait(&mut app, "four games run", |app| {
            app.state
                .tournament_snapshot
                .with_untracked(|snap| snap.live_games.len() == 4)
        });
        wait(&mut app, "every tile shows its game", |app| {
            !app.shows("Waiting for a game")
        });
        let tiles = app.state.arena_slots.with_untracked(|slots| {
            let games = slots.iter().filter_map(|slot| slot.game.as_ref());
            games.map(|game| game.black.clone()).collect::<Vec<_>>()
        });
        assert_eq!(tiles.len(), 4);
        let tiles = tiles
            .iter()
            .flat_map(|name| app.find_all(name))
            .collect::<Vec<_>>();
        app.click_at(tiles[0]);
        assert!(app.shows("Back to the live boards"));
        app.click("Back to the live boards");
        assert!(shows_grid(app.state.on(Screen::Tournaments)));
        app.state
            .focused_live_key
            .set(Some("a game that is over".to_owned()));
        app.settle();
        assert!(shows_grid(app.state.on(Screen::Tournaments)));
        assert!(!app.shows("Back to the live boards"));
        close(app);
    }
}
