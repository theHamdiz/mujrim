//! The names of openings, after the list that Lichess keeps and gives away under CC0
//! (<https://github.com/lichess-org/chess-openings>). `examples/learning_data.rs` makes the file.

use std::sync::OnceLock;

use types::Board;

use crate::packed::place_key;

/// Key of the position, code, name and moves of an opening in each line.
const TEXT: &str = include_str!("openings.tsv");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Named {
    key: u64,
    /// The code in the Encyclopaedia of Chess Openings, as in "B90".
    pub eco: &'static str,
    /// As in "Sicilian Defense: Najdorf Variation".
    pub name: &'static str,
    /// A usual way to get there, in UCI notation.
    moves: &'static str,
}

impl Named {
    pub fn moves(&self) -> impl Iterator<Item = &'static str> + use<> {
        self.moves.split(' ')
    }

    /// The name without the variation.
    pub fn family(&self) -> &'static str {
        self.name.split(':').next().unwrap_or(self.name)
    }

    /// The position that has the name.
    pub fn board(&self) -> Board {
        types::init();
        let mut board = Board::new();
        for uci in self.moves() {
            if let Some(mv) = crate::pgn::resolve_uci(&board, uci) {
                board.make_move(mv);
            }
        }
        board
    }
}

struct Names {
    /// By code and name.
    all: Vec<Named>,
    /// The place in `all` of the shortest way to each name, by name.
    by_name: Vec<u16>,
    /// Key and place in `all`, by key.
    by_key: Vec<(u64, u16)>,
}

fn names() -> &'static Names {
    static NAMES: OnceLock<Names> = OnceLock::new();
    NAMES.get_or_init(|| {
        let all = TEXT.lines().filter_map(read).collect::<Vec<_>>();
        let keys = all.iter().map(|named| named.key);
        let mut by_key = keys.zip(0..).collect::<Vec<_>>();
        by_key.sort_unstable();
        let mut by_name = (0..).take(all.len()).collect::<Vec<u16>>();
        let of = |place: &u16| &all[usize::from(*place)];
        by_name.sort_by_key(|place| (of(place).name, of(place).moves().count()));
        by_name.dedup_by_key(|place| of(place).name);
        Names {
            all,
            by_name,
            by_key,
        }
    })
}

fn read(line: &'static str) -> Option<Named> {
    let mut parts = line.split('\t');
    Some(Named {
        key: u64::from_str_radix(parts.next()?, 16).ok()?,
        eco: parts.next()?,
        name: parts.next()?,
        moves: parts.next()?,
    })
}

/// Every opening that has a name, by code.
pub fn all() -> &'static [Named] {
    &names().all
}

/// Every name once, in the order of the alphabet, with the shortest way there.
pub fn distinct() -> impl Iterator<Item = &'static Named> + Clone {
    let names = names();
    let of = |place: &u16| &names.all[usize::from(*place)];
    names.by_name.iter().map(of)
}

/// The opening with exactly this name.
pub fn find(name: &str) -> Option<&'static Named> {
    let names = names();
    let of = |place: &u16| &names.all[usize::from(*place)];
    let at = names
        .by_name
        .binary_search_by_key(&name, |place| of(place).name);
    at.ok().map(|at| of(&names.by_name[at]))
}

/// The openings whose name goes on from this one, as "Sicilian Defense: Najdorf Variation" does
/// from "Sicilian Defense".
pub fn variations(name: &str) -> impl Iterator<Item = &'static Named> + use<'_> {
    let names = names();
    let of = |place: &u16| &names.all[usize::from(*place)];
    let first = names.by_name.partition_point(|place| of(place).name < name);
    names.by_name[first..]
        .iter()
        .map(of)
        .map_while(move |named| Some((named, named.name.strip_prefix(name)?)))
        .filter(|(_, rest)| rest.starts_with([':', ',', ' ']))
        .map(|(named, _)| named)
}

/// The variations that do not belong to another variation of the same opening.
pub fn branches(name: &str) -> impl Iterator<Item = &'static Named> + use<'_> {
    variations(name).filter(move |named| {
        let above = parent(named.name).map_or(0, str::len);
        above <= name.len()
    })
}

/// The opening with this name. Some names are only used for variations, and then it is the
/// shortest one of them.
pub fn main_line(name: &str) -> Option<&'static Named> {
    find(name).or_else(|| variations(name).min_by_key(|named| named.moves().count()))
}

/// The name that this one goes on from, if there is an opening called that.
pub fn parent(name: &str) -> Option<&str> {
    let ends = name.rmatch_indices([':', ',', ' ']).map(|(at, _)| at);
    ends.map(|at| &name[..at])
        .find(|shorter| find(shorter).is_some())
}

/// The openings that the others are variations of, the most played ones first.
pub fn families() -> &'static [&'static Named] {
    static FAMILIES: OnceLock<Vec<&'static Named>> = OnceLock::new();
    FAMILIES.get_or_init(|| {
        let mut families = distinct().map(Named::family).collect::<Vec<_>>();
        families.dedup();
        let named = families.into_iter().filter_map(main_line);
        let mut counted = named
            .map(|named| (crate::played::standing(&named.board()), named))
            .collect::<Vec<_>>();
        counted.sort_by_key(|(standing, named)| {
            let games = standing.map_or(0, |(games, _)| games);
            (std::cmp::Reverse(games), named.name)
        });
        counted.into_iter().map(|(_, named)| named).collect()
    })
}

/// No named position is deeper.
pub(crate) const DEEPEST: usize = 40;

/// The name of exactly this position.
pub fn of(board: &Board) -> Option<&'static Named> {
    // The same moves are another opening where other rules apply.
    if board.game().is_some() {
        return None;
    }
    let names = names();
    let key = place_key(board);
    let at = names.by_key.binary_search_by_key(&key, |(key, _)| *key);
    at.ok()
        .map(|at| &names.all[usize::from(names.by_key[at].1)])
}

/// The last name that came up when these moves were played.
pub fn of_game(initial_fen: &str, moves: &[String]) -> Option<&'static Named> {
    types::init();
    let mut board = Board::from_fen(initial_fen).ok()?;
    let mut last = of(&board);
    for uci in moves.iter().take(DEEPEST) {
        let Some(mv) = crate::pgn::resolve_uci(&board, uci) else {
            break;
        };
        board.make_move(mv);
        last = of(&board).or(last);
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::opening::START_FEN;

    fn moves(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn every_name_belongs_to_the_position_after_its_moves() {
        types::init();
        assert!(all().len() > 3_500, "{}", all().len());
        assert_eq!(all().len(), TEXT.lines().count());
        for named in all() {
            let mut board = Board::from_fen(START_FEN).expect("a position");
            for uci in named.moves() {
                let mv = crate::pgn::resolve_uci(&board, uci).expect("a legal move");
                board.make_move(mv);
            }
            assert_eq!(of(&board), Some(named));
            assert!(named.moves().count() <= 40, "{}", named.name);
        }
    }

    #[test]
    fn names_are_found_with_what_goes_on_from_them() {
        let sicilian = find("Sicilian Defense").expect("an opening");
        assert_eq!(sicilian.moves().collect::<Vec<_>>(), ["e2e4", "c7c5"]);
        let all = variations("Sicilian Defense").collect::<Vec<_>>();
        assert!(all.len() > 200, "{}", all.len());
        assert!(all.iter().all(|one| one.family() == "Sicilian Defense"));
        assert_eq!(variations("Sicil").count(), 0);
        assert!(find("Sicil").is_none() && main_line("Sicil").is_none());
        let branches = branches("Queen's Gambit")
            .map(|one| one.name)
            .collect::<Vec<_>>();
        assert!(branches.contains(&"Queen's Gambit Accepted"));
        assert!(branches.len() < 12, "{branches:?}");
        let muzio = "King's Gambit Accepted: Muzio Gambit";
        assert!(find(muzio).is_none() && main_line(muzio).is_some());
        for (name, above) in [
            (muzio, Some("King's Gambit Accepted")),
            ("King's Gambit Accepted", Some("King's Gambit")),
            ("King's Gambit", None),
        ] {
            assert_eq!(parent(name), above);
        }
    }

    #[test]
    fn families_come_in_the_order_people_play_them() {
        let families = families();
        assert!(families.len() > 140, "{}", families.len());
        let of = |name| families.iter().position(|one| one.family() == name);
        assert!(of("Sicilian Defense") < of("Latvian Gambit"));
        assert!(distinct().all(|named| of(named.family()).is_some()));
    }

    #[test]
    fn a_game_keeps_the_last_name_that_it_had() {
        let najdorf = moves("e2e4 c7c5 g1f3 d7d6 d2d4 c5d4 f3d4 g8f6 b1c3 a7a6 h2h3 h7h5 a2a3");
        let named = of_game(START_FEN, &najdorf).expect("a name");
        assert!(named.name.contains("Najdorf"), "{}", named.name);
        assert_eq!(named.family(), "Sicilian Defense");
        assert_eq!(&named.eco[..1], "B");
        assert!(of_game(START_FEN, &[]).is_none());
        // Engines start from positions that have a name already.
        let italian = "r1bqkbnr/pppp1ppp/2n5/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R b KQkq - 3 3";
        let named = of_game(italian, &[]).expect("a name");
        assert_eq!(named.name, "Italian Game");
    }

    #[test]
    fn another_order_of_moves_leads_to_the_same_name() {
        let usual = of_game(START_FEN, &moves("d2d4 g8f6 c2c4 e7e6 b1c3 f8b4"));
        let other = of_game(START_FEN, &moves("c2c4 e7e6 b1c3 g8f6 d2d4 f8b4"));
        assert!(usual.is_some());
        assert_eq!(usual, other);
    }
}
