//! The command line of the app, run as other programs run it.

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{Value, json};

/// A home of its own, so that no test sees the files of the person.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("mujrim-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("a folder");
        Self(folder)
    }

    fn agent(&self, arguments: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_mujrim-hub"));
        for name in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
            command.env(name, &self.0);
        }
        for (name, folder) in [
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
        ] {
            command.env(name, self.0.join(folder));
        }
        command
            // Without a display a window would be an error.
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .current_dir(&self.0)
            .arg("agent")
            .args(arguments)
            .output()
            .expect("the app runs")
    }

    fn answer(&self, arguments: &[&str]) -> Value {
        let output = self.agent(arguments);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).expect("one JSON object")
    }

    #[cfg(not(windows))]
    fn has_file(&self, name: &str) -> bool {
        fn within(folder: &std::path::Path, name: &str) -> bool {
            std::fs::read_dir(folder)
                .into_iter()
                .flatten()
                .flatten()
                .any(|entry| entry.file_name() == name || within(&entry.path(), name))
        }
        within(&self.0, name)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn tools_are_listed_described_and_called() {
    let home = Home::new("agent");
    let list = home.answer(&["list"]);
    let tools = list["tools"].as_array().expect("tools");
    let position = tools
        .iter()
        .find(|tool| tool["name"] == "app.position.describe")
        .expect("the tool");
    assert_eq!(position["domain"], "app");
    let described = home.answer(&["describe", "app.position.describe", "--pretty"]);
    assert_eq!(described["tool"], *position);

    let input = json!({ "moves": ["e4", "e5"] }).to_string();
    let called = home.answer(&["call", "app.position.describe", "--input", &input]);
    assert_eq!(called["tool"], "app.position.describe");
    assert_eq!(called["result"]["side_to_move"], "white");
}

// Windows names the folders of a person itself, so there it would change their real settings.
#[cfg(not(windows))]
#[test]
fn what_is_written_is_there_for_the_next_call() {
    let home = Home::new("agent-writes");
    let input = json!({ "values": { "player_name": "Ada" } }).to_string();
    home.answer(&["call", "app.settings.write", "--input", &input]);
    assert!(home.has_file("settings.toml"));
    let keys = json!({ "keys": ["player_name"] }).to_string();
    let read = home.answer(&["call", "app.settings.read", "--input", &keys]);
    assert!(read["result"].to_string().contains("Ada"), "{read}");
}

#[test]
fn errors_go_to_the_standard_error() {
    let home = Home::new("agent-errors");
    for arguments in [
        &["call", "app.none"][..],
        &["call", "app.position.describe", "--input", r#"{"move":[]}"#],
        &[],
    ] {
        let output = home.agent(arguments);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.starts_with("error: "), "{error}");
    }
}
