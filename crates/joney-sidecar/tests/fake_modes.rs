//! The two answers the fake can give besides the unpaired refusal, run through
//! the host: a frame the Rust side has never seen, and a paired store.
//!
//! Both need the fake in a mode other than its default, and the host spawns it
//! with no arguments, so the mode goes in through the environment. That is why
//! this file holds one test: an environment variable is per process, and two
//! tests in one binary would race for it.

use joney_sidecar::host::SidecarHost;

fn fake_exe() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_joney-sidecar-fake"))
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("joney-sidecar-mode-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

#[tokio::test]
async fn a_frame_the_client_has_never_seen_is_an_error_that_names_it() {
    use joney_session::SessionHost;

    // Safety: this test is the only one in this binary, so nothing else reads the
    // environment while it is set.
    unsafe {
        std::env::set_var("JONEY_FAKE_MODE", "noise");
    }
    let noisy = SidecarHost::new(fake_exe(), scratch("noise"));
    let err = noisy
        .list_chats()
        .await
        .expect_err("a frame the client cannot read is not a chat list");
    let text = format!("{err}");
    assert!(
        text.contains("something_new") || text.contains("frame"),
        "the error names the frame it could not read, got: {text}"
    );

    // And a store that is paired gives its chat list through the same host.
    unsafe {
        std::env::set_var("JONEY_FAKE_MODE", "paired");
    }
    let paired = SidecarHost::new(fake_exe(), scratch("paired"));
    let chats = paired
        .list_chats()
        .await
        .expect("a paired store has a chat list");
    assert_eq!(chats.len(), 2, "the fake lists two conversations when paired");
    assert_eq!(chats[0].jid, "919999999999@s.whatsapp.net");
    assert_eq!(chats[0].name, "Aarav");
    assert_eq!(
        chats[1].jid, "120363000000000000@g.us",
        "and keeps the order the sidecar sent"
    );

    unsafe {
        std::env::remove_var("JONEY_FAKE_MODE");
    }
}
