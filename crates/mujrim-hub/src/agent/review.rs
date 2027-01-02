//! Reviewing a game: the verdict on every move. Reviews are saved where the Review screen finds
//! them.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use mujrim_study::annotation::MoveAnnotation;
use mujrim_study::principles::Breach;
use serde_json::{Value, json};

use super::input::{choice, input, tool};
use super::library::game_line;
use super::position::{Line, san_line, score_json};
use super::{Tool, engines, progress};
use crate::app_core::report;
use crate::app_core::review::{self, GameReview, JudgedMove, Pace};
use crate::app_core::settings::AppSettings;
use crate::app_core::{engine_check, logic, practice};

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.review.run",
        Run,
        run,
        "Review a game with an engine: the verdict, score, better move and a few words for each move, and the \
         accuracy, kinds of moves and parts of the game of each side. The review is saved after every move, and the same call \
         continues one that was interrupted. Progress is written to the standard error.",
    ),
    tool!(
        "app.review.read",
        Read,
        read,
        "Return the saved review of a game. Only moves are marked as forced without one.",
    ),
];

choice!(Speed {
    Quick = "quick",
    Normal = "normal",
    Thorough = "thorough",
});

input!(Run {
    /// Id of a saved game.
    game: Option<String>,
    /// A PGN text with one game.
    pgn: Option<String>,
    /// Where the game began, as FEN. Only with `moves`.
    fen: Option<String>,
    /// The moves of the game, in UCI or SAN.
    moves: Option<Vec<String>>,
    /// Name, file name or path of the engine. Default: the one of the Analysis screen.
    engine: Option<String>,
    /// Time for each position: 0.1, 0.4 or 2 seconds. Default: the setting of the app.
    pace: Option<Speed>,
    /// Hash table in MB. Default: the setting of the app.
    hash_mb: Option<i32>,
    /// Threads. Default: the setting of the app.
    threads: Option<i32>,
    /// Review a game again that has a complete review.
    again: Option<bool>,
    /// Add the mistakes and blunders to the puzzles.
    add_puzzles: Option<bool>,
});

input!(Read {
    /// Id of a saved game.
    game: Option<String>,
    /// A PGN text with one game.
    pgn: Option<String>,
    /// Where the game began, as FEN. Only with `moves`.
    fen: Option<String>,
    /// The moves of the game, in UCI or SAN.
    moves: Option<Vec<String>>,
});

fn principle_json(broken: &Breach) -> Value {
    let squares: Vec<String> = broken.squares.iter().map(ToString::to_string).collect();
    json!({
        "title": broken.principle.title(),
        "lesson": broken.principle.lesson(),
        "text": broken.text,
        "squares": squares,
    })
}

fn verdict_json(place: usize, line: &Line, verdicts: &[JudgedMove], review: &GameReview) -> Value {
    let verdict = &verdicts[place];
    let worse = if verdict.by_white {
        verdict.after < verdict.before
    } else {
        verdict.after > verdict.before
    };
    let missed = worse && verdict.better_uci != line.moves[place] && !verdict.better.is_empty();
    let better = missed.then(|| {
        let board = types::Board::from_fen(&verdict.fen).ok();
        let expected = review.evaluations[place].line.as_slice();
        json!({
            "san": verdict.better,
            "uci": verdict.better_uci,
            "line": board.map(|board| san_line(&board, expected)),
        })
    });
    let leads = report::leads_to(verdicts, &review.evaluations, place).unwrap_or_default();
    json!({
        "ply": place + 1,
        "side": if verdict.by_white { "white" } else { "black" },
        "san": verdict.san,
        "uci": line.moves[place],
        "verdict": verdict.annotation.label(),
        "symbol": verdict.annotation.symbol(),
        "score_before": score_json(verdict.before),
        "score_after": score_json(verdict.after),
        "better": better,
        "words": report::words(verdict),
        "does": report::deed(verdicts, place),
        "leads_to": leads.played,
        "better_leads_to": leads.better,
        "broken_principle": verdict.broken.as_ref().map(principle_json),
    })
}

fn mark_json(place: usize, line: &Line, mark: MoveAnnotation) -> Value {
    json!({
        "ply": place + 1,
        "san": line.san[place],
        "uci": line.moves[place],
        "verdict": mark.label(),
        "symbol": mark.symbol(),
    })
}

fn report(line: &Line, review: &GameReview) -> Value {
    let verdicts = review::judge(&line.fen, &line.moves, &review.evaluations);
    let forced = logic::forced_marks(&line.fen, &line.moves);
    let mut moves = (0..verdicts.len())
        .map(|place| verdict_json(place, line, &verdicts, review))
        .collect::<Vec<_>>();
    moves.extend(
        forced
            .into_iter()
            .enumerate()
            .skip(verdicts.len())
            .filter_map(|(place, mark)| Some(mark_json(place, line, mark?))),
    );
    let side = |white| {
        json!({
            "accuracy": review::accuracy(&verdicts, white).map(|kept| (kept * 10.0).round() / 10.0),
            "faults": review::faults(&verdicts, white),
            "rating": report::rating(&verdicts, white),
        })
    };
    let kinds = report::tally(&verdicts)
        .iter()
        .map(|tally| {
            json!({
                "verdict": tally.annotation.label(),
                "white": tally.white,
                "black": tally.black,
            })
        })
        .collect::<Vec<_>>();
    let phases = report::phases(&verdicts)
        .iter()
        .map(|part| {
            json!({
                "phase": part.phase.label(),
                "white_accuracy": part.white.map(f64::round),
                "black_accuracy": part.black.map(f64::round),
            })
        })
        .collect::<Vec<_>>();
    let principles = report::lessons(&verdicts)
        .iter()
        .map(|lesson| {
            json!({
                "title": lesson.principle.title(),
                "lesson": lesson.principle.lesson(),
                "white": lesson.white,
                "black": lesson.black,
            })
        })
        .collect::<Vec<_>>();
    json!({
        "broken_principles": principles,
        "engine": (!review.engine.is_empty()).then_some(&review.engine),
        "complete": verdicts.len() == line.moves.len(),
        "reviewed_moves": verdicts.len(),
        "total_moves": line.moves.len(),
        "kinds_of_moves": kinds,
        "phases": phases,
        "white": side(true),
        "black": side(false),
        "moves": moves,
    })
}

fn read(input: Read) -> Result<Value, String> {
    let line = game_line(input.game, input.pgn, input.fen, input.moves)?;
    let review = GameReview::load(&line.fen, &line.moves).unwrap_or_default();
    Ok(report(&line, &review))
}

fn pace(chosen: Option<Speed>, settings: &AppSettings) -> Duration {
    match chosen {
        None => settings.last.pace(),
        Some(Speed::Quick) => Pace::Quick,
        Some(Speed::Normal) => Pace::Normal,
        Some(Speed::Thorough) => Pace::Thorough,
    }
    .per_position()
}

fn run(input: Run) -> Result<Value, String> {
    let line = game_line(input.game, input.pgn, input.fen, input.moves)?;
    if line.moves.is_empty() {
        return Err("the game has no moves".to_owned());
    }
    let saved = GameReview::load(&line.fen, &line.moves).unwrap_or_default();
    let complete = saved.done(line.moves.len()) == line.moves.len();
    let again = input.again.unwrap_or(false);
    let wanted = input.engine.map(|name| vec![name]);
    let review = if complete && !again && wanted.is_none() {
        saved
    } else {
        let engine = engines::analysts(wanted)?
            .into_iter()
            .next()
            .ok_or("no engine is installed")?;
        if complete && !again && saved.engine == engine.name {
            saved
        } else {
            let config = engines::resources(input.hash_mb, input.threads);
            let begun = if saved.engine == engine.name && !complete {
                saved.clone()
            } else {
                GameReview {
                    engine: engine.name.clone(),
                    evaluations: Vec::new(),
                }
            };
            let session = engine_check::start(
                &engine.path,
                config.hash_mb as usize,
                config.threads as usize,
                &review::options(),
            )?;
            let each = pace(input.pace, &AppSettings::load());
            continue_review(session, &line, &saved, begun, each)?
        }
    };
    let mut answer = report(&line, &review);
    if input.add_puzzles == Some(true) {
        let puzzles = review::judge(&line.fen, &line.moves, &review.evaluations)
            .iter()
            .filter(|verdict| verdict.is_costly())
            .map(JudgedMove::puzzle)
            .collect::<Vec<_>>();
        answer["puzzles_added"] = practice::collection()?.add_all(puzzles)?.into();
    }
    Ok(answer)
}

/// Looks at the positions that are left. Each is saved at once, but a shorter review never takes
/// the place of a longer one.
fn continue_review(
    mut session: mujrim_protocols::EngineSession,
    line: &Line,
    saved: &GameReview,
    mut review: GameReview,
    each: Duration,
) -> Result<GameReview, String> {
    let known = review.evaluations.len();
    let mut unsaved = None;
    review::evaluate_game(
        &mut session,
        &line.fen,
        &line.moves,
        known,
        each,
        &AtomicBool::new(false),
        |evaluation| {
            progress(&json!({
                "position": review.evaluations.len(),
                "of": line.moves.len(),
                "score_for_white": score_json(evaluation.score),
            }));
            review.evaluations.push(evaluation);
            if review.evaluations.len() >= saved.evaluations.len() {
                unsaved = review.save(&line.fen, &line.moves).err();
            }
        },
    )
    .map_err(|error| {
        let reason = mujrim_study::tournament::short_reason(&error);
        format!("the engine stopped: {reason}. Call again to go on from there")
    })?;
    match unsaved {
        Some(error) => Err(error),
        None => Ok(review),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};
    use crate::app_core::storage::test_support::engine;

    /// Wants 1. e4, and finds the game lost for White from the third half move on.
    const CRITIC: &str = r#"black=0; n=0
while read -r line; do case "$line" in
uci) echo "option name MultiPV type spin default 1 min 1 max 9"; echo uciok;;
isready) echo readyok;;
position*moves*) set -- ${line#*moves }; n=$#;;
position*) n=0;;
go*) case $n in 0) m=e2e4; s=20;; 1) m=e7e5; s=-20;; 2) m=d2d4; s=20;; *) m=d8h4; s=900;; esac
echo "info depth 5 multipv 1 score cp $s nodes 9 nps 900 pv $m"; echo "bestmove $m";;
quit) exit 0;;
esac; done"#;

    #[test]
    fn a_review_names_the_mistake_and_is_saved_for_the_window() {
        engine("critic", CRITIC);
        let game = json!(["e4", "e5", "g4"]);
        let before = call("app.review.read", json!({ "moves": game }));
        assert_eq!(before["complete"], false);
        let found = call(
            "app.review.run",
            json!({ "moves": game, "engine": "critic", "pace": "quick", "add_puzzles": true }),
        );
        assert_eq!(found["complete"], true);
        assert_eq!(
            found["moves"][2]["verdict"],
            MoveAnnotation::Blunder.label()
        );
        assert_eq!(found["moves"][2]["better"]["san"], "d4");
        assert_eq!(found["moves"][0]["better"], Value::Null);
        assert_eq!(found["white"]["faults"], "1 clown (blunder)");
        assert_eq!(found["puzzles_added"], 1);
        let kept = call("app.review.read", json!({ "moves": game }));
        assert_eq!(kept["moves"], found["moves"]);
    }

    #[test]
    fn a_review_goes_on_where_it_was_interrupted() {
        engine("critic", CRITIC);
        let line = Line::new(None, &["e4", "e5", "g4"].map(str::to_owned)).expect("a line");
        let name = engines::find("critic").expect("the engine").name;
        let begun = GameReview {
            engine: name,
            evaluations: vec![review::Evaluation {
                score: 77,
                line: vec!["d2d4".to_owned()],
                second: None,
                waiting: None,
            }],
        };
        begun.save(&line.fen, &line.moves).expect("saved");
        let input = json!({ "moves": line.moves, "engine": "critic", "pace": "quick" });
        let found = call("app.review.run", input.clone());
        assert_eq!(found["moves"][0]["score_before"]["centipawns"], 77);
        let mut again = input;
        again["again"] = true.into();
        let found = call("app.review.run", again);
        assert_eq!(found["moves"][0]["score_before"]["centipawns"], 20);
    }

    #[test]
    fn forced_moves_need_no_engine() {
        let found = call(
            "app.review.read",
            json!({ "fen": "k7/8/8/8/8/8/r7/7K w - - 0 1", "moves": ["Kg1"] }),
        );
        assert_eq!(found["moves"][0]["verdict"], MoveAnnotation::Forced.label());
        assert!(refused("app.review.read", json!({})).contains("one way"));
    }
}
