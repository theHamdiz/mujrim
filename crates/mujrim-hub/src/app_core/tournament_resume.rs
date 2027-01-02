//! Durable resume checkpoint for a tournament interrupted by UI close.

use std::path::PathBuf;

use mujrim_study::durable;
use mujrim_study::tournament::TournamentFormat;

use super::settings::AppSettings;
use super::tournament_live::LiveTournamentSnapshot;
use super::tournament_setup::{SavedSetup, TournamentSetup};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ActiveTournamentCheckpoint {
    pub id: String,
    pub event: String,
    pub format: String,
    pub paused: bool,
    pub white: String,
    pub black: String,
    pub initial_fen: String,
    pub moves: Vec<String>,
    pub played_games: u32,
    pub planned_games: u32,
    #[serde(flatten)]
    pub setup: SavedSetup,
}

impl Default for ActiveTournamentCheckpoint {
    fn default() -> Self {
        Self {
            id: String::new(),
            event: "Mujrim Tournament".to_owned(),
            format: "round_robin".to_owned(),
            paused: false,
            white: String::new(),
            black: String::new(),
            initial_fen: mujrim_study::opening::START_FEN.to_owned(),
            moves: Vec::new(),
            played_games: 0,
            planned_games: 0,
            setup: SavedSetup::default(),
        }
    }
}

impl ActiveTournamentCheckpoint {
    pub fn path() -> PathBuf {
        let mut path = AppSettings::config_path();
        path.set_file_name("active-tournament.toml");
        path
    }

    pub fn load() -> Option<Self> {
        let contents = durable::read_text(&Self::path())?;
        toml::from_str(&contents).ok()
    }

    pub fn save(&self) {
        let before = durable::read_text(&Self::path());
        let existing = before.as_deref().and_then(|text| toml::from_str(text).ok());
        let checkpoint = existing.map_or_else(
            || self.clone(),
            |existing: Self| existing.merge_richer(self),
        );
        if let Ok(encoded) = toml::to_string_pretty(&checkpoint)
            && before.as_ref() != Some(&encoded)
        {
            let _ = durable::atomic_write_text(&Self::path(), &encoded);
        }
    }

    fn merge_richer(self, incoming: &Self) -> Self {
        if !self.id.is_empty() && self.id != incoming.id {
            return incoming.clone();
        }
        let mut merged = incoming.clone();
        let (known, setup) = (self.setup, &mut merged.setup);
        if known.selected_engine_paths.len() > setup.selected_engine_paths.len() {
            setup.selected_engine_paths = known.selected_engine_paths;
        }
        setup.concurrency = setup.concurrency.max(known.concurrency);
        setup.games_per_encounter = setup.games_per_encounter.max(known.games_per_encounter);
        if self.played_games > merged.played_games {
            merged.played_games = self.played_games;
        }
        if self.planned_games > merged.planned_games {
            merged.planned_games = self.planned_games;
        }
        if merged.id.is_empty() {
            merged.id = self.id;
        }
        merged
    }

    pub fn clear() {
        durable::remove_file(&Self::path());
    }

    pub fn from_live(id: String, setup: &TournamentSetup, snap: &LiveTournamentSnapshot) -> Self {
        let live = snap.live_games.last();
        Self {
            id,
            event: setup.event.clone(),
            format: format_key(setup.format).to_owned(),
            paused: snap.paused || snap.running,
            setup: SavedSetup::from(setup),
            played_games: snap.played_games.len() as u32,
            planned_games: snap.planned_games() as u32,
            white: live
                .map(|game| game.white.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| snap.current_white.clone()),
            black: live
                .map(|game| game.black.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| snap.current_black.clone()),
            initial_fen: live
                .map(|game| game.initial_fen.clone())
                .filter(|fen| !fen.is_empty())
                .unwrap_or_else(|| mujrim_study::opening::START_FEN.to_owned()),
            moves: live.map(|game| game.moves.clone()).unwrap_or_default(),
        }
    }

    pub fn parsed_format(&self) -> TournamentFormat {
        match self.format.as_str() {
            "double_round_robin" => TournamentFormat::DoubleRoundRobin,
            "swiss" => TournamentFormat::Swiss,
            "knockout" => TournamentFormat::Knockout,
            _ => TournamentFormat::RoundRobin,
        }
    }
}

fn format_key(format: TournamentFormat) -> &'static str {
    match format {
        TournamentFormat::RoundRobin => "round_robin",
        TournamentFormat::DoubleRoundRobin => "double_round_robin",
        TournamentFormat::Swiss => "swiss",
        TournamentFormat::Knockout => "knockout",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::tournament_live::LiveGameBoard;
    use std::path::PathBuf;

    #[test]
    fn checkpoint_captures_first_pairing_and_live_moves() {
        let setup = TournamentSetup {
            event: "Night Swiss".into(),
            selected_engine_paths: vec![PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b")],
            ..TournamentSetup::default()
        };
        let mut snap = LiveTournamentSnapshot {
            paused: true,
            current_white: "Alpha".into(),
            current_black: "Beta".into(),
            ..LiveTournamentSnapshot::default()
        };
        snap.upsert_live_game(LiveGameBoard {
            game_key: "g1".into(),
            match_index: 1,
            round: 1,
            white: "Alpha".into(),
            black: "Beta".into(),
            initial_fen: mujrim_study::opening::START_FEN.into(),
            moves: vec!["e2e4".into()],
            last_uci: "e2e4".into(),
            score_cp: 20,
            depth: 8,
            nodes: 100,
            white_clock_ms: Some(180_000),
            black_clock_ms: Some(180_000),
            ..LiveGameBoard::default()
        });
        let checkpoint = ActiveTournamentCheckpoint::from_live("t-1".into(), &setup, &snap);
        assert_eq!(checkpoint.white, "Alpha");
        assert_eq!(checkpoint.black, "Beta");
        assert_eq!(checkpoint.moves, ["e2e4"]);
        assert!(checkpoint.paused);
        assert_eq!(checkpoint.parsed_format(), TournamentFormat::RoundRobin);
    }

    #[test]
    fn merge_richer_keeps_the_larger_roster_and_simul() {
        let rich = ActiveTournamentCheckpoint {
            id: "t-1".into(),
            setup: SavedSetup {
                selected_engine_paths: ["/tmp/a", "/tmp/b", "/tmp/c"].map(PathBuf::from).to_vec(),
                concurrency: 15,
                games_per_encounter: 2,
                ..SavedSetup::default()
            },
            ..ActiveTournamentCheckpoint::default()
        };
        let thin = ActiveTournamentCheckpoint {
            id: "t-1".into(),
            setup: SavedSetup {
                selected_engine_paths: ["/tmp/a", "/tmp/b"].map(PathBuf::from).to_vec(),
                concurrency: 1,
                games_per_encounter: 1,
                ..SavedSetup::default()
            },
            paused: true,
            ..ActiveTournamentCheckpoint::default()
        };
        let merged = rich.clone().merge_richer(&thin);
        assert_eq!(merged.setup.selected_engine_paths.len(), 3);
        assert_eq!(merged.setup.concurrency, 15);
        assert_eq!(merged.setup.games_per_encounter, 2);
        assert!(merged.paused);
        let richer_counts = ActiveTournamentCheckpoint {
            played_games: 1278,
            planned_games: 1368,
            ..rich
        };
        let merged = richer_counts.merge_richer(&thin);
        assert_eq!(merged.played_games, 1278);
        assert_eq!(merged.planned_games, 1368);
    }
}
