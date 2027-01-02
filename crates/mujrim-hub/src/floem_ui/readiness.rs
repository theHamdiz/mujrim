//! Tries the engines of a game out before it starts, with exactly the settings it will have.

use floem::prelude::*;
use types::Color;

use super::actions;
use super::state::{AppHandles, AppState};
use crate::app_core::engine::PlayerConfig;
use crate::app_core::game_kind::{GameKind, read_number};
use crate::app_core::settings::Screen;
use crate::app_core::uci_process::{self, EngineSetup};
use floem::reactive::Effect;

/// What came out for an engine and its settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Readiness {
    Checking,
    /// It plays. The remarks say what it does differently from what is set.
    Ready(Vec<String>),
    Failed(String),
}

impl Readiness {
    pub fn text(&self) -> String {
        match self {
            Self::Checking => "Checking…".to_owned(),
            Self::Ready(remarks) if remarks.is_empty() => {
                "Ready. It follows all of these settings.".to_owned()
            }
            Self::Ready(remarks) => format!("Ready, but it {}.", remarks.join(" and ")),
            Self::Failed(reason) => format!("Does not work with these settings: {reason}"),
        }
    }
}

/// An engine with its settings, and the game it is to play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    setup: EngineSetup,
    /// Whether it can think on the time of the other side.
    ponder: bool,
    kind: GameKind,
}

/// The engine of one side as it is set up now. `None` for a person.
pub fn wanted(state: AppState, side: Color) -> Option<Result<Wanted, String>> {
    let player = state.next_player(side == Color::White).get();
    if player == PlayerConfig::Human {
        return None;
    }
    let cfg = state.engine_cfg.get();
    Some(cfg.setup_for(&player, side).map(|setup| Wanted {
        setup,
        ponder: cfg.ponder,
        kind: state.game_kind.get(),
    }))
}

/// What is known about the engine of a side.
pub fn of(state: AppState, side: Color) -> Option<Readiness> {
    match wanted(state, side)? {
        Ok(wanted) => state.readiness.with(|known| {
            let found = known.iter().find(|(engine, _)| *engine == wanted);
            found.map(|(_, readiness)| readiness.clone())
        }),
        Err(reason) => Some(Readiness::Failed(reason)),
    }
}

/// The engines of the next game with their settings.
fn all_wanted(state: AppState) -> Vec<Wanted> {
    [Color::White, Color::Black]
        .into_iter()
        .filter_map(|side| wanted(state, side)?.ok())
        .collect()
}

/// Ends the engines that play neither the next game nor the one that goes on.
pub fn forget_others(state: AppState) {
    let mut setups = Effect::untrack(|| all_wanted(state))
        .into_iter()
        .map(|wanted| wanted.setup)
        .collect::<Vec<_>>();
    setups.extend(at_the_board(state));
    uci_process::keep_only(&setups);
}

/// The engines of the game on the Play board, unless it is over.
fn at_the_board(state: AppState) -> Vec<EngineSetup> {
    let board = state.on(Screen::Play).board;
    let goes_on = board
        .game
        .with_untracked(|game| game.as_ref().is_some_and(|game| !game.game_over));
    if !goes_on {
        return Vec::new();
    }
    let cfg = state.engine_cfg.get_untracked();
    [
        (Color::White, board.white_player),
        (Color::Black, board.black_player),
    ]
    .into_iter()
    .filter_map(|(side, player)| cfg.setup_for(&player.get_untracked(), side).ok())
    .collect()
}

/// Tries out every engine of the next game that has not been tried with its settings, and
/// forgets the others.
pub fn look(state: AppState, handles: &AppHandles) {
    let wanted = all_wanted(state);
    state
        .readiness
        .update(|known| known.retain(|(engine, _)| wanted.contains(engine)));
    forget_others(state);
    for engine in wanted {
        let is_known = state
            .readiness
            .with_untracked(|known| known.iter().any(|(known, _)| *known == engine));
        if !is_known {
            check(state, handles, engine);
        }
    }
}

fn check(state: AppState, handles: &AppHandles, engine: Wanted) {
    state
        .readiness
        .update(|known| known.push((engine.clone(), Readiness::Checking)));
    let handles_after = handles.clone();
    let wanted = engine.clone();
    let rehearse = move || {
        let start = wanted.kind.sample();
        uci_process::rehearse(&wanted.setup, wanted.ponder, &start)
    };
    let try_out = move || match rehearse() {
        Ok(remarks) => Readiness::Ready(remarks),
        Err(reason) => {
            Readiness::Failed(mujrim_study::tournament::short_reason(&reason).to_owned())
        }
    };
    let note = move |readiness| {
        state.readiness.update(|known| {
            if let Some((_, known)) = known.iter_mut().find(|(known, _)| *known == engine) {
                *known = readiness;
            }
        });
        go_on(state, &handles_after);
    };
    if !handles.ask("mujrim-engine-check", try_out, note) {
        state.readiness.update(Vec::clear);
    }
}

/// Starts a new game as soon as its engines have shown that they can play it.
pub fn start(state: AppState, handles: &AppHandles) {
    if state.game_kind.get_untracked() == GameKind::Chess960
        && let Err(problem) = read_number(&state.chess960_number.get_untracked())
    {
        state.play_setup.set(true);
        state.start_problem.set(problem);
        return;
    }
    // Whatever was wrong before may have been put right.
    state.readiness.update(|known| {
        known.retain(|(_, readiness)| !matches!(readiness, Readiness::Failed(_)));
    });
    state.start_waits.set(true);
    look(state, handles);
    go_on(state, handles);
}

fn go_on(state: AppState, handles: &AppHandles) {
    if !state.start_waits.get_untracked() {
        return;
    }
    let mut remarks = Vec::new();
    for side in [Color::White, Color::Black] {
        let Some(wanted) = Effect::untrack(|| wanted(state, side)) else {
            continue;
        };
        match Effect::untrack(|| of(state, side)) {
            None | Some(Readiness::Checking) => return,
            Some(Readiness::Ready(found)) => remarks.extend(found),
            Some(Readiness::Failed(reason)) => {
                let name = wanted.ok().and_then(|wanted| {
                    let file = std::path::Path::new(&wanted.setup.path).file_name()?;
                    Some(file.to_string_lossy().into_owned())
                });
                state.start_waits.set(false);
                state.play_setup.set(true);
                let advice = if reason.starts_with("it does not play") {
                    ". Mujrim Ateed does."
                } else {
                    ""
                };
                state.start_problem.set(match name {
                    Some(name) => format!("{name} cannot play this game: {reason}{advice}"),
                    None => reason,
                });
                return;
            }
        }
    }
    state.start_waits.set(false);
    state.start_problem.set(String::new());
    actions::new_game(state, handles);
}
