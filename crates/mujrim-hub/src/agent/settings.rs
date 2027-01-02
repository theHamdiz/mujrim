//! The settings of the app and the names a person uses elsewhere.

use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value, json};

use super::Tool;
use super::input::{Field, Nothing, input, tool};
use crate::app_core::arrows::{ArrowColor, ArrowShape, ArrowSize};
use crate::app_core::audio::SoundTheme;
use crate::app_core::backdrop::{self, Blur, Place, STRENGTH, Scene};
use crate::app_core::board_look::{BoardFrame, DESIGNS, GROUND_PERCENT, Ground, Material};
use crate::app_core::engine::{self, GameMode, NO_DEPTH_LIMIT};
use crate::app_core::feature::Feature;
use crate::app_core::hub::clamp_cfg_time;
use crate::app_core::installed::Installed;
use crate::app_core::logic;
use crate::app_core::music::Tune;
use crate::app_core::palette::BoardTheme;
use crate::app_core::pieces::PieceSet;
use crate::app_core::play_clock::PlayTime;
use crate::app_core::review::Pace;
use crate::app_core::settings::{
    AfterMiss, AppSettings, Appearance, CaptureAnimStyle, CoordPosition, InterfaceSize,
    PUZZLE_TRIES, PieceAnimStyle, RepertoireTab, ReviewTab, StudyTab,
};
use crate::app_core::tournament_setup::{SavedSetup, TimeControlPreset};

/// The mark by which the app knows for which look its settings were made.
const KEPT_BY_THE_APP: &str = "look";

pub const TOOLS: &[Tool] = &[
    tool!(
        "app.settings.read",
        Read,
        read,
        "Return the settings of the app, all of them or those named in `keys`.",
    ),
    tool!(
        "app.settings.write",
        Write,
        write,
        "Change settings and return them as they were saved. An open window does not see the \
         change and saves its own settings over it, so close the app first.",
    ),
    tool!(
        "app.settings.choices",
        Nothing,
        choices,
        "Return the values each setting can have, with what they mean.",
    ),
    tool!(
        "app.look.boards",
        Nothing,
        boards,
        "List the boards that are ready to use, and say which one is in use.",
    ),
    tool!(
        "app.look.use_board",
        UseBoard,
        use_board,
        "Set up one of the ready boards: its colours, material and frame.",
    ),
    tool!(
        "app.look.picture",
        OwnPicture,
        own_picture,
        "Put a PNG, JPEG or WebP picture behind the app or behind the squares of the board. The \
         app keeps a small copy. Without \"confirm\": true it does not replace an earlier one.",
    ),
    tool!(
        "app.accounts.read",
        Nothing,
        read_accounts,
        "Return the usernames of the person on other chess sites.",
    ),
    tool!(
        "app.accounts.write",
        Accounts,
        write_accounts,
        "Change usernames on other chess sites. An empty text removes one.",
    ),
];

input!(Read {
    /// Names of settings, such as "board_theme" or "engine". Default: all.
    keys: Option<Vec<String>>,
});

input!(Write {
    /// The settings to change, by name. Settings with parts, such as "engine", take only the
    /// parts that change.
    values: Map<String, Value>,
});

input!(UseBoard {
    /// Its name, as `app.look.boards` gives it.
    name: String,
});

impl Field for Place {
    fn schema() -> Value {
        json!({ "type": "string", "enum": ["app", "board"] })
    }
}

input!(OwnPicture {
    /// The file with the picture.
    path: String,
    /// Where it is seen.
    place: Place,
    /// Replace the picture that is there.
    confirm: Option<bool>,
});

input!(Accounts {
    /// Username on lichess.org.
    lichess: Option<String>,
    /// Username on chess.com.
    chess_com: Option<String>,
});

fn as_object(settings: &AppSettings) -> Result<Map<String, Value>, String> {
    match serde_json::to_value(settings) {
        Ok(Value::Object(values)) => Ok(values),
        Ok(_) => Err("the settings are not an object".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

fn unknown(name: &str) -> String {
    format!("unknown setting '{name}'")
}

fn read(input: Read) -> Result<Value, String> {
    let mut all = as_object(&AppSettings::load())?;
    all.remove(KEPT_BY_THE_APP);
    let chosen = match input.keys {
        None => all,
        Some(keys) => keys
            .into_iter()
            .map(|key| {
                let value = all.get(&key).cloned().ok_or_else(|| unknown(&key))?;
                Ok((key, value))
            })
            .collect::<Result<_, String>>()?,
    };
    Ok(json!({ "path": super::text_of(&AppSettings::config_path()), "settings": chosen }))
}

/// Puts `new` in the place of `old`. In an object only the named parts change.
fn merge(name: &str, old: &mut Value, new: Value) -> Result<(), String> {
    match (old, new) {
        (Value::Object(old), Value::Object(new)) => {
            for (key, value) in new {
                let name = format!("{name}.{key}");
                merge(
                    &name,
                    old.get_mut(&key).ok_or_else(|| unknown(&name))?,
                    value,
                )?;
            }
        }
        (old, new) => *old = new,
    }
    Ok(())
}

/// The settings with the new values in them, checked one by one so that an error names its value.
fn with_values(
    settings: AppSettings,
    values: Map<String, Value>,
) -> Result<(AppSettings, Vec<String>), String> {
    let (mut settings, mut changed) = (settings, Vec::new());
    for (key, value) in values {
        if key == KEPT_BY_THE_APP {
            return Err(format!("the setting '{key}' is kept by the app"));
        }
        let mut all = as_object(&settings)?;
        let old = all.get_mut(&key).ok_or_else(|| unknown(&key))?;
        // An event that was never set up has no parts yet.
        if value.get("event_setup").is_some_and(Value::is_object)
            && let Some(event @ Value::Null) = old.get_mut("event_setup")
        {
            *event =
                serde_json::to_value(SavedSetup::default()).map_err(|error| error.to_string())?;
        }
        merge(&key, old, value)?;
        settings = serde_json::from_value(Value::Object(all))
            .map_err(|error| format!("setting '{key}': {error}"))?;
        changed.push(key);
    }
    settings.engine = settings.engine.within_limits();
    settings.bgm_volume = settings.bgm_volume.clamp(0, 100);
    settings.puzzle_tries = settings.puzzle_tries.clamp(PUZZLE_TRIES.0, PUZZLE_TRIES.1);
    Ok((settings, changed))
}

fn write(input: Write) -> Result<Value, String> {
    let (settings, changed) = with_values(AppSettings::load(), input.values)?;
    settings.try_save()?;
    read(Read {
        keys: Some(changed),
    })
}

/// The values of an enumeration with their names in the app.
fn named<T: Serialize + std::fmt::Display>(all: &[T]) -> Value {
    all.iter()
        .map(|one| json!({ "value": one, "name": one.to_string() }))
        .collect()
}

/// The same for settings that hold a place in a list.
fn by_place<T: std::fmt::Display>(all: &[T]) -> Value {
    all.iter()
        .enumerate()
        .map(|(place, one)| json!({ "value": place, "name": one.to_string() }))
        .collect()
}

fn choices(_: Nothing) -> Result<Value, String> {
    let installed = Installed::find();
    let engines = installed
        .engines
        .iter()
        .map(|engine| json!({ "value": engine.path, "name": engine.name }))
        .collect::<Vec<_>>();
    let eval_bar = logic::eval_bar_engine_choices(&installed)
        .into_iter()
        .map(|choice| json!({ "value": choice.id, "name": choice.label }))
        .collect::<Vec<_>>();
    let modes =
        GameMode::ALL.map(|mode| json!({ "value": mode.encode(), "name": mode.to_string() }));
    let clocks =
        TimeControlPreset::ALL.map(|time| json!({ "value": time.key(), "name": time.label() }));
    Ok(json!({
        "board_theme": named(&BoardTheme::ALL),
        "appearance": named(&Appearance::ALL),
        "backdrop": {
            "scene": named(&Scene::ALL),
            "strength": { "minimum": STRENGTH.0, "maximum": STRENGTH.1 },
            "blur": named(&Blur::ALL),
        },
        "board": {
            "material": named(Material::ALL),
            "frame": named(BoardFrame::ALL),
            "ground": named(Ground::ALL),
            "ground_percent": { "minimum": GROUND_PERCENT.0, "maximum": GROUND_PERCENT.1 },
        },
        "piece_set": named(&PieceSet::ALL),
        "hidden": {
            "parts": Feature::ALL.map(|part| {
                json!({ "value": part, "name": part.label(), "where": part.area().label() })
            }).to_vec(),
            "note": "A list of the parts that are not shown.",
        },
        "tune": named(&Tune::ALL),
        "sound_theme": named(&SoundTheme::ALL),
        "capture_anim_style": named(&CaptureAnimStyle::ALL),
        "piece_anim_style": named(&PieceAnimStyle::ALL),
        "coord_position": named(&CoordPosition::ALL),
        "arrow_shape": named(&ArrowShape::ALL),
        "arrow_color": named(&ArrowColor::ALL),
        "arrow_size": named(&ArrowSize::ALL),
        "interface_size": named(&InterfaceSize::ALL),
        "study_tab": named(&StudyTab::ALL),
        "repertoire_tab": named(&RepertoireTab::ALL),
        "review_tab": named(&ReviewTab::ALL),
        "play_time": named(&PlayTime::ALL),
        "eval_bar_engine": eval_bar,
        "analysis_engines": engines,
        "after_miss": named(&AfterMiss::ALL),
        "puzzle_tries": {
            "minimum": PUZZLE_TRIES.0,
            "maximum": PUZZLE_TRIES.1,
            "note": "Tries at a puzzle before its answer is shown, if after_miss is TryAgain.",
        },
        "bgm_volume": { "minimum": 0, "maximum": 100 },
        "engine": {
            "hash_mb": { "minimum": 1, "maximum": engine::max_hash_mb() },
            "threads": { "minimum": 1, "maximum": engine::max_threads() },
            "max_depth": {
                "minimum": 1,
                "maximum": NO_DEPTH_LIMIT,
                "note": "The highest value stands for no limit.",
            },
            "time_per_move": {
                "minimum": clamp_cfg_time(i32::MIN),
                "maximum": clamp_cfg_time(i32::MAX),
                "note": "Seconds.",
            },
        },
        "last": {
            "mode": modes,
            "event_format": by_place(&crate::app_core::choices::FORMATS),
            "review_pace": by_place(&Pace::ALL),
            "event_setup": { "time_control": clocks },
        },
    }))
}

fn boards(_: Nothing) -> Result<Value, String> {
    let look = AppSettings::load().board;
    let boards = DESIGNS
        .iter()
        .map(|design| json!({ "name": design.name, "in_use": design.is(&look) }))
        .collect::<Vec<_>>();
    Ok(json!({ "boards": boards }))
}

fn use_board(input: UseBoard) -> Result<Value, String> {
    let design = DESIGNS
        .iter()
        .find(|design| design.name.eq_ignore_ascii_case(input.name.trim()))
        .ok_or_else(|| format!("there is no board '{}'", input.name))?;
    let mut settings = AppSettings::load();
    design.apply(&mut settings.board);
    settings.try_save()?;
    Ok(json!({ "name": design.name, "board": settings.board }))
}

fn own_picture(input: OwnPicture) -> Result<Value, String> {
    let file = input.place.file();
    if file.exists() && input.confirm != Some(true) {
        let earlier = json!(super::text_of(&file));
        return Ok(super::unconfirmed("would_replace", &earlier));
    }
    backdrop::keep(Path::new(&input.path), input.place)?;
    let mut settings = AppSettings::load();
    input.place.show(&mut settings);
    settings.try_save()?;
    Ok(json!({ "done": true, "kept_as": super::text_of(&file) }))
}

fn read_accounts(_: Nothing) -> Result<Value, String> {
    serde_json::to_value(AppSettings::load().accounts).map_err(|error| error.to_string())
}

fn write_accounts(input: Accounts) -> Result<Value, String> {
    let mut settings = AppSettings::load();
    let accounts = &mut settings.accounts;
    for (name, new) in [
        (&mut accounts.lichess, input.lichess),
        (&mut accounts.chess_com, input.chess_com),
    ] {
        if let Some(new) = new {
            new.trim().clone_into(name);
        }
    }
    settings.try_save()?;
    read_accounts(Nothing {})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::{call, refused};

    #[test]
    fn settings_are_changed_by_name_and_come_back_as_saved() {
        let saved = call(
            "app.settings.write",
            json!({ "values": {
                "board_theme": "Emerald",
                "engine": { "threads": 1_000_000, "time_per_move": 7 },
            } }),
        );
        assert_eq!(saved["settings"]["board_theme"], "Emerald");
        assert_eq!(saved["settings"]["engine"]["time_per_move"], 7);
        assert_eq!(
            saved["settings"]["engine"]["threads"],
            engine::max_threads(),
            "no more than there are"
        );
        assert_eq!(saved["settings"]["engine"]["hash_mb"], 64, "left alone");
        let settings = AppSettings::load();
        assert_eq!(settings.board_theme, BoardTheme::Emerald);
        assert_eq!(settings.engine.time_per_move, 7);
    }

    #[test]
    fn a_wrong_setting_is_named_and_nothing_is_saved() {
        for (values, named) in [
            (json!({ "bord_theme": "Emerald" }), "'bord_theme'"),
            (json!({ "engine": { "thread": 2 } }), "'engine.thread'"),
            (
                json!({ "sfx_on": false, "board_theme": "Mud" }),
                "'board_theme'",
            ),
            (json!({ "look": 1 }), "'look'"),
        ] {
            let error = refused("app.settings.write", json!({ "values": values }));
            assert!(error.contains(named), "{error}");
        }
        assert!(!AppSettings::config_path().exists());
        assert!(refused("app.settings.read", json!({ "keys": ["nothing"] })).contains("nothing"));
    }

    #[test]
    fn the_parts_of_an_event_can_be_set_before_there_was_one() {
        let event = json!({ "last": { "event_setup": { "concurrency": 2 } } });
        call("app.settings.write", json!({ "values": event }));
        let setup = AppSettings::load().last.event_setup.expect("a setup");
        assert_eq!((setup.concurrency, setup.adjudicate), (2, true));
    }

    #[test]
    fn every_offered_value_can_be_written() {
        let offered = call("app.settings.choices", json!({}));
        for (key, values) in offered.as_object().expect("settings") {
            let Some(values) = values.as_array().filter(|_| key != "analysis_engines") else {
                continue;
            };
            assert!(!values.is_empty(), "{key}");
            for value in values {
                let wanted = json!({ key: value["value"] });
                let saved = call("app.settings.write", json!({ "values": wanted }));
                assert_eq!(saved["settings"], wanted);
            }
        }
    }

    #[test]
    fn parts_of_the_app_are_hidden_by_their_names() {
        let wanted = json!({ "hidden": ["Lichess", "Outcome"] });
        let saved = call("app.settings.write", json!({ "values": wanted }));
        assert_eq!(saved["settings"], wanted);
        let wrong = json!({ "values": { "hidden": ["Kitchen"] } });
        assert!(refused("app.settings.write", wrong).contains("Kitchen"));
    }

    #[test]
    fn a_ready_board_is_used_by_its_name() {
        let now = call("app.look.use_board", json!({ "name": "carrara" }));
        assert_eq!(now["board"]["material"], "Marble");
        let all = call("app.look.boards", json!({}));
        let used = all["boards"].as_array().expect("boards").iter();
        let used = used.filter(|board| board["in_use"] == true);
        assert_eq!(
            used.map(|board| &board["name"]).collect::<Vec<_>>(),
            ["Carrara"]
        );
        assert!(refused("app.look.use_board", json!({ "name": "Mud" })).contains("Mud"));
    }

    #[test]
    fn a_picture_is_kept_and_replaced_only_when_confirmed() {
        let folder = crate::app_core::storage::data_dir();
        std::fs::create_dir_all(&folder).expect("a folder");
        let path = folder.join("mine.png");
        image::RgbImage::new(30, 20).save(&path).expect("a picture");
        let mut input = json!({ "path": path, "place": "board" });
        assert_eq!(call("app.look.picture", input.clone())["done"], true);
        assert_eq!(AppSettings::load().board.ground, Ground::Own);
        let again = call("app.look.picture", input.clone());
        assert_eq!(again["done"], false);
        input["confirm"] = json!(true);
        assert_eq!(call("app.look.picture", input)["done"], true);
        assert_eq!(AppSettings::load().board.ground_edition, 2);
    }

    #[test]
    fn usernames_are_kept_one_by_one() {
        call("app.accounts.write", json!({ "lichess": " fork " }));
        let names = call("app.accounts.write", json!({ "chess_com": "pin" }));
        assert_eq!(names, json!({ "lichess": "fork", "chess_com": "pin" }));
        assert_eq!(call("app.accounts.read", json!({})), names);
    }
}
