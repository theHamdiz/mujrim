//! What is known about the moves of a position.

use mujrim_study::gambit::{self, Gambit};
use mujrim_study::opening::{OpeningExplorer, PrepSide};
use mujrim_study::{names, played};
use types::book::OpeningBook;

use super::logic;

/// Which openings are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Shown {
    #[default]
    Courses,
    Gambits,
    Every,
}

impl Shown {
    pub const ALL: [Self; 3] = [Self::Courses, Self::Gambits, Self::Every];
}

impl std::fmt::Display for Shown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Courses => "Courses",
            Self::Gambits => "Gambits",
            Self::Every => "All",
        })
    }
}

/// Whose gambits are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Offered {
    #[default]
    Anyone,
    White,
    Black,
}

impl Offered {
    pub const ALL: [Self; 3] = [Self::Anyone, Self::White, Self::Black];

    pub fn has(self, side: PrepSide) -> bool {
        match self {
            Self::Anyone => true,
            Self::White => side == PrepSide::White,
            Self::Black => side == PrepSide::Black,
        }
    }
}

impl std::fmt::Display for Offered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Anyone => "Anyone",
            Self::White => "White",
            Self::Black => "Black",
        })
    }
}

/// Whether an opening has all of these words, in small letters, in its name or code.
pub fn is_called(name: &str, eco: &str, words: &str) -> bool {
    let (name, eco) = (name.to_lowercase(), eco.to_lowercase());
    words
        .split_whitespace()
        .all(|word| name.contains(word) || eco.contains(word))
}

/// The gambits that fit, the most played ones first.
pub fn gambits(offered: Offered, words: &str) -> Vec<&'static Gambit> {
    let words = words.to_lowercase();
    gambit::all()
        .iter()
        .filter(|gambit| offered.has(gambit.offered_by))
        .filter(|gambit| is_called(gambit.name, gambit.eco, &words))
        .collect()
}

/// The names of the openings that fit. Without words, those that the others are variations of.
pub fn named(words: &str) -> Vec<&'static str> {
    let words = words.trim().to_lowercase();
    if words.is_empty() {
        return names::families().iter().map(|one| one.family()).collect();
    }
    names::distinct()
        .filter(|named| is_called(named.name, named.eco, &words))
        .map(|named| named.name)
        .collect()
}

/// How often the opening is played and how it goes: "1,204 games, White scores 54 %".
pub fn standing(name: &str) -> Option<String> {
    let (games, score) = played::standing(&names::main_line(name)?.board())?;
    let games = logic::grouped(u64::from(games));
    Some(format!("{games} games, White scores {score} %"))
}

/// A move from a position, with the results of the games that went on with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KnownMove {
    pub uci: String,
    pub san: String,
    pub games: u64,
    pub white: u64,
    pub draws: u64,
    pub black: u64,
    /// Its share of the moves of the opening book here, in percent.
    pub book: Option<u32>,
}

impl KnownMove {
    pub fn text(&self) -> String {
        let mut parts = Vec::new();
        if let Some(points) = (self.white * 100 + self.draws * 50).checked_div(self.games) {
            let games = logic::grouped(self.games);
            let word = if self.games == 1 { "game" } else { "games" };
            parts.push(format!("{games} {word}, White scores {points} %"));
        }
        if let Some(share) = self.book {
            parts.push(format!("book {share} %"));
        }
        parts.join(" · ")
    }
}

/// The moves known from this position, the most played ones first, then those of the book only.
pub fn known_moves(
    library: &OpeningExplorer,
    book: Option<&OpeningBook>,
    fen: &str,
) -> Vec<KnownMove> {
    types::init();
    let Ok(board) = types::Board::from_fen(fen) else {
        return Vec::new();
    };
    let mut known = library
        .moves(fen)
        .into_iter()
        // A pawn may have been taken in passing in one game and not be takeable here.
        .filter(|(uci, _)| logic::find_logged_move(&mut board.clone(), uci).is_some())
        .map(|(uci, results)| KnownMove {
            uci: uci.to_owned(),
            san: mujrim_study::pgn::uci_to_san(&board, uci),
            games: results.games,
            white: results.white_wins,
            draws: results.draws,
            black: results.black_wins,
            book: None,
        })
        .collect::<Vec<_>>();
    let replies = logic::book_replies(book, fen);
    let whole = replies
        .iter()
        .map(|reply| u32::from(reply.weight))
        .sum::<u32>()
        .max(1);
    for reply in replies {
        let share = Some((u32::from(reply.weight) * 100 / whole).max(1));
        match known.iter_mut().find(|known| known.uci == reply.uci) {
            Some(known) => known.book = share,
            None => known.push(KnownMove {
                uci: reply.uci,
                san: reply.san,
                book: share,
                ..KnownMove::default()
            }),
        }
    }
    known
}

/// What people played here in rated games on Lichess, the most frequent move first.
pub fn lichess_moves(fen: &str) -> Vec<KnownMove> {
    types::init();
    let Ok(board) = types::Board::from_fen(fen) else {
        return Vec::new();
    };
    played::moves(&board)
        .map(|played| {
            let uci = played.mv.to_string();
            let games = u64::from(played.games);
            let share = |percent: u8| games * u64::from(percent) / 100;
            let (white, draws) = (share(played.white), share(played.draws));
            KnownMove {
                san: mujrim_study::pgn::uci_to_san(&board, &uci),
                uci,
                games,
                white,
                draws,
                black: games.saturating_sub(white + draws),
                book: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mujrim_study::opening::START_FEN;

    #[test]
    fn gambits_are_found_by_side_name_and_code() {
        let all = gambits(Offered::Anyone, "").len();
        let sides = [Offered::White, Offered::Black].map(|by| gambits(by, "").len());
        assert!(all > 500 && sides[0] > sides[1] && sides[1] > 100);
        assert_eq!(all, sides[0] + sides[1]);
        for (by, words, first) in [
            (Offered::White, "gambit evans", "Italian Game: Evans Gambit"),
            (Offered::Black, "A57", "Benko Gambit"),
            (Offered::Anyone, "fried liver", FRIED_LIVER),
        ] {
            assert_eq!(gambits(by, words)[0].name, first);
        }
        assert!(gambits(Offered::Black, "evans gambit b4").is_empty());
    }

    const FRIED_LIVER: &str = "Italian Game: Two Knights Defense, Fried Liver Attack";

    #[test]
    fn openings_are_listed_by_family_and_found_by_any_name() {
        let families = named(" ");
        assert!(families.len() > 140 && families.contains(&"Sicilian Defense"));
        assert!(named("najdorf").len() > 20);
        assert!(named("b90 najdorf").len() > 3);
        assert!(named("sicilian grandmother").is_empty());
        let text = standing("Sicilian Defense").expect("games");
        assert!(text.contains("games, White scores "), "{text}");
    }

    #[test]
    fn played_moves_come_before_those_of_the_book_only() {
        let mut library = OpeningExplorer::default();
        for result in ["1-0", "1/2-1/2"] {
            let moves = ["a2a3".to_owned()];
            library.record_game(START_FEN, &moves, result).unwrap();
        }
        // The book is not part of the repository.
        let book = OpeningBook::load_default().ok();
        let known = known_moves(&library, book.as_ref(), START_FEN);
        assert_eq!((known[0].san.as_str(), known[0].games), ("a3", 2));
        assert!(known[0].text().starts_with("2 games, White scores 75 %"));
        assert_eq!(known.len() > 1, book.is_some());
        assert!(
            known[1..]
                .iter()
                .all(|other| other.games == 0 && other.book.is_some())
        );
        assert!(known_moves(&library, None, "nothing").is_empty());
    }

    #[test]
    fn lichess_games_are_counted_from_the_first_move() {
        let moves = lichess_moves(START_FEN);
        assert_eq!(moves[0].san, "e4");
        assert!(moves.windows(2).all(|two| two[0].games >= two[1].games));
        for one in &moves {
            assert_eq!(one.white + one.draws + one.black, one.games);
        }
        assert!(moves[0].text().contains("games, White scores 5"));
        assert!(lichess_moves("nothing").is_empty());
    }
}
