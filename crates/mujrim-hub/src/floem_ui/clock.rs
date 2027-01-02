//! The players of the game on the event board: their clocks, or the result.

use floem::prelude::*;

use crate::app_core::layout::{self, ClockFace};
use crate::app_core::palette::Tone;
use crate::app_core::tournament_live::LiveTournamentSnapshot;

use super::state::AppState;
use super::theme;

pub fn live_clocks(state: AppState) -> impl IntoView {
    Stack::horizontal()
        .children((clock_card(state, true), clock_card(state, false)))
        .style(|s| {
            s.width_full()
                .column_gap(8.0)
                .padding_bottom(8.0)
                .items_stretch()
        })
}

fn clock_card(state: AppState, white: bool) -> impl IntoView {
    let face = Memo::new(move |_| face(state, white));
    Stack::vertical()
        .children((
            Label::new(move || face.get().name).style(move |s| {
                let pal = theme::palette(state.theme());
                s.font_size(11.0)
                    .color(theme::rgba(pal.text_secondary))
                    .text_ellipsis()
            }),
            Label::new(move || face.get().display).style(move |s| {
                let face = face.get();
                let pal = theme::palette(state.theme());
                let color = if face.low_time {
                    theme::tone(&pal, Tone::Failed)
                } else if face.to_move {
                    theme::rgba(pal.text_primary)
                } else {
                    theme::rgba(pal.text_secondary)
                };
                s.font_size(26.0).font_bold().color(color)
            }),
            Empty::new().style(move |s| {
                let pal = theme::palette(state.theme());
                s.width_full()
                    .height(2.0)
                    .border_radius(1.0)
                    .background(if face.get().to_move {
                        theme::rgba(pal.tone(Tone::Running))
                    } else {
                        Color::TRANSPARENT
                    })
            }),
        ))
        .style(move |s| {
            let pal = theme::palette(state.theme());
            let active = face.get().to_move;
            s.flex_grow(1.0f32)
                .min_width(0.0)
                .padding_horiz(12.0)
                .padding_vert(8.0)
                .row_gap(2.0)
                .border_radius(10.0)
                .background(theme::rgba(pal.panel))
                .border(1.0)
                .border_color(if active {
                    theme::rgba(pal.tone(Tone::Running))
                } else {
                    theme::rgba(pal.border)
                })
        })
}

fn face(state: AppState, white: bool) -> ClockFace {
    state
        .tournament_snapshot
        .with(|snap| face_of(state, snap, white))
}

fn face_of(state: AppState, snap: &LiveTournamentSnapshot, white: bool) -> ClockFace {
    let selected = state.selected_tournament_game_id.get();
    let live = match selected {
        Some(_) => None,
        None => layout::select_live_game(&snap.live_games, state.focused_live_key.get().as_deref()),
    };
    let (white_face, black_face) = match live {
        Some(game) => layout::live_clock_faces(
            game,
            layout::live_white_to_move(game),
            state.clock_now_ms.get(),
            snap.clocks_frozen(),
        ),
        None => layout::result_faces(
            selected
                .and_then(|id| snap.game(id))
                .or(snap.played_games.last()),
        ),
    };
    if white { white_face } else { black_face }
}

#[cfg(test)]
mod tests {
    use crate::app_core::layout;
    use crate::app_core::tournament_live::{LiveGameBoard, PlayedGame};

    #[test]
    fn widget_faces_track_live_clocks() {
        let live = LiveGameBoard {
            game_key: "g".into(),
            match_index: 0,
            round: 1,
            white: "W".into(),
            black: "B".into(),
            initial_fen: String::new(),
            moves: Vec::new(),
            last_uci: String::new(),
            score_cp: 0,
            depth: 0,
            nodes: 0,
            white_clock_ms: Some(4_100),
            black_clock_ms: Some(180_000),
            ..LiveGameBoard::default()
        };
        let (white, black) = layout::live_clock_faces(&live, true, 0, false);
        assert_eq!(white.display, "0:04.1");
        assert!(white.low_time && white.to_move);
        assert_eq!(black.display, "3:00");
        assert!(!black.to_move);
    }

    #[test]
    fn a_finished_game_shows_its_points_instead_of_clocks() {
        let game = PlayedGame {
            id: 1,
            match_index: 0,
            round: 1,
            white: "Ada".into(),
            black: "Bo".into(),
            white_score: 0.5,
            initial_fen: String::new(),
            moves: Vec::new(),
            termination: None,
        };
        let (white, black) = layout::result_faces(Some(&game));
        assert_eq!(white.name, "Ada playing as White");
        assert_eq!((white.display.as_str(), black.display.as_str()), ("½", "½"));
        assert!(!white.low_time && !white.to_move);
        assert_eq!(layout::result_faces(None).0.display, "–");
    }
}
