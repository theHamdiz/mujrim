//! Self-play data generation for NNUE training.
//!
//! Our engine for the Reckless network plays itself from random openings. Every
//! quiet position is recorded with the score of its search and the result of the
//! game.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Sidecar fsync cadence. Per-game commits serialized 32 workers on disk.
pub const DATAGEN_CHECKPOINT_INTERVAL: Duration = Duration::from_secs(2);

/// A search needs this much for its deepest lines.
const STACK: usize = 32 << 20;
/// Memory of each player for positions it has seen.
const HASH_MB: usize = 8;
/// Longer games count as draws.
const MOST_PLIES: u32 = 500;
/// Level scores before this ply say little about the result.
const LEVEL_FROM_PLY: u32 = 80;

use rayon::prelude::*;

use updater::progress::{DatagenBatch, HIST_BUCKETS, JobProgress};

use crate::config::DatagenConfig;
use position::{Color, Move, Position, STARTPOS};
use rand::RngExt;
use reckless::{MATE_SCORE, Thinker, Until};

/// A single training position recorded during self-play.
#[derive(Debug, Clone, PartialEq)]
pub struct TrainingPosition {
    /// Board position in FEN
    pub fen: String,
    /// Search evaluation in centipawns (from side-to-move perspective)
    pub score: i32,
    /// Game outcome: 1.0 = white win, 0.5 = draw, 0.0 = black win
    pub wdl: f32,
}

/// Result of a self-play game.
#[derive(Debug, Clone)]
pub struct GameResult {
    /// All positions recorded during the game
    pub positions: Vec<TrainingPosition>,
    /// Game outcome from white's perspective
    pub outcome: f32,
    /// Number of plies played
    pub plies: u32,
}

pub const SCORE_HIST_MIN: i32 = -800;
pub const SCORE_HIST_MAX: i32 = 800;

/// Map a centipawn score onto a fixed 16-bucket histogram.
pub fn score_histogram_bucket(score: i32) -> usize {
    let width = (SCORE_HIST_MAX - SCORE_HIST_MIN) / HIST_BUCKETS as i32;
    let clamped = score.clamp(SCORE_HIST_MIN, SCORE_HIST_MAX);
    let bucket = ((clamped - SCORE_HIST_MIN) / width) as usize;
    bucket.min(HIST_BUCKETS - 1)
}

/// White / draw / black slot from a WDL outcome in `[0, 1]`.
pub fn wdl_slot(outcome: f32) -> usize {
    if outcome >= 0.75 {
        0
    } else if outcome <= 0.25 {
        2
    } else {
        1
    }
}

#[derive(Debug)]
struct DatagenStats {
    white: AtomicU64,
    draw: AtomicU64,
    black: AtomicU64,
    pass: AtomicU64,
    drop: AtomicU64,
    bytes: AtomicU64,
    hist: [AtomicU32; HIST_BUCKETS],
}

impl DatagenStats {
    fn new() -> Self {
        Self {
            white: AtomicU64::new(0),
            draw: AtomicU64::new(0),
            black: AtomicU64::new(0),
            pass: AtomicU64::new(0),
            drop: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            hist: [const { AtomicU32::new(0) }; HIST_BUCKETS],
        }
    }

    fn record(&self, game: Option<&GameResult>, dropped: u64, written_bytes: u64) {
        self.drop.fetch_add(dropped, Ordering::Relaxed);
        self.bytes.fetch_add(written_bytes, Ordering::Relaxed);
        let Some(game) = game else {
            self.drop.fetch_add(1, Ordering::Relaxed);
            return;
        };
        self.pass
            .fetch_add(game.positions.len() as u64, Ordering::Relaxed);
        match wdl_slot(game.outcome) {
            0 => {
                self.white.fetch_add(1, Ordering::Relaxed);
            }
            1 => {
                self.draw.fetch_add(1, Ordering::Relaxed);
            }
            _ => {
                self.black.fetch_add(1, Ordering::Relaxed);
            }
        }
        for pos in &game.positions {
            self.hist[score_histogram_bucket(pos.score)].fetch_add(1, Ordering::Relaxed);
        }
    }

    fn snapshot_hist(&self) -> [u32; HIST_BUCKETS] {
        let mut hist = [0u32; HIST_BUCKETS];
        for (slot, bucket) in hist.iter_mut().zip(self.hist.iter()) {
            *slot = bucket.load(Ordering::Relaxed);
        }
        hist
    }

    fn batch(
        &self,
        game: u64,
        games: u64,
        positions: u64,
        nps: u64,
        throughput: f32,
        position_target: Option<u64>,
    ) -> JobProgress {
        JobProgress::datagen_batch(DatagenBatch {
            game,
            games,
            positions,
            nps,
            throughput,
            white: self.white.load(Ordering::Relaxed),
            draw: self.draw.load(Ordering::Relaxed),
            black: self.black.load(Ordering::Relaxed),
            pass: self.pass.load(Ordering::Relaxed),
            drop: self.drop.load(Ordering::Relaxed),
            bytes: self.bytes.load(Ordering::Relaxed),
            hist: self.snapshot_hist(),
        })
        .with_position_target(position_target)
    }
}

fn position_line_bytes(pos: &TrainingPosition) -> u64 {
    (pos.fen.len() + 1 + pos.score.to_string().len() + 1 + 3 + 1) as u64
}

/// Generate training data via self-play.
///
/// Returns the total number of positions generated.
pub fn generate_data(config: &DatagenConfig) -> io::Result<u64> {
    let mut config = config.clone();
    config.output_path = crate::dataset::relocate_datagen_output(&config.output_path);
    let config = &config;
    let start = Instant::now();
    let total_positions = AtomicU64::new(0);
    let games_completed = AtomicU64::new(0);
    let stopped = AtomicBool::new(false);

    println!("Mujrim Datagen v2.0");
    println!("  Games:   {}", config.num_games);
    if let Some(positions) = config.num_positions {
        println!("  Target:  {positions} positions");
    }
    println!("  Depth:   {}", config.depth);
    println!("  Threads: {}", config.threads);
    println!("  Output:  {}", config.output_path);
    println!();

    // Detect GPU backend for info
    let info = gpu::system_info();
    println!("{info}");
    println!();
    let _ = std::io::stdout().flush();

    let format = crate::formats::DatasetFormat::parse(&config.format)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let stream_text = format == crate::formats::DatasetFormat::MujrimText
        && !config.output_path.ends_with(".gz")
        && !config.output_path.ends_with(".zst");
    let sink = Mutex::new(if stream_text {
        DatagenSink::Stream(BufWriter::new(open_datagen_output(&config.output_path)?))
    } else {
        DatagenSink::Buffer(Vec::new())
    });
    let completed = crate::job::resume_datagen(config);
    let resumed_positions = crate::job::resume_datagen_positions(config);
    games_completed.store(completed, Ordering::Relaxed);
    total_positions.store(resumed_positions, Ordering::Relaxed);
    crate::job::datagen_checkpoint(config, completed, resumed_positions)
        .save()
        .map_err(io::Error::other)?;
    let stats = DatagenStats::new();
    let last_emit = Mutex::new(None);
    let last_checkpoint = Mutex::new(None);
    let job = Mutex::new(());
    // Fails here with one clear message when the network is missing.
    Thinker::new(1).map_err(io::Error::other)?;
    let index_root = mujrim_study::ateed_index::writable_nnue_directory();
    let index_path = mujrim_study::ateed_index::index_path(&index_root);
    let index = Mutex::new(mujrim_study::ateed_index::PositionIndex::load(&index_path));
    let error = Mutex::new(None);
    let games_started = AtomicU64::new(completed);
    let threads = config.threads.max(1);
    let runtime = DatagenRuntime {
        config,
        sink: &sink,
        index: &index,
        index_path: index_path.as_path(),
        stats: &stats,
        total_positions: &total_positions,
        games_completed: &games_completed,
        start,
        last_emit: &last_emit,
        last_checkpoint: &last_checkpoint,
        job: &job,
    };

    emit_datagen_progress(&runtime, true);

    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .stack_size(STACK)
        .build()
        .map_err(io::Error::other)?
        .install(|| {
            (0..threads).into_par_iter().for_each(|_| {
                let mut thinker = match Thinker::new(HASH_MB) {
                    Ok(thinker) => thinker,
                    Err(message) => {
                        stopped.store(true, Ordering::Relaxed);
                        *error.lock().unwrap_or_else(|poison| poison.into_inner()) =
                            Some(io::Error::other(message));
                        return;
                    }
                };
                loop {
                    if stopped.load(Ordering::Relaxed)
                        || datagen_batch_complete(
                            total_positions.load(Ordering::Relaxed),
                            games_completed.load(Ordering::Relaxed),
                            config,
                        )
                    {
                        stopped.store(true, Ordering::Relaxed);
                        break;
                    }
                    let ticket = games_started.fetch_add(1, Ordering::Relaxed);
                    if ticket >= config.num_games {
                        break;
                    }
                    let (mut result, dropped) =
                        play_one_game(config, &stopped, |position, keys| {
                            if keys.is_empty() {
                                thinker.new_game();
                            }
                            let depth = config.depth.unsigned_abs();
                            thinker.choose(position, keys, Until::Depth(depth))
                        });
                    if let Err(write_error) =
                        persist_datagen_game(&runtime, result.as_mut(), dropped)
                    {
                        stopped.store(true, Ordering::Relaxed);
                        *error.lock().unwrap_or_else(|poison| poison.into_inner()) =
                            Some(write_error);
                        break;
                    }
                    emit_datagen_progress(&runtime, false);
                }
            });
        });

    if let Some(error) = error
        .into_inner()
        .unwrap_or_else(|poison| poison.into_inner())
    {
        return Err(error);
    }

    if let Ok(mut index) = index.lock() {
        let _ = index.append_dirty(&index_path);
    }
    write_datagen_checkpoint(&runtime, true)?;
    emit_datagen_progress(&runtime, true);

    match sink
        .into_inner()
        .unwrap_or_else(|poison| poison.into_inner())
    {
        DatagenSink::Stream(mut writer) => writer.flush()?,
        DatagenSink::Buffer(buffered) => crate::formats::write_positions(
            std::path::Path::new(&config.output_path),
            &buffered,
            format,
        )
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
    }

    let total = total_positions.load(Ordering::Relaxed);
    let elapsed = start.elapsed();
    println!();
    println!(
        "Datagen complete: {total} positions in {:.1}s",
        elapsed.as_secs_f64()
    );
    println!("Output: {}", config.output_path);
    crate::job::JobCheckpoint::clear(std::path::Path::new(&config.output_path));

    Ok(total)
}

/// True when this batch has enough new positions or has hit the game cap.
pub fn datagen_batch_complete(positions: u64, games: u64, config: &DatagenConfig) -> bool {
    games >= config.num_games
        || config
            .num_positions
            .is_some_and(|target| positions >= target)
}

/// Append-only dataset writer so interrupted datagen can resume.
pub fn open_datagen_output(path: &str) -> io::Result<File> {
    if let Some(parent) = Path::new(path).parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    OpenOptions::new().create(true).append(true).open(path)
}

enum DatagenSink {
    Stream(BufWriter<File>),
    Buffer(Vec<TrainingPosition>),
}

struct DatagenRuntime<'a> {
    config: &'a DatagenConfig,
    sink: &'a Mutex<DatagenSink>,
    index: &'a Mutex<mujrim_study::ateed_index::PositionIndex>,
    index_path: &'a std::path::Path,
    stats: &'a DatagenStats,
    total_positions: &'a AtomicU64,
    games_completed: &'a AtomicU64,
    start: Instant,
    last_emit: &'a Mutex<Option<Instant>>,
    last_checkpoint: &'a Mutex<Option<Instant>>,
    job: &'a Mutex<()>,
}

fn persist_datagen_game(
    runtime: &DatagenRuntime<'_>,
    mut result: Option<&mut GameResult>,
    dropped: u64,
) -> io::Result<()> {
    let mut written = 0u64;
    if let Some(game) = result.as_mut() {
        if let Ok(mut index) = runtime.index.lock() {
            game.positions.retain(|pos| index.insert_fen(&pos.fen));
            index
                .append_dirty(runtime.index_path)
                .map_err(io::Error::other)?;
        }
        let mut sink = runtime
            .sink
            .lock()
            .map_err(|_| io::Error::other("datagen sink lock poisoned"))?;
        match &mut *sink {
            DatagenSink::Stream(writer) => {
                for pos in &game.positions {
                    writeln!(writer, "{}|{}|{:.1}", pos.fen, pos.score, pos.wdl)?;
                    written += position_line_bytes(pos);
                }
                writer.flush()?;
            }
            DatagenSink::Buffer(buffered) => {
                for pos in &game.positions {
                    written += position_line_bytes(pos);
                }
                buffered.extend(game.positions.iter().cloned());
            }
        }
        runtime
            .total_positions
            .fetch_add(game.positions.len() as u64, Ordering::Relaxed);
    }
    runtime.stats.record(result.as_deref(), dropped, written);
    runtime.games_completed.fetch_add(1, Ordering::Relaxed);
    write_datagen_checkpoint(runtime, false)
}

fn write_datagen_checkpoint(runtime: &DatagenRuntime<'_>, force: bool) -> io::Result<()> {
    let mut last = runtime
        .last_checkpoint
        .lock()
        .map_err(|_| io::Error::other("datagen checkpoint lock poisoned"))?;
    let now = Instant::now();
    if !force && last.is_some_and(|prev| now.duration_since(prev) < DATAGEN_CHECKPOINT_INTERVAL) {
        return Ok(());
    }
    *last = Some(now);
    drop(last);
    let _guard = runtime
        .job
        .lock()
        .map_err(|_| io::Error::other("datagen job lock poisoned"))?;
    crate::job::datagen_checkpoint(
        runtime.config,
        runtime.games_completed.load(Ordering::Relaxed),
        runtime.total_positions.load(Ordering::Relaxed),
    )
    .save()
    .map_err(io::Error::other)
}

fn emit_datagen_progress(runtime: &DatagenRuntime<'_>, force: bool) {
    let completed = runtime.games_completed.load(Ordering::Relaxed);
    let positions = runtime.total_positions.load(Ordering::Relaxed);
    let now = Instant::now();
    let mut last = runtime
        .last_emit
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if !force && !updater::progress::should_report_live(completed, *last, now) {
        return;
    }
    *last = Some(now);
    drop(last);
    let elapsed = runtime.start.elapsed().as_secs_f64().max(0.001);
    let nps = (positions as f64 / elapsed) as u64;
    let throughput =
        runtime.stats.bytes.load(Ordering::Relaxed) as f32 / elapsed as f32 / 1_048_576.0;
    updater::progress::emit_progress(&runtime.stats.batch(
        completed,
        runtime.config.num_games,
        positions,
        nps,
        throughput,
        runtime.config.num_positions,
    ));
    println!(
        "  [{completed}/{}] {positions} positions, {nps} pos/sec",
        runtime.config.num_games
    );
}

/// Plays one game with the moves and scores that `choose` finds for a position
/// and the keys of the positions before it. Also returns how many positions were
/// left out because tactics decide them.
fn play_one_game(
    config: &DatagenConfig,
    stopped: &AtomicBool,
    mut choose: impl FnMut(&Position, &[u64]) -> (Move, i32),
) -> (Option<GameResult>, u64) {
    let Some(mut position) = random_opening(config.random_plies) else {
        return (None, 0);
    };
    let mut keys = Vec::new();
    let mut positions = Vec::new();
    let (mut dropped, mut level) = (0, 0);
    let mut plies = config.random_plies;
    let outcome = loop {
        if stopped.load(Ordering::Relaxed) {
            return (None, dropped);
        }
        let white = position.side() == Color::White;
        if position.legal_moves().is_empty() {
            break match (position.in_check(), white) {
                (false, _) => 0.5,
                (true, true) => 0.0,
                (true, false) => 1.0,
            };
        }
        if is_draw(&position, &keys) || plies >= MOST_PLIES {
            break 0.5;
        }
        let (mv, score) = choose(&position, &keys);
        if score.abs() >= config.win_adjudication_cp.min(MATE_SCORE) {
            break if (score > 0) == white { 1.0 } else { 0.0 };
        }
        let is_level = plies >= LEVEL_FROM_PLY && score.abs() < config.draw_adjudication_cp;
        level = if is_level { level + 1 } else { 0 };
        if level >= config.draw_adjudication_plies.max(1) {
            break 0.5;
        }
        // A static evaluation cannot learn what the next capture will change.
        if position.in_check() || mv.is_noisy() {
            dropped += 1;
        } else {
            positions.push(TrainingPosition {
                fen: position.to_fen(),
                score,
                wdl: 0.5,
            });
        }
        keys.push(position.key());
        position = position.play(mv, &mut ());
        plies += 1;
    };
    if plies < config.min_game_length {
        return (None, dropped);
    }
    for position in &mut positions {
        position.wdl = outcome;
    }
    let game = GameResult {
        positions,
        outcome,
        plies,
    };
    (Some(game), dropped)
}

/// A position after random moves, unless they ended the game.
fn random_opening(plies: u32) -> Option<Position> {
    let mut random = rand::rng();
    let mut position = Position::from_fen(STARTPOS).ok()?;
    for _ in 0..plies {
        let moves = position.legal_moves();
        if moves.is_empty() {
            return None;
        }
        position = position.play(moves[random.random_range(0..moves.len())], &mut ());
    }
    Some(position)
}

fn is_draw(position: &Position, keys: &[u64]) -> bool {
    let repeated = keys.iter().filter(|&&key| key == position.key()).count() >= 2;
    repeated || position.halfmoves() >= 100 || position.is_dead_draw()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(
        config: &DatagenConfig,
        choose: impl FnMut(&Position, &[u64]) -> (Move, i32),
    ) -> (Option<GameResult>, u64) {
        play_one_game(config, &AtomicBool::new(false), choose)
    }

    #[test]
    fn games_follow_the_chosen_moves() {
        let config = DatagenConfig {
            random_plies: 0,
            min_game_length: 1,
            ..Default::default()
        };
        // Scholar's mate, with scores for the side to move.
        let line = [
            ("e2e4", 30),
            ("e7e5", -30),
            ("d1h5", 10),
            ("b8c6", 5),
            ("f1c4", 20),
            ("g8f6", 0),
            ("h5f7", 900),
        ];
        let (game, dropped) = play(&config, |position, keys| {
            let (name, score) = line[keys.len()];
            (position.parse_move(name).unwrap(), score)
        });
        let game = game.unwrap();
        assert_eq!((game.outcome, game.plies, dropped), (1.0, 7, 1));
        // The capture that mates is left out.
        let scores: Vec<_> = game.positions.iter().map(|known| known.score).collect();
        assert_eq!(scores, [30, -30, 10, 5, 20, 0]);
        assert!(game.positions.iter().all(|known| known.wdl == 1.0));
        assert!(game.positions[1].fen.contains(" b "));
    }

    #[test]
    fn a_decided_game_ends_for_the_right_side() {
        let config = DatagenConfig {
            random_plies: 0,
            min_game_length: 1,
            ..Default::default()
        };
        // After two quiet moves the side to move, White, sees that it is lost.
        let (game, _) = play(&config, |position, keys| {
            let score = if keys.len() == 2 { -1_200 } else { 0 };
            let name = if keys.is_empty() { "a2a3" } else { "a7a6" };
            let mv = position.parse_move(name);
            (mv.unwrap_or(position.legal_moves()[0]), score)
        });
        let game = game.unwrap();
        assert_eq!((game.outcome, game.positions.len()), (0.0, 2));
    }

    #[test]
    fn short_games_are_not_kept() {
        let config = DatagenConfig {
            random_plies: 4,
            min_game_length: 16,
            ..Default::default()
        };
        let (game, _) = play(&config, |position, _| (position.legal_moves()[0], 5_000));
        assert!(game.is_none());
    }

    #[test]
    fn score_histogram_clamps_and_buckets() {
        assert_eq!(score_histogram_bucket(-800), 0);
        assert_eq!(score_histogram_bucket(-801), 0);
        assert_eq!(score_histogram_bucket(800), HIST_BUCKETS - 1);
        assert_eq!(score_histogram_bucket(0), 8);
        assert_eq!(wdl_slot(1.0), 0);
        assert_eq!(wdl_slot(0.5), 1);
        assert_eq!(wdl_slot(0.0), 2);
    }

    #[test]
    fn datagen_stats_record_wdl_pass_drop_and_hist() {
        let stats = DatagenStats::new();
        let kept = GameResult {
            positions: vec![
                TrainingPosition {
                    fen: "start".into(),
                    score: -800,
                    wdl: 1.0,
                },
                TrainingPosition {
                    fen: "mid".into(),
                    score: 0,
                    wdl: 1.0,
                },
            ],
            outcome: 1.0,
            plies: 4,
        };
        stats.record(Some(&kept), 3, 40);
        stats.record(None, 1, 0);
        assert_eq!(stats.white.load(Ordering::Relaxed), 1);
        assert_eq!(stats.draw.load(Ordering::Relaxed), 0);
        assert_eq!(stats.black.load(Ordering::Relaxed), 0);
        assert_eq!(stats.pass.load(Ordering::Relaxed), 2);
        assert_eq!(stats.drop.load(Ordering::Relaxed), 5);
        assert_eq!(stats.bytes.load(Ordering::Relaxed), 40);
        let hist = stats.snapshot_hist();
        assert_eq!(hist[0], 1);
        assert_eq!(hist[8], 1);
        let batch = stats.batch(1, 2, 2, 100, 0.5, None);
        assert_eq!(batch.white, Some(1));
        assert_eq!(batch.pass, Some(2));
        assert_eq!(batch.drop, Some(5));
        assert_eq!(batch.nps, Some(100));
    }

    #[test]
    fn datagen_batch_complete_stops_on_position_target() {
        let config = DatagenConfig {
            num_games: 1_000_000,
            num_positions: Some(1_000_000),
            ..Default::default()
        };
        assert!(!datagen_batch_complete(999_999, 12, &config));
        assert!(datagen_batch_complete(1_000_000, 12, &config));
        assert!(datagen_batch_complete(10, 1_000_000, &config));
    }

    #[test]
    fn datagen_output_appends_instead_of_truncating() {
        let path = std::env::temp_dir().join("mujrim-datagen-resume.txt");
        let _ = std::fs::remove_file(&path);
        let path_str = path.to_string_lossy().into_owned();
        {
            let mut first = open_datagen_output(&path_str).unwrap();
            first.write_all(b"a|0|0.5\n").unwrap();
        }
        {
            let mut second = open_datagen_output(&path_str).unwrap();
            second.write_all(b"b|1|1.0\n").unwrap();
        }
        let contents = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(contents, "a|0|0.5\nb|1|1.0\n");
    }

    #[test]
    fn datagen_emits_live_progress_and_uses_rayon() {
        let src = include_str!("datagen.rs");
        assert!(src.contains("ThreadPoolBuilder"));
        assert!(src.contains("num_threads(threads)"));
        assert!(src.contains("into_par_iter"));
        assert!(src.contains("should_report_live"));
        assert!(src.contains("with_position_target"));
        assert!(src.contains("stdout().flush()"));
        assert!(src.contains("append_dirty"));
        assert!(src.contains("DATAGEN_CHECKPOINT_INTERVAL"));
        let production = src.split("#[cfg(test)]").next().unwrap_or("");
        assert!(production.contains("create_dir_all"));
        assert!(!production.contains("index.save("));
    }
}
