//! Courses that people write for their students: chapters of steps to read, lines to go through
//! and to play from memory, positions to solve and questions to answer.

use std::collections::BTreeMap;
use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::{Deserialize, Serialize};
use types::{Board, Color};

use crate::annotation::MoveAnnotation;
use crate::move_tree::{MoveNode, MoveTree, flat};
use crate::opening::START_FEN;
use crate::study_doc::Study;
use crate::training::{Puzzle, ReviewSchedule};

/// The first bytes of a course that is not locked.
const MAGIC: &[u8; 8] = b"MJCOURSE";
const VERSION: u8 = 1;
/// A course may come from anybody, so it gets no more memory than this.
const LARGEST: u64 = 64 << 20;
const MOST_CHAPTERS: usize = 1_000;
const MOST_STEPS: usize = 20_000;
/// How often an answer may be wrong before it is shown, unless the author says otherwise.
pub const USUAL_TRIES: u8 = 3;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Coursebook {
    /// The same for every edition of the course.
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub author: String,
    /// Who it is for, as in "1400 to 1800".
    #[serde(default)]
    pub level: String,
    /// When the author changed it last, in seconds since 1970. Tells editions apart.
    #[serde(default)]
    pub changed: u64,
    pub chapters: Vec<Chapter>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Chapter {
    pub title: String,
    #[serde(default)]
    pub about: String,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// Stays when the step is changed or moved, so that what a student did is not lost.
    pub id: u32,
    pub title: String,
    /// What the author says to it. For a task it is the question.
    #[serde(default)]
    pub words: String,
    #[serde(default = "first_position")]
    pub fen: String,
    /// Whether the student looks from the side of Black.
    #[serde(default)]
    pub black_below: bool,
    /// Arrows and marked squares, as in the comments of a PGN file: `cal:Gd1h5` and `csl:Rf7`.
    #[serde(default)]
    pub shapes: Vec<String>,
    pub task: Task,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Task {
    /// Something to read, beside a position.
    Read,
    /// Moves to go through, with what the author says to them.
    Line {
        #[serde(with = "flat")]
        moves: MoveTree,
        /// Whether the student plays the line from memory afterwards.
        #[serde(default)]
        from_memory: bool,
        #[serde(default = "usual_tries")]
        tries: u8,
    },
    /// Moves to find. Where several are good, each is a variation. A move with the sign `?`,
    /// `??` or `?!` is a mistake to expect, and its comment says what is wrong with it.
    Find {
        #[serde(with = "flat")]
        moves: MoveTree,
        /// How often an answer may be wrong before it is shown. Zero stands for any number.
        #[serde(default = "usual_tries")]
        tries: u8,
        #[serde(default)]
        hints: Vec<String>,
    },
    /// A question with answers to choose from.
    Ask {
        answers: Vec<Answer>,
        #[serde(default = "usual_tries")]
        tries: u8,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub text: String,
    pub right: bool,
    /// What the student is told after choosing it.
    #[serde(default)]
    pub why: String,
}

fn first_position() -> String {
    START_FEN.to_owned()
}

fn usual_tries() -> u8 {
    USUAL_TRIES
}

/// Something that is missing before a student can use the course.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    pub chapter: usize,
    /// `None` if it is about the whole chapter.
    pub step: Option<usize>,
    pub what: &'static str,
}

impl Coursebook {
    /// An empty course. `seed` has to be different for each.
    pub fn new(title: impl Into<String>, author: impl Into<String>, seed: u64) -> Self {
        let title = title.into();
        Self {
            id: crate::study_doc::hash_id(&format!("{title}\0{seed}")),
            title,
            author: author.into(),
            chapters: vec![Chapter {
                title: "Chapter 1".to_owned(),
                ..Chapter::default()
            }],
            ..Self::default()
        }
    }

    /// Every chapter of a study becomes one of the course, with its moves as a line.
    pub fn from_study(study: &Study, seed: u64) -> Self {
        let mut course = Self::new(study.title.clone(), study.annotator.clone(), seed);
        course.chapters.clear();
        for chapter in &study.chapters {
            let id = course.free_id();
            let task = if chapter.tree.children.is_empty() {
                Task::Read
            } else {
                Task::Line {
                    moves: chapter.tree.clone(),
                    from_memory: false,
                    tries: USUAL_TRIES,
                }
            };
            course.chapters.push(Chapter {
                title: chapter.title.clone(),
                about: String::new(),
                steps: vec![Step {
                    words: chapter.chapter_notes.clone(),
                    fen: chapter.start_fen.clone(),
                    black_below: chapter.orientation.eq_ignore_ascii_case("black"),
                    ..Step::new(id, chapter.title.clone(), task)
                }],
            });
        }
        course
    }

    /// A number that no step has yet.
    pub fn free_id(&self) -> u32 {
        self.steps().map(|(_, step)| step.id).max().unwrap_or(0) + 1
    }

    /// All steps in order, each with its place.
    pub fn steps(&self) -> impl Iterator<Item = (Place, &Step)> {
        self.chapters
            .iter()
            .enumerate()
            .flat_map(|(chapter, part)| {
                let steps = part.steps.iter().enumerate();
                steps.map(move |(step, what)| (Place { chapter, step }, what))
            })
    }

    pub fn step(&self, place: Place) -> Option<&Step> {
        self.chapters.get(place.chapter)?.steps.get(place.step)
    }

    pub fn step_mut(&mut self, place: Place) -> Option<&mut Step> {
        self.chapters
            .get_mut(place.chapter)?
            .steps
            .get_mut(place.step)
    }

    pub fn place_of(&self, id: u32) -> Option<Place> {
        self.steps()
            .find(|(_, step)| step.id == id)
            .map(|(place, _)| place)
    }

    /// The step after this one, in the next chapter if it was the last.
    pub fn after(&self, place: Place) -> Option<Place> {
        self.steps().map(|(at, _)| at).find(|at| *at > place)
    }

    pub fn before(&self, place: Place) -> Option<Place> {
        self.steps()
            .map(|(at, _)| at)
            .take_while(|at| *at < place)
            .last()
    }

    /// Moves a step up or down, over the borders of chapters too, and says where it is now.
    pub fn shift(&mut self, place: Place, down: bool) -> Place {
        let Some(chapter) = self.chapters.get(place.chapter) else {
            return place;
        };
        if place.step >= chapter.steps.len() {
            return place;
        }
        let (last, last_chapter) = (chapter.steps.len() - 1, self.chapters.len() - 1);
        let to = match (down, place.step) {
            (true, step) if step < last => Place {
                step: step + 1,
                ..place
            },
            (true, _) if place.chapter < last_chapter => Place {
                chapter: place.chapter + 1,
                step: 0,
            },
            (false, step) if step > 0 => Place {
                step: step - 1,
                ..place
            },
            (false, _) if place.chapter > 0 => Place {
                chapter: place.chapter - 1,
                step: self.chapters[place.chapter - 1].steps.len(),
            },
            _ => return place,
        };
        let step = self.chapters[place.chapter].steps.remove(place.step);
        self.chapters[to.chapter].steps.insert(to.step, step);
        to
    }

    /// What the author still has to do.
    pub fn gaps(&self) -> Vec<Gap> {
        let mut gaps = Vec::new();
        for (chapter, part) in self.chapters.iter().enumerate() {
            let mut miss = |step, what| {
                gaps.push(Gap {
                    chapter,
                    step,
                    what,
                });
            };
            if part.steps.is_empty() {
                miss(None, "This chapter has no steps.");
            }
            for (index, step) in part.steps.iter().enumerate() {
                if let Some(what) = step.gap() {
                    miss(Some(index), what);
                }
            }
        }
        gaps
    }

    /// The course as a file holds it, before it is locked.
    pub fn pack(&self) -> Result<Vec<u8>, String> {
        let text = serde_json::to_vec(self)
            .map_err(|error| format!("The course could not be written: {error}"))?;
        if text.len() as u64 > LARGEST {
            return Err("The course is too large for one file.".to_owned());
        }
        let mut out = MAGIC.to_vec();
        out.push(VERSION);
        let mut packer = ZlibEncoder::new(out, Compression::best());
        packer
            .write_all(&text)
            .and_then(|()| packer.finish())
            .map_err(|error| format!("The course could not be packed: {error}"))
    }

    /// Reads a course that may come from anybody: nothing in it is believed before it is checked.
    pub fn unpack(bytes: &[u8]) -> Result<Self, String> {
        let rest = bytes
            .strip_prefix(MAGIC.as_slice())
            .ok_or("This is no course.")?;
        let (version, packed) = rest.split_first().ok_or("This course is empty.")?;
        if *version > VERSION {
            return Err("A newer Mujrim made this course. Update the app.".to_owned());
        }
        let mut text = Vec::new();
        ZlibDecoder::new(packed)
            .take(LARGEST + 1)
            .read_to_end(&mut text)
            .map_err(|_| "The course is damaged.")?;
        if text.len() as u64 > LARGEST {
            return Err("The course is too large.".to_owned());
        }
        let mut course: Self = serde_json::from_slice(&text)
            .map_err(|error| format!("The course is damaged: {error}"))?;
        course.check()?;
        Ok(course)
    }

    /// Checks positions, moves and sizes, and writes the names of the moves anew.
    pub fn check(&mut self) -> Result<(), String> {
        types::init();
        let named = self.id.len() == 16 && self.id.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !named {
            return Err("The course has no name of its own.".to_owned());
        }
        if self.chapters.len() > MOST_CHAPTERS || self.steps().count() > MOST_STEPS {
            return Err("The course has too many chapters or steps.".to_owned());
        }
        let mut known = std::collections::BTreeSet::new();
        for step in self.chapters.iter_mut().flat_map(|part| &mut part.steps) {
            if !known.insert(step.id) {
                return Err(format!("Two steps have the number {}.", step.id));
            }
            let what = |error| format!("Step “{}”: {error}", step.title);
            Board::from_fen(&step.fen).map_err(what)?;
            if let Some(moves) = step.task.moves_mut() {
                moves.check().map_err(what)?;
                if moves.start_fen != step.fen {
                    return Err(what("its moves begin elsewhere".to_owned()));
                }
            }
        }
        Ok(())
    }
}

/// Where a step is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub chapter: usize,
    pub step: usize,
}

impl Task {
    pub fn moves(&self) -> Option<&MoveTree> {
        match self {
            Self::Line { moves, .. } | Self::Find { moves, .. } => Some(moves),
            Self::Read | Self::Ask { .. } => None,
        }
    }

    pub fn moves_mut(&mut self) -> Option<&mut MoveTree> {
        match self {
            Self::Line { moves, .. } | Self::Find { moves, .. } => Some(moves),
            Self::Read | Self::Ask { .. } => None,
        }
    }

    pub fn tries(&self) -> Option<u8> {
        match self {
            Self::Read
            | Self::Line {
                from_memory: false, ..
            } => None,
            Self::Line { tries, .. } | Self::Find { tries, .. } | Self::Ask { tries, .. } => {
                Some(*tries)
            }
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Read => "Text",
            Self::Line { .. } => "Line",
            Self::Find { .. } => "Exercise",
            Self::Ask { .. } => "Question",
        }
    }
}

impl Step {
    pub fn new(id: u32, title: impl Into<String>, task: Task) -> Self {
        let fen = task
            .moves()
            .map_or_else(first_position, |moves| moves.start_fen.clone());
        Self {
            id,
            title: title.into(),
            words: String::new(),
            fen,
            black_below: false,
            shapes: Vec::new(),
            task,
        }
    }

    /// A puzzle as an exercise. Its first move is the one that gives the chance.
    pub fn from_puzzle(id: u32, puzzle: &Puzzle) -> Result<Self, String> {
        let moves = MoveTree::from_mainline(puzzle.fen.clone(), &puzzle.solution)?;
        let side = Board::from_fen(&puzzle.fen)?.side_to_move;
        let task = Task::Find {
            moves,
            tries: USUAL_TRIES,
            hints: Vec::new(),
        };
        Ok(Self {
            words: format!("{side:?} to move. Find the best line."),
            black_below: side == Color::Black,
            ..Self::new(id, "Puzzle", task)
        })
    }

    /// Puts another position on the board. Moves that began elsewhere are gone.
    pub fn begin_at(&mut self, fen: &str) -> Result<(), String> {
        types::init();
        let fen = Board::from_fen(fen)?.to_fen();
        if fen == self.fen {
            return Ok(());
        }
        if let Some(moves) = self.task.moves_mut() {
            *moves = MoveTree {
                start_fen: fen.clone(),
                children: Vec::new(),
            };
        }
        self.shapes.clear();
        self.fen = fen;
        Ok(())
    }

    fn gap(&self) -> Option<&'static str> {
        let words = !self.words.trim().is_empty();
        match &self.task {
            Task::Read if !words => Some("There is nothing to read."),
            Task::Line { moves, .. } if moves.children.is_empty() => {
                Some("Play the moves of the line on the board.")
            }
            Task::Find { moves, .. } if !moves.children.iter().any(is_good) => {
                Some("Play the right answer on the board.")
            }
            Task::Ask { .. } if !words => Some("Write the question."),
            Task::Ask { answers, .. } if answers.len() < 2 => Some("Give two answers or more."),
            Task::Ask { answers, .. } if answers.iter().any(|one| one.text.trim().is_empty()) => {
                Some("An answer is empty.")
            }
            Task::Ask { answers, .. } if !answers.iter().any(|one| one.right) => {
                Some("Mark the right answer.")
            }
            _ => None,
        }
    }
}

/// Whether an author means this move as an answer and not as a mistake to expect.
fn is_good(node: &MoveNode) -> bool {
    !matches!(
        node.verdict(),
        Some(MoveAnnotation::Blunder | MoveAnnotation::Mistake | MoveAnnotation::Inaccuracy)
    )
}

/// What a student's move or answer led to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Right, and there is more. The opponent answers with `reply`.
    Right { reply: String },
    /// Right, and that was all. The last word may be the opponent's.
    Solved { reply: Option<String> },
    /// Wrong, with the number of tries that are left. `None` stands for any number.
    Wrong { left: Option<u8> },
    /// Wrong for the last time. The answer is shown.
    Failed,
}

/// A student at work on one step.
#[derive(Clone, Debug, PartialEq)]
pub struct Attempt {
    moves: Option<MoveTree>,
    answers: Vec<Answer>,
    hints: Vec<String>,
    tries: u8,
    path: Vec<usize>,
    pub mistakes: u8,
    hinted: usize,
    /// What the author says to the last move or answer.
    pub said: String,
    pub done: Option<bool>,
}

impl Attempt {
    /// `None` for a step that is only read.
    pub fn at(step: &Step) -> Option<Self> {
        let tries = step.task.tries()?;
        let (moves, answers, hints) = match &step.task {
            Task::Read => return None,
            // From memory only the main line counts.
            Task::Line { moves, .. } => {
                let mut moves = moves.clone();
                keep_main_line(&mut moves.children);
                (Some(moves), Vec::new(), Vec::new())
            }
            Task::Find { moves, hints, .. } => (Some(moves.clone()), Vec::new(), hints.clone()),
            Task::Ask { answers, .. } => (None, answers.clone(), Vec::new()),
        };
        Some(Self {
            moves,
            answers,
            hints,
            tries,
            path: Vec::new(),
            mistakes: 0,
            hinted: 0,
            said: String::new(),
            done: None,
        })
    }

    fn next(&self) -> &[MoveNode] {
        let Some(moves) = &self.moves else {
            return &[];
        };
        match moves.node_at(&self.path) {
            Some(node) => &node.children,
            None => &moves.children,
        }
    }

    pub fn play(&mut self, uci: &str) -> Outcome {
        if self.done.is_some() {
            return Outcome::Solved { reply: None };
        }
        let known = self.next().iter().position(|node| node.uci == uci);
        let said = known.map(|index| self.next()[index].comment.clone());
        self.said = said.unwrap_or_default();
        let Some(index) = known.filter(|index| is_good(&self.next()[*index])) else {
            return self.miss();
        };
        self.path.push(index);
        let reply = self.next().first().map(|node| node.uci.clone());
        if reply.is_some() {
            self.path.push(0);
        }
        match reply {
            Some(reply) if !self.next().is_empty() => Outcome::Right { reply },
            reply => {
                self.done = Some(true);
                Outcome::Solved { reply }
            }
        }
    }

    pub fn choose(&mut self, index: usize) -> Outcome {
        let Some(answer) = self.answers.get(index).filter(|_| self.done.is_none()) else {
            return Outcome::Solved { reply: None };
        };
        let right = answer.right;
        self.said = answer.why.clone();
        if right {
            self.done = Some(true);
            return Outcome::Solved { reply: None };
        }
        self.miss()
    }

    fn miss(&mut self) -> Outcome {
        self.mistakes = self.mistakes.saturating_add(1);
        if self.tries > 0 && self.mistakes >= self.tries {
            self.done = Some(false);
            return Outcome::Failed;
        }
        Outcome::Wrong { left: self.left() }
    }

    /// The next hint of the author, and after the last one the square of the piece to move.
    pub fn hint(&mut self) -> Option<Hint> {
        if self.done.is_some() {
            return None;
        }
        let hint = match self.hints.get(self.hinted) {
            Some(text) => Hint::Words(text.clone()),
            None => {
                let answer = self.next().iter().find(|node| is_good(node))?;
                Hint::From(answer.uci.get(..2)?.to_owned())
            }
        };
        self.hinted += 1;
        Some(hint)
    }

    /// How many tries are left. `None` stands for any number.
    pub fn left(&self) -> Option<u8> {
        (self.tries > 0).then(|| self.tries.saturating_sub(self.mistakes))
    }

    /// Lets the opponent make the first move, and says which.
    pub fn skip(&mut self) -> Option<String> {
        let first = self.next().first()?.uci.clone();
        self.path.push(0);
        Some(first)
    }

    /// How many moves of the line are played, by both sides.
    pub fn played(&self) -> usize {
        self.path.len()
    }

    /// The rest of the answer, from where the student is.
    pub fn answer(&self) -> Vec<String> {
        let first = self.next().iter().find(|node| is_good(node));
        std::iter::successors(first, |node| node.children.first())
            .map(|node| node.uci.clone())
            .collect()
    }

    /// How well it went, from 0 to 5, for the day on which it comes back.
    pub fn grade(&self) -> u8 {
        match (self.done, self.mistakes, self.hinted) {
            (Some(true), 0, 0) => 5,
            (Some(true), 0, _) => 4,
            (Some(true), ..) => 3,
            _ => 1,
        }
    }
}

fn keep_main_line(nodes: &mut Vec<MoveNode>) {
    nodes.truncate(1);
    if let Some(first) = nodes.first_mut() {
        first.glyphs.clear();
        keep_main_line(&mut first.children);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hint {
    Words(String),
    /// The square of the piece that has to move.
    From(String),
}

/// How far a student is. It says nothing of what the course says.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// The step that was open last.
    #[serde(default)]
    pub at: Option<u32>,
    #[serde(default)]
    pub steps: BTreeMap<u32, Done>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Done {
    /// How often the student was through with the step.
    pub times: u32,
    pub solved: bool,
    /// When a task comes back.
    #[serde(default)]
    pub returns: Option<ReviewSchedule>,
}

impl Progress {
    pub fn read(&mut self, step: u32) {
        let done = self.steps.entry(step).or_default();
        done.times = done.times.saturating_add(1);
        done.solved = true;
    }

    pub fn tried(&mut self, step: u32, attempt: &Attempt, today: u64) {
        let Some(solved) = attempt.done else {
            return;
        };
        let done = self.steps.entry(step).or_default();
        done.times = done.times.saturating_add(1);
        done.solved |= solved;
        let before = done.returns.unwrap_or_default();
        done.returns = Some(before.review(attempt.grade(), today));
    }

    /// The steps that are done and those there are.
    pub fn share(&self, course: &Coursebook) -> (usize, usize) {
        let mut all = 0;
        let done = course.steps().inspect(|_| all += 1).filter(|(_, step)| {
            let known = self.steps.get(&step.id);
            known.is_some_and(|done| done.solved)
        });
        (done.count(), all)
    }

    /// The tasks that come back today, in the order of the course.
    pub fn due(&self, course: &Coursebook, today: u64) -> Vec<u32> {
        let waits = |step: &Step| {
            let returns = self.steps.get(&step.id).and_then(|done| done.returns);
            returns.is_some_and(|schedule| schedule.is_due(today))
        };
        course
            .steps()
            .filter(|(_, step)| waits(step))
            .map(|(_, step)| step.id)
            .collect()
    }

    /// Where the student goes on: the step open last, otherwise the first that is not done.
    pub fn resume(&self, course: &Coursebook) -> Option<Place> {
        let last = self.at.and_then(|id| course.place_of(id));
        last.or_else(|| {
            let open = |step: &Step| !self.steps.get(&step.id).is_some_and(|done| done.solved);
            course
                .steps()
                .find(|(_, step)| open(step))
                .or_else(|| course.steps().next())
                .map(|(place, _)| place)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MATE_IN_TWO: &str = "6k1/5ppp/8/8/8/8/5PPP/R2R2K1 w - - 0 1";

    fn find(pgn: &str, fen: &str) -> Step {
        let task = Task::Find {
            moves: MoveTree::from_pgn(fen, pgn).expect("moves"),
            tries: 2,
            hints: vec!["Look at the back rank.".to_owned()],
        };
        Step {
            words: "White wins.".to_owned(),
            ..Step::new(7, "Back rank", task)
        }
    }

    fn course() -> Coursebook {
        let mut course = Coursebook::new("Attack", "Nora", 1);
        let read = Step {
            words: "The king in the centre.".to_owned(),
            ..Step::new(1, "Why", Task::Read)
        };
        let line = Step::new(
            2,
            "The line",
            Task::Line {
                moves: MoveTree::from_pgn(START_FEN, "1. e4 {space} e5 (1... c5) 2. Nf3").unwrap(),
                from_memory: true,
                tries: 0,
            },
        );
        let ask = Step {
            words: "Who is better?".to_owned(),
            ..Step::new(
                3,
                "A question",
                Task::Ask {
                    answers: vec![
                        Answer {
                            text: "White".to_owned(),
                            right: true,
                            why: "More space.".to_owned(),
                        },
                        Answer {
                            text: "Black".to_owned(),
                            ..Answer::default()
                        },
                    ],
                    tries: 1,
                },
            )
        };
        course.chapters[0].steps = vec![read, line];
        course.chapters.push(Chapter {
            title: "Tasks".to_owned(),
            steps: vec![
                find(
                    "1. Rd8# (1. Ra8# {also mate}) (1. h3 $4 {It gives time.})",
                    MATE_IN_TWO,
                ),
                ask,
            ],
            ..Chapter::default()
        });
        course
    }

    #[test]
    fn a_course_comes_back_from_its_file() {
        let course = course();
        assert_eq!(course.gaps(), []);
        let packed = course.pack().unwrap();
        assert_eq!(Coursebook::unpack(&packed).unwrap(), course);
    }

    #[test]
    fn nothing_in_a_file_is_believed() {
        let course = course();
        assert!(Coursebook::unpack(b"something else").is_err());
        let packed = course.pack().unwrap();
        for length in 0..packed.len() {
            assert!(Coursebook::unpack(&packed[..length]).is_err(), "{length}");
        }
        let refused = |change: fn(&mut Coursebook)| {
            let mut broken = course.clone();
            change(&mut broken);
            Coursebook::unpack(&broken.pack().unwrap()).unwrap_err()
        };
        let moves = |course: &mut Coursebook, uci: &str| {
            let step = &mut course.chapters[0].steps[1];
            step.task.moves_mut().unwrap().children[0].uci = uci.to_owned();
        };
        assert!(refused(|course| course.id = "../../evil".to_owned()).contains("name"));
        assert!(refused(|course| course.chapters[0].steps[0].id = 2).contains("number 2"));
        assert!(refused(|course| course.chapters[0].steps[0].fen = "x".to_owned()).contains("Why"));
        let mut broken = course.clone();
        moves(&mut broken, "e2e5");
        assert!(Coursebook::unpack(&broken.pack().unwrap()).is_err());
        // A wrong name of a move is put right.
        let mut renamed = course.clone();
        let tree = renamed.chapters[0].steps[1].task.moves_mut().unwrap();
        tree.children[0].san = "a lie".to_owned();
        assert_eq!(
            Coursebook::unpack(&renamed.pack().unwrap()).unwrap(),
            course
        );
    }

    #[test]
    fn a_small_file_cannot_fill_the_memory() {
        let mut out = MAGIC.to_vec();
        out.push(VERSION);
        let mut packer = ZlibEncoder::new(out, Compression::best());
        let spaces = vec![b' '; 1 << 20];
        for _ in 0..80 {
            packer.write_all(&spaces).unwrap();
        }
        let bomb = packer.finish().unwrap();
        assert!(bomb.len() < 1 << 20);
        assert_eq!(
            Coursebook::unpack(&bomb).unwrap_err(),
            "The course is too large."
        );
    }

    #[test]
    fn a_long_line_is_kept_and_one_without_end_is_not() {
        let dance = ["g1f3", "g8f6", "f3g1", "f6g8"].map(str::to_owned);
        let moves: Vec<String> = dance.iter().cycle().take(600).cloned().collect();
        let tree = MoveTree::from_mainline(START_FEN, &moves).unwrap();
        let mut course = Coursebook::new("Long", "", 1);
        let task = Task::Line {
            moves: tree,
            from_memory: false,
            tries: 1,
        };
        course.chapters[0].steps = vec![Step::new(1, "Dance", task)];
        let again = Coursebook::unpack(&course.pack().unwrap()).unwrap();
        assert_eq!(again, course);
        let node = |parent: &str| format!(r#"{{"parent":{parent},"uci":"g1f3","san":""}}"#);
        let text = format!(r#"{{"start_fen":"","nodes":[{}]}}"#, node("0"));
        assert!(
            MoveTree::decode(&text).is_err(),
            "a move that follows itself"
        );
        let chain: Vec<String> = (0..5000)
            .map(|at: usize| {
                node(
                    &at.checked_sub(1)
                        .map_or_else(|| "null".to_owned(), |before| before.to_string()),
                )
            })
            .collect();
        let text = format!(r#"{{"start_fen":"","nodes":[{}]}}"#, chain.join(","));
        assert!(MoveTree::decode(&text).unwrap_err().contains("too long"));
    }

    #[test]
    fn every_good_move_is_right_and_an_expected_mistake_is_explained() {
        let step = find(
            "1. Rd8# (1. Ra8# {also mate}) (1. h3 $4 {It gives time.})",
            MATE_IN_TWO,
        );
        for good in ["d1d8", "a1a8"] {
            let mut attempt = Attempt::at(&step).unwrap();
            assert_eq!(attempt.play(good), Outcome::Solved { reply: None });
            assert_eq!(attempt.grade(), 5);
        }
        let mut attempt = Attempt::at(&step).unwrap();
        assert_eq!(
            attempt.hint(),
            Some(Hint::Words("Look at the back rank.".into()))
        );
        assert_eq!(attempt.hint(), Some(Hint::From("d1".into())));
        assert_eq!(attempt.play("h2h3"), Outcome::Wrong { left: Some(1) });
        assert_eq!(attempt.said, "It gives time.");
        assert_eq!(attempt.play("g2g3"), Outcome::Failed);
        assert_eq!(attempt.said, "");
        assert_eq!(attempt.answer(), ["d1d8"]);
        assert_eq!(attempt.grade(), 1);
    }

    #[test]
    fn the_opponent_answers_and_a_last_answer_ends_it() {
        let step = find("1. e4 e5 2. Nf3 Nc6", START_FEN);
        let mut attempt = Attempt::at(&step).unwrap();
        let reply = "e7e5".to_owned();
        assert_eq!(attempt.play("e2e4"), Outcome::Right { reply });
        let reply = Some("b8c6".to_owned());
        assert_eq!(attempt.play("g1f3"), Outcome::Solved { reply });
    }

    #[test]
    fn from_memory_only_the_main_line_counts() {
        let course = course();
        let mut attempt = Attempt::at(&course.chapters[0].steps[1]).unwrap();
        for _ in 0..9 {
            assert_eq!(attempt.play("d2d4"), Outcome::Wrong { left: None });
        }
        assert!(matches!(attempt.play("e2e4"), Outcome::Right { .. }));
        assert_eq!(attempt.said, "space");
        assert_eq!(attempt.play("g1f3"), Outcome::Solved { reply: None });
        assert!(Attempt::at(&course.chapters[0].steps[0]).is_none());
    }

    #[test]
    fn questions_have_tries_too() {
        let course = course();
        let ask = course
            .step(Place {
                chapter: 1,
                step: 1,
            })
            .unwrap();
        let mut attempt = Attempt::at(ask).unwrap();
        assert_eq!(attempt.choose(1), Outcome::Failed);
        let mut attempt = Attempt::at(ask).unwrap();
        assert_eq!(attempt.choose(0), Outcome::Solved { reply: None });
        assert_eq!(attempt.said, "More space.");
    }

    #[test]
    fn a_step_goes_up_and_down_over_chapters() {
        let mut course = course();
        let at = |chapter, step| Place { chapter, step };
        assert_eq!(course.shift(at(0, 1), true), at(1, 0));
        assert_eq!(course.chapters[1].steps.len(), 3);
        assert_eq!(course.shift(at(1, 0), false), at(0, 1));
        assert_eq!(course.shift(at(0, 0), false), at(0, 0));
        assert_eq!(course.shift(at(1, 1), true), at(1, 1));
        assert_eq!(course.after(at(0, 1)), Some(at(1, 0)));
        assert_eq!(course.before(at(1, 0)), Some(at(0, 1)));
        assert_eq!(course.after(at(1, 1)), None);
    }

    #[test]
    fn progress_counts_and_brings_mistakes_back() {
        let course = course();
        let mut progress = Progress::default();
        assert_eq!(progress.resume(&course), Some(Place::default()));
        progress.read(1);
        let step = course
            .step(Place {
                chapter: 1,
                step: 0,
            })
            .unwrap();
        let mut attempt = Attempt::at(step).unwrap();
        attempt.play("g2g3");
        progress.tried(step.id, &attempt, 10);
        assert_eq!(progress.steps.get(&7), None, "it is still open");
        attempt.play("g2g4");
        progress.tried(step.id, &attempt, 10);
        assert_eq!(progress.share(&course), (1, 4));
        assert!(progress.due(&course, 10).is_empty());
        assert_eq!(progress.due(&course, 11), [7]);
        let mut attempt = Attempt::at(step).unwrap();
        attempt.play("d1d8");
        progress.tried(step.id, &attempt, 11);
        assert_eq!(progress.share(&course), (2, 4));
        let text = serde_json::to_string(&progress).unwrap();
        assert_eq!(serde_json::from_str::<Progress>(&text).unwrap(), progress);
    }

    #[test]
    fn what_is_missing_is_named() {
        let mut course = Coursebook::new("Empty", "", 2);
        assert_eq!(course.gaps()[0].what, "This chapter has no steps.");
        let ask = Task::Ask {
            answers: vec![Answer::default()],
            tries: 1,
        };
        course.chapters[0].steps = vec![
            Step::new(1, "", Task::Read),
            find("1. h3 $4", MATE_IN_TWO),
            Step::new(3, "", ask),
        ];
        let named: Vec<_> = course.gaps().iter().map(|gap| gap.what).collect();
        assert_eq!(
            named,
            [
                "There is nothing to read.",
                "Play the right answer on the board.",
                "Write the question."
            ]
        );
    }

    #[test]
    fn studies_and_puzzles_become_parts_of_a_course() {
        let mut study = Study::new("Ruy Lopez");
        study.chapters[0].tree = MoveTree::from_pgn(START_FEN, "1. e4 e5").unwrap();
        study.chapters[0].orientation = "black".to_owned();
        let mut course = Coursebook::from_study(&study, 1);
        let puzzle = Puzzle {
            id: "one".to_owned(),
            fen: MATE_IN_TWO.to_owned(),
            solution: vec!["d1d8".to_owned()],
            themes: Vec::new(),
            rating: 900,
        };
        let step = Step::from_puzzle(course.free_id(), &puzzle).unwrap();
        course.chapters[0].steps.push(step);
        assert!(course.chapters[0].steps[0].black_below);
        assert_eq!(course.gaps(), []);
        course.check().unwrap();
        let step = &mut course.chapters[0].steps[1];
        step.begin_at(START_FEN).unwrap();
        assert!(step.task.moves().unwrap().children.is_empty());
    }
}
