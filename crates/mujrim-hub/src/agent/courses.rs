//! Courses: writing them, giving them to students, and opening those of others.

use std::path::PathBuf;

use mujrim_study::coursebook::{
    Answer, Chapter, Coursebook, Place, Progress, Step, Task, USUAL_TRIES,
};
use mujrim_study::move_tree::MoveTree;
use mujrim_study::opening::START_FEN;
use serde_json::{Map, Value, json};

use super::input::{Nothing, choice, input, tool};
use super::{Tool, open_library, unconfirmed, write_file};
use crate::app_core::course_shelf::{self, Computer, Entry, Greeting, Maker};
use crate::app_core::logic;

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.courses.list",
        Nothing,
        list,
        "List the courses on this computer: own ones, and those that others made for it.",
    ),
    tool!(
        "app.courses.read",
        Read,
        read,
        "Return an own course with its chapters and steps, and what is missing before it can be \
         given away. Of a course by somebody else only the titles and the progress are returned.",
    ),
    tool!(
        "app.courses.create",
        Create,
        create,
        "Begin a course, empty or from the chapters of a study.",
    ),
    tool!(
        "app.courses.change",
        Change,
        change,
        "Change the title, text, author or level of an own course.",
    ),
    tool!(
        "app.courses.chapter",
        PutChapter,
        put_chapter,
        "Add a chapter to an own course, or rename one.",
    ),
    tool!(
        "app.courses.step",
        PutStep,
        put_step,
        "Add a step to an own course, or replace the one with the number `step`: a text, a line of \
         moves, an exercise or a question.",
    ),
    tool!(
        "app.courses.remove",
        Remove,
        remove,
        "Take a step or a chapter out of an own course. Needs \"confirm\": true.",
    ),
    tool!(
        "app.courses.delete",
        Delete,
        delete,
        "Delete a course from this computer. Needs \"confirm\": true.",
    ),
    tool!(
        "app.courses.key",
        Nothing,
        key,
        "Return the key of this computer, which a student sends to the author of a course, and the \
         fingerprints by which people compare keys. The recovery code is shown in the window only.",
    ),
    tool!(
        "app.courses.give",
        Give,
        give,
        "Write an own course as an .mjr file that opens on the computer of one student only, or \
         in every Mujrim.",
    ),
    tool!(
        "app.courses.open",
        Open,
        open,
        "Put an .mjr file that was made for this computer on the shelf.",
    ),
];

input!(Read {
    /// The key of the course, as in the list.
    course: String,
});

input!(Create {
    /// Title of the course. Default: that of the study.
    title: Option<String>,
    /// Name of the author. Default: the name of the person here.
    author: Option<String>,
    /// Id of a study whose chapters become those of the course.
    study: Option<String>,
});

input!(Change {
    /// The key of the course, as in the list.
    course: String,
    /// Its new title.
    title: Option<String>,
    /// What it is about.
    about: Option<String>,
    /// Name of the author.
    author: Option<String>,
    /// For whom it is, as in "1400 to 1800".
    level: Option<String>,
});

input!(PutChapter {
    /// The key of the course, as in the list.
    course: String,
    /// The number of a chapter to rename, from 1. Default: a new chapter at the end.
    chapter: Option<usize>,
    /// Title of the chapter.
    title: String,
    /// What the chapter is about.
    about: Option<String>,
});

choice!(Kind {
    Text = "text",
    Line = "line",
    Exercise = "exercise",
    Question = "question",
});

input!(PutStep {
    /// The key of the course, as in the list.
    course: String,
    /// The number of a step to replace. Default: a new step.
    step: Option<u32>,
    /// The chapter that gets a new step, from 1. Default: the last one.
    chapter: Option<usize>,
    /// What kind of step it is.
    kind: Kind,
    /// Title of the step.
    title: String,
    /// What the author says to it, or the question.
    words: Option<String>,
    /// The position it begins in, as FEN. Default: the first position of a game.
    fen: Option<String>,
    /// The moves of a line or the answer of an exercise as PGN, with variations and comments. In an
    /// exercise, other good answers are variations, and a move with ? is a mistake to expect.
    pgn: Option<String>,
    /// Arrows and squares of the first position, as in "cal:Gd1h5" and "csl:Rf7".
    shapes: Option<Vec<String>>,
    /// Whether the student looks from the side of Black.
    black_below: Option<bool>,
    /// Whether the student plays a line from memory afterwards.
    from_memory: Option<bool>,
    /// How often an answer may be wrong before it is shown. 0 is any number. Default: 3.
    tries: Option<u32>,
    /// Hints of an exercise, the first one first.
    hints: Option<Vec<String>>,
    /// The answers of a question, each as {"text": …, "right": true, "why": …}.
    answers: Option<Vec<Map<String, Value>>>,
});

input!(Remove {
    /// The key of the course, as in the list.
    course: String,
    /// The number of the step.
    step: Option<u32>,
    /// The number of a whole chapter, from 1, in place of a step.
    chapter: Option<usize>,
    /// Has to be true for anything to be removed.
    confirm: Option<bool>,
});

input!(Delete {
    /// The key of the course, as in the list.
    course: String,
    /// Has to be true for anything to be deleted.
    confirm: Option<bool>,
});

input!(Give {
    /// The key of the course, as in the list.
    course: String,
    /// Name of the student. It stands over every page of the course.
    student: Option<String>,
    /// The key of the student's computer, which begins with "mujrim:". Default: the one this
    /// student had the last time.
    address: Option<String>,
    /// In place of a student: the file opens in every Mujrim, and in no other program. Our code is
    /// public, so this is no protection against somebody skilled.
    everyone: Option<bool>,
    /// The .mjr file to write.
    path: PathBuf,
    /// Replace the file if it exists.
    confirm: Option<bool>,
});

input!(Open {
    /// The .mjr file.
    path: PathBuf,
});

fn maker_json(maker: &Maker) -> Value {
    json!({
        "author": maker.name,
        "fingerprint": maker.fingerprint,
        "made_for": maker.student.as_deref().unwrap_or("everyone"),
    })
}

fn entry_json(entry: &Entry) -> Value {
    json!({
        "course": entry.key,
        "title": entry.title,
        "about": entry.about,
        "level": entry.level,
        "own": entry.made_by.is_none(),
        "made_by": entry.made_by.as_ref().map(maker_json),
        "steps": entry.steps,
        "steps_done": entry.done,
        "to_repeat_today": entry.due,
    })
}

fn list(_: Nothing) -> Result<Value, String> {
    let shelf = course_shelf::shelf(logic::today_day());
    Ok(json!({
        "courses": shelf.courses.iter().map(entry_json).collect::<Vec<_>>(),
        "not_readable": shelf.troubles,
    }))
}

fn step_json(step: &Step) -> Value {
    let mut shown = json!({
        "step": step.id,
        "kind": step.task.name(),
        "title": step.title,
        "words": step.words,
        "fen": step.fen,
        "black_below": step.black_below,
        "shapes": step.shapes,
        "tries": step.task.tries(),
        "pgn": step.task.moves().map(MoveTree::to_pgn),
    });
    match &step.task {
        Task::Line { from_memory, .. } => shown["from_memory"] = (*from_memory).into(),
        Task::Find { hints, .. } => shown["hints"] = hints.clone().into(),
        Task::Ask { answers, .. } => shown["answers"] = json!(answers),
        Task::Read => {}
    }
    shown
}

fn course_json(key: &str, course: &Coursebook) -> Value {
    let chapters = course.chapters.iter().map(|chapter| {
        json!({
            "title": chapter.title,
            "about": chapter.about,
            "steps": chapter.steps.iter().map(step_json).collect::<Vec<_>>(),
        })
    });
    let missing = course.gaps().into_iter().map(|gap| {
        let place = gap.step.map(|step| Place {
            chapter: gap.chapter,
            step,
        });
        let step = place.and_then(|place| course.step(place));
        json!({
            "chapter": gap.chapter + 1,
            "step": step.map(|step| step.id),
            "what": gap.what,
        })
    });
    json!({
        "course": key,
        "title": course.title,
        "about": course.about,
        "author": course.author,
        "level": course.level,
        "chapters": chapters.collect::<Vec<_>>(),
        "missing": missing.collect::<Vec<_>>(),
    })
}

/// What may be told of a course that somebody else made.
fn outline(key: &str, maker: &Maker, course: &Coursebook, progress: &Progress) -> Value {
    let chapters = course.chapters.iter().map(|chapter| {
        let steps = chapter.steps.iter().map(|step| {
            let done = progress.steps.get(&step.id).is_some_and(|it| it.solved);
            json!({ "step": step.id, "title": step.title, "kind": step.task.name(), "done": done })
        });
        json!({ "title": chapter.title, "steps": steps.collect::<Vec<_>>() })
    });
    json!({
        "course": key,
        "title": course.title,
        "made_by": maker_json(maker),
        "chapters": chapters.collect::<Vec<_>>(),
        "note": "This course came locked. Its content is shown in the window only.",
    })
}

fn read(input: Read) -> Result<Value, String> {
    let opened = course_shelf::open(&input.course)?;
    Ok(match &opened.made_by {
        None => course_json(&opened.key, &opened.course),
        Some(maker) => outline(&opened.key, maker, &opened.course, &opened.progress),
    })
}

fn own(key: &str) -> Result<Coursebook, String> {
    let opened = course_shelf::open(key)?;
    if opened.made_by.is_some() {
        return Err("Only the author can change this course.".to_owned());
    }
    Ok(opened.course)
}

fn keep(mut course: Coursebook) -> Result<Value, String> {
    let key = course_shelf::save(&mut course)?;
    Ok(course_json(&key, &course))
}

fn create(input: Create) -> Result<Value, String> {
    let seed = course_shelf::seed();
    let mut course = match input.study {
        Some(id) => {
            let study = open_library()?
                .load_study(&id)
                .map_err(|error| format!("the study '{id}' could not be read: {error}"))?;
            Coursebook::from_study(&study, seed)
        }
        None => Coursebook::new("My course", "", seed),
    };
    if let Some(title) = input.title {
        course.title = title;
    }
    if let Some(author) = input.author {
        course.author = author;
    } else if course.author.is_empty() {
        course.author = crate::app_core::settings::AppSettings::load().player_name;
    }
    keep(course)
}

fn change(input: Change) -> Result<Value, String> {
    let mut course = own(&input.course)?;
    for (part, text) in [
        (&mut course.title, input.title),
        (&mut course.about, input.about),
        (&mut course.author, input.author),
        (&mut course.level, input.level),
    ] {
        if let Some(text) = text {
            *part = text;
        }
    }
    keep(course)
}

/// The place of a chapter that is counted from 1.
fn chapter_at(course: &Coursebook, number: usize) -> Result<usize, String> {
    match number.checked_sub(1) {
        Some(index) if index < course.chapters.len() => Ok(index),
        _ => Err(format!("field 'chapter': there is no chapter {number}")),
    }
}

fn put_chapter(input: PutChapter) -> Result<Value, String> {
    let mut course = own(&input.course)?;
    let index = match input.chapter {
        Some(number) => chapter_at(&course, number)?,
        None => {
            course.chapters.push(Chapter::default());
            course.chapters.len() - 1
        }
    };
    let chapter = &mut course.chapters[index];
    chapter.title = input.title;
    if let Some(about) = input.about {
        chapter.about = about;
    }
    keep(course)
}

fn task(input: &PutStep, fen: &str) -> Result<Task, String> {
    let tries = match input.tries {
        None => USUAL_TRIES,
        Some(tries) => u8::try_from(tries).map_err(|_| "field 'tries': at most 255")?,
    };
    let moves = || {
        let pgn = input.pgn.as_deref().unwrap_or_default();
        MoveTree::from_pgn(fen, pgn).map_err(|error| format!("field 'pgn': {error}"))
    };
    Ok(match input.kind {
        Kind::Text => Task::Read,
        Kind::Line => Task::Line {
            moves: moves()?,
            from_memory: input.from_memory.unwrap_or(false),
            tries,
        },
        Kind::Exercise => Task::Find {
            moves: moves()?,
            tries,
            hints: input.hints.clone().unwrap_or_default(),
        },
        Kind::Question => {
            let answers = input.answers.clone().unwrap_or_default().into_iter();
            let answers = answers
                .map(|answer| serde_json::from_value::<Answer>(answer.into()))
                .collect::<Result<_, _>>()
                .map_err(|error| format!("field 'answers': {error}"))?;
            Task::Ask { answers, tries }
        }
    })
}

fn put_step(input: PutStep) -> Result<Value, String> {
    let mut course = own(&input.course)?;
    types::init();
    let fen = match &input.fen {
        Some(fen) => types::Board::from_fen(fen)
            .map_err(|error| format!("field 'fen': {error}"))?
            .to_fen(),
        None => START_FEN.to_owned(),
    };
    let step = Step {
        words: input.words.clone().unwrap_or_default(),
        black_below: input.black_below.unwrap_or(false),
        shapes: input.shapes.clone().unwrap_or_default(),
        fen: fen.clone(),
        ..Step::new(
            input.step.unwrap_or_else(|| course.free_id()),
            input.title.clone(),
            task(&input, &fen)?,
        )
    };
    match input.step {
        Some(id) => {
            let place = course.place_of(id).ok_or_else(|| no_step(id))?;
            course.chapters[place.chapter].steps[place.step] = step;
        }
        None => {
            if course.chapters.is_empty() {
                course.chapters.push(Chapter::default());
            }
            let number = input.chapter.unwrap_or(course.chapters.len());
            let chapter = chapter_at(&course, number)?;
            course.chapters[chapter].steps.push(step);
        }
    }
    keep(course)
}

fn no_step(id: u32) -> String {
    format!("field 'step': there is no step {id}")
}

fn remove(input: Remove) -> Result<Value, String> {
    let mut course = own(&input.course)?;
    let what = match (input.step, input.chapter) {
        (Some(id), None) => {
            let place = course.place_of(id).ok_or_else(|| no_step(id))?;
            let step = course.chapters[place.chapter].steps.remove(place.step);
            step_json(&step)
        }
        (None, Some(number)) => {
            let chapter = course.chapters.remove(chapter_at(&course, number)?);
            json!({ "title": chapter.title, "steps": chapter.steps.len() })
        }
        _ => return Err("Name either a step or a chapter.".to_owned()),
    };
    if input.confirm != Some(true) {
        return Ok(unconfirmed("would_remove", &what));
    }
    keep(course)
}

fn delete(input: Delete) -> Result<Value, String> {
    let opened = course_shelf::open(&input.course)?;
    let what = json!({ "course": opened.key, "title": opened.course.title });
    if input.confirm != Some(true) {
        return Ok(unconfirmed("would_delete", &what));
    }
    course_shelf::delete(&input.course)?;
    Ok(json!({ "done": true, "deleted": what }))
}

fn key(_: Nothing) -> Result<Value, String> {
    let computer = Computer::this()?;
    Ok(json!({
        "address": computer.address,
        "fingerprint": computer.fingerprint,
        "fingerprint_as_author": computer.author,
    }))
}

fn give(input: Give) -> Result<Value, String> {
    let confirmed = input.confirm.unwrap_or(false);
    let everyone = input.everyone.unwrap_or(false);
    let student = match input.student {
        Some(_) if everyone => return Err("Name either a student or everyone.".to_owned()),
        Some(student) => student,
        None if everyone => {
            let locked = course_shelf::lock_for_everyone(&input.course)?;
            return write_file(&input.path, &locked, confirmed);
        }
        None => return Err("field 'student': who is the course for?".to_owned()),
    };
    let address = match input.address {
        Some(address) => address,
        None => course_shelf::students()
            .remove(student.trim())
            .ok_or("field 'address': the key of this student is not known yet")?,
    };
    let locked = course_shelf::lock_for(&input.course, &student, &address)?;
    let written = write_file(&input.path, &locked, confirmed)?;
    course_shelf::note_student(&student, Some(&address))?;
    Ok(written)
}

fn open(input: Open) -> Result<Value, String> {
    let received = course_shelf::receive(&input.path)?;
    let (author, warning) = match received.greeting {
        Greeting::First => ("new", None),
        Greeting::Known => ("known", None),
        Greeting::Own => ("yourself", None),
        Greeting::SameName { other } => (
            "new",
            Some(format!(
                "You know another author of this name, with the fingerprint {other}. Ask them \
                 before you trust this course."
            )),
        ),
    };
    Ok(json!({
        "course": received.key,
        "title": received.title,
        "made_by": maker_json(&received.maker),
        "author": author,
        "warning": warning,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};
    use crate::app_core::course_shelf::test_support::from_elsewhere;
    use crate::app_core::storage;

    fn add(course: &Value, step: Value) -> Value {
        let mut step = step;
        step["course"] = course["course"].clone();
        call("app.courses.step", step)
    }

    fn written() -> Value {
        let course = call("app.courses.create", json!({ "title": "Forks" }));
        let text = json!({ "kind": "text", "title": "Why", "words": "Two at once." });
        add(&course, text);
        let line = json!({
            "kind": "exercise", "title": "Find it", "fen": "r3k3/8/8/3N4/8/8/8/4K3 w - - 0 1",
            "pgn": "1. Nc7+ {Both.}", "hints": ["The king."], "tries": 2,
        });
        add(&course, line)
    }

    #[test]
    fn a_course_is_written_step_by_step() {
        let course = written();
        assert_eq!(course["missing"], json!([]));
        let steps = &course["chapters"][0]["steps"];
        assert_eq!(steps[1]["kind"], "Exercise");
        assert!(steps[1]["pgn"].as_str().unwrap().contains("Nc7+ {Both.}"));
        let question = json!({
            "step": 1, "kind": "question", "title": "Who?", "words": "Who is better?",
            "answers": [{ "text": "White", "right": true }, { "text": "Black", "right": false }],
        });
        let course = add(&course, question);
        assert_eq!(
            course["chapters"][0]["steps"][0]["answers"][0]["text"],
            "White"
        );
        let (step, key) = (json!(1), &course["course"]);
        let asked = call("app.courses.remove", json!({ "course": key, "step": step }));
        assert_eq!(asked["done"], false);
        let yes = json!({ "course": key, "step": step, "confirm": true });
        let left = call("app.courses.remove", yes);
        assert_eq!(left["chapters"][0]["steps"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_course_is_made_for_everyone() {
        let course = written();
        let path = storage::data_dir().join("all.mjr");
        let give = json!({ "course": course["course"], "path": path });
        refused("app.courses.give", give.clone());
        let mut both = give.clone();
        both["everyone"] = json!(true);
        call("app.courses.give", both.clone());
        let back = call("app.courses.open", json!({ "path": path }));
        assert_eq!(back["made_by"]["made_for"], "everyone");
        both["student"] = json!("Emil");
        refused("app.courses.give", both);
    }

    #[test]
    fn a_course_is_made_for_one_student() {
        let course = written();
        let me = call("app.courses.key", json!({}));
        assert!(!me.to_string().contains("recovery"));
        let path = storage::data_dir().join("forks.mjr");
        let give = json!({
            "course": course["course"], "student": "Emil", "address": me["address"], "path": path,
        });
        call("app.courses.give", give.clone());
        refused("app.courses.give", give);
        let back = call("app.courses.open", json!({ "path": path }));
        assert_eq!(back["author"], "yourself");
        let wrong = json!({
            "course": course["course"], "student": "Nora", "path": path, "confirm": true,
        });
        refused("app.courses.give", wrong);
    }

    #[test]
    fn what_others_wrote_is_not_handed_out() {
        let nora = locker::Secret::new().unwrap();
        let path = from_elsewhere("Centre", "Nora", &nora);
        let found = call("app.courses.open", json!({ "path": path }));
        let key = &found["course"];
        let shown = call("app.courses.read", json!({ "course": key }));
        assert_eq!(shown["made_by"]["made_for"], "Emil");
        assert!(!shown.to_string().contains("Pieces need room"));
        refused(
            "app.courses.change",
            json!({ "course": key, "title": "Mine" }),
        );
        let give = json!({
            "course": key, "student": "Else", "address": "mujrim:x",
            "path": storage::data_dir().join("stolen.mjr"),
        });
        refused("app.courses.give", give);
    }
}
