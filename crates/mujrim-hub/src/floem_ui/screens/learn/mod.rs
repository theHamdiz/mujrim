//! Learn: puzzles, endings, studies and courses. One page each.

mod builder;
mod courses;
mod endings;
mod puzzles;
mod studies;

use floem::prelude::*;

use crate::app_core::settings::{AppSettings, StudyTab};

use super::super::learn;
use super::super::passage;
use super::super::state::{AppHandles, AppState};
use super::page::{column, entry, field, reading, tabs, title};
use super::workspace;

pub use puzzles::puzzle;

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    let page = Memo::new(move |_| state.settings.with(|settings| settings.study_page()));
    let opened = move || {
        (
            page.get(),
            state.board.active_puzzle.with(Option::is_some),
            state.endings.open.get().map(|ending| ending.id),
            state.book.open.with(Option::is_some),
        )
    };
    let enter = handles.clone();
    let pages = Memo::new(move |_| state.settings.with(AppSettings::study_pages));
    let tabs = Stack::new()
        .children(move || {
            let enter = enter.clone();
            tabs(
                state,
                &pages.get(),
                move || page.get(),
                move |tab| learn::enter(state, &enter, tab),
            )
        })
        .style(move |s| {
            // A single page needs no tabs.
            s.width_full()
                .apply_if(pages.with(Vec::len) < 2, |s| s.hide())
        });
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
                    match page.get() {
                        StudyTab::Learn => puzzles::page(state, handles).into_any(),
                        StudyTab::Endings => endings::page(state, handles).into_any(),
                        StudyTab::Studies => studies::page(state, handles).into_any(),
                        StudyTab::Courses => courses::page(state, handles).into_any(),
                    }
                })
                .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32)),
        )
        .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32)),
    )
}
