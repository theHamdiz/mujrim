//! What was chosen last on the screens, so that the app opens again as it was left.

use std::path::Path;

use mujrim_study::puzzles::{self, Theme};
use mujrim_study::tournament::TournamentFormat;
use updater::games::Site;

use super::engine::{GameMode, PlayerConfig};
use super::game_kind::GameKind;
use super::lichess::{BotPlan, Wish};
use super::music::Tune;
use super::openings::{Offered, Shown};
use super::play_clock::PlayTime;
use super::players::Amount;
use super::practice::{Choice, Level};
use super::review::Pace;
use super::servers;
use super::share::{Format, Tempo};
use super::table_clock;
use super::tournament_setup::{SavedSetup, TournamentSetup};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LastChoices {
    pub mode: String,
    pub white: String,
    /// Empty until somebody has chosen.
    pub black: String,
    pub event: String,
    pub event_format: usize,
    pub review_pace: usize,
    /// How many of its best moves an engine shows on the analysis board.
    pub analysis_lines: i32,
    pub prepare_black: bool,
    pub event_details_open: bool,
    /// Whether the desktop was light, so that the next start has its colours at once.
    pub system_light: bool,
    /// The inner size of the window before any scaling, and whether it filled the screen.
    pub window: (f64, f64),
    pub maximized: bool,
    /// The rules of the next game, and the position of Chess960 if it is to be a certain one.
    pub game_kind: String,
    pub chess960_number: String,
    pub event_setup: Option<SavedSetup>,
    /// Names of the theme and the opening that new puzzles are about. Empty for any.
    pub puzzle_theme: String,
    pub puzzle_opening: String,
    pub puzzle_level: usize,
    /// Which openings Repertoire lists, and whose gambits.
    pub openings_shown: Shown,
    pub gambits_offered: Offered,
    /// Whether the explorer counts the own games in place of those on Lichess.
    pub explore_own: bool,
    /// Whether the next course file is for everyone with Mujrim, not for one student.
    pub course_for_everyone: bool,
    /// Where the next opponent plays, and how many games are fetched.
    pub player_site: Site,
    pub player_amount: Amount,
    /// The list whose moves are shown while a line is prepared. Empty for none.
    pub player_list: String,
    /// The clock for a real board, and the last ratings that were compared.
    pub table_time: PlayTime,
    pub ratings: (String, String),
    pub rating_pace: table_clock::Pace,
    /// What is made of a game to share it.
    pub share_format: Format,
    pub share_tempo: Tempo,
    /// What is heard in a video: the pieces, and music if there is any.
    pub share_pieces: bool,
    pub share_music: Option<Tune>,
    /// The account that plays on Lichess, the last game it asked for, and how each bot plays.
    pub lichess_account: String,
    pub lichess_wish: Wish,
    pub lichess_bots: Vec<BotPlan>,
    /// The chess server, the name there, and the last game that was asked for.
    pub server: String,
    pub server_name: String,
    pub server_wish: servers::Wish,
}

impl Default for LastChoices {
    fn default() -> Self {
        Self {
            mode: GameMode::HumanVsEngine.encode().to_owned(),
            white: PlayerConfig::Human.encode(),
            black: String::new(),
            event: "Mujrim Tournament".to_owned(),
            event_format: 0,
            review_pace: index_of(&Pace::ALL, Pace::default()),
            analysis_lines: 3,
            prepare_black: false,
            event_details_open: true,
            system_light: false,
            window: (1280.0, 850.0),
            maximized: false,
            game_kind: GameKind::default().to_string(),
            chess960_number: String::new(),
            event_setup: None,
            puzzle_theme: String::new(),
            puzzle_opening: String::new(),
            puzzle_level: index_of(&Level::ALL, Level::default()),
            openings_shown: Shown::default(),
            gambits_offered: Offered::default(),
            explore_own: false,
            course_for_everyone: false,
            player_site: Site::default(),
            player_amount: Amount::default(),
            player_list: String::new(),
            table_time: PlayTime::FivePlusThree,
            ratings: ("1500".to_owned(), "1600".to_owned()),
            rating_pace: table_clock::Pace::default(),
            share_format: Format::default(),
            share_tempo: Tempo::default(),
            share_pieces: true,
            share_music: None,
            lichess_account: String::new(),
            lichess_wish: Wish::default(),
            lichess_bots: Vec::new(),
            server: mujrim_ics::FICS.to_owned(),
            server_name: String::new(),
            server_wish: servers::Wish::default(),
        }
    }
}

pub const FORMATS: [TournamentFormat; 4] = [
    TournamentFormat::RoundRobin,
    TournamentFormat::DoubleRoundRobin,
    TournamentFormat::Swiss,
    TournamentFormat::Knockout,
];

fn index_of<T: Copy + PartialEq>(all: &[T], one: T) -> usize {
    all.iter().position(|other| *other == one).unwrap_or(0)
}

impl LastChoices {
    /// Who plays, unless an engine is gone or nobody has chosen yet.
    pub fn players(&self) -> Option<(GameMode, PlayerConfig, PlayerConfig)> {
        if self.black.is_empty() {
            return None;
        }
        let (white, black) = (
            PlayerConfig::decode(&self.white),
            PlayerConfig::decode(&self.black),
        );
        let is_here = |player: &PlayerConfig| match player {
            PlayerConfig::External { path, .. } => Path::new(path).is_file(),
            _ => true,
        };
        (is_here(&white) && is_here(&black)).then(|| (GameMode::decode(&self.mode), white, black))
    }

    pub fn set_players(&mut self, mode: GameMode, white: &PlayerConfig, black: &PlayerConfig) {
        mode.encode().clone_into(&mut self.mode);
        self.white = white.encode();
        self.black = black.encode();
    }

    pub fn tournament(&self) -> TournamentSetup {
        let mut setup = TournamentSetup::default();
        if let Some(saved) = &self.event_setup {
            saved.apply(&mut setup);
        }
        setup.format = FORMATS.get(self.event_format).copied().unwrap_or_default();
        setup
    }

    pub fn set_tournament(&mut self, setup: &TournamentSetup) {
        self.event_format = index_of(&FORMATS, setup.format);
        self.event_setup = Some(SavedSetup::from(setup));
    }

    pub fn pace(&self) -> Pace {
        Pace::ALL.get(self.review_pace).copied().unwrap_or_default()
    }

    pub fn set_pace(&mut self, pace: Pace) {
        self.review_pace = index_of(&Pace::ALL, pace);
    }

    pub fn puzzles(&self) -> Choice {
        let openings = puzzles::bundled().openings();
        Choice {
            theme: Theme::named(&self.puzzle_theme),
            opening: openings
                .iter()
                .position(|name| *name == self.puzzle_opening)
                .and_then(|place| u16::try_from(place).ok()),
            level: Level::ALL
                .get(self.puzzle_level)
                .copied()
                .unwrap_or_default(),
        }
    }

    pub fn set_puzzles(&mut self, choice: Choice) {
        self.puzzle_theme = choice.theme.map_or("", Theme::name).to_owned();
        self.puzzle_opening = choice.opening_name().unwrap_or_default().to_owned();
        self.puzzle_level = index_of(&Level::ALL, choice.level);
    }

    /// The size for the window, never one that no screen has.
    pub fn window_size(&self) -> (f64, f64) {
        let sane = |value: f64, least: f64, most: f64| {
            if value.is_finite() {
                value.clamp(least, most)
            } else {
                least
            }
        };
        (
            sane(self.window.0, 340.0, 16_000.0),
            sane(self.window.1, 480.0, 16_000.0),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::uci_process::ExternalEngineProtocol;

    #[test]
    fn choices_come_back_from_their_text() {
        let mut choices = LastChoices::default();
        assert!(choices.players().is_none());
        choices.set_players(
            GameMode::HumanVsHuman,
            &PlayerConfig::Human,
            &PlayerConfig::Human,
        );
        let setup = TournamentSetup {
            format: TournamentFormat::Swiss,
            swiss_rounds: 7,
            adjudicate: false,
            site: "Cairo".to_owned(),
            ..TournamentSetup::default()
        };
        choices.set_tournament(&setup);
        choices.set_pace(Pace::ALL[2]);
        let text = toml::to_string(&choices).expect("text");
        let again: LastChoices = toml::from_str(&text).expect("choices");
        assert_eq!(again, choices);
        assert_eq!(
            again.players().map(|players| players.0),
            Some(GameMode::HumanVsHuman)
        );
        let setup = again.tournament();
        assert_eq!(
            (setup.format, setup.swiss_rounds),
            (TournamentFormat::Swiss, 7)
        );
        assert!(!setup.adjudicate);
        assert_eq!(again.pace(), Pace::ALL[2]);
    }

    #[test]
    fn an_engine_that_is_gone_is_not_offered_again() {
        let mut choices = LastChoices::default();
        let gone = PlayerConfig::engine("/gone/engine", ExternalEngineProtocol::Uci);
        choices.set_players(GameMode::HumanVsEngine, &PlayerConfig::Human, &gone);
        assert!(choices.players().is_none());
    }

    #[test]
    fn a_broken_size_opens_a_usable_window() {
        let choices = LastChoices {
            window: (f64::NAN, 3.0),
            ..LastChoices::default()
        };
        assert_eq!(choices.window_size(), (340.0, 480.0));
    }
}
