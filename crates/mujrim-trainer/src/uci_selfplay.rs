//! Streaming UCI self-play. One game in memory; unique `FEN|score|wdl` lines
//! append under `gendata/`. Dedup keys are u64 hashes, never full FEN strings.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rand::RngExt;
use rand::SeedableRng;
use rand::rngs::StdRng;
use types::{Board, Color};

use crate::config::{LabelConfig, SelfplayConfig};
use crate::datagen::TrainingPosition;
use crate::dataset::{parse_training_line, relocate_datagen_output};
use crate::formats::encode_mujrim_text;
use crate::job;

const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(2);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(30);
/// Mate scores (~32k) flatten SGD; keep them decisive without dominating material.
pub const TACTICAL_SCORE_CLIP: i32 = 1_500;
const TACTICAL_WDL_DECISIVE_CP: i32 = 1_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchReply {
    pub score_cp: i32,
    pub bestmove: String,
}

pub trait UciSearch {
    fn new_game(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn search(&mut self, moves: &[String], nodes: u64) -> Result<SearchReply, String>;

    fn search_fen(&mut self, fen: &str, nodes: u64) -> Result<SearchReply, String> {
        let _ = (fen, nodes);
        Err("engine cannot label arbitrary FENs".into())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SelfplayReport {
    pub written: u64,
    pub games: u64,
    pub duplicates: u64,
    pub skipped_games: u64,
    pub white: u64,
    pub draw: u64,
    pub black: u64,
}

struct SharedSink {
    writer: BufWriter<File>,
    seen: HashSet<u64>,
    report: SelfplayReport,
    last_checkpoint: Instant,
}

pub fn generate_selfplay(config: &SelfplayConfig) -> Result<SelfplayReport, String> {
    let mut config = config.clone();
    config.output_path = relocate_datagen_output(&config.output_path);
    if config.engine_path.is_empty() {
        return Err("selfplay needs --engine PATH".into());
    }
    if config.positions == 0 {
        return Err("selfplay --positions must be > 0".into());
    }
    if config.random_plies_min > config.random_plies_max {
        return Err("random plies min must be <= max".into());
    }
    types::init();
    if let Some(parent) = Path::new(&config.output_path).parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let (seen, mut report) = load_existing_keys(Path::new(&config.output_path))?;
    if report.written == 0 {
        report.written = job::resume_selfplay_positions(&config);
    }
    if report.written >= config.positions {
        return Ok(report);
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&config.output_path)
        .map_err(|error| format!("{}: {error}", config.output_path))?;
    let resume_written = report.written;
    let sink = Arc::new(Mutex::new(SharedSink {
        writer: BufWriter::with_capacity(1 << 20, file),
        seen,
        report,
        last_checkpoint: Instant::now(),
    }));
    let stop = Arc::new(AtomicBool::new(false));
    let last_error = Arc::new(Mutex::new(None));
    let workers = config.workers.max(1);
    let next_seed = AtomicU64::new(worker_base_seed(config.seed, resume_written));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let config = config.clone();
            let sink = Arc::clone(&sink);
            let stop = Arc::clone(&stop);
            let last_error = Arc::clone(&last_error);
            let seed = next_seed.fetch_add(1, Ordering::Relaxed);
            scope.spawn(move || {
                if let Err(error) = worker_loop(&config, seed, &sink, &stop) {
                    stop.store(true, Ordering::Relaxed);
                    if let Ok(mut slot) = last_error.lock() {
                        *slot = Some(error);
                    }
                }
            });
        }
    });
    let mut sink = sink
        .lock()
        .map_err(|_| "selfplay sink poisoned".to_string())?;
    sink.writer.flush().map_err(|error| error.to_string())?;
    save_checkpoint(&config, &sink.report)?;
    if sink.report.written == 0
        && let Some(error) = last_error.lock().ok().and_then(|slot| slot.clone())
    {
        return Err(error);
    }
    Ok(sink.report.clone())
}

pub fn label_opening_root(config: &LabelConfig) -> Result<u64, String> {
    if config.engine_path.is_empty() {
        return Err("label needs --engine PATH".into());
    }
    if config.nodes == 0 {
        return Err("label --nodes must be > 0".into());
    }
    match config.suite.as_str() {
        "startpos" => {
            if !(1..=2).contains(&config.plies) {
                return Err("label --plies must be 1 or 2".into());
            }
        }
        "tactics" => {}
        other => {
            return Err(format!(
                "label --suite must be startpos or tactics, got {other}"
            ));
        }
    }
    types::init();
    let output_path = relocate_datagen_output(&config.output_path);
    if let Some(parent) = Path::new(&output_path).parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let mut engine = ProcessEngine::spawn(&SelfplayConfig {
        engine_path: config.engine_path.clone(),
        engine_args: config.engine_args.clone(),
        nodes: config.nodes,
        hash_mb: config.hash_mb,
        threads_per_engine: config.threads_per_engine,
        ..Default::default()
    })?;
    let positions = if config.suite == "tactics" {
        label_tactical_positions(&mut engine, config.nodes)?
    } else {
        label_opening_positions(&mut engine, config.nodes, config.plies)?
    };
    engine.quit();
    std::fs::write(&output_path, encode_mujrim_text(&positions))
        .map_err(|error| error.to_string())?;
    Ok(positions.len() as u64)
}

pub fn label_opening_positions<E: UciSearch>(
    engine: &mut E,
    nodes: u64,
    plies: u32,
) -> Result<Vec<TrainingPosition>, String> {
    if !(1..=2).contains(&plies) {
        return Err("label --plies must be 1 or 2".into());
    }
    types::init();
    engine.new_game()?;
    let mut positions = Vec::new();
    for path in opening_root_paths(plies) {
        let reply = engine.search(&path, nodes)?;
        let mut board = Board::new();
        for mv in &path {
            apply_uci(&mut board, mv)?;
        }
        if board.in_check() {
            continue;
        }
        positions.push(TrainingPosition {
            fen: board.to_fen(),
            score: reply.score_cp,
            wdl: 0.5,
        });
    }
    Ok(positions)
}

pub fn tactical_label_fens() -> &'static [&'static str] {
    &[
        "8/8/8/4k3/8/8/4K3/4Q3 w - - 0 1",
        "4q3/4k3/8/8/8/8/4K3/8 b - - 0 1",
        "8/8/8/4k3/8/8/4K3/4R3 w - - 0 1",
        "4r3/4k3/8/8/8/8/4K3/8 b - - 0 1",
        "8/8/8/4k3/8/8/4K3/4B3 w - - 0 1",
        "4b3/4k3/8/8/8/8/4K3/8 b - - 0 1",
        "8/8/8/4k3/8/8/4K3/4N3 w - - 0 1",
        "4n3/4k3/8/8/8/8/4K3/8 b - - 0 1",
        "8/8/8/4k3/8/8/4K3/4Q2R w - - 0 1",
        "4qr2/4k3/8/8/8/8/4K3/8 b - - 0 1",
        "4k3/8/8/8/8/8/4K3/4QR2 w - - 0 1",
        "8/8/8/4k3/8/8/4K3/3Q4 w - - 0 1",
        "8/8/8/4k3/8/8/4K3/2R5 w - - 0 1",
        "8/8/8/4k3/8/8/4K3/R7 w - - 0 1",
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNB1KBNR w KQkq - 0 1",
        "rnb1kbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/R1BQKBNR w KQkq - 0 1",
        "r1bqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKB1R w KQkq - 0 1",
        "rnbqkb1r/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQK1NR w KQkq - 0 1",
        "rnbqk1nr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1",
        "r1bqkb1r/pppp1ppp/2n2n2/4p3/2B1P3/2N2N2/PPPP1PPP/R1BQK2R w KQkq - 4 4",
        "r1bqk2r/pppp1ppp/2n2n2/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4",
        "4k3/8/8/4q3/8/8/8/4KQ2 w - - 0 1",
        "4kq2/8/8/4Q3/8/8/8/4K3 b - - 0 1",
        "4k3/8/8/4r3/8/8/8/4KR2 w - - 0 1",
        "6k1/5ppp/8/8/8/8/5PPP/4R1K1 w - - 0 1",
        "4r1k1/5ppp/8/8/8/8/5PPP/6K1 b - - 0 1",
        "r1bqk2r/pppp1Qpp/2n2n2/2b1p3/2B1P3/8/PPPP1PPP/RNB1K1NR b KQkq - 0 5",
        "rnb1kbnr/pppp1ppp/8/4p3/5P1q/8/PPPPP1PP/RNBQKBNR w KQkq - 1 3",
        "8/8/8/8/8/8/8/R3K2k w Q - 0 1",
        "k3K2r/8/8/8/8/8/8/8 b k - 0 1",
        "4k3/8/8/8/8/8/4PPP1/4K3 w - - 0 1",
        "4k3/4ppp1/8/8/8/8/8/4K3 b - - 0 1",
        "4k3/8/8/8/8/8/5Q2/4K3 w - - 0 1",
        "4k3/5q2/8/8/8/8/8/4K3 b - - 0 1",
        "8/8/8/3k4/8/8/3K4/3RR3 w - - 0 1",
        "3rr3/3k4/8/8/8/8/3K4/8 b - - 0 1",
        "8/8/8/3k4/8/8/3K4/2BB4 w - - 0 1",
        "8/8/8/r3k3/8/8/4K3/4Q3 w - - 0 1",
        "4q3/4k3/8/8/8/R3K3/8/8 b - - 0 1",
        "8/8/8/b3k3/8/8/4K3/4R3 w - - 0 1",
        "4r3/4k3/8/8/8/B3K3/8/8 b - - 0 1",
        "8/8/8/n3k3/8/8/4K3/4R3 w - - 0 1",
        "4r3/4k3/8/8/8/N3K3/8/8 b - - 0 1",
    ]
}

pub fn label_tactical_positions<E: UciSearch>(
    engine: &mut E,
    nodes: u64,
) -> Result<Vec<TrainingPosition>, String> {
    types::init();
    let mut positions = Vec::new();
    for fen in tactical_label_fens() {
        let board = Board::from_fen(fen).map_err(|error| format!("{fen}: {error}"))?;
        engine.new_game()?;
        let reply = engine.search_fen(fen, nodes)?;
        let score = clip_tactical_score(reply.score_cp);
        positions.push(TrainingPosition {
            fen: (*fen).to_string(),
            score,
            wdl: white_wdl_from_stm_score(board.side_to_move == Color::White, score),
        });
    }
    Ok(positions)
}

fn opening_root_paths(plies: u32) -> Vec<Vec<String>> {
    let mut paths: Vec<Vec<String>> = vec![Vec::new()];
    let mut frontier: Vec<Vec<String>> = vec![Vec::new()];
    for _ in 0..plies {
        let mut next = Vec::new();
        for played in frontier {
            let mut board = Board::new();
            for mv in &played {
                apply_uci(&mut board, mv).expect("opening path stays legal");
            }
            for legal in board.generate_legal_moves().as_slice() {
                let mut child = played.clone();
                child.push(legal.to_uci());
                paths.push(child.clone());
                next.push(child);
            }
        }
        frontier = next;
    }
    paths
}

fn worker_base_seed(explicit: Option<u64>, written: u64) -> u64 {
    explicit.unwrap_or_else(|| 0x9e37_79b9_7f4a_7c15 ^ written.wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

fn worker_loop(
    config: &SelfplayConfig,
    seed: u64,
    sink: &Mutex<SharedSink>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let mut engine = ProcessEngine::spawn(config)?;
    let mut rng = StdRng::seed_from_u64(seed);
    while !stop.load(Ordering::Relaxed) {
        {
            let sink = sink
                .lock()
                .map_err(|_| "selfplay sink poisoned".to_string())?;
            if sink.report.written >= config.positions {
                stop.store(true, Ordering::Relaxed);
                break;
            }
        }
        match play_one_game(&mut engine, config, &mut rng) {
            Ok(Some(game)) => commit_game(config, sink, stop, game)?,
            Ok(None) => {
                let mut sink = sink
                    .lock()
                    .map_err(|_| "selfplay sink poisoned".to_string())?;
                sink.report.skipped_games += 1;
            }
            Err(error) => {
                engine = ProcessEngine::spawn(config)?;
                eprintln!("selfplay game failed, respawned engine: {error}");
            }
        }
    }
    engine.quit();
    Ok(())
}

fn commit_game(
    config: &SelfplayConfig,
    sink: &Mutex<SharedSink>,
    stop: &AtomicBool,
    game: PlayedGame,
) -> Result<(), String> {
    let mut sink = sink
        .lock()
        .map_err(|_| "selfplay sink poisoned".to_string())?;
    if sink.report.written >= config.positions {
        stop.store(true, Ordering::Relaxed);
        return Ok(());
    }
    sink.report.games += 1;
    for mut position in game.positions {
        if sink.report.written >= config.positions {
            break;
        }
        position.wdl = game.wdl;
        let key = mujrim_study::ateed_index::position_key_hash(&position.fen);
        if !sink.seen.insert(key) {
            sink.report.duplicates += 1;
            continue;
        }
        writeln!(
            sink.writer,
            "{}|{}|{:.1}",
            position.fen, position.score, position.wdl
        )
        .map_err(|error| error.to_string())?;
        sink.report.written += 1;
        match wdl_bucket(position.wdl) {
            WdlBucket::White => sink.report.white += 1,
            WdlBucket::Draw => sink.report.draw += 1,
            WdlBucket::Black => sink.report.black += 1,
        }
    }
    if sink.last_checkpoint.elapsed() >= CHECKPOINT_INTERVAL
        || sink.report.written >= config.positions
    {
        sink.writer.flush().map_err(|error| error.to_string())?;
        save_checkpoint(config, &sink.report)?;
        sink.last_checkpoint = Instant::now();
        eprintln!(
            "selfplay {}/{} unique · {} games · W/D/B {}/{}/{} → {}",
            sink.report.written,
            config.positions,
            sink.report.games,
            sink.report.white,
            sink.report.draw,
            sink.report.black,
            config.output_path
        );
    }
    if sink.report.written >= config.positions {
        stop.store(true, Ordering::Relaxed);
    }
    Ok(())
}

fn save_checkpoint(config: &SelfplayConfig, report: &SelfplayReport) -> Result<(), String> {
    job::selfplay_checkpoint(
        config,
        report.games,
        report.written,
        report.white,
        report.draw,
        report.black,
    )
    .save()
}

fn load_existing_keys(path: &Path) -> Result<(HashSet<u64>, SelfplayReport), String> {
    let mut seen = HashSet::new();
    let mut report = SelfplayReport::default();
    if !path.is_file() {
        return Ok((seen, report));
    }
    let file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let reader = BufReader::with_capacity(1 << 20, file);
    for line in reader.lines() {
        let line = line.map_err(|error| error.to_string())?;
        let Ok(Some(position)) = parse_training_line(&line) else {
            continue;
        };
        if !seen.insert(mujrim_study::ateed_index::position_key_hash(&position.fen)) {
            continue;
        }
        report.written += 1;
        match wdl_bucket(position.wdl) {
            WdlBucket::White => report.white += 1,
            WdlBucket::Draw => report.draw += 1,
            WdlBucket::Black => report.black += 1,
        }
    }
    Ok((seen, report))
}

#[derive(Debug, Clone)]
struct PlayedGame {
    positions: Vec<TrainingPosition>,
    wdl: f32,
}

fn play_one_game<E: UciSearch>(
    engine: &mut E,
    config: &SelfplayConfig,
    rng: &mut impl RngExt,
) -> Result<Option<PlayedGame>, String> {
    engine.new_game()?;
    let mut board = Board::new();
    let mut played = Vec::new();
    play_random_opening(&mut board, &mut played, config, rng)?;
    let mut positions = Vec::new();
    let mut win_streak = 0u32;
    let mut draw_streak = 0u32;
    loop {
        if board.is_draw() {
            return finish_game(positions, 0.5, config.min_game_length);
        }
        let legal = board.generate_legal_moves();
        if legal.is_empty() {
            let wdl = if board.in_check() {
                if board.side_to_move == Color::White {
                    0.0
                } else {
                    1.0
                }
            } else {
                0.5
            };
            return finish_game(positions, wdl, config.min_game_length);
        }
        if played.len() as u32 >= config.max_ply {
            return finish_game(positions, 0.5, config.min_game_length);
        }
        let reply = engine.search(&played, config.nodes)?;
        if !board.in_check() {
            positions.push(TrainingPosition {
                fen: board.to_fen(),
                score: reply.score_cp,
                wdl: 0.5,
            });
        }
        let last_white_cp = white_cp(board.side_to_move == Color::White, reply.score_cp);
        if last_white_cp.unsigned_abs() >= config.win_adjudication_cp as u32 {
            win_streak += 1;
            draw_streak = 0;
            if win_streak >= config.win_adjudication_plies {
                let wdl = if last_white_cp > 0 { 1.0 } else { 0.0 };
                return finish_game(positions, wdl, config.min_game_length);
            }
        } else if last_white_cp.unsigned_abs() < config.draw_adjudication_cp as u32 {
            draw_streak += 1;
            win_streak = 0;
            if draw_streak >= config.draw_adjudication_plies {
                return finish_game(positions, 0.5, config.min_game_length);
            }
        } else {
            win_streak = 0;
            draw_streak = 0;
        }
        apply_uci(&mut board, &reply.bestmove)?;
        played.push(reply.bestmove);
    }
}

fn finish_game(
    positions: Vec<TrainingPosition>,
    wdl: f32,
    min_game_length: u32,
) -> Result<Option<PlayedGame>, String> {
    if positions.len() < min_game_length as usize {
        return Ok(None);
    }
    Ok(Some(PlayedGame { positions, wdl }))
}

fn play_random_opening(
    board: &mut Board,
    played: &mut Vec<String>,
    config: &SelfplayConfig,
    rng: &mut impl RngExt,
) -> Result<(), String> {
    let plies = if config.random_plies_max == 0 {
        0
    } else {
        rng.random_range(config.random_plies_min..=config.random_plies_max)
    };
    for _ in 0..plies {
        let legal = board.generate_legal_moves();
        if legal.is_empty() {
            break;
        }
        let mv = legal.as_slice()[rng.random_range(0..legal.len())];
        let uci = mv.to_uci();
        board.make_move(mv);
        played.push(uci);
    }
    Ok(())
}

fn apply_uci(board: &mut Board, uci: &str) -> Result<types::Move, String> {
    let uci = uci.trim();
    if uci.is_empty() || uci == "0000" || uci == "(none)" {
        return Err("engine returned no move".into());
    }
    let legal = board.generate_legal_moves();
    let mv = legal
        .as_slice()
        .iter()
        .copied()
        .find(|candidate| candidate.to_uci() == uci)
        .ok_or_else(|| format!("illegal bestmove {uci} in {}", board.to_fen()))?;
    board.make_move(mv);
    Ok(mv)
}

pub fn clip_tactical_score(score: i32) -> i32 {
    score.clamp(-TACTICAL_SCORE_CLIP, TACTICAL_SCORE_CLIP)
}

pub fn white_wdl_from_stm_score(stm_is_white: bool, stm_score: i32) -> f32 {
    let stm = if stm_score >= TACTICAL_WDL_DECISIVE_CP {
        1.0
    } else if stm_score <= -TACTICAL_WDL_DECISIVE_CP {
        0.0
    } else {
        0.5
    };
    if stm_is_white { stm } else { 1.0 - stm }
}

pub fn white_cp(stm_is_white: bool, stm_score: i32) -> i32 {
    if stm_is_white {
        stm_score
    } else {
        stm_score.saturating_neg()
    }
}

pub fn parse_info_score(line: &str) -> Option<i32> {
    let mut parts = line.split_whitespace();
    while let Some(token) = parts.next() {
        if token != "score" {
            continue;
        }
        let kind = parts.next()?;
        let value = parts.next()?.parse::<i32>().ok()?;
        return Some(match kind {
            "cp" => value,
            "mate" => {
                if value == 0 {
                    -32_000
                } else {
                    let sign = if value > 0 { 1 } else { -1 };
                    sign * (32_000 - value.unsigned_abs() as i32)
                }
            }
            _ => return None,
        });
    }
    None
}

pub fn parse_bestmove(line: &str) -> Option<String> {
    let mut parts = line.split_whitespace();
    if parts.next()? != "bestmove" {
        return None;
    }
    parts.next().map(str::to_owned)
}

enum WdlBucket {
    White,
    Draw,
    Black,
}

fn wdl_bucket(wdl: f32) -> WdlBucket {
    if wdl >= 0.75 {
        WdlBucket::White
    } else if wdl <= 0.25 {
        WdlBucket::Black
    } else {
        WdlBucket::Draw
    }
}

struct ProcessEngine {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl ProcessEngine {
    fn spawn(config: &SelfplayConfig) -> Result<Self, String> {
        let mut child = Command::new(&config.engine_path)
            .args(&config.engine_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("{}: {error}", config.engine_path))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "engine stdin closed".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "engine stdout closed".to_string())?;
        let mut engine = Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        };
        engine.send("uci")?;
        engine.wait_for("uciok", SEARCH_TIMEOUT)?;
        engine.send(&format!(
            "setoption name Threads value {}",
            config.threads_per_engine
        ))?;
        engine.send(&format!("setoption name Hash value {}", config.hash_mb))?;
        engine.send("isready")?;
        engine.wait_for("readyok", SEARCH_TIMEOUT)?;
        Ok(engine)
    }

    fn send(&mut self, line: &str) -> Result<(), String> {
        writeln!(self.stdin, "{line}").map_err(|error| error.to_string())?;
        self.stdin.flush().map_err(|error| error.to_string())
    }

    fn wait_for(&mut self, token: &str, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        let mut line = String::new();
        while Instant::now() < deadline {
            line.clear();
            let n = self
                .stdout
                .read_line(&mut line)
                .map_err(|error| error.to_string())?;
            if n == 0 {
                return Err("engine closed stdout".into());
            }
            if line.trim() == token {
                return Ok(());
            }
        }
        Err(format!("timed out waiting for {token}"))
    }

    fn quit(&mut self) {
        let _ = self.send("quit");
        let _ = self.child.wait();
    }

    fn go_nodes(&mut self, position: &str, nodes: u64) -> Result<SearchReply, String> {
        self.send(position)?;
        self.send(&format!("go nodes {nodes}"))?;
        let deadline = Instant::now() + SEARCH_TIMEOUT;
        let mut score_cp = 0;
        let mut line = String::new();
        while Instant::now() < deadline {
            line.clear();
            let n = self
                .stdout
                .read_line(&mut line)
                .map_err(|error| error.to_string())?;
            if n == 0 {
                let status = self.child.try_wait().ok().flatten();
                return Err(format!(
                    "engine closed during search ({position}): {status:?}"
                ));
            }
            let trimmed = line.trim();
            if let Some(score) = parse_info_score(trimmed) {
                score_cp = score;
            }
            if let Some(bestmove) = parse_bestmove(trimmed) {
                return Ok(SearchReply { score_cp, bestmove });
            }
        }
        Err("timed out waiting for bestmove".into())
    }
}

impl Drop for ProcessEngine {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

impl UciSearch for ProcessEngine {
    fn new_game(&mut self) -> Result<(), String> {
        self.send("ucinewgame")?;
        self.send("isready")?;
        self.wait_for("readyok", SEARCH_TIMEOUT)
    }

    fn search(&mut self, moves: &[String], nodes: u64) -> Result<SearchReply, String> {
        let position = if moves.is_empty() {
            "position startpos".to_string()
        } else {
            format!("position startpos moves {}", moves.join(" "))
        };
        self.go_nodes(&position, nodes)
    }

    fn search_fen(&mut self, fen: &str, nodes: u64) -> Result<SearchReply, String> {
        self.go_nodes(&format!("position fen {fen}"), nodes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ScriptedEngine {
        replies: Vec<SearchReply>,
        ply: usize,
    }

    impl UciSearch for ScriptedEngine {
        fn search(&mut self, _moves: &[String], _nodes: u64) -> Result<SearchReply, String> {
            self.replies
                .get(self.ply)
                .cloned()
                .inspect(|_| self.ply += 1)
                .ok_or_else(|| "scripted engine exhausted".into())
        }
    }

    #[cfg(unix)]
    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mujrim-selfplay-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn first_legal_book(plies: usize) -> Vec<(String, i32)> {
        types::init();
        let mut board = Board::new();
        let mut book = Vec::new();
        for ply in 0..plies {
            let legal = board.generate_legal_moves();
            let mv = legal.as_slice()[0];
            let score = if ply + 4 >= plies {
                if ply % 2 == 0 { 2_000 } else { -2_000 }
            } else {
                40
            };
            book.push((mv.to_uci(), score));
            board.make_move(mv);
        }
        book
    }

    /// A script that plays the moves of `book`.
    #[cfg(unix)]
    fn write_mock_engine(dir: &Path, book: &[(String, i32)]) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let path = dir.join("mock-uci");
        let moves: Vec<String> = book
            .iter()
            .map(|(uci, score)| format!("    ({uci:?}, {score}),"))
            .collect();
        let script = format!(
            "#!/usr/bin/env python3\nimport sys\nBOOK = [\n{}\n]\nmoves = []\nwhile True:\n    line = sys.stdin.readline()\n    if not line:\n        break\n    line = line.strip()\n    if line == 'uci':\n        print('id name mock', flush=True)\n        print('uciok', flush=True)\n    elif line == 'isready':\n        print('readyok', flush=True)\n    elif line == 'ucinewgame':\n        moves = []\n    elif line.startswith('position'):\n        moves = []\n        if ' moves ' in line:\n            moves = line.split(' moves ', 1)[1].split()\n    elif line.startswith('go'):\n        idx = len(moves)\n        if idx >= len(BOOK):\n            print('info score cp 2000', flush=True)\n            print('bestmove 0000', flush=True)\n        else:\n            uci, score = BOOK[idx]\n            print(f'info score cp {{score}}', flush=True)\n            print(f'bestmove {{uci}}', flush=True)\n    elif line == 'quit':\n        break\n",
            moves.join("\n")
        );
        std::fs::write(&path, script).expect("mock script");
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[test]
    fn parse_info_score_reads_cp_and_mate() {
        assert_eq!(
            parse_info_score("info depth 8 score cp 34 nodes 12"),
            Some(34)
        );
        assert_eq!(parse_info_score("info score mate 2"), Some(31_998));
        assert_eq!(parse_info_score("info score mate -1"), Some(-31_999));
        assert_eq!(parse_info_score("info depth 0 score mate 0"), Some(-32_000));
        assert_eq!(
            parse_bestmove("bestmove e2e4 ponder e7e5").as_deref(),
            Some("e2e4")
        );
        assert_eq!(white_cp(true, 40), 40);
        assert_eq!(white_cp(false, 40), -40);
        assert_eq!(clip_tactical_score(31_999), TACTICAL_SCORE_CLIP);
        assert_eq!(clip_tactical_score(-32_000), -TACTICAL_SCORE_CLIP);
        assert_eq!(clip_tactical_score(532), 532);
        assert_eq!(white_wdl_from_stm_score(true, 1_500), 1.0);
        assert_eq!(white_wdl_from_stm_score(false, 1_500), 0.0);
        assert_eq!(white_wdl_from_stm_score(true, 520), 0.5);
    }

    #[test]
    fn scripted_game_skips_short_games_and_assigns_white_wdl() {
        types::init();
        let book = first_legal_book(20);
        let replies = book
            .iter()
            .map(|(uci, score)| SearchReply {
                score_cp: *score,
                bestmove: uci.clone(),
            })
            .collect();
        let mut engine = ScriptedEngine { replies, ply: 0 };
        let config = SelfplayConfig {
            random_plies_min: 0,
            random_plies_max: 0,
            min_game_length: 16,
            win_adjudication_cp: 1_500,
            win_adjudication_plies: 4,
            ..Default::default()
        };
        let game = play_one_game(&mut engine, &config, &mut rand::rng())
            .expect("play")
            .expect("long enough");
        assert!(game.positions.len() >= 16);
        assert_eq!(game.wdl, 1.0);
        assert!(
            game.positions
                .iter()
                .any(|position| position.score.abs() >= 1_500)
        );
    }

    #[cfg(unix)]
    #[test]
    fn mock_process_writes_unique_lines_under_gendata_and_resumes() {
        types::init();
        let dir = temp_dir("proc");
        let book = first_legal_book(20);
        let engine = write_mock_engine(&dir, &book);
        let output = dir.join("gendata").join("phase1.txt");
        let config = SelfplayConfig {
            engine_path: engine.display().to_string(),
            positions: 8,
            nodes: 1,
            workers: 1,
            output_path: output.display().to_string(),
            random_plies_min: 0,
            random_plies_max: 0,
            min_game_length: 4,
            win_adjudication_cp: 1_500,
            win_adjudication_plies: 4,
            seed: Some(1),
            ..Default::default()
        };
        let first = generate_selfplay(&config).expect("first run");
        assert!(first.written >= 8, "{first:?}");
        assert!(output.is_file());
        assert!(output.parent().unwrap().ends_with("gendata"));
        let text = std::fs::read_to_string(&output).unwrap();
        assert!(text.contains("|1.0") || text.contains("|0.0") || text.contains("|0.5"));
        let before = text.lines().count();
        let second = generate_selfplay(&config).expect("resume complete");
        assert_eq!(second.written, first.written);
        assert_eq!(
            std::fs::read_to_string(&output).unwrap().lines().count(),
            before
        );
        crate::job::JobCheckpoint::clear(&output);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn resume_worker_seed_does_not_replay_the_first_run() {
        assert_eq!(worker_base_seed(None, 0), 0x9e37_79b9_7f4a_7c15);
        assert_ne!(
            worker_base_seed(None, 75_977_668),
            worker_base_seed(None, 0)
        );
        assert_eq!(worker_base_seed(Some(7), 1_000), 7);
    }

    #[test]
    fn relocate_keeps_phase1_under_gendata() {
        let relocated = relocate_datagen_output("phase1.txt");
        assert!(
            Path::new(&relocated).ends_with("gendata/phase1.txt"),
            "{relocated}"
        );
    }

    #[test]
    fn relocate_keeps_phase3_under_gendata() {
        let relocated = relocate_datagen_output("phase3.txt");
        assert!(
            Path::new(&relocated).ends_with("gendata/phase3.txt"),
            "{relocated}"
        );
    }

    #[test]
    fn opening_label_scores_startpos_and_first_moves() {
        types::init();
        struct PathScoreEngine;
        impl UciSearch for PathScoreEngine {
            fn search(&mut self, moves: &[String], _nodes: u64) -> Result<SearchReply, String> {
                let score = match moves.last().map(String::as_str) {
                    None => 32,
                    Some("e2e4") => -24,
                    Some("a2a3") => 8,
                    _ => 1,
                };
                Ok(SearchReply {
                    score_cp: score,
                    bestmove: "0000".into(),
                })
            }
        }
        let positions = label_opening_positions(&mut PathScoreEngine, 100, 1).expect("label 1-ply");
        assert_eq!(positions.len(), 21);
        let start = positions
            .iter()
            .find(|position| {
                position
                    .fen
                    .starts_with("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR")
            })
            .expect("startpos");
        assert_eq!(start.score, 32);
        let mut e4_board = Board::new();
        apply_uci(&mut e4_board, "e2e4").expect("e2e4");
        let e4 = positions
            .iter()
            .find(|position| position.fen == e4_board.to_fen())
            .expect("1.e4");
        assert_eq!(e4.score, -24);
        let mut a3_board = Board::new();
        apply_uci(&mut a3_board, "a2a3").expect("a2a3");
        let a3 = positions
            .iter()
            .find(|position| position.fen == a3_board.to_fen())
            .expect("1.a3");
        assert_eq!(a3.score, 8);
        assert!(
            positions
                .iter()
                .all(|position| (position.wdl - 0.5).abs() < 1e-6)
        );
    }

    #[test]
    fn opening_label_rejects_an_unsupported_ply_depth() {
        types::init();
        struct Dummy;
        impl UciSearch for Dummy {
            fn search(&mut self, _moves: &[String], _nodes: u64) -> Result<SearchReply, String> {
                Ok(SearchReply {
                    score_cp: 0,
                    bestmove: "0000".into(),
                })
            }
        }
        let err = label_opening_positions(&mut Dummy, 100, 3).expect_err("plies=3");
        assert!(err.contains("plies"), "{err}");
    }

    #[test]
    fn tactical_label_fens_all_parse() {
        types::init();
        assert!(tactical_label_fens().len() >= 30);
        for fen in tactical_label_fens() {
            Board::from_fen(fen).unwrap_or_else(|error| panic!("{fen}: {error}"));
        }
    }

    #[test]
    fn tactics_label_scores_a_rook_up_endgame() {
        types::init();
        struct FenScoreEngine {
            dirty: bool,
        }
        impl UciSearch for FenScoreEngine {
            fn new_game(&mut self) -> Result<(), String> {
                self.dirty = false;
                Ok(())
            }

            fn search(&mut self, _moves: &[String], _nodes: u64) -> Result<SearchReply, String> {
                Err("tactics suite must use search_fen".into())
            }

            fn search_fen(&mut self, fen: &str, _nodes: u64) -> Result<SearchReply, String> {
                if self.dirty {
                    return Err("tactics suite must ucinewgame between FENs".into());
                }
                self.dirty = true;
                let score = if fen.contains("/4R3 w") {
                    520
                } else if fen.starts_with("6k1/5ppp") {
                    31_999
                } else {
                    10
                };
                Ok(SearchReply {
                    score_cp: score,
                    bestmove: "e1e2".into(),
                })
            }
        }
        let positions =
            label_tactical_positions(&mut FenScoreEngine { dirty: true }, 100).expect("tactics");
        assert_eq!(positions.len(), tactical_label_fens().len());
        let rook_up = positions
            .iter()
            .find(|position| position.fen.contains("/4R3 w"))
            .expect("KR vs K");
        assert_eq!(rook_up.score, 520);
        assert!((rook_up.wdl - 0.5).abs() < 1e-6);
        let mate = positions
            .iter()
            .find(|position| position.fen.starts_with("6k1/5ppp"))
            .expect("back-rank");
        assert_eq!(mate.score, TACTICAL_SCORE_CLIP);
        assert!((mate.wdl - 1.0).abs() < 1e-6);
    }

    #[test]
    fn label_root_rejects_an_unknown_suite() {
        let err = label_opening_root(&LabelConfig {
            engine_path: "unused".into(),
            suite: "mates".into(),
            ..Default::default()
        })
        .expect_err("unknown suite");
        assert!(err.contains("startpos or tactics"), "{err}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn process_engine_search_fen_labels_kr_up() {
        let engine = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../engines/stockfish/bin/linux-x86_64/stockfish");
        if !engine.is_file() {
            return;
        }
        types::init();
        let mut engine = ProcessEngine::spawn(&SelfplayConfig {
            engine_path: engine.display().to_string(),
            nodes: 200,
            hash_mb: 16,
            threads_per_engine: 1,
            ..Default::default()
        })
        .expect("spawn stockfish");
        let reply = engine
            .search_fen("8/8/8/4k3/8/8/4K3/4R3 w - - 0 1", 200)
            .expect("KR vs K");
        engine.quit();
        assert!(
            reply.score_cp >= 300,
            "KR vs K should be a large plus, got {reply:?}"
        );
    }

    #[test]
    fn random_opening_changes_the_start_position() {
        types::init();
        let mut board = Board::new();
        let mut played = Vec::new();
        let config = SelfplayConfig {
            random_plies_min: 8,
            random_plies_max: 8,
            seed: Some(7),
            ..Default::default()
        };
        play_random_opening(
            &mut board,
            &mut played,
            &config,
            &mut StdRng::seed_from_u64(7),
        )
        .unwrap();
        assert_eq!(played.len(), 8);
        assert_ne!(board.to_fen(), Board::new().to_fen());
    }
}
