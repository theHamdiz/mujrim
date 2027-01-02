//! The page of Develop where a trained network learns from stronger engines.

use floem::AnyView;
use floem::prelude::*;
use floem::taffy::style::FlexWrap;

use crate::app_core::drill::{Drill, Phase, Spot, Step};
use crate::app_core::palette::{GuiPalette, Tone};
use crate::app_core::training;

use super::super::confirm::Confirm;
use super::super::state::{AppHandles, AppState};
use super::super::tuning::{self, LENGTHS, Student};
use super::super::{develop, icons, theme, widgets};
use super::develop::{beside_a_list, choice_list, faint, page};

pub fn tuning_page(state: AppState, handles: AppHandles) -> impl IntoView {
    let tuning = state.develop.tuning;
    let shown = Memo::new(move |_| tuning.shown());
    let name = Memo::new(move |_| shown.with(|one| one.as_ref().map(|one| one.name.clone())));
    let detail = move || {
        if tuning.form.get() {
            form(state, handles.clone()).into_any()
        } else if name.get().is_some() {
            drill_detail(state, handles.clone(), shown).into_any()
        } else {
            first_time(state).into_any()
        }
    };
    page(
        state,
        Stack::vertical().children((beside_a_list(state, list(state), detail),)),
    )
}

fn pal(state: AppState) -> impl Fn() -> GuiPalette + Copy + 'static {
    move || theme::palette(state.theme())
}

fn list(state: AppState) -> impl IntoView {
    let tuning = state.develop.tuning;
    let lines = Memo::new(move |_| {
        let about = |drill: &Drill| match drill.phase() {
            Phase::Running if tuning::is_stopping(state, drill) => "Stopping".to_owned(),
            Phase::Running => drill.status.step.label().to_owned(),
            phase => phase.label().to_owned(),
        };
        tuning.drills.with(|drills| {
            let line = |drill: &Drill| (drill.name.clone(), about(drill));
            drills.iter().map(line).collect::<Vec<_>>()
        })
    });
    choice_list(
        state,
        "Fine-tuning",
        "New",
        move || tuning::open_form(state, None),
        lines,
        move |name| !tuning.form.get() && tuning.drill.with(|drill| drill.as_deref() == Some(name)),
        move |name| {
            tuning.form.set(false);
            tuning.drill.set(Some(name));
        },
    )
}

const WHAT_IT_DOES: &str = "A trained network plays stronger engines, and one of them scores every \
    position. It then learns from the positions it judged wrongly, mixed into the usual \
    training data so that it forgets nothing.\n\nThe new network has to pass an exam on positions \
    it never saw and win a match against the old one. Otherwise it is thrown away.";

fn first_time(state: AppState) -> impl IntoView {
    widgets::card(
        state,
        Stack::vertical()
            .children((
                widgets::heading("Learn from stronger engines", 20.0),
                widgets::body_copy(WHAT_IT_DOES, pal(state)),
                widgets::primary_button(state, "Set it up", move || tuning::open_form(state, None)),
            ))
            .style(|s| s.items_start()),
    )
}

#[derive(Clone, Debug, PartialEq)]
struct Chosen(Option<Student>);

impl std::fmt::Display for Chosen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Some(student) => student.fmt(f),
            None => f.write_str("No network yet"),
        }
    }
}

/// An engine for the last match, or none.
#[derive(Clone, Debug, PartialEq)]
struct Stranger(Option<(String, std::path::PathBuf)>);

impl std::fmt::Display for Stranger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.as_ref().map_or("None", |(name, _)| name))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Length(u64);

impl std::fmt::Display for Length {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} games", training::count_text(self.0))
    }
}

fn form(state: AppState, handles: AppHandles) -> impl IntoView {
    let tuning = state.develop.tuning;
    let blocked = Memo::new(move |_| tuning::obstacle(state));
    let students = Memo::new(move |_| {
        let chosen = tuning.student.get();
        let mut all = tuning::students(state);
        if let Some(chosen) = chosen.filter(|one| !all.iter().any(|known| known == one)) {
            all.insert(0, chosen);
        }
        all
    });
    let student = move || {
        let items = students.get().into_iter().map(|one| Chosen(Some(one)));
        widgets::picker_row(
            state,
            "Network",
            move || Chosen(tuning.student.get()),
            items.collect::<Vec<_>>(),
            move |chosen| tuning.student.set(chosen.0),
        )
    };
    let teachers = move || {
        let rows = tuning::teachers(state).into_iter().map(|engine| {
            let (known, path) = (engine.path.clone(), engine.path);
            widgets::check_row(
                state,
                engine.name,
                move || tuning.teachers.with(|teachers| teachers.contains(&known)),
                move |on| tuning::choose_teacher(state, &path, on),
            )
            .into_any()
        });
        let rows: Vec<AnyView> = rows.collect();
        if rows.is_empty() {
            return widgets::quiet(state, || {
                "No other engine is installed. Get one in Options → Downloads.".to_owned()
            })
            .into_any();
        }
        Stack::vertical()
            .children(rows)
            .style(|s| s.width_full().min_width(0.0))
            .into_any()
    };
    let stranger = move || {
        let taken = tuning.teachers.get();
        let engines = tuning::teachers(state);
        let named = move |path: &std::path::PathBuf| {
            let engine = engines.iter().find(|engine| engine.path == *path)?;
            Some((engine.name.clone(), engine.path.clone()))
        };
        let free = tuning::teachers(state)
            .into_iter()
            .filter(|engine| !taken.contains(&engine.path))
            .map(|engine| Stranger(Some((engine.name, engine.path))));
        let items: Vec<_> = std::iter::once(Stranger(None)).chain(free).collect();
        let active =
            Memo::new(move |_| Stranger(tuning.stranger.get().and_then(|path| named(&path))));
        widgets::picker_row(
            state,
            "Last match against",
            move || active.get(),
            items,
            move |one| tuning.stranger.set(one.0.map(|(_, path)| path)),
        )
    };
    widgets::card(
        state,
        Stack::vertical().children((
            widgets::heading("New fine-tuning", 20.0),
            widgets::text_row(state, "Name", tuning.name),
            full(student),
            widgets::section_label("Learn from", pal(state)),
            full(teachers).style(|s| s.width_full().max_height(240.0)),
            widgets::quiet(state, move || {
                let first = tuning.teachers.with(|teachers| teachers.first().cloned());
                let all = tuning::teachers(state);
                let judge = all
                    .into_iter()
                    .find(|engine| Some(&engine.path) == first.as_ref());
                judge.map_or_else(String::new, |engine| {
                    format!("{} was ticked first and scores the positions.", engine.name)
                })
            }),
            full(stranger),
            widgets::quiet(state, || {
                "An engine that taught it nothing. The new network may not do worse against it, \
                 which shows whether it learnt chess or only its teachers."
                    .to_owned()
            }),
            widgets::picker_row(
                state,
                "Length",
                move || Length(tuning.games.get()),
                LENGTHS.map(Length),
                move |length| tuning.games.set(length.0),
            ),
            widgets::quiet(state, || {
                "20,000 games take about an hour on 16 cores, and the match after them takes as \
                 long again. You can stop at any time and go on later."
                    .to_owned()
            }),
            widgets::button_row(vec![
                widgets::ghost_button(state, "Cancel", move || tuning.form.set(false)).into_any(),
                widgets::primary_button_when(
                    state,
                    "Start",
                    move || blocked.with(Option::is_none),
                    move || tuning::begin(state, &handles),
                )
                .into_any(),
            ]),
            widgets::only_when(
                widgets::quiet(state, move || blocked.get().unwrap_or_default())
                    .style(move |s| s.color(theme::tone(&pal(state)(), Tone::Failed))),
                move || blocked.with(Option::is_some),
            ),
        )),
    )
}

/// A part that is made anew when what it reads changes.
fn full<V: IntoView + 'static>(part: impl Fn() -> V + 'static) -> impl IntoView {
    Scroll::new(
        Stack::new()
            .children(part)
            .style(|s| s.width_full().min_width(0.0)),
    )
    .style(|s| s.width_full().min_width(0.0))
}

fn drill_detail(state: AppState, handles: AppHandles, shown: Memo<Option<Drill>>) -> impl IntoView {
    // Built anew only when its buttons change: one that is replaced while it is pressed does
    // nothing.
    let phase = Memo::new(move |_| {
        shown.with(|drill| {
            let drill = drill.as_ref()?;
            Some((
                drill.name.clone(),
                drill.phase(),
                tuning::is_stopping(state, drill),
            ))
        })
    });
    let head = move || {
        phase.get().map(|(name, phase, stopping)| {
            status(state, handles.clone(), shown, name, phase, stopping)
        })
    };
    let spots = Memo::new(move |_| {
        shown.with(|drill| {
            let findings = drill.as_ref()?.findings.as_ref()?;
            Some(findings.spots.clone())
        })
    });
    Stack::vertical()
        .children((
            Stack::new()
                .children(move || {
                    head().map_or_else(|| Empty::new().into_any(), IntoView::into_any)
                })
                .style(|s| s.width_full().min_width(0.0)),
            Stack::new()
                .children(move || {
                    spots.get().filter(|spots| !spots.is_empty()).map_or_else(
                        || Empty::new().into_any(),
                        |spots| weak_spots(state, &spots).into_any(),
                    )
                })
                .style(|s| s.width_full().min_width(0.0)),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(16.0))
}

fn status(
    state: AppState,
    handles: AppHandles,
    shown: Memo<Option<Drill>>,
    name: String,
    phase: Phase,
    stopping: bool,
) -> impl IntoView {
    let ask = {
        let name = name.clone();
        move || tuning::stop(state, &name)
    };
    let again = {
        let name = name.clone();
        move || tuning::go_on(state, &handles, &name)
    };
    let take = move || {
        let workshop = state.develop.workshop.get_untracked();
        let network = shown.with_untracked(|drill| drill.as_ref()?.network(&workshop));
        if let Some(network) = network {
            state.confirm.set(Some(Confirm::UseNetwork(network)));
        }
    };
    let buttons: Vec<AnyView> = match phase {
        Phase::Running if stopping => Vec::new(),
        Phase::Running => vec![widgets::ghost_button(state, "Stop", ask).into_any()],
        Phase::Stopped => vec![
            widgets::primary_button_when(
                state,
                "Continue",
                move || develop::training_obstacle(state).is_none(),
                again,
            )
            .into_any(),
        ],
        Phase::Accepted => {
            vec![widgets::primary_button(state, "Use this network", take).into_any()]
        }
        Phase::Refused => Vec::new(),
    };
    let about = move || {
        shown.with(|drill| {
            let Some(drill) = drill else {
                return String::new();
            };
            format!("Began with {}", drill.student())
        })
    };
    let hint = move || {
        shown.with(|drill| {
            let Some(drill) = drill else {
                return String::new();
            };
            match phase {
                Phase::Running if stopping => "It saves and stops.".to_owned(),
                Phase::Running => "It goes on when this window is closed.".to_owned(),
                Phase::Accepted => {
                    "It won its match, so this network is stronger than the one it began with."
                        .to_owned()
                }
                Phase::Refused => {
                    let verdict = drill.verdict.as_ref();
                    let reason = verdict.and_then(|verdict| verdict.reason.as_deref());
                    format!(
                        "The new network was not kept: {}. Your network stays as it was.",
                        reason.unwrap_or("it was not better")
                    )
                }
                Phase::Stopped => match (&drill.message, develop::training_obstacle(state)) {
                    (Some(message), _) => {
                        let advice = training::gpu_advice(message).unwrap_or_default();
                        format!("It ended with: {message}\n{advice}")
                            .trim_end()
                            .to_owned()
                    }
                    (None, Some(reason)) => reason,
                    (None, None) => "It goes on where it was.".to_owned(),
                },
            }
        })
    };
    let steps = Memo::new(move |_| shown.with(|drill| drill.as_ref().map(lines)));
    widgets::card(
        state,
        Stack::vertical().children((
            Stack::horizontal()
                .children((
                    Stack::vertical()
                        .children((
                            Label::new(name)
                                .style(|s| widgets::title_face(s).font_size(20.0).text_ellipsis()),
                            widgets::quiet(state, about).style(|s| s.font_size(14.0)),
                        ))
                        .style(|s| {
                            s.flex_grow(1.0f32)
                                .flex_basis(0.0)
                                .min_width(0.0)
                                .row_gap(4.0)
                        }),
                    verdict_mark(state, phase),
                    widgets::button_row(buttons),
                ))
                .style(|s| {
                    s.width_full()
                        .column_gap(12.0)
                        .row_gap(8.0)
                        .items_center()
                        .flex_wrap(FlexWrap::Wrap)
                }),
            Stack::new()
                .children(move || {
                    let lines = steps.get().unwrap_or_default();
                    let rows = lines.into_iter().map(|line| step_row(state, phase, line));
                    Stack::vertical()
                        .children(rows.collect::<Vec<_>>())
                        .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
                })
                .style(|s| s.width_full().min_width(0.0)),
            widgets::quiet(state, hint),
        )),
    )
}

/// How it ended, as a word in its colour.
fn verdict_mark(state: AppState, phase: Phase) -> impl IntoView {
    let tone = match phase {
        Phase::Accepted => Tone::Done,
        Phase::Refused => Tone::Paused,
        Phase::Running | Phase::Stopped => return Empty::new().into_any(),
    };
    Label::new(phase.label())
        .style(move |s| {
            s.font_size(14.0)
                .font_bold()
                .color(theme::tone(&pal(state)(), tone))
        })
        .into_any()
}

/// Where a step stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Done,
    Now,
    Later,
}

#[derive(Clone, Debug, PartialEq)]
struct Line {
    step: Step,
    place: Place,
    outcome: Option<String>,
    fraction: f32,
}

fn lines(drill: &Drill) -> Vec<Line> {
    let ended = drill.verdict.is_some();
    let line = |step: Step| {
        let outcome = drill.outcome(step);
        let place = if step < drill.status.step || (ended && outcome.is_some()) {
            Place::Done
        } else if step == drill.status.step && !ended {
            Place::Now
        } else {
            Place::Later
        };
        Line {
            step,
            place,
            outcome,
            fraction: drill.fraction(),
        }
    };
    drill.steps().map(line).collect()
}

fn step_row(state: AppState, phase: Phase, line: Line) -> impl IntoView {
    let Line {
        step,
        place,
        outcome,
        fraction,
    } = line;
    let tone = match (place, phase) {
        (Place::Done, _) => Some(Tone::Done),
        (Place::Now, Phase::Running) => Some(Tone::Running),
        (Place::Now, _) => Some(Tone::Paused),
        (Place::Later, _) => None,
    };
    let mark = Svg::new(if place == Place::Done {
        icons::CHECK
    } else {
        icons::CIRCLE
    })
    .style(move |s| {
        let pal = pal(state)();
        let color = tone.map_or(theme::rgba(pal.text_secondary), |tone| {
            theme::tone(&pal, tone)
        });
        s.size(16.0, 16.0).flex_shrink(0.0f32).color(color)
    });
    let bar = (place == Place::Now && fraction > 0.0).then(|| {
        let tone = tone.unwrap_or(Tone::Running);
        widgets::progress_bar(state, move || tone, move || fraction)
    });
    let words = Stack::horizontal()
        .children((
            Label::new(step.label()).style(move |s| {
                let pal = pal(state)();
                let later = place == Place::Later;
                s.font_size(14.0)
                    .min_width(0.0)
                    .text_wrap()
                    .apply_if(place == Place::Now, floem::style::Style::font_bold)
                    .apply_if(later, |s| s.color(theme::rgba(pal.text_secondary)))
            }),
            Stack::new().children(
                outcome
                    .map(|text| faint(state, text))
                    .into_iter()
                    .collect::<Vec<_>>(),
            ),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(16.0)
                .row_gap(2.0)
                .justify_between()
                .items_center()
                .flex_wrap(FlexWrap::Wrap)
        });
    Stack::horizontal()
        .children((
            mark,
            Stack::vertical()
                .children((
                    words,
                    Stack::new()
                        .children(bar.into_iter().collect::<Vec<_>>())
                        .style(|s| s.width_full()),
                ))
                .style(|s| {
                    s.flex_grow(1.0f32)
                        .flex_basis(0.0)
                        .min_width(0.0)
                        .row_gap(6.0)
                }),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(10.0)
                .padding_vert(4.0)
                .items_center()
        })
}

fn weak_spots(state: AppState, spots: &[Spot]) -> impl IntoView + use<> {
    let most = spots.iter().map(|spot| spot.lost).fold(0.0, f32::max);
    let row = |spot: &Spot| {
        let share = f64::from(spot.lost / most.max(f32::MIN_POSITIVE));
        let (topic, lost) = (spot.topic.clone(), spot.lost);
        let bar = Empty::new().style(move |s| {
            let pal = pal(state)();
            s.height(8.0)
                .width((share * 100.0).pct())
                .border_radius(4.0)
                .background(theme::rgba(pal.tone(Tone::Running)))
        });
        Stack::horizontal()
            .children((
                Label::new(topic).style(|s| {
                    s.width(220.0)
                        .flex_shrink(1.0f32)
                        .min_width(0.0)
                        .font_size(14.0)
                        .text_wrap()
                }),
                Stack::new()
                    .children((bar,))
                    .style(|s| s.flex_grow(1.0f32).flex_basis(80.0).min_width(40.0)),
                Label::new(format!("{lost:.2}")).style(|s| {
                    s.width(44.0)
                        .flex_shrink(0.0f32)
                        .justify_end()
                        .font_size(14.0)
                        .font_bold()
                }),
            ))
            .style(|s| {
                s.width_full()
                    .min_width(0.0)
                    .column_gap(12.0)
                    .items_center()
            })
    };
    let rows = spots.iter().map(row).collect::<Vec<_>>();
    widgets::card(
        state,
        Stack::vertical().children((
            widgets::section_label("Where it lost the most", pal(state)),
            widgets::quiet(state, || {
                "Points that a hundred moves cost in each kind of position.".to_owned()
            }),
            Stack::vertical()
                .children(rows)
                .style(|s| s.width_full().min_width(0.0).row_gap(10.0)),
        )),
    )
}
