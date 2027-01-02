//! The saved games: finding, reading, importing, exporting and deleting them.

use std::path::PathBuf;

use mujrim_study::database::{GameMetadata, GameQuery, GameSummary, StudyDatabase};
use mujrim_study::game_export::{self, GameExportFormat, GameRecord};
use mujrim_study::lichess_study;
use mujrim_study::pgn::Refused;
use serde_json::{Value, json};

use super::input::{choice, input, tool};
use super::position::Line;
use super::{Tool, may_write, open_library, text_of, unconfirmed, write_file};
use crate::app_core::import::{self, Imported, Wanted};
use crate::app_core::logic;
use crate::app_core::review::GameReview;

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.library.list",
        List,
        list,
        "List the saved games, the newest first.",
    ),
    tool!(
        "app.library.search",
        Search,
        search,
        "Find saved games by text, player, event, opening code or rating.",
    ),
    tool!(
        "app.library.read",
        Read,
        read,
        "Return a saved game with its moves and its PGN.",
    ),
    tool!(
        "app.library.import",
        Import,
        import_games,
        "Bring games from a file or a PGN text into the library. Files with Lichess studies \
         become studies.",
    ),
    tool!(
        "app.library.export",
        Export,
        export,
        "Write saved games to a file, or return them as text when no path is given.",
    ),
    tool!(
        "app.library.delete",
        Delete,
        delete,
        "Delete saved games. Without \"confirm\": true it only returns what would be deleted.",
    ),
];

choice!(ExportFormat {
    Pgn = "pgn",
    Epd = "epd",
    Uci = "uci",
    Json = "json",
    Plain = "plain",
    Binpack = "binpack",
});

impl ExportFormat {
    pub const fn kind(self) -> GameExportFormat {
        match self {
            Self::Pgn => GameExportFormat::Pgn,
            Self::Epd => GameExportFormat::Epd,
            Self::Uci => GameExportFormat::Uci,
            Self::Json => GameExportFormat::Json,
            Self::Plain => GameExportFormat::Plain,
            Self::Binpack => GameExportFormat::Binpack,
        }
    }
}

input!(List {
    /// Most games to return. Default: 50.
    limit: Option<usize>,
    /// Games to leave out at the beginning.
    offset: Option<usize>,
});

input!(Search {
    /// Text in the players, the event, the site, the opening code or the ratings.
    text: Option<String>,
    /// Part of the name of a player.
    player: Option<String>,
    /// Part of the name of the event.
    event: Option<String>,
    /// Beginning of the opening code, such as "B9".
    eco: Option<String>,
    /// Lowest rating of one of the players.
    min_elo: Option<u32>,
    /// Highest rating of one of the players.
    max_elo: Option<u32>,
    /// Most games to return. Default: 50.
    limit: Option<usize>,
    /// Games to leave out at the beginning.
    offset: Option<usize>,
});

input!(Read {
    /// Id of the game, as in the list.
    id: String,
});

input!(Import {
    /// File with games: PGN, EPD, JSON or another format the app writes.
    path: Option<PathBuf>,
    /// The games as text, in place of a file.
    text: Option<String>,
    /// Replace studies that are in the library with other content.
    confirm: Option<bool>,
});

input!(Export {
    /// Ids of the games.
    ids: Vec<String>,
    /// The file to write.
    path: Option<PathBuf>,
    /// Format of the file. Default: by the ending of its name, else PGN.
    format: Option<ExportFormat>,
    /// Replace the file if it exists.
    confirm: Option<bool>,
});

input!(Delete {
    /// Ids of the games.
    ids: Vec<String>,
    /// Has to be true for anything to be deleted.
    confirm: Option<bool>,
});

const PAGE: usize = 50;

fn summary(game: &GameSummary) -> Value {
    let about = &game.metadata;
    json!({
        "id": game.id,
        "white": about.white,
        "black": about.black,
        "result": about.result,
        "date": about.date,
        "event": about.event,
        "site": about.site,
        "round": about.round,
        "eco": about.eco,
        "opening": about.opening,
        "white_elo": about.white_elo,
        "black_elo": about.black_elo,
    })
}

fn page(query: &GameQuery, limit: Option<usize>, offset: Option<usize>) -> Result<Value, String> {
    let mut games = open_library()?.search(query);
    logic::newest_first(&mut games);
    let shown = games
        .iter()
        .skip(offset.unwrap_or(0))
        .take(limit.unwrap_or(PAGE))
        .map(summary)
        .collect::<Vec<_>>();
    Ok(json!({ "total": games.len(), "games": shown }))
}

fn list(input: List) -> Result<Value, String> {
    page(&GameQuery::default(), input.limit, input.offset)
}

fn search(input: Search) -> Result<Value, String> {
    let query = GameQuery {
        text: input.text,
        player: input.player,
        event: input.event,
        eco_prefix: input.eco,
        min_elo: input.min_elo,
        max_elo: input.max_elo,
    };
    page(&query, input.limit, input.offset)
}

pub fn pgn_of(games: &[GameRecord]) -> Result<String, String> {
    let bytes = game_export::encode_games(games, GameExportFormat::Pgn)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn read(input: Read) -> Result<Value, String> {
    let library = open_library()?;
    let pgn = library.load_pgn(&input.id)?;
    let game = library.load_game(&input.id)?;
    let line = Line::new(Some(game.initial_fen), &game.moves)?;
    let mut answer = summary(&GameSummary {
        id: input.id,
        metadata: game.metadata,
    });
    answer["fen"] = line.fen.as_str().into();
    answer["moves"] = json!(line.moves);
    answer["san"] = json!(line.san);
    answer["opening"] = line.opening();
    answer["reviewed"] = GameReview::load(&line.fen, &line.moves)
        .is_some_and(|review| review.done(line.moves.len()) == line.moves.len())
        .into();
    answer["pgn"] = pgn.into();
    Ok(answer)
}

/// The moves of a saved game, of a PGN text or of the input itself.
pub fn game_line(
    game: Option<String>,
    pgn: Option<String>,
    fen: Option<String>,
    moves: Option<Vec<String>>,
) -> Result<Line, String> {
    named_game(game, pgn, fen, moves).map(|(line, _)| line)
}

/// The same with the names and the result, which a saved game and a PGN have.
pub fn named_game(
    game: Option<String>,
    pgn: Option<String>,
    fen: Option<String>,
    moves: Option<Vec<String>>,
) -> Result<(Line, Option<GameMetadata>), String> {
    let found = match (game, pgn, moves) {
        (Some(id), None, None) if fen.is_none() => open_library()?.load_game(&id)?,
        (None, Some(text), None) if fen.is_none() => {
            let mut games = mujrim_study::pgn::parse_games(&text)?;
            match games.pop() {
                Some(game) if games.is_empty() => game,
                _ => return Err(format!("the PGN holds {} games, give one", games.len() + 1)),
            }
        }
        (None, None, Some(moves)) => return Ok((Line::new(fen, &moves)?, None)),
        _ => {
            return Err(
                "give the game in one way: game, pgn, or moves with an optional fen".to_owned(),
            );
        }
    };
    let line = Line::new(Some(found.initial_fen), &found.moves)?;
    Ok((line, Some(found.metadata)))
}

fn imported_json(imported: Imported) -> Value {
    match imported {
        Imported::Studies {
            studies,
            chapters,
            refused,
        } => with_refused(
            json!({ "studies": studies, "chapters": chapters }),
            &refused,
        ),
        Imported::Games {
            report, refused, ..
        } => {
            let report = report.unwrap_or_default();
            let told = json!({
                "games_found": report.imported + report.duplicates + refused.count,
                "games_imported": report.imported,
                "games_known_already": report.duplicates,
            });
            with_refused(told, &refused)
        }
    }
}

/// Names what of a file could not be read, when there is such a thing.
fn with_refused(mut told: Value, refused: &Refused) -> Value {
    if refused.count > 0 {
        told["refused"] = json!(refused.count);
        told["first_refused_because"] = json!(refused.why);
    }
    told
}

/// Reads a file or a text into the library. A study takes the place of the one with its id, which
/// needs to be confirmed when something in that one would be lost.
pub fn bring_in(
    path: Option<PathBuf>,
    text: Option<String>,
    wanted: Wanted,
    confirmed: bool,
) -> Result<Value, String> {
    let (text, source) = match (path, text) {
        (Some(path), None) => {
            let bytes = std::fs::read(&path)
                .map_err(|error| format!("{} could not be read: {error}", path.display()))?;
            (String::from_utf8_lossy(&bytes).into_owned(), text_of(&path))
        }
        (None, Some(text)) => (text, "command line".to_owned()),
        _ => return Err("give either path or text".to_owned()),
    };
    let mut library = open_library()?;
    if !confirmed && (wanted == Wanted::Study || lichess_study::looks_like_lichess_study(&text)) {
        let replaced = lichess_study::parse_studies(&text)?
            .0
            .iter()
            .filter_map(|new| {
                let old = library.load_study(&new.id).ok()?;
                (old.chapters != new.chapters).then(|| json!({ "id": old.id, "title": old.title }))
            })
            .collect::<Vec<_>>();
        if !replaced.is_empty() {
            return Ok(unconfirmed("would_replace", &json!(replaced)));
        }
    }
    import::read_text_into(Some(&mut library), &text, &source, wanted).map(imported_json)
}

fn import_games(input: Import) -> Result<Value, String> {
    bring_in(
        input.path,
        input.text,
        Wanted::Any,
        input.confirm.unwrap_or(false),
    )
}

/// Writes games to a file, or returns them as text.
pub fn export_games(
    games: &[GameRecord],
    path: Option<PathBuf>,
    format: Option<ExportFormat>,
    confirmed: bool,
) -> Result<Value, String> {
    if games.is_empty() {
        return Err("No games to export.".to_owned());
    }
    let format = match (format, &path) {
        (Some(format), _) => format.kind(),
        (None, Some(path)) => GameExportFormat::from_path(path),
        (None, None) => GameExportFormat::Pgn,
    };
    if let Some(path) = &path {
        may_write(path, confirmed)?;
    }
    let bytes = game_export::encode_games(games, format)?;
    let mut answer = match path {
        Some(path) => write_file(&path, &bytes, confirmed)?,
        None => match String::from_utf8(bytes) {
            Ok(text) => json!({ "text": text }),
            Err(_) => return Err(format!("{} is not text, give a path", format.label())),
        },
    };
    answer["games"] = games.len().into();
    answer["format"] = format.label().into();
    Ok(answer)
}

fn export(input: Export) -> Result<Value, String> {
    let library = open_library()?;
    let games = input
        .ids
        .iter()
        .map(|id| library.load_game(id).map(GameRecord::from_parsed))
        .collect::<Result<Vec<_>, _>>()?;
    export_games(
        &games,
        input.path,
        input.format,
        input.confirm.unwrap_or(false),
    )
}

fn about(library: &StudyDatabase, ids: &[String]) -> Result<Vec<Value>, String> {
    ids.iter()
        .map(|id| {
            let game = library.load_game(id)?;
            Ok(summary(&GameSummary {
                id: id.clone(),
                metadata: game.metadata,
            }))
        })
        .collect()
}

fn delete(input: Delete) -> Result<Value, String> {
    let mut library = open_library()?;
    // Every id is looked up first, so that a wrong one deletes nothing.
    let games = about(&library, &input.ids)?;
    if input.confirm != Some(true) {
        return Ok(unconfirmed("would_delete", &json!(games)));
    }
    for id in &input.ids {
        library.delete_game(id)?;
    }
    Ok(json!({ "done": true, "deleted": games, "library": text_of(&logic::study_database_path()) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};

    const GAMES: &str = "[Event \"Old\"]\n[White \"Ada\"]\n[Black \"Bo\"]\n[Date \"2001.01.01\"]\n\
        \n1. e4 e5 2. Nf3 1-0\n\n[Event \"New\"]\n[White \"Cy\"]\n[Black \"Ada\"]\n\
        [Date \"2020.01.01\"]\n\n1. d4 d5 1/2-1/2\n";

    fn imported() -> Vec<String> {
        call("app.library.import", json!({ "text": GAMES }));
        let list = call("app.library.list", json!({}));
        let games = list["games"].as_array().expect("games");
        games
            .iter()
            .map(|game| game["id"].as_str().expect("an id").to_owned())
            .collect()
    }

    #[test]
    fn games_are_imported_listed_found_and_read() {
        let first = call("app.library.import", json!({ "text": GAMES }));
        assert_eq!(
            (&first["games_imported"], &first["games_found"]),
            (&json!(2), &json!(2))
        );
        let again = call("app.library.import", json!({ "text": GAMES }));
        assert_eq!(again["games_known_already"], 2);
        let list = call("app.library.list", json!({ "limit": 1 }));
        assert_eq!(list["total"], 2);
        assert_eq!(list["games"][0]["event"], "New", "the newest first");
        let found = call("app.library.search", json!({ "player": "bo" }));
        assert_eq!(found["total"], 1);
        let game = call("app.library.read", json!({ "id": found["games"][0]["id"] }));
        assert_eq!(game["san"], json!(["e4", "e5", "Nf3"]));
        assert_eq!(game["reviewed"], false);
        assert!(refused("app.library.read", json!({ "id": "none" })).contains("none"));
    }

    #[test]
    fn games_are_deleted_only_when_that_is_confirmed() {
        let ids = imported();
        let asked = call("app.library.delete", json!({ "ids": [ids[0]] }));
        assert_eq!(asked["done"], false);
        assert_eq!(asked["would_delete"][0]["event"], "New");
        assert_eq!(imported().len(), 2);
        let wrong = json!({ "ids": [ids[0], "none"], "confirm": true });
        refused("app.library.delete", wrong);
        assert_eq!(imported().len(), 2, "one wrong id deletes nothing");
        call(
            "app.library.delete",
            json!({ "ids": [ids[0]], "confirm": true }),
        );
        assert_eq!(call("app.library.list", json!({}))["total"], 1);
    }

    #[test]
    fn an_export_replaces_a_file_only_when_that_is_confirmed() {
        let ids = imported();
        let text = call("app.library.export", json!({ "ids": ids }));
        assert!(
            text["text"]
                .as_str()
                .is_some_and(|text| text.contains("[White \"Cy\"]"))
        );
        let path = crate::app_core::storage::data_dir().join("games.epd");
        let input = json!({ "ids": ids, "path": path });
        assert_eq!(call("app.library.export", input.clone())["format"], "EPD");
        assert!(refused("app.library.export", input).contains("exists already"));
        let sure = json!({ "ids": ids, "path": path, "confirm": true });
        assert_eq!(call("app.library.export", sure)["games"], 2);
        let unreadable = json!({ "ids": ids, "format": "binpack" });
        assert!(refused("app.library.export", unreadable).contains("path"));
    }
}
