//! Moves and games of engines, with the clocks and settings of the Play screen.

use std::path::PathBuf;
use std::time::Duration;

use mujrim_protocols::ClockLimit;
use serde_json::{Value, json};
use types::Color;
use types::book::OpeningBook;

use super::input::{app_choice, input, tool};
use super::position::{Line, san_line, score_json, side_name, start_of};
use super::{Tool, engines, progress, text_of};
use crate::app_core::engine::{EngineConfig, PlayerConfig};
use crate::app_core::logic;
use crate::app_core::personality::Personality;
use crate::app_core::play_clock::{PlayClock, PlayTime, result_on_time};
use crate::app_core::settings::AppSettings;
use crate::app_core::tournament_live::now_unix_ms;
use crate::app_core::uci_process::{self, Allowance, EngineSetup, ExternalMoveResult, MoveQuery};

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.play.move",
        Move,
        find_move,
        "Ask an engine for its move in a game. It thinks for a time, to a depth or with clocks.",
    ),
    tool!(
        "app.play.game",
        Game,
        play_game,
        "Play a game between two engines to its end and keep it in the library. Returns the \
         result and the PGN. Progress is written to the standard error after each move.",
    ),
];

app_choice!(PlayTime);

input!(Move {
    /// Name, file name or path of the engine.
    engine: String,
    /// Where the game began, as FEN. Default: the first position of the variant.
    fen: Option<String>,
    /// "Chess960", "Crazyhouse", "King of the Hill", "Three-check", "Antichess", "Atomic",
    /// "Horde" or "Racing Kings". Default: chess. A FEN can also have the name in front.
    variant: Option<String>,
    /// The moves played since, in UCI or SAN.
    moves: Option<Vec<String>>,
    /// How Mujrim Ateed plays: Ateed, Jinn, Almas, Shaheen, Salam, Hala or Sabik.
    personality: Option<String>,
    /// Deepest search in half moves. Without a time it may take ten minutes at most.
    depth: Option<i32>,
    /// Time for the move in milliseconds. Default: the setting of the app.
    move_time_ms: Option<u64>,
    /// What White has left on the clock in milliseconds. Needs `black_ms` too.
    white_ms: Option<u64>,
    /// What Black has left on the clock in milliseconds. Needs `white_ms` too.
    black_ms: Option<u64>,
    /// What each move adds to the clock in milliseconds.
    increment_ms: Option<u64>,
    /// Hash table in MB. Default: the setting of the app.
    hash_mb: Option<i32>,
    /// Threads. Default: the setting of the app.
    threads: Option<i32>,
    /// Let the engine use an opening book of its own. Default: false.
    use_book: Option<bool>,
    /// Another network file for the engine.
    eval_file: Option<PathBuf>,
});

input!(Game {
    /// The engine with the white pieces: name, file name or path.
    white: String,
    /// The engine with the black pieces.
    black: String,
    /// How Mujrim Ateed plays with White: Ateed, Jinn, Almas, Shaheen, Salam, Hala or Sabik.
    white_personality: Option<String>,
    /// How Mujrim Ateed plays with Black.
    black_personality: Option<String>,
    /// Where the game begins, as FEN. Default: the first position of the variant.
    fen: Option<String>,
    /// "Chess960", "Crazyhouse", "King of the Hill", "Three-check", "Antichess", "Atomic",
    /// "Horde" or "Racing Kings". Default: chess. Chess960 begins in any of its positions.
    variant: Option<String>,
    /// Moves that are played already, in UCI or SAN. The game goes on after them.
    moves: Option<Vec<String>>,
    /// The clocks. Default: the setting of the app, or none with a depth or a time for moves.
    time: Option<PlayTime>,
    /// Time for each move in milliseconds, for a game without clocks.
    move_time_ms: Option<u64>,
    /// Deepest search in half moves. Default: the setting of the app.
    depth: Option<i32>,
    /// Hash table of each engine in MB. Default: the setting of the app.
    hash_mb: Option<i32>,
    /// Threads of each engine. Default: the setting of the app.
    threads: Option<i32>,
    /// Begin with moves of the opening book. Default: the setting of the app.
    use_book: Option<bool>,
    /// Name of the event in the saved game. Default: "Casual game".
    event: Option<String>,
    /// Stop without a result after this many half moves. Default: 600.
    max_moves: Option<usize>,
    /// Keep the game in the library. Default: true.
    save: Option<bool>,
});

const MOST_MOVES: usize = 600;
/// For a search that is limited by its depth only.
const PATIENCE: Duration = Duration::from_secs(600);

pub fn personality(name: Option<String>) -> Result<Option<Personality>, String> {
    name.map(|name| {
        Personality::parse(&name).ok_or_else(|| {
            let all = Personality::ALL.map(Personality::name).join(", ");
            format!("there is no personality '{name}'. Choose one of {all}")
        })
    })
    .transpose()
}

/// The time for a move that has no clock.
fn time_for(config: &EngineConfig, depth: Option<i32>, move_time_ms: Option<u64>) -> Duration {
    match (move_time_ms, depth) {
        (Some(time), _) => Duration::from_millis(time.max(1)),
        (None, Some(_)) => PATIENCE,
        (None, None) => Duration::from_secs(config.time_per_move.max(1) as u64),
    }
}

fn depth_for(config: &mut EngineConfig, depth: Option<i32>) -> Result<i32, String> {
    if let Some(depth) = depth {
        if depth < 1 {
            return Err("field 'depth': it has to be 1 or more".to_owned());
        }
        config.max_depth = depth;
    }
    Ok(config.depth_limit())
}

fn found_json(line: &Line, found: &ExternalMoveResult) -> Value {
    let for_white = match line.board.side_to_move {
        Color::White => found.score,
        Color::Black => -found.score,
    };
    json!({
        "score_for_white": score_json(for_white),
        "depth": found.depth,
        "selective_depth": found.seldepth,
        "nodes": found.nodes,
        "nodes_per_second": found.nps,
        "time_ms": found.time_ms,
        "line": san_line(&line.board, &found.pv),
    })
}

fn find_move(input: Move) -> Result<Value, String> {
    let fen = start_of(input.variant, input.fen)?;
    let line = Line::new(fen, &input.moves.unwrap_or_default())?;
    if let Some((result, reason)) = line.ending() {
        return Err(format!("the game is over: {result}, {reason}"));
    }
    let side = line.board.side_to_move;
    let engine = engines::find(&input.engine)?;
    let player = engines::player(&engine, personality(input.personality)?)?;
    let mut config = engines::resources(input.hash_mb, input.threads);
    config.use_book = input.use_book.unwrap_or(false);
    if let Some(file) = input.eval_file {
        config.eval_file = Some(text_of(&file));
    }
    let depth = depth_for(&mut config, input.depth)?;
    let increment = input.increment_ms.unwrap_or(0);
    let time = match (input.white_ms, input.black_ms) {
        (Some(white_ms), Some(black_ms)) => Allowance::Clock(ClockLimit {
            white_ms,
            black_ms,
            white_inc_ms: increment,
            black_inc_ms: increment,
        }),
        (None, None) => Allowance::Move(time_for(&config, input.depth, input.move_time_ms)),
        _ => return Err("white_ms and black_ms are needed together".to_owned()),
    };
    let setup = config.setup_for(&player, side)?;
    let remarks = uci_process::rehearse(&setup, false, &line.fen)?;
    let query = MoveQuery {
        fen: line.fen.clone(),
        moves: line.moves.clone(),
        depth,
        time,
        ponder: false,
    };
    let found = uci_process::query_best_move(&setup, &query, |_| {})?;
    let mut after = Line::new(Some(line.fen.clone()), &line.moves)?;
    after.push(&found.best_move)?;
    let mut answer = found_json(&line, &found);
    answer["engine"] = engine.name.into();
    answer["uci"] = json!(after.moves.last());
    answer["san"] = json!(after.san.last());
    answer["fen_after"] = after.board.to_fen().into();
    answer["hash_mb"] = config.hash_mb.into();
    answer["threads"] = config.threads.into();
    answer["remarks"] = remarks.into();
    Ok(answer)
}

/// One side of a game.
struct Side {
    name: String,
    setup: EngineSetup,
}

impl Side {
    fn new(
        engine: &str,
        personality_name: Option<String>,
        color: Color,
        config: &EngineConfig,
        start: &str,
    ) -> Result<(Self, Vec<String>), String> {
        let engine = engines::find(engine)?;
        let player: PlayerConfig = engines::player(&engine, personality(personality_name)?)?;
        let setup = config.setup_for(&player, color)?;
        let name = logic::player_name(&player, "", &[]);
        let remarks = uci_process::rehearse(&setup, false, start)
            .map_err(|error| format!("{name} cannot play this game: {error}"))?;
        let remarks = remarks
            .into_iter()
            .map(|remark| format!("{name} {remark}"))
            .collect();
        Ok((Self { name, setup }, remarks))
    }
}

fn book_move(book: Option<&OpeningBook>, line: &Line) -> Option<String> {
    book?.probe(&line.board).map(|mv| mv.to_uci())
}

fn play_game(input: Game) -> Result<Value, String> {
    let settings = AppSettings::load();
    let fen = start_of(input.variant, input.fen)?;
    let mut line = Line::new(fen, &input.moves.unwrap_or_default())?;
    let mut config = engines::resources(input.hash_mb, input.threads);
    config.use_book = input.use_book.unwrap_or(config.use_book);
    let depth = depth_for(&mut config, input.depth)?;
    let own_pace = input.move_time_ms.is_some() || input.depth.is_some();
    let time = input.time.unwrap_or(if own_pace {
        PlayTime::NoClock
    } else {
        settings.play_time
    });
    let mut clock = time.clock();
    let per_move = time_for(&config, input.depth, input.move_time_ms);
    let side = |engine: &str, personality, color| {
        Side::new(engine, personality, color, &config, &line.fen)
    };
    let (white, mut remarks) = side(&input.white, input.white_personality, Color::White)?;
    let (black, others) = side(&input.black, input.black_personality, Color::Black)?;
    remarks.extend(others);
    let book = config
        .use_book
        .then(|| OpeningBook::load_default().ok())
        .flatten();
    let most = input.max_moves.unwrap_or(MOST_MOVES);
    let (result, reason) = loop {
        if let Some(ending) = line.ending() {
            break ending;
        }
        if line.moves.len() >= most {
            break ("*", "the limit of moves was reached".to_owned());
        }
        let side = line.board.side_to_move;
        let player = match side {
            Color::White => &white,
            Color::Black => &black,
        };
        let begun = now_unix_ms();
        if let Some(clock) = &mut clock {
            clock.run(line.moves.len(), begun);
        }
        let (uci, found) = match book_move(book.as_ref(), &line) {
            Some(uci) => (uci, None),
            None => {
                let query = MoveQuery {
                    fen: line.fen.clone(),
                    moves: line.moves.clone(),
                    depth,
                    time: clock.map_or(Allowance::Move(per_move), |clock: PlayClock| {
                        Allowance::Clock(clock.limit(side, begun))
                    }),
                    ponder: false,
                };
                let found = uci_process::query_best_move(&player.setup, &query, |_| {})
                    .map_err(|error| stopped(&player.name, &error, &line))?;
                (found.best_move.clone(), Some(found))
            }
        };
        let now = now_unix_ms();
        if let Some(clock) = &clock
            && clock.left(side, side, now) == 0
        {
            break (
                result_on_time(&line.board, side),
                "the time ran out".to_owned(),
            );
        }
        let thought = found.map(|found| found_json(&line, &found));
        line.push(&uci)
            .map_err(|error| stopped(&player.name, &error, &line))?;
        if let Some(clock) = &mut clock {
            clock.moved(side, line.moves.len(), now);
        }
        progress(&json!({
            "ply": line.moves.len(),
            "side": side_name(side),
            "san": line.san.last(),
            "book": thought.is_none(),
            "score_for_white": thought.map(|thought| thought["score_for_white"].clone()),
            "white_ms": clock.map(|clock| clock.white_ms),
            "black_ms": clock.map(|clock| clock.black_ms),
        }));
    };
    let mut record = logic::current_game_record(
        &white.name,
        &black.name,
        input.event.as_deref().unwrap_or("Casual game"),
        "",
        &line.fen,
        &line.moves,
        result,
    );
    record.date = logic::pgn_date(logic::today_day());
    let id = (input.save.unwrap_or(true) && !line.moves.is_empty())
        .then(|| logic::save_game(&mut super::open_library()?, &record))
        .transpose()?;
    // The moves are explained in the saved game, which would be long to read here.
    record.comments.clear();
    Ok(json!({
        "id": id,
        "white": white.name,
        "black": black.name,
        "result": result,
        "reason": reason,
        "time": time.to_string(),
        "fen": line.fen,
        "moves": line.moves,
        "san": line.san,
        "fen_at_the_end": line.board.to_fen(),
        "opening": line.opening(),
        "pgn": super::library::pgn_of(&[record])?,
        "remarks": remarks,
    }))
}

/// Says where a game ended that an engine broke off, so that it can go on with `moves`.
fn stopped(name: &str, error: &str, line: &Line) -> String {
    format!(
        "{name} stopped: {error}. To go on, give the moves so far: {}",
        json!(line.moves)
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};
    use crate::app_core::storage::test_support::{KNIGHTS, engine};

    #[test]
    fn an_engine_answers_with_its_move_and_score() {
        engine("knights", KNIGHTS);
        let found = call(
            "app.play.move",
            json!({ "engine": "knights", "moves": ["Nf3"], "move_time_ms": 50 }),
        );
        assert_eq!(
            (&found["uci"], &found["san"]),
            (&json!("g8f6"), &json!("Nf6"))
        );
        assert_eq!(found["score_for_white"]["centipawns"], -12);
        let timed = call(
            "app.play.move",
            json!({ "engine": "knights", "white_ms": 5000, "black_ms": 5000 }),
        );
        assert_eq!(timed["san"], "Nf3");
    }

    #[test]
    fn a_move_that_cannot_be_asked_for_is_refused() {
        engine("knights", KNIGHTS);
        for (input, reason) in [
            (json!({ "engine": "knights", "white_ms": 5000 }), "together"),
            (
                json!({ "engine": "knights", "personality": "Jinn" }),
                "no personalities",
            ),
            (
                json!({ "engine": "knights", "personality": "Bob" }),
                "'Bob'",
            ),
            (json!({ "engine": "knights", "depth": 0 }), "'depth'"),
            (
                json!({ "engine": "knights", "moves": ["f3", "e5", "g4", "Qh4"] }),
                "over: 0-1",
            ),
        ] {
            let error = refused("app.play.move", input);
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn a_game_is_played_to_its_end_and_kept() {
        engine("knights", KNIGHTS);
        let game = json!({
            "white": "knights", "black": "knights", "move_time_ms": 20, "use_book": false,
        });
        let found = call("app.play.game", game);
        assert_eq!(found["result"], "1/2-1/2");
        assert_eq!(found["reason"], "Draw by repetition");
        assert_eq!(found["moves"].as_array().map(Vec::len), Some(8));
        let kept = call("app.library.read", json!({ "id": found["id"] }));
        assert_eq!(kept["moves"], found["moves"]);
        assert_eq!(kept["event"], "Casual game");
    }

    #[test]
    fn a_game_can_go_on_and_stop_early() {
        engine("knights", KNIGHTS);
        let found = call(
            "app.play.game",
            json!({
                "white": "knights", "black": "knights", "time": "OneMinute", "use_book": false,
                "moves": ["Nf3"], "max_moves": 3, "save": false,
            }),
        );
        assert_eq!(found["san"], json!(["Nf3", "Nf6", "Ng1"]));
        assert_eq!(
            (&found["result"], &found["id"]),
            (&json!("*"), &Value::Null)
        );
    }
}
