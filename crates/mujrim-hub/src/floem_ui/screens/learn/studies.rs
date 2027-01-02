//! Studies: chapters with variations, comments and drawn arrows.

use floem::prelude::*;
use mujrim_study::study_doc::Study;

use crate::app_core::logic;

use super::super::super::actions;
use super::super::super::confirm::Confirm;
use super::super::super::files;
use super::super::super::state::{AppHandles, AppState};
use super::super::super::theme;
use super::super::super::widgets::{self, only_when};
use super::super::workspace;

pub fn page(state: AppState, handles: AppHandles) -> impl IntoView {
    let importing = RwSignal::new(false);
    let is_open = Memo::new(move |_| state.board.active_study_id.with(Option::is_some));
    let create = handles.clone();
    let list = handles.clone();
    super::column(vec![
        super::title(move || match state.studies.with(Vec::len) {
            1 => "1 study".to_owned(),
            count => format!("{count} studies"),
        })
        .into_any(),
        Stack::new()
            .children(move || {
                Stack::vertical()
                    .children(
                        state
                            .studies
                            .get()
                            .into_iter()
                            .map(|study| study_entry(state, list.clone(), study))
                            .collect::<Vec<_>>(),
                    )
                    .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
            })
            .style(|s| s.width_full().min_width(0.0))
            .into_any(),
        only_when(chapter_view(state, handles.clone()), move || is_open.get()).into_any(),
        super::field(
            state,
            "Title of a new study",
            state.study_title,
            "Rook endings",
        )
        .into_any(),
        widgets::button_row(vec![
            widgets::ghost_button(state, "Create study", move || {
                actions::create_study(state, &create);
            })
            .into_any(),
        ])
        .into_any(),
        widgets::disclosure(
            state,
            "Import and export",
            importing,
            exchange(state, handles, is_open),
        )
        .into_any(),
    ])
}

fn exchange(state: AppState, handles: AppHandles, is_open: Memo<bool>) -> impl IntoView {
    let import = handles.clone();
    let downloads = handles.clone();
    Stack::vertical()
        .children((
            widgets::quiet(state, || {
                "Studies of Lichess can be saved there as PGN files and opened here.".to_owned()
            }),
            widgets::button_row(vec![
                widgets::ghost_button(state, "Import a study…", move || {
                    files::import_lichess_study(state, &import);
                })
                .into_any(),
                widgets::ghost_button(state, "Import all from Downloads", move || {
                    files::index_lichess_downloads(state, &downloads);
                })
                .into_any(),
                only_when(
                    widgets::ghost_button(state, "Export the open study…", move || {
                        actions::export_lichess_study(state, &handles);
                    }),
                    move || is_open.get(),
                )
                .into_any(),
            ]),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

fn study_entry(state: AppState, handles: AppHandles, study: Study) -> impl IntoView {
    let chapters = logic::counted(study.chapters.len(), "chapter");
    let author = study.annotator.rsplit('/').next().unwrap_or_default();
    let detail = if author.is_empty() {
        chapters
    } else {
        format!("{chapters} · {author}")
    };
    let id = study.id.clone();
    let shown = id.clone();
    let delete = id.clone();
    let name = study.title.clone();
    super::entry(
        state,
        study.title,
        detail,
        vec![
            only_when(
                widgets::ghost_button(state, "Open", move || {
                    actions::load_study(state, &handles, id.clone());
                }),
                move || {
                    state
                        .board
                        .active_study_id
                        .with(|open| open.as_deref() != Some(shown.as_str()))
                },
            )
            .into_any(),
            widgets::ghost_button(state, "Delete…", move || {
                state.confirm.set(Some(Confirm::DeleteStudy {
                    id: delete.clone(),
                    name: name.clone(),
                }));
            })
            .into_any(),
        ],
    )
}

/// The chapters of the open study, and the moves and the note of the one on the board.
fn chapter_view(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let open = move || {
        let id = state.board.active_study_id.get()?;
        state
            .studies
            .with(|studies| studies.iter().find(|study| study.id == id).cloned())
    };
    let add = handles.clone();
    let store = handles.clone();
    let note = handles.clone();
    widgets::card(
        state,
        Stack::vertical().children((
            super::title(move || open().map(|study| study.title).unwrap_or_default()),
            Stack::new()
                .children(move || {
                    let chapters = open().map(|study| study.chapters).unwrap_or_default();
                    Stack::vertical()
                        .children(
                            chapters
                                .into_iter()
                                .map(|chapter| {
                                    let id = chapter.id.clone();
                                    let shown = move || {
                                        state
                                            .board
                                            .active_chapter_id
                                            .with(|open| open.as_deref() == Some(id.as_str()))
                                    };
                                    Button::new()
                                        .children(chapter.title)
                                        .on_click(move |_| {
                                            actions::load_study_chapter(state, chapter.id.clone());
                                        })
                                        .style(move |s| {
                                            widgets::quiet_choice(s, pal(), shown())
                                                .width_full()
                                                .min_width(0.0)
                                                .padding(8.0)
                                                .justify_start()
                                                .border_radius(8.0)
                                                .font_size(14.0)
                                        })
                                })
                                .collect::<Vec<_>>(),
                        )
                        .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
                })
                .style(|s| s.width_full().min_width(0.0)),
            workspace::pane_title("Moves and variations"),
            tree(state),
            workspace::ply_nav(state, handles),
            super::field(
                state,
                "Comment on this move",
                state.board.move_note,
                "What the move is for",
            ),
            widgets::button_row(vec![
                widgets::ghost_button(state, "Save comment", move || {
                    actions::save_move_note(state, &note);
                })
                .into_any(),
            ]),
            super::field(
                state,
                "Title of a new chapter",
                state.chapter_title,
                "Chapter 2",
            ),
            widgets::button_row(vec![
                widgets::ghost_button(state, "Add chapter", move || {
                    actions::add_study_chapter(state, &add);
                })
                .into_any(),
                widgets::ghost_button(state, "Replace the moves with the board’s", move || {
                    actions::ask_to_replace_chapter(state, &store);
                })
                .into_any(),
            ]),
        )),
    )
}

fn tree(state: AppState) -> impl IntoView {
    let parts = Memo::new(move |_| actions::study_parts(state));
    let empty = move || parts.with(Vec::is_empty);
    Stack::vertical()
        .children((
            only_when(
                widgets::quiet(state, || {
                    "This chapter has no moves yet. Those you play on the board are added to it."
                        .to_owned()
                }),
                empty,
            ),
            super::reading(
                state,
                move || parts.get(),
                move |path| actions::jump_study_path(state, path),
            ),
        ))
        .style(|s| s.width_full().min_width(0.0))
}
