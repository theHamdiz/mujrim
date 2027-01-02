//! One side of a game that goes on, for a person and for a bot alike.

use std::time::Duration;

use crate::game::GameLine;
use crate::http::{Ask, part};
use crate::stream::{Feed, Heard};
use crate::{Api, ChatLine, Client, Error, Game, Room};

/// What a player can do in a game. It can be copied to another thread than the one that listens.
#[derive(Clone, Debug)]
pub struct Calls {
    client: Client,
    api: Api,
    game: String,
}

impl Calls {
    pub fn new(client: &Client, api: Api, game: &str) -> Result<Self, Error> {
        Ok(Self {
            client: client.clone(),
            api,
            game: part(game)?.to_owned(),
        })
    }

    fn ask(&self, what: &str) -> Ask {
        let (api, game) = (self.api.name(), &self.game);
        Ask::post(format!("/api/{api}/game/{game}/{what}"))
    }

    fn call(&self, what: &str) -> Result<(), Error> {
        self.client.done(&self.ask(what))
    }

    /// Plays a move that [`Game::for_lichess`] has written.
    pub fn play(&self, uci: &str, offer_draw: bool) -> Result<(), Error> {
        let plain = |letter: char| letter.is_ascii_alphanumeric() || letter == '@';
        if !uci.chars().all(plain) {
            return Err(Error::Refused(format!("{uci:?} is no move.")));
        }
        let ask = self.ask(&format!("move/{uci}"));
        self.client.done(&if offer_draw {
            ask.query("offeringDraw", true)
        } else {
            ask
        })
    }

    /// Offers a draw or accepts one. `false` declines it.
    pub fn draw(&self, yes: bool) -> Result<(), Error> {
        self.call(if yes { "draw/yes" } else { "draw/no" })
    }

    /// Asks to take a move back or allows it. `false` declines it.
    pub fn takeback(&self, yes: bool) -> Result<(), Error> {
        self.call(if yes { "takeback/yes" } else { "takeback/no" })
    }

    pub fn resign(&self) -> Result<(), Error> {
        self.call("resign")
    }

    pub fn abort(&self) -> Result<(), Error> {
        self.call("abort")
    }

    /// When the opponent has been gone for long enough.
    pub fn claim_victory(&self) -> Result<(), Error> {
        self.call("claim-victory")
    }

    /// When the opponent has been gone for long enough.
    pub fn claim_draw(&self) -> Result<(), Error> {
        self.call("claim-draw")
    }

    pub fn chat(&self, room: Room, text: &str) -> Result<(), Error> {
        let ask = self.ask("chat").field("room", room.name());
        self.client.done(&ask.field("text", text))
    }
}

/// What is new in a game.
#[derive(Debug)]
pub enum News {
    Nothing,
    /// The whole game has arrived, at the start and after each lost connection.
    Synced,
    /// Moves, clocks, offers, or the opponent came or went.
    Changed,
    Chat(ChatLine),
    /// The connection is lost. It comes back by itself.
    Lost(Error),
    Ended,
}

pub struct Seat {
    calls: Calls,
    me: String,
    feed: Feed<GameLine>,
    game: Option<Game>,
}

impl Seat {
    /// `me` is the id of the account.
    pub fn take(client: &Client, api: Api, game: &str, me: &str) -> Result<Self, Error> {
        let path = format!("/api/{}/game/stream/{}", api.name(), part(game)?);
        Ok(Self {
            calls: Calls::new(client, api, game)?,
            me: me.to_owned(),
            feed: Feed::new(client, Ask::get(path)),
            game: None,
        })
    }

    /// The state so far. There is none before the first [`News::Synced`].
    pub const fn game(&self) -> Option<&Game> {
        self.game.as_ref()
    }

    pub const fn calls(&self) -> &Calls {
        &self.calls
    }

    /// Waits this long for news.
    pub fn next(&mut self, wait: Duration) -> Result<News, Error> {
        if self.game.as_ref().is_some_and(Game::is_over) {
            return Ok(News::Ended);
        }
        let line = match self.feed.next(wait)? {
            Heard::Told(line) => line,
            // Without an end this is a lost connection as well.
            Heard::Nothing | Heard::Closed => return Ok(News::Nothing),
            Heard::Lost(error) => return Ok(News::Lost(error)),
        };
        let news = match (line, &mut self.game) {
            (GameLine::GameFull(full), game) => {
                *game = Some(Game::read(*full, &self.me)?);
                News::Synced
            }
            (GameLine::GameState(state), Some(game)) => {
                game.update(&state)?;
                News::Changed
            }
            (GameLine::OpponentGone(away), Some(game)) => {
                game.tell_gone(&away);
                News::Changed
            }
            (GameLine::ChatLine(line), _) => News::Chat(line),
            _ => News::Nothing,
        };
        Ok(news)
    }

    /// Plays a move in the notation of the app.
    pub fn play(&self, uci: &str, offer_draw: bool) -> Result<(), Error> {
        let text = self
            .game
            .as_ref()
            .and_then(|game| game.for_lichess(uci))
            .ok_or_else(|| Error::Refused(format!("{uci} is not possible here.")))?;
        self.calls.play(&text, offer_draw)
    }

    /// Ends the game: without a result while that is possible, otherwise as a loss.
    pub fn leave(&self) -> Result<(), Error> {
        if self.game.as_ref().is_some_and(Game::can_abort) && self.calls.abort().is_ok() {
            return Ok(());
        }
        self.calls.resign()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Status;
    use crate::game::tests::{full, state};
    use crate::server::{Reply, Server};

    const WAIT: Duration = Duration::from_millis(50);

    fn until(seat: &mut Seat, wanted: fn(&News) -> bool) -> News {
        for _ in 0..200 {
            let news = seat.next(WAIT).unwrap();
            if wanted(&news) {
                return news;
            }
        }
        panic!("nothing of this kind came");
    }

    #[test]
    fn a_person_plays_and_the_connection_breaks() {
        let server = Server::start(|asked| {
            if asked.method == "POST" {
                return Reply::ok(r#"{"ok":true}"#);
            }
            assert_eq!(asked.path, "/api/board/game/stream/abcdefgh");
            let streams = [
                format!(
                    "{}\n\n{{\"type\":\"chatLine\",\"room\":\"player\",\"username\":\"bob\",\"text\":\"hi\"}}\n{{\"type\":\"gameSt",
                    full("standard", "startpos", "")
                ),
                format!(
                    "{}\n{{\"type\":\"opponentGone\",\"gone\":true,\"claimWinInSeconds\":0}}\n{}\n",
                    full("standard", "startpos", "e2e4 e7e5"),
                    state("e2e4 e7e5", "timeout")
                        .replace("\"wtime\"", "\"winner\":\"white\",\"wtime\"")
                ),
            ];
            Reply::told(&streams[asked.number.min(1)], asked.number == 0)
        });
        let client = server.client();
        let mut seat = Seat::take(&client, Api::Board, "abcdefgh", "ada").unwrap();
        assert!(seat.play("e2e4", false).is_err());
        until(&mut seat, |news| matches!(news, News::Synced));
        assert!(seat.game().unwrap().is_my_turn());
        assert!(seat.play("e2e5", false).is_err());
        let News::Chat(line) = until(&mut seat, |news| matches!(news, News::Chat(_))) else {
            panic!("no message");
        };
        assert_eq!((line.room, line.text.as_str()), (Room::Player, "hi"));
        until(&mut seat, |news| matches!(news, News::Lost(_)));
        until(&mut seat, |news| matches!(news, News::Synced));
        assert_eq!(seat.game().unwrap().moves, ["e2e4", "e7e5"]);
        until(&mut seat, |news| matches!(news, News::Changed));
        assert!(seat.game().unwrap().gone.unwrap().claim_at.is_some());
        until(&mut seat, |news| matches!(news, News::Ended));
        let game = seat.game().unwrap();
        assert_eq!((game.status, game.winner), (Status::Timeout, game.me));
        assert!(matches!(seat.next(WAIT).unwrap(), News::Ended));
    }

    #[test]
    fn every_call_has_its_address() {
        let server = Server::start(|_| Reply::ok(r#"{"ok":true}"#));
        let calls = Calls::new(&server.client(), Api::Bot, "abcdefgh").unwrap();
        calls.play("e7e8q", true).unwrap();
        calls.play("P@d5", false).unwrap();
        calls.draw(true).unwrap();
        calls.takeback(false).unwrap();
        calls.resign().unwrap();
        calls.abort().unwrap();
        calls.claim_victory().unwrap();
        calls.claim_draw().unwrap();
        calls.chat(Room::Player, "good luck").unwrap();
        assert!(calls.play("../x", false).is_err());
        let game = "/api/bot/game/abcdefgh";
        let expected = [
            "move/e7e8q?offeringDraw=true",
            "move/P@d5",
            "draw/yes",
            "takeback/no",
            "resign",
            "abort",
            "claim-victory",
            "claim-draw",
            "chat room=player&text=good+luck",
        ]
        .map(|what| format!("{game}/{what}"));
        assert_eq!(server.posted(), expected);
    }
}
