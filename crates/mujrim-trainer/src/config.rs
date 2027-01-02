//! What the commands for training data can be told.

/// Configuration for self-play data generation.
#[derive(Debug, Clone)]
pub struct DatagenConfig {
    /// Number of games to play
    pub num_games: u64,
    /// Stop once this many new positions have been written (append-only).
    pub num_positions: Option<u64>,
    /// Search depth per move
    pub depth: i32,
    /// Number of threads for parallel games
    pub threads: usize,
    /// Output file path for training data
    pub output_path: String,
    /// Random opening moves before fixed-depth play begins
    pub random_plies: u32,
    /// Minimum game length to record (filters very short games)
    pub min_game_length: u32,
    /// Adjudicate draw if |eval| < this for N plies
    pub draw_adjudication_cp: i32,
    /// Number of consecutive plies for draw adjudication
    pub draw_adjudication_plies: u32,
    /// Adjudicate win if |eval| > this
    pub win_adjudication_cp: i32,
    /// Output encoding: `text`, `plain`, or `binpack`.
    pub format: String,
}

impl Default for DatagenConfig {
    fn default() -> Self {
        Self {
            num_games: 10_000,
            num_positions: None,
            depth: 8,
            threads: std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1),
            output_path: "data.bin".to_string(),
            random_plies: 8,
            min_game_length: 16,
            draw_adjudication_cp: 10,
            draw_adjudication_plies: 10,
            win_adjudication_cp: 1000,
            format: "text".to_string(),
        }
    }
}

/// Streaming UCI self-play (Stockfish or any `go nodes` engine).
#[derive(Debug, Clone)]
pub struct SelfplayConfig {
    pub engine_path: String,
    pub engine_args: Vec<String>,
    pub positions: u64,
    pub nodes: u64,
    pub workers: usize,
    pub output_path: String,
    pub random_plies_min: u32,
    pub random_plies_max: u32,
    pub min_game_length: u32,
    pub win_adjudication_cp: i32,
    pub win_adjudication_plies: u32,
    pub draw_adjudication_cp: i32,
    pub draw_adjudication_plies: u32,
    pub max_ply: u32,
    pub hash_mb: u32,
    pub threads_per_engine: u32,
    pub seed: Option<u64>,
}

impl Default for SelfplayConfig {
    fn default() -> Self {
        Self {
            engine_path: String::new(),
            engine_args: Vec::new(),
            positions: 2_000_000,
            nodes: 8_000,
            workers: default_selfplay_workers(),
            output_path: "gendata/phase1.txt".to_string(),
            random_plies_min: 8,
            random_plies_max: 12,
            min_game_length: 16,
            win_adjudication_cp: 1_500,
            win_adjudication_plies: 4,
            draw_adjudication_cp: 15,
            draw_adjudication_plies: 12,
            max_ply: 512,
            hash_mb: 16,
            threads_per_engine: 1,
            seed: None,
        }
    }
}

/// Score the startpos opening tree with a UCI engine.
#[derive(Debug, Clone)]
pub struct LabelConfig {
    pub engine_path: String,
    pub engine_args: Vec<String>,
    pub nodes: u64,
    pub output_path: String,
    pub plies: u32,
    pub hash_mb: u32,
    pub threads_per_engine: u32,
    /// `startpos` opening tree or `tactics` material/mate suite.
    pub suite: String,
}

impl Default for LabelConfig {
    fn default() -> Self {
        Self {
            engine_path: String::new(),
            engine_args: Vec::new(),
            nodes: 12_000,
            output_path: "gendata/startpos-suite.txt".to_string(),
            plies: 2,
            hash_mb: 16,
            threads_per_engine: 1,
            suite: "startpos".to_string(),
        }
    }
}

pub fn default_selfplay_workers() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().div_ceil(2).clamp(1, 8))
        .unwrap_or(1)
}
