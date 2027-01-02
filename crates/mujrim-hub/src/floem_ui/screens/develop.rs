//! Develop: training runs, their data, strength tests and the installed engines.

use floem::prelude::*;
use floem::taffy::style::{Display, FlexWrap};

use crate::app_core::drill;
use crate::app_core::engine::QuickTournamentEngine;
use crate::app_core::engine_check::EngineHealth;
use crate::app_core::layout;
use crate::app_core::logic;
use crate::app_core::palette::{GuiPalette, Tone};
use crate::app_core::strength::{self, Contender, TestRecord};
use crate::app_core::tournament_live::now_unix_ms;
use crate::app_core::tournament_setup::{self, TimeControlPreset, duration_text};
use crate::app_core::training::{self, Checkpoint, Phase, Run, Workshop};

use super::super::confirm::Confirm;
use super::super::curves::{Chart, Series, line_chart};
use super::super::develop::{self, Curve, Speed, Tab};
use super::super::state::{AppHandles, AppState, offer_ateed_index, refresh_ateed_cli};
use super::super::{engine_checks, icons, passage, theme, tuning as tuning_of, widgets};
use super::{ateed, tuning};

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    let develop = state.develop;
    let shown = Memo::new(move |_| develop.tab.get());
    Effect::new({
        let handles = handles.clone();
        move |_| {
            if matches!(shown.get(), Tab::Engines | Tab::Strength)
                && state.screen.get() == crate::app_core::settings::Screen::Ateed
            {
                let engines = state.installed.get().engines.clone();
                engine_checks::check_all(state, &handles, engines);
            }
        }
    });
    Effect::new({
        let handles = handles.clone();
        move |_| {
            if shown.get() == Tab::Positions {
                refresh_ateed_cli(state);
                offer_ateed_index(state, &handles);
            }
        }
    });
    let page = move |tab: Tab| match tab {
        Tab::Training => training_page(state, handles.clone()).into_any(),
        Tab::Data => data_page(state, handles.clone()).into_any(),
        Tab::Tuning => tuning::tuning_page(state, handles.clone()).into_any(),
        Tab::Strength => strength_page(state, handles.clone()).into_any(),
        Tab::Engines => engines_page(state, handles.clone()).into_any(),
        Tab::Positions => ateed::own_positions(state, handles.clone()).into_any(),
    };
    Stack::vertical()
        .children((
            tab_bar(state),
            notice(state, state.develop.notice),
            passage::arrives(
                state,
                move || shown.get(),
                Stack::new()
                    .children(move || page(shown.get()))
                    .style(|s| s.size_full().min_width(0.0).min_height(0.0)),
            )
            .style(|s| {
                s.width_full()
                    .flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_width(0.0)
                    .min_height(0.0)
            }),
        ))
        .style(|s| s.size_full().min_width(0.0).min_height(0.0))
}

fn palette(state: AppState) -> impl Fn() -> GuiPalette + Copy + 'static {
    move || theme::palette(state.theme())
}

/// The pages. First those a network goes through, each with what it is doing.
fn tab_bar(state: AppState) -> impl IntoView {
    let pal = palette(state);
    let roomy = move || state.window_size.get().width >= layout::STACKING_PX;
    let tabs = Tab::ALL.map(|tab| {
        let news = Memo::new(move |_| news(state, tab));
        let about = Label::new(move || news.get().0).style(move |s| {
            let pal = pal();
            let color = if news.get().1 {
                theme::tone(&pal, Tone::Running)
            } else {
                theme::rgba(pal.text_secondary)
            };
            s.width_full()
                .min_width(0.0)
                .font_size(12.0)
                .font_weight(floem::text::FontWeight::NORMAL)
                .text_ellipsis()
                .color(color)
        });
        let icon = Svg::new(icon(tab)).style(|s| s.size(18.0, 18.0).flex_shrink(0.0f32));
        let words = Stack::vertical()
            .children((
                Label::new(tab.label()).style(|s| {
                    s.width_full()
                        .min_width(0.0)
                        .font_size(13.0)
                        .text_ellipsis()
                }),
                widgets::only_when(about, roomy),
            ))
            .style(|s| {
                s.flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_width(0.0)
                    .row_gap(3.0)
            });
        let button = Button::new()
            .children(
                Stack::horizontal()
                    .children((widgets::only_when(icon, roomy), words))
                    .style(|s| {
                        s.width_full()
                            .min_width(0.0)
                            .column_gap(10.0)
                            .items_center()
                    }),
            )
            .on_click(move |_| {
                state.develop.notice.set(String::new());
                state.develop.tab.set(tab);
            })
            .style(move |s| {
                let s = widgets::tab(s, pal(), state.develop.tab.get() == tab);
                if roomy() {
                    s.flex_grow(1.0f32)
                        .flex_basis(132.0)
                        .max_width(230.0)
                        .padding_horiz(12.0)
                        .padding_vert(9.0)
                } else {
                    s
                }
            });
        widgets::named(button, tab.label()).style(move |s| {
            s.apply_if(roomy(), |s| {
                s.flex_grow(1.0f32).flex_basis(132.0).max_width(230.0)
            })
        })
    });
    Stack::horizontal().children(tabs).style(move |s| {
        s.width_full()
            .flex_shrink(0.0f32)
            .flex_wrap(FlexWrap::Wrap)
            .column_gap(8.0)
            .row_gap(6.0)
            .padding_horiz(16.0)
            .padding_vert(10.0)
            .border_bottom(1.0)
            .border_color(theme::rgba(pal().border))
    })
}

const fn icon(tab: Tab) -> &'static str {
    match tab {
        Tab::Data => icons::DATABASE,
        Tab::Training => icons::FLAME,
        Tab::Tuning => icons::SLIDERS,
        Tab::Strength => icons::SWORDS,
        Tab::Engines => icons::CPU,
        Tab::Positions => icons::CLIPBOARD,
    }
}

/// What a page has to say while another one is open, and whether something is running there.
fn news(state: AppState, tab: Tab) -> (String, bool) {
    let develop = state.develop;
    let percent = |fraction: f32| format!("{:.0} %", fraction * 100.0);
    let still = |text: String| (text, false);
    let counted = |count: usize, one: &str, none: &str| match count {
        0 => none.to_owned(),
        count => logic::counted(count, one),
    };
    match tab {
        Tab::Data => {
            let download = develop.download.with(|now| {
                Some(format!(
                    "Downloading · {}",
                    percent(now.as_ref()?.fraction())
                ))
            });
            if let Some(text) = download {
                return (text, true);
            }
            still(develop.stages.with(|stages| {
                let ready = stages.iter().take_while(|stage| stage.is_ready()).count();
                match ready {
                    0 => "Nothing here yet".to_owned(),
                    ready => format!("Stage {ready} of {}", stages.len()),
                }
            }))
        }
        Tab::Training => {
            develop
                .runs
                .with(|runs| match runs.iter().find(|run| run.trainer.is_some()) {
                    Some(run) => (format!("{} · {}", run.name, percent(run.fraction())), true),
                    None => still(counted(runs.len(), "run", "No runs yet")),
                })
        }
        Tab::Tuning => develop
            .tuning
            .drills
            .with(|drills| match drill::running(drills) {
                Some(drill) if drill.fraction() > 0.0 => {
                    let done = percent(drill.fraction());
                    (format!("{} · {done}", drill.name), true)
                }
                Some(drill) => (drill.name.clone(), true),
                None => still(counted(drills.len(), "try", "Not tried yet")),
            }),
        Tab::Strength => {
            let running = develop.test.with(|test| {
                let test = test.as_ref()?;
                Some(format!(
                    "{} of {} games",
                    test.tally.games(),
                    test.planned()
                ))
            });
            running.map_or_else(
                || {
                    still(counted(
                        develop.tests.with(Vec::len),
                        "result",
                        "No results yet",
                    ))
                },
                |text| (text, true),
            )
        }
        Tab::Engines => {
            let count = state.installed.with(|installed| installed.engines.len());
            still(counted(count, "engine", "None found"))
        }
        Tab::Positions => still("Games and files".to_owned()),
    }
}

/// What the last step led to. It stands above the page, whichever part it came from.
pub fn notice(state: AppState, text: RwSignal<String>) -> impl IntoView {
    let pal = palette(state);
    Stack::horizontal()
        .children((
            Label::new(move || text.get()).style(|s| {
                s.flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_width(0.0)
                    .text_wrap()
                    .font_size(14.0)
            }),
            widgets::ghost_button(state, "Close", move || text.set(String::new())),
        ))
        .style(move |s| {
            let pal = pal();
            s.width_full()
                .flex_shrink(0.0f32)
                .column_gap(12.0)
                .items_center()
                .padding_horiz(16.0)
                .padding_vert(8.0)
                .background(theme::rgba(pal.panel))
                .color(theme::rgba(pal.text_primary))
                .apply_if(text.with(String::is_empty), |s| s.display(Display::None))
        })
}

/// A page of cards that scrolls as a whole.
pub fn page(state: AppState, content: impl IntoView + 'static) -> impl IntoView {
    widgets::filling_scroll(
        Stack::vertical()
            .children(content.style(move |s| {
                s.width_full()
                    .max_width(state.page_width())
                    .min_width(0.0)
                    .padding(state.page_margin())
                    .row_gap(16.0)
                    .flex_col()
            }))
            .style(|s| s.width_full().min_width(0.0).items_center()),
    )
}

/// A number with what it counts under it, in a field of its own.
pub fn figure(state: AppState, name: &'static str, value: String) -> impl IntoView {
    let pal = palette(state);
    Stack::vertical()
        .children((
            Label::new(value).style(|s| s.font_size(17.0).font_bold().text_ellipsis()),
            Label::new(name).style(move |s| {
                s.font_size(12.0)
                    .text_ellipsis()
                    .color(theme::rgba(pal().text_secondary))
            }),
        ))
        .style(move |s| {
            theme::sunken(s, &pal())
                .width_full()
                .min_width(0.0)
                .row_gap(3.0)
                .padding_horiz(12.0)
                .padding_vert(10.0)
                .border(1.0)
                .border_radius(theme::RADIUS_KEY)
        })
}

/// A few quiet words in a row with others. They take no more room than they need.
pub fn faint(state: AppState, text: String) -> impl IntoView {
    let pal = palette(state);
    Label::new(text).style(move |s| {
        s.min_width(0.0)
            .font_size(13.0)
            .text_wrap()
            .color(theme::rgba(pal().text_secondary))
    })
}

/// Figures side by side, as many in a row as fit.
pub fn figures(figures: Vec<floem::AnyView>) -> impl IntoView {
    // A few share one row. More of them stand in rows of about the same length.
    let width = if figures.len() > 5 { 150.0 } else { 104.0 };
    let places = figures.into_iter().map(move |figure| {
        Stack::new()
            .children((figure,))
            .style(move |s| s.flex_grow(1.0f32).flex_basis(width).min_width(0.0))
    });
    Stack::horizontal().children(places).style(|s| {
        s.width_full()
            .min_width(0.0)
            .column_gap(8.0)
            .row_gap(8.0)
            .flex_wrap(FlexWrap::Wrap)
    })
}

/// A list of things on the left, and the one that is chosen beside it.
pub fn beside_a_list<V: IntoView + 'static>(
    state: AppState,
    list: impl IntoView + 'static,
    detail: impl Fn() -> V + 'static,
) -> impl IntoView {
    Stack::horizontal()
        .children((
            widgets::card(state, list).style(move |s| {
                // On a phone it takes the whole width, and what is chosen comes under it.
                s.flex_shrink(0.0f32)
                    .apply_if(!state.is_pocket(), |s| s.width(280.0))
            }),
            Stack::new()
                .children(detail)
                .style(|s| s.flex_grow(3.0f32).flex_basis(480.0).min_width(0.0)),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(16.0)
                .row_gap(16.0)
                .items_start()
                .flex_wrap(FlexWrap::Wrap)
        })
}

/// Names with what each of them is doing, of which one is open.
pub fn choice_list(
    state: AppState,
    title: &'static str,
    new: &'static str,
    on_new: impl Fn() + 'static,
    lines: Memo<Vec<(String, String)>>,
    is_open: impl Fn(&str) -> bool + Copy + 'static,
    on_open: impl Fn(String) + Copy + 'static,
) -> impl IntoView {
    let pal = palette(state);
    let row = move |(name, about): (String, String)| {
        let (shown, opened) = (name.clone(), name.clone());
        Button::new()
            .children(
                Stack::vertical()
                    .children((
                        Label::new(name).style(|s| s.font_size(14.0).font_bold().text_ellipsis()),
                        Label::new(about).style(|s| s.font_size(12.0).text_ellipsis()),
                    ))
                    .style(|s| s.width_full().min_width(0.0).row_gap(4.0)),
            )
            .on_click(move |_| on_open(opened.clone()))
            .style(move |s| {
                widgets::quiet_choice(s, pal(), is_open(&shown))
                    .width_full()
                    .min_width(0.0)
                    .padding(8.0)
            })
    };
    let rows = move || {
        Stack::vertical()
            .children(lines.get().into_iter().map(row).collect::<Vec<_>>())
            .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
    };
    Stack::vertical()
        .children((
            Stack::horizontal()
                .children((
                    widgets::section_label(title, pal)
                        .style(|s| s.flex_grow(1.0f32).flex_basis(0.0)),
                    widgets::ghost_button(state, new, on_new),
                ))
                .style(|s| s.width_full().items_center().justify_between()),
            Stack::new()
                .children(rows)
                .style(|s| s.width_full().min_width(0.0)),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(12.0))
}

// --- Training ------------------------------------------------------------------------------

fn training_page(state: AppState, handles: AppHandles) -> impl IntoView {
    let detail = {
        let handles = handles.clone();
        let form = state.develop.new_run;
        let shown = Memo::new(move |_| state.develop.shown_run());
        // The parts are kept while a run goes on, so that the chart does not flicker.
        let name = Memo::new(move |_| shown.with(|run| run.as_ref().map(|run| run.name.clone())));
        move || {
            if form.get() {
                return new_run_form(state, handles.clone()).into_any();
            }
            match name.get() {
                Some(_) => run_detail(state, handles.clone(), shown).into_any(),
                None => no_runs(state).into_any(),
            }
        }
    };
    page(
        state,
        Stack::vertical().children((
            gpu_hint(state),
            beside_a_list(state, run_list(state, handles), detail),
        )),
    )
}

fn gpu_hint(state: AppState) -> impl IntoView {
    let missing = state.develop.gpu_missing;
    widgets::card(
        state,
        Stack::vertical()
            .children((
                widgets::section_label(
                    "Training needs the software for your graphics card",
                    palette(state),
                ),
                widgets::quiet(state, || {
                    format!(
                        "On an AMD card, install it with this command and open the app again:\n{}",
                        training::GPU_SETUP
                    )
                }),
                widgets::ghost_button(state, "Copy the command", move || {
                    let copied = floem::Clipboard::set_contents(training::GPU_SETUP.to_owned());
                    state.develop.notice.set(match copied {
                        Ok(()) => "The command is on the clipboard.".to_owned(),
                        Err(_) => {
                            "The clipboard is not available. Type the command as shown.".to_owned()
                        }
                    });
                }),
            ))
            .style(|s| s.items_start()),
    )
    .style(move |s| s.apply_if(!missing.get(), |s| s.display(Display::None)))
}

fn run_list(state: AppState, handles: AppHandles) -> impl IntoView {
    let develop = state.develop;
    let lines = Memo::new(move |_| {
        let line = |run: &Run| {
            let doing = develop::phase_text(state, run);
            let about = format!("{doing} · {} of {}", run.done(), run.planned());
            (run.name.clone(), about)
        };
        develop
            .runs
            .with(|runs| runs.iter().map(line).collect::<Vec<_>>())
    });
    Stack::vertical()
        .children((
            choice_list(
                state,
                "Runs",
                "New run",
                move || develop.new_run.set(true),
                lines,
                move |name| {
                    !develop.new_run.get() && develop.run.with(|run| run.as_deref() == Some(name))
                },
                move |name| {
                    develop.new_run.set(false);
                    develop.run.set(Some(name));
                },
            ),
            widgets::quiet(state, move || {
                let folder = develop
                    .workshop
                    .with(|workshop| workshop.root().display().to_string());
                format!("Folder: {folder}")
            }),
            widgets::ghost_button(state, "Choose another folder", move || {
                develop::choose_folder(state, &handles)
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(12.0).items_start())
}

fn no_runs(state: AppState) -> impl IntoView {
    widgets::card(
        state,
        Stack::vertical()
            .children((
                widgets::heading("Train the Ateed network", 20.0),
                widgets::quiet(state, || {
                    "A run learns from positions that a stronger engine has scored. It saves a \
                 network as it goes, which can be tested against the one in use."
                        .to_owned()
                }),
                widgets::primary_button(state, "Set up a run", move || {
                    state.develop.new_run.set(true)
                }),
            ))
            .style(|s| s.items_start()),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Length(usize);

impl std::fmt::Display for Length {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} superbatches, {:.0} billion positions",
            self.0,
            self.0 as f64 / 10.0
        )
    }
}

fn new_run_form(state: AppState, handles: AppHandles) -> impl IntoView {
    let develop = state.develop;
    let blocked = Memo::new(move |_| {
        let name = develop.new_name.get();
        develop::training_obstacle(state).or_else(|| training::check_name(name.trim()).err())
    });
    widgets::card(
        state,
        Stack::vertical().children((
            widgets::heading("New run", 20.0),
            Stack::horizontal()
                .children((
                    widgets::quiet(state, || "Name".to_owned())
                        .style(|s| s.width(148.0).font_size(13.0)),
                    widgets::text_field(develop.new_name)
                        .placeholder("stage-2")
                        .accessible_label("Name of the run")
                        .style(|s| s.flex_grow(1.0f32).flex_basis(0.0)),
                ))
                .style(|s| s.width_full().column_gap(12.0).items_center()),
            widgets::picker_row(
                state,
                "Length",
                move || Length(develop.new_length.get()),
                [20, 50, 100, 200, 400].map(Length),
                move |length| develop.new_length.set(length.0),
            ),
            widgets::quiet(state, || {
                "The length cannot be changed later. A run can be stopped after any superbatch \
                 and goes on from there."
                    .to_owned()
            }),
            widgets::button_row(vec![
                widgets::ghost_button(state, "Cancel", move || develop.new_run.set(false))
                    .into_any(),
                widgets::primary_button_when(
                    state,
                    "Start training",
                    move || blocked.with(Option::is_none),
                    move || develop::start_new_run(state, &handles),
                )
                .into_any(),
            ]),
            widgets::quiet(state, move || blocked.get().unwrap_or_default()).style(move |s| {
                let pal = palette(state)();
                s.color(theme::tone(&pal, Tone::Failed))
                    .apply_if(blocked.with(Option::is_none), |s| s.display(Display::None))
            }),
        )),
    )
}

fn run_detail(state: AppState, handles: AppHandles, shown: Memo<Option<Run>>) -> impl IntoView {
    let part = move |view: floem::AnyView| {
        widgets::card(state, view).style(|s| s.width_full().min_width(0.0))
    };
    // Built anew only when its buttons change: one that is replaced while it is pressed does
    // nothing.
    let phase = Memo::new(move |_| {
        shown.with(|run| run.as_ref().map(|run| (run.name.clone(), run.phase())))
    });
    let status = {
        let handles = handles.clone();
        move || {
            phase
                .get()
                .map(|(name, phase)| run_status(state, handles.clone(), shown, name, phase))
        }
    };
    let saved = Memo::new(move |_| {
        shown.with(|run| {
            run.as_ref()
                .map(|run| (run.name.clone(), saved_networks(run)))
        })
    });
    let checkpoints = move || {
        saved
            .get()
            .map(|(name, saved)| checkpoint_list(state, &name, saved))
    };
    Stack::vertical()
        .children((
            part(
                Stack::new()
                    .children(move || {
                        status().map_or_else(|| Empty::new().into_any(), IntoView::into_any)
                    })
                    .style(|s| s.width_full().min_width(0.0))
                    .into_any(),
            ),
            part(run_curves(state, shown).into_any()),
            part(
                Stack::new()
                    .children(move || {
                        checkpoints().map_or_else(|| Empty::new().into_any(), IntoView::into_any)
                    })
                    .style(|s| s.width_full().min_width(0.0))
                    .into_any(),
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0))
}

/// What the run says of itself. Its figures follow `shown`; the rest stays as it is until the
/// run enters another phase.
fn run_status(
    state: AppState,
    handles: AppHandles,
    shown: Memo<Option<Run>>,
    name: String,
    phase: Phase,
) -> impl IntoView {
    let stopping = {
        let name = name.clone();
        move || state.develop.stopping.with(|names| names.contains(&name))
    };
    let buttons: Vec<floem::AnyView> = match phase {
        Phase::Training => {
            let (name, abort) = (name.clone(), name.clone());
            let waits = stopping.clone();
            vec![
                Stack::new()
                    .children(move || {
                        if waits() {
                            let abort = abort.clone();
                            widgets::ghost_button(state, "Stop at once…", move || {
                                state
                                    .confirm
                                    .set(Some(Confirm::AbortTraining(abort.clone())))
                            })
                            .into_any()
                        } else {
                            let name = name.clone();
                            widgets::ghost_button(state, "Stop", move || {
                                develop::stop_run(state, &name)
                            })
                            .into_any()
                        }
                    })
                    .into_any(),
            ]
        }
        Phase::New | Phase::Stopped => {
            let label = if phase == Phase::New {
                "Start"
            } else {
                "Continue"
            };
            vec![
                widgets::primary_button_when(
                    state,
                    label,
                    move || develop::training_obstacle(state).is_none(),
                    move || {
                        if let Some(run) = shown.get_untracked() {
                            develop::continue_run(state, &handles, &run);
                        }
                    },
                )
                .into_any(),
            ]
        }
        Phase::Finished => Vec::new(),
    };
    let hint = move || match phase {
        Phase::Training if stopping() => {
            "It finishes this superbatch and saves, which can take some minutes.".to_owned()
        }
        Phase::Training => "It goes on when this window is closed.".to_owned(),
        Phase::Finished => {
            "Its last network is saved below. Test it to see what it is worth.".to_owned()
        }
        Phase::New | Phase::Stopped => {
            let message = shown.with(|run| run.as_ref()?.message.clone());
            match (message, develop::training_obstacle(state)) {
                (Some(message), _) => {
                    let advice = training::gpu_advice(&message).unwrap_or_default();
                    format!("The trainer ended with: {message}\n{advice}")
                        .trim_end()
                        .to_owned()
                }
                (None, Some(reason)) => reason,
                (None, None) => "It goes on after its last saved network.".to_owned(),
            }
        }
    };
    let title = move || {
        shown.with(|run| {
            let Some(run) = run else {
                return String::new();
            };
            let doing = develop::phase_text(state, run);
            match run.time_left().filter(|left| !left.is_zero()) {
                Some(left) => format!("{doing} · {} left", duration_text(left)),
                None => doing,
            }
        })
    };
    Stack::vertical()
        .children((
            Stack::horizontal()
                .children((
                    Stack::vertical()
                        .children((
                            Label::new(name)
                                .style(|s| widgets::title_face(s).font_size(20.0).text_ellipsis()),
                            widgets::quiet(state, title).style(|s| s.font_size(14.0)),
                        ))
                        .style(|s| {
                            s.flex_grow(1.0f32)
                                .flex_basis(0.0)
                                .min_width(0.0)
                                .row_gap(4.0)
                        }),
                    Label::new(move || {
                        let fraction = shown.with(|run| run.as_ref().map_or(0.0, Run::fraction));
                        format!("{:.0} %", fraction * 100.0)
                    })
                    .style(|s| widgets::title_face(s).font_size(28.0).flex_shrink(0.0f32)),
                    widgets::button_row(buttons),
                ))
                .style(|s| s.width_full().column_gap(16.0).items_center()),
            widgets::progress_bar(
                state,
                move || match phase {
                    Phase::Training => Tone::Running,
                    Phase::Finished => Tone::Done,
                    Phase::New | Phase::Stopped => Tone::Paused,
                },
                move || shown.with(|run| run.as_ref().map_or(0.0, Run::fraction)),
            ),
            Stack::new()
                .children(move || {
                    let all = shown.with(|run| {
                        run.as_ref()
                            .map_or_else(Vec::new, |run| run_figures(state, run))
                    });
                    figures(all)
                })
                .style(|s| s.width_full().min_width(0.0)),
            widgets::quiet(state, hint),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0))
}

fn run_figures(state: AppState, run: &Run) -> Vec<floem::AnyView> {
    let last = run.history.last();
    let mut figures = vec![
        figure(
            state,
            "superbatches",
            format!("{} of {}", run.done(), run.planned()),
        )
        .into_any(),
    ];
    if let Some(last) = last {
        figures.push(figure(state, "loss", Curve::Loss.text(f64::from(last.loss))).into_any());
        let unseen = run.history.iter().rev().find_map(|line| line.unseen);
        if let Some(unseen) = unseen {
            let value = Curve::Unseen.text(f64::from(unseen));
            figures.push(figure(state, "on unseen positions", value).into_any());
        }
        if let Some(gain) = run.recent_gain() {
            figures
                .push(figure(state, "less loss in the last 10", format!("{gain:.1} %")).into_any());
        }
        let speed = training::count_text(last.positions_per_second as u64);
        figures.push(figure(state, "positions a second", speed).into_any());
        let rate = Curve::LearningRate.text(f64::from(last.learning_rate));
        figures.push(figure(state, "learning rate", rate).into_any());
        figures.push(
            figure(
                state,
                "positions seen",
                training::count_text(last.positions),
            )
            .into_any(),
        );
    }
    figures
}

/// Another run to draw into the same chart, or none.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Other(Option<String>);

impl std::fmt::Display for Other {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Some(name) => write!(f, "With {name}"),
            None => f.write_str("Compare with"),
        }
    }
}

/// Whether small gains late in a run are worth a scale of their own.
fn has_log(curve: Curve) -> bool {
    matches!(curve, Curve::Loss | Curve::Unseen)
}

fn run_curves(state: AppState, shown: Memo<Option<Run>>) -> impl IntoView {
    let develop = state.develop;
    let pal = palette(state);
    let others = Memo::new(move |_| {
        let this = shown.with(|run| run.as_ref().map(|run| run.name.clone()));
        let names = develop.runs.with(|runs| {
            runs.iter()
                .map(|run| run.name.clone())
                .filter(|name| Some(name) != this.as_ref())
                .collect::<Vec<_>>()
        });
        std::iter::once(Other(None))
            .chain(names.into_iter().map(|name| Other(Some(name))))
            .collect::<Vec<_>>()
    });
    let chart = move || {
        let curve = develop.curve.get();
        let series = |run: &Run| Series {
            name: run.name.clone(),
            points: run
                .history
                .iter()
                .filter_map(|line| Some((line.superbatch as f64, curve.value(line)?)))
                .collect(),
        };
        let compare = develop.compare.get();
        let shown = shown.get();
        let other = develop.runs.with(|runs| {
            runs.iter()
                .find(|run| Some(&run.name) == compare.as_ref())
                .filter(|run| Some(&run.name) != shown.as_ref().map(|run| &run.name))
                .cloned()
        });
        let runs = || shown.iter().chain(&other);
        Chart {
            series: runs().map(series).collect(),
            end: runs().map(|run| run.done().max(1)).max().unwrap_or(1) as f64,
            unit: Some("Superbatch"),
            curve,
            log: has_log(curve) && develop.log_loss.get(),
        }
    };
    let measured = Memo::new(move |_| {
        shown.with(|run| {
            let mut lines = run.iter().flat_map(|run| &run.history);
            lines.any(|line| line.unseen.is_some())
        })
    });
    let choices = Curve::ALL.map(|curve| {
        Button::new()
            .children(curve.label())
            .on_click(move |_| develop.curve.set(curve))
            .style(move |s| {
                let pal = pal();
                let missing = curve == Curve::Unseen && !measured.get();
                widgets::tab(s, pal, develop.curve.get() == curve)
                    .apply_if(missing, |s| s.display(Display::None))
            })
    });
    let log = widgets::toggle_row(
        state,
        "Log scale",
        move || develop.log_loss.get(),
        move |on| develop.log_loss.set(on),
    )
    .style(move |s| {
        s.width(150.0)
            .height(34.0)
            .apply_if(!has_log(develop.curve.get()), |s| s.display(Display::None))
    });
    Stack::vertical()
        .children((
            Stack::horizontal()
                .children((
                    Stack::horizontal()
                        .children(choices)
                        .style(|s| s.column_gap(4.0).row_gap(4.0).flex_wrap(FlexWrap::Wrap)),
                    log,
                    Stack::new()
                        .children(move || {
                            let others = others.get();
                            if others.len() < 2 {
                                return Empty::new().into_any();
                            }
                            widgets::picker(
                                state,
                                move || {
                                    let this = develop.run.get();
                                    Other(
                                        develop
                                            .compare
                                            .get()
                                            .filter(|_| develop.compare.get() != this),
                                    )
                                },
                                others,
                                move |other| develop.compare.set(other.0),
                            )
                            .into_any()
                        })
                        .style(|s| s.width(170.0).min_width(0.0)),
                ))
                .style(|s| {
                    s.width_full()
                        .justify_between()
                        .items_center()
                        .column_gap(12.0)
                        .row_gap(8.0)
                        .flex_wrap(FlexWrap::Wrap)
                }),
            line_chart(state, chart, 220.0),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0))
}

/// How many saved networks are listed until all are asked for.
const NEWEST_NETWORKS: usize = 5;

/// A saved network, with its error on positions that training never sees.
#[derive(Clone, Debug, PartialEq)]
struct Saved {
    checkpoint: Checkpoint,
    unseen: Option<f32>,
    best: bool,
}

/// The best one first, then the newest.
fn saved_networks(run: &Run) -> Vec<Saved> {
    let best = run.best();
    let saved = |checkpoint: &Checkpoint| {
        let number = checkpoint.superbatch;
        let line = run.history.iter().find(|line| line.superbatch == number);
        Saved {
            checkpoint: checkpoint.clone(),
            unseen: line.and_then(|line| line.unseen),
            best: best == Some(number),
        }
    };
    let mut all: Vec<_> = run.checkpoints.iter().map(saved).collect();
    all.sort_by_key(|saved| !saved.best);
    all
}

fn checkpoint_list(state: AppState, run: &str, saved: Vec<Saved>) -> impl IntoView + use<> {
    let run = run.to_owned();
    let count = saved.len();
    let all = RwSignal::new(false);
    let rows = move || {
        let shown = if all.get() { count } else { NEWEST_NETWORKS };
        let rows = saved
            .iter()
            .take(shown)
            .cloned()
            .map(|saved| network_row(state, &run, saved))
            .collect::<Vec<_>>();
        Stack::vertical()
            .children(rows)
            .style(|s| s.width_full().row_gap(8.0))
    };
    Stack::vertical()
        .children((
            widgets::section_label("Saved networks", palette(state)),
            widgets::quiet(state, move || {
                if count == 0 {
                    "None yet. The first one is saved after a few minutes of training.".to_owned()
                } else {
                    "The number is the error on positions that training never sees. Test a network in \
                     games, or let it learn from stronger engines."
                        .to_owned()
                }
            }),
            Stack::new().children(rows).style(|s| s.width_full()),
            widgets::ghost_button(state, format!("Show all {count}"), move || all.set(true)).style(
                move |s| {
                    s.apply_if(count <= NEWEST_NETWORKS || all.get(), |s| {
                        s.display(Display::None)
                    })
                },
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(12.0).items_start())
}

fn network_row(state: AppState, run: &str, saved: Saved) -> impl IntoView + use<> {
    let Saved {
        checkpoint,
        unseen,
        best,
    } = saved;
    let error = unseen.map_or_else(String::new, |unseen| Curve::Unseen.text(f64::from(unseen)));
    let student = tuning_of::Student {
        run: run.to_owned(),
        superbatch: checkpoint.superbatch,
        folder: checkpoint.folder.clone(),
        best,
    };
    let run = run.to_owned();
    Stack::horizontal()
        .children((
            Stack::horizontal()
                .children((
                    Label::new(format!("Superbatch {}", checkpoint.superbatch))
                        .style(|s| s.font_size(14.0).font_bold()),
                    faint(state, error),
                    widgets::only_when(
                        Label::new("Best so far").style(move |s| {
                            s.font_size(13.0)
                                .font_bold()
                                .color(theme::tone(&palette(state)(), Tone::Done))
                        }),
                        move || best,
                    ),
                ))
                .style(|s| {
                    s.flex_grow(1.0f32)
                        .flex_basis(0.0)
                        .min_width(0.0)
                        .column_gap(12.0)
                        .items_center()
                        .flex_wrap(FlexWrap::Wrap)
                }),
            widgets::ghost_button(state, "Fine-tune", move || {
                tuning_of::open_form(state, Some(student.clone()))
            }),
            widgets::ghost_button(state, "Test", move || {
                develop::test_checkpoint(state, &run, &checkpoint)
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center())
}

// --- Data ----------------------------------------------------------------------------------

fn data_page(state: AppState, handles: AppHandles) -> impl IntoView {
    let develop = state.develop;
    let stages = develop.stages;
    let running = Memo::new(move |_| {
        develop
            .download
            .with(|now| now.as_ref().map(|now| now.stage))
    });
    let stop = handles.clone();
    let progress = widgets::card(
        state,
        Stack::vertical().children((
            Stack::horizontal()
                .children((
                    Label::new(move || {
                        running.get().map_or_else(String::new, |stage| {
                            format!("Downloading up to stage {stage}")
                        })
                    })
                    .style(|s| {
                        widgets::title_face(s)
                            .font_size(16.0)
                            .flex_grow(1.0f32)
                            .min_width(0.0)
                    }),
                    widgets::ghost_button(state, "Pause", move || {
                        develop::stop_download(state, &stop)
                    }),
                ))
                .style(|s| s.width_full().column_gap(12.0).items_center()),
            widgets::progress_bar(
                state,
                || Tone::Running,
                move || {
                    develop
                        .download
                        .with(|now| now.as_ref().map_or(0.0, develop::Download::fraction))
                },
            ),
            widgets::quiet(state, move || {
                develop
                    .download
                    .with(|now| now.as_ref().map(develop::Download::text))
                    .unwrap_or_default()
            }),
        )),
    )
    .style(move |s| s.apply_if(running.get().is_none(), |s| s.display(Display::None)));
    let rows = move || {
        let rows = stages
            .get()
            .into_iter()
            .map(|stage| stage_row(state, handles.clone(), stage))
            .collect::<Vec<_>>();
        Stack::vertical()
            .children(rows)
            .style(|s| s.width_full().min_width(0.0).row_gap(12.0))
    };
    page(
        state,
        Stack::vertical().children((
            progress,
            widgets::card(
                state,
                Stack::vertical().children((
                    widgets::heading("Training data", 20.0),
                    widgets::quiet(state, || {
                        "Positions scored by Leela, in stages that each add about as much as all \
                         before them. Training can begin with the first file, and a run takes up \
                         new files at its next pass. Every file is checked when it has arrived."
                            .to_owned()
                    }),
                    Stack::new()
                        .children(rows)
                        .style(|s| s.width_full().min_width(0.0)),
                    widgets::quiet(state, move || {
                        let folder = develop
                            .workshop
                            .with(|workshop| Workshop::data_folder(workshop).display().to_string());
                        format!("Folder: {folder}")
                    }),
                )),
            ),
        )),
    )
}

fn stage_row(state: AppState, handles: AppHandles, stage: training::Stage) -> impl IntoView {
    let missing = state.develop.stages.with_untracked(|stages| {
        stages
            .iter()
            .take(stage.number)
            .map(|one| one.bytes * (one.files - one.ready) as u64 / one.files.max(1) as u64)
            .sum::<u64>()
    });
    let busy = move || state.develop.download.with(Option::is_some);
    let action = if stage.is_ready() {
        Label::new("Ready")
            .style(|s| s.font_size(14.0).font_bold())
            .into_any()
    } else {
        let _ = &handles;
        widgets::ghost_button(
            state,
            format!("Download {}…", training::gigabytes(missing)),
            move || {
                if !busy() {
                    state.confirm.set(Some(Confirm::DownloadStage {
                        stage: stage.number,
                        bytes: missing,
                    }));
                }
            },
        )
        .style(move |s| s.apply_if(busy(), |s| s.display(Display::None)))
        .into_any()
    };
    Stack::horizontal()
        .children((
            Stack::vertical()
                .children((
                    Label::new(format!("Stage {}", stage.number))
                        .style(|s| s.font_size(14.0).font_bold()),
                    widgets::quiet(state, move || {
                        format!(
                            "{} of {} files · {} in this stage",
                            stage.ready,
                            stage.files,
                            training::gigabytes(stage.bytes)
                        )
                    }),
                    widgets::progress_bar(
                        state,
                        || Tone::Running,
                        move || stage.ready as f32 / stage.files.max(1) as f32,
                    ),
                ))
                .style(|s| {
                    s.flex_grow(1.0f32)
                        .flex_basis(0.0)
                        .min_width(0.0)
                        .row_gap(4.0)
                }),
            action,
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(16.0)
                .items_center()
        })
}

// --- Strength ------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Games(u32);

impl std::fmt::Display for Games {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} games", 2 * self.0)
    }
}

/// A side of the test in its picker, before and after one is chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Side(Option<Contender>);

impl std::fmt::Display for Side {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Some(side) => side.fmt(f),
            None => f.write_str("Choose an engine"),
        }
    }
}

fn strength_page(state: AppState, handles: AppHandles) -> impl IntoView {
    let develop = state.develop;
    let side = |label, signal: RwSignal<Option<Contender>>| {
        // A network from a run is no installed engine, so it joins the list when it is chosen.
        let extra = Memo::new(move |_| signal.get().filter(|side| side.network.is_some()));
        Stack::new()
            .children(move || {
                let sides = extra
                    .get()
                    .into_iter()
                    .chain(develop::contenders(state))
                    .map(|side| Side(Some(side)))
                    .collect::<Vec<_>>();
                widgets::picker_row(
                    state,
                    label,
                    move || Side(signal.get()),
                    sides,
                    move |side| signal.set(side.0),
                )
            })
            .style(|s| s.width_full().min_width(0.0))
    };
    let start = handles.clone();
    let setup = widgets::card(
        state,
        Stack::vertical().children((
            widgets::heading("Test the strength of an engine", 20.0),
            widgets::quiet(state, || {
                "Both engines play every opening with White and with Black. The result comes \
                 with its margin: a gain smaller than that may be luck."
                    .to_owned()
            }),
            side("New engine", develop.candidate),
            side("Against", develop.reference),
            widgets::picker_row(
                state,
                "Length",
                move || Games(develop.test_pairs.get()),
                [10, 25, 50, 100, 250, 500, 1000].map(Games),
                move |games| develop.test_pairs.set(games.0),
            ),
            widgets::picker_row(
                state,
                "Time",
                move || develop.test_time.get(),
                TimeControlPreset::ALL,
                move |time| develop.test_time.set(time),
            ),
            widgets::stepper_row(
                state,
                "Games at a time",
                "",
                move || develop.test_boards.get() as i32,
                move |boards| develop.test_boards.set(boards.max(1) as u32),
                1,
                tournament_setup::detected_safe_games() as i32,
            ),
            Stack::horizontal()
                .children((
                    widgets::quiet(state, move || match develop::test_obstacle(state) {
                        Some(reason) => reason,
                        None => {
                            let games = 2 * develop.test_pairs.get();
                            let time = develop.test_time.get().typical_game() * games
                                / develop.test_boards.get().max(1);
                            format!("{games} games, about {}", duration_text(time))
                        }
                    })
                    .style(|s| s.flex_grow(1.0f32).flex_basis(0.0).font_size(14.0)),
                    widgets::primary_button_when(
                        state,
                        "Start test",
                        move || develop::test_obstacle(state).is_none(),
                        move || develop::start_test(state, &start),
                    ),
                ))
                .style(|s| s.width_full().column_gap(12.0).items_center()),
        )),
    );
    let earlier = handles.clone();
    let waits = Memo::new(move |_| develop::needs_network(state));
    let can_go_back = Memo::new(move |_| {
        // Looked up again whenever the engines are.
        state.engine_health.track();
        develop::ateed_engine(state).is_some_and(|engine| strength::has_earlier_network(&engine))
    });
    page(
        state,
        Stack::vertical().children((
            running_test(state),
            setup,
            widgets::card(
                state,
                Stack::vertical()
                    .children((
                        widgets::section_label("Results", palette(state)),
                        Stack::new()
                            .children(move || test_list(state, develop.tests.get(), waits.get()))
                            .style(|s| s.width_full().min_width(0.0)),
                        widgets::ghost_button(
                            state,
                            "Go back to the earlier Ateed network",
                            move || develop::use_earlier_network(state, &earlier),
                        )
                        .style(move |s| {
                            s.apply_if(!can_go_back.get(), |s| s.display(Display::None))
                        }),
                    ))
                    .style(|s| s.items_start()),
            ),
        )),
    )
}

fn running_test(state: AppState) -> impl IntoView {
    let test = state.develop.test;
    let read = move |text: &dyn Fn(&develop::RunningTest) -> String| {
        test.with(|test| test.as_ref().map(text))
            .unwrap_or_default()
    };
    widgets::card(
        state,
        Stack::vertical().children((
            Stack::horizontal()
                .children((
                    Label::new(move || {
                        read(&|test| {
                            format!("{} against {}", test.plan.candidate, test.plan.reference)
                        })
                    })
                    .style(|s| {
                        widgets::title_face(s)
                            .font_size(16.0)
                            .flex_grow(1.0f32)
                            .flex_basis(0.0)
                            .min_width(0.0)
                            .text_wrap()
                    }),
                    widgets::ghost_button(state, "Stop", move || develop::stop_test(state)).style(
                        move |s| {
                            let stopping =
                                test.with(|test| test.as_ref().is_some_and(|test| test.stopping));
                            s.apply_if(stopping, |s| s.display(Display::None))
                        },
                    ),
                ))
                .style(|s| s.width_full().column_gap(12.0).items_center()),
            widgets::progress_bar(
                state,
                || Tone::Running,
                move || {
                    test.with(|test| {
                        test.as_ref().map_or(0.0, |test| {
                            test.tally.games() as f32 / test.planned().max(1) as f32
                        })
                    })
                },
            ),
            Label::new(move || {
                read(&|test| {
                    if test.tally.games() == 0 {
                        "The first game is being played".to_owned()
                    } else {
                        format!("{} · {}", test.tally.elo(), test.tally.text())
                    }
                })
            })
            .style(|s| s.font_size(20.0).font_bold()),
            widgets::quiet(state, move || {
                read(&|test| {
                    let progress = format!("{} of {} games", test.tally.games(), test.planned());
                    if test.stopping {
                        format!("{progress} · stopping")
                    } else {
                        format!(
                            "{progress} · about {} left",
                            duration_text(test.time_left())
                        )
                    }
                })
            }),
        )),
    )
    .style(move |s| s.apply_if(test.with(Option::is_none), |s| s.display(Display::None)))
}

fn test_list(state: AppState, tests: Vec<TestRecord>, waits: bool) -> impl IntoView {
    if tests.is_empty() {
        return widgets::quiet(state, || "Finished tests are listed here.".to_owned()).into_any();
    }
    let now = i64::try_from(now_unix_ms() / 1_000).unwrap_or(i64::MAX);
    let rows = tests
        .into_iter()
        .map(|test| test_row(state, test, now, waits))
        .collect::<Vec<_>>();
    Stack::vertical()
        .children(rows)
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0))
        .into_any()
}

fn test_row(state: AppState, test: TestRecord, now: i64, waits: bool) -> impl IntoView {
    // The first network cannot be a loss: without one the engine does not play at all.
    let offered = waits || test.tally.is_certain_gain();
    let games = test.tally.games();
    let mut about = format!("{games} games");
    if !test.is_complete() {
        about = format!("{games} of {} games, stopped", test.planned);
    }
    about += &format!(
        " · {} · {}",
        test.time_control,
        logic::age_text(test.started, now)
    );
    if let Some(error) = &test.error {
        about += &format!("\nIt ended with: {error}");
    }
    let verdict = match &test.network {
        None => "",
        Some(_) if waits => "Mujrim Ateed has no network that works here, so this one can be used.",
        Some(_) if offered => "The gain is larger than its margin.",
        Some(_) => {
            "The gain is not larger than its margin, so this network is not offered for use."
        }
    };
    let started = test.started;
    let mut buttons = vec![
        widgets::ghost_button(state, "Delete", move || {
            state.confirm.set(Some(Confirm::DeleteTest(started)))
        })
        .into_any(),
    ];
    if let Some(network) = test.network.clone().filter(|_| offered) {
        buttons.push(
            widgets::ghost_button(state, "Use this network", move || {
                state
                    .confirm
                    .set(Some(Confirm::UseNetwork(network.clone())))
            })
            .into_any(),
        );
    }
    Stack::horizontal()
        .children((
            Stack::vertical()
                .children((
                    Label::new(format!("{} against {}", test.candidate, test.reference))
                        .style(|s| s.font_size(14.0).font_bold().min_width(0.0).text_wrap()),
                    Label::new(format!("{} · {}", test.tally.elo(), test.tally.text()))
                        .style(|s| s.font_size(16.0)),
                    widgets::quiet(state, move || {
                        format!("{about}\n{verdict}").trim_end().to_owned()
                    }),
                ))
                .style(|s| {
                    s.flex_grow(1.0f32)
                        .flex_basis(240.0)
                        .min_width(0.0)
                        .row_gap(4.0)
                }),
            widgets::button_row(buttons),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(12.0)
                .row_gap(8.0)
                .items_center()
                .flex_wrap(FlexWrap::Wrap)
        })
}

// --- Engines -------------------------------------------------------------------------------

fn engines_page(state: AppState, handles: AppHandles) -> impl IntoView {
    let again = handles.clone();
    let rows = move || {
        let engines = state.installed.get().engines.clone();
        if engines.is_empty() {
            return widgets::quiet(state, || {
                "No engines were found. Put engine programs into the engines folder beside the \
                 app, then open this page again."
                    .to_owned()
            })
            .into_any();
        }
        let missing = mujrim_protocols::catalog::BUNDLED_ENGINES
            .iter()
            .map(|(_, name)| *name)
            .filter(|name| !engines.iter().any(|engine| engine.name.starts_with(name)))
            .collect::<Vec<_>>()
            .join(", ");
        let mut rows = engines
            .into_iter()
            .map(|engine| engine_row(state, handles.clone(), engine).into_any())
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            rows.push(
                widgets::quiet(state, move || format!("Not installed: {missing}")).into_any(),
            );
        }
        Stack::vertical()
            .children(rows)
            .style(|s| s.width_full().min_width(0.0).row_gap(16.0))
            .into_any()
    };
    page(
        state,
        Stack::vertical().children(widgets::card(
            state,
            Stack::vertical().children((
                Stack::horizontal()
                    .children((
                        widgets::heading("Installed engines", 20.0),
                        widgets::ghost_button(state, "Check again", move || {
                            engine_checks::check_again(state, &again)
                        }),
                    ))
                    .style(|s| s.width_full().justify_between().items_center()),
                widgets::quiet(state, || {
                    "Each engine is started once to see whether it loads its network and finds a \
                     move. The speed is measured for two seconds on one thread."
                        .to_owned()
                }),
                rows(),
            )),
        )),
    )
}

fn engine_row(
    state: AppState,
    handles: AppHandles,
    engine: QuickTournamentEngine,
) -> impl IntoView {
    let pal = palette(state);
    let path = engine.path;
    let health = {
        let path = path.clone();
        Memo::new(move |_| state.engine_health.with(|known| known.get(&path).cloned()))
    };
    let speed = {
        let path = path.clone();
        Memo::new(move |_| state.develop.speeds.with(|known| known.get(&path).cloned()))
    };
    let measuring = move || {
        state
            .develop
            .speeds
            .with(|known| known.values().any(|speed| *speed == Speed::Measuring))
    };
    let ready = move || health.with(|health| matches!(health, Some(EngineHealth::Ready(_))));
    let facts = move || match health.get() {
        Some(EngineHealth::Ready(facts)) => {
            let network = if facts.network.is_empty() {
                "built in".to_owned()
            } else {
                facts.network
            };
            let mut text = format!("{} · network {network}", facts.name);
            if !facts.build.is_empty() {
                text += &format!(" · {} build", facts.build);
            }
            text
        }
        _ => String::new(),
    };
    let measured = move || match speed.get() {
        None => String::new(),
        Some(Speed::Measuring) => "Measuring…".to_owned(),
        Some(Speed::Known(speed)) => format!("{} positions/s", training::count_text(speed)),
        Some(Speed::Unknown(reason)) => format!("Speed not measured: {reason}"),
    };
    let shown_path = path.display().to_string();
    Stack::horizontal()
        .children((
            Stack::vertical()
                .children((
                    Label::new(engine.name).style(|s| s.font_size(14.0).font_bold()),
                    Label::new(move || {
                        health
                            .get()
                            .map_or_else(String::new, |health| health.text())
                    })
                    .style(move |s| {
                        let pal = pal();
                        let failed =
                            health.with(|health| matches!(health, Some(EngineHealth::Failed(_))));
                        s.font_size(12.0)
                            .min_width(0.0)
                            .text_wrap()
                            .color(if failed {
                                theme::tone(&pal, Tone::Failed)
                            } else {
                                theme::tone(&pal, Tone::Done)
                            })
                    }),
                    widgets::quiet(state, facts)
                        .style(move |s| s.apply_if(!ready(), |s| s.display(Display::None))),
                    widgets::quiet(state, move || shown_path.clone()),
                ))
                .style(|s| {
                    s.flex_grow(1.0f32)
                        .flex_basis(280.0)
                        .min_width(0.0)
                        .row_gap(4.0)
                }),
            Label::new(measured).style(|s| s.font_size(14.0).min_width(0.0).text_wrap()),
            widgets::ghost_button(state, "Measure speed", move || {
                develop::measure_speed(state, &handles, path.clone())
            })
            .style(move |s| s.apply_if(!ready() || measuring(), |s| s.display(Display::None))),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(16.0)
                .row_gap(8.0)
                .items_center()
                .flex_wrap(FlexWrap::Wrap)
        })
}
