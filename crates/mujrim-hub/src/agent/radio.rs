//! Radio stations for the background.

use serde_json::{Value, json};

use super::Tool;
use super::input::{input, tool};
use crate::app_core::radio;

pub const TOOLS: &[Tool] = &[tool!(
    "app.radio.find",
    Find,
    find,
    "Find internet radio stations in the open directory of radio-browser.info, the most heard \
     first. app.settings.write with one of them as \"radio\" makes the app play it in place of \
     its own music, and with null the music again.",
)];

input!(Find {
    /// A kind of music such as "jazz", the name of a station, or the address of a stream.
    words: String,
});

fn find(input: Find) -> Result<Value, String> {
    let stations = radio::find(&input.words)?;
    Ok(json!({ "stations": stations }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tests::call;

    #[test]
    fn a_station_goes_into_the_settings() {
        let found = call(
            "app.radio.find",
            json!({"words": "https://radio.example/live"}),
        );
        let station = &found["stations"][0];
        assert_eq!(station["url"], "https://radio.example/live");
        let written = call("app.settings.write", json!({"values": {"radio": station}}));
        assert_eq!(&written["settings"]["radio"], station);
        let written = call("app.settings.write", json!({"values": {"radio": null}}));
        assert!(written["settings"]["radio"].is_null());
    }
}
