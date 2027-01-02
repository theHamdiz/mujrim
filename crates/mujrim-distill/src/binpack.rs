//! Reads binpack files, in which most public training positions are stored.
//!
//! A file is a list of chunks. A chunk holds games: a full position first, then
//! for every further position only the move that leads on and how the score
//! changed, in as few bits as the position allows.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use position::{Color, Kind, Move, Piece, Position, Square, Squares, bishop, king, knight, rook};

const MAGIC: &[u8; 4] = b"BINP";
const HEADER: u64 = 8;
/// Far above what any writer produces; more means the file is damaged.
const LARGEST_CHUNK: u32 = 100 << 20;
/// Position, move, score, ply with result, and halfmove clock.
const START: usize = 24 + 2 + 2 + 2 + 2;

/// A scored position. Score and result are for the side to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub position: Position,
    pub mv: Move,
    pub score: i16,
    /// 1 won, 0 drawn, -1 lost.
    pub result: i8,
    pub ply: u16,
    /// The file holds no other position of its game.
    pub alone: bool,
}

/// Where a chunk's content lies in its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk {
    pub offset: u64,
    pub len: u32,
}

/// Lists the chunks of a file, reading only their headers.
pub fn chunks(path: &Path) -> io::Result<Vec<Chunk>> {
    let file = File::open(path)?;
    let end = file.metadata()?.len();
    let mut chunks = Vec::new();
    let mut at = 0;
    while at < end {
        let damaged = |what| {
            let message = format!("{}: {what} at byte {at}", path.display());
            io::Error::new(io::ErrorKind::InvalidData, message)
        };
        let mut header = [0; HEADER as usize];
        read_at(&file, at, &mut header).map_err(|_| damaged("incomplete header"))?;
        let (magic, len) = header.split_at(MAGIC.len());
        let len = u32::from_le_bytes(len.try_into().expect("four bytes are left"));
        if magic != MAGIC || len > LARGEST_CHUNK {
            return Err(damaged("no chunk"));
        }
        let offset = at + HEADER;
        let next = offset + u64::from(len);
        if next > end {
            return Err(damaged("incomplete chunk"));
        }
        chunks.push(Chunk { offset, len });
        at = next;
    }
    Ok(chunks)
}

/// Reads one chunk into `content`, replacing what it held.
pub fn read(file: &File, chunk: Chunk, content: &mut Vec<u8>) -> io::Result<()> {
    content.resize(chunk.len as usize, 0);
    read_at(file, chunk.offset, content)
}

fn read_at(mut file: &File, at: u64, content: &mut [u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(content)
}

/// Calls `each` with every position of a chunk.
pub fn decode(chunk: &[u8], mut each: impl FnMut(&Sample)) -> Result<(), String> {
    let mut rest = chunk;
    while !rest.is_empty() {
        let (start, after) = rest.split_at_checked(START).ok_or("incomplete position")?;
        let (count, moves) = after.split_first_chunk().ok_or("no move count")?;
        let mut sample = read_start(start)?;
        let following = u16::from_be_bytes(*count);
        sample.alone = following == 0;
        each(&sample);

        let mut bits = Bits {
            bytes: moves,
            at: 0,
        };
        for _ in 0..following {
            if !sample.position.is_legal(sample.mv) {
                return Err(format!(
                    "{:?} is illegal in {}",
                    sample.mv,
                    sample.position.to_fen()
                ));
            }
            sample.position = sample.position.play(sample.mv, &mut ());
            sample.mv = read_move(&sample.position, &mut bits);
            // Scores are stored as their change from the other side's view.
            sample.score = sample
                .score
                .wrapping_neg()
                .wrapping_add(unfold(bits.take_number()));
            sample.result = -sample.result;
            sample.ply += 1;
            each(&sample);
        }
        rest = moves
            .get(bits.at.div_ceil(8)..)
            .ok_or("the moves end too early")?;
    }
    Ok(())
}

/// Undoes the mapping of small numbers of either sign to small unsigned ones.
fn unfold(number: u16) -> i16 {
    let magnitude = (number >> 1) as i16;
    if number & 1 == 0 {
        magnitude
    } else {
        !magnitude
    }
}

fn read_start(bytes: &[u8]) -> Result<Sample, String> {
    let number = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
    let occupied = bytes[..8]
        .iter()
        .fold(0, |all, &byte| all << 8 | u64::from(byte));
    if occupied.count_ones() > 32 {
        return Err("more than 32 pieces".to_owned());
    }
    let mut side = Color::White;
    let mut castling = 0;
    let mut en_passant = None;
    let pieces = Squares(occupied).enumerate().map(|(index, square)| {
        let code = bytes[8 + index / 2] >> (4 * (index % 2)) & 15;
        let piece = match code {
            // A pawn that has just moved two squares.
            12 => {
                en_passant = Some(Square::new(square.index() ^ 8));
                let white = square.rank() == 3;
                if white {
                    Piece::WhitePawn
                } else {
                    Piece::BlackPawn
                }
            }
            // Rooks that may still castle.
            13 | 14 => {
                castling |= square.bit();
                if code == 13 {
                    Piece::WhiteRook
                } else {
                    Piece::BlackRook
                }
            }
            15 => {
                side = Color::Black;
                Piece::BlackKing
            }
            _ => Piece::ALL[usize::from(code)],
        };
        (square, piece)
    });
    let pieces: position::List<_, 32> = {
        let mut list = position::List::new();
        pieces.for_each(|piece| list.push(piece));
        list
    };
    let halfmoves = number(30).min(255) as u8;
    let position = Position::from_pieces(
        pieces.iter().copied(),
        side,
        castling,
        en_passant,
        halfmoves,
    )?;

    let packed = usize::from(number(24));
    let (from, to) = (Square::new(packed >> 8), Square::new(packed >> 2));
    let promotion = (packed >> 14 == 1).then(|| PROMOTIONS[packed & 3]);
    let ply = number(28);
    Ok(Sample {
        mv: position.move_between(from, to, promotion),
        position,
        score: unfold(number(26)),
        result: unfold(ply >> 14) as i8,
        ply: ply & 0x3FFF,
        alone: false,
    })
}

const PROMOTIONS: [Kind; 4] = [Kind::Knight, Kind::Bishop, Kind::Rook, Kind::Queen];

/// Bits of a byte string, the highest of each byte first.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// Up to 16 bits as a number. Bits past the end are zero.
    #[inline]
    fn take(&mut self, count: u32) -> u32 {
        let byte = self.at / 8;
        let window = match self.bytes.get(byte..byte + 4) {
            Some(bytes) => u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            None => (0..4).fold(0, |all, i| {
                all << 8 | u32::from(self.bytes.get(byte + i).copied().unwrap_or(0))
            }),
        };
        let taken = u64::from(window << (self.at % 8)) >> (32 - count);
        self.at += count as usize;
        taken as u32
    }

    /// An index into `count` choices.
    #[inline]
    fn take_index(&mut self, count: u32) -> u32 {
        self.take(
            count
                .saturating_sub(1)
                .checked_ilog2()
                .map_or(0, |top| top + 1),
        )
    }

    /// A number in groups of four bits, lowest first, each after a bit that
    /// says whether more follow.
    #[inline]
    fn take_number(&mut self) -> u16 {
        let mut number = 0;
        for shift in [0, 4, 8, 12] {
            let group = self.take(5);
            number |= (group & 15) << shift;
            if group < 16 {
                break;
            }
        }
        number as u16
    }
}

/// The square with `index` others before it.
#[inline]
fn nth(mut squares: u64, index: u32) -> Square {
    for _ in 0..index {
        squares &= squares.wrapping_sub(1);
    }
    Square::new(squares.trailing_zeros() as usize)
}

/// Squares a piece can go to in the numbering of the format, which ignores
/// checks and pins. Castling is not among them.
#[inline]
fn destinations(position: &Position, from: Square, kind: Kind) -> u64 {
    let us = position.side();
    let occupied = position.occupied();
    let reach = match kind {
        Kind::Pawn => {
            let targets =
                position.color(!us) | position.legal_en_passant().map_or(0, |square| square.bit());
            let (ahead, start) = match us {
                Color::White => (from.bit() << 8, 1),
                Color::Black => (from.bit() >> 8, 6),
            };
            let step = ahead & !occupied;
            let double = if step == 0 || from.rank() != start {
                0
            } else if us == Color::White {
                step << 8 & !occupied
            } else {
                step >> 8 & !occupied
            };
            return position::pawn(us, from) & targets | step | double;
        }
        Kind::Knight => knight(from),
        Kind::Bishop => bishop(from, occupied),
        Kind::Rook => rook(from, occupied),
        Kind::Queen => bishop(from, occupied) | rook(from, occupied),
        Kind::King => king(from),
    };
    reach & !position.color(us)
}

#[inline]
fn read_move(position: &Position, bits: &mut Bits) -> Move {
    let us = position.side();
    let own = position.color(us);
    let from = nth(own, bits.take_index(own.count_ones()));
    let kind = position.piece_on(from).map_or(Kind::Pawn, Piece::kind);
    let squares = destinations(position, from, kind);
    let count = squares.count_ones();
    match kind {
        Kind::Pawn if from.rank() == if us == Color::White { 6 } else { 1 } => {
            let index = bits.take_index(4 * count);
            let promotion = PROMOTIONS[index as usize % 4];
            position.move_between(from, nth(squares, index / 4), Some(promotion))
        }
        Kind::King => {
            // Castling comes last, towards the queen's side first.
            let rooks = position.castling_rooks(us);
            let index = bits.take_index(count + rooks.count_ones());
            let to = match index.checked_sub(count) {
                Some(rook) => nth(rooks, rook),
                None => nth(squares, index),
            };
            position.move_between(from, to, None)
        }
        _ => position.move_between(from, nth(squares, bits.take_index(count)), None),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Collects bits, the first one highest.
    #[derive(Default)]
    struct Writer {
        bytes: Vec<u8>,
        used: usize,
    }

    impl Writer {
        fn put(&mut self, value: u32, count: u32) {
            for bit in (0..count).rev() {
                if self.used.is_multiple_of(8) {
                    self.bytes.push(0);
                }
                let byte = self.bytes.last_mut().unwrap();
                *byte |= ((value >> bit & 1) as u8) << (7 - self.used % 8);
                self.used += 1;
            }
        }

        fn put_index(&mut self, index: usize, count: u32) {
            self.put(
                index as u32,
                u32::BITS - count.saturating_sub(1).leading_zeros(),
            );
        }

        fn put_number(&mut self, mut number: u16) {
            loop {
                let more = number > 15;
                self.put(u32::from(number & 15) | u32::from(more) << 4, 5);
                number >>= 4;
                if !more {
                    break;
                }
            }
        }
    }

    fn fold(number: i16) -> u16 {
        if number < 0 {
            (!number as u16) << 1 | 1
        } else {
            (number as u16) << 1
        }
    }

    fn write_start(sample: &Sample) -> Vec<u8> {
        let position = &sample.position;
        let mut bytes = position.occupied().to_be_bytes().to_vec();
        let mut codes = [0u8; 16];
        let castling = Color::ALL.map(|color| position.castling_rooks(color));
        for (index, square) in Squares(position.occupied()).enumerate() {
            let passed = position.legal_en_passant() == Some(Square::new(square.index() ^ 8));
            let code = match position.piece_on(square).unwrap() {
                Piece::WhitePawn | Piece::BlackPawn if passed => 12,
                Piece::WhiteRook if castling[0] & square.bit() != 0 => 13,
                Piece::BlackRook if castling[1] & square.bit() != 0 => 14,
                Piece::BlackKing if position.side() == Color::Black => 15,
                piece => piece.index() as u8,
            };
            codes[index / 2] |= code << (4 * (index % 2));
        }
        bytes.extend(codes);
        let mv = sample.mv;
        let kind = match mv.promotion() {
            Some(kind) => 1 << 14 | (kind.index() - 1),
            None if mv.is_castling() => 2 << 14,
            None if mv.is_en_passant() => 3 << 14,
            None => 0,
        };
        let packed = kind | mv.from().index() << 8 | mv.to().index() << 2;
        bytes.extend((packed as u16).to_be_bytes());
        bytes.extend(fold(sample.score).to_be_bytes());
        bytes.extend((sample.ply | fold(i16::from(sample.result)) << 14).to_be_bytes());
        bytes.extend((position.halfmoves() as u16).to_be_bytes());
        bytes
    }

    pub fn write_game(samples: &[Sample]) -> Vec<u8> {
        let mut bytes = write_start(&samples[0]);
        bytes.extend((samples.len() as u16 - 1).to_be_bytes());
        let mut bits = Writer::default();
        for pair in samples.windows(2) {
            let (
                before,
                Sample {
                    position,
                    mv,
                    score,
                    ..
                },
            ) = (&pair[0], &pair[1]);
            let own = position.color(position.side());
            let from = mv.from();
            bits.put_index(
                (own & (from.bit() - 1)).count_ones() as usize,
                own.count_ones(),
            );
            let kind = position.piece_on(from).unwrap().kind();
            let squares = destinations(position, from, kind);
            let index = (squares & (mv.to().bit() - 1)).count_ones() as usize;
            let count = squares.count_ones();
            if let Some(promotion) = mv.promotion() {
                bits.put_index(index * 4 + promotion.index() - 1, count * 4);
            } else if kind == Kind::King {
                let rooks = position.castling_rooks(position.side());
                let castling = (rooks & (mv.to().bit() - 1)).count_ones();
                let index = if mv.is_castling() {
                    (count + castling) as usize
                } else {
                    index
                };
                bits.put_index(index, count + rooks.count_ones());
            } else {
                bits.put_index(index, count);
            }
            bits.put_number(fold(score.wrapping_add(before.score)));
        }
        bytes.extend(bits.bytes);
        bytes
    }

    /// Writes a file with these chunks.
    pub fn write_file(path: &Path, chunks: &[impl AsRef<[u8]>]) {
        let mut bytes = Vec::new();
        for content in chunks {
            let content = content.as_ref();
            bytes.extend(MAGIC);
            bytes.extend((content.len() as u32).to_le_bytes());
            bytes.extend(content);
        }
        std::fs::write(path, bytes).unwrap();
    }

    fn next(state: &mut u64) -> usize {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 8) as usize
    }

    pub fn random_game(fen: &str, seed: u64) -> Vec<Sample> {
        let mut state = seed;
        let mut position = Position::from_fen(fen).unwrap();
        let mut result = (seed % 3) as i8 - 1;
        let mut samples = Vec::new();
        for ply in 0..150 {
            let moves = position.legal_moves();
            if moves.is_empty() {
                break;
            }
            let mv = moves[next(&mut state) % moves.len()];
            // Mostly small changes, sometimes the largest there are.
            let wide = next(&mut state) as i16;
            let score = if ply % 7 == 0 { wide } else { wide >> 9 };
            samples.push(Sample {
                position,
                mv,
                score,
                result,
                ply,
                alone: false,
            });
            position = position.play(mv, &mut ());
            result = -result;
        }
        samples
    }

    const FENS: [&str; 4] = [
        position::STARTPOS,
        "r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq - 0 1",
        "n1n5/PPPk4/8/8/8/8/4Kppp/5N1N b - - 0 1",
        "8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - - 0 1",
    ];

    #[test]
    fn games_come_back_as_they_were_written() {
        let games: Vec<_> = (1..200)
            .map(|seed| random_game(FENS[seed as usize % 4], seed))
            .collect();
        let chunk: Vec<u8> = games.iter().flat_map(|game| write_game(game)).collect();
        let mut expected = games.iter().flatten();
        decode(&chunk, |sample| {
            assert_eq!(Some(sample), expected.next());
        })
        .unwrap();
        assert_eq!(expected.next(), None);
    }

    #[test]
    fn a_published_record_is_understood() {
        // The example that documents the format.
        let record = [
            98, 121, 192, 21, 24, 76, 241, 100, 100, 106, 0, 4, 8, 48, 2, 17, 17, 145, 19, 117,
            247, 0, 0, 0, 61, 232, 0, 253, 0, 39, 0, 2, 0, 0,
        ];
        let mut samples = Vec::new();
        decode(&record, |sample| samples.push(*sample)).unwrap();
        let [sample] = samples[..] else {
            panic!("one record holds one position");
        };
        let fen = "1r3rk1/p2qnpb1/6pp/P1p1p3/3nN3/2QP2P1/R3PPBP/2B2RK1 b - - 2 1";
        assert_eq!(sample.position.to_fen(), fen);
        assert_eq!(sample.mv.to_uci(false), "f8c8");
        assert_eq!((sample.score, sample.result, sample.ply), (-127, 0, 39));
    }

    #[test]
    fn damaged_chunks_are_reported() {
        let game = write_game(&random_game(FENS[1], 5));
        assert!(decode(&game[..20], |_| {}).is_err());
        assert!(decode(&game[..game.len() / 2], |_| {}).is_err());
    }

    #[test]
    fn numbers_keep_their_sign() {
        for number in [0, 1, -1, 2, 127, -127, i16::MAX, i16::MIN] {
            assert_eq!(unfold(fold(number)), number);
        }
        assert_eq!((unfold(1), unfold(2), unfold(3)), (-1, 1, -2));
    }

    #[test]
    fn chunks_are_found_by_their_headers() {
        let dir = std::env::temp_dir().join(format!("mujrim-binpack-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("two.binpack");
        let contents = [&b"first"[..], &b"and second"[..]];
        write_file(&path, &contents);
        let found = chunks(&path).unwrap();
        let file = File::open(&path).unwrap();
        let mut content = Vec::new();
        assert_eq!(found.len(), 2);
        for (chunk, expected) in found.into_iter().zip(contents) {
            read(&file, chunk, &mut content).unwrap();
            assert_eq!(content, expected);
        }
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        assert!(chunks(&path).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
