//! Move generation speed: `cargo run --release -p mujrim-position --example perft -- [depth] [fen]`

use std::time::Instant;

use mujrim_position::{Position, STARTPOS};

fn main() {
    let mut arguments = std::env::args().skip(1);
    let depth = arguments
        .next()
        .and_then(|depth| depth.parse().ok())
        .unwrap_or(6);
    let fen = arguments.collect::<Vec<_>>().join(" ");
    let fen = if fen.is_empty() { STARTPOS } else { &fen };
    match Position::from_fen(fen) {
        Ok(position) => {
            let started = Instant::now();
            let nodes = position.perft(depth);
            let seconds = started.elapsed().as_secs_f64();
            println!("{nodes} positions, {:.0} M/s", nodes as f64 / seconds / 1e6);
        }
        Err(error) => eprintln!("{error}"),
    }
}
