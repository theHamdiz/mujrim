//! The moves that games of the library and the opening book went on with.

use floem::prelude::*;
use floem::taffy::style::Overflow;

use crate::app_core::palette::GuiPalette;

use super::super::super::actions;
use super::super::super::openings::{self, KnownMove};
use super::super::super::state::{AppHandles, AppState};
use super::super::super::theme;
use super::super::super::widgets::{self, only_when};
use super::super::workspace;

const ROW_PX: f64 = 52.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Games {
    Lichess,
    Own,
}

impl std::fmt::Display for Games {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Lichess => "Lichess games",
            Self::Own => "My games",
        })
    }
}

pub fn page(state: AppState, handles: AppHandles) -> impl IntoView {
    let known = Memo::new({
        let handles = handles.clone();
        move |_| openings::known_moves(state, &handles)
    });
    let (save, study) = (handles.clone(), handles.clone());
    let analyse = handles.clone();
    let note = handles.clone();
    super::column(vec![
        super::title(move || {
            openings::name_here(state).map_or_else(
                || "Known moves here".to_owned(),
                |(name, code)| format!("{name} · {code}"),
            )
        })
        .into_any(),
        widgets::segments_row(
            state,
            "Count",
            move || {
                if state.explore_own.get() {
                    Games::Own
                } else {
                    Games::Lichess
                }
            },
            [Games::Lichess, Games::Own],
            move |games| state.explore_own.set(games == Games::Own),
        )
        .into_any(),
        widgets::quiet(state, move || {
            if state.explore_own.get() {
                state.library_read.get().text()
            } else {
                "Rated games on Lichess.".to_owned()
            }
        })
        .into_any(),
        only_when(
            widgets::quiet(state, move || {
                if state.explore_own.get() {
                    "Neither your games nor the opening book go on from this position."
                } else {
                    "Too few games came this far."
                }
                .to_owned()
            }),
            move || known.with(Vec::is_empty),
        )
        .into_any(),
        Stack::new()
            .children(move || {
                Stack::vertical()
                    .children(
                        known
                            .get()
                            .into_iter()
                            .map(|known| known_move(state, known))
                            .collect::<Vec<_>>(),
                    )
                    .style(|s| s.width_full().min_width(0.0).row_gap(6.0))
            })
            .style(|s| s.width_full().min_width(0.0))
            .into_any(),
        workspace::pane_title("Moves").into_any(),
        workspace::move_list(state, handles.clone()).into_any(),
        workspace::ply_nav(state, handles).into_any(),
        widgets::button_row(vec![
            only_when(
                widgets::ghost_button(state, "Study this opening", move || {
                    openings::study_opening(state, &study);
                }),
                move || openings::name_here(state).is_some(),
            )
            .into_any(),
            widgets::ghost_button(state, "Add to my lines", move || {
                openings::keep_line(state, &save);
            })
            .into_any(),
            widgets::ghost_button(state, "Analyse this position", move || {
                actions::explore_position(state, &analyse);
            })
            .into_any(),
        ])
        .into_any(),
        super::field(
            state,
            "Your note on this position",
            state.board.move_note,
            "What to remember here",
        )
        .into_any(),
        widgets::button_row(vec![
            widgets::ghost_button(state, "Save note", move || {
                actions::save_move_note(state, &note);
            })
            .into_any(),
        ])
        .into_any(),
    ])
}

fn known_move(state: AppState, known: KnownMove) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let uci = known.uci.clone();
    let shares = [known.white, known.draws, known.black];
    let counted = shares.iter().sum::<u64>() > 0;
    Button::new()
        .children(
            Stack::vertical()
                .children((
                    Stack::horizontal()
                        .children((
                            Label::new(known.san.clone())
                                .style(|s| s.font_size(14.0).font_bold().width(52.0)),
                            Label::new(known.text()).style(move |s| {
                                s.font_size(12.0)
                                    .flex_grow(1.0f32)
                                    .flex_basis(0.0)
                                    .min_width(0.0)
                                    .text_ellipsis()
                                    .color(theme::rgba(pal().text_secondary))
                            }),
                        ))
                        .style(|s| s.width_full().column_gap(8.0).items_center().min_width(0.0)),
                    only_when(result_bar(shares, pal), move || counted),
                ))
                .style(|s| s.width_full().row_gap(6.0).min_width(0.0)),
        )
        .on_click(move |_| actions::study_opening_move(state, uci.clone()))
        .style(move |s| widgets::list_row(s, pal(), ROW_PX))
}

/// White's wins, the draws and Black's wins, as wide as they are frequent.
fn result_bar(shares: [u64; 3], pal: impl Fn() -> GuiPalette + 'static) -> impl IntoView {
    let colors = [
        Color::from_rgb8(236, 236, 236),
        Color::from_rgb8(128, 128, 128),
        Color::from_rgb8(48, 48, 48),
    ];
    Stack::horizontal()
        .children(
            shares
                .into_iter()
                .zip(colors)
                .map(|(share, color)| {
                    Empty::new().style(move |s| {
                        s.height(6.0)
                            .flex_basis(0.0)
                            .flex_grow(share as f32)
                            .background(color)
                    })
                })
                .collect::<Vec<_>>(),
        )
        .style(move |s| {
            s.width_full()
                .height(8.0)
                .border(1.0)
                .border_color(theme::rgba(pal().edge()))
                .border_radius(4.0)
                .overflow_x(Overflow::Clip)
                .overflow_y(Overflow::Clip)
        })
}
