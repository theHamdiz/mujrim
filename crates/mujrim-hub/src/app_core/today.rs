//! What to do today: repeat, solve, play, and look at the last game. For the home page and the
//! command line.

use mujrim_study::database::{GameSummary, StudyDatabase};
use mujrim_study::puzzles::Theme;

use super::logic;
use super::practice::Standing;
use super::review::{self, GameReview};
use super::settings::AppSettings;

/// New puzzles for one day.
pub const PUZZLES: u32 = 5;

/// How many of the newest own games are looked through for one without a review.
const RECENT: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Repeat,
    Solve,
    Play,
    Review,
}

impl Task {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Repeat => "repeat",
            Self::Solve => "solve",
            Self::Play => "play",
            Self::Review => "review",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub task: Task,
    pub title: String,
    pub detail: String,
    pub done: bool,
}

/// What the library says about the games of the person here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnGames {
    pub any: bool,
    pub played_today: bool,
    /// The newest one without a whole review.
    pub to_review: Option<GameSummary>,
}

/// The names somebody plays under.
pub fn own_names(settings: &AppSettings) -> Vec<String> {
    let accounts = &settings.accounts;
    let mut names = [
        "You",
        settings.own_name(),
        &accounts.lichess,
        &accounts.chess_com,
    ]
    .map(|name| name.trim().to_lowercase())
    .to_vec();
    names.retain(|name| !name.is_empty());
    names.sort_unstable();
    names.dedup();
    names
}

/// All that [`OwnGames`] depend on. As long as it is the same, they need not be looked for again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    library: u64,
    reviews: u64,
    names: Vec<String>,
    day: u64,
}

impl Source {
    pub fn of(library: &StudyDatabase, names: Vec<String>, day: u64) -> Self {
        Self {
            library: library.version(),
            reviews: review::saved(),
            names,
            day,
        }
    }

    pub fn find(&self, library: &StudyDatabase) -> OwnGames {
        let own = |name: &str| {
            let lower = || name.trim().chars().flat_map(char::to_lowercase);
            self.names.iter().any(|known| lower().eq(known.chars()))
        };
        let mut games: Vec<_> = library
            .games()
            .filter(|(_, game)| own(&game.white) || own(&game.black))
            .collect();
        games.sort_by(|(_, one), (_, other)| logic::newer(one, other));
        let date = logic::pgn_date(self.day);
        let to_review = games.iter().take(RECENT);
        OwnGames {
            any: !games.is_empty(),
            played_today: games.iter().any(|(_, game)| game.date == date),
            to_review: to_review
                .copied()
                .find(|(id, _)| wants_review(library, id))
                .map(|(id, metadata)| GameSummary {
                    id: id.to_owned(),
                    metadata: metadata.clone(),
                }),
        }
    }
}

/// A game that cannot be read has nothing to review.
fn wants_review(library: &StudyDatabase, id: &str) -> bool {
    library.load_game(id).is_ok_and(|game| {
        let moves = game.moves.len();
        let done =
            GameReview::load(&game.initial_fen, &game.moves).map_or(0, |review| review.done(moves));
        done < moves
    })
}

/// The steps of the day. `again` is how many puzzles return today.
pub fn steps(again: usize, standing: &Standing, games: &OwnGames) -> Vec<Step> {
    let mut steps = Vec::with_capacity(4);
    if again > 0 {
        let (count, which) = match again {
            1 => ("1 puzzle".to_owned(), "It comes"),
            more => (format!("{more} puzzles"), "They come"),
        };
        steps.push(Step {
            task: Task::Repeat,
            title: format!("Repeat {count}"),
            detail: format!("{which} back today."),
            done: false,
        });
    }
    let solved = standing.solved_today;
    steps.push(Step {
        task: Task::Solve,
        title: format!("Solve {PUZZLES} puzzles"),
        detail: match (solved, standing.weak.first()) {
            (0, Some(weak)) => format!("Your weak spot: {}.", Theme::name(*weak)),
            (0, None) => "They fit your rating.".to_owned(),
            (solved, _) => format!("{} of {PUZZLES} solved.", solved.min(PUZZLES)),
        },
        done: solved >= PUZZLES,
    });
    steps.push(Step {
        task: Task::Play,
        title: "Play a game".to_owned(),
        detail: if games.played_today {
            "Played today."
        } else {
            "Against an engine or a friend."
        }
        .to_owned(),
        done: games.played_today,
    });
    if games.any {
        steps.push(Step {
            task: Task::Review,
            title: "Review your last game".to_owned(),
            detail: games.to_review.as_ref().map_or_else(
                || "All reviewed.".to_owned(),
                |game| {
                    let name = logic::saved_player_name;
                    format!(
                        "{} – {}",
                        name(&game.metadata.white),
                        name(&game.metadata.black)
                    )
                },
            ),
            done: games.to_review.is_none(),
        });
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(steps: &[Step]) -> Vec<(&str, bool)> {
        steps
            .iter()
            .map(|step| (step.title.as_str(), step.done))
            .collect()
    }

    #[test]
    fn a_new_day_begins_with_what_returns() {
        let steps = steps(2, &Standing::default(), &OwnGames::default());
        assert_eq!(
            titles(&steps),
            [
                ("Repeat 2 puzzles", false),
                ("Solve 5 puzzles", false),
                ("Play a game", false)
            ]
        );
    }

    #[test]
    fn what_is_done_is_ticked() {
        let standing = Standing {
            solved_today: 7,
            ..Standing::default()
        };
        let games = OwnGames {
            any: true,
            played_today: true,
            to_review: None,
        };
        let steps = steps(0, &standing, &games);
        assert!(steps.iter().all(|step| step.done), "{steps:?}");
        assert_eq!(steps[0].detail, "5 of 5 solved.");
        assert_eq!(steps[2].detail, "All reviewed.");
    }

    #[test]
    fn games_are_known_by_every_name_of_their_player() {
        let mut settings = AppSettings {
            player_name: "Ada".to_owned(),
            ..AppSettings::default()
        };
        settings.accounts.lichess = "Ada_L".to_owned();
        assert_eq!(own_names(&settings), ["ada", "ada_l", "you"]);
    }

    #[test]
    fn own_games_are_looked_for_again_only_after_a_change() {
        let path = crate::app_core::storage::data_dir().join("own");
        let mut library = StudyDatabase::open(&path).expect("a library");
        let names = vec!["ada".to_owned()];
        let source = |library: &StudyDatabase| Source::of(library, names.clone(), 20_000);
        let empty = source(&library);
        assert_eq!(empty, source(&library));
        assert!(!empty.find(&library).any);
        let start = mujrim_study::opening::START_FEN;
        let moves = ["e2e4", "e7e5"].map(str::to_owned);
        for white in ["Bo", " ADA"] {
            let game = logic::current_game_record(white, "Cy", "", "", start, &moves, "1-0");
            logic::save_game(&mut library, &game).expect("a saved game");
        }
        let full = source(&library);
        assert_ne!(empty, full);
        let found = full.find(&library);
        assert!(found.any && !found.played_today);
        let to_review = found.to_review.expect("not looked at yet");
        assert_eq!(to_review.metadata.white.trim(), "ADA");
        library.delete_game(&to_review.id).expect("deleted");
        assert_ne!(full, source(&library));
        let again = source(&library);
        GameReview::default().save(start, &moves).expect("saved");
        assert_ne!(again, source(&library), "a review can end the wait");
    }
}
