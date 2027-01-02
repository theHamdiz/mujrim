//! The parts of the app that can be switched off. Each one is shown unless it is hidden in the
//! options; only Develop, which is for those who train the engine, begins hidden.

use std::collections::BTreeSet;

use super::settings::{Screen, StudyTab};

/// Where a part is found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Pages,
    Home,
    Learn,
    Board,
    Words,
}

impl Area {
    pub const ALL: [Self; 5] = [
        Self::Pages,
        Self::Home,
        Self::Learn,
        Self::Board,
        Self::Words,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pages => "In the navigation",
            Self::Home => "On Home",
            Self::Learn => "On Learn",
            Self::Board => "Around the board",
            Self::Words => "Moves in words",
        }
    }
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Feature {
    Lichess,
    Servers,
    Tournaments,
    Bots,
    Learn,
    Repertoire,
    Analysis,
    Review,
    Opponents,
    Tools,
    Develop,
    MusicKey,
    LightKey,
    Today,
    OwnGames,
    NextOpponent,
    Endings,
    Studies,
    Courses,
    EvalBar,
    ScoreGraph,
    BestMove,
    Signs,
    OpeningNames,
    GameFiles,
    PlainWords,
    LastMove,
    Outcome,
    Position,
    EnginePlan,
    Coach,
    Principles,
    GameRating,
}

impl Feature {
    pub const ALL: [Self; 33] = [
        Self::Lichess,
        Self::Servers,
        Self::Tournaments,
        Self::Bots,
        Self::Learn,
        Self::Repertoire,
        Self::Analysis,
        Self::Review,
        Self::Opponents,
        Self::Tools,
        Self::Develop,
        Self::MusicKey,
        Self::LightKey,
        Self::Today,
        Self::OwnGames,
        Self::NextOpponent,
        Self::Endings,
        Self::Studies,
        Self::Courses,
        Self::EvalBar,
        Self::ScoreGraph,
        Self::BestMove,
        Self::Signs,
        Self::OpeningNames,
        Self::GameFiles,
        Self::PlainWords,
        Self::LastMove,
        Self::Outcome,
        Self::Position,
        Self::EnginePlan,
        Self::Coach,
        Self::Principles,
        Self::GameRating,
    ];

    /// The part that leads to `screen`. Home, the board, the options and About always stay.
    pub const fn of(screen: Screen) -> Option<Self> {
        Some(match screen {
            Screen::Lichess => Self::Lichess,
            Screen::Servers => Self::Servers,
            Screen::Tournaments => Self::Tournaments,
            Screen::Bots => Self::Bots,
            Screen::Learn => Self::Learn,
            Screen::Repertoire => Self::Repertoire,
            Screen::Analysis => Self::Analysis,
            Screen::Review => Self::Review,
            Screen::Players => Self::Opponents,
            Screen::Tools => Self::Tools,
            Screen::Ateed => Self::Develop,
            Screen::Home | Screen::Play | Screen::About => return None,
        })
    }

    /// The part that is a page of Learn. Its puzzles always stay.
    pub const fn of_learn(page: StudyTab) -> Option<Self> {
        Some(match page {
            StudyTab::Learn => return None,
            StudyTab::Endings => Self::Endings,
            StudyTab::Studies => Self::Studies,
            StudyTab::Courses => Self::Courses,
        })
    }

    pub const fn area(self) -> Area {
        match self {
            Self::Lichess
            | Self::Servers
            | Self::Tournaments
            | Self::Bots
            | Self::Learn
            | Self::Repertoire
            | Self::Analysis
            | Self::Review
            | Self::Opponents
            | Self::Tools
            | Self::Develop
            | Self::MusicKey
            | Self::LightKey => Area::Pages,
            Self::Today | Self::OwnGames | Self::NextOpponent => Area::Home,
            Self::Endings | Self::Studies | Self::Courses => Area::Learn,
            Self::EvalBar
            | Self::ScoreGraph
            | Self::BestMove
            | Self::Signs
            | Self::OpeningNames
            | Self::GameFiles => Area::Board,
            Self::PlainWords
            | Self::LastMove
            | Self::Outcome
            | Self::Position
            | Self::EnginePlan
            | Self::Coach
            | Self::Principles
            | Self::GameRating => Area::Words,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lichess => "Lichess",
            Self::Servers => "Servers: FICS and its relatives",
            Self::Tournaments => "Tournaments",
            Self::Bots => "Bots that play like people",
            Self::Learn => "Learn",
            Self::Repertoire => "Repertoire",
            Self::Analysis => "Analysis",
            Self::Review => "Review",
            Self::Opponents => "Opponents",
            Self::Tools => "Tools",
            Self::Develop => "Develop: train and test engines",
            Self::MusicKey => "Music on and off",
            Self::LightKey => "Dark and light",
            Self::Today => "The plan for today",
            Self::OwnGames => "Lessons from your games",
            Self::NextOpponent => "Beat your next opponent",
            Self::Endings => "Endings",
            Self::Studies => "Studies",
            Self::Courses => "Courses",
            Self::EvalBar => "Score bar",
            Self::ScoreGraph => "Score graph",
            Self::BestMove => "Best move in large letters",
            Self::Signs => "Signs on moves (! and ?)",
            Self::OpeningNames => "Name of the opening",
            Self::GameFiles => "Import and export",
            Self::PlainWords => "Explanations in plain words",
            Self::LastMove => "What the last move does",
            Self::Outcome => "What it leads to in the end",
            Self::Position => "What stands out now",
            Self::EnginePlan => "What the engine plans",
            Self::Coach => "The coach in a review",
            Self::Principles => "Principles that were broken",
            Self::GameRating => "A rating for one game",
        }
    }
}

/// What is hidden until somebody asks for it.
pub fn hidden_at_first() -> BTreeSet<Feature> {
    BTreeSet::from([Feature::Develop])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_is_listed_once_and_has_a_name_of_its_own() {
        let parts = BTreeSet::from(Feature::ALL);
        assert_eq!(parts.len(), Feature::ALL.len());
        let names: BTreeSet<_> = Feature::ALL.map(Feature::label).into();
        assert_eq!(names.len(), Feature::ALL.len());
        assert!(Feature::ALL.is_sorted_by_key(|part| part.area() as u8));
    }

    #[test]
    fn pages_are_called_what_the_navigation_calls_them() {
        for screen in Screen::ALL {
            if let Some(page) = Feature::of(screen) {
                assert!(page.label().starts_with(screen.label()), "{screen:?}");
            }
        }
    }
}
