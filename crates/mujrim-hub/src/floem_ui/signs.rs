//! The guide to the signs that moves get.

use floem::prelude::*;
use floem::taffy::style::FlexWrap;
use mujrim_study::annotation::MoveAnnotation;

use super::state::AppState;
use super::widgets;

const GUIDE_PX: f64 = 720.0;
const SEAL_PX: f64 = 34.0;

pub fn guide(state: AppState) -> impl IntoView {
    let close = move || state.show_signs.set(false);
    let signs = MoveAnnotation::ALL
        .iter()
        .map(|verdict| sign(state, *verdict).into_any())
        .collect::<Vec<_>>();
    widgets::overlay_frame(
        state,
        state.show_signs,
        close,
        Stack::vertical()
            .children((
                Stack::horizontal()
                    .children((
                        Stack::new()
                            .children(widgets::heading("The signs", 24.0))
                            .style(|s| s.flex_grow(1.0f32)),
                        widgets::ghost_button(state, "Close", close),
                    ))
                    .style(|s| s.width_full().items_center().column_gap(12.0)),
                Stack::horizontal().children(signs).style(|s| {
                    s.width_full()
                        .flex_wrap(FlexWrap::Wrap)
                        .column_gap(20.0)
                        .row_gap(16.0)
                }),
            ))
            .style(|s| s.width_full().min_width(0.0).row_gap(20.0)),
        GUIDE_PX,
    )
}

fn sign(state: AppState, verdict: MoveAnnotation) -> impl IntoView {
    Stack::horizontal()
        .children((
            widgets::seal(move || Some(verdict), SEAL_PX),
            Stack::vertical()
                .children((
                    Label::new(verdict.label()).style(|s| s.font_size(14.0).font_bold()),
                    widgets::quiet(state, move || verdict.meaning().to_owned()),
                ))
                .style(|s| s.row_gap(2.0).min_width(0.0).flex_grow(1.0f32)),
        ))
        .style(|s| {
            s.items_center()
                .column_gap(12.0)
                .min_width(0.0)
                .flex_basis(280.0)
                .flex_grow(1.0f32)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floem_ui::harness::TestApp;

    #[test]
    fn the_guide_names_and_explains_every_sign() {
        let mut app = TestApp::open();
        app.state.show_signs.set(true);
        app.settle();
        let texts = app.texts();
        let text = |own: &str| texts.iter().any(|text| text == own);
        for verdict in MoveAnnotation::ALL {
            assert!(text(verdict.label()), "{verdict:?}");
            assert!(text(verdict.meaning()), "{verdict:?}");
        }
    }
}
