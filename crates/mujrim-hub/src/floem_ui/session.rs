//! The board of one screen. Every screen keeps its own, so an event, a game and an analysis can
//! go on side by side.

use floem::prelude::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use mujrim_study::annotation::MoveAnnotation;
use mujrim_study::board_marks::{ArrowRole, BoardArrow};
use mujrim_study::database::GameMetadata;
use mujrim_study::training_store::TrainingItem;

use crate::app_core::engine::PlayerConfig;
use crate::app_core::game::GameState;
use crate::app_core::layout::BoardGeom;
use crate::app_core::logic;
use crate::app_core::motion::Running;
use crate::app_core::settings::{self, Screen};

use super::board_paint::{Honoured, Shown};

/// Who played a game from the library or an event, and how it ended.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameInfo {
    pub white: String,
    pub black: String,
    pub event: String,
    pub date: String,
    pub result: String,
}

impl GameInfo {
    pub fn title(&self) -> String {
        format!("{} – {}", self.white, self.black)
    }

    /// "1-0 · Club night · 2026.12.31"
    pub fn details(&self) -> String {
        [&self.result, &self.event, &self.date]
            .into_iter()
            .filter(|part| !part.is_empty() && !part.contains('?') && *part != "*")
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// What the list of games says below the names.
pub fn game_details(game: &GameMetadata) -> String {
    let mut parts = vec![GameInfo::from(game).details()];
    match game.eco.as_str() {
        _ if !game.opening.is_empty() => parts.push(game.opening.clone()),
        "" | "?" => {}
        code => parts.push(code.to_owned()),
    }
    if let (Some(white), Some(black)) = (game.white_elo, game.black_elo) {
        parts.push(format!("rated {white} and {black}"));
    }
    parts.retain(|part| !part.is_empty());
    parts.join(" · ")
}

impl From<&GameMetadata> for GameInfo {
    fn from(game: &GameMetadata) -> Self {
        let name = |name: &str, color: &str| match name {
            "" | "?" => color.to_owned(),
            name => logic::saved_player_name(name),
        };
        Self {
            white: name(&game.white, "White"),
            black: name(&game.black, "Black"),
            event: game.event.clone(),
            date: game.date.clone(),
            result: game.result.clone(),
        }
    }
}

#[derive(Clone, Copy)]
pub struct BoardSession {
    pub screen: Screen,
    pub game: RwSignal<Option<GameState>>,
    pub initial_fen: RwSignal<String>,
    pub move_log: RwSignal<Vec<String>>,
    /// Lines tried from the same start and left for another one.
    pub other_lines: RwSignal<Vec<Vec<String>>>,
    /// Whose game this is, if it was not played on this board.
    pub info: RwSignal<Option<GameInfo>>,
    pub move_annotations: RwSignal<Vec<Option<MoveAnnotation>>>,
    /// The verdicts that came with the game, from its file.
    signs: RwSignal<Vec<Option<MoveAnnotation>>>,
    pub analysis_scores: RwSignal<Vec<Option<i32>>>,
    /// The move being looked at, or `None` at the end of the line.
    pub review_ply: RwSignal<Option<usize>>,
    pub white_player: RwSignal<PlayerConfig>,
    pub black_player: RwSignal<PlayerConfig>,
    pub status: RwSignal<String>,
    /// What moves on the board, the latest last.
    pub motions: RwSignal<Vec<Running>>,
    /// Counts everything that began to move.
    pub motion_number: RwSignal<u64>,
    /// The number of the motion whose timer runs.
    pub motion_ticker: RwSignal<u64>,
    /// The position and the verdict that the board has honoured.
    pub honoured: RwSignal<Option<Honoured>>,
    /// What was drawn last.
    pub shown: RwSignal<Option<Shown>>,
    /// Where the pointer carries a piece, on the board's view.
    pub pointer: RwSignal<Option<(f64, f64)>>,
    /// How long a piece has been in the hand, in milliseconds.
    pub held_for: RwSignal<Option<f64>>,
    pub geom: RwSignal<BoardGeom>,
    pub explain_marks: RwSignal<Vec<types::Square>>,
    /// Where a wrong answer stands until it is taken back.
    pub refused: RwSignal<Option<types::Square>>,
    /// For White. `None` while nothing is known about the position.
    pub eval_bar_cp: RwSignal<Option<i32>>,
    pub eval_bar_fen: RwSignal<String>,
    /// The engine that was asked for the score.
    pub eval_bar_engine: RwSignal<String>,
    pub eval_bar_gen: RwSignal<u64>,
    pub editing: RwSignal<bool>,
    pub edit_fen: RwSignal<String>,
    pub tray_piece: RwSignal<Option<(types::Piece, types::Color)>>,
    pub active_puzzle: RwSignal<Option<TrainingItem>>,
    pub active_study_id: RwSignal<Option<String>>,
    pub active_chapter_id: RwSignal<Option<String>>,
    pub study_path: RwSignal<Vec<usize>>,
    pub move_note: RwSignal<String>,
}

impl BoardSession {
    /// The verdict of a review about the move that led to the position on the board.
    pub fn verdict(&self) -> Option<(types::Square, MoveAnnotation)> {
        let (fen, moves) = (self.initial_fen.get(), self.move_log.get());
        let ply = self.review_ply.get().unwrap_or(moves.len());
        let annotations = self.move_annotations.get();
        logic::review_annotation_badge(&fen, &moves, Some(ply), &annotations)
    }

    /// Analysis, Learn and Repertoire start with the pieces set up. The other boards wait for a game.
    pub fn new(screen: Screen) -> Self {
        let game = (screen == Screen::Analysis || screen.is_for_practice())
            .then(|| GameState::new(types::Board::new()));
        Self {
            screen,
            game: RwSignal::new(game),
            initial_fen: RwSignal::new(mujrim_study::opening::START_FEN.to_owned()),
            move_log: RwSignal::new(Vec::new()),
            other_lines: RwSignal::new(Vec::new()),
            info: RwSignal::new(None),
            move_annotations: RwSignal::new(Vec::new()),
            signs: RwSignal::new(Vec::new()),
            analysis_scores: RwSignal::new(Vec::new()),
            review_ply: RwSignal::new(None),
            white_player: RwSignal::new(PlayerConfig::Human),
            black_player: RwSignal::new(PlayerConfig::Human),
            status: RwSignal::new(String::new()),
            motions: RwSignal::new(Vec::new()),
            motion_number: RwSignal::new(0),
            motion_ticker: RwSignal::new(0),
            honoured: RwSignal::new(None),
            shown: RwSignal::new(None),
            pointer: RwSignal::new(None),
            held_for: RwSignal::new(None),
            geom: RwSignal::new(BoardGeom::default()),
            explain_marks: RwSignal::new(Vec::new()),
            refused: RwSignal::new(None),
            eval_bar_cp: RwSignal::new(None),
            eval_bar_fen: RwSignal::new(String::new()),
            eval_bar_engine: RwSignal::new(String::new()),
            eval_bar_gen: RwSignal::new(0),
            editing: RwSignal::new(false),
            edit_fen: RwSignal::new(mujrim_study::opening::START_FEN.to_owned()),
            tray_piece: RwSignal::new(None),
            active_puzzle: RwSignal::new(None),
            active_study_id: RwSignal::new(None),
            active_chapter_id: RwSignal::new(None),
            study_path: RwSignal::new(Vec::new()),
            move_note: RwSignal::new(String::new()),
        }
    }

    /// What is known about the moves of a line without an engine: the verdicts of its file, and
    /// moves that were forced. Only the boards that judge moves name those.
    pub fn known_marks(self, fen: &str, moves: &[String]) -> Vec<Option<MoveAnnotation>> {
        let mut marks = if matches!(self.screen, Screen::Analysis | Screen::Review) {
            logic::forced_marks(fen, moves)
        } else {
            vec![None; moves.len()]
        };
        self.signs.with_untracked(|signs| {
            for (mark, sign) in marks.iter_mut().zip(signs) {
                *mark = sign.or(*mark);
            }
        });
        marks
    }

    /// Shows the verdicts that the file of the game on this board gives its moves.
    pub fn take_signs(self, signs: Vec<Option<MoveAnnotation>>) {
        self.signs.set(signs);
        let fen = self.initial_fen.get_untracked();
        let moves = self.move_log.get_untracked();
        self.move_annotations.set(self.known_marks(&fen, &moves));
    }

    /// Puts a line on this board and stands after `ply` of its moves. Nothing changes when a move
    /// of the line is illegal.
    pub fn show_line(self, fen: String, moves: Vec<String>, ply: usize) -> Result<(), String> {
        let ply = ply.min(moves.len());
        let mut game = logic::replay_study_game(&fen, &moves[..ply])?;
        logic::replay_study_game(&fen, &moves)?;
        game.flipped = self
            .game
            .with_untracked(|shown| shown.as_ref().is_some_and(|shown| shown.flipped));
        self.signs.set(Vec::new());
        self.move_annotations.set(self.known_marks(&fen, &moves));
        self.analysis_scores.set(Vec::new());
        self.review_ply
            .set(settings::review_cursor_for_view(ply, moves.len()));
        self.initial_fen.set(fen);
        self.move_log.set(moves);
        self.game.set(Some(game));
        self.other_lines.set(Vec::new());
        self.info.set(None);
        self.explain_marks.set(Vec::new());
        self.refused.set(None);
        self.editing.set(false);
        self.tray_piece.set(None);
        Ok(())
    }

    /// Shows the game of another board here, at the move it stands on. That board keeps its own.
    pub fn show_game_of(self, other: Self) -> Result<(), String> {
        let moves = other.move_log.get_untracked();
        let ply = other.review_ply.get_untracked().unwrap_or(moves.len());
        let fen = other.initial_fen.get_untracked();
        // Lines from the same start stay at hand.
        let same_start = self.initial_fen.with_untracked(|own| *own == fen);
        let own = (
            self.other_lines.get_untracked(),
            self.move_log.get_untracked(),
        );
        self.show_line(fen, moves.clone(), ply)?;
        if same_start && self.screen == Screen::Analysis {
            self.other_lines.set(own.0);
            self.keep_line(own.1, &moves);
        }
        // The verdicts of the other board, where it has them.
        self.move_annotations.update(|own| {
            other.move_annotations.with_untracked(|theirs| {
                for (own, theirs) in own.iter_mut().zip(theirs) {
                    *own = theirs.or(*own);
                }
            });
        });
        self.analysis_scores
            .set(other.analysis_scores.get_untracked());
        self.info.set(other.info.get_untracked());
        let flipped = other
            .game
            .with_untracked(|game| game.as_ref().is_some_and(|game| game.flipped));
        self.game.update(|game| {
            if let Some(game) = game.as_mut() {
                game.flipped = flipped;
            }
        });
        Ok(())
    }

    /// Draws what engines think about, if other arrows are there.
    pub fn draw_engine_arrows(self, arrows: &[BoardArrow]) {
        let drawn = self.game.with_untracked(|game| {
            game.as_ref().is_none_or(|game| {
                let shown = game.overlay_arrows.iter();
                shown
                    .filter(|arrow| arrow.role != ArrowRole::LastMove)
                    .eq(arrows)
            })
        });
        if drawn {
            return;
        }
        self.game.update(|game| {
            if let Some(game) = game.as_mut() {
                game.refresh_move_overlays(None, arrows);
            }
        });
    }

    /// Puts White or Black at the bottom.
    pub fn face(self, white: bool) {
        self.game.update(|game| {
            if let Some(game) = game.as_mut() {
                game.flipped = !white;
            }
        });
    }

    /// How many moves have been played in the position on the board.
    pub fn shown_ply(self) -> usize {
        self.review_ply
            .get_untracked()
            .unwrap_or_else(|| self.move_log.with_untracked(Vec::len))
    }

    /// Notes a move played from the position on the board. Where the line went on differently
    /// before, that line is kept beside the new one.
    pub fn append(self, uci: String) {
        let ply = self.shown_ply();
        let line = self.move_log.get_untracked();
        if line.get(ply) == Some(&uci) {
            self.review_ply
                .set(settings::review_cursor_for_view(ply + 1, line.len()));
            return;
        }
        let mut next = line[..ply].to_vec();
        next.push(uci);
        self.keep_line(line, &next);
        let fen = self.initial_fen.get_untracked();
        self.signs.update(|signs| signs.truncate(ply));
        let known = self.known_marks(&fen, &next);
        self.move_annotations.update(|items| {
            items.truncate(ply);
            items.resize(ply, None);
            items.push(known.last().copied().flatten());
        });
        self.analysis_scores.update(|items| items.truncate(ply));
        self.move_log.set(next);
        self.review_ply.set(None);
    }

    /// Shows `line` from the same start after `ply` moves, and keeps the line it replaces.
    pub fn switch_to(self, line: Vec<String>, ply: usize) -> Result<(), String> {
        let now = self.move_log.get_untracked();
        let line = if now.starts_with(&line) {
            now.clone()
        } else {
            line
        };
        let others = self.other_lines.get_untracked();
        let info = self.info.get_untracked();
        let shared = now.iter().zip(&line).take_while(|(a, b)| a == b).count();
        let mut verdicts = self.move_annotations.get_untracked();
        let mut scores = self.analysis_scores.get_untracked();
        self.show_line(self.initial_fen.get_untracked(), line.clone(), ply)?;
        verdicts.truncate(shared);
        // Those of the other moves are the ones just found.
        let known = self.move_annotations.get_untracked();
        verdicts.extend_from_slice(&known[verdicts.len()..]);
        scores.truncate(shared);
        self.move_annotations.set(verdicts);
        self.analysis_scores.set(scores);
        self.info.set(info);
        self.other_lines.set(others);
        self.keep_line(now, &line);
        Ok(())
    }

    /// Lists `old` as another line unless `new` contains it.
    fn keep_line(self, old: Vec<String>, new: &[String]) {
        self.other_lines.update(|lines| {
            lines.push(old);
            lines.retain(|line| !new.starts_with(line));
            lines.sort_unstable();
            lines.dedup();
        });
    }

    /// Takes the game off this board.
    pub fn clear(self) {
        self.game.set(None);
        self.move_log.set(Vec::new());
        self.move_annotations.set(Vec::new());
        self.analysis_scores.set(Vec::new());
        self.review_ply.set(None);
        self.other_lines.set(Vec::new());
        self.info.set(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mujrim_study::opening::START_FEN;

    fn line(moves: &[&str]) -> Vec<String> {
        moves.iter().map(|uci| (*uci).to_owned()).collect()
    }

    #[test]
    fn boards_do_not_share_a_position() {
        types::init();
        let play = BoardSession::new(Screen::Play);
        let analysis = BoardSession::new(Screen::Analysis);
        assert!(play.game.with_untracked(Option::is_none));
        assert!(analysis.game.with_untracked(Option::is_some));
        play.show_line(START_FEN.to_owned(), line(&["e2e4", "e7e5", "g1f3"]), 2)
            .expect("a legal line");
        assert!(analysis.move_log.with_untracked(Vec::is_empty));

        analysis.show_game_of(play).expect("a legal line");
        assert_eq!(analysis.review_ply.get_untracked(), Some(2));
        analysis.move_log.update(|moves| moves.truncate(1));
        assert_eq!(play.move_log.with_untracked(Vec::len), 3);
    }

    #[test]
    fn a_move_in_an_earlier_position_keeps_the_line_it_leaves() {
        types::init();
        let board = BoardSession::new(Screen::Analysis);
        board
            .show_line(START_FEN.to_owned(), line(&["e2e4", "e7e5", "g1f3"]), 1)
            .expect("a legal line");
        board.append("e7e5".to_owned());
        assert_eq!(board.review_ply.get_untracked(), Some(2));
        assert_eq!(board.move_log.with_untracked(Vec::len), 3, "the same move");

        board.review_ply.set(Some(1));
        board.append("c7c5".to_owned());
        assert_eq!(board.move_log.get_untracked(), ["e2e4", "c7c5"]);
        assert_eq!(board.review_ply.get_untracked(), None);
        assert_eq!(
            board.other_lines.get_untracked(),
            [line(&["e2e4", "e7e5", "g1f3"])]
        );

        board
            .switch_to(line(&["e2e4", "e7e5", "g1f3"]), 3)
            .expect("a known line");
        assert_eq!(board.move_log.with_untracked(Vec::len), 3);
        assert_eq!(board.other_lines.get_untracked(), [line(&["e2e4", "c7c5"])]);

        // Part of the line on the board only moves along it.
        board.switch_to(line(&["e2e4"]), 1).expect("a known line");
        assert_eq!(board.move_log.with_untracked(Vec::len), 3);
        assert_eq!(board.review_ply.get_untracked(), Some(1));
        assert_eq!(board.other_lines.with_untracked(Vec::len), 1);
    }

    #[test]
    fn a_game_is_described_by_what_is_known() {
        let info = GameInfo {
            white: "Ada".to_owned(),
            black: "Bo".to_owned(),
            date: "????.??.??".to_owned(),
            result: "1-0".to_owned(),
            ..GameInfo::default()
        };
        assert_eq!(info.title(), "Ada – Bo");
        assert_eq!(info.details(), "1-0");
    }

    #[test]
    fn the_list_leaves_out_what_a_game_does_not_say() {
        let mut game = GameMetadata {
            white: "?".to_owned(),
            black: "UCI: mujrim-v60".to_owned(),
            result: "*".to_owned(),
            eco: "C20".to_owned(),
            ..GameMetadata::default()
        };
        assert_eq!(GameInfo::from(&game).title(), "White – Mujrim v60");
        assert_eq!(game_details(&game), "C20");
        for (saved, shown) in [
            ("mujrim-v60", "Mujrim v60"),
            ("mujrim-viridithas", "Mujrim Viridithas"),
            ("XBoard: crafty", "crafty"),
            ("Ada Lovelace", "Ada Lovelace"),
        ] {
            saved.clone_into(&mut game.white);
            assert_eq!(GameInfo::from(&game).white, shown);
        }
        game.result = "1-0".to_owned();
        game.event = "Club night".to_owned();
        (game.white_elo, game.black_elo) = (Some(1_800), Some(1_750));
        assert_eq!(
            game_details(&game),
            "1-0 · Club night · C20 · rated 1800 and 1750"
        );
    }

    #[test]
    fn forced_moves_are_marked_on_the_boards_that_judge() {
        types::init();
        // The king in the corner can only go to b8.
        let corner = "k7/8/1K6/8/8/8/8/7R b - - 0 1";
        let marks = |screen| {
            let board = BoardSession::new(screen);
            board
                .show_line(corner.to_owned(), line(&["a8b8", "h1h7"]), 2)
                .expect("a legal line");
            board
        };
        let forced = Some(MoveAnnotation::Forced);
        let board = marks(Screen::Analysis);
        assert_eq!(board.move_annotations.get_untracked(), [forced, None]);
        // The marks of moves that are played on the board come with them.
        board.review_ply.set(Some(0));
        board.append("a8b8".to_owned());
        board.review_ply.set(Some(1));
        board.append("h1h2".to_owned());
        assert_eq!(board.move_annotations.get_untracked(), [forced, None]);
        board
            .switch_to(line(&["a8b8", "h1h7"]), 1)
            .expect("the other line");
        assert_eq!(board.move_annotations.get_untracked(), [forced, None]);
        assert_eq!(board.verdict().map(|(_, verdict)| verdict), forced);
        // A game that is played shows none, and gets them where it is looked at.
        let played = marks(Screen::Play);
        assert_eq!(played.move_annotations.get_untracked(), [None, None]);
        let copy = BoardSession::new(Screen::Analysis);
        copy.show_game_of(played).expect("the same game");
        assert_eq!(copy.move_annotations.get_untracked(), [forced, None]);
    }

    #[test]
    fn an_illegal_line_leaves_the_board_alone() {
        types::init();
        let board = BoardSession::new(Screen::Learn);
        board
            .show_line(START_FEN.to_owned(), line(&["d2d4"]), 1)
            .expect("a legal line");
        let refused = board.show_line(START_FEN.to_owned(), line(&["e2e4", "e2e4"]), 1);
        assert!(refused.is_err());
        assert_eq!(board.move_log.get_untracked(), ["d2d4"]);
    }
}
