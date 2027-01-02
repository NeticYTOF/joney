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

/// Which slot to speak to: the config's when it names one, otherwise the one the bridge lists -
/// the slot the link made and the daemon is speaking for. An empty id asked the bridge about a
/// device called `""`, and its 404 read as a broken bridge (found against gowa v10.9.0 on 2 January).
async fn device_for(client: &Client, named: &str) -> Result<String, SessionError> {
    let named = named.trim();
    if !named.is_empty() {
        return Ok(named.to_string());
    }
    match client.devices().await {
        Ok(list) => match list.first().map(|d| d.id.clone()) {
            Some(id) if !id.is_empty() => Ok(id),
            _ => Err(SessionError::refused(
                "nothing to talk to",
                "the bridge has no device slot yet; it makes one when it first connects",
            )),
        },
        Err(e) => Err(SessionError::Transport(e.plain())),
    }
}

impl SessionHost for BridgeHost {
    fn name(&self) -> &'static str {
        "bridge"
    }

    fn pair_start(&self) -> SessionFuture<'_, Pairing> {
        let client = self.client.clone();
        let device_id = self.device_id.clone();
        Box::pin(async move {
            let device_id = device_for(&client, &device_id).await?;
            let qr = match client.login_qr(&device_id).await {
                Ok(qr) => qr,
                Err(e) => {
                    // "the bridge answered 404: Not Found" is a status with nothing a person can do
                    // with it. The one fact that turns it into something actionable is whether the
                    // bridge knows the device it refused for, and that is one request away.
                    let listed = client
                        .devices()
                        .await
                        .map(|list| list.iter().any(|d| d.id == device_id))
                        .unwrap_or(false);
                    let where_it_is = if listed {
                        "the bridge lists that device, so it is refusing to start a pairing for a slot it knows"
                    } else {
                        "and the bridge's list does not have that device"
                    };
                    return Err(SessionError::refused(
                        &format!("the bridge would not start a pairing for device {device_id}"),
                        format!("{} - {where_it_is}", e.plain()),
                    ));
                }
            };
            let png = client
                .fetch_bytes(&qr.qr_link)
                .await
                .map_err(|e| SessionError::Transport(e.plain()))?;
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
            let device_id = device_for(&client, &device_id).await?;
            let status: models::DeviceStatus = client
                .device_status(&device_id)
                .await
                .map_err(|e| SessionError::Transport(e.plain()))?;
            Ok(SessionState {
                paired: status.is_logged_in,
                connected: status.is_connected,
                me: if status.jid.is_empty() {
                    None
                } else {
                    Some(status.jid)
                },
            })
        })
    }

    /// Every conversation the bridge will list, page by page.
    ///
    /// This asked for 200 in one request, which is more than the bridge will answer - a
    /// validation error waiting for its first caller, and nothing called it. A page is 100
    /// now, which is what the bridge's own docs describe, and the pages are followed to the
    /// end: a chat list that stopped at the first page would be a partial list with nothing
    /// saying so, and this trait's whole rule is that a host which cannot answer says so
    /// rather than answering with something plausible and short.
    fn list_chats(&self) -> SessionFuture<'_, Vec<SessionChat>> {
        /// One page. The bridge documents a list page as `{limit, offset, total}` and
        /// answers 25 by default; asking for more than the cap is what went wrong before.
        const PAGE: u32 = 100;
        /// A bridge that keeps saying there is more, for ever, is a bug worth naming
        /// rather than a loop to sit in.
        const MAX_PAGES: u32 = 1000;

        let client = self.client.clone();
        Box::pin(async move {
            let mut out: Vec<SessionChat> = Vec::new();
            let mut offset: u32 = 0;
            for _ in 0..MAX_PAGES {
                let page = client
                    .chats(None, None, None, PAGE, offset, false)
                    .await
                    .map_err(|e| SessionError::Transport(e.plain()))?;
                let got = page.data.len() as u32;
                out.extend(page.data.iter().map(chat_from_wire));
                offset += got;
                // Done when the page was short, or when the bridge's own total says so.
                // `total` of zero means it did not say, which a short page covers.
                if got < PAGE || (page.pagination.total > 0 && i64::from(offset) >= page.pagination.total) {
                    return Ok(out);
                }
            }
            Err(SessionError::Refused {
                what: String::from("the chat list"),
                why: format!("the bridge kept saying there were more after {MAX_PAGES} pages"),
            })
        })
    }

    fn logout(&self) -> SessionFuture<'_, ()> {
        let client = self.client.clone();
        let device_id = self.device_id.clone();
        Box::pin(async move {
            let device_id = device_for(&client, &device_id).await?;
            match client.device_logout(&device_id).await {
                Ok(()) => Ok(()),
                // The bridge answers 404 for a device with no session: that is its "there is
                // nothing to log out", not a route that is missing. "the bridge answered 404: Not
                // Found" sends a person looking for a broken bridge (found by driving logout
                // against gowa v10.9.0 on 2 January, unlinked).
                Err(crate::BridgeError::Status { status: 404, .. }) => {
                    Err(SessionError::refused(
                        "nothing to log out",
                        "the bridge does not know that device, or it has no session to unlink",
                    ))
                }
                Err(e) => Err(SessionError::Transport(e.plain())),
            }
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
        let kind = match kind {
            "image" => joney_protocol::MediaKind::Image,
            "video" => joney_protocol::MediaKind::Video,
            "gif" => joney_protocol::MediaKind::Gif,
            "audio" => joney_protocol::MediaKind::Audio,
            "voice" => joney_protocol::MediaKind::Voice,
            "sticker" => joney_protocol::MediaKind::Sticker,
            "document" => joney_protocol::MediaKind::Document,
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
                    &target,
                    crate::Upload {
                        kind,
                        bytes,
                        filename: &filename,
                        caption: if caption.is_empty() { None } else { Some(caption.as_str()) },
                        reply_to: None,
                        view_once: false,
                    },
                )
                .await
                .map_err(|e| SessionError::Transport(e.send_plain()))?;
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
                .send_text(&target, &text, None, Vec::new(), None, None)
                .await
                .map_err(|e| SessionError::Transport(e.send_plain()))?;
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
