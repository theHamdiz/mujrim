//! Dresses the app up for holidays and back, by itself.

use std::sync::Arc;
use std::time::Duration;

use floem::prelude::*;
use floem::taffy::style::FlexWrap;

use crate::app_core::calendar;
use crate::app_core::holidays::{Festive, Holiday, LATER, Moons, Occasion, SERVICE};
use crate::app_core::settings::AppSettings;

use super::state::{AppHandles, AppState};
use super::widgets;
use super::{actions, modals};

/// A computer that slept does not know how long. So the calendar is looked at this often.
const LONGEST: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy)]
pub struct HolidayState {
    /// The day it is, once somebody looked.
    day: RwSignal<Option<u64>>,
    moons: RwSignal<Arc<Moons>>,
    /// The day on which the service was last asked.
    asked: RwSignal<u64>,
    /// Whether it did not answer then.
    failed: RwSignal<bool>,
}

impl Default for HolidayState {
    fn default() -> Self {
        Self {
            day: RwSignal::new(None),
            moons: RwSignal::default(),
            asked: RwSignal::new(0),
            failed: RwSignal::new(false),
        }
    }
}

/// What the app should wear today.
fn worn_today(state: AppState) -> Option<Occasion> {
    let day = state.holidays.day.get()?;
    let festive = state.settings.with(|settings| settings.festive.clone());
    state.holidays.moons.with(|moons| festive.worn(moons, day))
}

/// Whether the look of something that is kept today was put off.
fn is_put_off(state: AppState) -> bool {
    let Some(day) = state.holidays.day.get() else {
        return false;
    };
    let festive = state.settings.with(|settings| settings.festive.clone());
    let kept = state
        .holidays
        .moons
        .with(|moons| moons.on(day, festive.later));
    kept.iter().any(|one| festive.is_put_off(one))
}

/// Keeps the look as the calendar and the settings want it.
pub fn follow(state: AppState, handles: AppHandles) {
    let worn = Memo::new(move |_| worn_today(state));
    Effect::new(move |_| {
        let worn = worn.get();
        if state.settings.with_untracked(|settings| settings.worn) != worn {
            state.settings.update(|settings| settings.worn = worn);
        }
    });
    // Tests say what day it is.
    if cfg!(test) {
        return;
    }
    // The file is tiny, and the first picture should have the right colours.
    state.holidays.moons.set(Arc::new(Moons::read()));
    watch(state, handles);
}

/// Looks at the calendar now, at midnight, and at times in between.
fn watch(state: AppState, handles: AppHandles) {
    ask_anew(state.holidays);
    see(state, &handles, calendar::today(), SERVICE);
    // A little later, since clocks are not exact.
    let midnight = calendar::until_midnight() + Duration::from_secs(1);
    Timer::after(midnight.min(LONGEST), move || watch(state, handles));
}

/// Lets the service be asked once more today if it did not answer.
fn ask_anew(here: HolidayState) {
    if here.failed.get_untracked() {
        here.failed.set(false);
        here.asked.set(0);
    }
}

/// The window is looked at again, perhaps on another day.
pub fn look_again(state: AppState, handles: &AppHandles) {
    if !cfg!(test) {
        see(state, handles, calendar::today(), SERVICE);
    }
}

/// Goes on to `day`, and asks the service once that day if a month is about to begin.
fn see(state: AppState, handles: &AppHandles, day: u64, host: &'static str) {
    let here = state.holidays;
    if here.day.get_untracked() != Some(day) {
        here.day.set(Some(day));
    }
    let asks = state
        .settings
        .with_untracked(|settings| settings.festive.on && settings.festive.confirm);
    let open = here.moons.with_untracked(|moons| moons.is_open(day));
    if !asks || !open || here.asked.get_untracked() == day {
        return;
    }
    here.asked.set(day);
    let mut moons = Moons::clone(&here.moons.get_untracked());
    handles.ask(
        "islamic dates",
        // Without an answer the table holds, and it is asked again an hour later.
        move || (moons.confirm(host, day).is_err(), moons),
        move |(failed, moons)| {
            here.failed.set(failed);
            if here.moons.with_untracked(|known| **known != moons) {
                here.moons.set(Arc::new(moons));
            }
        },
    );
}

fn change(state: AppState, patch: impl Fn(&mut Festive)) {
    actions::update_settings(state, |settings| patch(&mut settings.festive));
}

fn wear_own_look(state: AppState) {
    actions::update_settings(state, AppSettings::wear_own_look);
}

/// A greeting with the way back to the look from before.
pub fn greeting(state: AppState) -> impl IntoView {
    let worn = move || {
        let worn = state.settings.with(|settings| settings.worn);
        worn.map(|worn| worn.holiday)
    };
    let text = Stack::vertical()
        .children((
            Label::new(move || worn().map_or("", Holiday::greeting))
                .style(|s| widgets::title_face(s).font_size(18.0)),
            widgets::quiet(state, move || {
                worn().map_or_else(String::new, |holiday| {
                    format!("The app is dressed up for {}.", holiday.label())
                })
            }),
        ))
        .style(|s| {
            s.row_gap(4.0)
                .min_width(0.0)
                .flex_grow(1.0f32)
                .flex_basis(220.0)
        });
    let row = Stack::horizontal()
        .children((
            text,
            widgets::ghost_button(state, "Back to my look", move || wear_own_look(state)),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .items_center()
                .column_gap(16.0)
                .row_gap(10.0)
                .flex_wrap(FlexWrap::Wrap)
        });
    widgets::only_when(widgets::card(state, row), move || worn().is_some())
}

/// The days of an occasion in words.
fn days(occasion: &Occasion, sure: bool) -> String {
    let first = calendar::in_words(occasion.first);
    let days = if occasion.first == occasion.last {
        first
    } else {
        format!("{first} – {}", calendar::in_words(occasion.last))
    };
    if sure || occasion.holiday == Holiday::NewYear {
        days
    } else {
        format!("{days}, as calculated")
    }
}

fn next(state: AppState, holiday: Holiday) -> Option<(Occasion, bool)> {
    let later = state.settings.with(|settings| settings.festive.later);
    let day = state.holidays.day.get()?;
    state.holidays.moons.with(|moons| {
        let found = moons.next(day, later);
        let found = found.into_iter().find(|one| one.holiday == holiday)?;
        Some((found, moons.confirmed(&found)))
    })
}

/// What can be set for holidays.
pub fn rows(state: AppState) -> impl IntoView {
    let on = move || state.settings.with(|settings| settings.festive.on);
    let each = Holiday::ALL.map(|holiday| {
        let row = widgets::toggle_row(
            state,
            holiday.label(),
            move || {
                state
                    .settings
                    .with(|settings| !settings.festive.without.contains(&holiday))
            },
            move |wanted| {
                change(state, |festive| {
                    if wanted {
                        festive.without.remove(&holiday);
                    } else {
                        festive.without.insert(holiday);
                    }
                });
            },
        );
        let when = widgets::quiet(state, move || {
            next(state, holiday).map_or_else(String::new, |(one, sure)| days(&one, sure))
        });
        Stack::vertical()
            .children((row, when))
            .style(|s| s.width_full().min_width(0.0).row_gap(2.0))
    });
    let again = widgets::only_when(
        widgets::button_row(vec![
            widgets::ghost_button(state, "Wear it again", move || {
                change(state, |festive| festive.put_off.clear());
            })
            .into_any(),
        ]),
        move || is_put_off(state),
    );
    let back = widgets::only_when(
        widgets::button_row(vec![
            widgets::ghost_button(state, "Back to my look", move || wear_own_look(state))
                .into_any(),
        ]),
        move || state.settings.with(|settings| settings.worn.is_some()),
    );
    let later = widgets::stepper_row_by(
        state,
        "Islamic months begin",
        |days| match days {
            0 => "As announced".to_owned(),
            1 => "1 day later".to_owned(),
            -1 => "1 day earlier".to_owned(),
            days if days > 0 => format!("{days} days later"),
            days => format!("{} days earlier", -days),
        },
        move || state.settings.with(|settings| settings.festive.later) as i32,
        move |days| change(state, |festive| festive.later = days.into()),
        |now, up| if up { now + 1 } else { now - 1 },
        *LATER.start() as i32,
        *LATER.end() as i32,
    );
    let confirm = modals::switch(
        state,
        "Check the dates online",
        |settings| settings.festive.confirm,
        |settings, value| settings.festive.confirm = value,
    );
    let about = widgets::quiet(state, || {
        "Islamic dates follow the calendar of Saudi Arabia. When a month is about to begin, \
         aladhan.com is asked whether the moon was seen. It learns only which month."
            .to_owned()
    });
    let more = Stack::vertical()
        .children((
            Stack::vertical()
                .children(each)
                .style(|s| s.width_full().min_width(0.0).row_gap(10.0)),
            later,
            confirm,
            about,
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(10.0));
    Stack::vertical()
        .children((
            modals::switch(
                state,
                "Dress up for holidays",
                |settings| settings.festive.on,
                |settings, value| settings.festive.on = value,
            ),
            back,
            again,
            widgets::only_when(more, on),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(10.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::backdrop::Scene;
    use crate::app_core::calendar::day_of;
    use crate::app_core::holidays::tests::answer;
    use crate::app_core::likeness::tests::site;
    use crate::app_core::palette::BoardTheme;
    use crate::app_core::settings::{OptionsTab, Screen};
    use crate::floem_ui::harness::TestApp;

    const NOBODY: &str = "http://127.0.0.1:9";

    fn on(app: &mut TestApp, year: u64, month: u64, day: u64) {
        see(app.state, &app.handles, day_of(year, month, day), NOBODY);
        app.settle();
    }

    #[test]
    fn the_app_dresses_up_and_back_by_itself() {
        let mut app = TestApp::open();
        app.state.screen.set(Screen::Home);
        let before = app.state.theme();
        on(&mut app, 2026, 12, 30);
        assert_eq!(app.state.theme(), before);
        on(&mut app, 2026, 12, 31);
        assert!(app.shows("Happy New Year"));
        assert_eq!(app.state.theme().colors, BoardTheme::Fireworks);
        assert!(app.state.theme().over_picture, "the picture came too");
        assert_eq!(AppSettings::load().board_theme, before.colors);
        on(&mut app, 2027, 1, 3);
        assert_eq!(app.state.theme(), before);
        assert!(!app.shows("Happy New Year"));
        on(&mut app, 2027, 2, 8);
        assert!(app.shows("Ramadan Mubarak"));
        on(&mut app, 2027, 3, 9);
        assert!(app.shows("Eid Mubarak"));
        assert_eq!(app.state.theme().colors, BoardTheme::Crescent);
    }

    #[test]
    fn who_goes_back_is_left_alone_until_the_next_one() {
        let mut app = TestApp::open();
        app.state.screen.set(Screen::Home);
        let before = app.state.theme();
        on(&mut app, 2027, 2, 8);
        app.click("Back to my look");
        assert_eq!(app.state.theme(), before);
        on(&mut app, 2027, 2, 20);
        assert_eq!(app.state.theme(), before);
        let saved = app.saved_settings().festive.put_off;
        let years: Vec<u32> = saved.iter().map(|one| one.year).collect();
        assert_eq!(years, [1448], "also after a restart");
        on(&mut app, 2027, 3, 9);
        assert_eq!(app.state.theme().colors, BoardTheme::Crescent);
        on(&mut app, 2028, 1, 29);
        assert_eq!(app.state.theme().colors, BoardTheme::Lanterns);
    }

    #[test]
    fn a_look_that_is_chosen_wins() {
        let mut app = TestApp::open();
        on(&mut app, 2027, 2, 8);
        app.state.show_options.set(true);
        app.state.options_tab.set(OptionsTab::Look);
        app.settle();
        app.click("Ocean");
        assert_eq!(app.state.theme().colors, BoardTheme::Ocean);
        let middle = floem::kurbo::Point::new(720.0, 450.0);
        app.scroll_to(middle, "Wear it again");
        app.click("Wear it again");
        assert_eq!(app.state.theme().colors, BoardTheme::Lanterns);
        app.scroll_to(middle, "Dress up for holidays");
        app.click("Dress up for holidays");
        assert_eq!(app.state.theme().colors, BoardTheme::Ocean);
        assert!(!app.saved_settings().festive.on);
        let scene = app.state.settings.with_untracked(AppSettings::backdrop_now);
        assert_eq!(scene.scene, Scene::None);
    }

    #[test]
    fn the_service_moves_a_day_once_the_moon_is_seen() {
        let host = site(vec![(
            "/v1/hToG/01-09-1448?calendarMethod=HJCoSA",
            answer("01-09-1448", "07-02-2027"),
        )]);
        let mut app = TestApp::open();
        let day = day_of(2027, 2, 7);
        let host: &'static str = host.lichess.leak();
        change(app.state, |festive| festive.confirm = false);
        see(app.state, &app.handles, day, host);
        assert_eq!(app.state.theme().colors, BoardTheme::Classic);
        change(app.state, |festive| festive.confirm = true);
        see(app.state, &app.handles, day, NOBODY);
        app.settle();
        see(app.state, &app.handles, day, host);
        assert_eq!(app.state.theme().colors, BoardTheme::Classic, "later");
        ask_anew(app.state.holidays);
        see(app.state, &app.handles, day, host);
        app.settle();
        assert_eq!(app.state.theme().colors, BoardTheme::Lanterns);
        ask_anew(app.state.holidays);
        assert_eq!(app.state.holidays.asked.get_untracked(), day);
        change(app.state, |festive| festive.later = 1);
        app.settle();
        assert_eq!(app.state.theme().colors, BoardTheme::Classic);
    }
}
