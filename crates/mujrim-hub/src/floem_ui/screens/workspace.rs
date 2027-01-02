//! Single-window board workspace: play, analysis, tournaments.

use floem::prelude::*;
use floem::style::CursorStyle;
use floem::taffy::style::{Display, FlexWrap, Overflow};
use floem::text::FontWeight;

use mujrim_study::annotation::MoveAnnotation;
use mujrim_study::explain::{Remark, decode};
use mujrim_study::opening::START_FEN;
use mujrim_study::outcome::Forecast;

use crate::app_core::feature::Feature;
use crate::app_core::game_kind::GameKind;
use crate::app_core::layout;
use crate::app_core::logic::{self, MoveCell, MoveTableRow};
use crate::app_core::palette::Tone;
use crate::app_core::score::forecast;
use crate::app_core::settings::Screen;

use super::super::actions;
use super::super::board;
use super::super::chrome;
use super::super::clock;
use super::super::engine;
use super::super::eval_bar;
use super::super::eval_graph;
use super::super::events;
use super::super::hand;
use super::super::icons;
use super::super::likeness;
use super::super::openings;
use super::super::readiness;
use super::super::remote;
use super::super::second_thoughts;
use super::super::share;
use super::super::state::{AppHandles, AppState};
use super::super::theme;
use super::super::widgets::{self, Told};

pub fn playing(state: AppState, handles: AppHandles) -> impl IntoView {
    workspace(
        state,
        handles.clone(),
        Some(players(state, handles.clone()).into_any()),
        playing_sidebar(state, handles),
    )
}

/// Whether the side panel is under the board.
fn stacked(state: AppState) -> bool {
    let room = state.room();
    layout::panel_goes_under(room.width, room.height)
}

/// The height of the board in a window as narrow as a phone.
fn pocket_side(state: AppState) -> Option<f64> {
    let room = state.room();
    let beside = layout::POCKET_EVAL_PX + layout::POCKET_PAD;
    // An event has its own line over the board, the clocks, and its tables below.
    let above = match state.board.screen {
        Screen::Tournaments => 150.0,
        _ => hand::height(state),
    };
    state
        .is_pocket()
        .then(|| layout::pocket_board(room.width, room.height - above, beside))
}

/// A board with a panel beside it. `header` keeps its place while the panel scrolls.
pub(super) fn workspace(
    state: AppState,
    handles: AppHandles,
    header: Option<floem::AnyView>,
    sidebar: impl IntoView + 'static,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let dragging = RwSignal::new(false);
    let drag_origin_x = RwSignal::new(0.0);
    let drag_origin_width = RwSignal::new(layout::SIDEBAR_IDEAL_PX);
    Stack::new()
        .children((
            board_pane(state, handles.clone()).style(move |s| {
                if state.is_pocket() {
                    s.width_full().flex_grow(0.0f32).flex_shrink(0.0f32)
                } else if stacked(state) {
                    s.width_full()
                        .height((layout::STACKED_BOARD_FRACTION * 100.0).pct())
                        .flex_grow(0.0f32)
                        .flex_shrink(0.0f32)
                        .min_height(0.0)
                } else {
                    s.flex_grow(1.0f32)
                        .flex_shrink(1.0f32)
                        .min_width(layout::BOARD_MIN_PX)
                        .min_height(0.0)
                        .height_full()
                }
            }),
            split_handle(state, pal, dragging, drag_origin_x, drag_origin_width)
                .style(move |s| s.apply_if(stacked(state), |s| s.display(Display::None))),
            // On a phone the header scrolls with the rest, which has too little room under it.
            Scroll::new(
                Stack::vertical()
                    .children((
                        header
                            .map(|header| {
                                header
                                    .style(move |s| {
                                        s.width_full()
                                            .min_width(0.0)
                                            .flex_shrink(0.0f32)
                                            .padding(16.0)
                                            .padding_bottom(12.0)
                                            .border_bottom(1.0)
                                            .border_color(theme::rgba(pal().border))
                                    })
                                    .into_any()
                            })
                            .unwrap_or_else(|| Empty::new().into_any()),
                        Scroll::new(sidebar.style(|s| {
                            s.width_full()
                                .min_width(0.0)
                                .min_height_full()
                                .padding(16.0)
                                .padding_right(16.0 + layout::SCROLL_BAR_PX)
                        }))
                        .style(move |s| {
                            let s = s.scrollbar_width(layout::SCROLL_BAR_PX).width_full();
                            if state.is_pocket() {
                                s.flex_shrink(0.0f32)
                            } else {
                                s.min_height(0.0).flex_grow(1.0f32).flex_basis(0.0)
                            }
                        }),
                    ))
                    .style(move |s| {
                        s.width_full()
                            .min_width(0.0)
                            .apply_if(!state.is_pocket(), |s| s.height_full().min_height(0.0))
                    }),
            )
            .style(move |s| {
                let s = s
                    .scrollbar_width(layout::SCROLL_BAR_PX)
                    .min_height(0.0)
                    .background(theme::sheet(state.theme()))
                    .border_color(theme::rgba(pal().border));
                if stacked(state) {
                    s.width_full()
                        .flex_grow(1.0f32)
                        .flex_basis(0.0)
                        .border_top(1.0)
                } else {
                    let width = layout::clamp_sidebar_width(
                        state.settings.with(|settings| settings.sidebar_width_px),
                        state.room().width,
                    );
                    s.width(width)
                        .min_width(layout::SIDEBAR_MIN_PX)
                        .max_width(layout::SIDEBAR_MAX_PX)
                        .flex_grow(0.0f32)
                        .flex_shrink(0.0f32)
                        .height_full()
                        .border_left(1.0)
                }
            }),
        ))
        .style(move |s| {
            let s = if stacked(state) {
                s.flex_col()
            } else {
                s.flex_row()
            };
            s.size_full()
                .min_width(0.0)
                .min_height(0.0)
                .items_stretch()
                .color(theme::rgba(pal().text_primary))
                .overflow_x(Overflow::Clip)
                .overflow_y(Overflow::Clip)
                .keyboard_navigable()
        })
        .on_event(listener::KeyDown, move |_, event: &KeyEvent| {
            actions::handle_board_key(state, &handles, event)
        })
}

fn split_handle(
    state: AppState,
    pal: impl Fn() -> crate::app_core::palette::GuiPalette + Copy + 'static,
    dragging: RwSignal<bool>,
    drag_origin_x: RwSignal<f64>,
    drag_origin_width: RwSignal<f64>,
) -> impl IntoView {
    Empty::new()
        .style(move |s| {
            let active = dragging.get();
            s.width(layout::SPLIT_HANDLE_PX)
                .flex_shrink(0.0f32)
                .height_full()
                .cursor(CursorStyle::ColResize)
                .background(if active {
                    theme::rgba(pal().accent)
                } else {
                    Color::TRANSPARENT
                })
                .hover(|s| {
                    s.background(theme::rgba(pal().accent))
                        .cursor(CursorStyle::ColResize)
                })
                .transition(
                    floem::style::Background,
                    floem::style::Transition::ease_in_out(theme::HOVER),
                )
        })
        .on_event_stop(
            listener::PointerDown,
            move |cx, event: &floem::ui_events::pointer::PointerButtonEvent| {
                if let Some(pointer_id) = event.pointer.pointer_id {
                    cx.request_pointer_capture(pointer_id);
                }
                dragging.set(true);
                drag_origin_x.set(window_pointer_x(cx, event.state.logical_point()));
                drag_origin_width.set(
                    state
                        .settings
                        .with_untracked(|settings| settings.sidebar_width_px),
                );
            },
        )
        .on_event_cont(
            listener::PointerMove,
            move |cx, event: &floem::ui_events::pointer::PointerUpdate| {
                if !dragging.get_untracked() {
                    return;
                }
                let dx = window_pointer_x(cx, event.current.logical_point())
                    - drag_origin_x.get_untracked();
                let next = layout::apply_sidebar_drag(
                    drag_origin_width.get_untracked(),
                    dx,
                    Effect::untrack(|| state.room()).width,
                );
                state
                    .settings
                    .update(|settings| settings.sidebar_width_px = next);
            },
        )
        .on_event_stop(listener::PointerUp, move |_, _| {
            if dragging.get_untracked() {
                dragging.set(false);
                state.persist_settings();
            }
        })
        .on_event_stop(listener::LostPointerCapture, move |_, _| {
            if dragging.get_untracked() {
                dragging.set(false);
                state.persist_settings();
            }
        })
}

fn window_pointer_x(cx: &floem::event::EventCx, local: floem::kurbo::Point) -> f64 {
    (cx.world_transform.inverse() * local).x
}

fn board_pane(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let clocks = if state.board.screen == Screen::Tournaments {
        clock::live_clocks(state).into_any()
    } else {
        Empty::new()
            .style(|s| s.width_full().height(0.0))
            .into_any()
    };
    let grid = Memo::new(move |_| events::shows_grid(state));
    let boards = if state.board.screen == Screen::Tournaments {
        super::tournaments::live_grid(state, handles.clone()).into_any()
    } else {
        Empty::new().into_any()
    };
    Stack::vertical()
        .children((
            clocks.style(move |s| {
                if grid.get() {
                    s.display(Display::None).height(0.0)
                } else {
                    s
                }
            }),
            hand::row(state, &handles, true),
            Stack::horizontal()
                .children((
                    Stack::new()
                        .children(eval_bar::eval_bar(state).style(move |s| {
                            s.width_full()
                                .apply_if(!actions::shows_engine_help(state), |s| {
                                    s.display(Display::None)
                                })
                        }))
                        .style(move |s| {
                            let empty = state.board.game.with(Option::is_none)
                                && !state.board.editing.get();
                            let s = match pocket_side(state) {
                                Some(side) => s.width(layout::POCKET_EVAL_PX).height(side),
                                None => s.width(layout::EVAL_COLUMN_PX).height_full(),
                            };
                            s.flex_shrink(0.0f32).apply_if(
                                grid.get() || empty || !state.shows(Feature::EvalBar),
                                |s| s.display(Display::None),
                            )
                        }),
                    Stack::new()
                        .children((
                            board::board_view(state, handles.clone())
                                .style(|s| s.size_full().min_width(0.0).min_height(0.0)),
                            empty_board(state).style(move |s| {
                                if grid.get() || state.board.game.get().is_some() {
                                    s.display(Display::None)
                                } else {
                                    s.absolute().size_full()
                                }
                            }),
                        ))
                        .style(move |s| {
                            let s = match pocket_side(state) {
                                Some(side) => s.height(side),
                                None => s.height_full(),
                            };
                            s.flex_grow(1.0f32)
                                .flex_basis(0.0)
                                .min_width(0.0)
                                .min_height(0.0)
                        }),
                    chrome::screen_tools(state, handles.clone()).style(move |s| {
                        let empty = state.board.game.with(Option::is_none);
                        let hidden = empty || state.board.screen == Screen::Tournaments;
                        s.apply_if(hidden, |s| s.display(Display::None))
                    }),
                ))
                .style(move |s| {
                    let s = s
                        .size_full()
                        .flex_grow(1.0f32)
                        .min_width(0.0)
                        .min_height(0.0)
                        .column_gap(10.0);
                    if grid.get() {
                        s.display(Display::None).flex_grow(0.0f32).height(0.0)
                    } else if state.is_pocket() {
                        s.height(floem::unit::Auto)
                            .flex_grow(0.0f32)
                            .flex_wrap(FlexWrap::Wrap)
                            .gap(layout::POCKET_PAD)
                    } else {
                        s
                    }
                }),
            hand::row(state, &handles, false),
            piece_tray(state, handles.clone()).style(move |s| {
                if state.board.editing.get() {
                    s
                } else {
                    s.display(Display::None).height(0.0)
                }
            }),
            boards.style(move |s| {
                let s = s.apply_if(!grid.get(), |s| s.display(Display::None));
                match pocket_side(state) {
                    Some(side) => s.height(side).flex_grow(0.0f32),
                    None => s,
                }
            }),
            Label::new(move || state.board.status.get()).style(move |s| {
                s.font_size(12.0)
                    .height(24.0)
                    .padding_top(8.0)
                    .color(theme::rgba(pal().text_secondary))
                    .text_ellipsis()
                    .apply_if(grid.get(), |s| s.display(Display::None))
            }),
        ))
        .style(move |s| {
            let pad = if state.is_pocket() {
                layout::POCKET_PAD
            } else {
                12.0
            };
            s.flex_grow(1.0f32)
                .height_full()
                .min_width(0.0)
                .min_height(0.0)
                .padding(pad)
                .apply_if(state.is_pocket(), |s| s.height(floem::unit::Auto))
                .overflow_x(Overflow::Clip)
                .overflow_y(Overflow::Clip)
        })
}

/// What a board without a game says instead.
fn empty_board(state: AppState) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let (title, hint, step) = match state.board.screen {
        Screen::Review => (
            "No game chosen",
            "Choose a game from the list, or play one first.",
            Some(("Play a game", Screen::Play)),
        ),
        Screen::Tournaments => (
            "No game on the board",
            "Games appear here while the event runs. Finished ones are listed below.",
            None,
        ),
        Screen::Lichess => (
            "No game yet",
            "Ask for a game on Lichess, or watch one of your bots.",
            None,
        ),
        Screen::Servers => (
            "No game yet",
            "Connect to a server, then ask for a game or watch one.",
            None,
        ),
        _ => ("No game yet", "Start a game to see it here.", None),
    };
    let step = step.map_or_else(
        || Empty::new().into_any(),
        |(label, target)| {
            widgets::primary_button(state, label, move || state.screen.set(target)).into_any()
        },
    );
    widgets::card(
        state,
        Stack::vertical()
            .children((
                widgets::heading(title, 28.0),
                Label::new(hint).style(move |s| {
                    s.font_size(14.0)
                        .min_width(0.0)
                        .text_wrap()
                        .color(theme::rgba(pal().text_secondary))
                }),
                step,
            ))
            .style(|s| s.row_gap(12.0).items_center().min_width(0.0).width_full()),
    )
    .style(move |s| {
        s.size_full()
            .items_center()
            .justify_center()
            .color(theme::rgba(pal().text_primary))
    })
}

/// Who plays, with their clocks and whose turn it is.
pub(super) fn player_rows(state: AppState) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let over = move || game_is_over(state);
    let row = move |white: bool| {
        let color = if white {
            types::Color::White
        } else {
            types::Color::Black
        };
        let name = move || {
            state.board.info.with(|info| {
                info.as_ref().map_or_else(String::new, |info| {
                    if white { &info.white } else { &info.black }.clone()
                })
            })
        };
        let to_move = move || {
            !over()
                && state.board.game.with(|game| {
                    game.as_ref()
                        .is_some_and(|game| game.board.side_to_move == color)
                })
        };
        let turn = move || {
            if !to_move() {
                ""
            } else if state.searching.get() {
                "thinking…"
            } else {
                "to move"
            }
        };
        let shown = Memo::new(move |_| likeness::face(state, &name()));
        Stack::horizontal()
            .children((
                widgets::side_stone(state, white),
                widgets::avatar(move || shown.get(), 28.0),
                Label::new(name).style(|s| {
                    s.font_size(14.0)
                        .font_bold()
                        .min_width(0.0)
                        .flex_grow(1.0f32)
                        .flex_basis(0.0)
                        .text_ellipsis()
                }),
                play_clock(state, color),
                Label::new(turn).style(move |s| {
                    s.font_size(12.0)
                        .flex_shrink(0.0f32)
                        .color(theme::rgba(pal().text_secondary))
                }),
            ))
            .style(move |s| {
                s.width_full()
                    .min_width(0.0)
                    .padding_horiz(10.0)
                    .height(38.0)
                    .column_gap(10.0)
                    .items_center()
                    .border(1.0)
                    .border_radius(theme::RADIUS_KEY)
                    .background(theme::rgba(pal().well))
                    .border_color(if to_move() {
                        theme::rgba(pal().tone(Tone::Running))
                    } else {
                        theme::rgba(pal().border)
                    })
            })
    };
    Stack::vertical()
        .children((row(false), row(true)))
        .style(|s| s.width_full().min_width(0.0).row_gap(6.0))
}

/// Who plays, and how the game ended.
fn players(state: AppState, handles: AppHandles) -> impl IntoView {
    let over = move || game_is_over(state);
    let result = move || {
        state
            .board
            .info
            .with(|info| info.as_ref().map(|info| info.result.clone()))
            .filter(|result| result != "*")
            .unwrap_or_else(|| "The game ended without a result.".to_owned())
    };
    let ended = Stack::vertical()
        .children((
            Label::new(result).style(|s| widgets::title_face(s).font_size(20.0)),
            widgets::button_row(vec![
                widgets::primary_button(state, "Review this game", {
                    let handles = handles.clone();
                    move || actions::review_this_game(state, &handles)
                })
                .into_any(),
                widgets::ghost_button(state, "Share", {
                    let handles = handles.clone();
                    move || share::open(state, &handles)
                })
                .into_any(),
                widgets::ghost_button(state, "Play again", {
                    let handles = handles.clone();
                    move || readiness::start(state, &handles)
                })
                .into_any(),
                widgets::ghost_button(state, "Change players", move || {
                    state.play_setup.set(true);
                })
                .into_any(),
            ]),
        ))
        .style(move |s| {
            s.width_full()
                .min_width(0.0)
                .row_gap(8.0)
                .apply_if(!over(), |s| s.display(Display::None))
        });
    Stack::vertical()
        .children((player_rows(state), ended))
        .style(|s| s.width_full().min_width(0.0).row_gap(6.0))
}

/// What a side has left, in a game with clocks.
fn play_clock(state: AppState, side: types::Color) -> impl IntoView {
    let left = move || {
        let screen = state.board.screen;
        if remote::is_remote(screen) {
            if remote::clock_runs(state, screen) {
                state.clock_now_ms.track();
            }
            return remote::time_left(state, side);
        }
        let clock = state.play_clock.get()?;
        let mover = state
            .board
            .game
            .with(|game| game.as_ref().map(|game| game.board.side_to_move))?;
        // Only a running clock has to be drawn again and again.
        let now = match clock.runs_since {
            Some(since) if side == mover && !game_is_over(state) => {
                state.clock_now_ms.get().max(since)
            }
            _ => clock.runs_since.unwrap_or_default(),
        };
        Some(clock.left(side, mover, now))
    };
    // What it shows changes less often than the time.
    let shown = Memo::new(move |_| {
        let left = left();
        left.map(|_| (layout::format_clock_live(left), layout::clock_is_low(left)))
    });
    let text = move || shown.with(|shown| shown.as_ref().map(|(text, _)| text.clone()));
    let low = Memo::new(move |_| shown.with(|shown| shown.as_ref().is_some_and(|(_, low)| *low)));
    let hidden = Memo::new(move |_| shown.with(Option::is_none));
    Label::new(move || text().unwrap_or_default()).style(move |s| {
        let pal = theme::palette(state.theme());
        let color = if low.get() {
            theme::tone(&pal, Tone::Failed)
        } else {
            theme::rgba(pal.text_primary)
        };
        s.font_size(18.0)
            .font_bold()
            .flex_shrink(0.0f32)
            .color(color)
            .apply_if(hidden.get(), |s| s.display(Display::None))
    })
}

fn game_is_over(state: AppState) -> bool {
    state
        .board
        .game
        .with(|game| game.as_ref().is_some_and(|game| game.game_over))
}

fn playing_sidebar(state: AppState, handles: AppHandles) -> impl IntoView {
    let helped = move || actions::shows_engine_help(state);
    let paused = move || {
        !state.searching.get()
            && !game_is_over(state)
            && state.board.game.with(|game| {
                game.as_ref().is_some_and(|game| {
                    let player = match game.board.side_to_move {
                        types::Color::White => state.board.white_player.get(),
                        types::Color::Black => state.board.black_player.get(),
                    };
                    player != crate::app_core::engine::PlayerConfig::Human
                })
            })
    };
    let search = widgets::button_row(vec![
        widgets::ghost_button(state, "Stop the engine", {
            let handles = handles.clone();
            move || actions::stop_engine_search(state, &handles)
        })
        .style(move |s| s.apply_if(!state.searching.get(), |s| s.display(Display::None)))
        .into_any(),
        widgets::ghost_button(state, "Let the engine move", {
            let handles = handles.clone();
            move || engine::maybe_start_engine_turn(state, &handles)
        })
        .style(move |s| s.apply_if(!paused(), |s| s.display(Display::None)))
        .into_any(),
        widgets::only_when(
            widgets::ghost_button(state, "Take back", {
                let handles = handles.clone();
                move || second_thoughts::take_back(state, &handles)
            }),
            move || second_thoughts::can_take_back(state),
        )
        .into_any(),
    ]);
    Stack::vertical()
        .children((
            pane_title("Moves"),
            move_list(state, handles.clone()),
            ply_nav(state, handles.clone()),
            search,
            widgets::toggle_row(
                state,
                "Show what the engine thinks",
                move || {
                    state
                        .settings
                        .with(|settings| settings.engine_help_in_games)
                },
                move |on| {
                    actions::update_settings(state, |settings| settings.engine_help_in_games = on);
                },
            ),
            widgets::toggle_row(
                state,
                "Ask before a blunder counts",
                move || state.settings.with(|settings| settings.warn_of_blunders),
                move |on| {
                    actions::update_settings(state, |settings| settings.warn_of_blunders = on);
                },
            ),
            Stack::vertical()
                .children((
                    engine_lines(state, handles.clone()),
                    eval_graph::score_graph(state, handles.clone()),
                ))
                .style(move |s| {
                    s.width_full()
                        .min_width(0.0)
                        .row_gap(8.0)
                        .apply_if(!helped(), |s| s.display(Display::None))
                }),
            game_files(state, handles),
        ))
        .style(|s| s.flex_col().width_full().min_width(0.0).row_gap(12.0))
}

fn piece_tray(state: AppState, _handles: AppHandles) -> impl IntoView {
    let pieces = [
        (types::Piece::King, types::Color::White, "K"),
        (types::Piece::Queen, types::Color::White, "Q"),
        (types::Piece::Rook, types::Color::White, "R"),
        (types::Piece::Bishop, types::Color::White, "B"),
        (types::Piece::Knight, types::Color::White, "N"),
        (types::Piece::Pawn, types::Color::White, "P"),
        (types::Piece::King, types::Color::Black, "k"),
        (types::Piece::Queen, types::Color::Black, "q"),
        (types::Piece::Rook, types::Color::Black, "r"),
        (types::Piece::Bishop, types::Color::Black, "b"),
        (types::Piece::Knight, types::Color::Black, "n"),
        (types::Piece::Pawn, types::Color::Black, "p"),
    ];
    Stack::horizontal()
        .children(
            pieces
                .into_iter()
                .map(|(piece, color, label)| {
                    Button::new()
                        .children(label)
                        .on_click(move |_| actions::set_tray_piece(state, piece, color))
                        .style(move |s| {
                            let pal = theme::palette(state.theme());
                            let selected = state.board.tray_piece.get() == Some((piece, color));
                            widgets::tab(s, pal, selected)
                                .size(34.0, 34.0)
                                .padding(0.0)
                                .font_size(13.0)
                        })
                })
                .collect::<Vec<_>>(),
        )
        .style(|s| s.column_gap(4.0).flex_wrap(FlexWrap::Wrap).padding_top(6.0))
}

/// Above moves that get signs, with the guide to them.
pub fn judged_moves_title(state: AppState) -> impl IntoView {
    Stack::horizontal()
        .children((
            pane_title("Moves"),
            widgets::icon_button(
                state,
                icons::CIRCLE_HELP,
                "What the signs mean",
                move || state.show_signs.set(true),
            ),
        ))
        .style(|s| s.width_full().items_center().justify_between())
}

/// Importing and exporting games.
pub(super) fn game_files(state: AppState, handles: AppHandles) -> impl IntoView {
    let parts = Stack::vertical()
        .children((
            pane_title("Import / Export"),
            widgets::game_io_bar(state, handles),
        ))
        .style(|s| s.width_full().min_width(0.0).row_gap(12.0));
    widgets::only_when(parts, move || state.shows(Feature::GameFiles))
}

pub(super) fn pane_title(label: &'static str) -> impl IntoView {
    Label::new(label).style(|s| {
        widgets::title_face(s)
            .font_size(theme::TYPE_TITLE)
            .min_width(0.0)
            .width_full()
    })
}

/// Steps through the moves of the board.
pub(super) fn ply_nav(state: AppState, handles: AppHandles) -> impl IntoView {
    let step = |icon: &'static str, name, nav: logic::BoardPlyNav| {
        let handles = handles.clone();
        widgets::icon_button_with(
            state,
            icon,
            name,
            move || actions::navigate_board_ply(state, &handles, nav),
            |s, _| s.width_full(),
        )
        .style(|s| s.flex_grow(1.0f32).flex_basis(0.0).min_width(0.0))
    };
    let place = move || {
        let last = state.board.move_log.with(Vec::len);
        format!("{} / {last}", shown_ply(state))
    };
    Stack::horizontal()
        .children((
            step(icons::FIRST, "First position", logic::BoardPlyNav::First),
            step(
                icons::CHEVRON_LEFT,
                "One move back",
                logic::BoardPlyNav::Prev,
            ),
            Label::new(place).style(move |s| {
                let pal = theme::palette(state.theme());
                s.width(70.0)
                    .flex_shrink(0.0f32)
                    .justify_center()
                    .font_size(12.0)
                    .font_family(state.numbers_font())
                    .color(theme::rgba(pal.text_secondary))
            }),
            step(
                icons::CHEVRON_RIGHT,
                "One move on",
                logic::BoardPlyNav::Next,
            ),
            step(icons::LAST, "Last position", logic::BoardPlyNav::Last),
        ))
        .style(|s| {
            s.width_full()
                .min_width(0.0)
                .column_gap(6.0)
                .items_center()
                .justify_center()
        })
}

/// The verdicts on the moves, or none where signs are switched off.
fn signs(state: AppState) -> Vec<Option<MoveAnnotation>> {
    if state.shows(Feature::Signs) {
        state.board.move_annotations.get()
    } else {
        Vec::new()
    }
}

fn move_rows(state: AppState) -> widgets::Rows<MoveTableRow> {
    logic::move_table(
        &state.board.initial_fen.get(),
        &state.board.move_log.get(),
        &signs(state),
        &state.board.analysis_scores.get(),
    )
    .into()
}

/// The name of the opening over the moves that led to it.
fn opening_line(state: AppState) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let named = Memo::new(move |_| openings::name_here(state));
    let kind = Memo::new(move |_| {
        let game = state.board.game;
        game.with(|game| game.as_ref().map(|game| GameKind::of(&game.board)))
            .unwrap_or_default()
    });
    let name = move || {
        named.get().map_or_else(
            || {
                if kind.get() != GameKind::default() {
                    return kind.get().name();
                }
                // The line stays when somebody goes back to the first position.
                let usual = state.board.initial_fen.with(|fen| fen == START_FEN);
                if usual {
                    "Starting position"
                } else {
                    "Own position"
                }
            },
            |(name, _)| name,
        )
    };
    Stack::horizontal()
        .children((
            Label::new(name).style(|s| {
                s.flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .min_width(0.0)
                    .font_size(13.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .text_wrap()
            }),
            Label::new(move || named.get().map_or("", |(_, code)| code)).style(move |s| {
                s.flex_shrink(0.0f32)
                    .font_size(12.0)
                    .font_family(state.numbers_font())
                    .color(theme::rgba(pal().text_secondary))
            }),
        ))
        .style(move |s| {
            s.width_full()
                .min_width(0.0)
                .flex_shrink(0.0f32)
                .padding_horiz(8.0)
                .padding_vert(7.0)
                .margin_bottom(4.0)
                .column_gap(8.0)
                .items_center()
                .border_bottom(1.0)
                .border_color(theme::rgba(pal().border))
        })
}

/// The moves of the board, however many there are. The one on the board stays in sight.
pub(super) fn move_list(state: AppState, handles: AppHandles) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let rows = Memo::new(move |_| move_rows(state));
    let empty = move || state.board.move_log.with(Vec::is_empty);
    Stack::vertical()
        .children((
            // During a game on a server the name would be help.
            widgets::only_when(opening_line(state), move || {
                state.shows(Feature::OpeningNames)
                    && !empty()
                    && !remote::is_playing_on(state, state.board.screen)
            }),
            Label::new("The moves appear here.").style(move |s| {
                s.width_full()
                    .flex_grow(1.0f32)
                    .items_center()
                    .justify_center()
                    .font_size(13.0)
                    .color(theme::rgba(pal().text_secondary))
                    .apply_if(!empty(), |s| s.display(Display::None))
            }),
            widgets::long_list_at(
                move || rows.get(),
                |row: &MoveTableRow| (row.number, row.black.is_some()),
                layout::MOVE_ROW_PX,
                move |row| move_row(state, &handles, rows, row),
                move || {
                    let ply = shown_ply(state);
                    rows.with(|rows| {
                        rows.iter().position(|row| {
                            [&row.white, &row.black]
                                .into_iter()
                                .flatten()
                                .any(|cell| cell.ply == ply)
                        })
                    })
                },
            )
            .style(move |s| {
                s.flex_grow(1.0f32)
                    .flex_basis(0.0)
                    .apply_if(empty(), |s| s.display(Display::None))
            }),
        ))
        // The list brings the move into sight by itself; the page around it stays where it is.
        .on_event_stop(listener::ScrollTo, |_, _| {})
        .style(move |s| {
            s.width_full()
                .min_width(0.0)
                .flex_grow(1.0f32)
                .flex_basis(layout::MOVE_LIST_PX)
                .min_height(layout::MOVE_LIST_PX)
                .padding(4.0)
                .border(1.0)
                .border_radius(theme::RADIUS_KEY)
                .border_color(theme::rgba(pal().border))
                .background(theme::rgba(pal().well))
        })
}

/// How many moves have been played in the position on the board.
fn shown_ply(state: AppState) -> usize {
    state
        .board
        .review_ply
        .get()
        .unwrap_or_else(|| state.board.move_log.with(Vec::len))
}

fn move_row(
    state: AppState,
    handles: &AppHandles,
    rows: Memo<widgets::Rows<MoveTableRow>>,
    row: MoveTableRow,
) -> impl IntoView + use<> {
    let number = row.number;
    // Scores and verdicts arrive while the row is on the screen.
    let cell = |white: bool, there: bool| {
        if there {
            let now = move || {
                rows.with(|rows| {
                    let first = rows.first()?.number;
                    let row = rows.get(number.checked_sub(first)?)?;
                    if white { &row.white } else { &row.black }.clone()
                })
            };
            move_cell(state, handles.clone(), now).into_any()
        } else {
            Label::new(if white { "…" } else { "" })
                .style(move |s| {
                    let pal = theme::palette(state.theme());
                    s.flex_grow(1.0f32)
                        .flex_basis(0.0)
                        .padding_horiz(8.0)
                        .color(theme::rgba(pal.text_secondary))
                })
                .into_any()
        }
    };
    Stack::horizontal()
        .children((
            Label::new(format!("{number}.")).style(move |s| {
                let pal = theme::palette(state.theme());
                s.width(layout::MOVE_NUMBER_PX)
                    .flex_shrink(0.0f32)
                    .justify_end()
                    .padding_right(8.0)
                    .font_size(12.0)
                    .font_family(state.numbers_font())
                    .color(theme::rgba(pal.text_secondary))
            }),
            cell(true, row.white.is_some()),
            cell(false, row.black.is_some()),
        ))
        .style(|s| {
            s.width_full()
                .height_full()
                .min_width(0.0)
                .column_gap(4.0)
                .items_center()
        })
}

fn move_cell(
    state: AppState,
    handles: AppHandles,
    cell: impl Fn() -> Option<MoveCell> + Copy + 'static,
) -> impl IntoView {
    let pal = move || theme::palette(state.theme());
    let ply = move || cell().map_or(0, |cell| cell.ply);
    let verdict = move || cell().and_then(|cell| cell.verdict);
    Button::new()
        .children(
            Stack::horizontal()
                .children((
                    Label::new(move || cell().map(|cell| cell.san).unwrap_or_default())
                        .style(|s| s.font_size(13.0).font_weight(FontWeight::MEDIUM)),
                    widgets::seal(verdict, 18.0),
                    Label::new(move || cell().and_then(|cell| cell.score).unwrap_or_default())
                        .style(move |s| {
                            s.flex_grow(1.0f32)
                                .min_width(0.0)
                                .justify_end()
                                .font_size(11.0)
                                .font_family(state.numbers_font())
                                .color(theme::rgba(pal().text_secondary))
                        }),
                ))
                .style(|s| s.width_full().min_width(0.0).column_gap(5.0).items_center()),
        )
        .on_click(move |_| actions::view_ply(state, &handles, ply()))
        .style(move |s| {
            let pal = pal();
            let current = shown_ply(state) == ply();
            let edge = if current {
                theme::rgba(pal.accent)
            } else {
                Color::TRANSPARENT
            };
            widgets::choice(s, pal, current, Color::TRANSPARENT)
                .min_width(0.0)
                .flex_grow(1.0f32)
                .flex_basis(0.0)
                .height(layout::MOVE_ROW_PX - 4.0)
                .padding_horiz(8.0)
                .border(0.0)
                .border_bottom(2.0)
                .border_color(edge)
                .border_radius(6.0)
        })
}

fn engine_lines(state: AppState, handles: AppHandles) -> impl IntoView {
    Label::new(move || {
        let tel = handles.telemetry(state).get();
        if tel.pv.is_empty() {
            if tel.label.is_empty() {
                state.board.status.get()
            } else {
                tel.label
            }
        } else {
            format!(
                "d{}  {:+.2}  {}",
                tel.depth,
                tel.score_cp as f32 / 100.0,
                tel.pv.join(" ")
            )
        }
    })
    .style(move |s| {
        s.font_size(12.0)
            .min_width(0.0)
            .width_full()
            .text_wrap()
            .color(theme::rgba(theme::palette(state.theme()).text_secondary))
    })
}

/// The explanation of the position on the board, folded in under its name.
pub(super) fn plain_words(state: AppState, open: RwSignal<bool>) -> impl IntoView {
    let parts = [
        Feature::LastMove,
        Feature::Outcome,
        Feature::Position,
        Feature::EnginePlan,
    ];
    let card = widgets::explanation_card(state, explained(state, open));
    widgets::only_when(
        widgets::disclosure(state, "In plain words", open, card),
        move || state.shows(Feature::PlainWords) && parts.into_iter().any(|part| state.shows(part)),
    )
}

/// The position on the board in plain words: what the last move did, what stands out now, and
/// what the line of the engine is about. Nothing is worked out while it is folded in.
fn explained(state: AppState, open: RwSignal<bool>) -> impl Fn() -> Vec<Told> + Copy + 'static {
    let expected = Memo::new(move |_| {
        if !open.get() {
            return None;
        }
        let fen = state
            .board
            .game
            .with(|game| game.as_ref().map(|game| game.board.to_fen()))?;
        state.explore.views.with(|views| {
            let view = views.first().filter(|view| view.fen == fen)?;
            let line = view.lines.first()?;
            Some((line.moves.clone(), line.score))
        })
    });
    let decoded = Memo::new(move |_| {
        if !open.get() {
            return None;
        }
        let (fen, moves) = (state.board.initial_fen.get(), state.board.move_log.get());
        let shown = state.board.review_ply.get().unwrap_or(moves.len());
        let moves = moves.get(..shown)?;
        expected.with(|expected| {
            let next = expected
                .as_ref()
                .map_or_else(Forecast::default, |(line, score)| forecast(line, *score));
            decode(&fen, moves, next)
        })
    });
    move || {
        if !open.get() {
            return Vec::new();
        }
        let Some(decoded) = decoded.get() else {
            let text = "Moves are explained for chess only, and for positions that can arise in \
                        it."
            .to_owned();
            let squares = Vec::new();
            return vec![("The position", vec![Remark { text, squares }])];
        };
        let mut parts: Vec<Told> = Vec::new();
        if state.shows(Feature::LastMove) {
            parts.extend(decoded.played.map(|played| ("The last move", vec![played])));
        }
        if !decoded.leads_to.is_empty() && state.shows(Feature::Outcome) {
            parts.push(("What it leads to", decoded.leads_to));
        }
        if state.shows(Feature::Position) {
            parts.push(("The position", decoded.position));
        }
        if !decoded.next.is_empty() && state.shows(Feature::EnginePlan) {
            parts.push(("What the engine plans", decoded.next));
        }
        parts
    }
}
