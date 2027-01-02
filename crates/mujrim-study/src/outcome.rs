//! What a move leads to in the end. The line an engine expects is played to the last position in
//! which nothing is hanging, and that position is compared with the one before the move: a mate
//! that cannot be stopped, material won or lost, pieces that got more or less room, a king that
//! lost its cover, a pawn that got free.

use types::bitboard::iter_bits;
use types::board::attack_tables::pawn_attacks;
use types::{Board, Color, Move, Piece, Square};

use crate::exchange::{PAWN, gains, in_danger, value};
use crate::explain::{
    Remark, Step, attacks_from, find, is_ending, is_passed, listed, may_castle, name, own_rank,
    side_name,
};

/// How far a line is believed. The last moves of an engine's line are often only filled in.
const DEEP: usize = 12;
/// How far it is followed when nothing has calmed down before.
const DEEPEST: usize = 16;
/// What is not about material is only said of the next moves.
const SOON: usize = 6;
/// So many squares more than the other side gained are worth a word.
const ROOM: i32 = 8;
/// So many of them have to be of one side.
const CLEAR: i32 = 6;
/// Less than a piece that changes hands later than soon is no goal: it may as well come back.
const BIG: i32 = 200;
/// How many moves of a line are written down.
const WRITTEN: usize = 9;

/// A mate that an engine has found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mate {
    pub winner: Color,
    /// How many moves the winner still needs.
    pub moves: u32,
}

/// What an engine expects.
#[derive(Clone, Copy, Debug, Default)]
pub struct Forecast<'a> {
    /// The moves for both sides, in UCI form.
    pub line: &'a [String],
    /// For White, in hundredths of a pawn.
    pub score: Option<i32>,
    pub mate: Option<Mate>,
}

/// A move, the line after it, and what came before.
pub struct Course<'a> {
    pub before: &'a Board,
    /// The position before the move of the other side that led here, if that took something.
    /// Taking back is no gain.
    pub earlier: Option<&'a Board>,
    pub played: Move,
    /// What follows the move.
    pub next: Forecast<'a>,
}

/// How many pieces of each kind one side has more and the other less, without the king.
type Pieces = [i32; 5];

const KINDS: [Piece; 5] = [
    Piece::Queen,
    Piece::Rook,
    Piece::Bishop,
    Piece::Knight,
    Piece::Pawn,
];

/// What a side won and what it gave for it.
#[derive(Debug, Default, PartialEq, Eq)]
struct Trade {
    won: Pieces,
    given: Pieces,
}

impl Trade {
    /// What `side` won and gave between two positions. What both lost is left out.
    fn between(from: &Board, to: &Board, side: Color) -> Self {
        let mut trade = Self::default();
        for (place, kind) in KINDS.into_iter().enumerate() {
            let lost =
                |side| from.piece_count(kind, side) as i32 - to.piece_count(kind, side) as i32;
            let more = lost(side.opponent()) - lost(side);
            trade.won[place] = more.max(0);
            trade.given[place] = (-more).max(0);
        }
        trade
    }

    fn worth(pieces: &Pieces) -> i32 {
        let each = pieces.iter().zip(KINDS);
        each.map(|(count, kind)| count * value(kind)).sum()
    }

    fn net(&self) -> i32 {
        Self::worth(&self.won) - Self::worth(&self.given)
    }

    fn is_even(&self) -> bool {
        self.won == self.given
    }
}

/// "a rook and two pawns"
fn pieces_text(pieces: &Pieces) -> String {
    let words: Vec<String> = pieces
        .iter()
        .zip(KINDS)
        .filter(|(count, _)| **count > 0)
        .map(|(count, kind)| match count {
            1 => format!("a {}", name(kind)),
            2 => format!("two {}s", name(kind)),
            3 => format!("three {}s", name(kind)),
            more => format!("{more} {}s", name(kind)),
        })
        .collect();
    listed(&words)
}

struct Found {
    weight: u8,
    remark: Remark,
}

fn found(weight: u8, text: impl Into<String>, squares: impl Into<Vec<Square>>) -> Found {
    Found {
        weight,
        remark: Remark {
            text: text.into(),
            squares: squares.into(),
        },
    }
}

/// The line as far as it is believed.
struct Played {
    steps: Vec<Step>,
    /// How many of the steps lead to a position in which nothing hangs.
    settled: usize,
}

impl Played {
    fn new(course: &Course<'_>) -> Self {
        let mut steps = vec![Step::new(course.before, course.played, None)];
        for uci in course.next.line.iter().take(DEEPEST - 1) {
            let board = &steps[steps.len() - 1].after;
            let Some(played) = find(board, uci) else {
                break;
            };
            steps.push(Step::new(&board.clone(), played, None));
        }
        let is_calm = |place: &usize| {
            let after = &steps[*place].after;
            let more = steps[place + 1..]
                .iter()
                .any(|step| step.played.is_capture());
            // Where the line goes on taking, nothing may hang on either side.
            !after.in_check() && gains(after).is_empty() && (!more || in_danger(after).is_empty())
        };
        let near = (0..steps.len().min(DEEP)).rev().find(is_calm);
        let settled = near.or_else(|| (DEEP..steps.len()).find(is_calm));
        let settled = settled.map_or(0, |last| last + 1);
        Self { steps, settled }
    }

    /// "Nc7+ Kd8 Nxa8", from one step up to another.
    fn text(&self, from: usize, to: usize) -> String {
        let shown = self.steps.get(from..to).unwrap_or_default();
        let mut words: Vec<String> = shown.iter().take(WRITTEN).map(Step::san).collect();
        if shown.len() > WRITTEN {
            words.push("…".to_owned());
        }
        words.join(" ")
    }
}

/// What a move leads to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The most important first. Empty when the line ends in the middle of an exchange, or when
    /// nothing worth a word comes of the move.
    pub remarks: Vec<Remark>,
    /// What the side that moved is ahead by at the end, in hundredths of a pawn. `None` when the
    /// line does not show it.
    pub net: Option<i32>,
}

/// Says at most `most` things about what a move leads to.
pub fn outcome(course: &Course<'_>, most: usize) -> Outcome {
    types::init();
    if course.before.game().is_some() {
        return Outcome::default();
    }
    let played = Played::new(course);
    if let Some(mate) = mate(course, &played) {
        return Outcome {
            remarks: vec![mate],
            net: None,
        };
    }
    let Some(last) = played
        .settled
        .checked_sub(1)
        .map(|last| &played.steps[last])
    else {
        return Outcome::default();
    };
    let view = View {
        side: course.before.side_to_move,
        start: course.before,
        end: &last.after,
        soon: &played.steps[played.settled.min(SOON) - 1].after,
        played: &played,
    };
    let mut all = Vec::new();
    let net = view.material(course, &mut all);
    view.room(&mut all);
    view.kings(&mut all);
    view.pawns(&mut all);
    view.journey(net, &mut all);
    if all.is_empty() && net == 0 && view.offers() {
        all.push(found(1, "Nothing is lost by it.", []));
    }
    all.sort_by_key(|one| std::cmp::Reverse(one.weight));
    Outcome {
        remarks: all.into_iter().take(most).map(|one| one.remark).collect(),
        net: Some(net),
    }
}

fn mate(course: &Course<'_>, played: &Played) -> Option<Remark> {
    let side = course.before.side_to_move;
    let last = &played.steps[played.steps.len() - 1];
    let mated = last.after.in_check() && last.after.clone().is_checkmate();
    let Mate { winner, moves } = course.next.mate?;
    let loser = winner.opponent();
    if moves == 0 || played.steps.len() == 1 && mated {
        // The move itself is mate, and its own sentence says so.
        return None;
    }
    let (winner_name, loser_name) = (side_name(winner), side_name(loser));
    let moves = match moves {
        1 => "on the next move".to_owned(),
        moves => format!("in {moves} moves"),
    };
    let way = played.text(1, played.steps.len());
    let way = if way.is_empty() {
        ".".to_owned()
    } else if mated {
        format!(": {way}.")
    } else {
        format!(": {} …", way.trim_end_matches(" …"))
    };
    let text = if winner == side {
        format!("The goal is mate. {loser_name} cannot stop it {moves}{way}")
    } else {
        format!("It runs into mate. {winner_name} mates {moves}, whatever {loser_name} plays{way}")
    };
    Some(Remark {
        text,
        squares: vec![last.after.king_square(loser)],
    })
}

/// A line seen by the side that made its first move.
struct View<'a> {
    side: Color,
    start: &'a Board,
    /// Where nothing hangs any more.
    end: &'a Board,
    /// The same, or a few moves after the first one if that is earlier.
    soon: &'a Board,
    played: &'a Played,
}

impl View<'_> {
    fn steps(&self) -> &[Step] {
        &self.played.steps[..self.played.settled]
    }

    /// Whether the move leaves something where it can be taken.
    fn offers(&self) -> bool {
        !gains(&self.steps()[0].after).is_empty()
    }

    /// Returns what the side is ahead by since before the move, in hundredths of a pawn.
    fn material(&self, course: &Course<'_>, all: &mut Vec<Found>) -> i32 {
        let since_move = Trade::between(self.start, self.end, self.side);
        let whole = course
            .earlier
            .map(|earlier| Trade::between(earlier, self.end, self.side));
        let net = since_move.net();
        let (trade, back) = match whole {
            Some(whole) if net > 0 && whole.net() > -PAWN => (whole, ""),
            Some(_) if net > 0 => (since_move, " back"),
            _ => (since_move, ""),
        };
        if trade.is_even() {
            return 0;
        }
        let net = trade.net();
        let takes = |step: &Step| step.played.is_capture() || step.played.is_promotion();
        let last = self.steps().iter().rposition(takes).unwrap_or(0);
        if last >= SOON && net.abs() < BIG {
            return net;
        }
        let squares: Vec<Square> = self.steps()[..=last]
            .iter()
            .filter(|step| takes(step) && (step.side() == self.side) == (net > 0))
            .map(|step| step.played.to)
            .collect();
        let way = if last == 0 {
            ".".to_owned()
        } else {
            let way = self.played.text(0, last + 1);
            let stop = if way.ends_with('…') { "" } else { "." };
            format!(": {way}{stop}")
        };
        let when = match last / 2 + 1 {
            1 => "It".to_owned(),
            moves => format!("In {moves} moves it"),
        };
        let (won, given) = (pieces_text(&trade.won), pieces_text(&trade.given));
        let fine = course.next.score.is_some_and(|score| {
            let own = if self.side == Color::White {
                score
            } else {
                -score
            };
            own >= -30
        });
        let (weight, text) = if net >= PAWN {
            let cost = if given.is_empty() {
                String::new()
            } else {
                format!(" for {given}")
            };
            (200, format!("{when} wins{back} {won}{cost}{way}"))
        } else if net <= -PAWN {
            let price = if won.is_empty() {
                String::new()
            } else {
                format!(" for {won}")
            };
            let verb = if fine { "gives" } else { "loses" };
            (200, format!("{when} {verb} {given}{price}{way}"))
        } else {
            (100, format!("{when} trades {given} for {won}{way}"))
        };
        all.push(found(weight, text, squares));
        net
    }

    /// How many squares the pieces of a side reach. Squares of its own pieces and those that a
    /// pawn guards do not count.
    fn reach(board: &Board, side: Color) -> i32 {
        let them = side.opponent();
        let guarded = board
            .piece_squares(Piece::Pawn, them)
            .into_iter()
            .fold(0, |all, pawn| {
                all | pawn_attacks(them.index(), pawn.index())
            });
        let free = !(board.color_occupancy(side) | guarded);
        let kinds = [Piece::Knight, Piece::Bishop, Piece::Rook, Piece::Queen];
        kinds
            .into_iter()
            .flat_map(|kind| {
                board
                    .piece_squares(kind, side)
                    .into_iter()
                    .map(move |square| (attacks_from(board, kind, square) & free).count_ones())
            })
            .sum::<u32>() as i32
    }

    /// Only while no piece has left the board, because its squares would be missing.
    fn room(&self, all: &mut Vec<Found>) {
        let pieces = |board: &Board| {
            let kinds = KINDS.into_iter().filter(|kind| *kind != Piece::Pawn);
            let both = kinds.flat_map(|kind| [Color::White, Color::Black].map(|side| (kind, side)));
            both.map(|(kind, side)| board.piece_count(kind, side))
                .collect::<Vec<_>>()
        };
        if pieces(self.start) != pieces(self.soon) {
            return;
        }
        let them = self.side.opponent();
        let change = |side| {
            let (from, to) = (Self::reach(self.start, side), Self::reach(self.soon, side));
            (from, to, to - from)
        };
        let (own, theirs) = (change(self.side), change(them));
        let ahead = own.2 - theirs.2;
        let (better, worse) = if ahead >= ROOM {
            ((self.side, own), (them, theirs))
        } else if ahead <= -ROOM {
            ((them, theirs), (self.side, own))
        } else {
            return;
        };
        let text = if better.1.2 >= CLEAR {
            let (side, (from, to, _)) = better;
            format!(
                "{}'s pieces become more active: they reach {to} squares instead of {from}.",
                side_name(side)
            )
        } else if worse.1.2 <= -CLEAR {
            let (side, (from, to, _)) = worse;
            format!(
                "{}'s pieces lose activity: they reach {to} squares instead of {from}.",
                side_name(side)
            )
        } else {
            return;
        };
        all.push(found(120, text, []));
    }

    /// Whether a king stands behind its pawns on one of the wings.
    fn sheltered(board: &Board, side: Color) -> bool {
        let king = board.king_square(side);
        own_rank(king, side) <= 1 && matches!(king.file(), 0..=2 | 6..=7)
    }

    /// Own pawns on the two ranks in front of a king, on its file and beside it.
    fn cover(board: &Board, side: Color) -> usize {
        let king = board.king_square(side);
        let before = |pawn: &Square| {
            let ahead = own_rank(*pawn, side).checked_sub(own_rank(king, side));
            pawn.file().abs_diff(king.file()) <= 1 && matches!(ahead, Some(1 | 2))
        };
        let pawns = board.piece_squares(Piece::Pawn, side);
        pawns.iter().filter(|pawn| before(pawn)).count()
    }

    fn kings(&self, all: &mut Vec<Found>) {
        if is_ending(self.soon) {
            return;
        }
        for side in [self.side.opponent(), self.side] {
            let castled = self
                .steps()
                .iter()
                .any(|step| step.side() == side && step.played.is_castling());
            if may_castle(self.start, side) && !may_castle(self.soon, side) && !castled {
                let text = format!("{} can no longer castle.", side_name(side));
                all.push(found(130, text, [self.soon.king_square(side)]));
                continue;
            }
            let (from, to) = (Self::cover(self.start, side), Self::cover(self.soon, side));
            let hunted = self.soon.piece_count(Piece::Queen, side.opponent()) > 0;
            let wing = Self::sheltered(self.start, side) && Self::sheltered(self.soon, side);
            if wing && hunted && from >= 2 && to < from {
                let left = match to {
                    0 => "no pawn stands before it any more".to_owned(),
                    1 if from == 2 => "one of its two pawns is gone".to_owned(),
                    1 => "only one pawn is left before it".to_owned(),
                    _ => "a pawn before it is gone".to_owned(),
                };
                let text = format!("{}'s king loses cover: {left}.", side_name(side));
                all.push(found(125, text, [self.soon.king_square(side)]));
            }
        }
    }

    fn pawns(&self, all: &mut Vec<Found>) {
        for side in [self.side, self.side.opponent()] {
            let passed = |board: &Board| {
                let pawns = iter_bits(board.piece_bb(Piece::Pawn, side)).map(Square::from_index);
                pawns
                    .filter(|pawn| is_passed(board, *pawn, side))
                    .collect::<Vec<_>>()
            };
            let (before, after) = (passed(self.start), passed(self.soon));
            if after.len() <= before.len() {
                continue;
            }
            let files: Vec<u8> = before.iter().map(|pawn| pawn.file()).collect();
            let is_new =
                |pawn: &&Square| !files.contains(&pawn.file()) && own_rank(**pawn, side) >= 3;
            if let Some(new) = after.iter().find(is_new) {
                let text = format!("{} gets a passed pawn on {new}.", side_name(side));
                all.push(found(115, text, [*new]));
            }
        }
    }

    /// Where a knight that moved is heading.
    fn journey(&self, net: i32, all: &mut Vec<Found>) {
        let first = &self.steps()[0];
        let piece = first.piece();
        if net != 0 || piece != Piece::Knight {
            return;
        }
        let mut stops = vec![first.played.to];
        for step in &self.steps()[1..] {
            let here = stops[stops.len() - 1];
            if step.played.to == here {
                return;
            }
            if step.played.from == here {
                if step.played.is_capture() {
                    return;
                }
                stops.push(step.played.to);
            }
        }
        if let [_, between @ .., goal] = stops.as_slice()
            && *goal != first.played.from
        {
            let way: Vec<String> = between.iter().map(Square::to_string).collect();
            let way = if way.is_empty() {
                String::new()
            } else {
                format!(" by way of {}", listed(&way))
            };
            let text = format!("The {} is heading for {goal}{way}.", name(piece));
            all.push(found(110, text, [*goal]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(fen: &str, moves: &str, score: Option<i32>, mate: Option<Mate>) -> Vec<String> {
        types::init();
        let board = Board::from_fen(fen).expect("a position");
        let mut words = moves.split(' ');
        let played = find(&board, words.next().expect("a move")).expect("a legal move");
        let line: Vec<String> = words.map(str::to_owned).collect();
        let next = Forecast {
            line: &line,
            score,
            mate,
        };
        let course = Course {
            before: &board,
            earlier: None,
            played,
            next,
        };
        let told = outcome(&course, 3).remarks;
        told.into_iter().map(|remark| remark.text).collect()
    }

    #[test]
    fn a_fork_is_followed_to_the_rook_it_wins() {
        let fen = "r3k3/pp4pp/8/3N4/8/8/PP4PP/4K3 w q - 0 1";
        let told = told(fen, "d5c7 e8d7 c7a8 d7c8 a2a3 c8b8", Some(500), None);
        assert_eq!(told[0], "In 2 moves it wins a rook: Nc7+ Kd7 Nxa8.");
    }

    #[test]
    fn a_line_that_stops_in_an_exchange_says_nothing() {
        let fen = "4k3/8/2p5/3p4/4P3/8/8/4K3 w - - 0 1";
        assert_eq!(told(fen, "e4d5", None, None), Vec::<String>::new());
        let whole = told(fen, "e4d5 c6d5 e1d2 e8d7", None, None);
        assert!(whole.iter().all(|text| !text.contains("wins")), "{whole:?}");
    }

    #[test]
    fn mates_are_told_from_both_sides() {
        let fen = "6k1/5ppp/8/8/8/8/5PPP/R3R1K1 w - - 0 1";
        let white = Mate {
            winner: Color::White,
            moves: 1,
        };
        assert_eq!(
            told(fen, "g1f1 h7h6 a1a8 g8h7", None, Some(white)),
            ["The goal is mate. Black cannot stop it on the next move: h6 Ra8+ Kh7 …"]
        );
        let black = Mate {
            winner: Color::Black,
            moves: 2,
        };
        let text = told(
            "4k3/8/8/8/8/8/qr6/4K3 w - - 0 1",
            "e1f1 b2b1",
            None,
            Some(black),
        );
        assert_eq!(
            text,
            ["It runs into mate. Black mates in 2 moves, whatever White plays: Rb1#."]
        );
    }

    #[test]
    fn taking_back_is_no_gain() {
        types::init();
        let earlier = Board::from_fen("4k3/8/2p5/3p4/4P3/8/8/4K3 w - - 0 1").expect("a position");
        let mut before = earlier.clone();
        before.make_move(find(&before, "e4d5").expect("a move"));
        let played = find(&before, "c6d5").expect("a move");
        let line = ["e1d2", "e8d7", "d2d3"].map(str::to_owned);
        let mut course = Course {
            before: &before,
            earlier: Some(&earlier),
            played,
            next: Forecast {
                line: &line,
                ..Forecast::default()
            },
        };
        let text = |course: &Course<'_>| {
            outcome(course, 3)
                .remarks
                .first()
                .map_or(String::new(), |one| one.text.clone())
        };
        assert!(!text(&course).contains("wins"), "{}", text(&course));
        course.earlier = None;
        assert!(text(&course).starts_with("It wins a pawn"));
    }

    #[test]
    fn a_gift_that_works_is_not_called_a_loss() {
        let fen = "r1bqkb1r/pppp1ppp/2n2n2/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4";
        let line = "d2d3 f6e4 d3e4 f8e7 e1g1 e8g8";
        assert!(told(fen, line, Some(300), None)[0].contains("wins a knight for a pawn"));
        let gambit = "4k3/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/4K3 w - - 0 1";
        let line = "f2f4 e5f4 e1f2 e8e7";
        assert!(told(gambit, line, Some(0), None)[0].contains("gives a pawn"));
        assert!(told(gambit, line, Some(-90), None)[0].contains("loses a pawn"));
    }

    #[test]
    fn a_piece_on_its_way_is_named_with_its_goal() {
        let fen = "r1bq1rk1/ppp1bppp/2np1n2/4p3/4P3/2PP1N2/PPB2PPP/RNBQ1RK1 w - - 0 9";
        let told = told(
            fen,
            "b1d2 a7a6 f1e1 b7b6 d2f1 a6a5 f1g3 h7h6",
            Some(20),
            None,
        );
        assert!(
            told.contains(&"The knight is heading for g3 by way of f1.".to_owned()),
            "{told:?}"
        );
    }

    /// Whatever the line is, every sentence ends and every square exists.
    #[test]
    fn random_lines_can_be_told() {
        types::init();
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for _ in 0..60 {
            let mut board = Board::new();
            let mut line: Vec<String> = Vec::new();
            for _ in 0..90 {
                let legal = board.generate_legal_moves();
                if board.is_game_over() || legal.is_empty() {
                    break;
                }
                seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                let played = legal[(seed >> 33) as usize % legal.len()];
                line.push(played.to_uci());
                board.make_move(played);
            }
            let mut board = Board::new();
            for (ply, uci) in line.iter().enumerate() {
                let played = find(&board, uci).expect("a legal move");
                let next = Forecast {
                    line: &line[ply + 1..],
                    ..Forecast::default()
                };
                let course = Course {
                    before: &board,
                    earlier: None,
                    played,
                    next,
                };
                for remark in outcome(&course, 9).remarks {
                    let text = remark.text;
                    assert!(text.ends_with(['.', '…']) && !text.contains("…."), "{text}");
                }
                board.make_move(played);
            }
        }
    }
}
