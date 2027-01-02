//! Pictures, animations and videos of a game, to be shared with others.
//!
//! [`studio`] draws the board at any moment of a game. The other parts put its pictures together
//! and hand the result on.

pub mod animation;
pub mod give;
pub mod sheet;
pub mod soundtrack;
pub mod studio;
pub mod video;

use std::fmt::{Display, Formatter};
use std::path::Path;

use mujrim_study::annotation::MoveAnnotation;
use mujrim_study::pgn::{resolve_uci, uci_to_san};
use types::{Board, Color};

use super::acclaim;
use super::audio::SoundTheme;
use super::logic;
use super::motion::{AnimPace, Manner, MoveSlide, move_slide};
use super::music::Tune;
use super::settings::{CaptureAnimStyle, PieceAnimStyle};
use studio::{Look, Studio};

/// What is made of a game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Format {
    #[default]
    Gif,
    Video,
    /// The position at the end.
    Picture,
}

impl Format {
    pub const ALL: [Self; 3] = [Self::Gif, Self::Video, Self::Picture];

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::Video => "mp4",
            Self::Picture => "png",
        }
    }

    /// The side of a square in pixels. Ten squares high, a video has the shape that fills most of
    /// a phone in feeds.
    pub const fn square(self) -> u32 {
        match self {
            Self::Gif => 60,
            Self::Video | Self::Picture => 135,
        }
    }
}

impl Display for Format {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Gif => "GIF",
            Self::Video => "Video",
            Self::Picture => "Last position",
        })
    }
}

/// How long each move is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Tempo {
    Fast,
    #[default]
    Normal,
    Slow,
}

impl Tempo {
    pub const ALL: [Self; 3] = [Self::Fast, Self::Normal, Self::Slow];

    pub const fn millis(self) -> u32 {
        match self {
            Self::Fast => 600,
            Self::Normal => 1_100,
            Self::Slow => 2_000,
        }
    }
}

impl Display for Tempo {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Fast => "Fast",
            Self::Normal => "Normal",
            Self::Slow => "Slow",
        })
    }
}

/// What is heard in a video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sound {
    /// The sounds of the pieces.
    pub moves: Option<SoundTheme>,
    pub music: Option<Tune>,
}

/// A game as it was played on a board, before it is checked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Played {
    pub start: String,
    pub moves: Vec<String>,
    pub verdicts: Vec<Option<MoveAnnotation>>,
    pub white: String,
    pub black: String,
    /// The result as PGN writes it, if it is known.
    pub result: String,
}

/// One move of the game and the position after it.
#[derive(Clone, Debug)]
pub struct Step {
    pub board: Board,
    pub slide: MoveSlide,
    /// The move with its number, as in "14… Nxe5".
    pub label: String,
    pub verdict: Option<MoveAnnotation>,
}

/// A game that can be drawn.
#[derive(Clone, Debug)]
pub struct Film {
    pub start: Board,
    pub steps: Vec<Step>,
    pub white: String,
    pub black: String,
    pub opening: String,
    /// The points of White and Black, if the game has ended.
    pub points: Option<[&'static str; 2]>,
    /// How the game ended, in a few words.
    pub ending: String,
}

/// The pieces slide, and what is taken goes at once: both can be seen at any size.
pub const MANNER: Manner = Manner {
    pace: AnimPace::Normal,
    piece: PieceAnimStyle::Slide,
    capture: CaptureAnimStyle::Instant,
};

impl Step {
    /// Milliseconds until the piece stands on its square.
    pub fn arrives(&self) -> f64 {
        let moment = |millis: f64| self.slide.moment(MANNER, millis).landed.is_some();
        (0..200)
            .map(|step| f64::from(step) * 5.0)
            .find(|millis| moment(*millis))
            .unwrap_or(0.0)
    }

    /// Milliseconds until nothing moves any more.
    pub fn lasts(&self) -> f64 {
        let seal = self.verdict.map_or(0.0, |_| self.arrives() + SEAL_GROWS);
        if self.slide.mate {
            return self.arrives() + acclaim::KING_HITS + 600.0 + SEAL_GROWS;
        }
        self.slide.lasts(MANNER).max(seal)
    }
}

/// How long a seal takes to come up.
pub const SEAL_GROWS: f64 = 320.0;

impl Film {
    pub fn new(played: Played) -> Result<Self, String> {
        types::init();
        let start = Board::from_fen(&played.start)?;
        let mut board = start.clone();
        let mut steps = Vec::with_capacity(played.moves.len());
        for (index, uci) in played.moves.iter().enumerate() {
            let wrong = || format!("invalid move {}: {uci}", index + 1);
            let mv = resolve_uci(&board, uci).ok_or_else(wrong)?;
            let slide = move_slide(&board, mv).ok_or_else(wrong)?;
            let number = board.fullmove_number;
            let dots = if board.side_to_move == Color::White {
                "."
            } else {
                "…"
            };
            let label = format!("{number}{dots} {}", uci_to_san(&board, uci));
            board.make_move(mv);
            steps.push(Step {
                board: board.clone(),
                slide,
                label,
                verdict: played.verdicts.get(index).copied().flatten(),
            });
        }
        let (points, ending) = ended(&board, &played.result);
        Ok(Self {
            opening: mujrim_study::names::of_game(&played.start, &played.moves)
                .map(|named| named.name.to_owned())
                .unwrap_or_default(),
            start,
            steps,
            white: played.white,
            black: played.black,
            points,
            ending,
        })
    }
}

/// The points of both sides and the words for the end of a game.
fn ended(board: &Board, result: &str) -> (Option<[&'static str; 2]>, String) {
    const WHITE: [&str; 2] = ["1", "0"];
    const BLACK: [&str; 2] = ["0", "1"];
    const DRAW: [&str; 2] = ["½", "½"];
    if let Some((result, words)) = logic::ending(board) {
        let points = match result {
            "1-0" => WHITE,
            "0-1" => BLACK,
            _ => DRAW,
        };
        return (Some(points), words);
    }
    match result {
        "1-0" => (Some(WHITE), "White wins".to_owned()),
        "0-1" => (Some(BLACK), "Black wins".to_owned()),
        "1/2-1/2" => (Some(DRAW), "Draw".to_owned()),
        _ => (None, String::new()),
    }
}

/// A picture of the film: what it shows and for how many pictures it stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shot {
    /// The number of moves played, the one that is under way included.
    pub ply: usize,
    /// How many pictures after the move began.
    pub after: u32,
    pub stays: u32,
}

/// How long the first and the last position are shown.
const OPENS: u32 = 1_000;
const CLOSES: u32 = 3_500;

/// Cuts the film into shots for `rate` pictures a second. Where nothing moves, one shot stays.
pub fn cut(film: &Film, tempo: Tempo, rate: u32) -> Vec<Shot> {
    let pictures = |millis: u32| (millis * rate).div_ceil(1_000).max(1);
    let mut shots = vec![Shot {
        ply: 0,
        after: 0,
        stays: pictures(OPENS),
    }];
    for (index, step) in film.steps.iter().enumerate() {
        let ply = index + 1;
        let moving = pictures(step.lasts().ceil() as u32);
        shots.extend((1..moving).map(|after| Shot {
            ply,
            after,
            stays: 1,
        }));
        let rest = if ply == film.steps.len() {
            pictures(CLOSES)
        } else {
            (pictures(tempo.millis()) + 1).saturating_sub(moving).max(1)
        };
        shots.push(Shot {
            ply,
            after: moving,
            stays: rest,
        });
    }
    shots
}

/// Tells how far the work is, from 0 to 1. False stops it.
pub type Progress<'a> = &'a mut dyn FnMut(f32) -> bool;

/// What a stopped piece of work says.
pub const STOPPED: &str = "Stopped.";

/// Everything that is chosen about a file to share.
#[derive(Clone, Debug)]
pub struct Order {
    pub format: Format,
    pub tempo: Tempo,
    pub sound: Sound,
    pub look: Look,
}

/// Makes the file at `path`. It appears there only when it is complete.
pub fn make(film: &Film, order: &Order, path: &Path, progress: Progress<'_>) -> Result<(), String> {
    let mut studio = Studio::new(film, order.look.clone(), order.format.square())?;
    // The ending tells other programs what the file is, so it stays at the end.
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let partial = path.with_file_name(format!("partial-{name}"));
    let made = match order.format {
        Format::Picture => studio.portrait().and_then(|png| {
            std::fs::write(&partial, png).map_err(|error| format!("could not be written: {error}"))
        }),
        Format::Gif => animation::write(film, &mut studio, order.tempo, &partial, progress),
        Format::Video => video::write(film, &mut studio, order, &partial, progress),
    };
    let moved = made.and_then(|()| {
        std::fs::rename(&partial, path).map_err(|error| format!("could not be written: {error}"))
    });
    if moved.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    moved
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use mujrim_study::opening::START_FEN;

    /// The shortest mate, with a verdict on its worst move.
    pub fn fools_mate() -> Played {
        Played {
            start: START_FEN.to_owned(),
            moves: ["f2f3", "e7e5", "g2g4", "d8h4"].map(str::to_owned).into(),
            verdicts: vec![None, None, Some(MoveAnnotation::Blunder), None],
            white: "Ada".to_owned(),
            black: "Bo & <Cy>".to_owned(),
            result: "0-1".to_owned(),
        }
    }

    #[test]
    fn a_film_knows_its_moves_and_how_it_ends() {
        let film = Film::new(fools_mate()).expect("a game");
        let labels: Vec<_> = film.steps.iter().map(|step| &step.label[..]).collect();
        assert_eq!(labels, ["1. f3", "1… e5", "2. g4", "2… Qh4#"]);
        assert_eq!(film.points, Some(["0", "1"]));
        assert_eq!(film.ending, "Black wins by checkmate");
        assert!(film.steps[3].slide.mate);
        assert_eq!(film.steps[2].verdict, Some(MoveAnnotation::Blunder));
    }

    #[test]
    fn a_wrong_move_is_named() {
        let mut played = fools_mate();
        played.moves[1] = "e7e4".to_owned();
        assert_eq!(
            Film::new(played).expect_err("illegal"),
            "invalid move 2: e7e4"
        );
        let nowhere = Played::default();
        assert!(Film::new(nowhere).is_err());
    }

    #[test]
    fn a_game_without_a_result_says_nothing_about_it() {
        let mut played = fools_mate();
        played.moves.truncate(2);
        played.result = "*".to_owned();
        let film = Film::new(played.clone()).expect("a game");
        assert_eq!((film.points, &film.ending[..]), (None, ""));
        played.result = "1/2-1/2".to_owned();
        let film = Film::new(played).expect("a game");
        assert_eq!(film.points, Some(["½", "½"]));
    }

    #[test]
    fn every_move_gets_its_time_and_the_mate_a_long_look() {
        let film = Film::new(fools_mate()).expect("a game");
        let rate = 25;
        for tempo in Tempo::ALL {
            let shots = cut(&film, tempo, rate);
            let stays = |ply: usize| -> u32 {
                let of = shots.iter().filter(|shot| shot.ply == ply);
                of.map(|shot| shot.stays).sum()
            };
            assert_eq!(stays(0), rate);
            let least = tempo.millis() * rate / 1_000;
            assert!(stays(1) >= least, "{tempo}: {} of {least}", stays(1));
            assert!(stays(4) >= 3 * rate);
            // No picture is drawn twice.
            let mut seen: Vec<_> = shots.iter().map(|shot| (shot.ply, shot.after)).collect();
            seen.dedup();
            assert_eq!(seen.len(), shots.len());
            assert!(shots.iter().all(|shot| shot.stays > 0));
        }
    }

    #[test]
    fn a_game_without_moves_is_one_picture() {
        let mut played = fools_mate();
        played.moves.clear();
        let film = Film::new(played).expect("a game");
        assert_eq!(cut(&film, Tempo::Normal, 30).len(), 1);
    }
}
