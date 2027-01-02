//! What a variant keeps beside the board: the pieces in hand and the checks that were given.

use floem::prelude::*;
use floem::style::CursorStyle;
use floem::taffy::style::Display;
use types::{Color as Side, Piece, Variant};

use super::state::{AppHandles, AppState};
use super::{actions, board_paint, theme, widgets};

/// The pieces that can be in a hand, as they are usually shown.
const PIECES: [Piece; 5] = [
    Piece::Pawn,
    Piece::Knight,
    Piece::Bishop,
    Piece::Rook,
    Piece::Queen,
];
const CELL_PX: f64 = 44.0;
const ROW_PX: f64 = CELL_PX + 14.0;

const fn has_row(variant: Variant) -> bool {
    matches!(variant, Variant::Crazyhouse | Variant::ThreeCheck)
}

/// The side whose row is above the board, or below it.
fn side_at(state: AppState, above: bool) -> Side {
    let flipped = state
        .board
        .game
        .with(|game| game.as_ref().is_some_and(|game| game.flipped));
    if flipped == above {
        Side::White
    } else {
        Side::Black
    }
}

fn variant(state: AppState) -> Variant {
    state.board.game.with(|game| {
        game.as_ref()
            .map_or(Variant::Standard, |game| game.board.variant())
    })
}

/// What both rows take of the height.
pub fn height(state: AppState) -> f64 {
    if has_row(variant(state)) && !state.board.editing.get() {
        2.0 * ROW_PX
    } else {
        0.0
    }
}

/// The row of one side. It takes no room in games that have none.
pub fn row(state: AppState, handles: &AppHandles, above: bool) -> impl IntoView + use<> {
    let variant = Memo::new(move |_| variant(state));
    let side = Memo::new(move |_| side_at(state, above));
    let cells = PIECES.map(|piece| cell(state, handles, side, piece));
    let hand = Stack::horizontal().children(cells).style(move |s| {
        // It looks like a part of the board, where pieces of both colours can be seen.
        let board = state
            .settings
            .with(|settings| settings.board.colors(settings.theme_now()));
        s.column_gap(4.0)
            .padding(3.0)
            .border_radius(10.0)
            .background(theme::rgba(board.dark))
    });
    let checks = Label::new(move || {
        let given = state
            .board
            .game
            .with(|game| game.as_ref()?.board.checks_given(side.get()));
        checks_text(side.get(), given.unwrap_or(0))
    })
    .style(move |s| {
        s.font_size(13.0)
            .color(theme::rgba(theme::palette(state.theme()).text_secondary))
    });
    Stack::horizontal()
        .children((
            widgets::only_when(hand, move || variant.get() == Variant::Crazyhouse),
            widgets::only_when(checks, move || variant.get() == Variant::ThreeCheck),
        ))
        .style(move |s| {
            let hidden = !has_row(variant.get()) || state.board.editing.get();
            s.width_full()
                .height(ROW_PX)
                .flex_shrink(0.0f32)
                .items_center()
                .justify_center()
                .apply_if(hidden, |s| s.display(Display::None))
        })
}

fn checks_text(side: Side, given: u8) -> String {
    let name = match side {
        Side::White => "White",
        Side::Black => "Black",
    };
    match given {
        0 => format!("{name} has given no check"),
        1 => format!("{name} has given 1 check of 3"),
        given => format!("{name} has given {given} checks of 3"),
    }
}

/// One kind of piece and how many of it are there.
fn cell(
    state: AppState,
    handles: &AppHandles,
    side: Memo<Side>,
    piece: Piece,
) -> impl IntoView + use<> {
    let count = Memo::new(move |_| {
        state.board.game.with(|game| {
            game.as_ref()
                .map_or(0, |game| game.board.in_hand(side.get(), piece))
        })
    });
    let chosen = Memo::new(move |_| {
        state.board.game.with(|game| {
            game.as_ref().is_some_and(|game| {
                game.dropping == Some(piece) && game.board.side_to_move == side.get()
            })
        })
    });
    let handles = handles.clone();
    let picture = Canvas::new(move |cx, size| {
        let set = state.settings.with(|settings| settings.piece_set);
        let strength = if count.get() == 0 { 0.25 } else { 1.0 };
        board_paint::paint_piece(cx, size, &handles, set, (piece, side.get()), strength);
    })
    .style(|s| s.size_full());
    let number = Label::new(move || count.get().to_string()).style(move |s| {
        let pal = theme::palette(state.theme());
        s.absolute()
            .inset_right(-3.0)
            .inset_bottom(-3.0)
            .min_width(17.0)
            .height(17.0)
            .padding_horiz(4.0)
            .items_center()
            .justify_center()
            .border_radius(9.0)
            .font_size(11.0)
            .font_bold()
            .color(theme::rgba(pal.bg))
            .background(theme::rgba(pal.text_primary))
            .apply_if(count.get() < 2, |s| s.display(Display::None))
    });
    let view = Stack::new()
        .children((picture, number))
        .style(move |s| {
            let s = s
                .width(CELL_PX)
                .height(CELL_PX)
                .padding(3.0)
                .border_radius(7.0);
            let board = state
                .settings
                .with(|settings| settings.board.colors(settings.theme_now()));
            if chosen.get() {
                s.background(theme::rgba(board.selected))
            } else {
                s.apply_if(count.get() > 0, |s| {
                    s.cursor(CursorStyle::Grab)
                        .hover(|s| s.background(theme::rgba(board.last_dark)))
                })
            }
        })
        // The press takes the piece, so that it can also be carried to the board.
        .on_event_stop(listener::PointerDown, move |_, _| {
            let moves = state.board.game.with_untracked(|game| {
                game.as_ref()
                    .is_some_and(|game| game.board.side_to_move == side.get_untracked())
            });
            if moves {
                actions::take_from_hand(state, piece);
            }
        });
    widgets::named(view, format!("Drop a {}", name_of(piece)))
}

const fn name_of(piece: Piece) -> &'static str {
    match piece {
        Piece::Pawn => "pawn",
        Piece::Knight => "knight",
        Piece::Bishop => "bishop",
        Piece::Rook => "rook",
        Piece::Queen => "queen",
        Piece::King => "king",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_are_counted_in_words() {
        assert_eq!(checks_text(Side::White, 0), "White has given no check");
        assert_eq!(checks_text(Side::Black, 1), "Black has given 1 check of 3");
        assert_eq!(checks_text(Side::White, 2), "White has given 2 checks of 3");
    }
}
