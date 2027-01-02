//! New puzzles, the rush, and the puzzles that return.

use floem::prelude::*;
use floem::taffy::style::FlexWrap;
use mujrim_study::progress::Mode;
use mujrim_study::puzzles::{self, Theme};
use mujrim_study::training_store::TrainingItem;

use crate::app_core::layout;
use crate::app_core::palette::Tone;
use crate::app_core::practice::{Level, Rush, rush_name, subject};
use crate::app_core::rounds::{SIZES, Set};
use crate::app_core::tournament_live::format_clock_ms;

use super::super::super::actions;
use super::super::super::confirm::Confirm;
use super::super::super::courses;
use super::super::super::openings;
use super::super::super::practice::{self, Kind, Phase, Source};
use super::super::super::state::{AppHandles, AppState};
use super::super::super::theme;
use super::super::super::widgets::{self, Rows, only_when};

const ROW_PX: f64 = 48.0;

pub fn page(state: AppState, handles: AppHandles) -> impl IntoView {
    let shown = Memo::new(move |_| {
        let solving = state.board.active_puzzle.with(Option::is_some);
        (solving, solving && state.practice.rushing())
    });
    Stack::new()
        .children(move || match shown.get() {
            (true, true) => rush(state, handles.clone()).into_any(),
            (true, false) => puzzle(state, handles.clone()).into_any(),
            (false, _) => hub(state, handles.clone()).into_any(),
        })
        .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32))
}

/// What counts in a rush: the time, the solved ones and the mistakes that are left.
fn rush(state: AppState, handles: AppHandles) -> impl IntoView {
    let of_rush = move |read: fn(&Rush, u64) -> String| {
        let now = state.clock_now_ms.get();
        state.practice.rush.with(|rush| {
            rush.as_ref()
                .map_or_else(String::new, |rush| read(rush, now))
        })
    };
    let large = |text: Label| {
        text.style(|s| {
            widgets::title_face(s)
                .font_size(40.0)
                .line_height(1.1)
                .flex_grow(1.0f32)
        })
    };
    super::column(vec![
        super::title(move || headline(state)).into_any(),
        Stack::horizontal()
            .children((
                large(Label::new(move || {
                    of_rush(|rush, now| {
                        rush.left_ms(now).map_or_else(
                            || "No clock".to_owned(),
                            |left| format_clock_ms(Some(left)),
                        )
                    })
                })),
                large(Label::new(move || {
                    of_rush(|rush, _| rush.solved.to_string())
                }))
                .style(move |s| {
                    s.flex_grow(0.0f32)
                        .color(theme::rgba(theme::palette(state.theme()).accent))
                }),
            ))
            .style(|s| s.width_full().items_center().column_gap(12.0))
            .into_any(),
        widgets::quiet(state, move || {
            of_rush(|rush, _| match Rush::LIVES.saturating_sub(rush.missed) {
                0 | 1 => "The next mistake ends it.".to_owned(),
                left => format!("You can miss {} more.", left - 1),
            })
        })
        .into_any(),
        widgets::button_row(vec![
            widgets::ghost_button(state, "Stop", move || practice::end_rush(state, &handles))
                .into_any(),
        ])
        .into_any(),
    ])
}

/// The puzzle on the board of this screen, or the line that is played from memory there.
pub fn puzzle(state: AppState, handles: AppHandles) -> impl IntoView {
    let phase = move || state.practice.phase.get();
    let settled = move || matches!(phase(), Phase::Solved | Phase::Shown);
    let course = move || state.practice.source.get() == Source::Course;
    let line = move || matches!(state.practice.source.get(), Source::Course | Source::Line);
    let in_set = move || state.practice.source.get() == Source::Set;
    let back_handles = handles.clone();
    let next_handles = handles.clone();
    let line_handles = handles.clone();
    let read_handles = handles.clone();
    let skip_handles = handles.clone();
    let answer_handles = handles.clone();
    let analyse_handles = handles;
    super::column(vec![
        super::title(move || headline(state)).into_any(),
        widgets::wrapping_label(move || advice(state), move || theme::palette(state.theme()))
            .into_any(),
        only_when(
            Label::new(move || state.practice.hint.get()).style(move |s| {
                let scolds = state.practice.scolds.get();
                let pal = theme::palette(state.theme());
                widgets::title_face(s)
                    .apply_if(scolds, |s| s.color(theme::tone(&pal, Tone::Failed)))
                    .font_size(16.0)
                    .min_width(0.0)
                    .width_full()
                    .text_wrap()
            }),
            move || state.practice.hint.with(|hint| !hint.is_empty()),
        )
        .into_any(),
        widgets::button_row(vec![
            only_when(
                widgets::primary_button(state, "Next puzzle", move || {
                    practice::next(state, &next_handles);
                }),
                move || settled() && !line(),
            )
            .into_any(),
            only_when(
                widgets::primary_button(state, "Next line", move || {
                    practice::next(state, &line_handles);
                }),
                move || settled() && line(),
            )
            .into_any(),
            only_when(
                widgets::ghost_button(state, "Hint", move || practice::hint(state)),
                move || !settled(),
            )
            .into_any(),
            only_when(
                widgets::ghost_button(state, "Show the answer", move || {
                    practice::show_answer(state, &answer_handles);
                }),
                move || !settled(),
            )
            .into_any(),
            only_when(
                widgets::ghost_button(state, "Skip", move || practice::next(state, &skip_handles)),
                // In a set every puzzle has to be answered.
                move || !settled() && !line() && !in_set(),
            )
            .into_any(),
            only_when(
                widgets::ghost_button(state, "Once more", move || practice::again(state)),
                settled,
            )
            .into_any(),
            only_when(
                widgets::ghost_button(state, "Analyse this position", move || {
                    actions::explore_position(state, &analyse_handles);
                }),
                settled,
            )
            .into_any(),
            only_when(
                widgets::ghost_button(state, "All puzzles", move || practice::leave(state)),
                move || !line(),
            )
            .into_any(),
            only_when(
                widgets::ghost_button(state, "Back", move || {
                    openings::back(state, &back_handles);
                }),
                move || state.practice.source.get() == Source::Line,
            )
            .into_any(),
            only_when(
                widgets::ghost_button(state, "Read the line", move || {
                    if let Some(item) = state.board.active_puzzle.get_untracked()
                        && let Some((course, _)) = mujrim_study::courses::find_line(&item.puzzle.id)
                    {
                        courses::open_line(state, &read_handles, course, &item.puzzle.id);
                    }
                }),
                course,
            )
            .into_any(),
        ])
        .into_any(),
    ])
}

fn headline(state: AppState) -> String {
    match state.practice.phase.get() {
        Phase::Solving | Phase::OtherLine => state.board.active_puzzle.with(|item| match item {
            Some(item) if practice::white_solves(&item.puzzle) => "White to move".to_owned(),
            Some(_) => "Black to move".to_owned(),
            None => String::new(),
        }),
        Phase::Wrong(san) => format!("{san} is not the move."),
        Phase::Solved => "That is it.".to_owned(),
        Phase::Shown => "The answer".to_owned(),
    }
}

fn advice(state: AppState) -> String {
    let phase = state.practice.phase.get();
    let returns = state.practice.verdict.get();
    state.board.active_puzzle.with(|item| {
        let Some(item) = item else {
            return String::new();
        };
        let kind = Kind::of(&item.puzzle);
        match phase {
            Phase::Solving | Phase::OtherLine => match kind {
                Kind::Lines => "Play your line from memory.".to_owned(),
                Kind::Mistakes => "You missed the best move here. Find it now.".to_owned(),
                _ if state.practice.source.get() == Source::Set => state
                    .practice
                    .set
                    .with(|set| set.as_ref().map_or_else(String::new, Set::place)),
                _ => format!("Find the best move. Rated {}.", item.puzzle.rating),
            },
            Phase::Solved if kind == Kind::Missed => {
                format!("{}. {returns}", subject(&item.puzzle))
            }
            Phase::Wrong(_) | Phase::Solved => returns,
            Phase::Shown => format!("Step through it with the arrow keys. {returns}"),
        }
    })
}

fn capitalised(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

/// A theme or any, as it stands in the list of them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ThemeChoice(Option<Theme>);

impl std::fmt::Display for ThemeChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(theme) => f.write_str(&capitalised(theme.name())),
            None => f.write_str("Any theme"),
        }
    }
}

/// An opening or any, by its place among those of the puzzles.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OpeningChoice(Option<u16>);

impl std::fmt::Display for OpeningChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names = puzzles::bundled().openings();
        let name = self.0.and_then(|place| names.get(usize::from(place)));
        f.write_str(name.copied().unwrap_or("Any opening"))
    }
}

/// Everything that can be done with puzzles.
fn hub(state: AppState, handles: AppHandles) -> impl IntoView {
    let standing = state.practice.standing;
    super::column(vec![
        result(state, handles.clone()).into_any(),
        super::title(move || {
            standing.with(|standing| standing.rating).map_or_else(
                || "Puzzles".to_owned(),
                |rating| format!("Your rating: {rating}"),
            )
        })
        .into_any(),
        widgets::quiet(state, move || standing.with(practice::Standing::text)).into_any(),
        only_when(
            widgets::wrapping_label(
                move || state.practice.verdict.get(),
                move || theme::palette(state.theme()),
            ),
            move || state.practice.verdict.with(|text| !text.is_empty()),
        )
        .into_any(),
        fresh(state, handles.clone()).into_any(),
        rushes(state, handles.clone()).into_any(),
        repeated(state, handles.clone()).into_any(),
        returning(state, handles).into_any(),
    ])
}

/// How the last rush went.
fn result(state: AppState, handles: AppHandles) -> impl IntoView {
    let rush = state.practice.rush;
    let again = move || {
        if let Some(mode) = rush.with_untracked(|rush| rush.as_ref().map(|rush| rush.mode)) {
            practice::start_rush(state, &handles, mode);
        }
    };
    let about = move || {
        rush.with(|rush| match rush {
            Some(rush) if rush.is_record() => "Your best so far.".to_owned(),
            Some(rush) => match rush.best_before {
                Some(best) => format!("Your best is {best}."),
                None => "Solve one to set your first best.".to_owned(),
            },
            None => String::new(),
        })
    };
    let missed = move || {
        rush.with(|rush| match rush.as_ref().map_or(0, |rush| rush.missed) {
            0 => String::new(),
            1 => "The one you missed comes back tomorrow.".to_owned(),
            count => format!("The {count} you missed come back tomorrow."),
        })
    };
    only_when(
        widgets::card(
            state,
            Stack::vertical().children((
                super::title(move || {
                    rush.with(|rush| rush.as_ref().map_or_else(String::new, Rush::result))
                }),
                widgets::quiet(state, move || {
                    [about(), missed()].join(" ").trim().to_owned()
                }),
                widgets::button_row(vec![
                    widgets::ghost_button(state, "Once more", again).into_any(),
                    widgets::ghost_button(state, "Hide", move || rush.set(None)).into_any(),
                ]),
            )),
        ),
        move || rush.with(|rush| rush.as_ref().is_some_and(|rush| rush.over)),
    )
}

/// Puzzles that were not tried yet.
fn fresh(state: AppState, handles: AppHandles) -> impl IntoView {
    let choice = state.practice.choice;
    let start = handles.clone();
    let themes = std::iter::once(None).chain(Theme::all().map(Some));
    let openings = puzzles::bundled().openings().len() as u16;
    let openings = std::iter::once(None).chain((0..openings).map(Some));
    let weak = Memo::new(move |_| {
        state
            .practice
            .standing
            .with(|standing| standing.weak.clone())
    });
    widgets::card(
        state,
        Stack::vertical().children((
            widgets::section_label("New puzzles", move || theme::palette(state.theme())),
            widgets::picker_row(
                state,
                "Theme",
                move || ThemeChoice(choice.with(|choice| choice.theme)),
                themes.map(ThemeChoice),
                move |chosen| choice.update(|choice| choice.theme = chosen.0),
            ),
            widgets::picker_row(
                state,
                "Opening",
                move || OpeningChoice(choice.with(|choice| choice.opening)),
                openings.map(OpeningChoice),
                move |chosen| choice.update(|choice| choice.opening = chosen.0),
            ),
            widgets::segments_below(
                state,
                "How hard",
                move || choice.with(|choice| choice.level),
                Level::ALL,
                move |level| choice.update(|choice| choice.level = level),
            ),
            widgets::button_row(vec![
                widgets::primary_button(state, "Start", move || {
                    practice::begin(state, &start, Source::New);
                })
                .into_any(),
            ]),
            only_when(
                widgets::quiet(state, || "These go worse than the others:".to_owned()),
                move || weak.with(|weak| !weak.is_empty()),
            ),
            Stack::horizontal()
                .children(move || {
                    weak.get()
                        .into_iter()
                        .map(|theme| {
                            let handles = handles.clone();
                            widgets::ghost_button(state, capitalised(theme.name()), move || {
                                choice.update(|choice| {
                                    choice.theme = Some(theme);
                                    choice.opening = None;
                                });
                                practice::begin(state, &handles, Source::New);
                            })
                            .into_any()
                        })
                        .collect::<Vec<_>>()
                })
                .style(move |s| {
                    s.column_gap(8.0)
                        .row_gap(8.0)
                        .flex_wrap(FlexWrap::Wrap)
                        .apply_if(weak.with(Vec::is_empty), |s| s.hide())
                }),
        )),
    )
}

/// The three kinds of rush, each with the best result.
fn rushes(state: AppState, handles: AppHandles) -> impl IntoView {
    let keys = Mode::RUSHES.into_iter().enumerate().map(|(place, mode)| {
        let handles = handles.clone();
        let best = move || {
            let best = state
                .practice
                .standing
                .with(|standing| standing.best[place]);
            best.map_or_else(
                || "No result yet".to_owned(),
                |best| format!("Best: {best}"),
            )
        };
        Stack::vertical()
            .children((
                widgets::ghost_button(state, rush_name(mode), move || {
                    practice::start_rush(state, &handles, mode);
                })
                .style(|s| s.width_full().padding_horiz(6.0)),
                widgets::quiet(state, best).style(|s| s.width(floem::unit::Auto)),
            ))
            .style(|s| {
                s.flex_grow(1.0f32)
                    .flex_basis(80.0)
                    .min_width(0.0)
                    .items_center()
                    .row_gap(6.0)
            })
            .into_any()
    });
    widgets::card(
        state,
        Stack::vertical().children((
            widgets::section_label("Rush", move || theme::palette(state.theme())),
            widgets::quiet(state, || {
                "They get harder and harder. The third mistake ends it.".to_owned()
            }),
            Stack::horizontal()
                .children(keys.collect::<Vec<_>>())
                .style(|s| {
                    s.width_full()
                        .column_gap(8.0)
                        .row_gap(8.0)
                        .flex_wrap(FlexWrap::Wrap)
                }),
        )),
    )
}

/// The same puzzles again and again, faster each time.
fn repeated(state: AppState, handles: AppHandles) -> impl IntoView {
    let set = state.practice.set;
    let some = move || set.with(Option::is_some);
    let (go_on, take) = (handles.clone(), handles);
    let new = SIZES.map(|size| {
        let handles = take.clone();
        widgets::ghost_button(state, format!("{size} new"), move || {
            if set.with_untracked(|set| set.as_ref().is_some_and(Set::has_begun)) {
                state.confirm.set(Some(Confirm::NewSet(size)));
            } else {
                practice::new_set(state, &handles, size);
            }
        })
        .into_any()
    });
    widgets::card(
        state,
        Stack::vertical().children((
            widgets::section_label("The same ones again", move || theme::palette(state.theme())),
            widgets::quiet(state, || {
                "Solve a set of puzzles, then the whole set again, until the answers come at once."
                    .to_owned()
            }),
            only_when(
                Stack::vertical()
                    .children((
                        Label::new(move || {
                            set.with(|set| set.as_ref().map_or_else(String::new, Set::place))
                        })
                        .style(|s| widgets::title_face(s).font_size(16.0)),
                        widgets::quiet(state, move || {
                            set.with(|set| set.as_ref().and_then(Set::last).unwrap_or_default())
                        }),
                        widgets::button_row(vec![
                            widgets::primary_button(state, "Go on", move || {
                                practice::begin(state, &go_on, Source::Set);
                            })
                            .into_any(),
                        ]),
                    ))
                    .style(|s| s.width_full().min_width(0.0).row_gap(8.0)),
                some,
            ),
            widgets::button_row(Vec::from(new)),
        )),
    )
}

/// What comes back today: missed puzzles, mistakes and own lines.
fn returning(state: AppState, handles: AppHandles) -> impl IntoView {
    let kind = state.practice.kind;
    let rows = Memo::new(move |_| {
        let kind = kind.get();
        state.training_due.with(|due| {
            Rows::from(
                due.iter()
                    .filter(|item| kind.has(&item.puzzle))
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        })
    });
    let some = move || rows.with(|rows| !rows.is_empty());
    let start = handles.clone();
    widgets::card(
        state,
        Stack::vertical().children((
            widgets::section_label("To repeat", move || theme::palette(state.theme())),
            widgets::quiet(state, move || {
                practice::waiting_text(
                    state
                        .training_due
                        .with(|due| practice::waiting(due, kind.get())),
                )
            }),
            only_when(
                widgets::picker_row(
                    state,
                    "Which ones",
                    move || kind.get(),
                    Kind::ALL,
                    move |chosen| {
                        state.practice.verdict.set(String::new());
                        kind.set(chosen);
                    },
                ),
                move || kind.get() != Kind::All || some(),
            ),
            only_when(
                widgets::quiet(state, move || nothing_left(kind.get()).to_owned()),
                move || !some(),
            ),
            only_when(
                widgets::button_row(vec![
                    widgets::ghost_button(state, "Repeat", move || {
                        practice::begin(state, &start, Source::Again);
                    })
                    .into_any(),
                ]),
                some,
            ),
            widgets::long_list(
                move || rows.get(),
                |item: &TrainingItem| item.puzzle.id.clone(),
                ROW_PX,
                move |item| row(state, handles.clone(), item),
            )
            .style(move |s| {
                let rows = rows.with(|rows| rows.len()) as f64;
                s.height((rows * ROW_PX).min(layout::LIST_SCROLL_PX))
                    .apply_if(!some(), |s| s.hide())
            }),
        )),
    )
}

const fn nothing_left(kind: Kind) -> &'static str {
    match kind {
        Kind::Mistakes => {
            "Review one of your games and press “Practise in Learn” there. Its mistakes become \
             puzzles."
        }
        Kind::Lines => "Open a line in Repertoire and press “Practise this line”.",
        Kind::All | Kind::Missed => {
            "A puzzle you miss comes back tomorrow, and later each time you solve it."
        }
    }
}

fn row(state: AppState, handles: AppHandles, item: TrainingItem) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let id = item.puzzle.id.clone();
    let side = if practice::white_solves(&item.puzzle) {
        "White"
    } else {
        "Black"
    };
    let when = if item.is_new() { "new" } else { "repeat" };
    let detail = match Kind::of(&item.puzzle) {
        Kind::Lines | Kind::Mistakes => format!("{side} · {when}"),
        Kind::All | Kind::Missed => format!("{side} · {} · {when}", item.puzzle.rating),
    };
    Button::new()
        .children(
            Stack::horizontal()
                .children((
                    Label::new(subject(&item.puzzle)).style(|s| {
                        s.font_size(14.0)
                            .flex_grow(1.0f32)
                            .flex_basis(0.0)
                            .min_width(0.0)
                            .text_ellipsis()
                    }),
                    Label::new(detail).style(move |s| {
                        s.font_size(12.0)
                            .flex_shrink(0.0f32)
                            .color(theme::rgba(pal().text_secondary))
                    }),
                ))
                .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center()),
        )
        .on_click(move |_| practice::start(state, &handles, &id))
        .style(move |s| widgets::list_row(s, pal(), ROW_PX))
}
