//! Engines without end on one position, as on the Analysis screen, until a time or depth.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::input::{input, tool};
use super::position::{Line, san_line, score_json};
use super::{Tool, engines, progress};
use crate::app_core::live_analysis::{EngineView, LiveAnalysis, Phase, Resources, agreement};
use crate::app_core::settings::AppSettings;

pub const TOOLS: &[Tool] = &[tool!(
    "app.analysis.run",
    Run,
    run,
    "Let one or several engines look at a position and return their best lines with scores. \
     Progress is written to the standard error.",
)];

input!(Run {
    /// Where the game began, as FEN. Default: the first position of a game.
    fen: Option<String>,
    /// The moves played since, in UCI or SAN.
    moves: Option<Vec<String>>,
    /// Names, file names or paths of engines. Default: the ones chosen in the app.
    engines: Option<Vec<String>>,
    /// How many of the best moves each engine shows, 1 to 5. Default: the setting of the app.
    lines: Option<usize>,
    /// Longest time in milliseconds. Default: 5000, or ten minutes with a depth.
    time_ms: Option<u64>,
    /// End when every engine has reached this depth.
    depth: Option<i32>,
    /// Hash table of each engine in MB. Default: the setting of the app.
    hash_mb: Option<i32>,
    /// Threads of each engine. Default: the setting of the app.
    threads: Option<i32>,
});

const MOST_LINES: usize = 5;
const LOOK_EVERY: Duration = Duration::from_millis(20);
const TELL_EVERY: Duration = Duration::from_millis(1_000);

fn run(input: Run) -> Result<Value, String> {
    let line = Line::new(input.fen, &input.moves.unwrap_or_default())?;
    let analysts = engines::analysts(input.engines)?;
    let config = engines::resources(input.hash_mb, input.threads);
    let lines = input
        .lines
        .unwrap_or_else(|| AppSettings::load().last.analysis_lines.max(1) as usize)
        .clamp(1, MOST_LINES);
    let limit = Duration::from_millis(input.time_ms.unwrap_or(match input.depth {
        Some(_) => 600_000,
        None => 5_000,
    }));
    let resources = Resources {
        hash_mb: config.hash_mb as usize,
        threads: config.threads as usize,
        lines,
    };
    let analysis = LiveAnalysis::start(analysts, resources, line.board.to_fen());
    let (mut version, mut views) = (0, Vec::new());
    // The time begins when the engines think, not while they load.
    let (mut begun, mut told) = (None, Instant::now());
    loop {
        if let Some((now, news)) = analysis.news(version) {
            (version, views) = (now, news);
        }
        if !views.iter().any(|view| view.phase == Phase::Starting) {
            begun.get_or_insert_with(Instant::now);
        }
        let done = views.iter().all(|view| match view.phase {
            Phase::Starting => false,
            Phase::Thinking => input.depth.is_some_and(|depth| view.depth() >= depth),
            Phase::Finished | Phase::Failed(_) => true,
        });
        if done || begun.is_some_and(|begun: Instant| begun.elapsed() >= limit) {
            break;
        }
        if told.elapsed() >= TELL_EVERY {
            told = Instant::now();
            for view in &views {
                progress(&json!({
                    "engine": view.name,
                    "depth": view.depth(),
                    "nodes_per_second": view.nps,
                    "best": view.lines.first().map(|best| line_json(&line, best.score, &best.moves)),
                }));
            }
        }
        std::thread::sleep(LOOK_EVERY);
    }
    drop(analysis);
    if let [
        EngineView {
            phase: Phase::Failed(reason),
            name,
            ..
        },
    ] = views.as_slice()
    {
        return Err(format!("{name} does not work: {reason}"));
    }
    let found = views
        .iter()
        .map(|view| {
            let lines = view.lines.iter().map(|one| {
                let mut shown = line_json(&line, one.score, &one.moves);
                shown["depth"] = one.depth.into();
                shown
            });
            let error = match &view.phase {
                Phase::Failed(reason) => Some(reason),
                _ => None,
            };
            json!({
                "engine": view.name,
                "error": error,
                "depth": view.depth(),
                "nodes_per_second": view.nps,
                "lines": lines.collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "fen": line.board.to_fen(),
        "result": line.ending().map(|(result, _)| result),
        "engines": found,
        "agreement": agreement(&views),
        "hash_mb": config.hash_mb,
        "threads": config.threads,
    }))
}

fn line_json(line: &Line, score: i32, moves: &[String]) -> Value {
    json!({
        "score_for_white": score_json(score),
        "uci": moves,
        "san": san_line(&line.board, moves),
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};
    use crate::app_core::storage::test_support::engine;

    const TWO_LINES: &str = r#"while read -r line; do case "$line" in
uci) echo "option name MultiPV type spin default 1 min 1 max 9"; echo uciok;;
isready) echo readyok;;
go*) echo "info depth 9 multipv 1 score cp 30 nodes 9 nps 900 pv e7e5 g1f3"
echo "info depth 9 multipv 2 score cp 10 nodes 9 nps 900 pv c7c5";;
stop) echo "bestmove e7e5";;
quit) exit 0;;
esac; done"#;

    #[test]
    fn engines_look_at_a_position_until_the_depth() {
        engine("thinker", TWO_LINES);
        let found = call(
            "app.analysis.run",
            json!({ "moves": ["e4"], "engines": ["thinker"], "lines": 2, "depth": 9 }),
        );
        let lines = &found["engines"][0]["lines"];
        assert_eq!(lines[0]["san"], json!(["e5", "Nf3"]));
        assert_eq!(
            lines[0]["score_for_white"]["centipawns"], -30,
            "Black is to move"
        );
        assert_eq!(lines[1]["san"], json!(["c5"]));
    }

    #[test]
    fn a_time_ends_it_too_and_a_broken_engine_is_named() {
        engine("thinker", TWO_LINES);
        engine("broken", "exit 1");
        let begun = Instant::now();
        let found = call(
            "app.analysis.run",
            json!({ "engines": ["thinker", "broken"], "moves": ["e4"], "time_ms": 100 }),
        );
        assert!(begun.elapsed() < Duration::from_secs(60));
        assert_eq!(found["engines"][0]["error"], Value::Null);
        assert!(found["engines"][1]["error"].is_string());
        let error = refused("app.analysis.run", json!({ "engines": ["broken"] }));
        assert!(error.contains("does not work"), "{error}");
    }
}
