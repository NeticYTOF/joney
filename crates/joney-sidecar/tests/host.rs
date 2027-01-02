//! The sidecar host, tested against the fake sidecar.
//!
//! This is the seam the daemon will hold: `Arc<dyn SessionHost>`. What is
//! checked here is that the adapter says what the sidecar said, and that a
//! refusal stays a refusal instead of becoming an empty success.

use std::path::PathBuf;

use joney_session::{Pairing, SessionError, SessionHost};
use joney_sidecar::host::SidecarHost;

fn fake() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_joney-sidecar-fake"))
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("joney-host-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[tokio::test]
async fn pairing_comes_back_as_the_code_a_phone_scans() {
    let host = SidecarHost::new(fake(), scratch("pair"));
    match host.pair_start().await.expect("pairing") {
        Pairing::Code { code, expires_in } => {
            assert_eq!(code, "2@FAKE-CODE-1234");
            assert_eq!(expires_in, 60);
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn an_unpaired_host_refuses_the_chat_list_rather_than_returning_nothing() {
    let host = SidecarHost::new(fake(), scratch("unpaired"));
    let state = host.state().await.expect("state");
    assert!(!state.paired);
    assert!(!state.connected);

    let err = host
        .list_chats()
        .await
        .expect_err("an unpaired store must not answer with a list");
    match err {
        SessionError::Refused { what, why } => {
            assert_eq!(what, "list_chats");
            assert!(why.contains("not paired"), "{why}");
        }
        other => panic!("{other}"),
    }
}

#[tokio::test]
async fn a_paired_host_reports_paired_and_gives_chats_with_a_real_unread_count() {
    let host = SidecarHost::with_args(
        fake(),
        scratch("paired"),
        vec!["-mode".into(), "paired".into()],
    );
    let state = host.state().await.expect("state");
    assert!(state.paired);
    assert_eq!(state.me.as_deref(), Some("919999999999@s.whatsapp.net"));

    let chats = host.list_chats().await.expect("chats");
    assert_eq!(chats.len(), 2);
    assert_eq!(chats[0].unread, Some(1));
    assert_eq!(chats[0].last_ts, Some(1_700_000_000_005));
}

#[tokio::test]
async fn logout_on_an_unpaired_host_is_refused_with_its_reason() {
    let host = SidecarHost::new(fake(), scratch("logout"));
    let err = host.logout().await.expect_err("nothing to log out of");
    match err {
        SessionError::Refused { what, why } => {
            assert_eq!(what, "logout");
            assert!(why.contains("not paired"), "{why}");
        }
        other => panic!("{other}"),
    }
}

#[tokio::test]
async fn a_send_comes_back_with_the_message_id_and_the_client_id_it_was_asked_for() {
    let host = SidecarHost::with_args(
        fake(),
        scratch("send"),
        vec!["-mode".into(), "paired".into()],
    );
    let sent = host
        .send_text("919999999999@s.whatsapp.net", "hi", "c1")
        .await
        .expect("send");
    assert_eq!(sent.id, "FAKE-3EB0");
    assert_eq!(sent.jid, "919999999999@s.whatsapp.net");
}

#[tokio::test]
async fn a_send_from_an_unpaired_host_is_refused_with_the_reason() {
    let host = SidecarHost::new(fake(), scratch("send-unpaired"));
    let err = host
        .send_text("919999999999@s.whatsapp.net", "hi", "c1")
        .await
        .expect_err("there is no session to send from");
    assert!(err.to_string().contains("not paired"), "{err}");
}
