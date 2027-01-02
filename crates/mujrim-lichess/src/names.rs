//! The words that Lichess uses for a few things, as types.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use types::{Color, Variant};

macro_rules! names {
    ($(#[$about:meta])* $name:ident { $($(#[$note:meta])* $item:ident = $text:literal,)+ }) => {
        $(#[$about])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$note])* #[serde(rename = $text)] $item,)+
        }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$item),+];

            /// The name as Lichess writes it.
            pub const fn name(self) -> &'static str {
                match self {
                    $(Self::$item => $text,)+
                }
            }

            pub fn from_name(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|item| item.name() == name)
            }
        }
    };
}

names! {
    /// The two doors to a game: one for people, who play without help, and one for bots.
    Api {
        Board = "board",
        Bot = "bot",
    }
}

names! {
    /// What a token allows.
    Scope {
        PlayBoard = "board:play",
        PlayBot = "bot:play",
        ReadChallenges = "challenge:read",
        WriteChallenges = "challenge:write",
    }
}

impl Scope {
    /// What a person needs to play from the app.
    pub const PERSON: [Self; 3] = [Self::PlayBoard, Self::ReadChallenges, Self::WriteChallenges];
    /// What a bot needs.
    pub const BOT: [Self; 3] = [Self::PlayBot, Self::ReadChallenges, Self::WriteChallenges];
}

names! {
    Speed {
        UltraBullet = "ultraBullet",
        Bullet = "bullet",
        Blitz = "blitz",
        Rapid = "rapid",
        Classical = "classical",
        Correspondence = "correspondence",
    }
}

names! {
    /// The rules of a game.
    Ruleset {
        Standard = "standard",
        Chess960 = "chess960",
        FromPosition = "fromPosition",
        Crazyhouse = "crazyhouse",
        KingOfTheHill = "kingOfTheHill",
        ThreeCheck = "threeCheck",
        Antichess = "antichess",
        Atomic = "atomic",
        Horde = "horde",
        RacingKings = "racingKings",
    }
}

impl Ruleset {
    pub fn variant(self) -> Variant {
        self.name()
            .parse()
            .expect("the app knows every name of Lichess")
    }
}

names! {
    /// Why a challenge is declined.
    Reason {
        Generic = "generic",
        Later = "later",
        TooFast = "tooFast",
        TooSlow = "tooSlow",
        TimeControl = "timeControl",
        Rated = "rated",
        Casual = "casual",
        Standard = "standard",
        Variant = "variant",
        NoBot = "noBot",
        OnlyBot = "onlyBot",
    }
}

names! {
    Status {
        Created = "created",
        Started = "started",
        Aborted = "aborted",
        Mate = "mate",
        Resign = "resign",
        Stalemate = "stalemate",
        /// A player left.
        Timeout = "timeout",
        Draw = "draw",
        OutOfTime = "outoftime",
        Cheat = "cheat",
        NoStart = "noStart",
        UnknownFinish = "unknownFinish",
        InsufficientMaterial = "insufficientMaterialClaim",
        VariantEnd = "variantEnd",
    }
}

impl Status {
    pub const fn is_over(self) -> bool {
        !matches!(self, Self::Created | Self::Started)
    }
}

names! {
    /// Who reads a message in a game.
    Room {
        Player = "player",
        Spectator = "spectator",
    }
}

pub const fn color_name(color: Color) -> &'static str {
    match color {
        Color::White => "white",
        Color::Black => "black",
    }
}

/// Reads a value, or nothing where Lichess has a new word for it.
pub fn known<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    source: D,
) -> Result<Option<T>, D::Error> {
    let value = serde_json::Value::deserialize(source)?;
    Ok(serde_json::from_value(value).ok())
}

/// Reads `{"key": "atomic", …}`.
pub fn ruleset<'de, D: Deserializer<'de>>(source: D) -> Result<Option<Ruleset>, D::Error> {
    let value = serde_json::Value::deserialize(source)?;
    Ok(value["key"].as_str().and_then(Ruleset::from_name))
}

pub fn color<'de, D: Deserializer<'de>>(source: D) -> Result<Option<Color>, D::Error> {
    let value = serde_json::Value::deserialize(source)?;
    Ok(match value.as_str() {
        Some("white") => Some(Color::White),
        Some("black") => Some(Color::Black),
        _ => None,
    })
}

/// Lichess answers with reasons in small letters.
pub fn reason<'de, D: Deserializer<'de>>(source: D) -> Result<Option<Reason>, D::Error> {
    let value = serde_json::Value::deserialize(source)?;
    Ok(value.as_str().and_then(|name| {
        let same = |reason: &&Reason| reason.name().eq_ignore_ascii_case(name);
        Reason::ALL.iter().find(same).copied()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_ruleset_is_one_the_app_knows() {
        for &ruleset in Ruleset::ALL {
            let plain = matches!(
                ruleset,
                Ruleset::Standard | Ruleset::Chess960 | Ruleset::FromPosition
            );
            assert_eq!(ruleset.variant() == Variant::Standard, plain, "{ruleset:?}");
            assert_eq!(Ruleset::from_name(ruleset.name()), Some(ruleset));
        }
    }

    #[test]
    fn names_are_written_as_lichess_has_them() {
        let text = serde_json::to_string(&[Speed::UltraBullet, Speed::Rapid]).unwrap();
        assert_eq!(text, r#"["ultraBullet","rapid"]"#);
        assert!(Status::NoStart.is_over() && !Status::Created.is_over());
    }
}
