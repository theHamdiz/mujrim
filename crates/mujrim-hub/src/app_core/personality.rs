//! The ways of playing that Ateed offers besides its own.

use std::path::Path;

/// The option of the engine that chooses one.
pub const OPTION: &str = "Personality";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Personality {
    #[default]
    Ateed,
    Jinn,
    Almas,
    Shaheen,
    Salam,
    Hala,
    Sabik,
}

impl Personality {
    pub const ALL: [Self; 7] = [
        Self::Ateed,
        Self::Jinn,
        Self::Almas,
        Self::Shaheen,
        Self::Salam,
        Self::Hala,
        Self::Sabik,
    ];

    /// The name, as the engine knows it too.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ateed => "Ateed",
            Self::Jinn => "Jinn",
            Self::Almas => "Almas",
            Self::Shaheen => "Shaheen",
            Self::Salam => "Salam",
            Self::Hala => "Hala",
            Self::Sabik => "Sabik",
        }
    }

    /// What its play is like, for somebody who has never heard the name.
    pub const fn about(self) -> &'static str {
        match self {
            Self::Ateed => "Its own play, at full strength",
            Self::Jinn => "Tricky: sets traps",
            Self::Almas => "Brilliant: offers its pieces",
            Self::Shaheen => "Aggressive: hunts the king",
            Self::Salam => "Peaceful: wants a draw",
            Self::Hala => "Subtle: quiet, strong moves",
            Self::Sabik => "Early: moves before you do",
        }
    }

    /// Its picture, a square.
    pub const fn picture(self) -> &'static str {
        match self {
            Self::Ateed => include_str!("../../assets/personalities/ateed.svg"),
            Self::Jinn => include_str!("../../assets/personalities/jinn.svg"),
            Self::Almas => include_str!("../../assets/personalities/almas.svg"),
            Self::Shaheen => include_str!("../../assets/personalities/shaheen.svg"),
            Self::Salam => include_str!("../../assets/personalities/salam.svg"),
            Self::Hala => include_str!("../../assets/personalities/hala.svg"),
            Self::Sabik => include_str!("../../assets/personalities/sabik.svg"),
        }
    }

    /// Who plays under this name in a game: "Jinn (Mujrim Ateed)", or "Mujrim Ateed" alone.
    pub fn of_player(name: &str) -> Option<Self> {
        match name.split_once(" (") {
            Some((first, engine)) if engine.contains("Ateed") => Self::parse(first),
            Some(_) => None,
            None => name.ends_with("Ateed").then_some(Self::Ateed),
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|one| one.name().eq_ignore_ascii_case(name))
    }

    /// Whether the engine in this file can play with one.
    pub fn is_known_to(engine: &str) -> bool {
        Path::new(engine)
            .file_stem()
            .is_some_and(|stem| stem.to_string_lossy().starts_with("mujrim-ateed"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_offers_every_personality_under_the_same_name() {
        let engine = include_str!("../../../mujrim-ateed/src/personality.rs");
        let offered = engine.split("pub const OPTION").nth(1).expect("the option");
        let offered = offered.split(';').next().expect("its text");
        assert!(offered.contains(&format!("name {OPTION} type combo default Ateed")));
        for one in Personality::ALL {
            assert!(offered.contains(&format!("var {}", one.name())), "{one:?}");
            assert_eq!(Personality::parse(one.name()), Some(one));
        }
        assert_eq!(offered.matches("var ").count(), Personality::ALL.len());
    }

    #[test]
    fn every_personality_has_a_square_picture_of_its_own() {
        let mut pictures = std::collections::HashSet::new();
        for one in Personality::ALL {
            let tree = usvg::Tree::from_str(
                one.picture(),
                &usvg::Options::default(),
                &usvg::Resolvers::default(),
            );
            let size = tree.expect("a picture that can be read").size();
            assert_eq!(size.width(), size.height(), "{one:?}");
            assert!(pictures.insert(one.picture()), "{one:?}");
        }
    }

    #[test]
    fn a_player_is_recognised_by_its_name() {
        let of = Personality::of_player;
        assert_eq!(of("Shaheen (Mujrim Ateed)"), Some(Personality::Shaheen));
        assert_eq!(of("Mujrim Ateed"), Some(Personality::Ateed));
        assert_eq!(of("Mujrim Reckless"), None);
        assert_eq!(of("Jinn"), None);
        assert_eq!(of("You"), None);
    }

    #[test]
    fn only_ateed_has_personalities() {
        assert!(Personality::is_known_to("/engines/mujrim-ateed.avx512"));
        assert!(Personality::is_known_to("/engines/mujrim-ateed"));
        assert!(!Personality::is_known_to("/engines/mujrim-v60"));
        assert!(!Personality::is_known_to(""));
    }
}
