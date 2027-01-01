//! The daemon the UI starts has no terminal, so the log file is the only place it
//! can say anything. This runs it the way the UI does - its own process, a null
//! device for both output streams - and asks whether it left a file behind.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn temp_home(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("joney-home-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary home");
    dir
}

#[test]
fn a_daemon_with_no_terminal_still_writes_its_log() {
    let home = temp_home("logging");
    let log = home.join("joney.log");

    let mut child = Command::new(env!("CARGO_BIN_EXE_joney"))
        .arg("daemon")
        .env("JONEY_HOME", &home)
        // Exactly what spawn_daemon_process gives it: no terminal at all.
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the joney binary");

    // Twenty seconds is far more than a start needs; the loop is what makes the
    // test fail with a reason instead of hanging.
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut text = String::new();
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        text = std::fs::read_to_string(&log).unwrap_or_default();
        // Both lines, not the first one: `session host` is written after the store opens, so
        // stopping at `daemon starting` reads the file before the second line exists and calls a
        // race a missing fact.
        if text.contains("daemon starting") && text.contains("session host") {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();

    assert!(
        text.contains("daemon starting"),
        "no startup line in {} after twenty seconds, log was: {text:?}",
        log.display()
    );
    assert!(
        text.contains("session host"),
        "the log does not say which session host it used: {text:?}"
    );
    let _ = std::fs::remove_dir_all(&home);
}
