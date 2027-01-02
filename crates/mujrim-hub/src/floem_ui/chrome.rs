//! Custom client-side title bar and in-app navigation.

use floem::prelude::*;
use floem::taffy::style::Display;
use floem::text::FontWeight;
use floem::window::ResizeDirection;

use crate::app_core::drill;
use crate::app_core::feature::Feature;
use crate::app_core::layout;
use crate::app_core::palette::{GuiPalette, Tone};
use crate::app_core::settings::{Appearance, Screen};

use super::actions;
use super::backdrop;
use super::confirm::Confirm;
use super::events;
use super::files;
use super::holidays;
use super::icons;
use super::learn;
use super::lichess;
use super::likeness;
use super::music;
use super::openings;
use super::players;
use super::remote;
use super::servers;
use super::share;
use super::state::{AppHandles, AppState};
use super::theme;
use super::widgets;

pub fn shell(
    window: Window,
    state: AppState,
    handles: AppHandles,
    content: impl IntoView + 'static,
) -> impl IntoView {
    let page = Stack::vertical()
        .children((
            title_bar(window, state, handles.clone()),
            content.style(|s| {
                s.width_full()
                    .flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_width(0.0)
                    .min_height(0.0)
            }),
        ))
        .style(move |s| {
            s.flex_grow(1.0f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .min_height(0.0)
                .apply_if(state.is_pocket(), |s| s.width_full())
                .apply_if(!state.is_pocket(), |s| s.height_full())
        });
    Effect::new(move |_| {
        let wanted = state.settings.with(|settings| settings.interface_size);
        let drawn = window.scale();
        let size = state.window_size.get() * drawn;
        let scale = wanted.scale(size.width, size.height);
        if scale != drawn {
            window.set_scale(scale);
        }
        state.window_scale.set(scale);
    });
    let body = Stack::horizontal()
        .children((
            navigation(state, handles.clone())
                .style(move |s| s.apply_if(state.is_pocket(), |s| s.display(Display::None))),
            page,
            pocket_bar(state, handles.clone()),
        ))
        .style(move |s| {
            s.size_full()
                .apply_if(state.is_pocket(), |s| s.flex_col())
                .min_width(0.0)
                .min_height(0.0)
                .background(theme::page(state.theme()))
        });
    Stack::new()
        .children((backdrop::view(state), body, resize_edges()))
        .style(|s| s.size_full())
        .on_event_cont(
            listener::LayoutChanged,
            move |_, layout: &floem::event::LayoutChanged| {
                let size = layout.new_box.size();
                if size != state.window_size.get_untracked() {
                    state.window_size.set(size);
                    let maximized = window.is_maximized();
                    if maximized != state.maximized.get_untracked() {
                        state.maximized.set(maximized);
                    }
                }
            },
        )
        .on_event_cont(listener::WindowGainedFocus, {
            let handles = handles.clone();
            move |_, _| holidays::look_again(state, &handles)
        })
        .on_event_cont(listener::WindowClosed, move |_, _| {
            actions::shutdown_ui_resources(state, &handles);
        })
        .into_any()
}

/// The strip over a screen, by which the window is moved.
fn title_bar(window: Window, state: AppState, handles: AppHandles) -> impl IntoView {
    Stack::new()
        .children((
            DragWindowArea::new().style(|s| s.size_full().absolute()),
            Stack::horizontal()
                .children((
                    Label::new(move || state.screen.get().label()).style(move |s| {
                        let pal = theme::palette(state.theme());
                        s.font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .padding_left(14.0)
                            .flex_grow(1.0f32)
                            .min_width(0.0)
                            .text_ellipsis()
                            .color(theme::rgba(pal.text_secondary))
                    }),
                    activities(state),
                    window_controls(window, state, handles),
                ))
                .style(|s| {
                    s.size_full()
                        .min_width(0.0)
                        .items_center()
                        .column_gap(8.0)
                        .pointer_events_none()
                }),
        ))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            s.width_full()
                .height(layout::TITLE_BAR_PX)
                .flex_shrink(0.0f32)
                .min_width(0.0)
                .border_bottom(1.0)
                .border_color(theme::rgba(pal.border))
        })
}

/// Whether there is room for words beside the icons.
fn has_labels(state: AppState) -> bool {
    state.nav_open()
}

fn nav_icon(screen: Screen) -> &'static str {
    match screen {
        Screen::Home => icons::HOUSE,
        Screen::Play => icons::PLAY,
        Screen::Lichess => icons::GLOBE,
        Screen::Servers => icons::SERVER,
        Screen::Analysis => icons::SEARCH,
        Screen::Review => icons::LIST_CHECKS,
        Screen::Players => icons::SWORDS,
        Screen::Learn => icons::GRADUATION_CAP,
        Screen::Repertoire => icons::BOOK,
        Screen::Tournaments => icons::TROPHY,
        Screen::Bots => icons::USER,
        Screen::Tools => icons::TIMER,
        Screen::Ateed => icons::FLAME,
        Screen::About => icons::HEART,
    }
}

/// Screens that belong together stand together.
const NAV_GROUPS: [&[Screen]; 4] = [
    &[Screen::Home],
    &[
        Screen::Play,
        Screen::Lichess,
        Screen::Servers,
        Screen::Tournaments,
        Screen::Bots,
    ],
    &[
        Screen::Learn,
        Screen::Repertoire,
        Screen::Analysis,
        Screen::Review,
        Screen::Players,
    ],
    &[Screen::Tools, Screen::Ateed],
];

/// Whether the navigation has an entry for `screen`.
pub fn leads_to(state: AppState, screen: Screen) -> bool {
    Feature::of(screen).is_none_or(|page| state.shows(page))
}

/// The column on the left that leads to every screen.
fn navigation(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let mut parts = vec![brand(state).into_any()];
    for (index, group) in NAV_GROUPS.into_iter().enumerate() {
        if index > 0 {
            let empty = move || group.iter().all(|screen| !leads_to(state, *screen));
            parts.push(
                Empty::new()
                    .style(move |s| {
                        s.apply_if(empty(), |s| s.display(Display::None))
                            .width_full()
                            .height(1.0)
                            .flex_shrink(0.0f32)
                            .margin_vert(5.0)
                            .background(theme::rgba(pal().border))
                    })
                    .into_any(),
            );
        }
        for screen in group {
            let (screen, handles) = (*screen, handles.clone());
            parts.push(
                nav_entry(
                    state,
                    nav_icon(screen),
                    screen.label(),
                    move || state.screen.get() == screen,
                    move || go_to(state, &handles, screen),
                )
                .style(move |s| s.apply_if(!leads_to(state, screen), |s| s.display(Display::None)))
                .into_any(),
            );
        }
    }
    let opened = handles.clone();
    let foot = Stack::vertical()
        .children((
            widgets::only_when(music_entry(state, handles), move || {
                state.shows(Feature::MusicKey)
            }),
            widgets::only_when(light_entry(state), move || state.shows(Feature::LightKey)),
            options_entry(state, opened),
            nav_entry(
                state,
                icons::HEART,
                Screen::About.label(),
                move || state.screen.get() == Screen::About,
                move || state.screen.set(Screen::About),
            )
            .style(move |s| {
                // The options lead there as well.
                let low = layout::nav_is_low(state.window_size.get().height);
                s.apply_if(low, |s| s.display(Display::None))
            }),
            nav_entry(
                state,
                icons::PANEL_LEFT,
                "Fold this list",
                || false,
                move || {
                    actions::update_settings(state, |settings| {
                        settings.nav_open = !settings.nav_open;
                    });
                },
            )
            .style(move |s| {
                // A narrow window has it folded anyway.
                let narrow = state.window_size.get().width < layout::NAV_LABELS_PX;
                s.apply_if(narrow, |s| s.display(Display::None))
            }),
        ))
        .style(move |s| s.width_full().row_gap(nav_row(state).1));
    Stack::vertical()
        .children((
            Scroll::new(
                Stack::vertical()
                    .children(parts)
                    .style(move |s| s.width_full().row_gap(nav_row(state).1)),
            )
            .style(|s| {
                s.width_full()
                    .flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_height(0.0)
                    .scrollbar_width(0.0)
            }),
            foot,
        ))
        .style(move |s| {
            let pal = pal();
            s.width(layout::nav_width(has_labels(state)))
                .height_full()
                .flex_shrink(0.0f32)
                .min_height(0.0)
                .padding(8.0)
                .row_gap(8.0)
                .background(theme::sheet(state.theme()))
                .border_right(1.0)
                .border_color(theme::rgba(pal.border))
                .transition(
                    floem::style::Width,
                    floem::style::Transition::ease_in_out(theme::APPEAR),
                )
        })
}

/// The navigation of a window as narrow as a phone, where the thumb is.
fn pocket_bar(state: AppState, handles: AppHandles) -> impl IntoView {
    let mut keys = Vec::new();
    for screen in NAV_GROUPS.into_iter().flatten().copied() {
        let handles = handles.clone();
        let key = nav_entry(
            state,
            nav_icon(screen),
            screen.label(),
            move || state.screen.get() == screen,
            move || go_to(state, &handles, screen),
        );
        // Home leads to these as well.
        let spare = matches!(
            screen,
            Screen::Lichess
                | Screen::Servers
                | Screen::Repertoire
                | Screen::Tournaments
                | Screen::Bots
                | Screen::Tools
                | Screen::Ateed
        );
        keys.push((key.into_any(), spare, Feature::of(screen)));
    }
    // So do the options to this one.
    keys.push((light_entry(state).into_any(), true, Some(Feature::LightKey)));
    keys.push((options_entry(state, handles).into_any(), false, None));
    let keys = keys.into_iter().map(|(key, spare, part)| {
        key.style(move |s| {
            let fits = layout::pocket_bar_has_all(state.window_size.get().width);
            s.width(layout::POCKET_KEY_PX)
                .flex_shrink(1.0f32)
                .min_width(0.0)
                .apply_if(
                    spare && !fits || part.is_some_and(|part| !state.shows(part)),
                    |s| s.display(Display::None),
                )
        })
    });
    Stack::horizontal()
        .children(keys.collect::<Vec<_>>())
        .style(move |s| {
            let pal = theme::palette(state.theme());
            s.width_full()
                .height(layout::POCKET_BAR_PX)
                .flex_shrink(0.0f32)
                .items_center()
                .justify_between()
                .column_gap(4.0)
                .padding_horiz(layout::POCKET_PAD)
                .background(theme::sheet(state.theme()))
                .border_top(1.0)
                .border_color(theme::rgba(pal.border))
                .apply_if(!state.is_pocket(), |s| s.display(Display::None))
        })
}

fn options_entry(state: AppState, handles: AppHandles) -> impl IntoView {
    nav_entry(
        state,
        icons::SETTINGS,
        "Options",
        move || state.show_options.get(),
        move || {
            let open = !state.show_options.get_untracked();
            state.show_options.set(open);
            if open {
                actions::refresh_updater_status(state, &handles);
            }
        },
    )
}

/// The height of a row of the navigation, and the gap after it.
fn nav_row(state: AppState) -> (f64, f64) {
    if state.is_pocket() {
        return (layout::POCKET_KEY_PX, 0.0);
    }
    layout::nav_row(state.window_size.get().height)
}

fn brand(state: AppState) -> impl IntoView {
    Stack::horizontal()
        .children((
            Img::new(|| updater::desktop::ICON.to_vec())
                .style(|s| s.size(26, 26).border_radius(6.0)),
            Stack::horizontal()
                .children((
                    Label::new("Mujrim").style(|s| widgets::title_face(s).font_size(16.0)),
                    Label::new("Hub").style(move |s| {
                        let pal = theme::palette(state.theme());
                        widgets::title_face(s)
                            .font_size(16.0)
                            .color(theme::rgba(pal.as_text(pal.accent)))
                    }),
                ))
                .style(move |s| {
                    s.column_gap(5.0)
                        .apply_if(!has_labels(state), |s| s.display(Display::None))
                }),
        ))
        .style(move |s| {
            s.width_full()
                .height(38.0)
                .flex_shrink(0.0f32)
                .column_gap(10.0)
                .padding_left(6.0)
                .margin_bottom(4.0)
                .items_center()
                .apply_if(layout::nav_is_low(state.window_size.get().height), |s| {
                    s.display(Display::None)
                })
        })
}

fn nav_entry(
    state: AppState,
    icon: &'static str,
    label: &'static str,
    chosen: impl Fn() -> bool + Copy + 'static,
    action: impl Fn() + 'static,
) -> impl IntoView {
    let entry = Button::new()
        .children(
            Stack::horizontal()
                .children((
                    Svg::new(icon).style(|s| s.size(17, 17).flex_shrink(0.0f32)),
                    Label::new(label).style(move |s| {
                        s.min_width(0.0)
                            .text_ellipsis()
                            .apply_if(!has_labels(state), |s| s.display(Display::None))
                    }),
                ))
                .style(|s| s.column_gap(10.0).items_center().min_width(0.0)),
        )
        .on_click(move |_| action())
        .style(move |s| {
            let pal = theme::palette(state.theme());
            widgets::entry(s, pal, chosen()).height(nav_row(state).0)
        });
    Tooltip::new(widgets::named(entry, label), move || {
        widgets::hint(state, label).style(move |s| {
            // The words are there already.
            s.apply_if(has_labels(state), |s| s.display(Display::None))
        })
    })
    .style(|s| s.width_full().flex_shrink(0.0f32))
}

/// Turns the background music on and off from wherever one is.
fn music_entry(state: AppState, handles: AppHandles) -> impl IntoView {
    Stack::new()
        .children(move || {
            let on = state.bgm_on.get();
            let (icon, label) = if on {
                (icons::MUSIC, "Music is on")
            } else {
                (icons::MUSIC_OFF, "Music is off")
            };
            let handles = handles.clone();
            nav_entry(
                state,
                icon,
                label,
                || false,
                move || music::switch(state, &handles, !on),
            )
        })
        .style(|s| s.width_full())
}

/// Switches between dark and light, whatever was chosen before.
fn light_entry(state: AppState) -> impl IntoView {
    Stack::new()
        .children(move || {
            let light = state.theme().light;
            let (icon, label, other) = if light {
                (icons::MOON, "Dark mode", Appearance::Dark)
            } else {
                (icons::SUN, "Light mode", Appearance::Light)
            };
            nav_entry(
                state,
                icon,
                label,
                || false,
                move || actions::update_settings(state, |settings| settings.appearance = other),
            )
        })
        .style(|s| s.width_full())
}

/// Shows a screen and brings what it lists up to date.
pub fn go_to(state: AppState, handles: &AppHandles, screen: Screen) {
    match screen {
        Screen::Home
        | Screen::Play
        | Screen::Servers
        | Screen::Analysis
        | Screen::Tools
        | Screen::Ateed
        | Screen::About => state.screen.set(screen),
        Screen::Review => actions::open_review(state, handles),
        Screen::Players => players::open_screen(state, handles),
        Screen::Lichess => lichess::open_screen(state, handles),
        Screen::Bots => likeness::open_screen(state, handles),
        Screen::Learn => learn::refresh(state.open(screen), handles),
        Screen::Repertoire => openings::refresh(state.open(screen), handles),
        Screen::Tournaments => events::open_screen(state, handles),
    }
}

/// What goes on while another screen is in front. Pressing it leads there.
fn activities(state: AppState) -> impl IntoView {
    Stack::horizontal()
        .children((
            activity(state, Screen::Lichess, move || lichess::activity(state)),
            activity(state, Screen::Servers, move || servers::activity(state)),
            activity(state, Screen::Tournaments, move || event_progress(state)),
            activity(state, Screen::Bots, move || likeness::activity(state)),
            activity(state, Screen::Ateed, move || job_progress(state)),
        ))
        .style(|s| s.column_gap(4.0).items_center().flex_shrink(0.0f32))
}

pub fn event_progress(state: AppState) -> Option<String> {
    if state.event_news.get() {
        return Some("Event finished".to_owned());
    }
    state.tournament_snapshot.with(|snap| {
        snap.running.then(|| {
            let word = if snap.paused { "Paused" } else { "Event" };
            format!(
                "{word} {}/{}",
                snap.unique_played_count(),
                snap.planned_games()
            )
        })
    })
}

/// The training run, the test or the download that is under way, whichever matters most.
pub fn job_progress(state: AppState) -> Option<String> {
    use updater::progress::JobKind;
    let develop = state.develop;
    let percent = |fraction: f32| format!("{:.0} %", fraction * 100.0);
    let training = develop.runs.with(|runs| {
        let run = runs.iter().find(|run| run.trainer.is_some())?;
        Some(format!("Training {}", percent(run.fraction())))
    });
    let test = || {
        develop.test.with(|test| {
            let test = test.as_ref()?;
            Some(format!("Test {}/{}", test.tally.games(), test.planned()))
        })
    };
    let download = || {
        develop
            .download
            .with(|now| Some(format!("Download {}", percent(now.as_ref()?.fraction()))))
    };
    let own = || {
        let job = match state.ateed.telemetry_kind.get() {
            Some(JobKind::Fetch) => "Download",
            Some(JobKind::Datagen) => "Self-play",
            _ => "Positions",
        };
        let running = state.ateed.running.get();
        running.then(|| format!("{job} {}", percent(state.ateed.progress.get())))
    };
    let tuning = || {
        let busy = develop.tuning.drills;
        busy.with(|drills| drill::running(drills).map(|_| "Fine-tuning".to_owned()))
    };
    training
        .or_else(tuning)
        .or_else(test)
        .or_else(download)
        .or_else(own)
}

fn activity(
    state: AppState,
    screen: Screen,
    progress: impl Fn() -> Option<String> + Copy + 'static,
) -> impl IntoView {
    let name = match screen {
        Screen::Ateed => "Show the running job",
        Screen::Lichess => "Show Lichess",
        Screen::Bots => "Show the bots",
        Screen::Servers => "Show the server",
        _ => "Show the running event",
    };
    // A narrow window shows the light alone.
    let roomy = move || state.window_size.get().width >= layout::STACKING_PX;
    let button = Button::new()
        .children(
            Stack::horizontal()
                .children((
                    Empty::new().style(move |s| {
                        let pal = theme::palette(state.theme());
                        s.size(8.0, 8.0)
                            .border_radius(4.0)
                            .background(theme::rgba(pal.tone(Tone::Running)))
                    }),
                    Label::new(move || progress().unwrap_or_default()).style(move |s| {
                        s.font_size(12.0)
                            .apply_if(!roomy(), |s| s.display(Display::None))
                    }),
                ))
                .style(move |s| {
                    s.column_gap(6.0)
                        .items_center()
                        .padding_horiz(if roomy() { 8.0 } else { 5.0 })
                        .padding_vert(6.0)
                }),
        )
        .on_click(move |_| {
            if screen == Screen::Tournaments {
                state.event_news.set(false);
                state.event_setup.set(false);
            }
            state.screen.set(screen);
        })
        .style(move |s| {
            let pal = theme::palette(state.theme());
            widgets::choice(s, pal, false, Color::TRANSPARENT)
                .border(0.0)
                .border_radius(theme::RADIUS_ROW)
                .pointer_events_auto()
                .apply_if(progress().is_none(), |s| s.display(Display::None))
        });
    widgets::named(button, name)
}

/// The buttons beside the board of a screen.
pub fn screen_tools(state: AppState, handles: AppHandles) -> impl IntoView {
    let flip = widgets::icon_button(state, icons::ARROW_UP_DOWN, "Flip the board", move || {
        actions::flip_board(state)
    })
    .into_any();
    let share = {
        let handles = handles.clone();
        widgets::icon_button(state, icons::SHARE, "Share", move || {
            share::open(state, &handles)
        })
        .into_any()
    };
    let tools = match state.board.screen {
        Screen::Play => {
            vec![
                widgets::icon_button(state, icons::PLUS, "New game", move || {
                    state.play_setup.set(true)
                })
                .into_any(),
                flip,
                widgets::icon_button_with(
                    state,
                    icons::FLAG,
                    "Resign",
                    move || {
                        let playing = state.board.game.with_untracked(|game| {
                            game.as_ref().is_some_and(|game| !game.game_over)
                        });
                        if playing {
                            state.confirm.set(Some(Confirm::Resign));
                        } else {
                            state
                                .board
                                .status
                                .set("There is no game to resign.".to_owned());
                        }
                    },
                    |s, pal| {
                        // Its colour warns only when it is about to be pressed.
                        let danger = theme::rgba(pal.tone(Tone::Failed));
                        s.hover(move |s| {
                            widgets::content_color(s, theme::rgba(GuiPalette::ON_ACCENT))
                                .background(danger)
                                .border_color(danger)
                        })
                    },
                )
                .into_any(),
                share,
                record_button(state, handles).into_any(),
            ]
        }
        screen @ (Screen::Lichess | Screen::Servers) => {
            let resign = widgets::only_when(
                widgets::icon_button(state, icons::FLAG, "Resign", move || {
                    state.confirm.set(Some(Confirm::ResignOn(screen)));
                }),
                move || remote::is_playing_on(state, screen),
            );
            vec![flip, resign.into_any(), share]
        }
        Screen::Analysis | Screen::Review => vec![
            flip,
            share,
            widgets::icon_button(state, icons::CLIPBOARD, "Save as PGN", move || {
                actions::export_pgn(state)
            })
            .into_any(),
        ],
        Screen::Learn | Screen::Repertoire => vec![flip, share],
        Screen::Home
        | Screen::Tournaments
        | Screen::Bots
        | Screen::Players
        | Screen::Tools
        | Screen::Ateed
        | Screen::About => Vec::new(),
    };
    Stack::vertical().children(tools).style(move |s| {
        s.gap(8.0)
            .items_center()
            .flex_shrink(0.0f32)
            // Under the board of a phone they stand side by side.
            .apply_if(state.is_pocket(), |s| {
                s.flex_row().width_full().justify_center()
            })
    })
}

/// Records the board as a film. Its icon is lit while it does.
fn record_button(state: AppState, handles: AppHandles) -> impl IntoView {
    widgets::icon_button_with(
        state,
        icons::CIRCLE,
        "Record the board",
        move || files::toggle_recording(state, &handles),
        move |s, pal| {
            let recording = state.recording_label.get() != "Record";
            s.apply_if(recording, |s| {
                widgets::content_color(s, theme::rgba(pal.tone(Tone::Failed)))
            })
        },
    )
}

fn window_controls(window: Window, state: AppState, handles: AppHandles) -> impl IntoView {
    Stack::horizontal()
        .children((
            icon_btn(state, icons::MINUS, "Minimize", 12.0, move || {
                window.set_minimized(true)
            }),
            icon_btn(state, icons::SQUARE, "Maximize", 12.0, move || {
                window.toggle_maximized()
            }),
            icon_btn(state, icons::X, "Close", 12.0, move || {
                actions::shutdown_ui_resources(state, &handles);
                window.close();
            }),
        ))
        .style(|s| {
            s.column_gap(2.0)
                .padding_right(8.0)
                .items_center()
                .flex_shrink(0.0f32)
        })
}

fn icon_btn(
    state: AppState,
    icon: &'static str,
    name: &'static str,
    size: f64,
    action: impl Fn() + 'static,
) -> impl IntoView {
    let button = Button::new()
        .children(Svg::new(icon).style(move |s| s.size(size, size)))
        .on_click(move |_| action())
        .style(move |s| {
            let pal = theme::palette(state.theme());
            widgets::content_color(s, theme::rgba(pal.text_secondary))
                .size(28, 24)
                .background(Color::TRANSPARENT)
                .border(0.0)
                .items_center()
                .justify_center()
                .hover(|s| {
                    widgets::content_color(s, theme::rgba(pal.text_primary))
                        .background(theme::rgba(pal.panel))
                })
                .pointer_events_auto()
        });
    widgets::named(button, name)
}

fn resize_edges() -> impl IntoView {
    let edge = |dir: ResizeDirection, style: fn(floem::style::Style) -> floem::style::Style| {
        DragResizeWindowArea::new(dir)
            .style(move |s| style(s.absolute().z_index(20).pointer_events_auto()))
    };
    Stack::new()
        .children((
            edge(ResizeDirection::North, |s| {
                s.inset_top(0).width_full().height(4)
            }),
            edge(ResizeDirection::South, |s| {
                s.inset_bottom(0).width_full().height(6)
            }),
            edge(ResizeDirection::West, |s| {
                s.inset_left(0).height_full().width(6)
            }),
            edge(ResizeDirection::East, |s| {
                s.inset_right(0).height_full().width(6)
            }),
            edge(ResizeDirection::NorthWest, |s| {
                s.inset_top(0).inset_left(0).size(10, 10)
            }),
            edge(ResizeDirection::NorthEast, |s| {
                s.inset_top(0).inset_right(0).size(10, 10)
            }),
            edge(ResizeDirection::SouthWest, |s| {
                s.inset_bottom(0).inset_left(0).size(10, 10)
            }),
            edge(ResizeDirection::SouthEast, |s| {
                s.inset_bottom(0).inset_right(0).size(10, 10)
            }),
        ))
        .style(|s| s.size_full().absolute().pointer_events_none())
}
