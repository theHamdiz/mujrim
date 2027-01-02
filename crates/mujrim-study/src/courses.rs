//! Opening courses: explained lines to step through and then to play from memory.
//!
//! `courses.txt` holds them. `#` starts a course, the line after it says what the course is about,
//! and `##` starts a line of moves in standard notation. Words in braces explain the move before
//! them. What is said about a move counts for every line of the course that begins the same way.

use std::collections::HashMap;
use std::sync::OnceLock;

use types::Board;

use crate::opening::PrepSide;
use crate::pgn;

const TEXT: &str = include_str!("courses.txt");

/// What an opening is like, each from 1 to 5.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Character {
    /// Quiet and positional at 1, tactical at 5.
    pub tactical: u8,
    /// Defensive at 1, aggressive at 5.
    pub aggressive: u8,
    /// Little to learn at 1, very much at 5.
    pub study: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Course {
    pub id: &'static str,
    pub title: &'static str,
    /// The side that learns.
    pub side: PrepSide,
    pub character: Character,
    pub about: &'static str,
    pub lines: Vec<CourseLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CourseLine {
    pub name: &'static str,
    /// From the first move of the game, in UCI notation.
    pub moves: Vec<String>,
    /// What is said about each move. Empty where nothing is.
    pub notes: Vec<&'static str>,
}

impl Course {
    /// Names a line in the saved progress, whatever is added to the course later.
    pub fn line_id(&self, line: &CourseLine) -> String {
        format!("{}/{}", self.id, line.name)
    }

    /// How many moves the line has in common with one of the lines before it.
    pub fn departure(&self, line: &CourseLine) -> usize {
        self.lines
            .iter()
            .take_while(|other| other.name != line.name)
            .map(|other| {
                let same = other.moves.iter().zip(&line.moves);
                same.take_while(|(a, b)| a == b).count()
            })
            .max()
            .unwrap_or(0)
    }

    /// The line that goes on with `uci` after the moves that were `played`.
    pub fn other_line(&self, played: &[String], uci: &str) -> Option<&CourseLine> {
        self.lines.iter().find(|line| {
            line.moves.starts_with(played)
                && line.moves.get(played.len()).is_some_and(|mv| mv == uci)
        })
    }

    /// The moves that all lines have in common, which show what the opening is.
    pub fn stem(&self) -> &[String] {
        let Some(first) = self.lines.first() else {
            return &[];
        };
        let shared = self.lines.iter().fold(first.moves.len(), |shared, line| {
            let same = first.moves.iter().zip(&line.moves);
            shared.min(same.take_while(|(a, b)| a == b).count())
        });
        &first.moves[..shared]
    }
}

/// Every course, read once.
pub fn all() -> &'static [Course] {
    static COURSES: OnceLock<Vec<Course>> = OnceLock::new();
    COURSES.get_or_init(|| read(TEXT).expect("the courses are checked by a test"))
}

pub fn find(id: &str) -> Option<&'static Course> {
    all().iter().find(|course| course.id == id)
}

/// A line by the id that [`Course::line_id`] gives it.
pub fn find_line(id: &str) -> Option<(&'static Course, &'static CourseLine)> {
    let (course, name) = id.split_once('/')?;
    let course = find(course)?;
    let line = course.lines.iter().find(|line| line.name == name)?;
    Some((course, line))
}

fn read(text: &'static str) -> Result<Vec<Course>, String> {
    types::init();
    let mut courses: Vec<Course> = Vec::new();
    let mut said = HashMap::new();
    let mut name = "";
    for row in text.lines().filter(|row| !row.is_empty()) {
        if let Some(line) = row.strip_prefix("## ") {
            name = line;
        } else if let Some(head) = row.strip_prefix("# ") {
            courses.push(heading(head).ok_or_else(|| format!("bad heading: {head}"))?);
            said.clear();
            name = "";
        } else {
            let course = courses.last_mut().ok_or("text before the first course")?;
            if name.is_empty() {
                course.about = row;
            } else {
                let line = moves_of(name, row, &mut said)
                    .map_err(|error| format!("{}, {name}: {error}", course.title))?;
                course.lines.push(line);
            }
        }
    }
    Ok(courses)
}

fn heading(text: &'static str) -> Option<Course> {
    let mut parts = text.split(" | ");
    let (id, title) = (parts.next()?, parts.next()?);
    let side = match parts.next()? {
        "white" => PrepSide::White,
        "black" => PrepSide::Black,
        _ => return None,
    };
    let mut marks = parts.next()?.split(' ').map(|mark| mark.parse().ok());
    let character = Character {
        tactical: marks.next()??,
        aggressive: marks.next()??,
        study: marks.next()??,
    };
    Some(Course {
        id,
        title,
        side,
        character,
        about: "",
        lines: Vec::new(),
    })
}

/// What was said about the move that ends a row of moves.
type Said = HashMap<String, &'static str>;

fn moves_of(name: &'static str, row: &'static str, said: &mut Said) -> Result<CourseLine, String> {
    let mut board = Board::from_fen(crate::opening::START_FEN)?;
    let mut line = CourseLine {
        name,
        moves: Vec::new(),
        notes: Vec::new(),
    };
    let mut path = String::new();
    let mut rest = row.trim();
    while !rest.is_empty() {
        if let Some(note) = rest.strip_prefix('{') {
            let (note, after) = note.split_once('}').ok_or("a note without an end")?;
            *line.notes.last_mut().ok_or("a note before the moves")? = note;
            said.insert(path.clone(), note);
            rest = after.trim_start();
            continue;
        }
        let (san, after) = rest.split_once(' ').unwrap_or((rest, ""));
        let mv = pgn::resolve_uci(&board, san).ok_or_else(|| {
            let number = line.moves.len() / 2 + 1;
            format!("{san} cannot be played at move {number}")
        })?;
        board.make_move(mv);
        let uci = mv.to_uci();
        path.push_str(&uci);
        line.notes.push(said.get(&path).copied().unwrap_or(""));
        line.moves.push(uci);
        rest = after.trim_start();
    }
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_line_can_be_played_and_is_explained() {
        let courses = read(TEXT).unwrap_or_else(|error| panic!("{error}"));
        assert!(courses.len() >= 17);
        let mut ids = HashSet::new();
        for course in &courses {
            assert!(!course.about.is_empty(), "{}", course.title);
            assert!(course.lines.len() >= 4, "{}", course.title);
            let Character {
                tactical,
                aggressive,
                study,
            } = course.character;
            assert!(
                [tactical, aggressive, study]
                    .iter()
                    .all(|mark| (1..=5).contains(mark))
            );
            assert!(!course.stem().is_empty(), "{}", course.title);
            for line in &course.lines {
                assert!(ids.insert(course.line_id(line)), "{} twice", line.name);
                assert_eq!(line.moves.len(), line.notes.len());
                assert!(line.moves.len() >= 10, "{}: {}", course.title, line.name);
                let notes = line.notes.iter().filter(|note| !note.is_empty()).count();
                assert!(notes >= 2, "{}: {}", course.title, line.name);
            }
        }
    }

    #[test]
    fn a_move_of_another_line_is_known() {
        let italian = find("italian").expect("a course");
        let quiet = &italian.lines[0];
        // 5. d4 is the open centre, 5. a3 is in no line.
        assert_eq!(
            italian
                .other_line(&quiet.moves[..8], "d2d4")
                .map(|line| line.name),
            Some("The open centre")
        );
        assert!(italian.other_line(&quiet.moves[..8], "a2a3").is_none());
    }

    #[test]
    fn a_note_counts_for_every_line_that_begins_the_same_way() {
        let text =
            "# a | A | white | 1 2 3\nAbout.\n## One\ne4 {Centre.} e5\n## Two\ne4 c5 {Side.}";
        let courses = read(text).expect("a course");
        assert_eq!(courses[0].lines[1].notes, ["Centre.", "Side."]);
        assert_eq!(courses[0].stem(), ["e2e4"]);
        assert_eq!(courses[0].about, "About.");
    }

    #[test]
    fn a_wrong_move_is_named() {
        let text = "# a | A | white | 1 2 3\nAbout.\n## One\ne4 e5 Ke3";
        assert_eq!(
            read(text),
            Err("A, One: Ke3 cannot be played at move 2".to_owned())
        );
    }

    #[test]
    fn lines_are_found_by_their_id_and_begin_where_they_are_new() {
        let (course, line) = find_line("italian/The open centre").expect("a line");
        assert_eq!(course.line_id(line), "italian/The open centre");
        assert_eq!(course.departure(&course.lines[0]), 0);
        // 1. e4 e5 2. Nf3 Nc6 3. Bc4 Bc5 4. c3 Nf6, and then d4 in place of d3.
        assert_eq!(course.departure(line), 8);
        assert!(find_line("italian/nothing").is_none() && find_line("italian").is_none());
    }
}
