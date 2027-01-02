//! Lists of players, and what those on a list play in a position.

use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};
use updater::games::Hosts;

use super::input::{self, Field, Nothing, input, tool};
use super::players::{HowMany, record_json};
use super::position::Line;
use super::{Tool, progress, unconfirmed};
use crate::app_core::player_lists::{self, Member, PlayerList};
use crate::app_core::players;

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.lists.list",
        Nothing,
        list,
        "List the saved lists of players, with their usernames on Lichess and Chess.com.",
    ),
    tool!(
        "app.lists.save",
        Save,
        save,
        "Save a list of players. A list that exists is only replaced with \"confirm\": true. \
         Call app.lists.fetch for their games afterwards.",
    ),
    tool!(
        "app.lists.fetch",
        Fetch,
        fetch,
        "Fetch the public games of everybody on a list, or those that are new. Without \
         \"confirm\": true it only returns whose games would be fetched. The same call \
         continues an interrupted one. Progress is written to the standard error.",
    ),
    tool!(
        "app.lists.play",
        Play,
        play,
        "Return what each player on a list plays in a position, with the results of their games.",
    ),
    tool!(
        "app.lists.delete",
        Delete,
        delete,
        "Delete a list of players. Their games stay. Needs \"confirm\": true.",
    ),
];

input!(Entry {
    /// The name to show. Default: the username.
    name: Option<String>,
    /// The username on Lichess.
    lichess: Option<String>,
    /// The username on Chess.com.
    chess_com: Option<String>,
});

impl Field for Entry {
    fn schema() -> Value {
        input::schema_of::<Self>()
    }
}

input!(Save {
    /// The name of the list.
    name: String,
    /// The players, each with at least one username.
    players: Vec<Entry>,
    /// Replace the list of this name.
    confirm: Option<bool>,
});

input!(Fetch {
    /// The name of the list.
    name: String,
    /// The newest games of each account, at most this many. Default: 500.
    amount: Option<HowMany>,
    /// Has to be true for the fetch to start.
    confirm: Option<bool>,
});

input!(Play {
    /// The name of the list.
    name: String,
    /// The position, as FEN. Default: the start of the game.
    fen: Option<String>,
    /// Moves from there, in UCI or SAN.
    moves: Option<Vec<String>>,
});

input!(Delete {
    /// The name of the list.
    name: String,
    /// Has to be true for the list to be deleted.
    confirm: Option<bool>,
});

fn named(name: &str) -> Result<PlayerList, String> {
    player_lists::find(name).ok_or_else(|| format!("there is no list called {name}"))
}

fn list(_: Nothing) -> Result<Value, String> {
    Ok(json!({ "lists": player_lists::load() }))
}

fn save(input: Save) -> Result<Value, String> {
    let text = Option::unwrap_or_default;
    let list = PlayerList {
        name: input.name,
        members: input
            .players
            .into_iter()
            .map(|entry| Member {
                name: text(entry.name),
                lichess: text(entry.lichess),
                chess_com: text(entry.chess_com),
            })
            .collect(),
    }
    .checked()?;
    let before = player_lists::find(&list.name).map(|list| list.name);
    if before.is_some() && input.confirm != Some(true) {
        return Ok(unconfirmed("would_replace", &json!(list.name)));
    }
    let saved = player_lists::save(&list, before.as_deref())?;
    Ok(json!({ "done": true, "list": saved }))
}

fn fetch(input: Fetch) -> Result<Value, String> {
    let list = named(&input.name)?;
    let amount = input.amount.map_or_else(Default::default, HowMany::amount);
    let accounts = list.accounts();
    if input.confirm != Some(true) {
        let plan = accounts
            .iter()
            .map(|account| json!({ "site": account.site.label(), "name": account.name }))
            .collect::<Vec<_>>();
        let plan = json!({ "accounts": plan, "amount": amount.to_string() });
        return Ok(unconfirmed("would_fetch", &plan));
    }
    let stop = AtomicBool::new(false);
    let fetched = accounts
        .iter()
        .map(|account| {
            let tell = |games: usize| {
                if games.is_multiple_of(50) {
                    progress(&json!({ "name": account.name, "games": games }));
                }
            };
            let done = players::fetch(&Hosts::default(), account, amount, &stop, tell);
            let (games, new, error) = match done {
                Ok(done) => (done.games, done.new, None),
                Err(error) => (0, 0, Some(error)),
            };
            json!({
                "site": account.site.label(), "name": account.name,
                "games": games, "new": new, "error": error,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({ "done": true, "accounts": fetched }))
}

fn play(input: Play) -> Result<Value, String> {
    let list = named(&input.name)?;
    let line = Line::new(input.fen, &input.moves.unwrap_or_default())?;
    let counted = player_lists::count(list);
    let answers = counted.answers(&line.board);
    let players = counted
        .list
        .members
        .iter()
        .zip(&counted.games)
        .enumerate()
        .map(|(member, (who, games))| {
            let answer = answers.iter().find(|answer| answer.member == member);
            let moves = answer.map_or_else(Vec::new, |answer| {
                let habits = answer.choices.habits.iter().zip(&answer.sans);
                habits
                    .map(|(habit, san)| {
                        json!({
                            "move": san, "uci": habit.uci, "results": record_json(habit.record),
                        })
                    })
                    .collect()
            });
            json!({ "name": who.label(), "games_here": games, "plays": moves })
        })
        .collect::<Vec<_>>();
    Ok(json!({ "position": line.board.to_fen(), "players": players }))
}

fn delete(input: Delete) -> Result<Value, String> {
    let list = named(&input.name)?;
    if input.confirm != Some(true) {
        return Ok(unconfirmed("would_delete", &json!(list.name)));
    }
    player_lists::delete(&list.name)?;
    Ok(json!({ "done": true }))
}

#[cfg(test)]
mod tests {
    use crate::agent::tests::{call, refused};
    use crate::app_core::player_lists::tests::club;
    use serde_json::json;

    #[test]
    fn a_list_is_saved_asked_and_deleted() {
        let club = club();
        let players = club
            .members
            .iter()
            .map(|one| json!({ "name": one.name, "lichess": one.lichess, "chess_com": one.chess_com }))
            .collect::<Vec<_>>();
        let list = json!({ "name": "Club", "players": players });
        assert_eq!(call("app.lists.save", list.clone())["done"], true);
        let again = call("app.lists.save", list);
        assert_eq!(again["would_replace"], "Club");

        let here = call("app.lists.play", json!({ "name": "club" }));
        assert_eq!(here["players"][0]["plays"][0]["move"], "e4");
        assert_eq!(here["players"][0]["plays"][0]["results"]["games"], 2);
        assert_eq!(here["players"][2]["plays"], json!([]));
        let reply = json!({ "name": "club", "moves": ["e4"] });
        let reply = call("app.lists.play", reply);
        assert_eq!(reply["players"][0]["plays"], json!([]));

        let plan = call("app.lists.fetch", json!({ "name": "Club" }));
        assert_eq!(
            plan["would_fetch"]["accounts"].as_array().map(Vec::len),
            Some(4)
        );
        assert_eq!(
            call("app.lists.delete", json!({ "name": "Club" }))["done"],
            false
        );
        call(
            "app.lists.delete",
            json!({ "name": "Club", "confirm": true }),
        );
        assert!(refused("app.lists.play", json!({ "name": "Club" })).contains("no list"));
    }

    #[test]
    fn a_player_without_a_username_is_refused() {
        let wrong = json!({ "name": "Club", "players": [{ "name": "Ada" }] });
        assert!(refused("app.lists.save", wrong).contains("needs a username"));
        let typo = json!({ "name": "Club", "players": [{ "liches": "ada" }] });
        assert!(refused("app.lists.save", typo).contains("players"));
    }
}
