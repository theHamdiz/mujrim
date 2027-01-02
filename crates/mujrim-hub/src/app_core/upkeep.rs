//! Keeping up with what people play: the person here, and those somebody watches. Their new games
//! are fetched, engines look at them, and what they say becomes lessons, puzzles and a
//! study.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use mujrim_study::database::StudyDatabase;
use mujrim_study::durable;
use mujrim_study::move_tree::MoveTree;
use mujrim_study::opening::START_FEN;
use mujrim_study::scouting::PlayerGame;
use mujrim_study::study_doc::{Chapter, Study, free_title};
use mujrim_study::training::Puzzle;
use serde::{Deserialize, Serialize};
use updater::games::{Hosts, Site};

use super::logic::{counted, grouped};
use super::players::{self, Account, Amount, Crew, Exercise, Fetched, Lesson, Moment, Player};
use super::storage;

/// How many of the newest lost games engines look at, and how many of those become puzzles.
const NEWEST: usize = 20;
/// The chapters that the study of lost games keeps.
const CHAPTERS: usize = 40;
/// How long after a fetch that failed or was stopped it is tried again at the latest.
const AGAIN: u64 = 60 * 60;

/// How often new games are looked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Every {
    Never,
    Hour,
    SixHours,
    #[default]
    Day,
    Week,
}

impl Every {
    pub const ALL: [Self; 5] = [
        Self::Hour,
        Self::SixHours,
        Self::Day,
        Self::Week,
        Self::Never,
    ];

    const fn seconds(self) -> Option<u64> {
        const HOUR: u64 = 60 * 60;
        match self {
            Self::Never => None,
            Self::Hour => Some(HOUR),
            Self::SixHours => Some(6 * HOUR),
            Self::Day => Some(24 * HOUR),
            Self::Week => Some(7 * 24 * HOUR),
        }
    }
}

impl std::fmt::Display for Every {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Never => "Only when asked",
            Self::Hour => "Every hour",
            Self::SixHours => "Every six hours",
            Self::Day => "Every day",
            Self::Week => "Every week",
        })
    }
}

/// Which of the own games engines look at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum LooksAt {
    Nothing,
    #[default]
    NewestLost,
    Lost,
    Every,
}

impl LooksAt {
    pub const ALL: [Self; 4] = [Self::NewestLost, Self::Lost, Self::Every, Self::Nothing];
}

impl std::fmt::Display for LooksAt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Nothing => f.write_str("Nothing"),
            Self::NewestLost => write!(f, "The {NEWEST} newest losses"),
            Self::Lost => f.write_str("Every lost game"),
            Self::Every => f.write_str("Every game"),
        }
    }
}

/// What the person here wants of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Upkeep {
    pub every: Every,
    /// How many of the own games are fetched from each site.
    pub amount: Amount,
    pub looks_at: LooksAt,
}

impl Default for Upkeep {
    fn default() -> Self {
        Self {
            every: Every::default(),
            amount: Amount::All,
            looks_at: LooksAt::default(),
        }
    }
}

/// Somebody whose games are kept up with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub account: Account,
    /// Whether it is the person here.
    pub own: bool,
    amount: Amount,
    looks_at: LooksAt,
    /// The second of Unix time of the last fetch that brought all that is wanted, unless the
    /// engines were not done after it.
    last: Option<u64>,
}

/// Those to keep up with: the own accounts, and who is watched. `usual` is how many games are
/// fetched of others.
pub fn people(
    own: &[Account],
    known: &[Player],
    learned: &[Learned],
    wanted: Upkeep,
    usual: Amount,
) -> Vec<Person> {
    let complete = |account: &Account| {
        let player = known.iter().find(|player| player.account.is(account));
        player.and_then(|player| player.complete)
    };
    let here = own.iter().map(|account| {
        let complete = complete(account).filter(|(had, _)| *had >= wanted.amount);
        let looked_at = learned
            .iter()
            .find(|one| one.account.is(account))
            .map_or(LooksAt::Nothing, |one| one.looked_at);
        Person {
            account: account.clone(),
            own: true,
            amount: wanted.amount,
            looks_at: wanted.looks_at,
            last: complete
                .filter(|_| looked_at >= wanted.looks_at)
                .map(|(_, at)| at),
        }
    });
    let watched = known
        .iter()
        .filter(|player| player.watched && !own.iter().any(|own| own.is(&player.account)));
    let others = watched.map(|player| {
        let complete = player.complete;
        Person {
            account: player.account.clone(),
            own: false,
            amount: complete.map_or(usual, |(amount, _)| amount),
            looks_at: match wanted.looks_at {
                LooksAt::Nothing => LooksAt::Nothing,
                _ => LooksAt::NewestLost,
            },
            last: complete.map(|(_, at)| at),
        }
    });
    here.chain(others).collect()
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

/// How long there is nothing to do for somebody. `tried` is when it was last begun, however that
/// ended: a site without games of theirs is not asked without a rest either.
pub fn wait(every: Every, person: &Person, tried: Option<u64>, now: u64) -> Option<Duration> {
    let every = every.seconds()?;
    // A time that is still to come was noted by a clock that was wrong.
    let past = |at: Option<u64>| at.filter(|at| *at <= now);
    let next = past(person.last).map_or(0, |last| last + every);
    let again = past(tried).map_or(0, |tried| tried + every.min(AGAIN));
    Some(Duration::from_secs(next.max(again).saturating_sub(now)))
}

/// What the own games taught, kept for the next start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Learned {
    pub account: Account,
    /// The second of Unix time at which the games were looked at.
    pub at: u64,
    pub games: usize,
    pub new: usize,
    pub lessons: Vec<Lesson>,
    /// What engines have looked at since the last games arrived.
    #[serde(default = "nothing")]
    pub looked_at: LooksAt,
    /// Whether that was every game they had to look at. Nothing is read again then before new
    /// games arrive.
    #[serde(default)]
    pub settled: bool,
}

const fn nothing() -> LooksAt {
    LooksAt::Nothing
}

/// What is known of the own accounts, or of those somebody watches.
fn learned_file(own: bool) -> PathBuf {
    players::folder().join(if own { "lessons.json" } else { "watched.json" })
}

/// What is known of the own games, the account that was looked at last first.
pub fn learned() -> Vec<Learned> {
    learned_of(true)
}

fn learned_of(own: bool) -> Vec<Learned> {
    durable::read_to_show(&learned_file(own))
}

#[cfg(test)]
pub fn keep(learned_now: &Learned) -> Result<(), String> {
    keep_of(true, learned_now)
}

fn keep_of(own: bool, learned_now: &Learned) -> Result<(), String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let file = learned_file(own);
    let mut all: Vec<Learned> = durable::read_to_change(&file)?;
    all.retain(|one| !one.account.is(&learned_now.account));
    all.insert(0, learned_now.clone());
    let text = serde_json::to_string_pretty(&all).map_err(|error| error.to_string())?;
    durable::atomic_write_text(&file, &text)
}

/// How far the games of one account are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Arrival {
    /// Another account on the same site comes first.
    #[default]
    Waiting,
    /// So many games have arrived.
    Arriving(usize),
    Reading,
    Here {
        new: usize,
    },
    Failed,
}

impl std::fmt::Display for Arrival {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {
            Self::Waiting => f.write_str("Waiting"),
            Self::Arriving(0) => f.write_str("Asking for new games"),
            Self::Arriving(games) => write!(f, "{} arrived", counted(games, "game")),
            Self::Reading => f.write_str("Reading the games"),
            Self::Here { new: 0 } => f.write_str("Nothing new"),
            Self::Here { new } => f.write_str(&counted(new, "new game")),
            Self::Failed => f.write_str("Did not work"),
        }
    }
}

/// What is going on, for all accounts together. First all games arrive, then engines look at
/// them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub accounts: Vec<(Account, Arrival)>,
    /// How many of how many games the engines are done with.
    pub looked: Option<(usize, usize)>,
    /// How long they still need, in words.
    pub left: Option<String>,
}

impl Progress {
    pub fn of(people: &[Person]) -> Self {
        let waiting = |person: &Person| (person.account.clone(), Arrival::default());
        Self {
            accounts: people.iter().map(waiting).collect(),
            looked: None,
            left: None,
        }
    }
}

/// The games of one person, and what they say without an engine.
#[derive(Clone, Debug)]
pub struct Games {
    pub fetched: Fetched,
    pub learned: Learned,
    /// Empty when nothing is left to do with them.
    games: Vec<PlayerGame>,
    looks_at: LooksAt,
    own: bool,
}

/// Fetches what people have played since the last time and reads all of it. Different sites are
/// asked at the same time. `tell` hears how far each person is. Those who were not reached before
/// a stop have no result.
pub fn fetch_all(
    hosts: &Hosts,
    people: &[Person],
    stop: &AtomicBool,
    tell: &(dyn Fn(usize, Arrival) + Sync),
) -> Vec<Option<Result<Games, String>>> {
    let on_site = |site: Site| {
        let here = people.iter().enumerate();
        let here = here.filter(move |(_, person)| person.account.site == site);
        here.take_while(|_| !stop.load(Ordering::Relaxed))
            .map(|(place, person)| {
                let games = games_of(hosts, person, stop, &|arrival| tell(place, arrival));
                tell(
                    place,
                    match &games {
                        Ok(games) => Arrival::Here {
                            new: games.fetched.new,
                        },
                        Err(_) => Arrival::Failed,
                    },
                );
                (place, games)
            })
            .collect::<Vec<_>>()
    };
    let mut all: Vec<_> = people.iter().map(|_| None).collect();
    std::thread::scope(|scope| {
        let on_site = &on_site;
        let sites = Site::ALL.map(|site| {
            let here = storage::Here::of_this_thread();
            scope.spawn(move || {
                here.use_it();
                on_site(site)
            })
        });
        for site in sites {
            for (place, games) in site.join().unwrap_or_default() {
                all[place] = Some(games);
            }
        }
    });
    for (person, games) in people.iter().zip(&mut all) {
        if let Some(Ok(found)) = games
            && found.fetched.games > 0
            && let Err(error) = keep_of(person.own, &found.learned)
        {
            *games = Some(Err(error));
        }
    }
    all
}

fn games_of(
    hosts: &Hosts,
    person: &Person,
    stop: &AtomicBool,
    tell: &dyn Fn(Arrival),
) -> Result<Games, String> {
    tell(Arrival::Arriving(0));
    let account = &person.account;
    let fetched = players::fetch(hosts, account, person.amount, stop, |games| {
        tell(Arrival::Arriving(games));
    })?;
    let (own, looks_at) = (person.own, person.looks_at);
    let before = learned_of(own).into_iter().find(|one| {
        let same = one.account.is(account) && one.games == fetched.games && fetched.new == 0;
        same && one.settled && one.looked_at >= looks_at
    });
    if let Some(before) = before {
        return Ok(Games {
            fetched,
            learned: Learned {
                at: now(),
                new: 0,
                ..before
            },
            games: Vec::new(),
            looks_at,
            own,
        });
    }
    tell(Arrival::Reading);
    let study = players::study(&players::read(account), None);
    Ok(Games {
        fetched,
        learned: Learned {
            account: account.clone(),
            at: now(),
            games: fetched.games,
            new: fetched.new,
            lessons: study.lessons(),
            looked_at: LooksAt::Nothing,
            settled: looks_at == LooksAt::Nothing,
        },
        games: study.games,
        looks_at,
        own,
    })
}

/// What the engines found in the lost games of one person.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub moments: Vec<Moment>,
    /// The lost games with the moves that lost them.
    pub chapters: Vec<Chapter>,
    pub ended: Ended,
}

/// How the engines came to an end with the games of one person.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ended {
    #[default]
    WithAll,
    /// They were told to stop before that.
    Stopped,
    /// An engine failed.
    Failed,
}

impl Found {
    /// The mistakes that come back as puzzles. All of them would be too many to ever solve.
    pub fn puzzles(&self) -> impl Iterator<Item = Puzzle> {
        let newest = self.moments.iter().take(NEWEST);
        newest.map(|moment| moment.own_puzzle.clone())
    }
}

/// Lets engines look at the games of everybody at once, first at the lost ones. `tell` hears how
/// many of how many are done. Also gives the reason when not all of them could be looked at.
pub fn look_at_games(
    all: &[Games],
    crew: &Crew,
    stop: &AtomicBool,
    mut tell: impl FnMut(usize, usize),
) -> (Vec<Found>, Option<String>) {
    let (mut lost, mut others) = (Vec::new(), Vec::new());
    for (owner, games) in all.iter().enumerate() {
        let most = match games.looks_at {
            LooksAt::Nothing => 0,
            LooksAt::NewestLost => NEWEST,
            LooksAt::Lost | LooksAt::Every => usize::MAX,
        };
        let theirs = players::newest_lost(&games.games, most);
        lost.extend(theirs.into_iter().map(|game| (owner, game)));
        if games.looks_at == LooksAt::Every {
            others.extend(players::not_lost(&games.games).map(|game| (owner, game)));
        }
    }
    lost.append(&mut others);
    let (owners, games): (Vec<_>, Vec<_>) = lost.into_iter().unzip();
    let mut found = vec![Found::default(); all.len()];
    let mut left = vec![0_usize; all.len()];
    for &owner in &owners {
        left[owner] += 1;
    }
    let mut done = 0;
    tell(done, games.len());
    let ended = players::moments(&games, crew, stop, |place, moment| {
        found[owners[place]].moments.extend(moment);
        left[owners[place]] -= 1;
        done += 1;
        tell(done, games.len());
    });
    let mut problem = ended.err();
    for ((found, games), left) in found.iter_mut().zip(all).zip(left) {
        found.ended = match left {
            0 => Ended::WithAll,
            _ if problem.is_some() => Ended::Failed,
            _ => Ended::Stopped,
        };
        // The newest game comes first, whichever engine was faster.
        found.moments.sort_by_key(|moment| moment.game);
        let newest = found.moments.iter().take(CHAPTERS);
        let chapters =
            newest.filter_map(|moment| chapter(games.games.get(moment.game)?, moment).ok());
        found.chapters = chapters.collect();
        // What the own games taught is kept by those who asked, with `conclude`.
        if !games.own && games.fetched.games > 0 {
            problem = problem.or(conclude(games, found, true).err());
        }
    }
    (found, problem)
}

/// Adds what the engines found to what the games taught, and keeps it. `done` says that they do
/// not have to go on by themselves after one of them failed. After a stop they always have to.
pub fn conclude(games: &Games, found: &Found, done: bool) -> Result<(), String> {
    let mut learned = games.learned.clone();
    learned.settled = found.ended == Ended::WithAll;
    if learned.settled || done && found.ended == Ended::Failed {
        learned.looked_at = learned.looked_at.max(games.looks_at);
    }
    if let Some(lesson) = lesson_of(&found.moments) {
        learned.lessons.retain(|one| one.todo != lesson.todo);
        learned.lessons.insert(0, lesson);
    }
    if learned == games.learned {
        return Ok(());
    }
    keep_of(games.own, &learned)
}

/// What lies behind most of the mistakes that lost games.
fn lesson_of(moments: &[Moment]) -> Option<Lesson> {
    const OFTEN: usize = 3;
    let mut counts = HashMap::<_, usize>::new();
    for motif in moments.iter().filter_map(|moment| moment.motif) {
        *counts.entry(motif).or_default() += 1;
    }
    let (motif, count) = counts
        .into_iter()
        .max_by_key(|(motif, count)| (*count, motif.label()))?;
    (count >= OFTEN).then(|| Lesson {
        todo: motif.lesson().to_owned(),
        why: format!(
            "{}: behind {count} of the {} mistakes that engines found in your lost games.",
            motif.label(),
            grouped(moments.len() as u64)
        ),
        next: motif.theme().map(Exercise::Puzzles),
    })
}

/// Says how long the engines still need, from how fast they were lately.
#[derive(Clone, Copy, Debug)]
pub struct Forecast {
    from: Instant,
    done: usize,
}

impl Forecast {
    pub fn new(now: Instant) -> Self {
        Self { from: now, done: 0 }
    }

    /// In words, once enough is known.
    pub fn after(&mut self, done: usize, of: usize, now: Instant) -> Option<String> {
        /// Games that were looked at before go by in no time and say nothing.
        const KNOWN: Duration = Duration::from_secs(3);
        const ENOUGH: Duration = Duration::from_secs(15);
        let passed = now.duration_since(self.from);
        if passed < KNOWN {
            self.done = done;
        }
        let since = done.checked_sub(self.done).filter(|since| *since > 0)?;
        if passed < ENOUGH {
            return None;
        }
        let left = passed.as_secs_f64() / since as f64 * of.saturating_sub(done) as f64;
        Some(match (left / 60.0).ceil() as u64 {
            0 | 1 => "about a minute left".to_owned(),
            minutes @ 2..90 => format!("about {minutes} minutes left"),
            minutes => format!("about {} hours left", (minutes + 30) / 60),
        })
    }
}

/// A lost game with a word on the move that lost it, and what would have been better.
fn chapter(game: &PlayerGame, moment: &Moment) -> Result<Chapter, String> {
    const SHOWN: usize = 6;
    const TERRIBLE: f64 = 0.35;
    let mut tree = MoveTree::from_mainline(START_FEN, &game.moves.to_vec())?;
    let before = vec![0; moment.ply];
    let mistake = vec![0; moment.ply + 1];
    let mut line = before;
    for uci in moment.better_line.iter().take(SHOWN) {
        line = tree.play_uci(&line, uci)?;
    }
    let mut answer = mistake.clone();
    for uci in moment.answer.iter().take(SHOWN) {
        answer = tree.play_uci(&answer, uci)?;
    }
    let sign = if moment.cost >= TERRIBLE { "??" } else { "?" };
    tree.set_glyphs(&mistake, sign.to_owned())?;
    tree.set_comment(
        &mistake,
        format!(
            "This lost the game. Better was {}. The answer is {}.",
            moment.better, moment.answer_text
        ),
    )?;
    let day = game.date.replace('.', "-");
    let mut chapter = Chapter::new(format!("{day}, {}", moment.mistake), START_FEN, tree);
    chapter.chapter_url.clone_from(&game.id);
    chapter.orientation = if game.white { "white" } else { "black" }.to_owned();
    Ok(chapter)
}

/// Puts the chapters that are new before the others in the study of somebody's lost games. What
/// the person wrote into the older ones stays. Returns whether anything changed.
pub fn add_to_study(
    library: &mut StudyDatabase,
    name: &str,
    chapters: Vec<Chapter>,
) -> Result<bool, String> {
    let new_study = Study::new(format!("Lost games of {name}"));
    let mut study = if library.has_study(&new_study.id)? {
        library.load_study(&new_study.id)?
    } else {
        Study {
            chapters: Vec::new(),
            ..new_study
        }
    };
    let mut added = Vec::new();
    for mut chapter in chapters {
        let here = |other: &Chapter| other.chapter_url == chapter.chapter_url;
        if study.chapters.iter().any(here) {
            continue;
        }
        let taken = |title: &str| {
            let id = Chapter::new(title, START_FEN, MoveTree::default()).id;
            let mut all = study.chapters.iter().chain(&added);
            all.any(|other: &Chapter| other.id == id)
        };
        let title = free_title(&chapter.title, taken);
        chapter.id = Chapter::new(&*title, START_FEN, MoveTree::default()).id;
        chapter.title = title;
        added.push(chapter);
    }
    if added.is_empty() {
        return Ok(false);
    }
    added.append(&mut study.chapters);
    added.truncate(CHAPTERS);
    study.chapters = added;
    library.save_study(&study)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::logic;
    use crate::app_core::players::Reach;
    use crate::app_core::players::tests::{ada, game, keep, review_lost_game, serve};
    use mujrim_study::weak_spots::Motif;

    fn everybody(own: &[Account], known: &[Player]) -> Vec<Person> {
        let wanted = Upkeep {
            amount: Amount::Hundred,
            ..Upkeep::default()
        };
        let learned = known.iter().map(|player| Learned {
            account: player.account.clone(),
            at: 0,
            games: 0,
            new: 0,
            lessons: Vec::new(),
            looked_at: LooksAt::Every,
            settled: true,
        });
        people(
            own,
            known,
            &learned.collect::<Vec<_>>(),
            wanted,
            Amount::Hundred,
        )
    }

    fn person() -> Person {
        everybody(&[ada()], &players::list()).remove(0)
    }

    #[test]
    fn own_accounts_and_the_watched_are_kept_up_with() {
        let bo = Account {
            name: "Bo".to_owned(),
            ..ada()
        };
        let player = |name: &str, watched| Player {
            account: Account {
                name: name.to_owned(),
                ..ada()
            },
            games: 3,
            complete: Some((Amount::All, 100)),
            watched,
            reach: Reach::First,
        };
        let known = [player("bo", true), player("Cy", true), player("Di", false)];
        let all = everybody(&[ada(), bo], &known);
        let all = all
            .iter()
            .map(|one| (one.account.name.as_str(), one.own, one.amount, one.last))
            .collect::<Vec<_>>();
        let wanted = [
            ("Ada", true, Amount::Hundred, None),
            ("Bo", true, Amount::Hundred, Some(100)),
            ("Cy", false, Amount::All, Some(100)),
        ];
        assert_eq!(all, wanted);
    }

    #[test]
    fn nobody_is_asked_for_too_often() {
        let mut ada = Person {
            account: ada(),
            own: true,
            amount: Amount::All,
            looks_at: LooksAt::default(),
            last: None,
        };
        const DAY: u64 = 86_400;
        let now = 100 * DAY;
        let secs = |person: &Person, failed| {
            wait(Every::Day, person, failed, now).map(|wait| wait.as_secs())
        };
        assert_eq!(secs(&ada, None), Some(0), "never fetched");
        assert_eq!(secs(&ada, Some(now - 60)), Some(AGAIN - 60));
        ada.last = Some(now - DAY / 2);
        assert_eq!(secs(&ada, None), Some(DAY / 2));
        ada.last = Some(now + 1_000 * DAY);
        assert_eq!(secs(&ada, Some(now + DAY)), Some(0), "the clock was ahead");
        ada.last = Some(now - 3 * DAY);
        assert_eq!(secs(&ada, None), Some(0));
        assert_eq!(wait(Every::Never, &ada, None, now), None);
    }

    #[test]
    fn a_lost_game_becomes_a_lesson_a_puzzle_and_a_chapter() {
        review_lost_game();
        let (hosts, asked) = serve(vec![[game(2, false), game(1, true)].join("\n\n")]);
        let engine = || Err("no engine is needed for a game that was reviewed".to_owned());
        let stop = AtomicBool::new(false);
        let mut games = fetch_all(&hosts, &[person()], &stop, &|_, _| {});
        let games = games.remove(0).expect("a result").expect("the games");
        asked.join().expect("one request");
        assert_eq!((games.fetched.games, games.fetched.new), (2, 1));
        assert_eq!(learned(), std::slice::from_ref(&games.learned));
        let mut told = Vec::new();
        let crew = Crew::new("Test", &engine);
        let (mut found, problem) = look_at_games(&[games], &crew, &stop, |done, of| {
            told.push((done, of));
        });
        assert_eq!((told, problem), (vec![(0, 1), (1, 1)], None));
        let done = found.remove(0);
        assert_eq!(done.moments.len(), 1);

        let mut library = StudyDatabase::open(logic::study_database_path()).expect("a library");
        let add = |library: &mut StudyDatabase| {
            add_to_study(library, "Ada", done.chapters.clone()).expect("saved")
        };
        assert!(add(&mut library));
        let mut study = library.list_studies().expect("studies").remove(0);
        assert_eq!(study.title, "Lost games of Ada");
        let chapter = &mut study.chapters[0];
        assert_eq!(chapter.title, "2026-12-01, 3... Nf6");
        let pgn = chapter.tree.to_pgn();
        assert!(pgn.contains("Better was g6. The answer is Qxf7#."), "{pgn}");
        assert!(pgn.contains("3... g6"), "{pgn}");
        chapter.chapter_notes = "Look at f7!".to_owned();
        library.save_study(&study).expect("saved");
        assert!(!add(&mut library), "the same game is there once");
        let again = library.load_study(&study.id).expect("the study");
        assert_eq!(again.chapters[0].chapter_notes, "Look at f7!");
    }

    #[test]
    fn games_are_read_without_an_engine_too() {
        keep(&[]);
        let games = (0..12).map(|number| game(number, number < 8));
        let (hosts, _) = serve(vec![games.collect::<Vec<_>>().join("\n\n")]);
        let stop = AtomicBool::new(false);
        let mut done = fetch_all(&hosts, &[person()], &stop, &|_, _| {});
        let done = done.remove(0).expect("a result").expect("the games");
        assert!(!done.learned.lessons.is_empty());
        assert_eq!(
            learned()[0].lessons,
            done.learned.lessons,
            "as they were saved"
        );
    }

    /// Somebody with a game on each site.
    fn on_both_sites() -> (Hosts, Vec<Person>) {
        let other = Account {
            site: Site::ChessCom,
            ..ada()
        };
        let lost = game(2, true).replace("lichess.org/game", "chess.com/game");
        let month = serde_json::json!({ "games": [
            { "url": "https://chess.com/game2", "pgn": lost, "end_time": 9, "rules": "chess" },
        ]});
        let months = serde_json::json!({ "archives": ["https://chess.com/2026/12"] });
        let (lichess, _) = serve(vec![[game(1, true), game(3, false)].join("\n\n")]);
        let (chess_com, _) = serve(vec![months.to_string(), month.to_string()]);
        let hosts = Hosts {
            chess_com: chess_com.chess_com,
            ..lichess
        };
        (hosts, everybody(&[ada(), other], &[]))
    }

    #[test]
    fn all_games_arrive_before_engines_look_once_at_all_of_them() {
        review_lost_game();
        players::forget(&ada()).expect("only the review stays");
        let (hosts, people) = on_both_sites();
        let stop = AtomicBool::new(false);
        let told = std::sync::Mutex::new(Progress::of(&people));
        let games = fetch_all(&hosts, &people, &stop, &|place, arrival| {
            told.lock().expect("a list").accounts[place].1 = arrival;
        });
        let all = games.into_iter().flatten().collect::<Result<Vec<_>, _>>();
        let all = all.expect("the games of both");
        let told = told.into_inner().expect("a list");
        let arrived = told
            .accounts
            .iter()
            .map(|(account, arrival)| format!("{}: {arrival}", account.site));
        assert_eq!(
            arrived.collect::<Vec<_>>(),
            ["Lichess: 2 new games", "Chess.com: 1 new game"]
        );
        assert_eq!(
            players::list().len(),
            2,
            "neither site wrote over the other"
        );
        assert_eq!(learned().len(), 2);

        let engine = || Err("no engine is needed for a game that was reviewed".to_owned());
        let mut told = Vec::new();
        let (found, problem) =
            look_at_games(&all, &Crew::new("Test", &engine), &stop, |done, of| {
                told.push((done, of));
            });
        assert_eq!(told, [(0, 2), (1, 2), (2, 2)], "one count for all accounts");
        assert_eq!(problem, None);
        assert!(found.iter().all(|found| found.moments.len() == 1));
    }

    #[test]
    fn what_is_done_is_not_read_again_until_games_arrive() {
        review_lost_game();
        for own in [true, false] {
            players::forget(&ada()).expect("only the review stays");
            let person = Person { own, ..person() };
            let page = |games: &[String]| games.join("\n\n");
            let (hosts, _) = serve(vec![
                page(&[game(2, false), game(1, true)]),
                page(&[game(2, false)]),
                page(&[game(3, false), game(2, false)]),
            ]);
            let engine = || Err("no engine is needed for a game that was reviewed".to_owned());
            let (crew, stop) = (Crew::new("Test", &engine), AtomicBool::new(false));
            let round = || {
                let games = fetch_all(&hosts, std::slice::from_ref(&person), &stop, &|_, _| {});
                let games = games.into_iter().flatten().collect::<Result<Vec<_>, _>>();
                let games = games.expect("the games");
                let (found, problem) = look_at_games(&games, &crew, &stop, |_, _| {});
                assert_eq!((found[0].ended, problem), (Ended::WithAll, None));
                conclude(&games[0], &found[0], true).expect("kept");
                games[0].games.len()
            };
            assert_eq!((round(), round(), round()), (2, 0, 3));
        }
    }

    #[test]
    fn a_look_that_was_cut_off_is_not_complete() {
        keep(&[game(1, true)]);
        let (hosts, _) = serve(vec![game(2, true)]);
        let mut games = fetch_all(&hosts, &[person()], &AtomicBool::new(false), &|_, _| {});
        let games = [games.remove(0).expect("a result").expect("the games")];
        let engine = || Err("it is broken".to_owned());
        let crew = Crew::new("Test", &engine);
        let looked_at = |found: &Found| {
            conclude(&games[0], found, true).expect("kept");
            let kept = learned().remove(0);
            assert!(!kept.settled);
            kept.looked_at
        };
        let found = Found {
            ended: Ended::Stopped,
            ..Found::default()
        };
        assert_eq!(looked_at(&found), LooksAt::Nothing, "they go on");
        let (found, _) = look_at_games(&games, &crew, &AtomicBool::new(false), |_, _| {});
        assert_eq!(found[0].ended, Ended::Failed);
        assert_eq!(
            looked_at(&found[0]),
            LooksAt::NewestLost,
            "until it is time again"
        );
    }

    #[test]
    fn a_study_that_cannot_be_read_is_not_replaced() {
        let path = logic::study_database_path();
        let mut library = StudyDatabase::open(&path).expect("a library");
        let chapters = vec![Chapter::new("One", START_FEN, MoveTree::default())];
        assert!(add_to_study(&mut library, "Ada", chapters.clone()).expect("saved"));
        let id = library.list_studies().expect("studies")[0].id.clone();
        drop(library);
        // The moves are no longer what they were.
        let file = path.join("mujrim.sqlite3");
        let mut bytes = std::fs::read(&file).expect("the database");
        let tree = b"{\"start_fen\"";
        let places = (0..bytes.len() - tree.len()).filter(|&at| bytes[at..].starts_with(tree));
        for at in places.collect::<Vec<_>>() {
            bytes[at] = b'}';
        }
        std::fs::write(&file, bytes).expect("a broken study");
        let mut library = StudyDatabase::open(&path).expect("a library");
        assert!(library.load_study(&id).is_err());
        let mut other = chapters;
        other[0].chapter_url = "https://lichess.org/game9".to_owned();
        assert!(add_to_study(&mut library, "Ada", other).is_err());
    }

    #[test]
    fn nobody_is_asked_after_a_stop() {
        let (hosts, people) = on_both_sites();
        let stop = AtomicBool::new(true);
        let games = fetch_all(&hosts, &people, &stop, &|_, _| {});
        assert!(games.iter().all(Option::is_none));
    }

    #[test]
    fn an_engine_that_does_not_start_is_told() {
        keep(&[game(1, true)]);
        let (hosts, _) = serve(vec![game(1, true)]);
        let stop = AtomicBool::new(false);
        let games = fetch_all(&hosts, &[person()], &stop, &|_, _| {});
        let all = games.into_iter().flatten().collect::<Result<Vec<_>, _>>();
        let engine = || Err("it is broken".to_owned());
        let crew = Crew::new("Test", &engine);
        let (found, problem) = look_at_games(&all.expect("games"), &crew, &stop, |_, _| {});
        assert!(found[0].moments.is_empty());
        assert_eq!(problem.as_deref(), Some("it is broken"));
    }

    #[test]
    fn more_games_and_unfinished_work_are_due_at_once() {
        let known = [Player {
            account: ada(),
            games: 500,
            complete: Some((Amount::FiveHundred, 100)),
            watched: false,
            reach: Reach::First,
        }];
        let learned = |looked_at| Learned {
            account: ada(),
            at: 0,
            games: 500,
            new: 0,
            lessons: Vec::new(),
            looked_at,
            settled: false,
        };
        let last = |amount, looked_at| {
            let wanted = Upkeep {
                amount,
                ..Upkeep::default()
            };
            people(&[ada()], &known, &[learned(looked_at)], wanted, amount)[0].last
        };
        let (all, none) = (LooksAt::Every, LooksAt::Nothing);
        assert_eq!(last(Amount::FiveHundred, all), Some(100));
        assert_eq!(last(Amount::Hundred, all), Some(100), "more are here");
        assert_eq!(last(Amount::All, all), None, "the older ones are missing");
        assert_eq!(last(Amount::FiveHundred, none), None, "engines go on");
    }

    #[test]
    fn engines_look_at_as_much_as_is_wanted() {
        review_lost_game();
        let all = (0..30).map(|number| game(number, number < 25));
        let games = players::read(&keep(&all.collect::<Vec<_>>()));
        let engine = || Err("no engine".to_owned());
        let seen = |looks_at, games: Vec<PlayerGame>| {
            let games = Games {
                fetched: Fetched {
                    games: 30,
                    new: 30,
                    arrived: 30,
                    stopped: false,
                },
                learned: Learned {
                    account: ada(),
                    at: 0,
                    games: 30,
                    new: 30,
                    lessons: Vec::new(),
                    looked_at: LooksAt::Nothing,
                    settled: false,
                },
                games,
                looks_at,
                own: true,
            };
            let (stop, mut of) = (AtomicBool::new(false), 0);
            let (mut found, _) = look_at_games(
                std::slice::from_ref(&games),
                &Crew::new("Test", &engine),
                &stop,
                |_, all| {
                    of = all;
                },
            );
            (of, found.remove(0), games)
        };
        assert_eq!(seen(LooksAt::Nothing, games.clone()).0, 0);
        assert_eq!(seen(LooksAt::NewestLost, games.clone()).0, NEWEST);
        assert_eq!(seen(LooksAt::Every, games.clone()).0, 30);
        let (of, mut found, all) = seen(LooksAt::Lost, games);
        assert_eq!((of, found.moments.len()), (25, 25));
        assert_eq!(found.puzzles().count(), NEWEST);
        for moment in &mut found.moments {
            moment.motif = Some(Motif::HangingPiece);
        }
        conclude(&all, &found, true).expect("kept");
        let learned = learned().remove(0);
        assert_eq!(learned.looked_at, LooksAt::Lost);
        let why = &learned.lessons[0].why;
        assert!(
            why.ends_with("mistakes that engines found in your lost games."),
            "{why}"
        );
    }

    #[test]
    fn the_time_left_follows_the_pace_of_new_games() {
        let begun = Instant::now();
        let at = |seconds| begun + Duration::from_secs(seconds);
        let mut forecast = Forecast::new(begun);
        assert_eq!(forecast.after(400, 1_000, at(1)), None);
        assert_eq!(forecast.after(405, 1_000, at(10)), None, "too early to say");
        let left = forecast.after(500, 1_000, at(60)).expect("a guess");
        assert_eq!(left, "about 5 minutes left");
        let left = forecast.after(999, 1_000, at(600)).expect("a guess");
        assert_eq!(left, "about a minute left");
        let mut slow = Forecast::new(begun);
        let left = slow.after(10, 1_000, at(100)).expect("a guess");
        assert_eq!(left, "about 3 hours left");
    }
}
