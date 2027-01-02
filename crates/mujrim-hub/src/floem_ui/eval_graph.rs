//! The scores of a game as a line over its moves.

use floem::kurbo::{BezPath, Circle, Line, Point, Rect, Size, Stroke};
use floem::prelude::*;
use floem::taffy::style::Display;
use mujrim_study::annotation::MoveAnnotation;

use crate::app_core::arrows::eval_graph_points;
use crate::app_core::feature::Feature;
use crate::app_core::palette::Tone;

use super::actions;
use super::state::{AppHandles, AppState};
use super::svg_cache;
use super::theme;

/// The size of a seal on the line.
const SEAL_PX: f64 = 14.0;

/// The graph of the game on the board. A press shows the position after the move at that place.
pub fn score_graph(state: AppState, handles: AppHandles) -> impl IntoView {
    let width = RwSignal::new(1.0);
    histogram(state, 96.0, move |size| {
        if width.get_untracked() != size.width {
            width.set(size.width);
        }
    })
    .debug_name("Label: \"Score graph\"")
    .on_event_stop(
        listener::PointerDown,
        move |_, event: &floem::ui_events::pointer::PointerButtonEvent| {
            let moves = state.board.analysis_scores.with_untracked(Vec::len);
            let place = event.state.logical_point().x / width.get_untracked();
            if let Some(ply) = ply_at(place, moves) {
                actions::view_ply(state, &handles, ply);
            }
        },
    )
    .style(move |s| {
        s.apply_if(!state.shows(Feature::ScoreGraph), |s| {
            s.display(Display::None)
        })
    })
}

/// The half move, counted from 1, at `place` between the left edge 0 and the right edge 1.
fn ply_at(place: f64, moves: usize) -> Option<usize> {
    let last = moves.checked_sub(1)?;
    Some((place.clamp(0.0, 1.0) * last as f64).round() as usize + 1)
}

fn histogram(state: AppState, height: f64, on_size: impl Fn(Size) + 'static) -> impl IntoView {
    Canvas::new(move |cx, size| {
        on_size(size);
        let pal = theme::palette(state.theme());
        cx.fill(
            &Rect::new(0.0, 0.0, size.width, size.height),
            theme::rgba(pal.panel),
            0.0,
        );
        let level = size.height / 2.0;
        cx.stroke(
            &Line::new((0.0, level), (size.width, level)),
            theme::rgba(pal.border),
            &Stroke::new(1.0),
        );
        let scores = state.board.analysis_scores.get();
        let points = eval_graph_points(&scores, size.width as f32, size.height as f32);
        let point = |at: &crate::app_core::arrows::Point| Point::new(at.x.into(), at.y.into());
        if points.len() >= 2 {
            let mut path = BezPath::new();
            path.move_to(point(&points[0]));
            for at in &points[1..] {
                path.line_to(point(at));
            }
            // What White has stands below the line.
            let mut area = path.clone();
            let (first, last) = (point(&points[0]), point(&points[points.len() - 1]));
            area.line_to((last.x, size.height));
            area.line_to((first.x, size.height));
            area.close_path();
            let fill = theme::rgba(pal.text_primary).multiply_alpha(0.10);
            cx.fill(&area, fill, 0.0);
            cx.stroke(
                &path,
                theme::rgba(pal.tone(Tone::Running)),
                &Stroke::new(2.0),
            );
        }
        if state.shows(Feature::Signs) {
            draw_seals(cx, &state.board.move_annotations.get(), &scores, &points);
        }
        let shown = state
            .board
            .review_ply
            .get()
            .unwrap_or_else(|| state.board.move_log.with(Vec::len));
        // Moves without a score have no point, so its place is counted among those that have one.
        if let Some(index) = shown.checked_sub(1)
            && scores.get(index).copied().flatten().is_some()
        {
            let known = scores[..index].iter().flatten().count();
            if let Some(at) = points.get(known) {
                cx.fill(
                    &Circle::new(point(at), 4.0),
                    theme::rgba(pal.text_primary),
                    0.0,
                );
            }
        }
    })
    .style(move |s| {
        let _ = (
            state.settings.get(),
            state.board.analysis_scores.get(),
            state.board.review_ply.get(),
        );
        s.width_full().height(height).border_radius(8.0)
    })
}

/// The seals of the moves that decided something, each on its place of the line.
fn draw_seals(
    cx: &mut floem::context::PaintCx<'_>,
    verdicts: &[Option<MoveAnnotation>],
    scores: &[Option<i32>],
    points: &[crate::app_core::arrows::Point],
) {
    let known = verdicts
        .iter()
        .zip(scores)
        .filter(|(_, score)| score.is_some());
    for ((verdict, _), at) in known.zip(points) {
        let Some(verdict) = verdict.filter(|verdict| stands_out(*verdict)) else {
            continue;
        };
        let side = Size::new(SEAL_PX, SEAL_PX);
        let place = Rect::from_center_size((f64::from(at.x), f64::from(at.y)), side);
        svg_cache::draw(cx, mujrim_study::seal::seal(verdict), place);
    }
}

const fn stands_out(verdict: MoveAnnotation) -> bool {
    matches!(
        verdict,
        MoveAnnotation::Omega
            | MoveAnnotation::Sigma
            | MoveAnnotation::Alpha
            | MoveAnnotation::Tricky
            | MoveAnnotation::Mistake
            | MoveAnnotation::Blunder
    )
}

#[cfg(test)]
mod tests {
    use super::ply_at;

    #[test]
    fn a_press_finds_the_nearest_move() {
        assert_eq!(ply_at(0.0, 0), None);
        assert_eq!(ply_at(0.7, 1), Some(1));
        assert_eq!(ply_at(0.0, 5), Some(1));
        assert_eq!(ply_at(0.49, 5), Some(3));
        assert_eq!(ply_at(1.4, 5), Some(5));
    }
}
