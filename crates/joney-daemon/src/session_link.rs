//! The session's own event stream, turned into store writes and pushes.
//!
//! When the sidecar holds the session, messages arrive as frames rather than
//! through the bridge's websocket. This is the loop that reads them, writes them
//! down and tells the UI. It runs only for a host that pushes; the bridge answers
//! `unsupported` because its stream already lives in [`crate::link`].

use std::sync::Arc;
use std::time::Duration;

use joney_protocol::{Ack, Event, Message, MessageKind, NoticeLevel};
use joney_session::{SessionEvent, SessionMessage};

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
