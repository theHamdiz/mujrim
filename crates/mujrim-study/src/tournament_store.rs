//! Durable tournament records backed by the study SQLite database.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, params};

use crate::tournament::{
    Entrant, Pairing, Standing, Termination, TournamentFormat, TournamentResult, schedule,
    standings,
};

/// Where an event stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventStatus {
    InProgress,
    Paused,
    Finished,
    Cancelled,
}

impl EventStatus {
    pub fn from_flags(paused: bool, running: bool, cancelled: bool, finished: bool) -> Self {
        match (cancelled, finished, paused, running) {
            (true, ..) => Self::Cancelled,
            (_, true, ..) => Self::Finished,
            (_, _, true, _) => Self::Paused,
            (_, _, _, true) => Self::InProgress,
            _ => Self::Finished,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "in-progress",
            Self::Paused => "paused",
            Self::Finished => "finished",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn is_resumable(self) -> bool {
        matches!(self, Self::Paused | Self::InProgress)
    }

    /// Early versions stored the status line itself, such as
    /// "Playing 1/4 · Round 1", so match on how the text starts.
    fn from_stored(text: &str) -> Self {
        let text = text.trim().to_ascii_lowercase();
        if text.starts_with("paused") {
            Self::Paused
        } else if ["in-progress", "playing", "starting"]
            .iter()
            .any(|start| text.starts_with(start))
        {
            Self::InProgress
        } else if text.contains("cancelled") {
            Self::Cancelled
        } else {
            Self::Finished
        }
    }
}

impl std::fmt::Display for EventStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredTournamentGame {
    pub game_index: usize,
    pub round: usize,
    pub white: String,
    pub black: String,
    pub white_score: f64,
    pub initial_fen: String,
    pub moves: Vec<String>,
    /// Unknown for games saved before the reason was recorded.
    pub termination: Option<Termination>,
}

impl StoredTournamentGame {
    /// A draw without a single move was a stopped game in earlier versions.
    pub fn is_scored(&self) -> bool {
        self.termination
            .as_ref()
            .map_or(self.white_score != 0.5 || !self.moves.is_empty(), |end| {
                end.is_scored()
            })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredTournament {
    pub id: String,
    pub name: String,
    pub format: TournamentFormat,
    pub created_at: i64,
    pub status: EventStatus,
    pub entrants: Vec<Entrant>,
    pub results: Vec<TournamentResult>,
    pub games: Vec<StoredTournamentGame>,
    /// The settings of the event as the program that ran it wrote them. Unknown for events saved
    /// before they were kept.
    pub setup: Option<String>,
}

impl StoredTournament {
    pub fn pairings(&self) -> Vec<Pairing> {
        schedule(self.entrants.len(), self.format)
    }

    pub fn standings(&self) -> Vec<Standing> {
        standings(&self.entrants, self.format, &self.results)
    }
}

pub fn ensure_schema(sqlite: &Connection) -> Result<(), String> {
    sqlite
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS tournaments (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                format TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at INTEGER NOT NULL DEFAULT (unixepoch()),
                setup TEXT
             );
             CREATE TABLE IF NOT EXISTS tournament_entrants (
                tournament_id TEXT NOT NULL,
                ord INTEGER NOT NULL,
                entrant_id TEXT NOT NULL,
                name TEXT NOT NULL,
                seed_elo REAL,
                PRIMARY KEY (tournament_id, ord),
                FOREIGN KEY (tournament_id) REFERENCES tournaments(id) ON DELETE CASCADE
             );
             CREATE TABLE IF NOT EXISTS tournament_results (
                tournament_id TEXT NOT NULL,
                round INTEGER NOT NULL,
                white INTEGER NOT NULL,
                black INTEGER NOT NULL,
                white_score REAL NOT NULL,
                ord INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (tournament_id, round, white, black, ord),
                FOREIGN KEY (tournament_id) REFERENCES tournaments(id) ON DELETE CASCADE
             );
             CREATE TABLE IF NOT EXISTS tournament_games (
                tournament_id TEXT NOT NULL,
                game_index INTEGER NOT NULL,
                round INTEGER NOT NULL,
                white TEXT NOT NULL,
                black TEXT NOT NULL,
                white_score REAL NOT NULL,
                initial_fen TEXT NOT NULL,
                moves TEXT NOT NULL,
                termination TEXT,
                termination_detail TEXT,
                PRIMARY KEY (tournament_id, game_index),
                FOREIGN KEY (tournament_id) REFERENCES tournaments(id) ON DELETE CASCADE
             );",
        )
        .map_err(|error| format!("failed to initialize tournament schema: {error}"))?;
    migrate(sqlite).map_err(|error| format!("failed to update tournament schema: {error}"))
}

fn has_column(sqlite: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    sqlite.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)",
        params![table, column],
        |row| row.get(0),
    )
}

/// Bring tables written by earlier versions up to date without losing rows.
fn migrate(sqlite: &Connection) -> rusqlite::Result<()> {
    let transaction = sqlite.unchecked_transaction()?;
    if !has_column(&transaction, "tournament_games", "termination")? {
        transaction.execute_batch(
            "ALTER TABLE tournament_games ADD COLUMN termination TEXT;
             ALTER TABLE tournament_games ADD COLUMN termination_detail TEXT;",
        )?;
    }
    if !has_column(&transaction, "tournaments", "setup")? {
        transaction.execute_batch("ALTER TABLE tournaments ADD COLUMN setup TEXT;")?;
    }
    // The old key allowed one result per pairing and colour, so an event with
    // more than two games per encounter could not be saved.
    if !has_column(&transaction, "tournament_results", "ord")? {
        transaction.execute_batch(
            "ALTER TABLE tournament_results RENAME TO tournament_results_old;
             CREATE TABLE tournament_results (
                tournament_id TEXT NOT NULL,
                round INTEGER NOT NULL,
                white INTEGER NOT NULL,
                black INTEGER NOT NULL,
                white_score REAL NOT NULL,
                ord INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (tournament_id, round, white, black, ord),
                FOREIGN KEY (tournament_id) REFERENCES tournaments(id) ON DELETE CASCADE
             );
             INSERT INTO tournament_results(tournament_id,round,white,black,white_score)
                SELECT tournament_id,round,white,black,white_score FROM tournament_results_old;
             DROP TABLE tournament_results_old;",
        )?;
    }
    transaction.commit()
}

pub fn save_tournament(sqlite: &Connection, tournament: &StoredTournament) -> Result<(), String> {
    let transaction = sqlite
        .unchecked_transaction()
        .map_err(|error| format!("failed to save tournament: {error}"))?;
    write_tournament(&transaction, tournament)?;
    transaction
        .commit()
        .map_err(|error| format!("failed to save tournament: {error}"))
}

/// Writes what is not stored like this yet. While an event runs this is one game and its result.
fn write_tournament(sqlite: &Connection, tournament: &StoredTournament) -> Result<(), String> {
    sqlite
        .execute(
            "INSERT INTO tournaments(id,name,format,status,created_at,setup)
             VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT(id) DO UPDATE SET
                name=excluded.name,
                format=excluded.format,
                status=excluded.status,
                setup=COALESCE(excluded.setup, setup)",
            params![
                tournament.id,
                tournament.name,
                format_key(tournament.format),
                tournament.status.as_str(),
                tournament.created_at,
                tournament.setup,
            ],
        )
        .map_err(|error| format!("failed to save tournament: {error}"))?;
    write_entrants(sqlite, &tournament.id, &tournament.entrants)?;
    write_results(sqlite, &tournament.id, &tournament.results)?;
    write_games(sqlite, &tournament.id, &tournament.games)
}

fn write_entrants(sqlite: &Connection, id: &str, entrants: &[Entrant]) -> Result<(), String> {
    if load_entrants(sqlite, id)? == entrants {
        return Ok(());
    }
    sqlite
        .execute(
            "DELETE FROM tournament_entrants WHERE tournament_id=?1",
            params![id],
        )
        .map_err(|error| format!("failed to clear tournament entrants: {error}"))?;
    for (ord, entrant) in entrants.iter().enumerate() {
        sqlite
            .execute(
                "INSERT INTO tournament_entrants(tournament_id,ord,entrant_id,name,seed_elo)
                 VALUES (?1,?2,?3,?4,?5)",
                params![id, ord as i64, entrant.id, entrant.name, entrant.seed_elo],
            )
            .map_err(|error| format!("failed to save tournament entrant: {error}"))?;
    }
    Ok(())
}

/// The scores of each pairing in the order of its games, as `ord` numbers them.
type Scores = BTreeMap<(usize, usize, usize), Vec<f64>>;

fn scores_by_pairing(results: &[TournamentResult]) -> Scores {
    let mut scores = Scores::new();
    for TournamentResult {
        pairing,
        white_score,
    } in results
    {
        scores
            .entry((pairing.round, pairing.white, pairing.black))
            .or_default()
            .push(*white_score);
    }
    scores
}

fn write_results(
    sqlite: &Connection,
    id: &str,
    results: &[TournamentResult],
) -> Result<(), String> {
    let failed = |error| format!("failed to save tournament results: {error}");
    let stored = scores_by_pairing(&load_results(sqlite, id)?);
    let wanted = scores_by_pairing(results);
    let mut forget = sqlite
        .prepare(
            "DELETE FROM tournament_results
             WHERE tournament_id=?1 AND round=?2 AND white=?3 AND black=?4",
        )
        .map_err(failed)?;
    // A pairing that is stored already has games before this one, whatever their numbers are.
    let mut add = sqlite
        .prepare(
            "INSERT INTO tournament_results(tournament_id,round,white,black,white_score,ord)
             VALUES (?1,?2,?3,?4,?5,COALESCE(
                (SELECT MAX(ord) + 1 FROM tournament_results
                 WHERE tournament_id=?1 AND round=?2 AND white=?3 AND black=?4), 0))",
        )
        .map_err(failed)?;
    let goes_on = |pairing, scores: &Vec<f64>| {
        let wanted: Option<&Vec<f64>> = wanted.get(pairing);
        wanted.is_some_and(|wanted| wanted.starts_with(scores))
    };
    for (pairing, _) in stored
        .iter()
        .filter(|(pairing, old)| !goes_on(pairing, old))
    {
        let (round, white, black) = *pairing;
        forget
            .execute(params![id, round as i64, white as i64, black as i64])
            .map_err(failed)?;
    }
    for (pairing, scores) in &wanted {
        let (round, white, black) = *pairing;
        let kept = stored
            .get(pairing)
            .filter(|old| goes_on(pairing, old))
            .map_or(0, Vec::len);
        for score in &scores[kept..] {
            add.execute(params![id, round as i64, white as i64, black as i64, score])
                .map_err(failed)?;
        }
    }
    Ok(())
}

fn write_games(
    sqlite: &Connection,
    id: &str,
    games: &[StoredTournamentGame],
) -> Result<(), String> {
    let failed = |error| format!("failed to save tournament games: {error}");
    let stored = load_games(sqlite, id)?;
    let stored = stored
        .iter()
        .map(|game| (game.game_index, game))
        .collect::<BTreeMap<_, _>>();
    let wanted = games.iter().map(|game| game.game_index);
    let wanted = wanted.collect::<BTreeSet<_>>();
    for index in stored.keys().filter(|index| !wanted.contains(index)) {
        sqlite
            .execute(
                "DELETE FROM tournament_games WHERE tournament_id=?1 AND game_index=?2",
                params![id, *index as i64],
            )
            .map_err(failed)?;
    }
    let mut write = sqlite
        .prepare(
            "INSERT OR REPLACE INTO tournament_games(
                tournament_id,game_index,round,white,black,white_score,initial_fen,moves,
                termination,termination_detail
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        )
        .map_err(failed)?;
    let is_new = |game: &&StoredTournamentGame| stored.get(&game.game_index) != Some(game);
    for game in games.iter().filter(is_new) {
        write
            .execute(params![
                id,
                game.game_index as i64,
                game.round as i64,
                game.white,
                game.black,
                game.white_score,
                game.initial_fen,
                game.moves.join(" "),
                game.termination.as_ref().map(Termination::key),
                game.termination.as_ref().and_then(Termination::detail),
            ])
            .map_err(failed)?;
    }
    Ok(())
}

pub fn delete_tournament(sqlite: &Connection, id: &str) -> Result<(), String> {
    sqlite
        .execute(
            "DELETE FROM tournament_games WHERE tournament_id=?1",
            params![id],
        )
        .map_err(|error| format!("failed to delete tournament games: {error}"))?;
    sqlite
        .execute(
            "DELETE FROM tournament_results WHERE tournament_id=?1",
            params![id],
        )
        .map_err(|error| format!("failed to delete tournament results: {error}"))?;
    sqlite
        .execute(
            "DELETE FROM tournament_entrants WHERE tournament_id=?1",
            params![id],
        )
        .map_err(|error| format!("failed to delete tournament entrants: {error}"))?;
    sqlite
        .execute("DELETE FROM tournaments WHERE id=?1", params![id])
        .map_err(|error| format!("failed to delete tournament: {error}"))?;
    Ok(())
}

pub fn list_tournaments(sqlite: &Connection) -> Result<Vec<StoredTournament>, String> {
    let mut statement = sqlite
        .prepare("SELECT id FROM tournaments ORDER BY created_at DESC")
        .map_err(|error| format!("failed to query tournaments: {error}"))?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| format!("failed to read tournaments: {error}"))?;
    let mut tournaments = Vec::new();
    for row in rows {
        let id = row.map_err(|error| format!("invalid tournament row: {error}"))?;
        match load_tournament(sqlite, &id) {
            Ok(Some(tournament)) => tournaments.push(tournament),
            Ok(None) | Err(_) => continue,
        }
    }
    Ok(tournaments)
}

pub fn load_tournament(sqlite: &Connection, id: &str) -> Result<Option<StoredTournament>, String> {
    let meta = sqlite
        .query_row(
            "SELECT id,name,format,status,created_at,setup FROM tournaments WHERE id=?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            },
        )
        .optional()
        .map_err(|error| format!("failed to load tournament: {error}"))?;
    let Some((id, name, format, status, created_at, setup)) = meta else {
        return Ok(None);
    };
    Ok(Some(StoredTournament {
        name,
        format: parse_format(&format)?,
        created_at,
        status: EventStatus::from_stored(&status),
        entrants: load_entrants(sqlite, &id)?,
        results: load_results(sqlite, &id)?,
        games: load_games(sqlite, &id)?,
        setup,
        id,
    }))
}

fn load_entrants(sqlite: &Connection, id: &str) -> Result<Vec<Entrant>, String> {
    let mut entrant_stmt = sqlite
        .prepare(
            "SELECT entrant_id,name,seed_elo FROM tournament_entrants
             WHERE tournament_id=?1 ORDER BY ord",
        )
        .map_err(|error| format!("failed to query entrants: {error}"))?;
    entrant_stmt
        .query_map(params![id], |row| {
            Ok(Entrant {
                id: row.get(0)?,
                name: row.get(1)?,
                seed_elo: row.get(2)?,
            })
        })
        .map_err(|error| format!("failed to read entrants: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("invalid entrant row: {error}"))
}

fn load_results(sqlite: &Connection, id: &str) -> Result<Vec<TournamentResult>, String> {
    let mut result_stmt = sqlite
        .prepare(
            "SELECT round,white,black,white_score FROM tournament_results
             WHERE tournament_id=?1 ORDER BY round, white, black, ord",
        )
        .map_err(|error| format!("failed to query results: {error}"))?;
    result_stmt
        .query_map(params![id], |row| {
            Ok(TournamentResult {
                pairing: Pairing {
                    round: row.get::<_, i64>(0)? as usize,
                    white: row.get::<_, i64>(1)? as usize,
                    black: row.get::<_, i64>(2)? as usize,
                },
                white_score: row.get(3)?,
            })
        })
        .map_err(|error| format!("failed to read results: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("invalid result row: {error}"))
}

fn load_games(sqlite: &Connection, id: &str) -> Result<Vec<StoredTournamentGame>, String> {
    let mut game_stmt = sqlite
        .prepare(
            "SELECT game_index,round,white,black,white_score,initial_fen,moves,
                    termination,termination_detail
             FROM tournament_games WHERE tournament_id=?1 ORDER BY game_index",
        )
        .map_err(|error| format!("failed to query tournament games: {error}"))?;
    game_stmt
        .query_map(params![id], |row| {
            let moves: String = row.get(6)?;
            let termination: Option<String> = row.get(7)?;
            let detail: Option<String> = row.get(8)?;
            Ok(StoredTournamentGame {
                game_index: row.get::<_, i64>(0)? as usize,
                round: row.get::<_, i64>(1)? as usize,
                white: row.get(2)?,
                black: row.get(3)?,
                white_score: row.get(4)?,
                initial_fen: row.get(5)?,
                moves: if moves.is_empty() {
                    Vec::new()
                } else {
                    moves.split_whitespace().map(str::to_owned).collect()
                },
                termination: termination
                    .and_then(|key| Termination::from_key(&key, detail.as_deref())),
            })
        })
        .map_err(|error| format!("failed to read tournament games: {error}"))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("invalid tournament game row: {error}"))
}

fn format_key(format: TournamentFormat) -> &'static str {
    match format {
        TournamentFormat::RoundRobin => "round_robin",
        TournamentFormat::DoubleRoundRobin => "double_round_robin",
        TournamentFormat::Swiss => "swiss",
        TournamentFormat::Knockout => "knockout",
    }
}

fn parse_format(value: &str) -> Result<TournamentFormat, String> {
    match value {
        "round_robin" => Ok(TournamentFormat::RoundRobin),
        "double_round_robin" => Ok(TournamentFormat::DoubleRoundRobin),
        "swiss" => Ok(TournamentFormat::Swiss),
        "knockout" => Ok(TournamentFormat::Knockout),
        other => Err(format!("unknown tournament format '{other}'")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::StudyDatabase;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_root() -> std::path::PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "mujrim-tournament-store-{}-{unique}",
            std::process::id()
        ))
    }

    #[test]
    fn tournament_round_trip_persists_standings_inputs() {
        let root = temporary_root();
        let mut database = StudyDatabase::open(&root).unwrap();
        let tournament = StoredTournament {
            id: "t1".to_owned(),
            name: "Quick RR".to_owned(),
            format: TournamentFormat::RoundRobin,
            created_at: 1,
            status: EventStatus::Finished,
            entrants: vec![
                Entrant {
                    id: "a".into(),
                    name: "Alpha".into(),
                    seed_elo: Some(2400.0),
                },
                Entrant {
                    id: "b".into(),
                    name: "Beta".into(),
                    seed_elo: Some(2300.0),
                },
            ],
            results: vec![TournamentResult {
                pairing: Pairing {
                    round: 1,
                    white: 0,
                    black: 1,
                },
                white_score: 1.0,
            }],
            games: vec![StoredTournamentGame {
                game_index: 0,
                round: 1,
                white: "Alpha".into(),
                black: "Beta".into(),
                white_score: 1.0,
                initial_fen: crate::opening::START_FEN.into(),
                moves: vec!["e2e4".into(), "e7e5".into()],
                termination: Some(Termination::Forfeit("lost on time".into())),
            }],
            setup: None,
        };
        database.save_tournament(&tournament).unwrap();
        let loaded = database.load_tournament("t1").unwrap().unwrap();
        assert_eq!(loaded.entrants.len(), 2);
        assert_eq!(loaded.results.len(), 1);
        assert_eq!(loaded.games.len(), 1);
        assert_eq!(loaded, tournament);
        assert_eq!(loaded.standings()[0].points, 1.0);
        assert_eq!(database.list_tournaments().unwrap().len(), 1);
        database.delete_tournament("t1").unwrap();
        assert!(database.list_tournaments().unwrap().is_empty());
        drop(database);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn status_text_from_earlier_versions_is_understood() {
        for (text, status) in [
            ("paused", EventStatus::Paused),
            ("Paused — clocks frozen", EventStatus::Paused),
            ("in-progress", EventStatus::InProgress),
            ("Playing 1/4 · Round 1", EventStatus::InProgress),
            ("finished", EventStatus::Finished),
            (
                "Round Robin finished without completed games.",
                EventStatus::Finished,
            ),
            ("cancelled", EventStatus::Cancelled),
        ] {
            assert_eq!(EventStatus::from_stored(text), status, "{text}");
        }
        for status in [
            EventStatus::InProgress,
            EventStatus::Paused,
            EventStatus::Finished,
            EventStatus::Cancelled,
        ] {
            assert_eq!(EventStatus::from_stored(status.as_str()), status);
        }
        assert_eq!(
            EventStatus::from_flags(true, true, false, false),
            EventStatus::Paused
        );
    }

    #[test]
    fn a_database_from_an_earlier_version_keeps_its_events() {
        let root = temporary_root();
        std::fs::create_dir_all(&root).unwrap();
        let old = Connection::open(root.join("mujrim.sqlite3")).unwrap();
        old.execute_batch(
            "CREATE TABLE tournaments (id TEXT PRIMARY KEY, name TEXT NOT NULL,
                format TEXT NOT NULL, status TEXT NOT NULL,
                created_at INTEGER NOT NULL DEFAULT (unixepoch()));
             CREATE TABLE tournament_entrants (tournament_id TEXT NOT NULL,
                ord INTEGER NOT NULL, entrant_id TEXT NOT NULL, name TEXT NOT NULL,
                seed_elo REAL, PRIMARY KEY (tournament_id, ord));
             CREATE TABLE tournament_results (tournament_id TEXT NOT NULL,
                round INTEGER NOT NULL, white INTEGER NOT NULL, black INTEGER NOT NULL,
                white_score REAL NOT NULL, PRIMARY KEY (tournament_id, round, white, black));
             CREATE TABLE tournament_games (tournament_id TEXT NOT NULL,
                game_index INTEGER NOT NULL, round INTEGER NOT NULL, white TEXT NOT NULL,
                black TEXT NOT NULL, white_score REAL NOT NULL, initial_fen TEXT NOT NULL,
                moves TEXT NOT NULL, PRIMARY KEY (tournament_id, game_index));
             INSERT INTO tournaments VALUES ('old','Old','round_robin','Paused — clocks',5);
             INSERT INTO tournament_entrants VALUES ('old',0,'a','Alpha',NULL),
                ('old',1,'b','Beta',NULL);
             INSERT INTO tournament_results VALUES ('old',1,0,1,1.0);
             INSERT INTO tournament_games VALUES ('old',0,1,'Alpha','Beta',1.0,'fen','e2e4'),
                ('old',1,1,'Beta','Alpha',0.5,'fen','');",
        )
        .unwrap();
        drop(old);

        let mut database = StudyDatabase::open(&root).unwrap();
        let mut event = database.load_tournament("old").unwrap().unwrap();
        assert_eq!(event.status, EventStatus::Paused);
        assert_eq!(event.results.len(), 1);
        assert!(event.games[0].is_scored());
        assert!(!event.games[1].is_scored());

        // Two games with the same colours in one round used to be refused.
        event.results.push(event.results[0]);
        database.save_tournament(&event).unwrap();
        drop(database);
        let database = StudyDatabase::open(&root).unwrap();
        assert_eq!(database.load_tournament("old").unwrap().unwrap(), event);
        drop(database);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn list_tournaments_skips_corrupt_rows() {
        let root = temporary_root();
        let mut database = StudyDatabase::open(&root).unwrap();
        let tournament = StoredTournament {
            id: "good".to_owned(),
            name: "Keep Me".to_owned(),
            format: TournamentFormat::RoundRobin,
            created_at: 2,
            status: EventStatus::Paused,
            entrants: vec![
                Entrant {
                    id: "a".into(),
                    name: "Alpha".into(),
                    seed_elo: None,
                },
                Entrant {
                    id: "b".into(),
                    name: "Beta".into(),
                    seed_elo: None,
                },
            ],
            results: Vec::new(),
            games: Vec::new(),
            setup: None,
        };
        database.save_tournament(&tournament).unwrap();
        rusqlite::Connection::open(root.join("mujrim.sqlite3"))
            .unwrap()
            .execute(
                "INSERT INTO tournaments(id,name,format,status,created_at)
                 VALUES ('bad','Broken','not_a_format','finished',1)",
                [],
            )
            .unwrap();
        let listed = database.list_tournaments().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "good");
        drop(database);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_settings_of_an_event_stay_with_it() {
        let sqlite = Connection::open_in_memory().unwrap();
        // The table of an earlier version, with an event in it.
        sqlite
            .execute_batch(
                "CREATE TABLE tournaments (id TEXT PRIMARY KEY, name TEXT NOT NULL,
                    format TEXT NOT NULL, status TEXT NOT NULL,
                    created_at INTEGER NOT NULL DEFAULT (unixepoch()));
                 INSERT INTO tournaments VALUES ('t-1','Old','swiss','paused',1);",
            )
            .unwrap();
        ensure_schema(&sqlite).unwrap();
        let mut event = load_tournament(&sqlite, "t-1").unwrap().unwrap();
        assert_eq!((event.name.as_str(), &event.setup), ("Old", &None));
        event.setup = Some("swiss_rounds = 5".to_owned());
        save_tournament(&sqlite, &event).unwrap();
        // Someone who does not know the settings does not lose them.
        event.setup = None;
        save_tournament(&sqlite, &event).unwrap();
        let kept = load_tournament(&sqlite, "t-1").unwrap().unwrap();
        assert_eq!(kept.setup.as_deref(), Some("swiss_rounds = 5"));
    }

    #[test]
    fn only_what_is_new_is_written() {
        let sqlite = Connection::open_in_memory().unwrap();
        ensure_schema(&sqlite).unwrap();
        let game = |index: usize| StoredTournamentGame {
            game_index: index,
            round: 1,
            white: "Alpha".into(),
            black: "Beta".into(),
            white_score: 1.0,
            initial_fen: crate::opening::START_FEN.into(),
            moves: vec!["e2e4".into(), "e7e5".into()],
            termination: Some(Termination::Checkmate),
        };
        let result = |white, black, white_score| TournamentResult {
            pairing: Pairing {
                round: 1,
                white,
                black,
            },
            white_score,
        };
        let mut event = StoredTournament {
            id: "t".to_owned(),
            name: "Long".to_owned(),
            format: TournamentFormat::RoundRobin,
            created_at: 1,
            status: EventStatus::InProgress,
            entrants: ["Alpha", "Beta"]
                .map(|name| Entrant {
                    id: name.into(),
                    name: name.into(),
                    seed_elo: None,
                })
                .to_vec(),
            results: vec![result(1, 0, 0.5), result(1, 0, 1.0)],
            games: (0..50).map(game).collect(),
            setup: None,
        };
        let save = |event: &StoredTournament| {
            let changes = || -> i64 {
                let count = "SELECT total_changes()";
                sqlite.query_row(count, [], |row| row.get(0)).unwrap()
            };
            let before = changes();
            save_tournament(&sqlite, event).unwrap();
            let mut stored = load_tournament(&sqlite, "t").unwrap().unwrap();
            let mut wanted = event.clone();
            for results in [&mut stored.results, &mut wanted.results] {
                results
                    .sort_by_key(|one| (one.pairing.round, one.pairing.white, one.pairing.black));
            }
            assert_eq!(stored, wanted);
            changes() - before
        };
        assert_eq!(save(&event), 1 + 2 + 2 + 50);
        // The results keep the order of the plan, so the new one can come first.
        event.games.push(game(50));
        event.results.insert(0, result(0, 1, 1.0));
        assert_eq!(save(&event), 3, "the event, the game and its result");
        event.results.push(result(1, 0, 0.0));
        assert_eq!(save(&event), 2);
        assert_eq!(save(&event), 1);

        // An event that is repaired.
        event.games.truncate(10);
        event.games[3].white_score = 0.0;
        event.results[1].white_score = 0.0;
        event.entrants[0].name = "Gamma".into();
        save(&event);
        event.results.clear();
        event.games.clear();
        save(&event);
    }
}
