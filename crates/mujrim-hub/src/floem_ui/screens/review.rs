//! Review: the games of the library, and what went right and wrong in one of them.

use std::time::Duration;

use floem::prelude::*;
use floem::taffy::style::Display;

use crate::app_core::feature::Feature;
use crate::app_core::layout;
use crate::app_core::logic;
use crate::app_core::review::{JudgedMove, Pace};
use crate::app_core::score::score_text;
use crate::app_core::settings::ReviewTab;

use super::super::actions;
use super::super::eval_graph;
use super::super::files;
use super::super::game_report;
use super::super::reviews;
use super::super::session::{GameInfo, game_details};
use super::super::state::{AppHandles, AppState};
use super::super::theme;
use super::super::widgets::{self, only_when};
use super::workspace;

/// The height of a game in the list, with the gap below it.
const GAME_ROW_PX: f64 = 56.0;
/// How long after the last letter the list is searched.
const TYPING_PAUSE: Duration = Duration::from_millis(150);

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    search_while_typing(state, handles.clone());
    workspace::workspace(
        state,
        handles.clone(),
        Some(header(state, handles.clone()).into_any()),
        panel(state, handles),
    )
}

fn search_while_typing(state: AppState, handles: AppHandles) {
    Effect::new(move |before: Option<()>| {
        let asked = state.study_query.get();
        if before.is_none() {
            return;
        }
        let handles = handles.clone();
        Timer::after(TYPING_PAUSE, move || {
            if state.study_query.with_untracked(|now| *now == asked) {
                actions::refresh_study(state, &handles);
            }
        });
    });
}

/// The list is shown until there is a game, and whenever it is asked for.
fn lists_games(state: AppState) -> bool {
    state.reviews.choosing.get() || state.board.game.with(Option::is_none)
}

fn header(state: AppState, handles: AppHandles) -> impl IntoView {
    let list = Stack::vertical()
        .children((
            Stack::horizontal()
                .children((
                    Label::new(
                        move || match state.study_results.with(|games| games.len()) {
                            1 => "1 game".to_owned(),
                            count => format!("{count} games"),
                        },
                    )
                    .style(|s| widgets::title_face(s).font_size(16.0).flex_grow(1.0f32)),
                    widgets::ghost_button(state, "Import games…", {
                        let handles = handles.clone();
                        move || files::import_games(state, &handles)
                    }),
                    only_when(
                        widgets::ghost_button(state, "Back to the game", move || {
                            state.reviews.choosing.set(false);
                        }),
                        move || state.board.game.with(Option::is_some),
                    ),
                ))
                .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center()),
            widgets::text_field(state.study_query)
                .placeholder("Player, event, opening code or rating"),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0));
    Stack::vertical()
        .children((
            only_when(list, move || lists_games(state)),
            only_when(game_header(state, handles), move || !lists_games(state)),
        ))
        .style(|s| s.width_full().min_width(0.0))
}

fn game_header(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let info = move || {
        state.board.info.get().unwrap_or_else(|| GameInfo {
            white: "White".to_owned(),
            black: "Black".to_owned(),
            ..GameInfo::default()
        })
    };
    let running = move || state.reviews.running.get();
    let some_done = move || state.reviews.verdicts.with(|verdicts| !verdicts.is_empty());
    let complete = move || reviews::is_complete(state);
    let has_moves = move || state.board.move_log.with(|moves| !moves.is_empty());
    let begin = |label: &'static str| {
        let handles = handles.clone();
        widgets::primary_button_when(state, label, has_moves, move || {
            reviews::start(state, &handles);
        })
    };
    let buttons = widgets::button_row(vec![
        only_when(begin("Review game"), move || !running() && !some_done()).into_any(),
        only_when(begin("Go on with the review"), move || {
            !running() && some_done() && !complete()
        })
        .into_any(),
        only_when(
            widgets::ghost_button(state, "Review again", {
                let handles = handles.clone();
                move || reviews::start(state, &handles)
            }),
            move || !running() && complete(),
        )
        .into_any(),
        only_when(
            widgets::ghost_button(state, "Stop review", {
                let handles = handles.clone();
                move || reviews::stop(state, &handles)
            }),
            running,
        )
        .into_any(),
        widgets::ghost_button(state, "Analyse this position", {
            let handles = handles.clone();
            move || actions::explore_position(state, &handles)
        })
        .into_any(),
    ]);
    let coach = game_report::coach(state, &handles);
    let status = move || {
        if running() {
            reviews::progress_text(state)
        } else if complete() {
            format!(
                "Reviewed by {}.",
                state.reviews.review.with(|review| review.engine.clone())
            )
        } else if has_moves() {
            String::new()
        } else {
            "This game has no moves to review.".to_owned()
        }
    };
    Stack::vertical()
        .children((
            Stack::horizontal()
                .children((
                    Label::new(move || info().title()).style(|s| {
                        widgets::title_face(s)
                            .font_size(16.0)
                            .min_width(0.0)
                            .flex_grow(1.0f32)
                            .flex_basis(0.0)
                            .text_ellipsis()
                    }),
                    widgets::ghost_button(state, "All games", {
                        let handles = handles.clone();
                        move || {
                            actions::refresh_study(state, &handles);
                            state.reviews.choosing.set(true);
                        }
                    }),
                ))
                .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center()),
            only_when(widgets::quiet(state, move || info().details()), move || {
                !info().details().is_empty()
            }),
            buttons,
            only_when(widgets::quiet(state, status), move || !status().is_empty()),
            only_when(
                widgets::wrapping_label(move || state.reviews.notice.get(), pal)
                    .style(|s| s.font_size(12.0)),
                move || state.reviews.notice.with(|notice| !notice.is_empty()),
            ),
            only_when(coach, move || {
                state.shows(Feature::Coach) && game_report::is_judged(state)
            }),
            workspace::ply_nav(state, handles),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

fn panel(state: AppState, handles: AppHandles) -> impl IntoView {
    Stack::vertical()
        .children((
            only_when(game_list(state, handles.clone()), move || {
                lists_games(state)
            }),
            only_when(game_report(state, handles), move || !lists_games(state)),
        ))
        .style(|s| s.flex_col().width_full().min_width(0.0).flex_grow(1.0f32))
}

fn game_list(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let empty = move || state.study_results.with(|games| games.is_empty());
    Stack::vertical()
        .children((
            only_when(
                widgets::quiet(state, move || {
                    if state.study_query.with(|query| query.trim().is_empty()) {
                        "Games you finish and games you import are listed here."
                    } else {
                        "No game matches this search."
                    }
                    .to_owned()
                }),
                empty,
            ),
            widgets::long_list(
                move || state.study_results.get(),
                |game| game.id.clone(),
                GAME_ROW_PX,
                move |game| {
                    let id = game.id.clone();
                    let handles = handles.clone();
                    let title = GameInfo::from(&game.metadata).title();
                    let detail = game_details(&game.metadata);
                    Button::new()
                        .children(
                            Stack::vertical()
                                .children((
                                    Label::new(title).style(|s| {
                                        s.font_size(14.0)
                                            .font_bold()
                                            .min_width(0.0)
                                            .width_full()
                                            .text_ellipsis()
                                    }),
                                    Label::new(detail).style(move |s| {
                                        s.font_size(12.0)
                                            .min_width(0.0)
                                            .width_full()
                                            .text_ellipsis()
                                            .color(theme::rgba(pal().text_secondary))
                                    }),
                                ))
                                .style(|s| s.row_gap(2.0).width_full().min_width(0.0)),
                        )
                        .on_click(move |_| {
                            actions::load_library_game(state, &handles, id.clone());
                        })
                        .style(move |s| widgets::list_row(s, pal(), GAME_ROW_PX))
                },
            )
            .style(move |s| {
                s.flex_grow(1.0f32)
                    .flex_basis(layout::LIST_SCROLL_PX)
                    .min_height(layout::LIST_SCROLL_PX)
                    .apply_if(empty(), |s| s.display(Display::None))
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).flex_grow(1.0f32).row_gap(8.0))
}

fn game_report(state: AppState, handles: AppHandles) -> impl IntoView {
    let judged = move || game_report::is_judged(state);
    let time = only_when(
        widgets::picker_row(
            state,
            "Time",
            move || state.reviews.pace.get(),
            Pace::ALL,
            move |pace| state.reviews.pace.set(pace),
        ),
        move || !state.reviews.running.get(),
    );
    let report = vec![
        game_report::table(state, &handles).into_any(),
        game_report::principles(
            state,
            &handles,
            workspace::pane_title("Principles to work on"),
        )
        .into_any(),
        mistakes(state, handles.clone()).into_any(),
    ];
    let moves = vec![
        workspace::judged_moves_title(state).into_any(),
        workspace::move_list(state, handles.clone()).into_any(),
        time.into_any(),
        workspace::game_files(state, handles.clone()).into_any(),
    ];
    Stack::vertical()
        .children((
            only_when(eval_graph::score_graph(state, handles), judged),
            only_when(game_report::tabs(state), judged),
            game_report::page(state, ReviewTab::Report, report),
            game_report::page(state, ReviewTab::Moves, moves),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .flex_grow(1.0f32)
                .row_gap(12.0)
        })
}

/// The moves that cost the most, with what was better.
fn mistakes(state: AppState, handles: AppHandles) -> impl IntoView {
    let some = move || !reviews::costly(state).is_empty();
    let step = |label: &'static str, forward: bool| {
        let handles = handles.clone();
        widgets::ghost_button(state, label, move || {
            reviews::step_to_mistake(state, &handles, forward);
        })
        .into_any()
    };
    let buttons = widgets::button_row(vec![
        step("Previous mistake", false),
        step("Next mistake", true),
        widgets::ghost_button(state, "Practise in Learn", {
            let handles = handles.clone();
            move || reviews::practise(state, &handles)
        })
        .into_any(),
    ]);
    Stack::vertical()
        .children((
            workspace::pane_title("Costly moves"),
            only_when(
                widgets::quiet(state, || "No mistakes or blunders so far.".to_owned()),
                move || !some(),
            ),
            Stack::new()
                .children(move || {
                    let fen = state.board.initial_fen.get();
                    let rows = state.reviews.verdicts.with(|verdicts| {
                        verdicts
                            .iter()
                            .enumerate()
                            .filter(|(_, verdict)| verdict.is_costly())
                            .map(|(index, verdict)| {
                                let number = logic::move_number(&fen, index);
                                mistake_row(state, handles.clone(), index + 1, number, verdict)
                            })
                            .collect::<Vec<_>>()
                    });
                    Stack::vertical()
                        .children(rows)
                        .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
                        .into_any()
                })
                .style(|s| s.width_full().min_width(0.0)),
            only_when(buttons, some),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

fn mistake_row(
    state: AppState,
    handles: AppHandles,
    ply: usize,
    number: usize,
    verdict: &JudgedMove,
) -> impl IntoView + use<> {
    let pal = move || theme::palette(state.theme());
    let dots = if verdict.by_white { "." } else { "…" };
    let played = format!("{number}{dots} {}", verdict.san);
    let annotation = verdict.annotation;
    let scores = format!(
        "{} → {}",
        score_text(verdict.before),
        score_text(verdict.after)
    );
    let better = format!("better {}", verdict.better);
    let (r, g, b) = verdict.annotation.rgb();
    Button::new()
        .children(
            Stack::horizontal()
                .children((
                    widgets::seal(move || Some(annotation), 20.0),
                    Label::new(played).style(|s| s.font_bold().width(74.0).text_ellipsis()),
                    Label::new(scores).style(|s| s.width(90.0).text_ellipsis()),
                    Label::new(better).style(|s| {
                        s.flex_grow(1.0f32)
                            .flex_basis(0.0)
                            .min_width(0.0)
                            .text_ellipsis()
                    }),
                ))
                .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center()),
        )
        .on_click(move |_| actions::view_ply(state, &handles, ply))
        .style(move |s| {
            let pal = pal();
            let shown = state.board.review_ply.get() == Some(ply);
            s.width_full()
                .min_width(0.0)
                .height(32.0)
                .padding_horiz(8.0)
                .font_size(13.0)
                .border(1.0)
                .border_radius(8.0)
                .border_color(if shown {
                    Color::from_rgb8(r, g, b)
                } else {
                    theme::rgba(pal.border)
                })
                .background(theme::card(state.theme()))
                .color(theme::rgba(pal.text_primary))
                .hover(|s| s.background(theme::rgba(pal.panel)))
        })
}
