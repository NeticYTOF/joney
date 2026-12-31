//! The websocket half of the bridge: one connection, one event stream.
//!
//! `GET /ws?device_id=<id>&events=*` speaks the same body an HTTP webhook would
//! deliver, wrapped in `{"code":"WEBHOOK_EVENT","message":"<event>","result":…}`.
//!
//! Two facts from the bridge's docs shape this module:
//!
//! - **Events missed while the socket is down are not replayed.** The daemon
//!   refetches on reconnect; this module only reports the gap.
//! - **A socket that falls behind is disconnected by the server.** That is a
//!   reconnect, not an error, so it is surfaced as a closed stream rather than a
//!   failure the caller has to distinguish.

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

use crate::client::{BridgeConfig, BridgeError};
use crate::events::{self, BridgeEvent};
use crate::models::{WebhookBody, WsFrame};

/// A live socket to one bridge device.
pub struct Socket {
    inner: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    /// A ping is out and nothing has come back since.
    pinged: bool,
}

/// How long nothing may arrive before asking whether anyone is still there.
const QUIET: std::time::Duration = std::time::Duration::from_secs(30);

impl Socket {
    /// Connect. The URL is derived from the bridge's HTTP URL, so a bridge
    /// behind a path or a proxy keeps working.
    pub async fn connect(cfg: &BridgeConfig, device_id: &str) -> Result<Socket, BridgeError> {
        let mut url = cfg.base_url.clone();
        let scheme = match url.scheme() {
            "https" => "wss",
            _ => "ws",
        };
        url.set_scheme(scheme)
            .map_err(|_| BridgeError::Url("cannot build a websocket url".into()))?;
        let base = url.path().trim_end_matches('/').to_string();
        url.set_path(&format!("{base}/ws"));
        let slot = crate::client::escape(device_id, "");
        url.set_query(Some(&format!("device_id={slot}&events=*")));

        let mut request = url
            .as_str()
            .into_client_request()
            .map_err(|e| BridgeError::Url(e.to_string()))?;
        if let (Some(user), Some(pass)) = (&cfg.username, &cfg.password) {
            let raw = format!("{user}:{pass}");
            let encoded = crate::client::base64_encode(raw.as_bytes());
            request.headers_mut().insert(
                "authorization",
                format!("Basic {encoded}")
                    .parse()
                    .map_err(|_| BridgeError::Url("bad auth header".into()))?,
            );
        }

        let (inner, _resp) = tokio_tungstenite::connect_async(request)
            .await
            .map_err(|e| BridgeError::Unreachable(format!("websocket: {e}")))?;
        Ok(Socket { inner, pinged: false })
    }

    /// The next bridge event, or `None` when the socket closed.
    ///
    /// Non-event frames (ping, binary, the bridge's own status chatter) are
    /// skipped rather than surfaced: the daemon cares about events, and a
    /// caller that had to filter them would just duplicate this loop.
    pub async fn next_event(&mut self) -> Option<BridgeEvent> {
        loop {
            // A laptop that slept comes back holding a socket nobody is on the
            // other end of, and reading it would wait for ever. A quiet account
            // answers the ping; a dead line does not.
            let Ok(frame) = tokio::time::timeout(QUIET, self.inner.next()).await else {
                if self.pinged || !self.ping().await {
                    return None;
                }
                self.pinged = true;
                continue;
            };
            self.pinged = false;
            match frame {
                Some(Ok(Message::Text(text))) => {
                    if let Some(event) = decode_frame(&text) {
                        return Some(event);
                    }
                }
                Some(Ok(Message::Binary(bytes))) => {
                    if let Ok(text) = std::str::from_utf8(&bytes)
                        && let Some(event) = decode_frame(text)
                    {
                        return Some(event);
                    }
                }
                Some(Ok(Message::Close(_))) | None => return None,
                Some(Ok(_)) => continue,
                Some(Err(e)) => {
                    tracing::debug!(error = %e, "bridge socket read failed");
                    return None;
                }
            }
        }
    }

    /// A polite close. Best effort: a socket that is already gone is fine.
    pub async fn close(&mut self) {
        let _ = self.inner.close(None).await;
    }

    /// Ask whether the bridge is still there.
    pub async fn ping(&mut self) -> bool {
        self.inner.send(Message::Ping(Vec::new().into())).await.is_ok()
    }
}

/// One text frame, decoded. `None` for anything that is not an event body.
fn decode_frame(text: &str) -> Option<BridgeEvent> {
    let frame: WsFrame = serde_json::from_str(text).ok()?;
    let body: WebhookBody = frame.result?;
    if body.event.is_empty() {
        return None;
    }
    Some(events::parse(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_message_frame() {
        let frame = r#"{"code":"WEBHOOK_EVENT","message":"message","result":{
            "event":"message","device_id":"d1","device_jid":"me@s.whatsapp.net",
            "timestamp":"2026-12-24T06:30:00Z",
            "payload":{"id":"M1","chat_id":"c@s.whatsapp.net","from":"c@s.whatsapp.net",
                       "timestamp":"2026-12-24T06:30:00Z","is_from_me":false,"body":"yo"}}}"#;
        match decode_frame(frame) {
            Some(BridgeEvent::Message(m)) => assert_eq!(m.body, "yo"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn ignores_frames_without_a_body() {
        assert!(decode_frame(r#"{"code":"SUCCESS","message":"ok"}"#).is_none());
        assert!(decode_frame("not json").is_none());
        assert!(decode_frame(r#"{"code":"X","result":{"event":""}}"#).is_none());
    }
}
