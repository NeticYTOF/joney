//! A sidecar that dies on us.
//!
//! This is the failure a person actually meets when the Go half crashes: the
//! link has to say the process is gone rather than wait on a pipe that will never
//! answer. The fake can be told to exit right after its ready frame, and one test
//! (one, because the mode goes in through the environment) checks that the host
//! notices and says so.

use joney_session::SessionHost;
use joney_sidecar::host::SidecarHost;

fn fake_exe() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_joney-sidecar-fake"))
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("joney-sidecar-die-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

#[tokio::test]
async fn a_sidecar_that_exits_is_reported_as_gone_rather_than_waited_on() {
    // Safety: this test is the only one in this binary, so nothing else reads the
    // environment while it is set.
    unsafe {
        std::env::set_var("JONEY_FAKE_MODE", "die");
    }
    let host = SidecarHost::new(fake_exe(), scratch("gone"));

    let err = tokio::time::timeout(std::time::Duration::from_secs(10), host.list_chats())
        .await
        .expect("the host does not hang on a dead sidecar")
        .expect_err("a dead sidecar gives no chat list");

    let text = format!("{err}");
    assert!(
        text.contains("exited") || text.contains("gone") || text.contains("closed"),
        "the error says the sidecar is gone, got: {text}"
    );

    unsafe {
        std::env::remove_var("JONEY_FAKE_MODE");
    }
}
