//! Live tournament progress snapshot shared between the worker and UI.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::palette::Tone;

use mujrim_benchmarker::strength::{GameStops, TournamentGameSnapshot};
use mujrim_study::rating::{EventElo, event_elo};
use mujrim_study::tournament::{Standing, Termination, TournamentFormat, TournamentResult};

#[derive(Clone, Debug, PartialEq)]
pub struct StandingRow {
    pub rank: usize,
    pub name: String,
    pub played: usize,
    pub wins: usize,
    pub draws: usize,
    pub losses: usize,
    pub points: f64,
    /// Rounds without an opponent, each of which gave a point.
    pub byes: usize,
    /// Rating against the field of this event.
    pub elo: EventElo,
}

impl StandingRow {
    /// "2½ / 4": the points, and how many games and byes they come from.
    pub fn score(&self) -> String {
        let points = super::crosstable::points_text(self.points);
        format!("{points} / {}", self.played + self.byes)
    }

    /// "+2 =1 −1", with the byes behind it.
    pub fn record(&self) -> String {
        let byes = match self.byes {
            0 => String::new(),
            1 => " · 1 bye".to_owned(),
            byes => format!(" · {byes} byes"),
        };
        format!("+{} ={} −{}{byes}", self.wins, self.draws, self.losses)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThinkingLine {
    pub multipv: u32,
    pub score_cp: i32,
    pub pv: Vec<String>,
}

/// In-progress game board for the live arena.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveGameBoard {
    pub game_key: String,
    pub match_index: usize,
    pub round: usize,
    pub white: String,
    pub black: String,
    pub initial_fen: String,
    pub position_fen: String,
    pub moves: Vec<String>,
    pub last_uci: String,
    pub score_cp: i32,
    pub depth: i32,
    pub nodes: u64,
    pub white_clock_ms: Option<u64>,
    pub black_clock_ms: Option<u64>,
    pub clock_synced_ms: Option<u64>,
    pub pv: Vec<String>,
    pub multipv_lines: Vec<ThinkingLine>,
}

impl LiveGameBoard {
    pub fn paint_fen(&self) -> &str {
        if !self.position_fen.is_empty() {
            &self.position_fen
        } else if !self.initial_fen.is_empty() {
            &self.initial_fen
        } else {
            mujrim_study::opening::START_FEN
        }
    }

    /// Clocks stay frozen until an engine is actually thinking or a ply exists.
    /// `GameStarted` used to start White's countdown during NNUE/weights load.
    pub fn clocks_should_tick(&self) -> bool {
        self.nodes > 0
            || self.depth > 0
            || !self.last_uci.is_empty()
            || !self.moves.is_empty()
            || !self.pv.is_empty()
    }
}

/// Replayable tournament game for the hub board viewer.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayedGame {
    pub id: usize,
    pub match_index: usize,
    pub round: usize,
    pub white: String,
    pub black: String,
    pub white_score: f64,
    pub initial_fen: String,
    pub moves: Vec<String>,
    pub termination: Option<Termination>,
}

impl PlayedGame {
    pub fn from_snapshot(id: usize, snapshot: TournamentGameSnapshot) -> Self {
        Self {
            id,
            match_index: snapshot.match_index,
            round: snapshot.round,
            white: snapshot.white,
            black: snapshot.black,
            white_score: snapshot.white_score,
            initial_fen: snapshot.initial_fen,
            moves: snapshot.moves,
            termination: Some(snapshot.termination),
        }
    }

    /// What makes a game the same in the live view and in the record of its match.
    fn record(&self) -> (String, u64, String, Vec<String>) {
        (
            self.white.clone(),
            self.white_score.to_bits(),
            self.initial_fen.clone(),
            self.moves.clone(),
        )
    }

    pub fn is_forfeit(&self) -> bool {
        matches!(self.termination, Some(Termination::Forfeit(_)))
    }

    pub fn result_label(&self) -> &'static str {
        result_label(self.white_score)
    }

    /// How the game ended, as a table shows it.
    pub fn end_text(&self) -> String {
        self.termination
            .as_ref()
            .map_or_else(|| "not recorded".to_owned(), Termination::label)
    }
}

/// The finished games of an event. Copies share them, and their number is counted once.
#[derive(Clone, Debug, Default)]
pub struct PlayedGames {
    games: Arc<Vec<PlayedGame>>,
    unique: usize,
}

impl PlayedGames {
    pub fn push(&mut self, game: PlayedGame) {
        Arc::make_mut(&mut self.games).push(game);
        self.unique = unique_played_game_count(&self.games);
    }
}

impl From<Vec<PlayedGame>> for PlayedGames {
    fn from(games: Vec<PlayedGame>) -> Self {
        Self {
            unique: unique_played_game_count(&games),
            games: Arc::new(games),
        }
    }
}

impl std::ops::Deref for PlayedGames {
    type Target = [PlayedGame];

    fn deref(&self) -> &Self::Target {
        &self.games
    }
}

impl PartialEq for PlayedGames {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.games, &other.games) || self.games == other.games
    }
}

/// Where an event stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventPhase {
    /// No event is open.
    None,
    Running,
    Paused,
    /// The games on the boards are being given up.
    Stopping,
    /// Left before its end, and able to go on.
    Interrupted,
    Stopped,
    Finished,
}

impl EventPhase {
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "No event",
            Self::Running => "Running",
            Self::Paused => "Paused",
            Self::Stopping => "Stopping",
            Self::Interrupted => "Interrupted",
            Self::Stopped => "Stopped",
            Self::Finished => "Finished",
        }
    }

    pub const fn tone(self) -> Tone {
        match self {
            Self::Running => Tone::Running,
            Self::Finished => Tone::Done,
            Self::None | Self::Paused | Self::Stopping | Self::Interrupted | Self::Stopped => {
                Tone::Paused
            }
        }
    }

    /// Engines are busy with this event.
    pub const fn is_live(self) -> bool {
        matches!(self, Self::Running | Self::Paused | Self::Stopping)
    }
}

/// How fast the games of this sitting come in. Pauses do not count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pace {
    games_before: usize,
    spent_ms: u64,
    since_ms: Option<u64>,
}

impl Pace {
    pub fn starting(games_before: usize, now_ms: u64) -> Self {
        Self {
            games_before,
            spent_ms: 0,
            since_ms: Some(now_ms),
        }
    }

    fn stop(&mut self, now_ms: u64) {
        self.spent_ms = self.spent(now_ms);
        self.since_ms = None;
    }

    fn go_on(&mut self, now_ms: u64) {
        self.since_ms.get_or_insert(now_ms);
    }

    fn spent(&self, now_ms: u64) -> u64 {
        self.spent_ms
            + self
                .since_ms
                .map_or(0, |since| now_ms.saturating_sub(since))
    }

    /// The time `left` games will take, once `played` games tell something about it.
    fn time_for(&self, left: usize, played: usize, now_ms: u64) -> Option<Duration> {
        let games = u64::try_from(played.checked_sub(self.games_before)?).ok()?;
        let each = self.spent(now_ms).checked_div(games)?;
        Some(Duration::from_millis(
            each.saturating_mul(u64::try_from(left).ok()?),
        ))
    }
}

#[derive(Clone, Debug, Default)]
pub struct LiveTournamentSnapshot {
    pub running: bool,
    pub format_label: String,
    pub engine_names: Vec<String>,
    pub total_matches: usize,
    pub completed_matches: usize,
    pub current_white: String,
    pub current_black: String,
    pub current_round: usize,
    pub standings: Vec<StandingRow>,
    pub game_results: Vec<TournamentResult>,
    pub played_games: PlayedGames,
    pub live_games: Vec<LiveGameBoard>,
    pub cancelled: bool,
    pub finished: bool,
    pub paused: bool,
    pub stopping: bool,
    pub games_per_encounter: u32,
    pub status_line: String,
    pub error: Option<String>,
    pub pace: Pace,
}

/// Each encounter plays `games_per_encounter` color-swapped pairs (two games each).
pub const GAMES_PER_ENCOUNTER_PAIR: usize = 2;

pub fn games_per_match(games_per_encounter: u32) -> usize {
    (games_per_encounter.max(1) as usize).saturating_mul(GAMES_PER_ENCOUNTER_PAIR)
}

/// Tells copies of one game apart from separate games that look the same.
///
/// Two copies of a game share every move. Games forfeited before the first move
/// all look alike, so those are numbered in the order they appear.
#[derive(Default)]
pub struct GameKeys {
    unplayed: BTreeMap<GameKey, usize>,
}

pub type GameKey = (String, String, String, String, u64, usize);

impl GameKeys {
    pub fn key(
        &mut self,
        white: &str,
        black: &str,
        initial_fen: &str,
        moves: &[String],
        white_score: f64,
    ) -> GameKey {
        let mut key = (
            white.to_owned(),
            black.to_owned(),
            initial_fen.to_owned(),
            moves.join(" "),
            white_score.to_bits(),
            0,
        );
        if moves.is_empty() {
            let seen = self.unplayed.entry(key.clone()).or_insert(0);
            key.5 = *seen;
            *seen += 1;
        }
        key
    }

    fn played(&mut self, game: &PlayedGame) -> GameKey {
        self.key(
            &game.white,
            &game.black,
            &game.initial_fen,
            &game.moves,
            game.white_score,
        )
    }
}

fn unique_played_game_count(games: &[PlayedGame]) -> usize {
    let mut keys = GameKeys::default();
    games
        .iter()
        .map(|game| keys.played(game))
        .collect::<BTreeSet<_>>()
        .len()
}

impl LiveTournamentSnapshot {
    pub fn unique_played_count(&self) -> usize {
        self.played_games.unique
    }

    pub fn planned_games(&self) -> usize {
        self.total_matches
            .saturating_mul(games_per_match(self.games_per_encounter))
    }

    pub fn schedule_complete(&self) -> bool {
        let planned = self.planned_games();
        planned > 0 && self.unique_played_count() >= planned
    }

    pub fn remaining_games(&self) -> usize {
        self.planned_games()
            .saturating_sub(self.unique_played_count())
    }

    pub fn progress_fraction(&self) -> f32 {
        match self.planned_games() {
            0 => 0.0,
            planned => (self.unique_played_count() as f32 / planned as f32).clamp(0.0, 1.0),
        }
    }

    /// "5 of 12 games".
    pub fn progress_text(&self) -> String {
        let played = self.unique_played_count();
        match self.planned_games() {
            planned if played < planned => format!("{played} of {planned} games"),
            _ if played == 1 => "1 game".to_owned(),
            _ => format!("{played} games"),
        }
    }

    /// Measured from the games of this sitting. The plan has to do until one is over.
    pub fn time_left(&self, now_ms: u64) -> Option<Duration> {
        self.pace
            .time_for(self.remaining_games(), self.unique_played_count(), now_ms)
    }

    /// Clocks only run while games are being played.
    pub fn clocks_frozen(&self) -> bool {
        self.paused || !self.running
    }

    pub fn phase(&self) -> EventPhase {
        if self.running && self.stopping {
            EventPhase::Stopping
        } else if self.running && self.paused {
            EventPhase::Paused
        } else if self.running {
            EventPhase::Running
        } else if self.cancelled {
            EventPhase::Stopped
        } else if self.finished || self.schedule_complete() {
            EventPhase::Finished
        } else if self.engine_names.is_empty() {
            EventPhase::None
        } else {
            EventPhase::Interrupted
        }
    }

    /// Adds the games of one match, except those that were followed live.
    pub fn append_match(&mut self, match_index: usize, games: Vec<TournamentGameSnapshot>) {
        let mut followed = self
            .played_games
            .iter()
            .filter(|game| game.match_index == match_index)
            .map(PlayedGame::record)
            .collect::<Vec<_>>();
        for game in games {
            let played = PlayedGame::from_snapshot(self.played_games.len(), game);
            let copy = followed.iter().position(|known| *known == played.record());
            if let Some(copy) = copy {
                followed.swap_remove(copy);
            } else {
                self.played_games.push(played);
            }
        }
        self.count_matches();
    }

    fn count_matches(&mut self) {
        self.completed_matches =
            self.unique_played_count() / games_per_match(self.games_per_encounter);
    }

    /// Only its name is kept here.
    fn format(&self) -> TournamentFormat {
        TournamentFormat::ALL
            .into_iter()
            .find(|format| format.to_string() == self.format_label)
            .unwrap_or_default()
    }

    pub fn refresh_standings(&mut self) {
        self.standings =
            standings_from_played(&self.engine_names, self.format(), &self.played_games);
    }

    pub fn game(&self, id: usize) -> Option<&PlayedGame> {
        self.played_games.get(id)
    }

    pub fn upsert_live_game(&mut self, mut board: LiveGameBoard) {
        if board.position_fen.is_empty() {
            board.position_fen = if board.initial_fen.is_empty() {
                mujrim_study::opening::START_FEN.to_owned()
            } else {
                board.initial_fen.clone()
            };
        }
        if let Some(existing) = self
            .live_games
            .iter_mut()
            .find(|game| game.game_key == board.game_key)
        {
            *existing = board;
        } else {
            self.live_games.push(board);
        }
    }

    pub fn copy_arena_from(&mut self, src: &Self) {
        self.running = src.running;
        self.paused = src.paused;
        self.finished = src.finished;
        self.cancelled = src.cancelled;
        self.stopping = src.stopping;
        self.pace = src.pace;
        self.error.clone_from(&src.error);
        self.status_line = src.status_line.clone();
        self.current_round = src.current_round;
        self.current_white = src.current_white.clone();
        self.current_black = src.current_black.clone();
        self.total_matches = src.total_matches;
        self.completed_matches = src.completed_matches;
        self.games_per_encounter = src.games_per_encounter;
        self.engine_names.clone_from(&src.engine_names);
        self.standings.clone_from(&src.standings);
        self.live_games.clone_from(&src.live_games);
        self.played_games.clone_from(&src.played_games);
    }

    #[expect(clippy::too_many_arguments)]
    pub fn apply_ply(
        &mut self,
        game_key: &str,
        ply: usize,
        uci: String,
        score_cp: i32,
        depth: i32,
        nodes: u64,
        moves: Vec<String>,
        white_clock_ms: Option<u64>,
        black_clock_ms: Option<u64>,
    ) {
        if let Some(game) = self
            .live_games
            .iter_mut()
            .find(|game| game.game_key == game_key)
        {
            let previous_len = game.moves.len();
            let incremental = previous_len + 1 == moves.len() && moves.last() == Some(&uci);
            if incremental {
                if let Some(next) = apply_uci_to_fen(game.paint_fen(), &uci) {
                    game.position_fen = next;
                } else {
                    game.position_fen = replay_fen(&game.initial_fen, &moves);
                }
            } else {
                game.position_fen = replay_fen(&game.initial_fen, &moves);
            }
            game.moves = moves;
            game.last_uci = uci;
            game.score_cp = score_cp;
            game.depth = depth;
            game.nodes = nodes;
            if white_clock_ms.is_some() {
                game.white_clock_ms = white_clock_ms;
            }
            if black_clock_ms.is_some() {
                game.black_clock_ms = black_clock_ms;
            }
            if white_clock_ms.is_some() || black_clock_ms.is_some() {
                game.clock_synced_ms = Some(now_unix_ms());
            }
            let _ = ply;
        }
    }

    #[expect(clippy::too_many_arguments)]
    pub fn apply_thinking(
        &mut self,
        game_key: &str,
        score_cp: i32,
        depth: i32,
        nodes: u64,
        pv: Vec<String>,
        multipv_lines: Vec<ThinkingLine>,
        white_clock_ms: Option<u64>,
        black_clock_ms: Option<u64>,
    ) {
        if let Some(game) = self
            .live_games
            .iter_mut()
            .find(|game| game.game_key == game_key)
        {
            // Engines score for the side to move, and the boards show White's view.
            let for_white = if super::layout::live_white_to_move(game) {
                1
            } else {
                -1
            };
            game.score_cp = score_cp * for_white;
            game.depth = depth;
            game.nodes = nodes;
            game.pv = pv;
            game.multipv_lines = multipv_lines;
            for line in &mut game.multipv_lines {
                line.score_cp *= for_white;
            }
            if white_clock_ms.is_some() {
                game.white_clock_ms = white_clock_ms;
            }
            if black_clock_ms.is_some() {
                game.black_clock_ms = black_clock_ms;
            }
            if white_clock_ms.is_some() || black_clock_ms.is_some() {
                game.clock_synced_ms = Some(now_unix_ms());
            }
        }
    }

    /// Move a live game to the results. A stopped game has none and is dropped.
    pub fn finish_live_game(
        &mut self,
        game_key: &str,
        white_score: f64,
        termination: Termination,
        moves: Vec<String>,
    ) {
        if let Some(index) = self
            .live_games
            .iter()
            .position(|game| game.game_key == game_key)
        {
            let live = self.live_games.remove(index);
            if termination.is_scored() {
                self.played_games.push(PlayedGame {
                    id: self.played_games.len(),
                    match_index: live.match_index,
                    round: live.round,
                    white: live.white,
                    black: live.black,
                    white_score,
                    initial_fen: live.initial_fen,
                    moves,
                    termination: Some(termination),
                });
                self.count_matches();
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct LiveTournamentHandle {
    pub cancel: Arc<AtomicBool>,
    pub pause: Arc<AtomicBool>,
    pub game_stops: Arc<GameStops>,
    pub snapshot: Arc<Mutex<LiveTournamentSnapshot>>,
}

impl LiveTournamentHandle {
    pub fn new(format: TournamentFormat) -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            pause: Arc::new(AtomicBool::new(false)),
            game_stops: Arc::default(),
            snapshot: Arc::new(Mutex::new(LiveTournamentSnapshot {
                running: true,
                format_label: format.to_string(),
                status_line: "Starting the engines.".to_owned(),
                ..LiveTournamentSnapshot::default()
            })),
        }
    }

    fn note(&self, change: impl FnOnce(&mut LiveTournamentSnapshot)) {
        if let Ok(mut guard) = self.snapshot.lock() {
            change(&mut guard);
        }
    }

    pub fn request_cancel(&self) {
        self.pause.store(false, Ordering::Release);
        self.cancel.store(true, Ordering::Release);
        self.note(|snap| {
            snap.paused = false;
            snap.stopping = snap.running;
            snap.status_line = "Stopping the engines. Finished games are kept.".to_owned();
        });
    }

    pub fn request_pause(&self) {
        if self.cancel.load(Ordering::Acquire) {
            return;
        }
        self.pause.store(true, Ordering::Release);
        self.note(|snap| {
            snap.paused = true;
            snap.pace.stop(now_unix_ms());
            snap.status_line = "Paused. The clocks stand still.".to_owned();
        });
    }

    pub fn request_resume(&self) {
        self.pause.store(false, Ordering::Release);
        if self.cancel.load(Ordering::Acquire) {
            return;
        }
        self.note(|snap| {
            snap.paused = false;
            snap.pace.go_on(now_unix_ms());
            snap.status_line = String::new();
        });
    }

    /// Gives up one game. It gets no result and the other boards play on.
    pub fn stop_game(&self, game_key: &str) -> bool {
        let stopped = self.game_stops.stop(game_key);
        if stopped {
            self.note(|snap| {
                snap.status_line = "Game stopped. It has no result.".to_owned();
            });
        }
        stopped
    }

    pub fn clone_snapshot(&self) -> LiveTournamentSnapshot {
        self.snapshot
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }
}

pub fn arena_fingerprint(snap: &LiveTournamentSnapshot) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    snap.running.hash(&mut hasher);
    snap.paused.hash(&mut hasher);
    snap.stopping.hash(&mut hasher);
    snap.total_matches.hash(&mut hasher);
    snap.completed_matches.hash(&mut hasher);
    snap.played_games.len().hash(&mut hasher);
    snap.standings.len().hash(&mut hasher);
    snap.status_line.hash(&mut hasher);
    snap.current_round.hash(&mut hasher);
    snap.current_white.hash(&mut hasher);
    snap.current_black.hash(&mut hasher);
    for game in &snap.live_games {
        game.game_key.hash(&mut hasher);
        game.moves.len().hash(&mut hasher);
        game.last_uci.hash(&mut hasher);
        game.position_fen.hash(&mut hasher);
        game.score_cp.hash(&mut hasher);
        game.depth.hash(&mut hasher);
        game.white_clock_ms.hash(&mut hasher);
        game.black_clock_ms.hash(&mut hasher);
    }
    hasher.finish()
}

pub fn heavy_fingerprint(snap: &LiveTournamentSnapshot) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    snap.finished.hash(&mut hasher);
    snap.cancelled.hash(&mut hasher);
    snap.completed_matches.hash(&mut hasher);
    snap.played_games.len().hash(&mut hasher);
    for row in &snap.standings {
        row.points.to_bits().hash(&mut hasher);
        row.wins.hash(&mut hasher);
        row.losses.hash(&mut hasher);
    }
    hasher.finish()
}

fn apply_uci_to_fen(fen: &str, uci: &str) -> Option<String> {
    types::init();
    let mut board = types::Board::from_fen(fen).ok()?;
    let wanted = uci.trim().to_ascii_lowercase();
    let mv = board
        .generate_legal_moves()
        .iter()
        .copied()
        .find(|candidate| candidate.to_uci() == wanted)?;
    board.make_move(mv);
    Some(board.to_fen())
}

fn replay_fen(initial_fen: &str, moves: &[String]) -> String {
    types::init();
    let start = if initial_fen.is_empty() {
        mujrim_study::opening::START_FEN
    } else {
        initial_fen
    };
    let Ok(mut board) = types::Board::from_fen(start) else {
        return mujrim_study::opening::START_FEN.to_owned();
    };
    for notation in moves {
        let wanted = notation.trim().to_ascii_lowercase();
        let Some(mv) = board
            .generate_legal_moves()
            .iter()
            .copied()
            .find(|candidate| candidate.to_uci() == wanted)
        else {
            break;
        };
        board.make_move(mv);
    }
    board.to_fen()
}

pub fn standings_from_played(
    engine_names: &[String],
    format: TournamentFormat,
    games: &[PlayedGame],
) -> Vec<StandingRow> {
    use mujrim_study::rating::seed_elo_for_engine;
    use mujrim_study::tournament::{Entrant, Pairing, TournamentResult, standings};
    let entrants: Vec<Entrant> = engine_names
        .iter()
        .enumerate()
        .map(|(index, name)| Entrant {
            id: index.to_string(),
            name: name.clone(),
            seed_elo: seed_elo_for_engine(name),
        })
        .collect();
    let results: Vec<TournamentResult> = games
        .iter()
        .filter_map(|game| {
            let white = engine_names.iter().position(|name| name == &game.white)?;
            let black = engine_names.iter().position(|name| name == &game.black)?;
            Some(TournamentResult {
                pairing: Pairing {
                    round: game.round,
                    white,
                    black,
                },
                white_score: game.white_score,
            })
        })
        .collect();
    standing_rows(engine_names, &standings(&entrants, format, &results))
}

pub fn standing_rows(engine_names: &[String], standings: &[Standing]) -> Vec<StandingRow> {
    standings
        .iter()
        .enumerate()
        .map(|(rank, standing)| StandingRow {
            rank: rank + 1,
            name: engine_names
                .get(standing.entrant)
                .cloned()
                .unwrap_or_else(|| format!("Engine {}", standing.entrant + 1)),
            played: standing.played,
            wins: standing.wins,
            draws: standing.draws,
            losses: standing.losses,
            points: standing.points,
            byes: standing.byes,
            elo: event_elo(standing.wins, standing.draws, standing.losses),
        })
        .collect()
}

pub fn result_label(white_score: f64) -> &'static str {
    if white_score >= 0.75 {
        "1-0"
    } else if white_score <= 0.25 {
        "0-1"
    } else {
        "½-½"
    }
}

pub fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn format_clock_ms(ms: Option<u64>) -> String {
    let Some(ms) = ms else {
        return "--:--".to_owned();
    };
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stopped_game_leaves_the_board_without_a_result() {
        let mut snap = LiveTournamentSnapshot {
            running: true,
            engine_names: vec!["Alpha".into(), "Beta".into()],
            ..LiveTournamentSnapshot::default()
        };
        let live = |key: &str| LiveGameBoard {
            game_key: key.into(),
            white: "Alpha".into(),
            black: "Beta".into(),
            ..LiveGameBoard::default()
        };
        snap.upsert_live_game(live("stopped"));
        snap.finish_live_game("stopped", 0.5, Termination::Aborted, vec!["e2e4".into()]);
        snap.refresh_standings();
        assert!(snap.live_games.is_empty());
        assert!(snap.played_games.is_empty());
        assert!(
            snap.standings
                .iter()
                .all(|row| row.elo == EventElo::TooFewGames)
        );

        snap.upsert_live_game(live("crash"));
        let reason = "engine closed its output\nbacktrace";
        snap.finish_live_game(
            "crash",
            0.0,
            Termination::Forfeit(reason.into()),
            Vec::new(),
        );
        assert_eq!(
            snap.played_games[0].termination,
            Some(Termination::Forfeit(reason.into()))
        );
    }

    #[test]
    fn clocks_run_only_while_the_event_does() {
        let mut snap = LiveTournamentSnapshot {
            running: true,
            ..LiveTournamentSnapshot::default()
        };
        assert!(!snap.clocks_frozen());
        snap.paused = true;
        assert!(snap.clocks_frozen());
        snap.paused = false;
        snap.running = false;
        assert!(snap.clocks_frozen());
    }

    fn game(id: usize, white: &str, black: &str, white_score: f64) -> PlayedGame {
        PlayedGame {
            id,
            match_index: 1,
            round: 1,
            white: white.into(),
            black: black.into(),
            white_score,
            initial_fen: format!("fen-{id}"),
            moves: Vec::new(),
            termination: None,
        }
    }

    #[test]
    fn progress_counts_games_and_the_time_they_take() {
        let mut snap = LiveTournamentSnapshot {
            total_matches: 4,
            games_per_encounter: 1,
            engine_names: vec!["A".into(), "B".into()],
            running: true,
            pace: Pace::starting(1, 1_000),
            played_games: vec![game(0, "A", "B", 1.0)].into(),
            ..LiveTournamentSnapshot::default()
        };
        assert_eq!(snap.progress_text(), "1 of 8 games");
        assert_eq!(snap.remaining_games(), 7);
        assert!((snap.progress_fraction() - 0.125).abs() < f32::EPSILON);
        assert_eq!(
            snap.time_left(61_000),
            None,
            "the earlier game says nothing about this sitting"
        );
        snap.played_games.push(game(1, "B", "A", 0.5));
        snap.played_games.push(game(2, "A", "B", 0.5));
        // Two games in a minute, five to go. The pause after it does not count.
        assert_eq!(snap.time_left(61_000), Some(Duration::from_secs(150)));
        snap.pace.stop(61_000);
        assert_eq!(snap.time_left(900_000), Some(Duration::from_secs(150)));
        snap.pace.go_on(900_000);
        assert_eq!(snap.time_left(930_000), Some(Duration::from_secs(225)));

        for id in 3..8 {
            snap.played_games.push(game(id, "A", "B", 0.0));
        }
        assert!(snap.schedule_complete());
        assert_eq!(
            (snap.progress_text(), snap.remaining_games()),
            ("8 games".to_owned(), 0)
        );
    }

    #[test]
    fn every_state_of_an_event_has_its_name() {
        let event = |change: fn(&mut LiveTournamentSnapshot)| {
            let mut snap = LiveTournamentSnapshot {
                engine_names: vec!["A".into(), "B".into()],
                total_matches: 1,
                games_per_encounter: 1,
                ..LiveTournamentSnapshot::default()
            };
            change(&mut snap);
            snap.phase()
        };
        assert_eq!(LiveTournamentSnapshot::default().phase(), EventPhase::None);
        assert_eq!(event(|snap| snap.running = true), EventPhase::Running);
        assert_eq!(
            event(|snap| (snap.running, snap.paused) = (true, true)),
            EventPhase::Paused
        );
        assert_eq!(
            event(|snap| (snap.running, snap.stopping) = (true, true)),
            EventPhase::Stopping
        );
        assert_eq!(event(|snap| snap.paused = true), EventPhase::Interrupted);
        assert_eq!(event(|snap| snap.finished = true), EventPhase::Finished);
        assert_eq!(
            event(|snap| (snap.cancelled, snap.finished) = (true, true)),
            EventPhase::Stopped
        );
    }

    #[test]
    fn standings_carry_a_rating_with_its_margin() {
        let names = ["Alpha", "Beta"].map(str::to_owned);
        let mut games = vec![game(0, "Alpha", "Beta", 1.0)];
        let rows = standings_from_played(&names, TournamentFormat::RoundRobin, &games);
        assert_eq!((rows[0].name.as_str(), rows[0].points), ("Alpha", 1.0));
        assert_eq!(rows[0].elo, EventElo::TooFewGames);
        games.extend((1..40).map(|id| game(id, "Alpha", "Beta", [0.0, 0.5, 1.0][id % 3])));
        let rows = standings_from_played(&names, TournamentFormat::RoundRobin, &games);
        let EventElo::Difference { margin, .. } = rows[0].elo else {
            panic!("40 games give a rating, not {:?}", rows[0].elo);
        };
        assert!(margin > 0.0);
    }

    #[test]
    fn clocks_and_results_read_as_usual() {
        assert_eq!([1.0, 0.5, 0.0].map(result_label), ["1-0", "½-½", "0-1"]);
        assert_eq!(format_clock_ms(Some(185_000)), "3:05");
        assert_eq!(format_clock_ms(None), "--:--");
    }

    #[test]
    fn stopping_an_event_can_be_seen_until_the_engines_are_gone() {
        let handle = LiveTournamentHandle::new(TournamentFormat::Swiss);
        handle.request_cancel();
        assert!(handle.cancel.load(Ordering::Acquire));
        assert_eq!(handle.clone_snapshot().phase(), EventPhase::Stopping);
        handle.request_pause();
        assert!(
            !handle.clone_snapshot().paused,
            "a stopped event cannot pause"
        );
    }

    #[test]
    fn pause_and_resume_toggle_the_live_flag() {
        let handle = LiveTournamentHandle::new(TournamentFormat::RoundRobin);
        handle.request_pause();
        assert!(handle.pause.load(Ordering::Acquire));
        assert_eq!(handle.clone_snapshot().phase(), EventPhase::Paused);
        handle.request_resume();
        assert!(!handle.pause.load(Ordering::Acquire));
        assert_eq!(handle.clone_snapshot().phase(), EventPhase::Running);
        assert!(!handle.stop_game("m1-pair0-cw"), "no such game is running");
    }

    #[test]
    fn live_ply_updates_and_finish_move_to_played() {
        let mut snap = LiveTournamentSnapshot::default();
        snap.upsert_live_game(LiveGameBoard {
            game_key: "g1".into(),
            match_index: 1,
            round: 1,
            white: "A".into(),
            black: "B".into(),
            initial_fen: mujrim_study::opening::START_FEN.to_owned(),
            moves: Vec::new(),
            last_uci: String::new(),
            score_cp: 0,
            depth: 0,
            nodes: 0,
            white_clock_ms: Some(180_000),
            black_clock_ms: Some(180_000),
            ..LiveGameBoard::default()
        });
        snap.apply_ply(
            "g1",
            1,
            "e2e4".into(),
            12,
            8,
            1000,
            vec!["e2e4".into()],
            Some(179_000),
            Some(180_000),
        );
        assert_eq!(snap.live_games[0].moves.len(), 1);
        assert_eq!(snap.live_games[0].white_clock_ms, Some(179_000));
        assert!(snap.live_games[0].position_fen.contains("4P3"));
        assert_ne!(
            snap.live_games[0].position_fen,
            mujrim_study::opening::START_FEN
        );
        snap.finish_live_game(
            "g1",
            1.0,
            Termination::Checkmate,
            vec!["e2e4".into(), "e7e5".into()],
        );
        assert!(snap.live_games.is_empty());
        assert_eq!(snap.played_games.len(), 1);
        assert_eq!(snap.played_games[0].white_score, 1.0);
    }

    #[test]
    fn parallel_game_keys_do_not_clobber_each_other() {
        let mut snap = LiveTournamentSnapshot::default();
        snap.upsert_live_game(LiveGameBoard {
            game_key: "g-a".into(),
            white: "A".into(),
            black: "B".into(),
            ..LiveGameBoard::default()
        });
        snap.upsert_live_game(LiveGameBoard {
            game_key: "g-b".into(),
            white: "C".into(),
            black: "D".into(),
            ..LiveGameBoard::default()
        });
        snap.apply_ply(
            "g-a",
            1,
            "e2e4".into(),
            20,
            6,
            100,
            vec!["e2e4".into()],
            Some(1000),
            None,
        );
        snap.apply_thinking(
            "g-b",
            -15,
            7,
            200,
            vec!["d7d5".into()],
            vec![ThinkingLine {
                multipv: 1,
                score_cp: -15,
                pv: vec!["d7d5".into()],
            }],
            None,
            Some(2000),
        );
        snap.apply_thinking(
            "g-a",
            -30,
            9,
            300,
            vec!["e7e5".into()],
            Vec::new(),
            None,
            None,
        );
        let a = snap
            .live_games
            .iter()
            .find(|game| game.game_key == "g-a")
            .expect("a");
        let b = snap
            .live_games
            .iter()
            .find(|game| game.game_key == "g-b")
            .expect("b");
        assert_eq!(a.last_uci, "e2e4");
        assert_eq!(
            a.score_cp, 30,
            "Black thinks it is worse, so White is better"
        );
        assert!(b.last_uci.is_empty());
        assert_eq!(b.score_cp, -15);
        assert_eq!(b.pv, vec!["d7d5".to_owned()]);
        assert_eq!(b.black_clock_ms, Some(2000));
        assert_eq!(a.black_clock_ms, None);
        assert_ne!(a.position_fen, mujrim_study::opening::START_FEN);
        assert_eq!(a.paint_fen(), a.position_fen.as_str());
    }

    #[test]
    fn heavy_fingerprint_ignores_live_eval_churn() {
        let mut snap = LiveTournamentSnapshot::default();
        snap.upsert_live_game(LiveGameBoard {
            game_key: "g1".into(),
            initial_fen: mujrim_study::opening::START_FEN.to_owned(),
            ..LiveGameBoard::default()
        });
        let heavy = heavy_fingerprint(&snap);
        let arena = arena_fingerprint(&snap);
        snap.apply_thinking(
            "g1",
            40,
            12,
            8_000,
            vec!["e2e4".into()],
            Vec::new(),
            Some(170_000),
            Some(180_000),
        );
        assert_eq!(heavy_fingerprint(&snap), heavy);
        assert_ne!(arena_fingerprint(&snap), arena);
        let mut light = LiveTournamentSnapshot::default();
        light.copy_arena_from(&snap);
        assert_eq!(light.live_games[0].score_cp, 40);
        assert!(light.played_games.is_empty());
        assert_eq!(
            LiveGameBoard::default().paint_fen(),
            mujrim_study::opening::START_FEN
        );
        assert!(
            !LiveGameBoard::default().clocks_should_tick(),
            "fresh GameStarted boards must not run White's clock"
        );
        let thinking = LiveGameBoard {
            depth: 4,
            ..LiveGameBoard::default()
        };
        assert!(thinking.clocks_should_tick());
    }

    #[test]
    fn parallel_pairings_keep_separate_live_boards() {
        let mut snap = LiveTournamentSnapshot::default();
        snap.upsert_live_game(LiveGameBoard {
            game_key: "pair0-cw".into(),
            white: "A".into(),
            black: "B".into(),
            ..LiveGameBoard::default()
        });
        snap.upsert_live_game(LiveGameBoard {
            game_key: "pair0-cw".into(),
            white: "C".into(),
            black: "D".into(),
            ..LiveGameBoard::default()
        });
        assert_eq!(snap.live_games.len(), 1, "unscoped keys collide");
        snap.upsert_live_game(LiveGameBoard {
            game_key: "m1-pair0-cw".into(),
            white: "A".into(),
            black: "B".into(),
            ..LiveGameBoard::default()
        });
        snap.upsert_live_game(LiveGameBoard {
            game_key: "m2-pair0-cw".into(),
            white: "C".into(),
            black: "D".into(),
            ..LiveGameBoard::default()
        });
        assert_eq!(snap.live_games.len(), 3);
        assert!(
            snap.live_games
                .iter()
                .any(|game| game.game_key == "m1-pair0-cw" && game.white == "A")
        );
        assert!(
            snap.live_games
                .iter()
                .any(|game| game.game_key == "m2-pair0-cw" && game.white == "C")
        );
    }

    #[test]
    fn copy_arena_from_keeps_live_progress_and_standings() {
        let mut src = LiveTournamentSnapshot {
            total_matches: 6,
            games_per_encounter: 1,
            finished: false,
            cancelled: false,
            engine_names: vec!["Alpha".into(), "Beta".into()],
            standings: vec![StandingRow {
                rank: 1,
                name: "Alpha".into(),
                played: 2,
                wins: 1,
                draws: 1,
                losses: 0,
                points: 1.5,
                byes: 0,
                elo: EventElo::TooFewGames,
            }],
            ..LiveTournamentSnapshot::default()
        };
        src.append_match(
            1,
            vec![TournamentGameSnapshot {
                match_index: 1,
                round: 1,
                white: "Alpha".into(),
                black: "Beta".into(),
                white_score: 1.0,
                initial_fen: mujrim_study::opening::START_FEN.to_owned(),
                moves: vec!["e2e4".into()],
                termination: Termination::Checkmate,
            }],
        );
        let mut light = LiveTournamentSnapshot::default();
        light.copy_arena_from(&src);
        assert_eq!(light.total_matches, 6);
        assert_eq!(light.played_games.len(), 1);
        assert_eq!(light.standings[0].name, "Alpha");
        assert_eq!(light.engine_names, src.engine_names);
        assert_eq!(light.remaining_games(), 11);
        assert_ne!(
            arena_fingerprint(&src),
            arena_fingerprint(&LiveTournamentSnapshot::default())
        );
    }

    #[test]
    fn the_record_of_a_match_adds_only_what_was_not_followed_live() {
        let record = |white: &str, moves: &[&str]| TournamentGameSnapshot {
            match_index: 3,
            round: 1,
            white: white.into(),
            black: "Other".into(),
            white_score: 0.0,
            initial_fen: mujrim_study::opening::START_FEN.to_owned(),
            moves: moves.iter().map(ToString::to_string).collect(),
            termination: Termination::Forfeit("no answer".into()),
        };
        let mut snap = LiveTournamentSnapshot {
            games_per_encounter: 2,
            ..LiveTournamentSnapshot::default()
        };
        // Kept from before the resume: a game with moves and one lost before the first move.
        snap.append_match(3, vec![record("Alpha", &["e2e4"]), record("Alpha", &[])]);
        assert_eq!(snap.played_games.len(), 2);
        // The record of the finished match has both and two more, one of which looks the same.
        snap.append_match(
            3,
            vec![
                record("Alpha", &["e2e4"]),
                record("Alpha", &[]),
                record("Alpha", &[]),
                record("Beta", &["d2d4"]),
            ],
        );
        assert_eq!(snap.played_games.len(), 4);
        assert_eq!(snap.completed_matches, 1);
        assert_eq!(
            snap.played_games
                .iter()
                .map(|game| game.id)
                .collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
        // Another match may have a game just like it.
        snap.append_match(4, vec![record("Alpha", &["e2e4"])]);
        assert_eq!(snap.played_games.len(), 5);
        assert!(snap.game(1).is_some_and(PlayedGame::is_forfeit));
    }

    #[test]
    fn remaining_games_survive_resume_with_restored_encounter_size() {
        let snap = LiveTournamentSnapshot {
            format_label: "Double round robin".into(),
            engine_names: (0..19).map(|index| format!("E{index}")).collect(),
            total_matches: 342,
            games_per_encounter: 2,
            played_games: (0..1248)
                .map(|id| PlayedGame {
                    id,
                    match_index: id,
                    round: 1,
                    white: format!("W{id}"),
                    black: format!("B{id}"),
                    white_score: 0.5,
                    initial_fen: mujrim_study::opening::START_FEN.to_owned(),
                    moves: vec![format!("m{id}")],
                    termination: None,
                })
                .collect::<Vec<_>>()
                .into(),
            paused: true,
            running: false,
            ..LiveTournamentSnapshot::default()
        };
        assert_eq!(snap.progress_text(), "1248 of 1368 games");
        assert_eq!(snap.remaining_games(), 120);
    }
}
