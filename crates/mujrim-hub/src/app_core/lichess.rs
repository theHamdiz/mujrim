//! Lichess: the accounts of this computer, what a game is asked for with, how it went in words,
//! and bots that play with an engine. The window and the tools share it.

use std::fmt::{Display, Formatter};
use std::sync::Arc;
use std::time::Duration;

use mujrim_lichess::{
    Acceptance, Account, Answer, Api, Bot, BotSettings, Brake, Challenge, Challenging, Client,
    Error, Game, GameInfo, Keyring, Pace, Player, Profile, Report, Ruleset, Scope, Site, Speed,
    Status, Terms, Thinker, Thinkers, UciEngine,
};
use mujrim_study::scouting;
use types::{Color, Variant};

use super::engine::{EngineConfig, PlayerConfig};
use super::game_kind::GameKind;
use super::uci_process::ExternalEngineProtocol;
use super::{engine_check, likeness, logic, storage};

/// How long the browser page of a sign-in may stay open.
pub const SIGN_IN_TIME: Duration = Duration::from_secs(10 * 60);

/// Names the address of another Lichess, for those who run one of their own.
const ANOTHER_SITE: &str = "MUJRIM_LICHESS";

/// Lichess, or the one that is named in its place. Tests talk to nobody, or to a small one of
/// their own.
pub fn site() -> Site {
    if cfg!(test) {
        return site_at(Some("http://127.0.0.1:9"));
    }
    site_at(std::env::var(ANOTHER_SITE).ok().as_deref())
}

/// Keys are sent only where nobody can read them on the way.
fn site_at(address: Option<&str>) -> Site {
    let mut site = Site::default();
    let safe = |address: &&str| {
        address.starts_with("https://") || address.starts_with("http://127.0.0.1:")
    };
    if let Some(address) = address.filter(safe) {
        address.trim_end_matches('/').clone_into(&mut site.root);
    }
    site
}

/// The accounts that are signed in on this computer.
pub fn keyring() -> Keyring {
    Keyring::new(&storage::data_dir())
}

/// What an account is for. Lichess has one door for people and one for bots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Person,
    Bot,
}

impl Role {
    pub const fn scopes(self) -> [Scope; 3] {
        match self {
            Self::Person => Scope::PERSON,
            Self::Bot => Scope::BOT,
        }
    }

    /// Whether an account was signed in for this.
    pub fn has(self, account: &Account) -> bool {
        account.allows(&self.scopes()) && (self == Self::Bot || !account.is_bot)
    }
}

/// A client for an account, or why there is none.
pub fn client(site: &Site, account: &Account) -> Result<Client, Error> {
    if account.has_ended() {
        return Err(Error::SignedOut);
    }
    Client::new(site.clone(), Some(account.token.clone()))
}

/// Takes an account from this computer and gives its token back.
pub fn sign_out(site: &Site, name: &str) -> Result<(), Error> {
    let Some(account) = keyring().remove(name)? else {
        return Ok(());
    };
    mujrim_lichess::forget(&client(site, &account)?)
}

/// Makes the account one of a bot for good, and keeps it as such.
pub fn become_bot(site: &Site, account: &Account) -> Result<Account, Error> {
    client(site, account)?.become_bot()?;
    let bot = Account {
        is_bot: true,
        ..account.clone()
    };
    keyring().put(&bot)?;
    Ok(bot)
}

// --- Games of a person ---------------------------------------------------------------------

/// Whom a game is asked of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Against {
    /// Whoever wants the same. Lichess pairs them.
    #[default]
    Anyone,
    Somebody,
    Computer,
}

impl Against {
    pub const ALL: [Self; 3] = [Self::Anyone, Self::Somebody, Self::Computer];
}

impl Display for Against {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Anyone => "Anyone",
            Self::Somebody => "Somebody",
            Self::Computer => "Computer",
        })
    }
}

/// The side that is asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Side {
    #[default]
    Any,
    White,
    Black,
}

impl Side {
    pub const ALL: [Self; 3] = [Self::Any, Self::White, Self::Black];

    pub const fn color(self) -> Option<Color> {
        match self {
            Self::Any => None,
            Self::White => Some(Color::White),
            Self::Black => Some(Color::Black),
        }
    }
}

impl Display for Side {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Any => "Either",
            Self::White => "White",
            Self::Black => "Black",
        })
    }
}

/// The time of a game, as it is offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Timing(pub Pace);

const fn clock(minutes: u32, increment: u32) -> Timing {
    Timing(Pace::Clock {
        limit: 60 * minutes,
        increment,
    })
}

const fn days(days: u32) -> Timing {
    Timing(Pace::Days { days })
}

impl Timing {
    pub const ALL: [Self; 12] = [
        clock(3, 2),
        clock(5, 0),
        clock(5, 3),
        clock(10, 0),
        clock(10, 5),
        clock(15, 10),
        clock(30, 0),
        clock(30, 20),
        days(1),
        days(3),
        days(7),
        Self(Pace::Unlimited),
    ];

    /// Those that Lichess allows against such an opponent.
    pub fn offered(against: Against) -> Vec<Self> {
        let fits = |timing: &Self| {
            let terms = Terms::new(timing.0, false);
            match against {
                Against::Anyone => terms.check_seek().is_ok(),
                Against::Somebody | Against::Computer => terms.check_challenge(Api::Board).is_ok(),
            }
        };
        Self::ALL.into_iter().filter(fits).collect()
    }
}

impl Default for Timing {
    fn default() -> Self {
        clock(10, 0)
    }
}

impl Display for Timing {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Pace::Clock { limit, increment } if limit % 60 == 0 => {
                write!(f, "{}+{increment}", limit / 60)
            }
            Pace::Clock { limit, increment } => {
                write!(f, "{}+{increment}", f64::from(limit) / 60.0)
            }
            Pace::Days { days: 1 } => f.write_str("A day a move"),
            Pace::Days { days } => write!(f, "{days} days a move"),
            Pace::Unlimited => f.write_str("No clock"),
        }
    }
}

/// The game a person asks for.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Wish {
    pub against: Against,
    /// The level of the computer, from 1 to 8.
    pub level: i32,
    pub timing: Timing,
    pub rated: bool,
    /// The name of a [`GameKind`].
    pub kind: String,
    pub side: Side,
}

impl Default for Wish {
    fn default() -> Self {
        Self {
            against: Against::default(),
            level: 3,
            timing: Timing::default(),
            rated: false,
            kind: GameKind::default().to_string(),
            side: Side::default(),
        }
    }
}

impl Wish {
    pub fn game_kind(&self) -> GameKind {
        GameKind::named(&self.kind).unwrap_or_default()
    }

    /// Changes the opponent, and the time where Lichess does not allow it any more.
    pub fn ask(&mut self, against: Against) {
        self.against = against;
        if !Timing::offered(against).contains(&self.timing) {
            self.timing = Timing::default();
        }
    }

    /// What Lichess is asked for, or why it would refuse.
    pub fn terms(&self) -> Result<Terms, Error> {
        let terms = Terms {
            pace: self.timing.0,
            // The computer of Lichess plays no rated games.
            rated: self.rated
                && self.against != Against::Computer
                && self.timing.0 != Pace::Unlimited,
            ruleset: ruleset(self.game_kind()),
            color: self.side.color(),
            fen: None,
        };
        match self.against {
            Against::Anyone => terms.check_seek()?,
            Against::Somebody | Against::Computer => terms.check_challenge(Api::Board)?,
        }
        Ok(terms)
    }
}

pub const fn ruleset(kind: GameKind) -> Ruleset {
    match kind {
        GameKind::Chess960 => Ruleset::Chess960,
        GameKind::Rules(variant) => match variant {
            Variant::Standard => Ruleset::Standard,
            Variant::Crazyhouse => Ruleset::Crazyhouse,
            Variant::KingOfTheHill => Ruleset::KingOfTheHill,
            Variant::ThreeCheck => Ruleset::ThreeCheck,
            Variant::Antichess => Ruleset::Antichess,
            Variant::Atomic => Ruleset::Atomic,
            Variant::Horde => Ruleset::Horde,
            Variant::RacingKings => Ruleset::RacingKings,
        },
    }
}

fn kind_name(ruleset: Ruleset) -> &'static str {
    match ruleset {
        Ruleset::Chess960 => GameKind::Chess960.name(),
        Ruleset::FromPosition => "From a position",
        other => GameKind::Rules(other.variant()).name(),
    }
}

/// How the moves on the board become those that Lichess has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// They are the same.
    Nothing,
    /// The own move is on the board and on its way.
    Wait,
    /// One more was played.
    Play(String),
    /// A move was taken back, or several are missing.
    Anew,
}

impl Step {
    /// `sent` is the own move that Lichess has not confirmed yet.
    pub fn between(board: &[String], lichess: &[String], sent: Option<&str>) -> Self {
        if board == lichess {
            return Self::Nothing;
        }
        if let Some((last, before)) = board.split_last()
            && before == lichess
            && sent == Some(last)
        {
            return Self::Wait;
        }
        match lichess.split_last() {
            Some((last, before)) if before == board => Self::Play(last.clone()),
            _ => Self::Anew,
        }
    }
}

/// How a question to others ended.
#[derive(Debug)]
pub enum Sought {
    /// A game begins. Its id is known if it did not come from the search for anybody.
    Found(Option<String>),
    /// The answer may take days.
    Sent,
    /// Nobody plays, for this reason.
    Nobody(String),
}

/// How long is waited for an answer before looking whether the person still wants one.
const LOOK: Duration = Duration::from_millis(500);

/// Asks for a game and waits for the answer. A client that is stopped takes the question back.
pub fn seek(client: &Client, wish: &Wish, name: &str) -> Result<Sought, Error> {
    let terms = wish.terms()?;
    let has_clock = matches!(terms.pace, Pace::Clock { .. });
    let mut seeking = match wish.against {
        Against::Anyone if has_clock => client.seek(&terms, None)?,
        Against::Anyone => {
            client.seek_by_post(&terms, None)?;
            return Ok(Sought::Sent);
        }
        Against::Somebody if name.trim().is_empty() => {
            return Err(Error::Refused("Whom do you want to play?".to_owned()));
        }
        Against::Somebody if has_clock => {
            client.challenge_and_wait(Api::Board, name.trim(), &terms)?
        }
        Against::Somebody => {
            client.challenge(Api::Board, name.trim(), &terms)?;
            return Ok(Sought::Sent);
        }
        Against::Computer => {
            let level = u8::try_from(wish.level).unwrap_or(1);
            let game = client.challenge_computer(Api::Board, level, &terms)?;
            return Ok(Sought::Found(Some(game)));
        }
    };
    loop {
        let answer = seeking.next(LOOK)?;
        let game = || seeking.challenge().map(|challenge| challenge.id.clone());
        return Ok(match answer {
            Answer::Waiting => continue,
            Answer::Accepted => Sought::Found(game()),
            Answer::Over if wish.against == Against::Anyone => Sought::Found(None),
            Answer::Declined => {
                Sought::Nobody(format!("{} does not want to play now.", name.trim()))
            }
            Answer::Canceled | Answer::Over => {
                Sought::Nobody(format!("{} did not answer.", name.trim()))
            }
        });
    }
}

// --- In words ------------------------------------------------------------------------------

/// "GM Ada (2510)", or the computer with its level.
pub fn player_text(player: &Player) -> String {
    if let Some(level) = player.ai_level {
        return format!("Lichess computer, level {level}");
    }
    let mut text = player.title.clone().unwrap_or_default();
    if !text.is_empty() {
        text.push(' ');
    }
    text.push_str(if player.name.is_empty() {
        "Somebody"
    } else {
        &player.name
    });
    if let Some(rating) = player.rating {
        let unsure = if player.provisional { "?" } else { "" };
        text.push_str(&format!(" ({rating}{unsure})"));
    }
    text
}

const fn speed_name(speed: Speed) -> &'static str {
    match speed {
        Speed::UltraBullet => "UltraBullet",
        Speed::Bullet => "bullet",
        Speed::Blitz => "blitz",
        Speed::Rapid => "rapid",
        Speed::Classical => "classical",
        Speed::Correspondence => "correspondence",
    }
}

fn terms_text(
    ruleset: Option<Ruleset>,
    speed: Option<Speed>,
    pace: Option<Pace>,
    rated: bool,
) -> String {
    let mut parts = vec![if rated { "Rated" } else { "Casual" }.to_owned()];
    parts.extend(speed.map(|speed| speed_name(speed).to_owned()));
    parts.extend(pace.map(|pace| Timing(pace).to_string()));
    match ruleset {
        Some(Ruleset::Standard) => {}
        Some(other) => parts.push(kind_name(other).to_owned()),
        None => parts.push("rules that the app does not know".to_owned()),
    }
    parts.join(" · ")
}

/// "Rated · rapid · 10+0"
pub fn game_text(game: &Game) -> String {
    terms_text(Some(game.ruleset), game.speed, Some(game.pace), game.rated)
}

pub fn challenge_text(challenge: &Challenge) -> String {
    terms_text(
        challenge.ruleset,
        Some(challenge.pace.speed()),
        Some(challenge.pace),
        challenge.rated,
    )
}

pub fn listed_text(game: &GameInfo) -> String {
    let terms = terms_text(game.ruleset, game.speed, None, game.rated);
    let turn = if game.is_my_turn {
        "your move"
    } else {
        "their move"
    };
    format!("{terms} · {turn}")
}

/// "Blitz 1830 · Rapid 1900"
pub fn ratings_text(profile: &Profile) -> String {
    let speeds = [
        (Speed::Bullet, "Bullet"),
        (Speed::Blitz, "Blitz"),
        (Speed::Rapid, "Rapid"),
        (Speed::Classical, "Classical"),
        (Speed::Correspondence, "Correspondence"),
    ];
    let known = speeds.into_iter().filter_map(|(speed, name)| {
        let played = profile
            .perfs
            .get(speed.name())
            .is_some_and(|it| it.games > 0);
        let rating = profile.rating(Ruleset::Standard, speed)?;
        played.then(|| format!("{name} {rating}"))
    });
    let text = known.collect::<Vec<_>>().join(" · ");
    if text.is_empty() {
        "No rated games yet".to_owned()
    } else {
        text
    }
}

/// How a game stands in a PGN file.
pub const fn result(game: &Game) -> &'static str {
    match (game.winner, game.status) {
        (Some(Color::White), _) => "1-0",
        (Some(Color::Black), _) => "0-1",
        (None, Status::Draw | Status::Stalemate | Status::InsufficientMaterial) => "1/2-1/2",
        // Without a winner these are draws: the other side could not have given mate.
        (None, Status::OutOfTime | Status::Timeout | Status::VariantEnd) => "1/2-1/2",
        _ => "*",
    }
}

/// How a game ended, for the side of this account if it has one.
pub fn ending_text(game: &Game) -> String {
    let how = match game.status {
        Status::Mate => "by checkmate",
        Status::Resign => "by resignation",
        Status::OutOfTime => "on time",
        Status::Timeout => "because the other side left",
        Status::Cheat => "because the other side had help",
        Status::NoStart => "because the other side never moved",
        Status::VariantEnd => "by the rules of the variant",
        Status::Stalemate => "by stalemate",
        Status::InsufficientMaterial => "because nobody can give mate",
        _ => "",
    };
    let joined = |text: &str| {
        let space = if how.is_empty() { "" } else { " " };
        format!("{text}{space}{how}.")
    };
    match (game.winner, game.me) {
        (Some(winner), Some(me)) if winner == me => joined("You won"),
        (Some(_), Some(_)) => joined("You lost"),
        (Some(winner), None) => joined(if winner == Color::White {
            "White won"
        } else {
            "Black won"
        }),
        (None, _) if result(game) == "1/2-1/2" => joined("A draw"),
        (None, _) if game.status == Status::Aborted => {
            "The game was called off. It does not count.".to_owned()
        }
        _ => "The game ended without a result.".to_owned(),
    }
}

// --- Bots ----------------------------------------------------------------------------------

/// How a bot account plays, as its owner has set it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BotPlan {
    /// The id of the account.
    pub account: String,
    /// The engine as [`PlayerConfig::encode`] writes it. Empty until one is chosen.
    pub engine: String,
    pub threads: i32,
    pub hash_mb: i32,
    pub people: bool,
    pub bots: bool,
    pub rated: bool,
    pub casual: bool,
    /// Plays every variant that its engine knows, besides chess.
    pub variants: bool,
    /// Takes games in which a move may take days.
    pub slow: bool,
    /// How many games go on at a time.
    pub at_once: i32,
    /// Challenges other bots when it has nothing to do.
    pub seeks: bool,
}

impl Default for BotPlan {
    fn default() -> Self {
        Self {
            account: String::new(),
            engine: String::new(),
            threads: 1,
            hash_mb: 128,
            people: true,
            bots: true,
            rated: true,
            casual: true,
            variants: false,
            slow: false,
            at_once: 1,
            seeks: false,
        }
    }
}

pub const MOST_BOT_GAMES: i32 = 8;

impl BotPlan {
    pub fn of(account: &str) -> Self {
        Self {
            account: account.to_owned(),
            ..Self::default()
        }
    }

    /// The engine, if one is chosen that is still here.
    pub fn player(&self) -> Option<PlayerConfig> {
        match PlayerConfig::decode(&self.engine) {
            player @ PlayerConfig::External { .. } => Some(player),
            _ => None,
        }
    }

    fn settings(&self, rulesets: Vec<Ruleset>) -> BotSettings {
        let acceptance = Acceptance {
            people: self.people,
            bots: self.bots,
            rated: self.rated,
            casual: self.casual,
            correspondence: self.slow,
            at_once: self.at_once.clamp(1, MOST_BOT_GAMES) as usize,
            rulesets,
            ..Acceptance::default()
        };
        let challenging = self.seeks.then(|| Challenging {
            rated: self.rated,
            ..Challenging::default()
        });
        BotSettings {
            acceptance,
            challenging,
        }
    }

    fn engine(&self) -> Result<UciEngine, String> {
        let player = self.player().ok_or("Choose an engine for the bot.")?;
        let config = EngineConfig {
            threads: self.threads,
            hash_mb: self.hash_mb,
            ..EngineConfig::default()
        };
        // Which side it plays changes nothing here.
        let setup = config.setup_for(&player, Color::White)?;
        if setup.protocol != ExternalEngineProtocol::Uci {
            return Err("Bots play with UCI engines only.".to_owned());
        }
        let (path, args) = logic::resolve_tournament_engine_launch(setup.path.as_ref())?;
        let mut engine = UciEngine::new(path);
        engine.args = args;
        engine.options = setup.options(false);
        Ok(engine)
    }
}

/// The rules an engine says it knows.
fn known_rulesets(engine: &std::path::Path) -> Result<Vec<Ruleset>, String> {
    let options = engine_check::options(engine)?;
    let option = |name: &str| options.iter().find(|it| it.name.eq_ignore_ascii_case(name));
    let mut known = vec![Ruleset::Standard];
    if option("UCI_Chess960").is_some() {
        known.push(Ruleset::Chess960);
    }
    if let Some(variants) = option("UCI_Variant") {
        let named = variants.choices.iter().filter_map(|name| name.parse().ok());
        let others = named.filter(|variant| *variant != Variant::Standard);
        known.extend(others.map(|variant| ruleset(GameKind::Rules(variant))));
    }
    Ok(known)
}

/// What a running bot tells its owner.
#[derive(Clone)]
pub enum BotNews {
    /// It runs, and can be stopped with this.
    Running(Brake),
    /// The newest state of a game.
    Game(Arc<Game>),
    /// Something to read.
    Said(String),
    /// It is over, with a reason if it was not asked to stop.
    Over(Option<String>),
}

/// Runs a bot until it is stopped, and tells what happens. The last news is [`BotNews::Over`].
pub fn run_bot(site: &Site, account: &Account, plan: &BotPlan, mut tell: impl FnMut(BotNews)) {
    let over = match begin_bot(site, account, plan) {
        Ok(bot) => {
            tell(BotNews::Running(bot.brake()));
            while let Ok(report) = bot.reports().recv() {
                if matches!(report, Report::Stopped) {
                    break;
                }
                hear(report, &mut tell);
            }
            bot.wait();
            None
        }
        Err(reason) => Some(reason),
    };
    tell(BotNews::Over(over));
}

/// The speed of a game for a bot that plays like a person. Others do not know this option.
fn told_speed(pace: Pace) -> Option<(String, String)> {
    let Pace::Clock { limit, increment } = pace else {
        return None;
    };
    likeness::speed_option(scouting::Speed::of_clock(limit.into(), increment.into()))
}

fn begin_bot(site: &Site, account: &Account, plan: &BotPlan) -> Result<Bot, String> {
    let engine = plan.engine()?;
    // Nobody should wait on Lichess for an engine that does not work.
    drop(engine.start()?);
    let rulesets = if plan.variants {
        known_rulesets(&engine.path)?
    } else {
        vec![Ruleset::Standard]
    };
    let thinkers: Thinkers = Box::new(move |game| {
        let mut engine = engine.clone();
        engine.options.custom.extend(told_speed(game.pace));
        let thinker = engine.start()?;
        Ok(Box::new(thinker) as Box<dyn Thinker>)
    });
    let client = client(site, account).map_err(|error| error.to_string())?;
    Bot::start(&client, plan.settings(rulesets), thinkers).map_err(|error| error.to_string())
}

fn hear(report: Report, tell: &mut impl FnMut(BotNews)) {
    let name = |player: &Option<Player>| {
        player
            .as_ref()
            .map_or_else(|| "somebody".to_owned(), player_text)
    };
    let against = |game: &Game| {
        game.opponent()
            .map_or_else(|| "somebody".to_owned(), player_text)
    };
    let said = match report {
        Report::Ready(profile) => {
            format!("{} is online. {}", profile.username, ratings_text(&profile))
        }
        Report::Accepted(challenge) => format!(
            "Accepted {}: {}",
            name(&challenge.challenger),
            challenge_text(&challenge)
        ),
        Report::Declined(challenge, reason) => format!(
            "Declined {}: {} ({})",
            name(&challenge.challenger),
            challenge_text(&challenge),
            reason.name()
        ),
        Report::Asked(challenge) => format!("Asked {} for a game", name(&challenge.dest_user)),
        Report::Playing(game) => {
            let text = format!("Playing {}: {}", against(&game), game_text(&game));
            tell(BotNews::Game(Arc::from(game)));
            text
        }
        Report::Changed(game) => {
            tell(BotNews::Game(Arc::from(game)));
            return;
        }
        Report::Finished(game) => {
            let text = format!("Against {}: {}", against(&game), bot_ending(&game));
            tell(BotNews::Game(Arc::from(game)));
            text
        }
        Report::Chat { line, .. } => format!("{}: {}", line.username, line.text),
        Report::Lost(error) => error.to_string(),
        Report::Trouble { text, .. } => text,
        Report::Stopped => return,
    };
    tell(BotNews::Said(said));
}

/// How a game of a bot ended. Nobody here won it.
fn bot_ending(game: &Game) -> String {
    let words = ending_text(game);
    match words.strip_prefix("You ") {
        Some(rest) => format!("the bot {rest}"),
        None => words,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn account(id: &str, role: Role) -> Account {
        Account {
            id: id.to_lowercase(),
            name: id.to_owned(),
            is_bot: role == Role::Bot,
            scopes: role.scopes().to_vec(),
            ends: None,
            token: mujrim_lichess::Token::new("lio_secret"),
        }
    }

    #[test]
    fn only_what_lichess_allows_is_offered() {
        let names = |against| {
            let offered = Timing::offered(against).into_iter();
            offered.map(|it| it.to_string()).collect::<Vec<_>>()
        };
        let anyone = names(Against::Anyone);
        assert!(anyone.contains(&"10+0".to_owned()) && !anyone.contains(&"3+2".to_owned()));
        assert!(!anyone.contains(&"No clock".to_owned()));
        assert!(names(Against::Somebody).contains(&"3+2".to_owned()));
        for against in Against::ALL {
            for timing in Timing::offered(against) {
                for kind in GameKind::ALL {
                    let wish = Wish {
                        against,
                        timing,
                        rated: true,
                        kind: kind.to_string(),
                        ..Wish::default()
                    };
                    let terms = wish.terms().expect("terms");
                    assert_eq!(terms.ruleset, ruleset(kind));
                    assert!(!terms.rated || against != Against::Computer);
                }
            }
        }
    }

    #[test]
    fn keys_go_to_no_place_that_others_can_read() {
        let usual = Site::default().root;
        assert_eq!(site_at(None).root, usual);
        assert_eq!(site_at(Some("http://example.org")).root, usual);
        assert_eq!(
            site_at(Some("https://chess.example/")).root,
            "https://chess.example"
        );
        assert_eq!(
            site_at(Some("http://127.0.0.1:9663")).root,
            "http://127.0.0.1:9663"
        );
    }

    #[test]
    fn the_board_follows_the_game() {
        let moves =
            |text: &str| -> Vec<String> { text.split_whitespace().map(str::to_owned).collect() };
        let step =
            |board: &str, lichess: &str, sent| Step::between(&moves(board), &moves(lichess), sent);
        assert_eq!(step("e2e4", "e2e4", None), Step::Nothing);
        assert_eq!(step("e2e4", "e2e4", Some("e2e4")), Step::Nothing);
        assert_eq!(step("e2e4", "", Some("e2e4")), Step::Wait);
        assert_eq!(step("e2e4", "", None), Step::Anew);
        assert_eq!(step("e2e4", "e2e4 e7e5", None), Step::Play("e7e5".into()));
        assert_eq!(step("e2e4 e7e5", "", None), Step::Anew);
        assert_eq!(step("", "e2e4 e7e5", None), Step::Anew);
    }

    #[test]
    fn a_question_ends_with_a_game_or_a_reason() {
        use mujrim_lichess::server::{Reply, Server};
        let server = Server::start(|asked| match asked.path.as_str() {
            "/api/challenge/ai" => Reply::ok(r#"{"id":"abcdefgh"}"#),
            "/api/challenge/Bob" => Reply::told("{\"done\":\"declined\"}\n", false),
            "/api/board/seek" => Reply::told("\n", false),
            other => panic!("{other}"),
        });
        let ask = |against, name: &str| {
            let wish = Wish {
                against,
                ..Wish::default()
            };
            seek(&server.client(), &wish, name)
        };
        let game = ask(Against::Computer, "").expect("a game");
        assert!(matches!(game, Sought::Found(Some(id)) if id == "abcdefgh"));
        let nobody = ask(Against::Somebody, " Bob ").expect("an answer");
        assert!(matches!(nobody, Sought::Nobody(why) if why.starts_with("Bob does not")));
        assert!(ask(Against::Somebody, " ").is_err());
        let found = ask(Against::Anyone, "").expect("an answer");
        assert!(matches!(found, Sought::Found(None)));
    }

    #[test]
    fn another_opponent_keeps_the_time_if_it_can() {
        let mut wish = Wish::default();
        wish.ask(Against::Somebody);
        wish.timing = clock(3, 2);
        wish.ask(Against::Computer);
        assert_eq!(wish.timing, clock(3, 2));
        wish.ask(Against::Anyone);
        assert_eq!(wish.timing, Timing::default());
        assert!(wish.terms().is_ok());
    }

    #[test]
    fn what_is_chosen_comes_back_from_its_text() {
        let wish = Wish {
            against: Against::Somebody,
            timing: days(3),
            kind: GameKind::Chess960.to_string(),
            side: Side::Black,
            ..Wish::default()
        };
        let text = toml::to_string(&wish).expect("text");
        assert_eq!(toml::from_str::<Wish>(&text).expect("a wish"), wish);
        let plan = BotPlan {
            variants: true,
            at_once: 3,
            ..BotPlan::of("ada")
        };
        let text = toml::to_string(&plan).expect("text");
        assert_eq!(toml::from_str::<BotPlan>(&text).expect("a plan"), plan);
    }

    #[test]
    fn a_bot_takes_what_its_owner_wants() {
        let plan = BotPlan {
            people: false,
            slow: true,
            at_once: 99,
            seeks: true,
            rated: false,
            ..BotPlan::of("ada")
        };
        let settings = plan.settings(vec![Ruleset::Standard, Ruleset::Atomic]);
        let takes = &settings.acceptance;
        assert!(!takes.people && takes.bots && takes.correspondence && !takes.rated);
        assert_eq!(takes.at_once, MOST_BOT_GAMES as usize);
        assert_eq!(takes.rulesets.len(), 2);
        assert!(!settings.challenging.expect("it asks").rated);
        assert!(plan.engine().is_err(), "no engine is chosen");
    }

    #[test]
    fn players_are_named_as_on_lichess() {
        let mut player = Player {
            name: "Ada".to_owned(),
            title: Some("GM".to_owned()),
            rating: Some(2510),
            ..Player::default()
        };
        assert_eq!(player_text(&player), "GM Ada (2510)");
        player.provisional = true;
        player.title = None;
        assert_eq!(player_text(&player), "Ada (2510?)");
        player.ai_level = Some(4);
        assert_eq!(player_text(&player), "Lichess computer, level 4");
    }

    #[cfg(unix)]
    #[test]
    fn a_bot_plays_the_variants_of_its_engine() {
        let engine = storage::test_support::engine(
            "variants",
            r#"while read -r line; do case "$line" in
uci) echo "option name UCI_Chess960 type check default false"
echo "option name UCI_Variant type combo default chess var chess var atomic var 3check"
echo uciok;;
isready) echo readyok;;
quit) exit;;
esac; done"#,
        );
        let known = known_rulesets(&engine).expect("its options");
        let expected = [
            Ruleset::Standard,
            Ruleset::Chess960,
            Ruleset::Atomic,
            Ruleset::ThreeCheck,
        ];
        assert_eq!(known, expected);
    }
}
