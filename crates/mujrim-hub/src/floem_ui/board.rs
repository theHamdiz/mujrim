//! The board of a screen and what a pointer does on it.

use floem::prelude::*;
use floem::ui_events::pointer::{PointerButton, PointerButtonEvent, PointerUpdate};
use types::Square;

use crate::app_core::feature::Feature;
use crate::app_core::logic;
use crate::app_core::motion::Motion;
use crate::app_core::settings::{PieceAnimStyle, Screen};

use super::actions;
use super::board_paint::{self, Notes};
use super::coursebook;
use super::engine;
use super::frames;
use super::player_lists;
use super::reviews;
use super::state::{AppHandles, AppState};

/// One of the boards of an event.
pub fn live_mini_board(state: AppState, handles: AppHandles, slot: usize) -> impl IntoView {
    let painted = Memo::new(move |_| {
        state
            .arena_slots
            .with(|slots| slots.get(slot).map(|slot| slot.paint_token()))
    });
    let position = Memo::new(move |_| {
        painted.track();
        state.arena_slots.with_untracked(|slots| {
            let live = slots.get(slot)?.game.as_ref()?;
            types::init();
            let board = types::Board::from_fen(live.paint_fen()).ok().or_else(|| {
                logic::replay_study_game(&live.initial_fen, &live.moves)
                    .ok()
                    .map(|game| game.board)
            })?;
            let last = types::Move::from_uci(&live.last_uci)
                .map(crate::app_core::motion::touched)
                .unwrap_or_default();
            Some((board.to_fen(), last))
        })
    });
    Canvas::new(move |cx, size| {
        state.settings.with(|settings| {
            position.with(|position| {
                let shown = position.as_ref().and_then(|(fen, last)| {
                    let last = if settings.show_last_move {
                        &last[..]
                    } else {
                        &[]
                    };
                    Some((types::Board::from_fen(fen).ok()?, last))
                });
                let shown = shown.as_ref().map(|(board, last)| (board, *last));
                board_paint::paint_position(cx, size, settings, &handles, shown);
            });
        });
    })
    .style(|s| {
        s.size_full()
            .min_width(0.0)
            .min_height(0.0)
            .flex_grow(1.0f32)
    })
}

/// A position with the move that led to it, for something to read beside it.
pub fn picture(
    state: AppState,
    handles: AppHandles,
    position: Option<types::Board>,
    last: Option<String>,
    white_below: bool,
) -> impl IntoView {
    let last = last
        .and_then(|uci| types::Move::from_uci(&uci))
        .map(crate::app_core::motion::touched)
        .unwrap_or_default();
    Canvas::new(move |cx, size| {
        state.settings.with(|settings| {
            let shown = position.as_ref().map(|board| (board, &last[..]));
            board_paint::paint_position_from(cx, size, settings, &handles, shown, white_below);
        });
    })
}

pub fn board_view(state: AppState, handles: AppHandles) -> impl IntoView {
    let notes = Memo::new(move |_| {
        let helped = actions::shows_engine_help(state);
        // In a course only what the author drew stands on the board.
        let show = helped
            && !coursebook::is_shown(state)
            && state.settings.with(|settings| settings.show_threats);
        let threats = state.board.game.with(|game| {
            game.as_ref()
                .map(|game| threat_marks_for(&game.board, state.board.screen, show))
                .unwrap_or_default()
        });
        let verdict = state
            .shows(Feature::Signs)
            .then(|| state.board.verdict())
            .flatten();
        let mated = state.board.game.with(|game| {
            let board = &game.as_ref()?.board;
            let side = board.side_to_move;
            // While a position is set up, kings can be missing.
            let known = board.game().is_some() || logic::has_both_kings(board);
            board
                .find_king(side)
                .filter(|_| known && logic::is_mated(board))
        });
        Notes {
            threats,
            verdict,
            helped,
            mated,
            played: player_lists::arrows(state),
            shown: reviews::broken_squares(state),
        }
    });
    let painted = Canvas::new({
        let handles = handles.clone();
        move |cx, size| {
            notes.with(|notes| board_paint::paint_board(cx, size, state, &handles, notes))
        }
    })
    .style(|s| s.size_full().min_width(0.0).min_height(0.0));

    let view = Stack::new().children(painted).style(|s| {
        s.size_full()
            .min_width(0.0)
            .min_height(0.0)
            .keyboard_navigable()
    });
    let id = view.view_id();
    view.on_event(listener::KeyDown, {
        let handles = handles.clone();
        move |_, event: &KeyEvent| actions::handle_board_key(state, &handles, event)
    })
    .on_event_stop(listener::PointerDown, {
        let handles = handles.clone();
        move |_, event: &PointerButtonEvent| {
            // The board hears of the release wherever it happens.
            if let Some(pointer) = event.pointer.pointer_id {
                id.set_pointer_capture(pointer);
            }
            on_pointer_down(state, &handles, event);
        }
    })
    .on_event_cont(listener::PointerMove, move |_, event: &PointerUpdate| {
        on_pointer_move(state, event);
    })
    // A piece out of the hand that was not put down stays there.
    .on_event_cont(listener::PointerLeave, move |_, _| {
        let carried = state.board.game.with_untracked(|game| {
            let game = game.as_ref()?;
            game.dropping
        });
        if carried.is_some() {
            state.board.pointer.set(None);
        }
    })
    .on_event_stop(listener::PointerUp, move |_, event: &PointerButtonEvent| {
        on_pointer_up(state, &handles, event);
    })
}

fn threat_marks_for(
    board: &types::Board,
    screen: Screen,
    show_threats: bool,
) -> Vec<mujrim_study::threats::ThreatMark> {
    if !show_threats || !(screen == Screen::Analysis || screen.is_for_practice()) {
        return Vec::new();
    }
    // In a variant other things can be taken, and other things are worth taking.
    if board.game().is_some() {
        return Vec::new();
    }
    mujrim_study::threats::threatened_pieces(board)
}

fn square_at(state: AppState, x: f64, y: f64) -> Option<Square> {
    let geom = state.board.geom.get_untracked();
    let flipped = state
        .board
        .game
        .with_untracked(|game| game.as_ref().map(|game| game.flipped))?;
    board_paint::square_at(geom, flipped, (x, y))
}

fn on_pointer_down(state: AppState, handles: &AppHandles, event: &PointerButtonEvent) {
    let point = event.state.logical_point();
    let promoting = state.board.game.with_untracked(|game| {
        let game = game.as_ref()?;
        let (from, target) = game.promoting?;
        Some((target, game.promotions(from, target), game.flipped))
    });
    if let Some((target, pieces, flipped)) = promoting {
        let geom = state.board.geom.get_untracked();
        let primary = event.button == Some(PointerButton::Primary);
        let piece = board_paint::promotion_at(geom, flipped, &pieces, target, (point.x, point.y));
        actions::promote(state, handles, piece.filter(|_| primary));
        state.board.pointer.set(None);
        return;
    }
    match event.button {
        Some(PointerButton::Primary) => {
            let geom = state.board.geom.get_untracked();
            let local = (point.x - geom.origin_x, point.y - geom.origin_y);
            if actions::try_board_mark_click(state, handles, local.0, local.1) {
                return;
            }
            if let Some(square) = square_at(state, point.x, point.y) {
                actions::on_board_press(state, handles, square);
                breathe(state);
            }
        }
        Some(PointerButton::Secondary) => {
            if actions::cancel_premoves(state) {
                return;
            }
            let square = square_at(state, point.x, point.y);
            if let Some(square) = square {
                state.board.game.update(|game| {
                    if let Some(game) = game.as_mut() {
                        game.begin_arrow(square);
                        game.drag_over = Some(square);
                    }
                });
            }
        }
        _ => {}
    }
}

fn on_pointer_move(state: AppState, event: &PointerUpdate) {
    let point = event.current.logical_point();
    let busy = state.board.game.with_untracked(|game| {
        let game = game.as_ref()?;
        let follows = game.drag_from.is_some() || game.carries();
        (follows || game.arrow_start.is_some()).then_some((follows, game.drag_over))
    });
    let Some((follows, over)) = busy else {
        return;
    };
    if follows {
        state.board.pointer.set(Some((point.x, point.y)));
    }
    let square = square_at(state, point.x, point.y);
    // Everything that shows the game hears of this, so only when the square is another one.
    if square != over {
        state.board.game.update(|game| {
            if let Some(game) = game.as_mut() {
                game.drag_over = square;
            }
        });
    }
}

fn on_pointer_up(state: AppState, handles: &AppHandles, event: &PointerButtonEvent) {
    let point = event.state.logical_point();
    let square = square_at(state, point.x, point.y);
    let held = state
        .board
        .game
        .with_untracked(|game| game.as_ref().and_then(|game| game.drag_from));
    let carried = state.board.pointer.get_untracked().is_some();
    state.board.pointer.set(None);
    match event.button {
        Some(PointerButton::Primary) => {
            let number = state.board.motion_number.get_untracked();
            actions::on_board_release(state, handles, square);
            // A move, or whatever else came of it, shows itself.
            if carried && state.board.motion_number.get_untracked() == number {
                return_piece(state, held, (point.x, point.y));
            }
        }
        Some(PointerButton::Secondary) => {
            let color = state
                .settings
                .with_untracked(|settings| settings.arrow_color);
            state.board.game.update(|game| {
                if let Some(game) = game.as_mut() {
                    match square {
                        Some(square) => game.finish_arrow(square, color),
                        None => game.arrow_start = None,
                    }
                    game.drag_over = None;
                }
            });
            coursebook::drawn(state, handles);
        }
        _ => {}
    }
}

/// Moves the piece that was just taken up for as long as it is held.
fn breathe(state: AppState) {
    let board = state.board;
    let is_held = move || {
        board
            .game
            .with_untracked(|game| game.as_ref().is_some_and(|game| game.drag_from.is_some()))
    };
    let runs = board.held_for.get_untracked().is_some();
    if !is_held() || state.manner().piece == PieceAnimStyle::Instant {
        return;
    }
    board.held_for.set(Some(0.0));
    if runs {
        return;
    }
    frames::each(move |passed| {
        let held = is_held();
        let before = board.held_for.get_untracked().filter(|_| held);
        board
            .held_for
            .set(before.map(|before| before + passed.as_secs_f64() * 1_000.0));
        held
    });
}

/// Has a piece that was let go go back to where it stands.
fn return_piece(state: AppState, held: Option<Square>, (x, y): (f64, f64)) {
    let geom = state.board.geom.get_untracked();
    let stands = state.board.game.with_untracked(|game| {
        let game = game.as_ref()?;
        let waits = game.promoting.is_some() || !game.premove_queue.is_empty();
        let home = held.filter(|home| !waits && game.board.piece_on(*home).is_some())?;
        Some((home, board_paint::square_display(home, game.flipped)))
    });
    let Some((square, (row, col))) = stands.filter(|_| !state.board.editing.get_untracked()) else {
        return;
    };
    let side = geom.square().max(1.0);
    let from = (
        (y - geom.origin_y) / side - 0.5,
        (x - geom.origin_x) / side - 0.5,
    );
    if (from.0 - row as f64).hypot(from.1 - col as f64) > 0.15 {
        engine::begin_motion(state, Motion::Back { square, from });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::pieces::{PieceAssets, PieceSet};

    #[test]
    fn embedded_piece_svgs_parse_without_a_color_override() {
        types::init();
        let assets = PieceAssets::load();
        for set in PieceSet::ALL {
            for piece in types::Piece::ALL {
                for color in [types::Color::White, types::Color::Black] {
                    let svg = assets.get_str(set, piece, color);
                    usvg::Tree::from_str(
                        svg,
                        &usvg::Options::default(),
                        &usvg::Resolvers::default(),
                    )
                    .unwrap_or_else(|error| panic!("{set} {piece:?} {color:?}: {error}"));
                }
            }
        }
    }

    #[test]
    fn threat_overlay_is_limited_to_study_and_learn() {
        types::init();
        let board = types::Board::new();
        assert!(threat_marks_for(&board, Screen::Play, true).is_empty());
        assert!(threat_marks_for(&board, Screen::Learn, false).is_empty());
    }
}
