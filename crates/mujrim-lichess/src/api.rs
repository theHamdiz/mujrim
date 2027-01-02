//! The calls of one account that are not about a single game.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use types::Color;

use crate::http::{Ask, part};
use crate::names::{self, color_name};
use crate::stream::{Line, Lines};
use crate::{Api, Client, Error, Reason, Ruleset, Speed, Status};

/// The title of accounts that are bots.
const BOT: &str = "BOT";

/// How an account does at one speed or variant.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Perf {
    pub games: u32,
    pub rating: u32,
    /// The rating is still uncertain.
    #[serde(rename = "prov")]
    pub provisional: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Profile {
    pub id: String,
    pub username: String,
    pub title: Option<String>,
    /// By the names of speeds and variants.
    #[serde(default)]
    pub perfs: BTreeMap<String, Perf>,
}

impl Profile {
    pub fn is_bot(&self) -> bool {
        self.title.as_deref() == Some(BOT)
    }

    pub fn rating(&self, ruleset: Ruleset, speed: Speed) -> Option<u32> {
        let name = match ruleset {
            Ruleset::Standard | Ruleset::FromPosition => speed.name(),
            other => other.name(),
        };
        self.perfs
            .get(name)
            .map(|perf| perf.rating)
            .filter(|&rating| rating > 0)
    }
}

/// Somebody in a game or a challenge. Lichess's own computer has a level and no name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Player {
    pub id: Option<String>,
    #[serde(alias = "username")]
    pub name: String,
    pub title: Option<String>,
    pub rating: Option<u32>,
    pub provisional: bool,
    #[serde(alias = "ai")]
    pub ai_level: Option<u8>,
}

impl Player {
    pub fn is_bot(&self) -> bool {
        self.title.as_deref() == Some(BOT)
    }

    pub fn is(&self, id: &str) -> bool {
        self.id
            .as_deref()
            .is_some_and(|own| own.eq_ignore_ascii_case(id))
    }
}

/// A game in a list, or one that begins or ends.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameInfo {
    #[serde(rename = "gameId")]
    pub id: String,
    #[serde(default)]
    pub fen: String,
    /// The side of this account.
    #[serde(default, deserialize_with = "names::color")]
    pub color: Option<Color>,
    #[serde(default, rename = "variant", deserialize_with = "names::ruleset")]
    pub ruleset: Option<Ruleset>,
    #[serde(default, deserialize_with = "names::known")]
    pub speed: Option<Speed>,
    #[serde(default)]
    pub rated: bool,
    #[serde(default)]
    pub opponent: Player,
    #[serde(default)]
    pub is_my_turn: bool,
    #[serde(default)]
    pub seconds_left: Option<u64>,
    #[serde(default, deserialize_with = "status")]
    pub status: Option<Status>,
    #[serde(default, deserialize_with = "names::color")]
    pub winner: Option<Color>,
}

fn status<'de, D: serde::Deserializer<'de>>(source: D) -> Result<Option<Status>, D::Error> {
    let value = serde_json::Value::deserialize(source)?;
    Ok(value["name"].as_str().and_then(Status::from_name))
}

/// How much time the players have.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Pace {
    /// Seconds at the start and for each move.
    Clock {
        limit: u32,
        increment: u32,
    },
    #[serde(rename = "correspondence")]
    Days {
        #[serde(rename = "daysPerTurn")]
        days: u32,
    },
    Unlimited,
}

impl Pace {
    /// Lichess goes by the time that forty moves take.
    pub const fn speed(self) -> Speed {
        let Self::Clock { limit, increment } = self else {
            return Speed::Correspondence;
        };
        match limit + 40 * increment {
            0..30 => Speed::UltraBullet,
            30..180 => Speed::Bullet,
            180..480 => Speed::Blitz,
            480..1500 => Speed::Rapid,
            _ => Speed::Classical,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Challenge {
    /// The game gets the same one.
    pub id: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub challenger: Option<Player>,
    #[serde(default)]
    pub dest_user: Option<Player>,
    /// Nothing for rules that this program does not know.
    #[serde(default, rename = "variant", deserialize_with = "names::ruleset")]
    pub ruleset: Option<Ruleset>,
    #[serde(default)]
    pub rated: bool,
    #[serde(rename = "timeControl")]
    pub pace: Pace,
    /// The side of the challenger, once it is known.
    #[serde(default, rename = "finalColor", deserialize_with = "names::color")]
    pub color: Option<Color>,
    #[serde(default)]
    pub initial_fen: Option<String>,
    /// Why it was declined.
    #[serde(
        default,
        rename = "declineReasonKey",
        deserialize_with = "names::reason"
    )]
    pub reason: Option<Reason>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Challenges {
    #[serde(rename = "in")]
    pub received: Vec<Challenge>,
    #[serde(rename = "out")]
    pub sent: Vec<Challenge>,
}

/// What is asked of an opponent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terms {
    pub pace: Pace,
    pub rated: bool,
    pub ruleset: Ruleset,
    /// The side of who asks. Nothing leaves it to chance.
    pub color: Option<Color>,
    /// The start of a game with [`Ruleset::FromPosition`].
    pub fen: Option<String>,
}

impl Terms {
    pub const fn new(pace: Pace, rated: bool) -> Self {
        Self {
            pace,
            rated,
            ruleset: Ruleset::Standard,
            color: None,
            fen: None,
        }
    }

    /// Whether Lichess lets a person or a bot play a game like this that was made by a challenge.
    pub fn check_challenge(&self, api: Api) -> Result<(), Error> {
        let no = |text: &str| Err(Error::Refused(text.to_owned()));
        match (api, self.pace.speed()) {
            (_, Speed::UltraBullet) => return no("Lichess has no games this fast for programs."),
            (Api::Board, Speed::Bullet) => {
                return no("Lichess allows only blitz and slower games outside its own pages.");
            }
            _ => {}
        }
        match self.pace {
            Pace::Clock { limit, increment } => {
                let usual = matches!(limit, 0 | 15 | 30 | 45 | 60 | 90)
                    || limit % 60 == 0 && limit <= 10_800;
                if !usual || increment > 60 {
                    return no("Lichess has no such clock.");
                }
            }
            Pace::Days { days } => check_days(days)?,
            Pace::Unlimited => {}
        }
        if self.fen.is_some() && self.rated {
            return no("A game from a position of your own cannot be rated.");
        }
        Ok(())
    }

    /// Whether a person may look for anybody with this.
    pub fn check_seek(&self) -> Result<(), Error> {
        let no = |text: &str| Err(Error::Refused(text.to_owned()));
        match self.pace {
            Pace::Clock { limit, increment } => {
                if !matches!(self.pace.speed(), Speed::Rapid | Speed::Classical) {
                    return no(
                        "Outside its own pages Lichess pairs only rapid, classical and \
                         correspondence games. For blitz challenge somebody.",
                    );
                }
                if limit > 10_800 || increment > 180 {
                    return no("Lichess has no such clock.");
                }
            }
            Pace::Days { days } => check_days(days)?,
            Pace::Unlimited => return no("A game without a clock needs a challenge."),
        }
        if self.ruleset == Ruleset::FromPosition || self.fen.is_some() {
            return no("A game from a position needs a challenge.");
        }
        Ok(())
    }

    fn fields(&self, mut ask: Ask) -> Ask {
        ask = match self.pace {
            Pace::Clock { limit, increment } => ask
                .field("clock.limit", limit)
                .field("clock.increment", increment),
            Pace::Days { days } => ask.field("days", days),
            Pace::Unlimited => ask,
        };
        ask = ask
            .field("color", self.color.map_or("random", color_name))
            .field("variant", self.ruleset.name());
        match &self.fen {
            Some(fen) => ask.field("fen", types::split_fen(fen).1),
            None => ask,
        }
    }
}

fn check_days(days: u32) -> Result<(), Error> {
    if matches!(days, 1 | 2 | 3 | 5 | 7 | 10 | 14) {
        Ok(())
    } else {
        Err(Error::Refused(
            "Lichess has correspondence games with 1, 2, 3, 5, 7, 10 or 14 days for a move."
                .to_owned(),
        ))
    }
}

/// What came of a question to others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Waiting,
    Accepted,
    Declined,
    Canceled,
    /// The search is over, with or without an opponent. The stream of events tells.
    Over,
}

/// A question to others that is open. Dropping it takes it back.
pub struct Seeking {
    lines: Lines,
    challenge: Option<Challenge>,
}

impl Seeking {
    /// The challenge, once Lichess has made it. There is none when anybody may answer.
    pub const fn challenge(&self) -> Option<&Challenge> {
        self.challenge.as_ref()
    }

    /// Waits this long for an answer.
    pub fn next(&mut self, wait: Duration) -> Result<Answer, Error> {
        match self.lines.next(wait)? {
            Line::Nothing => Ok(Answer::Waiting),
            Line::Closed => Ok(Answer::Over),
            Line::Text(text) => {
                let value: serde_json::Value =
                    serde_json::from_str(&text).map_err(|_| Error::Unreadable)?;
                match value["done"].as_str() {
                    Some("accepted") => return Ok(Answer::Accepted),
                    Some("declined") => return Ok(Answer::Declined),
                    Some(_) => return Ok(Answer::Canceled),
                    None => {}
                }
                if let Ok(challenge) = serde_json::from_value(value) {
                    self.challenge = Some(challenge);
                }
                Ok(Answer::Waiting)
            }
        }
    }
}

#[derive(Deserialize)]
struct Made {
    id: String,
}

impl Client {
    pub fn account(&self) -> Result<Profile, Error> {
        self.json(&Ask::get("/api/account"))
    }

    /// The games of this account that go on, the most urgent first.
    pub fn playing(&self) -> Result<Vec<GameInfo>, Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Playing {
            now_playing: Vec<GameInfo>,
        }
        let ask = Ask::get("/api/account/playing").query("nb", 50);
        Ok(self.json::<Playing>(&ask)?.now_playing)
    }

    /// The open challenges to this account, and those it sent.
    pub fn challenges(&self) -> Result<(Vec<Challenge>, Vec<Challenge>), Error> {
        let all: Challenges = self.json(&Ask::get("/api/challenge"))?;
        Ok((all.received, all.sent))
    }

    /// Looks for anybody to play a game with a clock. Open the stream of events first: the game
    /// is announced there. `rating` limits who may answer.
    pub fn seek(&self, terms: &Terms, rating: Option<(u32, u32)>) -> Result<Seeking, Error> {
        let Pace::Clock { limit, increment } = terms.pace else {
            return Err(Error::Refused(
                "A correspondence game is asked for with its days.".to_owned(),
            ));
        };
        let ask = seek(terms, rating)?
            .field("time", f64::from(limit) / 60.0)
            .field("increment", increment);
        Ok(Seeking {
            lines: Lines::open(self, &ask)?,
            challenge: None,
        })
    }

    /// Looks for anybody to play a correspondence game. The answer may come days later.
    pub fn seek_by_post(&self, terms: &Terms, rating: Option<(u32, u32)>) -> Result<(), Error> {
        let Pace::Days { days } = terms.pace else {
            return Err(Error::Refused(
                "A correspondence game needs days for a move.".to_owned(),
            ));
        };
        self.done(&seek(terms, rating)?.field("days", days))
    }

    /// Challenges somebody. With a clock, the challenge ends after twenty seconds.
    pub fn challenge(&self, api: Api, name: &str, terms: &Terms) -> Result<Challenge, Error> {
        self.json(&challenge(api, name, terms)?)
    }

    /// Challenges somebody for as long as the returned value is kept.
    pub fn challenge_and_wait(
        &self,
        api: Api,
        name: &str,
        terms: &Terms,
    ) -> Result<Seeking, Error> {
        let ask = challenge(api, name, terms)?.field("keepAliveStream", true);
        Ok(Seeking {
            lines: Lines::open(self, &ask)?,
            challenge: None,
        })
    }

    /// Starts a game with the computer of Lichess, from level 1 to 8, and returns its id.
    pub fn challenge_computer(&self, api: Api, level: u8, terms: &Terms) -> Result<String, Error> {
        if !(1..=8).contains(&level) {
            return Err(Error::Refused("The levels go from 1 to 8.".to_owned()));
        }
        terms.check_challenge(api)?;
        let ask = terms.fields(Ask::post("/api/challenge/ai").field("level", level));
        Ok(self.json::<Made>(&ask)?.id)
    }

    pub fn accept(&self, challenge: &str) -> Result<(), Error> {
        let id = part(challenge)?;
        self.done(&Ask::post(format!("/api/challenge/{id}/accept")))
    }

    pub fn decline(&self, challenge: &str, reason: Reason) -> Result<(), Error> {
        let path = format!("/api/challenge/{}/decline", part(challenge)?);
        self.done(&Ask::post(path).field("reason", reason.name()))
    }

    pub fn cancel(&self, challenge: &str) -> Result<(), Error> {
        let id = part(challenge)?;
        self.done(&Ask::post(format!("/api/challenge/{id}/cancel")))
    }

    /// Makes this account a bot, for ever. Lichess does so only if it has never played a game.
    pub fn become_bot(&self) -> Result<(), Error> {
        self.done(&Ask::post("/api/bot/account/upgrade"))
    }

    /// Bots that are online. It needs no account.
    pub fn online_bots(&self, most: u32) -> Result<Vec<Profile>, Error> {
        let ask = Ask::get("/api/bot/online")
            .query("nb", most.clamp(1, 512))
            .accept("application/x-ndjson");
        let text = self.text(&ask)?;
        let lines = text.lines().filter(|line| !line.trim().is_empty());
        lines
            .map(|line| serde_json::from_str(line).map_err(|_| Error::Unreadable))
            .collect()
    }

    /// The PGN of a game.
    pub fn export(&self, game: &str) -> Result<String, Error> {
        let ask = Ask::get(format!("/game/export/{}", part(game)?));
        self.text(&ask.accept("application/x-chess-pgn"))
    }
}

fn seek(terms: &Terms, rating: Option<(u32, u32)>) -> Result<Ask, Error> {
    terms.check_seek()?;
    let ask = Ask::post("/api/board/seek")
        .field("rated", terms.rated)
        .field("variant", terms.ruleset.name())
        .field("color", terms.color.map_or("random", color_name));
    Ok(match rating {
        Some((low, high)) => ask.field("ratingRange", format!("{low}-{high}")),
        None => ask,
    })
}

fn challenge(api: Api, name: &str, terms: &Terms) -> Result<Ask, Error> {
    terms.check_challenge(api)?;
    let ask = Ask::post(format!("/api/challenge/{}", part(name)?)).field("rated", terms.rated);
    Ok(terms.fields(ask))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{Reply, Server};

    const CHALLENGE: &str = r#"{"id":"qwertyui","url":"x","status":"created","challenger":null,"destUser":null,"variant":{"key":"standard"},"rated":true,"speed":"rapid","timeControl":{"type":"clock","limit":600,"increment":5,"show":"10+5"},"color":"random","perf":{}}"#;

    const fn clock(limit: u32, increment: u32) -> Pace {
        Pace::Clock { limit, increment }
    }

    #[test]
    fn speeds_follow_from_the_clock() {
        for (pace, speed) in [
            (clock(15, 0), Speed::UltraBullet),
            (clock(0, 1), Speed::Bullet),
            (clock(30, 0), Speed::Bullet),
            (clock(180, 0), Speed::Blitz),
            (clock(300, 5), Speed::Rapid),
            (clock(1800, 0), Speed::Classical),
            (Pace::Days { days: 3 }, Speed::Correspondence),
        ] {
            assert_eq!(pace.speed(), speed, "{pace:?}");
        }
    }

    #[test]
    fn what_lichess_would_refuse_is_not_asked() {
        let terms = |pace| Terms::new(pace, false);
        assert!(terms(clock(600, 0)).check_seek().is_ok());
        assert!(terms(clock(180, 2)).check_seek().is_err());
        assert!(terms(clock(180, 2)).check_challenge(Api::Board).is_ok());
        assert!(terms(clock(60, 0)).check_challenge(Api::Board).is_err());
        assert!(terms(clock(60, 0)).check_challenge(Api::Bot).is_ok());
        assert!(terms(clock(15, 0)).check_challenge(Api::Bot).is_err());
        assert!(terms(clock(100, 0)).check_challenge(Api::Bot).is_err());
        assert!(
            terms(Pace::Days { days: 4 })
                .check_challenge(Api::Bot)
                .is_err()
        );
    }

    #[test]
    fn a_seek_stays_open_until_it_is_dropped() {
        let (reply, sender) = Reply::stream();
        let reply = std::sync::Mutex::new(Some(reply));
        let server = Server::start(move |_| reply.lock().unwrap().take().unwrap());
        let mut seek = server
            .client()
            .seek(&Terms::new(clock(600, 5), true), Some((1400, 1700)))
            .unwrap();
        sender.send(Some("\n".to_owned())).unwrap();
        let wait = Duration::from_millis(50);
        assert_eq!(seek.next(wait), Ok(Answer::Waiting));
        drop(seek);
        // The other end notices at once.
        let gone = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            sender.send(Some("\n".to_owned())).is_err()
        });
        assert!(gone);
        assert_eq!(
            server.posted(),
            ["/api/board/seek rated=true&variant=standard&color=random\
              &ratingRange=1400-1700&time=10&increment=5"]
        );
    }

    #[test]
    fn a_challenge_waits_for_its_answer() {
        let answer = format!("{CHALLENGE}\n\n{{\"done\":\"declined\"}}\n");
        let server = Server::start(move |asked| match asked.path.as_str() {
            "/api/challenge/Bob" if asked.body.contains("keepAlive") => Reply::told(&answer, false),
            "/api/challenge/Bob" => Reply::ok(CHALLENGE),
            "/api/challenge/ai" => Reply::json(201, r#"{"id":"abcdefgh"}"#),
            other => panic!("{other}"),
        });
        let client = server.client();
        let terms = Terms {
            color: Some(Color::White),
            ..Terms::new(clock(600, 5), true)
        };
        let mut waiting = client
            .challenge_and_wait(Api::Board, "Bob", &terms)
            .unwrap();
        let wait = Duration::from_secs(5);
        assert_eq!(waiting.next(wait), Ok(Answer::Waiting));
        assert_eq!(waiting.challenge().unwrap().id, "qwertyui");
        assert_eq!(waiting.next(wait), Ok(Answer::Declined));
        let made = client.challenge(Api::Board, "Bob", &terms).unwrap();
        assert_eq!(made.pace, clock(600, 5));
        let game = client.challenge_computer(Api::Board, 3, &terms).unwrap();
        assert_eq!(game, "abcdefgh");
        assert_eq!(
            server.posted()[1],
            "/api/challenge/Bob rated=true&clock.limit=600&clock.increment=5&color=white\
             &variant=standard"
        );
        assert!(client.challenge(Api::Board, "../ai", &terms).is_err());
    }

    #[test]
    fn lists_are_read() {
        let server = Server::start(|asked| match asked.path.as_str() {
            "/api/account/playing?nb=50" => Reply::ok(
                r#"{"nowPlaying":[{"gameId":"abcdefgh","fullId":"x","color":"white","fen":"y","variant":{"key":"new"},"speed":"warp","opponent":{"id":null,"username":"Stockfish level 2","ai":2},"isMyTurn":true}],"nbMyTurn":1}"#,
            ),
            "/api/bot/online?nb=2" => Reply::ok(
                "{\"id\":\"a1\",\"username\":\"A1\",\"title\":\"BOT\",\"perfs\":{\"blitz\":{\"games\":3,\"rating\":1900,\"rd\":60,\"prog\":0},\"storm\":{\"runs\":1,\"score\":2}}}\n",
            ),
            "/api/challenge" => Reply::ok(&format!("{{\"in\":[{CHALLENGE}],\"out\":[]}}")),
            "/game/export/abcdefgh" => Reply::ok("[Event \"x\"]"),
            "/api/challenge/qwertyui/decline" | "/api/challenge/qwertyui/accept" => {
                Reply::ok(r#"{"ok":true}"#)
            }
            other => panic!("{other}"),
        });
        let client = server.client();
        let games = client.playing().unwrap();
        assert_eq!(games[0].opponent.ai_level, Some(2));
        assert_eq!((games[0].ruleset, games[0].speed), (None, None));
        let bots = client.online_bots(2).unwrap();
        assert!(bots[0].is_bot());
        assert_eq!(bots[0].rating(Ruleset::Standard, Speed::Blitz), Some(1900));
        assert_eq!(bots[0].rating(Ruleset::Atomic, Speed::Blitz), None);
        assert_eq!(client.challenges().unwrap().0.len(), 1);
        assert!(client.export("abcdefgh").unwrap().contains("Event"));
        client.decline("qwertyui", Reason::NoBot).unwrap();
        client.accept("qwertyui").unwrap();
        assert_eq!(
            server.posted()[0],
            "/api/challenge/qwertyui/decline reason=noBot"
        );
    }
}
