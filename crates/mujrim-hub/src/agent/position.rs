//! Positions: what can be played, whether the game is over, and what the app says about them.

use mujrim_study::explain::{Remark, decode};
use mujrim_study::opening::START_FEN;
use mujrim_study::outcome::Forecast;
use mujrim_study::pgn::{resolve_uci, uci_to_san};
use serde_json::{Value, json};
use types::{Board, Color, Variant};

use super::Tool;
use super::input::{input, tool};
use crate::app_core::game_kind::GameKind;
use crate::app_core::score::forecast;
use crate::app_core::{logic, score};

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.position.describe",
        Place,
        describe,
        "Describe a position: FEN, side to move, legal moves, check, mate, draw and the name of \
         the opening.",
    ),
    tool!(
        "app.position.play",
        Play,
        play,
        "Play moves from a position. Returns each move in both notations with the position after \
         it, and describes the last position.",
    ),
    tool!(
        "app.position.explain",
        Explain,
        explain,
        "Explain a position in plain words: what the last move does, what is attacked or can be won, \
         and what the moves of an expected line do. Each sentence comes with its squares.",
    ),
    tool!(
        "app.position.note",
        Note,
        note,
        "Read the person's own note on a position, or write it with `text`. An empty text \
         removes it.",
    ),
];

input!(Place {
    /// The position to begin from, as FEN. Default: the first position of the variant.
    fen: Option<String>,
    /// "Chess960", "Crazyhouse", "King of the Hill", "Three-check", "Antichess", "Atomic",
    /// "Horde" or "Racing Kings". Default: chess. A FEN can also have the name in front.
    variant: Option<String>,
    /// Moves played from there, in UCI ("g1f3") or SAN ("Nf3").
    moves: Option<Vec<String>>,
});

input!(Explain {
    /// The position to begin from, as FEN. Default: the first position of chess.
    fen: Option<String>,
    /// "Chess960" for its rules of castling. The other variants are not explained.
    variant: Option<String>,
    /// Moves played from there, in UCI ("g1f3") or SAN ("Nf3"). The last one is explained.
    moves: Option<Vec<String>>,
    /// The moves that are expected next, as an engine gives them. The first four are explained.
    line: Option<Vec<String>>,
    /// What an engine gives White in hundredths of a pawn. A mate in n moves is 29000 - n.
    score: Option<i32>,
});

input!(Play {
    /// The position to begin from, as FEN. Default: the first position of the variant.
    fen: Option<String>,
    /// "Chess960", "Crazyhouse", "King of the Hill", "Three-check", "Antichess", "Atomic",
    /// "Horde" or "Racing Kings". Default: chess. A FEN can also have the name in front.
    variant: Option<String>,
    /// The moves to play, in UCI ("g1f3") or SAN ("Nf3").
    moves: Vec<String>,
});

input!(Note {
    /// The position to begin from, as FEN. Default: the first position of the variant.
    fen: Option<String>,
    /// "Chess960", "Crazyhouse", "King of the Hill", "Three-check", "Antichess", "Atomic",
    /// "Horde" or "Racing Kings". Default: chess. A FEN can also have the name in front.
    variant: Option<String>,
    /// Moves played from there, in UCI or SAN.
    moves: Option<Vec<String>>,
    /// The new note. Without it the note is only read.
    text: Option<String>,
});

/// The position that `variant` and `fen` name together.
pub fn start_of(variant: Option<String>, fen: Option<String>) -> Result<Option<String>, String> {
    let Some(name) = variant else {
        return Ok(fen);
    };
    let kind = GameKind::named(&name).ok_or_else(|| {
        let all = GameKind::ALL.map(|kind| kind.to_string()).join(", ");
        format!("field 'variant': there is no '{name}'. Choose one of {all}")
    })?;
    let Some(fen) = fen else {
        return Ok(Some(kind.start(None)));
    };
    let (named, plain) = types::split_fen(&fen);
    match kind {
        GameKind::Rules(variant) if named == variant || named == Variant::Standard => {
            Ok(Some(types::name_fen(variant, plain)))
        }
        // The position shows whether the kings and rooks stand as in chess.
        GameKind::Chess960 if named == Variant::Standard => Ok(Some(fen)),
        _ => Err(format!(
            "field 'fen': this is a position of {named}, not of {kind}"
        )),
    }
}

/// A position with the moves that led to it.
pub struct Line {
    /// Where it began.
    pub fen: String,
    pub moves: Vec<String>,
    pub san: Vec<String>,
    /// The position at its end. It remembers the ones before, for repetitions.
    pub board: Board,
}

impl Line {
    pub fn new(fen: Option<String>, moves: &[String]) -> Result<Self, String> {
        types::init();
        let fen = fen.unwrap_or_else(|| START_FEN.to_owned());
        let board = Board::from_fen(&fen).map_err(|error| format!("field 'fen': {error}"))?;
        logic::check_setup(&board).map_err(|reason| format!("field 'fen': {reason}"))?;
        let mut line = Self {
            fen,
            moves: Vec::new(),
            san: Vec::new(),
            board,
        };
        for text in moves {
            line.push(text)?;
        }
        Ok(line)
    }

    /// Plays a move in UCI or SAN.
    pub fn push(&mut self, text: &str) -> Result<(), String> {
        let mv = resolve_uci(&self.board, text.trim()).ok_or_else(|| {
            format!(
                "move {} is not legal: '{text}' in {}",
                self.moves.len() + 1,
                self.board.to_fen()
            )
        })?;
        let uci = mv.to_uci();
        self.san.push(uci_to_san(&self.board, &uci));
        self.board.make_move(mv);
        self.moves.push(uci);
        Ok(())
    }

    /// The result of a game that is over, and why it is.
    pub fn ending(&self) -> Option<(&'static str, String)> {
        logic::ending(&self.board)
    }

    pub fn opening(&self) -> Value {
        mujrim_study::names::of_game(&self.fen, &self.moves).map_or(
            Value::Null,
            |named| json!({ "eco": named.eco, "name": named.name }),
        )
    }
}

pub const fn side_name(side: Color) -> &'static str {
    match side {
        Color::White => "white",
        Color::Black => "black",
    }
}

/// A score for White, as a number and as the app writes it.
pub fn score_json(for_white: i32) -> Value {
    json!({ "centipawns": for_white, "text": score::score_text(for_white) })
}

/// The moves of a line an engine gives, as far as they are legal.
pub fn san_line(board: &Board, moves: &[String]) -> Vec<String> {
    let mut board = board.clone();
    moves
        .iter()
        .map_while(|uci| {
            let mv = resolve_uci(&board, uci)?;
            let san = uci_to_san(&board, uci);
            board.make_move(mv);
            Some(san)
        })
        .collect()
}

fn description(line: &Line) -> Value {
    let mut board = line.board.clone();
    let legal = board
        .generate_legal_moves()
        .iter()
        .map(|mv| {
            let uci = mv.to_uci();
            json!({ "san": uci_to_san(&line.board, &uci), "uci": uci })
        })
        .collect::<Vec<_>>();
    let ending = line.ending();
    json!({
        "fen": line.board.to_fen(),
        "variant": GameKind::of(&line.board).to_string(),
        "side_to_move": side_name(line.board.side_to_move),
        "moves_played": line.moves.len(),
        "check": line.board.in_check(),
        "checkmate": logic::is_mated(&line.board),
        "draw": ending.as_ref().filter(|(result, _)| *result == "1/2-1/2").map(|(_, why)| why),
        "result": ending.as_ref().map(|(result, _)| result),
        "only_move": legal.len() == 1,
        "legal_moves": legal,
        "opening": line.opening(),
    })
}

fn describe(input: Place) -> Result<Value, String> {
    let line = Line::new(
        start_of(input.variant, input.fen)?,
        &input.moves.unwrap_or_default(),
    )?;
    Ok(description(&line))
}

fn play(input: Play) -> Result<Value, String> {
    let mut line = Line::new(start_of(input.variant, input.fen)?, &[])?;
    let mut played = Vec::new();
    for text in &input.moves {
        line.push(text)?;
        played.push(json!({
            "uci": line.moves.last(),
            "san": line.san.last(),
            "fen": line.board.to_fen(),
        }));
    }
    Ok(json!({ "played": played, "position": description(&line) }))
}

fn remark_json(remark: &Remark) -> Value {
    let squares: Vec<String> = remark.squares.iter().map(ToString::to_string).collect();
    json!({ "text": remark.text, "squares": squares })
}

fn explain(input: Explain) -> Result<Value, String> {
    let line = Line::new(
        start_of(input.variant, input.fen)?,
        &input.moves.unwrap_or_default(),
    )?;
    let mut next = Line::new(Some(line.board.to_fen()), &[])?;
    for text in input.line.iter().flatten() {
        next.push(text)?;
    }
    let next = Forecast {
        line: &next.moves,
        ..input
            .score
            .map_or_else(Forecast::default, |score| forecast(&[], score))
    };
    let decoded =
        decode(&line.fen, &line.moves, next).ok_or("only positions of chess are explained")?;
    let all = |remarks: &[Remark]| remarks.iter().map(remark_json).collect::<Vec<_>>();
    Ok(json!({
        "fen": line.board.to_fen(),
        "last_move": decoded.played.as_ref().map(remark_json),
        "leads_to": all(&decoded.leads_to),
        "position": all(&decoded.position),
        "line": all(&decoded.next),
        "text": decoded.text(),
    }))
}

fn note(input: Note) -> Result<Value, String> {
    let line = Line::new(
        start_of(input.variant, input.fen)?,
        &input.moves.unwrap_or_default(),
    )?;
    let fen = line.board.to_fen();
    let mut library = super::open_library()?;
    let before = library.load_move_note(&fen)?.unwrap_or_default();
    let Some(text) = input.text else {
        return Ok(json!({ "fen": fen, "note": before }));
    };
    library.upsert_move_note(&fen, &text)?;
    let now = library.load_move_note(&fen)?.unwrap_or_default();
    Ok(json!({ "fen": fen, "note": now, "before": before }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};

    #[test]
    fn a_position_is_described_with_its_moves_and_its_name() {
        let found = call(
            "app.position.describe",
            json!({ "moves": ["e4", "c7c5", "Nf3"] }),
        );
        assert_eq!(found["side_to_move"], "black");
        assert_eq!(found["opening"]["eco"], "B27");
        assert_eq!(found["legal_moves"].as_array().map(Vec::len), Some(22));
        assert_eq!(found["draw"], Value::Null);
        assert_eq!(found["only_move"], false);
    }

    #[test]
    fn played_moves_come_in_both_notations_until_mate() {
        let found = call(
            "app.position.play",
            json!({ "moves": ["f3", "e5", "g4", "d8h4"] }),
        );
        assert_eq!(found["played"][3]["san"], "Qh4#");
        assert_eq!(found["played"][0]["uci"], "f2f3");
        let end = &found["position"];
        assert_eq!(
            (&end["checkmate"], &end["result"]),
            (&json!(true), &json!("0-1"))
        );
        assert_eq!(end["legal_moves"], json!([]));
    }

    #[test]
    fn draws_say_why() {
        let knights = ["g1f3", "g8f6", "f3g1", "f6g8"].repeat(2);
        let found = call("app.position.describe", json!({ "moves": knights }));
        assert_eq!(found["draw"], "Draw by repetition");
        for (fen, reason) in [
            ("7k/5Q2/6K1/8/8/8/8/8 b - - 0 1", "Draw by stalemate"),
            (
                "7k/8/6K1/8/8/8/8/8 b - - 0 1",
                "Draw with too few pieces to win",
            ),
            (
                "7k/8/6K1/8/8/8/8/R7 b - - 100 90",
                "Draw by the fifty-move rule",
            ),
        ] {
            let found = call("app.position.describe", json!({ "fen": fen }));
            assert_eq!(
                (&found["draw"], &found["result"]),
                (&json!(reason), &json!("1/2-1/2"))
            );
        }
    }

    #[test]
    fn variants_are_played_by_their_own_rules() {
        let found = call(
            "app.position.play",
            json!({ "variant": "King of the Hill", "moves": ["e4", "a6", "Ke2", "b6", "Ke3"] }),
        );
        let position = &found["position"];
        assert_eq!(position["variant"], "King of the Hill");
        let found = call(
            "app.position.describe",
            json!({
                "variant": "atomic",
                "fen": "rnbqkbnr/pppp1ppp/8/8/8/8/PPP1PPPP/RNBQKBNR w KQkq - 0 1",
                "moves": ["Qxd7"],
            }),
        );
        assert_eq!(found["result"], "1-0");
        assert_eq!(found["checkmate"], false);
        let shuffled = call("app.position.describe", json!({ "variant": "Chess960" }));
        // One in fifty has kings and rooks where chess has them, and then castles like it.
        let fen = shuffled["fen"].as_str().expect("a position");
        let row = fen.split('/').next().expect("a row").as_bytes();
        let as_in_chess = [row[0], row[4], row[7]] == *b"rkr";
        let kind = if as_in_chess { "Chess" } else { "Chess960" };
        assert_eq!(shuffled["variant"], kind, "{fen}");
        let error = refused("app.position.describe", json!({ "variant": "bughouse" }));
        assert!(error.contains("Choose one of Chess, Chess960"), "{error}");
        let mixed = json!({ "variant": "Horde", "fen": "atomic 4k3/8/8/8/8/8/8/4K3 w - - 0 1" });
        let error = refused("app.position.describe", mixed);
        assert!(
            error.contains("a position of Atomic, not of Horde"),
            "{error}"
        );
    }

    #[test]
    fn what_cannot_be_played_is_refused_with_its_reason() {
        let error = refused("app.position.play", json!({ "moves": ["e4", "e4"] }));
        assert!(error.contains("move 2 is not legal: 'e4'"), "{error}");
        for fen in ["nothing", "8/8/8/8/8/8/8/8 w - - 0 1"] {
            let error = refused("app.position.describe", json!({ "fen": fen }));
            assert!(error.contains("field 'fen'"), "{error}");
        }
    }

    #[test]
    fn a_note_stays_with_its_position() {
        let place = json!({ "moves": ["d4"] });
        let written = call(
            "app.position.note",
            json!({ "moves": ["d4"], "text": "My favourite" }),
        );
        assert_eq!(written["note"], "My favourite");
        assert_eq!(
            call("app.position.note", place.clone())["note"],
            "My favourite"
        );
        assert_eq!(call("app.position.note", json!({}))["note"], "");
        assert_ne!(call("app.position.explain", place)["text"], "");
    }

    #[test]
    fn moves_are_explained_with_their_squares() {
        let found = call(
            "app.position.explain",
            json!({ "moves": ["e4", "e5", "Nf3"], "line": ["Nc6", "Bb5"] }),
        );
        let last = &found["last_move"];
        assert_eq!(
            last["text"],
            "Nf3 attacks the pawn on e5 and brings out the knight."
        );
        assert_eq!(last["squares"], json!(["f3", "e5"]));
        assert_eq!(found["line"].as_array().map(Vec::len), Some(2));
        let mate = json!({
            "moves": ["f3", "e5", "g4"],
            "line": ["Qh4#"],
            "score": -28_999,
        });
        let found = call("app.position.explain", mate);
        let goal = found["leads_to"][0]["text"].as_str().expect("a remark");
        assert!(goal.starts_with("It runs into mate."), "{goal}");
        let antichess = json!({ "variant": "Antichess" });
        let error = refused("app.position.explain", antichess);
        assert!(error.contains("only positions of chess"), "{error}");
    }
}
