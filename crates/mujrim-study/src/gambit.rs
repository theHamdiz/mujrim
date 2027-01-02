//! Every gambit that has a name: who offers it, how often it is played and how it goes.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::sync::OnceLock;

use crate::names;
use crate::opening::PrepSide;
use crate::played;

/// What the best known ones are about, by name. Some of them are not called gambits.
const ABOUT: &[(&str, &str)] = &[
    (
        "King's Gambit",
        "White offers the f-pawn to pull Black's pawn out of the centre and to open the f-file.",
    ),
    (
        "King's Gambit Accepted",
        "Black takes on f4. White develops fast, holds the centre and attacks along the f-file.",
    ),
    (
        "King's Gambit Declined: Falkbeer Countergambit",
        "Black leaves the f-pawn alone and offers a pawn in the centre instead.",
    ),
    (
        "Italian Game: Evans Gambit",
        "White gives the b-pawn to win time for c3 and d4, and a broad centre.",
    ),
    (
        "Danish Gambit",
        "White gives one or two pawns for open lines and bishops that look at the black king.",
    ),
    (
        "Scotch Game: Göring Gambit",
        "White plays c3 in the Scotch and gives a pawn to be ahead in development.",
    ),
    (
        "Scotch Game: Scotch Gambit",
        "White does not take back on d4. The bishop goes to c4 first and looks at f7.",
    ),
    (
        "Sicilian Defense: Smith-Morra Gambit",
        "White gives a pawn to the Sicilian for open c- and d-files and quick development.",
    ),
    (
        "Sicilian Defense: Wing Gambit",
        "White gives the b-pawn to lure Black's c-pawn away from the centre.",
    ),
    (
        "Indian Defense: Budapest Gambit",
        "Black gives the e-pawn and wins it back with the knight if White is careless.",
    ),
    (
        "Benko Gambit",
        "Black gives a pawn for the open a- and b-files. The pressure lasts into the endgame.",
    ),
    (
        "Blumenfeld Countergambit",
        "Black gives the b-pawn to build a centre with pawns on e6 and d5.",
    ),
    (
        "Queen's Gambit",
        "White offers the c-pawn to win the centre. Black can take it but hardly keep it.",
    ),
    (
        "Queen's Gambit Accepted",
        "Black takes on c4, lets White have the centre, and attacks it later.",
    ),
    (
        "Queen's Gambit Declined: Albin Countergambit",
        "Black gives the e-pawn for an advanced pawn on d4 that is hard to live with.",
    ),
    (
        "Blackmar-Diemer Gambit",
        "White gives the e-pawn for open lines and an attack on the king.",
    ),
    (
        "Englund Gambit",
        "Black gives the e-pawn on the first move. It sets traps but is not quite sound.",
    ),
    (
        "Bird Opening: From's Gambit",
        "Black gives the e-pawn because 1.f4 has weakened the white king.",
    ),
    (
        "Dutch Defense: Staunton Gambit",
        "White gives the e-pawn because 1…f5 has weakened the black king.",
    ),
    (
        "Latvian Gambit",
        "Black plays f5 on the second move, like a King's Gambit with the colours changed.",
    ),
    (
        "Elephant Gambit",
        "Black strikes with d5 and leaves the pawn on e5 to its fate.",
    ),
    (
        "Vienna Game: Vienna Gambit",
        "White plays f4 as in the King's Gambit, but with the knight on c3 already.",
    ),
    (
        "Bishop's Opening: Urusov Gambit",
        "White leaves the pawn on d4 and develops. The pieces come out fast and aim at f7.",
    ),
    (
        "Italian Game: Two Knights Defense, Traxler Counterattack",
        "Black lets White take on f7 and hunts the white king in return.",
    ),
    (
        "Italian Game: Two Knights Defense, Fried Liver Attack",
        "White gives a knight on f7 to drag the black king into the middle of the board.",
    ),
    (
        "Four Knights Game: Halloween Gambit",
        "White gives a whole knight for two pawns in the centre that chase Black's knights.",
    ),
    (
        "Petrov's Defense: Cochrane Gambit",
        "White gives a knight for two pawns and a black king that cannot castle.",
    ),
    (
        "Petrov's Defense: Stafford Gambit",
        "Black gives the e-pawn for quick development and many traps. It is not quite sound.",
    ),
    (
        "Italian Game: Rousseau Gambit",
        "Black answers the Italian with f5, like a King's Gambit with the colours changed.",
    ),
    (
        "Italian Game: Blackburne-Kostić Gambit",
        "Black leaves the pawn on e5 as bait. Who takes it has to know the trap.",
    ),
    (
        "Zukertort Opening: Tennison Gambit",
        "White gives the e-pawn to the Scandinavian and sets a few traps.",
    ),
    (
        "French Defense: Advance Variation, Milner-Barry Gambit",
        "White gives the d-pawn to develop fast and attack the king.",
    ),
];

/// Gambits whose name is first given to a position after the answer, and that Black offers. White
/// offers the others of that kind.
const OFFERED_BY_BLACK: &[&str] = &[
    "Benoni Defense: Benoni Gambit",
    "English Defense: Hartlaub Gambit",
    "King's Gambit Accepted: Lopez-Gianutio Countergambit",
    "Ruy Lopez: Berlin Defense, Rio Gambit",
    "Ruy Lopez: Morphy Defense, Schliemann Defense Deferred, Jaenisch Gambit",
    "Ruy Lopez: Schliemann Defense, Jaenisch Gambit",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gambit {
    /// As in "Italian Game: Evans Gambit".
    pub name: &'static str,
    pub eco: &'static str,
    pub offered_by: PrepSide,
    /// How often its position came up in the counted games.
    pub games: u32,
}

/// What a gambit is about, if that is written down.
pub fn about(name: &str) -> Option<&'static str> {
    let (_, about) = ABOUT.iter().find(|(of, _)| *of == name)?;
    Some(about)
}

/// The gambit in the name of an opening: "King's Gambit" in "King's Gambit Declined: Keene
/// Defense".
fn named_in(name: &'static str) -> Option<&'static str> {
    let word = "gambit";
    let end = name.to_ascii_lowercase().rfind(word)? + word.len();
    let (gambit, rest) = name.split_at(end);
    // These only resemble one.
    let other = [" Invitation", " Reversed", " Line"];
    (!other.contains(&rest)).then_some(gambit)
}

/// All of them, the most played ones first.
pub fn all() -> &'static [Gambit] {
    static ALL: OnceLock<Vec<Gambit>> = OnceLock::new();
    ALL.get_or_init(|| {
        let called = names::distinct().filter_map(|named| named_in(named.name));
        let known = ABOUT.iter().map(|(name, _)| *name);
        let all = called.chain(known).collect::<BTreeSet<_>>();
        let mut all = all.into_iter().filter_map(read).collect::<Vec<_>>();
        all.sort_by_key(|gambit| (Reverse(gambit.games), gambit.name));
        all
    })
}

fn read(name: &'static str) -> Option<Gambit> {
    let named = names::main_line(name)?;
    let by_white = if names::find(name).is_some() {
        named.moves().count() % 2 == 1
    } else {
        !OFFERED_BY_BLACK.contains(&name)
    };
    // The one who takes does not offer.
    let by_white = by_white != name.ends_with(" Accepted");
    Some(Gambit {
        name,
        eco: named.eco,
        offered_by: if by_white {
            PrepSide::White
        } else {
            PrepSide::Black
        },
        games: played::standing(&named.board()).map_or(0, |(games, _)| games),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(name: &str) -> Gambit {
        let found = all().iter().find(|gambit| gambit.name == name);
        *found.unwrap_or_else(|| panic!("{name}"))
    }

    #[test]
    fn every_named_gambit_is_in_the_list_once() {
        let names = all().iter().map(|gambit| gambit.name);
        assert_eq!(names.clone().collect::<BTreeSet<_>>().len(), all().len());
        assert!(all().len() > 500, "{}", all().len());
        for other in ["Invitation", "Reversed", "Venice System, Gambit"] {
            assert!(names.clone().all(|name| !name.ends_with(other)), "{other}");
        }
        assert!(all().windows(2).all(|two| two[0].games >= two[1].games));
        assert_eq!(all()[0].name, "Queen's Gambit");
    }

    #[test]
    fn what_is_written_down_belongs_to_a_gambit() {
        for (name, about) in ABOUT {
            assert!(names::find(name).is_some(), "{name}");
            assert!(about.ends_with('.') && about.len() < 100, "{about}");
            assert_eq!(super::about(name), Some(*about));
        }
        assert_eq!(about("Ruy Lopez"), None);
    }

    #[test]
    fn it_is_known_who_offers() {
        for (name, side) in [
            ("King's Gambit", PrepSide::White),
            ("King's Gambit Accepted", PrepSide::White),
            ("Queen's Gambit Accepted", PrepSide::White),
            ("Italian Game: Evans Gambit", PrepSide::White),
            ("King's Gambit Accepted: Muzio Gambit", PrepSide::White),
            ("Vienna Gambit", PrepSide::White),
            ("Benko Gambit", PrepSide::Black),
            ("Petrov's Defense: Stafford Gambit", PrepSide::Black),
            ("Indian Defense: Budapest Gambit", PrepSide::Black),
            ("Ruy Lopez: Berlin Defense, Rio Gambit", PrepSide::Black),
            ("Benoni Defense: Benoni Gambit", PrepSide::Black),
        ] {
            assert_eq!(find(name).offered_by, side, "{name}");
        }
        for name in OFFERED_BY_BLACK {
            assert_eq!(names::find(name), None, "{name} says it by its moves");
            assert_eq!(find(name).offered_by, PrepSide::Black);
        }
    }
}
