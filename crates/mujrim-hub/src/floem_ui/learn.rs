//! The pages of Learn, and moving between them.

use floem::prelude::*;

use crate::app_core::settings::{Screen, StudyTab};

use super::state::{AppHandles, AppState};
use super::{actions, coursebook, endings, practice};

/// Shows another page of Learn. All pages share the board, so each puts its own work back on it.
pub fn enter(state: AppState, handles: &AppHandles, tab: StudyTab) {
    let state = state.on(Screen::Learn);
    let same = state
        .settings
        .with_untracked(|settings| settings.study_page() == tab);
    if !same {
        set_tab(state, tab);
        state.board.explain_marks.set(Vec::new());
        // A wrong move of the page before is not taken back any more.
        state.board.refused.set(None);
        match tab {
            StudyTab::Learn if state.board.active_puzzle.with_untracked(Option::is_some) => {
                practice::again(state);
            }
            StudyTab::Studies
                if state
                    .board
                    .active_chapter_id
                    .with_untracked(Option::is_some) =>
            {
                actions::show_active_chapter(state);
            }
            StudyTab::Courses if coursebook::is_open(state) => coursebook::show(state, handles),
            // The position stays. The marks of the page before it go.
            _ => actions::view_ply(state, handles, state.board.shown_ply()),
        }
    }
    refresh(state, handles);
}

pub fn set_tab(state: AppState, tab: StudyTab) {
    if tab != StudyTab::Endings {
        endings::leave(state);
    }
    actions::update_settings(state, |settings| settings.study_tab = tab);
}

/// Reads again what the shown page lists.
pub fn refresh(state: AppState, handles: &AppHandles) {
    match state
        .settings
        .with_untracked(|settings| settings.study_page())
    {
        StudyTab::Learn => {
            actions::refresh_training_due(state, handles);
            practice::refresh_set(state, handles);
        }
        StudyTab::Endings => endings::refresh(state, handles),
        StudyTab::Studies => actions::refresh_studies(state, handles),
        StudyTab::Courses => coursebook::refresh(state, handles),
    }
}
