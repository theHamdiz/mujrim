//! The commands that play, analyze and measure. The engine is a program of its own for all of them.

use std::io::{self, Write};
use std::time::{Duration, Instant};

use mujrim_benchmarker::external::{ExternalBenchConfig, measure_startpos_nps, run_external_bench};
use mujrim_benchmarker::hardware::HardwareInfo;
use mujrim_benchmarker::suite::{bk_suite, format_nps};
use mujrim_protocols::SearchRequest;
use position::{Position, STARTPOS};
use types::{Board, Color};

use crate::backend::Backend;

const HASH_MB: usize = 64;

/// A game on the command line. The person has White.
pub fn play(backend: &Backend, depth: i32) -> Result<(), String> {
    let mut engine = backend.start(HASH_MB, 1)?;
    engine.new_game()?;
    let mut board = Board::new();
    let mut moves: Vec<String> = Vec::new();
    println!("You have White. Write moves as e2e4, and quit to stop.\n{board}");
    while !board.is_game_over() {
        if board.side_to_move == Color::White {
            print!("\nYour move: ");
            io::stdout().flush().ok();
            let mut input = String::new();
            let read = io::stdin().read_line(&mut input);
            let input = input.trim();
            if read.is_err() || read.is_ok_and(|read| read == 0) || input == "quit" {
                return Ok(());
            }
            if let Err(error) = make(&mut board, &mut moves, input) {
                println!("{error}");
                continue;
            }
        } else {
            let answer = engine.search(&SearchRequest {
                moves: moves.clone(),
                ..SearchRequest::depth_only(STARTPOS.to_owned(), depth)
            })?;
            make(&mut board, &mut moves, &answer.best_move)?;
            println!("\nThe engine plays {}", answer.best_move);
        }
        println!("{board}");
    }
    println!(
        "{}",
        match (board.is_checkmate(), board.side_to_move) {
            (true, Color::White) => "Checkmate. Black wins.",
            (true, Color::Black) => "Checkmate. White wins.",
            (false, _) => "The game is a draw.",
        }
    );
    Ok(())
}

/// Plays a move in UCI notation, or says which ones there are.
fn make(board: &mut Board, moves: &mut Vec<String>, name: &str) -> Result<(), String> {
    let legal = board.generate_legal_moves();
    let Some(&mv) = legal.iter().find(|mv| mv.to_uci() == name) else {
        let names: Vec<_> = legal.iter().map(|mv| mv.to_uci()).collect();
        return Err(format!(
            "{name:?} is not a move here. There are {}",
            names.join(", ")
        ));
    };
    board.make_move(mv);
    moves.push(name.to_owned());
    Ok(())
}

pub fn analyze(backend: &Backend, fen: &str, depth: i32) -> Result<(), String> {
    let board = Board::from_fen(fen).map_err(|error| format!("invalid FEN: {error}"))?;
    println!("{board}");
    let result = backend
        .start(HASH_MB, 1)?
        .search(&SearchRequest::depth_only(fen.to_owned(), depth))?;
    println!("Best move: {}", result.best_move);
    println!("Evaluation: {} cp", result.score);
    println!("Line: {}", result.pv.join(" "));
    Ok(())
}

/// Counts the positions after every sequence of `depth` moves.
pub fn perft(depth: u32, fen: Option<&str>) -> Result<(), String> {
    let fen = fen.unwrap_or(STARTPOS);
    let position = Position::from_fen(fen).map_err(|error| format!("invalid FEN: {error}"))?;
    println!("{fen}");
    for depth in 1..=depth {
        let started = Instant::now();
        let nodes = position.perft(depth);
        let took = started.elapsed().as_secs_f64();
        println!(
            "perft {depth}: {nodes} nodes in {took:.3} s ({} a second)",
            format_nps((nodes as f64 / took.max(1e-9)) as u64)
        );
    }
    Ok(())
}

/// Runs the Bratko-Kopec suite, each position to `depth` or for `time_ms`.
pub fn bench(backend: &Backend, depth: i32, time_ms: Option<u64>) -> Result<(), String> {
    /// Long enough for any position at the usual depths.
    const PATIENCE: Duration = Duration::from_secs(120);
    const HASH_MB: usize = 256;
    let hardware = HardwareInfo::detect();
    for line in hardware.display_lines() {
        println!("{line}");
    }
    println!();
    let config = ExternalBenchConfig {
        engine_path: backend.program().to_path_buf(),
        engine_args: backend.arguments().to_vec(),
        depth: if time_ms.is_some() { i32::MAX } else { depth },
        hash_mb: HASH_MB,
        threads: hardware.bench_threads(),
        memory_limit_mb: HASH_MB + 2048,
        time_per_position: Some(time_ms.map_or(PATIENCE, Duration::from_millis)),
        ..ExternalBenchConfig::default()
    };
    let summary = run_external_bench(&bk_suite(), &config)?;
    println!("\n{summary}");
    let speed = measure_startpos_nps(&config, Duration::from_secs(5))?;
    println!("  NPS (5s startpos): {}", format_nps(speed));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_legal_moves_are_played() {
        types::init();
        let mut board = Board::new();
        let mut moves = Vec::new();
        make(&mut board, &mut moves, "e2e4").unwrap();
        assert_eq!(moves, ["e2e4"]);
        let error = make(&mut board, &mut moves, "e4e5").unwrap_err();
        assert!(error.contains("e7e5"), "{error}");
        assert_eq!(moves.len(), 1);
        assert_eq!(board.side_to_move, Color::Black);
    }

    #[test]
    fn perft_refuses_what_is_no_position() {
        assert!(perft(1, Some("nothing")).is_err());
        assert!(perft(2, None).is_ok());
    }
}
