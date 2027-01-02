//! Shared desktop layout metrics for the Floem (and future) workspaces.

use super::tournament_live::{LiveGameBoard, PlayedGame, format_clock_ms};

pub const SIDEBAR_MIN_PX: f64 = 300.0;
pub const SIDEBAR_IDEAL_PX: f64 = 360.0;
pub const SIDEBAR_MAX_PX: f64 = 720.0;
pub const SIDEBAR_MAX_FRACTION: f64 = 0.62;
pub const SPLIT_HANDLE_PX: f64 = 6.0;
pub const BOARD_MIN_PX: f64 = 120.0;
pub const TITLE_BAR_PX: f64 = 38.0;
pub const OVERLAY_PAD: f64 = 24.0;
pub const DOCK_TAB_BAR_PX: f64 = 36.0;
pub const DOCK_OPEN_PX: f64 = 248.0;
pub const DOCK_MIN_PX: f64 = 120.0;
pub const DOCK_MAX_PX: f64 = 560.0;
/// The least height of a move list. It takes what the panel has left over.
pub const MOVE_LIST_PX: f64 = 180.0;
pub const LIST_SCROLL_PX: f64 = 260.0;
/// Room a scroll view keeps free for its bars, which paint over the content.
pub const SCROLL_BAR_PX: f64 = 8.0;
pub const PICKER_SCROLL_PX: f64 = 220.0;
pub const LOW_TIME_MS: u64 = 10_000;
pub const LIVE_BOARD_SLOTS: usize = 16;
pub const COORD_GUTTER_PX: f64 = 18.0;
pub const EVAL_BAR_PX: f64 = 18.0;
/// The column of the score bar, wide enough for "-12.3". Boards keep it free while the bar is
/// hidden, so that they do not move when it appears.
pub const EVAL_COLUMN_PX: f64 = 30.0;
/// The rows of a move table, and the column of its numbers.
pub const MOVE_ROW_PX: f64 = 30.0;
pub const MOVE_NUMBER_PX: f64 = 38.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardGeom {
    pub origin_x: f64,
    pub origin_y: f64,
    pub side: f64,
}

impl Default for BoardGeom {
    fn default() -> Self {
        Self {
            origin_x: 0.0,
            origin_y: 0.0,
            side: 560.0,
        }
    }
}

impl BoardGeom {
    pub fn square(self) -> f64 {
        self.side / 8.0
    }
}

pub fn board_side(avail_width: f64, avail_height: f64) -> f64 {
    avail_width.min(avail_height).max(BOARD_MIN_PX)
}

pub fn board_geom(avail_width: f64, avail_height: f64) -> BoardGeom {
    // Whole pixels, so that squares are equal and their edges sharp.
    let side = (board_side(avail_width, avail_height) / 8.0).floor() * 8.0;
    BoardGeom {
        origin_x: ((avail_width - side) * 0.5).max(0.0).round(),
        origin_y: ((avail_height - side) * 0.5).max(0.0).round(),
        side,
    }
}

/// The board within a frame, with a gutter for letters below and at the left that may lie on the
/// frame. `share` of the place is used.
pub fn framed_geom((width, height): (f64, f64), frame: f64, gutter: f64, share: f64) -> BoardGeom {
    let (before, after) = (frame.max(gutter), frame);
    let (wide, high) = (width - before - after, height - before - after);
    let least = wide.min(high) * share;
    let mut geom = board_geom(wide.min(least), high.min(least));
    geom.origin_x = (before + (wide - geom.side) * 0.5).max(before).round();
    geom.origin_y = (after + (high - geom.side) * 0.5).max(after).round();
    geom
}

pub fn clamp_sidebar_width(width: f64, pane_width: f64) -> f64 {
    let max = SIDEBAR_MAX_PX
        .min((pane_width - BOARD_MIN_PX - SPLIT_HANDLE_PX).max(SIDEBAR_MIN_PX))
        .min(pane_width * SIDEBAR_MAX_FRACTION);
    width.clamp(SIDEBAR_MIN_PX, max.max(SIDEBAR_MIN_PX))
}

/// The navigation with words beside its icons, and with icons alone.
pub const NAV_OPEN_PX: f64 = 196.0;
pub const NAV_RAIL_PX: f64 = 56.0;
/// The least width of a window whose navigation has room for words.
pub const NAV_LABELS_PX: f64 = 1400.0;
/// The part of the height the board gets when its panel is under it.
pub const STACKED_BOARD_FRACTION: f64 = 0.6;

/// How much larger than usual everything is drawn in a window of this size, so that a large screen
/// is not mostly empty. Steps keep the letters still while a window is pulled larger.
pub fn roomy_scale(window_width: f64, window_height: f64) -> f64 {
    let room = (window_width / 2000.0).min(window_height / 1150.0);
    (room.clamp(1.0, 1.25) * 20.0).floor() / 20.0
}

/// The width of a page of cards, by the width beside the navigation.
pub fn page_width(room: f64) -> f64 {
    (room * 0.78).clamp(1080.0, 1760.0)
}

/// The height of the pictures on Home, which take what two rows of cards leave over.
pub fn home_picture(window_height: f64) -> f64 {
    ((window_height - 825.0) / 2.0).clamp(150.0, 400.0)
}

/// Whether the navigation names its screens: if the person wants it, and the window has room.
pub fn nav_is_open(wanted: bool, window_width: f64) -> bool {
    wanted && window_width >= NAV_LABELS_PX
}

/// The height of a row of the navigation and the gap after it. A low window has lower rows, so that
/// every screen stays in sight.
pub fn nav_row(window_height: f64) -> (f64, f64) {
    if window_height < 640.0 {
        (29.0, 1.0)
    } else if nav_is_low(window_height) {
        (32.0, 1.0)
    } else {
        (38.0, 4.0)
    }
}

/// Whether the window is too low for the name of the app over the navigation.
pub fn nav_is_low(window_height: f64) -> bool {
    window_height < 835.0
}

pub fn nav_width(open: bool) -> f64 {
    if open { NAV_OPEN_PX } else { NAV_RAIL_PX }
}

/// Whether the window is as narrow as a phone. Its navigation is a bar at the bottom, and the
/// board takes the whole width.
pub fn is_pocket(window_width: f64) -> bool {
    window_width < POCKET_PX
}

const POCKET_PX: f64 = 600.0;
/// The bar at the bottom, and its keys, which a finger has to hit.
pub const POCKET_BAR_PX: f64 = 58.0;
pub const POCKET_KEY_PX: f64 = 44.0;

/// Whether the bar at the bottom has room for a key for everything.
pub fn pocket_bar_has_all(window_width: f64) -> bool {
    window_width >= 15.0 * (POCKET_KEY_PX + 4.0) + 2.0 * POCKET_PAD
}

/// The score beside the board of a narrow window.
pub const POCKET_EVAL_PX: f64 = 8.0;
/// What stands around the board of a narrow window.
pub const POCKET_PAD: f64 = 8.0;

/// The title, the buttons under the board and the least panel that is of use.
const POCKET_REST_PX: f64 = 262.0;

/// The height of a board in a narrow window: that of its width beside `taken`, but never so much
/// that nothing is left for the panel under it.
pub fn pocket_board(room_width: f64, room_height: f64, taken: f64) -> f64 {
    let side = room_width - taken - 2.0 * POCKET_PAD;
    side.min(room_height - POCKET_REST_PX).max(BOARD_MIN_PX)
}

/// The height of a page of the options, so that the page alone scrolls and never the dialog
/// around it. `above` is what stands over it.
pub fn options_page(window_height: f64, above: f64) -> f64 {
    let dialog = (window_height - 32.0) * 0.92 - 2.0 * OVERLAY_PAD;
    (dialog - above).clamp(160.0, 540.0)
}

/// A window narrower than this may put its side panel under the board.
pub const STACKING_PX: f64 = 1000.0;

/// Whether the side panel of a narrow window goes under the board. It does where that leaves the
/// board larger than beside it.
pub fn panel_goes_under(window_width: f64, window_height: f64) -> bool {
    let height = window_height - TITLE_BAR_PX;
    let beside = board_side(window_width - SIDEBAR_MIN_PX - SPLIT_HANDLE_PX, height);
    let above = board_side(window_width, height * STACKED_BOARD_FRACTION);
    is_pocket(window_width) || window_width < STACKING_PX && above > beside
}

/// Sidebar sits on the right: dragging the split left (negative dx) grows it.
pub fn apply_sidebar_drag(width: f64, delta_x: f64, window_width: f64) -> f64 {
    clamp_sidebar_width(width - delta_x, window_width)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventTab {
    Crosstable,
    Games,
    Engine,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockFace {
    pub name: String,
    pub display: String,
    pub low_time: bool,
    pub to_move: bool,
}

pub fn dock_height(open: bool, height_px: f64) -> f64 {
    if open {
        height_px.max(DOCK_TAB_BAR_PX)
    } else {
        DOCK_TAB_BAR_PX
    }
}

/// The dock takes no more than half of the window, so the boards keep the rest.
pub fn clamp_dock_height(height: f64, window_height: f64) -> f64 {
    let max = DOCK_MAX_PX.min(window_height * 0.5).max(DOCK_MIN_PX);
    height.clamp(DOCK_MIN_PX, max)
}

/// Dock sits at the bottom: dragging the split up (negative dy) grows it.
pub fn apply_dock_drag(height: f64, delta_y: f64, window_height: f64) -> f64 {
    clamp_dock_height(height - delta_y, window_height)
}

pub fn next_dock_state(current: EventTab, open: bool, clicked: EventTab) -> (EventTab, bool) {
    if current == clicked {
        (current, !open)
    } else {
        (clicked, true)
    }
}

/// Several games at a time: show every live board instead of one with its moves.
pub fn is_arena_mode(concurrency: u32, live: &[LiveGameBoard]) -> bool {
    concurrency > 1 || live.len() > 1
}

pub fn live_white_to_move(game: &LiveGameBoard) -> bool {
    let starts_white = game
        .initial_fen
        .split_whitespace()
        .nth(1)
        .is_none_or(|side| side != "b");
    if game.moves.len().is_multiple_of(2) {
        starts_white
    } else {
        !starts_white
    }
}

pub fn select_live_game<'a>(
    live: &'a [LiveGameBoard],
    preferred: Option<&str>,
) -> Option<&'a LiveGameBoard> {
    preferred
        .and_then(|key| live.iter().find(|game| game.game_key == key))
        .or_else(|| live.last())
}

pub fn clock_is_low(ms: Option<u64>) -> bool {
    ms.is_some_and(|value| value <= LOW_TIME_MS)
}

pub fn format_clock_live(ms: Option<u64>) -> String {
    let Some(ms) = ms else {
        return format_clock_ms(None);
    };
    if ms < LOW_TIME_MS {
        let secs = ms / 1000;
        let tenths = (ms % 1000) / 100;
        format!("0:{secs:02}.{tenths}")
    } else {
        format_clock_ms(Some(ms))
    }
}

pub fn clock_player_label(name: &str, white: bool) -> String {
    let side = if white { "White" } else { "Black" };
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(side) {
        side.to_owned()
    } else {
        format!("{trimmed} playing as {side}")
    }
}

pub fn remaining_clock_ms(
    stored: Option<u64>,
    synced_ms: Option<u64>,
    now_ms: u64,
    active: bool,
    paused: bool,
) -> Option<u64> {
    let stored = stored?;
    if !active || paused {
        return Some(stored);
    }
    let synced = synced_ms.unwrap_or(now_ms);
    Some(stored.saturating_sub(now_ms.saturating_sub(synced)))
}

/// The clocks of a running game at `now_ms`.
pub fn live_clock_faces(
    game: &LiveGameBoard,
    white_to_move: bool,
    now_ms: u64,
    paused: bool,
) -> (ClockFace, ClockFace) {
    let still = paused || !game.clocks_should_tick();
    let face = |name: &str, stored, white: bool| {
        let to_move = white == white_to_move;
        let left = remaining_clock_ms(stored, game.clock_synced_ms, now_ms, to_move, still);
        ClockFace {
            name: clock_player_label(name, white),
            display: format_clock_live(left),
            low_time: clock_is_low(left),
            to_move,
        }
    };
    (
        face(&game.white, game.white_clock_ms, true),
        face(&game.black, game.black_clock_ms, false),
    )
}

/// The players of a game that is over, with the points each of them took.
pub fn result_faces(game: Option<&PlayedGame>) -> (ClockFace, ClockFace) {
    let face = |name: &str, points: Option<f64>, white| ClockFace {
        name: clock_player_label(name, white),
        display: points.map_or_else(|| "–".to_owned(), super::crosstable::points_text),
        low_time: false,
        to_move: false,
    };
    (
        face(
            game.map_or("", |game| &game.white),
            game.map(|game| game.white_score),
            true,
        ),
        face(
            game.map_or("", |game| &game.black),
            game.map(|game| 1.0 - game.white_score),
            false,
        ),
    )
}

pub fn eval_bar_fill(score_cp: i32) -> f32 {
    let normalized = (score_cp as f32 / 400.0).tanh();
    (0.5 + normalized * 0.5).clamp(0.02, 0.98)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoordLabel {
    pub text: char,
    /// The middle of the label.
    pub x: f64,
    pub y: f64,
    pub on_light: bool,
}

/// The height of the coordinates on the board.
pub fn coord_size(square: f64) -> f64 {
    (square * 0.19).clamp(9.0, 20.0)
}

/// Files along the lower edge and ranks along the left one, inside the squares or beside them.
pub fn coord_labels(geom: BoardGeom, flipped: bool, outside: bool) -> Vec<CoordLabel> {
    let square = geom.square();
    let inset = coord_size(square) * 0.72;
    let gutter = COORD_GUTTER_PX * 0.5;
    let mut labels = Vec::with_capacity(16);
    for index in 0..8u8 {
        let file = if flipped { 7 - index } else { index };
        let rank = if flipped { index } else { 7 - index };
        let start = f64::from(index) * square;
        let middle = start + square * 0.5;
        labels.push(CoordLabel {
            text: char::from(b'a' + file),
            x: geom.origin_x
                + if outside {
                    middle
                } else {
                    start + square - inset * 0.8
                },
            y: geom.origin_y + geom.side + if outside { gutter } else { -inset },
            on_light: index % 2 == 1,
        });
        labels.push(CoordLabel {
            text: char::from(b'1' + rank),
            x: geom.origin_x + if outside { -gutter } else { inset * 0.8 },
            y: geom.origin_y + if outside { middle } else { start + inset },
            on_light: index % 2 == 0,
        });
    }
    labels
}

pub fn extend_histogram(scores: &mut Vec<Option<i32>>, ply_count: usize, score_cp: i32) {
    if ply_count < scores.len() {
        scores.truncate(ply_count);
    }
    while scores.len() < ply_count {
        scores.push(Some(score_cp));
    }
    if let Some(last) = scores.last_mut() {
        *last = Some(score_cp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_and_its_letters_stay_around_the_board() {
        assert_eq!(
            framed_geom((800.0, 700.0), 0.0, 0.0, 1.0),
            board_geom(800.0, 700.0)
        );
        for (frame, gutter) in [(0.0, 18.0), (6.0, 0.0), (6.0, 18.0), (22.0, 18.0)] {
            for share in [1.0, 0.8, 0.6] {
                let geom = framed_geom((900.0, 800.0), frame, gutter, share);
                assert!(geom.side <= 800.0 * share);
                assert!(geom.side >= (800.0 - 2.0 * frame - gutter) * share - 8.0);
                assert_eq!(geom.side % 8.0, 0.0);
                assert!(geom.origin_x >= frame.max(gutter));
                assert!(geom.origin_y >= frame);
                assert!(geom.origin_x + geom.side + frame <= 900.0);
                assert!(geom.origin_y + geom.side + frame.max(gutter) <= 800.0);
            }
        }
    }

    #[test]
    fn large_windows_get_larger_pages() {
        assert_eq!(roomy_scale(1280.0, 850.0), 1.0);
        assert_eq!(roomy_scale(3840.0, 900.0), 1.0);
        assert_eq!(roomy_scale(3044.0, 1584.0), 1.25);
        assert_eq!(page_width(900.0), 1080.0);
        assert!(page_width(2200.0) > 1600.0);
        assert_eq!(home_picture(850.0), 150.0);
        assert!(home_picture(1267.0) > 200.0);
    }
    use crate::app_core::tournament_live::LiveGameBoard;

    fn board(key: &str, white_ms: Option<u64>, black_ms: Option<u64>) -> LiveGameBoard {
        LiveGameBoard {
            game_key: key.into(),
            match_index: 1,
            round: 2,
            white: "Alpha".into(),
            black: "Beta".into(),
            initial_fen: String::new(),
            position_fen: String::new(),
            moves: Vec::new(),
            last_uci: String::new(),
            score_cp: 12,
            depth: 18,
            nodes: 1000,
            white_clock_ms: white_ms,
            black_clock_ms: black_ms,
            clock_synced_ms: None,
            pv: Vec::new(),
            multipv_lines: Vec::new(),
        }
    }

    #[test]
    fn the_panel_goes_under_the_board_only_where_the_board_grows() {
        assert!(!panel_goes_under(1280.0, 850.0));
        assert!(!panel_goes_under(900.0, 600.0));
        assert!(panel_goes_under(480.0, 520.0));
        assert!(panel_goes_under(700.0, 1000.0));
    }

    #[test]
    fn the_navigation_folds_where_room_is_short() {
        assert!(nav_is_open(true, 1600.0));
        assert!(!nav_is_open(false, 1600.0));
        assert!(!nav_is_open(true, 900.0));
        assert!(nav_width(true) > nav_width(false));
        // The board of a phone fills its width, and its panel keeps room.
        assert!(is_pocket(412.0) && !is_pocket(800.0));
        assert_eq!(pocket_board(360.0, 680.0, 0.0), 344.0);
        for (width, height) in [(360.0, 640.0), (412.0, 800.0), (590.0, 500.0)] {
            let room = height - TITLE_BAR_PX - POCKET_BAR_PX;
            assert!(
                room - pocket_board(width, room, 30.0) >= 200.0,
                "{width} {height}"
            );
            assert!(panel_goes_under(width, room));
        }
        assert!(nav_row(520.0) < nav_row(900.0));
    }

    #[test]
    fn board_geom_letterboxes_to_a_square_inside_the_pane() {
        let geom = board_geom(800.0, 500.0);
        assert_eq!((geom.side, geom.square()), (496.0, 62.0));
        assert_eq!((geom.origin_x, geom.origin_y), (152.0, 2.0));
    }

    #[test]
    fn sidebar_stays_in_viewport_on_narrow_and_wide_windows() {
        assert!(clamp_sidebar_width(900.0, 1280.0) <= SIDEBAR_MAX_PX);
        assert!(clamp_sidebar_width(100.0, 1280.0) >= SIDEBAR_MIN_PX);
        let grown = apply_sidebar_drag(SIDEBAR_IDEAL_PX, -40.0, 1280.0);
        assert!(grown > SIDEBAR_IDEAL_PX);
        let shrunk = apply_sidebar_drag(SIDEBAR_IDEAL_PX, 40.0, 1280.0);
        assert!(shrunk < SIDEBAR_IDEAL_PX);
    }

    #[test]
    fn dragging_the_split_grows_the_sidebar_and_shrinks_the_board() {
        let pane = 1100.0;
        let start = SIDEBAR_IDEAL_PX;
        let grown = apply_sidebar_drag(start, -180.0, pane);
        assert!((grown - (start + 180.0)).abs() < f64::EPSILON);
        assert!(pane - grown >= BOARD_MIN_PX);

        let capped = apply_sidebar_drag(start, -900.0, pane);
        assert!(capped <= pane * SIDEBAR_MAX_FRACTION + f64::EPSILON);
        assert!(capped <= SIDEBAR_MAX_PX);
        assert!(pane - capped >= BOARD_MIN_PX);

        let fake_wide = apply_sidebar_drag(start, -900.0, 1600.0);
        assert!(
            capped < fake_wide,
            "clamp must use the live pane width, not a 1600px stand-in"
        );
    }

    #[test]
    fn dock_collapses_to_tab_bar_and_expands_upward() {
        const {
            assert!(DOCK_OPEN_PX > DOCK_TAB_BAR_PX);
            assert!(LIST_SCROLL_PX > 180.0);
            assert!(PICKER_SCROLL_PX > 120.0);
        }
        assert_eq!(dock_height(false, DOCK_OPEN_PX), DOCK_TAB_BAR_PX);
        assert_eq!(dock_height(true, DOCK_OPEN_PX), DOCK_OPEN_PX);
        assert_eq!(dock_height(true, 400.0), 400.0);
        let grown = apply_dock_drag(DOCK_OPEN_PX, -80.0, 900.0);
        assert!(grown > DOCK_OPEN_PX);
        let shrunk = apply_dock_drag(DOCK_OPEN_PX, 80.0, 900.0);
        assert!(shrunk < DOCK_OPEN_PX);
        assert!(clamp_dock_height(20.0, 900.0) >= DOCK_MIN_PX);
        assert!(clamp_dock_height(900.0, 4000.0) <= DOCK_MAX_PX);
        let after_shrink = apply_dock_drag(DOCK_OPEN_PX, 200.0, 900.0);
        assert!(after_shrink <= DOCK_MIN_PX + 1.0);
        let grown_again = apply_dock_drag(after_shrink, -200.0, 900.0);
        assert!(grown_again > after_shrink + 40.0);
        assert_eq!(clamp_dock_height(500.0, 600.0), 300.0);
    }

    #[test]
    fn dock_tab_click_toggles_or_opens() {
        assert_eq!(
            next_dock_state(EventTab::Crosstable, true, EventTab::Crosstable),
            (EventTab::Crosstable, false)
        );
        assert_eq!(
            next_dock_state(EventTab::Crosstable, false, EventTab::Games),
            (EventTab::Games, true)
        );
        assert_eq!(
            next_dock_state(EventTab::Games, true, EventTab::Engine),
            (EventTab::Engine, true)
        );
    }

    #[test]
    fn the_chosen_board_wins_over_the_newest() {
        let live = vec![board("g0", None, None), board("g1", Some(1), Some(2))];
        assert_eq!(
            select_live_game(&live, Some("g0"))
                .expect("preferred")
                .game_key,
            "g0"
        );
        assert_eq!(
            select_live_game(&live, Some("missing"))
                .expect("fallback")
                .game_key,
            "g1"
        );
    }

    #[test]
    fn arena_mode_is_on_for_concurrent_or_multiple_live_boards() {
        assert!(!is_arena_mode(1, &[]));
        assert!(is_arena_mode(15, &[]));
        let two = vec![board("g0", None, None), board("g1", None, None)];
        assert!(is_arena_mode(1, &two));
        let mut start = board("g0", None, None);
        start.initial_fen = mujrim_study::opening::START_FEN.to_owned();
        assert!(live_white_to_move(&start));
        start.moves.push("e2e4".into());
        assert!(!live_white_to_move(&start));
    }

    #[test]
    fn live_clocks_use_tenths_under_ten_seconds() {
        assert_eq!(format_clock_live(None), "--:--");
        assert_eq!(format_clock_live(Some(185_000)), "3:05");
        assert_eq!(format_clock_live(Some(9_250)), "0:09.2");
        assert!(clock_is_low(Some(9_250)));
        assert!(!clock_is_low(Some(11_000)));
    }

    #[test]
    fn live_clock_faces_label_players_and_active_side() {
        let live = board("g1", Some(61_000), Some(8_000));
        let (white, black) = live_clock_faces(&live, false, 0, false);
        assert_eq!(white.name, "Alpha playing as White");
        assert_eq!(white.display, "1:01");
        assert!(!white.to_move);
        assert_eq!(black.name, "Beta playing as Black");
        assert_eq!(black.display, "0:08.0");
        assert!(black.low_time);
        assert!(black.to_move);
        assert_eq!(clock_player_label("", true), "White");
        assert_eq!(clock_player_label("White", true), "White");
    }

    #[test]
    fn remaining_clock_ticks_only_the_active_side() {
        assert_eq!(
            remaining_clock_ms(Some(10_000), Some(1_000), 1_400, true, false),
            Some(9_600)
        );
        assert_eq!(
            remaining_clock_ms(Some(10_000), Some(1_000), 1_400, false, false),
            Some(10_000)
        );
        assert_eq!(
            remaining_clock_ms(Some(10_000), Some(1_000), 1_400, true, true),
            Some(10_000)
        );
        let mut live = board("g1", Some(8_000), Some(60_000));
        live.clock_synced_ms = Some(5_000);
        let (white, black) = live_clock_faces(&live, true, 5_900, false);
        assert_eq!(white.display, "0:07.1");
        assert_eq!(black.display, "1:00");
        let mut waiting = board("pair0-cw", Some(180_000), Some(180_000));
        waiting.depth = 0;
        waiting.nodes = 0;
        waiting.last_uci.clear();
        waiting.moves.clear();
        waiting.pv.clear();
        waiting.clock_synced_ms = Some(1_000);
        let (white, black) = live_clock_faces(&waiting, true, 90_000, false);
        assert_eq!(
            white.display, "3:00",
            "White must not drain before the first search or ply"
        );
        assert_eq!(black.display, "3:00");
        waiting.depth = 6;
        let (white, _) = live_clock_faces(&waiting, true, 2_000, false);
        assert_eq!(white.display, "2:59");
    }

    #[test]
    fn eval_bar_fill_is_white_from_the_bottom() {
        assert!((eval_bar_fill(0) - 0.5).abs() < 0.02);
        assert!(eval_bar_fill(100) > eval_bar_fill(0));
        assert!(eval_bar_fill(-100) < eval_bar_fill(0));
        assert!(eval_bar_fill(10_000) > 0.9);
        assert!(eval_bar_fill(-10_000) < 0.1);
    }

    #[test]
    fn coordinates_name_the_edges_from_both_sides() {
        let geom = BoardGeom {
            origin_x: 20.0,
            origin_y: 20.0,
            side: 160.0,
        };
        let text =
            |labels: &[CoordLabel]| labels.iter().map(|label| label.text).collect::<String>();
        let inside = coord_labels(geom, false, false);
        assert_eq!(text(&inside), "a8b7c6d5e4f3g2h1");
        assert_eq!(text(&coord_labels(geom, true, false)), "h1g2f3e4d5c6b7a8");
        let within = |label: &CoordLabel| {
            (20.0..180.0).contains(&label.x) && (20.0..180.0).contains(&label.y)
        };
        assert!(inside.iter().all(within));
        assert!(!coord_labels(geom, false, true).iter().any(within));
        // a1 is dark, and so is the square in front of h8's rank label on the flipped board.
        assert!(!inside[0].on_light && inside[1].on_light);
    }

    #[test]
    fn histogram_extends_and_rewinds_with_plies() {
        let mut scores = Vec::new();
        extend_histogram(&mut scores, 2, 30);
        assert_eq!(scores, vec![Some(30), Some(30)]);
        extend_histogram(&mut scores, 2, 44);
        assert_eq!(scores, vec![Some(30), Some(44)]);
        extend_histogram(&mut scores, 1, 10);
        assert_eq!(scores, vec![Some(10)]);
        extend_histogram(&mut scores, 0, 0);
        assert!(scores.is_empty());
    }
}
