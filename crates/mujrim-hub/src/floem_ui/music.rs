//! Sounds, music and radio as the window uses them.

use std::time::Duration;

use floem::prelude::*;

use crate::app_core::audio::{Music, SfxKind};
use crate::app_core::music::Tune;
use crate::app_core::radio::Report;
use crate::app_core::radio::{self, Station};

use super::actions::update_settings;
use super::state::{AppHandles, AppState};
use super::{theme, widgets};

/// Stations that are kept in the list.
const MOST_KEPT: usize = 12;

#[derive(Clone, Copy)]
pub struct MusicState {
    /// Whether the list shows stations in place of the tunes.
    pub by_radio: RwSignal<bool>,
    pub words: RwSignal<String>,
    pub found: RwSignal<Vec<Station>>,
    pub message: RwSignal<String>,
    /// Counts the searches, so that only the newest one is shown.
    searches: RwSignal<u64>,
}

impl MusicState {
    pub fn new(by_radio: bool) -> Self {
        Self {
            by_radio: RwSignal::new(by_radio),
            words: RwSignal::new(String::new()),
            found: RwSignal::new(Vec::new()),
            message: RwSignal::new(String::new()),
            searches: RwSignal::new(0),
        }
    }
}

/// Plays what the settings say when the window opens, or nothing. A station that brought the app
/// down is not asked again until the person wants it, or the app would never open again.
pub fn play(state: AppState, handles: &AppHandles) {
    let station = state.settings.with_untracked(|settings| {
        let wanted = settings.radio.clone().filter(|_| settings.bgm_on);
        wanted.filter(radio::broke_the_app)
    });
    let Some(station) = station else {
        return start(state, handles);
    };
    switch(state, handles, false);
    radio::forget_the_break();
    let why = "Mujrim ended while it was on, so the music is off".to_owned();
    handles
        .station_says
        .set(Some((station.url, Report::Failed(why))));
}

/// Plays what the settings say, or nothing.
fn start(state: AppState, handles: &AppHandles) {
    handles.station_says.set(None);
    if !state.bgm_on.get_untracked() {
        return hush(handles);
    }
    let mut sound = handles.sound.borrow_mut();
    let Some(sound) = sound.as_mut() else { return };
    let music = state.settings.with_untracked(|settings| settings.music());
    let says = handles.station_says.clone();
    let heard: Box<dyn Fn(Report) + Send + Sync> = match &music {
        Music::Radio(station) => {
            let url = station.url.clone();
            Box::new(move |report| says.set(Some((url.clone(), report))))
        }
        Music::Tune(_) => Box::new(|_| {}),
    };
    sound.play(music, heard);
}

/// Ends what is heard. The next sound of a move opens the sound card again.
fn hush(handles: &AppHandles) {
    if let Some(sound) = handles.sound.borrow_mut().as_mut() {
        sound.close();
    }
}

/// Turns the sounds of moves on or off.
pub fn switch_sounds(state: AppState, handles: &AppHandles, on: bool) {
    update_settings(state, |settings| settings.sfx_on = on);
    if !on && !state.bgm_on.get_untracked() {
        hush(handles);
    }
}

/// From 0 to 100. Nothing plays at 0, and a station is left.
pub fn set_volume(state: AppState, handles: &AppHandles, percent: i32) {
    update_settings(state, |settings| settings.bgm_volume = percent);
    let was_muted = handles.sound.borrow_mut().as_mut().map(|sound| {
        let muted = sound.is_muted();
        sound.set_volume(percent as f32 / 100.0);
        muted
    });
    if percent == 0 {
        handles.station_says.set(None);
        hush(handles);
    } else if was_muted == Some(true) {
        start(state, handles);
    }
}

/// Turns the music on or off, for now and for the next start.
pub fn switch(state: AppState, handles: &AppHandles, on: bool) {
    state.bgm_on.set(on);
    update_settings(state, |settings| settings.bgm_on = on);
    start(state, handles);
}

fn choose_tune(state: AppState, handles: &AppHandles, tune: Tune) {
    update_settings(state, |settings| {
        settings.tune = tune;
        settings.radio = None;
    });
    start(state, handles);
}

fn choose_station(state: AppState, handles: &AppHandles, station: Station) {
    update_settings(state, |settings| {
        settings.stations.retain(|known| known.url != station.url);
        settings.stations.insert(0, station.clone());
        settings.stations.truncate(MOST_KEPT);
        settings.radio = Some(station);
    });
    state.music.found.set(Vec::new());
    start(state, handles);
}

fn look_for(state: AppState, handles: &AppHandles, words: String) {
    let here = state.music;
    here.message.set("Looking for stations…".to_owned());
    let number = here.searches.get_untracked() + 1;
    here.searches.set(number);
    let started = handles.ask(
        "stations",
        move || radio::find(&words),
        move |found| {
            if here.searches.get_untracked() != number {
                return;
            }
            here.message.set(match &found {
                Ok(found) if found.is_empty() => "Nothing was found.".to_owned(),
                Ok(_) => String::new(),
                Err(error) => error.clone(),
            });
            here.found.set(found.unwrap_or_default());
        },
    );
    if !started {
        here.message
            .set("The system has no thread left for the search.".to_owned());
    }
}

pub fn play_sound(state: AppState, handles: &AppHandles, kind: SfxKind) {
    if !state.settings.with_untracked(|settings| settings.sfx_on) {
        return;
    }
    if let Some(sound) = handles.sound.borrow_mut().as_mut() {
        sound.play_sfx(kind);
    }
    rest_later(handles);
}

/// Lets go of the sound card once nothing was heard for a while.
fn rest_later(handles: &AppHandles) {
    if handles.sound.borrow().is_none() || handles.sound_rests.replace(true) {
        return;
    }
    ask_again(handles.clone(), Duration::from_secs(30));
}

fn ask_again(handles: AppHandles, after: Duration) {
    Timer::after(after, move || {
        let left = handles
            .sound
            .borrow_mut()
            .as_mut()
            .and_then(|sound| sound.rest());
        match left {
            Some(left) => ask_again(handles, left + Duration::from_millis(50)),
            None => handles.sound_rests.set(false),
        }
    });
}

/// What is heard, in a few words.
fn line(state: AppState, handles: &AppHandles) -> String {
    let Some(Station { name, url }) = state.settings.with(|settings| settings.radio.clone()) else {
        return "No station yet.".to_owned();
    };
    // One that was left may still have something to say.
    let said = handles.station_says.get();
    let said = said.filter(|(from, _)| *from == url).map(|(_, said)| said);
    if !state.bgm_on.get() {
        return match said {
            Some(Report::Failed(error)) => format!("{name}: {error}"),
            _ => format!("{name}. Music is off."),
        };
    }
    if state.settings.with(|settings| settings.bgm_volume) == 0 {
        return format!("{name}. The volume is at 0.");
    }
    match said {
        None => name,
        Some(Report::Connecting) => format!("{name}: connecting…"),
        Some(Report::Playing(None)) => format!("{name} is playing."),
        Some(Report::Playing(Some(song))) => format!("{name}: {song}"),
        Some(Report::Lost) => format!("{name} broke off. Trying again…"),
        Some(Report::Failed(error)) => format!("{name}: {error}"),
    }
}

/// The part of the options that chooses what is heard.
pub fn choices(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.music;
    let tunes = handles.clone();
    Stack::vertical()
        .children((
            widgets::segments_row(
                state,
                "Source",
                move || Source::from(here.by_radio.get()),
                [Source::Own, Source::Radio],
                move |source| here.by_radio.set(source == Source::Radio),
            ),
            widgets::only_when(
                widgets::segments_row(
                    state,
                    "Play",
                    move || {
                        state.settings.with(|settings| {
                            settings.radio.is_none().then_some(settings.tune).into()
                        })
                    },
                    Tune::ALL.map(|tune| Chosen(Some(tune))),
                    move |Chosen(tune)| {
                        if let Some(tune) = tune {
                            choose_tune(state, &tunes, tune);
                        }
                    },
                ),
                move || !here.by_radio.get(),
            ),
            widgets::once_shown(
                move || here.by_radio.get(),
                move || stations(state, handles.clone()),
            )
            .style(move |s| {
                s.width_full().apply_if(!here.by_radio.get(), |s| {
                    s.display(floem::style::Display::None)
                })
            }),
        ))
        .style(|s| s.width_full().row_gap(12.0))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Source {
    Own,
    Radio,
}

impl From<bool> for Source {
    fn from(by_radio: bool) -> Self {
        if by_radio { Self::Radio } else { Self::Own }
    }
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Own => "Mujrim",
            Self::Radio => "Internet radio",
        })
    }
}

/// A tune in the list, or none while a station plays.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Chosen(Option<Tune>);

impl From<Option<Tune>> for Chosen {
    fn from(tune: Option<Tune>) -> Self {
        Self(tune)
    }
}

impl std::fmt::Display for Chosen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.map_or(Ok(()), |tune| tune.fmt(f))
    }
}

fn stations(state: AppState, handles: AppHandles) -> impl IntoView {
    let here = state.music;
    let [field, button, lists, says] = [(); 4].map(|()| handles.clone());
    let look = move |handles: &AppHandles| look_for(state, handles, here.words.get_untracked());
    let kinds = [
        "Lo-fi",
        "Jazz",
        "Classical",
        "Electronic",
        "Ambient",
        "Arabic",
    ];
    let kinds = kinds.map(|kind| {
        let handles = handles.clone();
        widgets::ghost_button(state, kind, move || {
            here.words.set(kind.to_owned());
            look_for(
                state,
                &handles,
                kind.to_lowercase().replace("lo-fi", "lofi"),
            );
        })
        .into_any()
    });
    Stack::vertical()
        .children((
            widgets::quiet(state, move || line(state, &says)),
            Stack::horizontal()
                .children((
                    widgets::text_field(here.words)
                        .placeholder("Name, kind or address of a station")
                        .accessible_label("Find a station")
                        .on_enter(move |_| look(&field))
                        .style(|s| s.flex_grow(1.0f32).flex_basis(0.0)),
                    widgets::ghost_button(state, "Find", move || look(&button)),
                ))
                .style(|s| s.width_full().column_gap(8.0).items_center()),
            widgets::button_row(kinds.into()),
            widgets::only_when(
                widgets::quiet(state, move || here.message.get()),
                move || here.message.with(|message| !message.is_empty()),
            ),
            Stack::new()
                .children(move || {
                    let found = here.found.get();
                    let shown = if found.is_empty() {
                        state.settings.with(|settings| settings.stations.clone())
                    } else {
                        found
                    };
                    let rows = shown.into_iter().map(|station| row(state, &lists, station));
                    Stack::vertical()
                        .children(rows.collect::<Vec<_>>())
                        .style(|s| s.width_full().row_gap(2.0))
                })
                .style(|s| s.width_full()),
            widgets::quiet(state, || {
                "Stations come from radio-browser.info, a free list that anybody can add to."
                    .to_owned()
            }),
        ))
        .style(|s| s.width_full().row_gap(10.0))
}

fn row(state: AppState, handles: &AppHandles, station: Station) -> floem::AnyView {
    let handles = handles.clone();
    let (name, url) = (station.name.clone(), station.url.clone());
    Button::new()
        .children(Label::new(name).style(|s| s.min_width(0.0).text_ellipsis()))
        .on_click(move |_| choose_station(state, &handles, station.clone()))
        .style(move |s| {
            let chosen = state.settings.with(|settings| {
                settings
                    .radio
                    .as_ref()
                    .is_some_and(|radio| radio.url == url)
            });
            widgets::option(s, theme::palette(state.theme()), chosen)
        })
        .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::audio::SoundEngine;
    use crate::floem_ui::harness::TestApp;

    #[test]
    fn a_window_without_music_starts_and_stays_silent() {
        let app = TestApp::open();
        app.state.bgm_on.set(false);
        app.handles.sound.replace(Some(SoundEngine::new()));
        play(app.state, &app.handles);
        switch(app.state, &app.handles, false);
        let mut sound = app.handles.sound.borrow_mut();
        assert_eq!(sound.as_mut().and_then(SoundEngine::rest), None);
    }

    #[test]
    fn a_station_that_brought_the_app_down_waits_for_the_person() {
        let mut app = TestApp::open();
        let station = Station {
            name: "Opera".to_owned(),
            url: "http://127.0.0.1:1/live".to_owned(),
        };
        let url = station.url.clone();
        update_settings(app.state, |settings| {
            settings.radio = Some(station);
            settings.bgm_on = true;
        });
        app.state.bgm_on.set(true);
        let mark = crate::app_core::storage::data_dir().join("radio-broke-it");
        std::fs::write(&mark, "http://127.0.0.1:1/other").expect("written");
        play(app.state, &app.handles);
        assert!(app.state.bgm_on.get_untracked(), "it was another one");
        std::fs::write(&mark, url).expect("written");
        play(app.state, &app.handles);
        assert!(!app.state.bgm_on.get_untracked());
        assert!(!app.state.settings.get_untracked().bgm_on);
        assert!(!mark.exists(), "said once");
        app.state.music.by_radio.set(true);
        app.click("Options");
        app.click("Sound");
        assert!(app.shows("Opera: Mujrim ended while it was on, so the music is off"));
        switch(app.state, &app.handles, true);
        assert!(app.state.bgm_on.get_untracked());
    }

    #[test]
    fn a_station_is_found_kept_and_left_for_a_tune() {
        let mut app = TestApp::open();
        app.click("Options");
        app.click("Sound");
        app.click("Caravan");
        assert_eq!(app.state.settings.get_untracked().tune, Tune::Caravan);
        app.click("Internet radio");
        assert!(app.shows("No station yet."));
        let field = app.text_inputs()[0];
        app.click_at(field);
        app.type_text("https://radio.example/live");
        app.click("Find");
        app.click("radio.example/live");
        let saved = app.saved_settings();
        let url = saved.radio.as_ref().map(|radio| radio.url.as_str());
        assert_eq!(url, Some("https://radio.example/live"));
        assert_eq!(saved.stations.len(), 1);
        assert!(matches!(saved.music(), Music::Radio(_)));
        let song = "Morphy: The Opera";
        let playing = Report::Playing(Some(song.to_owned()));
        let url = "https://radio.example/live".to_owned();
        app.handles.station_says.set(Some((url, playing)));
        app.settle();
        assert!(app.shows(&format!("radio.example/live: {song}")));
        app.click("Mujrim");
        app.click("Blitz");
        let saved = app.saved_settings();
        assert_eq!(saved.music(), Music::Tune(Tune::Blitz));
        assert_eq!(saved.stations.len(), 1, "it can be chosen again");
    }
}
