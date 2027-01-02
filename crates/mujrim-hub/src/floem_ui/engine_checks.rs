//! Checks engines in the background, one after the other, and keeps what came out.

use std::path::PathBuf;

use floem::prelude::{SignalUpdate, SignalWith};

use crate::app_core::engine::QuickTournamentEngine;
use crate::app_core::engine_check::{self, EngineHealth};

use super::state::{AppHandles, AppState};

/// Checks the engines nothing is known about yet.
pub fn check_all(state: AppState, handles: &AppHandles, engines: Vec<QuickTournamentEngine>) {
    state.engine_health.update(|known| {
        for engine in engines {
            known.entry(engine.path).or_insert(EngineHealth::Waiting);
        }
    });
    check_next(state, handles);
}

/// Forgets what is known and looks again.
pub fn check_again(state: AppState, handles: &AppHandles) {
    state.engine_health.update(|known| {
        for health in known.values_mut().filter(|health| health.is_settled()) {
            *health = EngineHealth::Waiting;
        }
    });
    check_next(state, handles);
}

fn check_next(state: AppState, handles: &AppHandles) {
    let next = state.engine_health.with_untracked(|known| {
        let busy = known
            .values()
            .any(|health| *health == EngineHealth::Checking);
        let waiting = known
            .iter()
            .find(|(_, health)| **health == EngineHealth::Waiting);
        waiting.filter(|_| !busy).map(|(path, _)| path.clone())
    });
    let Some(path) = next else {
        return;
    };
    let note = move |path: PathBuf, health| {
        state.engine_health.update(|known| {
            known.insert(path, health);
        });
    };
    note(path.clone(), EngineHealth::Checking);
    let on_done = handles.ui_scope.create_sender({
        let (path, handles) = (path.clone(), handles.clone());
        move |health| {
            note(path, health);
            check_next(state, &handles);
        }
    });
    let worker = std::thread::Builder::new()
        .name("mujrim-engine-check".to_owned())
        .spawn({
            let path = path.clone();
            move || on_done(engine_check::check(&path))
        });
    if let Err(error) = worker {
        note(path, EngineHealth::Failed(error.to_string()));
    }
}
