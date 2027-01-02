//! Chess moves in plain words. Everything said here is looked up on the board: what a move takes,
//! attacks, protects, pins or opens, and what can be taken after it.

use types::bitboard::iter_bits;
use types::board::attack_tables::{
    all_attackers, bishop_attacks, king_attacks, knight_attacks, pawn_attacks, queen_attacks,
    rook_attacks,
};
use types::{Bitboard, Board, Color, Move, Piece, Square};

use crate::exchange::{self, Gain, gains, in_danger, passed, value, won_on};
use crate::outcome::{Course, Forecast, outcome};
use crate::pgn::uci_to_san;

/// Something that is true of a position, and the squares it is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remark {
    pub text: String,
    pub squares: Vec<Square>,
}

/// One thing that a move does, as the end of a sentence: "protects the pawn on e4".
#[derive(Clone, Debug, PartialEq, Eq)]
struct Deed {
    /// What matters most is said first.
    weight: u8,
    text: String,
    squares: Vec<Square>,
}

/// A move with the positions around it.
pub struct Step {
    pub before: Board,
    pub played: Move,
    pub after: Board,
    /// The move before it, and whether that took something.
    previous: Option<(Move, bool)>,
}

impl Step {
    pub fn new(before: &Board, played: Move, previous: Option<(Move, bool)>) -> Self {
        let mut after = before.clone();
        after.make_move(played);
        Self {
            before: before.clone(),
            played,
            after,
            previous,
        }
    }

    /// Plays the last of `moves` from `fen`. `None` without moves, when one of them is illegal, or
    /// when the game has the rules of a variant: what is said here is true of chess only.
    pub fn last_of(fen: &str, moves: &[String]) -> Option<Self> {
        types::init();
        let mut board = Board::from_fen(fen).ok()?;
        if board.game().is_some() {
            return None;
        }
        let (last, earlier) = moves.split_last()?;
        let mut previous = None;
        for uci in earlier {
            let played = find(&board, uci)?;
            previous = Some((played, played.is_capture()));
            board.make_move(played);
        }
        let played = find(&board, last)?;
        Some(Self::new(&board, played, previous))
    }

    pub fn side(&self) -> Color {
        self.before.side_to_move
    }

    pub fn piece(&self) -> Piece {
        self.before
            .piece_on(self.played.from)
            .map_or(Piece::Pawn, |(piece, _)| piece)
    }

    pub fn san(&self) -> String {
        uci_to_san(&self.before, &self.played.to_uci())
    }

    /// Whether it takes back what the last move took.
    pub fn takes_back(&self) -> bool {
        self.played.is_capture()
            && self
                .previous
                .is_some_and(|(before, took)| took && before.to == self.played.to)
    }

    /// "Re1 protects the pawn on e4 and brings the rook to the open e-file."
    pub fn sentence(&self) -> Remark {
        self.sentence_with(3)
    }

    fn sentence_with(&self, most: usize) -> Remark {
        let mut deeds = self.deeds();
        deeds.sort_by_key(|deed| std::cmp::Reverse(deed.weight));
        deeds.truncate(most);
        let mut squares = vec![self.played.to];
        for square in deeds.iter().flat_map(|deed| &deed.squares) {
            if !squares.contains(square) {
                squares.push(*square);
            }
        }
        let words: Vec<String> = deeds.into_iter().map(|deed| deed.text).collect();
        Remark {
            text: format!("{} {}.", self.san(), listed(&words)),
            squares,
        }
    }

    fn deeds(&self) -> Vec<Deed> {
        let mut after = self.after.clone();
        if after.is_checkmate() {
            return vec![deed(255, "is checkmate", [])];
        }
        if after.is_stalemate() {
            return vec![deed(255, "ends the game: that is stalemate", [])];
        }
        let mut deeds = Vec::new();
        self.say_check(&mut deeds);
        self.say_exchange(&mut deeds);
        self.say_threats(&mut deeds);
        self.say_protection(&mut deeds);
        self.say_lines(&mut deeds);
        self.say_king(&mut deeds);
        self.say_pawn(&mut deeds);
        self.say_piece(&mut deeds);
        if deeds.is_empty() {
            deeds.push(self.quiet());
        }
        deeds
    }

    fn say_check(&self, deeds: &mut Vec<Deed>) {
        if self.before.in_check() {
            let king = self.before.king_square(self.side());
            let text = if self.played.from == king {
                "steps out of check"
            } else if self.played.is_capture() {
                "answers the check"
            } else {
                "blocks the check"
            };
            deeds.push(deed(190, text, []));
        }
        if !self.after.in_check() {
            return;
        }
        let king = self.after.king_square(self.after.side_to_move);
        let checkers = attackers(&self.after, king, self.side());
        let text = match checkers.as_slice() {
            [_, _, ..] => "gives check with two pieces at once".to_owned(),
            [from] if *from != self.landing() => {
                format!("uncovers a check from {}", named(&self.after, *from))
            }
            _ => "gives check".to_owned(),
        };
        deeds.push(deed(200, text, [king]));
    }

    /// Where the piece stands after the move. A castling move may be written as the king taking
    /// its rook.
    fn landing(&self) -> Square {
        if self.played.is_castling() {
            self.after.king_square(self.side())
        } else {
            self.played.to
        }
    }

    fn say_exchange(&self, deeds: &mut Vec<Deed>) {
        let to = self.played.to;
        let piece = self.piece();
        if self.played.is_promotion() {
            let new = self.played.promotion.unwrap_or(Piece::Queen);
            deeds.push(deed(
                230,
                format!("turns the pawn into a {}", name(new)),
                [],
            ));
        }
        if self.played.is_castling() {
            return;
        }
        let lost = won_on(&self.after, to);
        if !self.played.is_capture() {
            if lost >= 2 * exchange::PAWN {
                let taker = gains(&self.after)
                    .into_iter()
                    .find(|gain| gain.by.to == to)
                    .map(|gain| uci_to_san(&self.after, &gain.by.to_uci()));
                let text = match taker {
                    Some(taker) => format!("puts the {} where {taker} can take it", name(piece)),
                    None => format!("offers the {}", name(piece)),
                };
                deeds.push(deed(150, text, [to]));
            }
            return;
        }
        let Some((taken, _)) = self.before.piece_on(to) else {
            deeds.push(deed(170, "takes the pawn in passing", []));
            return;
        };
        let (got, gave) = (value(taken), lost);
        let text = if self.takes_back() {
            format!("takes back on {to}")
        } else if gave == 0 {
            match taken {
                Piece::Pawn => format!("takes the pawn on {to}"),
                _ => format!("takes the {} on {to} for nothing", name(taken)),
            }
        } else if (got - gave).abs() <= 50 {
            if taken == piece {
                format!("trades {}s", name(piece))
            } else {
                format!("trades the {} for the {}", name(piece), name(taken))
            }
        } else if got > gave {
            format!(
                "takes the {} and gives the {} for it",
                name(taken),
                name(piece)
            )
        } else {
            format!("gives the {} for the {} on {to}", name(piece), name(taken))
        };
        deeds.push(deed(180, text, [to]));
    }

    /// What could be taken next, if the other side did nothing about it, and could not before.
    fn new_threats(&self) -> Vec<Gain> {
        let Some(next) = passed(&self.after) else {
            return self.attacks_with_check();
        };
        let known = gains(&self.before);
        gains(&next)
            .into_iter()
            .filter(|gain| {
                known
                    .iter()
                    .all(|old| old.by.to != gain.by.to || old.worth < gain.worth)
            })
            .collect()
    }

    /// What a move that gives check attacks besides the king, which has to be answered first.
    fn attacks_with_check(&self) -> Vec<Gain> {
        let to = self.landing();
        let (side, them) = (self.side(), self.after.side_to_move);
        let mut found = Vec::new();
        for target in iter_bits(self.after.color_occupancy(them)).map(Square::from_index) {
            let worth = exchange::value_on(&self.after, target);
            if target == self.after.king_square(them) {
                continue;
            }
            let before = attackers(&self.before, target, side);
            let alone = attackers(&self.after, target, them).is_empty();
            for from in attackers(&self.after, target, side) {
                let given = exchange::value_on(&self.after, from);
                let won = if alone { worth } else { worth - given };
                if won > 50 && (from == to || !before.contains(&from)) {
                    found.push(Gain {
                        by: Move::capture(from, target),
                        worth: won,
                    });
                }
            }
        }
        found.sort_by_key(|gain| -gain.worth);
        found
    }

    /// A mate that the next move would give, and could not before.
    fn say_mate(&self, deeds: &mut Vec<Deed>) -> Option<Square> {
        let next = passed(&self.after)?;
        let mate = mate_in_one(&next)?;
        if mate_in_one(&self.before).is_some() {
            return None;
        }
        let san = uci_to_san(&next, &mate.to_uci());
        deeds.push(deed(205, format!("threatens mate with {san}"), [mate.to]));
        Some(mate.to)
    }

    /// The pieces that the one that moved attacks at once: two or more. Pawns do not count.
    pub(crate) fn forked(&self) -> Vec<Square> {
        self.forked_by(&self.new_threats())
    }

    fn forked_by(&self, threats: &[Gain]) -> Vec<Square> {
        let to = self.landing();
        let mut targets: Vec<Square> = threats
            .iter()
            .filter(|gain| gain.by.from == to)
            .map(|gain| gain.by.to)
            .filter(|square| exchange::value_on(&self.after, *square) > exchange::PAWN)
            .collect();
        let king = self.after.king_square(self.after.side_to_move);
        if self.after.in_check() && attackers(&self.after, king, self.side()).contains(&to) {
            targets.insert(0, king);
        }
        let safe = won_on(&self.after, to) < exchange::PAWN;
        if safe && targets.len() >= 2 {
            targets
        } else {
            Vec::new()
        }
    }

    fn say_threats(&self, deeds: &mut Vec<Deed>) {
        let to = self.landing();
        let mate = self.say_mate(deeds);
        let mut threats = self.new_threats();
        threats.retain(|gain| Some(gain.by.to) != mate);
        let safe = won_on(&self.after, to) < exchange::PAWN;
        let attacked = threats.iter().find(|gain| gain.by.from == to);
        let targets = self.forked_by(&threats);
        if !targets.is_empty() {
            let names: Vec<String> = targets
                .iter()
                .map(|square| format!("the {}", name_on(&self.after, *square)))
                .collect();
            deeds.push(deed(210, format!("forks {}", listed(&names)), targets));
        } else if let Some(target) = attacked.filter(|_| safe) {
            let target = target.by.to;
            let text = format!("attacks {}", named(&self.after, target));
            deeds.push(deed(140, text, [target]));
        }
        if let Some(other) = threats.iter().find(|gain| gain.by.from != to) {
            let text = format!(
                "opens an attack on {} by {}",
                named(&self.after, other.by.to),
                named(&self.after, other.by.from)
            );
            deeds.push(deed(145, text, [other.by.to, other.by.from]));
        }
    }

    fn say_protection(&self, deeds: &mut Vec<Deed>) {
        let before = in_danger(&self.before);
        if before.is_empty() {
            return;
        }
        let after = gains(&self.after);
        let to = self.landing();
        for danger in before {
            let square = danger.by.to;
            if square == self.played.from {
                if won_on(&self.after, to) < exchange::PAWN && !self.played.is_capture() {
                    let text = format!("brings the {} out of danger", name(self.piece()));
                    deeds.push(deed(160, text, [to]));
                }
                continue;
            }
            let still = after.iter().any(|gain| gain.by.to == square);
            if still || danger.by.from == self.played.to {
                continue;
            }
            let guards = attackers(&self.after, square, self.side());
            let text = if guards.contains(&to) {
                format!("protects {}", named(&self.after, square))
            } else if guards.len() > attackers(&self.before, square, self.side()).len() {
                format!("clears the way to protect {}", named(&self.after, square))
            } else if self.after.in_check() {
                // The check holds the other side back, and not for long.
                continue;
            } else {
                format!("shields {}", named(&self.after, square))
            };
            deeds.push(deed(135, text, [square]));
        }
    }

    /// Pins and skewers along the lines of the piece that moved.
    fn say_lines(&self, deeds: &mut Vec<Deed>) {
        let to = self.landing();
        let Some((piece, _)) = self.after.piece_on(to) else {
            return;
        };
        for (front, back) in lines_through(&self.after, piece, to) {
            let (near, far) = (name_on(&self.after, front), name_on(&self.after, back));
            let worth = |square| exchange::value_on(&self.after, square);
            if worth(front) == exchange::PAWN {
                continue;
            }
            if worth(back) > worth(front) && worth(back) >= 900 {
                let text = format!("pins the {near} on {front} to the {far}");
                deeds.push(deed(138, text, [front, back]));
            } else if worth(front) > worth(back)
                && worth(back) >= 300
                && worth(front) > value(piece)
                && attackers(&self.after, back, self.after.side_to_move).is_empty()
            {
                let text = format!("attacks the {near} and the {far} behind it");
                deeds.push(deed(195, text, [front, back]));
            }
        }
    }

    fn say_king(&self, deeds: &mut Vec<Deed>) {
        if self.played.is_castling() {
            let text = "castles: the king is safe and the rook joins the game";
            deeds.push(deed(130, text, []));
            return;
        }
        let side = self.side();
        if self.piece() == Piece::King && !self.before.in_check() {
            if is_ending(&self.after) {
                let nearer = |square| from_centre(square);
                if nearer(self.played.to) < nearer(self.played.from) {
                    deeds.push(deed(90, "brings the king into the game", []));
                }
            } else if may_castle(&self.before, side) {
                deeds.push(deed(120, "gives up castling", []));
            }
        }
        // A pawn in front of a king on its first rank steps up.
        let king = self.after.king_square(side);
        let home = own_rank(king, side) == 0;
        let beside = self.played.from.file().abs_diff(king.file()) <= 1;
        if home
            && beside
            && self.piece() == Piece::Pawn
            && own_rank(self.played.from, side) == 1
            && !is_ending(&self.after)
            && king.file().abs_diff(4) >= 2
        {
            let text = "gives the king a way out of the back rank";
            deeds.push(deed(60, text, [self.played.from]));
        }
    }

    fn say_pawn(&self, deeds: &mut Vec<Deed>) {
        if self.piece() != Piece::Pawn || self.played.is_promotion() {
            return;
        }
        let side = self.side();
        let (from, to) = (self.played.from, self.played.to);
        if is_passed(&self.after, to, side) {
            let left = 7 - own_rank(to, side);
            let text = match (is_passed(&self.before, from, side), left) {
                (false, _) => "makes a passed pawn".to_owned(),
                (true, 1) => "brings the passed pawn one step from queening".to_owned(),
                (true, left) => format!("brings the passed pawn within {left} steps of queening"),
            };
            deeds.push(deed(132, text, [to]));
            return;
        }
        let them = side.opponent();
        let hits = Bitboard::from(pawn_attacks(side.index(), to.index()));
        let met = iter_bits(hits & self.after.piece_bb(Piece::Pawn, them)).next();
        if let Some(met) = met.filter(|_| !self.played.is_capture()) {
            let met = Square::from_index(met);
            deeds.push(deed(100, format!("challenges the pawn on {met}"), [met]));
        }
        let centre = matches!(to, Square::D4 | Square::E4 | Square::D5 | Square::E5);
        if centre && self.before.fullmove_number <= 15 && own_rank(to, side) == 3 {
            deeds.push(deed(95, "takes space in the centre", []));
        } else if matches!(to.file(), 2 | 5) && own_rank(to, side) == 3 && met_centre(hits) {
            deeds.push(deed(70, "fights for the centre from the side", []));
        }
        let waiting = |file: u8, piece| {
            let home = Square::from_file_rank(file, if side == Color::White { 0 } else { 7 });
            self.after.piece_of_color_on(home, side) == Some(piece)
        };
        let text = match from.file() {
            4 if waiting(5, Piece::Bishop) && waiting(3, Piece::Queen) => {
                "opens the way for the bishop and the queen"
            }
            4 if waiting(5, Piece::Bishop) => "opens the way for the bishop",
            3 if waiting(2, Piece::Bishop) => "opens the way for the bishop",
            1 if waiting(2, Piece::Bishop) => "makes room for the bishop",
            6 if waiting(5, Piece::Bishop) => "makes room for the bishop",
            _ => {
                self.say_guarded_square(deeds);
                return;
            }
        };
        if own_rank(from, side) == 1 {
            deeds.push(deed(80, text, []));
        }
    }

    /// h3 keeps a bishop or a knight away from g4.
    fn say_guarded_square(&self, deeds: &mut Vec<Deed>) {
        let side = self.side();
        let them = side.opponent();
        if !matches!(self.played.from.file(), 0 | 7) || own_rank(self.played.to, side) != 2 {
            return;
        }
        for index in iter_bits(pawn_attacks(side.index(), self.played.to.index())) {
            let square = Square::from_index(index);
            let wanted = attackers(&self.before, square, them)
                .into_iter()
                .filter_map(|from| self.before.piece_on(from))
                .find(|(piece, _)| matches!(piece, Piece::Bishop | Piece::Knight));
            if let Some((piece, _)) = wanted {
                let text = format!("keeps the {} away from {square}", name(piece));
                deeds.push(deed(75, text, [square]));
            }
        }
    }

    fn say_piece(&self, deeds: &mut Vec<Deed>) {
        let side = self.side();
        let piece = self.piece();
        let (from, to) = (self.played.from, self.played.to);
        match piece {
            Piece::Knight | Piece::Bishop => {
                if own_rank(from, side) == 0 && self.before.fullmove_number <= 20 {
                    deeds.push(deed(85, format!("brings out the {}", name(piece)), []));
                }
                if piece == Piece::Knight && self.is_post(to) {
                    let text = format!("gives the knight a post on {to} that no pawn can attack");
                    deeds.push(deed(110, text, [to]));
                }
            }
            Piece::Rook | Piece::Queen => {
                let file = 0x0101_0101_0101_0101_u64 << to.file();
                let own = self.after.piece_bb(Piece::Pawn, side) & file;
                let theirs = self.after.piece_bb(Piece::Pawn, side.opponent()) & file;
                let letter = to.file_char();
                let left = self.played.from.file() != to.file();
                if left && own == 0 && piece == Piece::Rook {
                    let kind = if theirs == 0 { "open" } else { "half-open" };
                    let text = format!("puts the rook on the {kind} {letter}-file");
                    deeds.push(deed(105, text, []));
                }
                let others = self.after.piece_bb(Piece::Rook, side) & file & !to.bitboard();
                if left && piece == Piece::Rook && others != 0 {
                    let text = format!("doubles the rooks on the {letter}-file");
                    deeds.push(deed(108, text, []));
                }
                if piece == Piece::Rook && own_rank(to, side) == 6 && own_rank(from, side) != 6 {
                    deeds.push(deed(107, "takes the seventh rank", []));
                }
            }
            _ => {}
        }
    }

    /// A square in the other half that a pawn protects and no pawn can ever attack.
    fn is_post(&self, square: Square) -> bool {
        let side = self.side();
        let them = side.opponent();
        let guarded = pawn_attacks(them.index(), square.index())
            & self.after.piece_bb(Piece::Pawn, side)
            != 0;
        let chased = self
            .after
            .piece_squares(Piece::Pawn, them)
            .into_iter()
            .any(|pawn| {
                pawn.file().abs_diff(square.file()) == 1
                    && own_rank(pawn, side) > own_rank(square, side)
            });
        (4..=5).contains(&own_rank(square, side)) && guarded && !chased
    }

    /// For a move that does nothing of the above.
    fn quiet(&self) -> Deed {
        let piece = self.piece();
        let room = |board: &Board, square: Square| attacks_from(board, piece, square).count_ones();
        let to = self.landing();
        if matches!(
            piece,
            Piece::Knight | Piece::Bishop | Piece::Rook | Piece::Queen
        ) && room(&self.after, to) >= room(&self.before, self.played.from) + 2
        {
            return deed(10, format!("gives the {} more room", name(piece)), []);
        }
        match piece {
            Piece::Pawn => deed(10, "gains some space", []),
            _ => deed(10, format!("moves the {} and waits", name(piece)), []),
        }
    }
}

/// A position in plain words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decoded {
    /// What the last move does.
    pub played: Option<Remark>,
    /// What the last move leads to, or the first one of the line where no move was played.
    pub leads_to: Vec<Remark>,
    /// What stands out now.
    pub position: Vec<Remark>,
    /// What the next moves of an engine's line do, one remark for each.
    pub next: Vec<Remark>,
}

/// How many things are said about where a move leads.
const LEADS: usize = 3;

/// How many moves of a line are told.
const TOLD_MOVES: usize = 4;

/// Puts the position after `moves` into words, with the line that is expected from there.
pub fn decode(fen: &str, moves: &[String], next: Forecast<'_>) -> Option<Decoded> {
    types::init();
    let mut board = Board::from_fen(fen).ok()?;
    let kings = board
        .find_king(Color::White)
        .and(board.find_king(Color::Black));
    if board.game().is_some() || kings.is_none() {
        return None;
    }
    let (mut last, mut before_last) = (None, None);
    for uci in moves {
        let played = find(&board, uci)?;
        let before = board.clone();
        board.make_move(played);
        before_last = last.replace((before, played));
    }
    let leads_to = if let Some((before, played)) = &last {
        outcome(
            &Course {
                before,
                earlier: before_last
                    .as_ref()
                    .filter(|(_, played)| played.is_capture())
                    .map(|(earlier, _)| earlier),
                played: *played,
                next,
            },
            LEADS,
        )
        .remarks
    } else if let Some((first, rest)) = next.line.split_first() {
        let course = Course {
            before: &board,
            earlier: None,
            played: find(&board, first)?,
            next: Forecast { line: rest, ..next },
        };
        outcome(&course, LEADS).remarks
    } else {
        Vec::new()
    };
    Some(Decoded {
        played: Step::last_of(fen, moves).map(|step| step.sentence()),
        leads_to,
        position: standing(&board),
        next: story(&board, next.line, TOLD_MOVES),
    })
}

impl Decoded {
    /// Everything as one text.
    pub fn text(&self) -> String {
        let known = self.played.iter().chain(&self.leads_to);
        let all = known.chain(&self.position).chain(&self.next);
        let lines: Vec<&str> = all.map(|remark| remark.text.as_str()).collect();
        lines.join("\n")
    }
}

/// What every move of a game does, for the comments of a file. Counted from 1.
pub fn comments_for_line(fen: &str, moves: &[String]) -> Vec<(usize, String)> {
    types::init();
    let board = Board::from_fen(fen).unwrap_or_else(|_| Board::new());
    story(&board, moves, moves.len())
        .into_iter()
        .enumerate()
        .map(|(index, remark)| (index + 1, remark.text))
        .collect()
}

/// What the side to move should know about a position: what is attacked, and what it can win.
pub fn standing(board: &Board) -> Vec<Remark> {
    types::init();
    let mut remarks = Vec::new();
    if board.game().is_some() || board.clone().is_game_over() {
        return remarks;
    }
    let (us, them) = (
        side_name(board.side_to_move),
        side_name(board.side_to_move.opponent()),
    );
    let san = |board: &Board, mv: Move| uci_to_san(board, &mv.to_uci());
    if board.in_check() {
        remarks.push(Remark {
            text: format!("{us} is in check."),
            squares: vec![board.king_square(board.side_to_move)],
        });
    }
    if let Some(next) = passed(board) {
        if let Some(mate) = mate_in_one(&next) {
            remarks.push(Remark {
                text: format!("{them} threatens mate with {}.", san(&next, mate)),
                squares: vec![mate.to],
            });
        }
        for gain in gains(&next).into_iter().take(2) {
            remarks.push(Remark {
                text: format!(
                    "{them} threatens {}, which wins {}.",
                    san(&next, gain.by),
                    prize(board, gain)
                ),
                squares: vec![gain.by.to, gain.by.from],
            });
        }
    }
    if let Some(mate) = mate_in_one(board) {
        remarks.push(Remark {
            text: format!("{us} can mate with {}.", san(board, mate)),
            squares: vec![mate.to],
        });
    } else {
        for gain in gains(board).into_iter().take(2) {
            remarks.push(Remark {
                text: format!(
                    "{us} can play {}, which wins {}.",
                    san(board, gain.by),
                    prize(board, gain)
                ),
                squares: vec![gain.by.to, gain.by.from],
            });
        }
    }
    remarks.extend(pinned(board));
    if remarks.is_empty() {
        remarks.push(Remark {
            text: "Nothing hangs, and nobody threatens anything.".to_owned(),
            squares: Vec::new(),
        });
    }
    remarks
}

/// What the first `most` moves of a line do, one remark for each.
pub fn story(board: &Board, line: &[String], most: usize) -> Vec<Remark> {
    types::init();
    if board.game().is_some() {
        return Vec::new();
    }
    let mut board = board.clone();
    let mut previous = None;
    let mut remarks = Vec::new();
    for uci in line.iter().take(most) {
        let Some(played) = find(&board, uci) else {
            break;
        };
        let step = Step::new(&board, played, previous);
        remarks.push(step.sentence_with(2));
        previous = Some((played, played.is_capture()));
        board = step.after;
    }
    remarks
}

/// "the knight on c6", or what an exchange leaves.
fn prize(board: &Board, gain: Gain) -> String {
    let (taken, whole) = (gain.by.to, exchange::value_on(board, gain.by.to));
    if gain.worth == whole {
        return named(board, taken);
    }
    let given = name_on(board, gain.by.from);
    format!("{} for the {given}", named(board, taken))
}

/// The pieces of either side that cannot leave without exposing their king.
fn pinned(board: &Board) -> Vec<Remark> {
    let mut remarks = Vec::new();
    for side in [board.side_to_move, board.side_to_move.opponent()] {
        for piece in [Piece::Bishop, Piece::Rook, Piece::Queen] {
            for from in board.piece_squares(piece, side) {
                for (front, back) in lines_through(board, piece, from) {
                    let held = board.piece_on(front).map(|(piece, _)| piece);
                    if back == board.king_square(side.opponent()) && held != Some(Piece::Pawn) {
                        remarks.push(Remark {
                            text: format!(
                                "{} is pinned to its king by {}.",
                                capital(&named(board, front)),
                                named(board, from)
                            ),
                            squares: vec![front, from],
                        });
                    }
                }
            }
        }
    }
    remarks
}

/// The first two enemy pieces on every line of a bishop, rook or queen.
fn lines_through(board: &Board, piece: Piece, from: Square) -> Vec<(Square, Square)> {
    let Some((_, side)) = board.piece_on(from) else {
        return Vec::new();
    };
    let straight = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    let slanted = [(1, 1), (1, -1), (-1, 1), (-1, -1)];
    let ways: Vec<(i8, i8)> = match piece {
        Piece::Bishop => slanted.to_vec(),
        Piece::Rook => straight.to_vec(),
        Piece::Queen => straight.into_iter().chain(slanted).collect(),
        _ => Vec::new(),
    };
    ways.into_iter()
        .filter_map(|(across, up)| {
            let mut met = (1..8_i8).filter_map(|far| {
                let file = u8::try_from(from.file() as i8 + across * far).ok()?;
                let rank = u8::try_from(from.rank() as i8 + up * far).ok()?;
                let on_board = file < 8 && rank < 8;
                let square = on_board.then(|| Square::from_file_rank(file, rank))?;
                board.piece_on(square).map(|(_, color)| (square, color))
            });
            match (met.next()?, met.next()?) {
                ((front, first), (back, second)) if first != side && second != side => {
                    Some((front, back))
                }
                _ => None,
            }
        })
        .collect()
}

pub(crate) fn mate_in_one(board: &Board) -> Option<Move> {
    let moves = board.clone().generate_legal_moves();
    moves.iter().copied().find(|mv| {
        let mut next = board.clone();
        next.make_move(*mv);
        next.in_check() && next.is_checkmate()
    })
}

pub(crate) fn find(board: &Board, uci: &str) -> Option<Move> {
    crate::pgn::resolve_uci(board, uci)
}

pub(crate) fn attackers(board: &Board, square: Square, side: Color) -> Vec<Square> {
    let all = all_attackers(
        square.index(),
        board.all_occupancy(),
        &board.pieces[Color::White.index()],
        &board.pieces[Color::Black.index()],
    );
    iter_bits(all & board.color_occupancy(side))
        .map(Square::from_index)
        .collect()
}

pub(crate) fn attacks_from(board: &Board, piece: Piece, square: Square) -> Bitboard {
    let (index, all) = (square.index(), board.all_occupancy());
    match piece {
        Piece::Pawn => {
            let side = board
                .piece_on(square)
                .map_or(Color::White, |(_, side)| side);
            pawn_attacks(side.index(), index)
        }
        Piece::Knight => knight_attacks(index),
        Piece::Bishop => bishop_attacks(index, all),
        Piece::Rook => rook_attacks(index, all),
        Piece::Queen => queen_attacks(index, all),
        Piece::King => king_attacks(index),
    }
}

/// The rank of a square as its side counts them, from 0.
pub(crate) const fn own_rank(square: Square, side: Color) -> u8 {
    match side {
        Color::White => square.rank(),
        Color::Black => 7 - square.rank(),
    }
}

pub(crate) fn is_passed(board: &Board, square: Square, side: Color) -> bool {
    !board
        .piece_squares(Piece::Pawn, side.opponent())
        .into_iter()
        .any(|pawn| {
            pawn.file().abs_diff(square.file()) <= 1
                && own_rank(pawn, side) > own_rank(square, side)
        })
}

pub(crate) const fn may_castle(board: &Board, side: Color) -> bool {
    match side {
        Color::White => board.castling_rights & 0b0011 != 0,
        Color::Black => board.castling_rights & 0b1100 != 0,
    }
}

/// Few enough pieces are left for the kings to come out.
pub(crate) fn is_ending(board: &Board) -> bool {
    let pieces = |piece| {
        (board.piece_count(piece, Color::White) + board.piece_count(piece, Color::Black)) as i32
    };
    let left = [Piece::Knight, Piece::Bishop, Piece::Rook, Piece::Queen]
        .into_iter()
        .map(|piece| pieces(piece) * value(piece))
        .sum::<i32>();
    left <= if pieces(Piece::Queen) == 0 {
        2_700
    } else {
        2_000
    }
}

/// How many king's moves a square is from the centre.
pub(crate) fn from_centre(square: Square) -> u8 {
    let off = |line: u8| if line < 4 { 3 - line } else { line - 4 };
    off(square.file()).max(off(square.rank()))
}

fn met_centre(hits: Bitboard) -> bool {
    let centre = [Square::D4, Square::E4, Square::D5, Square::E5];
    centre.iter().any(|square| hits & square.bitboard() != 0)
}

pub const fn name(piece: Piece) -> &'static str {
    match piece {
        Piece::Pawn => "pawn",
        Piece::Knight => "knight",
        Piece::Bishop => "bishop",
        Piece::Rook => "rook",
        Piece::Queen => "queen",
        Piece::King => "king",
    }
}

fn name_on(board: &Board, square: Square) -> &'static str {
    board
        .piece_on(square)
        .map_or("square", |(piece, _)| name(piece))
}

/// "the knight on c6"
pub(crate) fn named(board: &Board, square: Square) -> String {
    format!("the {} on {square}", name_on(board, square))
}

pub(crate) const fn side_name(side: Color) -> &'static str {
    match side {
        Color::White => "White",
        Color::Black => "Black",
    }
}

fn deed(weight: u8, text: impl Into<String>, squares: impl Into<Vec<Square>>) -> Deed {
    Deed {
        weight,
        text: text.into(),
        squares: squares.into(),
    }
}

/// "a", "a and b", "a, b and c"
pub(crate) fn listed(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

pub(crate) fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opening::START_FEN;

    fn after(line: &[String]) -> Forecast<'_> {
        Forecast {
            line,
            ..Forecast::default()
        }
    }

    #[test]
    fn where_a_move_leads_is_told_with_it() {
        let words = |text: &str| text.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let (moves, line) = (
            words("e2e4 e7e5 g1f3 f7f6"),
            words("f3e5 d8e7 e5f3 e7e4 f1e2 d7d5"),
        );
        let decoded = decode(START_FEN, &moves, after(&line)).expect("legal moves");
        // Black gets the pawn back, so nothing is lost.
        let loses = |remark: &Remark| remark.text.contains("loses a pawn");
        assert!(!decoded.leads_to.iter().any(loses), "{decoded:?}");
        let first = decode(START_FEN, &[], after(&moves)).expect("legal moves");
        assert!(first.leads_to.len() <= LEADS);
    }

    fn said(fen: &str, moves: &str) -> String {
        let moves: Vec<String> = moves.split_whitespace().map(str::to_owned).collect();
        Step::last_of(fen, &moves)
            .expect("a legal move")
            .sentence()
            .text
    }

    #[test]
    fn openings_are_told_as_they_are() {
        for (moves, words) in [
            (
                "e2e4",
                "e4 takes space in the centre and opens the way for the bishop and the queen.",
            ),
            (
                "e2e4 e7e5 g1f3",
                "Nf3 attacks the pawn on e5 and brings out the knight.",
            ),
            (
                "e2e4 e7e5 g1f3 b8c6",
                "Nc6 protects the pawn on e5 and brings out the knight.",
            ),
            (
                "e2e4 e7e5 g1f3 b8c6 f1b5 a7a6",
                "a6 attacks the bishop on b5.",
            ),
            (
                "e2e4 e7e5 g1f3 b8c6 f1b5 a7a6 b5a4",
                "Ba4 brings the bishop out of danger.",
            ),
            (
                "e2e4 d7d5 e4d5 d8d5 b1c3",
                "Nc3 attacks the queen on d5 and brings out the knight.",
            ),
            ("e2e4 d7d5 e4d5 d8d5", "Qxd5 takes back on d5."),
            (
                "e2e4 e7e5 g1f3 b8c6 f1c4 f8c5 e1g1",
                "O-O castles: the king is safe and the rook joins the game.",
            ),
            ("f2f3 e7e5 g2g4 d8h4", "Qh4# is checkmate."),
            (
                "e2e4 e7e5 d1h5 b8c6 f1c4",
                "Bc4 threatens mate with Qxf7# and brings out the bishop.",
            ),
        ] {
            assert_eq!(said(START_FEN, moves), words, "{moves}");
        }
    }

    #[test]
    fn tactics_have_their_names() {
        for (fen, played, words) in [
            (
                "r3k3/8/8/3N4/8/8/8/4K3 w - - 0 1",
                "d5c7",
                "Nc7+ forks the king and the rook and gives check.",
            ),
            (
                "4k3/8/2n5/8/8/8/4B3/4K3 w - - 0 1",
                "e2b5",
                "Bb5 attacks the knight on c6 and pins the knight on c6 to the king.",
            ),
            (
                "3qk3/8/8/8/8/3B4/8/3RK3 w - - 0 1",
                "d3b5",
                "Bb5+ gives check and opens an attack on the queen on d8 by the rook on d1.",
            ),
            (
                "4k3/8/8/8/8/2n5/8/R2QK3 w - - 0 1",
                "d1c2",
                "Qc2 brings the queen out of danger and attacks the knight on c3.",
            ),
            (
                "4k3/P7/8/8/8/8/8/4K3 w - - 0 1",
                "a7a8q",
                "a8=Q+ turns the pawn into a queen and gives check.",
            ),
            (
                "4k3/3p4/8/4N3/8/8/8/4K3 w - - 0 1",
                "e5d7",
                "Nxd7 gives the knight for the pawn on d7.",
            ),
        ] {
            assert_eq!(said(fen, played), words, "{played}");
        }
    }

    #[test]
    fn a_position_is_told_by_what_can_be_taken() {
        types::init();
        let told = |fen: &str| {
            let board = Board::from_fen(fen).expect("a position");
            let remarks = standing(&board);
            remarks.into_iter().map(|it| it.text).collect::<Vec<_>>()
        };
        assert_eq!(
            told(START_FEN),
            ["Nothing hangs, and nobody threatens anything."]
        );
        assert_eq!(
            told("4k3/8/8/3q4/8/8/8/K2R4 b - - 0 1")[0],
            "White threatens Rxd5, which wins the queen on d5."
        );
        let scholar = "r1bqkbnr/pppp1ppp/2n5/4p2Q/2B1P3/8/PPPP1PPP/RNB1K1NR b KQkq - 3 3";
        assert_eq!(told(scholar)[0], "White threatens mate with Qxf7#.");
        assert_eq!(
            told("4k3/8/2n5/1B6/8/8/8/4K3 b - - 0 1").last().cloned(),
            Some("The knight on c6 is pinned to its king by the bishop on b5.".to_owned())
        );
    }

    #[test]
    fn a_game_gets_a_comment_for_each_move() {
        let moves = ["e2e4", "e7e5", "g1f3"].map(str::to_owned);
        let comments = comments_for_line(START_FEN, &moves);
        assert_eq!(comments.len(), 3);
        assert!(comments[2].1.starts_with("Nf3 attacks"), "{comments:?}");
        let decoded = decode(START_FEN, &moves, after(&["b8c6".to_owned()])).expect("legal moves");
        assert!(
            decoded.text().contains("White threatens Nxe5"),
            "{decoded:?}"
        );
        assert!(decoded.next[0].text.starts_with("Nc6 protects"));
    }

    #[test]
    fn a_line_of_an_engine_becomes_a_story() {
        types::init();
        let line: Vec<String> = ["e2e4", "e7e5", "g1f3"].map(str::to_owned).to_vec();
        let story = story(&Board::new(), &line, 2);
        assert_eq!(story.len(), 2);
        assert!(story[1].text.starts_with("e5 "), "{}", story[1].text);
    }

    /// Whatever is played, something is said about it, and it names squares that exist.
    #[test]
    fn every_move_of_random_games_can_be_told() {
        types::init();
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        for _ in 0..40 {
            let (mut board, mut previous) = (Board::new(), None);
            for _ in 0..120 {
                let legal = board.generate_legal_moves();
                if board.is_game_over() || legal.is_empty() {
                    break;
                }
                seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                let played = legal[(seed >> 33) as usize % legal.len()];
                let step = Step::new(&board, played, previous);
                let told = step.sentence();
                assert!(told.text.len() > step.san().len() + 4, "{}", told.text);
                standing(&step.after);
                previous = Some((played, played.is_capture()));
                board = step.after;
            }
        }
    }

    #[test]
    fn variants_are_left_alone() {
        types::init();
        let start = Board::start(types::Variant::Antichess).to_fen();
        // So is a board that is still being set up.
        assert!(decode("8/8/8/8/8/8/8/K7 w - - 0 1", &[], after(&[])).is_none());
        assert!(Step::last_of(&start, &["e2e3".to_owned()]).is_none());
    }
}
