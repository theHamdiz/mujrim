//! Things for the table: a chess clock and what a game is worth.

use floem::event::{EventPropagation, KeyEvent, listener};
use floem::prelude::*;
use floem::style::CursorStyle;
use floem::ui_events::keyboard::Key;
use types::Color as Side;

use crate::app_core::audio::SfxKind;
use crate::app_core::choices::LastChoices;
use crate::app_core::logic::counted;
use crate::app_core::palette::Tone;
use crate::app_core::play_clock::PlayTime;
use crate::app_core::table_clock::{Pace, TableClock, Worth, rating_of};
use crate::app_core::tournament_live::{format_clock_ms, now_unix_ms};
use crate::floem_ui::state::{AppHandles, AppState};
use crate::floem_ui::{music, theme, widgets};

use super::develop::{figure, figures, page};

#[derive(Clone, Copy)]
pub struct ToolsState {
    pub time: RwSignal<PlayTime>,
    pub clock: RwSignal<Option<TableClock>>,
    pub own: RwSignal<String>,
    pub other: RwSignal<String>,
    pub pace: RwSignal<Pace>,
}

impl ToolsState {
    pub fn new(last: &LastChoices) -> Self {
        Self {
            time: RwSignal::new(last.table_time),
            clock: RwSignal::new(TableClock::new(last.table_time)),
            own: RwSignal::new(last.ratings.0.clone()),
            other: RwSignal::new(last.ratings.1.clone()),
            pace: RwSignal::new(last.rating_pace),
        }
    }

    fn change<T>(self, change: impl FnOnce(&mut TableClock) -> T) -> Option<T> {
        self.clock
            .try_update(|clock| clock.as_mut().map(change))
            .flatten()
    }

    pub fn clock_runs(self) -> bool {
        self.clock
            .with(|clock| clock.is_some_and(|clock| clock.running().is_some()))
    }
}

/// Says so when the time of a player is up.
pub fn watch(state: AppState, handles: &AppHandles) {
    let now = state.clock_now_ms.get_untracked();
    let up = state.tools.clock.with_untracked(|clock| {
        clock.is_some_and(|clock| clock.running().is_some() && clock.lost(now).is_some())
    });
    if up && state.tools.change(|clock| clock.stop_when_lost(now)) == Some(true) {
        music::play_sound(state, handles, SfxKind::Forfeit);
    }
}

fn press(state: AppState, handles: &AppHandles, side: Side) {
    let now = now_unix_ms();
    state.clock_now_ms.set(now);
    if state.tools.change(|clock| clock.press(side, now)) == Some(true) {
        music::play_sound(state, handles, SfxKind::Move);
    }
}

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    let keys = handles.clone();
    page(
        state,
        Stack::vertical().children((
            widgets::page_title(
                state,
                "Tools",
                "A chess clock for a game at the table, and what a game is worth.",
            ),
            widgets::card(state, clock(state, &handles)),
            widgets::card(state, worth(state)),
        )),
    )
    .style(|s| s.keyboard_navigable().outline(0.0))
    .on_event(listener::KeyDown, move |_, event: &KeyEvent| {
        if !matches!(&event.key, Key::Character(text) if text == " ") {
            return EventPropagation::Continue;
        }
        if !event.repeat {
            let clock = state.tools.clock.get_untracked();
            let side = clock.and_then(|clock| clock.running());
            press(state, &keys, side.unwrap_or(Side::Black));
        }
        EventPropagation::Stop
    })
}

fn clock(state: AppState, handles: &AppHandles) -> impl IntoView + use<> {
    let tools = state.tools;
    let begun = move || {
        tools
            .clock
            .with(|clock| clock.is_some_and(|clock| clock.has_begun()))
    };
    let set = move |time| {
        tools.time.set(time);
        tools.clock.set(TableClock::new(time));
    };
    let sides = [Side::White, Side::Black].map(|side| face(state, handles.clone(), side));
    let times = PlayTime::ALL
        .into_iter()
        .filter(|time| *time != PlayTime::NoClock);
    let pause = move |label, shown: bool| {
        widgets::only_when(
            widgets::ghost_button(state, label, move || {
                let now = now_unix_ms();
                state.clock_now_ms.set(now);
                tools.change(|clock| clock.pause(now));
            }),
            move || {
                let over = tools.clock.with(|clock| {
                    clock.is_some_and(|c| c.lost(state.clock_now_ms.get()).is_some())
                });
                begun() && !over && tools.clock_runs() == shown
            },
        )
        .into_any()
    };
    Stack::vertical().children((
        widgets::section_label("Chess clock", move || theme::palette(state.theme())),
        Stack::new().children(sides).style(move |s| {
            let s = s.width_full().min_width(0.0).gap(12.0);
            if state.is_pocket() {
                s.flex_col()
            } else {
                s.flex_row()
            }
        }),
        widgets::quiet(state, || {
            "Black starts the clock of White. After that, press your own when you have moved. The space bar does it too."
                .to_owned()
        }),
        widgets::button_row(vec![
            pause("Pause", true),
            pause("Go on", false),
            widgets::ghost_button_when(state, "Start again", begun, move || {
                set(tools.time.get_untracked());
            })
            .into_any(),
        ]),
        widgets::only_when(
            widgets::picker_row(state, "Time", move || tools.time.get(), times, set),
            move || !begun(),
        ),
    ))
}

/// One half of the clock. It answers to the finger going down, not up.
fn face(state: AppState, handles: AppHandles, side: Side) -> floem::AnyView {
    let clock = move || state.tools.clock.get();
    let left = move || clock().map(|clock| clock.left(side, state.clock_now_ms.get()));
    let runs = move || clock().and_then(|clock| clock.running()) == Some(side);
    let name = match side {
        Side::White => "White",
        Side::Black => "Black",
    };
    Stack::vertical()
        .children((
            Label::new(name).style(|s| s.font_size(14.0)),
            Label::new(move || format_clock_ms(left())).style(move |s| {
                let size = if state.is_pocket() { 56.0 } else { 84.0 };
                widgets::title_face(s).font_size(size).line_height(1.1)
            }),
            Label::new(move || match left() {
                Some(0) => "Time is up".to_owned(),
                _ => clock().map_or_else(String::new, |clock| {
                    counted(clock.moves(side) as usize, "move")
                }),
            })
            .style(|s| s.font_size(14.0)),
        ))
        .accessible_label(name)
        .on_event_stop(listener::PointerDown, move |_, _| {
            press(state, &handles, side);
        })
        .style(move |s| {
            let pal = theme::palette(state.theme());
            let face = if runs() {
                widgets::Face::Main
            } else {
                widgets::Face::Plain
            };
            let s = widgets::key(s, pal, face);
            let s = if left() == Some(0) {
                s.color(theme::rgba(pal.as_text(pal.tone(Tone::Failed))))
            } else {
                s
            };
            s.flex_grow(1.0f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .min_height(if state.is_pocket() { 140.0 } else { 220.0 })
                .items_center()
                .justify_center()
                .row_gap(6.0)
                .cursor(CursorStyle::Pointer)
        })
        .into_any()
}

fn points(change: f64) -> String {
    format!("{change:+.1}")
}

fn worth(state: AppState) -> impl IntoView {
    let tools = state.tools;
    let found = Memo::new(move |_| {
        let (own, other) = (
            tools.own.with(|own| rating_of(own)),
            tools.other.with(|other| rating_of(other)),
        );
        Some(Worth::of(own?, other?, tools.pace.get()))
    });
    Stack::vertical().children((
        widgets::section_label("What a game is worth", move || {
            theme::palette(state.theme())
        }),
        widgets::text_row(state, "Your rating", tools.own),
        widgets::text_row(state, "Their rating", tools.other),
        widgets::segments_row(
            state,
            "K-factor",
            move || tools.pace.get(),
            Pace::ALL,
            move |pace| tools.pace.set(pace),
        ),
        widgets::quiet(state, || {
            "FIDE takes 20, 40 for the first 30 games and for the young, and 10 from 2400 on."
                .to_owned()
        }),
        Stack::new()
            .children(move || match found.get() {
                Some(worth) => {
                    let expected = format!("{:.0} %", worth.expected * 100.0);
                    figures(vec![
                        figure(state, "expected", expected).into_any(),
                        figure(state, "for a win", points(worth.win)).into_any(),
                        figure(state, "for a draw", points(worth.draw)).into_any(),
                        figure(state, "for a loss", points(worth.loss)).into_any(),
                    ])
                    .into_any()
                }
                None => widgets::quiet(state, || {
                    "Two ratings from 100 to 4000 are needed.".to_owned()
                })
                .into_any(),
            })
            .style(|s| s.width_full().min_width(0.0)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::settings::Screen;
    use crate::floem_ui::harness::TestApp;

    #[test]
    fn the_clock_runs_for_the_one_to_move() {
        let mut app = TestApp::open();
        app.click("Tools");
        assert_eq!(app.state.screen.get_untracked(), Screen::Tools);
        assert!(app.shows("5:00"));
        app.click("Black");
        let clock = app.state.tools.clock;
        let running = || clock.with_untracked(|clock| clock.expect("a clock").running());
        assert_eq!(running(), Some(Side::White));
        assert!(!app.offers("Time"));
        app.click("White");
        assert_eq!(running(), Some(Side::Black));
        app.click("Pause");
        assert_eq!(running(), None);
        app.click("Go on");
        assert_eq!(running(), Some(Side::Black));
        app.click("Start again");
        assert_eq!(running(), None);
        assert!(app.shows("0 moves"));
    }

    #[test]
    fn a_rating_that_makes_no_sense_is_asked_for_again() {
        let mut app = TestApp::open();
        app.click("Tools");
        assert!(app.shows("36 %") && app.shows("+12.8"));
        app.state.tools.other.set("12".to_owned());
        app.settle();
        assert!(app.shows("Two ratings from 100 to 4000 are needed."));
    }
}
