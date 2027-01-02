//! Openings: lessons, the explorer, and the lines a person keeps.

use mujrim_study::opening::{PrepSide, START_FEN, SavedLine};
use mujrim_study::{courses, gambit, lessons, names, played};
use serde_json::{Value, json};
use types::book::OpeningBook;

use super::input::{Nothing, choice, input, tool};
use super::position::{Line, san_line};
use super::{Tool, open_library, unconfirmed};
use crate::app_core::openings::{self, Offered};
use crate::app_core::{logic, practice};

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.openings.list",
        List,
        list,
        "List the courses, the gambits and the named openings. Without `search` or `offered_by` \
         it names the best known gambits and no other openings, as there are thousands.",
    ),
    tool!(
        "app.openings.lesson",
        Lesson,
        lesson,
        "Return a course with its lines and what is said about the moves, or an opening or gambit \
         with its moves, its results and its variations.",
    ),
    tool!(
        "app.openings.explore",
        Explore,
        explore,
        "Name an opening and return what was played from a position: in the library, in the \
         opening book and in Lichess games.",
    ),
    tool!(
        "app.repertoire.list",
        Nothing,
        repertoire,
        "List the lines the person keeps.",
    ),
    tool!(
        "app.repertoire.add",
        Add,
        add,
        "Keep a line with its side and notes.",
    ),
    tool!(
        "app.repertoire.delete",
        Delete,
        delete,
        "Delete a line that was kept. Without \"confirm\": true it only returns the line.",
    ),
    tool!(
        "app.repertoire.learn",
        Learn,
        learn,
        "Add a line to the training, to be played from memory. Solve it with app.puzzles.answer.",
    ),
];

choice!(Side {
    White = "white",
    Black = "black",
});

impl Side {
    const fn prep(self) -> PrepSide {
        match self {
            Self::White => PrepSide::White,
            Self::Black => PrepSide::Black,
        }
    }
}

input!(List {
    /// Part of the name or code of an opening, such as "Najdorf" or "B90".
    search: Option<String>,
    /// Only gambits that this side offers.
    offered_by: Option<Side>,
});

input!(Lesson {
    /// Id of the course, or name of the opening, as in the list.
    id: String,
});

input!(Explore {
    /// Where the game began, as FEN. Default: the first position of a game.
    fen: Option<String>,
    /// The moves played since, in UCI or SAN.
    moves: Option<Vec<String>>,
});

input!(Add {
    /// Name of the line.
    name: String,
    /// The side the person plays.
    side: Side,
    /// The moves, in UCI or SAN.
    moves: Vec<String>,
    /// Where the line begins, as FEN. Default: the first position of a game.
    fen: Option<String>,
    /// Notes about the line.
    notes: Option<String>,
});

input!(Delete {
    /// Id of the line, as in the list.
    id: String,
    /// Has to be true for anything to be deleted.
    confirm: Option<bool>,
});

input!(Learn {
    /// Id of a line that was kept, or of a line of a lesson.
    id: Option<String>,
    /// The moves of another line, in UCI or SAN. Needs `side`.
    moves: Option<Vec<String>>,
    /// The side the person plays. Default: the side of the kept line.
    side: Option<Side>,
    /// Where the moves begin, as FEN. Default: the first position of a game.
    fen: Option<String>,
});

fn book() -> Option<OpeningBook> {
    OpeningBook::load_default().ok()
}

fn list(input: List) -> Result<Value, String> {
    let wanted = input.search.unwrap_or_default().trim().to_lowercase();
    let fits = |texts: &[&str]| {
        texts
            .iter()
            .any(|text| text.to_lowercase().contains(&wanted))
    };
    let lessons = courses::all()
        .iter()
        .filter(|course| fits(&[course.title, course.about, course.id]))
        .map(|course| {
            json!({
                "id": course.id,
                "title": course.title,
                "side": course.side.as_str(),
                "about": course.about,
                "lines": course.lines.len(),
                "tactical": course.character.tactical,
                "aggressive": course.character.aggressive,
                "study": course.character.study,
            })
        })
        .collect::<Vec<_>>();
    let offered = match input.offered_by {
        None => Offered::Anyone,
        Some(Side::White) => Offered::White,
        Some(Side::Black) => Offered::Black,
    };
    let chosen = !wanted.is_empty() || input.offered_by.is_some();
    let gambits = openings::gambits(offered, &wanted)
        .into_iter()
        .filter(|gambit| chosen || gambit::about(gambit.name).is_some())
        .map(|gambit| {
            json!({
                "id": gambit.name,
                "eco": gambit.eco,
                "offered_by": gambit.offered_by.as_str(),
                "lichess_games": gambit.games,
                "about": gambit::about(gambit.name),
            })
        })
        .collect::<Vec<_>>();
    // All of them would be thousands.
    let named = names::distinct()
        .filter(|one| !wanted.is_empty() && openings::is_called(one.name, one.eco, &wanted))
        .map(|one| json!({ "id": one.name, "eco": one.eco, "moves": one.moves().collect::<Vec<_>>() }))
        .collect::<Vec<_>>();
    Ok(json!({ "lessons": lessons, "gambits": gambits, "named_openings": named }))
}

fn from_start(moves: &[String]) -> Result<Vec<String>, String> {
    Ok(san_line(&Line::new(None, &[])?.board, moves))
}

fn lesson(input: Lesson) -> Result<Value, String> {
    if let Some(course) = courses::find(&input.id) {
        let store = practice::collection()?;
        let lines = course
            .lines
            .iter()
            .map(|line| {
                let said = from_start(&line.moves)?
                    .into_iter()
                    .zip(&line.moves)
                    .enumerate()
                    .map(|(place, (san, uci))| {
                        let note = line.notes.get(place).filter(|note| !note.is_empty());
                        json!({ "san": san, "uci": uci, "note": note })
                    })
                    .collect::<Vec<_>>();
                let id = course.line_id(line);
                let known = practice::known(&store, &id, logic::today_day());
                Ok(json!({
                    "id": id,
                    "name": line.name,
                    "known": known.label().to_lowercase(),
                    "moves": said,
                }))
            })
            .collect::<Result<Vec<_>, String>>()?;
        return Ok(json!({
            "id": course.id,
            "title": course.title,
            "side": course.side.as_str(),
            "about": course.about,
            "lines": lines,
        }));
    }
    let lesson = lessons::Lesson::of(&input.id).ok_or_else(|| {
        format!(
            "there is no lesson '{}'. app.openings.list names them",
            input.id
        )
    })?;
    let offered_by = gambit::all()
        .iter()
        .find(|gambit| gambit.name == lesson.name)
        .map(|gambit| gambit.offered_by.as_str());
    let variations = names::variations(&lesson.name)
        .map(|named| named.name)
        .collect::<Vec<_>>();
    Ok(json!({
        "id": lesson.id,
        "title": lesson.name,
        "eco": lesson.eco,
        "about": lesson.about,
        "offered_by": offered_by,
        "results": openings::standing(&lesson.name),
        "san": from_start(&lesson.moves)?,
        "moves": lesson.moves,
        "moves_of_the_opening": lesson.key_ply,
        "part_of": names::parent(&lesson.name),
        "variations": variations,
    }))
}

fn explore(input: Explore) -> Result<Value, String> {
    let line = Line::new(input.fen, &input.moves.unwrap_or_default())?;
    let fen = line.board.to_fen();
    let (library, games) = logic::index_openings(logic::study_database_path());
    let known = openings::known_moves(&library, book().as_ref(), &fen)
        .into_iter()
        .map(|known| {
            json!({
                "san": known.san,
                "uci": known.uci,
                "games": known.games,
                "white_wins": known.white,
                "draws": known.draws,
                "black_wins": known.black,
                "book_percent": known.book,
            })
        })
        .collect::<Vec<_>>();
    let at_lichess = played::moves(&line.board)
        .map(|played| {
            let uci = played.mv.to_string();
            json!({
                "san": mujrim_study::pgn::uci_to_san(&line.board, &uci),
                "uci": uci,
                "games": played.games,
                "white_percent": played.white,
                "draw_percent": played.draws,
                "black_percent": played.black(),
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "fen": fen,
        "opening": line.opening(),
        "library_games": games,
        "library_moves": known,
        "lichess_moves": at_lichess,
    }))
}

fn line_json(line: &SavedLine) -> Result<Value, String> {
    let played = Line::new(Some(line.initial_fen.clone()), &line.moves)?;
    Ok(json!({
        "id": line.id,
        "name": line.name,
        "side": line.side.as_str(),
        "fen": line.initial_fen,
        "moves": line.moves,
        "san": played.san,
        "opening": played.opening(),
        "notes": line.notes,
    }))
}

fn repertoire(_: Nothing) -> Result<Value, String> {
    let lines = open_library()?
        .list_lines()?
        .iter()
        .map(line_json)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({ "lines": lines }))
}

fn kept_line(id: &str) -> Result<SavedLine, String> {
    open_library()?
        .list_lines()?
        .into_iter()
        .find(|line| line.id == id)
        .ok_or_else(|| format!("there is no line '{id}'"))
}

fn add(input: Add) -> Result<Value, String> {
    let name = input.name.trim();
    if name.is_empty() || input.moves.is_empty() {
        return Err("a line needs a name and at least one move".to_owned());
    }
    let played = Line::new(input.fen, &input.moves)?;
    let line = logic::save_current_line(
        name.to_owned(),
        input.side.prep(),
        played.fen,
        played.moves,
        input.notes.unwrap_or_default(),
    )?;
    open_library()?.save_line(&line)?;
    line_json(&line)
}

fn delete(input: Delete) -> Result<Value, String> {
    let line = line_json(&kept_line(&input.id)?)?;
    if input.confirm != Some(true) {
        return Ok(unconfirmed("would_delete", &line));
    }
    open_library()?.delete_line(&input.id)?;
    Ok(json!({ "done": true, "deleted": line }))
}

fn learn(input: Learn) -> Result<Value, String> {
    if let Some((course, line)) = input.id.as_deref().and_then(courses::find_line) {
        let puzzle = practice::course_puzzle(course, line)?;
        let id = puzzle.id.clone();
        let added = practice::collection()?.add(puzzle)?;
        return Ok(json!({ "puzzle": id, "added": added }));
    }
    let (fen, moves, side) = match (input.id, input.moves, input.side) {
        (Some(id), None, side) if input.fen.is_none() => {
            let line = kept_line(&id)?;
            (
                line.initial_fen,
                line.moves,
                side.map_or(line.side, Side::prep),
            )
        }
        (None, Some(moves), Some(side)) => {
            let line = Line::new(input.fen.or(Some(START_FEN.to_owned())), &moves)?;
            (line.fen, line.moves, side.prep())
        }
        _ => return Err("give the id of a kept line, or moves with a side".to_owned()),
    };
    let puzzle = practice::line_puzzle(&fen, &moves, side)?;
    let id = puzzle.id.clone();
    let added = practice::collection()?.add(puzzle)?;
    Ok(json!({ "puzzle": id, "added": added }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};

    #[test]
    fn openings_are_found_by_name_and_every_lesson_opens() {
        let found = call("app.openings.list", json!({ "search": "najdorf" }));
        let named = found["named_openings"].as_array().expect("names");
        assert!(named.iter().any(|one| one["eco"] == "B90"));
        let all = call("app.openings.list", json!({}));
        assert_eq!(all["named_openings"], json!([]));
        for kind in ["lessons", "gambits"] {
            for one in all[kind].as_array().expect("a list") {
                let lesson = call("app.openings.lesson", json!({ "id": one["id"] }));
                assert_eq!(lesson["id"], one["id"]);
                assert_ne!(lesson["about"], "");
            }
        }
        let black = call("app.openings.list", json!({ "offered_by": "black" }));
        let black = black["gambits"].as_array().expect("gambits");
        assert!(black.len() > 100);
        assert!(black.iter().all(|one| one["offered_by"] == "black"));
        let benko = call("app.openings.lesson", json!({ "id": "Benko Gambit" }));
        assert_eq!(benko["offered_by"], "black");
        assert!(
            benko["variations"]
                .as_array()
                .is_some_and(|all| all.len() > 5)
        );
        assert!(refused("app.openings.lesson", json!({ "id": "none" })).contains("'none'"));
    }

    #[test]
    fn the_explorer_knows_the_library_and_lichess() {
        let pgn = "[White \"A\"]\n[Black \"B\"]\n\n1. e4 c5 1-0\n";
        call("app.library.import", json!({ "text": pgn }));
        let found = call("app.openings.explore", json!({ "moves": ["e4"] }));
        assert_eq!(found["library_games"], 1);
        assert_eq!(found["library_moves"][0]["san"], "c5");
        assert_eq!(found["library_moves"][0]["white_wins"], 1);
        assert!(found["lichess_moves"][0]["games"].as_u64() > Some(0));
        assert!(found["opening"]["name"].is_string());
    }

    #[test]
    fn a_line_of_a_lesson_is_learned_from_memory() {
        let lesson = call("app.openings.lesson", json!({ "id": "italian" }));
        let line = &lesson["lines"][0];
        assert_eq!(line["known"], "new");
        let learned = call("app.repertoire.learn", json!({ "id": line["id"] }));
        let moves = line["moves"].as_array().expect("moves");
        let own = moves.iter().step_by(2).map(|one| &one["san"]);
        let answer = json!({ "id": learned["puzzle"], "moves": own.collect::<Vec<_>>() });
        assert_eq!(call("app.puzzles.answer", answer)["status"], "solved");
        let lesson = call("app.openings.lesson", json!({ "id": "italian" }));
        assert_eq!(lesson["lines"][0]["known"], "learned");
    }

    #[test]
    fn a_line_is_kept_learned_and_deleted() {
        let line = call(
            "app.repertoire.add",
            json!({ "name": "Main", "side": "white", "moves": ["e4", "e5", "Nf3"], "notes": "x" }),
        );
        assert_eq!(line["moves"], json!(["e2e4", "e7e5", "g1f3"]));
        let learned = call("app.repertoire.learn", json!({ "id": line["id"] }));
        assert_eq!(learned["added"], true);
        let puzzle = json!({ "id": learned["puzzle"], "moves": ["e4"] });
        assert_eq!(
            call("app.puzzles.answer", puzzle)["line"],
            json!(["e4", "e5"])
        );
        let asked = call("app.repertoire.delete", json!({ "id": line["id"] }));
        assert_eq!(asked["would_delete"]["name"], "Main");
        let kept = call("app.repertoire.list", json!({}));
        assert_eq!(kept["lines"][0]["notes"], "x");
        let sure = json!({ "id": line["id"], "confirm": true });
        call("app.repertoire.delete", sure);
        assert_eq!(call("app.repertoire.list", json!({}))["lines"], json!([]));
        assert!(refused("app.repertoire.learn", json!({ "moves": ["e4"] })).contains("side"));
    }
}
