//! One view per screen. It is made at the first visit and then kept, hidden behind the others.

mod about;
mod analysis;
mod ateed;
mod bots;
mod develop;
mod home;
mod learn;
mod lichess;
mod page;
mod play_setup;
mod players;
mod repertoire;
mod review;
mod servers;
pub mod tools;
mod tournaments;
mod tuning;
pub mod welcome;
mod workspace;

use floem::prelude::*;
use floem::taffy::style::{Display, Overflow};

use crate::app_core::settings::Screen;

use super::passage;
use super::state::{AppHandles, AppState};
use super::widgets;

pub fn root_content(state: AppState, handles: AppHandles) -> impl IntoView {
    let screens = Stack::new()
        .children(
            Screen::ALL
                .map(|screen| page(state, handles.clone(), screen))
                .into_iter()
                .collect::<Vec<_>>(),
        )
        .style(|s| {
            s.size_full()
                .min_width(0.0)
                .min_height(0.0)
                .overflow_x(Overflow::Clip)
                .overflow_y(Overflow::Clip)
        });
    // A new game and the setup of one are two places.
    let place = move || (state.screen.get(), state.play_setup.get());
    passage::arrives(state, place, screens).style(|s| {
        s.size_full()
            .min_width(0.0)
            .min_height(0.0)
            .overflow_x(Overflow::Clip)
            .overflow_y(Overflow::Clip)
    })
}

/// A screen, which is made at the first visit.
fn page(state: AppState, handles: AppHandles, screen: Screen) -> impl IntoView {
    let here = state.on(screen);
    let shown = move || state.screen.get() == screen;
    let build = move || {
        let handles = handles.clone();
        match screen {
            Screen::Home => home::home(here, handles).into_any(),
            Screen::Play => play(here, handles).into_any(),
            Screen::Lichess => lichess::screen(here, handles).into_any(),
            Screen::Servers => servers::screen(here, handles).into_any(),
            Screen::Tournaments => tournaments::screen(here, handles).into_any(),
            Screen::Bots => bots::screen(here, handles).into_any(),
            Screen::Learn => learn::screen(here, handles).into_any(),
            Screen::Repertoire => repertoire::screen(here, handles).into_any(),
            Screen::Analysis => analysis::screen(here, handles).into_any(),
            Screen::Review => review::screen(here, handles).into_any(),
            Screen::Players => players::screen(here, handles).into_any(),
            Screen::Tools => tools::screen(here, handles).into_any(),
            Screen::Ateed => develop::screen(here, handles).into_any(),
            Screen::About => about::screen(here, handles).into_any(),
        }
    };
    widgets::once_shown(shown, build).style(move |s| screen_host(s, shown()))
}

/// The setup of a game, or the game.
fn play(state: AppState, handles: AppHandles) -> impl IntoView {
    let setup = move || state.play_setup.get();
    let game = handles.clone();
    Stack::new().children((
        widgets::once_shown(setup, move || {
            play_setup::play_setup(state, handles.clone())
        })
        .style(move |s| screen_host(s, setup())),
        widgets::once_shown(
            move || !setup(),
            move || workspace::playing(state, game.clone()),
        )
        .style(move |s| screen_host(s, !setup())),
    ))
}

fn screen_host(style: floem::style::Style, visible: bool) -> floem::style::Style {
    let style = style
        .size_full()
        .min_width(0.0)
        .min_height(0.0)
        .overflow_x(Overflow::Clip)
        .overflow_y(Overflow::Clip);
    if visible {
        style
    } else {
        style.display(Display::None)
    }
}
