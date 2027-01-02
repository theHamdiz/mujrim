//! Repertoire: openings and gambits to study, what is played from a position, and the own lines.

mod courses;
mod explorer;
mod lines;
mod openings;

use floem::prelude::*;

use crate::app_core::settings::RepertoireTab;

use super::super::openings as pages;
use super::super::passage;
use super::super::state::{AppHandles, AppState};
use super::learn;
use super::page::{column, entry, field, tabs, title};
use super::workspace;

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    let page = Memo::new(move |_| state.settings.with(|settings| settings.repertoire_tab));
    let solving = Memo::new(move |_| state.board.active_puzzle.with(Option::is_some));
    let opened = move || {
        let lesson = state.openings.open.with(|open| {
            let lesson = open.as_ref();
            lesson.map(|lesson| lesson.id.clone())
        });
        let course = state.courses.open.with(Option::is_some);
        (page.get(), solving.get(), lesson, course)
    };
    let enter = handles.clone();
    let tabs = tabs(
        state,
        &RepertoireTab::ALL,
        move || page.get(),
        move |tab| {
            pages::enter(state, &enter, tab);
        },
    );
    workspace::workspace(
        state,
        handles.clone(),
        Some(tabs.into_any()),
        passage::arrives(
            state,
            opened,
            Stack::new()
                .children(move || {
                    let handles = handles.clone();
                    // A line is played from memory in the place it was opened from.
                    if solving.get() {
                        return learn::puzzle(state, handles).into_any();
                    }
                    match page.get() {
                        RepertoireTab::Openings => openings::page(state, handles).into_any(),
                        RepertoireTab::Explorer => explorer::page(state, handles).into_any(),
                        RepertoireTab::Lines => lines::page(state, handles).into_any(),
                    }
                })
                .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32)),
        )
        .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32)),
    )
}
