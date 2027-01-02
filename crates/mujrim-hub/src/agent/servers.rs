//! Chess servers such as FICS, seen by a guest. No tool plays there: nobody wants to meet a program
//! that does not say so.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use mujrim_ics::{FICS, Game, Guest, News, Seek, Trouble};
use serde_json::{Value, json};

use super::Tool;
use super::input::{input, tool};
use crate::app_core::servers;

/// How long a server may take to let the guest in.
const PATIENCE: Duration = Duration::from_secs(40);

pub const TOOLS: &[Tool] = &[tool!(
    "app.servers.look",
    Look,
    look,
    "Visit a chess server that speaks the language of FICS as a guest, and list who looks for a \
     game. With \"watch\" the best game there is followed for the same time and returned with its \
     moves. Nothing is played or said.",
)];

input!(Look {
    /// The server, such as freechess.org. Default: FICS.
    address: Option<String>,
    /// How many seconds to stay, 1 to 120. Default: 5.
    seconds: Option<u32>,
    /// Whether to follow the best blitz game.
    watch: Option<bool>,
});

fn look(input: Look) -> Result<Value, String> {
    let seconds = input.seconds.unwrap_or(5);
    if !(1..=120).contains(&seconds) {
        return Err("field 'seconds': has to be 1 to 120".to_owned());
    }
    let address = input.address.unwrap_or_else(|| FICS.to_owned());
    let (told, news) = mpsc::channel();
    let visit = mujrim_ics::visit(&address, Guest::default(), move |one| {
        told.send(one).is_ok()
    });
    let (mut name, mut seeks, mut game) = (None, Vec::new(), None);
    let mut until = Instant::now() + PATIENCE;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        match news.recv_timeout(left) {
            Ok(News::Inside(guest)) => {
                name = Some(guest);
                until = Instant::now() + Duration::from_secs(u64::from(seconds));
                if input.watch == Some(true) {
                    visit.say("observe /b");
                }
            }
            Ok(News::Seeks(now)) => seeks = now,
            Ok(News::Game(now)) => game = Some(now),
            Ok(News::Over(trouble)) => return Err(trouble.to_string()),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let Some(name) = name else {
        return Err(Trouble::Silent.to_string());
    };
    visit.say("quit");
    Ok(json!({
        "server": servers::host(&address),
        "guest": name,
        "looking_for_a_game": seeks.iter().map(seek_json).collect::<Vec<_>>(),
        "game": game.as_deref().map(game_json),
    }))
}

fn seek_json(seek: &Seek) -> Value {
    json!({
        "name": seek.name,
        "rating": seek.rating,
        "computer": seek.computer,
        "terms": servers::seek_text(seek),
        "app_can_play_it": servers::can_play(seek),
    })
}

fn game_json(game: &Game) -> Value {
    json!({
        "white": servers::player_text(&game.white),
        "black": servers::player_text(&game.black),
        "terms": servers::game_text(game),
        "from": game.start,
        "moves": game.moves,
        "position": game.board().to_fen(),
        "ending": servers::ending_text(game),
    })
}

#[cfg(test)]
mod tests {
    use mujrim_ics::server::Server;
    use serde_json::json;

    use crate::agent::tests::{call, refused};

    #[test]
    fn a_guest_sees_who_looks_for_a_game() {
        let server = Server::start();
        let address = server.address();
        let speaker = std::thread::spawn(move || {
            server.wait_for("observe /b");
            server.say("<s> 3 w=Bob ti=02 rt=2421  t=30 i=5 r=u tp=standard c=? rr=0-9999 a=t f=t");
            server.wait_for("quit");
        });
        let seen = call(
            "app.servers.look",
            json!({ "address": address, "seconds": 1, "watch": true }),
        );
        speaker.join().expect("the server");
        assert_eq!(seen["guest"], "GuestABCD");
        assert_eq!(seen["looking_for_a_game"][0]["name"], "Bob");
        assert_eq!(
            seen["looking_for_a_game"][0]["terms"],
            "Casual · standard · 30+5"
        );
        assert!(seen["game"].is_null());
    }

    #[test]
    fn an_empty_address_and_a_long_stay_are_refused() {
        let nobody = json!({ "address": "127.0.0.1:9" });
        assert!(refused("app.servers.look", nobody).contains("could not be reached"));
        let long = json!({ "seconds": 1000 });
        assert!(refused("app.servers.look", long).contains("1 to 120"));
    }
}
