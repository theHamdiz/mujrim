//! Deduped Ateed training-position index for datagen and tournament games.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use types::{Board, Move};

use crate::durable;
use crate::tournament_store::StoredTournamentGame;

const INDEX_HEADER: &str = "ateed-index-v1";

/// Board identity without move clocks so transpositions collapse.
pub fn position_key(fen: &str) -> String {
    let mut parts = fen.split_whitespace();
    let placement = parts.next().unwrap_or("");
    let stm = parts.next().unwrap_or("w");
    let castle = parts.next().unwrap_or("-");
    let ep = parts.next().unwrap_or("-");
    format!("{placement} {stm} {castle} {ep}")
}

/// FNV-1a so live datagen can store 64-bit keys instead of full FEN strings.
pub fn position_key_hash(fen: &str) -> u64 {
    let key = position_key(fen);
    let mut hash = 0xcbf29ce484222325u64;
    for byte in key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn parse_index_key(raw: &str) -> u64 {
    if raw.len() == 16
        && let Ok(hash) = u64::from_str_radix(raw, 16)
    {
        return hash;
    }
    position_key_hash(raw)
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexedPosition {
    pub fen: String,
    pub score: i32,
    pub wdl: f32,
}

#[derive(Debug, Clone, Default)]
pub struct PositionIndex {
    pub keys: HashSet<u64>,
    pub games: HashSet<String>,
    dirty: Vec<String>,
    /// How much of the file with the positions of the games this list knows, in bytes.
    dataset_known: u64,
}

impl PartialEq for PositionIndex {
    fn eq(&self, other: &Self) -> bool {
        self.keys == other.keys && self.games == other.games
    }
}

impl Eq for PositionIndex {}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IndexScan {
    pub new_games: usize,
    pub known_games: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct IndexReport {
    pub games_indexed: usize,
    pub positions_added: usize,
    pub positions_skipped: usize,
}

impl PositionIndex {
    pub fn game_id(tournament_id: &str, game_index: usize) -> String {
        format!("{tournament_id}:{game_index}")
    }

    pub fn contains_fen(&self, fen: &str) -> bool {
        self.keys.contains(&position_key_hash(fen))
    }

    pub fn insert_fen(&mut self, fen: &str) -> bool {
        let hash = position_key_hash(fen);
        if self.keys.insert(hash) {
            self.dirty.push(format!("pos {hash:016x}"));
            true
        } else {
            false
        }
    }

    pub fn contains_game(&self, tournament_id: &str, game_index: usize) -> bool {
        self.games
            .contains(&Self::game_id(tournament_id, game_index))
    }

    pub fn mark_game(&mut self, tournament_id: &str, game_index: usize) {
        let id = Self::game_id(tournament_id, game_index);
        if self.games.insert(id.clone()) {
            self.dirty.push(format!("game {id}"));
        }
    }

    pub fn load(path: &Path) -> Self {
        let Ok(file) = fs::File::open(path) else {
            return Self::default();
        };
        let mut index = Self::default();
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line == INDEX_HEADER {
                continue;
            }
            if let Some(game) = line.strip_prefix("game ") {
                index.games.insert(game.to_owned());
            } else if let Some(length) = line.strip_prefix("data ") {
                index.dataset_known = length.parse().unwrap_or(0);
            } else if let Some(key) = line.strip_prefix("pos ") {
                index.keys.insert(parse_index_key(key));
            } else {
                index.keys.insert(parse_index_key(line));
            }
        }
        index
    }

    pub fn save(&mut self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let mut body = String::from(INDEX_HEADER);
        body.push('\n');
        if self.dataset_known > 0 {
            body.push_str(&format!("data {}\n", self.dataset_known));
        }
        let mut games: Vec<_> = self.games.iter().cloned().collect();
        games.sort();
        for game in games {
            body.push_str("game ");
            body.push_str(&game);
            body.push('\n');
        }
        let mut keys: Vec<_> = self.keys.iter().copied().collect();
        keys.sort_unstable();
        for key in keys {
            body.push_str(&format!("pos {key:016x}\n"));
        }
        durable::atomic_write_text(path, &body)?;
        self.dirty.clear();
        Ok(())
    }

    /// Takes over the positions that were written behind what this list knows. The program ended
    /// before it could save the list, and would write them a second time.
    fn learn_rest_of(&mut self, dataset: &Path) -> io::Result<()> {
        let mut file = match OpenOptions::new().read(true).write(true).open(dataset) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let length = file.metadata()?.len();
        let mut at = Some(self.dataset_known)
            .filter(|known| *known <= length)
            .unwrap_or(0);
        file.seek(SeekFrom::Start(at))?;
        let mut rest = BufReader::new(file);
        let mut line = Vec::new();
        while rest.read_until(b'\n', &mut line)? > 0 {
            if !line.ends_with(b"\n") {
                // The last line was cut off.
                rest.get_ref().set_len(at)?;
                break;
            }
            at += line.len() as u64;
            let text = String::from_utf8_lossy(&line);
            if let Some((fen, _)) = text.split_once('|') {
                self.insert_fen(fen);
            }
            line.clear();
        }
        Ok(())
    }

    /// Append only keys added since the last flush. Used by live datagen so
    /// progress ticks do not rewrite and sort the whole index.
    pub fn append_dirty(&mut self, path: &Path) -> Result<(), String> {
        if self.dirty.is_empty() {
            return Ok(());
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|error| error.to_string())?;
        if file.metadata().map_err(|error| error.to_string())?.len() == 0 {
            writeln!(file, "{INDEX_HEADER}").map_err(|error| error.to_string())?;
        }
        for line in self.dirty.drain(..) {
            writeln!(file, "{line}").map_err(|error| error.to_string())?;
        }
        file.flush().map_err(|error| error.to_string())
    }
}

/// The folder `nnue` near the program, which the list of positions is kept in. Without one it is
/// made where the program was started.
pub fn writable_nnue_directory() -> PathBuf {
    if let Ok(executable) = std::env::current_exe() {
        for ancestor in executable
            .parent()
            .into_iter()
            .flat_map(|path| path.ancestors())
            .take(5)
        {
            let dir = ancestor.join("nnue");
            if dir.is_dir() {
                return dir;
            }
        }
    }
    let dir = std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("nnue");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn data_dir(root: &Path) -> PathBuf {
    root.join("ateed")
}

pub fn index_path(root: &Path) -> PathBuf {
    data_dir(root).join("position.index")
}

pub fn tournament_dataset_path(root: &Path) -> PathBuf {
    data_dir(root).join("tournament.txt")
}

pub fn extract_game_positions(game: &StoredTournamentGame) -> Vec<IndexedPosition> {
    extract_game_positions_scored(game, |_| 0)
}

pub fn extract_game_positions_scored(
    game: &StoredTournamentGame,
    mut score_of: impl FnMut(&Board) -> i32,
) -> Vec<IndexedPosition> {
    let wdl = game.white_score.clamp(0.0, 1.0) as f32;
    let mut board = Board::from_fen(&game.initial_fen).unwrap_or_else(|_| Board::new());
    let mut out = Vec::new();
    // The network learns chess only.
    if board.game().is_some() {
        return out;
    }
    push_quiet(&mut out, &board, wdl, &mut score_of);
    for notation in &game.moves {
        let Some(mv) = legal_uci(&mut board, notation) else {
            break;
        };
        board.make_move(mv);
        push_quiet(&mut out, &board, wdl, &mut score_of);
    }
    out
}

fn push_quiet(
    out: &mut Vec<IndexedPosition>,
    board: &Board,
    wdl: f32,
    score_of: &mut impl FnMut(&Board) -> i32,
) {
    if board.in_check() {
        return;
    }
    out.push(IndexedPosition {
        fen: board.to_fen(),
        score: score_of(board),
        wdl,
    });
}

fn legal_uci(board: &mut Board, notation: &str) -> Option<Move> {
    let uci = notation
        .trim()
        .trim_end_matches(['+', '#', '!', '?'])
        .to_ascii_lowercase();
    board
        .generate_legal_moves()
        .iter()
        .copied()
        .find(|mv| mv.to_uci() == uci)
}

pub fn scan_unindexed(
    tournaments: &[(String, Vec<StoredTournamentGame>)],
    index: &PositionIndex,
) -> IndexScan {
    let mut scan = IndexScan::default();
    for (tournament_id, games) in tournaments {
        for game in games.iter().filter(|game| game.is_scored()) {
            if index.contains_game(tournament_id, game.game_index) {
                scan.known_games += 1;
            } else {
                scan.new_games += 1;
            }
        }
    }
    scan
}

pub fn index_games(
    tournaments: &[(String, Vec<StoredTournamentGame>)],
    index: &mut PositionIndex,
    dataset: &Path,
) -> Result<IndexReport, String> {
    index_games_scored(tournaments, index, dataset, |_| 0)
}

pub fn index_games_scored(
    tournaments: &[(String, Vec<StoredTournamentGame>)],
    index: &mut PositionIndex,
    dataset: &Path,
    mut score_of: impl FnMut(&Board) -> i32,
) -> Result<IndexReport, String> {
    index
        .learn_rest_of(dataset)
        .map_err(|error| format!("{} could not be read: {error}", dataset.display()))?;
    let mut report = IndexReport::default();
    let mut added = Vec::new();
    for (tournament_id, games) in tournaments {
        for game in games.iter().filter(|game| game.is_scored()) {
            if index.contains_game(tournament_id, game.game_index) {
                continue;
            }
            for position in extract_game_positions_scored(game, &mut score_of) {
                if index.insert_fen(&position.fen) {
                    added.push(position);
                    report.positions_added += 1;
                } else {
                    report.positions_skipped += 1;
                }
            }
            index.mark_game(tournament_id, game.game_index);
            report.games_indexed += 1;
        }
    }
    if !added.is_empty() {
        append_dataset(dataset, &added)?;
    }
    index.dataset_known = fs::metadata(dataset).map_or(0, |file| file.len());
    Ok(report)
}

fn append_dataset(path: &Path, positions: &[IndexedPosition]) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| error.to_string())?;
    let lines = positions.iter().map(|position| {
        let IndexedPosition { fen, score, wdl } = position;
        format!("{fen}|{score}|{wdl:.1}\n")
    });
    file.write_all(lines.collect::<String>().as_bytes())
        .and_then(|()| file.sync_data())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opening::START_FEN;
    use crate::tournament_store::StoredTournamentGame;

    fn start_game(moves: &[&str], white_score: f64) -> StoredTournamentGame {
        StoredTournamentGame {
            game_index: 0,
            round: 1,
            white: "A".into(),
            black: "B".into(),
            white_score,
            initial_fen: START_FEN.into(),
            moves: moves.iter().map(|mv| (*mv).to_owned()).collect(),
            termination: None,
        }
    }

    #[test]
    fn stopped_games_are_not_training_data() {
        types::init();
        let mut stopped = start_game(&["e2e4", "e7e5"], 0.5);
        stopped.termination = Some(crate::tournament::Termination::Aborted);
        let events = [("t-1".to_owned(), vec![stopped])];
        let mut index = PositionIndex::default();
        assert_eq!(scan_unindexed(&events, &index), IndexScan::default());
        let dataset =
            std::env::temp_dir().join(format!("mujrim-ateed-stopped-{}.txt", std::process::id()));
        let report = index_games(&events, &mut index, &dataset).unwrap();
        assert_eq!(report, IndexReport::default());
        assert!(!dataset.exists());
    }

    #[test]
    fn position_key_drops_clocks() {
        assert_eq!(
            position_key_hash("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"),
            position_key_hash("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 12 40")
        );
        assert_eq!(
            position_key("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"),
            position_key("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 12 40")
        );
        assert_ne!(
            position_key("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1"),
            position_key("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1")
        );
    }

    #[test]
    fn extract_and_index_dedupes_across_games() {
        types::init();
        let first = start_game(&["e2e4", "e7e5"], 1.0);
        let second = start_game(&["e2e4", "c7c5"], 0.5);
        let positions = extract_game_positions(&first);
        assert!(positions.len() >= 3);
        assert!(
            positions
                .iter()
                .all(|pos| (pos.wdl - 1.0).abs() < f32::EPSILON)
        );

        let dir = std::env::temp_dir().join(format!(
            "mujrim-ateed-index-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let index_path = dir.join("position.index");
        let data_path = dir.join("tournament.txt");
        let mut index = PositionIndex::default();
        let first_report = index_games(
            &[("t-1".into(), vec![first.clone()])],
            &mut index,
            &data_path,
        )
        .expect("index first");
        assert_eq!(first_report.games_indexed, 1);
        assert!(first_report.positions_added >= 3);
        let second_report = index_games(
            &[("t-1".into(), vec![first]), ("t-2".into(), vec![second])],
            &mut index,
            &data_path,
        )
        .expect("index second");
        assert_eq!(second_report.games_indexed, 1);
        assert!(second_report.positions_skipped >= 2);
        index.save(&index_path).expect("save");
        let restored = PositionIndex::load(&index_path);
        assert!(restored.contains_game("t-1", 0));
        assert!(restored.contains_game("t-2", 0));
        let scan = scan_unindexed(
            &[("t-1".into(), vec![start_game(&["e2e4"], 0.0)])],
            &restored,
        );
        assert_eq!(scan.new_games, 0);
        assert_eq!(scan.known_games, 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn positions_are_not_written_twice_after_a_crash() {
        types::init();
        let dir = std::env::temp_dir().join(format!("mujrim-ateed-crash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (list, data) = (dir.join("position.index"), dir.join("tournament.txt"));
        let events = |games: &[&[&str]]| {
            let games = games.iter().enumerate().map(|(number, moves)| {
                let game = start_game(moves, 1.0);
                StoredTournamentGame {
                    game_index: number,
                    ..game
                }
            });
            [("t-1".to_owned(), games.collect::<Vec<_>>())]
        };
        let one = events(&[&["e2e4", "e7e5"]]);
        let mut index = PositionIndex::default();
        index_games(&one, &mut index, &data).unwrap();
        index.save(&list).unwrap();
        let known = fs::metadata(&data).unwrap().len();
        assert_eq!(PositionIndex::load(&list).dataset_known, known);

        // The second game gets into the file, and a part of a third. The list is not saved.
        let two = events(&[&["e2e4", "e7e5"], &["d2d4", "d7d5"]]);
        index_games(&two, &mut index, &data).unwrap();
        let whole = fs::read_to_string(&data).unwrap();
        fs::write(&data, format!("{whole}rnbqkbnr/pppp")).unwrap();

        for list in [list.as_path(), Path::new("a list of an earlier version")] {
            let mut index = PositionIndex::load(list);
            let report = index_games(&two, &mut index, &data).unwrap();
            assert_eq!(report.positions_added, 0);
            assert_eq!(fs::read_to_string(&data).unwrap(), whole);
        }
        let three = events(&[&["e2e4", "e7e5"], &["d2d4", "d7d5"], &["c2c4"]]);
        let report = index_games(&three, &mut PositionIndex::load(&list), &data).unwrap();
        assert_eq!(report.positions_added, 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn append_dirty_does_not_rewrite_existing_keys() {
        let dir = std::env::temp_dir().join(format!(
            "mujrim-ateed-append-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("position.index");
        let mut index = PositionIndex::default();
        assert!(index.insert_fen(START_FEN));
        index.append_dirty(&path).expect("first append");
        let first_len = fs::metadata(&path).expect("meta").len();
        assert!(index.insert_fen("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1"));
        index.append_dirty(&path).expect("second append");
        let second_len = fs::metadata(&path).expect("meta").len();
        assert!(second_len > first_len);
        index.append_dirty(&path).expect("empty dirty");
        assert_eq!(fs::metadata(&path).expect("meta").len(), second_len);
        let restored = PositionIndex::load(&path);
        assert!(restored.contains_fen(START_FEN));
        assert_eq!(restored.keys.len(), 2);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn extract_game_positions_uses_the_provided_scorer() {
        types::init();
        let game = start_game(&["e2e4"], 0.0);
        let positions = extract_game_positions_scored(&game, |_| 42);
        assert!(positions.len() >= 2);
        assert!(positions.iter().all(|position| position.score == 42));
        assert!(positions.iter().all(|position| position.wdl == 0.0));
    }
}
