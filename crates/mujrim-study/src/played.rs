//! What people play in the opening and how it goes for them, counted from a month of rated games
//! that Lichess gives away under CC0 (<https://database.lichess.org>).
//! `examples/learning_data.rs` makes the file.

use types::Board;

use crate::packed::{PackedMove, place_key};

static BYTES: &[u8] = include_bytes!("played.bin");

const MAGIC: &[u8; 8] = b"MJPLY001";
const HEADER_BYTES: usize = 16;
/// Key of the position and where its moves begin.
const PLACE_BYTES: usize = 12;
/// Move, games, and the share of White's wins and of draws in percent.
const MOVE_BYTES: usize = 8;

/// A move of a position with the results of its games.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Played {
    pub mv: PackedMove,
    pub games: u32,
    /// Percent of the games that White won.
    pub white: u8,
    /// Percent of the games that were drawn.
    pub draws: u8,
}

impl Played {
    /// What White scores, in percent.
    pub const fn score(&self) -> u8 {
        self.white + self.draws / 2
    }

    pub const fn black(&self) -> u8 {
        100u8.saturating_sub(self.white).saturating_sub(self.draws)
    }
}

/// Counted positions that are open for reading.
struct Table<'a> {
    places: &'a [[u8; PLACE_BYTES]],
    moves: &'a [[u8; MOVE_BYTES]],
}

impl<'a> Table<'a> {
    fn read(bytes: &'a [u8]) -> Option<Self> {
        let header = bytes.get(..HEADER_BYTES).filter(|h| h[..8] == *MAGIC)?;
        let count = u32::from_le_bytes(header[8..12].try_into().ok()?) as usize;
        let (places, moves) =
            bytes[HEADER_BYTES..].split_at_checked(count.checked_mul(PLACE_BYTES)?)?;
        let (places, _) = places.as_chunks();
        let (moves, rest) = moves.as_chunks();
        rest.is_empty().then_some(Self { places, moves })
    }

    fn start(&self, place: usize) -> usize {
        self.places.get(place).map_or(self.moves.len(), |place| {
            u32::from_le_bytes(place[8..].try_into().expect("four bytes")) as usize
        })
    }

    fn of(&self, key: u64) -> impl Iterator<Item = Played> + use<'a> {
        let key_of =
            |place: &[u8; PLACE_BYTES]| u64::from_le_bytes(place[..8].try_into().expect("eight"));
        let moves = match self.places.binary_search_by_key(&key, key_of) {
            Ok(at) => self.moves.get(self.start(at)..self.start(at + 1)),
            Err(_) => None,
        };
        moves.unwrap_or_default().iter().map(|bytes| Played {
            mv: PackedMove::from_bits(u16::from_le_bytes([bytes[0], bytes[1]])),
            games: u32::from_le_bytes(bytes[2..6].try_into().expect("four bytes")),
            white: bytes[6],
            draws: bytes[7],
        })
    }
}

/// The moves that were played here, the most frequent one first. A pawn that may only sometimes
/// be taken in passing shares its position with one that may not, so illegal moves are left out.
pub fn moves(board: &Board) -> impl Iterator<Item = Played> + use<> {
    let table = Table::read(BYTES).expect("the counted games are tested");
    let legal = board
        .clone()
        .generate_legal_moves()
        .iter()
        .map(|mv| PackedMove::new(*mv))
        .collect::<Vec<_>>();
    let is_chess = board.game().is_none();
    table
        .of(place_key(board))
        .filter(move |_| is_chess)
        .filter(move |played| legal.contains(&played.mv))
}

/// How many games came to this position, and what White scored in them, in percent.
pub fn standing(board: &Board) -> Option<(u32, u8)> {
    let (games, points) = moves(board).fold((0u64, 0u64), |(games, points), played| {
        let count = u64::from(played.games);
        (games + count, points + count * u64::from(played.score()))
    });
    let score = points.checked_div(games)?;
    Some((u32::try_from(games).ok()?, u8::try_from(score).ok()?))
}

/// Writes counted positions, given as key and moves.
pub fn write(places: &mut [(u64, Vec<Played>)]) -> Vec<u8> {
    places.sort_unstable_by_key(|(key, _)| *key);
    let count = places.iter().map(|(_, moves)| moves.len()).sum::<usize>();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&(places.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&(count as u32).to_le_bytes());
    let mut start = 0u32;
    for (key, moves) in &*places {
        bytes.extend_from_slice(&key.to_le_bytes());
        bytes.extend_from_slice(&start.to_le_bytes());
        start += moves.len() as u32;
    }
    for (_, moves) in places {
        moves.sort_by_key(|played| (std::cmp::Reverse(played.games), played.mv));
        for played in moves {
            bytes.extend_from_slice(&played.mv.bits().to_le_bytes());
            bytes.extend_from_slice(&played.games.to_le_bytes());
            bytes.extend_from_slice(&[played.white, played.draws]);
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opening::START_FEN;

    fn board(moves: &str) -> Board {
        types::init();
        let mut board = Board::from_fen(START_FEN).expect("a position");
        for uci in moves.split_whitespace() {
            let mv = crate::pgn::resolve_uci(&board, uci).expect("a legal move");
            board.make_move(mv);
        }
        board
    }

    #[test]
    fn a_position_has_the_games_of_all_its_moves() {
        let (games, score) = standing(&board("e2e4 e7e5")).expect("games");
        assert!(
            games > 10_000 && (40..=60).contains(&score),
            "{games} {score}"
        );
        assert_eq!(standing(&board("a2a3 h7h6 a3a4 h6h5 a1a3 h8h6 a3h3")), None);
    }

    #[test]
    fn what_was_written_is_found_again() {
        let played = |mv, games| Played {
            mv: PackedMove::from_bits(mv),
            games,
            white: 50,
            draws: 20,
        };
        let mut places = [
            (9, vec![played(1, 5), played(2, 70)]),
            (3, vec![played(3, 8)]),
        ];
        let bytes = write(&mut places);
        let table = Table::read(&bytes).expect("a table");
        assert_eq!(table.of(3).collect::<Vec<_>>(), [played(3, 8)]);
        assert_eq!(
            table.of(9).collect::<Vec<_>>(),
            [played(2, 70), played(1, 5)]
        );
        assert_eq!(table.of(4).count(), 0);
        assert!(Table::read(&bytes[1..]).is_none());
        assert!(Table::read(&bytes[..bytes.len() - 1]).is_none());
    }

    #[test]
    fn counted_moves_are_legal_and_their_shares_add_up() {
        let mut open = vec![(board(""), 0)];
        let mut seen = 0;
        while let Some((board, ply)) = open.pop() {
            let mut before = u32::MAX;
            for played in moves(&board) {
                let mv = played.mv.find(&board).expect("a legal move");
                assert!(played.games <= before);
                before = played.games;
                assert_eq!(
                    u32::from(played.white) + u32::from(played.draws) + u32::from(played.black()),
                    100
                );
                seen += 1;
                if ply < 6 {
                    let mut after = board.clone();
                    after.make_move(mv);
                    open.push((after, ply + 1));
                }
            }
        }
        assert!(seen > 2_000, "{seen}");
    }

    #[test]
    fn the_main_lines_are_known() {
        let first = moves(&board("")).next().expect("a move");
        assert_eq!(first.mv.to_string(), "e2e4");
        assert!((45..60).contains(&first.score()), "{}", first.score());
        assert!(moves(&board("e2e4 c7c5 g1f3 d7d6 d2d4 c5d4 f3d4 g8f6 b1c3")).count() >= 3);
        assert_eq!(
            moves(&board("a2a4 a7a5 h2h4 h7h5 b1a3 b8a6 g1h3 g8h6")).count(),
            0
        );
    }
}
