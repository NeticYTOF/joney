//! The REST half of the bridge.
//!
//! One `reqwest::Client`, one base URL, basic auth on every call and the device
//! slot in `X-Device-Id` for everything that is device-scoped. Nothing in here
//! decides policy: no retries, no caching, no interpretation. The daemon owns
//! that, because it is the thing that knows whether the user is waiting.

use std::time::Duration;

use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde::de::DeserializeOwned;
use url::Url;

use crate::models::*;

/// How to reach one bridge.
#[derive(Debug, Clone)]
pub struct BridgeConfig {
    /// e.g. `http://127.0.0.1:3000`. A trailing path is kept, so a bridge
    /// behind `APP_BASE_PATH=/gowa` works.
    pub base_url: Url,
    pub username: Option<String>,
    pub password: Option<String>,
    /// The device slot this daemon speaks for. `None` means "the bridge's
    /// default device", which only some routes accept.
    pub device_id: Option<String>,
    pub timeout: Duration,
}

impl BridgeConfig {
    /// A config for a bridge on this machine with no auth, the way a fresh
    /// `docker run` starts.
    pub fn local() -> BridgeConfig {
        BridgeConfig {
            base_url: Url::parse("http://127.0.0.1:3000").expect("static url"),
            username: None,
            password: None,
            device_id: None,
            timeout: Duration::from_secs(20),
        }
    }
}

/// Everything that can go wrong talking to the bridge.
///
/// The daemon maps these onto [`joney_protocol::ErrorCode`]; nothing here
/// reaches the UI, which is why the messages can be blunt.
#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    #[error("the bridge is not reachable: {0}")]
    Unreachable(String),
    #[error("the bridge rejected the credentials (401)")]
    Unauthorized,
    /// 409 `DEVICE_NOT_READY`: paired slot that needs a reconnect or a pairing.
    #[error("device {device_id} is not ready: {detail}")]
    DeviceNotReady { device_id: String, detail: String },
    /// 429 from WhatsApp's own pacing, with the bridge's advice.
    #[error("sending is paced: {message}")]
    RateLimited { message: String, retry_after: Option<u64> },
    #[error("the bridge answered {status}: {body}")]
    Status { status: u16, body: String },
    /// A 200 with a body this client could not read. Almost always a bridge
    /// version whose shape moved.
    #[error("could not read the bridge's answer: {0}")]
    Decode(String),
    #[error("no device slot is selected")]
    NoDevice,
    #[error("bad bridge url: {0}")]
    Url(String),
}

impl BridgeError {
    fn from_status(status: StatusCode, body: String) -> BridgeError {
        match status {
            StatusCode::UNAUTHORIZED => BridgeError::Unauthorized,
            StatusCode::CONFLICT => BridgeError::DeviceNotReady {
                device_id: String::new(),
                detail: body,
            },
            StatusCode::TOO_MANY_REQUESTS => BridgeError::RateLimited {
                retry_after: serde_json::from_str::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|v| v["results"]["retry_after"].as_u64()),
                message: body,
            },
            other => BridgeError::Status {
                status: other.as_u16(),
                body,
            },
        }
    }
}

/// A REST client for one bridge.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    cfg: BridgeConfig,
}

impl Client {
    pub fn new(cfg: BridgeConfig) -> Result<Client, BridgeError> {
        let mut headers = HeaderMap::new();
        if let (Some(user), Some(pass)) = (&cfg.username, &cfg.password) {
            let raw = format!("{user}:{pass}");
            let encoded = base64_encode(raw.as_bytes());
            let mut value = HeaderValue::from_str(&format!("Basic {encoded}"))
                .map_err(|e| BridgeError::Url(e.to_string()))?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        let http = reqwest::Client::builder()
            .timeout(cfg.timeout)
            .user_agent(concat!("joney/", env!("CARGO_PKG_VERSION")))
            .default_headers(headers)
            .build()
            .map_err(|e| BridgeError::Unreachable(e.to_string()))?;
        Ok(Client { http, cfg })
    }

    pub fn config(&self) -> &BridgeConfig {
        &self.cfg
    }

    /// The same client, pointed at another slot.
    pub fn with_device(&self, device_id: impl Into<String>) -> Client {
        let mut cfg = self.cfg.clone();
        cfg.device_id = Some(device_id.into());
        Client {
            http: self.http.clone(),
            cfg,
        }
    }

    fn url(&self, path: &str) -> Result<Url, BridgeError> {
        let base = self.cfg.base_url.as_str().trim_end_matches('/');
        Url::parse(&format!("{base}{path}")).map_err(|e| BridgeError::Url(e.to_string()))
    }

    async fn send<T: DeserializeOwned>(
        &self,
        req: reqwest::RequestBuilder,
    ) -> Result<T, BridgeError> {
        let resp = req
            .send()
            .await
            .map_err(|e| BridgeError::Unreachable(e.to_string()))?;
        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| BridgeError::Unreachable(e.to_string()))?;
        if !status.is_success() {
            return Err(BridgeError::from_status(status, body));
        }
        let env: Envelope<T> = serde_json::from_str(&body).map_err(|e| {
            BridgeError::Decode(format!("{e}: {}", body.chars().take(300).collect::<String>()))
        })?;
        Ok(env.results)
    }

    async fn post_json<B: serde::Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, BridgeError> {
        let url = self.url(path)?;
        let mut req = self.http.post(url).json(body);
        if let Some(d) = &self.cfg.device_id {
            req = req.header("X-Device-Id", d);
        }
        self.send(req).await
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, BridgeError> {
        let url = self.url(path)?;
        let mut req = self.http.get(url).query(query);
        if let Some(d) = &self.cfg.device_id {
            req = req.header("X-Device-Id", d);
        }
        self.send(req).await
    }

    // -- app ------------------------------------------------------------

    /// `GET /app/info`. No device needed; this is what proves the bridge is up.
    pub async fn app_info(&self) -> Result<AppInfo, BridgeError> {
        self.get("/app/info", &[]).await
    }

    /// `GET /health`, for a cheap reachability probe that needs no auth shape.
    pub async fn health(&self) -> Result<(), BridgeError> {
        let url = self.url("/health")?;
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| BridgeError::Unreachable(e.to_string()))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(BridgeError::from_status(
                resp.status(),
                resp.text().await.unwrap_or_default(),
            ))
        }
    }

    // -- devices --------------------------------------------------------

    pub async fn devices(&self) -> Result<Vec<DeviceInfo>, BridgeError> {
        let list: DeviceList = self.get("/devices", &[]).await?;
        Ok(list.data)
    }

    pub async fn device_status(&self, device_id: &str) -> Result<DeviceStatus, BridgeError> {
        self.get(&format!("/devices/{device_id}/status"), &[]).await
    }

    pub async fn device_add(&self, display_name: &str) -> Result<DeviceAdded, BridgeError> {
        self.post_json("/devices", &DeviceAddBody { display_name })
            .await
    }

    pub async fn device_delete(&self, device_id: &str) -> Result<(), BridgeError> {
        let url = self.url(&format!("/devices/{device_id}"))?;
        let resp = self
            .http
            .delete(url)
            .send()
            .await
            .map_err(|e| BridgeError::Unreachable(e.to_string()))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(BridgeError::from_status(
                resp.status(),
                resp.text().await.unwrap_or_default(),
            ))
        }
    }

    /// `GET /devices/{id}/login`: the QR to draw, and how long it lives.
    pub async fn login_qr(&self, device_id: &str) -> Result<LoginQr, BridgeError> {
        self.get(&format!("/devices/{device_id}/login"), &[]).await
    }

    /// `POST /devices/{id}/login/code`: pair with a phone number instead.
    pub async fn login_code(&self, device_id: &str, phone: &str) -> Result<LoginCode, BridgeError> {
        self.post_json(
            &format!("/devices/{device_id}/login/code"),
            &LoginCodeBody { phone },
        )
        .await
    }

    pub async fn device_logout(&self, device_id: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(&format!("/devices/{device_id}/logout"), &serde_json::json!({}))
            .await?;
        Ok(())
    }

    pub async fn device_reconnect(&self, device_id: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/devices/{device_id}/reconnect"),
                &serde_json::json!({}),
            )
            .await?;
        Ok(())
    }

    /// Fetch a file the bridge serves under `/statics` (a QR image, or media
    /// after a download). Statics need the same basic auth when
    /// `/app/info` says `statics_require_auth`.
    pub async fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>, BridgeError> {
        let resp = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| BridgeError::Unreachable(e.to_string()))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(BridgeError::from_status(
                status,
                resp.text().await.unwrap_or_default(),
            ));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| BridgeError::Unreachable(e.to_string()))?;
        Ok(bytes.to_vec())
    }

    // -- chats ----------------------------------------------------------

    /// `GET /chats`. `archived` filters both ways; `label_id` is how the built-in
    /// Unread list is read.
    pub async fn chats(
        &self,
        archived: Option<bool>,
        label_id: Option<&str>,
        search: Option<&str>,
        limit: u32,
        offset: u32,
        include_labels: bool,
    ) -> Result<ChatPage, BridgeError> {
        let mut q: Vec<(&str, String)> = vec![
            ("limit", limit.to_string()),
            ("offset", offset.to_string()),
        ];
        if let Some(a) = archived {
            q.push(("archived", a.to_string()));
        }
        if let Some(l) = label_id {
            q.push(("label_id", l.to_string()));
        }
        if let Some(s) = search {
            q.push(("search", s.to_string()));
        }
        if include_labels {
            q.push(("include_labels", "true".to_string()));
        }
        self.get("/chats", &q).await
    }

    /// The query `GET /newsletter/messages` is asked with. Kept apart from the
    /// request so what it sends is a thing a test can read.
    fn newsletter_messages_query(newsletter_id: &str, count: u32) -> Vec<(&'static str, String)> {
        vec![
            ("newsletter_id", newsletter_id.to_string()),
            ("count", count.to_string()),
        ]
    }

    /// `GET /newsletter/messages`. A channel's latest posts with their counters.
    /// Following the channel is not required; WhatsApp keeps about a month.
    pub async fn newsletter_messages(
        &self,
        newsletter_id: &str,
        count: u32,
    ) -> Result<NewsletterMessagePage, BridgeError> {
        let q = Self::newsletter_messages_query(newsletter_id, count);
        self.get("/newsletter/messages", &q).await
    }

    /// `GET /newsletter/message-updates`. Counters only, for the posts after a
    /// server id: cheaper than fetching the posts again to refresh two numbers,
    /// which is what the bridge's own docs say it is for.
    pub async fn newsletter_message_updates(
        &self,
        newsletter_id: &str,
        after: i64,
        since: Option<i64>,
        count: u32,
    ) -> Result<NewsletterMessagePage, BridgeError> {
        let mut q = Self::newsletter_messages_query(newsletter_id, count);
        q.push(("after", after.to_string()));
        if let Some(since) = since {
            q.push(("since", since.to_string()));
        }
        self.get("/newsletter/message-updates", &q).await
    }

    /// `GET /chat/{jid}/messages`. Newest first, as the bridge returns it.
    pub async fn messages(
        &self,
        chat_jid: &str,
        limit: u32,
        offset: u32,
        search: Option<&str>,
    ) -> Result<MessagePage, BridgeError> {
        let path = format!("/chat/{}/messages", encode_jid(chat_jid));
        let mut q: Vec<(&str, String)> = vec![
            ("limit", limit.to_string()),
            ("offset", offset.to_string()),
        ];
        if let Some(s) = search {
            q.push(("search", s.to_string()));
        }
        self.get(&path, &q).await
    }

    /// `POST /chat/{jid}/history`: ask the phone for older messages. Answers
    /// immediately; the messages arrive later as history sync.
    pub async fn request_history(&self, chat_jid: &str, count: u32) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/chat/{}/history", encode_jid(chat_jid)),
                &HistoryBody { count },
            )
            .await?;
        Ok(())
    }

    pub async fn chat_read(&self, chat_jid: &str, read: bool) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/chat/{}/read", encode_jid(chat_jid)),
                &ReadBody { read },
            )
            .await?;
        Ok(())
    }

    pub async fn chat_pin(&self, chat_jid: &str, pinned: bool) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/chat/{}/pin", encode_jid(chat_jid)),
                &PinBody { pinned },
            )
            .await?;
        Ok(())
    }

    pub async fn chat_mute(
        &self,
        chat_jid: &str,
        muted: bool,
        duration_seconds: Option<i64>,
    ) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/chat/{}/mute", encode_jid(chat_jid)),
                &MuteBody {
                    muted,
                    duration_seconds,
                },
            )
            .await?;
        Ok(())
    }

    pub async fn chat_archive(&self, chat_jid: &str, archived: bool) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/chat/{}/archive", encode_jid(chat_jid)),
                &ArchiveBody { archived },
            )
            .await?;
        Ok(())
    }

    pub async fn chat_disappearing(
        &self,
        chat_jid: &str,
        duration: i64,
    ) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/chat/{}/disappearing", encode_jid(chat_jid)),
                &DisappearingBody { duration },
            )
            .await?;
        Ok(())
    }

    pub async fn chat_delete(&self, chat_jid: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/chat/{}/delete", encode_jid(chat_jid)),
                &serde_json::json!({}),
            )
            .await?;
        Ok(())
    }

    pub async fn chat_label(&self, chat_jid: &str, label_id: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/chat/{}/label", encode_jid(chat_jid)),
                &LabelBody { label_id },
            )
            .await?;
        Ok(())
    }

    // -- sending --------------------------------------------------------

    pub async fn send_text(
        &self,
        phone: &str,
        text: &str,
        reply_to: Option<&str>,
        mentions: Vec<String>,
        duration: Option<i64>,
    ) -> Result<SendResult, BridgeError> {
        self.post_json(
            "/send/message",
            &SendTextBody {
                phone,
                message: text,
                reply_message_id: reply_to,
                mentions,
                duration,
                background_color: None,
                text_color: None,
                font: None,
            },
        )
        .await
    }

    pub async fn send_poll(
        &self,
        phone: &str,
        question: &str,
        options: Vec<String>,
        max_answer: u32,
    ) -> Result<SendResult, BridgeError> {
        self.post_json(
            "/send/poll",
            &SendPollBody {
                phone,
                question,
                options,
                max_answer,
            },
        )
        .await
    }

    /// `/send/image`, `/send/file`, `/send/audio`, `/send/video`,
    /// `/send/sticker` — one multipart shape, five field names.
    pub async fn send_media(
        &self,
        endpoint: &str,
        field: &str,
        phone: &str,
        bytes: Vec<u8>,
        filename: &str,
        caption: Option<&str>,
        reply_to: Option<&str>,
        view_once: bool,
        voice_note: bool,
    ) -> Result<SendResult, BridgeError> {
        let mut form = reqwest::multipart::Form::new()
            .text("phone", phone.to_string())
            .part(
                field.to_string(),
                reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string()),
            );
        if let Some(c) = caption {
            form = form.text("caption", c.to_string());
        }
        if let Some(r) = reply_to {
            form = form.text("reply_message_id", r.to_string());
        }
        if view_once {
            form = form.text("view_once", "true".to_string());
        }
        if voice_note {
            form = form.text("ptt", "true".to_string());
        }
        let url = self.url(endpoint)?;
        let mut req = self.http.post(url).multipart(form);
        if let Some(d) = &self.cfg.device_id {
            req = req.header("X-Device-Id", d);
        }
        self.send(req).await
    }

    /// `POST /send/presence`: the account-wide online state. Turning this on
    /// stops the phone getting push notifications, which is why it is off by
    /// default and only sent when the user asked for it.
    pub async fn send_presence(&self, available: bool) -> Result<(), BridgeError> {
        let kind = if available { "available" } else { "unavailable" };
        let _: serde_json::Value = self
            .post_json("/send/presence", &PresenceBody { kind })
            .await?;
        Ok(())
    }

    /// `POST /send/chat-presence`: typing / recording in one chat.
    pub async fn chat_presence(&self, phone: &str, action: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/send/chat-presence", &ChatPresenceBody { phone, action })
            .await?;
        Ok(())
    }

    // -- messages -------------------------------------------------------

    pub async fn message_react(
        &self,
        message_id: &str,
        phone: &str,
        emoji: &str,
    ) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/message/{message_id}/reaction"),
                &ReactionBody { phone, emoji },
            )
            .await?;
        Ok(())
    }

    pub async fn message_edit(
        &self,
        message_id: &str,
        phone: &str,
        text: &str,
    ) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/message/{message_id}/update"),
                &EditBody {
                    phone,
                    message: text,
                    media_type: None,
                },
            )
            .await?;
        Ok(())
    }

    pub async fn message_revoke(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/message/{message_id}/revoke"),
                &serde_json::json!({ "phone": phone }),
            )
            .await?;
        Ok(())
    }

    /// Delete for this device only. Local, and the bridge's store is the only
    /// place it happens, which is exactly what "for me" means.
    pub async fn message_delete(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/message/{message_id}/delete"),
                &serde_json::json!({ "phone": phone }),
            )
            .await?;
        Ok(())
    }

    pub async fn message_star(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/message/{message_id}/star"),
                &serde_json::json!({ "phone": phone }),
            )
            .await?;
        Ok(())
    }

    pub async fn message_unstar(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/message/{message_id}/unstar"),
                &serde_json::json!({ "phone": phone }),
            )
            .await?;
        Ok(())
    }

    pub async fn message_read(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/message/{message_id}/read"),
                &serde_json::json!({ "phone": phone }),
            )
            .await?;
        Ok(())
    }

    /// `POST /message/{id}/played`: the receipt that turns a voice note's mic
    /// blue on the sender's phone.
    pub async fn message_played(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/message/{message_id}/played"),
                &serde_json::json!({ "phone": phone }),
            )
            .await?;
        Ok(())
    }

    /// `GET /message/{id}/download?phone=<chat jid>`. The bridge saves the file
    /// and answers with a URL; the daemon then fetches those bytes itself.
    pub async fn download_media(
        &self,
        message_id: &str,
        chat_jid: &str,
    ) -> Result<MediaDownload, BridgeError> {
        self.get(
            &format!("/message/{message_id}/download"),
            &[("phone", chat_jid.to_string())],
        )
        .await
    }

    // -- labels ---------------------------------------------------------

    pub async fn labels(&self) -> Result<Vec<WireLabel>, BridgeError> {
        let list: LabelList = self.get("/labels", &[]).await?;
        Ok(list.data)
    }

    // -- users ----------------------------------------------------------

    pub async fn user_info(&self, phone: &str) -> Result<UserInfo, BridgeError> {
        self.get("/user/info", &[("phone", phone.to_string())]).await
    }

    pub async fn user_avatar(&self, phone: &str) -> Result<Vec<u8>, BridgeError> {
        let url = self.url("/user/avatar")?;
        let mut req = self.http.get(url).query(&[("phone", phone)]);
        if let Some(d) = &self.cfg.device_id {
            req = req.header("X-Device-Id", d);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| BridgeError::Unreachable(e.to_string()))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(BridgeError::from_status(
                status,
                resp.text().await.unwrap_or_default(),
            ));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| BridgeError::Unreachable(e.to_string()))?;
        Ok(bytes.to_vec())
    }

    pub async fn user_check(&self, phone: &str) -> Result<serde_json::Value, BridgeError> {
        self.get("/user/check", &[("phone", phone.to_string())]).await
    }

    pub async fn contacts(&self) -> Result<Vec<WireContact>, BridgeError> {
        let list: ContactList = self.get("/user/my/contacts", &[]).await?;
        Ok(list.data)
    }

    pub async fn block(&self, phone: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/user/block", &serde_json::json!({ "phone": phone }))
            .await?;
        Ok(())
    }

    pub async fn unblock(&self, phone: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/user/unblock", &serde_json::json!({ "phone": phone }))
            .await?;
        Ok(())
    }

    /// `POST /user/pushname`: the account's own display name.
    pub async fn set_pushname(&self, name: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/user/pushname", &serde_json::json!({ "pushname": name }))
            .await?;
        Ok(())
    }

    /// `POST /user/about`: the account's own about text.
    pub async fn set_about(&self, about: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/user/about", &serde_json::json!({ "about": about }))
            .await?;
        Ok(())
    }

    pub async fn presence_subscribe(&self, phone: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                "/user/presence/subscribe",
                &PresenceSubscribeBody { phone },
            )
            .await?;
        Ok(())
    }

    // -- groups ---------------------------------------------------------

    pub async fn group_info(&self, group_jid: &str) -> Result<GroupInfo, BridgeError> {
        self.get("/group/info", &[("group_id", group_jid.to_string())])
            .await
    }

    pub async fn group_participants(
        &self,
        group_jid: &str,
    ) -> Result<Vec<GroupMember>, BridgeError> {
        let list: GroupParticipants = self
            .get("/group/participants", &[("group_id", group_jid.to_string())])
            .await?;
        Ok(list.data)
    }

    /// `POST /group/participants{,/remove,/promote,/demote}`. One shape, four
    /// routes, so the action is a parameter rather than four near-copies.
    pub async fn group_update_participants(
        &self,
        group_jid: &str,
        participants: &[String],
        action: GroupAction,
    ) -> Result<(), BridgeError> {
        let path = match action {
            GroupAction::Add => "/group/participants",
            GroupAction::Remove => "/group/participants/remove",
            GroupAction::Promote => "/group/participants/promote",
            GroupAction::Demote => "/group/participants/demote",
        };
        let body = serde_json::json!({
            "group_id": group_jid,
            "participants": participants,
        });
        let _: serde_json::Value = self.post_json(path, &body).await?;
        Ok(())
    }

    pub async fn set_group_name(&self, group_jid: &str, name: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/group/name", &serde_json::json!({ "group_id": group_jid, "name": name }))
            .await?;
        Ok(())
    }

    pub async fn set_group_topic(&self, group_jid: &str, topic: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/group/topic", &serde_json::json!({ "group_id": group_jid, "topic": topic }))
            .await?;
        Ok(())
    }

    pub async fn set_group_locked(&self, group_jid: &str, locked: bool) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/group/locked", &serde_json::json!({ "group_id": group_jid, "locked": locked }))
            .await?;
        Ok(())
    }

    pub async fn set_group_announce(&self, group_jid: &str, announce: bool) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/group/announce", &serde_json::json!({ "group_id": group_jid, "announce": announce }))
            .await?;
        Ok(())
    }

    pub async fn set_group_member_add_mode(&self, group_jid: &str, mode: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/group/member-add-mode", &serde_json::json!({ "group_id": group_jid, "mode": mode }))
            .await?;
        Ok(())
    }

    pub async fn set_group_join_approval(&self, group_jid: &str, required: bool) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/group/join-approval", &serde_json::json!({ "group_id": group_jid, "required": required }))
            .await?;
        Ok(())
    }

    /// The invite link, or a fresh one when `reset` is set.
    pub async fn group_invite_link(&self, group_jid: &str, reset: bool) -> Result<String, BridgeError> {
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct Invite {
            invite_link: String,
            link: String,
        }
        let r: Invite = self
            .get(
                "/group/invite-link",
                &[("group_id", group_jid.to_string()), ("reset", reset.to_string())],
            )
            .await?;
        Ok(if r.invite_link.is_empty() { r.link } else { r.invite_link })
    }

    pub async fn group_join(&self, link: String) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/group/join-with-link", &serde_json::json!({ "link": link }))
            .await?;
        Ok(())
    }

    pub async fn group_requests(&self, group_jid: &str) -> Result<Vec<serde_json::Value>, BridgeError> {
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct List {
            data: Vec<serde_json::Value>,
        }
        let l: List = self
            .get("/group/participant-requests", &[("group_id", group_jid.to_string())])
            .await?;
        Ok(l.data)
    }

    pub async fn group_request(&self, group_jid: &str, participant: &str, approve: bool) -> Result<(), BridgeError> {
        let path = if approve {
            "/group/participant-requests/approve"
        } else {
            "/group/participant-requests/reject"
        };
        let _: serde_json::Value = self
            .post_json(path, &serde_json::json!({ "group_id": group_jid, "participants": [participant] }))
            .await?;
        Ok(())
    }

    /// `POST /message/{id}/poll-vote`. An empty list withdraws the vote.
    pub async fn poll_vote(&self, message_id: &str, phone: &str, options: Vec<String>) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json(
                &format!("/message/{message_id}/poll-vote"),
                &serde_json::json!({ "phone": phone, "options": options }),
            )
            .await?;
        Ok(())
    }

    pub async fn set_profile_photo(&self, bytes: Vec<u8>, filename: &str) -> Result<(), BridgeError> {
        let form = reqwest::multipart::Form::new().part(
            "avatar",
            reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string()),
        );
        let url = self.url("/user/avatar")?;
        let mut req = self.http.post(url).multipart(form);
        if let Some(d) = &self.cfg.device_id {
            req = req.header("X-Device-Id", d);
        }
        let _: serde_json::Value = self.send(req).await?;
        Ok(())
    }

    pub async fn group_leave(&self, group_jid: &str) -> Result<(), BridgeError> {
        let _: serde_json::Value = self
            .post_json("/group/leave", &serde_json::json!({ "group_id": group_jid }))
            .await?;
        Ok(())
    }

    pub async fn group_invite(&self, group_jid: &str) -> Result<String, BridgeError> {
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct Invite {
            invite_link: String,
        }
        let r: Invite = self
            .get(
                "/group/invite-link",
                &[("group_id", group_jid.to_string())],
            )
            .await?;
        Ok(r.invite_link)
    }
}

/// Percent-encode a JID for a path segment. A JID's `@` and `.` are fine in a
/// path, but `%40` is accepted too and is what a shell will not mangle.
fn encode_jid(jid: &str) -> String {
    jid.replace('@', "%40")
}

/// Minimal base64 for the basic-auth header, so this crate does not pull a
/// dependency in for twelve bytes.
pub(crate) fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A channel post's counters come out of the envelope the bridge really
    /// sends, with the two numbers kept apart from the words.
    #[test]
    fn newsletter_posts_carry_their_counters() {
        let body = r#"{
          "code": "SUCCESS",
          "message": "Success get newsletter messages",
          "results": {
            "data": [
              {"server_id": 123, "message_id": "3EB0AAAA", "type": "text",
               "timestamp": "2026-06-30T10:00:00Z", "views_count": 42,
               "forwards_count": 7, "reaction_counts": {"thumbs": 5}, "text": "hello"},
              {"server_id": 124, "message_id": "3EB0BBBB", "views_count": 0,
               "forwards_count": 0}
            ],
            "next_before": 123
          }
        }"#;
        let env: crate::models::Envelope<crate::models::NewsletterMessagePage> =
            serde_json::from_str(body).expect("the bridge's own body parses");
        let page = env.results;
        assert_eq!(page.data.len(), 2, "both posts are read");
        assert_eq!(page.data[0].message_id, "3EB0AAAA");
        assert_eq!(page.data[0].views_count, Some(42), "views are read");
        assert_eq!(page.data[0].forwards_count, Some(7), "forwards are read");
        assert_eq!(page.data[0].reaction_counts.get("thumbs"), Some(&5));
        assert_eq!(page.data[0].server_id, Some(123));
        assert_eq!(page.next_before, Some(123), "the next page's cursor is kept");
        // A post on a channel the account does not administer reports zero views,
        // which is the number that must not be drawn as a fact.
        assert_eq!(page.data[1].views_count, Some(0));
        assert_eq!(page.data[1].forwards_count, Some(0));
    }

    /// The query the messages call sends, including the channel's jid with its
    /// `@`, which a query string carries as it is.
    #[test]
    fn the_newsletter_query_names_the_channel_and_the_count() {
        let q = Client::newsletter_messages_query("1203630@newsletter", 25);
        assert!(q.contains(&("newsletter_id", String::from("1203630@newsletter"))));
        assert!(q.contains(&("count", String::from("25"))));
    }

    #[test]
    fn basic_auth_encoding() {
        assert_eq!(base64_encode(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(base64_encode(b"a"), "YQ==");
        assert_eq!(base64_encode(b"ab"), "YWI=");
        assert_eq!(base64_encode(b"abc"), "YWJj");
    }

    #[test]
    fn jids_are_path_safe() {
        assert_eq!(encode_jid("a@g.us"), "a%40g.us");
    }
}
