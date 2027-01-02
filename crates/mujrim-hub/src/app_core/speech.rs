//! Reads text aloud with the voice that the system has.

use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

/// Whoever speaks at the moment.
static SPEAKER: Mutex<Option<Child>> = Mutex::new(None);

/// The program that speaks, without the text.
fn speaker() -> Command {
    if cfg!(target_os = "macos") {
        Command::new("say")
    } else if cfg!(windows) {
        let mut command = Command::new("powershell");
        // The text comes through the environment, so that nothing in it is a command.
        command.args([
            "-NoProfile",
            "-WindowStyle",
            "Hidden",
            "-Command",
            "Add-Type -AssemblyName System.Speech; \
             (New-Object System.Speech.Synthesis.SpeechSynthesizer).Speak($env:MUJRIM_SAYS)",
        ]);
        command
    } else {
        let mut command = Command::new("spd-say");
        command.args(["--wait", "--"]);
        command
    }
}

/// Ends what is being said.
pub fn hush() {
    let Ok(mut speaking) = SPEAKER.lock() else {
        return;
    };
    if let Some(mut child) = speaking.take() {
        // It may have finished by itself.
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Says `text` in place of what is being said.
pub fn say(text: &str) -> Result<(), String> {
    hush();
    if text.trim().is_empty() {
        return Ok(());
    }
    let mut command = speaker();
    if cfg!(windows) {
        command.env("MUJRIM_SAYS", text);
    } else {
        command.arg(text);
    }
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("This system has no voice that Mujrim can use: {error}"))?;
    if let Ok(mut speaking) = SPEAKER.lock() {
        *speaking = Some(child);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_needs_no_voice() {
        assert_eq!(say("  "), Ok(()));
        hush();
        assert!(SPEAKER.lock().expect("the speaker").is_none());
    }
}
