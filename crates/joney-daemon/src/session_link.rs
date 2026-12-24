//! The session's own event stream, turned into store writes and pushes.
//!
//! When the sidecar holds the session, messages arrive as frames rather than
//! through the bridge's websocket. This is the loop that reads them, writes them
//! down and tells the UI. It runs only for a host that pushes; the bridge answers
//! `unsupported` because its stream already lives in [`crate::link`].

use std::sync::Arc;
use std::time::Duration;

use joney_protocol::{Ack, Event, Message, MessageKind, NoticeLevel};
use joney_session::{SessionEvent, SessionMessage, SessionReceipt};

use crate::state::{Daemon, now_ms};

/// Turn one reported message into the protocol's shape.
///
/// Nothing is invented. A message with no text is a text message with an empty
/// body rather than a media message this code cannot see, and a timestamp the
/// session did not give is stamped now, which is the closest true thing available.
pub fn message_from_session(reported: &SessionMessage) -> Message {
    let ts = if reported.ts > 0 { reported.ts } else { now_ms() };
    let mut message = Message::new(reported.id.clone(), reported.chat.clone(), ts);
    message.sender_jid = reported.from.clone();
    message.sender_name = reported.push_name.clone();
    message.from_me = reported.from_me;
    message.kind = MessageKind::Text;
    message.text = if reported.text.is_empty() {
        None
    } else {
        Some(reported.text.clone())
    };
    // `ack` is about our own messages; for an incoming one it stays the default
    // and the UI does not draw a tick on someone else's message.
    message.ack = Ack::Sent;
    message
}

/// What a receipt kind means for a tick. A kind this build does not know is
/// `None`: the store is not told something it would have to guess.
pub fn ack_from_receipt(kind: &str) -> Option<Ack> {
    match kind {
        "delivered" => Some(Ack::Delivered),
        "read" => Some(Ack::Read),
        "played" => Some(Ack::Played),
        _ => None,
    }
}

/// Apply one receipt: set the ack on every message it names, then tell the UI.
pub fn apply_receipt(daemon: &Arc<Daemon>, receipt: &SessionReceipt) {
    let Some(ack) = ack_from_receipt(&receipt.kind) else {
        return;
    };
    if receipt.ids.is_empty() {
        return;
    }
    if daemon.store.set_ack(&receipt.ids, ack).is_err() {
        return;
    }
    daemon.emit(Event::Receipt {
        message_ids: receipt.ids.clone(),
        chat_jid: receipt.chat.clone(),
        kind: ack,
        from_jid: receipt.from.clone(),
    });
}

/// Read the session's stream for as long as the daemon lives.
pub async fn run(daemon: Arc<Daemon>) {
    let mut reported_error = false;
    loop {
        match daemon.session.next_event(Duration::from_secs(30)).await {
            Ok(Some(SessionEvent::Message(reported))) => {
                let message = message_from_session(&reported);
                match daemon.store.upsert_message(&message) {
                    Ok(()) => daemon.emit(Event::MessageNew { message }),
                    Err(e) => daemon.emit(Event::Notice {
                        level: NoticeLevel::Warn,
                        text: format!("a message could not be stored: {e}"),
                    }),
                }
            }
            Ok(Some(SessionEvent::Receipt(receipt))) => apply_receipt(&daemon, &receipt),
            // A state change with no account row to attach it to is not worth a
            // toast; the pairing screen reads state directly.
            Ok(Some(SessionEvent::State(_))) | Ok(Some(SessionEvent::Paired { .. })) => {}
            // A QR nobody asked for is also the pairing screen's business.
            Ok(Some(SessionEvent::Qr { .. })) => {}
            Ok(None) => {}
            Err(e) => {
                // One notice, not one per retry: a dead sidecar would otherwise
                // fill the screen with the same sentence every few seconds.
                if !reported_error {
                    reported_error = true;
                    daemon.emit(Event::Notice {
                        level: NoticeLevel::Error,
                        text: format!("the session stream stopped: {e}"),
                    });
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reported(text: &str, ts: i64) -> SessionMessage {
        SessionMessage {
            chat: "919999999999@s.whatsapp.net".into(),
            id: "3EB1".into(),
            from: "919999999999@s.whatsapp.net".into(),
            from_me: false,
            text: text.into(),
            ts,
            push_name: "Aarav".into(),
        }
    }

    #[test]
    fn a_reported_message_becomes_a_stored_message_without_invention() {
        let message = message_from_session(&reported("hello", 1_700_000_000_123));
        assert_eq!(message.id, "3EB1");
        assert_eq!(message.chat_jid, "919999999999@s.whatsapp.net");
        assert_eq!(message.sender_jid, "919999999999@s.whatsapp.net");
        assert_eq!(message.sender_name, "Aarav");
        assert_eq!(message.text.as_deref(), Some("hello"));
        assert_eq!(message.ts, 1_700_000_000_123);
        assert!(!message.from_me);
        assert_eq!(message.kind, MessageKind::Text);
        assert!(message.media.is_none(), "no media was reported");
    }

    #[test]
    fn an_empty_body_is_no_text_rather_than_an_empty_string() {
        let message = message_from_session(&reported("", 1));
        assert_eq!(message.text, None);
    }

    #[test]
    fn a_receipt_kind_maps_to_the_tick_it_means() {
        assert_eq!(ack_from_receipt("delivered"), Some(Ack::Delivered));
        assert_eq!(ack_from_receipt("read"), Some(Ack::Read));
        assert_eq!(ack_from_receipt("played"), Some(Ack::Played));
        // A kind we do not know is not guessed at.
        assert_eq!(ack_from_receipt("teleported"), None);
    }

    #[test]
    fn a_missing_timestamp_is_stamped_now_rather_than_zero() {
        let message = message_from_session(&reported("hi", 0));
        assert!(message.ts > 1_700_000_000_000, "{}", message.ts);
    }

    #[test]
    fn our_own_message_keeps_from_me() {
        let mut sent = reported("mine", 5);
        sent.from_me = true;
        let message = message_from_session(&sent);
        assert!(message.from_me);
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    use joney_session::{
        Pairing, SentText, SessionChat, SessionError, SessionFuture, SessionHost, SessionState,
    };
    use std::sync::Mutex;

    /// A host that says what it was given, once, and then goes quiet.
    struct Scripted {
        events: Mutex<Vec<SessionEvent>>,
    }

    impl Scripted {
        fn new(events: Vec<SessionEvent>) -> Arc<Scripted> {
            Arc::new(Scripted {
                events: Mutex::new(events),
            })
        }
    }

    impl SessionHost for Scripted {
        fn name(&self) -> &'static str {
            "scripted"
        }
        fn pair_start(&self) -> SessionFuture<'_, Pairing> {
            Box::pin(async { Err(SessionError::unsupported("pairing", "the script says no")) })
        }
        fn state(&self) -> SessionFuture<'_, SessionState> {
            Box::pin(async { Ok(SessionState::default()) })
        }
        fn list_chats(&self) -> SessionFuture<'_, Vec<SessionChat>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn logout(&self) -> SessionFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
        fn send_text(&self, _: &str, _: &str, _: &str) -> SessionFuture<'_, SentText> {
            Box::pin(async { Err(SessionError::unsupported("sending", "the script says no")) })
        }
        fn next_event(&self, _timeout: Duration) -> SessionFuture<'_, Option<SessionEvent>> {
            Box::pin(async move {
                // The guard must not live across an await: take the next event
                // out, drop the lock, then decide whether to wait.
                let next = {
                    let mut events = self.events.lock().expect("script lock");
                    if events.is_empty() {
                        None
                    } else {
                        Some(events.remove(0))
                    }
                };
                if next.is_none() {
                    // Quiet, not failed: the loop keeps waiting.
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Ok(next)
            })
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "joney-session-link-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[tokio::test]
    async fn a_reported_message_lands_in_the_store_and_is_pushed_to_the_ui() {
        let dir = scratch("store");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();

        let host = Scripted::new(vec![SessionEvent::Message(SessionMessage {
            chat: "919999999999@s.whatsapp.net".into(),
            id: "3EB1".into(),
            from: "919999999999@s.whatsapp.net".into(),
            from_me: false,
            text: "hello".into(),
            ts: 1_700_000_000_123,
            push_name: "Aarav".into(),
        })]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();

        let task = tokio::spawn(run(daemon.clone()));
        let pushed = tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .expect("no event was pushed")
            .expect("event");
        match pushed {
            Event::MessageNew { message } => {
                assert_eq!(message.id, "3EB1");
                assert_eq!(message.text.as_deref(), Some("hello"));
            }
            other => panic!("{other:?}"),
        }

        let stored = daemon
            .store
            .message("3EB1")
            .expect("store read")
            .expect("the message was not stored");
        assert_eq!(stored.text.as_deref(), Some("hello"));
        assert_eq!(stored.chat_jid, "919999999999@s.whatsapp.net");
        task.abort();
    }
}
