//! Opening courses: all of them, one with its lines, and one line with what is said about it.

use floem::prelude::*;
use mujrim_study::courses::{Course, CourseLine, all};
use mujrim_study::opening::PrepSide;

use crate::app_core::logic::BoardPlyNav;
use crate::app_core::palette::Tone;
use crate::app_core::practice::Known;

use super::super::super::actions;
use super::super::super::courses;
use super::super::super::openings;
use super::super::super::practice::{self, Source};
use super::super::super::state::{AppHandles, AppState};
use super::super::super::theme;
use super::super::super::widgets::{self, only_when};
use super::super::workspace;

const ROW_PX: f64 = 48.0;
/// Room for a note of four rows.
const NOTE_PX: f64 = 132.0;

pub fn list(state: AppState, handles: AppHandles) -> impl IntoView {
    let of_side = |side: PrepSide, title| {
        let cards = all()
            .iter()
            .filter(|course| course.side == side)
            .map(|course| card(state, handles.clone(), course).into_any());
        std::iter::once(
            widgets::section_label(title, move || theme::palette(state.theme())).into_any(),
        )
        .chain(cards)
        .collect::<Vec<_>>()
    };
    super::column(
        [
            of_side(PrepSide::White, "For White"),
            of_side(PrepSide::Black, "For Black"),
        ]
        .into_iter()
        .flatten()
        .collect(),
    )
}

fn learned_text(state: AppState, course: &Course) -> String {
    let learned = state.courses.learned(course);
    format!("{learned} of {} learned", course.lines.len())
}

fn learned_bar(state: AppState, course: &'static Course) -> impl IntoView {
    widgets::progress_bar(
        state,
        || Tone::Done,
        move || state.courses.learned(course) as f32 / course.lines.len().max(1) as f32,
    )
}

fn card(state: AppState, handles: AppHandles, course: &'static Course) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    Button::new()
        .children(
            Stack::vertical()
                .children((
                    Label::new(course.title).style(|s| {
                        widgets::title_face(s)
                            .font_size(16.0)
                            .min_width(0.0)
                            .width_full()
                            .text_ellipsis()
                    }),
                    widgets::quiet(state, move || learned_text(state, course)),
                    learned_bar(state, course),
                ))
                .style(|s| s.width_full().min_width(0.0).row_gap(8.0).items_start()),
        )
        .on_click(move |_| courses::open(state, &handles, course))
        .style(move |s| {
            widgets::key(s, pal(), widgets::Face::Plain)
                .width_full()
                .min_width(0.0)
                .height(floem::unit::Auto)
                .justify_start()
                .padding(14.0)
                .border_radius(theme::RADIUS_KEY)
        })
}

/// A quality of an opening from 1 to 5, as so many filled dots.
fn quality(state: AppState, name: &'static str, value: u8) -> impl IntoView {
    let dots = (1..=5u8)
        .map(|dot| {
            Empty::new()
                .style(move |s| {
                    let pal = theme::palette(state.theme());
                    let fill = if dot <= value { pal.accent } else { pal.border };
                    s.size(8.0, 8.0)
                        .border_radius(4.0)
                        .background(theme::rgba(fill))
                })
                .into_any()
        })
        .collect::<Vec<_>>();
    Stack::horizontal()
        .children((
            widgets::quiet(state, move || name.to_owned())
                .style(|s| s.flex_grow(1.0f32).flex_basis(0.0)),
            Stack::horizontal()
                .children(dots)
                .style(|s| s.column_gap(5.0).items_center())
                .accessible_label(format!("{name}: {value} of 5")),
        ))
        .style(|s| s.width_full().items_center().column_gap(12.0))
}

/// One course with its lines.
pub fn course(state: AppState, handles: AppHandles, course: &'static Course) -> impl IntoView {
    let next = Memo::new(move |_| {
        state.courses.known.track();
        courses::next_to_learn(state, course, None)
    });
    let learn = handles.clone();
    let solve = handles.clone();
    let puzzles = courses::puzzles_of(course);
    let lines = course
        .lines
        .iter()
        .map(|line| row(state, handles.clone(), course, line).into_any())
        .collect::<Vec<_>>();
    super::column(vec![
        widgets::button_row(vec![
            widgets::ghost_button(state, "All courses", move || courses::leave(state)).into_any(),
        ])
        .into_any(),
        super::title(|| course.title.to_owned()).into_any(),
        widgets::wrapping_label(
            || course.about.to_owned(),
            move || theme::palette(state.theme()),
        )
        .into_any(),
        Stack::vertical()
            .children((
                quality(state, "Tactical", course.character.tactical),
                quality(state, "Aggressive", course.character.aggressive),
                quality(state, "Much to learn", course.character.study),
            ))
            .style(|s| s.width_full().row_gap(8.0))
            .into_any(),
        widgets::quiet(state, move || learned_text(state, course)).into_any(),
        learned_bar(state, course).into_any(),
        widgets::button_row(vec![
            only_when(
                widgets::primary_button(state, "Learn the next line", move || {
                    if let Some(id) = next.get_untracked() {
                        courses::open_line(state, &learn, course, &id);
                    }
                }),
                move || next.with(Option::is_some),
            )
            .into_any(),
            only_when(
                widgets::ghost_button(state, "Puzzles from this opening", move || {
                    if let Some(choice) = puzzles {
                        state.practice.choice.set(choice);
                        practice::begin(state, &solve, Source::New);
                    }
                }),
                move || puzzles.is_some(),
            )
            .into_any(),
        ])
        .into_any(),
        Stack::vertical()
            .children(lines)
            .style(|s| s.width_full().min_width(0.0))
            .into_any(),
    ])
}

fn row(
    state: AppState,
    handles: AppHandles,
    course: &'static Course,
    line: &'static CourseLine,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let id = course.line_id(line);
    let known = {
        let id = id.clone();
        Memo::new(move |_| state.courses.of(&id))
    };
    Button::new()
        .children(
            Stack::horizontal()
                .children((
                    Label::new(line.name).style(|s| {
                        s.font_size(14.0)
                            .flex_grow(1.0f32)
                            .flex_basis(0.0)
                            .min_width(0.0)
                            .text_ellipsis()
                    }),
                    Label::new(move || known.get().label()).style(move |s| {
                        let pal = pal();
                        let ink = match known.get() {
                            Known::Learned => pal.tone(Tone::Done),
                            Known::New => pal.text_secondary,
                            Known::Missed | Known::Returns => pal.text_primary,
                        };
                        s.font_size(12.0)
                            .flex_shrink(0.0f32)
                            .color(theme::rgba(ink))
                    }),
                ))
                .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center()),
        )
        .on_click(move |_| courses::open_line(state, &handles, course, &id))
        .style(move |s| widgets::list_row(s, pal(), ROW_PX))
}

/// One line, move by move.
pub fn line(
    state: AppState,
    handles: AppHandles,
    course: &'static Course,
    line: &'static CourseLine,
) -> impl IntoView {
    let id = course.line_id(line);
    let left = Memo::new(move |_| openings::left_the_line(state));
    let note = Memo::new(move |_| courses::note(state, line));
    let at_end = Memo::new(move |_| {
        let all = state.board.move_log.with(Vec::len);
        state.board.review_ply.get().unwrap_or(all) >= all
    });
    let (back, line_handles, step, analyse) = (
        handles.clone(),
        handles.clone(),
        handles.clone(),
        handles.clone(),
    );
    let drill = |label, id: String| {
        let handles = handles.clone();
        (label, move || courses::drill(state, &handles, &id))
    };
    let (label, first) = drill("Play it from memory", id.clone());
    let (_, second) = drill(label, id);
    super::column(vec![
        widgets::button_row(vec![
            widgets::ghost_button(state, "All lines", move || {
                courses::open(state, &back, course);
            })
            .into_any(),
        ])
        .into_any(),
        super::title(|| line.name.to_owned()).into_any(),
        widgets::quiet(state, || course.title.to_owned()).into_any(),
        widgets::card(
            state,
            Stack::vertical().children((
                Label::new(move || match note.get() {
                    Some((name, _)) => name,
                    None if left.get() => "Another way".to_owned(),
                    None => "The first position".to_owned(),
                })
                .style(|s| widgets::title_face(s).font_size(17.0)),
                widgets::wrapping_label(
                    move || match note.get() {
                        Some((_, "")) => "Look at the board and go on.".to_owned(),
                        Some((_, said)) => said.to_owned(),
                        None if left.get() => "This is not part of the line.".to_owned(),
                        None => "Press “Next move”, or use the arrow keys.".to_owned(),
                    },
                    move || theme::palette(state.theme()),
                ),
            )),
        )
        // What is below stays in place while the notes change.
        .style(|s| s.min_height(NOTE_PX))
        .into_any(),
        widgets::button_row(vec![
            only_when(
                widgets::primary_button(state, "Back to the line", move || {
                    openings::return_to_line(state, &line_handles);
                }),
                move || left.get(),
            )
            .into_any(),
            only_when(
                widgets::primary_button(state, "Next move", move || {
                    actions::navigate_board_ply(state, &step, BoardPlyNav::Next);
                }),
                move || !left.get() && !at_end.get(),
            )
            .into_any(),
            only_when(widgets::primary_button(state, label, first), move || {
                !left.get() && at_end.get()
            })
            .into_any(),
            only_when(widgets::ghost_button(state, label, second), move || {
                left.get() || !at_end.get()
            })
            .into_any(),
        ])
        .into_any(),
        workspace::move_list(state, handles.clone()).into_any(),
        workspace::ply_nav(state, handles).into_any(),
        widgets::button_row(vec![
            widgets::ghost_button(state, "Analyse this position", move || {
                actions::explore_position(state, &analyse);
            })
            .into_any(),
        ])
        .into_any(),
    ])
}
