//! Bots that play like a person.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use super::input::{Nothing, input, tool};
use super::players::{Place, account};
use super::{Tool, progress, unconfirmed};
use crate::app_core::likeness::{self, Double};
use crate::app_core::players::{self, Account, hosts};
use crate::app_core::settings::AppSettings;

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.bots.list",
        Nothing,
        list,
        "List the bots that play like a person. Each is an engine for every other tool, by its \
         name or the path given here.",
    ),
    tool!(
        "app.bots.make",
        Make,
        make,
        "Make a bot that plays like somebody, from their games that app.players.fetch has \
         brought here, or make it again from the newer ones. It plays their openings, repeats \
         their mistakes and chooses elsewhere as they would. In bullet, blitz, rapid and classical \
         games it plays as they do there, by the clock of the game. Takes a minute or a few. \
         Returns how often it guesses their move in games it has not seen, for each speed.",
    ),
    tool!(
        "app.bots.picture",
        PictureOf,
        picture,
        "Give a bot another picture: a PNG, JPEG or WebP file, or the one of the account it \
         learned from, which it has from the start. On Lichess that is the icon beside the name, \
         unless the profile links to an account on Chess.com.",
    ),
    tool!(
        "app.bots.delete",
        Delete,
        delete,
        "Delete a bot. Needs \"confirm\": true.",
    ),
];

input!(Make {
    /// Where they play.
    site: Place,
    /// Their username there.
    name: String,
});

input!(PictureOf {
    /// The name of the bot, as app.bots.list gives it.
    name: String,
    /// The path of the picture. Without one the picture of the account is fetched.
    file: Option<String>,
});

input!(Delete {
    /// The name of the bot, as app.bots.list gives it.
    name: String,
    /// Has to be true for it to be deleted.
    confirm: Option<bool>,
});

fn told(double: &Double) -> Value {
    json!({
        "name": double.name(),
        "engine": double.path(),
        "plays_like": { "site": double.account.site.label(), "name": double.account.name },
        "made": double.made,
        "picture": { "from": double.picture, "file": double.portrait().map(|_| double.picture_file()) },
        "alike": double.alike,
        "speeds": double.speeds,
        "about": double.about(),
    })
}

fn list(_: Nothing) -> Result<Value, String> {
    let all = likeness::list();
    Ok(json!({ "bots": all.iter().map(told).collect::<Vec<_>>() }))
}

fn make(input: Make) -> Result<Value, String> {
    let account = account(input.site, &input.name)?;
    let engine = likeness::teacher()?;
    let stop = AtomicBool::new(false);
    let double = likeness::make(&engine, &account, &stop, |part| {
        progress(&json!({ "done": (part * 100.0).round() / 100.0 }));
    })?;
    likeness::look_for_pictures(&hosts(), &own_accounts(), &stop);
    find(double.name()).map(|double| told(&double))
}

/// The accounts of the person here.
fn own_accounts() -> Vec<Account> {
    players::own_accounts(&AppSettings::load().accounts)
}

fn find(name: &str) -> Result<Double, String> {
    likeness::list()
        .into_iter()
        .find(|double| double.name().eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| format!("there is no bot '{name}'"))
}

fn picture(input: PictureOf) -> Result<Value, String> {
    let double = find(&input.name)?;
    if let Some(file) = input.file {
        likeness::choose_picture(&double.file, Path::new(&file))?;
    } else {
        let stop = AtomicBool::new(false);
        likeness::use_account_picture(&hosts(), &double.file, &own_accounts(), &stop)?;
    }
    find(&input.name).map(|double| told(&double))
}

fn delete(input: Delete) -> Result<Value, String> {
    let found = find(&input.name)?;
    if input.confirm != Some(true) {
        return Ok(unconfirmed("would_delete", &told(&found)));
    }
    likeness::delete(&found.file)?;
    Ok(json!({ "done": true }))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};
    use crate::app_core::likeness::tests::TEACHER;
    use crate::app_core::players::tests::{ada, game, keep};
    use crate::app_core::portrait::tests::plain;
    use crate::app_core::storage::test_support::script;

    #[test]
    fn bots_are_listed_and_deleted_after_a_yes() {
        assert_eq!(call("app.bots.list", json!({}))["bots"], json!([]));
        keep(&[game(1, true)]);
        let teacher = script("teacher", TEACHER);
        likeness::make(&teacher, &ada(), &AtomicBool::new(false), |_| {}).expect("a bot");
        let bot = &call("app.bots.list", json!({}))["bots"][0];
        assert_eq!(bot["name"], "Like Ada");
        assert_eq!(bot["plays_like"]["site"], "Lichess");
        assert_eq!(bot["speeds"][0]["speed"], "blitz");
        assert_eq!(bot["speeds"][0]["rating"], 1500);
        assert_eq!(bot["picture"], json!({ "from": "unknown", "file": null }));
        let away = refused("app.bots.picture", json!({ "name": "Like Ada" }));
        assert!(away.contains("could not be reached"), "{away}");
        let file = likeness::list()[0].path().with_file_name("chosen.png");
        std::fs::write(&file, plain(30, 30, [200, 0, 0])).expect("a picture");
        let chosen = json!({ "name": "like ada", "file": file });
        let bot = call("app.bots.picture", chosen);
        assert_eq!(bot["picture"]["from"], "own");
        assert!(bot["picture"]["file"].is_string());
        let name = json!({ "name": "like ada" });
        let asked = call("app.bots.delete", name);
        assert_eq!(asked["would_delete"]["name"], "Like Ada");
        call(
            "app.bots.delete",
            json!({ "name": "like ada", "confirm": true }),
        );
        assert!(refused("app.bots.delete", json!({ "name": "Like Ada" })).contains("no bot"));
    }
}
