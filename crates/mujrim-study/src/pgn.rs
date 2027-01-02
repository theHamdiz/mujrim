//! PGN parsing and legal SAN-to-UCI conversion.

use std::collections::BTreeMap;

use types::chess_move::MoveFlag;
use types::{Board, Move, Piece, Square, Variant};

use crate::annotation::MoveAnnotation;
use crate::database::GameMetadata;
use crate::opening::START_FEN;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedGame {
    pub metadata: GameMetadata,
    pub initial_fen: String,
    pub moves: Vec<String>,
    /// The signs behind the moves, as in "Nf3!", one for each move.
    pub signs: Vec<Option<MoveAnnotation>>,
    pub result: String,
    pub source: String,
}

/// How much of a file could not be read, and why the first of it could not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refused {
    pub count: usize,
    pub why: String,
}

impl Refused {
    pub fn add(&mut self, why: String) {
        self.and(Self { count: 1, why });
    }

    pub fn and(&mut self, other: Self) {
        if self.count == 0 {
            self.why = other.why;
        }
        self.count += other.count;
    }

    /// A sentence that follows another one, or nothing when all of it was read.
    pub fn told(&self, one: &str, many: &str) -> String {
        match self.count {
            0 => String::new(),
            1 => format!(" 1 {one} could not be read: {}.", self.why),
            count => format!(
                " {count} {many} could not be read, the first because of this: {}.",
                self.why
            ),
        }
    }
}

/// The games of a text, all of which have to be right.
pub fn parse_games(input: &str) -> Result<Vec<ParsedGame>, String> {
    let (games, refused) = read_games(input)?;
    if refused.count > 0 {
        return Err(refused.why);
    }
    Ok(games)
}

/// The games of a text that are right, and what is wrong with the others. A text without a good
/// game is an error.
pub fn read_games(input: &str) -> Result<(Vec<ParsedGame>, Refused), String> {
    types::init();
    let (mut games, mut refused) = (Vec::new(), Refused::default());
    for (index, block) in split_games(input).into_iter().enumerate() {
        match parse_game(block) {
            Ok(game) => games.push(game),
            Err(error) => refused.add(format!("game {}: {error}", index + 1)),
        }
    }
    match (games.is_empty(), refused.count) {
        (true, 0) => Err("PGN input does not contain a game".to_owned()),
        (true, _) => Err(refused.why),
        _ => Ok((games, refused)),
    }
}

/// The text of each game. A new one begins with the tags behind the moves of another.
pub(crate) fn split_games(input: &str) -> Vec<&str> {
    let input = input.trim_start_matches('\u{feff}');
    let mut games = Vec::new();
    let (mut start, mut at) = (0, 0);
    let mut in_moves = false;
    while at < input.len() {
        let line_end = input[at..]
            .find('\n')
            .map_or(input.len(), |end| at + end + 1);
        let line = input[at..line_end].trim();
        if line.starts_with('[') {
            if in_moves {
                games.push(input[start..at].trim());
                (start, in_moves) = (at, false);
            }
            at = line_end;
        } else if line.is_empty() {
            at = line_end;
        } else {
            in_moves = true;
            at += moves_to_line_end(&input[at..]);
        }
    }
    let last = input[start..].trim();
    games.extend((!last.is_empty()).then_some(last));
    games
}

/// The length of a line of moves, with the lines on which a comment in it goes on.
fn moves_to_line_end(text: &str) -> usize {
    let mut at = 0;
    while let Some(next) = text[at..].find(['{', ';', '\n']) {
        let rest = &text[at + next + 1..];
        at += next + 1;
        match text.as_bytes()[at - 1] {
            b'\n' => return at,
            b';' => return rest.find('\n').map_or(text.len(), |end| at + end + 1),
            _ => match comment_end(rest) {
                Some(end) => at += end + 1,
                // It has no end. The next game is saved all the same.
                None => return rest.find(NEXT_GAME).map_or(text.len(), |end| at + end + 1),
            },
        }
    }
    text.len()
}

/// No comment goes on over this.
const NEXT_GAME: &str = "\n[Event \"";

/// Where the comment ends of which `text` is what follows its `{`. Comments do not nest. Earlier
/// versions of Mujrim wrote `\}` for a brace inside of one, which no other program does.
pub(crate) fn comment_end(text: &str) -> Option<usize> {
    let mut end = text.find('}')?;
    while text[..end].ends_with('\\') {
        let rest = &text[end + 1..];
        match rest.find(['{', '}']) {
            Some(next) if rest[next..].starts_with('}') && !rest[..next].contains(NEXT_GAME) => {
                end += next + 1;
            }
            _ => break,
        }
    }
    (!text[..end].contains(NEXT_GAME)).then_some(end)
}

/// The text of a comment as it was before an earlier version wrote it.
pub(crate) fn comment_text(text: &str) -> String {
    text.trim().replace("\\}", "}")
}

/// A text as it can stand in a comment, where nothing stands for a brace.
pub(crate) fn as_comment(text: &str) -> String {
    text.replace('}', ")")
}

/// The lines with the tags of a game, and its moves.
pub(crate) fn tags_and_moves(source: &str) -> (impl Iterator<Item = &str>, &str) {
    let is_tag = |line: &&str| line.trim().is_empty() || line.trim().starts_with('[');
    let tags = source.split_inclusive('\n').take_while(is_tag);
    let (tags, moves) = source.split_at(tags.map(str::len).sum());
    let tags = tags.lines().map(str::trim);
    (tags.filter(|line| !line.is_empty()), moves)
}

fn parse_game(source: &str) -> Result<ParsedGame, String> {
    let (lines, movetext) = tags_and_moves(source);
    let tags = lines
        .map(parse_tag)
        .collect::<Result<BTreeMap<_, _>, _>>()?;

    let value = |name| tags.get(name).map(String::as_str);
    let initial_fen = tagged_start(value("Variant"), value("FEN"))?;
    let mut board = Board::from_fen(&initial_fen)?;
    let cleaned = strip_comments_and_variations(movetext)?;
    let mut moves = Vec::new();
    let mut signs: Vec<Option<MoveAnnotation>> = Vec::new();
    let mut named = crate::names::of(&board);
    let mut result = tags
        .get("Result")
        .cloned()
        .unwrap_or_else(|| "*".to_owned());

    for raw in cleaned.split_whitespace() {
        let token = strip_move_number(raw);
        if let Some(number) = token.strip_prefix('$') {
            let sign = number.parse().ok().and_then(MoveAnnotation::from_nag);
            if let (Some(last), Some(_)) = (signs.last_mut(), sign) {
                *last = sign;
            }
            continue;
        }
        if token.is_empty() || token.eq_ignore_ascii_case("e.p.") {
            continue;
        }
        if is_result(token) {
            result = token.to_owned();
            continue;
        }
        let mv = resolve_notation(&mut board, token).ok_or_else(|| {
            format!(
                "cannot resolve move '{token}' after {} plies in {}",
                moves.len(),
                board.to_fen()
            )
        })?;
        moves.push(mv.to_uci());
        signs.push(MoveAnnotation::from_sign(
            &token[token.trim_end_matches(['!', '?']).len()..],
        ));
        board.make_move(mv);
        if moves.len() <= crate::names::DEEPEST {
            named = crate::names::of(&board).or(named);
        }
    }
    if moves.is_empty() {
        return Err("PGN contains no legal moves".to_owned());
    }

    Ok(ParsedGame {
        metadata: GameMetadata {
            event: tag(&tags, "Event"),
            site: tag(&tags, "Site"),
            date: tag(&tags, "Date"),
            round: tag(&tags, "Round"),
            white: tag(&tags, "White"),
            black: tag(&tags, "Black"),
            result: result.clone(),
            white_elo: parse_rating(tags.get("WhiteElo")),
            black_elo: parse_rating(tags.get("BlackElo")),
            eco: match (tag(&tags, "ECO"), named) {
                (code, Some(named)) if matches!(code.as_str(), "" | "?") => named.eco.to_owned(),
                (code, _) => code,
            },
            opening: named.map_or_else(|| tag(&tags, "Opening"), |named| named.name.to_owned()),
        },
        initial_fen,
        moves,
        signs,
        result,
        source: format!("{}\n", source.trim().replace("\r\n", "\n")),
    })
}

/// Where a game begins, after the tags `Variant` and `FEN`. The name of a variant comes first in
/// the FEN.
pub(crate) fn tagged_start(variant: Option<&str>, fen: Option<&str>) -> Result<String, String> {
    let variant = variant.map_or(Ok(Variant::Standard), str::parse)?;
    Ok(match (variant, fen) {
        (Variant::Standard, None) => START_FEN.to_owned(),
        (_, None) => Board::start(variant).to_fen(),
        (_, Some(fen)) => types::name_fen(variant, types::split_fen(fen).1),
    })
}

pub(crate) fn parse_tag(line: &str) -> Result<(String, String), String> {
    let body = line
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .ok_or_else(|| format!("invalid PGN tag '{line}'"))?;
    let separator = body
        .find(char::is_whitespace)
        .ok_or_else(|| format!("invalid PGN tag '{line}'"))?;
    let name = body[..separator].trim();
    let value = body[separator..].trim();
    let value = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .filter(|_| !name.is_empty())
        .ok_or_else(|| format!("invalid PGN tag '{line}'"))?;
    let mut decoded = String::with_capacity(value.len());
    let mut escaped = false;
    for character in value.chars() {
        if escaped {
            decoded.push(character);
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else {
            decoded.push(character);
        }
    }
    if escaped {
        return Err(format!("truncated escape in PGN tag '{line}'"));
    }
    Ok((name.to_owned(), decoded))
}

fn strip_comments_and_variations(input: &str) -> Result<String, String> {
    let mut output = String::with_capacity(input.len());
    let mut variations = 0usize;
    let mut rest = input;
    while let Some(at) = rest.find(['{', '}', '(', ')', ';']) {
        if variations == 0 {
            output.push_str(&rest[..at]);
            output.push(' ');
        }
        let sign = rest.as_bytes()[at];
        rest = &rest[at + 1..];
        match sign {
            b'{' => {
                let end = comment_end(rest).ok_or("unterminated PGN comment")?;
                rest = &rest[end + 1..];
            }
            b';' => rest = rest.find('\n').map_or("", |end| &rest[end..]),
            b'(' => variations += 1,
            b')' => {
                variations = variations
                    .checked_sub(1)
                    .ok_or("unmatched PGN variation terminator")?;
            }
            _ if variations > 0 => {}
            _ => return Err("unmatched PGN comment terminator".to_owned()),
        }
    }
    if variations != 0 {
        return Err("unterminated PGN variation".to_owned());
    }
    output.push_str(rest);
    Ok(output)
}

/// Takes the "12." or "12…" off that stands before a move.
pub(crate) fn strip_move_number(token: &str) -> &str {
    let dot = |character| matches!(character, '.' | '…');
    let Some((at, last)) = token.char_indices().rfind(|(_, character)| dot(*character)) else {
        return token;
    };
    let (number, rest) = token.split_at(at + last.len_utf8());
    let is_number = |character: char| character.is_ascii_digit() || dot(character);
    if number.chars().all(is_number) {
        rest
    } else {
        token
    }
}

/// The letter that stands for a piece which a book prints as a picture.
fn plain_piece(character: char) -> Option<char> {
    Some(match character {
        '♔' | '♚' => 'K',
        '♕' | '♛' => 'Q',
        '♖' | '♜' => 'R',
        '♗' | '♝' => 'B',
        '♘' | '♞' => 'N',
        _ => return None,
    })
}

fn resolve_notation(board: &mut Board, notation: &str) -> Option<Move> {
    let plain;
    let notation = if notation.is_ascii() {
        notation
    } else {
        // A pawn that is printed has no letter in a move.
        let letters = notation
            .chars()
            .filter(|character| !matches!(character, '♙' | '♟' | '\u{fe0e}' | '\u{fe0f}'));
        plain = letters
            .map(|character| plain_piece(character).unwrap_or(character))
            .collect::<String>();
        &plain
    };
    if !notation.is_ascii() {
        return None;
    }
    let legal = board.generate_legal_moves();
    // GUI / engine exports may append check (`+`) or mate (`#`) to UCI tokens.
    let uci_token = notation
        .trim()
        .trim_end_matches(['!', '?', '+', '#'])
        .to_ascii_lowercase();
    // A pawn that is dropped may go without its letter.
    let uci_token = match uci_token.strip_prefix('@') {
        Some(_) => format!("p{uci_token}"),
        None => uci_token,
    };
    if let Some(parsed) = Move::from_uci(&uci_token)
        && let Some(mv) = legal.iter().find(|mv| {
            mv.from == parsed.from && mv.to == parsed.to && mv.promotion == parsed.promotion
        })
    {
        return Some(*mv);
    }

    let mut san = notation
        .trim_end_matches(['!', '?', '+', '#'])
        .replace('0', "O");
    while san.ends_with(['!', '?', '+', '#']) {
        san.pop();
    }
    if san == "O-O" || san == "O-O-O" {
        let king_side = san == "O-O";
        return legal
            .iter()
            .find(|mv| {
                mv.is_castling()
                    && matches!(
                        (king_side, mv.flag),
                        (true, MoveFlag::KingCastle) | (false, MoveFlag::QueenCastle)
                    )
            })
            .copied();
    }

    let promotion = san
        .find('=')
        .and_then(|index| san[index + 1..].chars().next())
        .and_then(Piece::from_char);
    if let Some(index) = san.find('=') {
        san.truncate(index);
    }
    if san.len() < 2 {
        return None;
    }
    let destination = san[san.len() - 2..].parse::<Square>().ok()?;
    let prefix = &san[..san.len() - 2];
    let (piece, disambiguation) = match prefix.chars().next() {
        Some('N') => (Piece::Knight, &prefix[1..]),
        Some('B') => (Piece::Bishop, &prefix[1..]),
        Some('R') => (Piece::Rook, &prefix[1..]),
        Some('Q') => (Piece::Queen, &prefix[1..]),
        Some('K') => (Piece::King, &prefix[1..]),
        _ => (Piece::Pawn, prefix),
    };
    let disambiguation = disambiguation.replace('x', "");
    let mut candidates = legal.iter().filter(|mv| {
        mv.to == destination
            && mv.promotion == promotion
            && board
                .piece_on(mv.from)
                .is_some_and(|(moving, _)| moving == piece)
            && disambiguation.chars().all(|character| {
                if character.is_ascii_alphabetic() {
                    mv.from.file() == character.to_ascii_lowercase() as u8 - b'a'
                } else if character.is_ascii_digit() {
                    mv.from.rank() == character as u8 - b'1'
                } else {
                    false
                }
            })
    });
    let candidate = candidates.next().copied()?;
    candidates.next().is_none().then_some(candidate)
}

fn tag(tags: &BTreeMap<String, String>, name: &str) -> String {
    tags.get(name).cloned().unwrap_or_default()
}

/// The value of a tag in the text of one game.
pub fn source_tag<'a>(source: &'a str, name: &str) -> Option<&'a str> {
    source
        .lines()
        .take_while(|line| line.trim().is_empty() || line.starts_with('['))
        .find_map(|line| {
            let rest = line.strip_prefix('[')?.strip_prefix(name)?;
            rest.trim().strip_prefix('"')?.strip_suffix("\"]")
        })
}

/// The scores that Lichess writes behind the moves, for White in centipawns.
pub fn source_scores(source: &str) -> Vec<i32> {
    const MATE: i32 = 10_000;
    source
        .split("[%eval ")
        .skip(1)
        .map_while(|rest| {
            let value = rest.split([']', ',']).next()?.trim();
            match value.strip_prefix('#') {
                Some(mate) if mate.starts_with('-') => Some(-MATE),
                Some(_) => Some(MATE),
                None => value
                    .parse::<f64>()
                    .ok()
                    .map(|pawns| (pawns * 100.0) as i32),
            }
        })
        .collect()
}

fn parse_rating(value: Option<&String>) -> Option<u32> {
    value.and_then(|rating| rating.parse().ok())
}

fn is_result(token: &str) -> bool {
    matches!(token, "1-0" | "0-1" | "1/2-1/2" | "*")
}

pub fn resolve_uci(board: &Board, uci: &str) -> Option<Move> {
    let mut board = board.clone();
    resolve_notation(&mut board, uci)
}

/// The move in standard notation, as in "Nbd7", "exd8=Q+" or "O-O#". An illegal one comes back as
/// it is.
pub fn uci_to_san(board: &Board, uci: &str) -> String {
    let Some(mv) = resolve_uci(board, uci) else {
        return uci.to_owned();
    };
    let mut san = san_without_check(board, mv);
    let mut after = board.clone();
    after.make_move(mv);
    let check = after.is_in_check(after.side_to_move);
    // A variant can be won without a check.
    let won = match after.game() {
        Some(_) => after.verdict().is_some_and(|end| end.winner.is_some()),
        None => check && after.generate_legal_moves().is_empty(),
    };
    if won {
        san.push('#');
    } else if check {
        san.push('+');
    }
    san
}

fn san_without_check(board: &Board, mv: Move) -> String {
    match mv.flag {
        MoveFlag::KingCastle => return "O-O".to_owned(),
        MoveFlag::QueenCastle => return "O-O-O".to_owned(),
        MoveFlag::Drop => return mv.to_uci(),
        _ => {}
    }
    let Some((piece, _)) = board.piece_on(mv.from) else {
        return mv.to_uci();
    };
    let dest = mv.to;
    let capture = if mv.is_capture() || board.piece_on(mv.to).is_some() {
        "x"
    } else {
        ""
    };
    if piece == Piece::Pawn {
        let from = if capture.is_empty() {
            String::new()
        } else {
            mv.from.file_char().to_string()
        };
        let promotion = mv
            .promotion
            .map(|piece| format!("={}", piece.to_char().to_ascii_uppercase()))
            .unwrap_or_default();
        return format!("{from}{capture}{dest}{promotion}");
    }
    let letter = piece.to_char().to_ascii_uppercase();
    format!("{letter}{}{capture}{dest}", origin_hint(board, mv, piece))
}

/// The file, the rank or both of the square a piece comes from, if another one like it can go to
/// the same place.
fn origin_hint(board: &Board, mv: Move, piece: Piece) -> String {
    let twins: Vec<Square> = board
        .clone()
        .generate_legal_moves()
        .iter()
        .filter(|other| {
            other.to == mv.to
                && other.from != mv.from
                && board
                    .piece_on(other.from)
                    .is_some_and(|(other, _)| other == piece)
        })
        .map(|other| other.from)
        .collect();
    let square = mv.from.to_string();
    if twins.is_empty() {
        String::new()
    } else if twins.iter().all(|twin| twin.file() != mv.from.file()) {
        square[..1].to_owned()
    } else if twins.iter().all(|twin| twin.rank() != mv.from.rank()) {
        square[1..].to_owned()
    } else {
        square
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn san_names_the_right_piece_and_the_check() {
        types::init();
        let san =
            |fen: &str, uci: &str| uci_to_san(&Board::from_fen(fen).expect("a position"), uci);
        let knights = "4k3/8/8/8/8/2N5/8/4K1N1 w - - 0 1";
        assert_eq!(san(knights, "c3e2"), "Nce2");
        assert_eq!(san(knights, "g1f3"), "Nf3");
        let rooks = "R7/4k3/8/8/R7/8/8/4K3 w - - 0 1";
        assert_eq!(san(rooks, "a4a6"), "R4a6");
        let queens = "4k3/8/8/8/Q6Q/8/8/Q3K3 w - - 0 1";
        assert_eq!(san(queens, "a4d4"), "Qa4d4");
        assert_eq!(san("4k3/P7/8/8/8/8/8/4K3 w - - 0 1", "a7a8q"), "a8=Q+");
        assert_eq!(
            san(
                "rnbqkbnr/pppp1ppp/4p3/8/6P1/5P2/PPPPP2P/RNBQKBNR b KQkq - 0 2",
                "d8h4"
            ),
            "Qh4#"
        );
        assert_eq!(san(START_FEN, "e2e5"), "e2e5");
    }

    #[test]
    fn parses_san_comments_variations_castling_and_metadata() {
        let input = r#"[Event "Training"]
[White "Alpha"]
[Black "Beta"]
[WhiteElo "2100"]
[BlackElo "2050"]
[ECO "C60"]
[Result "1-0"]

1. e4 {main} e5 2. Nf3 (2. Bc4) Nc6 3. Bb5 a6 4. Ba4 Nf6 5. O-O Be7 1-0"#;
        let games = parse_games(input).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].metadata.white, "Alpha");
        assert_eq!(games[0].metadata.white_elo, Some(2100));
        assert_eq!(games[0].moves[0], "e2e4");
        assert_eq!(games[0].moves[8], "e1g1");
        assert_eq!(games[0].result, "1-0");
    }

    fn read(movetext: &str) -> Vec<String> {
        let games = parse_games(&format!("[Event \"X\"]\n\n{movetext}\n")).expect(movetext);
        assert_eq!(games.len(), 1, "{movetext}");
        games.into_iter().next().unwrap().moves
    }

    #[test]
    fn comments_may_hold_anything_but_their_end() {
        let wrapped = "1. e4 { [%eval 0.2]\n[%clk 0:10:00] } e5 { ; (\n\n[Site \"a\"] } 2. Nf3 *";
        assert_eq!(read(wrapped), ["e2e4", "e7e5", "g1f3"]);
        assert_eq!(read("1. e4 { :-{ } e5 *"), ["e2e4", "e7e5"]);
        assert_eq!(read("1. e4 (1. d4 {a) better}) e5 *"), ["e2e4", "e7e5"]);
        assert_eq!(read("1. e4 (1. d4 ; a) { better\n) e5 *"), ["e2e4", "e7e5"]);
        assert_eq!(read("1. e4 ; not { a comment\ne5 *"), ["e2e4", "e7e5"]);
        assert_eq!(
            read("1. e4{best}e5(1... c5)2. Nf3 *"),
            ["e2e4", "e7e5", "g1f3"]
        );
    }

    #[test]
    fn braces_of_earlier_exports_are_read() {
        assert_eq!(read("1. e4 { a \\} b } e5 { :-\\} } *"), ["e2e4", "e7e5"]);
        assert_eq!(read("1. e4 {:-\\}} e5 *"), ["e2e4", "e7e5"]);
        // A comment that ends with a backslash, as other programs write it.
        assert_eq!(read("1. e4 { C:\\} e5 { good } *"), ["e2e4", "e7e5"]);
    }

    #[test]
    fn the_good_games_of_a_file_are_taken() {
        let game = |moves: &str| format!("[Event \"X\"]\n[White \"A\"]\n\n{moves}\n\n");
        let text = [
            game("1. e4 e5 1-0"),
            game("1. e4 Ke5 1-0"),
            game("1. d4 { it never ends 1-0"),
            game("1. c4 { fine } 1-0"),
            game("1-0"),
        ];
        let (games, refused) = read_games(&format!("\u{feff}{}", text.concat())).expect("games");
        assert_eq!(games.len(), 2);
        assert_eq!(games[1].moves, ["c2c4"]);
        assert_eq!(refused.count, 3);
        assert!(refused.why.starts_with("game 2: cannot resolve move 'Ke5'"));
        let told = refused.told("game", "games");
        assert!(told.starts_with(" 3 games could not be read"), "{told}");
        assert!(parse_games(&text.concat()).is_err());
        assert!(read_games(&text[1]).is_err(), "there is no good one");
    }

    #[test]
    fn the_source_of_a_game_has_plain_line_ends() {
        let text = "[Event \"X\"]\r\n\r\n1. e4 {a\r\nb} e5 1-0\r\n";
        let games = parse_games(text).unwrap();
        assert_eq!(games[0].source, text.replace('\r', ""));
    }

    #[test]
    fn parses_multiple_games_and_uci_exports() {
        let input =
            "[Event \"One\"]\n\n1. e2e4 e7e5 1-0\n\n[Event \"Two\"]\n\n1. d2d4 d7d5 1/2-1/2\n";
        let games = parse_games(input).unwrap();
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].moves, ["e2e4", "e7e5"]);
        assert_eq!(games[1].moves, ["d2d4", "d7d5"]);
    }

    #[test]
    fn resolves_disambiguation_and_promotion() {
        let input =
            "[SetUp \"1\"]\n[FEN \"4k3/P7/8/8/8/8/3N3N/4K3 w - - 0 1\"]\n\n1. Ndf3 Kf7 2. a8=Q *";
        let games = parse_games(input).unwrap();
        assert_eq!(games[0].moves, ["d2f3", "e8f7", "a7a8q"]);
    }

    #[test]
    fn resolves_over_disambiguated_nge2() {
        let input =
            "[Event \"Vienna\"]\n\n1. e4 e5 2. Nc3 Nc6 3. Bc4 Bc5 4. Qg4 g6 5. Qf3 Nf6 6. Nge2 *";
        let games = parse_games(input).unwrap();
        assert_eq!(games[0].moves.last().map(String::as_str), Some("g1e2"));
    }

    #[test]
    fn a_game_of_a_variant_keeps_its_rules() {
        let input = "[Variant \"Crazyhouse\"]\n\n1. e4 d5 2. exd5 Qxd5 3. Nc3 Qa5 4. @e4 P@d3 *";
        let games = parse_games(input).expect("a game with drops");
        let game = &games[0];
        assert!(game.initial_fen.starts_with("crazyhouse rnbqkbnr/"));
        assert_eq!(game.moves[6..], ["P@e4", "P@d3"]);
        assert!(game.metadata.opening.is_empty());

        // Taking next to the king blows it up, which wins without a check.
        let atomic = "[Variant \"Atomic\"]\n\n1. Nf3 a6 2. Ng5 a5 3. Nxf7# 1-0";
        let game = &parse_games(atomic).expect("a game that explodes")[0];
        let mut board = Board::from_fen(&game.initial_fen).expect("the start");
        for uci in &game.moves[..4] {
            let mv = resolve_uci(&board, uci).expect("a move");
            board.make_move(mv);
        }
        assert_eq!(uci_to_san(&board, "g5f7"), "Nxf7#");

        let fen = "1r2k1r1/6p1/8/8/8/8/8/1R2K1R1 w KQkq - 0 1";
        let shuffled = format!("[Variant \"Chess960\"]\n[FEN \"{fen}\"]\n\n1. O-O *");
        assert_eq!(parse_games(&shuffled).expect("a game")[0].moves, ["e1g1"]);

        let unknown = parse_games("[Variant \"Bughouse\"]\n\n1. e4 *");
        assert!(unknown.expect_err("not played here").contains("Bughouse"));
    }

    #[test]
    fn rejects_ambiguous_or_illegal_moves() {
        let input = "[Event \"Broken\"]\n\n1. e5 *";
        assert!(parse_games(input).unwrap_err().contains("cannot resolve"));
    }

    #[test]
    fn parses_uci_with_check_and_mate_suffixes() {
        // Suffixes may be present even when the move is not actually check/mate.
        let input = "[Event \"Suffix\"]\n\n1. e2e4+ e7e5# 1-0\n";
        let games = parse_games(input).unwrap();
        assert_eq!(games[0].moves, ["e2e4", "e7e5"]);
    }

    #[test]
    fn parses_long_uci_game_with_late_check_suffix() {
        // Mirrors a real GUI export that previously failed around ply 76.
        let input = r#"[Event "Mujrim Game"]
[Site "Local"]
[White "UCI: mujrim.exe"]
[Black "UCI: reckless.exe"]
[Result "1/2-1/2"]

1. d2d4 g8f6 2. g1f3 d7d5 3. c2c4 e7e6 4. b1c3 c7c6 5. c1g5 f8e7 6. e2e3 b8d7 7. c4d5 e6d5 8. d1c2 e8g8 9. f1d3 f8e8 10. e1g1 d7f8 11. h2h3 g7g6 12. a1b1 f8e6 13. g5h6 e6g7 14. b2b4 a7a6 15. g2g4 e7d6 16. c3e2 f6g4 17. h6g7 g4e3 18. f2e3 g8g7 19. e2f4 e8e3 20. f4g2 e3d3 21. c2d3 c8f5 22. d3e3 f5b1 23. f1b1 d8f8 24. g2e1 a8e8 25. e3f2 f7f6 26. e1d3 b7b6 27. a2a4 e8e6 28. a4a5 b6a5 29. b4a5 e6e7 30. f2d2 g6g5 31. d3f2 d6g3 32. b1b3 f8e8 33. d2c2 h7h5 34. b3b6 e8d7 35. g1g2 g3f2 36. c2f2 d7e8 37. f3g1 e7e3 38. f2c2 e8e4+ 39. c2e4 d5e4 40. b6c6 f6f5 1/2-1/2"#;
        let games = parse_games(input).unwrap();
        assert_eq!(games[0].moves.len(), 80);
        assert_eq!(games[0].moves[75], "e8e4");
    }

    #[test]
    fn printed_pieces_are_read() {
        types::init();
        let game = &parse_games("[White \"A\"]\n\n1. e4 e5 2. ♘f3 ♞c6 3. ♗b5 a6 4. ♗xc6 1-0\n")
            .expect("a game")[0];
        assert_eq!(game.moves.len(), 7);
        let game = &parse_games("[White \"A\"]\n\n1. e4 1… e5 2.♙d4 1-0\n").expect("a game")[0];
        assert_eq!(game.moves.len(), 3);
    }

    #[test]
    fn broken_text_is_refused_and_never_ends_the_program() {
        for moves in [
            "€",
            "1. ♘",
            "1. e€",
            "1. é4",
            "1. e4=€",
            "…",
            "1. a…b",
            "@é",
            "1. ♚é",
        ] {
            let _ = parse_games(&format!("[White \"A\"]\n\n{moves} 1-0\n"));
        }
        assert!(parse_tag("[White \"]").is_err());
        assert!(parse_tag("[White \"\"]").is_ok());
        let _ = parse_games("[White \"]\n\n1. e4 1-0\n");
    }
}
