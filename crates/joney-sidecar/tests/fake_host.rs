//! The host half of the sidecar link, run against the fake sidecar.
//!
//! No phone, no account, no network: the fake speaks the frames in
//! `docs/sidecar.md` and nothing else. What is proved here is the path a person
//! meets first - a store that is not paired yet - and the pairing answer that
//! gets them out of it.

use joney_session::{Pairing, SessionError, SessionHost};
use joney_sidecar::host::SidecarHost;

fn fake_exe() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_BIN_EXE_joney-sidecar-fake"))
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "joney-sidecar-host-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

#[tokio::test]
async fn an_unpaired_store_refuses_the_chat_list_with_its_reason() {
    let host = SidecarHost::new(fake_exe(), scratch("unpaired"));

    let err = host
        .list_chats()
        .await
        .expect_err("an unpaired store has no chat list to give");

    match err {
        SessionError::Refused { what, why } => {
            assert_eq!(what, "list_chats", "the refusal names what was asked for");
            assert!(
                why.contains("not paired"),
                "and says why, in the sidecar's own words: {why}"
            );
        }
        other => panic!("a refusal, not a transport failure: {other:?}"),
    }
}

#[tokio::test]
async fn pairing_hands_back_the_code_the_sidecar_gave() {
    let host = SidecarHost::new(fake_exe(), scratch("pairing"));

    match host.pair_start().await.expect("the fake answers a pairing") {
        Pairing::Code { code, expires_in } => {
            assert_eq!(
                code, "2@FAKE-CODE-1234",
                "the code is passed through exactly as the sidecar sent it"
            );
            assert_eq!(expires_in, 60, "and so is how long it lasts");
        }
        other => panic!("the fake sends a code, not a picture: {other:?}"),
    }
}

#[tokio::test]
async fn an_unpaired_store_says_it_is_not_paired() {
    let host = SidecarHost::new(fake_exe(), scratch("state"));

    let state = host
        .state()
        .await
        .expect("the ready frame answers the state");

    assert!(
        !state.paired,
        "the fake's ready frame says it is not paired, and the host passes that on"
    );
    // What `me` holds here is the host's business, not the ready frame's: an
    // unpaired store may still have a jid remembered from a previous pairing.
    // The promise that matters is the flag.
}
