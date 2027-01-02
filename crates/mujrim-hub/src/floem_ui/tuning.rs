//! Fine-tuning a trained network: what its page on Develop does.

use std::collections::BTreeSet;
use std::path::PathBuf;

use floem::prelude::{RwSignal, SignalGet, SignalUpdate, SignalWith};

use crate::app_core::drill::{self, Drill, Phase, Wish};
use crate::app_core::strength::Contender;
use crate::app_core::training;

use super::develop::{self, Tab, set};
use super::state::{AppHandles, AppState};

/// How many games there are to choose from.
pub const LENGTHS: [u64; 4] = [2_000, 10_000, 20_000, 50_000];
const USUAL_LENGTH: u64 = LENGTHS[2];

/// A saved network that can be improved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Student {
    pub run: String,
    pub superbatch: usize,
    pub folder: PathBuf,
    /// Of its run, the best on positions that training never sees.
    pub best: bool,
}

impl std::fmt::Display for Student {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} · superbatch {}", self.run, self.superbatch)?;
        if self.best {
            f.write_str(" · best so far")?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct TuningState {
    pub drills: RwSignal<Vec<Drill>>,
    /// The drill whose details are shown.
    pub drill: RwSignal<Option<String>>,
    /// Those that were asked to stop and have not ended yet.
    pub stopping: RwSignal<BTreeSet<String>>,
    /// Whether the form for a new one is open.
    pub form: RwSignal<bool>,
    pub name: RwSignal<String>,
    pub student: RwSignal<Option<Student>>,
    pub teachers: RwSignal<Vec<PathBuf>>,
    pub stranger: RwSignal<Option<PathBuf>>,
    pub games: RwSignal<u64>,
}

impl Default for TuningState {
    fn default() -> Self {
        Self {
            drills: RwSignal::new(Vec::new()),
            drill: RwSignal::new(None),
            stopping: RwSignal::new(BTreeSet::new()),
            form: RwSignal::new(false),
            name: RwSignal::new(String::new()),
            student: RwSignal::new(None),
            teachers: RwSignal::new(Vec::new()),
            stranger: RwSignal::new(None),
            games: RwSignal::new(USUAL_LENGTH),
        }
    }
}

impl TuningState {
    pub fn shown(self) -> Option<Drill> {
        let name = self.drill.get();
        self.drills.with(|drills| {
            let shown = drills
                .iter()
                .find(|drill| Some(&drill.name) == name.as_ref());
            shown.cloned()
        })
    }

    /// Takes in what the folder holds.
    pub fn show(self, drills: Vec<Drill>) {
        let has = |name: &String| drills.iter().any(|drill| drill.name == *name);
        let runs = |name: &String| {
            let mut all = drills.iter();
            all.any(|drill| drill.name == *name && drill.worker.is_some())
        };
        let mut stopping = self.stopping.get_untracked();
        stopping.retain(runs);
        set(self.stopping, stopping);
        if !self
            .drill
            .with_untracked(|name| name.as_ref().is_some_and(has))
        {
            set(self.drill, drills.first().map(|drill| drill.name.clone()));
        }
        set(self.drills, drills);
    }

    fn wish(self) -> Option<Wish> {
        Some(Wish {
            name: self.name.get().trim().to_owned(),
            student: self.student.get()?.folder,
            teachers: self.teachers.get(),
            stranger: self.stranger.get(),
            games: self.games.get(),
        })
    }
}

/// The networks worth improving: of every run the best one and the newest.
pub fn students(state: AppState) -> Vec<Student> {
    state.develop.runs.with(|runs| {
        let of_run = |run: &training::Run| {
            let best = run.best();
            let worth = run
                .checkpoints
                .iter()
                .enumerate()
                .filter(move |(place, saved)| *place == 0 || Some(saved.superbatch) == best);
            let student = |(_, saved): (usize, &training::Checkpoint)| Student {
                run: run.name.clone(),
                superbatch: saved.superbatch,
                folder: saved.folder.clone(),
                best: Some(saved.superbatch) == best,
            };
            worth.map(student).collect::<Vec<_>>()
        };
        runs.iter().flat_map(of_run).collect()
    })
}

/// The engines it can learn from: neither the one that plays with this network, nor bots that
/// play like a person.
pub fn teachers(state: AppState) -> Vec<Contender> {
    let own = develop::ateed_engine(state);
    let mut engines = develop::contenders(state);
    engines.retain(|engine| {
        Some(&engine.path) != own.as_ref() && !mujrim_protocols::likeness::is_likeness(&engine.path)
    });
    engines
}

/// Opens the form for `student`, or for the best network there is.
pub fn open_form(state: AppState, student: Option<Student>) {
    let develop = state.develop;
    let tuning = develop.tuning;
    let student = student.or_else(|| {
        let mut all = students(state);
        all.sort_by_key(|student| !student.best);
        all.into_iter().next()
    });
    tuning.student.set(student);
    if tuning.teachers.with_untracked(Vec::is_empty) {
        let engines = teachers(state);
        let strongest = engines
            .iter()
            .find(|engine| engine.name.contains("Stockfish"));
        let first = strongest.or_else(|| engines.first());
        tuning.teachers.set(
            first
                .map(|engine| engine.path.clone())
                .into_iter()
                .collect(),
        );
    }
    if tuning.name.with_untracked(String::is_empty) {
        let taken = |name: &String| {
            let drills = tuning.drills;
            drills.with_untracked(|drills| drills.iter().any(|drill| drill.name == *name))
        };
        let free = (1..)
            .map(|number| format!("tuning-{number}"))
            .find(|name| !taken(name));
        tuning.name.set(free.unwrap_or_default());
    }
    develop.notice.set(String::new());
    tuning.form.set(true);
    develop.tab.set(Tab::Tuning);
}

/// Ticks an engine to learn from, or takes the tick away.
pub fn choose_teacher(state: AppState, engine: &PathBuf, chosen: bool) {
    let tuning = state.develop.tuning;
    tuning.teachers.update(|teachers| {
        teachers.retain(|one| one != engine);
        if chosen {
            teachers.push(engine.clone());
        }
    });
    if chosen
        && tuning
            .stranger
            .with_untracked(|one| one.as_ref() == Some(engine))
    {
        tuning.stranger.set(None);
    }
}

/// Why the drill in the form cannot begin. None if it can.
pub fn obstacle(state: AppState) -> Option<String> {
    let Some(wish) = state.develop.tuning.wish() else {
        return Some("There is no trained network yet. Train one first.".to_owned());
    };
    develop::training_obstacle(state).or_else(|| wish.problem())
}

pub fn begin(state: AppState, handles: &AppHandles) {
    let develop = state.develop;
    let tuning = develop.tuning;
    if obstacle(state).is_some() {
        return;
    }
    let Some(wish) = tuning.wish() else {
        return;
    };
    let started = develop
        .workshop
        .with_untracked(|workshop| drill::begin(workshop, &wish));
    if develop::after_start(state, handles, started) {
        tuning.form.set(false);
        tuning.name.set(String::new());
        tuning.drill.set(Some(wish.name));
    }
}

pub fn go_on(state: AppState, handles: &AppHandles, name: &str) {
    let started = match develop::training_obstacle(state) {
        Some(reason) => Err(reason),
        None => state
            .develop
            .workshop
            .with_untracked(|workshop| drill::go_on(workshop, name)),
    };
    develop::after_start(state, handles, started);
}

/// Asks it to end. Everything up to the last game and checkpoint is kept.
pub fn stop(state: AppState, name: &str) {
    let develop = state.develop;
    let tuning = develop.tuning;
    let worker = tuning.drills.with_untracked(|drills| {
        let drill = drills.iter().find(|drill| drill.name == name)?;
        drill.worker
    });
    let Some(worker) = worker else {
        return;
    };
    match training::ask_to_stop(worker) {
        Ok(()) => tuning.stopping.update(|names| {
            names.insert(name.to_owned());
        }),
        Err(error) => develop.notice.set(error),
    }
}

pub fn is_stopping(state: AppState, drill: &Drill) -> bool {
    drill.phase() == Phase::Running
        && state
            .develop
            .tuning
            .stopping
            .with(|names| names.contains(&drill.name))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app_core::drill::test_support::saved_drill;
    use crate::app_core::storage;
    use crate::app_core::storage::test_support::{KNIGHTS, engine};
    use crate::app_core::strength::ATEED_ENGINE;
    use crate::app_core::training::Workshop;
    use crate::app_core::training::test_support::{fake_trainer, saved_run};
    use crate::floem_ui::harness::{DEFAULT_SIZE, TestApp};

    fn app(prepare: impl FnOnce(&Workshop)) -> TestApp {
        let workshop = Workshop::at(storage::workshop_starts().remove(0));
        prepare(&workshop);
        let mut app = TestApp::open_with(DEFAULT_SIZE, |_, _| ());
        app.click("Develop");
        app.click("Fine-tuning");
        app.settle();
        app
    }

    fn wait(app: &mut TestApp, what: &str, done: impl Fn(&TestApp) -> bool) {
        for _ in 0..400 {
            app.settle();
            if done(app) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{what}; the window shows {:?}", app.texts());
    }

    fn has_text(app: &TestApp, part: &str) -> bool {
        app.texts().iter().any(|text| text.contains(part))
    }

    /// The first file of the first stage. It is empty, but has the right length.
    fn with_data(workshop: &Workshop) {
        let first = &updater::corpus::STAGES[0][0];
        let path = first.path(&workshop.data_folder());
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("the data folder");
        std::fs::File::create(path)
            .and_then(|file| file.set_len(first.size))
            .expect("a data file");
    }

    #[test]
    fn a_network_is_tuned_from_the_form_to_the_verdict() {
        engine(ATEED_ENGINE, KNIGHTS);
        engine("teacher", KNIGHTS);
        engine("stranger", KNIGHTS);
        let mut app = app(|workshop| {
            fake_trainer(workshop);
            with_data(workshop);
            saved_run(workshop, "one", &[0.04, 0.03], 2);
        });
        wait(&mut app, "the run is read", |app| {
            app.state.develop.has_trainer.get_untracked()
                && app
                    .state
                    .develop
                    .runs
                    .with_untracked(|runs| !runs.is_empty())
        });
        app.click("Set it up");
        assert!(app.shows("one · superbatch 2"), "{:?}", app.texts());
        let tuning = app.state.develop.tuning;
        let chosen = tuning.teachers.get_untracked();
        assert_eq!(chosen.len(), 1);
        assert!(
            !chosen[0].ends_with(ATEED_ENGINE),
            "it does not teach itself"
        );
        let start = app.find("Start").expect("the button");
        app.scroll_to(start, "Start");
        app.click("Start");
        wait(&mut app, "it plays", |app| has_text(app, "10 of 100 games"));
        assert!(has_text(&app, "tuning-1"), "{:?}", app.texts());
        assert!(
            develop::training_obstacle(app.state).is_some(),
            "one at a time"
        );
        app.click("Stop");
        wait(&mut app, "it stops", |app| app.shows("Continue"));
        app.click("Continue");
        wait(&mut app, "it ends", |app| app.shows("Use this network"));
        assert!(has_text(&app, "It won its match"), "{:?}", app.texts());
        app.click("Use this network");
        assert!(app.shows("Use this network?"), "it asks first");
    }

    #[test]
    fn a_network_that_was_not_kept_is_not_offered() {
        let app = app(|workshop| {
            let folder = saved_drill(workshop, "first", &["plan", "findings"]);
            let verdict = r#"{"accepted":false,"reason":"it forgot","network":null}"#;
            std::fs::write(folder.join("verdict.json"), verdict).unwrap();
        });
        let mut app = app;
        wait(&mut app, "it is read", |app| app.shows("Not kept"));
        assert!(
            has_text(&app, "was not kept: it forgot."),
            "{:?}",
            app.texts()
        );
        assert!(!app.shows("Use this network"));
        assert!(app.shows("Full boards") && app.shows("1.75"));
    }

    #[test]
    fn a_teacher_cannot_be_the_stranger_as_well() {
        let app = app(|_| ());
        let (one, tuning) = (PathBuf::from("one"), app.state.develop.tuning);
        tuning.stranger.set(Some(one.clone()));
        choose_teacher(app.state, &one, true);
        choose_teacher(app.state, &PathBuf::from("two"), true);
        choose_teacher(app.state, &one, true);
        assert_eq!(tuning.stranger.get_untracked(), None);
        assert_eq!(
            tuning.teachers.get_untracked(),
            [PathBuf::from("two"), one.clone()]
        );
        choose_teacher(app.state, &one, false);
        assert_eq!(tuning.teachers.get_untracked(), [PathBuf::from("two")]);
    }
}
