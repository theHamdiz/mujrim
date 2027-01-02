//! Engines never outlive the program that uses them.
#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use mujrim_protocols::{EngineSession, ProtocolKind, kill_all_engine_processes};

const OWNER: &str = "MUJRIM_TEST_OWNS_AN_ENGINE";

/// An engine that goes on after its input is closed.
fn stubborn_engine() -> EngineSession {
    let body = r#"while read -r line; do case "$line" in
uci) echo uciok;; isready) echo readyok; break;;
esac; done; while :; do sleep 1; done"#;
    let args = ["-c".to_owned(), body.to_owned()];
    EngineSession::spawn_with_args(Path::new("/bin/sh"), &args, ProtocolKind::Uci)
        .expect("an engine")
}

/// Whether the process ends soon. One that has ended but was not waited for counts too.
fn ends(pid: u32) -> bool {
    (0..1_000).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .map_or(true, |stat| stat.contains(") Z "))
    })
}

#[test]
fn engines_end_on_request_and_with_their_owner() {
    if std::env::var_os(OWNER).is_some() {
        let engine = stubborn_engine();
        println!("engine {}", engine.process_id());
        // Leaves without closing the engine, as a crash would.
        std::process::exit(0);
    }

    let engine = stubborn_engine();
    kill_all_engine_processes();
    assert!(ends(engine.process_id()), "it was not stopped");
    kill_all_engine_processes();

    let program = std::env::current_exe().expect("this test");
    let owner = Command::new(program)
        .args(["--exact", "engines_end_on_request_and_with_their_owner"])
        .arg("--nocapture")
        .env(OWNER, "1")
        .output()
        .expect("a second copy of this test");
    let said = String::from_utf8_lossy(&owner.stdout).into_owned();
    let pid = said
        .split("engine ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|pid| pid.parse().ok())
        .unwrap_or_else(|| panic!("no engine in {said:?}"));
    assert!(ends(pid), "the engine outlived its owner");
}
