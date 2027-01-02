//! Studies: chapters with variations, comments and signs.

use std::path::PathBuf;

use mujrim_study::annotation::MoveAnnotation;
use mujrim_study::lichess_study::export_study;
use mujrim_study::move_tree::{MoveNode, MoveTree};
use mujrim_study::study_doc::{Chapter, Study, free_title};
use serde_json::{Value, json};

use super::input::{Nothing, input, tool};
use super::position::Line;
use super::{Tool, open_library, unconfirmed, write_file};
use crate::app_core::import::Wanted;

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.studies.list",
        Nothing,
        list,
        "List the studies with their chapters."
    ),
    tool!(
        "app.studies.read",
        Read,
        read,
        "Return a study with the moves, variations, comments and signs of its chapters.",
    ),
    tool!(
        "app.studies.create",
        Create,
        create,
        "Create a study. Its first chapter can begin with moves or any position.",
    ),
    tool!(
        "app.studies.import",
        Import,
        import,
        "Bring Lichess studies from a PGN file or text into the library. A study that is there \
         already with other chapters is replaced only with \"confirm\": true.",
    ),
    tool!(
        "app.studies.export",
        Export,
        export,
        "Write a study as a PGN file, or return it as text when no path is given.",
    ),
    tool!(
        "app.studies.delete",
        Delete,
        delete,
        "Delete a study. Without \"confirm\": true it only returns what would be deleted.",
    ),
    tool!(
        "app.studies.add_chapter",
        AddChapter,
        add_chapter,
        "Add a chapter to a study, empty or with moves.",
    ),
    tool!(
        "app.studies.add_moves",
        AddMoves,
        add_moves,
        "Play moves in a chapter after the line `after`. Moves that are there already are \
         followed, others become a variation.",
    ),
    tool!(
        "app.studies.comment",
        Comment,
        comment,
        "Write the comment on a move of a chapter, or on the chapter itself without `line`.",
    ),
    tool!(
        "app.studies.glyph",
        Glyph,
        glyph,
        "Put a sign such as \"!\", \"??\" or \"□\" on a move of a chapter. An empty text removes it.",
    ),
];

input!(Read {
    /// Id of the study, as in the list.
    id: String,
});

input!(Create {
    /// Title of the study. A number is added when there is one with this title.
    title: String,
    /// Title of the first chapter.
    chapter: Option<String>,
    /// Where the chapter begins, as FEN. Default: the first position of a game.
    fen: Option<String>,
    /// Its first moves, in UCI or SAN.
    moves: Option<Vec<String>>,
});

input!(Import {
    /// PGN file with studies.
    path: Option<PathBuf>,
    /// The studies as PGN text, in place of a file.
    text: Option<String>,
    /// Replace studies that are in the library with other content.
    confirm: Option<bool>,
});

input!(Export {
    /// Id of the study.
    id: String,
    /// The file to write.
    path: Option<PathBuf>,
    /// Replace the file if it exists.
    confirm: Option<bool>,
});

input!(Delete {
    /// Id of the study.
    id: String,
    /// Has to be true for anything to be deleted.
    confirm: Option<bool>,
});

input!(AddChapter {
    /// Id of the study.
    study: String,
    /// Title of the chapter. Default: "Chapter" with its number.
    title: Option<String>,
    /// Where the chapter begins, as FEN. Default: the first position of a game.
    fen: Option<String>,
    /// Its first moves, in UCI or SAN.
    moves: Option<Vec<String>>,
});

input!(AddMoves {
    /// Id of the study.
    study: String,
    /// Id or title of the chapter. Default: the first one.
    chapter: Option<String>,
    /// The line that leads to the new moves, in UCI or SAN. Default: the start of the chapter.
    after: Option<Vec<String>>,
    /// The moves to play, in UCI or SAN.
    moves: Vec<String>,
});

input!(Comment {
    /// Id of the study.
    study: String,
    /// Id or title of the chapter. Default: the first one.
    chapter: Option<String>,
    /// The moves from the start of the chapter up to the one that gets the comment.
    line: Option<Vec<String>>,
    /// The comment. An empty text removes it.
    text: String,
});

input!(Glyph {
    /// Id of the study.
    study: String,
    /// Id or title of the chapter. Default: the first one.
    chapter: Option<String>,
    /// The moves from the start of the chapter up to the one that gets the sign.
    line: Vec<String>,
    /// The sign: "!", "?", "!!", "??", "!?", "?!", "□" or another one of PGN. Empty removes it.
    glyph: String,
});

/// What is shown beside moves in studies.
const POSITION_SIGNS: [&str; 6] = ["=", "∞", "⩲", "⩱", "+−", "−+"];
const MOVE_SIGNS: [&str; 6] = ["!", "?", "!!", "??", "!?", "?!"];

fn node_json(node: &MoveNode) -> Value {
    json!({
        "san": node.san,
        "uci": node.uci,
        "comment": node.comment,
        "glyph": node.glyphs,
        "shapes": node.shapes,
        // The first one is the main line, the others are variations.
        "next": node.children.iter().map(node_json).collect::<Vec<_>>(),
    })
}

fn chapter_json(chapter: &Chapter) -> Value {
    json!({
        "id": chapter.id,
        "title": chapter.title,
        "fen": chapter.start_fen,
        "notes": chapter.chapter_notes,
        "pgn": chapter.tree.to_pgn(),
        "moves": chapter.tree.children.iter().map(node_json).collect::<Vec<_>>(),
    })
}

fn summary(study: &Study) -> Value {
    let chapters = study
        .chapters
        .iter()
        .map(|chapter| {
            json!({
                "id": chapter.id,
                "title": chapter.title,
                "main_line_moves": chapter.tree.mainline().len(),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "id": study.id,
        "title": study.title,
        "annotator": study.annotator,
        "chapters": chapters,
    })
}

fn load(id: &str) -> Result<Study, String> {
    open_library()?
        .load_study(id)
        .map_err(|error| format!("the study '{id}' could not be read: {error}"))
}

fn list(_: Nothing) -> Result<Value, String> {
    let studies = open_library()?.list_studies()?;
    Ok(json!({ "studies": studies.iter().map(summary).collect::<Vec<_>>() }))
}

fn read(input: Read) -> Result<Value, String> {
    let study = load(&input.id)?;
    Ok(json!({
        "id": study.id,
        "title": study.title,
        "annotator": study.annotator,
        "source": study.source_key,
        "chapters": study.chapters.iter().map(chapter_json).collect::<Vec<_>>(),
    }))
}

fn tree(fen: Option<String>, moves: Option<Vec<String>>) -> Result<MoveTree, String> {
    let line = Line::new(fen, &moves.unwrap_or_default())?;
    MoveTree::from_mainline(line.fen, &line.moves)
}

fn create(input: Create) -> Result<Value, String> {
    let title = match input.title.trim() {
        "" => return Err("field 'title': it is empty".to_owned()),
        title => title,
    };
    let mut library = open_library()?;
    let title = free_title(title, |title| {
        // One that cannot be read must not be replaced either.
        library.has_study(&Study::new(title).id).unwrap_or(false)
    });
    let mut study = Study::new(title);
    let tree = tree(input.fen, input.moves)?;
    let chapter = input.chapter.unwrap_or_else(|| "Chapter 1".to_owned());
    study.chapters = vec![Chapter::new(chapter, tree.start_fen.clone(), tree)];
    library.save_study(&study)?;
    Ok(summary(&study))
}

fn import(input: Import) -> Result<Value, String> {
    super::library::bring_in(
        input.path,
        input.text,
        Wanted::Study,
        input.confirm.unwrap_or(false),
    )
}

fn export(input: Export) -> Result<Value, String> {
    let text = export_study(&load(&input.id)?);
    match input.path {
        Some(path) => write_file(&path, text.as_bytes(), input.confirm.unwrap_or(false)),
        None => Ok(json!({ "text": text })),
    }
}

fn delete(input: Delete) -> Result<Value, String> {
    let study = summary(&load(&input.id)?);
    if input.confirm != Some(true) {
        return Ok(unconfirmed("would_delete", &study));
    }
    open_library()?.delete_study(&input.id)?;
    Ok(json!({ "done": true, "deleted": study }))
}

fn add_chapter(input: AddChapter) -> Result<Value, String> {
    let mut study = load(&input.study)?;
    let tree = tree(input.fen, input.moves)?;
    let title = input
        .title
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| format!("Chapter {}", study.chapters.len() + 1));
    let chapter = |title: &str| Chapter::new(title, tree.start_fen.clone(), tree.clone());
    let title = free_title(&title, |title| {
        let id = chapter(title).id;
        study.chapters.iter().any(|other| other.id == id)
    });
    let chapter = chapter(&title);
    let added = chapter_json(&chapter);
    study.chapters.push(chapter);
    open_library()?.save_study(&study)?;
    Ok(json!({ "study": study.id, "chapter": added }))
}

/// Changes one chapter of a study and returns it as it was saved.
fn edit(
    study: &str,
    chapter: Option<&str>,
    change: impl FnOnce(&mut Chapter) -> Result<(), String>,
) -> Result<Value, String> {
    let mut study = load(study)?;
    let place = match chapter {
        None => 0,
        Some(wanted) => study
            .chapters
            .iter()
            .position(|chapter| chapter.id == wanted)
            .or_else(|| {
                let mut all = study.chapters.iter();
                all.position(|chapter| chapter.title == wanted)
            })
            .ok_or_else(|| format!("the study has no chapter '{wanted}'"))?,
    };
    let chapter = study
        .chapters
        .get_mut(place)
        .ok_or("the study has no chapters")?;
    change(chapter)?;
    let changed = chapter_json(chapter);
    open_library()?.save_study(&study)?;
    Ok(json!({ "study": study.id, "chapter": changed }))
}

/// Where a line ends in the tree. The moves have to be there.
fn path_of(tree: &MoveTree, moves: &[String]) -> Result<Vec<usize>, String> {
    let line = Line::new(Some(tree.start_fen.clone()), moves)?;
    let (mut path, mut children) = (Vec::new(), &tree.children);
    for (uci, san) in line.moves.iter().zip(&line.san) {
        let place = children
            .iter()
            .position(|node| node.uci == *uci)
            .ok_or_else(|| {
                format!(
                    "the chapter has no move {san} at half move {}",
                    path.len() + 1
                )
            })?;
        path.push(place);
        children = &children[place].children;
    }
    Ok(path)
}

fn add_moves(input: AddMoves) -> Result<Value, String> {
    edit(&input.study, input.chapter.as_deref(), |chapter| {
        let after = input.after.unwrap_or_default();
        let mut path = path_of(&chapter.tree, &after)?;
        let whole = after
            .iter()
            .chain(&input.moves)
            .cloned()
            .collect::<Vec<_>>();
        let line = Line::new(Some(chapter.tree.start_fen.clone()), &whole)?;
        for uci in &line.moves[after.len()..] {
            path = chapter.tree.play_uci(&path, uci)?;
        }
        Ok(())
    })
}

fn comment(input: Comment) -> Result<Value, String> {
    edit(&input.study, input.chapter.as_deref(), |chapter| {
        let path = path_of(&chapter.tree, &input.line.unwrap_or_default())?;
        if path.is_empty() {
            chapter.chapter_notes = input.text;
            Ok(())
        } else {
            chapter.tree.set_comment(&path, input.text)
        }
    })
}

fn glyph(input: Glyph) -> Result<Value, String> {
    let sign = input.glyph.trim().to_owned();
    let only_move = MoveAnnotation::Forced.symbol();
    let known = || {
        MOVE_SIGNS
            .into_iter()
            .chain([only_move])
            .chain(POSITION_SIGNS)
    };
    if !sign.is_empty() && !known().any(|one| one == sign) {
        let all = known().collect::<Vec<_>>().join(" ");
        return Err(format!("field 'glyph': '{sign}' is not one of {all}"));
    }
    edit(&input.study, input.chapter.as_deref(), |chapter| {
        let path = path_of(&chapter.tree, &input.line)?;
        if let Some(node) = chapter.tree.node_at_mut(&path) {
            // The number that came with the file would hide the new sign in the PGN.
            node.nag = None;
        }
        chapter.tree.set_glyphs(&path, sign)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};

    fn created() -> String {
        let study = call(
            "app.studies.create",
            json!({ "title": "Mine", "moves": ["e4", "e5", "Nf3"] }),
        );
        study["id"].as_str().expect("an id").to_owned()
    }

    #[test]
    fn a_study_grows_by_moves_comments_and_signs() {
        let id = created();
        let changed = call(
            "app.studies.add_moves",
            json!({ "study": id, "after": ["e4"], "moves": ["c5", "Nf3"] }),
        );
        assert_eq!(changed["chapter"]["moves"][0]["next"][1]["san"], "c5");
        let line = json!(["e4", "c7c5"]);
        call(
            "app.studies.comment",
            json!({ "study": id, "line": line, "text": "Sharp" }),
        );
        call(
            "app.studies.glyph",
            json!({ "study": id, "line": line, "glyph": "!?" }),
        );
        call(
            "app.studies.comment",
            json!({ "study": id, "text": "About" }),
        );
        let study = call("app.studies.read", json!({ "id": id }));
        let chapter = &study["chapters"][0];
        let move_ = &chapter["moves"][0]["next"][1];
        assert_eq!(
            (&move_["comment"], &move_["glyph"]),
            (&json!("Sharp"), &json!("!?"))
        );
        assert_eq!(chapter["notes"], "About");
        assert!(
            chapter["pgn"]
                .as_str()
                .is_some_and(|pgn| pgn.contains("c5!? {Sharp}"))
        );
    }

    #[test]
    fn a_study_survives_its_export() {
        let id = created();
        let added = json!({ "study": id, "title": "Second", "moves": ["d4"] });
        call("app.studies.add_chapter", added);
        let text = call("app.studies.export", json!({ "id": id }))["text"].clone();
        let asked = call("app.studies.delete", json!({ "id": id }));
        assert_eq!(asked["would_delete"]["title"], "Mine");
        call("app.studies.delete", json!({ "id": id, "confirm": true }));
        assert_eq!(call("app.studies.list", json!({}))["studies"], json!([]));
        let back = call("app.studies.import", json!({ "text": text }));
        assert_eq!(
            (&back["studies"], &back["chapters"]),
            (&json!(1), &json!(2))
        );
        let list = call("app.studies.list", json!({}));
        assert_eq!(list["studies"][0]["chapters"][1]["title"], "Second");

        let imported = &list["studies"][0]["id"];
        let note = json!({ "study": imported, "text": "My note" });
        call("app.studies.comment", note);
        let asked = call("app.studies.import", json!({ "text": text }));
        assert_eq!(asked["would_replace"][0]["id"], *imported);
        let study = call("app.studies.read", json!({ "id": imported }));
        assert_eq!(study["chapters"][0]["notes"], "My note");
    }

    #[test]
    fn what_is_not_in_the_study_is_named() {
        let id = created();
        assert_ne!(created(), id, "a second study of the same name");
        for (tool, input, named) in [
            (
                "comment",
                json!({ "study": id, "line": ["d4"], "text": "" }),
                "no move d4",
            ),
            (
                "comment",
                json!({ "study": id, "chapter": "X", "text": "" }),
                "'X'",
            ),
            (
                "glyph",
                json!({ "study": id, "line": ["e4"], "glyph": "wow" }),
                "'wow'",
            ),
            ("add_moves", json!({ "study": id, "moves": ["e5"] }), "'e5'"),
            ("read", json!({ "id": "none" }), "'none'"),
        ] {
            let error = refused(&format!("app.studies.{tool}"), input);
            assert!(error.contains(named), "{error}");
        }
    }
}
