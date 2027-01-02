//! Makes the files that Learn reads from the open data of Lichess.
//!
//! ```text
//! zstd -dc lichess_db_puzzle.csv.zst | learning_data puzzles src/puzzles.bin
//! tail -qn +2 a.tsv b.tsv c.tsv d.tsv e.tsv | learning_data names src/openings.tsv
//! zstd -dc lichess_db_standard_rated_2014-06.pgn.zst | learning_data played src/played.bin
//! ```

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};

use mujrim_study::opening::START_FEN;
use mujrim_study::packed::{PackedMove, place_key};
use mujrim_study::pgn::resolve_uci;
use mujrim_study::played::{self, Played};
use mujrim_study::puzzles::{NO_OPENING, Puzzles, Record, Theme};
use types::Board;

type Failure = Box<dyn std::error::Error>;

fn main() -> Result<(), Failure> {
    types::init();
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let [kind, path] = &arguments[..] else {
        return Err("usage: learning_data puzzles|names|played <file>".into());
    };
    let input = BufReader::with_capacity(1 << 20, std::io::stdin());
    let bytes = match kind.as_str() {
        "puzzles" => puzzles(input)?,
        "names" => names(input)?,
        "played" => games(input)?,
        other => return Err(format!("unknown kind {other}").into()),
    };
    eprintln!("{} bytes", bytes.len());
    std::fs::write(path, bytes)?;
    Ok(())
}

/// Puzzles that stay for each theme in each band of 200 points, and for each opening.
const FOR_A_THEME: usize = 34;
const FOR_AN_OPENING: usize = 90;
/// An opening needs this many good puzzles to be offered.
const PUZZLES_OF_AN_OPENING: usize = 3_000;

fn puzzles(input: impl BufRead) -> Result<Vec<u8>, Failure> {
    let mut rows = Vec::new();
    for line in input.lines().skip(1) {
        let line = line?;
        let field = line.split(',').collect::<Vec<_>>();
        let number = |at: usize| field[at].parse::<i32>().unwrap_or(0);
        let (rating, deviation, liked, tried) = (number(3), number(4), number(5), number(6));
        if (500..2_900).contains(&rating) && deviation <= 90 && liked >= 90 && tried >= 300 {
            rows.push(line);
        }
    }
    // An order that has nothing to do with the puzzles.
    rows.sort_by_cached_key(|line| mixed(line.as_bytes()));
    eprintln!("{} good puzzles", rows.len());

    let tag = |line: &str| {
        let tags = line.split(',').nth(9).unwrap_or("");
        tags.split(' ').next().unwrap_or("").to_owned()
    };
    // Looking a name up is slow, and there are far fewer tags than puzzles.
    let mut names = HashMap::<String, String>::new();
    for line in &rows {
        names.entry(tag(line)).or_insert_with_key(|tag| named(tag));
    }
    let family = |line: &str| names.get(&tag(line)).cloned();
    let mut families = HashMap::<String, usize>::new();
    for name in rows
        .iter()
        .filter_map(|line| family(line))
        .filter(|name| !name.is_empty())
    {
        *families.entry(name).or_default() += 1;
    }
    let mut openings = families
        .into_iter()
        .filter(|(_, count)| *count >= PUZZLES_OF_AN_OPENING)
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    openings.sort();

    let mut records = Vec::new();
    for line in &rows {
        let opening = family(line)
            .and_then(|name| openings.iter().position(|known| *known == name))
            .map_or(NO_OPENING, |at| at as u16);
        records.extend(puzzle(line, opening));
    }
    let band = |record: &Record| usize::from(record.rating / 200);
    let mut frequency = [0usize; 64];
    for record in &records {
        for theme in Theme::of(record.themes) {
            frequency[theme.bit().trailing_zeros() as usize] += 1;
        }
    }
    let mut themes = Theme::all().collect::<Vec<_>>();
    themes.sort_by_key(|theme| frequency[theme.bit().trailing_zeros() as usize]);
    let mut kept = vec![false; records.len()];
    // Rare themes choose first, so that frequent ones are mostly filled by then.
    for theme in themes {
        let mut full = [0; 16];
        for (record, kept) in records.iter().zip(&kept) {
            if *kept && record.themes & theme.bit() != 0 {
                full[band(record)] += 1;
            }
        }
        for (record, kept) in records.iter().zip(&mut kept) {
            if !*kept && record.themes & theme.bit() != 0 && full[band(record)] < FOR_A_THEME {
                *kept = true;
                full[band(record)] += 1;
            }
        }
    }
    let mut full = vec![0; openings.len()];
    for wanted in [true, false] {
        for (record, kept) in records.iter().zip(&mut kept) {
            let Some(full) = full.get_mut(usize::from(record.opening)) else {
                continue;
            };
            if *kept == wanted && (wanted || *full < FOR_AN_OPENING) {
                *kept = true;
                *full += 1;
            }
        }
    }
    let mut chosen = records
        .into_iter()
        .zip(kept)
        .filter_map(|(record, kept)| kept.then_some(record))
        .collect::<Vec<_>>();
    eprintln!("{} puzzles, {} openings", chosen.len(), openings.len());
    Ok(Puzzles::write(&openings, &mut chosen))
}

/// The name of an opening that Lichess wrote as in "Queens_Gambit_Declined".
fn named(tag: &str) -> String {
    let squeezed = |name: &str| {
        name.replace(['\'', ',', '.', ' ', '_', '-'], "")
            .to_lowercase()
    };
    let wanted = squeezed(tag);
    mujrim_study::names::all()
        .iter()
        .map(|named| named.family())
        .find(|family| squeezed(family) == wanted)
        .map_or_else(|| tag.replace('_', " "), str::to_owned)
}

fn puzzle(line: &str, opening: u16) -> Option<Record> {
    let field = line.split(',').collect::<Vec<_>>();
    let mut board = Board::from_fen(field[1]).ok()?;
    let mut moves = field[2].split(' ');
    // The first move is the one that made the puzzle.
    let mv = resolve_uci(&board, moves.next()?)?;
    board.make_move(mv);
    let start = board.clone();
    let mut solution = Vec::new();
    for uci in moves {
        let mv = resolve_uci(&board, uci)?;
        solution.push(mv);
        board.make_move(mv);
    }
    let themes = field[7]
        .split(' ')
        .filter_map(Theme::at_lichess)
        .fold(0, |bits, theme| bits | theme.bit());
    let id = field[0].as_bytes().try_into().ok()?;
    if themes == 0 {
        return None;
    }
    Record::new(
        id,
        &start,
        &solution,
        field[3].parse().ok()?,
        themes,
        opening,
    )
}

fn mixed(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte))
            .wrapping_mul(0x100_0000_01b3)
            .rotate_left(23)
    })
}

fn names(input: impl BufRead) -> Result<Vec<u8>, Failure> {
    let mut rows = Vec::new();
    for line in input.lines() {
        let line = line?;
        let field = line.split('\t').collect::<Vec<_>>();
        let [eco, name, moves] = field[..] else {
            return Err(format!("not a row: {line}").into());
        };
        let mut board = Board::from_fen(START_FEN)?;
        let mut played = Vec::new();
        for san in moves.split(' ').filter(|word| !word.ends_with('.')) {
            let mv = resolve_uci(&board, san).ok_or_else(|| format!("{name}: {san}"))?;
            board.make_move(mv);
            played.push(mv.to_uci());
        }
        rows.push((
            eco.to_owned(),
            name.to_owned(),
            played.join(" "),
            place_key(&board),
        ));
    }
    rows.sort();
    let mut seen = std::collections::HashSet::new();
    let mut text = Vec::new();
    for (eco, name, moves, key) in rows {
        if seen.insert(key) {
            writeln!(text, "{key:016x}\t{eco}\t{name}\t{moves}")?;
        }
    }
    eprintln!("{} names", seen.len());
    Ok(text)
}

/// Both players have at least this rating.
const PLAYERS: u32 = 1_600;
const PLIES: usize = 24;
/// Rarer positions and moves are left out.
const GAMES_OF_A_POSITION: u32 = 60;
const GAMES_OF_A_MOVE: u32 = 4;

/// Games, White's wins and draws.
type Results = [u32; 3];

fn games(input: impl BufRead) -> Result<Vec<u8>, Failure> {
    let mut counted = HashMap::<(u64, PackedMove), Results>::new();
    let start = Board::from_fen(START_FEN)?;
    let (mut result, mut strong, mut used) = (None, true, 0u32);
    for line in input.lines() {
        let line = line?;
        if let Some(tag) = line.strip_prefix('[') {
            let (name, value) = tag.split_once(' ').unwrap_or((tag, ""));
            let value = value.trim_end_matches(']').trim_matches('"');
            match name {
                "Event" => (result, strong) = (None, !value.contains("Bullet")),
                "WhiteElo" | "BlackElo" => {
                    strong &= value.parse::<u32>().is_ok_and(|rating| rating >= PLAYERS);
                }
                "Result" => {
                    result = match value {
                        "1-0" => Some([1, 1, 0]),
                        "0-1" => Some([1, 0, 0]),
                        "1/2-1/2" => Some([1, 0, 1]),
                        _ => None,
                    };
                }
                _ => {}
            }
            continue;
        }
        let Some(result) = result.filter(|_| strong && !line.is_empty()) else {
            continue;
        };
        used += 1;
        let mut board = start.clone();
        let mut noted = false;
        let words = line.split(' ').filter(|word| {
            let inside = noted || word.starts_with('{');
            noted = inside && !word.ends_with('}');
            !inside && !word.ends_with('.')
        });
        for san in words.take(PLIES) {
            let Some(mv) = resolve_uci(&board, san) else {
                break;
            };
            let sums = counted
                .entry((place_key(&board), PackedMove::new(mv)))
                .or_default();
            for (sum, one) in sums.iter_mut().zip(result) {
                *sum += one;
            }
            board.make_move(mv);
        }
    }
    eprintln!("{used} games");
    let mut places = HashMap::<u64, Vec<Played>>::new();
    for ((key, mv), [games, white, draws]) in counted {
        let percent = |part: u32| ((part * 100 + games / 2) / games) as u8;
        places.entry(key).or_default().push(Played {
            mv,
            games,
            white: percent(white),
            draws: percent(draws).min(100 - percent(white)),
        });
    }
    let mut places = places
        .into_iter()
        .filter(|(_, moves)| {
            moves.iter().map(|played| played.games).sum::<u32>() >= GAMES_OF_A_POSITION
        })
        .collect::<Vec<_>>();
    for (_, moves) in &mut places {
        moves.retain(|played| played.games >= GAMES_OF_A_MOVE);
    }
    places.retain(|(_, moves)| !moves.is_empty());
    eprintln!("{} positions", places.len());
    Ok(played::write(&mut places))
}
