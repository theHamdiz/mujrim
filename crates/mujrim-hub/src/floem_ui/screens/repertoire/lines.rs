//! The lines somebody plays, to look at and to learn by heart.

use floem::prelude::*;
use mujrim_study::opening::{PrepSide, SavedLine};

use crate::app_core::logic;

use super::super::super::actions;
use super::super::super::confirm::Confirm;
use super::super::super::player_lists;
use super::super::super::practice::{self, Kind, Source};
use super::super::super::state::{AppHandles, AppState};
use super::super::super::theme;
use super::super::super::widgets::{self, only_when};
use super::super::workspace;

pub fn page(state: AppState, handles: AppHandles) -> impl IntoView {
    let has_moves = move || state.board.move_log.with(|moves| !moves.is_empty());
    super::column(vec![
        super::title(move || logic::counted(state.saved_lines.with(Vec::len), "line")).into_any(),
        due(state, handles.clone()).into_any(),
        only_when(
            widgets::quiet(state, || {
                "Play the moves of a line on the board, name it and save it. Then practise it \
                 until you know it."
                    .to_owned()
            }),
            move || !has_moves(),
        )
        .into_any(),
        only_when(editor(state, handles.clone()), has_moves).into_any(),
        saved(state, handles.clone()).into_any(),
        workspace::pane_title("What others play").into_any(),
        player_lists::panel(state, handles).into_any(),
    ])
}

/// The line on the board: a new one, or a saved one that is changed.
fn editor(state: AppState, handles: AppHandles) -> impl IntoView {
    let is_open = move || state.line_open.with(Option::is_some);
    let (save, change, new) = (handles.clone(), handles.clone(), handles.clone());
    super::column(vec![
        workspace::pane_title("The line on the board").into_any(),
        workspace::move_list(state, handles.clone()).into_any(),
        workspace::ply_nav(state, handles).into_any(),
        super::field(state, "Name", state.line_name, "Such as Najdorf, main line").into_any(),
        widgets::picker_row(
            state,
            "I play",
            move || state.prep_side.get(),
            PrepSide::ALL,
            move |side| state.prep_side.set(side),
        )
        .into_any(),
        super::field(
            state,
            "Notes",
            state.prep_notes,
            "Plans and things to remember",
        )
        .into_any(),
        widgets::button_row(vec![
            only_when(
                widgets::primary_button(state, "Save line", move || {
                    actions::save_preparation(state, &save);
                }),
                move || !is_open(),
            )
            .into_any(),
            only_when(
                widgets::primary_button(state, "Save changes", move || {
                    actions::save_preparation(state, &change);
                }),
                is_open,
            )
            .into_any(),
            widgets::ghost_button(state, "New line", move || {
                actions::new_preparation(state, &new);
            })
            .into_any(),
        ])
        .into_any(),
    ])
    .style(|s| s.flex_grow(0.0f32))
}

/// The saved lines, those for White first.
fn saved(state: AppState, handles: AppHandles) -> impl IntoView {
    let of_side = move |side: PrepSide| {
        let lines = state.saved_lines.with(|all| {
            let lines = all.iter().filter(|line| line.side == side);
            lines.cloned().collect::<Vec<_>>()
        });
        let title = match side {
            PrepSide::White => "As White",
            PrepSide::Black => "As Black",
        };
        let pal = move || theme::palette(state.theme());
        let title = (!lines.is_empty()).then(|| widgets::section_label(title, pal).into_any());
        let handles = handles.clone();
        let lines = lines
            .into_iter()
            .map(move |line| saved_line(state, handles.clone(), line).into_any());
        title.into_iter().chain(lines).collect::<Vec<_>>()
    };
    Stack::vertical()
        .children(move || {
            // What is known of them changes with every try.
            state.training_due.track();
            PrepSide::ALL
                .into_iter()
                .flat_map(&of_side)
                .collect::<Vec<_>>()
        })
        .style(move |s| {
            s.width_full()
                .min_width(0.0)
                .row_gap(8.0)
                .apply_if(state.saved_lines.with(Vec::is_empty), |s| s.hide())
        })
}

/// The lines that return today, own ones and those of courses.
fn due(state: AppState, handles: AppHandles) -> impl IntoView {
    let waiting = Memo::new(move |_| {
        state
            .training_due
            .with(|due| practice::waiting(due, Kind::Lines))
    });
    only_when(
        widgets::card(
            state,
            Stack::vertical().children((
                widgets::section_label("To repeat", move || theme::palette(state.theme())),
                widgets::quiet(state, move || practice::waiting_text(waiting.get())),
                widgets::button_row(vec![
                    widgets::ghost_button(state, "Repeat", move || {
                        practice::begin(state, &handles, Source::Line);
                    })
                    .into_any(),
                ]),
            )),
        ),
        move || waiting.get() != (0, 0),
    )
}

fn saved_line(state: AppState, handles: AppHandles, line: SavedLine) -> impl IntoView {
    let moves = logic::counted(line.moves.len().div_ceil(2), "move");
    let known = practice::known_line(&handles, &line);
    let mut detail = format!("{moves} · {}", known.label());
    if !line.notes.is_empty() {
        detail = format!("{detail} · {}", line.notes);
    }
    let name = line.name.clone();
    let (open, delete) = (line.id.clone(), line.id.clone());
    let load = handles.clone();
    super::entry(
        state,
        line.name.clone(),
        detail,
        vec![
            widgets::ghost_button(state, "Practise", move || {
                let started =
                    practice::drill(state, &handles, &line.initial_fen, &line.moves, line.side);
                if let Err(error) = started {
                    state.board.status.set(error);
                }
            })
            .into_any(),
            widgets::ghost_button(state, "Show", move || {
                actions::load_preparation(state, &load, open.clone());
            })
            .into_any(),
            widgets::ghost_button(state, "Delete…", move || {
                state.confirm.set(Some(Confirm::DeleteLine {
                    id: delete.clone(),
                    name: name.clone(),
                }));
            })
            .into_any(),
        ],
    )
}
