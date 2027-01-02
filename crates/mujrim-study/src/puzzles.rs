//! Puzzle collections: positions from real games with one good way to go on.
//!
//! The app brings a selection of the puzzles that Lichess gives away under CC0
//! (<https://database.lichess.org>). `examples/learning_data.rs` makes the file.
//!
//! A collection is a header, the names of the openings, and one record of 64 bytes for each
//! puzzle, ordered by rating. Nothing is read before it is asked for.

use std::ops::RangeInclusive;
use std::sync::OnceLock;

use types::{Color, Move};

use crate::packed::{self, POSITION_BYTES, PackedMove};
use crate::training::Puzzle;

static BUNDLED: &[u8] = include_bytes!("puzzles.bin");

const MAGIC: &[u8; 8] = b"MJPUZ001";
const HEADER_BYTES: usize = 16;
pub const RECORD_BYTES: usize = 64;
/// Moves of the longest solution.
pub const MOST_MOVES: usize = 11;
/// The opening of a puzzle that does not name one.
pub const NO_OPENING: u16 = u16::MAX;

/// What a theme is about. They are listed by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Tactics,
    Mates,
    Endgames,
    Stage,
}

impl Group {
    pub const ALL: [Self; 4] = [Self::Tactics, Self::Mates, Self::Endgames, Self::Stage];
}

/// One of `THEMES`, by its place there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Theme(u8);

/// Saved under its name, which stays when the places change.
impl serde::Serialize for Theme {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> serde::Deserialize<'de> for Theme {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Self::named(&name)
            .ok_or_else(|| serde::de::Error::custom(format!("there is no theme '{name}'")))
    }
}

/// Group, name, and name at Lichess. The place is the bit in a record: only add at the end.
#[rustfmt::skip]
const THEMES: [(Group, &str, &str); 63] = [
    (Group::Tactics, "fork", "fork"),
    (Group::Tactics, "pin", "pin"),
    (Group::Tactics, "skewer", "skewer"),
    (Group::Tactics, "discovered attack", "discoveredAttack"),
    (Group::Tactics, "discovered check", "discoveredCheck"),
    (Group::Tactics, "double check", "doubleCheck"),
    (Group::Tactics, "hanging piece", "hangingPiece"),
    (Group::Tactics, "trapped piece", "trappedPiece"),
    (Group::Tactics, "removing the defender", "capturingDefender"),
    (Group::Tactics, "deflection", "deflection"),
    (Group::Tactics, "attraction", "attraction"),
    (Group::Tactics, "clearance", "clearance"),
    (Group::Tactics, "interference", "interference"),
    (Group::Tactics, "intermezzo", "intermezzo"),
    (Group::Tactics, "X-ray attack", "xRayAttack"),
    (Group::Tactics, "sacrifice", "sacrifice"),
    (Group::Tactics, "quiet move", "quietMove"),
    (Group::Tactics, "defensive move", "defensiveMove"),
    (Group::Tactics, "zugzwang", "zugzwang"),
    (Group::Tactics, "advanced pawn", "advancedPawn"),
    (Group::Tactics, "promotion", "promotion"),
    (Group::Tactics, "underpromotion", "underPromotion"),
    (Group::Tactics, "en passant", "enPassant"),
    (Group::Tactics, "castling", "castling"),
    (Group::Tactics, "exposed king", "exposedKing"),
    (Group::Tactics, "attack on f2 or f7", "attackingF2F7"),
    (Group::Tactics, "king's side attack", "kingsideAttack"),
    (Group::Tactics, "queen's side attack", "queensideAttack"),
    (Group::Mates, "mate in 1", "mateIn1"),
    (Group::Mates, "mate in 2", "mateIn2"),
    (Group::Mates, "mate in 3", "mateIn3"),
    (Group::Mates, "mate in 4", "mateIn4"),
    (Group::Mates, "mate in 5 or more", "mateIn5"),
    (Group::Mates, "back rank mate", "backRankMate"),
    (Group::Mates, "smothered mate", "smotheredMate"),
    (Group::Mates, "Anastasia's mate", "anastasiaMate"),
    (Group::Mates, "Arabian mate", "arabianMate"),
    (Group::Mates, "Boden's mate", "bodenMate"),
    (Group::Mates, "double bishop mate", "doubleBishopMate"),
    (Group::Mates, "dovetail mate", "dovetailMate"),
    (Group::Mates, "hook mate", "hookMate"),
    (Group::Mates, "kill box mate", "killBoxMate"),
    (Group::Mates, "Vuković mate", "vukovicMate"),
    (Group::Mates, "Pillsbury's mate", "pillsburysMate"),
    (Group::Mates, "opera mate", "operaMate"),
    (Group::Mates, "Morphy's mate", "morphysMate"),
    (Group::Mates, "epaulette mate", "epauletteMate"),
    (Group::Mates, "corner mate", "cornerMate"),
    (Group::Mates, "swallow's tail mate", "swallowstailMate"),
    (Group::Mates, "triangle mate", "triangleMate"),
    (Group::Mates, "blind swine mate", "blindSwineMate"),
    (Group::Mates, "Balestra mate", "balestraMate"),
    (Group::Endgames, "pawn endgame", "pawnEndgame"),
    (Group::Endgames, "knight endgame", "knightEndgame"),
    (Group::Endgames, "bishop endgame", "bishopEndgame"),
    (Group::Endgames, "rook endgame", "rookEndgame"),
    (Group::Endgames, "queen endgame", "queenEndgame"),
    (Group::Endgames, "queen and rook endgame", "queenRookEndgame"),
    (Group::Stage, "opening", "opening"),
    (Group::Stage, "middlegame", "middlegame"),
    (Group::Stage, "endgame", "endgame"),
    (Group::Stage, "holding the balance", "equality"),
    (Group::Stage, "from a master's game", "master"),
];

impl Theme {
    pub fn all() -> impl Iterator<Item = Self> {
        (0..THEMES.len() as u8).map(Self)
    }

    pub const fn group(self) -> Group {
        THEMES[self.0 as usize].0
    }

    pub const fn name(self) -> &'static str {
        THEMES[self.0 as usize].1
    }

    pub const fn bit(self) -> u64 {
        1 << self.0
    }

    pub fn at_lichess(name: &str) -> Option<Self> {
        Self::all().find(|theme| THEMES[usize::from(theme.0)].2 == name)
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::all().find(|theme| theme.name() == name)
    }

    /// Those whose bits are set.
    pub fn of(bits: u64) -> impl Iterator<Item = Self> {
        Self::all().filter(move |theme| bits & theme.bit() != 0)
    }
}

/// The name that Lichess gave a puzzle.
pub type PuzzleId = [u8; 5];

/// What a puzzle is, as it stands in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub id: PuzzleId,
    /// The position in which somebody has to find the first move.
    pub position: [u8; POSITION_BYTES],
    pub black_solves: bool,
    pub rating: u16,
    pub themes: u64,
    /// Its place among the openings of the collection, or [`NO_OPENING`].
    pub opening: u16,
    moves: [u16; MOST_MOVES],
    count: u8,
}

impl Record {
    /// None if the solution is empty or too long.
    pub fn new(
        id: PuzzleId,
        board: &types::Board,
        solution: &[Move],
        rating: u16,
        themes: u64,
        opening: u16,
    ) -> Option<Self> {
        if solution.is_empty() || solution.len() > MOST_MOVES {
            return None;
        }
        let mut moves = [0; MOST_MOVES];
        for (bits, mv) in moves.iter_mut().zip(solution) {
            *bits = PackedMove::new(*mv).bits();
        }
        Some(Self {
            id,
            position: packed::pack_position(board),
            black_solves: board.side_to_move == Color::Black,
            rating,
            themes,
            opening,
            moves,
            count: solution.len() as u8,
        })
    }

    pub fn to_bytes(&self) -> [u8; RECORD_BYTES] {
        let mut bytes = [0; RECORD_BYTES];
        bytes[..24].copy_from_slice(&self.position);
        bytes[24..29].copy_from_slice(&self.id);
        bytes[29] = self.count | u8::from(self.black_solves) << 7;
        bytes[30..32].copy_from_slice(&self.rating.to_le_bytes());
        bytes[32..40].copy_from_slice(&self.themes.to_le_bytes());
        bytes[40..42].copy_from_slice(&self.opening.to_le_bytes());
        for (at, bits) in bytes[42..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(self.moves)
        {
            at.copy_from_slice(&bits.to_le_bytes());
        }
        bytes
    }

    pub fn from_bytes(bytes: &[u8; RECORD_BYTES]) -> Self {
        let number = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        Self {
            position: bytes[..24].try_into().expect("24 bytes"),
            id: bytes[24..29].try_into().expect("5 bytes"),
            count: (bytes[29] & 127).min(MOST_MOVES as u8),
            black_solves: bytes[29] >> 7 != 0,
            rating: number(30),
            themes: u64::from_le_bytes(bytes[32..40].try_into().expect("8 bytes")),
            opening: number(40),
            moves: std::array::from_fn(|at| number(42 + 2 * at)),
        }
    }

    pub fn puzzle(&self) -> Puzzle {
        let side = if self.black_solves {
            Color::Black
        } else {
            Color::White
        };
        types::init();
        Puzzle {
            id: String::from_utf8_lossy(&self.id).into_owned(),
            fen: packed::unpack_position(&self.position, side).to_fen(),
            solution: self.moves[..usize::from(self.count)]
                .iter()
                .map(|bits| PackedMove::from_bits(*bits).to_string())
                .collect(),
            themes: Theme::of(self.themes)
                .map(|theme| theme.name().to_owned())
                .collect(),
            rating: u32::from(self.rating),
        }
    }
}

/// Which puzzles somebody wants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub theme: Option<Theme>,
    pub opening: Option<u16>,
    pub rating: RangeInclusive<u16>,
}

impl Wanted {
    fn has(&self, record: &Record) -> bool {
        self.theme
            .is_none_or(|theme| record.themes & theme.bit() != 0)
            && self.opening.is_none_or(|opening| record.opening == opening)
    }
}

/// An opened collection.
#[derive(Clone, Debug)]
pub struct Puzzles<'a> {
    openings: Vec<&'a str>,
    records: &'a [[u8; RECORD_BYTES]],
}

impl<'a> Puzzles<'a> {
    pub fn read(bytes: &'a [u8]) -> Result<Self, String> {
        let damaged = || "this is not a whole collection of puzzles".to_owned();
        let header = bytes.get(..HEADER_BYTES).ok_or_else(damaged)?;
        if header[..8] != *MAGIC {
            return Err(damaged());
        }
        let number = |at: usize| {
            u32::from_le_bytes(header[at..at + 4].try_into().expect("four bytes")) as usize
        };
        let (count, names) = (number(8), number(12));
        let (names, records) = bytes[HEADER_BYTES..]
            .split_at_checked(names)
            .ok_or_else(damaged)?;
        let (records, rest) = records.as_chunks();
        if records.len() != count || !rest.is_empty() {
            return Err(damaged());
        }
        let names = std::str::from_utf8(names).map_err(|_| damaged())?;
        Ok(Self {
            openings: names.lines().collect(),
            records,
        })
    }

    /// Writes a collection. The records are put in order.
    pub fn write(openings: &[String], records: &mut [Record]) -> Vec<u8> {
        records.sort_by_key(|record| (record.rating, record.id));
        let names = openings.join("\n");
        let mut bytes = Vec::with_capacity(HEADER_BYTES + names.len() + records.len() * 64);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&(records.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(names.len() as u32).to_le_bytes());
        bytes.extend_from_slice(names.as_bytes());
        for record in records {
            bytes.extend_from_slice(&record.to_bytes());
        }
        bytes
    }

    pub const fn len(&self) -> usize {
        self.records.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The openings that puzzles are sorted by.
    pub fn openings(&self) -> &[&'a str] {
        &self.openings
    }

    pub fn records(&self) -> impl Iterator<Item = Record> + use<'a> {
        self.records.iter().map(Record::from_bytes)
    }

    pub fn find(&self, id: &str) -> Option<Record> {
        self.records
            .iter()
            .find(|record| record[24..29] == *id.as_bytes())
            .map(Record::from_bytes)
    }

    pub fn count(&self, wanted: &Wanted) -> usize {
        self.within(&wanted.rating)
            .iter()
            .filter(|record| wanted.has(&Record::from_bytes(record)))
            .count()
    }

    /// One that is wanted and was not `seen`. Another `seed` leads to another one.
    pub fn pick(
        &self,
        wanted: &Wanted,
        seed: u64,
        seen: impl Fn(&PuzzleId) -> bool,
    ) -> Option<Record> {
        let records = self.within(&wanted.rating);
        let start = (seed % records.len().max(1) as u64) as usize;
        let (before, after) = records.split_at(start);
        after
            .iter()
            .chain(before)
            .map(Record::from_bytes)
            .find(|record| wanted.has(record) && !seen(&record.id))
    }

    fn within(&self, rating: &RangeInclusive<u16>) -> &'a [[u8; RECORD_BYTES]] {
        let rating_of = |record: &[u8; RECORD_BYTES]| u16::from_le_bytes([record[30], record[31]]);
        let from = self
            .records
            .partition_point(|record| rating_of(record) < *rating.start());
        let to = self
            .records
            .partition_point(|record| rating_of(record) <= *rating.end());
        &self.records[from..to.max(from)]
    }
}

/// The puzzles that come with the app.
pub fn bundled() -> &'static Puzzles<'static> {
    static PUZZLES: OnceLock<Puzzles<'static>> = OnceLock::new();
    PUZZLES.get_or_init(|| Puzzles::read(BUNDLED).expect("the bundled puzzles are tested"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const ANY: RangeInclusive<u16> = 0..=u16::MAX;

    #[test]
    fn every_bundled_puzzle_can_be_played_and_ends_with_a_move_of_the_solver() {
        let mut ids = HashSet::new();
        let mut rating = 0;
        for record in bundled().records() {
            let puzzle = record.puzzle();
            puzzle
                .validate()
                .unwrap_or_else(|error| panic!("{puzzle:?}: {error}"));
            assert_eq!(puzzle.solution.len() % 2, 1, "{puzzle:?}");
            assert!(!puzzle.themes.is_empty(), "{puzzle:?}");
            assert!(record.rating >= rating, "out of order");
            rating = record.rating;
            assert!(ids.insert(record.id), "{puzzle:?} is there twice");
            assert_eq!(Record::from_bytes(&record.to_bytes()), record);
        }
        assert!(ids.len() >= 10_000, "{}", ids.len());
    }

    #[test]
    fn puzzles_called_mate_end_with_mate() {
        for moves in 1..=5 {
            let more = if moves == 5 { " or more" } else { "" };
            let theme = Theme::named(&format!("mate in {moves}{more}")).expect("a theme");
            for record in bundled().records().filter(|r| r.themes & theme.bit() != 0) {
                let puzzle = record.puzzle();
                let mut board = types::Board::from_fen(&puzzle.fen).expect("a position");
                for uci in &puzzle.solution {
                    let mv = crate::pgn::resolve_uci(&board, uci).expect("a legal move");
                    board.make_move(mv);
                }
                assert!(board.is_checkmate(), "{puzzle:?}");
                let own = puzzle.solution.len().div_ceil(2);
                assert!(own == moves || moves == 5 && own > 5, "{puzzle:?}");
            }
        }
    }

    #[test]
    fn there_are_puzzles_for_every_theme_and_every_player() {
        let puzzles = bundled();
        for theme in Theme::all() {
            let wanted = Wanted {
                theme: Some(theme),
                opening: None,
                rating: ANY,
            };
            assert!(puzzles.count(&wanted) >= 60, "{}", theme.name());
        }
        for rating in (600..2_600).step_by(200) {
            let wanted = Wanted {
                theme: None,
                opening: None,
                rating: rating..=rating + 199,
            };
            assert!(puzzles.count(&wanted) >= 300, "{rating}");
        }
        for (at, name) in puzzles.openings().iter().enumerate() {
            let wanted = Wanted {
                theme: None,
                opening: Some(at as u16),
                rating: ANY,
            };
            assert!(puzzles.count(&wanted) >= 20, "{name}");
        }
    }

    #[test]
    fn a_picked_puzzle_is_wanted_and_new() {
        let puzzles = bundled();
        let fork = Theme::named("fork").expect("a theme");
        let wanted = Wanted {
            theme: Some(fork),
            opening: None,
            rating: 1_200..=1_250,
        };
        let mut seen = HashSet::new();
        while let Some(record) = puzzles.pick(&wanted, 7, |id| seen.contains(id)) {
            assert!(wanted.rating.contains(&record.rating));
            assert_ne!(record.themes & fork.bit(), 0);
            assert!(seen.insert(record.id));
        }
        assert_eq!(seen.len(), puzzles.count(&wanted));
        assert!(!seen.is_empty());
        let id = seen.iter().next().expect("one");
        let id = std::str::from_utf8(id).expect("letters");
        assert!(puzzles.find(id).is_some());
        assert!(puzzles.find("game").is_none());
    }

    #[test]
    fn a_damaged_collection_is_refused() {
        for bytes in [
            &b""[..],
            b"MJPUZ001",
            &BUNDLED[..BUNDLED.len() - 1],
            &BUNDLED[1..],
        ] {
            assert!(Puzzles::read(bytes).is_err());
        }
    }

    #[test]
    fn themes_have_names_of_their_own() {
        let names = Theme::all().map(Theme::name).collect::<HashSet<_>>();
        assert_eq!(names.len(), THEMES.len());
        assert_eq!(
            Theme::at_lichess("backRankMate"),
            Theme::named("back rank mate")
        );
    }
}
