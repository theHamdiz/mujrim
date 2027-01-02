//! Runs a bot account: takes challenges, plays every game on a thread of its own, and looks for
//! other bots when it has nothing to do.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rand::RngExt;
use serde::{Deserialize, Serialize};
use types::Color;

use crate::{
    Acceptance, Api, Challenge, ChatLine, Client, Clock, Error, Event, Events, Game, Heard, Load,
    News, Pace, Profile, Reason, Ruleset, Seat, Terms,
};

/// How long a game waits for news while nobody thinks, and while somebody does.
const AT_REST: Duration = Duration::from_millis(100);
const AT_WORK: Duration = Duration::from_millis(10);
/// A challenge that was accepted becomes a game within this time, or never.
const UNTIL_IT_STARTS: Duration = Duration::from_secs(30);
/// How often something may fail in a game before it is given up.
const PATIENCE: u32 = 3;
/// How long resigning is tried without a connection.
const LAST_TRIES: Duration = Duration::from_secs(30);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// What whoever finds a move has to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// The position at the start, with the name of a variant in front.
    pub start: String,
    pub moves: Vec<String>,
    /// Who moves.
    pub side: Color,
    /// As the clocks stand now. There is none in correspondence games.
    pub clock: Option<Clock>,
    /// The opponent offers a draw.
    pub draw_offered: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Move {
        uci: String,
        offer_draw: bool,
    },
    /// Takes the draw that was offered.
    Draw,
    Resign,
}

impl Choice {
    pub fn plain(uci: impl Into<String>) -> Self {
        Self::Move {
            uci: uci.into(),
            offer_draw: false,
        }
    }
}

/// Finds the moves of one game.
pub trait Thinker: Send {
    /// Finds a move. It returns soon after `stop` is set, and then its answer does not matter.
    fn think(&mut self, turn: &Turn, stop: &AtomicBool) -> Result<Choice, String>;

    /// The opponent thinks. This may begin to think ahead but must return at once.
    fn ponder(&mut self, _turn: &Turn) {}
}

/// Makes a [`Thinker`] for each game.
pub type Thinkers = Box<dyn Fn(&Game) -> Result<Box<dyn Thinker>, String> + Send + Sync>;

/// How a bot looks for games with other bots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Challenging {
    /// Seconds without a game before it asks.
    pub after: u64,
    /// Seconds from one challenge to the next. A minute is the least.
    pub between: u64,
    /// One of these is chosen each time.
    pub paces: Vec<Pace>,
    pub rulesets: Vec<Ruleset>,
    pub rated: bool,
    /// How far the rating of the other may be from the own one.
    pub rating_within: Option<u32>,
}

impl Default for Challenging {
    fn default() -> Self {
        Self {
            after: 300,
            between: 120,
            paces: vec![Pace::Clock {
                limit: 180,
                increment: 2,
            }],
            rulesets: vec![Ruleset::Standard],
            rated: false,
            rating_within: Some(300),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BotSettings {
    pub acceptance: Acceptance,
    /// Nothing for a bot that only waits.
    pub challenging: Option<Challenging>,
}

/// What a bot tells while it runs.
#[derive(Debug)]
pub enum Report {
    /// It is there and waits for challenges.
    Ready(Profile),
    Accepted(Box<Challenge>),
    Declined(Box<Challenge>, Reason),
    /// It has challenged this bot.
    Asked(Box<Challenge>),
    /// A game begins or goes on after a break.
    Playing(Box<Game>),
    /// The same game with its newest state.
    Changed(Box<Game>),
    Finished(Box<Game>),
    Chat {
        game: String,
        line: ChatLine,
    },
    /// The connection is lost. It comes back by itself.
    Lost(Error),
    /// Something went wrong, in a game or outside of one.
    Trouble {
        game: Option<String>,
        text: String,
    },
    /// The last report.
    Stopped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Stopping {
    /// Takes no new games and plays the others to their end.
    AfterGames = 1,
    Resign = 2,
    /// Goes at once. The games go on without it, until it is started again.
    Now = 3,
}

/// Stops a bot from another thread than the one that listens to it.
#[derive(Clone)]
pub struct Brake(Arc<Stage>);

impl Brake {
    /// Asks the bot to stop. A later call can only be more urgent.
    pub fn stop(&self, stopping: Stopping) {
        self.0.raise(stopping);
    }
}

/// A bot that runs. Dropping it stops it at once.
pub struct Bot {
    reports: Receiver<Report>,
    stage: Arc<Stage>,
    main: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Stage {
    stage: AtomicU8,
    /// For everything that waits.
    now: Arc<AtomicBool>,
}

impl Stage {
    fn has(&self, stopping: Stopping) -> bool {
        self.stage.load(Ordering::Relaxed) >= stopping as u8
    }

    fn raise(&self, stopping: Stopping) {
        self.stage.fetch_max(stopping as u8, Ordering::Relaxed);
        if stopping == Stopping::Now {
            self.now.store(true, Ordering::Relaxed);
        }
    }
}

impl Bot {
    /// Starts the bot of an account. It asks Lichess first whether the account is one of a bot.
    pub fn start(
        client: &Client,
        settings: BotSettings,
        thinkers: Thinkers,
    ) -> Result<Self, Error> {
        let profile = client.account()?;
        if !profile.is_bot() {
            return Err(Error::Refused(format!(
                "{} is the account of a person. Lichess lets programs play only with accounts \
                 that were made bots.",
                profile.username
            )));
        }
        let stage = Arc::new(Stage::default());
        let (reports, receiver) = channel();
        let runner = Runner {
            shared: Arc::new(Shared {
                client: client.with_stop(Arc::clone(&stage.now)),
                me: profile.id.clone(),
                thinkers,
                stage: Arc::clone(&stage),
                bot_games: Mutex::default(),
            }),
            settings,
            profile,
            reports,
            tables: HashMap::new(),
            expected: HashMap::new(),
            asked: HashSet::new(),
            idle_since: Instant::now(),
            last_asked: None,
        };
        let main = std::thread::Builder::new()
            .name("lichess-bot".to_owned())
            .spawn(move || runner.run())
            .map_err(|error| Error::File(format!("The bot could not start: {error}")))?;
        Ok(Self {
            reports: receiver,
            stage,
            main: Some(main),
        })
    }

    /// What happens. It ends with [`Report::Stopped`].
    pub const fn reports(&self) -> &Receiver<Report> {
        &self.reports
    }

    pub fn brake(&self) -> Brake {
        Brake(Arc::clone(&self.stage))
    }

    /// Asks it to stop. A later call can only be more urgent.
    pub fn stop(&self, stopping: Stopping) {
        self.stage.raise(stopping);
    }

    pub fn is_over(&self) -> bool {
        self.main.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Waits for its end. Without [`Bot::stop`] before, that is when the account is signed out.
    pub fn wait(mut self) {
        self.join();
    }

    fn join(&mut self) {
        if let Some(main) = self.main.take() {
            let _ = main.join();
        }
    }
}

impl Drop for Bot {
    fn drop(&mut self) {
        if self.main.is_some() {
            self.stop(Stopping::Now);
            self.join();
        }
    }
}

/// What the games need.
struct Shared {
    client: Client,
    me: String,
    thinkers: Thinkers,
    stage: Arc<Stage>,
    /// When games with other bots began.
    bot_games: Mutex<VecDeque<(Instant, String)>>,
}

impl Shared {
    fn bot_games_today(&self) -> u32 {
        let mut games = self
            .bot_games
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while games
            .front()
            .is_some_and(|(began, _)| began.elapsed() > DAY)
        {
            games.pop_front();
        }
        u32::try_from(games.len()).unwrap_or(u32::MAX)
    }

    fn count(&self, game: &Game) {
        if !game.opponent().is_some_and(crate::Player::is_bot) {
            return;
        }
        let mut games = self
            .bot_games
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // A game that is taken up again is the same one.
        if games.iter().all(|(_, id)| *id != game.id) {
            games.push_back((Instant::now(), game.id.clone()));
        }
    }
}

struct Runner {
    shared: Arc<Shared>,
    settings: BotSettings,
    profile: Profile,
    reports: Sender<Report>,
    tables: HashMap<String, JoinHandle<()>>,
    /// Games that were agreed on and have not begun.
    expected: HashMap<String, Instant>,
    /// Bots that were challenged and did not play. They are left alone.
    asked: HashSet<String>,
    idle_since: Instant,
    last_asked: Option<Instant>,
}

impl Runner {
    fn tell(&self, report: Report) {
        // Nobody may listen any more. The games go on all the same.
        let _ = self.reports.send(report);
    }

    fn trouble(&self, text: impl ToString) {
        self.tell(Report::Trouble {
            game: None,
            text: text.to_string(),
        });
    }

    fn run(mut self) {
        self.tell(Report::Ready(self.profile.clone()));
        let mut events = Events::of_account(&self.shared.client);
        loop {
            self.tables.retain(|_, table| !table.is_finished());
            let over = self.shared.stage.has(Stopping::AfterGames) && self.tables.is_empty();
            if over || self.shared.stage.has(Stopping::Now) {
                break;
            }
            match events.next(AT_REST) {
                Ok(Heard::Told(event)) => self.meet(event),
                Ok(Heard::Lost(error)) => self.tell(Report::Lost(error)),
                Ok(Heard::Nothing | Heard::Closed) => {}
                Err(Error::Stopped) => break,
                Err(error) => {
                    self.trouble(error);
                    self.shared.stage.raise(Stopping::Now);
                    break;
                }
            }
            self.expected
                .retain(|_, since| since.elapsed() < UNTIL_IT_STARTS);
            self.look_for_a_game();
        }
        for (_, table) in self.tables.drain() {
            let _ = table.join();
        }
        self.tell(Report::Stopped);
    }

    fn meet(&mut self, event: Event) {
        match event {
            Event::GameStart { game } => self.play(&game.id),
            Event::Challenge { challenge } => self.answer(challenge),
            Event::ChallengeCanceled { challenge } | Event::ChallengeDeclined { challenge } => {
                self.expected.remove(&challenge.id);
            }
            Event::GameFinish { .. } | Event::Unknown => {}
        }
    }

    fn play(&mut self, id: &str) {
        self.expected.remove(id);
        // It is announced again each time the stream is opened.
        if self
            .tables
            .get(id)
            .is_some_and(|table| !table.is_finished())
        {
            return;
        }
        let (shared, reports, game) = (
            Arc::clone(&self.shared),
            self.reports.clone(),
            id.to_owned(),
        );
        let table = std::thread::Builder::new()
            .name("lichess-game".to_owned())
            .spawn(move || {
                let result = Table::sit(&shared, &reports, &game).and_then(Table::play);
                if let Err(error) = result
                    && error != Error::Stopped
                {
                    let _ = reports.send(Report::Trouble {
                        game: Some(game),
                        text: error.to_string(),
                    });
                }
            });
        match table {
            Ok(table) => {
                self.tables.insert(id.to_owned(), table);
            }
            Err(error) => self.trouble(format!("A game could not be played: {error}")),
        }
    }

    fn load(&self) -> Load {
        Load {
            games: self.tables.len() + self.expected.len(),
            bot_games_today: self.shared.bot_games_today(),
        }
    }

    fn answer(&mut self, challenge: Box<Challenge>) {
        let from = challenge.challenger.as_ref();
        if from.is_some_and(|player| player.is(&self.shared.me)) || challenge.status != "created" {
            return;
        }
        let verdict = if self.shared.stage.has(Stopping::AfterGames) {
            Err(Reason::Later)
        } else {
            self.settings.acceptance.judge(&challenge, self.load())
        };
        let client = &self.shared.client;
        let answered = match verdict {
            Ok(()) => client.accept(&challenge.id),
            Err(reason) => client.decline(&challenge.id, reason),
        };
        match (answered, verdict) {
            (Ok(()), Ok(())) => {
                self.expected.insert(challenge.id.clone(), Instant::now());
                self.tell(Report::Accepted(challenge));
            }
            (Ok(()), Err(reason)) => self.tell(Report::Declined(challenge, reason)),
            // It was taken back meanwhile.
            (Err(Error::Missing | Error::Stopped), _) => {}
            (Err(error), _) => self.trouble(error),
        }
    }

    fn look_for_a_game(&mut self) {
        let Some(wish) = &self.settings.challenging else {
            return;
        };
        let load = self.load();
        if load.games > 0 || self.shared.stage.has(Stopping::AfterGames) {
            self.idle_since = Instant::now();
            return;
        }
        let least = self.shared.client.site().pause;
        let between = Duration::from_secs(wish.between).max(least);
        if self.idle_since.elapsed() < Duration::from_secs(wish.after)
            || self.last_asked.is_some_and(|at| at.elapsed() < between)
            || !self.settings.acceptance.has_room_for_bots(load)
        {
            return;
        }
        self.last_asked = Some(Instant::now());
        match self.ask_somebody(wish) {
            Ok(Some(challenge)) => {
                if let Some(other) = &challenge.dest_user {
                    self.asked.extend(other.id.clone());
                }
                self.expected.insert(challenge.id.clone(), Instant::now());
                self.tell(Report::Asked(Box::new(challenge)));
            }
            // Everybody was asked. The next round begins anew.
            Ok(None) => self.asked.clear(),
            Err(Error::Stopped) => {}
            Err(error) => self.trouble(error),
        }
    }

    fn ask_somebody(&self, wish: &Challenging) -> Result<Option<Challenge>, Error> {
        let mut random = rand::rng();
        let (Some(&pace), Some(&ruleset)) = (
            pick(&wish.paces, &mut random),
            pick(&wish.rulesets, &mut random),
        ) else {
            return Ok(None);
        };
        let terms = Terms {
            ruleset,
            ..Terms::new(pace, wish.rated)
        };
        terms.check_challenge(Api::Bot)?;
        let rating = |profile: &Profile| profile.rating(ruleset, pace.speed());
        let own = rating(&self.profile);
        let fits = |other: &Profile| match (wish.rating_within, own, rating(other)) {
            (Some(within), Some(own), Some(theirs)) => own.abs_diff(theirs) <= within,
            _ => true,
        };
        let mut bots = self.shared.client.online_bots(200)?;
        bots.retain(|bot| bot.id != self.shared.me && !self.asked.contains(&bot.id) && fits(bot));
        match pick(&bots, &mut random) {
            Some(bot) => {
                let client = &self.shared.client;
                client.challenge(Api::Bot, &bot.username, &terms).map(Some)
            }
            None => Ok(None),
        }
    }
}

fn pick<'a, T>(items: &'a [T], random: &mut impl RngExt) -> Option<&'a T> {
    (!items.is_empty()).then(|| &items[random.random_range(0..items.len())])
}

/// A [`Thinker`] on a thread of its own, so that its game can go on listening.
struct Brain {
    jobs: Option<Sender<Job>>,
    answers: Receiver<Result<Choice, String>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

enum Job {
    Think(Turn, Arc<AtomicBool>),
    Ponder(Turn),
}

impl Brain {
    fn new(mut thinker: Box<dyn Thinker>) -> Result<Self, String> {
        let (jobs, todo) = channel();
        let (done, answers) = channel();
        let thread = std::thread::Builder::new()
            .name("lichess-thinker".to_owned())
            .spawn(move || {
                for job in todo {
                    match job {
                        Job::Think(turn, stop) => {
                            let choice = thinker.think(&turn, &stop);
                            // An answer to a question that is gone would be taken for another one.
                            if !stop.load(Ordering::Relaxed) && done.send(choice).is_err() {
                                return;
                            }
                        }
                        Job::Ponder(turn) => thinker.ponder(&turn),
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            jobs: Some(jobs),
            answers,
            stop: Arc::default(),
            thread: Some(thread),
        })
    }

    fn give(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            // A thread that is gone shows when its answer is missing.
            let _ = jobs.send(job);
        }
    }

    fn think(&mut self, turn: Turn) {
        self.forget();
        self.stop = Arc::default();
        self.give(Job::Think(turn, Arc::clone(&self.stop)));
    }

    /// Gives up the question that is open.
    fn forget(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        while self.answers.try_recv().is_ok() {}
    }

    fn answer(&self) -> Option<Result<Choice, String>> {
        match self.answers.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("it has stopped".to_owned())),
        }
    }
}

impl Drop for Brain {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// One game of a bot.
struct Table<'a> {
    shared: &'a Shared,
    reports: &'a Sender<Report>,
    seat: Seat,
    brain: Option<Brain>,
    /// The moves of the position that is thought about, or was thought about ahead.
    thinking: Option<Vec<String>>,
    pondering: Option<Vec<String>>,
    /// What was chosen and has not reached Lichess yet.
    choice: Option<Choice>,
    try_at: Instant,
    /// How often something failed since the last move that arrived.
    failures: u32,
    claimed: Option<Instant>,
    resigning: Option<Instant>,
}

impl<'a> Table<'a> {
    fn sit(shared: &'a Shared, reports: &'a Sender<Report>, game: &str) -> Result<Self, Error> {
        Ok(Self {
            seat: Seat::take(&shared.client, Api::Bot, game, &shared.me)?,
            shared,
            reports,
            brain: None,
            thinking: None,
            pondering: None,
            choice: None,
            try_at: Instant::now(),
            failures: 0,
            claimed: None,
            resigning: None,
        })
    }

    fn tell(&self, report: impl FnOnce(Box<Game>) -> Report) {
        if let Some(game) = self.seat.game() {
            let _ = self.reports.send(report(Box::new(game.clone())));
        }
    }

    fn trouble(&self, text: impl ToString) {
        self.tell(|game| Report::Trouble {
            game: Some(game.id),
            text: text.to_string(),
        });
    }

    fn play(mut self) -> Result<(), Error> {
        let mut known = false;
        loop {
            let wait = if self.thinking.is_some() || self.choice.is_some() {
                AT_WORK
            } else {
                AT_REST
            };
            match self.seat.next(wait)? {
                News::Synced if !known => {
                    known = true;
                    if let Some(game) = self.seat.game() {
                        self.shared.count(game);
                    }
                    self.tell(Report::Playing);
                }
                News::Synced | News::Changed => self.tell(Report::Changed),
                News::Chat(line) => self.tell(|game| Report::Chat {
                    game: game.id,
                    line,
                }),
                News::Lost(error) => {
                    let _ = self.reports.send(Report::Lost(error));
                }
                News::Ended => {
                    self.brain = None;
                    self.tell(Report::Finished);
                    return Ok(());
                }
                News::Nothing => {}
            }
            if self.seat.game().is_none_or(Game::is_over) {
                continue;
            }
            if self.resigning.is_some() || self.shared.stage.has(Stopping::Resign) {
                self.give_up()?;
                continue;
            }
            self.claim();
            self.go_on()?;
        }
    }

    /// Leaves the game, and tries again while there is no connection.
    fn give_up(&mut self) -> Result<(), Error> {
        let since = *self.resigning.get_or_insert_with(Instant::now);
        self.brain = None;
        self.thinking = None;
        if Instant::now() < self.try_at {
            return Ok(());
        }
        // The stream tells when it has worked.
        self.try_at = Instant::now() + Duration::from_secs(2);
        match self.seat.leave() {
            Err(error) if since.elapsed() > LAST_TRIES || error == Error::Stopped => Err(error),
            _ if since.elapsed() > 2 * LAST_TRIES => Err(Error::Connection),
            _ => Ok(()),
        }
    }

    /// Takes the win once the opponent has been away for long enough.
    fn claim(&mut self) {
        let gone = self.seat.game().and_then(|game| game.gone);
        let Some(at) = gone.and_then(|gone| gone.claim_at) else {
            return;
        };
        if at <= Instant::now() && self.claimed != Some(at) {
            self.claimed = Some(at);
            if let Err(error) = self.seat.calls().claim_victory() {
                self.trouble(error);
            }
        }
    }

    fn go_on(&mut self) -> Result<(), Error> {
        let Some(game) = self.seat.game() else {
            return Ok(());
        };
        let turn = game.turn();
        let mine = game.is_my_turn();
        // The position has changed under a thought or a move that was on its way.
        if self.thinking.as_ref().is_some_and(|at| *at != turn.moves) {
            self.thinking = None;
            self.choice = None;
            if let Some(brain) = &mut self.brain {
                brain.forget();
            }
        }
        if !mine {
            if game.me.is_some()
                && !turn.moves.is_empty()
                && self.pondering.as_ref() != Some(&turn.moves)
            {
                self.pondering = Some(turn.moves.clone());
                if let Some(brain) = &self.brain {
                    brain.give(Job::Ponder(turn));
                }
            }
            return Ok(());
        }
        if self.choice.is_some() {
            return self.carry_out();
        }
        if self.thinking.is_none() {
            return self.begin(turn);
        }
        match self.brain.as_ref().and_then(Brain::answer) {
            Some(Ok(choice)) => {
                self.choice = Some(choice);
                self.try_at = Instant::now();
                self.carry_out()
            }
            Some(Err(text)) => {
                // Another one may do better.
                self.brain = None;
                self.fail(&format!("The engine failed: {text}"));
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn begin(&mut self, turn: Turn) -> Result<(), Error> {
        if self.brain.is_none() {
            let Some(game) = self.seat.game() else {
                return Ok(());
            };
            match (self.shared.thinkers)(game).and_then(Brain::new) {
                Ok(brain) => self.brain = Some(brain),
                Err(text) => {
                    self.fail(&format!("The engine did not start: {text}"));
                    return Ok(());
                }
            }
        }
        // Starting an engine took a part of the time.
        let clock = turn.clock.map(|clock| clock.at(Instant::now()));
        self.thinking = Some(turn.moves.clone());
        if let Some(brain) = &mut self.brain {
            brain.think(Turn { clock, ..turn });
        }
        Ok(())
    }

    /// Notes a failure. Too many of them end the game, which is better than to let the opponent
    /// wait.
    fn fail(&mut self, text: &str) {
        self.trouble(text);
        self.thinking = None;
        self.choice = None;
        self.failures += 1;
        if self.failures >= PATIENCE {
            self.resigning = Some(Instant::now());
        }
    }

    /// Sends what was chosen. It stays chosen until the stream shows the move.
    fn carry_out(&mut self) -> Result<(), Error> {
        let Some(choice) = self.choice.clone() else {
            return Ok(());
        };
        if Instant::now() < self.try_at {
            return Ok(());
        }
        let sent = match &choice {
            Choice::Move { uci, offer_draw } => self.seat.play(uci, *offer_draw),
            Choice::Draw => self.seat.calls().draw(true),
            Choice::Resign => {
                self.resigning = Some(Instant::now());
                return Ok(());
            }
        };
        let site = self.shared.client.site();
        match sent {
            Ok(()) => {
                self.failures = 0;
                // Long enough for the stream to show it, also after a lost connection.
                self.try_at = Instant::now() + 2 * site.silence;
            }
            Err(Error::Stopped) => return Err(Error::Stopped),
            Err(error) if error.passes() => self.try_at = Instant::now() + site.return_after,
            // If the move had arrived before, the stream says so and the next thought ends.
            Err(error) => self.fail(&error.to_string()),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Status;
    use crate::game::tests::{full, state};
    use crate::rules::tests::challenge;
    use crate::server::{Reply, Server};

    /// Plays the first legal move, and can be told to fail.
    struct First {
        fails: bool,
    }

    impl Thinker for First {
        fn think(&mut self, turn: &Turn, _: &AtomicBool) -> Result<Choice, String> {
            if self.fails {
                return Err("no idea".to_owned());
            }
            let mut board = types::Board::from_fen(&turn.start)?;
            for text in &turn.moves {
                let moves = board.generate_legal_moves();
                let mv = moves.iter().find(|mv| mv.to_uci() == *text);
                board.make_move(*mv.ok_or("a move is not legal")?);
            }
            assert_eq!(board.side_to_move, turn.side);
            let moves = board.generate_legal_moves();
            Ok(Choice::plain(moves.iter().next().unwrap().to_uci()))
        }
    }

    fn first(fails: bool) -> Thinkers {
        Box::new(move |_| Ok(Box::new(First { fails })))
    }

    /// Thinks until it is stopped.
    struct Slow(Sender<()>);

    impl Thinker for Slow {
        fn think(&mut self, _: &Turn, stop: &AtomicBool) -> Result<Choice, String> {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
            }
            let _ = self.0.send(());
            Err("stopped".to_owned())
        }
    }

    /// The side of Lichess: a game with Bob, who plays black and answers with his pawns.
    #[derive(Default)]
    struct Site {
        moves: Vec<String>,
        over: Option<&'static str>,
        events: Vec<Sender<Option<String>>>,
        games: Vec<Sender<Option<String>>>,
        /// A move fails like this, once.
        trouble: Option<u16>,
        /// The stream of the game breaks after this many moves, once.
        breaks_at: Option<usize>,
        /// Bob resigns after this many moves.
        ends_at: usize,
        account: &'static str,
        challenge: String,
        running: bool,
    }

    const PAWNS: [&str; 6] = ["a7a6", "b7b6", "c7c6", "d7d6", "e7e6", "f7f6"];
    const GAME: &str = r#"{"type":"gameStart","game":{"gameId":"abcdefgh","color":"white","fen":"x","variant":{"key":"standard"},"speed":"blitz","opponent":{"id":"bob","username":"Bob"}}}"#;

    impl Site {
        fn usual(challenge: String) -> Self {
            Self {
                account: r#"{"id":"ada","username":"Ada","title":"BOT","perfs":{"blitz":{"games":9,"rating":2000}}}"#,
                challenge,
                ends_at: 6,
                ..Self::default()
            }
        }

        fn state(&self) -> String {
            let status = self.over.unwrap_or("started");
            state(&self.moves.join(" "), status)
        }

        fn tell_game(&mut self) {
            let line = format!("{}\n", self.state());
            self.games
                .retain(|game| game.send(Some(line.clone())).is_ok());
            if self.over.is_some() {
                self.games.clear();
            }
        }

        fn tell_event(&self, line: &str) {
            for events in &self.events {
                let _ = events.send(Some(format!("{line}\n")));
            }
        }

        fn answer(&mut self, path: &str) -> Reply {
            let fine = || Reply::ok(r#"{"ok":true}"#);
            if let Some(mv) = path.strip_prefix("/api/bot/game/abcdefgh/move/") {
                if let Some(status) = self.trouble.take() {
                    return Reply::json(status, r#"{"error":"Not now"}"#);
                }
                if self.moves.len() % 2 == 1 || self.over.is_some() {
                    return Reply::json(400, r#"{"error":"Not your turn"}"#);
                }
                self.moves.push(mv.to_owned());
                self.moves.push(PAWNS[self.moves.len() / 2].to_owned());
                if self.moves.len() >= self.ends_at {
                    self.over = Some("resign");
                }
                if self.breaks_at == Some(self.moves.len()) {
                    self.breaks_at = None;
                    for game in self.games.drain(..) {
                        let _ = game.send(Some("{\"type\":\"gameSt".to_owned()));
                        let _ = game.send(None);
                    }
                } else {
                    self.tell_game();
                }
                return fine();
            }
            match path {
                "/api/account" => Reply::ok(self.account),
                "/api/stream/event" => {
                    let (reply, sender) = Reply::stream();
                    let first = if self.running { GAME } else { &self.challenge };
                    sender.send(Some(format!("{first}\n"))).unwrap();
                    self.events.push(sender);
                    reply
                }
                "/api/challenge/qwertyui/accept" => {
                    self.running = true;
                    self.tell_event(GAME);
                    fine()
                }
                "/api/bot/game/stream/abcdefgh" => {
                    let (reply, sender) = Reply::stream();
                    let line = full("standard", "startpos", "")
                        .replace(&state("", "started"), &self.state());
                    sender.send(Some(format!("{line}\n"))).unwrap();
                    self.games.push(sender);
                    reply
                }
                "/api/bot/game/abcdefgh/resign" | "/api/bot/game/abcdefgh/abort" => {
                    self.over = Some("aborted");
                    self.tell_game();
                    fine()
                }
                path if path.starts_with("/api/bot/online") => Reply::ok(
                    "{\"id\":\"ada\",\"username\":\"Ada\",\"title\":\"BOT\"}\n\
                     {\"id\":\"far\",\"username\":\"Far\",\"title\":\"BOT\",\"perfs\":{\"blitz\":{\"rating\":900}}}\n\
                     {\"id\":\"bob\",\"username\":\"Bob\",\"title\":\"BOT\",\"perfs\":{\"blitz\":{\"rating\":1900}}}\n",
                ),
                "/api/challenge/Bob" => {
                    Reply::ok(&challenge("zxcvbnma", "\"BOT\"", "standard", 180, false))
                }
                _ => fine(),
            }
        }
    }

    fn lichess(site: Site) -> Server {
        let site = Mutex::new(site);
        Server::start(move |asked| site.lock().unwrap().answer(&asked.path))
    }

    fn start(server: &Server, settings: BotSettings, thinkers: Thinkers) -> Bot {
        Bot::start(&server.client(), settings, thinkers).unwrap()
    }

    /// All reports until one of this kind.
    fn until(bot: &Bot, wanted: fn(&Report) -> bool) -> Vec<Report> {
        let mut reports = Vec::new();
        loop {
            let report = bot
                .reports()
                .recv_timeout(Duration::from_secs(20))
                .unwrap_or_else(|error| panic!("{error} after {reports:#?}"));
            reports.push(report);
            if reports.last().is_some_and(wanted) {
                return reports;
            }
        }
    }

    fn usual_challenge() -> String {
        let challenge = challenge("qwertyui", "null", "standard", 180, true);
        format!(r#"{{"type":"challenge","challenge":{challenge}}}"#)
    }

    fn moves_sent(server: &Server) -> usize {
        let posted = server.posted();
        posted.iter().filter(|path| path.contains("/move/")).count()
    }

    fn finished(reports: &[Report]) -> &Game {
        match reports.last() {
            Some(Report::Finished(game)) => game,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_whole_game_is_played() {
        let server = lichess(Site::usual(usual_challenge()));
        let bot = start(&server, BotSettings::default(), first(false));
        let reports = until(&bot, |report| matches!(report, Report::Finished(_)));
        assert!(matches!(reports[0], Report::Ready(_)));
        assert!(matches!(reports[1], Report::Accepted(_)));
        assert!(matches!(reports[2], Report::Playing(_)));
        let game = finished(&reports);
        assert_eq!((game.moves.len(), game.status), (6, Status::Resign));
        assert_eq!(moves_sent(&server), 3);
        bot.stop(Stopping::AfterGames);
        until(&bot, |report| matches!(report, Report::Stopped));
        bot.wait();
        assert_eq!(server.most_at_once(), 1);
    }

    #[test]
    fn a_game_goes_on_after_troubles_of_the_connection() {
        let server = lichess(Site {
            trouble: Some(502),
            breaks_at: Some(2),
            ..Site::usual(usual_challenge())
        });
        let bot = start(&server, BotSettings::default(), first(false));
        let reports = until(&bot, |report| matches!(report, Report::Finished(_)));
        assert!(
            reports
                .iter()
                .any(|report| matches!(report, Report::Lost(_)))
        );
        assert_eq!(finished(&reports).moves.len(), 6);
        // One of them failed and was sent again.
        assert_eq!(moves_sent(&server), 4);
    }

    #[test]
    fn a_game_that_goes_on_is_taken_up_at_the_start() {
        let server = lichess(Site {
            running: true,
            moves: vec!["a2a3".to_owned(), "a7a6".to_owned()],
            ..Site::usual(String::new())
        });
        let bot = start(&server, BotSettings::default(), first(false));
        let reports = until(&bot, |report| matches!(report, Report::Finished(_)));
        assert_eq!(finished(&reports).moves.len(), 6);
        assert!(!reports.iter().any(|r| matches!(r, Report::Accepted(_))));
    }

    #[test]
    fn a_challenge_outside_the_rules_is_declined() {
        let server = lichess(Site::usual(usual_challenge()));
        let settings = BotSettings {
            acceptance: Acceptance {
                people: false,
                ..Acceptance::default()
            },
            challenging: None,
        };
        let bot = start(&server, settings, first(false));
        let reports = until(&bot, |report| matches!(report, Report::Declined(..)));
        let Some(Report::Declined(_, reason)) = reports.last() else {
            panic!("not declined");
        };
        assert_eq!(*reason, Reason::OnlyBot);
        assert_eq!(
            server.posted(),
            ["/api/challenge/qwertyui/decline reason=onlyBot"]
        );
    }

    #[test]
    fn an_engine_that_fails_again_and_again_gives_the_game_up() {
        let server = lichess(Site::usual(usual_challenge()));
        let bot = start(&server, BotSettings::default(), first(true));
        let reports = until(&bot, |report| matches!(report, Report::Finished(_)));
        let troubles = reports
            .iter()
            .filter(|report| matches!(report, Report::Trouble { .. }))
            .count();
        assert_eq!(troubles, 3);
        assert_eq!(moves_sent(&server), 0);
        let posted = server.posted();
        assert_eq!(posted.last().unwrap(), "/api/bot/game/abcdefgh/abort");
    }

    #[test]
    fn stopping_resigns_or_leaves_as_asked() {
        for stopping in [Stopping::Resign, Stopping::Now] {
            let server = lichess(Site::usual(usual_challenge()));
            let (stopped, was_stopped) = channel();
            let stopped = Mutex::new(stopped);
            let slow: Thinkers = Box::new(move |_| {
                let stopped = stopped.lock().map_err(|error| error.to_string())?;
                Ok(Box::new(Slow(stopped.clone())))
            });
            let bot = start(&server, BotSettings::default(), slow);
            until(&bot, |report| matches!(report, Report::Playing(_)));
            std::thread::sleep(Duration::from_millis(100));
            bot.stop(stopping);
            let reports = until(&bot, |report| matches!(report, Report::Stopped));
            let ended = reports.iter().any(|r| matches!(r, Report::Finished(_)));
            assert_eq!(ended, stopping == Stopping::Resign);
            was_stopped.recv_timeout(Duration::from_secs(5)).unwrap();
            let left = server.posted().iter().any(|path| path.contains("abort"));
            assert_eq!(left, stopping == Stopping::Resign);
        }
    }

    #[test]
    fn a_bot_without_games_asks_another_one() {
        let server = lichess(Site::usual(String::new()));
        let settings = BotSettings {
            challenging: Some(Challenging {
                after: 0,
                between: 0,
                ..Challenging::default()
            }),
            ..BotSettings::default()
        };
        let bot = start(&server, settings, first(false));
        until(&bot, |report| matches!(report, Report::Asked(_)));
        // It waits for the answer and asks nobody else meanwhile.
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(
            server.posted(),
            [
                "/api/challenge/Bob rated=false&clock.limit=180&clock.increment=2&color=random\
              &variant=standard"
            ]
        );
    }

    #[test]
    fn the_account_of_a_person_is_refused() {
        let server = lichess(Site {
            account: r#"{"id":"eve","username":"Eve","perfs":{}}"#,
            ..Site::usual(String::new())
        });
        let error = Bot::start(&server.client(), BotSettings::default(), first(false))
            .err()
            .unwrap();
        assert!(error.to_string().contains("Eve is the account of a person"));
        assert_eq!(server.asked().len(), 1);
    }

    #[test]
    fn settings_are_plain_data() {
        let settings = BotSettings {
            challenging: Some(Challenging::default()),
            ..BotSettings::default()
        };
        let text = serde_json::to_string(&settings).unwrap();
        assert!(text.contains(r#"{"type":"clock","limit":180,"increment":2}"#));
        let again: BotSettings = serde_json::from_str(&text).unwrap();
        assert_eq!(again, settings);
    }
}
