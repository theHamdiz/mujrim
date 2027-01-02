//! Reading and writing that would hold up the window.
//!
//! Every window has one worker. It does its jobs in the order they were given, so what is read
//! after a write sees that write.

use std::cell::{OnceCell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};

use mujrim_study::database::StudyDatabase;

use super::storage::Here;

type Job = Box<dyn FnOnce(&mut Library) + Send>;

/// The library as the worker sees it, opened when a job first needs it.
#[derive(Default)]
struct Library(Option<(PathBuf, StudyDatabase)>);

impl Library {
    fn at(&mut self, path: &Path) -> Option<&mut StudyDatabase> {
        if self.0.as_ref().is_none_or(|(open, _)| open != path) {
            self.0 = match StudyDatabase::open(path) {
                Ok(library) => Some((path.to_owned(), library)),
                Err(error) => {
                    TROUBLE.with_borrow_mut(|trouble| trouble.clone_from(&error));
                    None
                }
            };
        }
        self.0.as_mut().map(|(_, library)| library)
    }
}

thread_local! {
    static WORKER: OnceCell<Option<Sender<Job>>> = const { OnceCell::new() };
    /// Why the library could not be opened the last time, on the thread that opens it.
    static TROUBLE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Why a job of [`with_library`] got none. Only that job can ask.
pub fn no_library() -> String {
    TROUBLE.with_borrow(|trouble| library_trouble(trouble))
}

/// What a person is told when the library does not open.
pub fn library_trouble(error: &str) -> String {
    format!("The library could not be opened: {error}")
}

fn start() -> Option<Sender<Job>> {
    let (give, jobs) = channel::<Job>();
    let started = beside("mujrim-files", move || {
        let mut library = Library::default();
        for job in jobs {
            // One broken file must not end all saving.
            let _ = catch_unwind(AssertUnwindSafe(|| job(&mut library)));
        }
    });
    started.then_some(give)
}

/// Does `work` on a thread of its own, for work that can take long or waits for a person.
/// False when the system has no thread left.
pub fn beside(name: &str, work: impl FnOnce() + Send + 'static) -> bool {
    let here = Here::of_this_thread();
    std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            here.use_it();
            types::init();
            work();
        })
        .is_ok()
}

/// What comes of `work`, or `lost` if it fails on the way, so that nobody waits for it for ever.
pub fn in_any_case<T>(work: impl FnOnce() -> T, lost: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| lost())
}

fn give(job: Job) {
    let refused = WORKER.with(|worker| match worker.get_or_init(start) {
        Some(worker) => worker.send(job).err().map(|refused| refused.0),
        None => Some(job),
    });
    if let Some(job) = refused {
        job(&mut Library::default());
    }
}

/// Does `job` on the worker of this window.
pub fn later(job: impl FnOnce() + Send + 'static) {
    give(Box::new(move |_| job()));
}

/// Does `job` with the library, which is `None` when it cannot be opened.
pub fn with_library(job: impl FnOnce(Option<&mut StudyDatabase>) + Send + 'static) {
    let path = super::logic::study_database_path();
    give(Box::new(move |library| job(library.at(&path))));
}

/// Waits until everything given so far is done. For the end of the program.
pub fn finish() {
    let (done, wait) = channel();
    later(move || {
        let _ = done.send(());
    });
    let _ = wait.recv();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn jobs_are_done_in_order_and_all_of_them() {
        let done = Arc::new(Mutex::new(Vec::new()));
        for number in 0..50 {
            let done = done.clone();
            later(move || done.lock().expect("the list").push(number));
        }
        finish();
        assert_eq!(*done.lock().expect("the list"), (0..50).collect::<Vec<_>>());
    }

    #[test]
    fn work_that_fails_is_answered_too() {
        assert_eq!(in_any_case(|| 1, || 2), 1);
        assert_eq!(in_any_case(|| panic!("a broken file"), || 2), 2);
    }

    #[test]
    fn a_job_that_fails_does_not_stop_the_next_one() {
        later(|| panic!("a broken file"));
        let done = Arc::new(Mutex::new(false));
        let set = done.clone();
        with_library(move |library| *set.lock().expect("the flag") = library.is_some());
        finish();
        assert!(*done.lock().expect("the flag"));
    }

    #[test]
    fn a_job_without_a_library_knows_why() {
        let path = crate::app_core::logic::study_database_path();
        std::fs::create_dir_all(&path).expect("the folder");
        let database = path.join("mujrim.sqlite3");
        std::fs::write(
            &database,
            "this is not a database, but a text of some length",
        )
        .expect("a broken file");
        let (tell, told) = channel();
        with_library(move |library| {
            tell.send(library.is_none().then(no_library))
                .expect("heard")
        });
        let why = told.recv().expect("an answer").expect("no library");
        assert!(
            why.starts_with("The library could not be opened: "),
            "{why}"
        );
        assert!(why.len() > "The library could not be opened: ".len());
    }
}
