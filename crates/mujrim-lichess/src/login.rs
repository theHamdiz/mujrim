//! Signing in through the browser: OAuth 2 with PKCE and an address of this computer.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use rand::RngExt;
use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::http::{Ask, STEP, part};
use crate::{Account, Client, Error, Scope, Site, Token};

/// Any name that no other program uses.
const CLIENT_ID: &str = "mujrim.cc";
/// A browser may open connections and say nothing on them.
const PATIENCE: Duration = Duration::from_secs(1);
/// More than any request of a browser has here.
const LONGEST_REQUEST: u64 = 16 << 10;

/// A sign-in that waits for its person.
pub struct Login {
    site: Site,
    listener: TcpListener,
    /// What only this program knows until the code is swapped for a token.
    verifier: String,
    state: String,
    back: String,
    address: String,
}

impl Login {
    /// Gets ready. The person opens [`Login::address`] in a browser, then [`Login::wait`] goes on.
    pub fn begin(site: &Site, scopes: &[Scope], name: Option<&str>) -> Result<Self, Error> {
        let no_port = |error| {
            Error::File(format!(
                "This computer gives no address for the browser to come back to: {error}"
            ))
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(no_port)?;
        listener.set_nonblocking(true).map_err(no_port)?;
        let port = listener.local_addr().map_err(no_port)?.port();
        let back = format!("http://127.0.0.1:{port}/");
        let (verifier, state) = (secret(), secret());
        let scopes: Vec<&str> = scopes.iter().map(|scope| scope.name()).collect();
        let mut address =
            Url::parse(&format!("{}/oauth", site.root)).map_err(|_| Error::Connection)?;
        address.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", CLIENT_ID),
            ("redirect_uri", &back),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge(&verifier)),
            ("scope", &scopes.join(" ")),
            ("state", &state),
        ]);
        if let Some(name) = name {
            address
                .query_pairs_mut()
                .append_pair("username", part(name)?);
        }
        Ok(Self {
            site: site.clone(),
            listener,
            verifier,
            state,
            back,
            address: address.into(),
        })
    }

    /// The page on Lichess that asks the person.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Waits for the person and returns the account they chose.
    pub fn wait(self, limit: Duration, stop: Arc<AtomicBool>) -> Result<Account, Error> {
        let client = Client::new(self.site.clone(), None)?.with_stop(stop);
        let code = self.code(limit, &client)?;
        #[derive(Deserialize)]
        struct Granted {
            access_token: String,
        }
        let ask = Ask::post("/api/token")
            .field("grant_type", "authorization_code")
            .field("code", code)
            .field("code_verifier", &self.verifier)
            .field("redirect_uri", &self.back)
            .field("client_id", CLIENT_ID);
        let granted: Granted = client.json(&ask)?;
        Account::of_token(&client, Token::new(granted.access_token))
    }

    fn code(&self, limit: Duration, client: &Client) -> Result<String, Error> {
        let until = Instant::now() + limit;
        loop {
            client.go_on()?;
            if Instant::now() >= until {
                return Err(Error::TooLate);
            }
            let Ok((stream, _)) = self.listener.accept() else {
                std::thread::sleep(STEP / 2);
                continue;
            };
            if let Some(answer) = self.meet(stream) {
                return answer;
            }
        }
    }

    /// Answers the browser. Anything without the right state is not from this sign-in, and waiting
    /// goes on.
    fn meet(&self, stream: TcpStream) -> Option<Result<String, Error>> {
        stream.set_nonblocking(false).ok()?;
        stream.set_read_timeout(Some(PATIENCE)).ok()?;
        stream.set_write_timeout(Some(PATIENCE)).ok()?;
        let mut lines = BufReader::new((&stream).take(LONGEST_REQUEST)).lines();
        let first = lines.next()?.ok()?;
        // A browser that is answered before it has said everything shows an error.
        while lines
            .next()
            .is_some_and(|line| line.is_ok_and(|line| !line.is_empty()))
        {}
        let path = first.strip_prefix("GET ")?.split(' ').next()?;
        let url = Url::parse(&self.back).ok()?.join(path).ok()?;
        let find = |name: &str| {
            let mut pairs = url.query_pairs();
            pairs
                .find(|(other, _)| other == name)
                .map(|(_, value)| value.into_owned())
        };
        if find("state").as_deref() != Some(&self.state) {
            answer(
                &stream,
                404,
                "This is not the sign-in that Mujrim waits for.",
            );
            return None;
        }
        if let Some(code) = find("code") {
            answer(
                &stream,
                200,
                "Lichess has answered. Close this page and go back to Mujrim.",
            );
            return Some(Ok(code));
        }
        answer(
            &stream,
            200,
            "You were not signed in. Close this page and go back to Mujrim.",
        );
        let said = match find("error")?.as_str() {
            "access_denied" => "You did not let Mujrim use the account.".to_owned(),
            other => format!(
                "Lichess says: {}",
                find("error_description").unwrap_or_else(|| other.to_owned())
            ),
        };
        Some(Err(Error::Refused(said)))
    }
}

fn answer(mut stream: &TcpStream, status: u16, text: &str) {
    let page = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Mujrim</title>\
         <body style=\"font:18px sans-serif;margin:4em auto;max-width:30em\"><p>{text}</p></html>"
    );
    let word = if status == 200 { "OK" } else { "Not Found" };
    // The browser may be gone. What it asked for counts all the same.
    let _ = write!(
        stream,
        "HTTP/1.1 {status} {word}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         Connection: close\r\n\r\n{page}",
        page.len()
    );
}

/// 64 random letters, which is 384 bits.
fn secret() -> String {
    let mut random = rand::rng();
    (0..64)
        .map(|_| char::from(LETTERS[random.random_range(0..LETTERS.len())]))
        .collect()
}

const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// The SHA-256 of a verifier in the Base64 for addresses, without padding.
fn challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    let mut text = String::new();
    for bytes in digest.chunks(3) {
        let at = |index| u32::from(bytes.get(index).copied().unwrap_or(0));
        let bits = at(0) << 16 | at(1) << 8 | at(2);
        for letter in 0..=bytes.len() {
            let index = bits >> (18 - 6 * letter) & 63;
            text.push(char::from(LETTERS[index as usize]));
        }
    }
    text
}

impl Account {
    /// Asks Lichess whose token this is and what it allows. People who run bots often have a
    /// token that they made on the site themselves.
    pub fn from_token(site: &Site, token: Token, stop: Arc<AtomicBool>) -> Result<Self, Error> {
        Self::of_token(&Client::new(site.clone(), None)?.with_stop(stop), token)
    }

    fn of_token(nobody: &Client, token: Token) -> Result<Self, Error> {
        #[derive(Deserialize)]
        struct Known {
            #[serde(default)]
            scopes: String,
            /// In milliseconds.
            expires: Option<u64>,
        }
        let ask = Ask {
            body: Some(token.secret().to_owned()),
            ..Ask::post("/api/token/test")
        };
        let mut known: std::collections::HashMap<String, Option<Known>> = nobody.json(&ask)?;
        let known = known
            .remove(token.secret())
            .flatten()
            .ok_or(Error::SignedOut)?;
        let client = nobody.with_token(token.clone())?;
        let profile = client.account()?;
        let scope = |name: &str| Scope::from_name(name.trim());
        Ok(Self {
            is_bot: profile.is_bot(),
            id: profile.id,
            name: profile.username,
            scopes: known.scopes.split(',').filter_map(scope).collect(),
            ends: known.expires.map(|end| end / 1000),
            token,
        })
    }

    /// Whether the token still works, for a look from time to time.
    pub fn is_signed_in(&self, client: &Client) -> Result<bool, Error> {
        if self.has_ended() {
            return Ok(false);
        }
        match client.account() {
            Ok(profile) => Ok(profile.id == self.id),
            Err(Error::SignedOut) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// Gives the token of a client back, so that nobody can use it again.
pub fn forget(client: &Client) -> Result<(), Error> {
    match client.done(&Ask::delete("/api/token")) {
        // It was no longer valid.
        Err(Error::SignedOut) => Ok(()),
        answer => answer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{Reply, Server};

    fn site() -> Server {
        Server::start(|asked| match asked.path.as_str() {
            "/api/token" if asked.method == "DELETE" => Reply::status(204),
            "/api/token" if asked.body.contains("code=right") => Reply::ok(
                r#"{"token_type":"Bearer","access_token":"lio_secret","expires_in":31536000}"#,
            ),
            "/api/token" => Reply::json(
                400,
                r#"{"error":"invalid_grant","error_description":"code expired"}"#,
            ),
            "/api/token/test" if asked.body == "lio_secret" => Reply::ok(
                r#"{"lio_secret":{"userId":"ada","scopes":"bot:play,new:thing,challenge:read","expires":4000000000123}}"#,
            ),
            "/api/token/test" => Reply::ok(&format!("{{\"{}\":null}}", asked.body)),
            "/api/account" => {
                Reply::ok(r#"{"id":"ada","username":"Ada","title":"BOT","perfs":{}}"#)
            }
            other => panic!("{other}"),
        })
    }

    /// What a browser gets for an address.
    fn open(address: &str) -> (u16, String) {
        let answer = reqwest::blocking::get(address).unwrap();
        (answer.status().as_u16(), answer.text().unwrap())
    }

    fn asked(login: &Login, name: &str) -> String {
        let url = Url::parse(login.address()).unwrap();
        let mut pairs = url.query_pairs();
        pairs.find(|(other, _)| other == name).unwrap().1.into()
    }

    const LIMIT: Duration = Duration::from_secs(20);

    #[test]
    fn the_challenge_is_that_of_the_standard() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_ne!(secret(), secret());
    }

    #[test]
    fn a_person_signs_in() {
        let server = site();
        let login = Login::begin(&server.site(), &Scope::BOT, Some("Ada")).unwrap();
        assert_eq!(asked(&login, "username"), "Ada");
        assert_eq!(
            asked(&login, "scope"),
            "bot:play challenge:read challenge:write"
        );
        assert_eq!(asked(&login, "code_challenge"), challenge(&login.verifier));
        let (back, state) = (asked(&login, "redirect_uri"), asked(&login, "state"));
        let verifier = login.verifier.clone();
        let waiting = std::thread::spawn(move || login.wait(LIMIT, Arc::default()));
        // A browser that says nothing, one that asks for a picture, and somebody else.
        let silent = TcpStream::connect(back.trim_start_matches("http://").trim_end_matches('/'));
        assert_eq!(open(&format!("{back}favicon.ico")).0, 404);
        let wrong = open(&format!("{back}?code=evil&state=wrong"));
        assert!(wrong.0 == 404 && wrong.1.contains("not the sign-in"));
        let (status, page) = open(&format!("{back}?code=right&state={state}"));
        assert!(status == 200 && page.contains("go back to Mujrim"));
        let account = waiting.join().unwrap().unwrap();
        drop(silent);
        assert_eq!(
            (account.name.as_str(), account.is_bot, account.ends),
            ("Ada", true, Some(4_000_000_000))
        );
        assert_eq!(account.scopes, [Scope::PlayBot, Scope::ReadChallenges]);
        assert!(!format!("{account:?}").contains("secret"));
        let swap = &server.asked()[0].body;
        assert!(swap.contains("code=right") && swap.contains(&verifier));
    }

    #[test]
    fn a_wrong_state_never_signs_in() {
        let server = site();
        let login = Login::begin(&server.site(), &Scope::PERSON, None).unwrap();
        let back = asked(&login, "redirect_uri");
        let limit = Duration::from_millis(600);
        let waiting = std::thread::spawn(move || login.wait(limit, Arc::default()));
        open(&format!("{back}?code=right&state=wrong"));
        open(&format!("{back}?error=access_denied"));
        assert_eq!(waiting.join().unwrap(), Err(Error::TooLate));
        assert!(server.asked().is_empty());
    }

    #[test]
    fn a_refusal_is_told() {
        let server = site();
        for (answer, words) in [
            ("error=access_denied", "did not let Mujrim"),
            ("error=x&error_description=too%20bad", "too bad"),
            ("code=old", "code expired"),
        ] {
            let login = Login::begin(&server.site(), &Scope::PERSON, None).unwrap();
            let (back, state) = (asked(&login, "redirect_uri"), asked(&login, "state"));
            let waiting = std::thread::spawn(move || login.wait(LIMIT, Arc::default()));
            open(&format!("{back}?{answer}&state={state}"));
            let error = waiting.join().unwrap().unwrap_err().to_string();
            assert!(error.contains(words), "{error}");
        }
    }

    #[test]
    fn waiting_can_be_stopped() {
        let login = Login::begin(&site().site(), &Scope::PERSON, None).unwrap();
        let stop = Arc::new(AtomicBool::new(true));
        assert_eq!(login.wait(LIMIT, stop), Err(Error::Stopped));
    }

    #[test]
    fn a_token_is_tested_and_given_back() {
        let server = site();
        let get = |secret| Account::from_token(&server.site(), Token::new(secret), Arc::default());
        assert_eq!(get("lip_old"), Err(Error::SignedOut));
        let account = get("lio_secret").unwrap();
        let client = Client::new(server.site(), Some(account.token.clone())).unwrap();
        assert_eq!(account.is_signed_in(&client), Ok(true));
        assert_eq!(forget(&client), Ok(()));
        let last = server.asked().pop().unwrap();
        assert_eq!(last.header("authorization"), Some("Bearer lio_secret"));
    }
}
