//! People on Lichess and Chess.com whose games are looked at: opponents to prepare for, and the
//! person who uses the app. Their games are fetched into one file each, and read from there.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use mujrim_protocols::EngineSession;
use mujrim_study::annotation::win_probability;
use mujrim_study::opening::START_FEN;
use mujrim_study::puzzles::Theme;
use mujrim_study::scouting::{self, Advice, OpeningRecord, Outcome, PlayerGame, Report, Speed};
use mujrim_study::training::Puzzle;
use mujrim_study::weak_spots::{self, Motif, Slip, WeakSpots};
use mujrim_study::{durable, pgn};
use serde::{Deserialize, Serialize};
use updater::download::FetchError;
use updater::games::{self, Hosts, Site, Wanted};

use super::engine_check;
use super::review::{self, GameReview, Pace};
use super::settings::Accounts;
use super::storage;

/// Where somebody plays, and under which name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Account {
    pub site: Site,
    pub name: String,
}

impl Account {
    /// An error for what cannot be a username.
    pub fn new(site: Site, name: &str) -> Result<Self, String> {
        // People paste the address of a profile as well.
        let name = name.trim().trim_end_matches('/');
        let name = name.rsplit('/').next().unwrap_or(name);
        if !games::is_username(name) {
            return Err(format!(
                "Enter a username of {site}: letters, digits, - and _."
            ));
        }
        Ok(Self {
            site,
            name: name.to_owned(),
        })
    }

    /// Neither site tells capital letters apart.
    pub fn is(&self, other: &Self) -> bool {
        self.site == other.site && self.name.eq_ignore_ascii_case(&other.name)
    }

    fn file(&self) -> PathBuf {
        let site = match self.site {
            Site::Lichess => "lichess",
            Site::ChessCom => "chess-com",
        };
        let name = self.name.to_ascii_lowercase();
        folder().join(format!("{site}-{name}.pgn"))
    }
}

/// Tests must not ask the real sites.
pub fn hosts() -> Hosts {
    if cfg!(test) {
        let nobody = "http://127.0.0.1:9".to_owned();
        return Hosts {
            lichess: nobody.clone(),
            chess_com: nobody,
            pause: std::time::Duration::ZERO,
        };
    }
    Hosts::default()
}

/// Where the person here plays.
pub fn own_accounts(accounts: &Accounts) -> Vec<Account> {
    let names = [
        (Site::Lichess, &accounts.lichess),
        (Site::ChessCom, &accounts.chess_com),
    ];
    let named = |(site, name): (Site, &String)| Account::new(site, name).ok();
    names.into_iter().filter_map(named).collect()
}

/// How many of the newest games are fetched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Amount {
    Hundred,
    #[default]
    FiveHundred,
    TwoThousand,
    All,
}

impl Amount {
    pub const ALL: [Self; 4] = [
        Self::Hundred,
        Self::FiveHundred,
        Self::TwoThousand,
        Self::All,
    ];

    const fn most(self) -> usize {
        match self {
            Self::Hundred => 100,
            Self::FiveHundred => 500,
            Self::TwoThousand => 2_000,
            Self::All => usize::MAX,
        }
    }
}

impl std::fmt::Display for Amount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Hundred => "Last 100 games",
            Self::FiveHundred => "Last 500 games",
            Self::TwoThousand => "Last 2,000 games",
            Self::All => "All games",
        })
    }
}

/// Somebody whose games are here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Player {
    pub account: Account,
    pub games: usize,
    /// What the last fetch that came to its end asked for, and the second of Unix time at which
    /// it began. None as long as no fetch got that far.
    pub complete: Option<(Amount, u64)>,
    /// Whether new games are fetched without being asked for.
    #[serde(default)]
    pub watched: bool,
    /// How far back the games from Lichess go.
    #[serde(default)]
    pub reach: Reach,
}

/// How far back the games of somebody go without a gap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reach {
    /// Earlier versions did not note it, and took the 10,000 games that Lichess sends at once for
    /// all of them.
    #[default]
    Unknown,
    /// Every game that began between these seconds of Unix time is here.
    Between { from: u64, to: u64 },
    /// To the first one.
    First,
}

impl Reach {
    /// With the games that have just arrived. Those that leave a gap to the others are asked for
    /// again the next time.
    fn with(self, arrived: Option<(u64, u64)>) -> Self {
        match (self, arrived) {
            (Self::Unknown, Some((from, to))) => Self::Between { from, to },
            (Self::Between { from, to }, Some((oldest, newest))) if oldest <= to => Self::Between {
                from: from.min(oldest),
                to: to.max(newest),
            },
            _ => self,
        }
    }
}

pub fn folder() -> PathBuf {
    storage::data_dir().join("players")
}

fn list_file() -> PathBuf {
    folder().join("players.json")
}

/// Those whose games are here, the one fetched last first.
pub fn list() -> Vec<Player> {
    durable::read_to_show(&list_file())
}

fn save_list(players: &[Player]) -> Result<(), String> {
    let text = serde_json::to_string_pretty(players).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(folder()).map_err(|error| error.to_string())?;
    durable::atomic_write_text(&list_file(), &text)
}

/// Changes the list. Two sites may be done with somebody at the same time.
fn change_list(change: impl FnOnce(&mut Vec<Player>)) -> Result<(), String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut players = durable::read_to_change(&list_file())?;
    change(&mut players);
    save_list(&players)
}

/// Forgets somebody and removes the games.
pub fn forget(account: &Account) -> Result<(), String> {
    change_list(|players| players.retain(|player| !player.account.is(account)))?;
    durable::remove_file(&account.file());
    durable::remove_file(&part_of(account));
    Ok(())
}

/// Keeps up with somebody from now on, or no longer.
pub fn watch(account: &Account, on: bool) -> Result<(), String> {
    change_list(|players| {
        for player in players {
            if player.account.is(account) {
                player.watched = on;
            }
        }
    })
}

/// Games that arrive are added to this file, so that none is lost when the power is.
fn part_of(account: &Account) -> PathBuf {
    account.file().with_extension("part")
}

/// The single games of a file.
fn split(text: &str) -> Vec<&str> {
    const START: &str = "[Event ";
    let starts = text
        .match_indices(START)
        .map(|(at, _)| at)
        .filter(|&at| at == 0 || text.as_bytes()[at - 1] == b'\n')
        .collect::<Vec<_>>();
    let ends = starts.iter().skip(1).copied().chain([text.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(&start, end)| text[start..end].trim_end())
        .collect()
}

/// The address of a game, which no other one has.
fn id_of(source: &str) -> &str {
    let tag = |name| pgn::source_tag(source, name);
    tag("Link")
        .or_else(|| tag("Site"))
        .filter(|address| address.contains('/'))
        .unwrap_or(source)
}

/// What became of the games that arrived.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Merged {
    /// How many games are here now, and how many of them are new.
    games: usize,
    new: usize,
    arrived: usize,
    /// When the oldest and the newest of those that arrived began.
    span: Option<(u64, u64)>,
}

/// Cuts a game off that was still being written when the power went.
fn mend_part(account: &Account) -> Result<(), String> {
    let part = part_of(account);
    let broken = |error: std::io::Error| format!("{} cannot be read: {error}", part.display());
    let bytes = std::fs::read(&part).map_err(broken)?;
    if bytes.is_empty() || bytes.ends_with(b"\n\n") {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&bytes);
    let whole = text.rfind("\n\n[Event ").map_or(0, |at| at + 2);
    durable::atomic_write_text(&part, &text[..whole])
}

/// Puts the games that have just arrived before those that were here. Nothing is written when all
/// of them were known.
fn merge(account: &Account) -> Result<Merged, String> {
    let read = |path: PathBuf| match std::fs::read(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        read => read.map_err(|error| format!("{} cannot be read: {error}", path.display())),
    };
    let (arrived, before) = (read(part_of(account))?, read(account.file())?);
    let arrived = String::from_utf8_lossy(&arrived);
    let before = String::from_utf8_lossy(&before);
    let (arrived, before) = (split(&arrived), split(&before));
    let had = before
        .iter()
        .map(|game| id_of(game))
        .collect::<HashSet<_>>();
    let mut known = HashSet::new();
    let mut all = Vec::with_capacity(arrived.len() + before.len());
    for &game in arrived.iter().chain(&before) {
        if known.insert(id_of(game)) {
            all.push(game);
        }
    }
    let new = known.len() - had.len();
    let mut span = None;
    if account.site == Site::Lichess {
        let began = arrived.iter().filter_map(|game| games::began(game));
        span = began.fold(None, |span, at| {
            let (oldest, newest) = span.unwrap_or((at, at));
            Some((at.min(oldest), at.max(newest)))
        });
        // Older games may arrive after newer ones.
        if all.iter().all(|game| games::began(game).is_some()) {
            all.sort_by_cached_key(|game| Reverse(games::began(game)));
        }
    }
    if new > 0 {
        let mut text = all.join("\n\n");
        text.push_str("\n\n");
        durable::atomic_write_text(&account.file(), &text)?;
    }
    durable::remove_file(&part_of(account));
    Ok(Merged {
        games: known.len(),
        new,
        arrived: arrived.len(),
        span,
    })
}

/// When the oldest game that is here began.
fn oldest_of(account: &Account) -> Option<u64> {
    let text = std::fs::read(account.file()).ok()?;
    let text = String::from_utf8_lossy(&text);
    split(&text)
        .iter()
        .filter_map(|game| games::began(game))
        .min()
}

/// How far back a site is asked again. Lichess goes by the time at which a game began and leaves
/// out those that are still played, and what Chess.com says can be hours old.
fn overlap(account: &Account) -> u64 {
    const DAY: u64 = 24 * 60 * 60;
    if plays_for_days(&account.file()) {
        30 * DAY
    } else {
        2 * DAY
    }
}

/// Whether there is a game of correspondence chess in a file.
fn plays_for_days(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let lines = BufReader::new(file).split(b'\n').map_while(Result::ok);
    lines.filter(|line| line.starts_with(b"[")).any(|line| {
        let line = String::from_utf8_lossy(&line).to_lowercase();
        line.starts_with("[event ") && line.contains("correspondence")
            || line.starts_with("[timecontrol ") && line.contains('/')
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fetched {
    /// How many games are here now, and how many of them are new.
    pub games: usize,
    pub new: usize,
    /// How many of the newest games the site sent, with those that were here before.
    pub arrived: usize,
    pub stopped: bool,
}

/// Brings the games of somebody here. A fetch that was stopped, or broke, keeps what arrived. Each
/// site is asked by one at a time, and another one waits for it: the sites ask for that.
pub fn fetch(
    hosts: &Hosts,
    account: &Account,
    amount: Amount,
    stop: &AtomicBool,
    mut on_game: impl FnMut(usize),
) -> Result<Fetched, String> {
    static SITES: [Mutex<()>; Site::ALL.len()] = [const { Mutex::new(()) }; Site::ALL.len()];
    let site = &SITES[account.site as usize];
    let _one = site.lock().unwrap_or_else(PoisonError::into_inner);
    std::fs::create_dir_all(folder())
        .map_err(|error| format!("{} cannot be written to: {error}", folder().display()))?;
    // What a fetch left that was cut off.
    let left = if part_of(account).exists() {
        mend_part(account)?;
        merge(account)?
    } else {
        Merged::default()
    };
    let known = list().into_iter().find(|one| one.account.is(account));
    let begun = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    let noted = known.as_ref().map_or(Reach::Unknown, |player| player.reach);
    // A time that is still to come was noted by a clock that was wrong.
    let mut complete = known
        .and_then(|player| player.complete)
        .filter(|(_, at)| *at <= begun);
    let mut reach = match (noted, complete) {
        (Reach::Between { to, .. }, _) if to > begun => Reach::Unknown,
        (Reach::Unknown, Some((Amount::All, at))) => {
            oldest_of(account).map_or(noted, |from| Reach::Between { from, to: at })
        }
        _ => noted,
    }
    .with(left.span);
    let goes_back = match reach {
        Reach::Between { from, to } if account.site == Site::Lichess && amount == Amount::All => {
            Some((from, to))
        }
        _ => None,
    };
    let newer = |at: u64| Wanted {
        since: at.saturating_sub(overlap(account)),
        until: None,
        most: usize::MAX,
    };
    let steps = match (goes_back, complete) {
        // First what was played since, then what is older than the oldest game here.
        (Some((from, to)), _) => vec![
            newer(to),
            Wanted {
                since: 0,
                until: Some(from),
                most: usize::MAX,
            },
        ],
        // Only what was played since, if at least as many games are here.
        (None, Some((had, at))) if had >= amount => vec![newer(at)],
        _ => vec![Wanted {
            since: 0,
            until: None,
            most: amount.most(),
        }],
    };
    let part = part_of(account);
    let broken = |error: std::io::Error| format!("{} cannot be written: {error}", part.display());
    let mut done = left;
    let mut ended = Ok(0);
    for step in steps {
        let mut file = std::fs::File::create(&part).map_err(broken)?;
        let before = done.arrived - left.arrived;
        let mut arrived = before;
        ended = games::fetch(hosts, account.site, &account.name, step, stop, |game| {
            writeln!(file, "{}\n", game.trim_end()).map_err(broken)?;
            arrived += 1;
            on_game(arrived);
            Ok(())
        });
        file.sync_data().map_err(broken)?;
        drop(file);
        let merged = merge(account)?;
        done = Merged {
            games: merged.games,
            new: done.new + merged.new,
            arrived: done.arrived + merged.arrived,
            span: merged.span,
        };
        reach = reach.with(merged.span);
        let Ok(count) = &ended else {
            break;
        };
        if step.since == 0 && *count < step.most {
            reach = Reach::First;
        } else if let Reach::Between { from, .. } = reach {
            reach = Reach::Between { from, to: begun };
        }
    }
    let Merged {
        games,
        new,
        mut arrived,
        ..
    } = done;
    if goes_back.is_some() {
        // Old games are new here as well.
        arrived = games;
    }
    complete = match &ended {
        Ok(_) => Some((complete.map_or(amount, |(had, _)| had.max(amount)), begun)),
        // There are older ones, so these were not all.
        Err(_) if goes_back.is_some() => complete.filter(|(had, _)| *had < Amount::All),
        Err(_) => complete,
    };
    if games > 0 {
        change_list(|players| {
            let place = players.iter().position(|one| one.account.is(account));
            let watched = place.is_some_and(|place| players.remove(place).watched);
            let player = Player {
                account: account.clone(),
                games,
                complete,
                watched,
                reach,
            };
            players.insert(0, player);
        })?;
    }
    match ended {
        Ok(_) | Err(FetchError::Stopped) => Ok(Fetched {
            games,
            new,
            arrived,
            stopped: ended.is_err(),
        }),
        Err(FetchError::Transient(error) | FetchError::Permanent(error)) if new > 0 => Err(
            format!("{error} {new} games arrived before that and are kept."),
        ),
        Err(FetchError::Transient(error) | FetchError::Permanent(error)) => Err(error),
    }
}

/// The games of somebody that are here, the newest first. Broken ones are left out.
pub fn read(account: &Account) -> Vec<PlayerGame> {
    types::init();
    let text = std::fs::read(account.file()).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let sources = split(&text);
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    let share = sources.len().div_ceil(workers).max(1);
    let parse = |sources: &[&str]| {
        sources
            .iter()
            .filter_map(|source| {
                let game = pgn::parse_games(source).ok()?.pop()?;
                PlayerGame::of(id_of(source), &game, &account.name)
            })
            .collect::<Vec<_>>()
    };
    std::thread::scope(|scope| {
        let parts = sources
            .chunks(share)
            .map(|sources| scope.spawn(move || parse(sources)))
            .collect::<Vec<_>>();
        parts
            .into_iter()
            .flat_map(|part| part.join().unwrap_or_default())
            .collect()
    })
}

/// The newest games as they came, in parts that do not keep the library busy for long.
pub fn for_library(account: &Account, newest: usize) -> Vec<String> {
    const AT_ONCE: usize = 200;
    let text = std::fs::read(account.file()).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let mut games = split(&text);
    games.truncate(newest);
    games.retain(|game| pgn::parse_games(game).is_ok());
    games
        .chunks(AT_ONCE)
        .map(|games| games.join("\n\n"))
        .collect()
}

/// One thing to do against somebody, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub todo: String,
    pub why: String,
}

/// What the games of somebody say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Study {
    pub games: Vec<PlayerGame>,
    pub report: Report,
    pub spots: WeakSpots,
    /// Lines to play against them: first with White, then with Black.
    pub lines: [Vec<Advice>; 2],
    /// Opening moves they get wrong, when the other side has White and when it has Black.
    pub slips: [Vec<Slip>; 2],
}

/// Looks at the games of one speed, or at all of them.
pub fn study(games: &[PlayerGame], speed: Option<Speed>) -> Study {
    let games = games
        .iter()
        .filter(|game| speed.is_none() || game.speed == speed)
        .cloned()
        .collect::<Vec<_>>();
    Study {
        report: scouting::report(&games),
        spots: weak_spots::find(&games),
        lines: [false, true].map(|white| scouting::lines_against(&games, white)),
        slips: [false, true].map(|white| weak_spots::slips(&games, white)),
        games,
    }
}

const fn colour(white: bool) -> &'static str {
    if white { "White" } else { "Black" }
}

pub fn percent(share: f64) -> String {
    format!("{:.0} %", share * 100.0)
}

/// Moves as people write them, as in "1. e4 c5 2. c3".
pub fn line_text(moves: &[String]) -> String {
    let named = super::logic::san_annotated_moves(START_FEN, moves, &[]);
    let mut text = String::new();
    for (ply, san) in named.iter().enumerate() {
        if ply > 0 {
            text.push(' ');
        }
        if ply % 2 == 0 {
            text.push_str(&format!("{}. ", ply / 2 + 1));
        }
        text.push_str(san);
    }
    text
}

impl Study {
    /// What to do against them, the most useful first.
    pub fn plan(&self) -> Vec<Step> {
        const MOST: usize = 6;
        /// A few games prove nothing.
        const OFTEN: usize = 3;
        let mut steps = Vec::new();
        let mut add = |todo: String, why: String| steps.push(Step { todo, why });
        for (lines, we_have_white) in self.lines.iter().zip([true, false]) {
            let Some(line) = lines.first() else { continue };
            let theirs = if we_have_white {
                self.report.black
            } else {
                self.report.white
            };
            let usual = 1.0 - theirs.score().unwrap_or(0.5);
            add(
                format!(
                    "With {}, play the {}.",
                    colour(we_have_white),
                    line.name.unwrap_or("line that is listed first")
                ),
                format!(
                    "Others scored {} with it in {} games, and {} in all.",
                    percent(line.record.score().unwrap_or(0.0)),
                    line.record.games(),
                    percent(usual)
                ),
            );
        }
        for (slips, we_have_white) in self.slips.iter().zip([true, false]) {
            let Some(slip) = slips.first() else { continue };
            add(
                format!(
                    "With {}, steer for {}.",
                    colour(we_have_white),
                    line_text(&slip.moves)
                ),
                format!(
                    "They play this weak move {} of {} times. It scores {}, and the best one {}.",
                    slip.times,
                    slip.of,
                    percent(slip.scores),
                    percent(slip.best)
                ),
            );
        }
        for split in self.spots.trades.iter().take(2) {
            let score = |record: scouting::Record| percent(record.score().unwrap_or(0.0));
            add(
                split.trade.plan(split.they_suffer()).to_owned(),
                format!(
                    "{}: they score {} in {} games, and {} otherwise.",
                    split.trade.label(),
                    score(split.with),
                    split.with.games(),
                    score(split.without)
                ),
            );
        }
        let lost = self.spots.lost;
        if let Some(motif) = self.spots.motifs.first()
            && motif.examples.len() >= OFTEN
        {
            add(
                motif.what.plan().to_owned(),
                format!(
                    "{} cost them material in {} of {lost} lost games.",
                    motif.what.label(),
                    motif.examples.len()
                ),
            );
        }
        if let Some(mate) = self.spots.mates.first()
            && mate.examples.len() >= OFTEN
        {
            add(
                mate.what.plan().to_owned(),
                format!(
                    "{}: {} of {lost} lost games ended that way.",
                    mate.what.label(),
                    mate.examples.len()
                ),
            );
        }
        if self.loses_on_time() {
            let on_time = self.report.lost_on_time;
            add(
                "Keep the game going and make them think.".to_owned(),
                format!("They lost {on_time} of {lost} games on time."),
            );
        }
        steps.truncate(MOST);
        steps
    }
}

/// What somebody should practise, after their own games.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lesson {
    pub todo: String,
    pub why: String,
    pub next: Option<Exercise>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Exercise {
    Puzzles(Theme),
    /// Moves in UCI notation, and whether White is to look at them.
    Line(Vec<String>, bool),
}

impl Study {
    /// What to work on, when the games are one's own.
    pub fn lessons(&self) -> Vec<Lesson> {
        const MOST: usize = 6;
        const OFTEN: usize = 3;
        /// An opening with this many games that costs this much is worth the work.
        const GAMES: u32 = 6;
        const COST: f64 = 0.08;
        let mut lessons = Vec::new();
        let mut add = |todo: String, why: String, next: Option<Exercise>| {
            lessons.push(Lesson { todo, why, next });
        };
        let usual = |white: bool| {
            let record = if white {
                self.report.white
            } else {
                self.report.black
            };
            record.score().unwrap_or(0.5)
        };
        let loss = |one: &OpeningRecord| {
            let score = one.record.score().unwrap_or(0.5);
            (usual(one.white) - score) * f64::from(one.record.games())
        };
        let costly = self.report.openings.iter().filter(|one| {
            let games = one.record.games();
            games >= GAMES && loss(one) >= COST * f64::from(games)
        });
        if let Some(opening) = costly.max_by(|a, b| loss(a).total_cmp(&loss(b))) {
            add(
                format!("Learn the {} better.", opening.name),
                format!(
                    "You score {} with it as {} in {} games, and {} in all.",
                    percent(opening.record.score().unwrap_or(0.0)),
                    colour(opening.white),
                    opening.record.games(),
                    percent(usual(opening.white))
                ),
                Some(Exercise::Line(opening.moves.clone(), opening.white)),
            );
        }
        // The first list is about games in which the other side has White.
        for (slips, white) in self.slips.iter().zip([false, true]) {
            let Some(slip) = slips.first() else { continue };
            add(
                format!("Find something better than {}.", line_text(&slip.moves)),
                format!(
                    "You play it {} of {} times. It scores {}, and the best move {}.",
                    slip.times,
                    slip.of,
                    percent(slip.scores),
                    percent(slip.best)
                ),
                Some(Exercise::Line(slip.moves.clone(), white)),
            );
        }
        let lost = self.spots.lost;
        if let Some(motif) = self.spots.motifs.first()
            && motif.examples.len() >= OFTEN
        {
            add(
                motif.what.lesson().to_owned(),
                format!(
                    "{} cost you material in {} of {lost} lost games.",
                    motif.what.label(),
                    motif.examples.len()
                ),
                motif.what.theme().map(Exercise::Puzzles),
            );
        }
        if let Some(mate) = self.spots.mates.first()
            && mate.examples.len() >= OFTEN
        {
            add(
                mate.what.lesson().to_owned(),
                format!(
                    "{}: {} of {lost} lost games ended that way.",
                    mate.what.label(),
                    mate.examples.len()
                ),
                mate.what.theme().map(Exercise::Puzzles),
            );
        }
        if let Some(split) = self.spots.trades.iter().find(|split| split.they_suffer()) {
            let score = |record: scouting::Record| percent(record.score().unwrap_or(0.0));
            add(
                split.trade.lesson().to_owned(),
                format!(
                    "{}: you score {} in {} games, and {} otherwise.",
                    split.trade.label(),
                    score(split.with),
                    split.with.games(),
                    score(split.without)
                ),
                split.trade.theme().map(Exercise::Puzzles),
            );
        }
        if self.loses_on_time() {
            add(
                "Move faster early on, or choose a slower game.".to_owned(),
                format!(
                    "You lost {} of {lost} games on time.",
                    self.report.lost_on_time
                ),
                None,
            );
        }
        lessons.truncate(MOST);
        lessons
    }

    fn loses_on_time(&self) -> bool {
        let on_time = self.report.lost_on_time;
        on_time >= 3 && on_time * 10 >= self.report.all.losses * 3
    }
}

/// The move that lost a game, found by an engine.
#[derive(Clone, Debug, PartialEq)]
pub struct Moment {
    /// The place of the game in the list, and the ply of the mistake in it.
    pub game: usize,
    pub ply: usize,
    /// The mistake, as in "18... Nd5".
    pub mistake: String,
    /// The position after it, and the moves that win against it.
    pub fen: String,
    pub answer: Vec<String>,
    pub answer_text: String,
    pub motif: Option<Motif>,
    /// What should have been played, and how it goes on.
    pub better: String,
    pub better_line: Vec<String>,
    /// The puzzle to do better than the one who lost.
    pub own_puzzle: Puzzle,
    /// How much of the winning chance it gave away, from 0 to 1.
    pub cost: f64,
}

impl Moment {
    /// The puzzle to win against the mistake.
    pub fn puzzle(&self) -> Puzzle {
        let name = self.fen.replace([' ', '/'], "-");
        Puzzle {
            id: format!("opponent-{name}"),
            fen: self.fen.clone(),
            solution: self.answer.iter().take(1).cloned().collect(),
            themes: vec!["from games of an opponent".to_owned()],
            rating: 1_500,
        }
    }
}

/// Games with fewer moves of both sides teach nothing.
const SHORTEST: usize = 4;

/// How an engine is started.
pub type Engine<'a> = dyn Fn() -> Result<EngineSession, String> + Sync + 'a;

/// Engines that look at different games side by side.
pub struct Crew<'a> {
    pub name: &'a str,
    pub engine: &'a Engine<'a>,
    size: usize,
}

impl<'a> Crew<'a> {
    /// Half of the processor is left to everything else.
    pub fn new(name: &'a str, engine: &'a Engine<'a>) -> Self {
        /// Each engine needs memory of its own.
        const MOST: usize = 16;
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        Self {
            name,
            engine,
            size: (threads / 2).clamp(1, MOST),
        }
    }
}

/// An engine for a crew: one thread, and memory for short looks.
pub fn start_one_of_many(path: &Path) -> Result<EngineSession, String> {
    const HASH_MB: usize = 16;
    engine_check::start(path, HASH_MB, 1, &review::options())
}

/// The newest lost games, each with its place in the list.
pub fn newest_lost(games: &[PlayerGame], most: usize) -> Vec<(usize, &PlayerGame)> {
    let games = games.iter().enumerate();
    let lost = |game: &PlayerGame| game.outcome == Outcome::Lost && game.moves.plies() >= SHORTEST;
    games.filter(|(_, game)| lost(game)).take(most).collect()
}

/// The games that were not lost, each with its place in the list.
pub fn not_lost(games: &[PlayerGame]) -> impl Iterator<Item = (usize, &PlayerGame)> {
    let games = games.iter().enumerate();
    games.filter(|(_, game)| game.outcome != Outcome::Lost && game.moves.plies() >= SHORTEST)
}

/// Lets a crew look at games and names the move that lost each of the lost ones. `on_game` hears of every
/// game when it is done, which is in no order: its place in `games`, and what was found. Games that
/// were reviewed before are not looked at again.
pub fn moments(
    games: &[(usize, &PlayerGame)],
    crew: &Crew,
    stop: &AtomicBool,
    mut on_game: impl FnMut(usize, Option<Moment>),
) -> Result<(), String> {
    let next = AtomicUsize::new(0);
    let work = |told: mpsc::Sender<_>| -> Result<(), String> {
        let mut session = None;
        loop {
            let place = next.fetch_add(1, Ordering::Relaxed);
            let Some(&(index, game)) = games.get(place) else {
                return Ok(());
            };
            let review = look_at(game, crew, &mut session, stop)?;
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let lost = game.outcome == Outcome::Lost;
            let found = lost.then(|| moment(index, game, &review)).flatten();
            let _ = told.send((place, found));
        }
    };
    std::thread::scope(|scope| {
        let (told, news) = mpsc::channel();
        let workers = (0..crew.size.min(games.len()))
            .map(|_| {
                let (work, told, here) = (&work, told.clone(), storage::Here::of_this_thread());
                scope.spawn(move || {
                    here.use_it();
                    work(told)
                })
            })
            .collect::<Vec<_>>();
        drop(told);
        for (place, moment) in news {
            on_game(place, moment);
        }
        let ended = |worker: std::thread::ScopedJoinHandle<'_, _>| {
            let broken = |_| Err("the search broke off".to_owned());
            worker.join().unwrap_or_else(broken)
        };
        workers.into_iter().try_for_each(ended)
    })
}

/// The review of a game, completed by the engine of `session` where something is missing. That
/// engine is started when it is needed for the first time.
fn look_at(
    game: &PlayerGame,
    crew: &Crew,
    session: &mut Option<EngineSession>,
    stop: &AtomicBool,
) -> Result<GameReview, String> {
    let moves = game.moves.to_vec();
    let mut review = GameReview::load(START_FEN, &moves).unwrap_or_default();
    if review.done(moves.len()) >= moves.len() {
        return Ok(review);
    }
    if review.engine != crew.name {
        review = GameReview {
            engine: crew.name.to_owned(),
            evaluations: Vec::new(),
        };
    }
    let engine = match session {
        Some(engine) => {
            engine.new_game()?;
            engine
        }
        None => session.insert((crew.engine)()?),
    };
    let known = review.evaluations.len();
    let found = &mut review.evaluations;
    let ended = review::evaluate_game(
        engine,
        START_FEN,
        &moves,
        known,
        Pace::Quick.per_position(),
        stop,
        |evaluation| found.push(evaluation),
    );
    if !review.evaluations.is_empty() {
        review.save(START_FEN, &moves)?;
    }
    ended?;
    Ok(review)
}

/// The mistake that cost the most in a position that was not lost yet.
fn moment(index: usize, game: &PlayerGame, review: &GameReview) -> Option<Moment> {
    const COSTLY: f64 = 0.2;
    let moves = game.moves.to_vec();
    let verdicts = review::judge(START_FEN, &moves, &review.evaluations);
    let own = |score: i32| win_probability(if game.white { score } else { -score });
    let (ply, verdict, cost) = verdicts
        .iter()
        .enumerate()
        .filter(|(_, verdict)| verdict.by_white == game.white)
        .map(|(ply, verdict)| (ply, verdict, own(verdict.before) - own(verdict.after)))
        .max_by(|a, b| a.2.total_cmp(&b.2))
        .filter(|(.., cost)| *cost >= COSTLY)?;
    let answer = review.evaluations.get(ply + 1)?.line.clone();
    if answer.is_empty() {
        return None;
    }
    let better_line = review.evaluations.get(ply)?.line.clone();
    let fen = super::logic::board_at_ply(START_FEN, &moves, ply + 1)
        .ok()?
        .to_fen();
    let dots = if game.white { "." } else { "..." };
    Some(Moment {
        game: index,
        ply,
        mistake: format!("{}{dots} {}", ply / 2 + 1, verdict.san),
        motif: weak_spots::motif_of(&fen, &answer, game.white),
        answer_text: super::logic::san_annotated_moves(&fen, &answer, &[])
            .into_iter()
            .take(5)
            .collect::<Vec<_>>()
            .join(" "),
        fen,
        answer,
        better: verdict.better.clone(),
        better_line,
        own_puzzle: verdict.puzzle(),
        cost,
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::app_core::review::Evaluation;
    use std::net::TcpListener;
    use std::time::Duration;

    pub fn ada() -> Account {
        Account::new(Site::Lichess, "Ada").expect("a name")
    }

    /// A game that Ada lost with Black, or won.
    pub fn game(number: usize, lost: bool) -> String {
        let (moves, result) = if lost {
            ("1. e4 e5 2. Bc4 Nc6 3. Qh5 Nf6 4. Qxf7#", "1-0")
        } else {
            ("1. e4 c5 2. Nf3 d6 3. d4 cxd4 4. Nxd4 Nf6", "0-1")
        };
        format!(
            "[Event \"Rated blitz game\"]\n[Site \"https://lichess.org/game{number}\"]\n\
             [Date \"2026.12.01\"]\n[White \"Bo\"]\n[Black \"ada\"]\n[Result \"{result}\"]\n\
             [BlackElo \"1500\"]\n[TimeControl \"180+2\"]\n\n{moves} {result}\n"
        )
    }

    /// Puts the games of Ada where a fetch would have put them.
    pub fn keep(games: &[String]) -> Account {
        keep_for(&ada(), games);
        ada()
    }

    pub fn keep_for(account: &Account, games: &[String]) {
        std::fs::create_dir_all(folder()).expect("the folder");
        std::fs::write(part_of(account), games.join("\n\n")).expect("the games");
        let games = merge(account).expect("merged").games;
        let mut players = list();
        players.retain(|player| !player.account.is(account));
        players.push(Player {
            account: account.clone(),
            games,
            complete: Some((Amount::Hundred, 7)),
            watched: false,
            reach: Reach::Unknown,
        });
        save_list(&players).expect("the list");
    }

    /// Answers every request with the next of `pages`, and gives the addresses that were asked.
    pub fn serve(pages: Vec<String>) -> (Hosts, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = format!("http://{}", listener.local_addr().expect("an address"));
        let asked = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for page in pages {
                let (mut stream, _) = listener.accept().expect("a request");
                let mut lines = BufReader::new(stream.try_clone().expect("the stream")).lines();
                asked.push(lines.next().expect("a line").expect("text"));
                lines.find(|line| line.as_ref().is_ok_and(String::is_empty));
                let length = page.len();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n{page}"
                )
                .expect("answered");
            }
            asked
        });
        let hosts = Hosts {
            lichess: address.clone(),
            chess_com: address,
            pause: Duration::ZERO,
        };
        (hosts, asked)
    }

    #[test]
    fn a_profile_address_is_a_name_too() {
        let account = Account::new(Site::Lichess, " https://lichess.org/@/Ada_L/ ");
        assert_eq!(account.expect("a name").name, "Ada_L");
        assert!(Account::new(Site::ChessCom, "a b").is_err());
        assert!(Account::new(Site::ChessCom, "").is_err());
    }

    #[test]
    fn a_second_fetch_only_asks_for_what_is_new() {
        let first = [game(2, true), game(1, false)].join("\n\n");
        let second = [game(3, true), game(2, true)].join("\n\n");
        let (hosts, asked) = serve(vec![first, second]);
        let stop = AtomicBool::new(false);
        let fetch = |amount| fetch(&hosts, &ada(), amount, &stop, |_| {}).expect("games");
        let done = fetch(Amount::Hundred);
        assert_eq!((done.games, done.new, done.stopped), (2, 2, false));
        let done = fetch(Amount::Hundred);
        assert_eq!((done.games, done.new), (3, 1), "game 2 is counted once");
        let asked = asked.join().expect("the server");
        assert!(asked[0].contains("max=100&since=0&"), "{}", asked[0]);
        assert!(!asked[1].contains("max=") && !asked[1].contains("since=0&"));
        let games = read(&ada());
        let ids = games
            .iter()
            .map(|game| game.id.as_str())
            .collect::<Vec<_>>();
        let wanted = [3, 2, 1].map(|number| format!("https://lichess.org/game{number}"));
        assert_eq!(ids, wanted);
        assert_eq!(list()[0].games, 3);
        forget(&ada()).expect("forgotten");
        assert!(list().is_empty() && read(&ada()).is_empty());
    }

    /// The second since which the site was asked.
    fn since(asked: &str) -> u64 {
        let rest = asked.split_once("since=").expect("a time").1;
        rest.split('&')
            .next()
            .expect("a number")
            .parse::<u64>()
            .expect("a number")
            / 1000
    }

    fn fetched_at(at: u64) {
        change_list(|players| players[0].complete = Some((Amount::Hundred, at))).expect("the list");
    }

    #[test]
    fn games_that_were_still_played_are_asked_for_again() {
        const DAY: u64 = 86_400;
        let stop = AtomicBool::new(false);
        let daily = game(2, true)
            .replace("blitz", "correspondence")
            .replace("180+2", "-");
        for (games, days) in [(vec![game(1, true)], 2), (vec![game(1, true), daily], 30)] {
            keep(&games);
            fetched_at(1_000 * DAY);
            let (hosts, asked) = serve(vec![String::new()]);
            fetch(&hosts, &ada(), Amount::Hundred, &stop, |_| {}).expect("no games");
            let asked = asked.join().expect("the server");
            assert_eq!(since(&asked[0]), (1_000 - days) * DAY);
        }
    }

    #[test]
    fn a_clock_that_was_ahead_does_not_hide_new_games() {
        keep(&[game(1, true)]);
        fetched_at(u64::MAX / 2);
        let (hosts, asked) = serve(vec![game(2, true)]);
        let stop = AtomicBool::new(false);
        let done = fetch(&hosts, &ada(), Amount::Hundred, &stop, |_| {}).expect("games");
        assert_eq!((done.games, done.new), (2, 1));
        assert_eq!(since(&asked.join().expect("the server")[0]), 0);
        assert!(list()[0].complete.expect("a time").1 < u64::MAX / 2);
    }

    #[test]
    fn known_games_are_not_written_again() {
        let file = keep(&[game(2, true), game(1, true)]).file();
        // A line that a second writing would take out.
        let text = format!(
            "{}\n\n\n\n",
            std::fs::read_to_string(&file).expect("the games")
        );
        std::fs::write(&file, &text).expect("the file");
        let (hosts, _) = serve(vec![game(2, true)]);
        let stop = AtomicBool::new(false);
        let done = fetch(&hosts, &ada(), Amount::Hundred, &stop, |_| {}).expect("games");
        assert_eq!((done.games, done.new, done.arrived), (2, 0, 1));
        assert_eq!(std::fs::read_to_string(&file).expect("the games"), text);
        assert!(!part_of(&ada()).exists());
    }

    #[test]
    fn a_list_that_cannot_be_read_is_put_aside() {
        keep(&[game(1, true)]);
        std::fs::write(list_file(), "[{\"account\":").expect("a torn list");
        assert!(list().is_empty());
        watch(&ada(), true).expect("changed");
        let aside = list_file().with_file_name("players.json.broken");
        assert_eq!(
            std::fs::read_to_string(aside).expect("the old list"),
            "[{\"account\":"
        );
    }

    #[test]
    fn what_arrived_before_a_stop_is_kept() {
        let (hosts, asked) = serve(vec![
            [game(1, true), game(2, true), game(3, true)].join("\n"),
        ]);
        let stop = AtomicBool::new(false);
        let done = fetch(&hosts, &ada(), Amount::All, &stop, |_| {
            stop.store(true, Ordering::Relaxed);
        });
        let done = done.expect("the games so far");
        assert!(
            done.stopped && done.games >= 1 && done.games < 3,
            "{done:?}"
        );
        assert_eq!(list()[0].complete, None, "the next one asks for all again");
        assert!(!asked.join().expect("the server")[0].contains("max="));
    }

    const HOUR: u64 = 3_600;

    /// A game that began so many hours after the start of 1970.
    fn game_at(hour: u64) -> String {
        let (day, hour_of_day) = (hour / 24 + 1, hour % 24);
        game(hour as usize, true).replace(
            "[Date",
            &format!("[UTCDate \"1970.01.{day:02}\"]\n[UTCTime \"{hour_of_day:02}:00:00\"]\n[Date"),
        )
    }

    fn games_at(hours: &[u64]) -> String {
        let games = hours.iter().map(|&hour| game_at(hour));
        games.collect::<Vec<_>>().join("\n\n")
    }

    fn hours_here() -> Vec<u64> {
        let text = std::fs::read_to_string(ada().file()).expect("the games");
        let began = split(&text).into_iter().filter_map(games::began);
        began.map(|at| at / HOUR).collect()
    }

    fn until(asked: &str) -> Option<u64> {
        let rest = asked.split_once("until=")?.1;
        rest.split('&').next()?.parse::<u64>().ok()
    }

    /// Lichess sends 10,000 games at once, and earlier versions took them for all.
    #[test]
    fn games_older_than_an_earlier_version_fetched_are_asked_for() {
        keep(&[game_at(200), game_at(199)]);
        change_list(|players| players[0].complete = Some((Amount::All, 210 * HOUR)))
            .expect("the list");
        let pages = vec![games_at(&[220]), games_at(&[199, 3, 2]), String::new()];
        let (hosts, asked) = serve(pages);
        let stop = AtomicBool::new(false);
        let done = fetch(&hosts, &ada(), Amount::All, &stop, |_| {}).expect("games");
        assert_eq!((done.games, done.new), (5, 3));
        assert_eq!(hours_here(), [220, 200, 199, 3, 2], "the newest first");
        assert_eq!(list()[0].reach, Reach::First);
        // From now on only the new ones.
        fetch(&hosts, &ada(), Amount::All, &stop, |_| {}).expect("no games");
        let asked = asked.join().expect("the server");
        assert_eq!(since(&asked[0]), 210 * HOUR - 2 * 86_400);
        assert_eq!(until(&asked[1]), Some((199 * HOUR + 1) * 1000));
        assert_eq!((since(&asked[1]), until(&asked[2])), (0, None));
        assert!(since(&asked[2]) > 0);
    }

    #[test]
    fn a_fetch_of_all_games_goes_on_where_it_was_stopped() {
        let pages = vec![
            games_at(&[200, 199, 198]),
            games_at(&[201]),
            games_at(&[197, 196]),
        ];
        let (hosts, asked) = serve(pages);
        let stop = AtomicBool::new(false);
        let done = fetch(&hosts, &ada(), Amount::All, &stop, |_| {
            stop.store(true, Ordering::Relaxed);
        });
        let here = done.expect("the games so far").games as u64;
        let reached = Reach::Between {
            from: (201 - here) * HOUR,
            to: 200 * HOUR,
        };
        assert_eq!((list()[0].reach, list()[0].complete), (reached, None));
        stop.store(false, Ordering::Relaxed);
        fetch(&hosts, &ada(), Amount::All, &stop, |_| {}).expect("the rest");
        assert_eq!(hours_here().first(), Some(&201));
        assert_eq!(hours_here().last(), Some(&196));
        assert_eq!(list()[0].reach, Reach::First);
        let asked = asked.join().expect("the server");
        assert_eq!(until(&asked[2]), Some(((201 - here) * HOUR + 1) * 1000));
    }

    #[test]
    fn a_gap_is_not_taken_for_games_that_are_here() {
        let here = Reach::Between { from: 10, to: 20 };
        let between = |from, to| Reach::Between { from, to };
        assert_eq!(here.with(Some((30, 40))), here);
        assert_eq!(here.with(Some((15, 40))), between(10, 40));
        assert_eq!(here.with(Some((2, 10))), between(2, 20));
        assert_eq!(here.with(None), here);
        assert_eq!(Reach::Unknown.with(Some((3, 4))), between(3, 4));
        assert_eq!(Reach::First.with(Some((3, 4))), Reach::First);
    }

    #[test]
    fn a_fetch_that_was_cut_off_is_not_lost() {
        keep(&[game(1, true)]);
        let torn = format!("{}\n{}", game(2, true), &game(3, true)[..60]);
        std::fs::write(part_of(&ada()), torn).expect("half a fetch");
        mend_part(&ada()).expect("mended");
        let merged = merge(&ada()).expect("merged");
        assert_eq!((merged.games, merged.new, merged.arrived), (2, 1, 1));
        assert_eq!(read(&ada()).len(), 2);
    }

    #[test]
    fn the_plan_names_what_keeps_going_wrong() {
        let games = (0..12)
            .map(|number| game(number, number < 8))
            .collect::<Vec<_>>();
        let games = read(&keep(&games));
        let all = study(&games, None);
        assert_eq!((all.games.len(), all.report.all.losses), (12, 8));
        let plan = all.plan();
        let says = |text: &str| plan.iter().any(|step| step.todo.contains(text));
        assert!(says("With White, play the"), "{plan:?}");
        assert!(says("f2 or f7"), "{plan:?}");
        assert!(study(&games, Some(Speed::Bullet)).games.is_empty());
        assert!(study(&[], None).plan().is_empty());
    }

    #[test]
    fn own_games_say_what_to_practise() {
        let games = (0..12)
            .map(|number| game(number, number < 8))
            .collect::<Vec<_>>();
        let lessons = study(&read(&keep(&games)), None).lessons();
        let mate = lessons
            .iter()
            .find(|lesson| lesson.todo.contains("f2 and f7"))
            .expect("the mate that keeps coming");
        let theme = Theme::named("attack on f2 or f7").map(Exercise::Puzzles);
        assert_eq!(mate.next, theme);
        assert!(mate.why.starts_with("Early mate"), "{}", mate.why);
        assert!(study(&[], None).lessons().is_empty());
    }

    #[test]
    fn lines_are_written_as_people_write_them() {
        let moves = ["e2e4", "c7c5", "g1f3"].map(str::to_owned);
        assert_eq!(line_text(&moves), "1. e4 c5 2. Nf3");
    }

    /// Saves the review of the game that Ada lost, so that no engine is needed for it.
    pub fn review_lost_game() {
        let games = read(&keep(&[game(1, true)]));
        reviewed()
            .save(START_FEN, &games[0].moves.to_vec())
            .expect("saved");
    }

    /// What an engine says about the game that Ada lost.
    pub fn reviewed() -> GameReview {
        let seen = |score: i32, line: &[&str]| Evaluation {
            score,
            line: line.iter().map(|uci| (*uci).to_owned()).collect(),
            second: None,
            waiting: None,
        };
        let mut evaluations = vec![seen(20, &["e2e4"]); 6];
        evaluations[5] = seen(-10, &["g7g6"]);
        evaluations.push(seen(9_990, &["h5f7"]));
        evaluations.push(seen(10_000, &[]));
        GameReview {
            engine: "Test".to_owned(),
            evaluations,
        }
    }

    #[test]
    fn the_losing_move_becomes_a_puzzle() {
        let games = read(&keep(&[game(1, true)]));
        let review = reviewed();
        let found = moment(0, &games[0], &review).expect("the mistake");
        assert_eq!((found.ply, found.mistake.as_str()), (5, "3... Nf6"));
        assert_eq!(found.answer_text, "Qxf7#");
        assert_eq!(found.puzzle().solution, ["h5f7"]);
        assert_eq!(
            (found.better.as_str(), &*found.own_puzzle.solution[0]),
            ("g6", "g7g6")
        );
        // A complete review needs no engine.
        review
            .save(START_FEN, &games[0].moves.to_vec())
            .expect("saved");
        let mut all = Vec::new();
        let none = || Err("no engine".to_owned());
        let stop = AtomicBool::new(false);
        let (lost, crew) = (newest_lost(&games, 5), Crew::new("Test", &none));
        moments(&lost, &crew, &stop, |place, one| all.push((place, one)))
            .expect("no engine needed");
        assert_eq!(all, [(0, Some(found))]);
    }
}
