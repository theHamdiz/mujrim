//! Endgame tables and networks from the internet, with their progress.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use floem::prelude::*;
use updater::download::FetchError;
use updater::engines::{self, Engine, Installed, Outcome};
use updater::syzygy::SyzygyPieceSet;

use crate::app_core::engine_check::{self, EngineHealth};
use crate::app_core::{background, logic, storage};

use super::actions;
use super::state::{AppHandles, AppState};

const LOOK_EVERY: Duration = Duration::from_millis(300);

const STOPPING: &str = "Stopping…";

/// One of the two things that can be downloaded in Options.
#[derive(Clone, Copy)]
pub struct Download {
    pub text: RwSignal<String>,
    pub running: RwSignal<bool>,
    /// Set to end the download that runs.
    stop: RwSignal<Arc<AtomicBool>>,
}

impl Download {
    pub fn new() -> Self {
        Self {
            text: RwSignal::new(String::new()),
            running: RwSignal::new(false),
            stop: RwSignal::new(Arc::default()),
        }
    }

    /// Ends the download. What has arrived stays for the next one.
    pub fn cancel(self) {
        self.stop
            .with_untracked(|stop| stop.store(true, Ordering::Relaxed));
        self.text.set(STOPPING.to_owned());
    }
}

/// What the thread of a download tells the window.
#[derive(Default)]
struct News {
    text: String,
    finished: bool,
}

type Shared = Arc<Mutex<News>>;

fn tell(news: &Shared, text: String, finished: bool) {
    let mut news = news.lock().unwrap_or_else(PoisonError::into_inner);
    *news = News { text, finished };
}

/// Runs `job` on a thread of its own and shows what it says until it is finished.
/// `then` follows in the window.
fn run(
    download: Download,
    job: impl FnOnce(&Shared, &AtomicBool) -> String + Send + 'static,
    then: impl FnOnce() + 'static,
) {
    if download.running.get_untracked() {
        return;
    }
    download.running.set(true);
    download
        .text
        .set("Asking for the list of files…".to_owned());
    let news = Shared::default();
    let work = news.clone();
    let stop = Arc::<AtomicBool>::default();
    download.stop.set(stop.clone());
    let here = storage::Here::of_this_thread();
    std::thread::spawn(move || {
        here.use_it();
        let end = background::in_any_case(
            || job(&work, &stop),
            || "The download broke off. What has arrived stays for the next one.".to_owned(),
        );
        tell(&work, end, true);
    });
    look(download, news, then);
}

fn look(download: Download, news: Shared, then: impl FnOnce() + 'static) {
    Timer::after(LOOK_EVERY, move || {
        let (text, finished) = {
            let news = news.lock().unwrap_or_else(PoisonError::into_inner);
            (news.text.clone(), news.finished)
        };
        let stopping = download
            .stop
            .with_untracked(|stop| stop.load(Ordering::Relaxed));
        if !stopping && !text.is_empty() && download.text.with_untracked(|shown| *shown != text) {
            download.text.set(text.clone());
        }
        if finished {
            download.running.set(false);
            download.text.set(text);
            then();
        } else {
            look(download, news, then);
        }
    });
}

fn progress_text(file: usize, of: usize, name: &str) -> String {
    let done = (file.saturating_sub(1) * 100).checked_div(of).unwrap_or(0);
    format!("File {file} of {of}, {done} % done: {name}")
}

fn stopped_text(new: usize, folder: &Path) -> String {
    let files = logic::counted(new, "file");
    format!(
        "Stopped after {files}. Everything that arrived stays in {}, and the next download goes on \
         from there.",
        folder.display()
    )
}

/// How a download ended, and what can be done if it did not get everything.
fn end_text(new: usize, there: usize, failed: usize, folder: &Path) -> String {
    let folder = folder.display();
    if failed > 0 {
        return format!(
            "{failed} files could not be fetched. Check the connection and download again: the \
             files that arrived stay in {folder}."
        );
    }
    match new {
        0 => format!("Nothing new. All {there} files are in {folder}."),
        _ => format!("{new} files were fetched into {folder}."),
    }
}

pub fn tables(state: AppState, pieces: SyzygyPieceSet) {
    let folder = updater::syzygy::default_syzygy_path();
    run(
        state.tables_download,
        move |news, stop| {
            let told = news.clone();
            let progress = move |file: usize, of: usize, name: &str, _| {
                tell(&told, progress_text(file, of, name), false);
            };
            match updater::syzygy::download_tables_until(
                &folder,
                pieces,
                Some(Box::new(progress)),
                stop,
            ) {
                Ok(sum) if sum.stopped => stopped_text(sum.downloaded, &folder),
                Ok(sum) => end_text(sum.downloaded, sum.skipped, sum.failed, &folder),
                Err(error) => failure(&error, folder),
            }
        },
        || {},
    );
}

pub fn networks(state: AppState) {
    let folder = updater::nnue::default_nnue_path();
    run(
        state.networks_download,
        move |news, stop| {
            let told = news.clone();
            let progress = move |name: &str, _| {
                let of = updater::nnue::NETWORKS.len();
                let file = updater::nnue::NETWORKS
                    .iter()
                    .position(|network| network.filename == name)
                    .map_or(1, |at| at + 1);
                tell(&told, progress_text(file, of, name), false);
            };
            match updater::nnue::download_all_until(&folder, Some(Box::new(progress)), stop) {
                Ok(sum) if sum.stopped => stopped_text(sum.downloaded, &folder),
                Ok(sum) => end_text(sum.downloaded, sum.skipped, sum.failed, &folder),
                Err(error) => failure(&error, folder),
            }
        },
        || {},
    );
}

/// An engine that can be downloaded, and what of it is here.
pub type EngineHere = (&'static Engine, Option<Installed>);

/// Fetches the newest release of an engine, and lets it find a move before it is offered.
pub fn engine(state: AppState, handles: &AppHandles, engine: &'static Engine) {
    let folder = storage::downloaded_engines();
    let handles = handles.clone();
    let job = move |news: &Shared, stop: &AtomicBool| {
        let told = news.clone();
        let progress = move |bytes: u64, of: Option<u64>| {
            tell(&told, arriving_text(engine.name, bytes, of), false);
        };
        let fetched = engine.fetch(&folder, progress, stop);
        engine_end(engine, fetched, || {
            engine_check::check(&engine.program(&folder))
        })
    };
    run(state.engines_download, job, move || {
        refresh_engines(state, &handles);
        actions::look_for_engines(state, &handles);
    });
}

fn arriving_text(name: &str, bytes: u64, of: Option<u64>) -> String {
    let mb = |bytes: u64| bytes / 1_000_000;
    match of {
        Some(of) if of > 0 => format!("{name}: {} of {} MB", mb(bytes), mb(of)),
        _ => format!("{name}: {} MB", mb(bytes)),
    }
}

fn engine_end(
    engine: &Engine,
    fetched: Result<Outcome, FetchError>,
    check: impl FnOnce() -> EngineHealth,
) -> String {
    let name = engine.name;
    match fetched {
        Ok(Outcome::Current(known)) => {
            format!("{name} {} is the newest one.", known.release)
        }
        Ok(Outcome::Fetched(new)) => match check() {
            EngineHealth::Failed(reason) => {
                format!("{name} was fetched, but it does not work here: {reason}")
            }
            _ => format!("{name} {} is ready.", new.release),
        },
        Err(FetchError::Stopped) => format!("{name} was stopped. The next download goes on."),
        Err(error) => format!("{name} could not be fetched: {error}."),
    }
}

/// Looks which of the engines are here.
pub fn refresh_engines(state: AppState, handles: &AppHandles) {
    let look = || {
        let folder = storage::downloaded_engines();
        engines::offered()
            .map(|engine| (engine, engine.installed(&folder)))
            .collect::<Vec<_>>()
    };
    handles.ask("mujrim-engines-here", look, move |found| {
        state.engines_here.set(found);
    });
}

pub fn remove_engine(state: AppState, handles: &AppHandles, engine: &'static Engine) {
    let again = handles.clone();
    let folder = storage::downloaded_engines();
    handles.later(
        move || engine.remove(&folder),
        move |removed| {
            if let Err(problem) = removed {
                state.engines_download.text.set(problem);
            }
            refresh_engines(state, &again);
            actions::look_for_engines(state, &again);
        },
    );
}

fn failure(error: &str, folder: PathBuf) -> String {
    format!(
        "The download into {} did not start: {error}. Check the connection and try again.",
        folder.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floem_ui::harness::TestApp;

    #[test]
    fn a_download_shows_its_progress_and_its_end() {
        let mut app = TestApp::open();
        let download = app.state.tables_download;
        let (go_on, wait) = std::sync::mpsc::channel::<()>();
        run(
            download,
            move |news, _| {
                tell(news, progress_text(3, 4, "KQvK.rtbw"), false);
                wait.recv().expect("a signal");
                end_text(4, 0, 0, Path::new("tables"))
            },
            || {},
        );
        let until = |app: &mut TestApp, text: &str| {
            for _ in 0..100 {
                app.settle();
                if download.text.with_untracked(|shown| shown == text) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("{}", download.text.get_untracked());
        };
        until(&mut app, "File 3 of 4, 50 % done: KQvK.rtbw");
        assert!(download.running.get_untracked());
        go_on.send(()).expect("the job waits");
        until(&mut app, "4 files were fetched into tables.");
        assert!(!download.running.get_untracked());
    }

    #[test]
    fn a_running_download_can_be_cancelled_in_options() {
        let mut app = TestApp::open();
        let download = app.state.tables_download;
        app.click("Options");
        app.click("Downloads");
        assert!(!app.shows("Cancel the download"));
        run(
            download,
            |news, stop| {
                tell(news, progress_text(2, 4, "KRvK.rtbw"), false);
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                stopped_text(1, Path::new("tables"))
            },
            || {},
        );
        // How far down it is depends on the fonts and the engines of the system.
        app.scroll_to(
            floem::kurbo::Point::new(720.0, 450.0),
            "Cancel the download",
        );
        app.click("Cancel the download");
        for _ in 0..100 {
            app.settle();
            if !download.running.get_untracked() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.shows("Stopped after 1 file."), "{:?}", app.texts());
        assert!(!app.shows("Cancel the download"));
        assert!(app.shows("Download tables…"), "it can go on");
    }

    #[test]
    fn a_download_that_missed_files_says_what_to_do() {
        let text = end_text(2, 1, 3, Path::new("tables"));
        assert!(text.contains("3 files could not be fetched"));
        assert!(text.contains("download again"));
        assert_eq!(
            end_text(0, 7, 0, Path::new("tables")),
            "Nothing new. All 7 files are in tables."
        );
    }

    /// Puts an engine where a download would have left it.
    #[cfg(unix)]
    fn arrived(engine: &Engine, body: &str) {
        use crate::app_core::storage::test_support::write_script;
        let program = engine.program(&storage::downloaded_engines());
        let home = program.parent().expect("a folder");
        write_script(home, engine.name, body);
        let record = r#"{"release":"v9","file":"toy","sha256":"00"}"#;
        std::fs::write(home.join("release.json"), record).expect("a record");
    }

    #[cfg(unix)]
    #[test]
    fn an_engine_that_arrived_is_offered_everywhere_until_it_is_removed() {
        use crate::app_core::storage::test_support::KNIGHTS;
        let engine = engines::offered().last().expect("an engine");
        let mut app = TestApp::open();
        let known = |app: &TestApp| {
            app.state.installed.with_untracked(|installed| {
                let named = |known: &crate::app_core::engine::QuickTournamentEngine| {
                    known.name == engine.name
                };
                installed.engines.iter().any(named)
            })
        };
        assert!(!known(&app));
        arrived(engine, KNIGHTS);
        actions::look_for_engines(app.state, &app.handles);
        app.settle();
        assert!(known(&app));
        app.click("Options");
        app.click("Downloads");
        assert!(app.shows("v9 is here"), "{:?}", app.texts());
        app.click("Remove");
        app.click("Remove");
        app.settle();
        assert!(!known(&app));
        assert!(!app.shows("v9 is here"));
    }

    #[test]
    fn the_end_of_an_engine_says_whether_it_works() {
        let engine = &engines::ENGINES[0];
        let new = Installed {
            release: "sf_19".to_owned(),
            file: String::new(),
            sha256: String::new(),
        };
        let end = |fetched, health| engine_end(engine, fetched, || health);
        let broken = EngineHealth::Failed("it is silent".to_owned());
        assert_eq!(
            end(Ok(Outcome::Fetched(new.clone())), EngineHealth::Checking),
            "Stockfish sf_19 is ready."
        );
        assert!(end(Ok(Outcome::Fetched(new.clone())), broken.clone()).contains("it is silent"));
        assert!(end(Ok(Outcome::Current(new)), broken.clone()).contains("newest"));
        assert!(end(Err(FetchError::Stopped), broken).contains("goes on"));
        assert_eq!(
            arriving_text("Ada", 5_000_000, Some(82_000_000)),
            "Ada: 5 of 82 MB"
        );
    }
}
