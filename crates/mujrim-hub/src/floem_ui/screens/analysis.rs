//! Analysis: any position, with engines that keep thinking about it.

use floem::prelude::*;
use floem::style::Transition;
use floem::taffy::style::{Display, FlexWrap, Overflow};
use floem::text::FontWeight;

use crate::app_core::engine::{max_hash_mb, max_threads};
use crate::app_core::engine_check::EngineHealth;
use crate::app_core::feature::Feature;
use crate::app_core::live_analysis::{EngineView, Phase, agreement};
use crate::app_core::logic;
use crate::app_core::score::score_text;

use super::super::actions;
use super::super::explore;
use super::super::state::{AppHandles, AppState};
use super::super::theme;
use super::super::widgets;
use super::workspace;

pub fn screen(state: AppState, handles: AppHandles) -> impl IntoView {
    workspace::workspace(
        state,
        handles.clone(),
        Some(engine_bar(state, handles.clone()).into_any()),
        panel(state, handles),
    )
}

/// Starting and stopping the engines stays in sight while the panel scrolls.
fn engine_bar(state: AppState, handles: AppHandles) -> impl IntoView {
    let running = move || state.explore.running.get();
    let start = widgets::primary_button(state, "Start engine", {
        let handles = handles.clone();
        move || explore::start(state, &handles)
    })
    .style(move |s| s.apply_if(running(), |s| s.display(Display::None)));
    let stop = widgets::ghost_button(state, "Stop engine", {
        let handles = handles.clone();
        move || explore::stop(state, &handles)
    })
    .style(move |s| s.apply_if(!running(), |s| s.display(Display::None)));
    Stack::horizontal()
        .children((
            start,
            stop,
            widgets::quiet(state, move || {
                if running() {
                    "It goes on while you move. Space stops it.".to_owned()
                } else {
                    explore::chosen(state)
                        .iter()
                        .map(|engine| engine.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            })
            .style(|s| s.flex_grow(1.0f32).flex_basis(0.0)),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(12.0)
                .items_center()
        })
}

fn panel(state: AppState, handles: AppHandles) -> impl IntoView {
    let choosing = RwSignal::new(false);
    let setting_up = RwSignal::new(false);
    let explaining = RwSignal::new(true);
    Stack::vertical()
        .children((
            thoughts(state, handles.clone()),
            widgets::disclosure(
                state,
                "Engines and settings",
                choosing,
                engine_settings(state, handles.clone()),
            ),
            workspace::judged_moves_title(state),
            workspace::move_list(state, handles.clone()),
            workspace::ply_nav(state, handles.clone()),
            other_lines(state, handles.clone()),
            workspace::plain_words(state, explaining),
            widgets::disclosure(
                state,
                "Set up a position",
                setting_up,
                position_setup(state, handles.clone()),
            ),
            workspace::game_files(state, handles.clone()),
            widgets::ghost_button(state, "Save with my games", move || {
                actions::save_to_library(state, &handles);
            }),
        ))
        .style(|s| s.flex_col().width_full().min_width(0.0).row_gap(12.0))
}

/// Room for two rows about what several engines prefer.
const AGREEMENT_PX: f64 = 34.0;

/// What the engines think, one card for each.
fn thoughts(state: AppState, handles: AppHandles) -> impl IntoView {
    let views = state.explore.views;
    // The cards stay while the lines in them change, so that a move can be pressed.
    let count = Memo::new(move |_| views.with(Vec::len));
    Stack::vertical()
        .children((
            Stack::new()
                .children(move || {
                    let count = count.get();
                    if count == 0 {
                        return widgets::quiet(state, || {
                            "Start the engine to see the best moves here, or play moves on the \
                             board first."
                                .to_owned()
                        })
                        .into_any();
                    }
                    Stack::vertical()
                        .children(
                            (0..count)
                                .map(|slot| engine_card(state, handles.clone(), slot))
                                .collect::<Vec<_>>(),
                        )
                        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
                        .into_any()
                })
                .style(|s| s.width_full().min_width(0.0)),
            widgets::quiet(state, move || views.with(|views| agreement(views))).style(move |s| {
                s.min_height(AGREEMENT_PX)
                    .apply_if(count.get() < 2, |s| s.display(Display::None))
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

fn engine_card(state: AppState, handles: AppHandles, slot: usize) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let read = move |what: fn(&EngineView) -> String| {
        state
            .explore
            .views
            .with(|views| views.get(slot).map(what).unwrap_or_default())
    };
    let lines = (0..explore::MOST_LINES as usize)
        .map(|line| engine_line(state, handles.clone(), slot, line))
        .collect::<Vec<_>>();
    let header = Stack::horizontal()
        .children((
            Label::new(move || read(|view| view.name.clone())).style(|s| {
                s.font_size(13.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .min_width(0.0)
                    .flex_grow(1.0f32)
                    .text_ellipsis()
            }),
            Label::new(move || read(progress_text)).style(move |s| {
                s.font_size(12.0)
                    .flex_shrink(0.0f32)
                    .font_family(state.numbers_font())
                    .color(theme::rgba(pal().text_secondary))
            }),
        ))
        .style(|s| s.width_full().min_width(0.0).column_gap(8.0).items_center());
    let trouble = widgets::wrapping_label(move || read(problem), pal).style(move |s| {
        s.font_size(12.0)
            .apply_if(read(problem).is_empty(), |s| s.display(Display::None))
    });
    widgets::card(
        state,
        Stack::vertical()
            .children((
                header,
                trouble,
                widgets::only_when(best_move(state, slot), move || {
                    state.shows(Feature::BestMove)
                }),
                Stack::vertical()
                    .children(lines)
                    .style(|s| s.width_full().min_width(0.0).row_gap(6.0)),
            ))
            .style(|s| s.width_full().min_width(0.0).row_gap(10.0)),
    )
}

/// The move the engine would play, its score, and how deep it has looked.
fn best_move(state: AppState, slot: usize) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let best = Memo::new(move |_| {
        state.explore.views.with(|views| {
            let view = views.get(slot)?;
            let line = view.lines.first()?;
            let words = explore::line_text(&view.fen, &line.moves);
            Some((words.first().cloned()?, line.score, view.depth()))
        })
    });
    let depth = move || best.with(|best| best.as_ref().map_or(0, |(_, _, depth)| *depth));
    let bar = Stack::new()
        .children((Empty::new().style(move |s| {
            s.height_full()
                .width((depth_share(depth()) * 100.0).pct())
                .border_radius(3.0)
                .background(theme::rgba(pal().accent))
                .transition(floem::style::Width, Transition::ease_in_out(theme::APPEAR))
        }),))
        .style(move |s| {
            s.width_full()
                .height(6.0)
                .border_radius(3.0)
                .background(theme::rgba(pal().border))
        });
    let words = Stack::horizontal()
        .children((
            Label::new(move || {
                best.with(|best| {
                    best.as_ref()
                        .map_or_else(|| "…".to_owned(), |(san, _, _)| san.clone())
                })
            })
            .style(|s| s.font_size(26.0).font_bold().flex_grow(1.0f32)),
            score_chip(state, move || {
                best.with(|best| best.as_ref().map(|(_, score, _)| *score))
            })
            .style(|s| s.height(28.0).width(68.0).font_size(14.0)),
        ))
        .style(|s| s.width_full().items_center().column_gap(8.0));
    Stack::vertical()
        .children((widgets::quiet(state, || "Best move".to_owned()), words, bar))
        .style(move |s| {
            let pal = pal();
            let found = best.with(Option::is_some);
            s.width_full()
                .min_width(0.0)
                .row_gap(6.0)
                .padding(12.0)
                .border(1.0)
                .border_radius(theme::RADIUS_KEY)
                .border_color(theme::rgba(if found { pal.accent } else { pal.edge() }))
                .background(theme::rgba(pal.well))
        })
}

/// How much of its bar a depth fills. Every further step takes longer, so it fills less.
fn depth_share(depth: i32) -> f64 {
    1.0 - (-f64::from(depth.max(0)) / 16.0).exp()
}

/// A score, white when White is better and dark when Black is, like the score bar.
fn score_chip(state: AppState, score: impl Fn() -> Option<i32> + Copy + 'static) -> Label {
    let pal = move || theme::palette(state.theme());
    Label::new(move || score().map(score_text).unwrap_or_default()).style(move |s| {
        let s = s
            .width(56.0)
            .height(22.0)
            .flex_shrink(0.0f32)
            .items_center()
            .justify_center()
            .font_size(12.0)
            .font_bold()
            .font_family(state.numbers_font())
            .border(1.0)
            .border_radius(6.0);
        match score() {
            None => s
                .border_color(Color::TRANSPARENT)
                .background(theme::rgba(pal().border)),
            Some(score) if score < 0 => s
                .border_color(theme::rgba(pal().edge()))
                .background(Color::from_rgb8(14, 13, 12))
                .color(Color::from_rgb8(240, 238, 232)),
            Some(_) => s
                .border_color(theme::rgba(pal().edge()))
                .background(Color::from_rgb8(245, 243, 236))
                .color(Color::from_rgb8(24, 21, 18)),
        }
    })
}

fn progress_text(view: &EngineView) -> String {
    match view.phase {
        Phase::Starting => "Starting…".to_owned(),
        Phase::Failed(_) => String::new(),
        Phase::Finished if view.lines.is_empty() => "The game is over here".to_owned(),
        _ if view.lines.is_empty() => "Thinking…".to_owned(),
        _ => [format!("depth {}", view.depth()), view.speed_text()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
    }
}

fn problem(view: &EngineView) -> String {
    match &view.phase {
        Phase::Failed(reason) => format!(
            "It stopped: {reason}. Start it again, choose another one below, or check it on the \
             Engines page of Develop."
        ),
        _ => String::new(),
    }
}

/// Room for a score and two rows of moves.
const LINE_PX: f64 = 44.0;

/// A score and the moves after it. Every move can be pressed.
fn engine_line(state: AppState, handles: AppHandles, slot: usize, line: usize) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let shown = Memo::new(move |_| {
        state.explore.views.with(|views| {
            let view = views.get(slot)?;
            let line = view.lines.get(line)?;
            Some((line.score, explore::line_text(&view.fen, &line.moves)))
        })
    });
    let wanted = move || state.explore.lines.get().clamp(1, explore::MOST_LINES) as usize;
    let moves = (0..explore::LINE_MOVES)
        .map(|index| {
            let word = move || {
                shown.with(|shown| {
                    shown
                        .as_ref()
                        .and_then(|(_, words)| words.get(index).cloned())
                })
            };
            let handles = handles.clone();
            Button::new()
                .children(Label::new(move || word().unwrap_or_default()))
                .on_click(move |_| explore::play_line(state, &handles, slot, line, index + 1))
                .style(move |s| {
                    let pal = pal();
                    let text = if index == 0 {
                        pal.text_primary
                    } else {
                        pal.text_secondary
                    };
                    widgets::content_color(s, theme::rgba(text))
                        .height(22.0)
                        .padding_horiz(4.0)
                        .border(0.0)
                        .border_radius(4.0)
                        .font_size(13.0)
                        .apply_if(index == 0, |s| s.font_bold())
                        .background(Color::TRANSPARENT)
                        .hover(|s| s.background(theme::rgba(pal.well)))
                        .apply_if(word().is_none(), |s| s.display(Display::None))
                })
        })
        .collect::<Vec<_>>();
    Stack::horizontal()
        .children((
            score_chip(state, move || {
                shown.with(|shown| shown.as_ref().map(|(score, _)| *score))
            }),
            // What will stand here, until the first line arrives.
            Empty::new().style(move |s| {
                s.width((72 - 12 * line.min(3) as i32).pct())
                    .height(10.0)
                    .margin_top(6.0)
                    .border_radius(5.0)
                    .background(theme::rgba(pal().border))
                    .apply_if(shown.with(Option::is_some), |s| s.display(Display::None))
            }),
            Stack::horizontal().children(moves).style(|s| {
                s.flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_width(0.0)
                    .height_full()
                    .flex_wrap(FlexWrap::Wrap)
                    .overflow_x(Overflow::Clip)
                    .overflow_y(Overflow::Clip)
            }),
        ))
        .style(move |s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(8.0)
                .items_start()
                // The panel does not move while lines arrive, change and grow.
                .height(LINE_PX)
                .flex_shrink(0.0f32)
                .apply_if(line >= wanted(), |s| s.display(Display::None))
        })
}

fn engine_settings(state: AppState, handles: AppHandles) -> impl IntoView {
    let engines = {
        let handles = handles.clone();
        Stack::new()
            .children(move || {
                let rows = explore::roster(state)
                    .into_iter()
                    .map(|engine| {
                        let failed =
                            state
                                .engine_health
                                .with(|known| match known.get(&engine.path) {
                                    Some(EngineHealth::Failed(_)) => " (does not work)",
                                    _ => "",
                                });
                        let label = format!("{}{failed}", engine.name);
                        let path = engine.path.clone();
                        let pressed = handles.clone();
                        widgets::toggle_row(
                            state,
                            label,
                            move || {
                                explore::chosen(state)
                                    .iter()
                                    .any(|engine| engine.path == path)
                            },
                            move |on| explore::choose(state, &pressed, &engine, on),
                        )
                        .into_any()
                    })
                    .collect::<Vec<_>>();
                Stack::vertical()
                    .children(rows)
                    .style(|s| s.width_full().min_width(0.0).row_gap(6.0))
                    .into_any()
            })
            .style(|s| s.width_full().min_width(0.0))
    };
    let step = move |handles: &AppHandles, change: fn(AppState, i32)| {
        let handles = handles.clone();
        move |value| explore::configure(state, &handles, || change(state, value))
    };
    Stack::vertical()
        .children((
            engines,
            widgets::stepper_row(
                state,
                "Lines",
                "",
                move || state.explore.lines.get(),
                step(&handles, |state, value| state.explore.lines.set(value)),
                1,
                explore::MOST_LINES,
            ),
            widgets::stepper_row(
                state,
                "Threads",
                "",
                move || state.engine_cfg.get().threads,
                step(&handles, |state, value| {
                    state.engine_cfg.update(|cfg| cfg.threads = value);
                }),
                1,
                max_threads(),
            ),
            widgets::memory_row(
                state,
                "Hash",
                move || state.engine_cfg.get().hash_mb,
                step(&handles, |state, value| {
                    state.engine_cfg.update(|cfg| cfg.hash_mb = value);
                }),
                max_hash_mb(),
            ),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

/// Lines that were left for another one. Pressing one brings it back.
fn other_lines(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let none = move || state.board.other_lines.with(Vec::is_empty);
    Stack::vertical()
        .children((
            workspace::pane_title("Other lines"),
            Stack::new()
                .children(move || {
                    let fen = state.board.initial_fen.get();
                    let now = state.board.move_log.get();
                    let rows = state
                        .board
                        .other_lines
                        .get()
                        .into_iter()
                        .map(|line| {
                            let shared = line.iter().zip(&now).take_while(|(a, b)| a == b).count();
                            let text = logic::board_at_ply(&fen, &line, shared)
                                .map(|board| {
                                    explore::line_text(&board.to_fen(), &line[shared..]).join(" ")
                                })
                                .unwrap_or_default();
                            let handles = handles.clone();
                            Button::new()
                                .children(
                                    Label::new(text).style(|s| s.min_width(0.0).text_ellipsis()),
                                )
                                .on_click(move |_| {
                                    explore::show_line(state, &handles, line.clone(), shared + 1);
                                })
                                .style(move |s| {
                                    widgets::quiet_choice(s, pal(), false)
                                        .width_full()
                                        .min_width(0.0)
                                        .height(30.0)
                                        .padding_horiz(8.0)
                                        .justify_start()
                                        .font_size(13.0)
                                })
                        })
                        .collect::<Vec<_>>();
                    Stack::vertical()
                        .children(rows)
                        .style(|s| s.width_full().min_width(0.0).row_gap(4.0))
                        .into_any()
                })
                .style(|s| s.width_full().min_width(0.0)),
        ))
        .style(move |s| {
            s.width_full()
                .min_width(0.0)
                .row_gap(8.0)
                .apply_if(none(), |s| s.display(Display::None))
        })
}

pub(super) fn position_setup(state: AppState, handles: AppHandles) -> impl IntoView {
    let button = |label: &'static str, act: fn(AppState, &AppHandles)| {
        let handles = handles.clone();
        widgets::ghost_button(state, label, move || act(state, &handles)).into_any()
    };
    let shown = move |read: fn(&types::Board) -> bool| {
        state
            .board
            .game
            .with(|game| game.as_ref().is_some_and(|game| read(&game.board)))
    };
    let castling = |label: &'static str, right: u8, has: fn(&types::Board) -> bool| {
        let handles = handles.clone();
        widgets::toggle_row(
            state,
            label,
            move || shown(has),
            move |on| {
                if on != shown(has) {
                    actions::toggle_edit_castle(state, &handles, right);
                }
            },
        )
        .into_any()
    };
    let side = handles.clone();
    Stack::vertical()
        .children((
            widgets::quiet(state, || {
                "Paste a position (FEN), or switch on the editor and put the pieces where you want \
                 them."
                    .to_owned()
            }),
            widgets::text_field(state.board.edit_fen)
                .style(move |s| s.font_family(state.numbers_font())),
            widgets::button_row(vec![
                button("Use this FEN", actions::apply_edit_fen),
                button("Copy FEN", |state, _| actions::copy_fen(state)),
                button("Starting position", actions::startpos_edit),
                button("Empty board", actions::clear_edit_board),
            ]),
            widgets::toggle_row(
                state,
                "Edit the board",
                move || state.board.editing.get(),
                move |on| {
                    if on {
                        actions::start_edit(state);
                    } else {
                        actions::finish_edit(state);
                    }
                },
            ),
            Stack::vertical()
                .children((
                    widgets::toggle_row(
                        state,
                        "Black to move",
                        move || shown(|board| board.side_to_move == types::Color::Black),
                        move |black| {
                            let color = if black {
                                types::Color::Black
                            } else {
                                types::Color::White
                            };
                            actions::set_edit_side(state, &side, color);
                        },
                    ),
                    castling(
                        "White may castle short",
                        types::board::WHITE_KING_CASTLE,
                        |board| board.castling_rights & types::board::WHITE_KING_CASTLE != 0,
                    ),
                    castling(
                        "White may castle long",
                        types::board::WHITE_QUEEN_CASTLE,
                        |board| board.castling_rights & types::board::WHITE_QUEEN_CASTLE != 0,
                    ),
                    castling(
                        "Black may castle short",
                        types::board::BLACK_KING_CASTLE,
                        |board| board.castling_rights & types::board::BLACK_KING_CASTLE != 0,
                    ),
                    castling(
                        "Black may castle long",
                        types::board::BLACK_QUEEN_CASTLE,
                        |board| board.castling_rights & types::board::BLACK_QUEEN_CASTLE != 0,
                    ),
                    button("Next en passant square", actions::cycle_edit_ep),
                ))
                .style(move |s| {
                    s.width_full()
                        .min_width(0.0)
                        .row_gap(6.0)
                        .apply_if(!state.board.editing.get(), |s| s.display(Display::None))
                }),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(8.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deeper_search_fills_more_of_the_bar_but_never_all() {
        assert_eq!(depth_share(0), 0.0);
        assert!((1..100).all(|depth| depth_share(depth) < depth_share(depth + 1)));
        assert!(depth_share(100) < 1.0);
    }
}
