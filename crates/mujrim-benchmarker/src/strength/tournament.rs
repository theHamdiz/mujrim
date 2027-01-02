//! Resource-bounded paired round-robin engine tournaments.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use mujrim_protocols::catalog::SearchLimitSupport;
use mujrim_study::tournament::{
    Entrant, Pairing, Standing, Termination, TournamentFormat, TournamentResult,
    knockout_advancers, knockout_round, schedule, short_reason, standings, swiss_round,
};

use super::openings::Opening;
use super::runner::{
    DuelCheckpoint, FailedEngine, PairRecord, kept_match, lock_recover, recorded_match,
    validate_resource_budget,
};
use super::{
    EngineSpec, GameProgressEvent, MatchConfig, MatchSummary, ensure_scored_match,
    forfeit_match_summary, run_match,
};

#[derive(Clone, Debug)]
pub struct TournamentEngine {
    pub engine: EngineSpec,
    pub established_elo: Option<f64>,
    pub search_limits: SearchLimitSupport,
}

#[derive(Clone, Debug)]
pub struct TournamentConfig {
    pub match_config: MatchConfig,
    pub checkpoint_directory: Option<PathBuf>,
    pub format: TournamentFormat,
    pub swiss_rounds: Option<usize>,
    pub completed_pairings: Vec<Pairing>,
    /// The lines the games start from. The built-in ones when there are none here.
    pub openings: Option<Vec<Opening>>,
}

impl Default for TournamentConfig {
    fn default() -> Self {
        let match_config = MatchConfig {
            pairs: 4,
            concurrency: 1,
            early_stop: false,
            checkpoint_path: None,
            ..MatchConfig::default()
        };
        Self {
            match_config,
            checkpoint_directory: None,
            format: TournamentFormat::RoundRobin,
            swiss_rounds: None,
            completed_pairings: Vec::new(),
            openings: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TournamentSummary {
    pub format: TournamentFormat,
    pub engines: Vec<TournamentEngine>,
    pub matches: Vec<MatchSummary>,
    pub standings: Vec<Standing>,
    pub game_results: Vec<TournamentResult>,
    pub cancelled: bool,
    pub error: Option<String>,
}

impl TournamentSummary {
    pub fn to_json_value(&self) -> serde_json::Value {
        let standings = self
            .standings
            .iter()
            .filter_map(|standing| {
                let engine = self.engines.get(standing.entrant)?;
                Some(serde_json::json!({
                    "engine": engine.engine.name,
                    "played": standing.played,
                    "wins": standing.wins,
                    "draws": standing.draws,
                    "losses": standing.losses,
                    "points": standing.points,
                    "byes": standing.byes,
                    "seed_elo": engine.established_elo,
                    "performance_elo": standing.performance.map(|rating| rating.elo),
                    "performance_elo_95_low": standing.performance.map(|rating| rating.lower_95),
                    "performance_elo_95_high": standing.performance.map(|rating| rating.upper_95),
                }))
            })
            .collect::<Vec<_>>();
        serde_json::json!({
            "format": format_key(self.format),
            "engines": self.engines.len(),
            "matches": self.matches.iter().map(MatchSummary::to_json_value).collect::<Vec<_>>(),
            "standings": standings,
            "cancelled": self.cancelled,
            "error": self.error,
        })
    }
}

/// One concrete game from a finished tournament pairing (UCI move list for board replay).
#[derive(Clone, Debug, PartialEq)]
pub struct TournamentGameSnapshot {
    pub match_index: usize,
    pub round: usize,
    pub white: String,
    pub black: String,
    pub white_score: f64,
    pub initial_fen: String,
    pub moves: Vec<String>,
    pub termination: Termination,
}

/// Live progress events emitted while a tournament is running.
#[derive(Clone, Debug)]
pub enum TournamentEvent {
    Planned {
        total_matches: usize,
        engine_names: Vec<String>,
    },
    MatchStarted {
        index: usize,
        total: usize,
        round: usize,
        white: String,
        black: String,
    },
    GameStarted {
        game_key: String,
        match_index: usize,
        round: usize,
        white: String,
        black: String,
        initial_fen: String,
    },
    PlyPlayed {
        game_key: String,
        ply: usize,
        uci: String,
        score_cp: i32,
        depth: i32,
        nodes: u64,
        moves: Vec<String>,
        white_clock_ms: Option<u64>,
        black_clock_ms: Option<u64>,
    },
    Thinking {
        game_key: String,
        score_cp: i32,
        depth: i32,
        nodes: u64,
        pv: Vec<String>,
        multipv_lines: Vec<mujrim_protocols::MultiPvLine>,
        white_clock_ms: Option<u64>,
        black_clock_ms: Option<u64>,
    },
    GameFinished {
        game_key: String,
        white_score: f64,
        termination: Termination,
        moves: Vec<String>,
    },
    /// Games of an interrupted match that count and are not played again.
    GamesKept {
        match_index: usize,
        games: Vec<TournamentGameSnapshot>,
    },
    MatchFinished {
        index: usize,
        total: usize,
        round: usize,
        white: String,
        black: String,
        white_points: f64,
        black_points: f64,
        error: Option<String>,
        standings: Vec<Standing>,
        game_results: Vec<TournamentResult>,
        games: Vec<TournamentGameSnapshot>,
    },
    Cancelled {
        standings: Vec<Standing>,
        game_results: Vec<TournamentResult>,
    },
}

impl TournamentEvent {
    fn from_game(event: GameProgressEvent, match_index: usize, round: usize) -> Self {
        match event {
            GameProgressEvent::Started {
                game_key,
                white,
                black,
                initial_fen,
            } => Self::GameStarted {
                game_key,
                match_index,
                round,
                white,
                black,
                initial_fen,
            },
            GameProgressEvent::Ply {
                game_key,
                ply,
                uci,
                score_cp,
                depth,
                nodes,
                moves,
                white_clock_ms,
                black_clock_ms,
            } => Self::PlyPlayed {
                game_key,
                ply,
                uci,
                score_cp,
                depth,
                nodes,
                moves,
                white_clock_ms,
                black_clock_ms,
            },
            GameProgressEvent::Thinking {
                game_key,
                score_cp,
                depth,
                nodes,
                pv,
                multipv_lines,
                white_clock_ms,
                black_clock_ms,
            } => Self::Thinking {
                game_key,
                score_cp,
                depth,
                nodes,
                pv,
                multipv_lines,
                white_clock_ms,
                black_clock_ms,
            },
            GameProgressEvent::Finished {
                game_key,
                white_score,
                termination,
                moves,
            } => Self::GameFinished {
                game_key,
                white_score,
                termination,
                moves,
            },
        }
    }
}

/// Flatten every finished game in a match for UI replay.
pub fn games_from_match(
    summary: &MatchSummary,
    match_index: usize,
    round: usize,
) -> Vec<TournamentGameSnapshot> {
    summary
        .pairs
        .iter()
        .flat_map(PairRecord::games)
        .filter(|game| game.termination.is_scored())
        .map(|game| {
            let (white, black) = if game.candidate_white {
                (&summary.candidate, &summary.reference)
            } else {
                (&summary.reference, &summary.candidate)
            };
            TournamentGameSnapshot {
                match_index,
                round,
                white: white.clone(),
                black: black.clone(),
                white_score: game.white_score(),
                initial_fen: super::openings::START_FEN.to_owned(),
                moves: game.moves.clone(),
                termination: game.termination.clone(),
            }
        })
        .collect()
}

/// Games, pairing results, and finished encounters recovered from jsonl sidecars.
#[derive(Clone, Debug, Default)]
pub struct ReconstructedTournament {
    pub games: Vec<TournamentGameSnapshot>,
    pub results: Vec<TournamentResult>,
    pub completed_pairings: Vec<Pairing>,
    pub games_per_encounter: usize,
}

/// Rebuild standings inputs from on-disk duel checkpoints.
///
/// A pairing is complete when its sidecar has at least `games_per_encounter`
/// pair records. Incomplete encounters are omitted so resume replays them.
pub fn reconstruct_tournament(
    roster_names: &[String],
    format: TournamentFormat,
    checkpoints: &[DuelCheckpoint],
    games_per_encounter: usize,
) -> ReconstructedTournament {
    let games_per_encounter = games_per_encounter.max(1);
    let plan = schedule(roster_names.len(), format);
    let mut reconstructed = ReconstructedTournament {
        games_per_encounter,
        ..ReconstructedTournament::default()
    };
    for (match_index, pairing) in plan.iter().copied().enumerate() {
        let Some(white) = roster_names.get(pairing.white) else {
            continue;
        };
        let Some(black) = roster_names.get(pairing.black) else {
            continue;
        };
        let Some(checkpoint) = checkpoints.iter().find(|checkpoint| {
            stems_match(&checkpoint.candidate_stem(), white)
                && stems_match(&checkpoint.reference_stem(), black)
        }) else {
            continue;
        };
        if checkpoint.pairs.len() < games_per_encounter {
            continue;
        }
        reconstructed.completed_pairings.push(pairing);
        let summary = MatchSummary {
            candidate: white.clone(),
            reference: black.clone(),
            pairs: checkpoint.pairs.clone(),
            ..empty_match_summary()
        };
        reconstructed
            .games
            .extend(games_from_match(&summary, match_index + 1, pairing.round));
        append_game_results(pairing, &summary, &mut reconstructed.results);
    }
    reconstructed
}

fn empty_match_summary() -> MatchSummary {
    MatchSummary {
        candidate: String::new(),
        reference: String::new(),
        pairs: Vec::new(),
        scores: super::stats::ScoreCount::default(),
        pair_counts: super::stats::PairCount::default(),
        elo_delta: 0.0,
        elo_low: 0.0,
        elo_high: 0.0,
        llr: 0.0,
        sprt_decision: super::stats::SprtDecision::Continue,
        total_nodes: 0,
        elapsed: std::time::Duration::ZERO,
        error: None,
        reference_elo: None,
        config: MatchConfig::default(),
        opening_count: 0,
        opening_fingerprint: String::new(),
        resumed_pairs: 0,
    }
}

fn stems_match(stem: &str, display_name: &str) -> bool {
    sanitized_engine_stem(stem) == sanitized_engine_stem(display_name)
}

/// Infer simultaneous boards from unfinished pairings, capped at `max_slots`.
pub fn infer_event_concurrency(checkpoints: &[DuelCheckpoint], games_per_encounter: usize) -> u32 {
    let needed = games_per_encounter.max(1);
    let incomplete = checkpoints
        .iter()
        .filter(|checkpoint| checkpoint.pairs.len() < needed)
        .count();
    if incomplete > 1 {
        return incomplete as u32;
    }
    0
}

/// Infer how many pair records a finished encounter stored.
pub fn infer_games_per_encounter(checkpoints: &[DuelCheckpoint]) -> usize {
    let mut counts = std::collections::BTreeMap::new();
    for checkpoint in checkpoints {
        if !checkpoint.pairs.is_empty() {
            *counts.entry(checkpoint.pairs.len()).or_insert(0usize) += 1;
        }
    }
    counts
        .into_iter()
        .max_by_key(|(pairs, seen)| (*seen, *pairs))
        .map(|(pairs, _)| pairs)
        .unwrap_or(1)
}

/// Flatten every game across a finished tournament summary.
pub fn games_from_summary(summary: &TournamentSummary) -> Vec<TournamentGameSnapshot> {
    summary
        .matches
        .iter()
        .enumerate()
        .flat_map(|(index, match_summary)| {
            let round = summary
                .game_results
                .iter()
                .find(|result| {
                    summary
                        .engines
                        .get(result.pairing.white)
                        .map(|engine| engine.engine.name.as_str())
                        == Some(match_summary.candidate.as_str())
                        && summary
                            .engines
                            .get(result.pairing.black)
                            .map(|engine| engine.engine.name.as_str())
                            == Some(match_summary.reference.as_str())
                })
                .map(|result| result.pairing.round)
                .unwrap_or(index + 1);
            games_from_match(match_summary, index + 1, round)
        })
        .collect()
}

pub type TournamentProgress = Arc<dyn Fn(TournamentEvent) + Send + Sync>;

pub fn run_tournament(
    engines: Vec<TournamentEngine>,
    config: TournamentConfig,
) -> TournamentSummary {
    run_tournament_with_control(engines, config, Arc::new(AtomicBool::new(false)), None)
}

pub fn run_tournament_with_control(
    engines: Vec<TournamentEngine>,
    mut config: TournamentConfig,
    cancel: Arc<AtomicBool>,
    on_event: Option<TournamentProgress>,
) -> TournamentSummary {
    config.match_config.concurrency = config.match_config.concurrency.max(1);
    config.match_config.early_stop = false;
    config.match_config.stop_flag = Some(Arc::clone(&cancel));
    ensure_compatible_time_control(&engines, &mut config.match_config);
    let mut matches = Vec::new();
    let mut game_results = Vec::new();
    let mut error = None;
    let mut cancelled = false;

    let directory = config.checkpoint_directory.as_deref();
    let ready = validate_resource_budget(&config.match_config).and_then(|()| {
        directory.map_or(Ok(()), |directory| {
            std::fs::create_dir_all(directory).map_err(|error| {
                format!(
                    "failed to create checkpoint directory '{}': {error}",
                    directory.display()
                )
            })
        })
    });
    if let Err(problem) = ready {
        return TournamentSummary {
            format: config.format,
            engines,
            matches,
            standings: Vec::new(),
            game_results,
            cancelled: false,
            error: Some(problem),
        };
    }

    let emit = |event: TournamentEvent| {
        if let Some(callback) = on_event.as_ref() {
            callback(event);
        }
    };

    let engine_names = engines
        .iter()
        .map(|engine| engine.engine.name.clone())
        .collect::<Vec<_>>();

    match config.format {
        TournamentFormat::RoundRobin | TournamentFormat::DoubleRoundRobin => {
            let plan = schedule(engines.len(), config.format);
            emit(TournamentEvent::Planned {
                total_matches: plan.len(),
                engine_names: engine_names.clone(),
            });
            let outcome = execute_plan(
                &engines,
                &config,
                &plan,
                &mut matches,
                &mut game_results,
                &cancel,
                &on_event,
            );
            cancelled = outcome.cancelled;
            error = outcome.error;
        }
        TournamentFormat::Swiss => {
            let rounds = config.swiss_rounds.unwrap_or_else(|| {
                (usize::BITS - engines.len().saturating_sub(1).leading_zeros()) as usize + 1
            });
            let estimated = engines.len() / 2 * rounds.max(1);
            emit(TournamentEvent::Planned {
                total_matches: estimated.max(1),
                engine_names: engine_names.clone(),
            });
            for round in 1..=rounds.max(1) {
                if cancel.load(Ordering::Acquire) {
                    cancelled = true;
                    break;
                }
                let plan = swiss_round(engines.len(), &game_results, round);
                let outcome = execute_plan(
                    &engines,
                    &config,
                    &plan,
                    &mut matches,
                    &mut game_results,
                    &cancel,
                    &on_event,
                );
                cancelled = outcome.cancelled;
                error = outcome.error;
                if cancelled || error.is_some() {
                    break;
                }
            }
        }
        TournamentFormat::Knockout => {
            let mut participants = (0..engines.len()).collect::<Vec<_>>();
            let mut round = 1;
            emit(TournamentEvent::Planned {
                total_matches: engines.len().saturating_sub(1).max(1),
                engine_names: engine_names.clone(),
            });
            while participants.len() > 1 {
                if cancel.load(Ordering::Acquire) {
                    cancelled = true;
                    break;
                }
                let plan = knockout_round(&participants, round);
                let match_start = matches.len();
                let outcome = execute_plan(
                    &engines,
                    &config,
                    &plan,
                    &mut matches,
                    &mut game_results,
                    &cancel,
                    &on_event,
                );
                cancelled = outcome.cancelled;
                error = outcome.error;
                if cancelled || error.is_some() {
                    break;
                }
                let decisive = plan
                    .iter()
                    .zip(&matches[match_start..])
                    .map(|(pairing, summary)| TournamentResult {
                        pairing: *pairing,
                        white_score: knockout_score(summary, &participants, *pairing),
                    })
                    .collect::<Vec<_>>();
                match knockout_advancers(&participants, &plan, &decisive) {
                    Ok(next) => participants = next,
                    Err(knockout_error) => {
                        error = Some(knockout_error);
                        break;
                    }
                }
                round += 1;
            }
        }
    }

    let standings = standings(&entrants(&engines), config.format, &game_results);
    if cancelled {
        emit(TournamentEvent::Cancelled {
            standings: standings.clone(),
            game_results: game_results.clone(),
        });
    }
    TournamentSummary {
        format: config.format,
        engines,
        matches,
        standings,
        game_results,
        cancelled,
        error,
    }
}

struct PlanOutcome {
    cancelled: bool,
    error: Option<String>,
}

fn match_game_key_prefix(match_index: usize) -> String {
    format!("m{match_index}-")
}

/// Play every pairing of `plan` on `concurrency` boards.
fn execute_plan(
    engines: &[TournamentEngine],
    config: &TournamentConfig,
    plan: &[Pairing],
    matches: &mut Vec<MatchSummary>,
    game_results: &mut Vec<TournamentResult>,
    cancel: &AtomicBool,
    on_event: &Option<TournamentProgress>,
) -> PlanOutcome {
    // Later rounds of these formats are paired from the earlier results, so a
    // finished match is read back from its checkpoint instead of being left out.
    let needs_every_result = matches!(
        config.format,
        TournamentFormat::Swiss | TournamentFormat::Knockout
    );
    let first_index = matches.len() + 1;
    let jobs = plan
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, pairing)| needs_every_result || !config.completed_pairings.contains(pairing))
        // The number of a match picks its opening and its file, so it must not depend on what
        // was finished before a resume.
        .map(|(offset, pairing)| (first_index + offset, pairing))
        .collect::<Vec<_>>();
    let total = plan.len();
    let workers = config.match_config.concurrency.clamp(1, jobs.len().max(1));
    let next_job = AtomicUsize::new(0);
    let played = Mutex::new(Vec::with_capacity(jobs.len()));
    let results = Mutex::new(std::mem::take(game_results));
    let boards = config.match_config.concurrency;
    std::thread::scope(|scope| {
        let (next_job, jobs, played, results) = (&next_job, &jobs, &played, &results);
        for worker in 0..workers {
            // Every board belongs to one pairing at a time, and a pairing may have several.
            let own = (boards / workers + usize::from(worker < boards % workers))
                .clamp(1, config.match_config.pairs.max(1));
            scope.spawn(move || {
                while !cancel.load(Ordering::Acquire) {
                    let Some(&(index, pairing)) =
                        jobs.get(next_job.fetch_add(1, Ordering::Relaxed))
                    else {
                        break;
                    };
                    let summary = play_pairing(
                        engines, config, index, total, own, pairing, results, on_event,
                    );
                    lock_recover(played).push((index, summary));
                }
            });
        }
    });
    let mut played = played.into_inner().unwrap_or_else(|e| e.into_inner());
    // Boards finish out of order, and a knockout reads the winners in plan order.
    played.sort_unstable_by_key(|(index, _)| *index);
    matches.extend(played.into_iter().map(|(_, summary)| summary));
    *game_results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    PlanOutcome {
        cancelled: cancel.load(Ordering::Acquire),
        error: None,
    }
}

#[expect(clippy::too_many_arguments)]
fn play_pairing(
    engines: &[TournamentEngine],
    config: &TournamentConfig,
    index: usize,
    total: usize,
    boards: usize,
    pairing: Pairing,
    results: &Mutex<Vec<TournamentResult>>,
    on_event: &Option<TournamentProgress>,
) -> MatchSummary {
    let emit = |event: TournamentEvent| {
        if let Some(callback) = on_event.as_ref() {
            callback(event);
        }
    };
    let candidate = &engines[pairing.white].engine;
    let reference = &engines[pairing.black].engine;
    emit(TournamentEvent::MatchStarted {
        index,
        total: total.max(index),
        round: pairing.round,
        white: candidate.name.clone(),
        black: reference.name.clone(),
    });
    let mut match_config = config.match_config.clone();
    match_config.concurrency = boards;
    match_config.opening_offset = match_config
        .opening_offset
        .saturating_add((index - 1).saturating_mul(match_config.pairs));
    match_config.reference_elo = engines[pairing.black].established_elo;
    match_config.game_key_prefix = match_game_key_prefix(index);
    match_config.checkpoint_path = config.checkpoint_directory.as_ref().map(|directory| {
        directory.join(format!(
            "{index:02}-{}-vs-{}.jsonl",
            safe_name(&candidate.name),
            safe_name(&reference.name)
        ))
    });
    if let Some(callback) = on_event.clone() {
        let round = pairing.round;
        match_config.game_progress = Some(Arc::new(move |event| {
            callback(TournamentEvent::from_game(event, index, round));
        }));
    }
    let recorded = match_config
        .checkpoint_path
        .as_deref()
        .and_then(|path| recorded_match(path, candidate, reference, &match_config));
    let kept = match_config
        .checkpoint_path
        .as_deref()
        .filter(|_| recorded.is_none())
        .and_then(|path| {
            kept_match(
                path,
                candidate,
                reference,
                config.openings.as_deref(),
                &match_config,
            )
        });
    if let Some(kept) = kept {
        emit(TournamentEvent::GamesKept {
            match_index: index,
            games: games_from_match(&kept, index, pairing.round),
        });
    }
    let summary = recorded.unwrap_or_else(|| {
        // Isolate engine/process failures: never let a panic abort the tournament.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_match(
                candidate.clone(),
                reference.clone(),
                config.openings.clone(),
                match_config.clone(),
            )
        })) {
            Ok(summary) => ensure_scored_match(summary, candidate, reference),
            Err(_) => forfeit_match_summary(
                candidate,
                reference,
                &match_config,
                FailedEngine::Candidate,
                "match panicked; awarded forfeit loss to white/candidate and continued",
            ),
        }
    });
    let games = games_from_match(&summary, index, pairing.round);
    if games.is_empty() {
        return summary;
    }
    let game_results = {
        let mut results = lock_recover(results);
        append_game_results(pairing, &summary, &mut results);
        results.clone()
    };
    let white_points = summary.scores.wins as f64 + summary.scores.draws as f64 * 0.5;
    emit(TournamentEvent::MatchFinished {
        index,
        total: total.max(index),
        round: pairing.round,
        white: summary.candidate.clone(),
        black: summary.reference.clone(),
        white_points,
        black_points: summary.scores.games() as f64 - white_points,
        // Engine failures become scored forfeits: surface as a note, do not abort.
        error: summary.error.as_ref().map(|error| {
            format!(
                "{} vs {}: {}. The rest of the event goes on.",
                summary.candidate,
                summary.reference,
                short_reason(error)
            )
        }),
        standings: standings(&entrants(engines), config.format, &game_results),
        game_results,
        games,
    });
    summary
}

fn entrants(engines: &[TournamentEngine]) -> Vec<Entrant> {
    engines
        .iter()
        .enumerate()
        .map(|(index, engine)| Entrant {
            id: index.to_string(),
            name: engine.engine.name.clone(),
            seed_elo: engine.established_elo,
        })
        .collect()
}

fn knockout_score(summary: &MatchSummary, participants: &[usize], pairing: Pairing) -> f64 {
    let games = summary.scores.games() as f64;
    let points = summary.scores.wins as f64 + summary.scores.draws as f64 * 0.5;
    if points > games * 0.5 {
        1.0
    } else if points < games * 0.5 {
        0.0
    } else if participants
        .iter()
        .position(|entrant| *entrant == pairing.white)
        < participants
            .iter()
            .position(|entrant| *entrant == pairing.black)
    {
        1.0
    } else {
        0.0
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

fn ensure_compatible_time_control(engines: &[TournamentEngine], config: &mut MatchConfig) {
    if config.clock.is_some() {
        config.move_time = None;
        config.nodes_per_move = 0;
        return;
    }
    if engines
        .iter()
        .all(|engine| engine.search_limits.fixed_nodes)
        && config.move_time.is_none()
    {
        return;
    }
    if engines.iter().all(|engine| engine.search_limits.move_time) {
        config
            .move_time
            .get_or_insert(std::time::Duration::from_millis(100));
        return;
    }
    config.move_time = None;
    config.nodes_per_move = 0;
    config.max_depth = config.max_depth.clamp(1, 10);
}

fn append_game_results(
    pairing: Pairing,
    summary: &MatchSummary,
    results: &mut Vec<TournamentResult>,
) {
    for game in summary.pairs.iter().flat_map(PairRecord::games) {
        if !game.termination.is_scored() {
            continue;
        }
        results.push(TournamentResult {
            pairing: if game.candidate_white {
                pairing
            } else {
                Pairing {
                    round: pairing.round,
                    white: pairing.black,
                    black: pairing.white,
                }
            },
            white_score: game.white_score(),
        });
    }
}

pub fn sanitized_engine_stem(name: &str) -> String {
    safe_name(name)
}

fn safe_name(name: &str) -> String {
    let sanitized = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '-'
            }
        })
        .collect::<String>();
    sanitized.trim_matches('-').to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::super::runner::{EngineTelemetry, GameRecord, PairRecord, Termination};
    use super::super::stats::GameOutcome;
    use super::*;

    #[test]
    fn parallel_pairings_get_distinct_live_board_prefixes() {
        assert_eq!(match_game_key_prefix(1), "m1-");
        assert_ne!(match_game_key_prefix(1), match_game_key_prefix(2));
        assert_ne!(
            crate::strength::progress_game_key(&match_game_key_prefix(1), 0, true),
            crate::strength::progress_game_key(&match_game_key_prefix(2), 0, true)
        );
    }

    /// An engine that shakes hands and then runs `on_go` for every search.
    #[cfg(unix)]
    fn scripted_engine(directory: &std::path::Path, name: &str, on_go: &str) -> TournamentEngine {
        use std::os::unix::fs::PermissionsExt;
        let path = directory.join(name);
        std::fs::write(
            &path,
            format!(
                "#!/bin/sh\nwhile read -r line; do\ncase \"$line\" in\n\
                 uci) echo uciok ;;\nisready) echo readyok ;;\n\
                 go*) {on_go} ;;\nstop) echo 'bestmove 0000' ;;\nquit) exit 0 ;;\n\
                 esac\ndone\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        TournamentEngine {
            engine: EngineSpec::new(path),
            established_elo: None,
            search_limits: SearchLimitSupport::STANDARD,
        }
    }

    #[cfg(unix)]
    fn scripted_event(
        name: &str,
        on_go: [&str; 3],
        on_event: impl Fn(&TournamentEvent, &AtomicBool) + Send + Sync + 'static,
    ) -> TournamentSummary {
        let directory =
            std::env::temp_dir().join(format!("mujrim-event-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let engines = ["one", "two", "three"]
            .into_iter()
            .zip(on_go)
            .map(|(name, script)| scripted_engine(&directory, name, script))
            .collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let summary = run_tournament_with_control(
            engines,
            TournamentConfig {
                match_config: MatchConfig {
                    pairs: 1,
                    concurrency: 2,
                    max_match_memory_mb: 4096,
                    ..MatchConfig::default()
                },
                checkpoint_directory: Some(directory.join("checkpoints")),
                ..TournamentConfig::default()
            },
            cancel,
            Some(Arc::new(move |event| on_event(&event, &flag))),
        );
        for (_, checkpoint) in
            super::super::runner::scan_duel_checkpoints(&directory.join("checkpoints"))
        {
            assert!(checkpoint.pairs.iter().all(PairRecord::is_complete));
            assert!(checkpoint.stopped_pairs.is_empty());
        }
        std::fs::remove_dir_all(&directory).unwrap();
        summary
    }

    #[cfg(unix)]
    #[test]
    fn stopping_before_a_game_ends_scores_nothing() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&events);
        let summary = scripted_event("stop", [":"; 3], move |event, cancel| {
            if let TournamentEvent::GameStarted { .. } = event {
                cancel.store(true, Ordering::Release);
            }
            log.lock().unwrap().push(event.clone());
        });
        assert!(summary.cancelled);
        assert!(
            summary.game_results.is_empty(),
            "{:?}",
            summary.game_results
        );
        assert!(games_from_summary(&summary).is_empty());
        for standing in &summary.standings {
            assert_eq!((standing.played, standing.points), (0, 0.0));
            assert!(standing.performance.is_none());
        }
        for event in events.lock().unwrap().iter() {
            match event {
                TournamentEvent::GameFinished { termination, .. } => {
                    assert_eq!(*termination, Termination::Aborted);
                }
                TournamentEvent::MatchFinished { .. } => panic!("no match was finished"),
                _ => {}
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_crash_is_a_forfeit_with_its_reason() {
        let summary = scripted_event("crash", ["exit 1"; 3], |_, _| {});
        assert!(!summary.cancelled);
        let games = games_from_summary(&summary);
        assert_eq!(games.len(), 6);
        for game in &games {
            assert_eq!(game.white_score, 0.0, "the engine to move first crashed");
            assert!(
                matches!(&game.termination, Termination::Forfeit(reason) if !reason.is_empty())
            );
        }
        // Results stay in schedule order however the boards finish.
        let played = summary
            .matches
            .iter()
            .map(|summary| (summary.candidate.as_str(), summary.reference.as_str()))
            .collect::<Vec<_>>();
        let names = ["one", "two", "three"];
        let planned = schedule(3, TournamentFormat::RoundRobin)
            .into_iter()
            .map(|pairing| (names[pairing.white], names[pairing.black]))
            .collect::<Vec<_>>();
        assert_eq!(played, planned);
    }

    /// Plays an event of three scripted engines in a folder of its own.
    #[cfg(unix)]
    fn event_in(
        directory: &std::path::Path,
        on_go: [&str; 3],
        config: TournamentConfig,
        on_event: impl Fn(&TournamentEvent) + Send + Sync + 'static,
    ) -> TournamentSummary {
        std::fs::create_dir_all(directory).unwrap();
        let engines = ["one", "two", "three"]
            .into_iter()
            .zip(on_go)
            .map(|(name, script)| scripted_engine(directory, name, script))
            .collect();
        run_tournament_with_control(
            engines,
            TournamentConfig {
                match_config: MatchConfig {
                    pairs: 1,
                    max_match_memory_mb: 4096,
                    ..config.match_config
                },
                checkpoint_directory: Some(directory.join("checkpoints")),
                ..config
            },
            Arc::new(AtomicBool::new(false)),
            Some(Arc::new(move |event| on_event(&event))),
        )
    }

    #[cfg(unix)]
    fn event_directory(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("mujrim-event-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        directory
    }

    #[cfg(unix)]
    #[test]
    fn a_resumed_pairing_keeps_its_number() {
        let directory = event_directory("number");
        let plan = schedule(3, TournamentFormat::RoundRobin);
        let started = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&started);
        event_in(
            &directory,
            ["exit 1"; 3],
            TournamentConfig {
                completed_pairings: plan[..2].to_vec(),
                ..TournamentConfig::default()
            },
            move |event| {
                if let TournamentEvent::MatchStarted { index, .. } = event {
                    log.lock().unwrap().push(*index);
                }
            },
        );
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(*started.lock().unwrap(), [3]);
    }

    #[cfg(unix)]
    #[test]
    fn a_finished_knockout_match_survives_a_rebuilt_engine() {
        let directory = event_directory("rebuilt");
        let knockout = || TournamentConfig {
            format: TournamentFormat::Knockout,
            ..TournamentConfig::default()
        };
        let first = event_in(&directory, ["exit 1"; 3], knockout(), |_| {});
        // Longer programs under the same names, as after an update.
        let second = event_in(&directory, ["exit 1; true"; 3], knockout(), |event| {
            assert!(
                !matches!(event, TournamentEvent::GameStarted { .. }),
                "nothing is left to play"
            );
        });
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(first.matches.len(), 2);
        assert_eq!(second.matches.len(), 2);
        assert!(second.error.is_none());
        for (before, after) in first.matches.iter().zip(&second.matches) {
            assert_eq!(before.scores, after.scores);
            assert_eq!(after.resumed_pairs, 1);
            assert!(after.error.is_none(), "{:?}", after.error);
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_interrupted_match_goes_on_after_its_finished_pairs() {
        let directory = event_directory("goes-on");
        std::fs::create_dir_all(&directory).unwrap();
        let build = |script| ["one", "two"].map(|name| scripted_engine(&directory, name, script));
        // Counts the games kept, the games started and the games of the finished match.
        let play = |engines: &[TournamentEngine], pairs: usize| {
            let counts = Arc::new([const { AtomicUsize::new(0) }; 3]);
            let seen = Arc::clone(&counts);
            run_tournament_with_control(
                engines.to_vec(),
                TournamentConfig {
                    match_config: MatchConfig {
                        pairs,
                        early_stop: false,
                        ..MatchConfig::default()
                    },
                    checkpoint_directory: Some(directory.join("checkpoints")),
                    ..TournamentConfig::default()
                },
                Arc::new(AtomicBool::new(false)),
                Some(Arc::new(move |event| {
                    let (slot, games) = match event {
                        TournamentEvent::GamesKept { games, .. } => (0, games.len()),
                        TournamentEvent::GameStarted { .. } => (1, 1),
                        TournamentEvent::MatchFinished { games, .. } => (2, games.len()),
                        _ => return,
                    };
                    seen[slot].fetch_add(games, Ordering::SeqCst);
                })),
            );
            counts.each_ref().map(|count| count.load(Ordering::SeqCst))
        };
        let engines = build("exit 1");
        assert_eq!(play(&engines, 2), [0, 4, 4]);
        assert_eq!(play(&engines, 4), [4, 4, 8]);
        // Another program must not inherit half a match. The old file stays beside the new one.
        let rebuilt = build("exit 1; true");
        assert_eq!(play(&rebuilt, 5), [0, 10, 10]);
        let files = std::fs::read_dir(directory.join("checkpoints"))
            .unwrap()
            .count();
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(files, 2);
    }

    #[cfg(unix)]
    #[test]
    fn stopping_one_game_leaves_the_other_boards_alone() {
        let directory = event_directory("one-game");
        let stops = Arc::new(crate::strength::GameStops::default());
        let events = Arc::new(Mutex::new((Vec::new(), Vec::new())));
        let (log, control) = (Arc::clone(&events), Arc::clone(&stops));
        event_in(
            &directory,
            // The first engine never answers, so its games go on until they are stopped.
            [":", "exit 1", "exit 1"],
            TournamentConfig {
                match_config: MatchConfig {
                    game_stops: Some(Arc::clone(&stops)),
                    concurrency: 3,
                    ..MatchConfig::default()
                },
                ..TournamentConfig::default()
            },
            move |event| match event {
                TournamentEvent::GameStarted {
                    game_key, white, ..
                } if white == "one" => {
                    log.lock().unwrap().0.push(game_key.clone());
                    assert!(control.stop(game_key));
                }
                TournamentEvent::GameFinished {
                    game_key,
                    termination,
                    ..
                } => log
                    .lock()
                    .unwrap()
                    .1
                    .push((game_key.clone(), termination.clone())),
                _ => {}
            },
        );
        std::fs::remove_dir_all(&directory).unwrap();
        let (stopped, finished) = &*events.lock().unwrap();
        assert!(!stopped.is_empty() && finished.len() > stopped.len());
        for (key, termination) in finished {
            assert_eq!(
                *termination == Termination::Aborted,
                stopped.contains(key),
                "{key}: {termination:?}"
            );
        }
        assert!(
            !stops.stop(&stopped[0]),
            "a finished game cannot be stopped"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_match_of_two_engines_uses_every_board() {
        let directory = event_directory("boards");
        let engines = ["one", "two"].map(|name| scripted_engine_in(&directory, name));
        let (running, most) = (AtomicUsize::new(0), Arc::new(AtomicUsize::new(0)));
        let seen = Arc::clone(&most);
        run_tournament_with_control(
            engines.to_vec(),
            TournamentConfig {
                match_config: MatchConfig {
                    pairs: 4,
                    concurrency: 3,
                    max_match_memory_mb: 4096,
                    ..MatchConfig::default()
                },
                ..TournamentConfig::default()
            },
            Arc::new(AtomicBool::new(false)),
            Some(Arc::new(move |event| match event {
                TournamentEvent::GameStarted { .. } => {
                    let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                    seen.fetch_max(now, Ordering::SeqCst);
                }
                TournamentEvent::GameFinished { .. } => {
                    running.fetch_sub(1, Ordering::SeqCst);
                }
                _ => {}
            })),
        );
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(most.load(Ordering::SeqCst), 3);
    }

    /// An engine that dies half a second into its first search.
    #[cfg(unix)]
    fn scripted_engine_in(directory: &std::path::Path, name: &str) -> TournamentEngine {
        std::fs::create_dir_all(directory).unwrap();
        scripted_engine(directory, name, "sleep 0.5; exit 1")
    }

    #[test]
    fn an_event_that_needs_too_much_memory_says_so_before_it_starts() {
        let engine = TournamentEngine {
            engine: EngineSpec::new(PathBuf::from("/no/such/engine")),
            established_elo: None,
            search_limits: SearchLimitSupport::STANDARD,
        };
        let summary = run_tournament(
            vec![engine.clone(), engine],
            TournamentConfig {
                match_config: MatchConfig {
                    concurrency: 64,
                    ..MatchConfig::default()
                },
                ..TournamentConfig::default()
            },
        );
        assert!(summary.matches.is_empty());
        assert!(summary.error.is_some_and(|error| error.contains("MiB")));
    }

    #[test]
    fn tournament_defaults_are_safe_and_complete() {
        let config = TournamentConfig::default();
        assert_eq!(config.match_config.concurrency, 1);
        assert_eq!(config.match_config.max_engine_memory_mb, 384);
        assert_eq!(config.match_config.max_match_memory_mb, 768);
        assert!(!config.match_config.early_stop);
        assert_eq!(config.format, TournamentFormat::RoundRobin);
    }

    #[test]
    fn missing_engine_binaries_forfeit_and_the_event_continues() {
        let engines = vec![
            TournamentEngine {
                engine: EngineSpec::new(PathBuf::from("/no/such/mujrim-tournament-a")),
                established_elo: None,
                search_limits: SearchLimitSupport::STANDARD,
            },
            TournamentEngine {
                engine: EngineSpec::new(PathBuf::from("/no/such/mujrim-tournament-b")),
                established_elo: None,
                search_limits: SearchLimitSupport::STANDARD,
            },
        ];
        let match_config = MatchConfig {
            pairs: 1,
            concurrency: 1,
            hash_mb: 16,
            engine_threads: 1,
            max_engine_memory_mb: 256,
            max_match_memory_mb: 512,
            max_plies: 2,
            nodes_per_move: 1,
            read_timeout: std::time::Duration::from_secs(2),
            early_stop: false,
            ..MatchConfig::default()
        };
        let summary = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_tournament(
                engines,
                TournamentConfig {
                    match_config,
                    checkpoint_directory: None,
                    format: TournamentFormat::RoundRobin,
                    swiss_rounds: None,
                    ..TournamentConfig::default()
                },
            )
        }))
        .expect("a missing engine must forfeit, not abort the tournament");
        assert_eq!(summary.matches.len(), 1);
        assert!(summary.matches[0].scores.games() >= 1);
        assert!(summary.matches[0].error.is_some());
        assert!(!summary.cancelled);
    }

    #[test]
    fn checkpoint_names_are_filesystem_safe() {
        assert_eq!(safe_name("Stockfish 18 / AVX2"), "stockfish-18---avx2");
    }

    #[test]
    fn six_engines_produce_fifteen_paired_matches() {
        assert_eq!(schedule(6, TournamentFormat::RoundRobin).len(), 15);
    }

    #[test]
    fn depth_only_engines_select_safe_depth_play() {
        let engines = vec![TournamentEngine {
            engine: EngineSpec::new(PathBuf::from("ethereal.exe")),
            established_elo: None,
            search_limits: SearchLimitSupport::DEPTH_ONLY,
        }];
        let mut config = MatchConfig::default();
        ensure_compatible_time_control(&engines, &mut config);
        assert_eq!(config.move_time, None);
        assert_eq!(config.nodes_per_move, 0);
        assert_eq!(config.max_depth, 10);
    }

    #[test]
    fn clock_time_control_is_preserved() {
        let engines = vec![TournamentEngine {
            engine: EngineSpec::new(PathBuf::from("stockfish.exe")),
            established_elo: None,
            search_limits: SearchLimitSupport::STANDARD,
        }];
        let mut config = MatchConfig {
            clock: Some(crate::strength::MatchClock {
                initial: std::time::Duration::from_secs(180),
                increment: std::time::Duration::from_secs(2),
                bonus_after_moves: 40,
                bonus: std::time::Duration::from_secs(180),
            }),
            nodes_per_move: 20_000,
            move_time: Some(std::time::Duration::from_millis(100)),
            ..MatchConfig::default()
        };
        ensure_compatible_time_control(&engines, &mut config);
        assert!(config.clock.is_some());
        assert!(config.move_time.is_none());
        assert_eq!(config.nodes_per_move, 0);
    }

    #[test]
    fn games_from_match_emits_both_color_swapped_boards() {
        use crate::strength::runner::{GameRecord, PairRecord, Termination};
        use crate::strength::stats::{GameOutcome, PairCount, ScoreCount, SprtDecision};
        use std::time::Duration;

        let game = |moves: &[&str], outcome: GameOutcome, candidate_white: bool| GameRecord {
            candidate_white,
            outcome,
            termination: Termination::MaxPlies,
            plies: moves.len(),
            nodes: 0,
            elapsed: Duration::ZERO,
            candidate_telemetry: Default::default(),
            reference_telemetry: Default::default(),
            leftover: Default::default(),
            moves: moves.iter().map(|uci| (*uci).to_owned()).collect(),
        };
        let summary = MatchSummary {
            candidate: "Alpha".into(),
            reference: "Beta".into(),
            pairs: vec![PairRecord {
                index: 0,
                candidate_white: game(&["e2e4", "e7e5"], GameOutcome::Win, true),
                candidate_black: game(&["d2d4", "d7d5"], GameOutcome::Draw, false),
            }],
            scores: ScoreCount {
                wins: 1,
                draws: 1,
                losses: 0,
            },
            pair_counts: PairCount::default(),
            elo_delta: 0.0,
            elo_low: 0.0,
            elo_high: 0.0,
            llr: 0.0,
            sprt_decision: SprtDecision::Continue,
            total_nodes: 0,
            elapsed: Duration::ZERO,
            error: None,
            reference_elo: None,
            config: MatchConfig::default(),
            opening_count: 1,
            opening_fingerprint: "test".into(),
            resumed_pairs: 0,
        };
        let games = games_from_match(&summary, 3, 2);
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].white, "Alpha");
        assert_eq!(games[0].black, "Beta");
        assert_eq!(games[0].white_score, 1.0);
        assert_eq!(games[0].moves, vec!["e2e4".to_owned(), "e7e5".to_owned()]);
        assert_eq!(games[1].white, "Beta");
        assert_eq!(games[1].black, "Alpha");
        assert_eq!(games[1].white_score, 0.5);
        assert_eq!(games[0].match_index, 3);
        assert_eq!(games[0].round, 2);
    }

    #[test]
    fn cancel_flag_stops_before_any_match_when_prearmed() {
        let cancel = Arc::new(AtomicBool::new(true));
        let engines = vec![
            TournamentEngine {
                engine: EngineSpec::new(PathBuf::from("alpha.exe")),
                established_elo: None,
                search_limits: SearchLimitSupport::STANDARD,
            },
            TournamentEngine {
                engine: EngineSpec::new(PathBuf::from("beta.exe")),
                established_elo: None,
                search_limits: SearchLimitSupport::STANDARD,
            },
        ];
        let summary = run_tournament_with_control(
            engines,
            TournamentConfig {
                match_config: MatchConfig {
                    pairs: 1,
                    nodes_per_move: 1,
                    ..MatchConfig::default()
                },
                ..TournamentConfig::default()
            },
            cancel,
            None,
        );
        assert!(summary.cancelled);
        assert!(summary.matches.is_empty());
    }

    #[test]
    fn reconstruct_skips_incomplete_pairings_and_maps_stems() {
        let finished = DuelCheckpoint {
            candidate_path: PathBuf::from("/engines/mujrim-sf"),
            reference_path: PathBuf::from("/engines/akimbo"),
            opening_fingerprint: String::new(),
            stopped_pairs: Vec::new(),
            names: None,
            pairs: vec![PairRecord {
                index: 0,
                candidate_white: GameRecord {
                    candidate_white: true,
                    outcome: GameOutcome::Win,
                    termination: Termination::Checkmate,
                    plies: 2,
                    nodes: 8,
                    elapsed: std::time::Duration::from_millis(4),
                    candidate_telemetry: EngineTelemetry::default(),
                    reference_telemetry: EngineTelemetry::default(),
                    leftover: Default::default(),
                    moves: vec!["e2e4".into(), "e7e5".into()],
                },
                candidate_black: GameRecord {
                    candidate_white: false,
                    outcome: GameOutcome::Draw,
                    termination: Termination::DrawRule,
                    plies: 4,
                    nodes: 8,
                    elapsed: std::time::Duration::from_millis(4),
                    candidate_telemetry: EngineTelemetry::default(),
                    reference_telemetry: EngineTelemetry::default(),
                    leftover: Default::default(),
                    moves: vec!["d2d4".into(), "d7d5".into()],
                },
            }],
        };
        let incomplete = DuelCheckpoint {
            candidate_path: PathBuf::from("/engines/akimbo"),
            reference_path: PathBuf::from("/engines/mujrim-sf"),
            opening_fingerprint: String::new(),
            stopped_pairs: Vec::new(),
            names: None,
            pairs: Vec::new(),
        };
        let roster = vec!["Akimbo".into(), "Mujrim SF".into()];
        assert_eq!(
            infer_games_per_encounter(std::slice::from_ref(&finished)),
            1
        );
        let rebuilt = reconstruct_tournament(
            &roster,
            TournamentFormat::DoubleRoundRobin,
            &[finished.clone(), incomplete.clone()],
            1,
        );
        assert_eq!(rebuilt.completed_pairings.len(), 1);
        assert_eq!(rebuilt.games.len(), 2);
        assert_eq!(rebuilt.results.len(), 2);
        assert_eq!(rebuilt.games[0].white, "Mujrim SF");
        assert_eq!(
            infer_event_concurrency(&[finished, incomplete.clone()], 1),
            0,
            "a single unfinished pairing is not a simul"
        );
        let live = vec![
            DuelCheckpoint {
                stopped_pairs: Vec::new(),
                names: None,
                pairs: Vec::new(),
                ..incomplete
            };
            15
        ];
        assert_eq!(infer_event_concurrency(&live, 2), 15);
    }
}
