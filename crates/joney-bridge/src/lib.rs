//! joney's client for **go-whatsapp-web-multidevice** (GOWA), the bridge that
//! holds the WhatsApp session.
//!
//! This crate is the only place that knows the bridge's shape. It does not
//! decide anything: it sends what it is told to send, reads what comes back, and
//! reports failures precisely enough for the daemon to explain them.
//!
//! # What is actually there
//!
//! Everything here was read from the bridge's own `docs/openapi.yaml` and
//! `docs/webhook-payload.md` at **v10.9.0**, not from memory. Where the bridge
//! does not expose something, there is no method for it, and `docs/bridge.md`
//! records the gap. The important ones:
//!
//! - `GET /chats` has no preview, no unread count, no pin or mute state.
//! - `GET /chat/{jid}/messages` has no ack state, no poll, no location, no
//!   contacts, and no `view_once`; those arrive only on the websocket.
//! - There is no global message search, only `?search=` inside one chat.
//! - There is no status *viewing*, only posting.
//!
//! # Auth
//!
//! Basic auth on every request when the bridge was started with credentials,
//! plus `X-Device-Id` for everything device-scoped. Static files (`/statics`,
//! which is where QR images and downloaded media live) need the same basic auth
//! when `/app/info` reports `statics_require_auth`.

pub mod client;
pub mod events;
pub mod host;
pub mod models;
pub mod ws;

pub use client::{BridgeConfig, BridgeError, Client, STATUS, Upload};
pub use events::BridgeEvent;
pub use ws::Socket;

/// The phone digits of a phone JID, or `""` for a group/channel/lid.
/// The device slot joney makes for itself on a bridge that has none.
///
/// One name, in one place: the link creates the slot with it, and the session host pairs through it.
/// They were two literals - `"joney"` in `link.rs` and whatever the config said, which is empty by
/// default - so the host asked the bridge to pair a device called `""` and the bridge answered 404,
/// which read as "pairing is broken" rather than "we asked for the wrong slot".
pub const DEFAULT_DEVICE: &str = "joney";

pub fn phone_of(jid: &str) -> &str {
    joney_protocol::ChatKind::phone_of(jid)
}

/// The JID a send endpoint wants: a phone JID is passed through unchanged, and
/// a bare number gets the `@s.whatsapp.net` suffix.
pub fn as_send_target(jid_or_phone: &str) -> String {
    if jid_or_phone.contains('@') {
        jid_or_phone.to_string()
    } else {
        format!("{jid_or_phone}@s.whatsapp.net")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_targets() {
        assert_eq!(as_send_target("919812345678"), "919812345678@s.whatsapp.net");
        assert_eq!(
            as_send_target("120363012345678901@g.us"),
            "120363012345678901@g.us"
        );
    }

    #[test]
    fn phones() {
        assert_eq!(phone_of("919812345678@s.whatsapp.net"), "919812345678");
        assert_eq!(phone_of("120363012345678901@g.us"), "");
    }
}
