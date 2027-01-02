use mujrim_protocols::{EngineOptions, EngineSession, ProtocolKind, SearchRequest, catalog};
use position::{Position, STARTPOS};
use serde_json::{Value, json};

use crate::agent_tools::tool::{AgentTool, AgentToolSpec};

pub fn tools() -> Vec<Box<dyn AgentTool>> {
    vec![Box::new(AnalyzeTool), Box::new(PerftTool)]
}

struct AnalyzeTool;

impl AgentTool for AnalyzeTool {
    fn spec(&self) -> AgentToolSpec {
        AgentToolSpec {
            name: "engine.analyze",
            domain: "engine",
            description: "Analyze a position with mujrim-v60, or the engine you name, and return best move, score, depth, nodes, and PV.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "fen": { "type": "string" },
                    "engine": {
                        "type": "string",
                        "description": "An engine such as mujrim-ateed, or the path of a UCI engine."
                    },
                    "depth": { "type": "integer", "minimum": 1 },
                    "hash_mb": { "type": "integer", "minimum": 1 },
                    "threads": { "type": "integer", "minimum": 1 }
                },
                "additionalProperties": false
            }),
        }
    }

    fn call(&self, input: &Value) -> Result<Value, String> {
        let fen = optional_string(input, "fen")?;
        let depth = positive_i32(input, "depth", 10)?;
        let hash_mb = positive_i32(input, "hash_mb", 64)?;
        let threads = positive_i32(input, "threads", 1)?;

        let name = optional_string(input, "engine")?.unwrap_or(catalog::DEFAULT_MUJRIM_ENGINE_ID);
        let fen = fen.unwrap_or(STARTPOS);
        position_from(fen)?;

        let program = catalog::find_engine(name)?;
        let mut engine = EngineSession::spawn(&program, ProtocolKind::Uci)?;
        engine.configure(&EngineOptions {
            hash_mb: Some(hash_mb as usize),
            threads: Some(threads as usize),
            ..EngineOptions::default()
        })?;
        let result = engine.search(&SearchRequest::depth_only(fen.to_owned(), depth))?;
        Ok(json!({
            "best_move": result.best_move,
            "score_cp": result.score,
            "depth": result.depth,
            "nodes": result.nodes,
            "elapsed_ms": result.time_ms,
            "pv": result.pv
        }))
    }
}

struct PerftTool;

impl AgentTool for PerftTool {
    fn spec(&self) -> AgentToolSpec {
        AgentToolSpec {
            name: "engine.perft",
            domain: "engine",
            description: "Run perft for a position and return the total node count.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "fen": { "type": "string" },
                    "depth": { "type": "integer", "minimum": 1 }
                },
                "required": ["depth"],
                "additionalProperties": false
            }),
        }
    }

    fn call(&self, input: &Value) -> Result<Value, String> {
        let fen = optional_string(input, "fen")?;
        let depth = positive_u32(input, "depth", 1)?;

        let nodes = position_from(fen.unwrap_or(STARTPOS))?.perft(depth);
        Ok(json!({ "depth": depth, "nodes": nodes }))
    }
}

fn optional_string<'a>(input: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match input.get(key) {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(Some)
            .ok_or_else(|| format!("'{key}' must be a string")),
    }
}

fn positive_i32(input: &Value, key: &str, default: i32) -> Result<i32, String> {
    let Some(raw) = input.get(key) else {
        return Ok(default);
    };
    let value = raw
        .as_i64()
        .ok_or_else(|| format!("'{key}' must be an integer"))?;
    if !(1..=i32::MAX as i64).contains(&value) {
        return Err(format!("'{key}' must be between 1 and {}", i32::MAX));
    }
    Ok(value as i32)
}

fn positive_u32(input: &Value, key: &str, default: u32) -> Result<u32, String> {
    let Some(raw) = input.get(key) else {
        return Ok(default);
    };
    let value = raw
        .as_u64()
        .ok_or_else(|| format!("'{key}' must be an integer"))?;
    if value == 0 || value > u32::MAX as u64 {
        return Err(format!("'{key}' must be between 1 and {}", u32::MAX));
    }
    Ok(value as u32)
}

fn position_from(fen: &str) -> Result<Position, String> {
    Position::from_fen(fen).map_err(|error| format!("invalid FEN: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perft_depth_one_matches_startpos() {
        let tool = PerftTool;
        let out = tool.call(&json!({ "depth": 1 })).unwrap();
        assert_eq!(out["nodes"], 20);
    }

    #[test]
    fn analyze_names_what_is_wrong_before_it_starts_anything() {
        let error = |input: Value| AnalyzeTool.call(&input).unwrap_err();
        assert!(error(json!({ "engine": "no-such-engine" })).contains("no-such-engine"));
        assert!(error(json!({ "fen": "nothing" })).contains("invalid FEN"));
        assert!(error(json!({ "engine": 5 })).contains("must be a string"));
    }

    #[cfg(unix)]
    #[test]
    fn analyze_passes_on_what_the_engine_found() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("mujrim-analyze-{}", std::process::id()));
        std::fs::write(
            &path,
            "#!/bin/sh\nwhile read -r line; do case \"$line\" in\n\
             uci) echo uciok;; isready) echo readyok;; quit) exit;;\n\
             go*) echo \"info depth 3 score cp 17 nodes 99 time 5 pv e2e4 e7e5\"; \
             echo \"bestmove e2e4\";;\nesac; done\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = AnalyzeTool
            .call(&json!({ "depth": 3, "engine": path.to_str().unwrap() }))
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(out["best_move"], "e2e4");
        assert_eq!(out["score_cp"], 17);
        assert_eq!(out["depth"], 3);
        assert_eq!(out["nodes"], 99);
        assert_eq!(out["pv"], json!(["e2e4", "e7e5"]));
    }

    #[test]
    fn depth_validation_rejects_zero() {
        let tool = PerftTool;
        let err = tool.call(&json!({ "depth": 0 })).unwrap_err();
        assert!(err.contains("between 1"));
    }
}
