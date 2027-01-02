//! Framework-free PGN, study, catalog, and tournament helpers.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use mujrim_protocols::catalog::{DiscoveredEngine, RuntimeCompatibility};
use mujrim_protocols::likeness;
use mujrim_study::annotation::MoveAnnotation;
use mujrim_study::database::{GameMetadata, GameQuery, GameSummary, StudyDatabase};
use mujrim_study::game_export::{self, GameExportFormat, GameRecord};
use mujrim_study::opening::{OpeningExplorer, PrepSide, SavedLine};
use mujrim_study::pgn;
use mujrim_study::scouting::Speed;
use mujrim_study::tournament::{
    Entrant, Pairing, TournamentFormat, planned_pairings, short_reason,
};
use mujrim_study::tournament_store::{EventStatus, StoredTournament, StoredTournamentGame};
use types::book::OpeningBook;

use super::engine::{GameMode, PlayerConfig, QuickTournamentEngine, bundled_engine_label};
use super::game::GameState;
use super::installed::Installed;
use super::score::score_text;
use super::tournament_live::{self, LiveTournamentHandle};
use super::tournament_setup::{SavedSetup, TournamentSetup};
use super::uci_process::{self, ExternalEngineProtocol};
use crate::app_core::personality::Personality;

pub fn strip_move_annotations(notation: &str) -> &str {
    notation.trim().trim_end_matches(['+', '#', '!', '?'])
}

pub fn normalize_logged_uci(notation: &str) -> String {
    strip_move_annotations(notation).to_ascii_lowercase()
}

pub fn find_logged_move(board: &mut types::Board, notation: &str) -> Option<types::Move> {
    let uci = normalize_logged_uci(notation);
    board
        .generate_legal_moves()
        .iter()
        .find(|mv| mv.to_uci() == uci)
        .copied()
}

pub fn review_annotation_badge(
    initial_fen: &str,
    moves: &[String],
    review_ply: Option<usize>,
    annotations: &[Option<MoveAnnotation>],
) -> Option<(types::Square, MoveAnnotation)> {
    let ply = review_ply.filter(|ply| *ply > 0)?;
    let annotation = annotations.get(ply - 1).copied().flatten()?;
    let mut board = types::Board::from_fen(initial_fen).ok()?;
    for notation in moves.iter().take(ply - 1) {
        let mv = find_logged_move(&mut board, notation)?;
        board.make_move(mv);
    }
    let played = find_logged_move(&mut board, moves.get(ply - 1)?)?;
    Some((played.to, annotation))
}

pub fn apply_uci_move(board: &mut types::Board, uci: &str) -> Result<types::Move, String> {
    let mv = find_logged_move(board, uci)
        .ok_or_else(|| format!("Opening move '{uci}' is no longer legal."))?;
    board.make_move(mv);
    Ok(mv)
}

/// A number with its thing, as in "1 move" and "2 moves".
pub fn counted(count: usize, thing: &str) -> String {
    match count {
        1 => format!("1 {thing}"),
        _ => format!("{} {thing}s", grouped(count as u64)),
    }
}

/// A number with its thousands apart, as in "1,204,118".
pub fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (place, digit) in digits.chars().enumerate() {
        if place > 0 && (digits.len() - place).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

pub fn displayed_study_fen(
    initial_fen: &str,
    moves: &[String],
    review_ply: Option<usize>,
    live_fen: Option<String>,
) -> String {
    let ply = review_ply.unwrap_or(moves.len());
    board_at_ply(initial_fen, moves, ply.min(moves.len()))
        .map(|board| board.to_fen())
        .ok()
        .or(live_fen)
        .unwrap_or_else(|| mujrim_study::opening::START_FEN.to_owned())
}

/// Marks the moves that had no legal alternative, which is known without an engine.
pub fn forced_marks(initial_fen: &str, moves: &[String]) -> Vec<Option<MoveAnnotation>> {
    types::init();
    let mut marks = vec![None; moves.len()];
    let Ok(mut board) = types::Board::from_fen(initial_fen) else {
        return marks;
    };
    for (mark, notation) in marks.iter_mut().zip(moves) {
        let Some(mv) = find_logged_move(&mut board, notation) else {
            break;
        };
        *mark = (board.generate_legal_moves().len() == 1).then_some(MoveAnnotation::Forced);
        board.make_move(mv);
    }
    marks
}

pub fn san_annotated_moves(
    initial_fen: &str,
    moves: &[String],
    annotations: &[Option<MoveAnnotation>],
) -> Vec<String> {
    types::init();
    let Ok(mut board) = types::Board::from_fen(initial_fen) else {
        return moves
            .iter()
            .enumerate()
            .map(|(index, notation)| {
                annotated_move_label(notation, annotations.get(index).copied().flatten())
            })
            .collect();
    };
    let mut labels = Vec::with_capacity(moves.len());
    for (index, uci) in moves.iter().enumerate() {
        let san = pgn::uci_to_san(&board, uci);
        labels.push(annotated_move_label(
            &san,
            annotations.get(index).copied().flatten(),
        ));
        let _ = apply_uci_move(&mut board, uci);
    }
    labels
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardPlyNav {
    First,
    Prev,
    Next,
    Last,
}

impl BoardPlyNav {
    pub fn target(self, current: usize, len: usize) -> usize {
        match self {
            Self::First => 0,
            Self::Prev => current.saturating_sub(1),
            Self::Next => current.saturating_add(1).min(len),
            Self::Last => len,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookReply {
    pub uci: String,
    pub san: String,
    pub weight: u16,
}

pub fn book_replies(book: Option<&OpeningBook>, fen: &str) -> Vec<BookReply> {
    let Some(book) = book else {
        return Vec::new();
    };
    types::init();
    let Ok(board) = types::Board::from_fen(fen) else {
        return Vec::new();
    };
    book.weighted_moves(&board)
        .into_iter()
        .take(8)
        .map(|entry| {
            let uci = entry.mv.to_uci();
            BookReply {
                san: pgn::uci_to_san(&board, &uci),
                uci,
                weight: entry.weight,
            }
        })
        .collect()
}

pub fn save_current_line(
    name: String,
    side: PrepSide,
    initial_fen: String,
    moves: Vec<String>,
    notes: String,
) -> Result<SavedLine, String> {
    let line = SavedLine::from_current(name, side, initial_fen, moves, notes);
    line.to_repertoire().validate(&line.initial_fen)?;
    Ok(line)
}

pub fn next_incremental_uci(previous: &[String], next: &[String]) -> Option<String> {
    if next.len() == previous.len() + 1 && next.starts_with(previous) {
        next.last().cloned()
    } else {
        None
    }
}

/// Whether each side has one king. The rules of chess mean nothing without them.
pub fn has_both_kings(board: &types::Board) -> bool {
    [types::Color::White, types::Color::Black]
        .into_iter()
        .all(|color| board.piece_bb(types::Piece::King, color).count_ones() == 1)
}

/// The result of a game that is over, and why it is.
pub fn ending(board: &types::Board) -> Option<(&'static str, String)> {
    let verdict = board.verdict()?;
    let why = verdict.how.text();
    Some(match verdict.winner.map(types::color_of) {
        Some(types::Color::White) => ("1-0", format!("White wins {why}")),
        Some(types::Color::Black) => ("0-1", format!("Black wins {why}")),
        None => ("1/2-1/2", format!("Draw {why}")),
    })
}

/// Whether the move that led here won the game.
pub fn is_won(board: &types::Board) -> bool {
    board.verdict().is_some_and(|end| end.winner.is_some())
}

/// Whether the king of the side to move has been mated, in any game that knows that.
pub fn is_mated(board: &types::Board) -> bool {
    board
        .verdict()
        .is_some_and(|end| end.how == types::Ending::Checkmate)
}

/// The king of the side to move, if it stands in check.
pub fn checked_king(board: &types::Board) -> Option<types::Square> {
    let king = board.find_king(board.side_to_move)?;
    // In a position that is being set up there may be any number of kings.
    let alone = board
        .piece_bb(types::Piece::King, board.side_to_move)
        .count_ones()
        == 1;
    (alone && board.is_in_check(board.side_to_move)).then_some(king)
}

/// Whether a move takes a piece of the other side.
pub fn takes(board: &types::Board, mv: types::Move) -> bool {
    let other = |(_, color)| color != board.side_to_move;
    mv.is_capture() || board.piece_on(mv.to).is_some_and(other)
}

/// Why no game can be in this position.
pub fn check_setup(board: &types::Board) -> Result<(), &'static str> {
    // The rules of a variant have checked it already.
    if board.game().is_some() {
        return Ok(());
    }
    if !has_both_kings(board) {
        return Err("Each side needs exactly one king.");
    }
    let pawns = board.piece_bb(types::Piece::Pawn, types::Color::White)
        | board.piece_bb(types::Piece::Pawn, types::Color::Black);
    if (0..8).any(|file| {
        [0, 7]
            .into_iter()
            .any(|rank| pawns & (1 << types::Square::from_file_rank(file, rank) as u32) != 0)
    }) {
        return Err("Pawns cannot stand on the first or last rank.");
    }
    if board.is_in_check(board.side_to_move.opponent()) {
        return Err(
            "The side that is not to move stands in check. Let it move, or cover the king.",
        );
    }
    Ok(())
}

/// The newest first. Games without a full date come last.
pub fn newest_first(games: &mut [GameSummary]) {
    games.sort_by(|one, other| newer(&one.metadata, &other.metadata));
}

/// Which of two games comes first in a list that begins with the newest.
pub fn newer(one: &GameMetadata, other: &GameMetadata) -> std::cmp::Ordering {
    fn date(game: &GameMetadata) -> &str {
        if game.date.contains('?') {
            ""
        } else {
            &game.date
        }
    }
    date(other).cmp(date(one))
}

pub fn replay_study_game(initial_fen: &str, moves: &[String]) -> Result<GameState, String> {
    types::init();
    let board = types::Board::from_fen(initial_fen)?;
    if board.game().is_none() && !has_both_kings(&board) {
        return Err("Each side needs exactly one king.".to_owned());
    }
    let mut state = GameState::new(board);
    for (ply, notation) in moves.iter().enumerate() {
        let mv = find_logged_move(&mut state.board, notation)
            .ok_or_else(|| format!("illegal move {notation} at ply {}", ply + 1))?;
        state.last_move_squares = crate::app_core::motion::touched(mv);
        state.board.make_move(mv);
    }
    state.game_over = state.board.is_game_over();
    Ok(state)
}

pub fn study_database_path() -> PathBuf {
    super::storage::data_dir().join("library")
}

/// A short fingerprint of a text, for ids.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

pub fn today_day() -> u64 {
    super::calendar::today()
}

pub fn preferred_engine_arch_folders() -> Vec<String> {
    let mut folders = Vec::with_capacity(6);
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    if std::arch::is_x86_feature_detected!("avx2") {
        folders.push("windows-x86_64-avx2".to_owned());
    }
    folders.push(format!(
        "{}-{}",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        folders.push("windows-arm64".to_owned());
        folders.push("windows-x86_64-avx2".to_owned());
        folders.push("windows-x86_64".to_owned());
    }
    folders
}

/// The engine programs in these folders, each engine once: the build that suits this computer best.
pub fn list_engine_binaries_in_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for root in roots {
        if root.is_dir() {
            collect_engine_executables(root, 0, &mut candidates);
        }
    }
    candidates.retain(|path| !is_product_engine_binary(path));
    let preferred = preferred_engine_arch_folders();
    candidates.sort_by_cached_key(|path| {
        let foreign = !mujrim_protocols::is_host_native_binary(path);
        (engine_path_rank(path, &preferred), foreign, path.clone())
    });
    let mut seen_ids = std::collections::HashSet::new();
    candidates.retain(|path| seen_ids.insert(engine_identity_key(path)));
    candidates.truncate(64);
    candidates
}

fn lower_stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn engine_identity_key(path: &Path) -> String {
    mujrim_protocols::catalog::canonical_engine_id(&lower_stem(path)).to_ascii_lowercase()
}

/// Our programs that are no engines, and engines that older versions left behind. The names of
/// those lead to the ones that took their place, so they would hide them.
pub fn is_product_engine_binary(path: &Path) -> bool {
    matches!(
        lower_stem(path).as_str(),
        "mujrim"
            | "mujrim-hub"
            | "mujrim-updater"
            | "mujrim-tooling"
            | "mujrim-benchmarker"
            | "mujrim-distill"
            | "mujrim-elite"
            | "mujrim-external"
            | "mujrim-rk"
            | "mujrim-embedded"
            | "mujrim-train"
    )
}

pub fn engine_is_selected(selected: &[PathBuf], path: &Path) -> bool {
    let key = engine_identity_key(path);
    selected.iter().any(|item| engine_identity_key(item) == key)
}

pub fn toggle_engine_selection(selected: &mut Vec<PathBuf>, path: PathBuf) {
    let key = engine_identity_key(&path);
    if selected.iter().any(|item| engine_identity_key(item) == key) {
        selected.retain(|item| engine_identity_key(item) != key);
    } else {
        selected.push(path);
    }
}

pub fn engine_path_rank(path: &Path, preferred: &[String]) -> usize {
    path.components()
        .filter_map(|component| component.as_os_str().to_str())
        .find_map(|component| {
            preferred
                .iter()
                .position(|folder| folder.eq_ignore_ascii_case(component))
        })
        .unwrap_or(usize::MAX)
}

fn collect_engine_executables(root: &Path, depth: usize, output: &mut Vec<PathBuf>) {
    if depth > 5 || output.len() >= 128 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_engine_executables(&path, depth + 1, output);
        } else if is_engine_executable(&path) {
            output.push(path);
        }
    }
}

fn is_engine_executable(path: &Path) -> bool {
    if !path.is_file() || is_engine_sidecar(path) {
        return false;
    }
    if likeness::is_likeness(path) {
        return true;
    }
    #[cfg(windows)]
    {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|meta| meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
}

/// What was played in the games of a library, as far as it was counted.
#[derive(Default)]
struct CountedOpenings {
    library: PathBuf,
    explorer: OpeningExplorer,
    games: usize,
    /// The games that were looked at, by their ids.
    seen: std::collections::HashSet<String>,
}

impl CountedOpenings {
    /// Looks at the games that were not looked at yet. Returns how many these were.
    fn catch_up(&mut self, path: &Path, database: &StudyDatabase) -> usize {
        const MOST: usize = 5_000;
        const PLIES: usize = 24;
        let summaries = database.search(&GameQuery::default());
        let here = summaries
            .iter()
            .filter(|game| self.seen.contains(&game.id))
            .count();
        // A game that was deleted cannot be taken out of the counts again.
        if self.library != path || here < self.seen.len() {
            *self = Self {
                library: path.to_owned(),
                ..Self::default()
            };
        }
        let before = self.seen.len();
        for summary in summaries.iter().take(MOST) {
            if self.seen.contains(&summary.id) {
                continue;
            }
            let Ok(game) = database.load_game(&summary.id) else {
                continue;
            };
            let moves = &game.moves[..game.moves.len().min(PLIES)];
            let counted = self
                .explorer
                .record_game(&game.initial_fen, moves, &game.result);
            self.games += usize::from(counted.is_ok());
            self.seen.insert(summary.id.clone());
        }
        self.seen.len() - before
    }
}

/// The moves of the newest games in the library, and how many games these are. What was counted
/// before is kept, so a new game costs only itself.
pub fn index_openings(path: PathBuf) -> (OpeningExplorer, usize) {
    static COUNTED: Mutex<Option<CountedOpenings>> = Mutex::new(None);
    std::thread::Builder::new()
        .name("mujrim-opening-index".to_owned())
        .stack_size(4 * 1024 * 1024)
        .spawn(move || {
            let Ok(database) = StudyDatabase::open(&path) else {
                return (OpeningExplorer::default(), 0);
            };
            let mut counted = COUNTED.lock().unwrap_or_else(PoisonError::into_inner);
            let counted = counted.get_or_insert_default();
            counted.catch_up(&path, &database);
            (counted.explorer.clone(), counted.games)
        })
        .ok()
        .and_then(|worker| worker.join().ok())
        .unwrap_or_default()
}

fn is_engine_sidecar(path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    name.ends_with(".pb.gz")
        || name.ends_with(".nnue")
        || name.ends_with(".json")
        || name.ends_with(".txt")
        || name.contains("weights")
}

pub fn path_is_under_engine_roots(path: &Path, roots: &[PathBuf]) -> bool {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    roots.iter().any(|root| {
        let root = root.canonicalize().unwrap_or_else(|_| root.clone());
        path.starts_with(&root)
    })
}

pub fn catalog_display_name(stem: &str, bundled: &[DiscoveredEngine]) -> String {
    if let Some(engine) = bundled.iter().find(|engine| {
        engine.id.eq_ignore_ascii_case(stem)
            || engine
                .path
                .file_stem()
                .is_some_and(|name| name.eq_ignore_ascii_case(stem))
    }) {
        return if engine.compatibility == RuntimeCompatibility::Emulated {
            bundled_engine_label(engine)
        } else {
            engine.display_name.to_owned()
        };
    }
    let lower = stem.to_ascii_lowercase();
    let id = mujrim_protocols::catalog::canonical_engine_id(&lower);
    mujrim_protocols::catalog::BUNDLED_ENGINES
        .iter()
        .find(|(known, _)| *known == id)
        .map_or_else(|| stem.to_owned(), |(_, display)| (*display).to_owned())
}

/// The name of a player in a saved game. Older versions of the app wrote engines down as
/// "UCI: mujrim-v60" or "mujrim-v60".
pub fn saved_player_name(name: &str) -> String {
    let file = ["UCI: ", "XBoard: "]
        .iter()
        .find_map(|protocol| name.strip_prefix(protocol));
    catalog_display_name(file.unwrap_or(name).trim_end_matches(".exe"), &[])
}

/// What `player` is called, where `person` stands for somebody who moves the pieces.
pub fn player_name(player: &PlayerConfig, person: &str, bundled: &[DiscoveredEngine]) -> String {
    match player {
        PlayerConfig::Human => person.to_owned(),
        PlayerConfig::Remote => "Somebody elsewhere".to_owned(),
        PlayerConfig::BuiltIn { .. } => "Mujrim".to_owned(),
        PlayerConfig::External { path, .. } => {
            let name = Path::new(path).file_stem().map_or_else(
                || path.clone(),
                |stem| catalog_display_name(&stem.to_string_lossy(), bundled),
            );
            match player.personality() {
                None | Some(Personality::Ateed) => name,
                Some(personality) => format!("{} ({name})", personality.name()),
            }
        }
    }
}

/// The engines in these folders with their names, in the order in which they are offered.
pub fn find_engines(roots: &[PathBuf], bundled: &[DiscoveredEngine]) -> Vec<QuickTournamentEngine> {
    let mut found: Vec<_> = list_engine_binaries_in_roots(roots)
        .into_iter()
        // A link can lead out of the folder.
        .filter(|path| path_is_under_engine_roots(path, roots))
        .map(|path| {
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "engine".to_owned());
            let mut name = catalog_display_name(&stem, bundled);
            // A script has no architecture of its own.
            if mujrim_protocols::detect_binary_arch(&path).is_some_and(|arch| !arch.matches_host())
                && !name.to_ascii_lowercase().contains("emulation")
                && !name.to_ascii_lowercase().contains("x64")
            {
                name = format!("{name} (x64 emulation)");
            }
            let search_limits = bundled
                .iter()
                .find(|engine| engine.path == path || engine.id.eq_ignore_ascii_case(&stem))
                .map(|engine| engine.search_limits)
                .unwrap_or(mujrim_protocols::catalog::SearchLimitSupport::STANDARD);
            QuickTournamentEngine {
                name,
                path,
                search_limits,
            }
        })
        .collect();
    let mut seen = std::collections::HashSet::new();
    found.retain(|engine| {
        let path = &engine.path;
        seen.insert(path.canonicalize().unwrap_or_else(|_| path.clone()))
    });
    sort_engine_roster(&mut found);
    found
}

fn sort_engine_roster(roster: &mut [QuickTournamentEngine]) {
    roster.sort_by(|left, right| {
        roster_priority(left)
            .cmp(&roster_priority(right))
            .then_with(|| {
                left.name
                    .to_ascii_lowercase()
                    .cmp(&right.name.to_ascii_lowercase())
            })
    });
}

fn roster_priority(engine: &QuickTournamentEngine) -> u8 {
    let id = engine_identity_key(&engine.path);
    if id == mujrim_protocols::catalog::DEFAULT_MUJRIM_ENGINE_ID {
        0
    } else if mujrim_protocols::catalog::is_mujrim_product(&id) {
        1
    } else {
        2
    }
}

pub fn eval_bar_engine_choices(
    installed: &Installed,
) -> Vec<crate::app_core::settings::EvalBarEngineChoice> {
    use crate::app_core::settings::{EVAL_BAR_DEFAULT_ENGINE, EvalBarEngineChoice};
    let mut choices = vec![EvalBarEngineChoice {
        id: EVAL_BAR_DEFAULT_ENGINE.to_owned(),
        label: catalog_display_name(EVAL_BAR_DEFAULT_ENGINE, &installed.bundled),
    }];
    for engine in &installed.engines {
        let id = engine_identity_key(&engine.path);
        if choices.iter().any(|choice| choice.id == id) {
            continue;
        }
        choices.push(EvalBarEngineChoice {
            id,
            label: engine.name.clone(),
        });
    }
    choices
}

pub fn engine_player_from_roster(
    roster: &[QuickTournamentEngine],
    index: usize,
    builtin_depth: i32,
) -> PlayerConfig {
    roster
        .get(index)
        .map(|engine| {
            PlayerConfig::engine(
                engine.path.to_string_lossy().into_owned(),
                ExternalEngineProtocol::Uci,
            )
        })
        .unwrap_or(PlayerConfig::BuiltIn {
            depth: builtin_depth,
        })
}

pub fn players_for_detected_engines(
    mode: GameMode,
    roster: &[QuickTournamentEngine],
) -> (PlayerConfig, PlayerConfig) {
    match mode {
        GameMode::HumanVsHuman => (PlayerConfig::Human, PlayerConfig::Human),
        GameMode::HumanVsEngine => (
            PlayerConfig::Human,
            engine_player_from_roster(roster, 0, 16),
        ),
        GameMode::EngineVsEngine => (
            engine_player_from_roster(roster, 0, 16),
            engine_player_from_roster(roster, 1, 12),
        ),
    }
}

pub fn default_tournament_engine_paths(roster: &[QuickTournamentEngine]) -> Vec<PathBuf> {
    roster
        .iter()
        .take(crate::app_core::tournament_setup::GUI_TOURNAMENT_DEFAULT_ENGINES)
        .map(|engine| engine.path.clone())
        .collect()
}

/// Tournament launch: resolve official Lc0 from the packaged `engines/lc0`
/// tree, never the in-process dummy adapter behind `mujrim-lc0`.
pub fn resolve_tournament_engine_launch(path: &Path) -> Result<(PathBuf, Vec<String>), String> {
    let exe = std::env::current_exe().unwrap_or_else(|_| path.to_path_buf());
    let cwd = std::env::current_dir().unwrap_or_else(|_| path.to_path_buf());
    resolve_tournament_engine_launch_from(path, &exe, &cwd)
}

pub fn resolve_tournament_engine_launch_from(
    path: &Path,
    executable: &Path,
    current_dir: &Path,
) -> Result<(PathBuf, Vec<String>), String> {
    // Its name is that of a person, which says nothing about an engine.
    if likeness::is_likeness(path) {
        return likeness::launch(path, &[]);
    }
    let key = engine_identity_key(path);
    if is_official_lc0_identity(&key) {
        let launch = mujrim_protocols::plan_launch(path, mujrim_protocols::detect_device_kind());
        let args = launch.argv();
        return Ok((launch.binary, args));
    }
    if is_mujrim_lc0_identity(&key) {
        let official =
            official_lc0_from_catalog(path, executable, current_dir).ok_or_else(|| {
                format!(
                    "Mujrim Lc0 needs the official lc0 binary under engines/lc0 (searched from {})",
                    path.display()
                )
            })?;
        let launch =
            mujrim_protocols::plan_launch(&official, mujrim_protocols::detect_device_kind());
        let args = launch.argv();
        return Ok((launch.binary, args));
    }
    Ok((path.to_owned(), Vec::new()))
}

/// The engines as an event starts them. `speed` is for those that play like a person.
pub fn build_tournament_roster(
    engines: Vec<QuickTournamentEngine>,
    speed: Speed,
) -> Result<Vec<mujrim_benchmarker::strength::TournamentEngine>, String> {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    build_tournament_roster_from(engines, speed, &exe, &cwd)
}

pub fn build_tournament_roster_from(
    engines: Vec<QuickTournamentEngine>,
    speed: Speed,
    executable: &Path,
    current_dir: &Path,
) -> Result<Vec<mujrim_benchmarker::strength::TournamentEngine>, String> {
    use mujrim_benchmarker::strength::{EngineSpec, TournamentEngine};

    let mut roster = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut notes = Vec::new();
    for engine in engines {
        let (path, args) =
            match resolve_tournament_engine_launch_from(&engine.path, executable, current_dir) {
                Ok(launch) => launch,
                Err(error) => {
                    notes.push(format!("{}: {error}", engine.name));
                    continue;
                }
            };
        let identity = engine
            .path
            .canonicalize()
            .unwrap_or_else(|_| engine.path.clone());
        if !seen.insert(identity) {
            notes.push(format!(
                "{} skipped; the same selected binary is already on the roster",
                engine.name
            ));
            continue;
        }
        let mut spec = EngineSpec::new(path.clone());
        spec.name = engine.name;
        spec.args = args;
        spec.uci_options = uci_process::uci_resource_options(&path, false, None);
        if likeness::is_likeness(&engine.path) {
            spec.uci_options
                .extend(super::likeness::speed_option(speed));
        }
        let established_elo = mujrim_study::rating::seed_elo_for_engine(&spec.name);
        roster.push(TournamentEngine {
            engine: spec,
            established_elo,
            search_limits: engine.search_limits,
        });
    }
    if roster.len() < 2 {
        let detail = if notes.is_empty() {
            "Need at least two distinct engines.".to_owned()
        } else {
            notes.join("; ")
        };
        return Err(detail);
    }
    Ok(roster)
}

fn is_official_lc0_identity(key: &str) -> bool {
    !key.contains("mujrim") && (key == "lc0" || key.contains("lc0") || key.contains("leela"))
}

fn is_mujrim_lc0_identity(key: &str) -> bool {
    key.contains("mujrim") && (key.contains("lc0") || key.contains("leela"))
}

fn sibling_official_lc0(wrapper: &Path) -> Option<PathBuf> {
    let parent = wrapper.parent()?;
    ["lc0", "lc0.exe"].into_iter().find_map(|name| {
        let candidate = parent.join(name);
        candidate.is_file().then_some(candidate)
    })
}

fn official_lc0_from_catalog(
    wrapper: &Path,
    executable: &Path,
    current_dir: &Path,
) -> Option<PathBuf> {
    sibling_official_lc0(wrapper)
        .or_else(|| {
            mujrim_protocols::catalog::discover_engine("lc0", executable, current_dir, None).ok()
        })
        .or_else(|| {
            mujrim_protocols::catalog::discover_engine("lc0", wrapper, current_dir, None).ok()
        })
}

/// Plays an event to its end. Whatever goes wrong ends up in the summary.
/// Plays an event to its end. The matches are kept in `folder`.
pub fn run_quick_tournament(
    engines: Vec<QuickTournamentEngine>,
    setup: TournamentSetup,
    handle: LiveTournamentHandle,
    folder: PathBuf,
) -> mujrim_benchmarker::strength::TournamentSummary {
    let format = setup.format;
    let failed = |error: String| mujrim_benchmarker::strength::TournamentSummary {
        format,
        engines: Vec::new(),
        matches: Vec::new(),
        standings: Vec::new(),
        game_results: Vec::new(),
        cancelled: false,
        error: Some(error),
    };
    let snapshot = Arc::clone(&handle.snapshot);
    let summary = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        build_tournament_roster(engines, setup.time_control.speed())
            .map(|roster| play_event(roster, &setup, &handle, folder))
            .unwrap_or_else(failed)
    }))
    .unwrap_or_else(|_| {
        failed(
            "The event stopped because of an error in the program. Resume plays the rest.".into(),
        )
    });
    if let Ok(mut guard) = snapshot.lock() {
        end_event(&mut guard, &summary);
    }
    summary
}

/// An event that could not go on is left open, so that it can be resumed.
fn end_event(
    snap: &mut tournament_live::LiveTournamentSnapshot,
    summary: &mujrim_benchmarker::strength::TournamentSummary,
) {
    let complete = snap.schedule_complete();
    let broken = summary.error.is_some() && !complete;
    snap.running = false;
    snap.stopping = false;
    snap.live_games.clear();
    snap.cancelled = summary.cancelled && !complete;
    snap.finished = !broken && !snap.cancelled;
    snap.paused = broken;
    snap.error = summary
        .error
        .as_deref()
        .map(|error| short_reason(error).to_owned());
    snap.refresh_standings();
    snap.status_line = match (&snap.error, snap.unique_played_count()) {
        (Some(error), _) => error.clone(),
        (None, 0) if snap.cancelled => "Stopped before any game finished.".to_owned(),
        (None, 1) if snap.cancelled => "Stopped. The finished game is kept.".to_owned(),
        (None, played) if snap.cancelled => {
            format!("Stopped. The {played} finished games are kept.")
        }
        (None, _) => String::new(),
    };
}

fn play_event(
    roster: Vec<mujrim_benchmarker::strength::TournamentEngine>,
    setup: &TournamentSetup,
    handle: &LiveTournamentHandle,
    folder: PathBuf,
) -> mujrim_benchmarker::strength::TournamentSummary {
    use mujrim_benchmarker::strength::openings::Opening;
    use mujrim_benchmarker::strength::{
        TournamentConfig, TournamentProgress, run_tournament_with_control,
    };

    let format = setup.format;
    let clock_ms = setup.time_control.match_clock().initial.as_millis() as u64;
    let snapshot = Arc::clone(&handle.snapshot);
    let progress: TournamentProgress = Arc::new(move |event| {
        if let Ok(mut guard) = snapshot.lock() {
            follow_event(&mut guard, event, clock_ms);
        }
    });
    let mut match_config = setup.to_match_config();
    match_config.stop_flag = Some(Arc::clone(&handle.cancel));
    match_config.pause_flag = Some(Arc::clone(&handle.pause));
    match_config.game_stops = Some(Arc::clone(&handle.game_stops));
    run_tournament_with_control(
        roster,
        TournamentConfig {
            match_config,
            format,
            swiss_rounds: matches!(format, TournamentFormat::Swiss)
                .then_some(setup.swiss_rounds.max(1) as usize),
            checkpoint_directory: Some(folder),
            completed_pairings: setup.completed_pairings.clone(),
            openings: (!setup.varied_openings).then(|| {
                vec![Opening {
                    initial_fen: mujrim_study::opening::START_FEN.to_owned(),
                    moves: Vec::new(),
                }]
            }),
        },
        Arc::clone(&handle.cancel),
        Some(progress),
    )
}

/// Brings what the window shows up to date with the running event.
fn follow_event(
    snap: &mut tournament_live::LiveTournamentSnapshot,
    event: mujrim_benchmarker::strength::TournamentEvent,
    clock_ms: u64,
) {
    use mujrim_benchmarker::strength::TournamentEvent;
    match event {
        TournamentEvent::Planned {
            total_matches,
            engine_names,
        } => {
            snap.total_matches = snap.total_matches.max(total_matches);
            snap.engine_names = engine_names;
            snap.refresh_standings();
        }
        TournamentEvent::MatchStarted {
            total,
            round,
            white,
            black,
            ..
        } => {
            snap.total_matches = snap.total_matches.max(total);
            snap.current_round = round;
            snap.current_white = white;
            snap.current_black = black;
        }
        TournamentEvent::GameStarted {
            game_key,
            match_index,
            round,
            white,
            black,
            initial_fen,
        } => {
            if snap.live_games.is_empty() && snap.played_games.is_empty() {
                // The engines have started.
                snap.status_line.clear();
            }
            snap.current_round = round;
            snap.current_white.clone_from(&white);
            snap.current_black.clone_from(&black);
            snap.upsert_live_game(tournament_live::LiveGameBoard {
                game_key,
                match_index,
                round,
                white,
                black,
                initial_fen,
                white_clock_ms: Some(clock_ms),
                black_clock_ms: Some(clock_ms),
                clock_synced_ms: Some(tournament_live::now_unix_ms()),
                ..tournament_live::LiveGameBoard::default()
            });
        }
        TournamentEvent::PlyPlayed {
            game_key,
            ply,
            uci,
            score_cp,
            depth,
            nodes,
            moves,
            white_clock_ms,
            black_clock_ms,
        } => snap.apply_ply(
            &game_key,
            ply,
            uci,
            score_cp,
            depth,
            nodes,
            moves,
            white_clock_ms,
            black_clock_ms,
        ),
        TournamentEvent::Thinking {
            game_key,
            score_cp,
            depth,
            nodes,
            pv,
            multipv_lines,
            white_clock_ms,
            black_clock_ms,
        } => snap.apply_thinking(
            &game_key,
            score_cp,
            depth,
            nodes,
            pv,
            multipv_lines
                .into_iter()
                .map(|line| tournament_live::ThinkingLine {
                    multipv: line.multipv,
                    score_cp: line.score,
                    pv: line.pv,
                })
                .collect(),
            white_clock_ms,
            black_clock_ms,
        ),
        TournamentEvent::GameFinished {
            game_key,
            white_score,
            termination,
            moves,
        } => {
            snap.finish_live_game(&game_key, white_score, termination, moves);
            snap.refresh_standings();
        }
        TournamentEvent::GamesKept { match_index, games } => {
            snap.append_match(match_index, games);
            snap.refresh_standings();
        }
        TournamentEvent::MatchFinished {
            index,
            total,
            error,
            game_results,
            games,
            ..
        } => {
            snap.total_matches = snap.total_matches.max(total);
            snap.game_results = game_results;
            snap.append_match(index, games);
            snap.refresh_standings();
            if let Some(error) = error {
                snap.status_line = error;
            }
        }
        TournamentEvent::Cancelled { game_results, .. } => snap.game_results = game_results,
    }
}

pub fn tournament_checkpoint_dir(format: TournamentFormat, tournament_id: &str) -> PathBuf {
    let id: String = tournament_id
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
        .collect();
    let id = if id.is_empty() {
        "event".to_owned()
    } else {
        id
    };
    study_database_path()
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("tournaments")
        .join(tournament_directory_name(format))
        .join(id)
}

pub fn discover_event_checkpoints(
    format: TournamentFormat,
    tournament_id: &str,
    roster_names: &[String],
) -> Vec<mujrim_benchmarker::strength::DuelCheckpoint> {
    let event_dir = tournament_checkpoint_dir(format, tournament_id);
    let format_dir = event_dir.parent().map(PathBuf::from);
    let mut event_scanned = Vec::new();
    for (_path, checkpoint) in mujrim_benchmarker::strength::scan_duel_checkpoints(&event_dir) {
        event_scanned.push(checkpoint);
    }
    let roster = expand_event_roster_names(format, roster_names, &event_scanned);
    let mut scanned = event_scanned;
    if let Some(format_dir) = format_dir {
        for (_path, checkpoint) in mujrim_benchmarker::strength::scan_duel_checkpoints(&format_dir)
        {
            if checkpoint_matches_roster(&checkpoint, roster_names) {
                scanned.push(checkpoint);
            }
        }
    }
    let mut by_pair = std::collections::BTreeMap::<
        (String, String),
        mujrim_benchmarker::strength::DuelCheckpoint,
    >::new();
    for checkpoint in scanned {
        let candidate = checkpoint.candidate_stem();
        let reference = checkpoint.reference_stem();
        if !roster.iter().any(|name| {
            mujrim_benchmarker::strength::sanitized_engine_stem(name)
                == mujrim_benchmarker::strength::sanitized_engine_stem(&candidate)
        }) || !roster.iter().any(|name| {
            mujrim_benchmarker::strength::sanitized_engine_stem(name)
                == mujrim_benchmarker::strength::sanitized_engine_stem(&reference)
        }) {
            continue;
        }
        let key = (
            mujrim_benchmarker::strength::sanitized_engine_stem(&candidate),
            mujrim_benchmarker::strength::sanitized_engine_stem(&reference),
        );
        match by_pair.get(&key) {
            Some(existing) if existing.pairs.len() >= checkpoint.pairs.len() => {}
            _ => {
                by_pair.insert(key, checkpoint);
            }
        }
    }
    by_pair.into_values().collect()
}

fn roster_stem(name: &str) -> String {
    mujrim_benchmarker::strength::sanitized_engine_stem(name)
}

fn checkpoint_matches_roster(
    checkpoint: &mujrim_benchmarker::strength::DuelCheckpoint,
    roster_names: &[String],
) -> bool {
    let [candidate, reference] = checkpoint_engine_stems(checkpoint);
    roster_names
        .iter()
        .any(|name| roster_stem(name) == candidate)
        && roster_names
            .iter()
            .any(|name| roster_stem(name) == reference)
}

fn checkpoint_engine_stems(
    checkpoint: &mujrim_benchmarker::strength::DuelCheckpoint,
) -> [String; 2] {
    [
        mujrim_benchmarker::strength::sanitized_engine_stem(&checkpoint.candidate_stem()),
        mujrim_benchmarker::strength::sanitized_engine_stem(&checkpoint.reference_stem()),
    ]
}

/// Recover the full event roster when a checkpoint/SQLite row was overwritten
/// with a 2-engine stub of a larger simul.
pub fn expand_event_roster_names(
    format: TournamentFormat,
    known_names: &[String],
    checkpoints: &[mujrim_benchmarker::strength::DuelCheckpoint],
) -> Vec<String> {
    let mut discovered = std::collections::BTreeSet::new();
    for checkpoint in checkpoints {
        for stem in checkpoint_engine_stems(checkpoint) {
            discovered.insert(stem);
        }
    }
    if !event_roster_looks_degraded(
        format,
        known_names.len(),
        discovered.len(),
        checkpoints.len(),
    ) {
        return known_names.to_vec();
    }
    let mut by_stem = std::collections::BTreeMap::<String, String>::new();
    for name in known_names {
        by_stem.insert(
            mujrim_benchmarker::strength::sanitized_engine_stem(name),
            name.clone(),
        );
    }
    for stem in discovered {
        by_stem
            .entry(stem.clone())
            .or_insert_with(|| catalog_display_name(&stem, &[]));
    }
    let mut names: Vec<String> = by_stem.into_values().collect();
    names.sort_by_key(|left| left.to_ascii_lowercase());
    names
}

fn event_roster_looks_degraded(
    format: TournamentFormat,
    known: usize,
    discovered: usize,
    files: usize,
) -> bool {
    if known > 2 || discovered <= known || known == 0 {
        return false;
    }
    let small = mujrim_study::tournament::schedule(known, format).len();
    let large = mujrim_study::tournament::schedule(discovered, format).len();
    files > small.saturating_mul(2) && files <= large
}

pub fn infer_resume_concurrency(
    checkpoints: &[mujrim_benchmarker::strength::DuelCheckpoint],
    games_per_encounter: u32,
    checkpoint_concurrency: u32,
    safe: u32,
) -> u32 {
    let inferred = mujrim_benchmarker::strength::infer_event_concurrency(
        checkpoints,
        games_per_encounter.max(1) as usize,
    );
    let safe = safe.min(crate::app_core::layout::LIVE_BOARD_SLOTS as u32);
    if inferred > 1 {
        return inferred.min(safe);
    }
    if checkpoint_concurrency > 1 {
        return checkpoint_concurrency.min(safe);
    }
    if checkpoints.len() > 2 {
        return safe.max(1);
    }
    checkpoint_concurrency.max(1)
}

/// The settings an event was saved with. Events of earlier versions have none.
fn saved_setup(stored: &StoredTournament) -> Option<SavedSetup> {
    stored.setup.as_deref().and_then(SavedSetup::parse)
}

/// Pairings the whole event has.
pub fn planned_matches(stored: &StoredTournament) -> usize {
    let rounds = saved_setup(stored)
        .map(|setup| setup.swiss_rounds)
        .filter(|rounds| *rounds > 0)
        .unwrap_or_else(|| {
            let last = stored.games.iter().map(|game| game.round).max();
            u32::try_from(last.unwrap_or(1)).unwrap_or(1)
        });
    planned_pairings(stored.entrants.len(), stored.format, rounds)
}

/// Adds the games found in the files of an event and tells which of its pairings are done.
///
/// The rounds of a Swiss or a knockout depend on earlier results, so the event itself takes its
/// finished matches from the files when it goes on.
pub fn hydrate_stored_tournament_from_disk(
    stored: &mut StoredTournament,
) -> Vec<mujrim_study::tournament::Pairing> {
    if matches!(
        stored.format,
        TournamentFormat::Swiss | TournamentFormat::Knockout
    ) {
        stored.games = dedupe_stored_games(std::mem::take(&mut stored.games));
        recover_event_status_from_progress(stored);
        return Vec::new();
    }
    let mut roster: Vec<String> = stored
        .entrants
        .iter()
        .map(|entrant| entrant.name.clone())
        .collect();
    if roster.len() < 2 {
        return Vec::new();
    }
    let checkpoints = discover_event_checkpoints(stored.format, &stored.id, &roster);
    let expanded = expand_event_roster_names(stored.format, &roster, &checkpoints);
    if roster.len() <= 2 && expanded.len() > roster.len() {
        roster = expanded;
        stored.entrants = roster
            .iter()
            .enumerate()
            .map(|(index, name)| Entrant {
                id: format!("engine-{index}"),
                name: name.clone(),
                seed_elo: mujrim_study::rating::seed_elo_for_engine(name),
            })
            .collect();
    }
    let games_per_encounter = saved_setup(stored)
        .map(|setup| setup.games_per_encounter as usize)
        .filter(|pairs| *pairs > 0)
        .unwrap_or_else(|| {
            mujrim_benchmarker::strength::infer_games_per_encounter(&checkpoints).max(1)
        });
    let rebuilt = mujrim_benchmarker::strength::reconstruct_tournament(
        &roster,
        stored.format,
        &checkpoints,
        games_per_encounter,
    );
    let disk_games = rebuilt
        .games
        .iter()
        .enumerate()
        .map(|(index, game)| StoredTournamentGame {
            game_index: index,
            round: game.round,
            white: game.white.clone(),
            black: game.black.clone(),
            white_score: game.white_score,
            initial_fen: game.initial_fen.clone(),
            moves: game.moves.clone(),
            termination: Some(game.termination.clone()),
        })
        .collect::<Vec<_>>();
    drop_stopped_games(&mut stored.games, &checkpoints);
    if !disk_games.is_empty() {
        stored.games = union_unique_stored_games(disk_games, std::mem::take(&mut stored.games));
        if !rebuilt.results.is_empty() {
            stored.results = rebuilt.results.clone();
        }
    } else {
        stored.games = dedupe_stored_games(std::mem::take(&mut stored.games));
    }
    trim_tournament_to_roster(stored, &roster, games_per_encounter as u32);
    let from_games = completed_pairings_from_games(
        &roster,
        stored.format,
        &stored.games,
        tournament_live::games_per_match(games_per_encounter as u32),
    );
    recover_event_status_from_progress(stored);
    union_completed_pairings(rebuilt.completed_pairings, from_games)
}

/// Earlier versions saved a stopped game as a draw. The checkpoint still says
/// which games those were.
fn drop_stopped_games(
    games: &mut Vec<StoredTournamentGame>,
    checkpoints: &[mujrim_benchmarker::strength::DuelCheckpoint],
) {
    let stopped = checkpoints
        .iter()
        .flat_map(|checkpoint| {
            let [candidate, reference] = checkpoint_engine_stems(checkpoint);
            checkpoint
                .stopped_pairs
                .iter()
                .flat_map(mujrim_benchmarker::strength::PairRecord::games)
                .filter(|game| !game.termination.is_scored())
                .map(move |game| {
                    if game.candidate_white {
                        (candidate.clone(), reference.clone(), &game.moves)
                    } else {
                        (reference.clone(), candidate.clone(), &game.moves)
                    }
                })
        })
        .collect::<Vec<_>>();
    games.retain(|game| {
        game.is_scored()
            && (game.termination.is_some()
                || !stopped.iter().any(|(white, black, moves)| {
                    *white == roster_stem(&game.white)
                        && *black == roster_stem(&game.black)
                        && **moves == game.moves
                }))
    });
}

/// Keep the games of finished encounters. A resumed event plays the others again.
pub fn keep_finished_encounters(
    stored: &mut StoredTournament,
    completed: &[Pairing],
    games_per_encounter: u32,
) {
    let unordered = |left: usize, right: usize| (left.min(right), left.max(right));
    let entrant = |name: &str| {
        stored
            .entrants
            .iter()
            .position(|entrant| roster_stem(&entrant.name) == roster_stem(name))
    };
    let mut allowed = std::collections::BTreeMap::<(usize, usize), usize>::new();
    for pairing in completed {
        *allowed
            .entry(unordered(pairing.white, pairing.black))
            .or_insert(0) += tournament_live::games_per_match(games_per_encounter);
    }
    let mut games = std::mem::take(&mut stored.games);
    // Prefer the games of the finished round when only one leg was completed.
    games.sort_by_key(|game| {
        !completed.iter().any(|pairing| {
            pairing.round == game.round
                && entrant(&game.white)
                    .zip(entrant(&game.black))
                    .is_some_and(|(white, black)| {
                        unordered(white, black) == unordered(pairing.white, pairing.black)
                    })
        })
    });
    games.retain(|game| {
        entrant(&game.white)
            .zip(entrant(&game.black))
            .and_then(|(white, black)| allowed.get_mut(&unordered(white, black)))
            .is_some_and(|left| {
                let keep = *left > 0;
                *left = left.saturating_sub(1);
                keep
            })
    });
    for (index, game) in games.iter_mut().enumerate() {
        game.game_index = index;
    }
    stored.games = games;
    stored.results.retain(|result| {
        completed.iter().any(|pairing| {
            pairing.round == result.pairing.round
                && unordered(pairing.white, pairing.black)
                    == unordered(result.pairing.white, result.pairing.black)
        })
    });
}

pub fn trim_tournament_to_roster(
    stored: &mut StoredTournament,
    locked_names: &[String],
    games_per_encounter: u32,
) {
    if locked_names.len() < 2 {
        stored.games = dedupe_stored_games(std::mem::take(&mut stored.games));
        return;
    }
    let allowed = locked_names
        .iter()
        .map(|name| roster_stem(name))
        .collect::<std::collections::BTreeSet<_>>();
    stored
        .entrants
        .retain(|entrant| allowed.contains(&roster_stem(&entrant.name)));
    for (index, entrant) in stored.entrants.iter_mut().enumerate() {
        entrant.id = format!("engine-{index}");
    }
    let cap = tournament_live::games_per_match(games_per_encounter.max(1));
    let mut kept = Vec::new();
    // Two engines can meet again in another round.
    let mut per_pair = std::collections::BTreeMap::<(usize, String, String), usize>::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut keys = tournament_live::GameKeys::default();
    for mut game in std::mem::take(&mut stored.games) {
        if !allowed.contains(&roster_stem(&game.white))
            || !allowed.contains(&roster_stem(&game.black))
        {
            continue;
        }
        if !seen.insert(stored_game_key(&mut keys, &game)) {
            continue;
        }
        let key = (game.round, game.white.clone(), game.black.clone());
        let count = per_pair.entry(key).or_insert(0);
        if *count >= cap {
            continue;
        }
        *count += 1;
        game.game_index = kept.len();
        kept.push(game);
    }
    stored.games = kept;
    stored.results.retain(|result| {
        result.pairing.white < stored.entrants.len() && result.pairing.black < stored.entrants.len()
    });
}

pub fn completed_pairings_from_games(
    names: &[String],
    format: TournamentFormat,
    games: &[StoredTournamentGame],
    games_per_pairing: usize,
) -> Vec<Pairing> {
    if names.len() < 2 || games_per_pairing == 0 {
        return Vec::new();
    }
    let mut directed = std::collections::BTreeMap::<(String, String), usize>::new();
    let mut by_round = std::collections::BTreeMap::<(usize, [String; 2]), usize>::new();
    let encounter = |left: &str, right: &str| {
        let mut stems = [roster_stem(left), roster_stem(right)];
        stems.sort();
        stems
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut keys = tournament_live::GameKeys::default();
    for game in games {
        if !game.is_scored() || !seen.insert(stored_game_key(&mut keys, game)) {
            continue;
        }
        *directed
            .entry((roster_stem(&game.white), roster_stem(&game.black)))
            .or_insert(0) += 1;
        *by_round
            .entry((game.round, encounter(&game.white, &game.black)))
            .or_insert(0) += 1;
    }
    mujrim_study::tournament::schedule(names.len(), format)
        .into_iter()
        .filter(|pairing| {
            let (Some(white), Some(black)) = (names.get(pairing.white), names.get(pairing.black))
            else {
                return false;
            };
            let count = directed
                .get(&(roster_stem(white), roster_stem(black)))
                .max(by_round.get(&(pairing.round, encounter(white, black))))
                .copied()
                .unwrap_or(0);
            count >= games_per_pairing
        })
        .collect()
}

fn union_completed_pairings(left: Vec<Pairing>, right: Vec<Pairing>) -> Vec<Pairing> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for pairing in left.into_iter().chain(right) {
        if seen.insert((pairing.round, pairing.white, pairing.black)) {
            out.push(pairing);
        }
    }
    out
}

pub fn recover_event_status_from_progress(stored: &mut StoredTournament) {
    let planned = planned_tournament_games(stored);
    let played = unique_stored_game_count(&stored.games);
    if played >= planned && stored.status.is_resumable() {
        stored.status = EventStatus::Finished;
    } else if stored.setup.is_none()
        && played * 2 < planned
        && stored.status == EventStatus::Finished
    {
        stored.status = EventStatus::Paused;
    }
}

/// "5 of 12 games" and where the event stands.
pub fn event_progress_text(tournament: &StoredTournament, running: bool) -> String {
    let played = unique_stored_game_count(&tournament.games);
    let planned = planned_tournament_games(tournament);
    let games = match played {
        1 => "1 game".to_owned(),
        _ => format!("{played} games"),
    };
    match tournament.status {
        _ if running => format!("{played} of {planned} games, running"),
        EventStatus::Finished => games,
        EventStatus::Cancelled => format!("{games}, stopped"),
        _ if played < planned => format!("{played} of {planned} games, can go on"),
        _ => games,
    }
}

/// How long ago something happened: "3 days ago".
pub fn age_text(then: i64, now: i64) -> String {
    let minutes = now.saturating_sub(then).max(0) / 60;
    let (count, unit) = match minutes {
        0 => return "just now".to_owned(),
        1..60 => (minutes, "minute"),
        60..1_440 => (minutes / 60, "hour"),
        1_440..43_200 => (minutes / 1_440, "day"),
        43_200..525_600 => (minutes / 43_200, "month"),
        _ => (minutes / 525_600, "year"),
    };
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {unit}{plural} ago")
}

pub fn planned_tournament_games(tournament: &StoredTournament) -> usize {
    planned_tournament_games_with(tournament, 0)
}

pub fn planned_tournament_games_with(
    tournament: &StoredTournament,
    games_per_encounter: u32,
) -> usize {
    let pairings = planned_matches(tournament);
    if pairings == 0 {
        return unique_stored_game_count(&tournament.games);
    }
    let games_per_encounter = match games_per_encounter {
        0 => saved_setup(tournament).map_or(0, |setup| setup.games_per_encounter),
        known => known,
    };
    pairings.saturating_mul(games_per_pairing(&tournament.games, games_per_encounter))
}

fn stored_game_key(
    keys: &mut tournament_live::GameKeys,
    game: &StoredTournamentGame,
) -> tournament_live::GameKey {
    keys.key(
        &game.white,
        &game.black,
        &game.initial_fen,
        &game.moves,
        game.white_score,
    )
}

fn unique_stored_game_count(games: &[StoredTournamentGame]) -> usize {
    let mut keys = tournament_live::GameKeys::default();
    games
        .iter()
        .filter(|game| game.is_scored())
        .map(|game| stored_game_key(&mut keys, game))
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

fn dedupe_stored_games(games: Vec<StoredTournamentGame>) -> Vec<StoredTournamentGame> {
    union_unique_stored_games(games, Vec::new())
}

fn union_unique_stored_games(
    primary: Vec<StoredTournamentGame>,
    extra: Vec<StoredTournamentGame>,
) -> Vec<StoredTournamentGame> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for list in [primary, extra] {
        let mut keys = tournament_live::GameKeys::default();
        for mut game in list {
            if game.is_scored() && seen.insert(stored_game_key(&mut keys, &game)) {
                game.game_index = out.len();
                out.push(game);
            }
        }
    }
    out
}

fn games_per_pairing(games: &[StoredTournamentGame], games_per_encounter: u32) -> usize {
    if games_per_encounter > 0 {
        return tournament_live::games_per_match(games_per_encounter);
    }
    let mut per_pair = std::collections::BTreeMap::<(String, String), usize>::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut keys = tournament_live::GameKeys::default();
    for game in games {
        if !seen.insert(stored_game_key(&mut keys, game)) {
            continue;
        }
        *per_pair
            .entry((game.white.clone(), game.black.clone()))
            .or_insert(0) += 1;
    }
    let mode = per_pair
        .values()
        .fold(
            std::collections::BTreeMap::<usize, usize>::new(),
            |mut counts, count| {
                *counts.entry(*count).or_insert(0) += 1;
                counts
            },
        )
        .into_iter()
        .max_by_key(|(size, seen)| (*seen, *size))
        .map(|(size, _)| size)
        .unwrap_or(0);
    match mode {
        0 => 1,
        1..=8 => mode,
        _ => tournament_live::games_per_match(2),
    }
}

pub fn merge_stored_tournaments(
    existing: StoredTournament,
    incoming: StoredTournament,
) -> StoredTournament {
    if existing.id != incoming.id {
        return incoming;
    }
    let mut merged = incoming;
    if (existing.entrants.len() >= 3 && merged.entrants.len() != existing.entrants.len())
        || existing.entrants.len() > merged.entrants.len()
    {
        merged.entrants = existing.entrants;
    }
    merged.games = union_unique_stored_games(existing.games, merged.games);
    if existing.results.len() > merged.results.len() {
        merged.results = existing.results;
    }
    merged.setup = merged.setup.or(existing.setup);
    // A window that lost track of the plan must not end an event, but Stop does.
    if merged.setup.is_none()
        && existing.status.is_resumable()
        && merged.status == EventStatus::Finished
        && merged.games.len() < planned_tournament_games(&merged)
    {
        merged.status = existing.status;
    }
    merged
}

/// The program an event means by a name: one of the known engines, or else one of the files the
/// event was set up with.
pub fn engine_path_for_name(
    name: &str,
    files: &[PathBuf],
    known: &[QuickTournamentEngine],
) -> Option<PathBuf> {
    let wanted = roster_stem(name);
    let file_stem = |path: &Path| {
        path.file_stem()
            .map(|stem| roster_stem(&stem.to_string_lossy()))
    };
    known
        .iter()
        .find(|engine| roster_stem(&engine.name) == wanted)
        .or_else(|| {
            known.iter().find(|engine| {
                engine_identity_key(&engine.path) == wanted
                    || file_stem(&engine.path).as_ref() == Some(&wanted)
            })
        })
        .map(|engine| engine.path.clone())
        .or_else(|| {
            files
                .iter()
                .find(|path| file_stem(path).as_ref() == Some(&wanted))
                .cloned()
        })
}

/// Brings back the settings and the finished pairings of an event.
///
/// Fails if one of its engines is gone, because the others would play a different event.
pub fn restore_setup_from_event(
    setup: &mut TournamentSetup,
    stored: &mut StoredTournament,
    catalog: &[QuickTournamentEngine],
) -> Result<(), String> {
    setup.event.clone_from(&stored.name);
    setup.format = stored.format;
    let saved = saved_setup(stored);
    if let Some(saved) = saved.as_ref() {
        saved.apply(setup);
    }
    setup.completed_pairings = hydrate_stored_tournament_from_disk(stored);
    let names = stored
        .entrants
        .iter()
        .map(|entrant| entrant.name.clone())
        .collect::<Vec<_>>();
    let mut missing = Vec::new();
    let mut paths = Vec::with_capacity(names.len());
    for name in &names {
        match engine_path_for_name(name, &setup.selected_engine_paths, catalog) {
            Some(path) => paths.push(path),
            None => missing.push(name.as_str()),
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "“{}” cannot go on without {}. Add the engine again, or start a new event.",
            stored.name,
            missing.join(" and ")
        ));
    }
    setup.selected_engine_paths = paths;
    if saved.is_none() {
        let checkpoints = discover_event_checkpoints(stored.format, &stored.id, &names);
        let pairs = mujrim_benchmarker::strength::infer_games_per_encounter(&checkpoints) as u32;
        setup.games_per_encounter = setup.games_per_encounter.max(pairs);
        setup.concurrency = infer_resume_concurrency(
            &checkpoints,
            setup.games_per_encounter,
            setup.concurrency,
            crate::app_core::tournament_setup::detected_safe_games(),
        );
    }
    setup.sanitize_for_gui();
    Ok(())
}

pub fn stored_from_engine_paths(
    id: &str,
    name: &str,
    format: TournamentFormat,
    created_at: i64,
    paths: &[PathBuf],
    catalog: &[crate::app_core::engine::QuickTournamentEngine],
) -> StoredTournament {
    let entrants = paths
        .iter()
        .enumerate()
        .map(|(index, path)| {
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "engine".to_owned());
            let from_catalog = catalog
                .iter()
                .find(|engine| engine_identity_key(&engine.path) == engine_identity_key(path));
            let display = from_catalog
                .map(|engine| engine.name.clone())
                .unwrap_or_else(|| catalog_display_name(&stem, &[]));
            Entrant {
                id: format!("engine-{index}"),
                name: display.clone(),
                seed_elo: mujrim_study::rating::seed_elo_for_engine(&display),
            }
        })
        .collect();
    StoredTournament {
        id: id.to_owned(),
        name: name.to_owned(),
        format,
        created_at,
        status: EventStatus::Paused,
        entrants,
        results: Vec::new(),
        games: Vec::new(),
        setup: None,
    }
}

/// The snapshot of an event that is not running, from what was saved of it.
pub fn seed_live_snapshot_from_stored(
    snap: &mut tournament_live::LiveTournamentSnapshot,
    stored: &StoredTournament,
    games_per_encounter: u32,
) {
    snap.format_label = stored.format.to_string();
    snap.engine_names = stored
        .entrants
        .iter()
        .map(|entrant| entrant.name.clone())
        .collect();
    snap.total_matches = planned_matches(stored);
    snap.played_games = stored_to_played(&stored.games).into();
    snap.game_results = stored.results.clone();
    snap.standings = tournament_live::standings_from_played(
        &snap.engine_names,
        stored.format,
        &snap.played_games,
    );
    snap.games_per_encounter = games_per_encounter.max(1);
    let per_match = tournament_live::games_per_match(snap.games_per_encounter);
    snap.completed_matches = snap
        .unique_played_count()
        .checked_div(per_match)
        .unwrap_or(0);
    snap.paused = stored.status.is_resumable();
    snap.cancelled = stored.status == EventStatus::Cancelled;
    snap.finished = !snap.paused && !snap.cancelled;
    snap.live_games.clear();
    snap.stopping = false;
    snap.error = None;
    snap.status_line.clear();
}

pub fn tournament_directory_name(format: TournamentFormat) -> &'static str {
    match format {
        TournamentFormat::RoundRobin => "round-robin",
        TournamentFormat::DoubleRoundRobin => "double-round-robin",
        TournamentFormat::Swiss => "swiss",
        TournamentFormat::Knockout => "knockout",
    }
}

pub fn board_at_ply(
    initial_fen: &str,
    moves: &[String],
    ply: usize,
) -> Result<types::Board, String> {
    if ply > moves.len() {
        return Err(format!("ply {ply} is beyond the {}-ply game", moves.len()));
    }
    let state = replay_study_game(initial_fen, &moves[..ply])?;
    Ok(state.board)
}

pub fn annotated_move_label(notation: &str, annotation: Option<MoveAnnotation>) -> String {
    annotation.map_or_else(
        || notation.to_owned(),
        |annotation| format!("{notation} {}", annotation.symbol()),
    )
}

/// One move in the table of a game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveCell {
    /// How many moves have been played once this one is.
    pub ply: usize,
    pub san: String,
    pub verdict: Option<MoveAnnotation>,
    pub score: Option<String>,
}

/// A numbered pair of moves. White's is missing where the game began with Black to move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveTableRow {
    pub number: usize,
    pub white: Option<MoveCell>,
    pub black: Option<MoveCell>,
}

/// How many half-moves came before a position, which may name its variant.
fn half_moves_before(fen: &str) -> usize {
    mujrim_study::reading::before(types::split_fen(fen).1)
}

/// The number of the move that is made after `made` others from this position.
pub fn move_number(fen: &str, made: usize) -> usize {
    (half_moves_before(fen) + made) / 2 + 1
}

pub fn move_table(
    initial_fen: &str,
    moves: &[String],
    annotations: &[Option<MoveAnnotation>],
    scores: &[Option<i32>],
) -> Vec<MoveTableRow> {
    let first = move_number(initial_fen, 0);
    let black_begins = half_moves_before(initial_fen) % 2 == 1;
    let mut cells = san_annotated_moves(initial_fen, moves, &[])
        .into_iter()
        .enumerate()
        .map(|(index, san)| {
            let annotation = annotations.get(index).copied().flatten();
            MoveCell {
                ply: index + 1,
                san,
                verdict: annotation,
                score: scores.get(index).copied().flatten().map(score_text),
            }
        });
    let mut rows = Vec::with_capacity(moves.len() / 2 + 1);
    if black_begins && !moves.is_empty() {
        rows.push(MoveTableRow {
            number: first,
            white: None,
            black: cells.next(),
        });
    }
    while let Some(white) = cells.next() {
        rows.push(MoveTableRow {
            number: first + rows.len(),
            white: Some(white),
            black: cells.next(),
        });
    }
    rows
}

/// A day since 1970 as PGN writes it, "2026.12.31".
pub fn pgn_date(day: u64) -> String {
    // Years that start in March have their leap day at the end.
    let days = day + 719_468;
    let era = days / 146_097;
    let of_era = days % 146_097;
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = era * 400 + year + u64::from(month <= 2);
    format!("{year:04}.{month:02}.{day:02}")
}

pub fn current_game_record(
    white: &str,
    black: &str,
    event: &str,
    site: &str,
    initial_fen: &str,
    moves: &[String],
    result: &str,
) -> GameRecord {
    GameRecord {
        event: if event.trim().is_empty() {
            "Mujrim Game".to_owned()
        } else {
            event.to_owned()
        },
        site: if site.trim().is_empty() {
            "Local".to_owned()
        } else {
            site.to_owned()
        },
        date: String::new(),
        round: String::new(),
        white: white.to_owned(),
        black: black.to_owned(),
        result: result.to_owned(),
        initial_fen: if initial_fen.is_empty() {
            mujrim_study::opening::START_FEN.to_owned()
        } else {
            initial_fen.to_owned()
        },
        moves: moves.to_vec(),
        comments: mujrim_study::explain::comments_for_line(
            if initial_fen.is_empty() {
                mujrim_study::opening::START_FEN
            } else {
                initial_fen
            },
            moves,
        ),
        signs: Vec::new(),
    }
}

pub fn played_game_record(
    event: &str,
    site: &str,
    game: &tournament_live::PlayedGame,
) -> GameRecord {
    GameRecord {
        event: event.to_owned(),
        site: site.to_owned(),
        date: String::new(),
        round: game.round.to_string(),
        white: game.white.clone(),
        black: game.black.clone(),
        result: game_export::result_from_white_score(game.white_score).to_owned(),
        initial_fen: game.initial_fen.clone(),
        moves: game.moves.clone(),
        comments: Vec::new(),
        signs: Vec::new(),
    }
}

pub fn stored_game_record(event: &str, site: &str, game: &StoredTournamentGame) -> GameRecord {
    GameRecord {
        event: event.to_owned(),
        site: site.to_owned(),
        date: String::new(),
        round: game.round.to_string(),
        white: game.white.clone(),
        black: game.black.clone(),
        result: game_export::result_from_white_score(game.white_score).to_owned(),
        initial_fen: game.initial_fen.clone(),
        moves: game.moves.clone(),
        comments: Vec::new(),
        signs: Vec::new(),
    }
}

pub fn tournament_records(
    event: &str,
    site: &str,
    played: &[tournament_live::PlayedGame],
    stored: &[StoredTournamentGame],
) -> Vec<GameRecord> {
    if !played.is_empty() {
        played
            .iter()
            .map(|game| played_game_record(event, site, game))
            .collect()
    } else {
        stored
            .iter()
            .map(|game| stored_game_record(event, site, game))
            .collect()
    }
}

pub fn snapshot_to_stored(
    id: &str,
    name: &str,
    format: TournamentFormat,
    created_at: i64,
    snap: &tournament_live::LiveTournamentSnapshot,
    setup: Option<String>,
) -> StoredTournament {
    StoredTournament {
        id: id.to_owned(),
        name: name.to_owned(),
        format,
        created_at,
        status: EventStatus::from_flags(snap.paused, snap.running, snap.cancelled, snap.finished),
        entrants: snap
            .engine_names
            .iter()
            .enumerate()
            .map(|(index, name)| Entrant {
                id: format!("engine-{index}"),
                name: name.clone(),
                seed_elo: mujrim_study::rating::seed_elo_for_engine(name),
            })
            .collect(),
        results: snap.game_results.clone(),
        games: snap
            .played_games
            .iter()
            .map(|game| StoredTournamentGame {
                game_index: game.id,
                round: game.round,
                white: game.white.clone(),
                black: game.black.clone(),
                white_score: game.white_score,
                initial_fen: game.initial_fen.clone(),
                moves: game.moves.clone(),
                termination: game.termination.clone(),
            })
            .collect(),
        setup,
    }
}

pub fn stored_to_played(games: &[StoredTournamentGame]) -> Vec<tournament_live::PlayedGame> {
    games
        .iter()
        .enumerate()
        .map(|(id, game)| tournament_live::PlayedGame {
            id,
            // Which match of a running event it belongs to is not known.
            match_index: 0,
            round: game.round,
            white: game.white.clone(),
            black: game.black.clone(),
            white_score: game.white_score,
            initial_fen: game.initial_fen.clone(),
            moves: game.moves.clone(),
            termination: game.termination.clone(),
        })
        .collect()
}

/// Puts a game into the library.
pub fn save_game(database: &mut StudyDatabase, game: &GameRecord) -> Result<String, String> {
    let pgn = game_export::encode_games(std::slice::from_ref(game), GameExportFormat::Pgn)?;
    database.import_pgn(
        mujrim_study::database::GameMetadata {
            event: game.event.clone(),
            site: game.site.clone(),
            date: game.date.clone(),
            round: game.round.clone(),
            white: game.white.clone(),
            black: game.black.clone(),
            result: game.result.clone(),
            ..Default::default()
        },
        &String::from_utf8_lossy(&pgn),
    )
}

/// Brings an event up to date in the library, and returns it as it is there now.
pub fn persist_live_tournament(
    database: &mut StudyDatabase,
    id: &str,
    created_at: i64,
    snap: &tournament_live::LiveTournamentSnapshot,
    setup: &TournamentSetup,
) -> Result<StoredTournament, String> {
    let incoming = snapshot_to_stored(
        id,
        &setup.event,
        setup.format,
        created_at,
        snap,
        SavedSetup::from(setup).to_text(),
    );
    let mut stored = match database.load_tournament(id)? {
        Some(existing) => merge_stored_tournaments(existing, incoming),
        None => incoming,
    };
    trim_tournament_to_roster(
        &mut stored,
        &snap.engine_names,
        snap.games_per_encounter.max(1),
    );
    recover_event_status_from_progress(&mut stored);
    database.save_tournament(&stored)?;
    Ok(stored)
}

pub fn export_records_to_path(
    records: &[GameRecord],
    path: &Path,
) -> Result<GameExportFormat, String> {
    if records.is_empty() {
        return Err("No games to export.".to_owned());
    }
    game_export::write_games(records, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::engine::{GameMode, PlayerConfig, QuickTournamentEngine};
    use mujrim_study::annotation::MoveAnnotation;
    use mujrim_study::opening::START_FEN;
    use mujrim_study::tournament::Termination;

    #[test]
    fn the_explorer_counts_each_game_once() {
        let path = crate::app_core::storage::data_dir().join("counted");
        let mut database = StudyDatabase::open(&path).expect("a library");
        let add = |number: usize, database: &mut StudyDatabase| {
            let moves = ["e2e4", "e7e5"].map(str::to_owned);
            let white = format!("Ada {number}");
            let game = current_game_record(&white, "Bo", "", "", START_FEN, &moves, "1-0");
            save_game(database, &game).expect("a saved game")
        };
        let first = add(1, &mut database);
        add(2, &mut database);
        let mut counted = CountedOpenings::default();
        let games = |counted: &CountedOpenings| {
            let moves = counted.explorer.moves(START_FEN);
            assert_eq!((moves.len(), moves[0].0), (1, "e2e4"));
            counted.games
        };
        assert_eq!(counted.catch_up(&path, &database), 2);
        assert_eq!(counted.catch_up(&path, &database), 0, "nothing is new");
        add(3, &mut database);
        assert_eq!(counted.catch_up(&path, &database), 1);
        assert_eq!(games(&counted), 3);
        database.delete_game(&first).expect("deleted");
        assert_eq!(counted.catch_up(&path, &database), 2, "counted anew");
        assert_eq!(games(&counted), 2);
    }

    #[test]
    fn moves_are_numbered_from_where_a_game_begins() {
        let start = mujrim_study::opening::START_FEN;
        assert_eq!([0, 1, 2].map(|made| move_number(start, made)), [1, 1, 2]);
        let later = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 7";
        for fen in [later.to_owned(), format!("atomic {later}")] {
            assert_eq!([0, 1, 2].map(|made| move_number(&fen, made)), [7, 8, 8]);
        }
    }

    #[test]
    fn the_newest_game_comes_first_and_one_without_a_date_last() {
        let game = |date: &str| GameSummary {
            id: date.to_owned(),
            metadata: GameMetadata {
                date: date.to_owned(),
                ..GameMetadata::default()
            },
        };
        let mut games = ["2026.??.??", "2025.01.02", "2026.12.31", "2026.01.01"].map(game);
        newest_first(&mut games);
        let dates = games.map(|game| game.id);
        assert_eq!(
            dates,
            ["2026.12.31", "2026.01.01", "2025.01.02", "2026.??.??"]
        );
    }

    #[test]
    fn board_ply_nav_matches_arrow_keys() {
        assert_eq!(BoardPlyNav::First.target(5, 10), 0);
        assert_eq!(BoardPlyNav::Prev.target(5, 10), 4);
        assert_eq!(BoardPlyNav::Next.target(5, 10), 6);
        assert_eq!(BoardPlyNav::Last.target(5, 10), 10);
        assert_eq!(BoardPlyNav::Next.target(10, 10), 10);
        assert_eq!(BoardPlyNav::Prev.target(0, 10), 0);
    }

    #[test]
    fn thousands_stand_apart() {
        let texts = [0, 999, 1000, 1_204_118].map(grouped);
        assert_eq!(texts, ["0", "999", "1,000", "1,204,118"]);
    }

    #[test]
    fn a_saved_game_reads_back_with_its_date_and_moves() {
        types::init();
        let folder = crate::app_core::storage::data_dir().join("save-game");
        let mut database = StudyDatabase::open(folder).expect("open study");
        let start = "4k3/8/8/8/8/2N5/8/4K1N1 b - - 0 1";
        let game = GameRecord {
            date: pgn_date(20_818),
            ..current_game_record(
                "Ada",
                "Bo",
                "",
                "",
                start,
                &["e8d8".into(), "c3e2".into()],
                "1-0",
            )
        };
        let id = save_game(&mut database, &game).expect("saved");
        let text = database.load_pgn(&id).expect("the file");
        assert!(text.contains("1... Kd8"), "{text}");
        assert!(text.contains("Nce2"), "{text}");
        let read = database.load_game(&id).expect("the game");
        assert_eq!(read.moves, game.moves);
        assert_eq!(read.initial_fen, start);
        assert_eq!(read.metadata.date, "2026.12.31");
        assert_eq!(read.metadata.white, "Ada");
    }

    #[test]
    fn dates_know_leap_years() {
        assert_eq!(pgn_date(0), "1970.01.01");
        assert_eq!(pgn_date(11_016), "2000.02.29");
        assert_eq!(pgn_date(11_017), "2000.03.01");
        assert_eq!(pgn_date(19_782), "2024.02.29");
    }

    #[test]
    fn next_incremental_uci_accepts_a_single_new_ply() {
        assert_eq!(
            next_incremental_uci(&["e2e4".into()], &["e2e4".into(), "e7e5".into()]),
            Some("e7e5".into())
        );
        assert_eq!(
            next_incremental_uci(&["e2e4".into()], &["d2d4".into()]),
            None
        );
        assert_eq!(
            next_incremental_uci(&[], &["e2e4".into()]),
            Some("e2e4".into())
        );
    }

    #[test]
    fn review_badge_uses_destination_square_and_classification() {
        types::init();
        let badge = review_annotation_badge(
            mujrim_study::opening::START_FEN,
            &["e2e4".to_owned()],
            Some(1),
            &[Some(MoveAnnotation::Sigma)],
        )
        .expect("badge");
        assert_eq!(badge.0, types::Square::from_index(28));
        assert_eq!(badge.1, MoveAnnotation::Sigma);
    }

    #[test]
    fn all_tournament_formats_have_stable_checkpoint_directories() {
        let names = TournamentFormat::ALL.map(tournament_directory_name);
        assert_eq!(
            names,
            ["round-robin", "double-round-robin", "swiss", "knockout"]
        );
        let dir = tournament_checkpoint_dir(TournamentFormat::RoundRobin, "t-99");
        assert!(dir.ends_with(Path::new("tournaments/round-robin/t-99")));
    }

    #[test]
    fn planned_games_count_both_colors_in_an_encounter() {
        let mut tournament = StoredTournament {
            id: "t-both".into(),
            name: "Both ways".into(),
            format: TournamentFormat::DoubleRoundRobin,
            created_at: 1,
            status: EventStatus::Paused,
            entrants: (0..4)
                .map(|index| Entrant {
                    id: format!("e{index}"),
                    name: format!("E{index}"),
                    seed_elo: None,
                })
                .collect(),
            results: Vec::new(),
            games: vec![
                StoredTournamentGame {
                    game_index: 0,
                    round: 1,
                    white: "E0".into(),
                    black: "E1".into(),
                    white_score: 1.0,
                    initial_fen: mujrim_study::opening::START_FEN.into(),
                    moves: vec!["m0".into()],
                    termination: None,
                },
                StoredTournamentGame {
                    game_index: 1,
                    round: 1,
                    white: "E0".into(),
                    black: "E1".into(),
                    white_score: 0.5,
                    initial_fen: mujrim_study::opening::START_FEN.into(),
                    moves: vec!["m1".into()],
                    termination: None,
                },
                StoredTournamentGame {
                    game_index: 2,
                    round: 1,
                    white: "E1".into(),
                    black: "E0".into(),
                    white_score: 0.0,
                    initial_fen: mujrim_study::opening::START_FEN.into(),
                    moves: vec!["m2".into()],
                    termination: None,
                },
                StoredTournamentGame {
                    game_index: 3,
                    round: 1,
                    white: "E1".into(),
                    black: "E0".into(),
                    white_score: 0.5,
                    initial_fen: mujrim_study::opening::START_FEN.into(),
                    moves: vec!["m3".into()],
                    termination: None,
                },
            ],
            setup: None,
        };
        let pairings =
            mujrim_study::tournament::schedule(4, TournamentFormat::DoubleRoundRobin).len();
        assert_eq!(pairings, 12);
        assert_eq!(planned_tournament_games(&tournament), 24);
        assert_eq!(planned_tournament_games_with(&tournament, 2), 48);
        assert_eq!(
            event_progress_text(&tournament, false),
            "4 of 24 games, can go on"
        );
        let mut exploded = tournament.clone();
        exploded.games.extend(tournament.games.clone());
        exploded.games.extend(tournament.games.clone());
        assert_eq!(exploded.games.len(), 12);
        assert_eq!(planned_tournament_games(&exploded), 24);
        assert_eq!(unique_stored_game_count(&exploded.games), 4);
        tournament.status = EventStatus::Finished;
        recover_event_status_from_progress(&mut tournament);
        assert_eq!(tournament.status, EventStatus::Paused);
    }

    fn two_engine_event(status: EventStatus, games: Vec<StoredTournamentGame>) -> StoredTournament {
        StoredTournament {
            id: "t-two".into(),
            name: "Two engines".into(),
            format: TournamentFormat::RoundRobin,
            created_at: 1,
            status,
            entrants: ["Alpha", "Beta"]
                .iter()
                .enumerate()
                .map(|(index, name)| Entrant {
                    id: format!("engine-{index}"),
                    name: (*name).into(),
                    seed_elo: None,
                })
                .collect(),
            results: Vec::new(),
            games,
            setup: None,
        }
    }

    fn stored_game(
        white: &str,
        black: &str,
        moves: &[&str],
        white_score: f64,
        termination: Option<Termination>,
    ) -> StoredTournamentGame {
        StoredTournamentGame {
            game_index: 0,
            round: 1,
            white: white.into(),
            black: black.into(),
            white_score,
            initial_fen: mujrim_study::opening::START_FEN.into(),
            moves: moves.iter().map(|uci| (*uci).to_owned()).collect(),
            termination,
        }
    }

    #[test]
    fn games_an_earlier_version_scored_while_stopping_are_dropped() {
        use mujrim_benchmarker::strength::{DuelCheckpoint, read_duel_checkpoint};
        let path =
            std::env::temp_dir().join(format!("mujrim-stopped-{}.jsonl", std::process::id()));
        let game = |termination: &str, uci: &str| {
            format!(
                r#"{{"outcome":"draw","termination":"{termination}","plies":1,"nodes":0,"elapsed_ms":1,"moves":["{uci}"]}}"#
            )
        };
        let header = r#"{"type":"mujrim-duel-checkpoint","candidate":{"path":"/engines/alpha"},"reference":{"path":"/engines/beta"}}"#;
        let pair = format!(
            r#"{{"type":"pair","index":0,"candidate_white":{},"candidate_black":{}}}"#,
            game("draw_rule", "e2e4"),
            game("aborted", "d2d4")
        );
        std::fs::write(&path, format!("{header}\n{pair}\n")).unwrap();
        let checkpoint: DuelCheckpoint = read_duel_checkpoint(&path).unwrap();
        std::fs::remove_file(&path).unwrap();

        let mut games = vec![
            stored_game("Alpha", "Beta", &["e2e4"], 0.5, None),
            stored_game("Beta", "Alpha", &["d2d4"], 0.5, None),
            stored_game("Alpha", "Beta", &[], 0.5, None),
        ];
        drop_stopped_games(&mut games, &[checkpoint]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].moves, ["e2e4"]);
    }

    #[test]
    fn forfeits_without_a_move_are_counted_one_by_one() {
        let crash = || Some(Termination::Forfeit("engine closed".into()));
        let games = vec![
            stored_game("Alpha", "Beta", &[], 0.0, crash()),
            stored_game("Alpha", "Beta", &[], 0.0, crash()),
            stored_game("Beta", "Alpha", &[], 1.0, crash()),
            stored_game("Beta", "Alpha", &[], 1.0, crash()),
        ];
        assert_eq!(unique_stored_game_count(&games), 4);
        // The same list read twice is still the same four games.
        let merged = union_unique_stored_games(games.clone(), games);
        assert_eq!(merged.len(), 4);
        let mut event = two_engine_event(EventStatus::InProgress, merged);
        recover_event_status_from_progress(&mut event);
        assert_eq!(event.status, EventStatus::Finished);
    }

    #[cfg(unix)]
    #[test]
    fn stopping_an_event_early_shows_nothing_as_played() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("mujrim-early-stop-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let engines = ["slow-one", "slow-two"].map(|name| {
            let path = folder.join(name);
            // Shakes hands, then thinks until it is told to stop.
            std::fs::write(
                &path,
                "#!/bin/sh\nwhile read -r line; do\ncase \"$line\" in\nuci) echo uciok ;;\n\
                 isready) echo readyok ;;\nstop) echo 'bestmove 0000' ;;\nquit) exit 0 ;;\n\
                 esac\ndone\n",
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            QuickTournamentEngine {
                name: name.to_owned(),
                path,
                search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
            }
        });
        let setup = TournamentSetup {
            games_per_encounter: 1,
            ..TournamentSetup::default()
        };
        let handle = tournament_live::LiveTournamentHandle::new(setup.format);
        let event = {
            let (handle, folder) = (handle.clone(), folder.clone());
            std::thread::spawn(move || {
                run_quick_tournament(engines.to_vec(), setup, handle, folder)
            })
        };
        let started = std::time::Instant::now();
        while handle.clone_snapshot().live_games.is_empty() {
            assert!(started.elapsed().as_secs() < 20, "no game started");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        handle.request_cancel();
        event.join().unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let snap = handle.clone_snapshot();
        assert_eq!(snap.error, None);
        assert_eq!(snap.unique_played_count(), 0);
        assert!(snap.live_games.is_empty());
        assert_eq!(snap.phase(), tournament_live::EventPhase::Stopped);
        assert_eq!(snap.status_line, "Stopped before any game finished.");
        let stored = snapshot_to_stored(
            "t-early",
            "Early",
            TournamentFormat::RoundRobin,
            1,
            &snap,
            None,
        );
        assert_eq!(stored.status, EventStatus::Cancelled);
        assert!(stored.games.is_empty());
    }

    #[test]
    fn a_stopped_event_stays_stopped() {
        let playing = two_engine_event(EventStatus::InProgress, Vec::new());
        let stopped = two_engine_event(EventStatus::Cancelled, Vec::new());
        assert_eq!(
            merge_stored_tournaments(playing, stopped).status,
            EventStatus::Cancelled
        );
    }

    #[test]
    fn resuming_keeps_only_the_games_of_finished_encounters() {
        let names = ["Alpha".to_owned(), "Beta".to_owned(), "Gamma".to_owned()];
        let mut event = two_engine_event(
            EventStatus::Paused,
            vec![
                stored_game("Alpha", "Beta", &["e2e4"], 1.0, None),
                stored_game("Beta", "Alpha", &["d2d4"], 0.0, None),
                stored_game("Alpha", "Gamma", &["c2c4"], 1.0, None),
            ],
        );
        event.entrants.push(Entrant {
            id: "engine-2".into(),
            name: "Gamma".into(),
            seed_elo: None,
        });
        let plan = mujrim_study::tournament::schedule(3, TournamentFormat::RoundRobin);
        let between = |left: usize, right: usize| {
            *plan
                .iter()
                .find(|pairing| {
                    [pairing.white, pairing.black] == [left, right]
                        || [pairing.white, pairing.black] == [right, left]
                })
                .unwrap()
        };
        for game in &mut event.games {
            game.round = if game.black == "Gamma" {
                between(0, 2).round
            } else {
                between(0, 1).round
            };
        }
        let completed = completed_pairings_from_games(
            &names,
            TournamentFormat::RoundRobin,
            &event.games,
            tournament_live::games_per_match(1),
        );
        assert_eq!(completed, [between(0, 1)]);
        keep_finished_encounters(&mut event, &completed, 1);
        assert_eq!(event.games.len(), 2);
        assert!(event.games.iter().all(|game| game.black != "Gamma"));
    }

    #[test]
    fn planned_games_do_not_double_count_double_round_robin() {
        let mut games = Vec::new();
        for index in 0..4 {
            games.push(StoredTournamentGame {
                game_index: index,
                round: 1,
                white: "Alpha".into(),
                black: "Beta".into(),
                white_score: 0.5,
                initial_fen: format!("ab-{index}"),
                moves: vec![format!("m{index}")],
                termination: None,
            });
            games.push(StoredTournamentGame {
                game_index: 4 + index,
                round: 1,
                white: "Beta".into(),
                black: "Alpha".into(),
                white_score: 0.5,
                initial_fen: format!("ba-{index}"),
                moves: vec![format!("n{index}")],
                termination: None,
            });
        }
        let tournament = StoredTournament {
            id: "t-drr".into(),
            name: "Mujrim Tournament V2".into(),
            format: TournamentFormat::DoubleRoundRobin,
            created_at: 1,
            status: EventStatus::Paused,
            entrants: (0..18)
                .map(|index| Entrant {
                    id: format!("e{index}"),
                    name: format!("E{index}"),
                    seed_elo: None,
                })
                .collect(),
            results: Vec::new(),
            games,
            setup: None,
        };
        assert_eq!(tournament.pairings().len(), 306);
        assert_eq!(planned_tournament_games(&tournament), 1224);
        assert_eq!(planned_tournament_games_with(&tournament, 2), 1224);
    }

    #[test]
    fn seed_live_snapshot_keeps_remaining_games_after_resume() {
        let stored = StoredTournament {
            id: "t-resume".into(),
            name: "V2".into(),
            format: TournamentFormat::DoubleRoundRobin,
            created_at: 1,
            status: EventStatus::Paused,
            entrants: (0..19)
                .map(|index| Entrant {
                    id: format!("e{index}"),
                    name: format!("E{index}"),
                    seed_elo: None,
                })
                .collect(),
            results: Vec::new(),
            games: (0..1248)
                .map(|index| StoredTournamentGame {
                    game_index: index,
                    round: 1,
                    white: format!("W{index}"),
                    black: format!("B{index}"),
                    white_score: 0.5,
                    initial_fen: mujrim_study::opening::START_FEN.into(),
                    moves: vec![format!("m{index}")],
                    termination: None,
                })
                .collect(),
            setup: None,
        };
        let mut snap = tournament_live::LiveTournamentSnapshot::default();
        seed_live_snapshot_from_stored(&mut snap, &stored, 2);
        assert_eq!(snap.games_per_encounter, 2);
        assert_eq!(snap.planned_games(), 1368);
        assert_eq!(snap.remaining_games(), 120);
        assert!(snap.paused);
        assert!(!snap.finished);
    }

    #[test]
    fn merge_stored_keeps_the_larger_roster_and_scoreboard() {
        let existing = StoredTournament {
            id: "t-1".into(),
            name: "V2".into(),
            format: TournamentFormat::DoubleRoundRobin,
            created_at: 1,
            status: EventStatus::Paused,
            entrants: (0..4)
                .map(|index| Entrant {
                    id: format!("e{index}"),
                    name: format!("E{index}"),
                    seed_elo: None,
                })
                .collect(),
            results: Vec::new(),
            games: vec![StoredTournamentGame {
                game_index: 0,
                round: 1,
                white: "E0".into(),
                black: "E1".into(),
                white_score: 1.0,
                initial_fen: mujrim_study::opening::START_FEN.into(),
                moves: Vec::new(),
                termination: None,
            }],
            setup: None,
        };
        let incoming = StoredTournament {
            id: "t-1".into(),
            name: "V2".into(),
            format: TournamentFormat::DoubleRoundRobin,
            created_at: 1,
            status: EventStatus::Paused,
            entrants: vec![
                Entrant {
                    id: "e0".into(),
                    name: "E0".into(),
                    seed_elo: None,
                },
                Entrant {
                    id: "e1".into(),
                    name: "E1".into(),
                    seed_elo: None,
                },
            ],
            results: Vec::new(),
            games: Vec::new(),
            setup: None,
        };
        let merged = merge_stored_tournaments(existing, incoming);
        assert_eq!(merged.entrants.len(), 4);
        assert_eq!(merged.games.len(), 1);
        assert_eq!(merged.status, EventStatus::Paused);
    }

    #[test]
    fn degraded_two_engine_roster_expands_from_disk_pairings() {
        let engines = ["akimbo", "ethereal", "hobbes", "integral"];
        let mut checkpoints = Vec::new();
        for window in engines.windows(2) {
            checkpoints.push(mujrim_benchmarker::strength::DuelCheckpoint {
                candidate_path: PathBuf::from(format!("/engines/{}", window[0])),
                reference_path: PathBuf::from(format!("/engines/{}", window[1])),
                pairs: Vec::new(),
                opening_fingerprint: "fp".into(),
                stopped_pairs: Vec::new(),
                names: None,
            });
        }
        while checkpoints.len() < 6 {
            checkpoints.push(mujrim_benchmarker::strength::DuelCheckpoint {
                pairs: Vec::new(),
                ..checkpoints[0].clone()
            });
        }
        let known = vec!["Akimbo".into(), "Ethereal".into()];
        let expanded =
            expand_event_roster_names(TournamentFormat::DoubleRoundRobin, &known, &checkpoints);
        assert!(expanded.len() >= 4, "{expanded:?}");
        // An event of many goes on with as many games at once as the computer can play.
        for (safe, boards) in [(6, 6), (1, 1)] {
            let inferred = infer_resume_concurrency(&checkpoints, 2, 1, safe);
            assert_eq!(inferred, boards);
        }
    }

    #[test]
    fn official_roster_does_not_absorb_unselected_engines() {
        let known = (0..18).map(|index| format!("E{index}")).collect::<Vec<_>>();
        let mut checkpoints = Vec::new();
        for window in known.windows(2) {
            checkpoints.push(mujrim_benchmarker::strength::DuelCheckpoint {
                candidate_path: PathBuf::from(format!("/engines/{}", window[0])),
                reference_path: PathBuf::from(format!("/engines/{}", window[1])),
                pairs: Vec::new(),
                opening_fingerprint: "fp".into(),
                stopped_pairs: Vec::new(),
                names: None,
            });
        }
        checkpoints.push(mujrim_benchmarker::strength::DuelCheckpoint {
            candidate_path: PathBuf::from("/engines/mujrim-ateed"),
            reference_path: PathBuf::from("/engines/E0"),
            pairs: Vec::new(),
            opening_fingerprint: "fp".into(),
            stopped_pairs: Vec::new(),
            names: None,
        });
        let expanded =
            expand_event_roster_names(TournamentFormat::DoubleRoundRobin, &known, &checkpoints);
        assert_eq!(expanded, known);
        assert!(
            !expanded
                .iter()
                .any(|name| name.to_ascii_lowercase().contains("ateed"))
        );
    }

    #[test]
    fn trim_drops_unofficial_engines_and_overplayed_pairings() {
        let locked = vec!["Alpha".into(), "Beta".into(), "Gamma".into()];
        let mut stored = StoredTournament {
            id: "t-trim".into(),
            name: "V2".into(),
            format: TournamentFormat::DoubleRoundRobin,
            created_at: 1,
            status: EventStatus::Paused,
            entrants: ["Alpha", "Mujrim Ateed", "Beta", "Gamma"]
                .into_iter()
                .enumerate()
                .map(|(index, name)| Entrant {
                    id: format!("e{index}"),
                    name: name.into(),
                    seed_elo: None,
                })
                .collect(),
            results: Vec::new(),
            games: (0..8)
                .map(|index| StoredTournamentGame {
                    game_index: index,
                    round: 1,
                    white: "Alpha".into(),
                    black: "Beta".into(),
                    white_score: 0.5,
                    initial_fen: format!("fen-{index}"),
                    moves: vec![format!("m{index}")],
                    termination: None,
                })
                .chain(std::iter::once(StoredTournamentGame {
                    game_index: 8,
                    round: 1,
                    white: "Alpha".into(),
                    black: "Mujrim Ateed".into(),
                    white_score: 1.0,
                    initial_fen: mujrim_study::opening::START_FEN.into(),
                    moves: vec!["e2e4".into()],
                    termination: None,
                }))
                .collect(),
            setup: None,
        };
        trim_tournament_to_roster(&mut stored, &locked, 2);
        assert_eq!(
            stored
                .entrants
                .iter()
                .map(|entrant| entrant.name.as_str())
                .collect::<Vec<_>>(),
            ["Alpha", "Beta", "Gamma"]
        );
        assert_eq!(stored.games.len(), 4);
        assert!(
            stored
                .games
                .iter()
                .all(|game| game.white != "Mujrim Ateed" && game.black != "Mujrim Ateed")
        );
        let complete = completed_pairings_from_games(
            &locked,
            TournamentFormat::DoubleRoundRobin,
            &stored.games,
            4,
        );
        assert!(
            complete
                .iter()
                .any(|pairing| pairing.white == 0 && pairing.black == 1)
        );
    }

    #[test]
    fn merge_does_not_grow_a_locked_roster() {
        let existing = StoredTournament {
            id: "t-1".into(),
            name: "V2".into(),
            format: TournamentFormat::DoubleRoundRobin,
            created_at: 1,
            status: EventStatus::Paused,
            entrants: (0..3)
                .map(|index| Entrant {
                    id: format!("e{index}"),
                    name: format!("E{index}"),
                    seed_elo: None,
                })
                .collect(),
            results: Vec::new(),
            games: Vec::new(),
            setup: None,
        };
        let incoming = StoredTournament {
            id: "t-1".into(),
            name: "V2".into(),
            format: TournamentFormat::DoubleRoundRobin,
            created_at: 1,
            status: EventStatus::Paused,
            entrants: (0..4)
                .map(|index| Entrant {
                    id: format!("e{index}"),
                    name: format!("E{index}"),
                    seed_elo: None,
                })
                .collect(),
            results: Vec::new(),
            games: Vec::new(),
            setup: None,
        };
        let merged = merge_stored_tournaments(existing, incoming);
        assert_eq!(merged.entrants.len(), 3);
    }

    #[test]
    fn an_event_that_cannot_go_on_stays_open() {
        let summary =
            |error: Option<&str>, cancelled| mujrim_benchmarker::strength::TournamentSummary {
                format: TournamentFormat::RoundRobin,
                engines: Vec::new(),
                matches: Vec::new(),
                standings: Vec::new(),
                game_results: Vec::new(),
                cancelled,
                error: error.map(str::to_owned),
            };
        let open = || tournament_live::LiveTournamentSnapshot {
            running: true,
            engine_names: vec!["Alpha".into(), "Beta".into()],
            total_matches: 1,
            games_per_encounter: 1,
            ..Default::default()
        };
        let mut snap = open();
        end_event(&mut snap, &summary(Some("disk is full\nbacktrace"), false));
        assert_eq!(snap.phase(), tournament_live::EventPhase::Interrupted);
        assert_eq!(snap.status_line, "disk is full");
        let mut snap = open();
        end_event(&mut snap, &summary(None, true));
        assert_eq!(snap.phase(), tournament_live::EventPhase::Stopped);
        // One game was given up by hand. The event is over all the same.
        let mut snap = open();
        end_event(&mut snap, &summary(None, false));
        assert_eq!(snap.phase(), tournament_live::EventPhase::Finished);
    }

    #[test]
    fn a_swiss_event_counts_all_its_rounds() {
        let mut event = two_engine_event(
            EventStatus::Finished,
            vec![stored_game("Alpha", "Beta", &["e2e4"], 1.0, None)],
        );
        event.format = TournamentFormat::Swiss;
        assert_eq!(planned_matches(&event), 1, "one round is all that is known");
        event.setup = SavedSetup {
            swiss_rounds: 5,
            games_per_encounter: 2,
            ..SavedSetup::default()
        }
        .to_text();
        assert_eq!(planned_matches(&event), 5);
        assert_eq!(planned_tournament_games(&event), 20);
        // The saved settings are trusted: a finished event does not come back as unfinished.
        recover_event_status_from_progress(&mut event);
        assert_eq!(event.status, EventStatus::Finished);
        event.status = EventStatus::Paused;
        assert_eq!(
            event_progress_text(&event, false),
            "1 of 20 games, can go on"
        );
        assert_eq!(event_progress_text(&event, true), "1 of 20 games, running");
    }

    #[test]
    fn an_event_only_goes_on_with_all_its_engines() {
        let engine = |name: &str, file: &str| QuickTournamentEngine {
            name: name.to_owned(),
            path: PathBuf::from(format!("/no/such/{file}")),
            search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
        };
        let mut event = two_engine_event(EventStatus::Paused, Vec::new());
        event.id = "t-no-such-event".into();
        event.setup = SavedSetup {
            games_per_encounter: 3,
            hash_mb: 64,
            ..SavedSetup::default()
        }
        .to_text();
        let mut setup = TournamentSetup::default();
        // The catalog has them in another order. Pairings count on that of the event.
        let known = [
            engine("Beta", "b"),
            engine("Gamma", "c"),
            engine("Alpha", "a"),
        ];
        restore_setup_from_event(&mut setup, &mut event, &known).expect("both are there");
        assert_eq!(
            setup.selected_engine_paths,
            ["/no/such/a", "/no/such/b"].map(PathBuf::from)
        );
        assert_eq!((setup.games_per_encounter, setup.hash_mb), (3, 64));
        assert_eq!(setup.event, "Two engines");
        let error =
            restore_setup_from_event(&mut TournamentSetup::default(), &mut event, &known[..2])
                .expect_err("Alpha is gone");
        assert!(error.contains("without Alpha"), "{error}");
    }

    #[test]
    fn engine_path_rank_prefers_primary_host_arch_folder() {
        let preferred = vec!["windows-aarch64".to_owned(), "windows-arm64".to_owned()];
        let primary = PathBuf::from("engines")
            .join("mujrim")
            .join("bin")
            .join("windows-aarch64")
            .join("mujrim-v60.exe");
        let alias = PathBuf::from("engines")
            .join("mujrim")
            .join("bin")
            .join("windows-arm64")
            .join("mujrim-v60.exe");
        assert!(engine_path_rank(&primary, &preferred) < engine_path_rank(&alias, &preferred));
    }

    #[test]
    fn list_engine_binaries_scans_cwd_layout_and_skips_sidecars() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mujrim-hub-engines-{}-{}",
            std::process::id(),
            stamp
        ));
        let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        let bin = root
            .join("engines")
            .join("stockfish")
            .join("bin")
            .join(&target);
        std::fs::create_dir_all(&bin).unwrap();
        let engine = bin.join(format!("stockfish{}", std::env::consts::EXE_SUFFIX));
        let weights = bin.join("weights.pb.gz");
        std::fs::write(&engine, b"engine").unwrap();
        std::fs::write(&weights, b"net").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&engine).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&engine, perms.clone()).unwrap();
            std::fs::set_permissions(&weights, perms).unwrap();
        }
        let roots = vec![root.join("engines")];
        let found = list_engine_binaries_in_roots(&roots);
        assert_eq!(found, vec![engine.clone()]);
        assert_eq!(engine_identity_key(&engine), "stockfish");
        assert!(path_is_under_engine_roots(&engine, &roots));
        assert!(!path_is_under_engine_roots(
            Path::new("/tmp/not-an-engine"),
            &roots
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn engine_identity_dedupes_aliases_and_skips_product_bins() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mujrim-hub-engine-identity-{}-{}",
            std::process::id(),
            stamp
        ));
        let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        let write_bin = |folder: &str, name: &str| {
            let bin = root.join(folder).join(name).join("bin").join(&target);
            std::fs::create_dir_all(&bin).unwrap();
            let path = bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            std::fs::write(&path, b"engine").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = std::fs::metadata(&path).unwrap().permissions();
                perms.set_mode(0o755);
                std::fs::set_permissions(&path, perms).unwrap();
            }
            path
        };
        let cwd_stockfish = write_bin("engines-a", "stockfish");
        write_bin("engines-b", "stockfish");
        write_bin("engines-a", "mujrim");
        write_bin("engines-a", "mujrim-external");
        write_bin("engines-b", "mujrim-v60");
        write_bin("engines-a", "mujrim-hub");
        write_bin("engines-a", "mujrim-train");
        let roots = vec![root.join("engines-a"), root.join("engines-b")];
        let found = list_engine_binaries_in_roots(&roots);
        let ids: Vec<_> = found.iter().map(|path| engine_identity_key(path)).collect();
        assert_eq!(ids.iter().filter(|id| *id == "stockfish").count(), 1);
        assert_eq!(ids.iter().filter(|id| *id == "mujrim-v60").count(), 1);
        assert!(found.iter().any(|path| lower_stem(path) == "mujrim-v60"));
        assert!(!ids.iter().any(|id| id == "mujrim-hub"));
        assert_eq!(found.len(), 2);
        let other_stockfish = root
            .join("engines-b")
            .join("stockfish")
            .join("bin")
            .join(&target)
            .join("stockfish");
        assert!(engine_is_selected(
            std::slice::from_ref(&cwd_stockfish),
            &other_stockfish
        ));
        let mut selected = vec![cwd_stockfish.clone()];
        toggle_engine_selection(&mut selected, cwd_stockfish.clone());
        assert!(selected.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_engine_is_found_by_its_name_or_its_file() {
        let known = [QuickTournamentEngine {
            name: "Mujrim v60".to_owned(),
            path: PathBuf::from("/engines/mujrim-v60"),
            search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
        }];
        let files = [PathBuf::from("/somewhere/My Engine")];
        let find = |name| engine_path_for_name(name, &files, &known);
        assert_eq!(find("Mujrim v60").as_ref(), Some(&known[0].path));
        assert_eq!(find("mujrim-v60").as_ref(), Some(&known[0].path));
        assert_eq!(find("My Engine").as_ref(), Some(&files[0]));
        assert_eq!(find("Missing"), None);
    }

    #[test]
    fn a_move_is_played_only_where_it_is_legal() {
        types::init();
        let mut board = types::Board::new();
        let played = apply_uci_move(&mut board, "e2e4").expect("e4");
        assert_eq!(played.to_uci(), "e2e4");
        assert!(apply_uci_move(&mut board, "e2e4").is_err());
    }

    #[test]
    fn detected_mujrim_roster_defaults_to_v60() {
        let mut roster = vec![
            QuickTournamentEngine {
                name: "Stockfish".into(),
                path: PathBuf::from("/tmp/engines/stockfish/stockfish"),
                search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
            },
            QuickTournamentEngine {
                name: "Mujrim SF".into(),
                path: PathBuf::from("/tmp/engines/mujrim/mujrim-sf"),
                search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
            },
            QuickTournamentEngine {
                name: "Mujrim v60".into(),
                path: PathBuf::from("/tmp/engines/mujrim/mujrim-v60"),
                search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
            },
        ];
        sort_engine_roster(&mut roster);
        assert!(roster[0].path.ends_with("mujrim-v60"));
        assert!(roster[1].path.ends_with("mujrim-sf"));
        assert!(roster[2].path.ends_with("stockfish"));
        assert!(matches!(
            engine_player_from_roster(&roster, 0, 16),
            PlayerConfig::External { ref path, .. } if path.ends_with("mujrim-v60")
        ));
    }

    #[test]
    fn detected_engines_drive_home_and_tournament_player_assignment() {
        let roster = vec![
            QuickTournamentEngine {
                name: "Stockfish".into(),
                path: PathBuf::from("/tmp/engines/stockfish"),
                search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
            },
            QuickTournamentEngine {
                name: "Lc0".into(),
                path: PathBuf::from("/tmp/engines/lc0"),
                search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
            },
        ];
        assert!(matches!(
            engine_player_from_roster(&roster, 0, 16),
            PlayerConfig::External { ref path, .. } if path.ends_with("stockfish")
        ));
        let (white, black) = (
            engine_player_from_roster(&roster, 0, 16),
            engine_player_from_roster(&roster, 1, 12),
        );
        assert!(matches!(white, PlayerConfig::External { .. }));
        assert!(matches!(black, PlayerConfig::External { .. }));
        let empty = players_for_detected_engines(GameMode::HumanVsHuman, &[]);
        assert!(matches!(empty.0, PlayerConfig::Human));
        assert!(matches!(empty.1, PlayerConfig::Human));
    }

    #[test]
    fn default_tournament_selection_is_two_engines() {
        let roster: Vec<QuickTournamentEngine> = (0..5)
            .map(|i| QuickTournamentEngine {
                name: format!("e{i}"),
                path: PathBuf::from(format!("/tmp/e{i}")),
                search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
            })
            .collect();
        let selected = default_tournament_engine_paths(&roster);
        assert_eq!(
            selected.len(),
            crate::app_core::tournament_setup::GUI_TOURNAMENT_DEFAULT_ENGINES
        );
        assert_eq!(selected[0], PathBuf::from("/tmp/e0"));
        assert_eq!(selected[1], PathBuf::from("/tmp/e1"));
        assert!(default_tournament_engine_paths(&[]).is_empty());
    }

    #[test]
    fn tournament_launch_finds_packaged_lc0_for_mujrim_wrapper() {
        let root = std::env::temp_dir().join(format!(
            "mujrim-lc0-catalog-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let platform = mujrim_protocols::catalog::RuntimePlatform::current().directory_name();
        let lc0_dir = root.join("engines").join("lc0").join("bin").join(&platform);
        let wrapper_dir = root
            .join("engines")
            .join("mujrim")
            .join("bin")
            .join(&platform);
        std::fs::create_dir_all(&lc0_dir).unwrap();
        std::fs::create_dir_all(&wrapper_dir).unwrap();
        let fixture = std::env::current_exe().expect("test exe");
        let official = lc0_dir.join(if cfg!(windows) { "lc0.exe" } else { "lc0" });
        let wrapper = wrapper_dir.join(if cfg!(windows) {
            "mujrim-lc0.exe"
        } else {
            "mujrim-lc0"
        });
        let ui = root.join(if cfg!(windows) {
            "mujrim-hub.exe"
        } else {
            "mujrim-hub"
        });
        std::fs::copy(&fixture, &official).unwrap();
        std::fs::write(&wrapper, b"").unwrap();
        std::fs::write(&ui, b"").unwrap();

        let (path, args) =
            resolve_tournament_engine_launch_from(&wrapper, &ui, &root).expect("official lc0");
        assert_eq!(path, official);
        assert!(
            args.windows(2).any(|pair| pair == ["--backend", "eigen"])
                || args.iter().any(|arg| arg.contains("backend"))
        );
        assert!(
            resolve_tournament_engine_launch_from(
                Path::new("/missing/mujrim-lc0"),
                Path::new("/missing/mujrim-hub"),
                Path::new("/missing"),
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_bot_is_played_by_ateed_whatever_its_name_is() {
        let folder = crate::app_core::storage::data_dir();
        std::fs::create_dir_all(&folder).expect("a folder");
        for name in ["leelafan.likeness", "lc0_hater.likeness"] {
            let bot = folder.join(name);
            std::fs::write(&bot, "a bot").expect("a file");
            let launch = resolve_tournament_engine_launch_from(&bot, &bot, &folder);
            assert_eq!(launch, likeness::launch(&bot, &[]));
            // Without Ateed it cannot play, and the file itself is never started.
            assert!(launch.is_err() || launch.is_ok_and(|(program, _)| program != bot));
        }
    }

    #[test]
    fn tournament_roster_rejects_dummy_or_duplicate_lc0() {
        let err = build_tournament_roster(
            vec![QuickTournamentEngine {
                name: "Mujrim Lc0".into(),
                path: PathBuf::from("/missing/mujrim-lc0"),
                search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
            }],
            Speed::Blitz,
        )
        .expect_err("single missing lc0");
        assert!(err.contains("lc0") || err.contains("Need at least two"));
        let err = build_tournament_roster(
            vec![
                QuickTournamentEngine {
                    name: "Mujrim Lc0".into(),
                    path: PathBuf::from("/missing/mujrim-lc0"),
                    search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
                },
                QuickTournamentEngine {
                    name: "Lc0".into(),
                    path: PathBuf::from("/missing/lc0"),
                    search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
                },
            ],
            Speed::Blitz,
        )
        .expect_err("two missing lc0s");
        assert!(!err.is_empty());
    }

    #[test]
    fn tournament_roster_keeps_official_lc0_and_mujrim_lc0() {
        let root = std::env::temp_dir().join(format!(
            "mujrim-lc0-roster-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let platform = mujrim_protocols::catalog::RuntimePlatform::current().directory_name();
        let lc0_dir = root.join("engines").join("lc0").join("bin").join(&platform);
        let wrapper_dir = root
            .join("engines")
            .join("mujrim")
            .join("bin")
            .join(&platform);
        std::fs::create_dir_all(&lc0_dir).unwrap();
        std::fs::create_dir_all(&wrapper_dir).unwrap();
        let fixture = std::env::current_exe().expect("test exe");
        let official = lc0_dir.join(if cfg!(windows) { "lc0.exe" } else { "lc0" });
        let wrapper = wrapper_dir.join(if cfg!(windows) {
            "mujrim-lc0.exe"
        } else {
            "mujrim-lc0"
        });
        let ui = root.join(if cfg!(windows) {
            "mujrim-hub.exe"
        } else {
            "mujrim-hub"
        });
        std::fs::copy(&fixture, &official).unwrap();
        std::fs::write(&wrapper, b"wrapper").unwrap();
        std::fs::write(&ui, b"ui").unwrap();
        let roster = build_tournament_roster_from(
            vec![
                QuickTournamentEngine {
                    name: "Lc0".into(),
                    path: official.clone(),
                    search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
                },
                QuickTournamentEngine {
                    name: "Mujrim Lc0".into(),
                    path: wrapper.clone(),
                    search_limits: mujrim_protocols::catalog::SearchLimitSupport::STANDARD,
                },
            ],
            Speed::Blitz,
            &ui,
            &root,
        );
        let _ = std::fs::remove_dir_all(&root);
        let roster = roster.expect("both lc0 entries must stay on the roster");
        assert_eq!(roster.len(), 2, "{roster:?}");
        assert_eq!(roster[0].engine.name, "Lc0");
        assert_eq!(roster[1].engine.name, "Mujrim Lc0");
    }

    #[test]
    fn uci_to_san_covers_pawn_knight_and_castle() {
        types::init();
        let board = types::Board::new();
        assert_eq!(pgn::uci_to_san(&board, "e2e4"), "e4");
        assert_eq!(pgn::uci_to_san(&board, "g1f3"), "Nf3");
        let labels = san_annotated_moves(
            mujrim_study::opening::START_FEN,
            &["e2e4".into(), "e7e5".into(), "g1f3".into()],
            &[
                None,
                None,
                Some(mujrim_study::annotation::MoveAnnotation::Book),
            ],
        );
        assert_eq!(labels, ["e4", "e5", "Nf3 B"]);
        let mut after_e4 = board.clone();
        let mv = find_logged_move(&mut after_e4, "e2e4").unwrap();
        after_e4.make_move(mv);
        assert_eq!(pgn::uci_to_san(&after_e4, "e7e5"), "e5");
    }

    #[test]
    fn the_move_table_pairs_moves_and_keeps_scores_apart() {
        let moves = ["e2e4", "e7e5", "g1f3"].map(str::to_owned);
        let table = move_table(
            mujrim_study::opening::START_FEN,
            &moves,
            &[
                Some(MoveAnnotation::Book),
                None,
                Some(MoveAnnotation::Sigma),
            ],
            &[Some(20), None, Some(45)],
        );
        assert_eq!(table.len(), 2);
        assert_eq!((table[0].number, table[1].number), (1, 2));
        let white = table[1].white.as_ref().expect("White moved");
        assert_eq!((white.ply, white.san.as_str()), (3, "Nf3"));
        assert_eq!(white.verdict, Some(MoveAnnotation::Sigma));
        assert_eq!(white.score.as_deref(), Some("+0.45"));
        assert_eq!(table[1].black, None);
        let black = table[0].black.as_ref().expect("Black answered");
        assert_eq!((black.san.as_str(), &black.score), ("e5", &None));
    }

    #[test]
    fn the_move_table_counts_on_from_the_position_it_starts_from() {
        let fen = "4k3/8/8/8/8/8/4P3/4K3 b - - 0 41";
        let moves = ["e8e7", "e2e4", "e7e6"].map(str::to_owned);
        let table = move_table(fen, &moves, &[], &[]);
        assert_eq!(table.len(), 2);
        assert_eq!((table[0].number, table[1].number), (41, 42));
        assert_eq!(table[0].white, None);
        assert_eq!(table[0].black.as_ref().map(|cell| cell.ply), Some(1));
        assert_eq!(table[1].white.as_ref().map(|cell| cell.ply), Some(2));
        assert_eq!(table[1].black.as_ref().map(|cell| cell.ply), Some(3));
        assert!(move_table(fen, &[], &[], &[]).is_empty());
    }

    #[test]
    fn one_thing_has_no_plural() {
        assert_eq!(counted(0, "move"), "0 moves");
        assert_eq!(counted(1, "move"), "1 move");
        assert_eq!(counted(2, "move"), "2 moves");
    }

    #[test]
    fn displayed_study_fen_follows_review_ply() {
        types::init();
        let moves = vec!["e2e4".to_owned(), "e7e5".to_owned()];
        let start = displayed_study_fen(mujrim_study::opening::START_FEN, &moves, Some(0), None);
        assert!(start.contains(" w "));
        let after_one =
            displayed_study_fen(mujrim_study::opening::START_FEN, &moves, Some(1), None);
        assert!(after_one.contains(" b "));
    }

    #[test]
    fn current_game_record_attaches_explainer_comments() {
        types::init();
        let record = current_game_record(
            "W",
            "B",
            "",
            "",
            "rnbqk2r/pppp1ppp/5n2/2b1p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4",
            &["e1g1".to_owned()],
            "*",
        );
        assert!(
            record
                .comments
                .iter()
                .any(|(_, text)| text.to_lowercase().contains("castl")),
            "{:?}",
            record.comments
        );
    }

    #[test]
    fn save_current_line_rejects_illegal_prep() {
        assert!(
            save_current_line(
                "Bad".into(),
                mujrim_study::opening::PrepSide::White,
                mujrim_study::opening::START_FEN.to_owned(),
                vec!["e2e5".into()],
                String::new(),
            )
            .is_err()
        );
        let ok = save_current_line(
            "Open".into(),
            mujrim_study::opening::PrepSide::White,
            mujrim_study::opening::START_FEN.to_owned(),
            vec!["e2e4".into()],
            "notes".into(),
        )
        .unwrap();
        assert_eq!(ok.moves, vec!["e2e4".to_owned()]);
    }

    #[test]
    fn tournament_records_prefer_played_games_and_export_binpack() {
        let played = vec![tournament_live::PlayedGame {
            id: 0,
            match_index: 0,
            round: 1,
            white: "Alpha".into(),
            black: "Beta".into(),
            white_score: 1.0,
            initial_fen: mujrim_study::opening::START_FEN.into(),
            moves: vec!["e2e4".into(), "e7e5".into()],
            termination: None,
        }];
        let records = tournament_records("Cup", "Local", &played, &[]);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].result, "1-0");
        let bytes =
            mujrim_study::game_export::encode_games(&records, GameExportFormat::Binpack).unwrap();
        let positions = mujrim_study::game_export::decode_binpack(&bytes).unwrap();
        assert_eq!(positions.len(), 2);
        assert_eq!(positions[0].mv, "e2e4");
    }

    #[test]
    fn ages_are_told_in_one_unit() {
        let day = 86_400;
        let told = |seconds: i64| age_text(1_000, 1_000 + seconds);
        assert_eq!(told(20), "just now");
        assert_eq!(told(60), "1 minute ago");
        assert_eq!(told(2 * day), "2 days ago");
        assert_eq!(told(400 * day), "1 year ago");
        assert_eq!(age_text(2_000, 1_000), "just now", "a clock set back");
    }

    #[test]
    fn engines_go_by_their_display_names() {
        let engine = |path: &str| {
            PlayerConfig::engine(
                path.to_owned(),
                crate::app_core::uci_process::ExternalEngineProtocol::Uci,
            )
        };
        assert_eq!(
            player_name(&engine("/engines/mujrim/mujrim-v60"), "You", &[]),
            "Mujrim v60"
        );
        assert_eq!(
            player_name(&engine("/engines/mujrim/mujrim-viri.avx512"), "You", &[]),
            "Mujrim Viridithas"
        );
        assert_eq!(player_name(&engine("/opt/crafty"), "You", &[]), "crafty");
        let falcon = PlayerConfig::External {
            path: "/engines/mujrim/mujrim-ateed".to_owned(),
            protocol: crate::app_core::uci_process::ExternalEngineProtocol::Uci,
            personality: Personality::Shaheen,
        };
        assert_eq!(player_name(&falcon, "You", &[]), "Shaheen (Mujrim Ateed)");
        assert_eq!(player_name(&PlayerConfig::Human, "You", &[]), "You");
    }

    #[test]
    fn eval_bar_engine_defaults_to_v60_and_resolves_by_identity() {
        use crate::app_core::settings::EVAL_BAR_DEFAULT_ENGINE;
        let choices = eval_bar_engine_choices(&Installed::default());
        assert_eq!(choices[0].id, EVAL_BAR_DEFAULT_ENGINE);
        assert_eq!(choices[0].label, "Mujrim v60");
        assert_eq!(Installed::default().path_of(EVAL_BAR_DEFAULT_ENGINE), None);
    }
}
