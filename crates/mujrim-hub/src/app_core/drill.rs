//! Fine-tuning, as its folders on disk describe it: a trained network plays stronger engines,
//! learns from what it judged wrongly, and is kept only if it then wins more games.
//!
//! `mujrim-distill drill` does the work and writes these files. Like training it is a program of
//! its own, so what it does is always read from its folder.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::training::{self, Workshop, check_name};

const DRILLS: &str = "gendata/drills";

/// Fixed when the work begins.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Plan {
    pub student: PathBuf,
    pub teachers: Vec<PathBuf>,
    pub judge: Option<PathBuf>,
    pub stranger: Option<PathBuf>,
    pub games: u64,
    pub match_games: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    #[default]
    Scale,
    Practice,
    Lessons,
    Training,
    Exam,
    Duel,
    Stranger,
    Done,
}

impl Step {
    /// Those with work to do, in their order.
    pub const ALL: [Self; 7] = [
        Self::Scale,
        Self::Practice,
        Self::Lessons,
        Self::Training,
        Self::Exam,
        Self::Duel,
        Self::Stranger,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Scale => "Compare the scores of both engines",
            Self::Practice => "Play the teachers",
            Self::Lessons => "Find the mistakes",
            Self::Training => "Learn from them",
            Self::Exam => "Exam on unseen positions",
            Self::Duel => "Match against the old network",
            Self::Stranger => "Match against an engine that taught nothing",
            Self::Done => "Finished",
        }
    }
}

/// Results of a match, seen from the new network.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Score {
    pub games: u64,
    /// Wins, draws and losses.
    pub results: [u64; 3],
    pub elo: f64,
    pub low: f64,
    pub high: f64,
}

impl Score {
    /// "+11.5 Elo (+2.5 to +20.5) after 3000 games"
    pub fn text(&self) -> String {
        format!(
            "{:+.1} Elo ({:+.1} to {:+.1}) after {} games",
            self.elo, self.low, self.high, self.games
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct Status {
    pub step: Step,
    pub done: u64,
    pub total: u64,
    #[serde(default)]
    pub score: Option<Score>,
}

/// A kind of position, and how much was lost in it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Spot {
    pub topic: String,
    pub positions: u64,
    /// By how much of the winning chance its scores were wrong.
    pub wrong: f32,
    /// Points that a hundred moves in such positions cost.
    pub lost: f32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Findings {
    /// Positions to learn from.
    pub lessons: u64,
    /// Points made against each teacher, and games played.
    pub scores: Vec<(f32, u64)>,
    /// The worst first.
    pub spots: Vec<Spot>,
}

/// The error of the old and the new network.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Exam {
    /// On training data that neither has seen.
    pub data: [f64; 2],
    /// On practice games that nothing was learnt from.
    pub games: [f64; 2],
}

impl Exam {
    /// How much smaller the error became on training data and on games, in per cent.
    pub fn gains(&self) -> [f64; 2] {
        [self.data, self.games].map(|[old, new]| {
            if old > 0.0 {
                (old - new) / old * 100.0
            } else {
                0.0
            }
        })
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Verdict {
    pub accepted: bool,
    /// Follows "The new network was not kept:".
    pub reason: Option<String>,
    pub network: Option<PathBuf>,
    pub duel: Option<Score>,
    pub stranger: Option<[Score; 2]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Running,
    Stopped,
    Accepted,
    Refused,
}

impl Phase {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Stopped => "Stopped",
            Self::Accepted => "Stronger",
            Self::Refused => "Not kept",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drill {
    pub name: String,
    pub plan: Plan,
    pub status: Status,
    pub findings: Option<Findings>,
    pub exam: Option<Exam>,
    pub verdict: Option<Verdict>,
    /// The program that works on it now.
    pub worker: Option<u32>,
    /// What it said last, if that was no progress.
    pub message: Option<String>,
}

impl Drill {
    pub fn phase(&self) -> Phase {
        match &self.verdict {
            Some(verdict) if verdict.accepted => Phase::Accepted,
            Some(_) => Phase::Refused,
            None if self.worker.is_some() => Phase::Running,
            None => Phase::Stopped,
        }
    }

    /// Where its network began: "stage-3 · superbatch 600".
    pub fn student(&self) -> String {
        student_name(&self.plan.student)
    }

    /// The steps of this drill. Without a stranger the last one falls away.
    pub fn steps(&self) -> impl Iterator<Item = Step> + use<> {
        let last = self.plan.stranger.is_some();
        Step::ALL
            .into_iter()
            .filter(move |step| last || *step != Step::Stranger)
    }

    /// What a step has led to so far, in a few words.
    pub fn outcome(&self, step: Step) -> Option<String> {
        let now = self.status;
        let under_way = |unit: &str| {
            (now.step == step && now.total > 0).then(|| {
                format!(
                    "{} of {} {unit}",
                    training::count_text(now.done),
                    training::count_text(now.total)
                )
            })
        };
        let of_match = |ended: Option<Score>| {
            let live = now.score.filter(|_| now.step == step);
            let score = ended.or(live).filter(|score| score.games > 0);
            score.map(|score| score.text())
        };
        match step {
            Step::Practice => match &self.findings {
                Some(findings) => {
                    let (points, games) = findings
                        .scores
                        .iter()
                        .fold((0.0, 0), |sum, one| (sum.0 + one.0, sum.1 + one.1));
                    let share = points / games.max(1) as f32 * 100.0;
                    let games = training::count_text(games);
                    Some(format!("{share:.1} % of the points in {games} games"))
                }
                None => under_way("games"),
            },
            Step::Lessons => self.findings.as_ref().map(|findings| {
                format!(
                    "{} positions to learn from",
                    training::count_text(findings.lessons)
                )
            }),
            Step::Exam => self.exam.map(|exam| {
                let [data, games] = exam.gains();
                format!("{games:+.1} % on new games, {data:+.1} % on training data")
            }),
            Step::Duel => of_match(self.verdict.as_ref().and_then(|verdict| verdict.duel))
                .or_else(|| under_way("games")),
            Step::Stranger => {
                let ended = self.verdict.as_ref().and_then(|verdict| verdict.stranger);
                match ended {
                    Some([old, new]) => {
                        Some(format!("{:+.1} Elo, {:+.1} before", new.elo, old.elo))
                    }
                    None => under_way("games"),
                }
            }
            Step::Scale | Step::Training | Step::Done => None,
        }
    }

    /// How much of the step under way is done.
    pub fn fraction(&self) -> f32 {
        if self.verdict.is_some() {
            return 1.0;
        }
        match self.status.total {
            0 => 0.0,
            total => (self.status.done as f32 / total as f32).min(1.0),
        }
    }

    /// The new network, if it was found to be stronger.
    pub fn network(&self, workshop: &Workshop) -> Option<PathBuf> {
        let verdict = self.verdict.as_ref().filter(|verdict| verdict.accepted)?;
        Some(workshop.root().join(verdict.network.as_ref()?))
    }
}

/// "stage-3 · superbatch 600", from the folder of a checkpoint.
fn student_name(checkpoint: &Path) -> String {
    let part = |path: Option<&Path>| {
        let name = path.and_then(Path::file_name);
        name.map(|name| name.to_string_lossy().into_owned())
    };
    let run = part(checkpoint.parent());
    let saved = part(Some(checkpoint)).unwrap_or_default();
    let superbatch = saved
        .strip_prefix("checkpoint-")
        .and_then(|number| number.parse::<usize>().ok());
    match (run, superbatch) {
        (Some(run), Some(superbatch)) => format!("{run} · superbatch {superbatch}"),
        _ => saved,
    }
}

/// What a new drill is to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wish {
    pub name: String,
    /// The folder of a checkpoint.
    pub student: PathBuf,
    /// The first one scores the positions.
    pub teachers: Vec<PathBuf>,
    pub stranger: Option<PathBuf>,
    pub games: u64,
}

impl Wish {
    /// Why it cannot be started as it is.
    pub fn problem(&self) -> Option<String> {
        if let Err(problem) = check_name(&self.name) {
            return Some(problem);
        }
        let problem = if self.teachers.is_empty() {
            "Choose at least one engine to learn from."
        } else if self
            .stranger
            .as_ref()
            .is_some_and(|one| self.teachers.contains(one))
        {
            "The engine for the last match must not be one of the teachers."
        } else if self.games == 0 {
            "It has to play at least one game."
        } else {
            return None;
        };
        Some(problem.to_owned())
    }

    fn arguments(&self) -> Vec<OsString> {
        let mut words: Vec<OsString> = vec!["--student".into(), self.student.clone().into()];
        for teacher in &self.teachers {
            words.extend(["--teacher".into(), teacher.clone().into()]);
        }
        if let Some(stranger) = &self.stranger {
            words.extend(["--stranger".into(), stranger.clone().into()]);
        }
        words.extend(["--games".into(), self.games.to_string().into()]);
        words
    }
}

pub fn place(name: &str) -> String {
    format!("{DRILLS}/{name}")
}

/// All drills, the one that is running first and then by name.
pub fn all(workshop: &Workshop) -> Vec<Drill> {
    all_beside(workshop, &training::working())
}

/// The same for somebody who has already asked what is [`training::working`].
pub fn all_beside(workshop: &Workshop, working: &[(u32, PathBuf)]) -> Vec<Drill> {
    let mut drills: Vec<Drill> = fs::read_dir(workshop.root().join(DRILLS))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| read(workshop, entry.file_name().into_string().ok()?, working))
        .collect();
    drills.sort_by(|a, b| {
        let idle = |drill: &Drill| drill.worker.is_none();
        idle(a).cmp(&idle(b)).then_with(|| a.name.cmp(&b.name))
    });
    drills
}

pub fn running(drills: &[Drill]) -> Option<&Drill> {
    drills.iter().find(|drill| drill.worker.is_some())
}

fn read(workshop: &Workshop, name: String, working: &[(u32, PathBuf)]) -> Option<Drill> {
    let folder = workshop.root().join(place(&name));
    let file = |file: &str| fs::read_to_string(folder.join(file)).ok();
    let plan = of_json(&file("plan.json")?)?;
    Some(Drill {
        plan,
        status: file("status.json")
            .and_then(|text| of_json(&text))
            .unwrap_or_default(),
        findings: file("findings.json").and_then(|text| of_json(&text)),
        exam: file("exam.json").and_then(|text| of_json(&text)),
        verdict: file("verdict.json").and_then(|text| of_json(&text)),
        worker: training::works_on(&folder, working),
        message: workshop.last_words(&place(&name)),
        name,
    })
}

fn of_json<T: DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_str(text).ok()
}

/// Begins a new drill.
pub fn begin(workshop: &Workshop, wish: &Wish) -> Result<(), String> {
    if let Some(problem) = wish.problem() {
        return Err(problem);
    }
    if workshop
        .root()
        .join(place(&wish.name))
        .join("plan.json")
        .is_file()
    {
        return Err(format!(
            "There is “{}” already. Choose another name.",
            wish.name
        ));
    }
    launch(workshop, &wish.name, wish.arguments())
}

/// Goes on with one that was stopped.
pub fn go_on(workshop: &Workshop, name: &str) -> Result<(), String> {
    launch(workshop, name, Vec::new())
}

fn launch(workshop: &Workshop, name: &str, arguments: Vec<OsString>) -> Result<(), String> {
    check_name(name)?;
    workshop.launch("drill", &place(name), arguments)
}

#[cfg(test)]
pub mod test_support {
    use super::*;

    /// The sample that the trainer has in its tests as well.
    pub fn sample(part: &str) -> String {
        let text = include_str!("../../../mujrim-distill/fixtures/drill.json");
        let all: serde_json::Value = serde_json::from_str(text).unwrap();
        all[part].to_string()
    }

    /// A drill on disk with the given files of the sample.
    pub fn saved_drill(workshop: &Workshop, name: &str, parts: &[&str]) -> PathBuf {
        let folder = workshop.root().join(place(name));
        fs::create_dir_all(&folder).unwrap();
        for part in parts {
            fs::write(folder.join(format!("{part}.json")), sample(part)).unwrap();
        }
        folder
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::saved_drill;
    use super::*;
    use crate::app_core::storage;

    fn workshop() -> Workshop {
        Workshop::at(storage::data_dir().join("workshop"))
    }

    fn only(workshop: &Workshop) -> Drill {
        let mut drills = all(workshop);
        assert_eq!(drills.len(), 1, "{drills:?}");
        drills.remove(0)
    }

    #[test]
    fn a_drill_tells_what_each_step_led_to() {
        let workshop = workshop();
        saved_drill(&workshop, "first", &["plan", "status", "findings", "exam"]);
        let drill = only(&workshop);
        assert_eq!(drill.phase(), Phase::Stopped);
        assert_eq!(drill.student(), "stage-3 · superbatch 600");
        assert_eq!(drill.steps().count(), 7);
        let said = |step| drill.outcome(step).unwrap_or_default();
        assert_eq!(said(Step::Practice), "38.1 % of the points in 600 games");
        assert_eq!(said(Step::Lessons), "23,612 positions to learn from");
        assert_eq!(
            said(Step::Exam),
            "+5.0 % on new games, +1.8 % on training data"
        );
        assert_eq!(
            said(Step::Duel),
            "+11.5 Elo (+2.5 to +20.5) after 3000 games"
        );
        assert_eq!(drill.outcome(Step::Stranger), None);
        assert_eq!(drill.fraction(), 0.15);
        assert_eq!(drill.network(&workshop), None);
    }

    #[test]
    fn only_a_stronger_network_is_offered() {
        let workshop = workshop();
        let folder = saved_drill(&workshop, "first", &["plan", "verdict"]);
        let drill = only(&workshop);
        assert_eq!(drill.phase(), Phase::Accepted);
        let network = drill.network(&workshop).unwrap();
        assert!(network.starts_with(workshop.root()) && network.ends_with("ateed.nnue"));
        assert_eq!(
            drill.outcome(Step::Stranger).unwrap(),
            "+7.0 Elo, +0.0 before"
        );
        let refused = r#"{"accepted":false,"reason":"it forgot","network":"x","exam":{}}"#;
        fs::write(folder.join("verdict.json"), refused).unwrap();
        let drill = only(&workshop);
        assert_eq!(drill.phase(), Phase::Refused);
        assert_eq!(drill.network(&workshop), None);
    }

    #[test]
    fn a_folder_without_a_plan_is_no_drill() {
        let workshop = workshop();
        saved_drill(&workshop, "first", &["status"]);
        assert_eq!(all(&workshop), []);
    }

    #[test]
    fn wishes_that_cannot_work_are_named() {
        let good = Wish {
            name: "first".to_owned(),
            student: "run/checkpoint-000001".into(),
            teachers: vec!["one".into(), "two".into()],
            stranger: Some("three".into()),
            games: 100,
        };
        assert_eq!(good.problem(), None);
        assert_eq!(
            good.arguments(),
            [
                "--student",
                "run/checkpoint-000001",
                "--teacher",
                "one",
                "--teacher",
                "two",
                "--stranger",
                "three",
                "--games",
                "100"
            ]
        );
        for bad in [
            Wish {
                name: "../first".to_owned(),
                ..good.clone()
            },
            Wish {
                teachers: Vec::new(),
                ..good.clone()
            },
            Wish {
                stranger: Some("two".into()),
                ..good.clone()
            },
            Wish { games: 0, ..good },
        ] {
            assert!(bad.problem().is_some(), "{bad:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_drill_starts_stops_and_goes_on() {
        use crate::app_core::training::test_support::{fake_trainer, saved_run};
        let workshop = workshop();
        fake_trainer(&workshop);
        saved_run(&workshop, "one", &[0.1], 1);
        let wish = Wish {
            name: "first".to_owned(),
            student: workshop.runs()[0].checkpoints[0].folder.clone(),
            teachers: vec!["engine".into()],
            stranger: None,
            games: 100,
        };
        let wait = |what: &str, done: &dyn Fn(&Drill) -> bool| {
            for _ in 0..400 {
                if let Some(drill) = all(&workshop).into_iter().find(|drill| done(drill)) {
                    return drill;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            panic!("{what}: {:?}", all(&workshop));
        };
        begin(&workshop, &wish).unwrap();
        let drill = wait("it runs", &|drill| {
            drill.phase() == Phase::Running && drill.status.step == Step::Practice
        });
        assert!(begin(&workshop, &wish).is_err(), "it exists");
        assert!(go_on(&workshop, "first").is_err(), "it is running");
        assert!(workshop.start("one", 1).is_err(), "the card is taken");
        training::ask_to_stop(drill.worker.unwrap()).unwrap();
        let stopped = wait("it stops", &|drill| drill.phase() == Phase::Stopped);
        assert_eq!(stopped.message, None);
        go_on(&workshop, "first").unwrap();
        let ended = wait("it ends", &|drill| drill.verdict.is_some());
        assert_eq!(ended.phase(), Phase::Accepted);
    }
}
