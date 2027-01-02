//! The courses on this computer: those of the person here, which can be changed, and those that
//! others made for it. What others made stays locked on the disk and is opened in memory only.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use locker::{Address, Author, Keys};
use mujrim_study::coursebook::{Coursebook, Progress};
use mujrim_study::durable;
use serde::{Deserialize, Serialize};

/// The ending of a course that is locked for one computer.
pub const LOCKED: &str = "mjr";
/// The ending of an own course, which is not.
const DRAFT: &str = "course";
/// A course may not grow beyond 64 MB, and a lock adds a few thousand bytes.
const LARGEST: u64 = 65 << 20;
const LONGEST_NAME: usize = 120;

fn folder() -> PathBuf {
    super::storage::data_dir().join("courses")
}

fn key_file() -> PathBuf {
    super::storage::data_dir().join("computer.key")
}

fn keys() -> Result<Keys, String> {
    Keys::open(&key_file()).map_err(|error| error.to_string())
}

/// What others need to know of this computer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Computer {
    /// The key a student sends to the author of a course.
    pub address: String,
    /// A short form of it, for people to compare.
    pub fingerprint: String,
    /// By this the students of the person here know who made a course.
    pub author: String,
}

impl Computer {
    fn of(keys: &Keys) -> Self {
        let address = keys.address();
        Self {
            address: address.to_text(),
            fingerprint: address.fingerprint().to_string(),
            author: keys.author().fingerprint().to_string(),
        }
    }

    pub fn this() -> Result<Self, String> {
        keys().map(|keys| Self::of(&keys))
    }

    /// Gives this computer the key it had before, from the recovery code.
    pub fn restore(code: &str) -> Result<Self, String> {
        Keys::restore(&key_file(), code)
            .map(|keys| Self::of(&keys))
            .map_err(|error| error.to_string())
    }
}

/// What brings the key back after a new installation. Only for the person here.
pub fn recovery_code() -> Result<String, String> {
    keys().map(|keys| keys.secret().recovery_code().to_string())
}

/// Who a course is from, if it is not an own one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Maker {
    /// The name that the course gives.
    pub name: String,
    pub fingerprint: String,
    /// The student it was made for. `None` if everyone with Mujrim can open it.
    pub student: Option<String>,
}

/// A course on the shelf. `made_by` is `None` for an own one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub title: String,
    pub about: String,
    pub level: String,
    pub made_by: Option<Maker>,
    pub done: usize,
    pub steps: usize,
    /// Tasks that come back today.
    pub due: usize,
}

/// A course in the hands of a student.
#[derive(Clone, Debug)]
pub struct Opened {
    pub key: String,
    pub made_by: Option<Maker>,
    pub course: Coursebook,
    pub progress: Progress,
}

impl Opened {
    fn entry(&self, today: u64) -> Entry {
        let (done, steps) = self.progress.share(&self.course);
        Entry {
            key: self.key.clone(),
            title: self.course.title.clone(),
            about: self.course.about.clone(),
            level: self.course.level.clone(),
            made_by: self.made_by.clone(),
            done,
            steps,
            due: self.progress.due(&self.course, today).len(),
        }
    }
}

/// What is on the shelf, and the files that could not be opened with the reason.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shelf {
    pub courses: Vec<Entry>,
    pub troubles: Vec<String>,
}

pub fn shelf(today: u64) -> Shelf {
    let mut shelf = Shelf::default();
    let Ok(files) = fs::read_dir(folder()) else {
        return shelf;
    };
    for path in files.flatten().map(|file| file.path()) {
        let ending = path.extension().and_then(|ending| ending.to_str());
        let name = path.file_stem().and_then(|name| name.to_str());
        let (Some(DRAFT | LOCKED), Some(key)) = (ending, name) else {
            continue;
        };
        match open(key) {
            Ok(opened) => shelf.courses.push(opened.entry(today)),
            Err(error) => shelf.troubles.push(format!("{key}: {error}")),
        }
    }
    let own = |entry: &Entry| entry.made_by.is_none();
    shelf.courses.sort_by(|one, other| {
        let names = one.title.to_lowercase().cmp(&other.title.to_lowercase());
        own(one).cmp(&own(other)).then(names)
    });
    shelf.troubles.sort();
    shelf
}

/// A key comes from tools too, so it may name nothing outside the folder.
fn file(key: &str, ending: &str) -> Result<PathBuf, String> {
    let plain = |letter: char| letter.is_ascii_alphanumeric() || letter == '-';
    if key.is_empty() || key.len() > 80 || !key.chars().all(plain) {
        return Err(format!("There is no course “{key}”."));
    }
    Ok(folder().join(format!("{key}.{ending}")))
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    let trouble = |error| format!("{} could not be read: {error}", path.display());
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(trouble)?
        .take(LARGEST + 1)
        .read_to_end(&mut bytes)
        .map_err(trouble)?;
    if bytes.len() as u64 > LARGEST {
        return Err("This file is too large for a course.".to_owned());
    }
    Ok(bytes)
}

pub fn open(key: &str) -> Result<Opened, String> {
    let (draft, locked) = (file(key, DRAFT)?, file(key, LOCKED)?);
    let (made_by, course) = if draft.is_file() {
        (None, Coursebook::unpack(&read(&draft)?)?)
    } else if locked.is_file() {
        let letter = Letter::open(&read(&locked)?, &keys()?)?;
        (Some(letter.maker()), letter.course)
    } else {
        return Err(format!("There is no course “{key}”."));
    };
    Ok(Opened {
        key: key.to_owned(),
        made_by,
        course,
        progress: progress(key)?,
    })
}

/// The next step writes it again.
fn progress(key: &str) -> Result<Progress, String> {
    durable::read_to_change(&file(key, "json")?)
}

pub fn save_progress(key: &str, progress: &Progress) -> Result<(), String> {
    let text = serde_json::to_string(progress).map_err(|error| error.to_string())?;
    durable::atomic_write_text(&file(key, "json")?, &text)
}

fn own_key(course: &Coursebook) -> String {
    format!("own-{}", course.id)
}

/// A number that no other course was begun with.
pub fn seed() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    u64::try_from(since.unwrap_or_default().as_nanos()).unwrap_or(u64::MAX)
}

/// Keeps an own course, and returns its key. One that did not change keeps its edition.
pub fn save(course: &mut Coursebook) -> Result<String, String> {
    course.check()?;
    let key = own_key(course);
    let path = file(&key, DRAFT)?;
    let before = read(&path)
        .and_then(|bytes| Coursebook::unpack(&bytes))
        .ok();
    let least = before.as_ref().map_or(0, |before| before.changed + 1);
    if let Some(mut before) = before {
        let edition = std::mem::replace(&mut before.changed, course.changed);
        if before == *course {
            course.changed = edition;
            return Ok(key);
        }
    }
    course.changed = (seed() / 1_000_000_000).max(least);
    durable::atomic_write(&path, &course.pack()?)?;
    Ok(key)
}

/// Takes a course from this computer, with what is known of its student.
pub fn delete(key: &str) -> Result<(), String> {
    for ending in [DRAFT, LOCKED, "json"] {
        let path = file(key, ending)?;
        if path.exists() {
            fs::remove_file(&path)
                .map_err(|error| format!("{} could not be deleted: {error}", path.display()))?;
        }
    }
    Ok(())
}

/// What is inside a locked file: a course, and whom it is for.
struct Letter {
    student: Option<String>,
    author: Author,
    course: Coursebook,
    /// Whether the person here made it.
    own: bool,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    student: String,
}

impl Letter {
    /// The envelope is one line, and the course follows.
    fn write(course: &Coursebook, student: &str) -> Result<Vec<u8>, String> {
        let envelope = Envelope {
            student: student.to_owned(),
        };
        let mut content = serde_json::to_vec(&envelope).map_err(|error| error.to_string())?;
        content.push(b'\n');
        content.extend(course.pack()?);
        Ok(content)
    }

    fn open(file: &[u8], keys: &Keys) -> Result<Self, String> {
        let opened = keys.unlock(file).map_err(|error| error.to_string())?;
        let end = opened.content.iter().take(4096).position(|&b| b == b'\n');
        let (envelope, course) = end
            .map(|end| (&opened.content[..end], &opened.content[end + 1..]))
            .ok_or("This file holds no course.")?;
        let envelope: Envelope =
            serde_json::from_slice(envelope).map_err(|_| "This file holds no course.")?;
        Ok(Self {
            // What counts is who can open it, not what the envelope says.
            student: (!opened.for_everyone).then(|| shortened(&envelope.student)),
            own: opened.author == keys.author(),
            author: opened.author,
            course: Coursebook::unpack(course)?,
        })
    }

    fn maker(&self) -> Maker {
        let name = shortened(&self.course.author);
        Maker {
            name: if name.is_empty() {
                "Unknown".to_owned()
            } else {
                name
            },
            fingerprint: self.author.fingerprint().to_string(),
            student: self.student.clone(),
        }
    }

    /// Courses of different authors never take each other's place.
    fn key(&self) -> String {
        let print = self.author.fingerprint().to_string().replace(' ', "-");
        format!("{}-{}", print.to_lowercase(), self.course.id)
    }
}

/// A name on one line that fits everywhere.
fn shortened(name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let line = words.join(" ");
    line.chars()
        .filter(|letter| !letter.is_control())
        .take(LONGEST_NAME)
        .collect()
}

/// An own course that is ready for others.
fn finished(key: &str) -> Result<Coursebook, String> {
    let opened = open(key)?;
    if opened.made_by.is_some() {
        return Err("Only the author can give this course to others.".to_owned());
    }
    if let Some(gap) = opened.course.gaps().first() {
        return Err(format!("The course is not finished. {}", gap.what));
    }
    Ok(opened.course)
}

/// Locks an own course for one student, who gave the key of their computer.
pub fn lock_for(key: &str, student: &str, address: &str) -> Result<Vec<u8>, String> {
    let course = finished(key)?;
    let student = shortened(student);
    if student.is_empty() {
        return Err("Write the name of the student.".to_owned());
    }
    let address = Address::from_text(address)
        .map_err(|_| "This is not the key of a computer. Ask the student to copy it again.")?;
    let content = Letter::write(&course, &student)?;
    Ok(locker::lock(&content, &address, keys()?.secret()))
}

/// Locks an own course so that it opens in every Mujrim and nowhere else.
pub fn lock_for_everyone(key: &str) -> Result<Vec<u8>, String> {
    let content = Letter::write(&finished(key)?, "")?;
    Ok(locker::lock(
        &content,
        &Address::everyone(),
        keys()?.secret(),
    ))
}

fn students_file() -> PathBuf {
    folder().join("students.json")
}

/// The keys of the students, by their names, so that a new edition needs no new question.
pub fn students() -> BTreeMap<String, String> {
    durable::read_to_show(&students_file())
}

/// Keeps the key of a student, or forgets it when there is none.
pub fn note_student(name: &str, address: Option<&str>) -> Result<BTreeMap<String, String>, String> {
    let mut known: BTreeMap<String, String> = durable::read_to_change(&students_file())?;
    let name = shortened(name);
    match address {
        Some(address) => known.insert(name, address.trim().to_owned()),
        None => known.remove(&name),
    };
    let text = serde_json::to_string_pretty(&known).map_err(|error| error.to_string())?;
    durable::atomic_write_text(&students_file(), &text)?;
    Ok(known)
}

/// A name for the file of a student, or for that of everyone.
pub fn file_name(title: &str, student: Option<&str>) -> String {
    let name = student.map_or_else(
        || title.to_owned(),
        |student| format!("{title} - {student}"),
    );
    let plain: String = name
        .chars()
        .map(|letter| {
            let fits = letter.is_alphanumeric() || " -_".contains(letter);
            if fits { letter } else { '_' }
        })
        .take(100)
        .collect();
    format!("{}.{LOCKED}", plain.trim())
}

/// A course that came from a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    pub key: String,
    pub title: String,
    pub maker: Maker,
    pub greeting: Greeting,
}

/// How well the author is known here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Greeting {
    /// The first course by this author.
    First,
    Known,
    /// The name is known, but from an author with another fingerprint.
    SameName {
        other: String,
    },
    /// An own course came back.
    Own,
}

/// Puts a locked file on the shelf. It stays locked. One that the person here made for this
/// computer becomes an own course again.
pub fn receive(path: &Path) -> Result<Received, String> {
    let bytes = read(path)?;
    let letter = Letter::open(&bytes, &keys()?)?;
    let maker = letter.maker();
    let newer = |known: &Path, open: &dyn Fn(Vec<u8>) -> Result<Coursebook, String>| {
        let there = read(known).and_then(open);
        there.is_ok_and(|there| there.changed > letter.course.changed)
    };
    let too_old = || Err("You already have a newer edition of this course.".to_owned());
    if letter.own {
        let key = own_key(&letter.course);
        let to = file(&key, DRAFT)?;
        if newer(&to, &|bytes| Coursebook::unpack(&bytes)) {
            return too_old();
        }
        durable::atomic_write(&to, &letter.course.pack()?)?;
        return Ok(Received {
            key,
            title: letter.course.title,
            maker,
            greeting: Greeting::Own,
        });
    }
    let key = letter.key();
    let to = file(&key, LOCKED)?;
    let keys = keys()?;
    if newer(&to, &|bytes| {
        Letter::open(&bytes, &keys).map(|old| old.course)
    }) {
        return too_old();
    }
    // The names of the authors, by their fingerprints.
    let authors = folder().join("authors.json");
    let mut known: BTreeMap<String, String> = durable::read_to_change(&authors)?;
    durable::atomic_write(&to, &bytes)?;
    let other = known
        .iter()
        .find(|(print, name)| {
            **print != maker.fingerprint && name.to_lowercase() == maker.name.to_lowercase()
        })
        .map(|(print, _)| print.clone());
    let first = !known.contains_key(&maker.fingerprint);
    let greeting = match other {
        Some(other) if first => Greeting::SameName { other },
        _ if first => Greeting::First,
        _ => Greeting::Known,
    };
    known.insert(maker.fingerprint.clone(), maker.name.clone());
    let text = serde_json::to_string_pretty(&known).map_err(|error| error.to_string())?;
    durable::atomic_write_text(&authors, &text)?;
    Ok(Received {
        key,
        title: letter.course.title,
        maker,
        greeting,
    })
}

#[cfg(test)]
pub mod test_support {
    use mujrim_study::coursebook::{Answer, Step, Task};
    use mujrim_study::move_tree::MoveTree;

    use super::*;

    /// A chapter with one step of each kind.
    pub fn small(title: &str, author: &str) -> Coursebook {
        let start = mujrim_study::opening::START_FEN;
        let tree = |pgn| MoveTree::from_pgn(start, pgn).expect("moves");
        let mut course = Coursebook::new(title, author, 1);
        let ask = Task::Ask {
            answers: vec![
                Answer {
                    text: "The centre".to_owned(),
                    right: true,
                    why: "It opens lines.".to_owned(),
                },
                Answer {
                    text: "The edge".to_owned(),
                    ..Answer::default()
                },
            ],
            tries: 2,
        };
        let find = Task::Find {
            moves: tree("1. e4 {Well done.} e5 2. Nf3 (2. Qh5 $2 {Too early.})"),
            tries: 2,
            hints: vec!["Take the centre.".to_owned()],
        };
        let line = Task::Line {
            moves: tree("1. d4 {A quiet start.} d5 2. c4"),
            from_memory: true,
            tries: 3,
        };
        course.chapters[0].steps = vec![
            Step {
                words: "Pieces need room.".to_owned(),
                ..Step::new(1, "Read this", Task::Read)
            },
            Step::new(2, "The Queen's Gambit", line),
            Step {
                words: "Begin the game well.".to_owned(),
                ..Step::new(3, "Your turn", find)
            },
            Step {
                words: "What does 1. e4 fight for?".to_owned(),
                ..Step::new(4, "A question", ask)
            },
        ];
        course
    }

    /// A file by `author`, made on another computer for this one.
    pub fn from_elsewhere(title: &str, author: &str, secret: &locker::Secret) -> PathBuf {
        let mut course = small(title, author);
        course.changed = 5;
        let to = keys().expect("keys").address();
        let content = Letter::write(&course, "Emil").expect("content");
        let path = super::super::storage::data_dir().join(format!("{title}.mjr"));
        durable::atomic_write(&path, &locker::lock(&content, &to, secret)).expect("file");
        path
    }
}

#[cfg(test)]
mod tests {
    use locker::Secret;

    use super::test_support::{from_elsewhere, small};
    use super::*;

    #[test]
    fn an_own_course_is_kept_and_deleted() {
        let mut course = small("Centre", "Nora");
        let key = save(&mut course).unwrap();
        let changed = course.changed;
        save(&mut course).unwrap();
        assert_eq!(course.changed, changed, "nothing changed");
        course.about = "More".to_owned();
        save(&mut course).unwrap();
        assert!(course.changed > changed);
        let mut progress = Progress::default();
        progress.read(1);
        save_progress(&key, &progress).unwrap();
        let shelf = shelf(0);
        assert_eq!(shelf.troubles, [""; 0]);
        let entry = &shelf.courses[0];
        assert_eq!((entry.done, entry.steps, &entry.made_by), (1, 4, &None));
        delete(&key).unwrap();
        assert!(open(&key).is_err());
        assert_eq!(super::shelf(0), Shelf::default());
    }

    #[test]
    fn a_course_for_somebody_else_stays_closed() {
        let mut course = small("Centre", "Nora");
        let key = save(&mut course).unwrap();
        let student = Secret::new().unwrap();
        let locked = lock_for(&key, "Emil", &student.address().to_text()).unwrap();
        let path = super::super::storage::data_dir().join("for-emil.mjr");
        fs::write(&path, &locked).unwrap();
        let error = receive(&path).unwrap_err();
        assert!(error.contains("only that one can open it"), "{error}");
        let text = String::from_utf8_lossy(&locked);
        assert!(!text.contains("Nora") && !text.contains("Emil"));
    }

    #[test]
    fn a_received_course_stays_locked_and_cannot_be_passed_on() {
        let path = from_elsewhere("Centre", "Nora", &Secret::new().unwrap());
        let received = receive(&path).unwrap();
        assert_eq!(received.greeting, Greeting::First);
        let kept = fs::read(file(&received.key, LOCKED).unwrap()).unwrap();
        assert!(locker::is_locked(&kept));
        let opened = open(&received.key).unwrap();
        assert_eq!(opened.made_by.unwrap().student.as_deref(), Some("Emil"));
        let address = Computer::this().unwrap().address;
        let error = lock_for(&received.key, "Else", &address).unwrap_err();
        assert!(error.contains("Only the author"));
        assert_eq!(shelf(0).courses.len(), 1);
    }

    #[test]
    fn a_course_for_everyone_opens_on_any_computer() {
        let mut course = small("Centre", "Nora");
        let key = save(&mut course).unwrap();
        let locked = lock_for_everyone(&key).unwrap();
        let text = String::from_utf8_lossy(&locked);
        assert!(!text.contains("Nora") && !text.contains("Centre"));
        let path = super::super::storage::data_dir().join("all.mjr");
        fs::write(&path, &locked).unwrap();
        assert_eq!(receive(&path).unwrap().greeting, Greeting::Own);
        // Another computer, which never sent a key to anybody.
        delete(&key).unwrap();
        fs::remove_file(key_file()).unwrap();
        let received = receive(&path).unwrap();
        assert_eq!(received.greeting, Greeting::First);
        let opened = open(&received.key).unwrap();
        assert_eq!(opened.course, course);
        assert_eq!(opened.made_by.unwrap().student, None);
        // It can be passed on as a file, but nobody else can give it out as their own.
        assert!(lock_for_everyone(&received.key).is_err());
        let empty = save(&mut Coursebook::new("Empty", "Nora", 1)).unwrap();
        assert!(
            lock_for_everyone(&empty)
                .unwrap_err()
                .contains("not finished")
        );
    }

    #[test]
    fn a_stranger_with_a_known_name_is_noticed() {
        let nora = Secret::new().unwrap();
        receive(&from_elsewhere("One", "Nora", &nora)).unwrap();
        let again = receive(&from_elsewhere("Two", "Nora", &nora)).unwrap();
        assert_eq!(again.greeting, Greeting::Known);
        let stranger = from_elsewhere("Three", "nora", &Secret::new().unwrap());
        let other = nora.author().fingerprint().to_string();
        let received = receive(&stranger).unwrap();
        assert_eq!(received.greeting, Greeting::SameName { other });
        assert_ne!(received.key, again.key);
    }

    #[test]
    fn an_older_edition_does_not_replace_a_newer_one() {
        let nora = Secret::new().unwrap();
        let received = receive(&from_elsewhere("One", "Nora", &nora)).unwrap();
        let path = from_elsewhere("One", "Nora", &nora);
        assert_eq!(receive(&path).unwrap().key, received.key);
        let mut old = small("One", "Nora");
        old.changed = 4;
        let to = keys().unwrap().address();
        let content = Letter::write(&old, "Emil").unwrap();
        fs::write(&path, locker::lock(&content, &to, &nora)).unwrap();
        assert!(receive(&path).unwrap_err().contains("newer edition"));
    }

    #[test]
    fn a_course_for_oneself_is_a_copy_to_keep() {
        let mut course = small("Centre", "Nora");
        let key = save(&mut course).unwrap();
        let me = Computer::this().unwrap();
        let copy = lock_for(&key, "Me", &me.address).unwrap();
        let path = super::super::storage::data_dir().join("copy.mjr");
        fs::write(&path, copy).unwrap();
        delete(&key).unwrap();
        // The key file is lost too, and comes back from the code.
        let code = recovery_code().unwrap();
        fs::remove_file(key_file()).unwrap();
        assert!(receive(&path).is_err());
        assert_eq!(Computer::restore(&code).unwrap(), me);
        assert_eq!(receive(&path).unwrap().greeting, Greeting::Own);
        assert_eq!(open(&key).unwrap().course, course);
    }

    #[test]
    fn unfinished_courses_and_wrong_keys_are_refused() {
        let mut course = Coursebook::new("Empty", "Nora", 1);
        let key = save(&mut course).unwrap();
        let address = Computer::this().unwrap().address;
        assert!(
            lock_for(&key, "Emil", &address)
                .unwrap_err()
                .contains("not finished")
        );
        let key = save(&mut small("Centre", "Nora")).unwrap();
        assert!(lock_for(&key, " ", &address).unwrap_err().contains("name"));
        let short = &address[..address.len() - 1];
        assert!(
            lock_for(&key, "Emil", short)
                .unwrap_err()
                .contains("copy it again")
        );
    }

    #[test]
    fn students_are_known_by_name() {
        note_student(" Emil ", Some("mujrim:one\n")).unwrap();
        assert_eq!(students()["Emil"], "mujrim:one");
        assert!(note_student("Emil", None).unwrap().is_empty());
    }

    #[test]
    fn a_key_names_nothing_outside_the_folder() {
        for key in ["", "../settings", "a/b", "a.b", "C:x"] {
            assert!(open(key).is_err() && delete(key).is_err(), "{key}");
        }
        assert_eq!(file_name("A/B: c", Some("Émil")), "A_B_ c - Émil.mjr");
        assert_eq!(file_name("Forks", None), "Forks.mjr");
    }
}
