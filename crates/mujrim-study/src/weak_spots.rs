//! Why a player loses: the tactics that cost them material, how they are mated, which trades
//! suit them, and the opening moves they get wrong.

use std::collections::BTreeMap;

use types::bitboard::iter_bits;
use types::board::attack_tables::all_attackers;
use types::chess_move::MoveFlag;
use types::{Board, Color, Move, Piece, Square};

use crate::names;
use crate::opening::START_FEN;
use crate::packed::place_key;
use crate::pgn;
use crate::played;
use crate::puzzles::Theme;
use crate::scouting::{Moves, Outcome, PlayerGame, Record};

/// How somebody lost material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Motif {
    KnightFork,
    PawnFork,
    /// Two things attacked at once by another piece.
    DoubleAttack,
    Skewer,
    DiscoveredAttack,
    Pin,
    /// A piece that nothing defended.
    HangingPiece,
    /// An exchange that gave more than it took.
    BadExchange,
    /// A pawn that became a queen.
    Promotion,
}

impl Motif {
    pub const fn label(self) -> &'static str {
        match self {
            Self::KnightFork => "Knight forks",
            Self::PawnFork => "Pawn forks",
            Self::DoubleAttack => "Double attacks",
            Self::Skewer => "Skewers",
            Self::DiscoveredAttack => "Discovered attacks",
            Self::Pin => "Pinned pieces",
            Self::HangingPiece => "Undefended pieces",
            Self::BadExchange => "Bad exchanges",
            Self::Promotion => "Passed pawns",
        }
    }

    /// What to do about it, against a player who has this weakness.
    pub const fn plan(self) -> &'static str {
        match self {
            Self::KnightFork => "Keep your knights, and look for squares that hit two pieces.",
            Self::PawnFork => "Push a pawn when two of their pieces stand a square apart.",
            Self::DoubleAttack => "Look for queen and bishop moves that hit two things.",
            Self::Skewer => "Put rooks and bishops on lines where their pieces stand in a row.",
            Self::DiscoveredAttack => "Line up a rook or bishop behind a piece that can move away.",
            Self::Pin => "Pin their pieces to the king, then attack them again.",
            Self::HangingPiece => "After each of their moves, check what is left undefended.",
            Self::BadExchange => "Keep the tension. They often start exchanges that cost them.",
            Self::Promotion => "Make a passed pawn. They often fail to stop it.",
        }
    }

    /// What to do about the own weakness.
    pub const fn lesson(self) -> &'static str {
        match self {
            Self::KnightFork => "Before you move, look where their knights can jump next.",
            Self::PawnFork => "Do not put two pieces a square apart in front of their pawns.",
            Self::DoubleAttack => "Keep your pieces defended. Loose ones get hit two at a time.",
            Self::Skewer => "Do not leave king, queen and rook in one line.",
            Self::DiscoveredAttack => "Watch the piece behind the one that moves.",
            Self::Pin => "Get out of a pin at once, before it is attacked again.",
            Self::HangingPiece => "Before every move, check that nothing is left undefended.",
            Self::BadExchange => "Count attackers and defenders before you take.",
            Self::Promotion => "Stop a passed pawn early, with the king or a rook behind it.",
        }
    }

    /// The puzzles that train it.
    pub fn theme(self) -> Option<Theme> {
        Theme::named(match self {
            Self::KnightFork | Self::PawnFork | Self::DoubleAttack => "fork",
            Self::Skewer => "skewer",
            Self::DiscoveredAttack => "discovered attack",
            Self::Pin => "pin",
            Self::HangingPiece => "hanging piece",
            Self::BadExchange => "removing the defender",
            Self::Promotion => "promotion",
        })
    }
}

/// How somebody was mated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MatePattern {
    BackRank,
    Smothered,
    /// On f2 or f7 in the first moves.
    EarlyQueen,
    /// The queen right beside the king, with a piece behind her.
    SupportedQueen,
    /// Two rooks, or a rook and the queen, on lines next to each other.
    Ladder,
    DistantQueen,
    Rook,
    Bishop,
    Knight,
    Pawn,
}

impl MatePattern {
    /// The name when only the piece that gives the check is known.
    const fn with(piece: Piece) -> Self {
        match piece {
            Piece::Queen => Self::DistantQueen,
            Piece::Rook => Self::Rook,
            Piece::Bishop => Self::Bishop,
            Piece::Knight => Self::Knight,
            Piece::Pawn | Piece::King => Self::Pawn,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::BackRank => "Mate on the back rank",
            Self::Smothered => "Smothered mate",
            Self::EarlyQueen => "Early mate on f2 or f7",
            Self::SupportedQueen => "Queen beside the king",
            Self::Ladder => "Mate with two heavy pieces",
            Self::DistantQueen => "Queen from a distance",
            Self::Rook => "Mate with a rook",
            Self::Bishop => "Mate with a bishop",
            Self::Knight => "Mate with a knight",
            Self::Pawn => "Mate with a pawn",
        }
    }

    pub const fn plan(self) -> &'static str {
        match self {
            Self::BackRank => "Open a file for a rook while their king has no way out.",
            Self::Smothered => "Bring a knight near the king when its own pieces box it in.",
            Self::EarlyQueen => "Aim a bishop and the queen at f2 or f7 early. It is worth a try.",
            Self::SupportedQueen => {
                "Point a piece at a square beside the king, then bring the queen."
            }
            Self::Ladder => "Keep the heavy pieces on. Two of them on open lines decide.",
            _ => "Keep attackers near their king, and look for checks first.",
        }
    }

    /// How not to be mated like this.
    pub const fn lesson(self) -> &'static str {
        match self {
            Self::BackRank => "Give your king a way out: move the pawn in front of it in time.",
            Self::Smothered => "Do not box your king in with its own pieces.",
            Self::EarlyQueen => "Guard f2 and f7 first when their queen and bishop come out early.",
            Self::SupportedQueen => "Trade off a piece that points at a square beside your king.",
            Self::Ladder => "Trade a heavy piece when two of them stand on open lines.",
            _ => "Look at all their checks before you move.",
        }
    }

    pub fn theme(self) -> Option<Theme> {
        Theme::named(match self {
            Self::BackRank => "back rank mate",
            Self::Smothered => "smothered mate",
            Self::EarlyQueen => "attack on f2 or f7",
            Self::SupportedQueen => "king's side attack",
            _ => "mate in 2",
        })
    }
}

/// A place in one of the games.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Example {
    /// The place of the game in the list.
    pub game: usize,
    /// How many moves were played before the one that matters.
    pub ply: usize,
}

/// Something that happened in several lost games.
#[derive(Clone, Debug, PartialEq)]
pub struct Repeated<T> {
    pub what: T,
    /// One for each game, the newest first.
    pub examples: Vec<Example>,
}

/// Something about the pieces on the board that can be steered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trade {
    EarlyQueens,
    OppositeCastling,
    KingInCentre,
    BishopPair,
    PawnEnding,
    KnightOrBishopEnding,
    RookEnding,
    QueenEnding,
}

impl Trade {
    pub const ALL: [Self; 8] = [
        Self::EarlyQueens,
        Self::OppositeCastling,
        Self::KingInCentre,
        Self::BishopPair,
        Self::PawnEnding,
        Self::KnightOrBishopEnding,
        Self::RookEnding,
        Self::QueenEnding,
    ];

    /// The games it is about.
    pub const fn label(self) -> &'static str {
        match self {
            Self::EarlyQueens => "Queens traded by move 20",
            Self::OppositeCastling => "Kings castled on opposite sides",
            Self::KingInCentre => "Not castled by move 15",
            Self::BishopPair => "Facing the two bishops",
            Self::PawnEnding => "Pawn endings",
            Self::KnightOrBishopEnding => "Endings with a knight or bishop each",
            Self::RookEnding => "Rook endings",
            Self::QueenEnding => "Queen endings",
        }
    }

    /// What to do against a player who scores badly there, or well.
    pub const fn plan(self, they_suffer: bool) -> &'static str {
        match (self, they_suffer) {
            (Self::EarlyQueens, true) => "Trade queens early.",
            (Self::EarlyQueens, false) => "Keep the queens on.",
            (Self::OppositeCastling, true) => "Castle to the other side and attack.",
            (Self::OppositeCastling, false) => "Castle to the same side as they do.",
            (Self::KingInCentre, true) => "Open the centre before they castle.",
            (Self::KingInCentre, false) => "Do not count on a king that stays in the centre.",
            (Self::BishopPair, true) => {
                "Trade a knight for one of their bishops, and keep both of yours."
            }
            (Self::BishopPair, false) => "The two bishops alone do not trouble them.",
            (Self::PawnEnding, true) => "Trade the last pieces when your king is active.",
            (Self::PawnEnding, false) => "Keep a piece on. They play pawn endings well.",
            (Self::KnightOrBishopEnding, true) => {
                "Trade the rooks and queens, and keep a knight or bishop."
            }
            (Self::KnightOrBishopEnding, false) => "Keep a rook on rather than a knight or bishop.",
            (Self::RookEnding, true) => "Trade down to a rook each.",
            (Self::RookEnding, false) => "Avoid rook endings.",
            (Self::QueenEnding, true) => "Queens alone on the board suit you.",
            (Self::QueenEnding, false) => "Trade the queens before the ending.",
        }
    }

    /// What to do about it when it goes badly.
    pub const fn lesson(self) -> &'static str {
        match self {
            Self::EarlyQueens => "Keep the queens on, or practise games without them.",
            Self::OppositeCastling => "Castle to the same side as they do.",
            Self::KingInCentre => "Castle sooner.",
            Self::BishopPair => "Keep your bishops, or trade one of theirs.",
            Self::PawnEnding => "Practise pawn endings.",
            Self::KnightOrBishopEnding => "Keep a rook on rather than a knight or bishop.",
            Self::RookEnding => "Practise rook endings.",
            Self::QueenEnding => "Practise queen endings.",
        }
    }

    pub fn theme(self) -> Option<Theme> {
        Theme::named(match self {
            Self::PawnEnding => "pawn endgame",
            Self::RookEnding => "rook endgame",
            Self::QueenEnding => "queen endgame",
            Self::KingInCentre | Self::OppositeCastling => "exposed king",
            _ => return None,
        })
    }
}

/// How a player scores with something and without it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Split {
    pub trade: Trade,
    pub with: Record,
    pub without: Record,
}

impl Split {
    pub fn they_suffer(&self) -> bool {
        self.with.score() < self.without.score()
    }

    /// How many standard deviations the two scores are apart.
    fn clear(&self) -> f64 {
        let (Some(a), Some(b)) = (self.with.score(), self.without.score()) else {
            return 0.0;
        };
        let games = |record: Record| f64::from(record.games());
        (a - b).abs() / (0.5 * (1.0 / games(self.with) + 1.0 / games(self.without)).sqrt())
    }
}

/// A weak opening move that a player makes again and again.
#[derive(Clone, Debug, PartialEq)]
pub struct Slip {
    /// From the first move to the weak one, in UCI notation.
    pub moves: Vec<String>,
    /// What scores best against it on Lichess.
    pub reply: Option<String>,
    pub name: Option<&'static str>,
    /// How often they played it, and how often they stood there.
    pub times: u32,
    pub of: u32,
    /// What others score with the move on Lichess, and with the best one, from 0 to 1.
    pub scores: f64,
    pub best: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeakSpots {
    /// How many lost games were looked at.
    pub lost: usize,
    /// The most frequent first.
    pub motifs: Vec<Repeated<Motif>>,
    pub mates: Vec<Repeated<MatePattern>>,
    /// How many of those who were mated had never castled.
    pub mated_uncastled: usize,
    /// Only those that are unlikely to be chance, the clearest first.
    pub trades: Vec<Split>,
}

const fn value(piece: Piece) -> i32 {
    match piece {
        Piece::Pawn => 1,
        Piece::Knight | Piece::Bishop => 3,
        Piece::Rook => 5,
        Piece::Queen => 9,
        Piece::King => 100,
    }
}

const OFFICERS: [Piece; 4] = [Piece::Knight, Piece::Bishop, Piece::Rook, Piece::Queen];

fn balance(board: &Board, color: Color) -> i32 {
    let of = |color| {
        [Piece::Pawn]
            .iter()
            .chain(&OFFICERS)
            .map(|&piece| board.piece_count(piece, color) as i32 * value(piece))
            .sum::<i32>()
    };
    of(color) - of(color.opponent())
}

/// A game with the position before every move, and the last one.
struct Replay {
    boards: Vec<Board>,
    moves: Vec<Move>,
}

impl Replay {
    fn of(fen: &str, moves: &[String]) -> Option<Self> {
        let mut board = Board::from_fen(fen).ok()?;
        let mut replay = Self {
            boards: vec![board.clone()],
            moves: Vec::with_capacity(moves.len()),
        };
        for uci in moves {
            let mv = pgn::resolve_uci(&board, uci)?;
            board.make_move(mv);
            replay.moves.push(mv);
            replay.boards.push(board.clone());
        }
        Some(replay)
    }

    fn last(&self) -> &Board {
        &self.boards[self.boards.len() - 1]
    }
}

/// The squares from which `color` attacks `square` when only `occupied` squares are full.
fn attackers(board: &Board, square: Square, color: Color, occupied: u64) -> u64 {
    all_attackers(
        square.index(),
        occupied,
        &board.pieces[Color::White.index()],
        &board.pieces[Color::Black.index()],
    ) & board.color_occupancy(color)
        & occupied
}

fn attacks(board: &Board, from: Square, to: Square, color: Color) -> bool {
    attackers(board, to, color, board.all_occupancy()) & from.bitboard() != 0
}

/// Whether `middle` lies on the straight line between the two others.
fn is_between(middle: Square, a: Square, b: Square) -> bool {
    let place = |square: Square| (i32::from(square.file()), i32::from(square.rank()));
    let ((af, ar), (mf, mr), (bf, br)) = (place(a), place(middle), place(b));
    let (df, dr) = (bf - af, br - ar);
    if !(df == 0 || dr == 0 || df.abs() == dr.abs()) {
        return false;
    }
    let (sf, sr) = (df.signum(), dr.signum());
    let long = df.abs().max(dr.abs());
    (1..long).any(|step| (af + sf * step, ar + sr * step) == (mf, mr))
}

/// Where somebody first lost at least two pawns' worth in a game that was not lost before, and
/// why. The ply is that of the move that prepared it, or that took the first piece.
fn first_loss(replay: &Replay, player: Color) -> Option<(Motif, usize)> {
    const MATTERS: i32 = 2;
    const LOST_BEFORE: i32 = -3;
    let takes = |mv: &Move| mv.is_capture() || mv.is_promotion();
    let mut at = 0;
    while at < replay.moves.len() {
        if !takes(&replay.moves[at]) {
            at += 1;
            continue;
        }
        // Captures that follow each other are one exchange.
        let length = replay.moves[at..].iter().take_while(|mv| takes(mv)).count();
        let before = balance(&replay.boards[at], player);
        let after = balance(&replay.boards[at + length], player);
        if before <= LOST_BEFORE {
            return None;
        }
        if after - before <= -MATTERS {
            return Some(cause(replay, player, at));
        }
        at += length;
    }
    None
}

/// Why the exchange that begins with the move `at` went wrong for `player`.
fn cause(replay: &Replay, player: Color, at: usize) -> (Motif, usize) {
    let board = &replay.boards[at];
    let them = player.opponent();
    if board.side_to_move == player {
        return (Motif::BadExchange, at);
    }
    let taking = replay.moves[at];
    if taking.is_promotion() {
        return (Motif::Promotion, at);
    }
    let (from, target) = (taking.from, taking.to);
    let taker = board.piece_on(from).map_or(Piece::Pawn, |(piece, _)| piece);
    let is_slider = matches!(taker, Piece::Bishop | Piece::Rook | Piece::Queen);
    let all = board.all_occupancy();
    let defended = attackers(board, target, player, all & !from.bitboard()) != 0;
    if at >= 2 {
        let (prepared, answer) = (replay.moves[at - 2], replay.moves[at - 1]);
        let (earlier, then) = (&replay.boards[at - 2], &replay.boards[at - 1]);
        let same_piece = prepared.to == from;
        if same_piece && is_slider && answer.to != target && is_between(answer.from, from, target) {
            return (Motif::Skewer, at - 2);
        }
        if same_piece && answer.to != target {
            let occupied = then.all_occupancy();
            let targets = iter_bits(then.color_occupancy(player))
                .map(Square::from_index)
                .filter(|&square| attacks(then, from, square, them))
                .filter(|&square| {
                    let worth = then.piece_on(square).map_or(0, |(piece, _)| value(piece));
                    let free = attackers(then, square, player, occupied) == 0;
                    worth > value(taker) || (free && worth >= 3)
                })
                .count();
            if targets >= 2 {
                let motif = match taker {
                    Piece::Knight => Motif::KnightFork,
                    Piece::Pawn => Motif::PawnFork,
                    _ => Motif::DoubleAttack,
                };
                return (motif, at - 2);
            }
        }
        if !same_piece
            && is_slider
            && answer.to != target
            && attacks(then, from, target, them)
            && !attacks(earlier, from, target, them)
            && is_between(prepared.from, from, target)
        {
            return (Motif::DiscoveredAttack, at - 2);
        }
    }
    let king = board.king_square(player);
    let pinned = target != king
        && iter_bits(attackers(board, king, them, all & !target.bitboard()))
            .map(Square::from_index)
            .any(|pinner| is_between(target, pinner, king));
    if pinned {
        (Motif::Pin, at)
    } else if defended {
        (Motif::BadExchange, at)
    } else {
        (Motif::HangingPiece, at)
    }
}

/// How the side to move has been mated. None if it has not.
pub fn mate_pattern(board: &Board, ply: usize) -> Option<MatePattern> {
    const EARLY_PLIES: usize = 24;
    let player = board.side_to_move;
    let them = player.opponent();
    if !board.clone().is_checkmate() {
        return None;
    }
    let king = board.king_square(player);
    let all = board.all_occupancy();
    let checks = attackers(board, king, them, all);
    let checker = Square::from_index(iter_bits(checks).next()?);
    let piece = board.piece_on(checker)?.0;
    let place = |square: Square| (i32::from(square.file()), i32::from(square.rank()));
    let ((kf, kr), (cf, cr)) = (place(king), place(checker));
    let near = |square: &Square| {
        let (file, rank) = place(*square);
        *square != king && (file - kf).abs() <= 1 && (rank - kr).abs() <= 1
    };
    let own = |square: &Square| board.piece_of_color_on(*square, player).is_some();
    let beside = near(&checker);
    let home = if player == Color::White { 0 } else { 7 };
    Some(match piece {
        Piece::Knight if Square::ALL.iter().filter(|s| near(s)).all(own) => MatePattern::Smothered,
        Piece::Queen if beside && ply <= EARLY_PLIES && cf == 5 && (cr - home).abs() == 1 => {
            MatePattern::EarlyQueen
        }
        Piece::Queen | Piece::Rook if kr == home && cr == kr => {
            let way_out = |square: &&Square| near(square) && i32::from(square.rank()) != kr;
            let blocked = Square::ALL
                .iter()
                .filter(way_out)
                .filter(|s| own(s))
                .count();
            if blocked >= 2 {
                MatePattern::BackRank
            } else if is_ladder(board, king, checker, them) {
                MatePattern::Ladder
            } else {
                MatePattern::with(piece)
            }
        }
        Piece::Queen if beside => MatePattern::SupportedQueen,
        Piece::Queen | Piece::Rook if is_ladder(board, king, checker, them) => MatePattern::Ladder,
        _ => MatePattern::with(piece),
    })
}

/// Whether another heavy piece holds the line beside that of the checking one.
fn is_ladder(board: &Board, king: Square, checker: Square, them: Color) -> bool {
    let along = |line: fn(Square) -> u8| {
        line(king) == line(checker)
            && [Piece::Rook, Piece::Queen]
                .into_iter()
                .flat_map(|piece| board.piece_squares(piece, them))
                .any(|other| other != checker && line(other).abs_diff(line(king)) == 1)
    };
    along(Square::file) || along(Square::rank)
}

/// Lost games are looked at for tactics and mates, all of them for trades.
pub fn find(games: &[PlayerGame]) -> WeakSpots {
    types::init();
    let mut spots = WeakSpots::default();
    let mut motifs: BTreeMap<Motif, Vec<Example>> = BTreeMap::new();
    let mut mates: BTreeMap<MatePattern, Vec<Example>> = BTreeMap::new();
    let mut splits = Trade::ALL.map(|trade| Split {
        trade,
        with: Record::default(),
        without: Record::default(),
    });
    for (index, game) in games.iter().enumerate() {
        let Some(replay) = Replay::of(START_FEN, &game.moves.to_vec()) else {
            continue;
        };
        let player = if game.white {
            Color::White
        } else {
            Color::Black
        };
        let shape = Shape::of(&replay, player);
        for split in &mut splits {
            match shape.has(split.trade) {
                Some(true) => split.with.add(game.outcome),
                Some(false) => split.without.add(game.outcome),
                None => {}
            }
        }
        if game.outcome != Outcome::Lost {
            continue;
        }
        spots.lost += 1;
        if let Some((motif, ply)) = first_loss(&replay, player) {
            motifs
                .entry(motif)
                .or_default()
                .push(Example { game: index, ply });
        }
        let ply = replay.moves.len();
        if let Some(pattern) = mate_pattern(replay.last(), ply) {
            let example = Example {
                game: index,
                ply: ply - 1,
            };
            mates.entry(pattern).or_default().push(example);
            spots.mated_uncastled += usize::from(shape.castled.is_none());
        }
    }
    spots.motifs = most_frequent(motifs);
    spots.mates = most_frequent(mates);
    spots.trades = clear_ones(splits);
    spots
}

fn most_frequent<T>(found: BTreeMap<T, Vec<Example>>) -> Vec<Repeated<T>> {
    let mut all = found
        .into_iter()
        .map(|(what, examples)| Repeated { what, examples })
        .collect::<Vec<_>>();
    all.sort_by_key(|one| std::cmp::Reverse(one.examples.len()));
    all
}

fn clear_ones(splits: [Split; Trade::ALL.len()]) -> Vec<Split> {
    const ENOUGH: u32 = 8;
    const CLEAR: f64 = 1.3;
    let mut clear = splits
        .into_iter()
        .filter(|one| one.with.games() >= ENOUGH && one.without.games() >= ENOUGH)
        .filter(|one| one.clear() >= CLEAR)
        .collect::<Vec<_>>();
    clear.sort_by(|a, b| b.clear().total_cmp(&a.clear()));
    clear
}

/// What a game was like, as far as it can be steered.
struct Shape {
    plies: usize,
    /// When the last queen left the board.
    queens_gone: Option<usize>,
    /// The ply, and whether to the king's side.
    castled: Option<(usize, bool)>,
    they_castled: Option<(usize, bool)>,
    faced_bishops: bool,
    ending: Option<Trade>,
}

impl Shape {
    const EARLY: usize = 40;
    const CASTLED_BY: usize = 30;

    fn of(replay: &Replay, player: Color) -> Self {
        let them = player.opponent();
        let castling = |color: Color| {
            let first = usize::from(color == Color::Black);
            let own = replay.moves.iter().enumerate().skip(first).step_by(2);
            own.into_iter()
                .find(|(_, mv)| mv.is_castling())
                .map(|(ply, mv)| (ply, mv.flag == MoveFlag::KingCastle))
        };
        let queens = |board: &Board| {
            board.piece_count(Piece::Queen, Color::White)
                + board.piece_count(Piece::Queen, Color::Black)
        };
        let has_pair = |board: &Board, color| board.piece_count(Piece::Bishop, color) >= 2;
        Self {
            plies: replay.moves.len(),
            queens_gone: replay.boards.iter().position(|board| queens(board) == 0),
            castled: castling(player),
            they_castled: castling(them),
            faced_bishops: replay
                .boards
                .get(Self::EARLY)
                .is_some_and(|board| has_pair(board, them) && !has_pair(board, player)),
            ending: replay.boards.iter().find_map(ending),
        }
    }

    /// None when the game says nothing about it.
    fn has(&self, trade: Trade) -> Option<bool> {
        match trade {
            Trade::EarlyQueens => (self.plies > Self::EARLY)
                .then(|| self.queens_gone.is_some_and(|ply| ply <= Self::EARLY)),
            Trade::OppositeCastling => match (self.castled, self.they_castled) {
                (Some((_, own)), Some((_, other))) => Some(own != other),
                _ => None,
            },
            Trade::KingInCentre => (self.plies > Self::CASTLED_BY)
                .then(|| self.castled.is_none_or(|(ply, _)| ply >= Self::CASTLED_BY)),
            Trade::BishopPair => (self.plies > Self::EARLY).then_some(self.faced_bishops),
            _ => self.ending.map(|ending| ending == trade),
        }
    }
}

/// The ending on the board, once each side has one piece of the same worth, or none at all.
fn ending(board: &Board) -> Option<Trade> {
    let only = |color| {
        let mut officers = OFFICERS
            .into_iter()
            .flat_map(|piece| (0..board.piece_count(piece, color)).map(move |_| piece));
        (officers.next(), officers.next())
    };
    match (only(Color::White), only(Color::Black)) {
        ((None, None), (None, None)) => Some(Trade::PawnEnding),
        ((Some(a), None), (Some(b), None)) if value(a) == value(b) => Some(match a {
            Piece::Queen => Trade::QueenEnding,
            Piece::Rook => Trade::RookEnding,
            _ => Trade::KnightOrBishopEnding,
        }),
        _ => None,
    }
}

/// What somebody did at a place.
struct Visits<'a> {
    /// The game in which they came there first, and after how many of its moves.
    way: (&'a Moves, usize),
    times: u32,
    /// How often they made each move.
    moves: Vec<(&'a str, u32)>,
}

/// The opening moves that somebody with White or Black makes more than once, and that score much
/// worse on Lichess than the best one does.
pub fn slips(games: &[PlayerGame], they_have_white: bool) -> Vec<Slip> {
    const PLIES: usize = 20;
    const MORE_THAN_ONCE: u32 = 3;
    const SHARE: f64 = 0.25;
    const WORSE: f64 = 0.08;
    const KNOWN: u32 = 50;
    /// A rare move that did well may have been lucky, and is no measure for the others.
    const SOUND_SHARE: f64 = 0.02;
    const MOST: usize = 6;
    types::init();
    let mut seen: BTreeMap<u64, Visits> = BTreeMap::new();
    for game in games.iter().filter(|game| game.white == they_have_white) {
        let Ok(mut board) = Board::from_fen(START_FEN) else {
            break;
        };
        for (ply, uci) in game.moves.iter().take(PLIES).enumerate() {
            let Some(mv) = pgn::resolve_uci(&board, uci) else {
                break;
            };
            if (ply % 2 == 0) == they_have_white {
                let visits = seen.entry(place_key(&board)).or_insert_with(|| Visits {
                    way: (&game.moves, ply),
                    times: 0,
                    moves: Vec::new(),
                });
                visits.times += 1;
                match visits.moves.iter_mut().find(|(known, _)| *known == uci) {
                    Some((_, times)) => *times += 1,
                    None => visits.moves.push((uci, 1)),
                }
            }
            board.make_move(mv);
        }
    }
    let own = |white_percent: u8, white: bool| {
        let score = f64::from(white_percent) / 100.0;
        if white { score } else { 1.0 - score }
    };
    let mut found = Vec::new();
    for visits in seen
        .into_values()
        .filter(|visits| visits.times >= MORE_THAN_ONCE)
    {
        let (of, mut moves) = (visits.times, visits.moves);
        moves.sort_unstable();
        let (game, plies) = visits.way;
        let way = game
            .iter()
            .take(plies)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let Some(board) = Replay::of(START_FEN, &way).map(|replay| replay.last().clone()) else {
            continue;
        };
        let known = played::moves(&board)
            .filter(|one| one.games >= KNOWN)
            .collect::<Vec<_>>();
        let score = |one: &played::Played| own(one.score(), they_have_white);
        let all = known.iter().map(|one| one.games).sum::<u32>();
        let sound = known
            .iter()
            .filter(|one| f64::from(one.games) >= SOUND_SHARE * f64::from(all));
        let Some(best) = sound.map(score).reduce(f64::max) else {
            continue;
        };
        for (uci, times) in moves {
            let share = f64::from(times) / f64::from(of);
            let Some(weak) = known.iter().find(|one| one.mv.to_string() == uci) else {
                continue;
            };
            if times < MORE_THAN_ONCE || share < SHARE || best - score(weak) < WORSE {
                continue;
            }
            let mut moves = way.clone();
            moves.push(uci.to_owned());
            let reply = weak.mv.find(&board).and_then(|mv| {
                let mut next = board.clone();
                next.make_move(mv);
                played::moves(&next)
                    .filter(|one| one.games >= KNOWN / 2)
                    .max_by_key(|one| {
                        if they_have_white {
                            100 - one.score()
                        } else {
                            one.score()
                        }
                    })
                    .map(|one| one.mv.to_string())
            });
            found.push(Slip {
                name: names::of_game(START_FEN, &moves).map(|named| named.name),
                moves,
                reply,
                times,
                of,
                scores: score(weak),
                best,
            });
        }
    }
    let worth = |slip: &Slip| (slip.best - slip.scores) * f64::from(slip.times).sqrt();
    found.sort_by(|a, b| worth(b).total_cmp(&worth(a)));
    found.truncate(MOST);
    found
}

/// A tactic that wins against a mistake, named after the moves an engine gives.
pub fn motif_of(fen: &str, line: &[String], loser_is_white: bool) -> Option<Motif> {
    types::init();
    let player = if loser_is_white {
        Color::White
    } else {
        Color::Black
    };
    first_loss(&Replay::of(fen, line)?, player).map(|(motif, _)| motif)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(moves: &str) -> Vec<String> {
        moves.split(' ').map(str::to_owned).collect()
    }

    fn game(white: bool, outcome: Outcome, moves: &str) -> PlayerGame {
        PlayerGame {
            id: String::new(),
            white,
            outcome,
            moves: Moves::new(&line(moves)),
            date: "2026.12.01".to_owned(),
            speed: None,
            rating: None,
            on_time: false,
            care: None,
        }
    }

    fn motif(fen: &str, moves: &str, loser_is_white: bool) -> Option<Motif> {
        motif_of(fen, &line(moves), loser_is_white)
    }

    #[test]
    fn tactics_are_told_apart() {
        // Nc7+ hits the king and the rook.
        let fork = "r3k3/8/8/3N4/8/8/8/4K3 w - - 0 1";
        assert_eq!(
            motif(fork, "d5c7 e8d7 c7a8", false),
            Some(Motif::KnightFork)
        );
        let pawn = "4k3/8/2n1r3/8/3P4/8/8/6K1 w - - 0 1";
        assert_eq!(motif(pawn, "d4d5 e6e7 d5c6", false), Some(Motif::PawnFork));
        // Re1+ drives the king away from the queen behind it.
        let skewer = "4q3/8/8/4k3/8/8/8/R5K1 w - - 0 1";
        assert_eq!(motif(skewer, "a1e1 e5d6 e1e8", false), Some(Motif::Skewer));
        // The bishop leaves with check, and the rook behind it takes the queen.
        let unveiled = "3q3k/8/8/3B4/8/8/8/3R2K1 w - - 0 1";
        let found = motif(unveiled, "d5e4 h8g8 d1d8", false);
        assert_eq!(found, Some(Motif::DiscoveredAttack));
        let pin = "4k3/8/4n3/8/8/8/8/4RK2 w - - 0 1";
        assert_eq!(motif(pin, "e1e6", false), Some(Motif::Pin));
        let left = "4k3/8/8/n7/8/8/8/R3K3 w - - 0 1";
        assert_eq!(motif(left, "a1a5", false), Some(Motif::HangingPiece));
        // The queen takes a pawn that is defended.
        let greedy = "4k3/2p5/3p4/8/8/8/3Q4/4K3 w - - 0 1";
        assert_eq!(motif(greedy, "d2d6 c7d6", true), Some(Motif::BadExchange));
        let queen = "7k/P7/8/8/8/8/8/K7 w - - 0 1";
        assert_eq!(motif(queen, "a7a8q", false), Some(Motif::Promotion));
    }

    #[test]
    fn even_exchanges_and_lost_games_are_no_tactics() {
        let even = "4k3/2p5/3n4/8/8/8/3R4/4K3 w - - 0 1";
        assert_eq!(motif(even, "d2d6 c7d6", false), None);
        let lost = "4k3/8/8/n7/8/8/8/RQ2K3 w - - 0 1";
        assert_eq!(motif(lost, "a1a5", false), None, "it was lost before");
    }

    #[test]
    fn mates_have_their_names() {
        let pattern = |fen: &str, ply| {
            types::init();
            mate_pattern(&Board::from_fen(fen).expect("a position"), ply)
        };
        let back_rank = "3R2k1/5ppp/8/8/8/8/8/6K1 b - - 0 1";
        assert_eq!(pattern(back_rank, 60), Some(MatePattern::BackRank));
        let smothered = "6rk/5Npp/8/8/8/8/8/6K1 b - - 0 1";
        assert_eq!(pattern(smothered, 60), Some(MatePattern::Smothered));
        let scholar = "r1bqkb1r/pppp1Qpp/2n2n2/4p3/2B1P3/8/PPPP1PPP/RNB1K1NR b KQkq - 0 4";
        assert_eq!(pattern(scholar, 7), Some(MatePattern::EarlyQueen));
        let ladder = "R6k/1R6/8/8/8/8/8/6K1 b - - 0 1";
        assert_eq!(pattern(ladder, 90), Some(MatePattern::Ladder));
        let beside = "7k/6Q1/5K2/8/8/8/8/8 b - - 0 1";
        assert_eq!(pattern(beside, 90), Some(MatePattern::SupportedQueen));
        assert_eq!(pattern(START_FEN, 0), None);
    }

    #[test]
    fn lost_games_show_what_keeps_happening() {
        let scholar = "e2e4 e7e5 f1c4 b8c6 d1h5 g8f6 h5f7";
        let games = [
            vec![game(false, Outcome::Lost, scholar); 3],
            vec![game(true, Outcome::Won, scholar); 2],
        ]
        .concat();
        let spots = find(&games);
        assert_eq!(spots.lost, 3);
        assert_eq!(spots.mates[0].what, MatePattern::EarlyQueen);
        assert_eq!(spots.mates[0].examples.len(), 3);
        assert_eq!(spots.mates[0].examples[0], Example { game: 0, ply: 6 });
        assert_eq!(spots.mated_uncastled, 3);
        assert!(spots.trades.is_empty());
    }

    #[test]
    fn a_trade_counts_when_the_results_differ_clearly() {
        let split = |with: (u32, u32), without: (u32, u32)| {
            let record = |(wins, losses)| Record {
                wins,
                draws: 0,
                losses,
            };
            Split {
                trade: Trade::EarlyQueens,
                with: record(with),
                without: record(without),
            }
        };
        let clear = |one: Split| {
            let mut all = [one; Trade::ALL.len()];
            all[1..].fill(split((0, 0), (0, 0)));
            clear_ones(all)
        };
        let bad = clear(split((2, 18), (15, 15)));
        assert!(bad[0].they_suffer());
        assert_eq!(bad[0].trade.plan(true), "Trade queens early.");
        assert!(clear(split((9, 11), (15, 15))).is_empty());
        assert!(clear(split((0, 4), (15, 15))).is_empty(), "too few games");
    }

    #[test]
    fn queens_that_leave_early_are_noticed() {
        let moves = "e2e4 e7e5 g1f3 d7d6 d2d4 d6e5 d4e5 d8d1 e1d1";
        let replay = Replay::of(START_FEN, &line("e2e4 d7d6 d2d4 e7e5 d4e5 d6e5 d1d8 e8d8"));
        let shape = Shape::of(&replay.expect("legal"), Color::Black);
        assert_eq!(shape.queens_gone, Some(8));
        assert_eq!(
            shape.has(Trade::EarlyQueens),
            None,
            "the game was too short"
        );
        assert!(
            Replay::of(START_FEN, &line(moves)).is_none(),
            "an illegal move"
        );
    }

    #[test]
    fn endings_are_named_after_their_pieces() {
        let of = |fen| {
            types::init();
            ending(&Board::from_fen(fen).expect("a position"))
        };
        assert_eq!(
            of("4k3/r6p/8/8/8/8/P6R/4K3 w - - 0 1"),
            Some(Trade::RookEnding)
        );
        let minor = "4k3/b6p/8/8/8/8/P6N/4K3 w - - 0 1";
        assert_eq!(of(minor), Some(Trade::KnightOrBishopEnding));
        assert_eq!(
            of("4k3/7p/8/8/8/8/P7/4K3 w - - 0 1"),
            Some(Trade::PawnEnding)
        );
        assert_eq!(of("4k3/r6p/8/8/8/8/P6N/4K3 w - - 0 1"), None);
        assert_eq!(of(START_FEN), None);
    }

    #[test]
    fn a_weak_move_they_repeat_is_found_with_its_answer() {
        let way = "e2e4 e7e5 g1f3 b8c6 f1c4 h7h6";
        let games = vec![game(false, Outcome::Lost, &format!("{way} e1g1 g8f6")); 4];
        let slips = slips(&games, false);
        let slow = slips
            .iter()
            .find(|slip| slip.moves == line(way))
            .expect("the weak move");
        assert_eq!((slow.times, slow.of), (4, 4));
        assert!(slow.best - slow.scores >= 0.08);
        assert!(slow.reply.is_some());
        assert!(slips_are_empty_for_good_moves());
    }

    fn slips_are_empty_for_good_moves() -> bool {
        let sound = vec![game(false, Outcome::Lost, "e2e4 e7e5 g1f3 b8c6"); 4];
        slips(&sound, false).is_empty()
    }

    #[test]
    fn every_weakness_has_puzzles_that_exist() {
        let motifs = [
            Motif::KnightFork,
            Motif::PawnFork,
            Motif::DoubleAttack,
            Motif::Skewer,
            Motif::DiscoveredAttack,
            Motif::Pin,
            Motif::HangingPiece,
            Motif::BadExchange,
            Motif::Promotion,
        ];
        assert!(motifs.iter().all(|motif| motif.theme().is_some()));
        let mates = [
            MatePattern::BackRank,
            MatePattern::Smothered,
            MatePattern::EarlyQueen,
            MatePattern::SupportedQueen,
            MatePattern::Ladder,
            MatePattern::Rook,
        ];
        assert!(mates.iter().all(|mate| mate.theme().is_some()));
    }
}
