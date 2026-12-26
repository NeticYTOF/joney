//! The GOWA bridge as a session host.
//!
//! The bridge is what joney used before the sidecar existed, and it still does
//! the session's work today. This adapter is the honest one: where the bridge
//! has no answer, the field is `None` and the UI can say so, rather than a zero
//! that looks like data.
//!
//! The bridge's own gaps that show up here:
//!
//! - `GET /chats` has no unread count, so `unread` is always `None`.
//! - Its `last_message_time` is a string; it is parsed, and a string that does
//!   not parse becomes `None` rather than a made-up timestamp.
//! - Pairing hands back a PNG at a static URL, not a code string, so the offer
//!   is `Pairing::Png`.

use joney_session::{
    Pairing, SentText, SessionChat, SessionError, SessionEvent, SessionFuture, SessionHost,
    SessionState,
};

use crate::models::WireChat;
use crate::{Client, models};

pub struct BridgeHost {
    client: Client,
    device_id: String,
}

impl BridgeHost {
    pub fn new(client: Client, device_id: impl Into<String>) -> BridgeHost {
        BridgeHost {
            client,
            device_id: device_id.into(),
        }
    }
}

/// The bridge's chat row, mapped without inventing anything.
pub fn chat_from_wire(chat: &WireChat) -> SessionChat {
    SessionChat {
        jid: chat.jid.clone(),
        name: chat.name.clone(),
        // `GET /chats` returns no unread count at all.
        unread: None,
        last_ts: chrono::DateTime::parse_from_rfc3339(&chat.last_message_time)
            .ok()
            .map(|d| d.timestamp_millis()),
    }
}

impl SessionHost for BridgeHost {
    fn name(&self) -> &'static str {
        "bridge"
    }

    fn group_invite(&self, jid: &str, reset: bool) -> SessionFuture<'_, String> {
        let client = self.client.clone();
        let jid = jid.to_string();
        Box::pin(async move {
            client
                .group_invite_link(&jid, reset)
                .await
                .map_err(|e| SessionError::Transport(e.to_string()))
        })
    }

    fn group_requests(
        &self,
        _jid: &str,
    ) -> SessionFuture<'_, Vec<joney_session::SessionParticipant>> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "join requests",
                "the bridge answers join requests through the daemon's own client",
            ))
        })
    }

    fn group_request(
        &self,
        _jid: &str,
        _participant: &str,
        _approve: bool,
    ) -> SessionFuture<'_, ()> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "join requests",
                "the bridge answers join requests through the daemon's own client",
            ))
        })
    }

    fn revoke_message(&self, _jid: &str, _id: &str) -> SessionFuture<'_, ()> {
        // The daemon's revoke path uses the bridge client directly, so this
        // route never carries one.
        Box::pin(async {
            Err(SessionError::unsupported(
                "taking a message back",
                "the bridge revokes through the daemon's own client",
            ))
        })
    }

    fn presence_subscribe(&self, _jid: &str) -> SessionFuture<'_, ()> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "presence",
                "the bridge subscribes through the daemon's own client",
            ))
        })
    }

    fn mark_read(
        &self,
        _jid: &str,
        _ids: &[String],
        _sender: &str,
        _ts: i64,
    ) -> SessionFuture<'_, ()> {
        // The daemon sends read receipts through the bridge client directly.
        Box::pin(async {
            Err(SessionError::unsupported(
                "read receipts",
                "the bridge sends them through the daemon's own client",
            ))
        })
    }

    fn typing(&self, _jid: &str, _state: &str) -> SessionFuture<'_, ()> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "typing notices",
                "the bridge sends them through the daemon's own client",
            ))
        })
    }

    fn poll_vote(
        &self,
        _jid: &str,
        _id: &str,
        _sender: &str,
        _ts: i64,
        _from_me: bool,
        _options: &[String],
    ) -> SessionFuture<'_, ()> {
        // The daemon votes through the bridge client directly.
        Box::pin(async {
            Err(SessionError::unsupported(
                "voting on a poll",
                "the bridge votes through the daemon's own client",
            ))
        })
    }

    fn react_message(&self, _jid: &str, _id: &str, _emoji: &str) -> SessionFuture<'_, ()> {
        // The daemon reacts through the bridge client directly, so this route
        // never carries one.
        Box::pin(async {
            Err(SessionError::unsupported(
                "reacting to a message",
                "the bridge reacts through the daemon's own client",
            ))
        })
    }

    fn edit_message(&self, _jid: &str, _id: &str, _text: &str) -> SessionFuture<'_, ()> {
        // The bridge has no edit call, and an edit that went out as a new
        // message would be a different thing entirely.
        Box::pin(async {
            Err(SessionError::unsupported(
                "editing a message",
                "the bridge cannot edit a message",
            ))
        })
    }

    fn set_chat_flag(
        &self,
        jid: &str,
        what: &str,
        on: bool,
        until: Option<i64>,
    ) -> SessionFuture<'_, ()> {
        let client = self.client.clone();
        let target = crate::as_send_target(jid);
        let what = what.to_string();
        Box::pin(async move {
            let done = match what.as_str() {
                "pin" => client.chat_pin(&target, on).await,
                "archive" => client.chat_archive(&target, on).await,
                "mute" => {
                    // The bridge takes a duration in seconds; the caller names
                    // the end of the mute in milliseconds.
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let duration = until.map(|t| ((t - now).max(0)) / 1000);
                    client.chat_mute(&target, on, duration).await
                }
                other => {
                    return Err(SessionError::Refused {
                        what: "chat_flag".into(),
                        why: format!("that is not a chat flag the bridge sets: {other}"),
                    });
                }
            };
            done.map_err(|e| SessionError::Transport(e.to_string()))
        })
    }

    fn group_set(&self, jid: &str, field: &str, value: &str) -> SessionFuture<'_, ()> {
        let client = self.client.clone();
        let jid = jid.to_string();
        let field = field.to_string();
        let value = value.to_string();
        Box::pin(async move {
            if field != "name" {
                return Err(SessionError::Refused {
                    what: "group_set".into(),
                    why: format!("this route changes a group's name and nothing else about it yet: {field}"),
                });
            }
            client
                .set_group_name(&jid, &value)
                .await
                .map_err(|e| SessionError::Transport(e.to_string()))
        })
    }

    fn forward_media(
        &self,
        _to: &str,
        _path: &str,
        _kind: &str,
        _caption: &str,
        _client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        // The daemon's forward path re-uploads through the bridge client itself,
        // so this route never carries one.
        Box::pin(async {
            Err(SessionError::unsupported(
                "forwarding a file",
                "the bridge forwards through the daemon's own client",
            ))
        })
    }

    fn forward_text(
        &self,
        _to: &str,
        _text: &str,
        _client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        // The daemon's forward path sends through the bridge client itself, so
        // this route never carries a forward.
        Box::pin(async {
            Err(SessionError::unsupported(
                "forwarding",
                "the bridge forwards through the daemon's own client",
            ))
        })
    }

    fn send_reply(
        &self,
        to: &str,
        text: &str,
        reply_to: &str,
        _reply_sender: &str,
        _reply_text: &str,
        _client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        // The bridge's own send takes a reply id and lets the bridge build the
        // quote, so the sender and body are not needed on this route.
        let client = self.client.clone();
        let to = to.to_string();
        let text = text.to_string();
        let reply_to = reply_to.to_string();
        Box::pin(async move {
            let target = crate::as_send_target(&to);
            let sent = client
                .send_text(&target, &text, Some(&reply_to), Vec::new(), None)
                .await
                .map_err(|e| SessionError::Transport(e.to_string()))?;
            Ok(SentText {
                id: sent.message_id,
                jid: to,
                // The bridge does not say when; the daemon stamps its own row.
                ts: None,
            })
        })
    }

    fn pair_start(&self) -> SessionFuture<'_, Pairing> {
        let client = self.client.clone();
        let device_id = self.device_id.clone();
        Box::pin(async move {
            let qr = client
                .login_qr(&device_id)
                .await
                .map_err(|e| SessionError::Transport(e.to_string()))?;
            let png = client
                .fetch_bytes(&qr.qr_link)
                .await
                .map_err(|e| SessionError::Transport(e.to_string()))?;
            Ok(Pairing::Png {
                png,
                expires_in: qr.qr_duration.max(1),
                source: qr.qr_link,
            })
        })
    }

    fn state(&self) -> SessionFuture<'_, SessionState> {
        let client = self.client.clone();
        let device_id = self.device_id.clone();
        Box::pin(async move {
            let status: models::DeviceStatus = client
                .device_status(&device_id)
                .await
                .map_err(|e| SessionError::Transport(e.to_string()))?;
            Ok(SessionState {
                paired: status.is_logged_in,
                connected: status.is_connected,
                me: status.jid,
            })
        })
    }

    fn list_chats(&self) -> SessionFuture<'_, Vec<SessionChat>> {
        let client = self.client.clone();
        Box::pin(async move {
            let page = client
                .chats(None, None, None, 200, 0, false)
                .await
                .map_err(|e| SessionError::Transport(e.to_string()))?;
            Ok(page.data.iter().map(chat_from_wire).collect())
        })
    }

    fn logout(&self) -> SessionFuture<'_, ()> {
        let client = self.client.clone();
        let device_id = self.device_id.clone();
        Box::pin(async move {
            client
                .device_logout(&device_id)
                .await
                .map_err(|e| SessionError::Transport(e.to_string()))
        })
    }

    /// The bridge pushes through its websocket, which the daemon already runs in
    /// `link`. It has no second stream, so it says so instead of returning an
    /// empty one that would look like a quiet session.
    fn next_event(
        &self,
        _timeout: std::time::Duration,
    ) -> SessionFuture<'_, Option<SessionEvent>> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "the event stream",
                "the bridge pushes through its websocket, which the daemon already runs in link",
            ))
        })
    }

    /// A file send: the bridge takes the bytes as a multipart upload, so this
    /// host reads the file and hands them over.
    fn send_media(
        &self,
        to: &str,
        path: &str,
        kind: &str,
        caption: &str,
        _client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        let client = self.client.clone();
        let (endpoint, field) = match kind {
            "image" => ("/send/image", "image"),
            "video" | "gif" => ("/send/video", "video"),
            "audio" | "voice" => ("/send/audio", "audio"),
            "sticker" => ("/send/sticker", "sticker"),
            "document" => ("/send/file", "file"),
            other => {
                let other = other.to_string();
                return Box::pin(async move {
                    Err(SessionError::unsupported(
                        "that kind of file",
                        &format!("the bridge has no endpoint for {other}"),
                    ))
                });
            }
        };
        let target = crate::as_send_target(to);
        let to = to.to_string();
        let path = path.to_string();
        let caption = caption.to_string();
        let voice = kind == "voice";
        Box::pin(async move {
            let bytes = tokio::fs::read(&path)
                .await
                .map_err(|e| SessionError::Transport(format!("couldn't read {path}: {e}")))?;
            let filename = std::path::Path::new(&path)
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into());
            let sent = client
                .send_media(
                    endpoint,
                    field,
                    &target,
                    bytes,
                    &filename,
                    if caption.is_empty() { None } else { Some(caption.as_str()) },
                    None,
                    false,
                    voice,
                )
                .await
                .map_err(|e| SessionError::Transport(e.to_string()))?;
            Ok(SentText {
                id: sent.message_id,
                jid: to,
                ts: None,
            })
        })
    }

    /// The bridge's downloads are the daemon's own HTTP helper, which knows
    /// where the media directory is. This host does not own them, and says so.
    fn download_media(
        &self,
        _chat: &str,
        _id: &str,
    ) -> SessionFuture<'_, joney_session::SessionMediaFile> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "downloads",
                "the bridge's downloads are the daemon's own helper, not this host's",
            ))
        })
    }

    /// The bridge hands over a file path and nothing more: decoding is the
    /// sidecar's job, and a bridge session says so instead of pretending.
    fn media_tile(
        &self,
        _path: &str,
        _cols: u16,
        _rows: u16,
    ) -> SessionFuture<'_, joney_session::SessionTile> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "tiles",
                "only the sidecar decodes images; a bridge session has no decoder",
            ))
        })
    }

    /// A bridge session reads and changes the blocklist through its own client,
    /// which the daemon still calls directly; this host says so.
    fn blocklist(&self) -> SessionFuture<'_, Vec<String>> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "the blocklist",
                "the bridge reads it through the daemon's own client",
            ))
        })
    }

    /// A bridge session blocks and unblocks through its own client.
    fn block(&self, _jid: &str, _on: bool) -> SessionFuture<'_, Vec<String>> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "blocking",
                "the bridge blocks through the daemon's own client",
            ))
        })
    }

    /// A bridge session makes and leaves groups through its own client, which the
    /// daemon still calls directly; this host says so rather than inventing it.
    fn group_create(
        &self,
        _name: &str,
        _participants: &[String],
    ) -> SessionFuture<'_, joney_session::SessionGroup> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "groups",
                "the bridge creates groups through the daemon's own client",
            ))
        })
    }

    /// A bridge session changes members through its own client.
    fn group_members(
        &self,
        _jid: &str,
        _action: &str,
        _participants: &[String],
    ) -> SessionFuture<'_, Vec<joney_session::SessionParticipant>> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "group members",
                "the bridge changes members through the daemon's own client",
            ))
        })
    }

    /// A bridge session leaves a group through its own client.
    fn group_leave(&self, _jid: &str) -> SessionFuture<'_, ()> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "leaving",
                "the bridge leaves groups through the daemon's own client",
            ))
        })
    }

    /// A bridge session answers group questions through its own client, which
    /// the daemon still calls directly; this host says so instead of guessing.
    fn group_info(&self, _jid: &str) -> SessionFuture<'_, joney_session::SessionGroup> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "groups",
                "the bridge answers group questions through the daemon's own client",
            ))
        })
    }

    /// The bridge's privacy routes are the daemon's own calls, which it still
    /// makes directly; this host says so rather than inventing settings.
    fn privacy(&self) -> SessionFuture<'_, joney_session::SessionPrivacy> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "privacy",
                "the bridge reads privacy through the daemon's own client",
            ))
        })
    }

    /// The bridge has no channel route, and the daemon does not call one.
    fn channel_info(&self, _id: &str) -> SessionFuture<'_, joney_session::SessionChannel> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "channels",
                "the bridge has no channel route; the sidecar asks the server directly",
            ))
        })
    }

    /// The bridge has no channel route, and the daemon does not call one.
    fn channels(&self) -> SessionFuture<'_, Vec<joney_session::SessionChannel>> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "channels",
                "the bridge has no channel route; the sidecar asks the server directly",
            ))
        })
    }

    /// The bridge has no channel route, and the daemon does not call one.
    fn channel_create(
        &self,
        _name: &str,
        _description: Option<&str>,
    ) -> SessionFuture<'_, joney_session::SessionChannel> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "creating a channel",
                "the bridge has no channel route; the sidecar asks the server directly",
            ))
        })
    }

    /// The bridge has no channel route, and the daemon does not call one.
    fn channel_messages(
        &self,
        _id: &str,
        _before: Option<&str>,
        _count: u32,
    ) -> SessionFuture<'_, Vec<joney_session::SessionMessage>> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "channel posts",
                "the bridge has no channel route; the sidecar asks the server directly",
            ))
        })
    }

    /// Posting a status is the bridge's own route, which the daemon still calls
    /// directly; this host says so rather than inventing one.
    fn send_status(
        &self,
        _kind: &str,
        _text: &str,
        _path: Option<&str>,
        _background: Option<&str>,
        _font: Option<&str>,
        _client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "statuses",
                "the bridge posts statuses through the daemon's own client",
            ))
        })
    }

    /// The bridge has no channel route, and the daemon does not call one.
    fn channel_follow(&self, _id: &str, _on: bool) -> SessionFuture<'_, ()> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "following",
                "the bridge has no channel route; the sidecar asks the server directly",
            ))
        })
    }

    /// The bridge has no channel route, and the daemon does not call one.
    fn channel_mute(&self, _id: &str, _on: bool) -> SessionFuture<'_, ()> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "muting",
                "the bridge has no channel route; the sidecar asks the server directly",
            ))
        })
    }

    /// Writing privacy is the sidecar's route: the bridge reads it through the
    /// daemon's own client and cannot set it.
    fn privacy_set(
        &self,
        _field: &str,
        _value: &str,
    ) -> SessionFuture<'_, joney_session::SessionPrivacy> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "privacy",
                "only the sidecar can change a privacy setting",
            ))
        })
    }

    /// The bridge's status routes are the daemon's own calls.
    fn status_privacy(&self) -> SessionFuture<'_, joney_session::SessionStatusAudience> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "status privacy",
                "the bridge reads this through the daemon's own client",
            ))
        })
    }

    /// A plain text send, with no reply and no mentions. The bridge can do both,
    /// but the seam's shape is one text to one chat; the daemon keeps using the
    /// bridge client directly for the richer sends until the sidecar grows them.
    fn send_text(&self, to: &str, text: &str, _client_id: &str) -> SessionFuture<'_, SentText> {
        let client = self.client.clone();
        let target = crate::as_send_target(to);
        let to = to.to_string();
        let text = text.to_string();
        Box::pin(async move {
            let sent = client
                .send_text(&target, &text, None, Vec::new(), None)
                .await
                .map_err(|e| SessionError::Transport(e.to_string()))?;
            Ok(SentText {
                id: sent.message_id,
                jid: to,
                // The bridge does not say when; the daemon stamps its own row.
                ts: None,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(last: &str) -> WireChat {
        WireChat {
            jid: "919999999999@s.whatsapp.net".into(),
            name: "Aarav".into(),
            last_message_time: last.into(),
            ephemeral_expiration: 0,
            created_at: String::new(),
            updated_at: String::new(),
            archived: false,
            labels: vec![],
        }
    }

    #[test]
    fn a_chat_maps_without_inventing_an_unread_count() {
        let chat = chat_from_wire(&wire("2026-12-24T09:00:00Z"));
        assert_eq!(chat.jid, "919999999999@s.whatsapp.net");
        assert_eq!(chat.name, "Aarav");
        // The bridge has no unread count, so it is absent rather than zero.
        assert_eq!(chat.unread, None);
        assert_eq!(chat.last_ts, Some(1_798_102_800_000));
    }

    #[test]
    fn a_timestamp_that_does_not_parse_is_absent_not_zero() {
        let chat = chat_from_wire(&wire(""));
        assert_eq!(chat.last_ts, None);
        let chat = chat_from_wire(&wire("yesterday"));
        assert_eq!(chat.last_ts, None);
    }
}
