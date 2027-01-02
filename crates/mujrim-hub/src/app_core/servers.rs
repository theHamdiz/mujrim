//! Chess servers that speak the language of FICS: what is asked of them, and games in words.

use std::fmt::{Display, Formatter};

use mujrim_ics::{End, Game, Player, Seek};
use types::{Color, Variant};

use super::game_kind::GameKind;
use super::lichess::Side;

/// The time of a game: minutes, and seconds for each move.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Time(pub u32, pub u32);

impl Time {
    pub const ALL: [Self; 11] = [
        Self(1, 0),
        Self(2, 1),
        Self(3, 0),
        Self(3, 2),
        Self(5, 0),
        Self(5, 3),
        Self(10, 0),
        Self(15, 5),
        Self(15, 10),
        Self(30, 0),
        Self(45, 45),
    ];
}

impl Display for Time {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}+{}", self.0, self.1)
    }
}

/// The kinds of game that the app knows, with their names on the server.
pub const KINDS: [(GameKind, &str); 5] = [
    (GameKind::Rules(Variant::Standard), ""),
    (GameKind::Chess960, "wild fr"),
    (GameKind::Rules(Variant::Crazyhouse), "crazyhouse"),
    (GameKind::Rules(Variant::Antichess), "suicide"),
    (GameKind::Rules(Variant::Atomic), "atomic"),
];

/// The game a person asks for.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Wish {
    pub time: Time,
    pub rated: bool,
    pub side: Side,
    /// The name of a [`GameKind`].
    pub kind: String,
}

impl Default for Wish {
    fn default() -> Self {
        Self {
            time: Time(5, 3),
            rated: false,
            side: Side::default(),
            kind: GameKind::default().to_string(),
        }
    }
}

impl Wish {
    pub fn game_kind(&self) -> GameKind {
        let kind = GameKind::named(&self.kind).unwrap_or_default();
        let known = KINDS.iter().any(|(one, _)| *one == kind);
        if known { kind } else { GameKind::default() }
    }

    /// The command that asks everybody, or `name` if there is one.
    pub fn command(&self, name: &str) -> String {
        let Time(minutes, increment) = self.time;
        let name = name.trim();
        let ask = if name.is_empty() {
            "seek".to_owned()
        } else {
            format!("match {name}")
        };
        let rated = if self.rated { "r" } else { "u" };
        let mut command = format!("{ask} {minutes} {increment} {rated}");
        command.push_str(match self.side.color() {
            Some(Color::White) => " white",
            Some(Color::Black) => " black",
            None => "",
        });
        let kind = self.game_kind();
        let there = KINDS.iter().find(|(one, _)| *one == kind);
        if let Some((_, there)) = there.filter(|(_, there)| !there.is_empty()) {
            command.push(' ');
            command.push_str(there);
        }
        command
    }
}

/// Names have three to seventeen letters and nothing else, so a command cannot hide in one.
pub fn is_name(name: &str) -> bool {
    (3..=17).contains(&name.len()) && name.chars().all(|letter| letter.is_ascii_alphabetic())
}

/// What the server calls a kind of game, as the app does. Nothing for one it cannot show.
fn kind_name(kind: &str) -> Option<&str> {
    Some(match kind {
        "suicide" => "Antichess",
        "crazyhouse" => "Crazyhouse",
        "atomic" => "Atomic",
        "wild/fr" => "Chess960",
        "blitz" | "lightning" | "standard" | "untimed" => kind,
        // The same rules from another position.
        _ if kind.starts_with("wild/") => kind,
        _ => return None,
    })
}

pub fn can_play(seek: &Seek) -> bool {
    kind_name(&seek.kind).is_some()
}

fn terms(rated: bool, kind: &str, minutes: u32, increment: u32) -> String {
    let rated = if rated { "Rated" } else { "Casual" };
    let kind = kind_name(kind).unwrap_or(kind);
    if minutes == 0 && increment == 0 {
        format!("{rated} · {kind}")
    } else {
        format!("{rated} · {kind} · {minutes}+{increment}")
    }
}

pub fn seek_text(seek: &Seek) -> String {
    terms(seek.rated, &seek.kind, seek.minutes, seek.increment)
}

/// "Bob (1843)", with a word for programs.
pub fn seeker_text(seek: &Seek) -> String {
    let player = Player {
        name: seek.name.clone(),
        rating: seek.rating,
    };
    let computer = if seek.computer { ", computer" } else { "" };
    format!("{}{computer}", player_text(&player))
}

pub fn player_text(player: &Player) -> String {
    match player.rating {
        Some(rating) => format!("{} ({rating})", player.name),
        None => player.name.clone(),
    }
}

pub fn game_text(game: &Game) -> String {
    terms(game.rated, &game.kind, game.minutes, game.increment)
}

/// How a game ended, for the side of this account if it has one.
pub fn ending_text(game: &Game) -> String {
    let Some(End { words, result }) = &game.end else {
        return String::new();
    };
    let winner = match result.as_str() {
        "1-0" => Some(Color::White),
        "0-1" => Some(Color::Black),
        _ => None,
    };
    let outcome = match (winner, game.me) {
        (Some(winner), Some(me)) if winner == me => "You won",
        (Some(_), Some(_)) => "You lost",
        (Some(Color::White), None) => "White won",
        (Some(Color::Black), None) => "Black won",
        (None, _) if result == "1/2-1/2" => "Draw",
        (None, _) => "The game was stopped",
    };
    format!("{outcome}: {words}")
}

/// The name of a server without the port that all of them use.
pub fn host(address: &str) -> &str {
    let address = address.trim();
    address.strip_suffix(":5000").unwrap_or(address)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn seek(number: u32, kind: &str) -> Seek {
        Seek {
            number,
            name: "Bob".to_owned(),
            rating: Some(1843),
            computer: number % 2 == 0,
            guest: false,
            minutes: 5,
            increment: 3,
            rated: true,
            kind: kind.to_owned(),
        }
    }

    #[test]
    fn a_wish_becomes_a_command() {
        let mut wish = Wish::default();
        assert_eq!(wish.command(""), "seek 5 3 u");
        wish.rated = true;
        wish.side = Side::Black;
        assert_eq!(wish.command(" bob "), "match bob 5 3 r black");
        for (kind, there) in KINDS {
            wish.kind = kind.to_string();
            assert!(wish.command("").ends_with(there), "{kind}");
        }
        // A kind that no server knows becomes chess.
        wish.kind = GameKind::Rules(Variant::Horde).to_string();
        assert_eq!(wish.command(""), "seek 5 3 r black");
    }

    #[test]
    fn a_name_is_made_of_letters() {
        assert!(is_name("Ada") && is_name("GuestABCD"));
        for name in [
            "",
            "Bo",
            "Ada 5 0",
            "ada\nresign",
            "a1b2",
            "abcdefghijklmnopqr",
        ] {
            assert!(!is_name(name), "{name:?}");
        }
    }

    #[test]
    fn seeks_say_what_is_offered() {
        assert_eq!(seek_text(&seek(1, "blitz")), "Rated · blitz · 5+3");
        assert_eq!(seek_text(&seek(1, "suicide")), "Rated · Antichess · 5+3");
        assert_eq!(seeker_text(&seek(1, "blitz")), "Bob (1843)");
        assert_eq!(seeker_text(&seek(2, "blitz")), "Bob (1843), computer");
        assert!(can_play(&seek(1, "wild/5")));
        assert!(!can_play(&seek(1, "bughouse")) && !can_play(&seek(1, "losers")));
    }

    #[test]
    fn the_usual_port_is_not_shown() {
        assert_eq!(host(mujrim_ics::FICS), "freechess.org");
        assert_eq!(host(" localhost:5001 "), "localhost:5001");
    }
}
