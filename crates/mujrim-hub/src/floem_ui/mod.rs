//! Floem GUI backend for Mujrim.

mod actions;
mod backdrop;
mod board;
mod board_options;
mod board_paint;
mod chrome;
mod clock;
mod confirm;
mod coursebook;
mod courses;
mod curves;
mod develop;
mod dock;
mod downloads;
mod endings;
mod engine;
mod engine_checks;
mod eval_bar;
mod eval_graph;
mod events;
#[cfg(test)]
mod every_setting;
mod explore;
mod files;
mod frames;
mod game_report;
mod hand;
#[cfg(test)]
mod harness;
mod holidays;
mod icons;
mod learn;
mod lichess;
mod likeness;
mod modals;
mod music;
mod openings;
mod passage;
mod player_lists;
mod players;
mod practice;
mod readiness;
mod remote;
mod reviews;
mod screens;
mod second_thoughts;
mod servers;
mod session;
mod share;
mod signs;
mod soon;
mod state;
mod svg_cache;
mod theme;
mod tuning;
mod upkeep;
mod verdicts;
mod widgets;
mod windowing;

use std::sync::Arc;
use std::sync::mpsc::Receiver;

use floem::event::listener;
use floem::peniko::Blob;
use floem::prelude::*;
#[cfg(all(unix, not(target_os = "macos")))]
use floem::reactive::{ChannelSignal, Scope};
use floem::taffy::style::{Display, Overflow};
use floem::text::FONT_CONTEXT;
use updater::desktop;

pub use self::develop::{FETCH_DATA, fetch_data};
use self::state::AppState;
use crate::app_core::audio::SoundEngine;
use crate::app_core::choices::LastChoices;
use crate::app_core::engine::EngineConfig;
use crate::app_core::fonts::ONEST;
use crate::app_core::installed::Installed;
#[cfg(all(unix, not(target_os = "macos")))]
use crate::app_core::settings::Appearance;
use crate::app_core::settings::Screen;
use crate::app_core::windowing::WindowPolicy;
#[cfg(all(unix, not(target_os = "macos")))]
use crate::app_core::{background, desktop_theme};

/// The fonts of the app, in every weight.
static FONTS: [&[u8]; 3] = [
    ONEST,
    include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMono-Bold.ttf"),
];

fn register_bundled_fonts() {
    let mut font_cx = FONT_CONTEXT.lock();
    for bytes in FONTS {
        // They are read where they stand in the program.
        font_cx
            .collection
            .register_fonts(Blob::new(Arc::new(bytes)), None);
    }
}

/// Adds a font of the person and returns the name of its family, or nothing if it is no font.
fn take_font(bytes: Vec<u8>) -> Option<String> {
    let mut fonts = FONT_CONTEXT.lock();
    let (family, _) = *fonts
        .collection
        .register_fonts(bytes.into(), None)
        .first()?;
    fonts.collection.family_name(family).map(str::to_owned)
}

pub fn run() {
    #[cfg(target_os = "macos")]
    set_macos_dock_icon();
    #[cfg(all(target_os = "linux", not(debug_assertions)))]
    crate::app_core::background::beside("menu entry", enter_menu);
    // The engines are found while the system opens the window.
    let (found, installed) = std::sync::mpsc::channel();
    crate::app_core::background::beside("mujrim-engines", move || {
        let _ = found.send(Installed::find());
    });
    register_bundled_fonts();
    let settings = crate::app_core::settings::AppSettings::load();
    let mut config = windowing::main_window_config(WindowPolicy::current(), &settings.last);
    if let Some(icon) = load_window_icon() {
        config = config.window_icon(icon);
    }
    Application::new_with_config(floem::AppConfig::default().app_id(desktop::APP_ID))
        .open_window(move |window| app_view(window, installed), config)
        .run();
}

/// Gives the window its icon on desktops that look it up in the entry of the app.
#[cfg(all(target_os = "linux", not(debug_assertions)))]
fn enter_menu() {
    let added = dirs::data_dir()
        .zip(std::env::current_exe().ok())
        .map(|(data, program)| desktop::add_app_once(&data, &program));
    if let Some(Err(error)) = added {
        eprintln!("The app could not be added to the menu: {error}");
    }
}

fn load_window_icon() -> Option<floem::window::Icon> {
    let image = image::load_from_memory(desktop::ICON).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    floem::window::RgbaIcon::new(image.into_raw(), width, height)
        .ok()
        .map(Into::into)
}

fn app_view(window: Window, installed: Receiver<Installed>) -> impl IntoView {
    let installed = installed.recv().unwrap_or_else(|_| Installed::find());
    let (state, handles) = AppState::with_environment(Some(SoundEngine::new()), installed);
    let paths = state
        .settings
        .with_untracked(|settings| settings.custom_font_paths.clone());
    let known = paths
        .iter()
        .filter_map(|path| take_font(std::fs::read(path).ok()?));
    state.own_fonts.set(known.collect());
    music::play(state, &handles);
    mount(window, state, handles)
}

/// Hears whether the desktop is dark or light once somebody wants the app to be the same.
#[cfg(all(unix, not(target_os = "macos")))]
fn follow_desktop(state: AppState) {
    let ui_scope = Scope::current();
    let asked = RwSignal::new(false);
    Effect::new(move |_| {
        let wanted = state
            .settings
            .with(|settings| settings.appearance == Appearance::System);
        // Tests and pictures do not depend on the desktop they are made on.
        if !wanted || cfg!(test) || asked.get_untracked() {
            return;
        }
        asked.set(true);
        let (told, news) = std::sync::mpsc::channel();
        let news = ui_scope.enter(|| ChannelSignal::new(news));
        ui_scope.create_effect(move |_| {
            if let Some(light) = news.get() {
                state.system_light.set(light);
            }
        });
        background::beside("desktop theme", move || {
            let ended = desktop_theme::follow(|light| {
                // The window is gone.
                let _ = told.send(light);
            });
            if let Err(error) = ended {
                eprintln!("The desktop does not say whether it is light: {error}");
            }
        });
    });
}

/// Windows and macOS tell the window, as long as nobody sets a theme for it.
#[cfg(not(all(unix, not(target_os = "macos"))))]
fn follow_desktop(state: AppState) {
    if let Some(theme) = Window::current().theme() {
        state.system_light.set(theme == floem::window::Theme::Light);
    }
}

/// Looks for engines again whenever a page opens that offers them.
fn follow_engines(state: AppState, handles: state::AppHandles) {
    Effect::new(move |before: Option<()>| {
        let offered = match state.screen.get() {
            Screen::Play => state.play_setup.get(),
            Screen::Tournaments => state.event_setup.get(),
            Screen::Ateed => state.develop.tab.with(|_| true),
            Screen::Lichess => state.lichess.tab.get() == lichess::Tab::Bots,
            Screen::Analysis | Screen::Review => true,
            _ => false,
        };
        // The list is new when the app starts.
        if (offered || state.show_options.get()) && before.is_some() {
            actions::look_for_engines(state, &handles);
        }
    });
}

/// The whole window: every screen, the title bar and the dialogs.
fn mount(window: Window, state: AppState, handles: state::AppHandles) -> impl IntoView {
    actions::offer_crash_resume(state, &handles);
    actions::refresh_study(state, &handles);
    actions::refresh_saved_lines(state, &handles);
    actions::refresh_studies(state, &handles);
    likeness::read(state, &handles);
    passage::opens_home(state);
    follow_engines(state, handles.clone());
    follow_desktop(state);
    holidays::follow(state, handles.clone());
    backdrop::follow(state, handles.clone());
    run_clocks(state, handles.clone());
    follow_eval_bar(state, handles.clone());
    develop::watch(state, handles.clone());
    explore::follow_board(state, handles.clone());
    verdicts::follow(state, handles.clone());
    upkeep::follow(state, handles.clone());
    {
        let handles = handles.clone();
        Effect::new(move |_| {
            // Looked at only while somebody sets up a game.
            let in_sight = state.screen.get() == Screen::Play && state.play_setup.get();
            // Tests have their engines tried out when they start a game.
            if in_sight && !cfg!(test) {
                readiness::look(state, &handles);
            }
        });
    }
    remember_choices(state);
    let content = screens::root_content(state, handles.clone());
    let shell = chrome::shell(window, state, handles.clone(), content);
    let options = dialog(move || state.show_options.get(), {
        let handles = handles.clone();
        move || modals::options_modal(state, handles.clone())
    });
    let signs = dialog(move || state.show_signs.get(), move || signs::guide(state));
    let list = dialog(move || state.lists.open.get(), {
        let handles = handles.clone();
        move || player_lists::dialog(state, handles.clone())
    });
    let share = dialog(move || state.share.open.get(), {
        let handles = handles.clone();
        move || share::dialog(state, handles.clone())
    });
    let welcome = dialog(move || state.upkeep.welcome.get(), {
        let handles = handles.clone();
        move || screens::welcome::dialog(state, handles.clone())
    });
    let confirm = dialog(
        move || state.confirm.with(Option::is_some),
        move || confirm::dialog(state, handles.clone()),
    );
    Stack::new()
        .children((
            shell.style(|s| s.size_full()),
            options,
            signs,
            list,
            share,
            welcome,
            confirm,
        ))
        .style(move |s| {
            theme::window_style(s, theme::palette(state.theme()))
                .size_full()
                .min_width(0.0)
                .min_height(0.0)
                .font_family(state.text_font())
                .overflow_x(Overflow::Clip)
                .overflow_y(Overflow::Clip)
        })
        .on_event_cont(listener::ThemeChanged, move |_, theme| {
            // On Linux the desktop itself is asked, as the window hears nothing there.
            if cfg!(any(windows, target_os = "macos")) {
                state
                    .system_light
                    .set(*theme == floem::window::Theme::Light);
            }
        })
        .window_title(|| "Mujrim Hub".to_owned())
}

/// Saves what is chosen on the screens soon after it changes, and not once for each letter that
/// is typed or each step of a window that is resized.
fn remember_choices(state: AppState) {
    Effect::new(move |known: Option<(EngineConfig, LastChoices)>| {
        let now = state.choices();
        if known.is_some_and(|known| known != now) {
            state.persist_settings();
        }
        now
    });
}

/// A dialog over the window.
fn dialog<V: IntoView + 'static>(
    open: impl Fn() -> bool + Copy + 'static,
    build: impl Fn() -> V + 'static,
) -> impl IntoView {
    widgets::once_shown(open, build).style(move |s| overlay_host_style(s, open()))
}

fn overlay_host_style(style: floem::style::Style, open: bool) -> floem::style::Style {
    if open {
        widgets::overlay_layer_style(style)
    } else {
        style.display(Display::None)
    }
}

/// Keeps the time that clocks are drawn with while one of them runs.
fn run_clocks(state: AppState, handles: state::AppHandles) {
    let play = state.on(Screen::Play);
    let runs = Memo::new(move |_| {
        let game = play.searching.get()
            || play.play_clock.with(|clock| {
                clock
                    .as_ref()
                    .is_some_and(|clock| clock.runs_since.is_some())
            });
        game || !state.tournament_snapshot.with(|snap| snap.clocks_frozen())
            || state.ateed.datagen_started_ms.get() != 0
            || state.practice.rushing()
            || state.tools.clock_runs()
            || [Screen::Lichess, Screen::Servers]
                .into_iter()
                .any(|screen| remote::clock_runs(state, screen))
    });
    let ticks = RwSignal::new(false);
    Effect::new(move |_| {
        if runs.get() && !ticks.get_untracked() {
            ticks.set(true);
            tick_clocks(state, handles.clone(), runs, ticks);
        }
    });
}

fn tick_clocks(
    state: AppState,
    handles: state::AppHandles,
    runs: Memo<bool>,
    ticks: RwSignal<bool>,
) {
    state
        .clock_now_ms
        .set(crate::app_core::tournament_live::now_unix_ms());
    Timer::after(std::time::Duration::from_millis(100), move || {
        if !runs.get_untracked() {
            ticks.set(false);
            return;
        }
        actions::watch_clock(state, &handles);
        practice::watch_rush(state, &handles);
        screens::tools::watch(state, &handles);
        actions::apply_play_thinking_overlays(state, &handles);
        tick_clocks(state, handles, runs, ticks);
    });
}

/// Scores the position in front soon after another one stands there, and once for several that
/// are only passed on the way.
fn follow_eval_bar(state: AppState, handles: state::AppHandles) {
    let waits = RwSignal::new(false);
    Effect::new(move |_| {
        actions::track_eval_bar(state);
        if !waits.get_untracked() {
            waits.set(true);
            let handles = handles.clone();
            Timer::after(std::time::Duration::from_millis(250), move || {
                waits.set(false);
                actions::refresh_eval_bar(state, &handles);
            });
        }
    });
}

#[cfg(target_os = "macos")]
fn set_macos_dock_icon() {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSImage};
    use objc2_foundation::NSData;

    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let picture = NSData::with_bytes(include_bytes!(
        "../../../../assets/branding/mujrim-icon.png"
    ));
    if let Some(icon) = NSImage::initWithData(NSImage::alloc(), &picture) {
        // SAFETY: the icon is a picture that AppKit has just read.
        unsafe { app.setApplicationIconImage(Some(&icon)) };
    }
}

/// Whether `source` builds children from a closure, which recreates them on every signal change.
#[cfg(test)]
fn rebuilds_children(source: &str) -> bool {
    let compact: String = source.split_whitespace().collect();
    [
        "dyn_view(",
        ".children(move||",
        ".children({",
        ".children_from(",
    ]
    .iter()
    .any(|call| compact.contains(call))
}

#[cfg(test)]
mod tests {
    use floem::prelude::*;

    #[test]
    fn child_closures_are_recognized_across_line_breaks() {
        assert!(super::rebuilds_children(
            "Stack::new().children(\n    move || row())"
        ));
        assert!(super::rebuilds_children(
            "Stack::new().children({ let a = 1; move || row(a) })"
        ));
        assert!(!super::rebuilds_children(
            "Stack::new().children((row(), row()))"
        ));
    }

    #[test]
    fn dialogs_show_only_while_open() {
        let mut app = super::harness::TestApp::open();
        assert!(!app.shows("Theme, size and letters."));
        app.click("Options");
        assert!(app.shows("Theme, size and letters."));
        app.state.show_options.set(false);
        app.settle();
        assert!(!app.shows("Theme, size and letters."));
        assert!(!app.shows("Stop the event?"));
        app.state
            .confirm
            .set(Some(super::confirm::Confirm::StopEvent));
        app.settle();
        assert!(app.shows("Stop the event?"));
        app.click("Keep playing");
        assert!(!app.shows("Stop the event?"));
    }
}
