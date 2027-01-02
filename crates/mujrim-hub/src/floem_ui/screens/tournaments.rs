//! Tournaments: the setup of an engine event, its boards and its results.

use std::path::Path;
use std::rc::Rc;

use floem::prelude::*;
use floem::taffy::style::{Display, FlexWrap, Overflow};
use mujrim_study::tournament::TournamentFormat;

use crate::app_core::crosstable::{CrossRow, cell_text, crosstable, points_text};
use crate::app_core::engine_check::EngineHealth;
use crate::app_core::layout::{self, EventTab};
use crate::app_core::likeness::Double;
use crate::app_core::logic;
use crate::app_core::palette::{GuiPalette, Tone};
use crate::app_core::score::score_text;
use crate::app_core::tournament_arena::{self, ArenaSlot, ArenaSlotPhase, Grid};
use crate::app_core::tournament_live::{
    EventPhase, LiveTournamentSnapshot, PlayedGame, PlayedGames, StandingRow, games_per_match,
    now_unix_ms,
};
use crate::app_core::tournament_results;
use crate::app_core::tournament_setup::{self, TimeControlPreset, duration_text};

use super::super::confirm::Confirm;
use super::super::state::{AppHandles, AppState};
use super::super::{
    actions, board, dock, engine_checks, eval_graph, events, passage, theme, widgets,
};
use super::workspace;

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    let fill = |s: floem::style::Style, shown: bool| {
        s.size_full()
            .min_width(0.0)
            .min_height(0.0)
            .apply_if(!shown, |s| s.display(Display::None))
    };
    let pages = Stack::new()
        .children((
            setup_page(state, handles.clone()).style(move |s| fill(s, state.event_setup.get())),
            event_page(state, handles).style(move |s| fill(s, !state.event_setup.get())),
        ))
        .style(|s| s.size_full().min_width(0.0).min_height(0.0));
    passage::arrives(state, move || state.event_setup.get(), pages)
        .style(|s| s.size_full().min_width(0.0).min_height(0.0))
}

fn palette(state: AppState) -> impl Fn() -> GuiPalette + Copy + 'static {
    move || theme::palette(state.theme())
}

fn quiet(state: AppState, text: impl Fn() -> String + 'static) -> Label {
    let pal = palette(state);
    Label::new(text).style(move |s| {
        s.font_size(12.0)
            .min_width(0.0)
            .text_wrap()
            .color(theme::rgba(pal().text_secondary))
    })
}

// --- Setup ---------------------------------------------------------------------------------

fn setup_page(state: AppState, handles: AppHandles) -> impl IntoView {
    let panel = |view| {
        widgets::card(state, view).style(|s| {
            s.width(360.0)
                .min_width(280.0)
                .flex_grow(1.0f32)
                .row_gap(12.0)
        })
    };
    let settings = Stack::vertical()
        .children((
            Stack::vertical()
                .children((
                    widgets::heading("New event", 28.0),
                    quiet(state, || {
                        "Engines play each other on real clocks, and the results are kept."
                            .to_owned()
                    }),
                ))
                .style(move |s| s.width_full().max_width(state.page_width()).row_gap(4.0)),
            Stack::horizontal()
                .children((
                    panel(field_card(state, handles.clone()).into_any()),
                    panel(rules_card(state).into_any()),
                ))
                .style(move |s| {
                    s.width_full()
                        .max_width(state.page_width())
                        .column_gap(24.0)
                        .row_gap(16.0)
                        .flex_wrap(FlexWrap::Wrap)
                        .items_stretch()
                        .justify_center()
                }),
            widgets::card(
                state,
                Stack::vertical().children((
                    widgets::section_label("Previous events", palette(state)),
                    history(state, handles.clone()),
                )),
            )
            .style(move |s| s.max_width(state.page_width())),
        ))
        .style(move |s| {
            s.width_full()
                .min_width(0.0)
                .items_center()
                .padding(state.page_margin())
                .row_gap(16.0)
        });
    Stack::vertical().children((
        widgets::filling_scroll(settings).style(|s| s.flex_basis(0.0)),
        start_bar(state, handles),
    ))
}

fn field_card(state: AppState, handles: AppHandles) -> impl IntoView {
    let again = handles.clone();
    Stack::vertical().children((
        Stack::horizontal()
            .children((
                widgets::section_label("Engines", palette(state)),
                widgets::ghost_button(state, "Check again", move || {
                    engine_checks::check_again(state, &again)
                }),
            ))
            .style(|s| s.width_full().items_center().justify_between()),
        Stack::new()
            .children(move || {
                if !state.event_setup.get() {
                    return Empty::new().into_any();
                }
                let engines = state.installed.get().engines.clone();
                if engines.is_empty() {
                    return quiet(state, || {
                        "No engines were found. Put engine programs into the engines folder \
                         beside the app, then open this page again."
                            .to_owned()
                    })
                    .into_any();
                }
                let bots = state.likeness.known.get();
                let bot_at = |path: &str| {
                    let all = bots.iter();
                    all.into_iter()
                        .find(|bot| bot.path() == Path::new(path))
                        .cloned()
                };
                let (people, programs): (Vec<_>, Vec<_>) = engines
                    .into_iter()
                    .map(|engine| (bot_at(&engine.path.to_string_lossy()), engine))
                    .partition(|(bot, _)| bot.is_some());
                let mut rows = Vec::new();
                if !people.is_empty() {
                    let title = widgets::quiet(state, || "Bots that play like people".to_owned());
                    rows.push(title.into_any());
                }
                let between = !people.is_empty() && !programs.is_empty();
                for (bot, engine) in people {
                    rows.push(engine_row(state, engine, bot).into_any());
                }
                if between {
                    rows.push(widgets::quiet(state, || "Programs".to_owned()).into_any());
                }
                for (_, engine) in programs {
                    rows.push(engine_row(state, engine, None).into_any());
                }
                Stack::vertical()
                    .children(rows)
                    .style(|s| s.width_full().row_gap(4.0))
                    .into_any()
            })
            .style(|s| s.width_full().min_width(0.0)),
    ))
}

fn engine_row(
    state: AppState,
    engine: crate::app_core::engine::QuickTournamentEngine,
    bot: Option<Double>,
) -> impl IntoView {
    let pal = palette(state);
    let path = engine.path;
    let extra = bot.map_or_else(
        || Empty::new().into_any(),
        |bot| {
            // The clock of the event decides which of their games it plays like.
            let speed = move || {
                state
                    .tournament_setup
                    .with(|setup| setup.time_control.speed())
            };
            quiet(state, move || bot.in_a_game_of(speed()))
                .style(|s| s.padding_left(28.0))
                .into_any()
        },
    );
    let chosen = {
        let path = path.clone();
        move || {
            state
                .tournament_setup
                .with(|setup| logic::engine_is_selected(&setup.selected_engine_paths, &path))
        }
    };
    let health = {
        let path = path.clone();
        move || state.engine_health.with(|known| known.get(&path).cloned())
    };
    let broken = {
        let health = health.clone();
        move || matches!(health(), Some(EngineHealth::Failed(_)))
    };
    Stack::horizontal()
        .children((
            Stack::vertical()
                .children((
                    widgets::check_row(state, engine.name, chosen, move |_| {
                        state.tournament_setup.update(|setup| {
                            logic::toggle_engine_selection(
                                &mut setup.selected_engine_paths,
                                path.clone(),
                            );
                            setup.sanitize_for_gui();
                        });
                    }),
                    extra,
                ))
                .style(|s| s.flex_grow(1.0f32).flex_basis(0.0).min_width(0.0)),
            Label::new(move || health().map_or_else(String::new, |health| health.text())).style(
                move |s| {
                    let pal = pal();
                    let color = if broken() {
                        theme::tone(&pal, Tone::Failed)
                    } else {
                        theme::rgba(pal.text_secondary)
                    };
                    s.font_size(12.0)
                        .min_width(0.0)
                        .max_width(60.0.pct())
                        .text_wrap()
                        .color(color)
                },
            ),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .items_center()
                .column_gap(12.0)
        })
}

/// Games of a pairing. Both engines get each colour equally often.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GamesPerPairing(u32);

impl std::fmt::Display for GamesPerPairing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} games", games_per_match(self.0))
    }
}

fn rules_card(state: AppState) -> impl IntoView {
    let setup = state.tournament_setup;
    let change = move |edit: &dyn Fn(&mut tournament_setup::TournamentSetup)| {
        setup.update(|setup| {
            edit(setup);
            setup.sanitize_for_gui();
        });
    };
    Stack::vertical().children((
        widgets::section_label("Rules", palette(state)),
        widgets::text_row(state, "Name", state.tournament_event),
        widgets::picker_row(
            state,
            "Format",
            move || setup.with(|setup| setup.format),
            TournamentFormat::ALL,
            move |format| change(&|setup| setup.format = format),
        ),
        widgets::stepper_row(
            state,
            "Swiss rounds",
            "",
            move || setup.with(|setup| setup.swiss_rounds as i32),
            move |rounds| change(&|setup| setup.swiss_rounds = rounds.max(1) as u32),
            1,
            16,
        )
        .style(move |s| {
            s.apply_if(
                setup.with(|setup| setup.format != TournamentFormat::Swiss),
                |s| s.display(Display::None),
            )
        }),
        widgets::picker_row(
            state,
            "Time for each engine",
            move || setup.with(|setup| setup.time_control),
            TimeControlPreset::ALL,
            move |time| change(&|setup| setup.time_control = time),
        ),
        widgets::picker_row(
            state,
            "Games per pairing",
            move || GamesPerPairing(setup.with(|setup| setup.games_per_encounter)),
            [1, 2, 3, 5, 10, 25, 50].map(GamesPerPairing),
            move |games| change(&|setup| setup.games_per_encounter = games.0),
        ),
        widgets::stepper_row(
            state,
            "Games at a time",
            "",
            move || setup.with(|setup| setup.concurrency as i32),
            move |boards| change(&|setup| setup.concurrency = boards.max(1) as u32),
            1,
            tournament_setup::detected_safe_games() as i32,
        ),
        quiet(state, move || {
            let most = setup.with(tournament_setup::max_simultaneous_games);
            format!("This computer and this field allow up to {most} at a time.")
        }),
        widgets::toggle_row(
            state,
            "Start from varied openings",
            move || setup.with(|setup| setup.varied_openings),
            move |on| change(&|setup| setup.varied_openings = on),
        ),
        widgets::toggle_row(
            state,
            "End decided games early",
            move || setup.with(|setup| setup.adjudicate),
            move |on| change(&|setup| setup.adjudicate = on),
        ),
        widgets::memory_row(
            state,
            "Table of each engine",
            move || setup.with(|setup| setup.hash_mb as i32),
            move |hash| change(&|setup| setup.hash_mb = hash.max(1) as u32),
            tournament_setup::most_hash_mb(1) as i32,
        ),
        widgets::stepper_row(
            state,
            "Threads for each engine",
            "",
            move || setup.with(|setup| setup.engine_threads as i32),
            move |threads| change(&|setup| setup.engine_threads = threads.max(1) as u32),
            1,
            tournament_setup::most_threads(1) as i32,
        ),
        widgets::text_row(state, "Place (optional)", state.tournament_site),
    ))
}

/// Whether an engine of the field failed its check.
fn has_broken_engine(state: AppState) -> bool {
    state.engine_health.with(|known| {
        state.tournament_setup.with(|setup| {
            setup
                .selected_engine_paths
                .iter()
                .any(|path| matches!(known.get(path), Some(EngineHealth::Failed(_))))
        })
    })
}

/// What is about to start, and the button for it. It stays in sight.
fn start_bar(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = palette(state);
    let running = move || state.tournament_snapshot.with(|snap| snap.running);
    let ready = move || {
        !running()
            && !state.event_waits.get()
            && !has_broken_engine(state)
            && state
                .tournament_setup
                .with(|setup| setup.validate().is_ok())
    };
    let has_event = move || {
        state
            .tournament_snapshot
            .with(|snap| snap.phase() != EventPhase::None)
    };
    Stack::horizontal()
        .children((
            Label::new(move || {
                let problem = state.tournament_status.get();
                if running() {
                    "An event is running. Stop it before starting another one.".to_owned()
                } else if has_broken_engine(state) {
                    "One of the chosen engines does not work here. Switch it off to start."
                        .to_owned()
                } else if problem.is_empty() {
                    state.tournament_setup.with(|setup| setup.summary())
                } else {
                    problem
                }
            })
            .style(|s| {
                s.font_size(14.0)
                    .font_bold()
                    .min_width(0.0)
                    .flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .text_wrap()
            }),
            widgets::ghost_button(state, "Back to the event", move || {
                state.event_setup.set(false)
            })
            .style(move |s| s.apply_if(!has_event(), |s| s.display(Display::None))),
            widgets::primary_button_when(state, "Start event", ready, move || {
                events::start(state, &handles)
            })
            .style(|s| s.min_width(160.0).height(44.0).font_size(14.0)),
        ))
        .style(move |s| {
            let pal = pal();
            s.width_full()
                .flex_shrink(0.0f32)
                .padding(12.0)
                .column_gap(12.0)
                .items_center()
                .background(theme::sheet(state.theme()))
                .color(theme::rgba(pal.text_primary))
                .border_top(1.0)
                .border_color(theme::rgba(pal.border))
        })
}

fn history(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = palette(state);
    let running = Memo::new(move |_| {
        let live = state
            .tournament_snapshot
            .with(|snap| snap.phase().is_live());
        state.current_tournament_id.get().filter(|_| live)
    });
    let lines = Memo::new(move |_| {
        let now = i64::try_from(now_unix_ms() / 1000).unwrap_or(i64::MAX);
        state.tournament_history.with(|events| {
            events
                .iter()
                .map(|event| {
                    let about = format!(
                        "{} · {} · {}",
                        event.format,
                        logic::event_progress_text(
                            event,
                            running.with(|id| id.as_ref() == Some(&event.id))
                        ),
                        logic::age_text(event.created_at, now)
                    );
                    (event.id.clone(), event.name.clone(), about)
                })
                .collect::<Vec<_>>()
        })
    });
    Stack::new()
        .children(move || {
            let lines = lines.get();
            if lines.is_empty() {
                return quiet(state, || "Events you start are listed here.".to_owned()).into_any();
            }
            let rows = lines
                .into_iter()
                .map(|(id, name, about)| {
                    let shown = {
                        let id = id.clone();
                        move || {
                            state
                                .current_tournament_id
                                .with(|open| open.as_ref() == Some(&id))
                        }
                    };
                    let open = {
                        let (handles, id) = (handles.clone(), id.clone());
                        move || events::open_event(state, &handles, &id)
                    };
                    let asked = Confirm::DeleteEvent {
                        id,
                        name: name.clone(),
                    };
                    Stack::horizontal()
                        .children((
                            Button::new()
                                .children(
                                    Stack::vertical()
                                        .children((
                                            Label::new(name).style(|s| {
                                                s.font_size(13.0)
                                                    .font_bold()
                                                    .min_width(0.0)
                                                    .text_ellipsis()
                                            }),
                                            Label::new(about).style(|s| {
                                                s.font_size(12.0).min_width(0.0).text_wrap()
                                            }),
                                        ))
                                        .style(|s| s.width_full().min_width(0.0).row_gap(2.0)),
                                )
                                .on_click(move |_| open())
                                .style(move |s| {
                                    let pal = pal();
                                    widgets::choice(s, pal, shown(), theme::rgba(pal.bg))
                                        .flex_grow(1.0f32)
                                        .flex_basis(0.0)
                                        .min_width(0.0)
                                        .padding(8.0)
                                        .border(0.0)
                                        .border_radius(10.0)
                                }),
                            widgets::ghost_button(state, "Delete", move || {
                                state.confirm.set(Some(asked.clone()))
                            }),
                        ))
                        .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center())
                })
                .collect::<Vec<_>>();
            Stack::vertical()
                .children(rows)
                .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
                .into_any()
        })
        .style(|s| s.width_full().min_width(0.0))
}

// --- Event ---------------------------------------------------------------------------------

fn event_page(state: AppState, handles: AppHandles) -> impl IntoView {
    Stack::vertical().children((
        header(state, handles.clone()),
        Stack::new()
            .children(workspace::workspace(
                state,
                handles.clone(),
                None,
                sidebar(state, handles.clone()),
            ))
            .style(move |s| {
                // On a phone the tables take the place of the board.
                let covered = state.is_pocket() && state.dock_open.get();
                s.width_full()
                    .flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_height(0.0)
                    .apply_if(covered, |s| s.display(Display::None))
            }),
        dock::bottom_dock(state, results(state, handles)),
    ))
}

/// The line at the top of an event.
#[derive(Clone, Debug, PartialEq)]
struct Head {
    phase: EventPhase,
    progress: String,
    fraction: f32,
}

fn head(state: AppState) -> Head {
    let rules_time = |left| state.event_rules.with(|rules| rules.time_for(left));
    state.tournament_snapshot.with(|snap| {
        let phase = snap.phase();
        let left = snap.remaining_games();
        let mut progress = snap.progress_text();
        if left > 0 && matches!(phase, EventPhase::Running | EventPhase::Paused) {
            let time = snap
                .time_left(now_unix_ms())
                .unwrap_or_else(|| rules_time(left));
            progress = format!("{progress} · about {} left", duration_text(time));
        }
        Head {
            phase,
            progress,
            fraction: snap.progress_fraction(),
        }
    })
}

fn header(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = palette(state);
    let head = Memo::new(move |_| head(state));
    let phase = Memo::new(move |_| head.with(|head| head.phase));
    let title = Stack::vertical()
        .children((
            Stack::horizontal()
                .children((
                    Label::new(move || state.event_rules.with(|rules| rules.event.clone())).style(
                        |s| {
                            widgets::title_face(s)
                                .font_size(20.0)
                                .min_width(0.0)
                                .text_ellipsis()
                        },
                    ),
                    Label::new(move || phase.get().label()).style(move |s| {
                        let pal = pal();
                        s.color(theme::tone(&pal, phase.get().tone()))
                            .background(theme::rgba(pal.panel))
                            .font_size(12.0)
                            .font_bold()
                            .padding_horiz(8.0)
                            .padding_vert(4.0)
                            .border_radius(8.0)
                            .flex_shrink(0.0f32)
                    }),
                ))
                .style(|s| s.column_gap(12.0).items_center().min_width(0.0)),
            Label::new(move || {
                let progress = head.with(|head| head.progress.clone());
                [progress, state.tournament_status.get()]
                    .into_iter()
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ")
            })
            .style(move |s| {
                s.font_size(12.0)
                    .min_width(0.0)
                    .text_wrap()
                    .color(theme::rgba(pal().text_secondary))
            }),
        ))
        .style(|s| {
            s.flex_grow(1.0f32)
                .flex_basis(240.0)
                .min_width(0.0)
                .row_gap(4.0)
        });
    let buttons = Stack::new()
        .children(move || header_buttons(state, &handles, phase.get()))
        .style(|s| s.flex_shrink(0.0f32));
    Stack::vertical()
        .children((
            Stack::horizontal().children((title, buttons)).style(|s| {
                s.width_full()
                    .min_width(0.0)
                    .column_gap(12.0)
                    .row_gap(8.0)
                    .items_center()
                    .flex_wrap(FlexWrap::Wrap)
            }),
            widgets::progress_bar(
                state,
                move || phase.get().tone(),
                move || head.with(|head| head.fraction),
            ),
        ))
        .style(move |s| {
            let pal = pal();
            s.width_full()
                .min_width(0.0)
                .flex_shrink(0.0f32)
                .padding_horiz(16.0)
                .padding_vert(8.0)
                .row_gap(4.0)
                .background(theme::sheet(state.theme()))
                .color(theme::rgba(pal.text_primary))
                .border_bottom(1.0)
                .border_color(theme::rgba(pal.border))
        })
}

/// The steps an event offers now. One of them stands out.
fn header_buttons(
    state: AppState,
    handles: &AppHandles,
    phase: EventPhase,
) -> impl IntoView + use<> {
    let main = |label, act: fn(AppState, &AppHandles)| {
        let handles = handles.clone();
        widgets::primary_button(state, label, move || act(state, &handles)).into_any()
    };
    let other = |label, act: fn(AppState, &AppHandles)| {
        let handles = handles.clone();
        widgets::ghost_button(state, label, move || act(state, &handles)).into_any()
    };
    let stop: fn(AppState, &AppHandles) = |state, _| state.confirm.set(Some(Confirm::StopEvent));
    let mut buttons = match phase {
        EventPhase::Running => vec![other("Stop…", stop), other("Pause", events::pause)],
        EventPhase::Paused => vec![other("Stop…", stop), main("Resume", events::go_on)],
        EventPhase::Stopping => Vec::new(),
        EventPhase::Interrupted => vec![
            other("New event", events::open_setup),
            main("Resume event", events::resume_interrupted),
        ],
        EventPhase::None | EventPhase::Stopped | EventPhase::Finished => {
            vec![main("New event", events::open_setup)]
        }
    };
    if phase == EventPhase::Finished {
        let field = state
            .tournament_snapshot
            .with_untracked(|snap| snap.standings.len());
        for (place, size) in tournament_results::follow_up_sizes(field)
            .into_iter()
            .enumerate()
        {
            let handles = handles.clone();
            buttons.insert(
                place,
                widgets::ghost_button(state, format!("New event with the top {size}"), move || {
                    events::set_up_follow_up(state, &handles, size)
                })
                .into_any(),
            );
        }
    }
    Stack::horizontal().children(buttons).style(|s| {
        s.column_gap(8.0)
            .row_gap(8.0)
            .items_center()
            .flex_wrap(FlexWrap::Wrap)
    })
}

fn sidebar(state: AppState, handles: AppHandles) -> impl IntoView {
    let one_game = Memo::new(move |_| !events::shows_grid(state));
    let watched = Memo::new(move |_| events::watched_game(state));
    // The boards come back by themselves when the game that was watched ends.
    let away = move || {
        !events::shows_grid(state)
            && (state.selected_tournament_game_id.get().is_some()
                || state.focused_live_key.get().is_some())
    };
    let live = move || {
        state
            .tournament_snapshot
            .with(|snap| snap.phase().is_live())
    };
    Stack::vertical()
        .children((
            Stack::horizontal()
                .children((
                    widgets::ghost_button(state, "Back to the live boards", {
                        let handles = handles.clone();
                        move || events::back_to_live(state, &handles)
                    })
                    .style(move |s| s.apply_if(!(live() && away()), |s| s.display(Display::None))),
                    widgets::ghost_button(state, "Stop this game…", move || {
                        if let Some(key) = watched.get_untracked() {
                            state.confirm.set(Some(Confirm::StopGame(key)));
                        }
                    })
                    .style(move |s| {
                        s.apply_if(watched.with(Option::is_none), |s| s.display(Display::None))
                    }),
                    widgets::ghost_button(state, "Review this game", {
                        let handles = handles.clone();
                        move || actions::review_this_game(state, &handles)
                    })
                    .style(move |s| {
                        s.apply_if(state.selected_tournament_game_id.get().is_none(), |s| {
                            s.display(Display::None)
                        })
                    }),
                ))
                .style(|s| {
                    s.width_full()
                        .column_gap(8.0)
                        .row_gap(8.0)
                        .flex_wrap(FlexWrap::Wrap)
                }),
            workspace::pane_title("Standings"),
            standings(state),
            Stack::vertical()
                .children((
                    workspace::pane_title("Moves"),
                    workspace::move_list(state, handles.clone()),
                    workspace::ply_nav(state, handles.clone()),
                    eval_graph::score_graph(state, handles.clone()),
                ))
                .style(move |s| {
                    s.width_full()
                        .row_gap(8.0)
                        .apply_if(!one_game.get(), |s| s.display(Display::None))
                }),
            workspace::pane_title("Save the games"),
            widgets::results_export_bar(state, handles.clone()),
            workspace::pane_title("Previous events"),
            history(state, handles),
        ))
        .style(|s| s.flex_col().row_gap(12.0))
}

/// Rank, name, score and strength of every engine.
fn standings(state: AppState) -> impl IntoView {
    let pal = palette(state);
    let rows = Memo::new(move |_| {
        state
            .tournament_snapshot
            .with(|snap| snap.standings.clone())
    });
    Stack::new()
        .children(move || {
            let rows = rows.get();
            let list = rows
                .into_iter()
                .map(|row| {
                    let score = row.score();
                    let record = row.record();
                    let elo = row.elo.to_string();
                    let line = |left: String, right: String, size: f32, strong: bool| {
                        Stack::horizontal()
                            .children((
                                Label::new(left)
                                    .style(|s| s.flex_grow(1.0f32).min_width(0.0).text_ellipsis()),
                                Label::new(right).style(|s| s.flex_shrink(0.0f32)),
                            ))
                            .style(move |s| {
                                let pal = pal();
                                let s = s.width_full().column_gap(8.0).font_size(size);
                                if strong {
                                    s.font_bold().color(theme::rgba(pal.text_primary))
                                } else {
                                    s.color(theme::rgba(pal.text_secondary))
                                }
                            })
                    };
                    Stack::vertical()
                        .children((
                            line(format!("{}. {}", row.rank, row.name), score, 13.0, true),
                            line(record, elo, 12.0, false),
                        ))
                        .style(move |s| {
                            s.width_full()
                                .min_width(0.0)
                                .padding(8.0)
                                .row_gap(2.0)
                                .border_radius(8.0)
                                .background(theme::rgba(pal().panel))
                        })
                })
                .collect::<Vec<_>>();
            Stack::vertical()
                .children(list)
                .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
        })
        .style(|s| s.width_full().min_width(0.0))
}

// --- Live boards ---------------------------------------------------------------------------

pub fn live_grid(state: AppState, handles: AppHandles) -> impl IntoView {
    let boards = Memo::new(move |_| {
        tournament_arena::arena_slot_count(state.event_rules.with(|rules| rules.concurrency))
    });
    let room = RwSignal::new((0.0, 0.0));
    let grid = Memo::new(move |_| {
        let (width, height) = room.get();
        Grid::fit(boards.get(), width, height)
    });
    let tiles = Stack::new()
        .children(move || {
            (0..boards.get())
                .map(|slot| live_tile(state, handles.clone(), slot, grid).into_any())
                .collect::<Vec<_>>()
        })
        .style(move |s| {
            let (width, height) = grid.get().extent(boards.get());
            s.width(width)
                .height(height)
                .flex_shrink(0.0f32)
                .flex_wrap(FlexWrap::Wrap)
                .align_content(floem::taffy::AlignContent::START)
                .gap(tournament_arena::TILE_GAP)
        });
    Scroll::new(Stack::new().children(tiles).style(move |s| {
        s.width_full()
            .min_height(room.get().1)
            .items_center()
            .justify_center()
    }))
    .style(|s| {
        s.width_full()
            .flex_grow(1.0f32)
            .flex_basis(0.0)
            .min_width(0.0)
            .min_height(0.0)
    })
    .on_event_cont(
        listener::LayoutChanged,
        move |_, layout: &floem::event::LayoutChanged| {
            let size = layout.new_box.size();
            if (size.width, size.height) != room.get_untracked() {
                room.set((size.width, size.height));
            }
        },
    )
}

/// A tile with a board of at least this size has room for the score beside White's name.
const SCORE_BOARD: f64 = 190.0;

/// One running game. Black is above and White below, as on the board itself.
fn live_tile(state: AppState, handles: AppHandles, slot: usize, grid: Memo<Grid>) -> impl IntoView {
    let pal = palette(state);
    let read = move |text: &dyn Fn(&ArenaSlot) -> String| {
        state
            .arena_slots
            .with(|slots| slots.get(slot).map(text).unwrap_or_default())
    };
    let clock = move |white: bool, beside: bool| {
        Label::new({
            let left = Memo::new(move |_| tile_clock(state, slot, white));
            move || left.get()
        })
        .style(move |s| {
            s.font_size(if beside { 18.0 } else { 12.0 })
                .font_family(state.numbers_font())
                .flex_shrink(0.0f32)
                .apply_if(grid.get().beside != beside, |s| s.display(Display::None))
        })
    };
    let name = move |white: bool| {
        Stack::horizontal()
            .children((
                Empty::new().style(move |s| {
                    let fill = if white {
                        Color::from_rgb8(240, 240, 240)
                    } else {
                        Color::from_rgb8(24, 24, 28)
                    };
                    s.size(10.0, 10.0)
                        .flex_shrink(0.0f32)
                        .border_radius(5.0)
                        .border(1.0)
                        .border_color(theme::rgba(pal().edge()))
                        .background(fill)
                }),
                Label::new(move || {
                    read(&|slot| match &slot.game {
                        Some(game) if white => game.white.clone(),
                        Some(game) => game.black.clone(),
                        None if white => String::new(),
                        None => "Waiting for a game".to_owned(),
                    })
                })
                .style(|s| {
                    s.font_size(12.0)
                        .font_bold()
                        .min_width(0.0)
                        .flex_grow(1.0f32)
                        .flex_basis(0.0)
                        .text_ellipsis()
                }),
                Label::new(move || {
                    read(&|slot| match (&slot.game, slot.phase) {
                        (Some(game), ArenaSlotPhase::Live) => score_text(game.score_cp),
                        (Some(_), _) => "Finished".to_owned(),
                        (None, _) => String::new(),
                    })
                })
                .style(move |s| {
                    let grid = grid.get();
                    s.font_size(12.0)
                        .flex_shrink(0.0f32)
                        .color(theme::rgba(pal().text_secondary))
                        .apply_if(!white || grid.beside || grid.side < SCORE_BOARD, |s| {
                            s.display(Display::None)
                        })
                }),
                clock(white, false),
            ))
            .style(|s| {
                s.width_full()
                    .height(tournament_arena::TILE_LINE)
                    .flex_shrink(0.0f32)
                    .min_width(0.0)
                    .column_gap(6.0)
                    .items_center()
            })
    };
    let player = move |white: bool| {
        let parts = if white {
            (clock(white, true).into_any(), name(white).into_any())
        } else {
            (name(white).into_any(), clock(white, true).into_any())
        };
        Stack::vertical()
            .children(parts)
            .style(|s| s.width_full().min_width(0.0))
    };
    // Beside the board there is room for the score between the players.
    let score = Label::new(move || {
        read(&|slot| match (&slot.game, slot.phase) {
            (Some(game), ArenaSlotPhase::Live) => {
                format!("{} · depth {}", score_text(game.score_cp), game.depth)
            }
            (Some(_), _) => "Finished".to_owned(),
            (None, _) => String::new(),
        })
    })
    .style(move |s| {
        s.font_size(12.0)
            .min_width(0.0)
            .text_ellipsis()
            .color(theme::rgba(pal().text_secondary))
            .apply_if(!grid.get().beside, |s| s.display(Display::None))
    });
    let opening = Label::new(move || {
        read(&|slot| {
            let game = slot.game.as_ref();
            game.and_then(|game| mujrim_study::names::of_game(&game.initial_fen, &game.moves))
                .map_or_else(String::new, |named| named.name.to_owned())
        })
    })
    .style(move |s| {
        s.font_size(12.0)
            .min_width(0.0)
            .text_ellipsis()
            .color(theme::rgba(pal().text_secondary))
            .apply_if(!grid.get().beside, |s| s.display(Display::None))
    });
    let watch = handles.clone();
    let faces = Stack::vertical()
        .children((player(false), score, opening, player(true)))
        .style(move |s| {
            let grid = grid.get();
            let s = s.absolute().justify_between().min_width(0.0);
            if grid.beside {
                s.inset_top(0.0)
                    .inset_left(grid.side + 8.0)
                    .width(tournament_arena::TILE_SIDE - 8.0)
                    .height(grid.side)
            } else {
                s.inset_top(0.0)
                    .inset_left(0.0)
                    .width(grid.side)
                    .height(grid.side + 2.0 * tournament_arena::TILE_LINE)
            }
        });
    let board = board::live_mini_board(state, handles, slot).style(move |s| {
        let grid = grid.get();
        s.size(grid.side, grid.side)
            .flex_grow(0.0f32)
            .flex_shrink(0.0f32)
            .apply_if(!grid.beside, |s| s.margin_top(tournament_arena::TILE_LINE))
    });
    Button::new()
        .children(
            Stack::new()
                .children((board, faces))
                .style(|s| s.size_full().items_start()),
        )
        .on_click(move |_| {
            let live = state.arena_slots.with_untracked(|slots| {
                slots
                    .get(slot)
                    .filter(|slot| slot.phase == ArenaSlotPhase::Live)
                    .and_then(|slot| slot.game_key().map(str::to_owned))
            });
            if let Some(key) = live {
                events::watch_game(state, &watch, key);
            }
        })
        .style(move |s| {
            let pal = pal();
            let (width, height) = grid.get().tile();
            s.size(width, height)
                .flex_shrink(0.0f32)
                .padding(tournament_arena::TILE_PAD - 1.0)
                .border_radius(8.0)
                .border(1.0)
                .border_color(theme::rgba(pal.border))
                .background(theme::rgba(pal.panel))
                .color(theme::rgba(pal.text_primary))
                .hover(|s| s.border_color(theme::rgba(pal.text_secondary)))
        })
}

fn tile_clock(state: AppState, slot: usize, white: bool) -> String {
    let frozen = state
        .tournament_snapshot
        .with(LiveTournamentSnapshot::clocks_frozen);
    let now = state.clock_now_ms.get();
    state.arena_slots.with(|slots| {
        let Some((slot, game)) = slots
            .get(slot)
            .and_then(|slot| Some((slot, slot.game.as_ref()?)))
        else {
            return String::new();
        };
        let faces = layout::live_clock_faces(
            game,
            layout::live_white_to_move(game),
            now,
            frozen || slot.phase != ArenaSlotPhase::Live,
        );
        if white { faces.0 } else { faces.1 }.display
    })
}

// --- Results -------------------------------------------------------------------------------

fn results(state: AppState, handles: AppHandles) -> impl IntoView {
    let on = move |s: floem::style::Style, tab| {
        s.size_full()
            .min_width(0.0)
            .min_height(0.0)
            .apply_if(state.event_tab.get() != tab, |s| s.display(Display::None))
    };
    Stack::new()
        .children((
            crosstable_view(state).style(move |s| on(s, EventTab::Crosstable)),
            games_view(state).style(move |s| on(s, EventTab::Games)),
            engine_view(state, handles).style(move |s| on(s, EventTab::Engine)),
        ))
        .style(|s| s.size_full().min_width(0.0).min_height(0.0))
}

/// The results of an event, which change far less often than its boards.
fn finished(state: AppState) -> Memo<(Vec<StandingRow>, PlayedGames)> {
    Memo::new(move |_| {
        state
            .tournament_snapshot
            .with(|snap| (snap.standings.clone(), snap.played_games.clone()))
    })
}

fn crosstable_view(state: AppState) -> impl IntoView {
    let finished = finished(state);
    let table = Memo::new(move |_| {
        finished.with(|(standings, games)| Rc::new(crosstable(standings, games)))
    });
    let forfeits = Memo::new(move |_| {
        table.with(|table| {
            table
                .iter()
                .flat_map(|row| row.cells.iter().flatten())
                .any(|game| game.forfeit)
        })
    });
    Stack::vertical().children((
        quiet(state, move || {
            if forfeits.get() {
                "Choose a result to list its games. * marks a game that ended by forfeit.".into()
            } else {
                "Choose a result to list its games.".into()
            }
        })
        .style(|s| s.padding_vert(4.0)),
        Scroll::new(
            Stack::new()
                .children(move || table_rows(state, &table.get()))
                .style(|s| s.min_width_full()),
        )
        .style(|s| {
            widgets::scroll_gutter(s)
                .width_full()
                .flex_grow(1.0f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .min_height(0.0)
        }),
    ))
}

const NAME_PX: f64 = 176.0;
const CELL_PX: f64 = 84.0;

fn table_rows(state: AppState, table: &[CrossRow]) -> impl IntoView + use<> {
    let pal = palette(state);
    let cell = move |text: String, width: f64, strong: bool| {
        Label::new(text).style(move |s| {
            let pal = pal();
            let s = s
                .width(width)
                .flex_shrink(0.0f32)
                .padding_horiz(8.0)
                .padding_vert(4.0)
                .font_size(12.0)
                .text_ellipsis();
            if strong {
                s.font_bold().color(theme::rgba(pal.text_primary))
            } else {
                s.color(theme::rgba(pal.text_secondary))
            }
        })
    };
    let mut heading = vec![cell("Engine".to_owned(), NAME_PX, false).into_any()];
    heading.extend(
        (1..=table.len()).map(|column| cell(column.to_string(), CELL_PX, false).into_any()),
    );
    heading.push(cell("Points".to_owned(), CELL_PX, false).into_any());
    let line = |cells: Vec<floem::AnyView>| {
        Stack::horizontal()
            .children(cells)
            .style(move |s| {
                s.items_center()
                    .border_bottom(1.0)
                    .border_color(theme::rgba(pal().border))
            })
            .into_any()
    };
    let mut rows = vec![line(heading)];
    for (rank, row) in table.iter().enumerate() {
        let mut cells = vec![cell(format!("{}. {}", rank + 1, row.name), NAME_PX, true).into_any()];
        for (column, games) in row.cells.iter().enumerate() {
            if column == rank {
                cells.push(cell("–".to_owned(), CELL_PX, false).into_any());
                continue;
            }
            if games.is_empty() {
                cells.push(cell("·".to_owned(), CELL_PX, false).into_any());
                continue;
            }
            let pair = (row.name.clone(), table[column].name.clone());
            cells.push(
                Button::new()
                    .children(cell_text(games))
                    .on_click(move |_| {
                        state.event_pair.set(Some(pair.clone()));
                        state.event_tab.set(EventTab::Games);
                    })
                    .style(move |s| {
                        let pal = pal();
                        s.width(CELL_PX)
                            .flex_shrink(0.0f32)
                            .padding_horiz(8.0)
                            .padding_vert(4.0)
                            .border(0.0)
                            .border_radius(6.0)
                            .justify_start()
                            .font_size(12.0)
                            .background(Color::TRANSPARENT)
                            .color(theme::rgba(pal.text_primary))
                            .hover(|s| s.background(theme::rgba(pal.panel)))
                    })
                    .into_any(),
            );
        }
        let points = format!("{} / {}", points_text(row.points), row.played);
        cells.push(cell(points, CELL_PX, true).into_any());
        rows.push(line(cells));
    }
    Stack::vertical().children(rows)
}

#[derive(Clone, Debug, PartialEq)]
struct GameLine {
    id: usize,
    round: usize,
    white: String,
    result: &'static str,
    black: String,
    moves: usize,
    end: String,
    forfeit: bool,
}

/// The games of the event, the newest first, or those of one pair.
fn game_lines(games: &[PlayedGame], pair: Option<&(String, String)>) -> Vec<GameLine> {
    games
        .iter()
        .rev()
        .filter(|game| {
            pair.is_none_or(|(one, other)| {
                (game.white == *one && game.black == *other)
                    || (game.white == *other && game.black == *one)
            })
        })
        .map(|game| GameLine {
            id: game.id,
            round: game.round,
            white: game.white.clone(),
            result: game.result_label(),
            black: game.black.clone(),
            moves: game.moves.len().div_ceil(2),
            end: game.end_text(),
            forfeit: game.is_forfeit(),
        })
        .collect()
}

fn games_view(state: AppState) -> impl IntoView {
    let finished = finished(state);
    let lines = Memo::new(move |_| {
        let pair = state.event_pair.get();
        finished.with(|(_, games)| widgets::Rows::from(game_lines(games, pair.as_ref())))
    });
    Stack::vertical().children((
        Stack::horizontal()
            .children((
                quiet(state, move || {
                    let count = lines.with(|lines| lines.len());
                    let games = if count == 1 { "game" } else { "games" };
                    match state.event_pair.get() {
                        _ if count == 0 => "No game has finished yet.".to_owned(),
                        Some((one, other)) => format!("{count} {games} of {one} and {other}"),
                        None => format!("{count} {games}. Choose one to see it on the board."),
                    }
                }),
                widgets::ghost_button(state, "Show all games", move || state.event_pair.set(None))
                    .style(move |s| {
                        s.padding_vert(4.0)
                            .apply_if(state.event_pair.with(Option::is_none), |s| {
                                s.display(Display::None)
                            })
                    }),
            ))
            .style(|s| s.column_gap(12.0).items_center().padding_vert(4.0)),
        widgets::long_list(
            move || lines.get(),
            |line: &GameLine| (line.id, line.round),
            32.0,
            move |line| game_row(state, line),
        )
        .style(|s| s.flex_grow(1.0f32).flex_basis(0.0)),
    ))
}

fn game_row(state: AppState, line: GameLine) -> impl IntoView {
    let id = line.id;
    let pal = palette(state);
    let forfeit = line.forfeit;
    let chosen = move || state.selected_tournament_game_id.get() == Some(id);
    let name = |name: String| {
        Label::new(name).style(|s| {
            s.flex_grow(1.0f32)
                .flex_basis(0.0)
                .min_width(0.0)
                .text_ellipsis()
        })
    };
    let fixed = |text: String, width: f64| {
        Label::new(text).style(move |s| s.width(width).flex_shrink(0.0f32).text_ellipsis())
    };
    Button::new()
        .children(
            Stack::horizontal()
                .children((
                    fixed(format!("Round {}", line.round), 64.0),
                    name(line.white),
                    fixed(line.result.to_owned(), 40.0).style(|s| s.font_bold()),
                    name(line.black),
                    fixed(format!("{} moves", line.moves), 72.0),
                    name(line.end).style(move |s| {
                        let pal = pal();
                        s.apply_if(forfeit && !chosen(), |s| {
                            s.color(theme::tone(&pal, Tone::Failed))
                        })
                    }),
                ))
                .style(|s| {
                    s.width_full()
                        .min_width(0.0)
                        .column_gap(12.0)
                        .items_center()
                }),
        )
        .on_click(move |_| events::choose_game(state, id))
        .style(move |s| {
            widgets::choice(s, pal(), chosen(), Color::TRANSPARENT)
                .width_full()
                .height_full()
                .min_width(0.0)
                .padding_horiz(8.0)
                .border(0.0)
                .border_radius(6.0)
                .font_size(12.0)
        })
}

/// What the engine to move thinks in the game on the board.
fn engine_view(state: AppState, handles: AppHandles) -> impl IntoView {
    let telemetry = handles.telemetry(state).clone();
    widgets::filling_scroll(
        quiet(state, move || {
            if events::shows_grid(state) {
                return "Choose a board to see what its engines think.".to_owned();
            }
            let thinking = telemetry.get();
            if thinking.depth == 0 {
                return "Nothing yet. This shows the lines of a running game.".to_owned();
            }
            let mut text = format!(
                "{} · depth {} · {} nodes",
                thinking.label, thinking.depth, thinking.nodes
            );
            if thinking.multipv_lines.is_empty() {
                text += &format!(
                    "\n{}  {}",
                    score_text(thinking.score_cp),
                    thinking.pv.join(" ")
                );
            }
            for (_, score, line) in &thinking.multipv_lines {
                text += &format!("\n{}  {}", score_text(*score), line.join(" "));
            }
            text
        })
        .style(|s| s.width_full()),
    )
    .style(|s| s.overflow_x(Overflow::Clip))
}
