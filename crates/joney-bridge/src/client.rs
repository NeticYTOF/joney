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

/// How long a file may take. The ordinary timeout is for a question and an
/// answer, and a video on a slow line is neither.
const FILE_TIMEOUT: Duration = Duration::from_secs(600);

/// How long a send may take. Longer than the bridge's own request deadline, which is 45 s
/// (`middleware.DefaultRequestTimeout` on the bridge), so that the bridge decides a send timed out
/// and not this side: a send abandoned here may still land, and the person is then looking at one
/// message and a sentence saying it failed. A read is the opposite trade - abandoning it costs a
/// redraw - so reads keep `BridgeConfig::timeout`, and only sends get this.
const SEND_TIMEOUT: Duration = Duration::from_secs(75);

/// Where a status is sent: a chat like any other, as far as sending goes.
pub const STATUS: &str = "status@broadcast";

/// A file on its way out.
pub struct Upload<'a> {
    pub kind: joney_protocol::MediaKind,
    pub bytes: Vec<u8>,
    pub filename: &'a str,
    pub caption: Option<&'a str>,
    pub reply_to: Option<&'a str>,
    pub view_once: bool,
}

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
    #[error("this account is not linked or not connected: {detail}")]
    DeviceNotReady { detail: String },
    /// 429 from WhatsApp's own pacing, with the bridge's advice.
    #[error("sending is paced: {message}")]
    RateLimited { message: String, retry_after: Option<u64> },
    /// 504 `GATEWAY_TIMEOUT`, or this client's own deadline: the bridge was there and WhatsApp was
    /// not, or was too slow to answer. A different thing from a bridge that is not running.
    #[error("WhatsApp did not answer in time: {detail}")]
    Timeout { detail: String },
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
    /// A file route answered with no link at all. Nothing about the address the bridge was asked
    /// on is wrong, so this must not read as a complaint about it.
    #[error("the bridge gave no link for that file")]
    NoLink,
    /// A request whose subject was never named: an empty device id, an empty chat address.
    #[error("a request named nothing: the device or chat it is about was blank")]
    NothingNamed,
    /// The bytes came back and could not be written where they belong. Not a bridge failure, but
    /// it travels the same way: whoever asked for the file is the one who has to hear it.
    #[error("the file could not be saved: {0}")]
    Write(String),
    /// A refusal whose meaning came from the bridge's `code`, not from the status. The sentence
    /// is the whole error, because the status would have said something else.
    #[error("{message}")]
    Refused { message: String },
}

/// A transport failure, told apart: a bridge that never answered is not a bridge that is not
/// there. Both used to arrive as "not reachable", which sends a person to check a process that is
/// running fine.
fn transport(e: reqwest::Error) -> BridgeError {
    if e.is_timeout() {
        BridgeError::Timeout {
            detail: e.to_string(),
        }
    } else {
        BridgeError::Unreachable(e.to_string())
    }
}

impl BridgeError {
    /// The sentence a person reads.
    ///
    /// A paced send is the one case where the client's own words would be a promise it does not
    /// keep: the bridge says "Retry in 90 seconds" and nothing here waits ninety seconds, because
    /// the send has already returned to the interface. So the number is given as information - when
    /// sends will be taken again - and not as something this side is about to do.
    pub fn plain(&self) -> String {
        match self {
            BridgeError::RateLimited {
                message,
                retry_after: Some(secs),
            } => {
                // The bridge's sentence ends with its own retry promise
                // (`pkg/error/whatsapp_error.go`: "Send pacing: %s. Retry in %d seconds.").
                let tail = format!(". Retry in {secs} seconds.");
                let reason = message.strip_suffix(tail.as_str()).unwrap_or(message);
                format!("{reason}. WhatsApp will take sends again in about {secs} seconds.")
            }
            // The bridge's own 504 sentence is about its side of it ("Request timed out waiting
            // for WhatsApp server response"); the person waiting needs the plain fact.
            BridgeError::Timeout { .. } => String::from("WhatsApp did not answer in time."),
            other => other.to_string(),
        }
    }

    /// The sentence for a send that failed.
    ///
    /// A timeout is the one failure that does not say whether the message went out: the bridge gave
    /// up waiting, and WhatsApp may have taken the message anyway. So the sentence says that,
    /// instead of inviting a second copy of something that already landed.
    pub fn send_plain(&self) -> String {
        match self {
            BridgeError::Timeout { .. } => String::from(
                "WhatsApp did not answer in time. The message may still have gone out, so check the chat before sending it again.",
            ),
            other => other.plain(),
        }
    }

    fn from_status(status: StatusCode, raw: String) -> BridgeError {
        let json = serde_json::from_str::<serde_json::Value>(&raw).unwrap_or_default();
        let body = match json["message"].as_str() {
            Some(said) if !said.is_empty() => said.to_string(),
            _ => raw.chars().take(300).collect(),
        };
        // A status code is a category; the `code` is the meaning, and anything that maps a status
        // alone will eventually tell somebody the wrong thing. The bridge answers 409 for three
        // different conditions and 429 for two, and says which in `code`
        // (`pkg/error/whatsapp_error.go`, and the comment on `SendPacingError` there is explicit
        // that the code is what tells a client the difference). So the pairs below are read
        // together, and a code this build does not know keeps the bridge's own sentence rather
        // than guessing which of its meanings it was.
        let code = json["code"].as_str().unwrap_or_default();
        match (status, code) {
            (StatusCode::UNAUTHORIZED, _) => BridgeError::Unauthorized,
            (StatusCode::CONFLICT, "DEVICE_NOT_READY") => BridgeError::DeviceNotReady { detail: body },
            (StatusCode::CONFLICT, "DEVICE_ALREADY_EXISTS") => BridgeError::Refused {
                message: String::from("That device slot is already in use."),
            },
            (StatusCode::CONFLICT, "CALL_STATE_CONFLICT") => BridgeError::Refused {
                message: String::from("The call was not in a state that allows that."),
            },
            (StatusCode::TOO_MANY_REQUESTS, "SEND_PACING_LIMITED") => BridgeError::RateLimited {
                retry_after: json["results"]["retry_after"].as_u64(),
                message: body,
            },
            (StatusCode::TOO_MANY_REQUESTS, "WA_REACHOUT_TIMELOCK") => BridgeError::Refused {
                message: String::from(
                    "WhatsApp is not accepting sends from this account right now. That is their limit, not joney's.",
                ),
            },
            (StatusCode::GATEWAY_TIMEOUT, _) => BridgeError::Timeout { detail: body },
            (other, _) => BridgeError::Status {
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
    /// The same thing without the bridge's password, for links that lead
    /// somewhere else: a profile picture lives on WhatsApp's own servers.
    outside: reqwest::Client,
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
            .map_err(transport)?;
        let outside = reqwest::Client::builder()
            .timeout(cfg.timeout)
            .build()
            .map_err(transport)?;
        Ok(Client { http, outside, cfg })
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
            outside: self.outside.clone(),
            cfg,
        }
    }

    fn url(&self, path: &str) -> Result<Url, BridgeError> {
        // A path with an empty segment is a request about nothing: `/devices//proxy` is a device
        // whose id was never given, `/chat//messages` is a chat with no address. Both used to go out
        // and come back as the bridge's opinion of an address nobody named. Refused here, where
        // every route passes, rather than at each of the calls that build one.
        if path.trim_start_matches('/').split('/').any(str::is_empty) {
            return Err(BridgeError::NothingNamed);
        }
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
            .map_err(transport)?;
        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(transport)?;
        if !status.is_success() {
            return Err(BridgeError::from_status(status, body));
        }
        let short = || body.chars().take(300).collect::<String>();
        let env: Envelope<T> = serde_json::from_str(&body)
            .map_err(|e| BridgeError::Decode(format!("{e}: {}", short())))?;
        env.results
            .ok_or_else(|| BridgeError::Decode(format!("no results in {}", short())))
    }

    /// Send something whose answer is only "it worked".
    ///
    /// The bridge leaves `results` out of those answers altogether, so asking
    /// for it would turn every success into a decode error.
    async fn send_ok(&self, req: reqwest::RequestBuilder) -> Result<(), BridgeError> {
        let resp = req
            .send()
            .await
            .map_err(transport)?;
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        Err(BridgeError::from_status(
            status,
            resp.text().await.unwrap_or_default(),
        ))
    }

    /// A request to `path` that says which device slot it is about.
    fn request(&self, method: reqwest::Method, path: &str) -> Result<reqwest::RequestBuilder, BridgeError> {
        let req = self.http.request(method, self.url(path)?);
        Ok(match &self.cfg.device_id {
            Some(d) => req.header("X-Device-Id", escape(d, "@:")),
            None => req,
        })
    }

    async fn post_ok<B: serde::Serialize>(&self, path: &str, body: &B) -> Result<(), BridgeError> {
        self.send_ok(self.request(reqwest::Method::POST, path)?.json(body))
            .await
    }

    async fn post_json<B: serde::Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, BridgeError> {
        self.send(self.request(reqwest::Method::POST, path)?.json(body))
            .await
    }

    /// A JSON post that puts something on WhatsApp, with the send deadline.
    async fn post_json_send<B: serde::Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T, BridgeError> {
        self.send(
            self.request(reqwest::Method::POST, path)?
                .timeout(SEND_TIMEOUT)
                .json(body),
        )
        .await
    }

    /// A JSON body on a method other than POST: `PATCH` and `PUT` both appear on the device admin
    /// routes, and their answers carry `results` like every other read.
    async fn send_json<B: serde::Serialize, T: DeserializeOwned>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &B,
    ) -> Result<T, BridgeError> {
        self.send(self.request(method, path)?.json(body)).await
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, BridgeError> {
        self.send(self.request(reqwest::Method::GET, path)?.query(query))
            .await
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
            .map_err(transport)?;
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
        self.get(&format!("/devices/{}/status", escape(device_id, "@")), &[]).await
    }

    /// `POST /devices`: an empty slot for a phone to be linked to. The bridge
    /// starts with none.
    pub async fn device_add(&self, device_id: &str) -> Result<DeviceAdded, BridgeError> {
        self.post_json("/devices", &DeviceAddBody { device_id }).await
    }

    /// `GET /metrics`: the bridge's own counters. A bridge built without the operations routes
    /// answers 404, which is the caller's to interpret: `Diagnostics` treats it as "not served".
    pub async fn metrics(&self) -> Result<serde_json::Value, BridgeError> {
        self.get("/metrics", &[]).await
    }

    /// `GET /app/metrics`, the same counters at the app level.
    pub async fn app_metrics(&self) -> Result<serde_json::Value, BridgeError> {
        self.get("/app/metrics", &[]).await
    }

    // -- device admin ---------------------------------------------------
    //
    // Eight routes a person reaches through a settings screen: pairing a passkey, the webhook the
    // bridge posts events to, and the proxy one device goes out through. Each answers `results` as
    // an object whose shape belongs to the bridge, so they come back as JSON rather than as a struct
    // this side would have to keep in step with a bridge version.

    /// `GET /devices/{id}/passkey`: the pairing challenge and where the handoff got to.
    pub async fn device_passkey(&self, device_id: &str) -> Result<serde_json::Value, BridgeError> {
        self.get(&format!("/devices/{}/passkey", escape(device_id, "@")), &[]).await
    }

    /// `POST /devices/{id}/passkey/response`: the assertion the passkey produced.
    pub async fn device_passkey_response(
        &self,
        device_id: &str,
        assertion: &serde_json::Value,
    ) -> Result<serde_json::Value, BridgeError> {
        self.post_json(
            &format!("/devices/{}/passkey/response", escape(device_id, "@")),
            assertion,
        )
        .await
    }

    /// `POST /devices/{id}/passkey/confirm`: the pairing is done on the phone.
    pub async fn device_passkey_confirm(
        &self,
        device_id: &str,
    ) -> Result<serde_json::Value, BridgeError> {
        self.post_json(
            &format!("/devices/{}/passkey/confirm", escape(device_id, "@")),
            &serde_json::json!({}),
        )
        .await
    }

    /// `GET /devices/{id}/webhook`: the url, whether a secret is set, and the subscribed events.
    pub async fn device_webhook(&self, device_id: &str) -> Result<serde_json::Value, BridgeError> {
        self.get(&format!("/devices/{}/webhook", escape(device_id, "@")), &[]).await
    }

    /// `PATCH /devices/{id}/webhook`: only the fields present in the patch are changed.
    pub async fn device_webhook_patch(
        &self,
        device_id: &str,
        patch: &serde_json::Value,
    ) -> Result<serde_json::Value, BridgeError> {
        self.send_json(
            reqwest::Method::PATCH,
            &format!("/devices/{}/webhook", escape(device_id, "@")),
            patch,
        )
        .await
    }

    /// `GET /devices/{id}/proxy`: the proxy this one device goes out through.
    pub async fn device_proxy(&self, device_id: &str) -> Result<serde_json::Value, BridgeError> {
        self.get(&format!("/devices/{}/proxy", escape(device_id, "@")), &[]).await
    }

    /// `PUT /devices/{id}/proxy`. An empty url puts the device back on the bridge's own proxy, which
    /// is why the argument is a string rather than an `Option`: empty is the meaningful value.
    pub async fn device_proxy_set(
        &self,
        device_id: &str,
        proxy_url: &str,
    ) -> Result<serde_json::Value, BridgeError> {
        self.send_json(
            reqwest::Method::PUT,
            &format!("/devices/{}/proxy", escape(device_id, "@")),
            &serde_json::json!({ "proxy_url": proxy_url }),
        )
        .await
    }

    /// `POST /devices/{id}/proxy/check`. Without a url it checks the device's current proxy.
    pub async fn device_proxy_check(
        &self,
        device_id: &str,
        proxy_url: Option<&str>,
    ) -> Result<serde_json::Value, BridgeError> {
        let body = match proxy_url {
            Some(url) => serde_json::json!({ "proxy_url": url }),
            None => serde_json::json!({}),
        };
        self.send_json(
            reqwest::Method::POST,
            &format!("/devices/{}/proxy/check", escape(device_id, "@")),
            &body,
        )
        .await
    }

    /// `GET /devices/{id}`: one slot, the same object the list holds.
    pub async fn device_get(&self, device_id: &str) -> Result<serde_json::Value, BridgeError> {
        self.get(&format!("/devices/{}", escape(device_id, "@")), &[]).await
    }

    /// `GET /group/participants/export`: the group's members as CSV, five columns.
    ///
    /// The bridge answers the file itself rather than a url to it, so this is the one read that
    /// returns bytes and not JSON. The daemon writes them down; nothing here parses them.
    pub async fn participants_export(&self, group_jid: &str) -> Result<Vec<u8>, BridgeError> {
        let req = self
            .request(reqwest::Method::GET, "/group/participants/export")?
            .query(&[("group_id", group_jid)]);
        let resp = req.send().await.map_err(transport)?;
        let status = resp.status();
        if !status.is_success() {
            return Err(BridgeError::from_status(
                status,
                resp.text().await.unwrap_or_default(),
            ));
        }
        Ok(resp.bytes().await.map_err(transport)?.to_vec())
    }

    pub async fn device_delete(&self, device_id: &str) -> Result<(), BridgeError> {
        let url = self.url(&format!("/devices/{}", escape(device_id, "@")))?;
        let resp = self
            .http
            .delete(url)
            .send()
            .await
            .map_err(transport)?;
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
        self.get(&format!("/devices/{}/login", escape(device_id, "@")), &[]).await
    }

    /// `POST /devices/{id}/login/code`: pair with a phone number instead.
    pub async fn login_code(&self, device_id: &str, phone: &str) -> Result<LoginCode, BridgeError> {
        self.post_json(
            &format!("/devices/{}/login/code", escape(device_id, "@")),
            &LoginCodeBody { phone },
        )
        .await
    }

    pub async fn device_logout(&self, device_id: &str) -> Result<(), BridgeError> {
        self
            .post_ok(&format!("/devices/{}/logout", escape(device_id, "@")), &serde_json::json!({}))
            .await
    }

    pub async fn device_reconnect(&self, device_id: &str) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/devices/{}/reconnect", escape(device_id, "@")),
                &serde_json::json!({}),
            )
            .await
    }

    /// The address a file link means.
    ///
    /// The bridge serves its QR from its own statics and may answer with a path rather than a
    /// whole URL (`/statics/qr.png`, with `base_path` in front when it is mounted under one). A
    /// path is the bridge talking about itself, so it is resolved against the address the bridge
    /// was asked on. A link that is empty is not a bad address: the route was answered and there
    /// is no file to fetch, which is a different thing to say and points somewhere else.
    fn link_for(&self, url: &str) -> Result<Url, BridgeError> {
        if url.trim().is_empty() {
            return Err(BridgeError::NoLink);
        }
        match Url::parse(url) {
            Ok(link) => Ok(link),
            Err(_) => self
                .cfg
                .base_url
                .join(url)
                .map_err(|e| BridgeError::Url(e.to_string())),
        }
    }

    /// Fetch a file the bridge serves under `/statics` (a QR image, or media
    /// after a download). Statics need the same basic auth when
    /// `/app/info` says `statics_require_auth`.
    pub async fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>, BridgeError> {
        let link = self.link_for(url)?;
        // the bridge's password goes to the bridge and nobody else
        let client = if link.origin() == self.cfg.base_url.origin() {
            &self.http
        } else {
            &self.outside
        };
        let resp = client
            .get(link)
            .timeout(FILE_TIMEOUT)
            .send()
            .await
            .map_err(transport)?;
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
            .map_err(transport)?;
        Ok(bytes.to_vec())
    }

    /// Fetch a file straight to disk, a chunk at a time, and answer with its size.
    ///
    /// `fetch_bytes` holds the whole file in memory. For a QR image that is
    /// nothing; for a video it is the largest allocation the daemon ever makes, and
    /// this client exists to be small. The caller names a temporary file and renames
    /// it when this returns, so a download that stops halfway leaves nothing that
    /// looks like a whole file.
    pub async fn fetch_to_file(
        &self,
        url: &str,
        path: &std::path::Path,
    ) -> Result<u64, BridgeError> {
        use tokio::io::AsyncWriteExt;
        // The same rule as `fetch_bytes`: a link the bridge gives may be a path on the bridge, and
        // this is the other half of the same mistake - fixing only `fetch_bytes` left every media
        // download failing on exactly the bridge the QR fix was written for.
        let link = self.link_for(url)?;
        // the bridge's password goes to the bridge and nobody else
        let client = if link.origin() == self.cfg.base_url.origin() {
            &self.http
        } else {
            &self.outside
        };
        let mut resp = client
            .get(link)
            .timeout(FILE_TIMEOUT)
            .send()
            .await
            .map_err(transport)?;
        let status = resp.status();
        if !status.is_success() {
            return Err(BridgeError::from_status(
                status,
                resp.text().await.unwrap_or_default(),
            ));
        }
        let mut file = tokio::fs::File::create(path)
            .await
            .map_err(|e| BridgeError::Write(e.to_string()))?;
        let mut written = 0u64;
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(transport)?
        {
            file.write_all(&chunk)
                .await
                .map_err(|e| BridgeError::Write(e.to_string()))?;
            written += chunk.len() as u64;
        }
        file.flush()
            .await
            .map_err(|e| BridgeError::Write(e.to_string()))?;
        Ok(written)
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

    /// `GET /chat/{jid}/messages`. Newest first, at most 100 at a time. `until`
    /// is an RFC 3339 time, and a message sent exactly then is included.
    pub async fn messages(
        &self,
        chat_jid: &str,
        limit: u32,
        offset: u32,
        search: Option<&str>,
        until: Option<&str>,
    ) -> Result<MessagePage, BridgeError> {
        let path = format!("/chat/{}/messages", encode_jid(chat_jid));
        let mut q: Vec<(&str, String)> = vec![
            ("limit", limit.to_string()),
            ("offset", offset.to_string()),
        ];
        if let Some(s) = search {
            q.push(("search", s.to_string()));
        }
        if let Some(t) = until {
            q.push(("end_time", t.to_string()));
        }
        self.get(&path, &q).await
    }

    /// `POST /chat/{jid}/history`: ask the phone for older messages. Answers
    /// immediately; the messages arrive later as history sync.
    pub async fn request_history(&self, chat_jid: &str, count: u32) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/chat/{}/history", encode_jid(chat_jid)),
                &HistoryBody { count },
            )
            .await
    }

    pub async fn chat_read(&self, chat_jid: &str, read: bool) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/chat/{}/read", encode_jid(chat_jid)),
                &ReadBody { read },
            )
            .await
    }

    pub async fn chat_pin(&self, chat_jid: &str, pinned: bool) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/chat/{}/pin", encode_jid(chat_jid)),
                &PinBody { pinned },
            )
            .await
    }

    pub async fn chat_mute(
        &self,
        chat_jid: &str,
        muted: bool,
        duration_seconds: Option<i64>,
    ) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/chat/{}/mute", encode_jid(chat_jid)),
                &MuteBody {
                    muted,
                    duration_seconds,
                },
            )
            .await
    }

    pub async fn chat_archive(&self, chat_jid: &str, archived: bool) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/chat/{}/archive", encode_jid(chat_jid)),
                &ArchiveBody { archived },
            )
            .await
    }

    pub async fn chat_disappearing(
        &self,
        chat_jid: &str,
        timer_seconds: i64,
    ) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/chat/{}/disappearing", encode_jid(chat_jid)),
                &DisappearingBody { timer_seconds },
            )
            .await
    }

    pub async fn chat_delete(&self, chat_jid: &str) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/chat/{}/delete", encode_jid(chat_jid)),
                &serde_json::json!({}),
            )
            .await
    }

    pub async fn chat_label(&self, chat_jid: &str, label_id: &str, labeled: bool) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/chat/{}/label", encode_jid(chat_jid)),
                &LabelBody { label_id, labeled },
            )
            .await
    }

    // -- sending --------------------------------------------------------

    pub async fn send_text(
        &self,
        phone: &str,
        text: &str,
        reply_to: Option<&str>,
        mentions: Vec<String>,
        duration: Option<i64>,
        schedule: Option<(&str, &str)>,
    ) -> Result<SendResult, BridgeError> {
        self.post_json_send(
            "/send/message",
            &SendTextBody {
                phone,
                message: text,
                reply_message_id: reply_to,
                mentions,
                duration,
                scheduled_at: schedule.map(|(at, _)| at),
                timezone: schedule.map(|(_, zone)| zone),
                background_color: None,
                text_color: None,
                font: None,
            },
        )
        .await
    }

    /// `GET /send/schedules`, optionally by status.
    ///
    /// The bridge's statuses are `active`, `running`, `paused`, `completed`, `failed` and
    /// `cancelled`; a filter it does not know is a validation error rather than an empty list.
    pub async fn schedules(&self, status: Option<&str>) -> Result<Vec<Schedule>, BridgeError> {
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some(status) = status {
            query.push(("status", status.to_string()));
        }
        let page: SchedulePage = self.get("/send/schedules", &query).await?;
        Ok(page.data)
    }

    /// `POST /send/link`: a link with a caption. The bridge's own preview is what a person sees,
    /// because nothing here knows the page.
    pub async fn send_link(
        &self,
        phone: &str,
        url: &str,
        caption: &str,
    ) -> Result<SendResult, BridgeError> {
        self.post_json_send("/send/link", &SendLinkBody { phone, link: url, caption })
            .await
    }

    /// `POST /send/contact`: one contact card, with the number when there is one.
    pub async fn send_contact(
        &self,
        phone: &str,
        name: &str,
        contact_phone: Option<&str>,
    ) -> Result<SendResult, BridgeError> {
        self.post_json_send(
            "/send/contact",
            &SendContactBody {
                phone,
                contact_name: name,
                contact_phone,
            },
        )
        .await
    }

    /// `POST /send/location`: a pin. The bridge wants the coordinates as strings and takes a name and
    /// an address beside them, both optional.
    pub async fn send_location(
        &self,
        phone: &str,
        latitude: &str,
        longitude: &str,
        name: Option<&str>,
        address: Option<&str>,
    ) -> Result<SendResult, BridgeError> {
        self.post_json_send(
            "/send/location",
            &SendLocationBody {
                phone,
                latitude,
                longitude,
                name,
                address,
            },
        )
        .await
    }

    /// `GET /send/schedules/{id}`: one scheduled send.
    pub async fn schedule(&self, id: &str) -> Result<Schedule, BridgeError> {
        self.get(&format!("/send/schedules/{}", escape(id, "")), &[]).await
    }

    /// `POST /send/schedules/{id}/pause|resume|cancel`.
    ///
    /// The answer is the schedule as it now stands; this reads it as one, so a bridge that answers
    /// something else is a decode error rather than a silent success.
    pub async fn schedule_change(&self, id: &str, action: &str) -> Result<(), BridgeError> {
        // `ui/rest/schedule.go` answers `Results: nil` for pause, resume and cancel: the row is not
        // in the answer, and a caller that parsed one got a decode error on every one of the three.
        self.post_ok(
            &format!("/send/schedules/{}/{}", escape(id, ""), action),
            &serde_json::json!({}),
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
        self.post_json_send(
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
    /// `/send/sticker`: one multipart shape, and a few fields only some of them
    /// have.
    pub async fn send_media(&self, phone: &str, file: Upload<'_>) -> Result<SendResult, BridgeError> {
        use joney_protocol::MediaKind as K;
        let field = match file.kind {
            K::Image => "image",
            K::Video | K::Gif => "video",
            K::Audio | K::Voice => "audio",
            K::Sticker => "sticker",
            K::Document => "file",
        };
        let mut form = reqwest::multipart::Form::new()
            .text("phone", phone.to_string())
            .part(
                field,
                reqwest::multipart::Part::bytes(file.bytes).file_name(file.filename.to_string()),
            );
        if let Some(c) = file.caption
            && matches!(field, "image" | "video" | "file")
        {
            form = form.text("caption", c.to_string());
        }
        if let Some(r) = file.reply_to {
            form = form.text("reply_message_id", r.to_string());
        }
        if file.view_once && matches!(field, "image" | "video") {
            form = form.text("view_once", "true");
        }
        if file.kind == K::Voice {
            form = form.text("ptt", "true");
        }
        if file.kind == K::Gif {
            form = form.text("gif_playback", "true");
        }
        let req = self.request(reqwest::Method::POST, &format!("/send/{field}"))?;
        self.send(req.timeout(FILE_TIMEOUT).multipart(form)).await
    }

    /// Text on a coloured card, posted as a status.
    pub async fn send_status_text(
        &self,
        text: &str,
        background: Option<&str>,
        font: Option<&str>,
    ) -> Result<SendResult, BridgeError> {
        let body = SendTextBody {
            phone: STATUS,
            message: text,
            reply_message_id: None,
            mentions: Vec::new(),
            duration: None,
            scheduled_at: None,
            timezone: None,
            background_color: background,
            text_color: None,
            font,
        };
        self.post_json_send("/send/message", &body).await
    }

    /// `POST /send/presence`: the account-wide online state. Turning this on
    /// stops the phone getting push notifications, which is why it is off by
    /// default and only sent when the user asked for it.
    pub async fn send_presence(&self, available: bool) -> Result<(), BridgeError> {
        let kind = if available { "available" } else { "unavailable" };
        self
            .post_ok("/send/presence", &PresenceBody { kind })
            .await
    }

    /// `POST /send/chat-presence`: typing / recording in one chat.
    pub async fn chat_presence(&self, phone: &str, action: &str) -> Result<(), BridgeError> {
        self
            .post_ok("/send/chat-presence", &ChatPresenceBody { phone, action })
            .await
    }

    // -- messages -------------------------------------------------------

    pub async fn message_react(
        &self,
        message_id: &str,
        phone: &str,
        emoji: &str,
    ) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/message/{}/reaction", escape(message_id, "")),
                &ReactionBody { phone, emoji },
            )
            .await
    }

    pub async fn message_edit(
        &self,
        message_id: &str,
        phone: &str,
        text: &str,
        media_type: Option<&str>,
    ) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/message/{}/update", escape(message_id, "")),
                &EditBody {
                    phone,
                    message: text,
                    media_type,
                },
            )
            .await
    }

    pub async fn message_revoke(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/message/{}/revoke", escape(message_id, "")),
                &serde_json::json!({ "phone": phone }),
            )
            .await
    }

    /// Delete for this device only. Local, and the bridge's store is the only
    /// place it happens, which is exactly what "for me" means.
    pub async fn message_delete(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/message/{}/delete", escape(message_id, "")),
                &serde_json::json!({ "phone": phone }),
            )
            .await
    }

    pub async fn message_star(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/message/{}/star", escape(message_id, "")),
                &serde_json::json!({ "phone": phone }),
            )
            .await
    }

    pub async fn message_unstar(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/message/{}/unstar", escape(message_id, "")),
                &serde_json::json!({ "phone": phone }),
            )
            .await
    }

    /// `POST /message/{id}/pin` and `/unpin`: one message pinned inside its chat. Not the chat pin
    /// (`chat_pin`), which is a different route and a different thing.
    pub async fn message_pin(
        &self,
        message_id: &str,
        phone: &str,
        on: bool,
    ) -> Result<(), BridgeError> {
        let path = if on { "pin" } else { "unpin" };
        self
            .post_ok(
                &format!("/message/{}/{}", escape(message_id, ""), path),
                &serde_json::json!({ "phone": phone }),
            )
            .await
    }

    pub async fn message_read(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/message/{}/read", escape(message_id, "")),
                &serde_json::json!({ "phone": phone }),
            )
            .await
    }

    /// `POST /message/{id}/played`: the receipt that turns a voice note's mic
    /// blue on the sender's phone.
    pub async fn message_played(&self, message_id: &str, phone: &str) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/message/{}/played", escape(message_id, "")),
                &serde_json::json!({ "phone": phone }),
            )
            .await
    }

    /// `GET /message/{id}/download?phone=<chat jid>`. The bridge saves the file
    /// and answers with a URL; the daemon then fetches those bytes itself.
    pub async fn download_media(
        &self,
        message_id: &str,
        chat_jid: &str,
    ) -> Result<MediaDownload, BridgeError> {
        self.get(
            &format!("/message/{}/download", escape(message_id, "")),
            &[("phone", chat_jid.to_string())],
        )
        .await
    }

    /// `POST /message/{id}/forward`: the bridge has the message, so nothing has
    /// to come down here and go back up.
    pub async fn message_forward(&self, message_id: &str, to: &str) -> Result<SendResult, BridgeError> {
        let req = self
            .request(reqwest::Method::POST, &format!("/message/{}/forward", escape(message_id, "")))?
            .timeout(FILE_TIMEOUT)
            .json(&serde_json::json!({ "phone": to }));
        self.send(req).await
    }

    // -- labels ---------------------------------------------------------

    pub async fn label_create(&self, name: &str, color: Option<i64>) -> Result<WireLabel, BridgeError> {
        self.post_json("/labels", &LabelEditBody { name, color }).await
    }

    pub async fn label_update(&self, id: &str, name: &str, color: Option<i64>) -> Result<(), BridgeError> {
        let req = self.request(reqwest::Method::PATCH, &format!("/labels/{}", escape(id, "")))?;
        self.send_ok(req.json(&LabelEditBody { name, color })).await
    }

    pub async fn label_delete(&self, id: &str) -> Result<(), BridgeError> {
        self.send_ok(self.request(reqwest::Method::DELETE, &format!("/labels/{}", escape(id, "")))?)
            .await
    }

    pub async fn labels(&self) -> Result<Vec<WireLabel>, BridgeError> {
        let list: LabelList = self.get("/labels", &[]).await?;
        Ok(list.data)
    }

    // -- users ----------------------------------------------------------

    /// `GET /user/info`. The bridge answers with a list, even for one person.
    pub async fn user_info(&self, phone: &str) -> Result<UserInfo, BridgeError> {
        // `InfoResponse` in `domains/user/account.go` is `{data: [...], resolved_phone, resolved_lid}`:
        // the resolved number is a sibling of the rows, not a field of one. Reading only `data` left
        // it empty for every LID-addressed chat, which is the one case it exists for.
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct Info {
            data: Vec<UserInfo>,
            resolved_phone: String,
        }
        let answer: Info = self.get("/user/info", &[("phone", phone.to_string())]).await?;
        let mut row = answer.data.into_iter().next().unwrap_or_default();
        row.resolved_phone = answer.resolved_phone;
        Ok(row)
    }

    /// `GET /user/avatar`: where the picture is, not the picture. Empty when
    /// there is none to see.
    pub async fn user_avatar(&self, phone: &str) -> Result<String, BridgeError> {
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct Avatar {
            url: String,
        }
        let a: Avatar = self
            .get("/user/avatar", &[("phone", phone.to_string()), ("is_preview", "true".into())])
            .await?;
        Ok(a.url)
    }

    pub async fn business_profile(&self, phone: &str) -> Result<serde_json::Value, BridgeError> {
        self.get("/user/business-profile", &[("phone", phone.to_string())]).await
    }

    pub async fn privacy(&self) -> Result<Privacy, BridgeError> {
        self.get("/user/my/privacy", &[]).await
    }

    pub async fn blocklist(&self) -> Result<Vec<Blocked>, BridgeError> {
        let list: Rows<Blocked> = self.get("/user/my/blocklist", &[]).await?;
        Ok(list.data)
    }

    /// `GET /user/check`: whether the number is on WhatsApp. The answer is read as the struct it
    /// is, so a bridge that renames `is_on_whatsapp` is a decode error and not a quiet `false`.
    pub async fn user_check(&self, phone: &str) -> Result<CheckResponse, BridgeError> {
        self.get("/user/check", &[("phone", phone.to_string())]).await
    }

    /// The address book, from the detailed route when the bridge has it.
    ///
    /// The detailed rows carry the name saved in the phone (`full_name`), which is the one a person
    /// recognises; the thin route only has whatever WhatsApp calls them, so a contact saved as
    /// "Amma" arrives as their push name. A bridge without the detailed route answers 404, and that
    /// is the only case that falls back: any other failure is a failure, and answering it with a
    /// thinner list would hide it behind a list that looks fine.
    pub async fn contacts(&self) -> Result<Vec<WireContact>, BridgeError> {
        match self.contacts_detailed().await {
            Ok(rows) => Ok(rows),
            Err(BridgeError::Status { status: 404, .. }) => {
                let list: ContactList = self.get("/user/my/contacts", &[]).await?;
                Ok(list.data)
            }
            Err(e) => Err(e),
        }
    }

    async fn contacts_detailed(&self) -> Result<Vec<WireContact>, BridgeError> {
        let list: ContactDetailedList = self.get("/user/my/contacts/detailed", &[]).await?;
        Ok(list
            .data
            .into_iter()
            .map(|c| {
                let name = c.best_name();
                WireContact { jid: c.jid, name }
            })
            .collect())
    }

    pub async fn block(&self, phone: &str) -> Result<(), BridgeError> {
        self
            .post_ok("/user/block", &serde_json::json!({ "phone": phone }))
            .await
    }

    pub async fn unblock(&self, phone: &str) -> Result<(), BridgeError> {
        self
            .post_ok("/user/unblock", &serde_json::json!({ "phone": phone }))
            .await
    }

    /// `POST /user/pushname`: the account's own display name.
    pub async fn set_pushname(&self, name: &str) -> Result<(), BridgeError> {
        self
            .post_ok("/user/pushname", &serde_json::json!({ "push_name": name }))
            .await
    }

    /// `POST /user/about`: the account's own about text.
    pub async fn set_about(&self, about: &str) -> Result<(), BridgeError> {
        self
            .post_ok("/user/about", &serde_json::json!({ "about": about }))
            .await
    }

    /// `POST /user/presence/subscribe`.
    ///
    /// This used to be `post_ok`, which reads only the status: the bridge answers 200 with
    /// `{"subscribed": false}` when it would not take the subscription, and that arrived here as a
    /// success. The answer says which jid it subscribed, which is also the only way to know that the
    /// phone resolved to the contact the caller meant.
    pub async fn presence_subscribe(&self, phone: &str) -> Result<PresenceSubscribed, BridgeError> {
        self.post_json(
            "/user/presence/subscribe",
            &PresenceSubscribeBody { phone },
        )
        .await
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
        let list: Rows<GroupMember> = self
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
        send_invite: bool,
    ) -> Result<Vec<ParticipantResult>, BridgeError> {
        let path = match action {
            GroupAction::Add => "/group/participants",
            GroupAction::Remove => "/group/participants/remove",
            GroupAction::Promote => "/group/participants/promote",
            GroupAction::Demote => "/group/participants/demote",
        };
        let mut body = serde_json::json!({
            "group_id": group_jid,
            "participants": participants,
        });
        if send_invite {
            body["send_invite"] = true.into();
        }
        self.post_json(path, &body).await
    }

    pub async fn set_group_name(&self, group_jid: &str, name: &str) -> Result<(), BridgeError> {
        self
            .post_ok("/group/name", &serde_json::json!({ "group_id": group_jid, "name": name }))
            .await
    }

    pub async fn set_group_topic(&self, group_jid: &str, topic: &str) -> Result<(), BridgeError> {
        self
            .post_ok("/group/topic", &serde_json::json!({ "group_id": group_jid, "topic": topic }))
            .await
    }

    pub async fn set_group_locked(&self, group_jid: &str, locked: bool) -> Result<(), BridgeError> {
        self
            .post_ok("/group/locked", &serde_json::json!({ "group_id": group_jid, "locked": locked }))
            .await
    }

    pub async fn set_group_announce(&self, group_jid: &str, announce: bool) -> Result<(), BridgeError> {
        self
            .post_ok("/group/announce", &serde_json::json!({ "group_id": group_jid, "announce": announce }))
            .await
    }

    pub async fn set_group_member_add_mode(&self, group_jid: &str, mode: &str) -> Result<(), BridgeError> {
        self
            .post_ok("/group/member-add-mode", &serde_json::json!({ "group_id": group_jid, "member_add_mode": mode }))
            .await
    }

    pub async fn set_group_join_approval(&self, group_jid: &str, required: bool) -> Result<(), BridgeError> {
        self
            .post_ok("/group/join-approval", &serde_json::json!({ "group_id": group_jid, "join_approval": required }))
            .await
    }

    /// The invite link, or a fresh one when `reset` is set.
    /// `GET /newsletter/messages/{server_id}/download`: the file behind one channel post. The bridge
    /// answers where the file is, not the bytes, so `fetch_to_file` is what brings it down.
    pub async fn channel_download(
        &self,
        newsletter_id: &str,
        server_id: u64,
    ) -> Result<ChannelMedia, BridgeError> {
        self.get(
            &format!("/newsletter/messages/{server_id}/download"),
            &[("newsletter_id", newsletter_id.to_string())],
        )
        .await
    }

    /// `GET /newsletter/live-updates`: which channels this device is being told about, and until when.
    pub async fn channel_live_updates(&self) -> Result<Vec<LiveUpdates>, BridgeError> {
        let page: LiveUpdatesPage = self.get("/newsletter/live-updates", &[]).await?;
        Ok(page.data)
    }

    /// `POST /newsletter/live-updates`: ask to be told about a channel's counters.
    pub async fn channel_subscribe_live_updates(
        &self,
        newsletter_id: &str,
    ) -> Result<LiveUpdates, BridgeError> {
        self.post_json(
            "/newsletter/live-updates",
            &serde_json::json!({ "newsletter_id": newsletter_id }),
        )
        .await
    }

    /// `DELETE /newsletter/live-updates?newsletter_id=`: stop being told.
    pub async fn channel_unsubscribe_live_updates(
        &self,
        newsletter_id: &str,
    ) -> Result<(), BridgeError> {
        let req = self
            .request(reqwest::Method::DELETE, "/newsletter/live-updates")?
            .query(&[("newsletter_id", newsletter_id.to_string())]);
        self.send_ok(req).await
    }

    /// `GET /newsletter/message-updates`: the posts whose counters moved since `after`.
    pub async fn channel_message_updates(
        &self,
        newsletter_id: &str,
        after: u64,
        count: Option<u32>,
    ) -> Result<MessageUpdates, BridgeError> {
        let mut query = vec![
            ("newsletter_id", newsletter_id.to_string()),
            ("after", after.to_string()),
        ];
        if let Some(count) = count {
            query.push(("count", count.to_string()));
        }
        self.get("/newsletter/message-updates", &query).await
    }

    /// `GET /user/my/groups`: every group this account is in, from the bridge's own list rather than
    /// from the chats this side happens to have seen.
    pub async fn groups_list(&self) -> Result<Vec<GroupSummary>, BridgeError> {
        let page: GroupSummaryPage = self.get("/user/my/groups", &[]).await?;
        Ok(page.data)
    }

    /// `GET /user/my/newsletters`: the channels this account follows.
    pub async fn newsletters(&self) -> Result<Vec<Newsletter>, BridgeError> {
        let page: NewsletterPage = self.get("/user/my/newsletters", &[]).await?;
        Ok(page.data)
    }

    /// `GET /group/info-from-link`: what a link shows before anyone joins. Not the same as
    /// `group_info`, which needs the group to exist on this device.
    pub async fn group_info_from_link(&self, link: &str) -> Result<GroupFromLink, BridgeError> {
        // The bridge binds this from the query string into a struct whose `Link` field carries
        // `json` and `form` tags but no `query` tag, while every sibling request in that package has
        // one. Which key Fiber reads is therefore the fallback rather than a promise, so both are
        // sent: an extra query parameter is ignored, a missing one is an empty link.
        self.get(
            "/group/info-from-link",
            &[("link", link.to_string()), ("Link", link.to_string())],
        )
        .await
    }

    pub async fn group_invite_link(&self, group_jid: &str, reset: bool) -> Result<String, BridgeError> {
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct Invite {
            invite_link: String,
        }
        let r: Invite = self
            .get(
                "/group/invite-link",
                &[("group_id", group_jid.to_string()), ("reset", reset.to_string())],
            )
            .await?;
        Ok(r.invite_link)
    }

    pub async fn group_join(&self, link: String) -> Result<(), BridgeError> {
        self
            .post_ok("/group/join-with-link", &serde_json::json!({ "link": link }))
            .await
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
        self
            .post_ok(path, &serde_json::json!({ "group_id": group_jid, "participants": [participant] }))
            .await
    }

    /// `POST /message/{id}/poll-vote`. An empty list withdraws the vote.
    pub async fn poll_vote(&self, message_id: &str, phone: &str, options: Vec<String>) -> Result<(), BridgeError> {
        self
            .post_ok(
                &format!("/message/{}/poll-vote", escape(message_id, "")),
                &serde_json::json!({ "phone": phone, "options": options }),
            )
            .await
    }

    /// `DELETE /user/avatar`: take the profile photo off.
    pub async fn remove_profile_photo(&self) -> Result<(), BridgeError> {
        let req = self.request(reqwest::Method::DELETE, "/user/avatar")?;
        self.send_ok(req).await
    }

    pub async fn set_profile_photo(&self, bytes: Vec<u8>, filename: &str) -> Result<(), BridgeError> {
        let form = reqwest::multipart::Form::new().part(
            "avatar",
            reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string()),
        );
        let req = self.request(reqwest::Method::POST, "/user/avatar")?;
        self.send_ok(req.timeout(FILE_TIMEOUT).multipart(form)).await
    }

    pub async fn group_leave(&self, group_jid: &str) -> Result<(), BridgeError> {
        self
            .post_ok("/group/leave", &serde_json::json!({ "group_id": group_jid }))
            .await
    }

    pub async fn group_create(&self, title: &str, participants: &[String]) -> Result<String, BridgeError> {
        #[derive(serde::Deserialize, Default)]
        #[serde(default)]
        struct Made {
            group_id: String,
        }
        let made: Made = self
            .post_json("/group", &serde_json::json!({ "title": title, "participants": participants }))
            .await?;
        Ok(made.group_id)
    }

    pub async fn set_group_photo(&self, group_jid: &str, bytes: Vec<u8>, filename: &str) -> Result<(), BridgeError> {
        let form = reqwest::multipart::Form::new()
            .text("group_id", group_jid.to_string())
            .part("photo", reqwest::multipart::Part::bytes(bytes).file_name(filename.to_string()));
        let req = self.request(reqwest::Method::POST, "/group/photo")?;
        self.send_ok(req.timeout(FILE_TIMEOUT).multipart(form)).await
    }

    // -- channels -------------------------------------------------------

    pub async fn channel_info(&self, id: &str) -> Result<Newsletter, BridgeError> {
        self.get("/newsletter/info", &[("newsletter_id", id.to_string())]).await
    }

    pub async fn channel_create(&self, name: &str, description: Option<&str>) -> Result<Newsletter, BridgeError> {
        let mut body = serde_json::json!({ "name": name });
        if let Some(d) = description {
            body["description"] = d.into();
        }
        self.post_json("/newsletter/create", &body).await
    }

    pub async fn channel_follow(&self, id: &str, on: bool) -> Result<(), BridgeError> {
        let path = if on { "/newsletter/follow" } else { "/newsletter/unfollow" };
        self.post_ok(path, &serde_json::json!({ "newsletter_id": id })).await
    }

    pub async fn channel_mute(&self, id: &str, on: bool) -> Result<(), BridgeError> {
        let path = if on { "/newsletter/mute" } else { "/newsletter/unmute" };
        self.post_ok(path, &serde_json::json!({ "newsletter_id": id })).await
    }

    pub async fn channel_messages(&self, id: &str, count: u32, before: Option<u64>) -> Result<ChannelPage, BridgeError> {
        let mut q = vec![("newsletter_id", id.to_string()), ("count", count.to_string())];
        if let Some(b) = before {
            q.push(("before", b.to_string()));
        }
        self.get("/newsletter/messages", &q).await
    }

    /// Find channels by name. Browsing without a name needs a country code,
    /// which joney has no honest way to guess.
    pub async fn channel_search(&self, text: &str, cursor: Option<&str>) -> Result<ChannelDirectory, BridgeError> {
        let mut q = vec![("search_text", text.to_string())];
        if let Some(c) = cursor {
            q.push(("cursor", c.to_string()));
        }
        self.get("/newsletter/directory", &q).await
    }
}

fn encode_jid(jid: &str) -> String {
    escape(jid, "")
}

/// Percent-encode everything but letters, digits, `-._~` and what is in `keep`.
pub(crate) fn escape(raw: &str, keep: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || keep.as_bytes().contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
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

    /// The status is a category and the `code` is the meaning. These four are the pairs the bridge
    /// actually sends, and each one would read as something else if only the status were consulted.
    #[test]
    fn a_conflict_is_read_by_its_code_and_not_by_its_status() {
        let body = |code: &str| format!(r#"{{"code":"{code}","message":"the bridge's own sentence"}}"#);

        assert!(matches!(
            BridgeError::from_status(StatusCode::CONFLICT, body("DEVICE_NOT_READY")),
            BridgeError::DeviceNotReady { .. }
        ));
        match BridgeError::from_status(StatusCode::CONFLICT, body("DEVICE_ALREADY_EXISTS")) {
            BridgeError::Refused { message } => {
                assert_eq!(message, "That device slot is already in use.")
            }
            other => panic!("a taken slot is not a link problem: {other:?}"),
        }
        match BridgeError::from_status(StatusCode::CONFLICT, body("CALL_STATE_CONFLICT")) {
            BridgeError::Refused { message } => {
                assert_eq!(message, "The call was not in a state that allows that.")
            }
            other => panic!("a call conflict is not a link problem: {other:?}"),
        }
        // a code this build does not know keeps the bridge's own words rather than guessing
        match BridgeError::from_status(StatusCode::CONFLICT, body("SOMETHING_NEW")) {
            BridgeError::Status { status: 409, body } => {
                assert_eq!(body, "the bridge's own sentence")
            }
            other => panic!("{other:?}"),
        }
    }

    /// 429 is two things: joney's own pacing, which says when to try again, and WhatsApp refusing
    /// the account, which is not joney's limit at all.
    #[test]
    fn a_pacing_refusal_and_a_timelock_are_told_apart() {
        let paced = r#"{"code":"SEND_PACING_LIMITED","message":"Send pacing: slow down. Retry in 90 seconds.","results":{"retry_after":90}}"#;
        match BridgeError::from_status(StatusCode::TOO_MANY_REQUESTS, paced.into()) {
            BridgeError::RateLimited { retry_after, .. } => assert_eq!(retry_after, Some(90)),
            other => panic!("pacing keeps its retry time: {other:?}"),
        }
        let timelock = r#"{"code":"WA_REACHOUT_TIMELOCK","message":"reach-out timelock"}"#;
        match BridgeError::from_status(StatusCode::TOO_MANY_REQUESTS, timelock.into()) {
            BridgeError::Refused { message } => {
                assert!(message.starts_with("WhatsApp is not accepting sends"), "{message}")
            }
            other => panic!("a timelock is not joney's pacing: {other:?}"),
        }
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
        assert_eq!(escape("my slot/1", "@"), "my%20slot%2F1");
    }

    /// The bridge may name its QR with a path. A path has to land on the bridge's own host, which
    /// is also the only host the bridge's password is allowed to travel to.
    #[test]
    fn a_relative_link_resolves_to_the_bridge() {
        let client = Client::new(BridgeConfig::local()).expect("a client");
        let link = client.link_for("/statics/qr.png").expect("a link");
        assert_eq!(link.as_str(), "http://127.0.0.1:3000/statics/qr.png");
        assert_eq!(link.origin(), client.cfg.base_url.origin());
        // a path with no slash in front is a path too
        let bare = client.link_for("statics/qr.png").expect("a link");
        assert_eq!(bare.as_str(), "http://127.0.0.1:3000/statics/qr.png");
    }

    /// A file route answered with nothing in it has given nothing to fetch. Saying "bad bridge
    /// url" about that sends a person to edit the one line that is right.
    #[test]
    fn an_empty_link_says_the_bridge_gave_none() {
        let client = Client::new(BridgeConfig::local()).expect("a client");
        match client.link_for("") {
            Err(e) => assert_eq!(e.plain(), "the bridge gave no link for that file"),
            Ok(link) => panic!("an empty link is not an address: {link}"),
        }
        assert!(client.link_for("   ").is_err(), "whitespace is not a link either");
    }
}
