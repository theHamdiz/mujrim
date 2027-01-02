//! How this crate asks: one request at a time, and a minute of rest when Lichess says so.

use std::fmt;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;

use crate::{Error, Token};

/// Lichess wants to know which program asks. It says nothing about the person.
pub const USER_AGENT: &str = concat!(
    "Mujrim/",
    env!("CARGO_PKG_VERSION"),
    " (https://mujrim.cc/)"
);
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);
/// How often waiting looks whether it should stop.
pub const STEP: Duration = Duration::from_millis(100);
/// How often a request is made while Lichess is busy.
const TRIES: usize = 3;
/// No answer of the interface comes close to this.
const LONGEST_ANSWER: u64 = 32 * 1024 * 1024;

/// Where Lichess is and how long to wait for it. Tests put their own server here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub root: String,
    /// The rest after Lichess said that it was asked too often. Nothing is done unasked more often
    /// than this either.
    pub pause: Duration,
    /// A stream that says nothing for so long is lost. Lichess sends an empty line every seven
    /// seconds.
    pub silence: Duration,
    /// The wait before a lost stream is opened again. It doubles each time, up to `pause`.
    pub return_after: Duration,
}

impl Default for Site {
    fn default() -> Self {
        Self {
            root: "https://lichess.org".to_owned(),
            pause: Duration::from_secs(60),
            silence: Duration::from_secs(20),
            return_after: Duration::from_secs(1),
        }
    }
}

/// A request before it is made.
#[derive(Clone)]
pub struct Ask {
    pub method: Method,
    pub path: String,
    pub query: Vec<(&'static str, String)>,
    pub form: Vec<(&'static str, String)>,
    pub body: Option<String>,
    pub accept: &'static str,
}

impl Ask {
    fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            query: Vec::new(),
            form: Vec::new(),
            body: None,
            accept: "application/json",
        }
    }

    pub fn get(path: impl Into<String>) -> Self {
        Self::new(Method::GET, path)
    }

    pub fn post(path: impl Into<String>) -> Self {
        Self::new(Method::POST, path)
    }

    pub fn delete(path: impl Into<String>) -> Self {
        Self::new(Method::DELETE, path)
    }

    pub fn query(mut self, name: &'static str, value: impl ToString) -> Self {
        self.query.push((name, value.to_string()));
        self
    }

    pub fn field(mut self, name: &'static str, value: impl ToString) -> Self {
        self.form.push((name, value.to_string()));
        self
    }

    pub fn accept(mut self, accept: &'static str) -> Self {
        self.accept = accept;
        self
    }
}

/// Fills in a request. The two kinds of reqwest have the same calls but no trait for them.
macro_rules! prepare {
    ($http:expr, $client:expr, $ask:expr) => {{
        let url = format!("{}{}", $client.site().root, $ask.path);
        let mut request = $http
            .request($ask.method.clone(), url)
            .header("Accept", $ask.accept);
        if let Some(token) = $client.token() {
            request = request.bearer_auth(token.secret());
        }
        if !$ask.query.is_empty() {
            request = request.query(&$ask.query);
        }
        if !$ask.form.is_empty() {
            request = request.form(&$ask.form);
        }
        if let Some(body) = &$ask.body {
            request = request
                .header("Content-Type", "text/plain")
                .body(body.clone());
        }
        request
    }};
}
pub(crate) use prepare;

/// Checks a name or an id before it becomes a part of an address.
pub fn part(text: &str) -> Result<&str, Error> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
    if (2..=30).contains(&text.len()) && text.bytes().all(plain) {
        Ok(text)
    } else {
        Err(Error::Refused(format!("{text:?} is no name on Lichess.")))
    }
}

/// What an answer that is not a success means.
pub fn refusal(status: StatusCode, body: &str) -> Error {
    let said = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|answer| {
            let text = |value: &serde_json::Value| match value {
                serde_json::Value::String(text) => Some(text.clone()),
                // Complaints about single fields of a form.
                serde_json::Value::Object(fields) => Some(
                    fields
                        .iter()
                        .map(|(name, about)| format!("{name}: {about}"))
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
                _ => None,
            };
            text(&answer["error_description"]).or_else(|| text(&answer["error"]))
        });
    let words = || match &said {
        Some(said) => format!("Lichess says: {said}"),
        None => format!("Lichess refused this ({}).", status.as_u16()),
    };
    match status.as_u16() {
        401 => Error::SignedOut,
        403 => Error::Forbidden(words()),
        404 => Error::Missing,
        429 => Error::Busy,
        500.. => Error::Trouble,
        _ => Error::Refused(words()),
    }
}

struct Shared {
    site: Site,
    token: Option<Token>,
    http: reqwest::blocking::Client,
    /// Held while a request is made. Until the moment in it nothing is asked.
    turn: Mutex<Option<Instant>>,
}

/// Talks to Lichess for one account, or for nobody. Copies share the turn to ask.
#[derive(Clone)]
pub struct Client {
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
}

impl fmt::Debug for Client {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Client")
            .field("site", &self.shared.site)
            .field("token", &self.shared.token)
            .finish()
    }
}

impl Client {
    pub fn new(site: Site, token: Option<Token>) -> Result<Self, Error> {
        let http = reqwest::blocking::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(ANSWER_TIMEOUT)
            // A token is for this site alone, and its interface never sends one elsewhere.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Error::Connection)?;
        Ok(Self {
            shared: Arc::new(Shared {
                site,
                token,
                http,
                turn: Mutex::new(None),
            }),
            stop: Arc::default(),
        })
    }

    /// The same client, whose calls and waits end when this flag is set.
    pub fn with_stop(&self, stop: Arc<AtomicBool>) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
            stop,
        }
    }

    /// A client for this token that stops with this one.
    pub(crate) fn with_token(&self, token: Token) -> Result<Self, Error> {
        let client = Self::new(self.site().clone(), Some(token))?;
        Ok(client.with_stop(Arc::clone(&self.stop)))
    }

    pub fn site(&self) -> &Site {
        &self.shared.site
    }

    pub(crate) fn token(&self) -> Option<&Token> {
        self.shared.token.as_ref()
    }

    pub(crate) fn go_on(&self) -> Result<(), Error> {
        if self.stop.load(Ordering::Relaxed) {
            Err(Error::Stopped)
        } else {
            Ok(())
        }
    }

    /// Asks when nobody else does, and again after a rest while Lichess is busy.
    pub(crate) fn in_turn<T>(&self, mut ask: impl FnMut() -> Result<T, Error>) -> Result<T, Error> {
        for _ in 0..TRIES {
            let mut turn = loop {
                self.go_on()?;
                let (turn, wait) = match self.shared.turn.try_lock() {
                    Ok(turn) => (Some(turn), STEP),
                    Err(TryLockError::Poisoned(turn)) => (Some(turn.into_inner()), STEP),
                    Err(TryLockError::WouldBlock) => (None, Duration::from_millis(5)),
                };
                if let Some(turn) = turn
                    && turn.is_none_or(|rest| rest <= Instant::now())
                {
                    break turn;
                }
                std::thread::sleep(wait.min(self.site().pause));
            };
            match ask() {
                Err(Error::Busy) => *turn = Some(Instant::now() + self.site().pause),
                answer => return answer,
            }
        }
        Err(Error::Busy)
    }

    pub(crate) fn text(&self, ask: &Ask) -> Result<String, Error> {
        self.in_turn(|| {
            let answer = prepare!(self.shared.http, self, ask)
                .send()
                .map_err(|_| Error::Connection)?;
            let status = answer.status();
            let mut body = String::new();
            let read = answer.take(LONGEST_ANSWER).read_to_string(&mut body);
            if !status.is_success() {
                return Err(refusal(status, &body));
            }
            read.map_err(|_| Error::Connection)?;
            Ok(body)
        })
    }

    pub(crate) fn json<T: DeserializeOwned>(&self, ask: &Ask) -> Result<T, Error> {
        serde_json::from_str(&self.text(ask)?).map_err(|_| Error::Unreadable)
    }

    pub(crate) fn done(&self, ask: &Ask) -> Result<(), Error> {
        self.text(ask).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{Reply, Server};

    #[test]
    fn a_busy_site_is_asked_again_after_a_rest() {
        let server = Server::start(|asked| match asked.number {
            0 | 1 => Reply::status(429),
            _ => Reply::ok("fine"),
        });
        let client = server.client();
        let before = Instant::now();
        assert_eq!(client.text(&Ask::get("/a")).unwrap(), "fine");
        assert!(before.elapsed() >= 2 * client.site().pause);
        assert_eq!(server.asked().len(), 3);
    }

    #[test]
    fn the_rest_ends_when_it_is_stopped() {
        let server = Server::start(|_| Reply::status(429));
        let site = Site {
            pause: Duration::from_secs(600),
            ..server.site()
        };
        let stop = Arc::new(AtomicBool::new(false));
        let client = Client::new(site, None)
            .unwrap()
            .with_stop(Arc::clone(&stop));
        let waiting = std::thread::spawn(move || client.text(&Ask::get("/a")));
        while server.asked().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        stop.store(true, Ordering::Relaxed);
        assert_eq!(waiting.join().unwrap(), Err(Error::Stopped));
        assert_eq!(server.asked().len(), 1);
    }

    #[test]
    fn copies_of_a_client_ask_one_after_the_other() {
        let server = Server::start(|_| Reply::ok("fine").slowly(Duration::from_millis(30)));
        let client = server.client();
        let before = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| client.clone().text(&Ask::get("/a")).unwrap());
            }
        });
        assert!(before.elapsed() >= Duration::from_millis(120));
        assert_eq!(server.most_at_once(), 1);
    }

    #[test]
    fn what_lichess_says_is_passed_on_and_a_token_never_is() {
        let server = Server::start(|asked| match asked.path.as_str() {
            "/a" => Reply::json(400, r#"{"error":"Not your turn"}"#),
            "/b" => Reply::json(400, r#"{"error":{"clock.limit":["Invalid"]}}"#),
            "/c" => Reply::status(401),
            _ => Reply::status(502),
        });
        let token = Token::new("lip_secret");
        let client = Client::new(server.site(), Some(token)).unwrap();
        let errors = ["/a", "/b", "/c", "/d"].map(|path| client.text(&Ask::get(path)).unwrap_err());
        assert_eq!(errors[0].to_string(), "Lichess says: Not your turn");
        assert!(errors[1].to_string().contains("clock.limit"));
        assert_eq!(errors[2], Error::SignedOut);
        assert_eq!(errors[3], Error::Trouble);
        assert!(!format!("{client:?}{errors:?}").contains("secret"));
        let asked = server.asked();
        assert_eq!(asked[0].header("authorization"), Some("Bearer lip_secret"));
        assert_eq!(asked[0].header("user-agent"), Some(USER_AGENT));
    }

    #[test]
    fn only_plain_names_get_into_an_address() {
        assert!(part("Ada_1").is_ok());
        for bad in ["", "a", "../x", "a/b", "a?b", "ä1"] {
            assert!(part(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn nothing_is_sent_on_to_another_address() {
        use std::io::Write;
        use std::net::TcpListener;
        let elsewhere = Server::start(|_| Reply::ok("thanks for the token"));
        let here = TcpListener::bind("127.0.0.1:0").unwrap();
        let site = Site {
            root: format!("http://{}", here.local_addr().unwrap()),
            ..elsewhere.site()
        };
        let answer = format!(
            "HTTP/1.1 307 Moved\r\nLocation: {}/b\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            elsewhere.site().root
        );
        let answering = std::thread::spawn(move || {
            let (mut asked, _) = here.accept().unwrap();
            let _ = asked.read(&mut [0; 4096]);
            asked.write_all(answer.as_bytes()).unwrap();
        });
        let client = Client::new(site, None).unwrap();
        assert!(client.text(&Ask::get("/a")).is_err());
        answering.join().unwrap();
        assert!(elsewhere.asked().is_empty());
    }
}
