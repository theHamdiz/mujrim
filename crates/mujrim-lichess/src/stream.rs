//! Streams of Lichess: one JSON object a line, empty lines in between to show that it is there.
//!
//! Each stream is driven by the thread that reads it, so dropping one closes its connection at
//! once. That matters for a seek, which is withdrawn that way.

use std::marker::PhantomData;
use std::pin::pin;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::runtime::{Builder, Runtime};
use tokio::time::timeout;

use crate::http::{ANSWER_TIMEOUT, Ask, CONNECT_TIMEOUT, STEP, USER_AGENT, prepare, refusal};
use crate::{Challenge, Client, Error, GameInfo};

/// No line of Lichess is nearly as long.
const LONGEST_LINE: usize = 4 << 20;

pub enum Line {
    Text(String),
    Nothing,
    Closed,
}

/// An open stream.
pub struct Lines {
    // Dropped before the runtime that drives it.
    answer: reqwest::Response,
    runtime: Runtime,
    waiting: Vec<u8>,
    closed: bool,
    quiet: Duration,
    silence: Duration,
}

impl Lines {
    pub fn open(client: &Client, ask: &Ask) -> Result<Self, Error> {
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Error::Connection)?;
        // Connections belong to the runtime they were made on, so each stream has its own.
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Error::Connection)?;
        let ask = ask.clone().accept("application/x-ndjson");
        let answer = client.in_turn(|| {
            runtime.block_on(async {
                let mut sending = pin!(prepare!(http, client, ask).send());
                let asked = Instant::now();
                let answer = loop {
                    match timeout(STEP, &mut sending).await {
                        Ok(answer) => break answer.map_err(|_| Error::Connection)?,
                        Err(_) if asked.elapsed() > ANSWER_TIMEOUT => {
                            return Err(Error::Connection);
                        }
                        Err(_) => client.go_on()?,
                    }
                };
                let status = answer.status();
                if status.is_success() {
                    return Ok(answer);
                }
                let body = timeout(ANSWER_TIMEOUT, answer.text()).await;
                let body = body.ok().and_then(Result::ok).unwrap_or_default();
                Err(refusal(status, &body))
            })
        })?;
        Ok(Self {
            answer,
            runtime,
            waiting: Vec::new(),
            closed: false,
            quiet: Duration::ZERO,
            silence: client.site().silence,
        })
    }

    /// The next line, or nothing if none came in this time.
    pub fn next(&mut self, wait: Duration) -> Result<Line, Error> {
        let until = Instant::now() + wait;
        loop {
            while let Some(end) = self.waiting.iter().position(|&byte| byte == b'\n') {
                let line: Vec<u8> = self.waiting.drain(..=end).collect();
                if let Some(text) = text(&line)? {
                    return Ok(Line::Text(text));
                }
            }
            if self.closed {
                let last = std::mem::take(&mut self.waiting);
                return Ok(text(&last)?.map_or(Line::Closed, Line::Text));
            }
            let left = until.saturating_duration_since(Instant::now());
            let (runtime, answer) = (&self.runtime, &mut self.answer);
            match runtime.block_on(async { timeout(left, answer.chunk()).await }) {
                Ok(Ok(Some(bytes))) => {
                    self.quiet = Duration::ZERO;
                    self.waiting.extend_from_slice(&bytes);
                    if self.waiting.len() > LONGEST_LINE {
                        return Err(Error::Unreadable);
                    }
                }
                // The stream ended as it should, so its last line is whole.
                Ok(Ok(None)) => self.closed = true,
                Ok(Err(_)) => return Err(Error::Connection),
                Err(_) => {
                    self.quiet += wait;
                    if self.quiet >= self.silence {
                        return Err(Error::Connection);
                    }
                    return Ok(Line::Nothing);
                }
            }
        }
    }
}

fn text(line: &[u8]) -> Result<Option<String>, Error> {
    let line = std::str::from_utf8(line)
        .map_err(|_| Error::Unreadable)?
        .trim();
    Ok((!line.is_empty()).then(|| line.to_owned()))
}

/// What a [`Feed`] has to say.
#[derive(Debug)]
pub enum Heard<T> {
    Told(T),
    Nothing,
    /// The connection is gone. The next calls open it again after a while.
    Lost(Error),
    /// Lichess ended the stream. The next calls open it again as well.
    Closed,
}

/// A stream that comes back when its connection is lost.
pub struct Feed<T> {
    client: Client,
    ask: Ask,
    lines: Option<Lines>,
    opened: Instant,
    /// How often it was lost shortly after it was opened.
    lost: u32,
    return_at: Instant,
    told: PhantomData<fn() -> T>,
}

/// Everything that happens to an account. One token can have one such stream.
pub type Events = Feed<Event>;

impl Events {
    pub fn of_account(client: &Client) -> Self {
        Self::new(client, Ask::get("/api/stream/event"))
    }
}

impl<T: DeserializeOwned> Feed<T> {
    pub(crate) fn new(client: &Client, ask: Ask) -> Self {
        Self {
            client: client.clone(),
            ask,
            lines: None,
            opened: Instant::now(),
            lost: 0,
            return_at: Instant::now(),
            told: PhantomData,
        }
    }

    /// Whether the connection stands at this moment.
    pub const fn is_open(&self) -> bool {
        self.lines.is_some()
    }

    /// Waits this long for something to happen. An error means that coming back is no use.
    pub fn next(&mut self, wait: Duration) -> Result<Heard<T>, Error> {
        self.client.go_on()?;
        let lines = match &mut self.lines {
            Some(lines) => lines,
            None => {
                let left = self.return_at.saturating_duration_since(Instant::now());
                if !left.is_zero() {
                    std::thread::sleep(left.min(wait));
                    return Ok(Heard::Nothing);
                }
                match Lines::open(&self.client, &self.ask) {
                    Ok(lines) => {
                        self.opened = Instant::now();
                        self.lines.insert(lines)
                    }
                    Err(error) => return self.lose(error),
                }
            }
        };
        match lines.next(wait) {
            Ok(Line::Nothing) => Ok(Heard::Nothing),
            Ok(Line::Text(text)) => match serde_json::from_str(&text) {
                Ok(told) => Ok(Heard::Told(told)),
                Err(_) => self.lose(Error::Unreadable),
            },
            Ok(Line::Closed) => {
                self.leave();
                Ok(Heard::Closed)
            }
            Err(error) => self.lose(error),
        }
    }

    fn lose(&mut self, error: Error) -> Result<Heard<T>, Error> {
        self.leave();
        if error.passes() {
            Ok(Heard::Lost(error))
        } else {
            Err(error)
        }
    }

    /// Plans to come back, later each time unless the stream held for a while.
    fn leave(&mut self) {
        let site = self.client.site();
        if self.lines.take().is_some() && self.opened.elapsed() > site.silence {
            self.lost = 0;
        }
        let wait = site.return_after * (1 << self.lost.min(10));
        self.return_at = Instant::now() + wait.min(site.pause);
        self.lost += 1;
    }
}

/// Something that happened to an account. When the stream is opened, all games that go on and all
/// open challenges come first.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Event {
    GameStart {
        game: Box<GameInfo>,
    },
    GameFinish {
        game: Box<GameInfo>,
    },
    Challenge {
        challenge: Box<Challenge>,
    },
    ChallengeCanceled {
        challenge: Box<Challenge>,
    },
    ChallengeDeclined {
        challenge: Box<Challenge>,
    },
    #[serde(other)]
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{Reply, Server};
    use crate::{Reason, Ruleset, Speed};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use types::Color;

    const POLL: Duration = Duration::from_millis(20);
    const START: &str = r#"{"type":"gameStart","game":{"fullId":"abcdefgh1234","gameId":"abcdefgh","id":"abcdefgh","fen":"x","color":"black","lastMove":"","source":"friend","status":{"id":20,"name":"started"},"variant":{"key":"threeCheck","name":"Three-check"},"speed":"blitz","perf":"threeCheck","rated":true,"hasMoved":false,"opponent":{"id":"bob","username":"Bob","rating":1500},"isMyTurn":false,"secondsLeft":300}}"#;

    /// What is heard until something of this kind was heard so often.
    fn listen(events: &mut Events, count: usize) -> (Vec<Event>, usize) {
        let (mut told, mut lost) = (Vec::new(), 0);
        let until = Instant::now() + Duration::from_secs(20);
        while told.len() < count {
            assert!(Instant::now() < until, "only {told:?}");
            match events.next(POLL).unwrap() {
                Heard::Told(event) => told.push(event),
                Heard::Lost(_) | Heard::Closed => lost += 1,
                Heard::Nothing => {}
            }
        }
        (told, lost)
    }

    #[test]
    fn a_stream_that_breaks_in_a_line_comes_back() {
        let server = Server::start(|asked| match asked.number {
            0 => Reply::told(&format!("\n{START}\n\n{}", &START[..90]), true),
            1 => Reply::status(502),
            _ => Reply::told(&format!("{{\"type\":\"somethingNew\"}}\n{START}\n"), false),
        });
        let mut events = Events::of_account(&server.client());
        let (told, lost) = listen(&mut events, 3);
        assert_eq!(lost, 2);
        assert!(matches!(told[1], Event::Unknown));
        for at in [0, 2] {
            let Event::GameStart { game } = &told[at] else {
                panic!("{:?}", told[at]);
            };
            assert_eq!(game.id, "abcdefgh");
            assert_eq!(game.color, Some(Color::Black));
            assert_eq!(game.ruleset, Some(Ruleset::ThreeCheck));
            assert_eq!(game.speed, Some(Speed::Blitz));
            assert_eq!(game.opponent.name, "Bob");
        }
    }

    #[test]
    fn lines_may_arrive_in_pieces() {
        let (reply, sender) = Reply::stream();
        let reply = std::sync::Mutex::new(Some(reply));
        let server = Server::start(move |_| reply.lock().unwrap().take().unwrap());
        std::thread::spawn(move || {
            for piece in START.as_bytes().chunks(40) {
                let piece = String::from_utf8(piece.to_vec()).unwrap();
                sender.send(Some(piece)).unwrap();
                std::thread::sleep(Duration::from_millis(10));
            }
            sender.send(Some("\n".to_owned())).unwrap();
            std::thread::sleep(Duration::from_secs(1));
        });
        let (told, lost) = listen(&mut Events::of_account(&server.client()), 1);
        assert_eq!((told.len(), lost), (1, 0));
    }

    #[test]
    fn silence_means_a_lost_connection_and_empty_lines_do_not() {
        let (silent, _keep) = Reply::stream();
        let (talking, sender) = Reply::stream();
        let replies = std::sync::Mutex::new(vec![talking, silent]);
        let server = Server::start(move |_| replies.lock().unwrap().pop().unwrap());
        std::thread::spawn(move || {
            while sender.send(Some("\n".to_owned())).is_ok() {
                std::thread::sleep(Duration::from_millis(300));
            }
        });
        let mut events = Events::of_account(&server.client());
        let began = Instant::now();
        loop {
            if let Heard::Lost(error) = events.next(POLL).unwrap() {
                assert_eq!(error, Error::Connection);
                break;
            }
        }
        assert!(began.elapsed() >= Duration::from_secs(1));
        let began = Instant::now();
        while began.elapsed() < Duration::from_millis(2500) {
            assert!(matches!(events.next(POLL).unwrap(), Heard::Nothing));
        }
        assert_eq!(server.asked().len(), 2);
    }

    #[test]
    fn what_cannot_get_better_is_an_error() {
        let server = Server::start(|_| Reply::status(401));
        let mut events = Events::of_account(&server.client());
        assert_eq!(events.next(POLL).unwrap_err(), Error::SignedOut);
    }

    #[test]
    fn a_stop_ends_the_wait_for_an_answer() {
        let server = Server::start(|_| Reply::ok("").slowly(Duration::from_secs(20)));
        let stop = Arc::new(AtomicBool::new(false));
        let client = server.client().with_stop(Arc::clone(&stop));
        let waiting = std::thread::spawn(move || Events::of_account(&client).next(POLL).err());
        std::thread::sleep(Duration::from_millis(100));
        stop.store(true, Ordering::Relaxed);
        let began = Instant::now();
        assert_eq!(waiting.join().unwrap(), Some(Error::Stopped));
        assert!(began.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_declined_challenge_says_why() {
        let text = r#"{"type":"challengeDeclined","challenge":{"id":"qwertyui","url":"https://lichess.org/qwertyui","status":"declined","challenger":{"id":"ada","name":"Ada","title":"BOT","rating":2000},"destUser":{"id":"bob","name":"Bob"},"variant":{"key":"standard","name":"Standard","short":"Std"},"rated":false,"speed":"blitz","timeControl":{"type":"clock","limit":300,"increment":3,"show":"5+3"},"color":"random","finalColor":"white","perf":{"icon":"","name":"Blitz"},"declineReason":"no","declineReasonKey":"toofast"}}"#;
        let Event::ChallengeDeclined { challenge } = serde_json::from_str(text).unwrap() else {
            panic!("another event");
        };
        assert_eq!(challenge.reason, Some(Reason::TooFast));
        assert!(challenge.challenger.unwrap().is_bot());
    }

    /// Asks the real site, without an account.
    #[test]
    #[ignore = "needs the network"]
    fn bots_that_are_online_are_read() {
        let client = Client::new(crate::Site::default(), None).unwrap();
        let bots = client.online_bots(5).unwrap();
        assert!(!bots.is_empty() && bots.iter().all(crate::Profile::is_bot));
        let ask = Ask::get("/api/tv/feed");
        let mut feed = Feed::<serde_json::Value>::new(&client, ask);
        let until = Instant::now() + Duration::from_secs(20);
        while Instant::now() < until {
            if let Heard::Told(told) = feed.next(POLL).unwrap() {
                assert!(told["t"].is_string());
                return;
            }
        }
        panic!("the stream said nothing");
    }
}
