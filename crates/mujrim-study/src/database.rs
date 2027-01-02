//! Compact, dependency-free PGN library with a durable searchable index.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};

use crate::durable;
use crate::pgn::Refused;
use crate::study_doc::{Chapter, Study};

const INDEX_FILE: &str = "games.tsv";
const SQLITE_FILE: &str = "mujrim.sqlite3";
/// How long a save waits for another one.
const PATIENCE: Duration = Duration::from_secs(15);
/// As many games are imported before others get their turn to save.
const AT_ONCE: usize = 200;

/// Writes the row of a chapter. Without a place it stays where it is, or comes last.
const CHAPTER_ROW: &str = "INSERT INTO study_chapters
     (id, study_id, title, start_fen, tree_json, chapter_notes, meta_json, sort_order)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, COALESCE(
        ?8, (SELECT MAX(sort_order) + 1 FROM study_chapters WHERE study_id = ?2), 0))";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameMetadata {
    pub event: String,
    pub site: String,
    pub date: String,
    pub round: String,
    pub white: String,
    pub black: String,
    pub result: String,
    pub white_elo: Option<u32>,
    pub black_elo: Option<u32>,
    pub eco: String,
    /// The name of the opening, as in "Sicilian Defense: Najdorf Variation".
    pub opening: String,
}

impl GameMetadata {
    /// Takes the name of the opening from the moves of `pgn`, and the code where it is missing.
    fn name_opening(&mut self, pgn: &str) {
        let Some(game) = crate::pgn::parse_games(pgn)
            .ok()
            .and_then(|mut all| all.pop())
        else {
            return;
        };
        self.opening = game.metadata.opening;
        if matches!(self.eco.as_str(), "" | "?") {
            self.eco = game.metadata.eco;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameSummary {
    pub id: String,
    pub metadata: GameMetadata,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineMetadata {
    pub path: String,
    pub name: String,
    pub protocol: String,
    pub architecture: String,
    pub author: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub discovered: usize,
    pub imported: usize,
    pub duplicates: usize,
    /// Games that could not be read.
    pub refused: Refused,
}

#[derive(Clone, Debug, Default)]
pub struct GameQuery {
    /// Case-insensitive text matched across players, event, site, opening and its code.
    pub text: Option<String>,
    pub player: Option<String>,
    pub event: Option<String>,
    pub eco_prefix: Option<String>,
    pub min_elo: Option<u32>,
    pub max_elo: Option<u32>,
}

pub struct StudyDatabase {
    root: PathBuf,
    games: BTreeMap<String, GameMetadata>,
    /// Another number after each change of `games`, and in each library that is opened.
    version: u64,
    sqlite: Connection,
}

fn new_version() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl StudyDatabase {
    /// Stays the same as long as the same games are in the same library.
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Every game with its name, without a copy.
    pub fn games(&self) -> impl Iterator<Item = (&str, &GameMetadata)> {
        self.games
            .iter()
            .map(|(id, metadata)| (id.as_str(), metadata))
    }

    pub fn open(root: impl AsRef<Path>) -> Result<Self, String> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(root.join("games"))
            .map_err(|error| format!("failed to create study database: {error}"))?;
        let sqlite = Connection::open(root.join(SQLITE_FILE))
            .map_err(|error| format!("failed to open SQLite study database: {error}"))?;
        // The window and the tools may write at the same time.
        sqlite
            .busy_timeout(PATIENCE)
            .map_err(|error| format!("failed to open SQLite study database: {error}"))?;
        sqlite
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 PRAGMA synchronous=NORMAL;
                 CREATE TABLE IF NOT EXISTS games (
                    id TEXT PRIMARY KEY,
                    event TEXT NOT NULL,
                    site TEXT NOT NULL,
                    date TEXT NOT NULL,
                    round TEXT NOT NULL,
                    white TEXT NOT NULL,
                    black TEXT NOT NULL,
                    result TEXT NOT NULL,
                    white_elo INTEGER,
                    black_elo INTEGER,
                    eco TEXT NOT NULL,
                    pgn TEXT NOT NULL,
                    created_at INTEGER NOT NULL DEFAULT (unixepoch())
                 );
                 CREATE INDEX IF NOT EXISTS games_players ON games(white, black);
                 CREATE INDEX IF NOT EXISTS games_event ON games(event);",
            )
            .map_err(|error| format!("failed to initialize SQLite study database: {error}"))?;
        sqlite
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS engines (
                    path TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    protocol TEXT NOT NULL,
                    architecture TEXT NOT NULL,
                    author TEXT NOT NULL,
                    last_seen INTEGER NOT NULL DEFAULT (unixepoch())
                 );",
            )
            .map_err(|error| format!("failed to initialize SQLite engine catalog: {error}"))?;
        name_openings(&sqlite)
            .map_err(|error| format!("failed to name the openings of saved games: {error}"))?;
        crate::tournament_store::ensure_schema(&sqlite)?;
        sqlite
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS move_notes (
                    position_fen TEXT PRIMARY KEY,
                    note TEXT NOT NULL
                 );",
            )
            .map_err(|error| format!("failed to initialize move notes: {error}"))?;
        sqlite
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS repertoire_lines (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    side TEXT NOT NULL,
                    initial_fen TEXT NOT NULL,
                    moves TEXT NOT NULL,
                    notes TEXT NOT NULL,
                    created_at INTEGER NOT NULL DEFAULT (unixepoch())
                 );",
            )
            .map_err(|error| format!("failed to initialize repertoire table: {error}"))?;
        sqlite
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS studies (
                    id TEXT PRIMARY KEY,
                    title TEXT NOT NULL,
                    created_at INTEGER NOT NULL DEFAULT (unixepoch())
                 );
                 CREATE TABLE IF NOT EXISTS study_chapters (
                    id TEXT NOT NULL,
                    study_id TEXT NOT NULL,
                    title TEXT NOT NULL,
                    start_fen TEXT NOT NULL,
                    tree_json TEXT NOT NULL,
                    chapter_notes TEXT NOT NULL,
                    sort_order INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (study_id, id)
                 );
                 CREATE INDEX IF NOT EXISTS study_chapters_study ON study_chapters(study_id, sort_order);",
            )
            .map_err(|error| format!("failed to initialize study documents: {error}"))?;
        for sql in [
            "ALTER TABLE studies ADD COLUMN source_key TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE studies ADD COLUMN annotator TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE study_chapters ADD COLUMN meta_json TEXT NOT NULL DEFAULT '{}'",
        ] {
            let _ = sqlite.execute(sql, []);
        }
        key_chapters_by_study(&sqlite)
            .map_err(|error| format!("failed to upgrade study documents: {error}"))?;
        let mut database = Self {
            root,
            games: BTreeMap::new(),
            version: new_version(),
            sqlite,
        };
        database.load_sqlite_index()?;
        database.load_legacy_index()?;
        Ok(database)
    }

    pub fn len(&self) -> usize {
        self.games.len()
    }

    /// Wipe games, engine catalog, and tournament history from the study database.
    pub fn clear_all_history(&mut self) -> Result<(), String> {
        self.sqlite
            .execute_batch(
                "DELETE FROM tournament_results;
                 DELETE FROM tournament_entrants;
                 DELETE FROM tournaments;
                 DELETE FROM engines;
                 DELETE FROM games;
                 DELETE FROM repertoire_lines;
                 DELETE FROM tournament_games;
                 DELETE FROM move_notes;",
            )
            .map_err(|error| format!("failed to clear study history: {error}"))?;
        self.games.clear();
        self.version = new_version();
        let games_dir = self.root.join("games");
        if games_dir.is_dir() {
            for entry in fs::read_dir(&games_dir)
                .map_err(|error| format!("failed to read games directory: {error}"))?
            {
                let entry =
                    entry.map_err(|error| format!("failed to read games entry: {error}"))?;
                let path = entry.path();
                if path.is_file() {
                    let _ = fs::remove_file(path);
                }
            }
        }
        let index = self.root.join(INDEX_FILE);
        if index.exists() {
            let _ = fs::remove_file(index);
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.games.is_empty()
    }

    pub fn upsert_engine(&mut self, engine: &EngineMetadata) -> Result<(), String> {
        self.sqlite
            .execute(
                "INSERT INTO engines(path,name,protocol,architecture,author,last_seen)
                 VALUES (?1,?2,?3,?4,?5,unixepoch())
                 ON CONFLICT(path) DO UPDATE SET
                    name=excluded.name,
                    protocol=excluded.protocol,
                    architecture=excluded.architecture,
                    author=excluded.author,
                    last_seen=excluded.last_seen",
                params![
                    engine.path,
                    engine.name,
                    engine.protocol,
                    engine.architecture,
                    engine.author,
                ],
            )
            .map(|_| ())
            .map_err(|error| format!("failed to save engine metadata: {error}"))
    }

    pub fn engine_catalog(&self) -> Result<Vec<EngineMetadata>, String> {
        let mut statement = self
            .sqlite
            .prepare(
                "SELECT path,name,protocol,architecture,author
                 FROM engines ORDER BY name COLLATE NOCASE, path",
            )
            .map_err(|error| format!("failed to query engine catalog: {error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok(EngineMetadata {
                    path: row.get(0)?,
                    name: row.get(1)?,
                    protocol: row.get(2)?,
                    architecture: row.get(3)?,
                    author: row.get(4)?,
                })
            })
            .map_err(|error| format!("failed to read engine catalog: {error}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("invalid engine catalog row: {error}"))
    }

    pub fn save_tournament(
        &mut self,
        tournament: &crate::tournament_store::StoredTournament,
    ) -> Result<(), String> {
        crate::tournament_store::save_tournament(&self.sqlite, tournament)
    }

    pub fn delete_tournament(&mut self, id: &str) -> Result<(), String> {
        crate::tournament_store::delete_tournament(&self.sqlite, id)
    }

    pub fn list_tournaments(
        &self,
    ) -> Result<Vec<crate::tournament_store::StoredTournament>, String> {
        crate::tournament_store::list_tournaments(&self.sqlite)
    }

    pub fn load_tournament(
        &self,
        id: &str,
    ) -> Result<Option<crate::tournament_store::StoredTournament>, String> {
        crate::tournament_store::load_tournament(&self.sqlite, id)
    }

    pub fn upsert_move_note(&mut self, fen: &str, note: &str) -> Result<(), String> {
        let trimmed = note.trim();
        if trimmed.is_empty() {
            self.sqlite
                .execute("DELETE FROM move_notes WHERE position_fen=?1", [fen])
                .map(|_| ())
                .map_err(|error| format!("failed to clear move note: {error}"))
        } else {
            self.sqlite
                .execute(
                    "INSERT INTO move_notes(position_fen, note) VALUES (?1, ?2)
                     ON CONFLICT(position_fen) DO UPDATE SET note=excluded.note",
                    params![fen, trimmed],
                )
                .map(|_| ())
                .map_err(|error| format!("failed to save move note: {error}"))
        }
    }

    pub fn load_move_note(&self, fen: &str) -> Result<Option<String>, String> {
        self.sqlite
            .query_row(
                "SELECT note FROM move_notes WHERE position_fen=?1",
                [fen],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("failed to load move note: {error}"))
    }

    pub fn recover_tournament_games(
        &self,
        tournament: &crate::tournament_store::StoredTournament,
    ) -> Vec<crate::tournament_store::StoredTournamentGame> {
        tournament.games.clone()
    }

    pub fn save_line(&mut self, line: &crate::opening::SavedLine) -> Result<(), String> {
        line.to_repertoire().validate(&line.initial_fen)?;
        self.sqlite
            .execute(
                "INSERT OR REPLACE INTO repertoire_lines
                 (id, name, side, initial_fen, moves, notes)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    line.id,
                    line.name,
                    line.side.as_str(),
                    line.initial_fen,
                    line.moves.join(" "),
                    line.notes,
                ],
            )
            .map_err(|error| format!("failed to save preparation: {error}"))?;
        Ok(())
    }

    pub fn list_lines(&self) -> Result<Vec<crate::opening::SavedLine>, String> {
        let mut stmt = self
            .sqlite
            .prepare(
                "SELECT id, name, side, initial_fen, moves, notes
                 FROM repertoire_lines
                 ORDER BY created_at DESC, name ASC",
            )
            .map_err(|error| format!("failed to list preparations: {error}"))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(crate::opening::SavedLine {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    side: crate::opening::PrepSide::parse(&row.get::<_, String>(2)?),
                    initial_fen: row.get(3)?,
                    moves: row
                        .get::<_, String>(4)?
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect(),
                    notes: row.get(5)?,
                })
            })
            .map_err(|error| format!("failed to read preparations: {error}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("invalid preparation row: {error}"))
    }

    pub fn delete_line(&mut self, id: &str) -> Result<(), String> {
        self.sqlite
            .execute("DELETE FROM repertoire_lines WHERE id = ?1", params![id])
            .map_err(|error| format!("failed to delete preparation: {error}"))?;
        Ok(())
    }

    pub fn save_study(&mut self, study: &Study) -> Result<(), String> {
        let transaction = self
            .sqlite
            .transaction()
            .map_err(|error| format!("failed to save study: {error}"))?;
        transaction
            .execute(
                "INSERT INTO studies (id, title, source_key, annotator) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(id) DO UPDATE SET
                    title=excluded.title,
                    source_key=excluded.source_key,
                    annotator=excluded.annotator",
                params![study.id, study.title, study.source_key, study.annotator],
            )
            .map_err(|error| format!("failed to save study: {error}"))?;
        transaction
            .execute(
                "DELETE FROM study_chapters WHERE study_id = ?1",
                params![study.id],
            )
            .map_err(|error| format!("failed to replace study chapters: {error}"))?;
        for (order, chapter) in study.chapters.iter().enumerate() {
            write_chapter(&transaction, CHAPTER_ROW, &study.id, chapter, Some(order))?;
        }
        transaction
            .commit()
            .map_err(|error| format!("failed to save study: {error}"))
    }

    /// Saves one chapter of a study that is here already. The others are not touched.
    pub fn save_chapter(&mut self, study_id: &str, chapter: &Chapter) -> Result<(), String> {
        if !self.has_study(study_id)? {
            return Err("That study is no longer available.".to_owned());
        }
        let row = format!(
            "{CHAPTER_ROW} ON CONFLICT(study_id, id) DO UPDATE SET
                title=excluded.title,
                start_fen=excluded.start_fen,
                tree_json=excluded.tree_json,
                chapter_notes=excluded.chapter_notes,
                meta_json=excluded.meta_json"
        );
        write_chapter(&self.sqlite, &row, study_id, chapter, None)
    }

    /// Whether there is a study with this id, also one that cannot be read.
    pub fn has_study(&self, id: &str) -> Result<bool, String> {
        self.sqlite
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM studies WHERE id = ?1)",
                [id],
                |row| row.get(0),
            )
            .map_err(|error| format!("failed to look for a study: {error}"))
    }

    /// Saves a study that came from elsewhere beside those that are here. One that bears the name
    /// of another gets a new name, and one that is here already stays as it is.
    pub fn add_study(&mut self, mut study: Study) -> Result<(), String> {
        let (id, title) = (study.id.clone(), study.title.clone());
        for copy in 2.. {
            if !self.has_study(&study.id)? {
                break;
            }
            // One that cannot be read is not replaced either.
            if let Ok(other) = self.load_study(&study.id) {
                study.source_key.clone_from(&other.source_key);
                if other == study {
                    return Ok(());
                }
            }
            study.id = format!("{id}-{copy}");
            study.title = format!("{title} {copy}");
        }
        self.save_study(&study)
    }

    /// Every study that can be read. A broken one does not hide the others.
    pub fn list_studies(&self) -> Result<Vec<Study>, String> {
        let mut stmt = self
            .sqlite
            .prepare("SELECT id, title FROM studies ORDER BY created_at DESC, title ASC")
            .map_err(|error| format!("failed to list studies: {error}"))?;
        let ids = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| format!("failed to read studies: {error}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("invalid study row: {error}"))?;
        Ok(ids
            .into_iter()
            .filter_map(|(id, _)| self.load_study(&id).ok())
            .collect())
    }

    pub fn load_study(&self, id: &str) -> Result<Study, String> {
        let (title, source_key, annotator) = self
            .sqlite
            .query_row(
                "SELECT title, source_key, annotator FROM studies WHERE id = ?1",
                [id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1).unwrap_or_default(),
                        row.get::<_, String>(2).unwrap_or_default(),
                    ))
                },
            )
            .or_else(|_| {
                self.sqlite
                    .query_row("SELECT title FROM studies WHERE id = ?1", [id], |row| {
                        row.get::<_, String>(0)
                    })
                    .map(|title| (title, String::new(), String::new()))
            })
            .map_err(|error| format!("failed to load study: {error}"))?;
        let mut stmt = self
            .sqlite
            .prepare(
                "SELECT id, title, start_fen, tree_json, chapter_notes, meta_json
                 FROM study_chapters WHERE study_id = ?1 ORDER BY sort_order ASC",
            )
            .or_else(|_| {
                self.sqlite.prepare(
                    "SELECT id, title, start_fen, tree_json, chapter_notes, '{}'
                     FROM study_chapters WHERE study_id = ?1 ORDER BY sort_order ASC",
                )
            })
            .map_err(|error| format!("failed to list chapters: {error}"))?;
        let chapters = stmt
            .query_map([id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5).unwrap_or_else(|_| "{}".into()),
                ))
            })
            .map_err(|error| format!("failed to read chapters: {error}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("invalid chapter row: {error}"))?;
        let chapters = chapters
            .into_iter()
            .map(
                |(id, title, start_fen, tree_json, chapter_notes, meta_json)| {
                    let mut chapter = Chapter {
                        id,
                        title,
                        start_fen,
                        tree: crate::move_tree::MoveTree::decode(&tree_json)?,
                        chapter_notes,
                        annotator: String::new(),
                        eco: String::new(),
                        opening: String::new(),
                        chapter_url: String::new(),
                        orientation: String::new(),
                    };
                    apply_chapter_meta(&mut chapter, &meta_json);
                    Ok(chapter)
                },
            )
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Study {
            id: id.to_owned(),
            title,
            chapters,
            source_key,
            annotator,
        })
    }

    pub fn delete_study(&mut self, id: &str) -> Result<(), String> {
        self.sqlite
            .execute(
                "DELETE FROM study_chapters WHERE study_id = ?1",
                params![id],
            )
            .map_err(|error| format!("failed to delete chapters: {error}"))?;
        self.sqlite
            .execute("DELETE FROM studies WHERE id = ?1", params![id])
            .map_err(|error| format!("failed to delete study: {error}"))?;
        Ok(())
    }

    pub fn import_pgn(&mut self, metadata: GameMetadata, pgn: &str) -> Result<String, String> {
        let mut index = IndexFile::in_folder(&self.root);
        let id = self.add_game(metadata, pgn, &mut index)?;
        index.flush()?;
        Ok(id)
    }

    /// Takes over the games another connection to the same library has added.
    pub fn learn_games_of(&mut self, other: Self) {
        self.games.extend(other.games);
        self.version = new_version();
    }

    fn add_game(
        &mut self,
        mut metadata: GameMetadata,
        pgn: &str,
        index: &mut IndexFile,
    ) -> Result<String, String> {
        let id = format!("{:016x}", fnv1a64(pgn.as_bytes()));
        if self.games.contains_key(&id) {
            return Ok(id);
        }
        if metadata.opening.is_empty() {
            metadata.name_opening(pgn);
        }

        let games_dir = self.root.join("games");
        let destination = games_dir.join(format!("{id}.pgn"));
        let temporary = games_dir.join(format!(".{id}.tmp"));
        fs::write(&temporary, pgn)
            .map_err(|error| format!("failed to write PGN staging file: {error}"))?;
        fs::rename(&temporary, &destination)
            .map_err(|error| format!("failed to commit PGN: {error}"))?;

        index.add(&encode_index_row(&id, &metadata))?;
        self.sqlite
            .execute(
                "INSERT OR IGNORE INTO games
                 (id,event,site,date,round,white,black,result,white_elo,black_elo,eco,pgn,
                  opening)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                params![
                    id,
                    metadata.event,
                    metadata.site,
                    metadata.date,
                    metadata.round,
                    metadata.white,
                    metadata.black,
                    metadata.result,
                    metadata.white_elo,
                    metadata.black_elo,
                    metadata.eco,
                    pgn,
                    metadata.opening,
                ],
            )
            .map_err(|error| format!("failed to commit game to SQLite: {error}"))?;
        self.games.insert(id.clone(), metadata);
        self.version = new_version();
        Ok(id)
    }

    /// Adds the games of a text that can be read, and reports the others.
    pub fn import_pgn_text(&mut self, pgn: &str) -> Result<ImportReport, String> {
        let (games, refused) = crate::pgn::read_games(pgn)?;
        let mut report = ImportReport {
            discovered: games.len() + refused.count,
            refused,
            ..ImportReport::default()
        };
        let mut index = IndexFile::in_folder(&self.root);
        // One flush for the file, and one transaction for many games.
        let added = games
            .chunks(AT_ONCE)
            .try_for_each(|games| self.add_games(games, &mut index, &mut report));
        index.flush()?;
        added.map(|()| report)
    }

    fn add_games(
        &mut self,
        games: &[crate::pgn::ParsedGame],
        index: &mut IndexFile,
        report: &mut ImportReport,
    ) -> Result<(), String> {
        let begun = self.sqlite.execute_batch("BEGIN").is_ok();
        let added = games.iter().try_for_each(|game| {
            let before = self.games.len();
            self.add_game(game.metadata.clone(), &game.source, index)?;
            if self.games.len() == before {
                report.duplicates += 1;
            } else {
                report.imported += 1;
            }
            Ok(())
        });
        if begun && let Err(error) = self.sqlite.execute_batch("COMMIT") {
            // The files of the games are there, and the next start finds them by the index.
            let _ = self.sqlite.execute_batch("ROLLBACK");
            return Err(format!("failed to commit games to SQLite: {error}"));
        }
        added
    }

    pub fn import_pgn_file(&mut self, path: impl AsRef<Path>) -> Result<ImportReport, String> {
        let path = path.as_ref();
        let pgn = fs::read_to_string(path)
            .map_err(|error| format!("failed to read PGN '{}': {error}", path.display()))?;
        self.import_pgn_text(&pgn)
    }

    /// Takes one game out of the library: its row, its file and its line in the index, which would
    /// bring it back at the next start.
    pub fn delete_game(&mut self, id: &str) -> Result<(), String> {
        if !self.games.contains_key(id) {
            return Err(format!("game '{id}' is not in the study database"));
        }
        let index = self.root.join(INDEX_FILE);
        if let Some(rows) = read_index(&index)? {
            let of_this_game =
                |row: &[u8]| row.split(|byte| *byte == b'\t').next() == Some(id.as_bytes());
            let mut others = Vec::with_capacity(rows.len());
            for row in index_rows(&rows).filter(|row| !of_this_game(row)) {
                others.extend_from_slice(row);
                others.push(b'\n');
            }
            durable::atomic_write(&index, &others)?;
        }
        self.sqlite
            .execute("DELETE FROM games WHERE id = ?1", params![id])
            .map_err(|error| format!("failed to delete game '{id}': {error}"))?;
        match fs::remove_file(self.root.join("games").join(format!("{id}.pgn"))) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("failed to delete the file of game '{id}': {error}"));
            }
            _ => {}
        }
        self.games.remove(id);
        self.version = new_version();
        Ok(())
    }

    pub fn load_pgn(&self, id: &str) -> Result<String, String> {
        if !self.games.contains_key(id) {
            return Err(format!("game '{id}' is not in the study database"));
        }
        if let Some(pgn) = self
            .sqlite
            .query_row("SELECT pgn FROM games WHERE id=?1", [id], |row| row.get(0))
            .optional()
            .map_err(|error| format!("failed to read game '{id}' from SQLite: {error}"))?
        {
            return Ok(pgn);
        }
        fs::read_to_string(self.root.join("games").join(format!("{id}.pgn")))
            .map_err(|error| format!("failed to read game '{id}': {error}"))
    }

    pub fn load_game(&self, id: &str) -> Result<crate::pgn::ParsedGame, String> {
        let pgn = self.load_pgn(id)?;
        let mut games = crate::pgn::parse_games(&pgn)?;
        if games.len() != 1 {
            return Err(format!("stored game '{id}' contains multiple PGN games"));
        }
        Ok(games.remove(0))
    }

    /// The games that fit. A hyphen in a player's name counts as a space, because engines are
    /// known by the names of their files as well: "Mujrim v60" finds "mujrim-v60".
    pub fn search(&self, query: &GameQuery) -> Vec<GameSummary> {
        let spaced = |text: &str| text.to_lowercase().replace('-', " ");
        let named = |metadata: &GameMetadata, needle: &str| {
            let needle = spaced(needle);
            spaced(&metadata.white).contains(&needle) || spaced(&metadata.black).contains(&needle)
        };
        let text = query.text.as_deref().map(str::to_lowercase);
        let player = query.player.as_deref();
        let event = query.event.as_deref().map(str::to_lowercase);
        let eco = query.eco_prefix.as_deref().map(str::to_lowercase);
        self.games
            .iter()
            .filter(|(_, metadata)| {
                text.as_ref().is_none_or(|needle| {
                    named(metadata, needle)
                        || metadata.event.to_lowercase().contains(needle)
                        || metadata.site.to_lowercase().contains(needle)
                        || metadata.eco.to_lowercase().contains(needle)
                        || metadata.opening.to_lowercase().contains(needle)
                        || metadata
                            .white_elo
                            .is_some_and(|elo| elo.to_string().contains(needle))
                        || metadata
                            .black_elo
                            .is_some_and(|elo| elo.to_string().contains(needle))
                }) && player.is_none_or(|needle| named(metadata, needle))
                    && event
                        .as_ref()
                        .is_none_or(|needle| metadata.event.to_lowercase().contains(needle))
                    && eco
                        .as_ref()
                        .is_none_or(|prefix| metadata.eco.to_lowercase().starts_with(prefix))
                    && query.min_elo.is_none_or(|minimum| {
                        metadata.white_elo.is_some_and(|elo| elo >= minimum)
                            || metadata.black_elo.is_some_and(|elo| elo >= minimum)
                    })
                    && query.max_elo.is_none_or(|maximum| {
                        metadata.white_elo.is_some_and(|elo| elo <= maximum)
                            || metadata.black_elo.is_some_and(|elo| elo <= maximum)
                    })
            })
            .map(|(id, metadata)| GameSummary {
                id: id.clone(),
                metadata: metadata.clone(),
            })
            .collect()
    }

    fn load_sqlite_index(&mut self) -> Result<(), String> {
        let mut statement = self
            .sqlite
            .prepare(
                "SELECT id,event,site,date,round,white,black,result,white_elo,black_elo,eco,
                        opening
                 FROM games ORDER BY created_at, id",
            )
            .map_err(|error| format!("failed to query SQLite study database: {error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    GameMetadata {
                        event: row.get(1)?,
                        site: row.get(2)?,
                        date: row.get(3)?,
                        round: row.get(4)?,
                        white: row.get(5)?,
                        black: row.get(6)?,
                        result: row.get(7)?,
                        white_elo: row.get(8)?,
                        black_elo: row.get(9)?,
                        eco: row.get(10)?,
                        opening: row.get(11)?,
                    },
                ))
            })
            .map_err(|error| format!("failed to read SQLite study database: {error}"))?;
        for row in rows {
            let (id, metadata) =
                row.map_err(|error| format!("invalid SQLite game row: {error}"))?;
            self.games.insert(id, metadata);
        }
        Ok(())
    }

    /// Older libraries have games only in this list. A row that was torn when the power went, or that
    /// makes no sense for another reason, is passed over: SQLite has the game.
    fn load_legacy_index(&mut self) -> Result<(), String> {
        let rows = read_index(&self.root.join(INDEX_FILE))?.unwrap_or_default();
        for row in index_rows(&rows) {
            let row = std::str::from_utf8(row).ok();
            if let Some((id, metadata)) = row.and_then(|row| decode_index_row(row).ok()) {
                self.games.entry(id).or_insert(metadata);
            }
        }
        Ok(())
    }
}

/// The list of games while games are added. It is opened for the first new one.
struct IndexFile {
    path: PathBuf,
    file: Option<File>,
}

impl IndexFile {
    fn in_folder(root: &Path) -> Self {
        Self {
            path: root.join(INDEX_FILE),
            file: None,
        }
    }

    /// The row goes out in one piece, so that another program cannot write into it.
    fn add(&mut self, row: &str) -> Result<(), String> {
        let file = match &mut self.file {
            Some(file) => file,
            none => none.insert(
                open_index(&self.path)
                    .map_err(|error| format!("failed to open study index: {error}"))?,
            ),
        };
        file.write_all(format!("{row}\n").as_bytes())
            .map_err(|error| format!("failed to update study index: {error}"))
    }

    /// Waits until the rows are on the disk.
    fn flush(&self) -> Result<(), String> {
        self.file
            .as_ref()
            .map_or(Ok(()), File::sync_data)
            .map_err(|error| format!("failed to flush study index: {error}"))
    }
}

/// Opens the list to add to it, behind a last row that may have been torn.
fn open_index(path: &Path) -> io::Result<File> {
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    if file.metadata()?.len() > 0 {
        let mut last = [0];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            file.write_all(b"\n")?;
        }
    }
    Ok(file)
}

fn read_index(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(rows) => Ok(Some(rows)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("failed to read study index: {error}")),
    }
}

fn index_rows(rows: &[u8]) -> impl Iterator<Item = &[u8]> {
    rows.split(|byte| *byte == b'\n')
        .map(|row| row.strip_suffix(b"\r").unwrap_or(row))
        .filter(|row| !row.is_empty())
}

fn write_chapter(
    sqlite: &Connection,
    row: &str,
    study_id: &str,
    chapter: &Chapter,
    place: Option<usize>,
) -> Result<(), String> {
    let values = params![
        chapter.id,
        study_id,
        chapter.title,
        chapter.start_fen,
        chapter.tree.encode()?,
        chapter.chapter_notes,
        chapter_meta_json(chapter),
        place.map(|place| place as i64),
    ];
    sqlite
        .execute(row, values)
        .map(drop)
        .map_err(|error| format!("failed to save chapter: {error}"))
}

/// Older libraries did not keep the names of openings.
fn name_openings(sqlite: &Connection) -> rusqlite::Result<()> {
    let known: i64 = sqlite.query_row(
        "SELECT count(*) FROM pragma_table_info('games') WHERE name = 'opening'",
        [],
        |row| row.get(0),
    )?;
    if known != 0 {
        return Ok(());
    }
    let transaction = sqlite.unchecked_transaction()?;
    transaction.execute_batch("ALTER TABLE games ADD COLUMN opening TEXT NOT NULL DEFAULT ''")?;
    {
        let mut games = transaction.prepare("SELECT id, eco, pgn FROM games")?;
        let mut name = transaction.prepare("UPDATE games SET opening=?2, eco=?3 WHERE id=?1")?;
        let mut rows = games.query([])?;
        let mut named = Vec::new();
        while let Some(row) = rows.next()? {
            let mut game = GameMetadata {
                eco: row.get(1)?,
                ..GameMetadata::default()
            };
            game.name_opening(&row.get::<_, String>(2)?);
            named.push((row.get::<_, String>(0)?, game));
        }
        for (id, game) in named {
            name.execute(params![id, game.opening, game.eco])?;
        }
    }
    transaction.commit()
}

/// Chapter ids repeat between studies. The first schema did not allow that, so
/// only one study could be saved.
fn key_chapters_by_study(sqlite: &Connection) -> rusqlite::Result<()> {
    let key_columns: i64 = sqlite.query_row(
        "SELECT count(*) FROM pragma_table_info('study_chapters') WHERE pk > 0",
        [],
        |row| row.get(0),
    )?;
    if key_columns != 1 {
        return Ok(());
    }
    let transaction = sqlite.unchecked_transaction()?;
    transaction.execute_batch(
        "ALTER TABLE study_chapters RENAME TO study_chapters_old;
         CREATE TABLE study_chapters (
            id TEXT NOT NULL,
            study_id TEXT NOT NULL,
            title TEXT NOT NULL,
            start_fen TEXT NOT NULL,
            tree_json TEXT NOT NULL,
            chapter_notes TEXT NOT NULL,
            sort_order INTEGER NOT NULL DEFAULT 0,
            meta_json TEXT NOT NULL DEFAULT '{}',
            PRIMARY KEY (study_id, id)
         );
         INSERT INTO study_chapters
            (id, study_id, title, start_fen, tree_json, chapter_notes, sort_order, meta_json)
            SELECT id, study_id, title, start_fen, tree_json, chapter_notes, sort_order, meta_json
            FROM study_chapters_old;
         DROP TABLE study_chapters_old;
         CREATE INDEX study_chapters_study ON study_chapters(study_id, sort_order);",
    )?;
    transaction.commit()
}

fn chapter_meta_json(chapter: &crate::study_doc::Chapter) -> String {
    serde_json::json!({
        "annotator": chapter.annotator,
        "eco": chapter.eco,
        "opening": chapter.opening,
        "chapter_url": chapter.chapter_url,
        "orientation": chapter.orientation,
    })
    .to_string()
}

fn apply_chapter_meta(chapter: &mut Chapter, meta_json: &str) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(meta_json) else {
        return;
    };
    chapter.annotator = value
        .get("annotator")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    chapter.eco = value
        .get("eco")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    chapter.opening = value
        .get("opening")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    chapter.chapter_url = value
        .get("chapter_url")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    chapter.orientation = value
        .get("orientation")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
}

fn encode_index_row(id: &str, metadata: &GameMetadata) -> String {
    [
        id.to_owned(),
        escape(&metadata.event),
        escape(&metadata.site),
        escape(&metadata.date),
        escape(&metadata.round),
        escape(&metadata.white),
        escape(&metadata.black),
        escape(&metadata.result),
        metadata
            .white_elo
            .map_or_else(String::new, |elo| elo.to_string()),
        metadata
            .black_elo
            .map_or_else(String::new, |elo| elo.to_string()),
        escape(&metadata.eco),
    ]
    .join("\t")
}

fn decode_index_row(row: &str) -> Result<(String, GameMetadata), String> {
    let fields: Vec<_> = row.split('\t').collect();
    if fields.len() != 11 {
        return Err(format!("expected 11 fields, found {}", fields.len()));
    }
    let parse_elo = |value: &str| {
        if value.is_empty() {
            Ok(None)
        } else {
            value
                .parse::<u32>()
                .map(Some)
                .map_err(|error| format!("invalid Elo '{value}': {error}"))
        }
    };
    Ok((
        fields[0].to_owned(),
        GameMetadata {
            event: unescape(fields[1])?,
            site: unescape(fields[2])?,
            date: unescape(fields[3])?,
            round: unescape(fields[4])?,
            white: unescape(fields[5])?,
            black: unescape(fields[6])?,
            result: unescape(fields[7])?,
            white_elo: parse_elo(fields[8])?,
            black_elo: parse_elo(fields[9])?,
            eco: unescape(fields[10])?,
            opening: String::new(),
        },
    ))
}

fn escape(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace('\t', "%09")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

fn unescape(value: &str) -> Result<String, String> {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            output.push(bytes[index]);
            index += 1;
            continue;
        }
        if index + 2 >= bytes.len() {
            return Err("truncated percent escape".to_owned());
        }
        let digits = std::str::from_utf8(&bytes[index + 1..index + 3])
            .map_err(|_| "invalid percent escape".to_owned())?;
        output.push(
            u8::from_str_radix(digits, 16)
                .map_err(|_| format!("invalid percent escape '%{digits}'"))?,
        );
        index += 3;
    }
    String::from_utf8(output).map_err(|error| format!("invalid UTF-8 in index: {error}"))
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::move_tree::MoveTree;
    use crate::opening::START_FEN;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_database() -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("mujrim-study-test-{}-{unique}", std::process::id()))
    }

    #[test]
    fn games_are_found_by_the_name_of_their_opening() {
        let root = temporary_database();
        let pgn = "[White \"A\"]\n[Black \"B\"]\n\n\
                   1. e4 c5 2. Nf3 d6 3. d4 cxd4 4. Nxd4 Nf6 5. Nc3 a6 *\n";
        let found = |database: &StudyDatabase| {
            let query = GameQuery {
                text: Some("najdorf".to_owned()),
                ..GameQuery::default()
            };
            let games = database.search(&query);
            assert_eq!(games.len(), 1);
            assert_eq!(games[0].metadata.eco, "B90");
        };
        {
            let mut database = StudyDatabase::open(&root).unwrap();
            database.import_pgn(GameMetadata::default(), pgn).unwrap();
            found(&database);
            // As an older version has left it.
            let older = "ALTER TABLE games DROP COLUMN opening; UPDATE games SET eco = ''";
            database.sqlite.execute_batch(older).unwrap();
        }
        found(&StudyDatabase::open(&root).unwrap());
        found(&StudyDatabase::open(&root).unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn imported_games_are_deduplicated_persistent_and_searchable() {
        let root = temporary_database();
        let metadata = GameMetadata {
            event: "Candidates\tFinal".to_owned(),
            white: "Player One".to_owned(),
            black: "Player Two".to_owned(),
            result: "1-0".to_owned(),
            white_elo: Some(2750),
            black_elo: Some(2700),
            eco: "C65".to_owned(),
            ..Default::default()
        };
        let pgn = "[Event \"Candidates\"]\n\n1. e4 e5 1-0\n";
        let id = {
            let mut database = StudyDatabase::open(&root).unwrap();
            let first = database.import_pgn(metadata.clone(), pgn).unwrap();
            let duplicate = database.import_pgn(metadata, pgn).unwrap();
            assert_eq!(first, duplicate);
            assert_eq!(database.len(), 1);
            first
        };

        assert!(root.join(SQLITE_FILE).is_file());
        fs::remove_file(root.join("games").join(format!("{id}.pgn"))).unwrap();
        let database = StudyDatabase::open(&root).unwrap();
        assert_eq!(database.load_pgn(&id).unwrap(), pgn);
        let matches = database.search(&GameQuery {
            player: Some("player one".to_owned()),
            eco_prefix: Some("C6".to_owned()),
            min_elo: Some(2740),
            ..Default::default()
        });
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].metadata.event, "Candidates\tFinal");

        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_engine_is_found_by_its_name_or_its_file() {
        let root = temporary_database();
        let pgn = "[White \"mujrim-v60\"]\n[Black \"Ada\"]\n\n1. e4 e5 1-0\n";
        let mut database = StudyDatabase::open(&root).unwrap();
        database.import_pgn_text(pgn).unwrap();
        for text in ["Mujrim v60", "mujrim-v60", "ada"] {
            let query = GameQuery {
                text: Some(text.to_owned()),
                ..GameQuery::default()
            };
            assert_eq!(database.search(&query).len(), 1, "{text}");
        }
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn collection_import_reports_new_and_duplicate_games() {
        let root = temporary_database();
        let pgn = "[Event \"One\"]\n[White \"A\"]\n[Black \"B\"]\n\n1. e4 e5 1-0\n\n[Event \"Two\"]\n[White \"C\"]\n[Black \"D\"]\n\n1. d4 d5 1/2-1/2\n";
        let mut database = StudyDatabase::open(&root).unwrap();
        let first = database.import_pgn_text(pgn).unwrap();
        assert_eq!(first.discovered, 2);
        assert_eq!(first.imported, 2);
        assert_eq!(first.duplicates, 0);

        let second = database.import_pgn_text(pgn).unwrap();
        assert_eq!(second.imported, 0);
        assert_eq!(second.duplicates, 2);
        let summaries = database.search(&GameQuery {
            player: Some("c".to_owned()),
            ..GameQuery::default()
        });
        assert_eq!(summaries.len(), 1);
        assert_eq!(
            database.load_game(&summaries[0].id).unwrap().moves[0],
            "d2d4"
        );
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_deleted_game_stays_away_and_the_others_stay() {
        let root = temporary_database();
        let pgn = "[Event \"One\"]\n[White \"A\"]\n[Black \"B\"]\n\n1. e4 e5 1-0\n\n[Event \"Two\"]\n[White \"C\"]\n[Black \"D\"]\n\n1. d4 d5 1/2-1/2\n";
        let mut database = StudyDatabase::open(&root).unwrap();
        database.import_pgn_text(pgn).unwrap();
        let first = database.search(&GameQuery {
            event: Some("One".to_owned()),
            ..GameQuery::default()
        });
        let id = first[0].id.clone();
        database.delete_game(&id).unwrap();
        assert!(database.delete_game(&id).is_err());
        assert!(!root.join("games").join(format!("{id}.pgn")).exists());
        drop(database);
        let database = StudyDatabase::open(&root).unwrap();
        let left = database.search(&GameQuery::default());
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].metadata.event, "Two");
        assert!(database.load_game(&left[0].id).is_ok());
        drop(database);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repertoire_lines_round_trip_and_reject_illegal_moves() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        let line = crate::opening::SavedLine::from_current(
            "Ruy Lopez".to_owned(),
            crate::opening::PrepSide::White,
            crate::opening::START_FEN.to_owned(),
            vec![
                "e2e4".into(),
                "e7e5".into(),
                "g1f3".into(),
                "b8c6".into(),
                "f1b5".into(),
            ],
            "Spanish Game".to_owned(),
        );
        database.save_line(&line).unwrap();
        let listed = database.list_lines().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Ruy Lopez");
        assert_eq!(listed[0].moves.len(), 5);
        let illegal = crate::opening::SavedLine::from_current(
            "Bad".to_owned(),
            crate::opening::PrepSide::Black,
            crate::opening::START_FEN.to_owned(),
            vec!["e2e5".into()],
            String::new(),
        );
        assert!(database.save_line(&illegal).is_err());
        database.delete_line(&line.id).unwrap();
        assert!(database.list_lines().unwrap().is_empty());
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn study_documents_round_trip_with_variations() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        let mut study = Study::from_mainline(
            "Italian",
            "Main",
            crate::opening::START_FEN,
            &["e2e4".into(), "e7e5".into()],
        )
        .unwrap();
        study.chapters[0].tree.play_uci(&[0], "c7c5").unwrap();
        database.save_study(&study).unwrap();
        let loaded = database.load_study(&study.id).unwrap();
        assert_eq!(loaded.title, "Italian");
        assert_eq!(loaded.chapters[0].tree.mainline(), vec!["e2e4", "e7e5"]);
        assert_eq!(loaded.chapters[0].tree.children[0].children[1].uci, "c7c5");
        database.delete_study(&study.id).unwrap();
        assert!(database.list_studies().unwrap().is_empty());
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn study_documents_keep_lichess_chapter_meta() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        let (studies, _) = crate::lichess_study::parse_studies(
            r#"
[Event "Stafford Gambit Traps: Intro"]
[StudyName "Stafford Gambit Traps"]
[ChapterName "Intro"]
[ChapterURL "https://lichess.org/study/whCVdUeM/1qG3NOtV"]
[Annotator "https://lichess.org/@/EricRosen"]
[ECO "C42"]
[Opening "Petrov's Defense: Stafford Gambit"]
[Orientation "black"]

{ Welcome. }
*
"#,
        )
        .unwrap();
        let mut study = studies.into_iter().next().unwrap();
        study.source_key = "/tmp/stafford.pgn".into();
        database.save_study(&study).unwrap();
        let loaded = database.load_study(&study.id).unwrap();
        assert_eq!(loaded.source_key, "/tmp/stafford.pgn");
        assert!(loaded.annotator.contains("EricRosen"));
        assert_eq!(loaded.chapters[0].eco, "C42");
        assert_eq!(loaded.chapters[0].orientation, "black");
        assert!(loaded.chapters[0].chapter_notes.contains("Welcome"));
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn studies_with_the_same_chapters_are_both_saved() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        for title in ["Italian", "Spanish", "Italian"] {
            database.save_study(&Study::new(title)).unwrap();
        }
        let studies = database.list_studies().unwrap();
        assert_eq!(studies.len(), 2);
        assert!(studies.iter().all(|study| study.chapters.len() == 1));
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn studies_from_the_first_schema_are_kept() {
        let root = temporary_database();
        fs::create_dir_all(&root).unwrap();
        let old = Connection::open(root.join(SQLITE_FILE)).unwrap();
        old.execute_batch(
            "CREATE TABLE studies (id TEXT PRIMARY KEY, title TEXT NOT NULL,
                created_at INTEGER NOT NULL DEFAULT (unixepoch()));
             CREATE TABLE study_chapters (id TEXT PRIMARY KEY, study_id TEXT NOT NULL,
                title TEXT NOT NULL, start_fen TEXT NOT NULL, tree_json TEXT NOT NULL,
                chapter_notes TEXT NOT NULL, sort_order INTEGER NOT NULL DEFAULT 0);
             CREATE INDEX study_chapters_study ON study_chapters(study_id, sort_order);
             INSERT INTO studies(id, title) VALUES ('s', 'Old study');",
        )
        .unwrap();
        old.execute(
            "INSERT INTO study_chapters VALUES ('c', 's', 'One', 'fen', ?1, 'note', 0)",
            [crate::move_tree::MoveTree::default().encode().unwrap()],
        )
        .unwrap();
        drop(old);
        // Opening twice upgrades once.
        for _ in 0..2 {
            let mut database = StudyDatabase::open(&root).unwrap();
            let study = database.load_study("s").unwrap();
            assert_eq!(study.chapters[0].chapter_notes, "note");
            let mut copy = study.clone();
            copy.id = "other".into();
            database.save_study(&copy).unwrap();
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn malformed_index_rows_are_rejected() {
        assert!(decode_index_row("too\tfew").is_err());
        assert!(unescape("broken%2").is_err());
    }

    #[test]
    fn clear_all_history_removes_games_and_tournaments() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        database
            .import_pgn(
                GameMetadata {
                    event: "Wipe Me".to_owned(),
                    white: "A".to_owned(),
                    black: "B".to_owned(),
                    result: "1-0".to_owned(),
                    ..GameMetadata::default()
                },
                "[Event \"Wipe Me\"]\n\n1. e4 1-0\n",
            )
            .unwrap();
        assert_eq!(database.len(), 1);
        database.clear_all_history().unwrap();
        assert_eq!(database.len(), 0);
        assert!(database.search(&GameQuery::default()).is_empty());
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn free_text_searches_primary_metadata() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        database
            .import_pgn(
                GameMetadata {
                    event: "Candidates Final".to_owned(),
                    site: "Madrid".to_owned(),
                    white: "Capablanca".to_owned(),
                    black: "Alekhine".to_owned(),
                    eco: "C42".to_owned(),
                    white_elo: Some(2725),
                    ..GameMetadata::default()
                },
                "1. e4 e5 *",
            )
            .unwrap();

        for needle in [
            "candidates",
            "madrid",
            "capablanca",
            "alekhine",
            "c42",
            "2725",
        ] {
            assert_eq!(
                database
                    .search(&GameQuery {
                        text: Some(needle.to_owned()),
                        ..GameQuery::default()
                    })
                    .len(),
                1,
                "needle={needle}"
            );
        }
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn move_notes_round_trip_and_clear() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        let fen = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";
        database.upsert_move_note(fen, "Fight for d5.").unwrap();
        assert_eq!(
            database.load_move_note(fen).unwrap().as_deref(),
            Some("Fight for d5.")
        );
        database.upsert_move_note(fen, "   ").unwrap();
        assert_eq!(database.load_move_note(fen).unwrap(), None);
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn recover_tournament_games_never_pulls_library_by_event_name() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        let pgn = "[Event \"Mujrim Tournament\"]\n[White \"Stockfish\"]\n[Black \"Stockfish\"]\n\n1. e4 e5 1-0\n";
        database.import_pgn_text(pgn).unwrap();
        let empty = crate::tournament_store::StoredTournament {
            id: "t-1".into(),
            name: "Mujrim Tournament".into(),
            format: crate::tournament::TournamentFormat::RoundRobin,
            created_at: 1,
            status: crate::tournament_store::EventStatus::InProgress,
            entrants: Vec::new(),
            results: Vec::new(),
            games: Vec::new(),
            setup: None,
        };
        assert!(database.recover_tournament_games(&empty).is_empty());
        let owned = crate::tournament_store::StoredTournament {
            games: vec![crate::tournament_store::StoredTournamentGame {
                game_index: 0,
                round: 1,
                white: "Alpha".into(),
                black: "Beta".into(),
                white_score: 1.0,
                initial_fen: crate::opening::START_FEN.into(),
                moves: vec!["e2e4".into()],
                termination: None,
            }],
            ..empty
        };
        assert_eq!(database.recover_tournament_games(&owned).len(), 1);
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn tournaments_with_the_same_event_name_stay_disjoint() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        let game_a = crate::tournament_store::StoredTournamentGame {
            game_index: 0,
            round: 1,
            white: "Alpha".into(),
            black: "Beta".into(),
            white_score: 1.0,
            initial_fen: crate::opening::START_FEN.into(),
            moves: vec!["e2e4".into()],
            termination: None,
        };
        let game_b = crate::tournament_store::StoredTournamentGame {
            game_index: 0,
            round: 1,
            white: "Stockfish".into(),
            black: "Stockfish".into(),
            white_score: 0.5,
            initial_fen: crate::opening::START_FEN.into(),
            moves: vec!["d2d4".into()],
            termination: None,
        };
        let first = crate::tournament_store::StoredTournament {
            id: "t-a".into(),
            name: "Mujrim Tournament".into(),
            format: crate::tournament::TournamentFormat::RoundRobin,
            created_at: 1,
            status: crate::tournament_store::EventStatus::Finished,
            entrants: Vec::new(),
            results: Vec::new(),
            games: vec![game_a],
            setup: None,
        };
        let second = crate::tournament_store::StoredTournament {
            id: "t-b".into(),
            name: "Mujrim Tournament".into(),
            format: crate::tournament::TournamentFormat::RoundRobin,
            created_at: 2,
            status: crate::tournament_store::EventStatus::Finished,
            entrants: Vec::new(),
            results: Vec::new(),
            games: vec![game_b],
            setup: None,
        };
        database.save_tournament(&first).unwrap();
        database.save_tournament(&second).unwrap();
        let loaded_a = database.load_tournament("t-a").unwrap().expect("a");
        let loaded_b = database.load_tournament("t-b").unwrap().expect("b");
        assert_eq!(
            database.recover_tournament_games(&loaded_a)[0].white,
            "Alpha"
        );
        assert_eq!(
            database.recover_tournament_games(&loaded_b)[0].white,
            "Stockfish"
        );
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_study_from_elsewhere_replaces_nothing() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        let mine = Study::new("Mine");
        database.add_study(mine.clone()).unwrap();
        database.add_study(mine.clone()).unwrap();
        assert_eq!(
            database.list_studies().unwrap(),
            std::slice::from_ref(&mine)
        );
        let theirs = Study {
            annotator: "Somebody".to_owned(),
            ..mine.clone()
        };
        for _ in 0..2 {
            database.add_study(theirs.clone()).unwrap();
            let titles = database.list_studies().unwrap();
            let mut titles: Vec<_> = titles.into_iter().map(|study| study.title).collect();
            titles.sort();
            assert_eq!(titles, ["Mine", "Mine 2"]);
        }
        assert_eq!(database.load_study(&mine.id).unwrap(), mine);
        // One that cannot be read does not take the others away.
        let broken = "UPDATE study_chapters SET tree_json = '{' WHERE study_id = ?1";
        database.sqlite.execute(broken, [&mine.id]).unwrap();
        assert_eq!(database.list_studies().unwrap().len(), 1);
        // And nothing takes its place.
        assert!(database.has_study(&mine.id).unwrap());
        let other = Study {
            id: mine.id.clone(),
            ..Study::new("Other")
        };
        database.add_study(other).unwrap();
        assert!(database.load_study(&mine.id).is_err());
        assert_eq!(database.list_studies().unwrap().len(), 2);
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }

    fn short_game(white: &str) -> String {
        format!("[Event \"X\"]\n[White \"{white}\"]\n\n1. e4 e5 1-0\n\n")
    }

    #[test]
    fn a_torn_index_keeps_the_library_open() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        database.import_pgn_text(&short_game("Ada")).unwrap();
        drop(database);

        // What a library looked like before SQLite: a game that only the list and a file have.
        let index = root.join(INDEX_FILE);
        let mut rows = fs::read(&index).unwrap();
        let old = GameMetadata {
            white: "Old".to_owned(),
            ..GameMetadata::default()
        };
        fs::write(root.join("games/01d.pgn"), short_game("Old")).unwrap();
        rows.extend_from_slice(b"one\tfield\n\n\xff\xfe\nbad%zz\n");
        rows.extend_from_slice(encode_index_row("01d", &old).as_bytes());
        // The power went in the middle of this row.
        rows.extend_from_slice(b"\nabcdef\tEvent");
        fs::write(&index, rows).unwrap();

        let mut database = StudyDatabase::open(&root).expect("it opens");
        assert_eq!(database.len(), 2);
        assert_eq!(database.load_game("01d").unwrap().metadata.white, "Old");
        let bo = database.import_pgn(
            GameMetadata {
                white: "Bo".to_owned(),
                ..GameMetadata::default()
            },
            &short_game("Bo"),
        );
        let rows = fs::read(&index).unwrap();
        let last = index_rows(&rows).last().unwrap();
        let (id, metadata) = decode_index_row(std::str::from_utf8(last).unwrap()).unwrap();
        assert_eq!((Ok(id), &*metadata.white), (bo, "Bo"));

        database.delete_game("01d").unwrap();
        drop(database);
        assert_eq!(StudyDatabase::open(&root).unwrap().len(), 2);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_import_takes_the_good_games_and_lets_others_save() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        let mut other = StudyDatabase::open(&root).unwrap();
        let mut text = (0..AT_ONCE + 20)
            .map(|number| short_game(&format!("P{number}")))
            .collect::<String>();
        text.push_str("[Event \"X\"]\n\n1. e4 Ke4 1-0\n\n");
        let report = database.import_pgn_text(&text).unwrap();
        assert_eq!(report.imported, AT_ONCE + 20);
        assert_eq!((report.discovered, report.refused.count), (AT_ONCE + 21, 1));
        assert!(report.refused.why.contains("Ke4"));
        other
            .upsert_move_note("8/8/8/8/8/8/8/8 w - - 0 1", "a note")
            .unwrap();
        let rows = fs::read(root.join(INDEX_FILE)).unwrap();
        assert_eq!(index_rows(&rows).count(), AT_ONCE + 20);
        drop((database, other));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn one_chapter_is_saved_without_the_others() {
        let root = temporary_database();
        let mut database = StudyDatabase::open(&root).unwrap();
        let chapter = |title: &str| Chapter::new(title, START_FEN, MoveTree::default());
        let mut study = Study::new("Mine");
        assert!(database.save_chapter(&study.id, &chapter("A")).is_err());
        study.chapters = ["A", "B", "C"].map(chapter).to_vec();
        database.save_study(&study).unwrap();

        study.chapters[1].tree.play_uci(&[], "e2e4").unwrap();
        study.chapters[1].eco = "B00".to_owned();
        database
            .save_chapter(&study.id, &study.chapters[1])
            .unwrap();
        study.chapters.push(chapter("D"));
        database
            .save_chapter(&study.id, &study.chapters[3])
            .unwrap();
        assert_eq!(database.load_study(&study.id).unwrap(), study);

        // Of two chapters with one id none may vanish.
        study.chapters[3].id = study.chapters[0].id.clone();
        assert!(database.save_study(&study).is_err());
        assert_eq!(database.load_study(&study.id).unwrap().chapters.len(), 4);
        drop(database);
        fs::remove_dir_all(&root).unwrap();
    }
}
