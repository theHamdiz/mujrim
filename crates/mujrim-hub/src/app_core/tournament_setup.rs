//! What an event is played with, and how that is kept with the event.

use mujrim_benchmarker::hardware::safe_simultaneous_games;
use mujrim_benchmarker::strength::{MatchClock, MatchConfig};
use mujrim_study::scouting::Speed;
use mujrim_study::tournament::{
    Pairing, TournamentFormat, planned_pairings, simultaneous_pairings,
};
use std::path::PathBuf;
use std::time::Duration;

/// The settings of an event as the setup screen edits them.
#[derive(Clone, Debug)]
pub struct TournamentSetup {
    pub event: String,
    pub site: String,
    pub format: TournamentFormat,
    pub swiss_rounds: u32,
    /// Pairs of games, one with each colour, that two engines play when they meet.
    pub games_per_encounter: u32,
    /// Simultaneous games; clamped to host-safe cores and event size.
    pub concurrency: u32,
    pub completed_pairings: Vec<Pairing>,
    pub time_control: TimeControlPreset,
    pub hash_mb: u32,
    pub engine_threads: u32,
    pub max_plies: u32,
    pub selected_engine_paths: Vec<PathBuf>,
    /// Start from the built-in lines instead of the first position.
    pub varied_openings: bool,
    /// End a game once both engines agree that it is won or drawn.
    pub adjudicate: bool,
}

/// The settings that are written down with an event.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SavedSetup {
    pub site: String,
    pub selected_engine_paths: Vec<PathBuf>,
    pub games_per_encounter: u32,
    pub concurrency: u32,
    pub hash_mb: u32,
    pub engine_threads: u32,
    pub max_plies: u32,
    pub time_control: String,
    pub swiss_rounds: u32,
    pub varied_openings: bool,
    pub adjudicate: bool,
}

/// What an event that wrote down less was played with. A zero stands for "not known".
impl Default for SavedSetup {
    fn default() -> Self {
        Self {
            site: String::new(),
            selected_engine_paths: Vec::new(),
            games_per_encounter: 0,
            concurrency: 0,
            hash_mb: 0,
            engine_threads: 0,
            max_plies: 0,
            time_control: String::new(),
            swiss_rounds: 0,
            varied_openings: true,
            adjudicate: true,
        }
    }
}

impl SavedSetup {
    pub fn parse(text: &str) -> Option<Self> {
        toml::from_str(text).ok()
    }

    pub fn to_text(&self) -> Option<String> {
        toml::to_string(self).ok()
    }

    /// Puts everything that is known into `setup`.
    pub fn apply(&self, setup: &mut TournamentSetup) {
        let known = |value: u32, field: &mut u32| {
            if value > 0 {
                *field = value;
            }
        };
        setup.site.clone_from(&self.site);
        if !self.selected_engine_paths.is_empty() {
            setup
                .selected_engine_paths
                .clone_from(&self.selected_engine_paths);
        }
        known(self.games_per_encounter, &mut setup.games_per_encounter);
        known(self.concurrency, &mut setup.concurrency);
        known(self.hash_mb, &mut setup.hash_mb);
        known(self.engine_threads, &mut setup.engine_threads);
        known(self.max_plies, &mut setup.max_plies);
        known(self.swiss_rounds, &mut setup.swiss_rounds);
        if let Some(time_control) = TimeControlPreset::from_key(&self.time_control) {
            setup.time_control = time_control;
        }
        setup.varied_openings = self.varied_openings;
        setup.adjudicate = self.adjudicate;
        setup.sanitize_for_gui();
    }
}

impl From<&TournamentSetup> for SavedSetup {
    fn from(setup: &TournamentSetup) -> Self {
        Self {
            site: setup.site.clone(),
            selected_engine_paths: setup.selected_engine_paths.clone(),
            games_per_encounter: setup.games_per_encounter,
            concurrency: setup.concurrency,
            hash_mb: setup.hash_mb,
            engine_threads: setup.engine_threads,
            max_plies: setup.max_plies,
            time_control: setup.time_control.key().to_owned(),
            swiss_rounds: setup.swiss_rounds,
            varied_openings: setup.varied_openings,
            adjudicate: setup.adjudicate,
        }
    }
}

/// Memory an engine gets beside its table, for the program and its network.
const MEMORY_BESIDE_TABLE_MB: u32 = 1024;
const SMALLEST_HASH_MB: u32 = 16;

/// Threads that each engine can have when this many games are played at once. Two stay free
/// for the system and the window.
pub fn most_threads(games: u32) -> u32 {
    threads_for(super::engine::cores() as u32, games)
}

fn threads_for(threads: u32, games: u32) -> u32 {
    (threads.saturating_sub(2) / games.max(1)).max(1)
}

/// The largest table for each engine when this many games are played at once.
pub fn most_hash_mb(games: u32) -> u32 {
    // All engines together leave half of what one engine may have at most in a single game.
    let for_one = super::engine::max_hash_mb() as u32;
    (for_one / games.max(1).next_power_of_two()).max(SMALLEST_HASH_MB)
}

pub fn detected_safe_games() -> u32 {
    safe_simultaneous_games(super::engine::cores()) as u32
}

/// Host-safe cores, but never more boards than the event can actually play.
pub fn max_simultaneous_games(setup: &TournamentSetup) -> u32 {
    let engines = setup
        .selected_engine_paths
        .len()
        .max(GUI_TOURNAMENT_DEFAULT_ENGINES);
    let event = simultaneous_pairings(engines, setup.format)
        .saturating_mul(setup.games_per_encounter.max(1) as usize);
    detected_safe_games()
        .min(event.min(super::layout::LIVE_BOARD_SLOTS) as u32)
        .max(1)
}

/// Pairs of games two engines can play when they meet.
pub const MAX_PAIRS_PER_ENCOUNTER: u32 = 50;
pub const GUI_TOURNAMENT_DEFAULT_ENGINES: usize = 2;

/// The clocks an event can be played with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeControlPreset {
    TenSeconds,
    OneMinute,
    ThreePlusTwo,
    FivePlusThree,
    FifteenPlusTen,
}

/// Moves a player makes in a game of ordinary length.
const TYPICAL_MOVES: u32 = 60;

impl TimeControlPreset {
    pub const ALL: [Self; 5] = [
        Self::TenSeconds,
        Self::OneMinute,
        Self::ThreePlusTwo,
        Self::FivePlusThree,
        Self::FifteenPlusTen,
    ];

    pub fn match_clock(self) -> MatchClock {
        let (initial, increment, bonus) = match self {
            Self::TenSeconds => (10_000, 100, 0),
            Self::OneMinute => (60_000, 1_000, 0),
            Self::ThreePlusTwo => (180_000, 2_000, 180_000),
            Self::FivePlusThree => (300_000, 3_000, 300_000),
            Self::FifteenPlusTen => (900_000, 10_000, 0),
        };
        MatchClock {
            initial: Duration::from_millis(initial),
            increment: Duration::from_millis(increment),
            bonus_after_moves: 40,
            bonus: Duration::from_millis(bonus),
        }
    }

    /// What people call games with this clock. The time at move 40 comes as a surprise.
    pub fn speed(self) -> Speed {
        let clock = self.match_clock();
        Speed::of_clock(clock.initial.as_secs_f64(), clock.increment.as_secs_f64())
    }

    /// How long a game takes that runs over [`TYPICAL_MOVES`] moves and uses most of its time.
    pub fn typical_game(self) -> Duration {
        let clock = self.match_clock();
        2 * (clock.initial + clock.increment * TYPICAL_MOVES + clock.bonus / 2)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::TenSeconds => "10 s + 0.1 s a move",
            Self::OneMinute => "1 min + 1 s a move",
            Self::ThreePlusTwo => "3 min + 2 s a move, 3 min more at move 40",
            Self::FivePlusThree => "5 min + 3 s a move, 5 min more at move 40",
            Self::FifteenPlusTen => "15 min + 10 s a move",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::TenSeconds => "ten_seconds",
            Self::OneMinute => "one_minute",
            Self::ThreePlusTwo => "three_plus_two",
            Self::FivePlusThree => "five_plus_three",
            Self::FifteenPlusTen => "fifteen_plus_ten",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.key() == key)
    }
}

/// "45 s", "25 min" or "1 h 10 min".
pub fn duration_text(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds < 60 {
        return format!("{} s", seconds.max(1));
    }
    let minutes = (seconds + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

impl std::fmt::Display for TimeControlPreset {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}", self.label())
    }
}

impl Default for TournamentSetup {
    fn default() -> Self {
        Self {
            event: "Mujrim Tournament".to_owned(),
            site: String::new(),
            format: TournamentFormat::RoundRobin,
            swiss_rounds: 4,
            games_per_encounter: 1,
            concurrency: 1,
            time_control: TimeControlPreset::ThreePlusTwo,
            hash_mb: 128,
            engine_threads: 1,
            max_plies: 400,
            selected_engine_paths: Vec::new(),
            completed_pairings: Vec::new(),
            varied_openings: true,
            adjudicate: true,
        }
    }
}

impl TournamentSetup {
    pub fn validate(&self) -> Result<(), String> {
        if self.selected_engine_paths.len() < 2 {
            return Err("Choose at least two engines.".to_owned());
        }
        if self.concurrency == 0 {
            return Err("At least one game has to be played at a time.".to_owned());
        }
        if self.games_per_encounter == 0 {
            return Err("Each pairing needs at least two games.".to_owned());
        }
        Ok(())
    }

    /// Games of the whole event.
    pub fn planned_games(&self) -> usize {
        planned_pairings(
            self.selected_engine_paths.len(),
            self.format,
            self.swiss_rounds,
        ) * super::tournament_live::games_per_match(self.games_per_encounter)
    }

    /// About how long that many games take on the boards of the event.
    pub fn time_for(&self, games: usize) -> Duration {
        let rounds = games.div_ceil(self.concurrency.max(1) as usize);
        self.time_control
            .typical_game()
            .saturating_mul(u32::try_from(rounds).unwrap_or(u32::MAX))
    }

    /// "12 games, about 1 h 10 min", or what is missing.
    pub fn summary(&self) -> String {
        match self.validate() {
            Ok(()) => {
                let games = self.planned_games();
                format!(
                    "{games} games, about {}",
                    duration_text(self.time_for(games))
                )
            }
            Err(missing) => missing,
        }
    }

    pub fn sanitize_for_gui(&mut self) {
        self.games_per_encounter = self.games_per_encounter.clamp(1, MAX_PAIRS_PER_ENCOUNTER);
        self.swiss_rounds = self.swiss_rounds.clamp(1, 16);
        let max_games = max_simultaneous_games(self);
        self.concurrency = self.concurrency.clamp(1, max_games);
        self.hash_mb = self
            .hash_mb
            .clamp(SMALLEST_HASH_MB, most_hash_mb(self.concurrency));
        self.engine_threads = self.engine_threads.clamp(1, most_threads(self.concurrency));
        self.max_plies = self.max_plies.clamp(1, 400);
    }

    pub fn to_match_config(&self) -> MatchConfig {
        let mut setup = self.clone();
        setup.sanitize_for_gui();
        let clock = setup.time_control.match_clock();
        let read_timeout = clock.initial + clock.bonus + Duration::from_secs(90);
        let engine_memory_mb = (setup.hash_mb + MEMORY_BESIDE_TABLE_MB) as usize;
        let defaults = MatchConfig::default();
        let when_decided = |plies: usize| if setup.adjudicate { plies } else { usize::MAX };
        MatchConfig {
            resign_plies: when_decided(defaults.resign_plies),
            draw_plies: when_decided(defaults.draw_plies),
            pairs: setup.games_per_encounter as usize,
            concurrency: setup.concurrency.max(1) as usize,
            hash_mb: setup.hash_mb as usize,
            engine_threads: setup.engine_threads.max(1) as usize,
            max_engine_memory_mb: engine_memory_mb,
            max_match_memory_mb: 2 * engine_memory_mb * setup.concurrency.max(1) as usize,
            session_pairs: 1,
            max_plies: setup.max_plies as usize,
            early_stop: false,
            checkpoint_path: None,
            stop_flag: None,
            game_progress: None,
            nodes_per_move: 0,
            move_time: None,
            clock: Some(clock),
            max_depth: 128,
            read_timeout,
            ..defaults
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_requires_two_engines() {
        let mut setup = TournamentSetup::default();
        assert!(setup.validate().is_err());
        setup.selected_engine_paths = vec![PathBuf::from("a.exe"), PathBuf::from("b.exe")];
        assert!(setup.validate().is_ok());
        setup.concurrency = 0;
        assert!(setup.validate().is_err());
        setup.concurrency = 2;
        assert!(setup.validate().is_ok());
    }

    #[test]
    fn time_control_maps_into_match_clock() {
        let setup = TournamentSetup {
            selected_engine_paths: vec![PathBuf::from("a"), PathBuf::from("b")],
            time_control: TimeControlPreset::FivePlusThree,
            ..TournamentSetup::default()
        };
        let config = setup.to_match_config();
        let clock = config.clock.expect("clock TC");
        assert_eq!(clock.initial, Duration::from_secs(5 * 60));
        assert_eq!(clock.increment, Duration::from_secs(3));
        assert_eq!(clock.bonus_after_moves, 40);
        assert_eq!(clock.bonus, Duration::from_secs(5 * 60));
        assert!(config.move_time.is_none());
        assert_eq!(config.nodes_per_move, 0);
        assert_eq!(config.concurrency, 1);
        assert!(
            config.read_timeout >= Duration::from_secs(6 * 60),
            "handshake/search timeout must outlast NNUE and Lc0 weight load"
        );

        let three = TimeControlPreset::ThreePlusTwo.match_clock();
        assert_eq!(three.initial, Duration::from_secs(3 * 60));
        assert_eq!(three.increment, Duration::from_secs(2));
        assert_eq!(three.bonus, Duration::from_secs(3 * 60));
    }

    #[test]
    fn a_match_gets_the_settings_that_were_chosen() {
        let setup = TournamentSetup {
            selected_engine_paths: vec![PathBuf::from("a"), PathBuf::from("b")],
            hash_mb: 64,
            engine_threads: 1,
            concurrency: 1,
            ..TournamentSetup::default()
        };
        let config = setup.to_match_config();
        assert_eq!((config.hash_mb, config.engine_threads), (64, 1));
        let bounded = mujrim_benchmarker::strength::bounded_engine_hash_mb(
            config.hash_mb,
            config.max_engine_memory_mb,
        );
        assert_eq!(
            bounded, 64,
            "the memory limit must not make the table smaller"
        );
        assert!(2 * config.concurrency * config.max_engine_memory_mb <= config.max_match_memory_mb);
    }

    #[test]
    fn more_games_at_once_leave_less_for_each_engine() {
        assert_eq!(threads_for(32, 1), 30);
        assert_eq!(threads_for(32, 4), 7);
        assert_eq!(threads_for(2, 1), 1);
        assert_eq!(
            most_hash_mb(1),
            crate::app_core::engine::max_hash_mb() as u32
        );
        assert!(most_hash_mb(8) <= (most_hash_mb(1) / 8).max(SMALLEST_HASH_MB));
        let mut setup = TournamentSetup {
            hash_mb: u32::MAX,
            engine_threads: 9_000,
            concurrency: 4,
            games_per_encounter: 99,
            max_plies: 9_000,
            ..TournamentSetup::default()
        };
        setup.sanitize_for_gui();
        assert!(setup.concurrency >= 1);
        assert!(setup.concurrency <= detected_safe_games());
        assert_eq!(setup.engine_threads, most_threads(setup.concurrency));
        assert_eq!(setup.hash_mb, most_hash_mb(setup.concurrency));
        assert_eq!(setup.games_per_encounter, MAX_PAIRS_PER_ENCOUNTER);
        assert_eq!(setup.max_plies, 400);
    }

    #[test]
    fn simultaneous_games_cannot_exceed_event_size() {
        let setup = TournamentSetup {
            selected_engine_paths: vec![PathBuf::from("a"), PathBuf::from("b")],
            format: TournamentFormat::RoundRobin,
            games_per_encounter: 4,
            concurrency: 15,
            ..TournamentSetup::default()
        };
        let cap = 4.min(detected_safe_games());
        assert_eq!(max_simultaneous_games(&setup), cap);
        let mut clamped = setup;
        clamped.sanitize_for_gui();
        assert_eq!(clamped.concurrency, cap);
        assert!(clamped.concurrency <= 4);

        let eight = TournamentSetup {
            selected_engine_paths: vec![PathBuf::from("a"), PathBuf::from("b")],
            format: TournamentFormat::DoubleRoundRobin,
            games_per_encounter: 4,
            concurrency: 15,
            ..TournamentSetup::default()
        };
        assert_eq!(max_simultaneous_games(&eight), 8.min(detected_safe_games()));
    }

    #[test]
    fn match_config_scales_memory_with_concurrency() {
        let setup = TournamentSetup {
            selected_engine_paths: vec![PathBuf::from("a"), PathBuf::from("b")],
            concurrency: detected_safe_games().clamp(1, 2),
            ..TournamentSetup::default()
        };
        let config = setup.to_match_config();
        assert_eq!(
            config.max_match_memory_mb,
            2 * config.max_engine_memory_mb * config.concurrency
        );
        assert_eq!(config.engine_threads, 1);
        assert!(config.concurrency >= 1);
        assert!(config.concurrency <= detected_safe_games() as usize);
    }

    #[test]
    fn a_match_of_two_engines_may_use_several_boards() {
        let setup = TournamentSetup {
            selected_engine_paths: vec![PathBuf::from("a"), PathBuf::from("b")],
            games_per_encounter: 1,
            ..TournamentSetup::default()
        };
        assert_eq!(max_simultaneous_games(&setup), 1, "one pair has one board");
        let long = TournamentSetup {
            games_per_encounter: 50,
            ..setup
        };
        assert_eq!(
            max_simultaneous_games(&long),
            detected_safe_games().min(super::super::layout::LIVE_BOARD_SLOTS as u32)
        );
    }

    #[test]
    fn the_summary_counts_games_and_time() {
        let mut setup = TournamentSetup {
            selected_engine_paths: ["a", "b", "c", "d"].map(PathBuf::from).to_vec(),
            time_control: TimeControlPreset::OneMinute,
            ..TournamentSetup::default()
        };
        // 6 pairings of 2 games, each about 2 x (60 s + 60 x 1 s).
        assert_eq!(setup.summary(), "12 games, about 48 min");
        setup.format = TournamentFormat::Swiss;
        setup.swiss_rounds = 3;
        assert_eq!(setup.planned_games(), 12);
        setup.format = TournamentFormat::Knockout;
        assert_eq!(setup.planned_games(), 6);
        setup.selected_engine_paths.truncate(1);
        assert_eq!(setup.summary(), "Choose at least two engines.");
    }

    #[test]
    fn durations_read_naturally() {
        let text = |seconds| duration_text(Duration::from_secs(seconds));
        assert_eq!(
            [0, 45, 60, 1500, 3600, 4200].map(text),
            ["1 s", "45 s", "1 min", "25 min", "1 h", "1 h 10 min"].map(str::to_owned)
        );
    }

    #[test]
    fn saved_settings_bring_an_event_back_as_it_was() {
        let mut setup = TournamentSetup {
            site: "Desk".to_owned(),
            selected_engine_paths: ["a", "b", "c"].map(PathBuf::from).to_vec(),
            time_control: TimeControlPreset::TenSeconds,
            swiss_rounds: 7,
            games_per_encounter: 5,
            hash_mb: 64,
            varied_openings: false,
            adjudicate: false,
            ..TournamentSetup::default()
        };
        setup.sanitize_for_gui();
        let saved = SavedSetup::from(&setup);
        let text = saved.to_text().expect("text");
        let mut other = TournamentSetup::default();
        SavedSetup::parse(&text)
            .expect("settings")
            .apply(&mut other);
        assert_eq!(SavedSetup::from(&other), saved);
        assert_eq!(other.to_match_config().resign_plies, usize::MAX);

        // An empty record changes nothing but the choices it stands for.
        let mut kept = TournamentSetup {
            swiss_rounds: 6,
            ..TournamentSetup::default()
        };
        SavedSetup::parse("").expect("empty").apply(&mut kept);
        assert_eq!(kept.swiss_rounds, 6);
        assert!(kept.varied_openings && kept.adjudicate);
    }

    #[test]
    fn every_time_control_has_a_speed() {
        use Speed::*;
        let speeds = TimeControlPreset::ALL.map(TimeControlPreset::speed);
        assert_eq!(speeds, [Bullet, Bullet, Blitz, Blitz, Rapid]);
    }

    #[test]
    fn every_time_control_has_its_own_key() {
        for preset in TimeControlPreset::ALL {
            assert_eq!(TimeControlPreset::from_key(preset.key()), Some(preset));
            assert!(preset.typical_game() > preset.match_clock().initial);
        }
        assert_eq!(TimeControlPreset::from_key("blitz"), None);
    }
}
