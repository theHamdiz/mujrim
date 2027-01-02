//! Vertical eval bar beside the board (chess.com / Lichess style).

use floem::kurbo::{Rect, Stroke};
use floem::prelude::*;
use floem::taffy::style::Display;

use crate::app_core::{layout, score};

use super::passage;
use super::state::AppState;
use super::theme;

pub fn eval_bar(state: AppState) -> impl IntoView {
    Stack::vertical()
        .children((
            Label::new(move || {
                state
                    .board
                    .eval_bar_cp
                    .get()
                    .map(score::short_score_text)
                    .unwrap_or_default()
            })
            .style(move |s| {
                s.font_size(11.0)
                    .font_family(state.numbers_font())
                    .width_full()
                    .justify_center()
                    .padding_bottom(4.0)
                    .apply_if(state.is_pocket(), |s| s.display(Display::None))
            }),
            eval_bar_canvas(state),
        ))
        .style(|s| s.height_full().items_center())
}

fn eval_bar_canvas(state: AppState) -> impl IntoView {
    let fill = passage::follows(state, theme::GLIDE, move || {
        f64::from(layout::eval_bar_fill(
            state.board.eval_bar_cp.get().unwrap_or(0),
        ))
    });
    Canvas::new(move |cx, size| {
        let pal = theme::palette(state.theme());
        let fill = fill();
        let white_h = size.height * fill;
        cx.fill(
            &Rect::new(0.0, 0.0, size.width, size.height - white_h),
            theme::rgba(pal.black_share()),
            0.0,
        );
        cx.fill(
            &Rect::new(0.0, size.height - white_h, size.width, size.height),
            Color::from_rgb8(245, 245, 240),
            0.0,
        );
        let mid = size.height * 0.5;
        cx.fill(
            &Rect::new(0.0, mid - 0.5, size.width, mid + 0.5),
            theme::rgba(pal.border),
            0.0,
        );
        // White's share has nearly the colour of a light page.
        cx.stroke(
            &size.to_rect().inset(-0.5),
            theme::rgba(pal.edge()),
            &Stroke::new(1.0),
        );
    })
    .style(move |s| {
        state.settings.track();
        let _ = fill();
        s.width(if state.is_pocket() {
            layout::POCKET_EVAL_PX
        } else {
            layout::EVAL_BAR_PX
        })
        .flex_grow(1.0f32)
        .min_height(0.0)
        .border_radius(6.0)
    })
}
