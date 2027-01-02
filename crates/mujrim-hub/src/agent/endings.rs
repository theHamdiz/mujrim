//! Endings: which ones there are, and playing one out against an engine.

use mujrim_study::endings::{Ending, Goal, all, find};
use serde_json::{Value, json};

use super::Tool;
use super::input::{input, tool};
use super::{engines, position::Line};
use crate::app_core::endings;

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.endings.list",
        List,
        list,
        "List the endings to practise with their goal, what there is to know about each, and how \
         often it was reached.",
    ),
    tool!(
        "app.endings.play",
        Play,
        play,
        "Play an ending out: give all moves so far of both sides, and get the answer of the \
         engine, or whether the goal was reached.",
    ),
];

input!(List {});

input!(Play {
    /// Id of the ending.
    id: String,
    /// All moves so far of both sides, in UCI or SAN. The person begins.
    moves: Option<Vec<String>>,
    /// Name or path of the engine. Default: the one chosen for Analysis.
    engine: Option<String>,
    /// Count this try once it is decided. Default: false.
    save: Option<bool>,
});

fn about(ending: &Ending) -> Value {
    json!({
        "id": ending.id,
        "group": ending.group.label(),
        "name": ending.name,
        "goal": match ending.goal {
            Goal::Mate => "mate",
            Goal::Queen => "queen",
            Goal::Hold => "hold",
        },
        "goal_in_words": ending.goal.text(),
        "fen": ending.fen,
        "rule": ending.rule,
    })
}

fn list(_: List) -> Result<Value, String> {
    let records = endings::records();
    let endings = all().iter().map(|ending| {
        let record = records.get(ending.id).copied().unwrap_or_default();
        let mut found = about(ending);
        found["tried"] = record.tried.into();
        found["reached"] = record.reached.into();
        found
    });
    Ok(json!({ "endings": endings.collect::<Vec<_>>() }))
}

fn play(input: Play) -> Result<Value, String> {
    let ending =
        find(&input.id).ok_or_else(|| format!("field 'id': there is no ending '{}'", input.id))?;
    let mut line = Line::new(
        Some(ending.fen.to_owned()),
        &input.moves.unwrap_or_default(),
    )?;
    let judge = |line: &Line| ending.judge(&line.board, line.moves.len().div_ceil(2));
    let mut reached = judge(&line);
    let mut answer = Value::Null;
    if reached.is_none() && line.board.side_to_move != ending.side() {
        let engine = engines::analysts(input.engine.map(|name| vec![name]))?
            .into_iter()
            .next()
            .ok_or("no engine is installed")?;
        let reply = endings::reply(&engine.path, ending, line.moves.clone())?;
        line.push(&reply)?;
        answer = json!({
            "engine": engine.name,
            "uci": line.moves.last(),
            "san": line.san.last(),
        });
        reached = judge(&line);
    }
    if let Some(reached) = reached.filter(|_| input.save.unwrap_or(false)) {
        endings::note(ending, reached)?;
    }
    Ok(json!({
        "ending": about(ending),
        "moves": line.moves,
        "san": line.san,
        "fen": line.board.to_fen(),
        "answer": answer,
        "reached": reached,
    }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};
    use crate::app_core::endings::test_support::CARELESS;
    use crate::app_core::storage::test_support::engine;

    #[test]
    fn an_ending_is_played_out_and_counted() {
        engine("careless", CARELESS);
        let mut moves = vec![];
        let mut last = Value::Null;
        for own in ["Kh8", "Kg8", "Kh8"] {
            moves.push(json!(own));
            last = call(
                "app.endings.play",
                json!({ "id": "wrong-bishop", "moves": moves, "engine": "careless", "save": true }),
            );
            moves.push(last["answer"]["uci"].clone());
        }
        assert_eq!(last["reached"], true);
        assert_eq!(last["san"][3], "h7+");
        let known = call("app.endings.list", json!({}));
        let known = known["endings"].as_array().expect("a list");
        let held = known.iter().find(|one| one["id"] == "wrong-bishop");
        assert_eq!(held.expect("the ending")["reached"], 1);
        assert!(refused("app.endings.play", json!({ "id": "none" })).contains("no ending"));
    }
}
