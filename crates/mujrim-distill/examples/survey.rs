//! Reads the first chunks of a binpack and prints what they hold.
//! Usage: survey <file> [chunks]

use std::fs::File;
use std::path::Path;
use std::time::Instant;

use mujrim_distill::binpack;

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: survey <file> [chunks]")?;
    let most = args.next().map_or(Ok(100), |count| count.parse());
    let most: usize = most.map_err(|error| format!("chunks: {error}"))?;
    let chunks = binpack::chunks(Path::new(&path)).map_err(|error| error.to_string())?;
    let file = File::open(&path).map_err(|error| error.to_string())?;

    let (mut positions, mut bytes, mut content) = (0u64, 0u64, Vec::new());
    let (mut results, mut noisy, mut checks) = ([0u64; 3], 0u64, 0u64);
    let mut pieces = [0u64; 33];
    let mut scores = [0u64; 8];
    let start = Instant::now();
    let step = (chunks.len() / most).max(1);
    for &chunk in chunks.iter().step_by(step).take(most) {
        binpack::read(&file, chunk, &mut content).map_err(|error| error.to_string())?;
        bytes += u64::from(chunk.len);
        binpack::decode(&content, |sample| {
            positions += 1;
            results[(sample.result + 1) as usize] += 1;
            noisy += u64::from(sample.mv.is_noisy());
            checks += u64::from(sample.position.in_check());
            pieces[sample.position.occupied().count_ones() as usize] += 1;
            let size = u32::from(sample.score.unsigned_abs());
            scores[(size / 50 + 1).ilog2().min(7) as usize] += 1;
        })?;
    }
    let seconds = start.elapsed().as_secs_f64();
    let share = |count: u64| 100.0 * count as f64 / positions as f64;
    println!("{} chunks in the file, {} read", chunks.len(), most);
    println!(
        "{positions} positions, {:.2} bytes each, {:.1} million a second",
        bytes as f64 / positions as f64,
        positions as f64 / seconds / 1e6
    );
    println!("lost, drawn, won: {:.1?} %", results.map(share));
    println!(
        "captures {:.1} %, in check {:.1} %",
        share(noisy),
        share(checks)
    );
    println!("by pieces: {:.1?}", pieces.map(share));
    println!("by score, doubling from 50: {:.1?}", scores.map(share));
    Ok(())
}
