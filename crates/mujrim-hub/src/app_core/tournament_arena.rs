//! Which live game stands on which tile while several are played.

use super::layout::{LIVE_BOARD_SLOTS, SCROLL_BAR_PX};
use super::tournament_live::LiveGameBoard;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArenaSlotPhase {
    Waiting,
    Live,
    Settled,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ArenaSlot {
    pub phase: ArenaSlotPhase,
    pub game: Option<LiveGameBoard>,
}

impl ArenaSlot {
    pub fn waiting() -> Self {
        Self {
            phase: ArenaSlotPhase::Waiting,
            game: None,
        }
    }

    pub fn game_key(&self) -> Option<&str> {
        self.game.as_ref().map(|game| game.game_key.as_str())
    }

    pub fn paint_token(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.phase.hash(&mut hasher);
        if let Some(game) = &self.game {
            game.game_key.hash(&mut hasher);
            game.moves.len().hash(&mut hasher);
            game.last_uci.hash(&mut hasher);
            game.position_fen.hash(&mut hasher);
        }
        hasher.finish()
    }
}

pub fn arena_slot_count(concurrency: u32) -> usize {
    (concurrency as usize).clamp(1, LIVE_BOARD_SLOTS)
}

/// Room between two tiles.
pub const TILE_GAP: f64 = 8.0;
/// Room between the edge of a tile and what is in it, with the line around the tile.
pub const TILE_PAD: f64 = 7.0;
/// The height of the line with a player's name and clock.
pub const TILE_LINE: f64 = 18.0;
/// The width of the players' names and clocks when they stand beside the board.
pub const TILE_SIDE: f64 = 152.0;
/// Boards are not made smaller than this. The grid scrolls instead.
pub const TILE_BOARD_MIN: f64 = 112.0;

/// How the boards of an event share their space: all equal, and as large as they can be.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Grid {
    pub columns: usize,
    /// The side of each board.
    pub side: f64,
    /// Whether the players stand beside the board instead of above and below it.
    pub beside: bool,
}

impl Grid {
    pub fn fit(count: usize, width: f64, height: f64) -> Self {
        let count = count.max(1);
        let best = [false, true]
            .into_iter()
            .flat_map(|beside| (1..=count).map(move |columns| (columns, beside)))
            .map(|(columns, beside)| {
                let (around, above) = Self::frame(beside);
                let across = share(width, columns) - around;
                let down = share(height, count.div_ceil(columns)) - above;
                Self {
                    columns,
                    side: across.min(down).floor(),
                    beside,
                }
            })
            .fold(Self::default(), |best, grid| {
                if grid.side > best.side { grid } else { best }
            });
        if best.side >= TILE_BOARD_MIN {
            return best;
        }
        let width = width - 2.0 * SCROLL_BAR_PX;
        let (around, above) = Self::frame(false);
        let columns = (1..=count)
            .rev()
            .find(|&columns| share(width, columns) - around >= TILE_BOARD_MIN)
            .unwrap_or(1);
        Self {
            columns,
            side: (share(width, columns) - around)
                .min(height - above)
                .max(TILE_BOARD_MIN)
                .floor(),
            beside: false,
        }
    }

    /// What a tile needs beside and above its board.
    fn frame(beside: bool) -> (f64, f64) {
        let edge = 2.0 * TILE_PAD;
        if beside {
            (edge + TILE_SIDE, edge)
        } else {
            (edge, edge + 2.0 * TILE_LINE)
        }
    }

    /// The width and height of one tile.
    pub fn tile(self) -> (f64, f64) {
        let (around, above) = Self::frame(self.beside);
        (self.side + around, self.side + above)
    }

    /// The width and height of `count` tiles together.
    pub fn extent(self, count: usize) -> (f64, f64) {
        let columns = self.columns.max(1);
        let along = |tile: f64, parts: usize| tile * parts as f64 + TILE_GAP * (parts - 1) as f64;
        let (width, height) = self.tile();
        (
            along(width, columns),
            along(height, count.max(1).div_ceil(columns)),
        )
    }
}

/// The part of `all` that each of `parts` gets.
fn share(all: f64, parts: usize) -> f64 {
    (all - TILE_GAP * (parts - 1) as f64) / parts as f64
}

/// Keep each in-progress game on a fixed tile so the grid never remounts
/// or collapses when pairings finish and the next ones start.
pub fn stable_arena_slots(
    live: &[LiveGameBoard],
    concurrency: usize,
    previous: &[ArenaSlot],
) -> Vec<ArenaSlot> {
    let count = concurrency.clamp(1, LIVE_BOARD_SLOTS);
    let live: Vec<&LiveGameBoard> = live.iter().collect();
    let mut slots: Vec<ArenaSlot> = previous.iter().take(count).cloned().collect();
    while slots.len() < count {
        slots.push(ArenaSlot::waiting());
    }

    let mut assigned = std::collections::HashSet::new();
    for slot in &mut slots {
        let Some(key) = slot.game_key().map(str::to_owned) else {
            continue;
        };
        if let Some(fresh) = live.iter().copied().find(|game| game.game_key == key) {
            slot.phase = ArenaSlotPhase::Live;
            slot.game = Some(fresh.clone());
            assigned.insert(key);
        } else if slot.phase == ArenaSlotPhase::Live {
            slot.phase = ArenaSlotPhase::Settled;
        }
    }

    for game in live {
        if assigned.contains(&game.game_key) {
            continue;
        }
        let target = slots
            .iter()
            .position(|slot| slot.phase == ArenaSlotPhase::Waiting)
            .or_else(|| {
                slots
                    .iter()
                    .enumerate()
                    .filter(|(_, slot)| slot.phase == ArenaSlotPhase::Settled)
                    .min_by_key(|(_, slot)| slot.game.as_ref().map(|game| game.moves.len()))
                    .map(|(index, _)| index)
            });
        let Some(index) = target else {
            continue;
        };
        slots[index] = ArenaSlot {
            phase: ArenaSlotPhase::Live,
            game: Some(game.clone()),
        };
        assigned.insert(game.game_key.clone());
    }
    slots
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board(key: &str) -> LiveGameBoard {
        LiveGameBoard {
            game_key: key.into(),
            match_index: 1,
            round: 1,
            white: "A".into(),
            black: "B".into(),
            initial_fen: String::new(),
            position_fen: String::new(),
            moves: Vec::new(),
            last_uci: String::new(),
            score_cp: 0,
            depth: 0,
            nodes: 0,
            white_clock_ms: None,
            black_clock_ms: None,
            ..LiveGameBoard::default()
        }
    }

    #[test]
    fn boards_fill_their_space() {
        // What the grid gets in windows of 900x600, 1280x850 and 1920x1080.
        for (width, height) in [(560.0, 430.0), (930.0, 680.0), (1430.0, 910.0)] {
            for count in [1, 2, 3, 4, 6, 8, 12, 16] {
                let grid = Grid::fit(count, width, height);
                let (wide, high) = grid.extent(count);
                assert!(wide <= width, "{count} at {width}x{height}: {grid:?}");
                let fits = high <= height;
                assert!(fits || grid.side >= TILE_BOARD_MIN, "{grid:?}");
                if !fits {
                    assert!(width < 600.0 && count >= 12, "{count} at {width}: {grid:?}");
                    continue;
                }
                let larger = Grid {
                    side: grid.side + 1.0,
                    ..grid
                };
                let (wide, high) = larger.extent(count);
                assert!(
                    wide > width || high > height,
                    "{count} boards at {width}x{height} could be larger: {grid:?}"
                );
            }
        }
    }

    #[test]
    fn a_grid_without_room_scrolls_down_only() {
        let grid = Grid::fit(16, 300.0, 100.0);
        assert!(grid.side >= TILE_BOARD_MIN && grid.columns == 2);
        assert!(grid.extent(16).0 <= 300.0 - 2.0 * SCROLL_BAR_PX);
        assert_eq!(Grid::fit(0, 0.0, 0.0).columns, 1);
    }

    #[test]
    fn stable_slots_keep_game_keys_when_a_pairing_finishes() {
        let first = stable_arena_slots(&[board("g-a"), board("g-b"), board("g-c")], 3, &[]);
        assert_eq!(
            first
                .iter()
                .filter_map(ArenaSlot::game_key)
                .collect::<Vec<_>>(),
            ["g-a", "g-b", "g-c"]
        );
        let after = stable_arena_slots(&[board("g-b"), board("g-c")], 3, &first);
        assert_eq!(after[0].phase, ArenaSlotPhase::Settled);
        assert_eq!(after[0].game_key(), Some("g-a"));
        assert_eq!(after[1].phase, ArenaSlotPhase::Live);
        assert_eq!(after[1].game_key(), Some("g-b"));
        assert_eq!(after[2].game_key(), Some("g-c"));
    }

    #[test]
    fn stable_slots_reuse_waiting_then_settled_for_new_games() {
        let held = stable_arena_slots(&[board("g-a")], 2, &[]);
        assert_eq!(held[1].phase, ArenaSlotPhase::Waiting);
        let next = stable_arena_slots(&[board("g-z")], 2, &held);
        assert_eq!(next[0].phase, ArenaSlotPhase::Settled);
        assert_eq!(next[0].game_key(), Some("g-a"));
        assert_eq!(next[1].phase, ArenaSlotPhase::Live);
        assert_eq!(next[1].game_key(), Some("g-z"));
        let replaced = stable_arena_slots(&[board("g-z"), board("g-new")], 2, &next);
        assert_eq!(replaced[0].game_key(), Some("g-new"));
        assert_eq!(replaced[1].game_key(), Some("g-z"));
    }

    #[test]
    fn paint_token_ignores_eval_churn() {
        let mut slot = ArenaSlot {
            phase: ArenaSlotPhase::Live,
            game: Some(board("g1")),
        };
        let before = slot.paint_token();
        if let Some(game) = slot.game.as_mut() {
            game.score_cp = 340;
            game.nodes = 99_000;
        }
        assert_eq!(slot.paint_token(), before);
        if let Some(game) = slot.game.as_mut() {
            game.last_uci = "e2e4".into();
            game.moves.push("e2e4".into());
        }
        assert_ne!(slot.paint_token(), before);
    }
}
