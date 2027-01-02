//! Accounts on Lichess, and bots that play there. No tool moves for a person: Lichess forbids it.

use std::sync::Arc;
use std::time::Duration;

use mujrim_lichess::{Account, Login, Stopping};
use serde_json::{Value, json};

use super::input::{Nothing, choice, input, tool};
use super::{Tool, engines, progress, unconfirmed};
use crate::app_core::lichess::{self, BotNews, BotPlan, MOST_BOT_GAMES, Role};
use crate::app_core::settings::AppSettings;
use crate::app_core::{background, browser};

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.lichess.accounts",
        Nothing,
        accounts,
        "List the accounts on Lichess that are signed in on this computer. Their keys are never \
         shown.",
    ),
    tool!(
        "app.lichess.sign_in",
        SignIn,
        sign_in,
        "Open the page of Lichess in the browser where the person allows the app to use an \
         account, and wait for the answer. The address is written to the standard error.",
    ),
    tool!(
        "app.lichess.sign_out",
        SignOut,
        sign_out,
        "Take an account from this computer and give its key back to Lichess. Needs \
         \"confirm\": true.",
    ),
    tool!(
        "app.lichess.become_bot",
        SignOut,
        become_bot,
        "Make a bot of an account that has never played a game. This cannot be undone: nobody \
         can play with the account as a person again. Needs \"confirm\": true.",
    ),
    tool!(
        "app.lichess.run_bot",
        RunBot,
        run_bot,
        "Let a bot account play on Lichess with an engine until it has played so many games or \
         the time is over. What is left out is as in the window. What happens is written to the \
         standard error.",
    ),
];

choice!(Use {
    Person = "person",
    Bot = "bot",
});

input!(SignIn {
    /// What the account is for: to play yourself, or to let an engine play.
    role: Use,
});

input!(SignOut {
    /// The name of the account.
    name: String,
    /// Has to be true for it to happen.
    confirm: Option<bool>,
});

input!(RunBot {
    /// The name of the bot account.
    name: String,
    /// Name, file name or path of the engine.
    engine: Option<String>,
    /// How many games it plays. Default: no limit.
    games: Option<usize>,
    /// How long it takes new games. Default: no limit.
    minutes: Option<u32>,
    /// How many games go on at a time, at most 8.
    at_once: Option<i32>,
    /// Whether it plays rated games.
    rated: Option<bool>,
    /// Whether it plays people.
    people: Option<bool>,
    /// Whether it plays other bots.
    bots: Option<bool>,
    /// Whether it challenges other bots when it has nothing to do.
    seeks: Option<bool>,
});

fn account_json(account: &Account) -> Value {
    json!({
        "name": account.name,
        "is_bot": account.is_bot,
        "can_play_as_person": Role::Person.has(account),
        "can_play_as_bot": Role::Bot.has(account) && account.is_bot,
        "signed_out": account.has_ended(),
    })
}

fn account(name: &str) -> Result<Account, String> {
    let found = lichess::keyring().find(name);
    found.map_err(|error| error.to_string())?.ok_or_else(|| {
        format!("field 'name': {name} is not signed in here. Call app.lichess.sign_in first")
    })
}

fn accounts(_: Nothing) -> Result<Value, String> {
    let accounts = lichess::keyring().accounts();
    let accounts = accounts.map_err(|error| error.to_string())?;
    Ok(json!({ "accounts": accounts.iter().map(account_json).collect::<Vec<_>>() }))
}

fn sign_in(input: SignIn) -> Result<Value, String> {
    let role = match input.role {
        Use::Person => Role::Person,
        Use::Bot => Role::Bot,
    };
    let words = |error: mujrim_lichess::Error| error.to_string();
    let login = Login::begin(&lichess::site(), &role.scopes(), None).map_err(words)?;
    progress(&json!({ "open_in_browser": login.address() }));
    // The address is there for a computer without a browser.
    let _ = browser::open(login.address());
    let account = login
        .wait(lichess::SIGN_IN_TIME, Arc::default())
        .map_err(words)?;
    lichess::keyring().put(&account).map_err(words)?;
    Ok(json!({ "signed_in": account_json(&account) }))
}

fn sign_out(input: SignOut) -> Result<Value, String> {
    let account = account(&input.name)?;
    if input.confirm != Some(true) {
        return Ok(unconfirmed("would_sign_out", &json!(account.name)));
    }
    lichess::sign_out(&lichess::site(), &account.id).map_err(|error| error.to_string())?;
    Ok(json!({ "done": true }))
}

fn become_bot(input: SignOut) -> Result<Value, String> {
    let account = account(&input.name)?;
    if account.is_bot {
        return Err(format!("{} is a bot already", account.name));
    }
    if input.confirm != Some(true) {
        return Ok(unconfirmed(
            "would_become_a_bot_forever",
            &json!(account.name),
        ));
    }
    let bot = lichess::become_bot(&lichess::site(), &account).map_err(|error| error.to_string())?;
    Ok(json!({ "done": true, "account": account_json(&bot) }))
}

fn run_bot(input: RunBot) -> Result<Value, String> {
    let account = account(&input.name)?;
    if !account.is_bot {
        return Err(format!(
            "{} is no bot account. app.lichess.become_bot makes one of it",
            account.name
        ));
    }
    let known = AppSettings::load().last.lichess_bots;
    let known = known.into_iter().find(|plan| plan.account == account.id);
    let mut plan = known.unwrap_or_else(|| BotPlan::of(&account.id));
    if let Some(engine) = &input.engine {
        plan.engine = engines::player(&engines::find(engine)?, None)?.encode();
    }
    if let Some(games) = input.at_once {
        if !(1..=MOST_BOT_GAMES).contains(&games) {
            return Err(format!("field 'at_once': has to be 1 to {MOST_BOT_GAMES}"));
        }
        plan.at_once = games;
    }
    plan.rated = input.rated.unwrap_or(plan.rated);
    plan.people = input.people.unwrap_or(plan.people);
    plan.bots = input.bots.unwrap_or(plan.bots);
    plan.seeks = input.seeks.unwrap_or(plan.seeks);

    let (mut brake, mut played, mut failed) = (None, Vec::new(), None);
    lichess::run_bot(&lichess::site(), &account, &plan, |news| match news {
        BotNews::Running(stop) => {
            if let Some(minutes) = input.minutes {
                let stop = stop.clone();
                background::beside("lichess bot", move || {
                    std::thread::sleep(Duration::from_secs(60 * u64::from(minutes)));
                    stop.stop(Stopping::AfterGames);
                });
            }
            brake = Some(stop);
        }
        BotNews::Game(game) if game.is_over() => {
            played.push(json!({
                "game": format!("https://lichess.org/{}", game.id),
                "opponent": game.opponent().map(lichess::player_text),
                "result": lichess::result(&game),
            }));
            if input.games.is_some_and(|most| played.len() >= most)
                && let Some(brake) = &brake
            {
                brake.stop(Stopping::AfterGames);
            }
        }
        BotNews::Game(_) => {}
        BotNews::Said(text) => progress(&json!({ "said": text })),
        BotNews::Over(trouble) => failed = trouble,
    });
    match failed {
        Some(trouble) => Err(trouble),
        None => Ok(json!({ "games": played })),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::agent::tests::{call, refused};
    use crate::app_core::lichess::tests::account as lichess_account;
    use crate::app_core::lichess::{Role, keyring};

    #[test]
    fn accounts_are_listed_without_their_keys() {
        for (name, role) in [("Ada", Role::Person), ("Robo", Role::Bot)] {
            keyring().put(&lichess_account(name, role)).expect("kept");
        }
        let all = call("app.lichess.accounts", json!({}));
        assert_eq!(all["accounts"][0]["name"], "Ada");
        assert_eq!(all["accounts"][0]["can_play_as_bot"], false);
        assert_eq!(all["accounts"][1]["can_play_as_bot"], true);
        assert!(!all.to_string().contains("lio_"));
    }

    #[test]
    fn what_cannot_be_undone_waits_for_a_yes() {
        let nobody = json!({ "name": "Ada" });
        assert!(refused("app.lichess.sign_out", nobody).contains("app.lichess.sign_in"));
        keyring()
            .put(&lichess_account("Ada", Role::Person))
            .expect("kept");
        for tool in ["app.lichess.sign_out", "app.lichess.become_bot"] {
            assert_eq!(call(tool, json!({ "name": "ada" }))["done"], false);
        }
        assert!(keyring().find("Ada").expect("read").is_some());
        let person = refused("app.lichess.run_bot", json!({ "name": "Ada" }));
        assert!(person.contains("no bot account"));
    }

    #[test]
    fn a_bot_needs_an_engine() {
        keyring()
            .put(&lichess_account("Robo", Role::Bot))
            .expect("kept");
        let many = json!({ "name": "Robo", "at_once": 99 });
        assert!(refused("app.lichess.run_bot", many).contains("'at_once'"));
        let none = refused("app.lichess.run_bot", json!({ "name": "Robo" }));
        assert!(none.contains("engine"), "{none}");
    }
}
