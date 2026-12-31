//! Turning the bridge's webhook bodies into something the daemon can switch on.
//!
//! The bridge emits ~26 event names. This module names the ones the daemon
//! handles and keeps the raw body for the rest, so a bridge update that adds an
//! event does not break the stream: it lands in [`BridgeEvent::Unhandled`] and
//! is logged, not dropped silently.
//!
//! Payload shapes are taken from `docs/webhook-payload.md` at v10.9.0. Two of
//! them are easy to get wrong and are called out where they are parsed:
//! `message.ack` carries `ids` (plural, an array) and `chat_presence` says
//! `composing`/`paused` rather than `start`/`stop`.

use serde::Deserialize;

use crate::models::*;

/// One thing the bridge told us.
#[derive(Debug, Clone)]
pub enum BridgeEvent {
    /// A new message, in or out.
    Message(MessagePayload),
    /// An emoji added or removed. An empty `reaction` means removed.
    Reaction {
        chat_jid: String,
        message_id: String,
        emoji: String,
        from: String,
        from_name: String,
        from_me: bool,
        ts: String,
    },
    /// Someone deleted a message for everyone.
    Revoked {
        chat_jid: String,
        message_id: String,
        from: String,
        from_me: bool,
        ts: String,
    },
    /// A message was deleted for this account only.
    Deleted {
        chat_jid: String,
        message_id: String,
        ts: String,
    },
    /// An edit landed.
    Edited {
        chat_jid: String,
        message_id: String,
        body: String,
        from: String,
        from_me: bool,
        ts: String,
    },
    /// Delivery / read / played receipts, batched.
    Ack(AckPayload),
    ChatPresence(ChatPresencePayload),
    Presence(PresencePayload),
    GroupParticipants(GroupParticipantsPayload),
    GroupInfo(GroupInfoPayload),
    GroupJoined { group_jid: String },
    LabelEdit,
    LabelAssociation { chat_jid: String, label_id: String, on: bool },
    NewsletterJoined { id: String },
    NewsletterLeft { id: String },
    NewsletterMessage { id: String },
    NewsletterMute { id: String },
    CallOffer(CallPayload),
    CallAccept(CallPayload),
    CallReject(CallPayload),
    CallTerminate(CallPayload),
    /// A device slot's lifecycle: paired, connected, disconnected, logged out,
    /// temporarily banned, or reach-out timelocked.
    Device { kind: String, payload: DevicePayload },
    /// A real event this daemon has no handler for yet.
    Unhandled { event: String, payload: serde_json::Value },
}

/// Payload for `message.edited`, named separately because its field for the
/// edited id is `original_message_id`, not `id`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EditedPayload {
    pub id: String,
    pub chat_id: String,
    pub from: String,
    pub from_name: String,
    pub timestamp: String,
    pub is_from_me: bool,
    pub original_message_id: String,
    pub body: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RevokedPayload {
    pub id: String,
    pub chat_id: String,
    pub from: String,
    pub from_name: String,
    pub timestamp: String,
    pub is_from_me: bool,
    pub revoked_message_id: String,
    pub revoked_from_me: bool,
    pub revoked_chat: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DeletedPayload {
    pub deleted_message_id: String,
    pub chat_id: String,
    pub timestamp: String,
    pub from: String,
    pub sender_display_name: String,
    pub original_content: String,
    pub original_sender: String,
    pub original_timestamp: String,
    pub was_from_me: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ReactionPayload {
    pub id: String,
    pub chat_id: String,
    pub from: String,
    pub sender_display_name: String,
    pub from_name: String,
    pub timestamp: String,
    pub is_from_me: bool,
    pub reaction: String,
    pub reacted_message_id: String,
}

/// Map a raw webhook body onto a [`BridgeEvent`].
///
/// Unknown events keep their payload: losing an event because this file has not
/// been taught about it yet would be a silent gap in the UI, which is exactly
/// what the spec forbids.
pub fn parse(body: WebhookBody) -> BridgeEvent {
    let p = body.payload.clone();
    match body.event.as_str() {
        "message" => match serde_json::from_value::<MessagePayload>(p.clone()) {
            Ok(m) => BridgeEvent::Message(m),
            Err(_) => BridgeEvent::Unhandled {
                event: body.event,
                payload: p,
            },
        },
        "message.reaction" => match serde_json::from_value::<ReactionPayload>(p.clone()) {
            Ok(r) => BridgeEvent::Reaction {
                chat_jid: r.chat_id,
                message_id: r.reacted_message_id,
                emoji: r.reaction,
                from: r.from,
                from_name: if r.sender_display_name.is_empty() {
                    r.from_name
                } else {
                    r.sender_display_name
                },
                from_me: r.is_from_me,
                ts: r.timestamp,
            },
            Err(_) => BridgeEvent::Unhandled {
                event: body.event,
                payload: p,
            },
        },
        "message.revoked" => match serde_json::from_value::<RevokedPayload>(p.clone()) {
            Ok(r) => BridgeEvent::Revoked {
                chat_jid: r.chat_id,
                message_id: r.revoked_message_id,
                from: r.from,
                from_me: r.is_from_me,
                ts: r.timestamp,
            },
            Err(_) => BridgeEvent::Unhandled {
                event: body.event,
                payload: p,
            },
        },
        "message.deleted" => match serde_json::from_value::<DeletedPayload>(p.clone()) {
            Ok(r) => BridgeEvent::Deleted {
                chat_jid: r.chat_id,
                message_id: r.deleted_message_id,
                ts: r.timestamp,
            },
            Err(_) => BridgeEvent::Unhandled {
                event: body.event,
                payload: p,
            },
        },
        "message.edited" => match serde_json::from_value::<EditedPayload>(p.clone()) {
            Ok(r) => BridgeEvent::Edited {
                chat_jid: r.chat_id,
                message_id: r.original_message_id,
                body: r.body,
                from: r.from,
                from_me: r.is_from_me,
                ts: r.timestamp,
            },
            Err(_) => BridgeEvent::Unhandled {
                event: body.event,
                payload: p,
            },
        },
        "message.ack" => match serde_json::from_value::<AckPayload>(p.clone()) {
            Ok(a) => BridgeEvent::Ack(a),
            Err(_) => BridgeEvent::Unhandled {
                event: body.event,
                payload: p,
            },
        },
        "chat_presence" => match serde_json::from_value::<ChatPresencePayload>(p.clone()) {
            Ok(c) => BridgeEvent::ChatPresence(c),
            Err(_) => BridgeEvent::Unhandled {
                event: body.event,
                payload: p,
            },
        },
        "presence" => match serde_json::from_value::<PresencePayload>(p.clone()) {
            Ok(c) => BridgeEvent::Presence(c),
            Err(_) => BridgeEvent::Unhandled {
                event: body.event,
                payload: p,
            },
        },
        "group.participants" => match serde_json::from_value::<GroupParticipantsPayload>(p.clone()) {
            Ok(g) => BridgeEvent::GroupParticipants(g),
            Err(_) => BridgeEvent::Unhandled {
                event: body.event,
                payload: p,
            },
        },
        "group.info" => match serde_json::from_value::<GroupInfoPayload>(p.clone()) {
            Ok(g) => BridgeEvent::GroupInfo(g),
            Err(_) => BridgeEvent::Unhandled {
                event: body.event,
                payload: p,
            },
        },
        "group.joined" => BridgeEvent::GroupJoined {
            group_jid: p["chat_id"].as_str().unwrap_or_default().to_string(),
        },
        "label.edit" => BridgeEvent::LabelEdit,
        "label.association" => BridgeEvent::LabelAssociation {
            chat_jid: p["chat_id"].as_str().unwrap_or_default().to_string(),
            label_id: p["label_id"].as_str().unwrap_or_default().to_string(),
            on: p["labeled"].as_bool().unwrap_or(true),
        },
        "newsletter.joined" => BridgeEvent::NewsletterJoined {
            id: p["newsletter_id"].as_str().unwrap_or_default().to_string(),
        },
        "newsletter.left" => BridgeEvent::NewsletterLeft {
            id: p["newsletter_id"].as_str().unwrap_or_default().to_string(),
        },
        "newsletter.message" => BridgeEvent::NewsletterMessage {
            id: p["newsletter_id"].as_str().unwrap_or_default().to_string(),
        },
        "newsletter.mute" => BridgeEvent::NewsletterMute {
            id: p["newsletter_id"].as_str().unwrap_or_default().to_string(),
        },
        "call.offer" => BridgeEvent::CallOffer(call_payload(p)),
        "call.accept" => BridgeEvent::CallAccept(call_payload(p)),
        "call.reject" => BridgeEvent::CallReject(call_payload(p)),
        "call.terminate" => BridgeEvent::CallTerminate(call_payload(p)),
        e if e.starts_with("device.") => {
            let mut payload = serde_json::from_value::<DevicePayload>(p.clone()).unwrap_or_default();
            // the slot is named on the envelope, and only a fresh pairing says
            // the number inside
            payload.device_id = body.device_id.unwrap_or_default();
            if payload.jid.is_empty() {
                payload.jid = body.device_jid.unwrap_or_default();
            }
            BridgeEvent::Device {
                kind: e.to_string(),
                payload,
            }
        }
        other => BridgeEvent::Unhandled {
            event: other.to_string(),
            payload: p,
        },
    }
}

fn call_payload(p: serde_json::Value) -> CallPayload {
    serde_json::from_value(p).unwrap_or_default()
}

/// The bridge's RFC3339 timestamps, as the daemon's milliseconds.
///
/// A missing or unparseable stamp becomes "now", because an event that arrived
/// is better placed at its arrival time than dropped.
pub fn parse_ts(raw: &str) -> Option<i64> {
    if raw.is_empty() {
        return None;
    }
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|d| d.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(event: &str, payload: serde_json::Value) -> WebhookBody {
        WebhookBody {
            event: event.to_string(),
            payload,
            ..Default::default()
        }
    }

    #[test]
    fn text_message_parses() {
        let b = body(
            "message",
            serde_json::json!({
                "id":"A1","chat_id":"c@s.whatsapp.net","from":"c@s.whatsapp.net",
                "timestamp":"2026-12-24T06:30:00Z","is_from_me":false,
                "body":"hello","sender_display_name":"Rachael"
            }),
        );
        match parse(b) {
            BridgeEvent::Message(m) => {
                assert_eq!(m.id, "A1");
                assert_eq!(m.body, "hello");
                assert_eq!(m.sender_display_name.as_deref(), Some("Rachael"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn ack_reads_the_plural_ids_array() {
        let b = body(
            "message.ack",
            serde_json::json!({
                "ids":["A1","A2"],"chat_id":"c@s.whatsapp.net",
                "from":"c@s.whatsapp.net","receipt_type":"read"
            }),
        );
        match parse(b) {
            BridgeEvent::Ack(a) => {
                assert_eq!(a.ids, vec!["A1", "A2"]);
                assert_eq!(a.receipt_type, "read");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn edited_uses_original_message_id() {
        let b = body(
            "message.edited",
            serde_json::json!({
                "id":"NEW","chat_id":"c@s.whatsapp.net","from":"c@s.whatsapp.net",
                "timestamp":"2026-12-24T06:30:00Z","is_from_me":true,
                "original_message_id":"ORIG","body":"fixed"
            }),
        );
        match parse(b) {
            BridgeEvent::Edited { message_id, body, .. } => {
                assert_eq!(message_id, "ORIG");
                assert_eq!(body, "fixed");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reaction_removal_is_an_empty_emoji() {
        let b = body(
            "message.reaction",
            serde_json::json!({
                "chat_id":"c@s.whatsapp.net","from":"c@s.whatsapp.net",
                "timestamp":"2026-12-24T06:30:00Z","is_from_me":false,
                "reaction":"","reacted_message_id":"M1"
            }),
        );
        match parse(b) {
            BridgeEvent::Reaction { emoji, message_id, .. } => {
                assert!(emoji.is_empty());
                assert_eq!(message_id, "M1");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn device_events_keep_their_kind_and_slot() {
        let mut b = body("device.temporary_ban", serde_json::json!({"code":101,"reason":"spam"}));
        b.device_id = Some("d1".into());
        b.device_jid = Some("x@s.whatsapp.net".into());
        match parse(b) {
            BridgeEvent::Device { kind, payload } => {
                assert_eq!(kind, "device.temporary_ban");
                assert_eq!(payload.reason.as_deref(), Some("spam"));
                assert_eq!((payload.device_id.as_str(), payload.jid.as_str()), ("d1", "x@s.whatsapp.net"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn group_events_read_the_documented_names() {
        let b = body(
            "group.participants",
            serde_json::json!({"chat_id":"1@g.us","type":"join","jids":["a@s.whatsapp.net"]}),
        );
        match parse(b) {
            BridgeEvent::GroupParticipants(g) => {
                assert_eq!((g.chat_id.as_str(), g.action.as_str(), g.jids.len()), ("1@g.us", "join", 1));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn unknown_events_survive() {
        let b = body("something.new", serde_json::json!({"x":1}));
        assert!(matches!(parse(b), BridgeEvent::Unhandled { .. }));
    }

    #[test]
    fn timestamps() {
        assert_eq!(parse_ts("1970-01-01T00:00:01Z"), Some(1000));
        assert_eq!(parse_ts("not a date"), None);
        assert_eq!(parse_ts(""), None);
    }
}
