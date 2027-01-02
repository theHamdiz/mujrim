//! Engine player configuration. Search always goes through a dedicated binary.

use std::path::PathBuf;
use std::sync::LazyLock;

use mujrim_protocols::SearchInfo;
use mujrim_protocols::catalog::{DiscoveredEngine, RuntimeCompatibility, preferred_bundled_engine};

use super::personality::Personality;
use super::uci_process::{self, ExternalEngineProtocol};

/// The largest table an engine may get: a quarter of the memory of this computer, in the powers
/// of two that engines use.
pub fn max_hash_mb() -> i32 {
    static MOST: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *MOST.get_or_init(|| max_hash_for(mujrim_gpu::total_memory_mb()))
}

fn max_hash_for(memory_mb: u64) -> i32 {
    if memory_mb == 0 {
        return 512;
    }
    let quarter = (memory_mb / 4).clamp(16, 1 << 20);
    1 << quarter.ilog2()
}

/// The depth limit after or before `now`. Single steps matter among small depths only.
pub const fn next_depth(now: i32, up: bool) -> i32 {
    match (up, now) {
        (true, 30..) => NO_DEPTH_LIMIT,
        (true, 20..) => now + 5,
        (true, _) => now + 1,
        (false, 31..) => 30,
        (false, 21..) => now - 5,
        (false, _) => now - 1,
    }
}

/// The threads this computer offers. Linux answers that from a handful of files.
pub fn cores() -> usize {
    static CORES: LazyLock<usize> =
        LazyLock::new(|| std::thread::available_parallelism().map_or(1, std::num::NonZero::get));
    *CORES
}

pub fn max_threads() -> i32 {
    i32::try_from(cores()).unwrap_or(i32::MAX)
}

/// What the engines of games and of the analysis may use.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct EngineConfig {
    pub hash_mb: i32,
    pub threads: i32,
    pub max_depth: i32,
    pub time_per_move: i32,
    pub ponder: bool,
    pub use_book: bool,
    pub eval_file: Option<String>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            hash_mb: 64,
            threads: 1,
            max_depth: 64,
            time_per_move: 3,
            ponder: false,
            use_book: true,
            eval_file: None,
        }
    }
}

/// From this depth on there is no limit.
pub const NO_DEPTH_LIMIT: i32 = 64;

impl EngineConfig {
    /// Settings that this computer can give, whatever the file says.
    pub fn within_limits(mut self) -> Self {
        self.hash_mb = self.hash_mb.clamp(1, max_hash_mb());
        self.threads = self.threads.clamp(1, max_threads());
        self.max_depth = self.max_depth.clamp(1, NO_DEPTH_LIMIT);
        self.time_per_move = super::hub::clamp_cfg_time(self.time_per_move);
        self
    }

    /// The depth as an engine is asked for it, where zero stands for no limit.
    pub fn depth_limit(&self) -> i32 {
        if self.max_depth >= NO_DEPTH_LIMIT {
            0
        } else {
            self.max_depth.max(1)
        }
    }

    /// The engine of a player, set up for a game.
    pub fn setup_for(
        &self,
        player: &PlayerConfig,
        side: types::Color,
    ) -> Result<uci_process::EngineSetup, String> {
        let (path, protocol) = resolve_engine_launch(player)?;
        let limited = self.clone().within_limits();
        Ok(uci_process::EngineSetup {
            path,
            protocol,
            hash_mb: limited.hash_mb as usize,
            threads: limited.threads as usize,
            own_book: self.use_book,
            eval_file: self.eval_file.clone(),
            personality: player.personality(),
            side: Some(side),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMode {
    HumanVsHuman,
    HumanVsEngine,
    EngineVsEngine,
}

impl std::fmt::Display for GameMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HumanVsHuman => write!(f, "Two people"),
            Self::HumanVsEngine => write!(f, "You and an engine"),
            Self::EngineVsEngine => write!(f, "Two engines"),
        }
    }
}

impl GameMode {
    pub const ALL: [Self; 3] = [
        Self::HumanVsHuman,
        Self::HumanVsEngine,
        Self::EngineVsEngine,
    ];

    /// The mode of a game between these two.
    pub fn of(white: &PlayerConfig, black: &PlayerConfig) -> Self {
        match [white, black].map(|player| *player == PlayerConfig::Human) {
            [true, true] => Self::HumanVsHuman,
            [false, false] => Self::EngineVsEngine,
            _ => Self::HumanVsEngine,
        }
    }

    pub fn encode(self) -> &'static str {
        match self {
            Self::HumanVsHuman => "human_vs_human",
            Self::HumanVsEngine => "human_vs_engine",
            Self::EngineVsEngine => "engine_vs_engine",
        }
    }

    pub fn decode(value: &str) -> Self {
        match value {
            "human_vs_human" => Self::HumanVsHuman,
            "engine_vs_engine" => Self::EngineVsEngine,
            _ => Self::HumanVsEngine,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerConfig {
    Human,
    /// Somebody elsewhere. Their moves arrive from outside.
    Remote,
    BuiltIn {
        depth: i32,
    },
    External {
        path: String,
        protocol: ExternalEngineProtocol,
        personality: Personality,
    },
}

impl PlayerConfig {
    /// An engine that plays in its own way.
    pub fn engine(path: impl Into<String>, protocol: ExternalEngineProtocol) -> Self {
        Self::External {
            path: path.into(),
            protocol,
            personality: Personality::default(),
        }
    }

    /// The personality, if this is an engine that has more than one.
    pub fn personality(&self) -> Option<Personality> {
        match self {
            Self::External {
                path, personality, ..
            } if Personality::is_known_to(path) => Some(*personality),
            _ => None,
        }
    }

    pub fn encode(&self) -> String {
        match self {
            Self::Human => "human".to_owned(),
            Self::Remote => "remote".to_owned(),
            Self::BuiltIn { depth } => format!("builtin:{depth}"),
            Self::External {
                path,
                protocol,
                personality: Personality::Ateed,
            } => format!("{}:{path}", protocol.key()),
            Self::External {
                path,
                protocol,
                personality,
            } => format!("{}+{}:{path}", protocol.key(), personality.name()),
        }
    }

    pub fn decode(value: &str) -> Self {
        if value == "human" || value.is_empty() {
            return Self::Human;
        }
        if let Some(depth) = value.strip_prefix("builtin:") {
            return Self::BuiltIn {
                depth: depth.parse().unwrap_or(16),
            };
        }
        let Some((kind, path)) = value.split_once(':') else {
            return Self::Human;
        };
        let (kind, personality) = kind.split_once('+').unwrap_or((kind, ""));
        let protocol = match kind {
            "uci" => ExternalEngineProtocol::Uci,
            "xboard" => ExternalEngineProtocol::Xboard,
            _ => return Self::Human,
        };
        Self::External {
            path: path.to_owned(),
            protocol,
            personality: Personality::parse(personality).unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundledEngineChoice {
    pub index: usize,
    pub label: String,
}

impl std::fmt::Display for BundledEngineChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

pub fn bundled_engine_label(engine: &DiscoveredEngine) -> String {
    let execution = match engine.compatibility {
        RuntimeCompatibility::Native => "native",
        RuntimeCompatibility::Emulated => "x64 emulation",
    };
    format!("{} ({execution})", engine.display_name)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickTournamentEngine {
    pub name: String,
    pub path: PathBuf,
    pub search_limits: mujrim_protocols::catalog::SearchLimitSupport,
}

/// Live UCI/search telemetry pushed into the UI without rebuilding views.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TelemetrySnapshot {
    pub depth: i32,
    pub seldepth: i32,
    pub score_cp: i32,
    pub nodes: u64,
    pub nps: u64,
    pub time_ms: u64,
    pub hashfull: u16,
    pub tablebase_hits: u64,
    pub current_move: Option<String>,
    pub pv: Vec<String>,
    pub best_move: String,
    pub ponder_move: Option<String>,
    pub label: String,
    pub multipv_lines: Vec<(u32, i32, Vec<String>)>,
}

impl TelemetrySnapshot {
    pub fn from_search_info(info: &SearchInfo, prefix: &str) -> Self {
        let mut snap = Self {
            depth: info.depth,
            seldepth: info.seldepth,
            score_cp: info.score,
            nodes: info.nodes,
            nps: info.nps,
            time_ms: info.time_ms,
            hashfull: info.hashfull,
            tablebase_hits: info.tablebase_hits,
            current_move: info.current_move.clone(),
            pv: info.pv.clone(),
            best_move: info.best_move.clone(),
            ponder_move: info.ponder_move.clone(),
            label: String::new(),
            multipv_lines: info
                .multipv_lines
                .iter()
                .map(|line| (line.multipv, line.score, line.pv.clone()))
                .collect(),
        };
        snap.label = snap.format_label(prefix);
        snap
    }

    pub fn from_label(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            ..Self::default()
        }
    }

    pub fn format_label(&self, prefix: &str) -> String {
        let ponder = self
            .ponder_move
            .as_deref()
            .map_or_else(String::new, |mv| format!(" | ponder {mv}"));
        let current = self
            .current_move
            .as_deref()
            .map_or_else(String::new, |mv| format!(" | current {mv}"));
        let pv = if self.pv.is_empty() {
            String::new()
        } else {
            format!(" | pv {}", self.pv.join(" "))
        };
        let head = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix} ")
        };
        format!(
            "{head}depth {}/{} | score {} cp | {} nodes | {} nps | {} ms | hashfull {}/1000 | tbhits {}{ponder}{current}{pv}",
            self.depth,
            self.seldepth,
            self.score_cp,
            self.nodes,
            self.nps,
            self.time_ms,
            self.hashfull,
            self.tablebase_hits,
        )
    }
}

/// What to do when no Mujrim engine is installed.
pub const ENGINE_MISSING: &str =
    "No Mujrim engine was found. Put one into the engines/mujrim folder beside the app.";

/// Dedicated Mujrim binary from `engines/mujrim/`, the default of the catalog first.
pub fn discover_default_engine() -> Option<PathBuf> {
    let engines = mujrim_protocols::catalog::discover_bundled_engines_from_environment().ok()?;
    preferred_bundled_engine(&engines).map(|engine| engine.path.clone())
}

pub fn resolve_engine_launch(
    player: &PlayerConfig,
) -> Result<(String, ExternalEngineProtocol), String> {
    match player {
        PlayerConfig::Human | PlayerConfig::Remote => {
            Err("No engine selected for this side.".to_owned())
        }
        PlayerConfig::External { path, protocol, .. } => Ok((path.clone(), *protocol)),
        PlayerConfig::BuiltIn { .. } => discover_default_engine()
            .map(|path| {
                (
                    path.to_string_lossy().into_owned(),
                    ExternalEngineProtocol::Uci,
                )
            })
            .ok_or_else(|| ENGINE_MISSING.to_owned()),
    }
}

/// Cancel an in-flight GUI engine search (dedicated binary via UCI/XBoard).
pub fn stop_builtin_search() {
    uci_process::cancel_all_pondering();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_of_the_depth_limit_can_be_taken_back() {
        let mut seen = vec![1];
        while let Some(&last) = seen.last()
            && last != NO_DEPTH_LIMIT
        {
            seen.push(next_depth(last, true));
        }
        assert!(seen.len() < 30, "{seen:?}");
        for pair in seen.windows(2) {
            assert_eq!(next_depth(pair[1], false), pair[0]);
        }
    }

    #[test]
    fn player_and_mode_encode_round_trip() {
        assert_eq!(
            PlayerConfig::decode(&PlayerConfig::Human.encode()),
            PlayerConfig::Human
        );
        assert_eq!(
            PlayerConfig::decode(&PlayerConfig::BuiltIn { depth: 18 }.encode()),
            PlayerConfig::BuiltIn { depth: 18 }
        );
        let external = PlayerConfig::engine("/opt/lc0", ExternalEngineProtocol::Xboard);
        assert_eq!(external.encode(), "xboard:/opt/lc0");
        assert_eq!(PlayerConfig::decode(&external.encode()), external);
        let falcon = PlayerConfig::External {
            path: "C:/engines/mujrim-ateed.exe".to_owned(),
            protocol: ExternalEngineProtocol::Uci,
            personality: Personality::Shaheen,
        };
        assert_eq!(PlayerConfig::decode(&falcon.encode()), falcon);
        assert_eq!(falcon.personality(), Some(Personality::Shaheen));
        assert_eq!(external.personality(), None);
        assert_eq!(
            GameMode::decode(GameMode::EngineVsEngine.encode()),
            GameMode::EngineVsEngine
        );
    }

    #[test]
    fn test_engine_config_defaults_to_embedded_eval() {
        let cfg = EngineConfig::default();
        assert!(cfg.eval_file.is_none());
    }

    #[test]
    fn a_table_gets_at_most_a_quarter_of_the_memory() {
        assert_eq!(max_hash_for(0), 512);
        assert_eq!(max_hash_for(4_000), 512);
        assert_eq!(max_hash_for(16_000), 2_048);
        assert_eq!(max_hash_for(93_000), 16_384);
    }

    #[test]
    fn settings_of_another_computer_are_cut_to_this_one() {
        let wild = EngineConfig {
            hash_mb: i32::MAX,
            threads: -3,
            max_depth: 500,
            ..EngineConfig::default()
        };
        let limited = wild.within_limits();
        assert_eq!(limited.hash_mb, max_hash_mb());
        assert_eq!(limited.threads, 1);
        assert_eq!(limited.depth_limit(), 0);
        let shallow = EngineConfig {
            max_depth: 9,
            ..limited
        };
        assert_eq!(shallow.depth_limit(), 9);
    }

    #[test]
    fn a_game_uses_the_settings_as_they_are() {
        let cfg = EngineConfig {
            hash_mb: 128,
            threads: 1,
            use_book: false,
            eval_file: Some("/nets/own.nnue".to_owned()),
            ..EngineConfig::default()
        };
        let player = PlayerConfig::engine("/engines/any", ExternalEngineProtocol::Uci);
        let setup = cfg
            .setup_for(&player, types::Color::Black)
            .expect("an engine");
        assert_eq!((setup.hash_mb, setup.threads), (128, 1));
        assert!(!setup.own_book);
        assert_eq!(setup.eval_file, cfg.eval_file);
        assert_eq!(setup.side, Some(types::Color::Black));
        assert!(
            cfg.setup_for(&PlayerConfig::Human, types::Color::White)
                .is_err()
        );
    }

    #[test]
    fn telemetry_reducer_copies_search_info() {
        let info = SearchInfo {
            depth: 12,
            seldepth: 18,
            score: 34,
            nodes: 1000,
            nps: 50_000,
            time_ms: 20,
            hashfull: 120,
            best_move: "e2e4".into(),
            pv: vec!["e2e4".into(), "e7e5".into()],
            ..SearchInfo::default()
        };
        let snap = TelemetrySnapshot::from_search_info(&info, "UCI");
        assert_eq!(snap.depth, 12);
        assert!(snap.label.contains("UCI"));
        assert!(snap.label.contains("e2e4"));
        assert_eq!(snap.best_move, "e2e4");
    }

    #[test]
    fn the_label_of_an_engine_says_when_it_is_emulated() {
        let engine = DiscoveredEngine {
            id: "obsidian",
            display_name: "Obsidian",
            path: PathBuf::from(r"C:\Mujrim\engines\obsidian.exe"),
            target_directory: "windows-x86_64-avx2".to_owned(),
            compatibility: RuntimeCompatibility::Emulated,
            search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
        };
        assert_eq!(bundled_engine_label(&engine), "Obsidian (x64 emulation)");
    }

    #[test]
    fn a_game_starts_with_v60_when_it_is_installed() {
        let stockfish = DiscoveredEngine {
            id: "mujrim-sf",
            display_name: "Mujrim SF",
            path: PathBuf::from("/opt/mujrim/engines/mujrim/mujrim-sf"),
            target_directory: "engines/mujrim".to_owned(),
            compatibility: RuntimeCompatibility::Native,
            search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
        };
        let v60 = DiscoveredEngine {
            id: "mujrim-v60",
            display_name: "Mujrim v60",
            path: PathBuf::from("/opt/mujrim/engines/mujrim/mujrim-v60"),
            target_directory: "engines/mujrim".to_owned(),
            compatibility: RuntimeCompatibility::Native,
            search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
        };
        let engines = [stockfish, v60];
        let chosen = preferred_bundled_engine(&engines).expect("an engine");
        assert_eq!(chosen.id, "mujrim-v60");
    }
}
