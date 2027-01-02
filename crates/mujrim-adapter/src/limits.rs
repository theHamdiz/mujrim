use std::time::Duration;

/// Time kept back for a move to reach the interface, unless it asks for more.
pub const MOVE_OVERHEAD: Duration = Duration::from_millis(10);

/// Remaining time and increment of the side to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    pub remaining: Duration,
    pub increment: Duration,
}

/// What a `go` command allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    pub depth: Option<u32>,
    pub nodes: Option<u64>,
    pub move_time: Option<Duration>,
    pub white: Option<Clock>,
    pub black: Option<Clock>,
    pub moves_to_go: Option<u32>,
    /// Hold the answer until the interface asks for it.
    pub until_stopped: bool,
    /// The opponent is still thinking, and the position is the one expected.
    pub pondering: bool,
    /// Stop when a mate in this many moves is found.
    pub mate: Option<u32>,
    /// Only these first moves count, unless the list is empty.
    pub search_moves: Vec<String>,
    /// Time lost between a decision and its arrival at the interface.
    pub overhead: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            depth: None,
            nodes: None,
            move_time: None,
            white: None,
            black: None,
            moves_to_go: None,
            until_stopped: false,
            pondering: false,
            mate: None,
            search_moves: Vec::new(),
            overhead: MOVE_OVERHEAD,
        }
    }
}

/// Such as `e2e4`, `a7a8q`, and `N@f3` for a piece that is dropped.
fn looks_like_a_move(word: &str) -> bool {
    match word.as_bytes() {
        [b'A'..=b'Z', b'@', b'a'..=b'h', b'1'..=b'8'] => true,
        [
            b'a'..=b'h',
            b'1'..=b'8',
            b'a'..=b'h',
            b'1'..=b'8',
            rest @ ..,
        ] => rest.len() < 2,
        _ => false,
    }
}

impl Limits {
    /// Reads the words after `go`. Unknown words and unreadable numbers are
    /// skipped, as the protocol asks.
    pub fn parse<'a>(words: impl IntoIterator<Item = &'a str>) -> Self {
        let mut limits = Self::default();
        let mut time = [None; 2];
        let mut increment = [Duration::ZERO; 2];
        let mut words = words.into_iter().peekable();
        while let Some(word) = words.next() {
            match word {
                "infinite" => limits.until_stopped = true,
                "ponder" => limits.pondering = true,
                "searchmoves" => {
                    while let Some(mv) = words.next_if(|word| looks_like_a_move(word)) {
                        limits.search_moves.push(mv.to_owned());
                    }
                }
                _ => {}
            }
            let Some(value) = words.peek().and_then(|word| word.parse::<i64>().ok()) else {
                continue;
            };
            // Interfaces send negative clocks after a flag fall.
            let value = value.max(0) as u64;
            let duration = Duration::from_millis(value);
            match word {
                "depth" => limits.depth = Some(value.clamp(1, u32::MAX.into()) as u32),
                "mate" => limits.mate = Some(value.clamp(1, 1_000) as u32),
                "nodes" => limits.nodes = Some(value),
                "movetime" => limits.move_time = Some(duration),
                "wtime" => time[0] = Some(duration),
                "btime" => time[1] = Some(duration),
                "winc" => increment[0] = duration,
                "binc" => increment[1] = duration,
                "movestogo" => limits.moves_to_go = Some(value.clamp(1, 1_000) as u32),
                _ => continue,
            }
            words.next();
        }
        let clock = |side: usize| {
            time[side].map(|remaining| Clock {
                remaining,
                increment: increment[side],
            })
        };
        limits.white = clock(0);
        limits.black = clock(1);
        limits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Limits {
        Limits::parse(text.split_whitespace())
    }

    #[test]
    fn a_clock_needs_time_but_not_an_increment() {
        let limits = parse("wtime 5000 btime -20 winc 50 movestogo 12");
        assert_eq!(
            limits.white,
            Some(Clock {
                remaining: Duration::from_secs(5),
                increment: Duration::from_millis(50)
            })
        );
        assert_eq!(limits.black.unwrap().remaining, Duration::ZERO);
        assert_eq!(limits.moves_to_go, Some(12));
        assert_eq!(parse("winc 50").white, None);
    }

    #[test]
    fn unreadable_words_do_not_swallow_the_next_limit() {
        let limits = parse("depth nodes 700 mystery 3 movetime 40");
        assert_eq!(limits.depth, None);
        assert_eq!(limits.nodes, Some(700));
        assert_eq!(limits.move_time, Some(Duration::from_millis(40)));
    }

    #[test]
    fn infinite_and_ponder_hold_the_answer() {
        assert!(parse("infinite").until_stopped);
        let ponder = parse("ponder wtime 1000 btime 1000");
        assert!(ponder.pondering && !ponder.until_stopped && ponder.white.is_some());
        assert!(!parse("depth 0").until_stopped);
        assert_eq!(parse("depth 0").depth, Some(1));
    }

    #[test]
    fn chosen_moves_end_where_the_next_limit_begins() {
        let limits = parse("searchmoves e2e4 a7a8q N@f3 depth 5 mate 3");
        assert_eq!(limits.search_moves, ["e2e4", "a7a8q", "N@f3"]);
        assert_eq!((limits.depth, limits.mate), (Some(5), Some(3)));
        assert!(parse("searchmoves infinite").until_stopped);
    }
}
