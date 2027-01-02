//! What the lines of a server say.

use std::time::Duration;

/// Somebody who looks for a game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seek {
    pub number: u32,
    pub name: String,
    /// "1843", or nothing without a rating.
    pub rating: Option<u32>,
    pub computer: bool,
    pub guest: bool,
    pub minutes: u32,
    pub increment: u32,
    pub rated: bool,
    /// The name of the kind of game, such as `blitz` or `atomic`.
    pub kind: String,
}

/// What an offer is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    Game,
    Draw,
    Takeback,
    Abort,
    Adjourn,
    Other,
}

/// What somebody else wants from us.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub number: u32,
    pub name: String,
    pub about: About,
    /// For a game its terms, such as `unrated blitz 5 0`.
    pub terms: String,
}

/// What is known of a game before its first position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub game: u32,
    pub kind: String,
    pub rated: bool,
    /// Ratings of White and Black.
    pub ratings: [Option<u32>; 2],
}

/// A position as the server draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagram {
    /// As the first five fields of a FEN, without the pieces in hand.
    pub placement: String,
    pub white_moves: bool,
    /// Castling and the square behind a pawn that went two steps, as in a FEN.
    pub rights: String,
    pub halfmoves: u32,
    pub number: u32,
    pub game: u32,
    pub names: [String; 2],
    pub relation: i32,
    pub minutes: u32,
    pub increment: u32,
    pub left: [Duration; 2],
    pub clock_runs: bool,
}

impl Diagram {
    pub fn fen(&self) -> String {
        let side = if self.white_moves { 'w' } else { 'b' };
        let (placement, rights) = (&self.placement, &self.rights);
        format!(
            "{placement} {side} {rights} {} {}",
            self.halfmoves, self.number
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Diagram(Box<Diagram>),
    Info(Info),
    /// The pieces in hand of White and Black.
    Hands {
        game: u32,
        hands: [String; 2],
    },
    NoSeeks,
    Seek(Seek),
    SeeksGone(Vec<u32>),
    Offer(Offer),
    OfferGone(u32),
    Ended {
        game: u32,
        words: String,
        result: String,
    },
    Said {
        name: String,
        text: String,
    },
    /// The move that was sent is not played.
    Refused(String),
    /// A board of a game that is no longer watched.
    Unwatched(u32),
    Text(String),
}

impl Line {
    /// Reads a line. What is not understood stays text.
    pub fn read(line: &str) -> Self {
        let known = match line.split_once(' ').unwrap_or((line, "")) {
            ("<12>", rest) => diagram(rest).map(|it| Self::Diagram(Box::new(it))),
            ("<g1>", rest) => info(rest).map(Self::Info),
            ("<b1>", rest) => hands(rest),
            ("<sc>", _) => Some(Self::NoSeeks),
            ("<s>", rest) => seek(rest).map(Self::Seek),
            ("<sr>", rest) => {
                let gone = rest.split_whitespace().filter_map(|one| one.parse().ok());
                Some(Self::SeeksGone(gone.collect()))
            }
            ("<pf>", rest) => offer(rest).map(Self::Offer),
            ("<pr>", rest) => rest.trim().parse().ok().map(Self::OfferGone),
            _ => ended(line)
                .or_else(|| said(line))
                .or_else(|| refused(line))
                .or_else(|| unwatched(line)),
        };
        known.unwrap_or_else(|| Self::Text(line.to_owned()))
    }
}

/// The value behind `name=` among words.
fn field<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.split_whitespace()
        .find_map(|word| word.strip_prefix(name)?.strip_prefix('='))
}

/// The digits in front: a rating may end in a letter that says how sure it is.
fn rating(text: &str) -> Option<u32> {
    let end = text
        .find(|letter: char| !letter.is_ascii_digit())
        .unwrap_or(text.len());
    text[..end].parse().ok().filter(|&rating| rating > 0)
}

fn pair(text: &str) -> Option<[&str; 2]> {
    text.split_once(',').map(|(white, black)| [white, black])
}

fn diagram(rest: &str) -> Option<Diagram> {
    let fields: Vec<&str> = rest.split_whitespace().collect();
    if fields.len() < 30 {
        return None;
    }
    let number = |index: usize| fields[index].parse::<i64>().ok();
    let count = |index: usize| fields[index].parse::<u32>().ok();
    let ranks: Option<Vec<String>> = fields[..8].iter().map(|rank| squeeze(rank)).collect();
    let white_moves = match fields[8] {
        "W" => true,
        "B" => false,
        _ => return None,
    };
    let letters = [(10, 'K'), (11, 'Q'), (12, 'k'), (13, 'q')];
    let castling: String = letters
        .into_iter()
        .filter_map(|(index, letter)| (fields[index] == "1").then_some(letter))
        .collect();
    let castling = if castling.is_empty() { "-" } else { &castling };
    let behind = match u8::try_from(number(9)?) {
        // The pawn belongs to the side that has just moved.
        Ok(file @ 0..8) => format!(
            "{}{}",
            char::from(b'a' + file),
            if white_moves { 6 } else { 3 }
        ),
        _ => "-".to_owned(),
    };
    // Seconds, or thousandths where the server was asked for them. The time of the last move
    // shows which.
    let unit = if fields[27].contains('.') { 1 } else { 1000 };
    let left = |index| {
        let left = u64::try_from(number(index)?.max(0)).ok()?;
        Some(Duration::from_millis(left.saturating_mul(unit)))
    };
    Some(Diagram {
        placement: ranks?.join("/"),
        white_moves,
        rights: format!("{castling} {behind}"),
        halfmoves: count(14)?,
        number: count(25)?.max(1),
        game: count(15)?,
        names: [fields[16].to_owned(), fields[17].to_owned()],
        relation: fields[18].parse().ok()?,
        minutes: count(19)?,
        increment: count(20)?,
        left: [left(23)?, left(24)?],
        clock_runs: fields.get(30).is_some_and(|&runs| runs == "1"),
    })
}

/// A rank of a diagram as in a FEN.
fn squeeze(rank: &str) -> Option<String> {
    if rank.len() != 8 {
        return None;
    }
    let (mut text, mut empty) = (String::with_capacity(8), 0);
    for letter in rank.chars().chain(['.']) {
        if letter == '-' {
            empty += 1;
            continue;
        }
        if empty > 0 {
            text.push_str(&empty.to_string());
            empty = 0;
        }
        match letter {
            '.' => break,
            _ if "PNBRQKpnbrqk".contains(letter) => text.push(letter),
            _ => return None,
        }
    }
    Some(text)
}

fn info(rest: &str) -> Option<Info> {
    let ratings = pair(field(rest, "rt")?)?.map(rating);
    Some(Info {
        game: rest.split_whitespace().next()?.parse().ok()?,
        kind: field(rest, "t")?.to_owned(),
        rated: field(rest, "r")? == "1",
        ratings,
    })
}

/// `game 6 white [PNBBB] black [PNB]`
fn hands(rest: &str) -> Option<Line> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let ["game", game, "white", white, "black", black, ..] = words[..] else {
        return None;
    };
    let hand = |text: &str| {
        let pieces = text.strip_prefix('[')?.strip_suffix(']')?;
        let known = pieces.chars().all(|piece| "PNBRQ".contains(piece));
        known.then(|| pieces.to_owned())
    };
    Some(Line::Hands {
        game: game.parse().ok()?,
        hands: [hand(white)?, hand(black)?],
    })
}

fn seek(rest: &str) -> Option<Seek> {
    let titles = u32::from_str_radix(field(rest, "ti")?, 16).ok()?;
    Some(Seek {
        number: rest.split_whitespace().next()?.parse().ok()?,
        name: field(rest, "w")?.to_owned(),
        rating: rating(field(rest, "rt")?),
        guest: titles & 1 != 0,
        computer: titles & 2 != 0,
        minutes: field(rest, "t")?.parse().ok()?,
        increment: field(rest, "i")?.parse().ok()?,
        rated: field(rest, "r")? == "r",
        kind: field(rest, "tp")?.to_owned(),
    })
}

/// `7 w=Bob t=match p=Bob (1500) Ada (++++) rated blitz 5 0`
fn offer(rest: &str) -> Option<Offer> {
    let words = rest.split_once(" p=").map_or("", |it| it.1);
    let about = match field(rest, "t")? {
        "match" => About::Game,
        "draw" => About::Draw,
        "takeback" => About::Takeback,
        "abort" => About::Abort,
        "adjourn" => About::Adjourn,
        _ => About::Other,
    };
    let terms = match about {
        About::Game => words.rsplit_once(')').map_or(words, |it| it.1),
        _ => words,
    };
    Some(Offer {
        number: rest.split_whitespace().next()?.parse().ok()?,
        name: field(rest, "w")?.to_owned(),
        about,
        terms: terms.trim().to_owned(),
    })
}

/// `{Game 22 (Ada vs. Bob) Bob resigns} 1-0`
fn ended(line: &str) -> Option<Line> {
    let (words, result) = line.strip_prefix("{Game ")?.rsplit_once("} ")?;
    let (game, words) = words.split_once(' ')?;
    let words = words.split_once(") ")?.1;
    matches!(result, "1-0" | "0-1" | "1/2-1/2" | "*").then(|| Line::Ended {
        game: game.parse().ok().unwrap_or_default(),
        words: words.to_owned(),
        result: result.to_owned(),
    })
}

/// `Bob(U)[12] says: hello`, and the same with `tells you`.
fn said(line: &str) -> Option<Line> {
    let (who, text) = [" says: ", " tells you: ", " kibitzes: ", " whispers: "]
        .into_iter()
        .find_map(|verb| line.split_once(verb))?;
    let name = who.split(['(', '[']).next()?;
    let is_name = !name.is_empty() && name.chars().all(|letter| letter.is_ascii_alphanumeric());
    (is_name && !who.contains(' ')).then(|| Line::Said {
        name: name.to_owned(),
        text: text.to_owned(),
    })
}

fn refused(line: &str) -> Option<Line> {
    const WORDS: [&str; 4] = [
        "Illegal move",
        "It is not your move",
        "Ambiguous move",
        "You are not playing",
    ];
    let refused = WORDS.iter().any(|words| line.starts_with(words));
    refused.then(|| Line::Refused(line.to_owned()))
}

/// `Removing game 22 from observation list.`
fn unwatched(line: &str) -> Option<Line> {
    let rest = line.strip_prefix("Removing game ")?;
    let (game, _) = rest.split_once(" from observation list")?;
    game.parse().ok().map(Line::Unwatched)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// As freechess.org sent it.
    const BOARD: &str = "<12> ----r-k- pp----pp ---b-p-- -q-n---- P--P-nQ- -P------ -B-P--PP -----RK- B 0 0 0 0 0 0 22 Zelp Paulorios 0 3 0 23 28 131342 110692 20 P/a2-a4 (0:01.980) a4 0 1 65";

    #[test]
    fn a_position_becomes_a_fen() {
        let Line::Diagram(board) = Line::read(BOARD) else {
            panic!("no position");
        };
        assert_eq!(
            board.fen(),
            "4r1k1/pp4pp/3b1p2/1q1n4/P2P1nQ1/1P6/1B1P2PP/5RK1 b - a3 0 20"
        );
        assert_eq!(board.names, ["Zelp", "Paulorios"]);
        assert_eq!((board.game, board.minutes, board.increment), (22, 3, 0));
        assert_eq!(board.left[0], Duration::from_millis(131_342));
        assert!(board.clock_runs);
        // Without thousandths the clock counts seconds.
        let Line::Diagram(board) = Line::read(&BOARD.replace("(0:01.980)", "(0:01)")) else {
            panic!("no position");
        };
        assert_eq!(board.left[0], Duration::from_secs(131_342));
    }

    #[test]
    fn a_broken_position_stays_text() {
        for broken in [
            BOARD.replace("pp----pp", "pp---pp"),
            BOARD.replace("pp----pp", "pp-xx-pp"),
            BOARD.replace(" B 0 ", " X 0 "),
            BOARD[..60].to_owned(),
        ] {
            assert_eq!(Line::read(&broken), Line::Text(broken));
        }
    }

    #[test]
    fn seeks_are_read_as_they_come() {
        let Line::Seek(seek) =
            Line::read("<s> 3 w=xvi ti=02 rt=2421  t=30 i=5 r=u tp=standard c=? rr=0-9999 a=t f=t")
        else {
            panic!("no seek");
        };
        assert_eq!((seek.number, seek.rating), (3, Some(2421)));
        assert!(seek.computer && !seek.guest && !seek.rated);
        let Line::Seek(seek) =
            Line::read("<s> 8 w=GuestJNJM ti=01 rt=0P t=5 i=0 r=u tp=blitz c=? rr=0-9999 a=t f=f")
        else {
            panic!("no seek");
        };
        assert_eq!((seek.rating, seek.guest), (None, true));
        assert_eq!(Line::read("<sc>"), Line::NoSeeks);
        assert_eq!(Line::read("<sr> 8 10"), Line::SeeksGone(vec![8, 10]));
    }

    #[test]
    fn games_begin_and_end() {
        let info = "<g1> 22 p=0 t=blitz r=1 u=0,0 it=180,0 i=180,0 pt=0 rt=1843,1703E ts=1,1";
        assert_eq!(
            Line::read(info),
            Line::Info(Info {
                game: 22,
                kind: "blitz".to_owned(),
                rated: true,
                ratings: [Some(1843), Some(1703)],
            })
        );
        assert_eq!(
            Line::read("{Game 22 (Zelp vs. Paulorios) Paulorios resigns} 1-0"),
            Line::Ended {
                game: 22,
                words: "Paulorios resigns".to_owned(),
                result: "1-0".to_owned(),
            }
        );
        let begins = "{Game 22 (Zelp vs. Paulorios) Creating rated blitz match.}";
        assert_eq!(Line::read(begins), Line::Text(begins.to_owned()));
        assert_eq!(
            Line::read("<b1> game 6 white [PNBBB] black [PNB]"),
            Line::Hands {
                game: 6,
                hands: ["PNBBB".to_owned(), "PNB".to_owned()],
            }
        );
    }

    #[test]
    fn offers_say_what_they_are_about() {
        assert_eq!(
            Line::read("<pf> 7 w=Bob t=match p=Bob (1500) Ada (++++) unrated blitz 5 0"),
            Line::Offer(Offer {
                number: 7,
                name: "Bob".to_owned(),
                about: About::Game,
                terms: "unrated blitz 5 0".to_owned(),
            })
        );
        let Line::Offer(draw) = Line::read("<pf> 8 w=Bob t=draw p=#") else {
            panic!("no offer");
        };
        assert_eq!(draw.about, About::Draw);
        assert_eq!(Line::read("<pr> 8"), Line::OfferGone(8));
    }

    #[test]
    fn people_are_heard_and_servers_are_not_taken_for_them() {
        let said = |line: &str| match Line::read(line) {
            Line::Said { name, text } => Some(format!("{name}|{text}")),
            _ => None,
        };
        assert_eq!(said("Bob(U)[12] says: hello").unwrap(), "Bob|hello");
        assert_eq!(said("Ada(FM) tells you: a: b").unwrap(), "Ada|a: b");
        assert_eq!(said("The manual says: nothing"), None);
        assert!(matches!(
            Line::read("Illegal move (e2e5)."),
            Line::Refused(_)
        ));
    }

    #[test]
    fn nothing_that_arrives_breaks_the_reader() {
        let mut state = 9_u64;
        let words = [
            "<12>",
            "<g1>",
            "<b1>",
            "<s>",
            "<sr>",
            "<pf>",
            "<pr>",
            "w=",
            "t=match",
            "p=)",
            "ti=zz",
            "rt=",
            "-1",
            "99999999999999",
            "{Game",
            "}",
            "1-0",
            "é",
            "rnbqkbnr",
            "W",
            "(",
            " says: ",
        ];
        for _ in 0..20_000 {
            let mut line = String::new();
            for _ in 0..(state >> 7) % 40 {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                line += words[(state >> 33) as usize % words.len()];
                if state >> 60 > 3 {
                    line.push(' ');
                }
            }
            state = state.wrapping_add(0x9E37_79B9);
            let _ = Line::read(&line);
        }
    }
}
