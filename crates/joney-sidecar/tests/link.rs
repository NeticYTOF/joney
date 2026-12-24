//! The link, tested against a fake sidecar that speaks the documented frames.
//!
//! These are the paths a real run cannot reach without a phone: a chat list,
//! an honest refusal, and a frame the Rust side has never seen. The fake is a
//! separate binary, so what runs here is the real spawn, the real pipe and the
//! real parser.

use std::path::PathBuf;
use std::time::Duration;

use joney_sidecar::{Frame, Request, Sidecar, SidecarError};

fn fake() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_joney-sidecar-fake"))
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("joney-sidecar-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn an_unpaired_store_refuses_the_chat_list_instead_of_returning_an_empty_one() {
    let mut sidecar = Sidecar::spawn(&fake(), &scratch("unpaired")).expect("spawn");
    match sidecar.ready(Duration::from_secs(10)).expect("ready") {
        Frame::Ready { paired, store, .. } => {
            assert!(!paired);
            assert_eq!(store, "fake");
        }
        other => panic!("{other:?}"),
    }
    let err = sidecar
        .list_chats(Duration::from_secs(10))
        .expect_err("an unpaired store must not answer with a chat list");
    match err {
        SidecarError::Refused { what, why } => {
            assert_eq!(what, "list_chats");
            assert!(why.contains("not paired"), "{why}");
        }
        other => panic!("{other}"),
    }
    sidecar.shutdown().expect("shutdown");
}

#[test]
fn a_paired_store_gives_its_chats_back_typed_and_ordered() {
    let mut sidecar = Sidecar::spawn_with(&fake(), &scratch("paired"), &["-mode", "paired"])
        .expect("spawn");
    match sidecar.ready(Duration::from_secs(10)).expect("ready") {
        Frame::Ready { paired, .. } => assert!(paired),
        other => panic!("{other:?}"),
    }
    let chats = sidecar.list_chats(Duration::from_secs(10)).expect("chats");
    assert_eq!(chats.len(), 2);
    assert_eq!(chats[0].jid, "919999999999@s.whatsapp.net");
    assert_eq!(chats[0].name, "Aarav");
    assert_eq!(chats[0].unread, 1);
    assert_eq!(chats[1].last_ts, 9);
    sidecar.shutdown().expect("shutdown");
}

#[test]
fn pairing_hands_back_the_code_verbatim() {
    let mut sidecar = Sidecar::spawn(&fake(), &scratch("pair")).expect("spawn");
    sidecar.ready(Duration::from_secs(10)).expect("ready");
    sidecar.send(&Request::PairStart).expect("pair_start");
    let joney_sidecar::QrStep::Code {
        code,
        expires_in: timeout,
    } = sidecar
        .next_pairing(Duration::from_secs(10))
        .expect("qr")
    else {
        panic!("the fake sidecar answers with a code, not a paired session")
    };
    assert_eq!(code, "2@FAKE-CODE-1234");
    assert_eq!(timeout, 60);
    sidecar.shutdown().expect("shutdown");
}

#[test]
fn a_frame_this_build_does_not_know_is_an_error_with_the_frame_in_it() {
    let sidecar = Sidecar::spawn_with(&fake(), &scratch("noise"), &["-mode", "noise"])
        .expect("spawn");
    // The noise arrives right after ready, so the ready wait must not swallow
    // it silently and a later read must not either.
    let _ = sidecar.ready(Duration::from_secs(10));
    let err = sidecar
        .next_frame(Duration::from_secs(10))
        .expect_err("an unknown frame must surface");
    match err {
        SidecarError::Unknown(why) => assert!(why.contains("something_new"), "{why}"),
        other => panic!("{other}"),
    }
    sidecar.shutdown().expect("shutdown");
}

#[test]
fn an_incoming_message_arrives_typed_and_unformatted() {
    let mut sidecar =
        Sidecar::spawn_with(&fake(), &scratch("message"), &["-mode", "paired"]).expect("spawn");
    sidecar.ready(Duration::from_secs(10)).expect("ready");
    sidecar
        .send_raw("{\"t\":\"inject_message\"}\n")
        .expect("inject");

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!left.is_zero(), "no message frame arrived");
        match sidecar.next_frame(left).expect("frame") {
            Frame::Message {
                chat,
                id,
                from,
                from_me,
                text,
                ts,
                push_name,
            } => {
                assert_eq!(chat, "919999999999@s.whatsapp.net");
                assert_eq!(id, "FAKE-3EB1");
                assert_eq!(from, "919999999999@s.whatsapp.net");
                assert!(!from_me);
                assert_eq!(text, "hello");
                assert_eq!(ts, 1_700_000_000_123);
                assert_eq!(push_name, "Aarav");
                break;
            }
            // State frames can arrive first; anything else is unexpected here.
            Frame::State { .. } => continue,
            other => panic!("{other:?}"),
        }
    }
    sidecar.shutdown().expect("shutdown");
}
