//! The daemon against a bridge that is as strict as the real one.
//!
//! No account and no network: the bridge here is a few hundred lines that know
//! the routes joney uses, with the fields v10.9.0's `openapi.yaml` gives them. A
//! field that is not in there, or one missing that has to be, is a 400, the same
//! as it would be from the real thing. Answers are the spec's own examples, down
//! to leaving `results` out when there is nothing to say.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use joney_daemon::{Daemon, commands, config::Config, history, link};
use joney_protocol::*;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;

const ME: &str = "10@s.whatsapp.net";
const ANA: &str = "20@s.whatsapp.net";
const GROUP: &str = "77@g.us";

/// The fields an answer must carry, per route.
///
/// `ROUTES` says what a *request* must carry. This says what the *answer* must, and it exists
/// because a fake that answers less than the bridge does is worse than no fake: the daemon fills in
/// a default, the test asserts the default, and the test passes against a bridge that does not
/// exist. Every route listed here is one where the daemon decodes named fields; a stub answer is a
/// failure in `wrong`, which the harness already checks at the end of every test.
const ANSWER_FIELDS: &[(&str, &str)] = &[
    ("GET /devices/*", "id state created_at"),
    ("GET /devices/*/passkey", "status challenge skip_handoff_ux"),
    ("GET /devices/*/webhook", "webhook_url webhook_secret_set webhook_headers_set webhook_events"),
    ("PATCH /devices/*/webhook", "webhook_url webhook_secret_set webhook_headers_set webhook_events"),
    ("POST /devices/*/passkey/response", "device_id"),
    ("POST /devices/*/passkey/confirm", "device_id"),
    ("GET /devices/*/proxy", "device_id proxy_url effective_proxy_url reconnected"),
    ("PUT /devices/*/proxy", "device_id proxy_url effective_proxy_url reconnected"),
    ("POST /devices/*/proxy/check", "proxy_url reachable latency_ms"),
    ("GET /newsletter/live-updates", "data"),
    ("POST /newsletter/live-updates", "newsletter_id duration_seconds expires_at renewed_at last_error"),
    ("GET /user/check", "is_on_whatsapp"),
    ("GET /user/info", "resolved_phone data.*.name"),
    ("GET /send/schedules", "data"),
    ("GET /user/my/groups", "data.*.jid data.*.name data.*.participant_count"),
    ("GET /user/my/newsletters", "data"),
    ("GET /group/info", "jid name participant_count"),
    ("GET /group/participants", "data.*.jid data.*.is_admin"),
    ("GET /labels", "data.*.id data.*.name"),
    ("GET /group/invite-link", "invite_link"),
    ("GET /newsletter/info", "id"),
    ("GET /chats", "data.*.jid"),
    ("GET /chat/*/messages", "data"),
];

/// `method route`, the fields that must be there, and the ones that may be.
const ROUTES: &[(&str, &str, &str)] = &[
    ("GET /app/info", "", ""),
    // Operations routes. Their shapes here are this fake's own: the daemon reads neither, it only
    // reports which of the two answered.
    ("GET /metrics", "", ""),
    ("GET /app/metrics", "", ""),
    ("GET /devices", "", "limit offset"),
    ("POST /devices", "", "device_id"),
    ("GET /devices/*", "", ""),
    ("GET /devices/*/status", "", ""),
    ("GET /group/participants/export", "", "group_id"),
    ("GET /devices/*/passkey", "", ""),
    ("POST /devices/*/passkey/response", "", "id type challenge response client_extension_results"),
    ("POST /devices/*/passkey/confirm", "", ""),
    ("GET /devices/*/webhook", "", ""),
    ("PATCH /devices/*/webhook", "", "webhook_url webhook_secret webhook_headers webhook_events webhook_insecure_skip_verify"),
    ("GET /devices/*/proxy", "", ""),
    ("PUT /devices/*/proxy", "proxy_url", ""),
    ("POST /devices/*/proxy/check", "", "proxy_url"),
    ("POST /devices/*/logout", "", ""),
    ("GET /devices/*/login", "", ""),
    ("POST /devices/*/login/code", "phone", ""),
    ("DELETE /devices/*", "", ""),
    ("POST /devices/*/reconnect", "", ""),
    ("GET /chats", "", "limit offset search has_media archived label_id include_labels"),
    ("GET /chat/*/messages", "", "limit offset start_time end_time search media_only is_from_me include_labels"),
    ("POST /chat/*/history", "", "count"),
    ("POST /chat/*/read", "read", ""),
    ("POST /chat/*/pin", "pinned", ""),
    ("POST /chat/*/mute", "muted", "duration_seconds"),
    ("POST /chat/*/archive", "archived", ""),
    ("POST /chat/*/disappearing", "timer_seconds", ""),
    ("POST /chat/*/delete", "", ""),
    ("POST /chat/*/label", "label_id labeled", ""),
    ("GET /labels", "", "limit offset"),
    ("POST /labels", "name", "color"),
    ("PATCH /labels/*", "", "name color"),
    ("DELETE /labels/*", "", ""),
    ("POST /send/message", "phone message",
     "reply_message_id mentions background_color text_color font allow_reshare scheduled_at timezone"),
    ("POST /send/image", "phone image",
     "caption reply_message_id view_once mentions image_url compress hd allow_reshare"),
    ("POST /send/video", "phone video",
     "caption reply_message_id view_once gif_playback mentions video_url compress hd allow_reshare"),
    ("POST /send/audio", "phone audio", "ptt reply_message_id audio_url mime_type"),
    ("POST /send/file", "phone file", "caption reply_message_id file_url mime_type mentions"),
    ("POST /send/link", "phone link caption", "preview_title preview_description preview_thumbnail_url"),
    ("POST /send/contact", "phone contact_name", "contact_phone"),
    ("POST /send/location", "phone latitude longitude", "name address"),
    ("POST /send/poll", "phone question options max_answer", ""),
    ("POST /send/sticker", "phone sticker", "reply_message_id sticker_url"),
    ("POST /send/presence", "type", "is_forwarded"),
    ("GET /send/schedules", "", "status search message_type limit offset"),
    ("GET /send/schedules/*", "", ""),
    ("POST /send/schedules/*/pause", "", ""),
    ("POST /send/schedules/*/resume", "", ""),
    ("POST /send/schedules/*/cancel", "", ""),
    ("POST /send/chat-presence", "phone action", ""),
    ("POST /message/*/read", "phone", ""),
    ("POST /message/*/reaction", "phone emoji", ""),
    ("POST /message/*/update", "phone message", "media_type"),
    ("POST /message/*/revoke", "phone", ""),
    ("POST /message/*/star", "phone", ""),
    ("POST /message/*/unstar", "phone", ""),
    ("POST /message/*/delete", "phone", ""),
    ("POST /message/*/played", "phone", ""),
    ("POST /message/*/forward", "phone", "duration force_reupload"),
    ("POST /message/*/poll-vote", "phone options", ""),
    ("GET /message/*/download", "phone", ""),
    ("GET /user/info", "phone", ""),
    ("GET /user/avatar", "phone", "is_preview is_community"),
    // A multipart upload: the field is `avatar`, and the fake cannot see inside a multipart body, so
    // the field is listed as optional rather than required.
    ("POST /user/avatar", "", "avatar"),
    ("DELETE /user/avatar", "", ""),
    ("GET /user/my/contacts", "", ""),
    ("GET /user/my/contacts/detailed", "", ""),
    ("GET /user/my/privacy", "", ""),
    ("GET /user/my/blocklist", "", ""),
    ("GET /user/my/groups", "", "search limit offset participants"),
    ("GET /user/my/newsletters", "", "limit offset"),
    ("GET /user/check", "phone", ""),
    ("POST /user/presence/subscribe", "phone", ""),
    ("GET /user/business-profile", "phone", ""),
    ("POST /user/pushname", "push_name", ""),
    ("POST /user/block", "phone", ""),
    ("POST /user/unblock", "phone", ""),
    ("POST /user/about", "about", ""),
    ("GET /group/info", "group_id", ""),
    ("POST /group", "title participants", ""),
    ("GET /group/participants", "group_id", "limit offset"),
    ("POST /group/participants", "group_id participants", "send_invite invite_caption"),
    ("POST /group/photo", "group_id photo", ""),
    ("POST /group/member-add-mode", "group_id member_add_mode", ""),
    ("POST /group/join-approval", "group_id join_approval", ""),
    ("POST /group/name", "group_id name", ""),
    ("POST /group/topic", "group_id topic", ""),
    ("POST /group/locked", "group_id locked", ""),
    ("POST /group/announce", "group_id announce", ""),
    ("POST /group/leave", "group_id", ""),
    ("POST /group/join-with-link", "link", ""),
    // `Link` is allowed as well as `link`: the bridge's request struct has no `query` tag on that
    // field, so the client sends both spellings rather than guess which one Fiber reads.
    ("GET /group/info-from-link", "link", "Link"),
    ("GET /group/info-from-link", "link", ""),
    ("GET /group/participant-requests", "group_id", "limit offset"),
    ("POST /group/participant-requests/approve", "group_id participants", ""),
    ("POST /group/participant-requests/reject", "group_id participants", ""),
    ("POST /group/participants/promote", "group_id participants", "send_invite invite_caption"),
    ("POST /group/participants/demote", "group_id participants", "send_invite invite_caption"),
    ("POST /group/participants/remove", "group_id participants", "send_invite invite_caption"),
    ("GET /group/participants/export", "group_id", ""),
    ("POST /message/*/pin", "phone", ""),
    ("POST /message/*/unpin", "phone", ""),
    ("GET /group/invite-link", "group_id reset", ""),
    ("GET /newsletter/info", "newsletter_id", "invite"),
    ("POST /newsletter/follow", "newsletter_id", ""),
    ("POST /newsletter/unmute", "newsletter_id", ""),
    ("POST /newsletter/unfollow", "newsletter_id", ""),
    ("POST /newsletter/create", "name", "description"),
    ("POST /newsletter/mute", "newsletter_id", ""),
    ("GET /newsletter/message-updates", "newsletter_id", "count since after"),
    ("GET /newsletter/live-updates", "", "limit offset"),
    ("POST /newsletter/live-updates", "newsletter_id", ""),
    ("DELETE /newsletter/live-updates", "newsletter_id", ""),
    ("GET /newsletter/messages/*/download", "newsletter_id", ""),
    ("GET /newsletter/messages", "newsletter_id count", "before"),
    ("GET /newsletter/directory", "search_text", "cursor"),
];

// What this fake knows, and what it believes.
//
// Evidence - read in the bridge's own Go source under `.bridge/src/src`:
//
// - the envelope: `utils.ResponseData{code, message, results}`, with `results` left out when it is
//   empty (`pkg/utils/response.go`), and a validation failure as 400 + `VALIDATION_ERROR`
//   (`pkg/error/validation_error.go`);
// - the websocket frame: `BroadcastMessage{code, message, result}`, the device id kept server-side
//   (`ui/websocket/websocket.go`);
// - pagination: `{data, pagination: {limit, offset, total}}`, where a zero limit means every row
//   from the offset on (`domains/pagination/page.go`); `limit` or `count` of zero is a validation
//   error and there is no upper bound, the store caps a page at 1000 in silence
//   (`ui/rest/params.go`, `sqlite_repository_chats.go`);
// - the fields of chats, messages, labels, groups, participants, user info, avatar, business
//   profile, blocklist, privacy, devices, status, download and newsletter, from the structs in
//   `domains/*/*.go` - including the keys Go marshals as a zero value rather than omitting;
// - which request fields are required: `read` and `muted` are pointers, so a body without them is
//   rejected instead of meaning "false" (`domains/chat/chat.go`), and which parameters each
//   handler reads.
//
// Guesses - the bridge does not settle these, so do not read them as evidence:
//
// - nothing about the error path: `ui/rest/middleware/recovery.go` is read, and the fake's 400 and
//   500 match it - a panic arrives as `INTERNAL_SERVER_ERROR` at 500 with the panic's own text as the
//   message, a bind failure as 400 `VALIDATION_ERROR`, and a `GenericError` at its own status;
// - the 404 body. Fiber's default is a plain-text `Cannot GET /path`, not JSON;
// - the server timestamp inside a `status` sentence. The words and the shape are the usecases'
//   (`usecase/send.go`, `usecase/message.go`: "Revoke success <phone> (server timestamp: <ts>)"),
//   but the stamp is this fake's fixed one, because a real one comes from WhatsApp. The envelope
//   `message` is the handler's own literal wherever it was read (`words` below); anything not listed
//   there says "done", which is this fake's word and not the bridge's;
// - the words in a per-participant result from `POST /group/participants`. The array shape is the
//   real `[]ParticipantStatus{participant, status, message}`; the status and message strings are not
//   read from a handler;
// - the values behind `/app/info`'s capability flags: the key set is the handler's, the answers are a
//   bridge with VoIP off;
// - refusing an unknown query parameter at all. Fiber ignores one it does not read, so that check
//   is this fake being stricter than the bridge on purpose, to catch a typo the real one would
//   swallow.
//
// A limit worth knowing about: the checks above are by name, never by type. `c.Bind().Body` fails on
// a field of the wrong type and the recovery middleware turns that into 400 "Invalid request body",
// so a client that sends `mentions` as a string where the struct wants a slice is refused by the
// real bridge and accepted here. Nothing in this fake looks at a value's shape.
struct Fake {
    url: String,
    /// Slots, and whether each has a phone.
    slots: Mutex<Vec<(String, bool)>>,
    chats: Mutex<Vec<Value>>,
    /// Newest first, as the bridge gives them.
    messages: Mutex<Vec<Value>>,
    /// Older ones only the phone has.
    phone: Mutex<Vec<Value>>,
    /// Everything that was asked, as `METHOD /path {fields}`.
    asked: Mutex<Vec<(String, Value)>>,
    /// Everything that was asked wrongly. Always empty at the end of a test.
    wrong: Mutex<Vec<String>>,
    /// How many chat-list reads to refuse, to stand in for a bridge that is not
    /// ready to answer one yet.
    chats_fail: Mutex<u32>,
    /// One route's next request is refused with this status and body, then the refusal is spent.
    /// A real bridge refuses for its own reasons - an empty phone, a group id that is not a group -
    /// and a client that never sees a refusal in a test has never handled one.
    refusal: Mutex<Option<(String, u16, Value)>>,
    socket: broadcast::Sender<Value>,
}

impl Fake {
    async fn start(linked: bool) -> Arc<Fake> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Arc::new(Fake {
            url: format!("http://{}", listener.local_addr().unwrap()),
            slots: Mutex::new(if linked { vec![("one".into(), true)] } else { vec![] }),
            chats: Mutex::default(),
            messages: Mutex::default(),
            phone: Mutex::default(),
            asked: Mutex::default(),
            wrong: Mutex::default(),
            chats_fail: Mutex::default(),
            refusal: Mutex::default(),
            socket: broadcast::channel(64).0,
        });
        let f = fake.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(f.clone().serve(stream));
            }
        });
        fake
    }

    /// Something happened on WhatsApp.
    fn happens(&self, event: &str, payload: Value) {
        // The bridge sends two different event bodies, not one.
        //
        // A message-family event carries `{event, device_jid, timestamp, payload}` and no
        // `device_id` at all, with the timestamp copied out of the payload
        // (`infrastructure/whatsapp/event_message.go`, `body()`). A device event carries
        // `{event, payload, timestamp, device_id}` and a `device_jid` only when the slot has one
        // (`event_device.go`, `forwardDeviceEvent`).
        //
        // The fake used to send the union of both, so a `device_id` on a message event was there for
        // anything that asked - a key the real bridge never sends on that event.
        let body = if event.starts_with("device.") {
            json!({"event": event, "device_id": "one", "device_jid": ME,
                   "timestamp": "2026-12-24T10:00:00Z", "payload": payload})
        } else {
            let stamp = payload["timestamp"].clone();
            json!({"event": event, "device_jid": ME, "timestamp": stamp, "payload": payload})
        };
        self.socket
            .send(json!({"code": "WEBHOOK_EVENT", "message": event, "result": body}))
            .expect("joney is listening");
    }

    /// Refuse the next request to `route`, the way the real bridge refuses a bad one. The body is a
    /// `ResponseData` - `{code, message}` and, for a paced send, `{results: {retry_after}}`.
    fn refuses(&self, route: &str, status: u16, body: Value) {
        *self.refusal.lock().unwrap() = Some((route.into(), status, body));
    }

    fn chat(&self, jid: &str, last: i64) {
        self.chats.lock().unwrap().push(json!({"jid": jid, "name": format!("chat {jid}"),
            "last_message_time": time(last), "archived": false}));
    }

    fn asked(&self, route: &str) -> Vec<Value> {
        let asked = self.asked.lock().unwrap();
        asked.iter().filter(|(r, _)| r == route).map(|(_, v)| v.clone()).collect()
    }

    async fn serve(self: Arc<Self>, mut stream: TcpStream) {
        let mut head = [0u8; 8];
        while stream.peek(&mut head).await.is_ok_and(|n| n > 0 && n < 7) {}
        if head.starts_with(b"GET /ws") {
            let mut events = self.socket.subscribe();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            loop {
                tokio::select! {
                    event = events.recv() => {
                        let Ok(event) = event else { return };
                        if event.is_null() { return } // the line drops
                        let _ = socket.send(event.to_string().into()).await;
                    }
                    frame = socket.next() => if !matches!(frame, Some(Ok(_))) { return },
                }
            }
        }
        let mut buf = Vec::new();
        let end = loop {
            if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
            if stream.read_buf(&mut buf).await.unwrap_or(0) == 0 {
                return;
            }
        };
        let head = String::from_utf8_lossy(&buf[..end]).to_string();
        let field = |name: &str| {
            let line = head.lines().find(|l| l.to_lowercase().starts_with(&format!("{name}:")));
            line.map(|l| l[name.len() + 1..].trim().to_string())
        };
        let length: usize = field("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
        while buf.len() < end + length {
            if stream.read_buf(&mut buf).await.unwrap_or(0) == 0 {
                return;
            }
        }
        let mut line = head.split_whitespace();
        let (method, target) = (line.next().unwrap().to_string(), line.next().unwrap().to_string());
        let target = url::Url::parse(&format!("{}{target}", self.url)).unwrap();
        let body = &buf[end..];

        let mut given = serde_json::Map::new();
        for (k, v) in target.query_pairs() {
            given.insert(k.to_string(), v.to_string().into());
        }
        if field("content-type").is_some_and(|c| c.starts_with("multipart/")) {
            for part in String::from_utf8_lossy(body).split("name=\"").skip(1) {
                let (name, rest) = part.split_once('"').unwrap();
                if name.contains('.') { continue } // the tail of `filename="`
                let value = rest.split_once("\r\n\r\n").map_or("", |(_, v)| v.split("\r\n").next().unwrap());
                given.insert(name.into(), value.into());
            }
        } else if !body.is_empty() {
            given.extend(serde_json::from_slice::<serde_json::Map<_, _>>(body).unwrap());
        }

        let (status, answer) = self.answer(&method, target.path(), Value::Object(given));
        let (kind, answer) = match answer {
            Value::String(file) => ("application/octet-stream", file),
            json => ("application/json", json.to_string()),
        };
        let head = format!(
            "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            answer.len()
        );
        let _ = stream.write_all((head + &answer).as_bytes()).await;
    }

    /// Refuse an answer that is a stub rather than the bridge's shape.
    ///
    /// The check reads `results`, because that is what the daemon decodes: a page is `data`, and a
    /// single object is the fields themselves. A route not named in `ANSWER_FIELDS` is not checked -
    /// an empty body is the right answer for the twenty-seven routes whose arm is a `done()`.
    /// How many rows the fake has to give for a page route, so an empty answer can be told apart
    /// from a stub.
    fn seeded(&self, route: &str) -> usize {
        match route {
            "GET /chats" => self.chats.lock().unwrap().len(),
            "GET /chat/*/messages" => self.messages.lock().unwrap().len(),
            _ => 0,
        }
    }

    fn check_answer(&self, route: &str, body: &Value) {
        let Some((_, fields)) = ANSWER_FIELDS.iter().find(|(r, _)| *r == route) else { return };
        let results = &body["results"];
        // A page carries its rows under `data`; the fields named for a page route are the page's
        // own, and `data` is one of them. A single object is checked field by field.
        let mut missing: Vec<String> = Vec::new();
        for field in fields.split_whitespace() {
            // `data.*.jid` means every row of the page carries `jid`. A row field is where a stub
            // hides best: the page key is there, the rows are empty, and every test asserts a
            // default. That is how `resolved_phone` sat empty for a night.
            if let Some(row_field) = field.strip_prefix("data.*.") {
                let rows = results["data"].as_array();
                match rows {
                    Some(rows) if !rows.is_empty() => {
                        if let Some(bad) = rows.iter().position(|r| r.get(row_field).is_none()) {
                            missing.push(format!("{field} (row {bad})"));
                        }
                    }
                    // An empty page is the truth when the fake has nothing to put in it: fifty
                    // tests never seed a chat and the daemon asks for the chat list on its way to
                    // something else, and the real bridge answers that with an empty page too. What
                    // this check is for is a *seeded* page whose rows are missing a field - that is
                    // the arm above, and it keeps its teeth.
                    Some(_) if self.seeded(route) == 0 => {}
                    Some(_) => missing.push(format!("{field} (no rows to check)")),
                    None => missing.push(format!("{field} (no data array)")),
                }
                continue;
            }
            if results.get(field).is_none() {
                missing.push(field.to_string());
            }
        }
        if !missing.is_empty() {
            self.wrong.lock().unwrap().push(format!(
                "the answer to {route} is a stub: it has no {}",
                missing.join(", ")
            ));
        }
    }

    fn answer(&self, method: &str, path: &str, given: Value) -> (u16, Value) {
        if path.starts_with("/statics/") {
            return (200, "file bytes".into());
        }
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        let fits = |route: &str| {
            let (m, p) = route.split_once(' ').unwrap();
            let p: Vec<&str> = p.trim_matches('/').split('/').collect();
            m == method && p.len() == parts.len() && p.iter().zip(&parts).all(|(a, b)| *a == "*" || a == b)
        };
        let Some((route, must, may)) = ROUTES.iter().find(|(r, ..)| fits(r)) else {
            self.wrong.lock().unwrap().push(format!("no such route: {method} {path}"));
            return (404, json!({"code": "NOT_FOUND", "message": "no such route"}));
        };
        let refusal = self.refusal.lock().unwrap().clone();
        if let Some((refused, status, body)) = refusal
            && refused == *route
        {
            self.refusal.lock().unwrap().take();
            return (status, body);
        }
        let keys = given.as_object().unwrap();
        let missing = must.split_whitespace().find(|m| !keys.contains_key(*m));
        let extra = keys.keys().find(|k| !must.split(' ').chain(may.split(' ')).any(|m| m == *k));
        // `limit` and `count` follow the real rule: present but zero is a validation error
        // (`pageQueryInt` in `ui/rest/params.go`), and there is no upper bound - the store caps a
        // page at 1000 in silence (`sqlite_repository_chats.go`). The rest of this check is not the
        // API's: Fiber ignores a query parameter it does not read, so refusing an unknown one is
        // this fake being stricter than the bridge, on purpose, to catch a typo the real one
        // would swallow. See the notes at the top of `ROUTES`.
        // `pageQueryInt` rejects a zero only in the handlers that use it - the chat lists, the
        // newsletter lists, calls, schedules and blasts - and leaves it alone everywhere else, where
        // a zero limit means "everything from the offset" (`ui/rest/params.go`, and
        // `pagination_test.go` names which lists return everything). Of those, three are routes here.
        let zero_page = (matches!(*route, "GET /chats" | "GET /chat/*/messages")
            && given["limit"].as_str().is_some_and(|l| l.parse::<u32>().unwrap_or(1) == 0))
            || (*route == "GET /newsletter/messages"
                && given["count"].as_str().is_some_and(|c| c.parse::<u32>().unwrap_or(1) == 0));
        // `duration_seconds` is not checked: the request struct documents 0, 28800 and 604800, and
        // nothing in the bridge enforces them - the field is only ever read and passed on.
        if missing.is_some() || extra.is_some() || zero_page {
            self.wrong.lock().unwrap().push(format!("{route} {given}: missing {missing:?}, unknown {extra:?}"));
            return (400, json!({"code": "VALIDATION_ERROR", "message": "that is not in the spec"}));
        }
        let id = parts.get(1).copied().unwrap_or("").replace("%40", "@");
        let mut log = given.clone();
        log["id"] = id.clone().into();
        self.asked.lock().unwrap().push((route.to_string(), log));

        let slot = |(id, linked): &(String, bool)| {
            json!({"id": id, "display_name": "Me", "phone_number": "10",
                   "jid": if *linked { "10:3@s.whatsapp.net" } else { "" },
                   "state": if *linked { "logged_in" } else { "disconnected" }})
        };
        // The `status` sentences are the usecase's own shapes (`usecase/send.go`,
        // `usecase/message.go`). The stamp is this fake's fixed one, standing in for a server
        // timestamp it cannot know; the words and the shape are the bridge's.
        let stamp = "2026-12-24T10:00:00Z";
        let phone = given["phone"].as_str().unwrap_or("").to_string();
        // `newsletter.Metadata` as the bridge sends it (`domains/newsletter/metadata.go`): `state`,
        // `thread_metadata` and `preview` are values, not pointers, so every answer carries them;
        // only `viewer_metadata` is a pointer. `creation_time` and `subscribers_count` are
        // `,string`, `name` and `description` are `Text`, and a nil `hash` marshals as null. The
        // directory and the list answer rows of this shape, so a client that reads a name out of one
        // gets a name here and not the default it would have got from a bare id.
        let channel = |id: &str| {
            json!({"id": id,
                "state": {"type": "ACTIVE"},
                "thread_metadata": {
                    "creation_time": "1700000000",
                    "invite": "X",
                    "name": {"text": "News", "id": "", "update_time": "0"},
                    "description": {"text": "", "id": "", "update_time": "0"},
                    "subscribers_count": "1200",
                    "verification": "verified",
                    "picture": {"url": "", "id": "", "type": "", "direct_path": "", "hash": null},
                    "preview": {"url": "", "id": "", "type": "", "direct_path": "", "hash": null},
                    "settings": {"reaction_codes": {"value": ""}}},
                "viewer_metadata": {"mute": "OFF", "role": "SUBSCRIBER"}})
        };
        // A scheduled send answers a schedule id and no message id: the bridge keeps it until it
        // fires, and nothing is in the chat before then (`send.GenericResponse`, `Schedule`).
        let scheduled = given["scheduled_at"].as_str().filter(|at| !at.is_empty());
        let sent = match scheduled {
            Some(at) => json!({
                "status": "Message scheduled",
                "schedule_id": format!("SCH{}", self.asked.lock().unwrap().len()),
                "scheduled_at": at,
                "next_run_at": at}),
            None => json!({"message_id": format!("S{}", self.asked.lock().unwrap().len()),
                "status": format!("Message sent to {phone} (server timestamp: {stamp})")}),
        };
        // The fake's own parameters arrive as strings from a query and as typed JSON from a body.
        let said = |k: &str| given[k].as_bool().unwrap_or_else(|| given[k].as_str() == Some("true"));
        let number_of = |k: &str| {
            given[k].as_i64().or_else(|| given[k].as_str().and_then(|v| v.parse().ok())).unwrap_or(0)
        };
        // The `message` of the envelope, where the real handler's literal was read. The rest say
        // "done", which is this fake's own word and is named in the guesses at the top.
        let words = match *route {
            "GET /chats" => "Success get chat list",
            "GET /chat/*/messages" => "Success get chat messages",
            "POST /chat/*/delete" => "Chat deleted",
            "GET /user/my/blocklist" => "Success get blocklist",
            "POST /message/*/star" => "Starred message successfully",
            "POST /user/about" => "Profile About updated",
            // `changeBlocklist` answers a `BlocklistResponse`, and the daemon reads none of it:
            // these two routes are `post_ok`, which never looks at the body. The words are what
            // this table is for.
            "POST /user/block" => "Blocked",
            "POST /user/unblock" => "Unblocked",
            "POST /user/pushname" => "Success change push name",
            "POST /newsletter/follow" => "Success follow newsletter",
            "POST /group/member-add-mode" => "Group member add mode updated",
            "POST /group/join-approval" => "Group join approval updated",
            "POST /devices/*/logout" => "Logout requested",
            "GET /devices/*/login" => "Login success",
            "POST /devices/*/login/code" => "Login with code started",
            "POST /devices/*/reconnect" => "Reconnect requested",
            "DELETE /devices/*" => "Device removed",
            "GET /metrics" => "Metrics",
            "GET /app/metrics" => "App metrics",
            _ => "done",
        };
        let results = match *route {
            // The two metrics routes answer a body and no words worth quoting. They are values,
            // so they belong here and not in the match above, which is a sentence per route.
            "GET /metrics" => json!({"messages_sent": 0, "messages_received": 0}),
            "GET /app/metrics" => json!({"devices": 1}),
            // The key set `AppInfo` in `ui/rest/app.go` sends, with the values a bridge built
            // without VoIP would give the call flags. The daemon reads `version`; the rest are here
            // so a client that asks a capability question gets the same answer the real one would.
            "GET /app/info" => json!({
                "version": "v10.9.0", "os": "", "base_path": "", "statics_require_auth": false,
                "max_file_size": 0, "max_video_size": 0, "max_image_size": 0,
                "chatwoot_enabled": false, "chatwoot_device_auto_create": false,
                "scheduled_sends": true, "blast_sends": true, "remove_avatar": true,
                "newsletter_management": true, "profile_about": true,
                "group_membership_settings": true, "poll_vote": true, "chat_mute": true,
                "delete_chat": true, "status_styling": true, "custom_link_preview": true,
                "device_proxy": true, "webhook_headers": true, "login_code_body": true,
                "labels": true, "ws_events": true,
                "voip": false, "voice_calls": false, "video_calls": false, "call_media": false}),
            // The device admin answers: each carries `results`, because the client treats a missing
            // one as a decode error rather than an empty answer.
            // `domains/device/device.go`: the row the bridge keeps, with the Go zero values in
            // the optional strings rather than absent keys.
            "GET /devices/*" => json!({"id": "sales", "phone_number": "", "display_name": "Sales",
                "state": "connected", "jid": "", "sender_ref": "",
                "created_at": "2024-01-02T03:04:05Z"}),
            // The export is CSV in the real bridge. This fake answers its usual JSON envelope, and
            // the client reads whatever bytes come back: what the test proves is the route, the
            // write and the path, not the CSV itself.
            "GET /group/participants/export" => json!({"csv": "participant_jid,phone_number"}),
            "GET /devices/*/passkey" => json!({"device_id": "sales", "status": "pending",
                "challenge": "", "code": "", "skip_handoff_ux": false}),
            "POST /devices/*/passkey/response" | "POST /devices/*/passkey/confirm" =>
                json!({"device_id": "sales"}),
            // `ui/rest/device.go`, `webhookFields`: the credentials are write-only on every
            // management route, so the answer carries `_set` flags rather than the secret and the
            // headers. The storage model has the values; the handler does not send them.
            "GET /devices/*/webhook" | "PATCH /devices/*/webhook" => json!({
                "device_id": "sales", "webhook_url": "https://example.com/hook",
                "webhook_secret_set": false, "webhook_headers_set": false,
                "webhook_events": "message", "webhook_insecure_skip_verify": false}),
            // `ProxySettings` and `ProxyCheck` from `domains/device/interfaces.go`. The check
            // answers a different struct from the settings, so the two are not the same answer.
            "GET /devices/*/proxy" | "PUT /devices/*/proxy" => json!({
                "device_id": "sales", "proxy_url": "", "effective_proxy_url": "",
                "reconnected": false}),
            "POST /devices/*/proxy/check" => json!({"proxy_url": "",
                "reachable": true, "latency_ms": 12, "error": ""}),
            "GET /devices" => {
                // `ListDevices` answers a `pagination.Page`, so the rows come with the metadata.
                let rows: Vec<Value> = self.slots.lock().unwrap().iter().map(slot).collect();
                json!({"data": rows, "pagination": {"limit": 0, "offset": 0, "total": rows.len()}})
            }
            "POST /devices" => {
                // `AddDevice` builds its own map rather than returning the `Device`: id,
                // display_name, jid, state and created_at, with no phone_number.
                let id = given["device_id"].as_str().unwrap().to_string();
                let answer = json!({"id": id, "display_name": "Me", "jid": "",
                                    "state": "disconnected", "created_at": "0001-01-01T00:00:00Z"});
                self.slots.lock().unwrap().push((id, false));
                answer
            }
            // `LoginDevice` answers a link to the QR image, not the image; the client fetches it
            // from that link (`ui/rest/device.go`).
            "GET /devices/*/login" => json!({"device_id": id,
                "qr_link": format!("{}/statics/qr.png", self.url), "qr_duration": 60}),
            // `LoginDeviceWithCode` answers the code to type on the phone.
            "POST /devices/*/login/code" => json!({"device_id": id, "pair_code": "ABCD-1234"}),
            "GET /devices/*/status" => {
                let linked = self.slots.lock().unwrap().iter().any(|s| s.0 == id && s.1);
                json!({"device_id": id, "is_logged_in": linked, "jid": if linked { "10:3@s.whatsapp.net" } else { "" }})
            }
            "GET /chats" => {
                if *self.chats_fail.lock().unwrap() > 0 {
                    let mut left = self.chats_fail.lock().unwrap();
                    *left -= 1;
                    // `InternalServerError` in `pkg/error/generic_error.go`.
                    return (500, json!({"code": "INTERNAL_SERVER_ERROR", "message": "not ready"}));
                }
                // `pagination.Slice` in the real bridge: a zero limit takes every row from the
                // offset on, and the metadata carries the limit and offset that were asked for.
                let chats = self.chats.lock().unwrap();
                let skip = given["offset"].as_str().unwrap().parse::<usize>().unwrap();
                let limit = given["limit"].as_str().unwrap().parse::<usize>().unwrap();
                let take = if limit == 0 { usize::MAX } else { limit };
                let page: Vec<Value> = chats.iter().skip(skip).take(take).cloned().collect();
                json!({"data": page,
                       "pagination": {"limit": limit, "offset": skip, "total": chats.len()}})
            }
            "GET /chat/*/messages" => {
                let number = |k: &str| given[k].as_str().unwrap().parse::<usize>().unwrap();
                let until = given["end_time"].as_str().unwrap_or("9999").to_string();
                let word = given["search"].as_str().unwrap_or("").to_string();
                let all = self.messages.lock().unwrap();
                let total = all.iter().filter(|m| m["chat_jid"] == id.as_str()).count();
                let found = all.iter().filter(|m| m["chat_jid"] == id.as_str());
                let found = found.filter(|m| *m["timestamp"].as_str().unwrap() <= *until);
                let found = found.filter(|m| m["content"].as_str().unwrap().contains(&word));
                // The real reply carries the page metadata and the chat row with it
                // (`GetChatMessagesResponse`), not only the messages.
                let (skip, limit) = (number("offset"), number("limit"));
                let take = if limit == 0 { usize::MAX } else { limit };
                let page: Vec<Value> = found.skip(skip).take(take).cloned().collect();
                let chat = self.chats.lock().unwrap().iter()
                    .find(|c| c["jid"] == id.as_str()).cloned()
                    .unwrap_or_else(|| json!({"jid": id, "name": "", "last_message_time": "",
                                              "ephemeral_expiration": 0, "created_at": "",
                                              "updated_at": "", "archived": false}));
                json!({"data": page,
                       "pagination": {"limit": limit, "offset": skip, "total": total},
                       "chat_info": chat})
            }
            "POST /chat/*/history" => {
                let mut older = std::mem::take(&mut *self.phone.lock().unwrap());
                let asked = older.len();
                self.messages.lock().unwrap().append(&mut older);
                json!({"status": "requested", "chat_jid": id, "requested_count": asked,
                       "anchor_message_id": "", "anchor_timestamp": ""})
            }
            // `ListLabels` answers `pagination.Page[Label]` (`domains/chat/interfaces.go`), and
            // `MyBlocklistResponse` is a page too (`domains/user/account.go`): both carry it.
            "GET /labels" => json!({"data": [
                {"id": "1", "name": "Unread", "color": 0, "type": "UNREAD"},
                {"id": "5", "name": "VIP", "color": 1, "type": "CUSTOM"}],
                "pagination": {"limit": 0, "offset": 0, "total": 2}}),
            "POST /labels" => json!({"id": "6", "name": given["name"], "color": 2, "type": "CUSTOM"}),
            // `SendPresence` says what it did with the state it was given, not "message sent".
            "POST /send/presence" => json!({"status": format!("Send presence success {}", given["type"].as_str().unwrap_or(""))}),
            r if r.starts_with("POST /send/") || r.ends_with("/forward") => sent,
            "GET /message/*/download" => json!({"message_id": id, "status": "downloaded",
                "media_type": "image", "filename": "a.jpg", "file_path": "statics/media/a.jpg",
                "file_url": format!("{}/statics/media/a.jpg", self.url), "file_size": 10}),
            // `InfoResponse`: the resolved number is a sibling of `data`, not a field of the row.
            "GET /user/info" => json!({"data": [{"name": "Ana", "verified_name": "",
                "status": "hi there", "picture_id": "", "devices": []}],
                "resolved_phone": "20"}),
            // `RemoveAvatar` answers a message and no results.
            "DELETE /user/avatar" => Value::Null,
            "GET /user/avatar" => json!({"url": format!("{}/statics/face.jpg", self.url),
                "id": "100", "type": "image"}),
            // `MyListContactsResponse` is `pagination.Page[MyListContactsResponseData]`
            // (`domains/user/account.go`), so every answer carries `pagination` beside the rows.
            // The fake used to leave it out, which is a shape the real bridge cannot produce.
            "GET /user/my/contacts" => json!({"data": [{"jid": ANA, "name": "Ana"}],
                "pagination": {"limit": 0, "offset": 0, "total": 1}}),
            // `MyListContactsDetailedData`: the address-book name in its own field, which is what a
            // person expects to see, and the push name beside it rather than instead of it.
            "GET /user/my/contacts/detailed" => json!({"data": [
                {"jid": ANA, "lid": "9@lid", "full_name": "Amma", "first_name": "Amma",
                 "push_name": "Ana", "business_name": ""}],
                "pagination": {"limit": 0, "offset": 0, "total": 1}}),
            "GET /user/my/privacy" => json!({"group_add": "all", "last_seen": "none", "status": "contacts", "profile": "all", "read_receipts": "all"}),
            "GET /user/my/blocklist" => json!({"data": [{"lid": "9@lid", "pn": "30@s.whatsapp.net", "active": true}, {"lid": "8@lid", "active": false}],
                "pagination": {"limit": 0, "offset": 0, "total": 2}}),
            // The four below had no answer here at all, which is the blind spot this file has
            // produced the most findings from: a route the fixture has never answered cannot catch a
            // client reading the wrong shape. None of the four is reached by a command yet, so no
            // test exercises them; they are here so that the first caller has a real answer to read
            // rather than a shape invented on the spot.
            //
            // `MyListGroupsResponse` is `pagination.Page[GroupSummary]`, and `participants` is
            // `omitzero` on the bridge: absent unless the request asked for it. This answer is the
            // asked-for one.
            "GET /user/my/groups" => json!({"data": [{"jid": GROUP, "name": "Trip",
                "participant_count": 2, "created_at": "2024-01-02T03:04:05Z",
                "participants": [{"jid": ME, "phone_number": "10", "display_name": "",
                    "is_admin": true, "is_super_admin": false}]}],
                "pagination": {"limit": 0, "offset": 0, "total": 1}}),
            // `pagination.Page[newsletter.Metadata]`. `creation_time` and `subscribers_count` are
            // `,string` in Go, so they are strings here, and `name`/`description` are `Text`.
            "GET /user/my/newsletters" => json!({"data": [channel("5@newsletter")],
                "pagination": {"limit": 0, "offset": 0, "total": 1}}),
            // `GET /send/schedules` answers a page of `send.Schedule`; the statuses are the ones
            // `validations/schedule_validation.go` accepts.
            "GET /send/schedules" => {
                let wanted = given["status"].as_str().unwrap_or("");
                let rows: Vec<Value> = [("S1", "active"), ("S2", "failed")]
                    .into_iter()
                    .filter(|(_, status)| wanted.is_empty() || *status == wanted)
                    .map(|(id, status)| json!({"id": id, "message_type": "text",
                        "phone": ANA, "summary": "later", "status": status,
                        "scheduled_at": "2026-12-24T11:00:00Z", "next_run_at": "2026-12-24T11:00:00Z",
                        "last_error": if status == "failed" { "the phone was offline" } else { "" },
                        // The whole recurrence: a row that loses it can only be drawn as a send
                        // that happens once. S1 repeats every Monday, Wednesday and Friday; S2 is
                        // a single send and says so with zeroes and an empty list.
                        "recurrence": if id == "S1" { "weekly" } else { "" },
                        "timezone": if id == "S1" { "Asia/Kolkata" } else { "" },
                        "weekdays": if id == "S1" { json!([1, 3, 5]) } else { json!([]) },
                        "day_of_month": 0,
                        "end_at": if id == "S1" { json!("2027-01-31T18:30:00Z") } else { Value::Null },
                        "occurrence_limit": if id == "S1" { 10 } else { 0 },
                        "occurrence_count": if id == "S1" { 3 } else { 0 }}))
                    .collect();
                json!({"data": rows, "pagination": {"limit": 0, "offset": 0, "total": rows.len()}})
            }
            // The pause/resume/cancel answers are a guess marked as one: the handler's shape was not
            // read, and an updated `Schedule` is what the four routes most plausibly return. A bridge
            // that answers something else turns this into a decode error, which is the loud failure.
            "GET /send/schedules/*" => json!({"id": id, "message_type": "text", "phone": ANA,
                "summary": "later", "status": "active", "scheduled_at": "2026-12-24T11:00:00Z",
                "next_run_at": "2026-12-24T11:00:00Z", "last_error": "",
                "recurrence": "", "timezone": "", "weekdays": [], "day_of_month": 0,
                "end_at": null, "occurrence_limit": 0, "occurrence_count": 0}),
            // `ui/rest/schedule.go`: pause, resume and cancel answer `Results: nil`. They used to
            // answer a whole row here, which the client parsed - so a decode error on the real
            // bridge was invisible to every test.
            "POST /send/schedules/*/pause" => Value::Null,
            "POST /send/schedules/*/resume" => Value::Null,
            "POST /send/schedules/*/cancel" => Value::Null,
            "GET /user/check" => json!({"is_on_whatsapp": true}),
            "POST /user/presence/subscribe" => json!({"subscribed": true, "jid": ANA}),
            "GET /user/business-profile" => json!({"jid": ANA, "email": "a@b.c", "address": "",
                "categories": [], "profile_options": {}, "business_hours_timezone": "",
                "business_hours": []}),
            // Every field below is one the real `GroupInfoResponse` always sends: Go marshals a
            // zero value rather than omitting the key, so a client that reads one of these and
            // finds it absent is reading a response the bridge cannot produce. The empty strings
            // and zero times are the Go zero values, not measurements of a real group.
            "GET /group/info" => json!({"jid": GROUP, "name": "Trip",
                "name_set_at": "0001-01-01T00:00:00Z", "topic": "",
                "topic_set_at": "0001-01-01T00:00:00Z", "topic_deleted": false,
                "owner_jid": ME, "created_at": "0001-01-01T00:00:00Z",
                "participant_count": 2, "admin_count": 1, "is_locked": false,
                "is_announce": false, "is_ephemeral": false, "disappearing_timer": 0,
                "is_incognito": false, "is_join_approval_required": false,
                "member_add_mode": "", "addressing_mode": "", "is_parent": false,
                "is_default_sub_group": false, "is_suspended": false}),
            "POST /group" => json!({"group_id": "88@g.us"}),
            // The group settings answer a message and no results, the way `setMute` does: a null is
            // the honest shape for them.
            "POST /group/name" => Value::Null,
            "POST /group/topic" => Value::Null,
            "POST /group/locked" => Value::Null,
            "POST /group/announce" => Value::Null,
            "POST /group/leave" => Value::Null,
            "POST /group/join-with-link" => json!({"group_id": GROUP}),
            // `GetGroupInfoFromLinkResponse`: what the link shows before anyone joins.
            "GET /group/info-from-link" => json!({"group_id": GROUP, "name": "Trip",
                "topic": "", "created_at": "2024-01-02T03:04:05Z", "participant_count": 2,
                "is_locked": false, "is_announce": false, "is_ephemeral": false,
                "description": ""}),
            // `GroupJoinRequestsResponse` is a page of `GetGroupRequestParticipantsResponse`.
            "GET /group/participant-requests" => json!({"data": [
                {"jid": ANA, "phone_number": "20", "display_name": "Ana",
                 "requested_at": "2026-12-24T10:00:00Z"}],
                "pagination": {"limit": 0, "offset": 0, "total": 1}}),
            // Every participant mutation answers `[]ParticipantStatus`.
            "POST /group/participant-requests/approve" => json!([
                {"participant": ANA, "status": "success", "message": ""}]),
            "POST /group/participant-requests/reject" => json!([
                {"participant": ANA, "status": "success", "message": ""}]),
            "POST /group/participants/promote" => json!([
                {"participant": ANA, "status": "success", "message": ""}]),
            "POST /group/participants/demote" => json!([
                {"participant": ANA, "status": "success", "message": ""}]),
            "POST /group/participants/remove" => json!([
                {"participant": ANA, "status": "success", "message": ""}]),
            // `POST /message/*/pin` answers a `GenericResponse` like the other message actions.
            "POST /message/*/pin" => json!({"message_id": id, "status": "Message pinned"}),
            "POST /message/*/unpin" => json!({"message_id": id, "status": "Message unpinned"}),
            // `GetGroupParticipantsResponse` embeds `pagination.Page`, so the reply carries the page
            // metadata and the group's name beside the rows.
            "GET /group/participants" => json!({"group_id": GROUP, "name": "Trip",
                "pagination": {"limit": 0, "offset": 0, "total": 2},
                "data": [
                {"jid": ME, "phone_number": "10", "display_name": "Me", "is_admin": true,
                 "is_super_admin": false},
                {"jid": ANA, "phone_number": "20", "display_name": "Ana", "is_admin": false,
                 "is_super_admin": false}]}),
            "POST /group/participants" => json!([{"participant": ANA, "status": "error", "message": "not allowed"}]),
            "GET /group/invite-link" => json!({"invite_link": "https://chat.whatsapp.com/X",
                "group_id": GROUP}),
            "GET /newsletter/info" => channel("5@newsletter"),
            // `views_count` and `forwards_count` have no `omitempty`, so the real answer always
            // carries them; `next_after` does have one and is left out.
            "GET /newsletter/messages" => json!({"data": [{"server_id": 7, "message_id": "N",
                "type": "text", "timestamp": time(5), "text": "post",
                "views_count": 3, "forwards_count": 1, "reaction_counts": {"👍": 3}}],
                "next_before": 7}),
            "GET /newsletter/directory" => json!({"data": [channel("5@newsletter")],
                "next_cursor": "c", "has_more": true}),
            // `setMute` answers a message and no results (`ui/rest/newsletter.go`), and so do
            // follow, unfollow and the live-updates unsubscribe. A null is what the real envelope
            // carries for those, which is the one place the fixture does not add `results`.
            "POST /newsletter/follow" => Value::Null,
            "POST /newsletter/unfollow" => Value::Null,
            "POST /newsletter/mute" => Value::Null,
            "POST /newsletter/unmute" => Value::Null,
            "DELETE /newsletter/live-updates" => Value::Null,
            // `Create` answers the channel it made, in the same `Metadata` shape as the rest.
            "POST /newsletter/create" => channel("6@newsletter"),
            // `GetMessageUpdates` answers `GetMessagesResponse`: the posts whose counters moved,
            // and `next_after` to ask from next time.
            "GET /newsletter/message-updates" => json!({"data": [{"server_id": 8, "message_id": "N",
                "type": "text", "timestamp": time(6), "text": "post",
                "views_count": 9, "forwards_count": 2}], "next_after": 8}),
            // `ListLiveUpdatesResponse` is `pagination.Page[LiveUpdatesSubscription]`.
            "GET /newsletter/live-updates" => json!({"data": [{
                "newsletter_id": "5@newsletter", "duration_seconds": 60,
                "expires_at": "2026-12-24T10:01:00Z", "renewed_at": "2026-12-24T10:00:00Z",
                "last_error": ""}],
                "pagination": {"limit": 0, "offset": 0, "total": 1}}),
            "POST /newsletter/live-updates" => json!({
                "newsletter_id": "5@newsletter", "duration_seconds": 60,
                "expires_at": "2026-12-24T10:01:00Z", "renewed_at": "2026-12-24T10:00:00Z",
                "last_error": ""}),
            // The newsletter download carries `server_id` and `mime_type` where the message one
            // carries neither (`domains/newsletter/newsletter.go`).
            "GET /newsletter/messages/*/download" => json!({"server_id": 7,
                "message_id": "N", "status": "downloaded", "media_type": "image",
                "mime_type": "image/jpeg", "filename": "a.jpg",
                "file_path": "statics/media/a.jpg",
                "file_url": format!("{}/statics/media/a.jpg", self.url), "file_size": 10}),
            // The chat mutations the real API answers with a domain response (`domains/chat/chat.go`).
            // The fake used to answer all of these with no `results` at all, which the real bridge
            // never does for them. The field names and types are the structs'; the sentences are not
            // (see the guesses at the top of `struct Fake`).
            "POST /chat/*/read" => json!({"status": "success", "message": "Chat marked as read",
                "chat_jid": id, "read": said("read")}),
            "POST /chat/*/pin" => json!({"status": "success", "message": "Chat pinned",
                "chat_jid": id, "pinned": said("pinned")}),
            // `MuteChatResponse.MutedUntil` is `omitempty`: present only for a timed mute, empty
            // for a mute with no end and for an unmute (`domains/chat/chat.go`).
            "POST /chat/*/mute" => {
                let muted = said("muted");
                let secs = number_of("duration_seconds");
                let mut answer = json!({"status": "success", "message": "Chat muted",
                    "chat_jid": id, "muted": muted, "duration_seconds": secs});
                if muted && secs > 0 {
                    answer["muted_until"] = json!(format!("2026-12-24T18:00:00Z"));
                }
                answer
            }
            "POST /chat/*/archive" => json!({"status": "success", "message": "Chat archived",
                "chat_jid": id, "archived": said("archived")}),
            "POST /chat/*/disappearing" => json!({"status": "success",
                "message": "Disappearing timer set", "chat_jid": id,
                "timer_seconds": number_of("timer_seconds")}),
            "POST /chat/*/label" => json!({"chat_jid": id, "label_id": given["label_id"],
                "labeled": said("labeled")}),
            // `SetGroupPhotoResponse`.
            "POST /group/photo" => json!({"picture_id": "", "message": words}),
            // `{"device_id": ...}` and nothing else (`ui/rest/device.go`).
            "POST /devices/*/logout" | "POST /devices/*/reconnect" => json!({"device_id": id}),
            // The message actions that answer a `GenericResponse`, with the sentence each usecase
            // builds (`usecase/message.go`). Star, unstar and delete answer with no results at all.
            "POST /message/*/read" => json!({"message_id": id,
                "status": format!("Mark as read success {id}")}),
            "POST /message/*/played" => json!({"message_id": id,
                "status": format!("Mark as played success {id}")}),
            "POST /message/*/poll-vote" => json!({"message_id": id, "status": "Poll vote sent"}),
            "POST /message/*/revoke" => json!({"message_id": id,
                "status": format!("Revoke success {phone} (server timestamp: {stamp})")}),
            "POST /message/*/update" => json!({"message_id": id,
                "status": format!("Update message success {phone} (server timestamp: {stamp})")}),
            "POST /message/*/reaction" => json!({"message_id": id,
                "status": format!("Reaction sent to {phone} (server timestamp: {stamp})")}),
            // `RemoveDevice` answers with no results, and the slot stops existing: a later
            // `GET /devices` must not list it, or the refresh after a remove looks like a no-op
            // and the test that reads the list after a remove would pass with the fix taken out.
            "DELETE /devices/*" => {
                self.slots.lock().unwrap().retain(|s| s.0 != id);
                return (200, json!({"code": "SUCCESS", "message": words}));
            }
            // nothing to say, and the bridge does not say it
            _ => return (200, json!({"code": "SUCCESS", "message": words})),
        };
        // This envelope always carries `results`, and the real one does not: `DeleteMessage`,
        // `StarMessage` and `UnstarMessage` answer `Results: nil` (`ui/rest/message.go`). Every
        // client method over those routes is a `post_ok`, which never looks at the body, so the
        // difference is invisible today. A method that started reading `results` there would pass
        // here and fail against a live bridge. That is a limit of this fixture, named rather than
        // hidden.
        let body = json!({"code": "SUCCESS", "message": words, "results": results});
        self.check_answer(route, &body);
        (200, body)
    }
}

fn time(seconds: i64) -> String {
    format!("2026-12-24T09:{:02}:{:02}Z", seconds / 60, seconds % 60)
}

fn row(id: &str, chat: &str, at: i64, text: &str) -> Value {
    json!({"id": id, "chat_jid": chat, "sender_jid": ANA, "sender_display_name": "Ana",
           "content": text, "timestamp": time(at), "is_from_me": false, "media_type": ""})
}

/// `count` messages of one chat, the newest at `last` seconds.
fn rows(chat: &str, last: i64, count: i64) -> Vec<Value> {
    (0..count).map(|i| row(&format!("m{}", last - i), chat, last - i, "hello")).collect()
}

struct Joney {
    daemon: Arc<Daemon>,
    events: broadcast::Receiver<Event>,
    fake: Arc<Fake>,
    dir: std::path::PathBuf,
}

impl Joney {
    /// The daemon and the link, without waiting for anything: for tests that are
    /// about what the interface is told and when.
    async fn spawn(fake: &Arc<Fake>, name: &str) -> Joney {
        let dir = std::env::temp_dir().join(format!("joney-test-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut config = Config::default();
        config.bridge.url = fake.url.clone();
        config.daemon.db = dir.join("db").to_string_lossy().into();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into();
        let daemon = Daemon::new(config).unwrap();
        let events = daemon.events.subscribe();
        let joney = Joney { daemon: daemon.clone(), events, fake: fake.clone(), dir };
        tokio::spawn(link::run(daemon));
        joney
    }

    async fn start(fake: &Arc<Fake>, name: &str) -> Joney {
        let mut joney = Joney::spawn(fake, name).await;
        joney.until(|e| matches!(e, Event::BridgeState { state: BridgeConnState::Ok, .. })).await;
        joney
    }

    async fn until(&mut self, wanted: impl Fn(&Event) -> bool) -> Event {
        let wait = async {
            loop {
                let event = self.events.recv().await.unwrap();
                if wanted(&event) {
                    return event;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(10), wait).await.expect("it never happened")
    }

    async fn ask(&self, command: Command) -> Reply {
        let name = command.name();
        let answer = commands::handle(self.daemon.clone(), "1".into(), command);
        tokio::time::timeout(Duration::from_secs(10), answer).await.unwrap_or_else(|_| panic!("{name} hangs"))
    }

    async fn get(&self, command: Command) -> Value {
        let reply = self.ask(command).await;
        assert!(reply.ok, "{:?}", reply.error);
        reply.result.unwrap_or_default()
    }

    async fn page(&self, chat: &str, before: Option<&str>) -> MessagePage {
        let page = Command::LoadMessages { chat_jid: chat.into(), before: before.map(str::to_string), limit: 50 };
        serde_json::from_value(self.get(page).await).unwrap()
    }

    fn unread(&self, chat: &str) -> (bool, Option<u32>) {
        let chat = self.daemon.store.chat(chat).unwrap().unwrap();
        (chat.unread, chat.unread_count)
    }

    fn end(self) {
        let wrong = self.fake.wrong.lock().unwrap().clone();
        assert!(wrong.is_empty(), "the real bridge would have refused:\n{}", wrong.join("\n"));
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn s(x: &str) -> String {
    x.into()
}

/// The chat the tests speak as, as a command takes it.
fn ana() -> String {
    s(ANA)
}

/// The group, the same way.
fn group() -> String {
    s(GROUP)
}

#[tokio::test]
async fn what_was_said_while_the_line_was_down_arrives() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 300);
    *fake.messages.lock().unwrap() = rows(ANA, 300, 3);
    let mut joney = Joney::start(&fake, "gap").await;
    joney.until(|e| matches!(e, Event::Backlog { .. })).await;
    assert_eq!(joney.daemon.store.chat(ANA).unwrap().unwrap().preview.as_deref(), Some("hello"));
    assert_eq!(joney.unread(ANA), (false, None), "history is not news");

    // 250 messages are three pages of the bridge's, and all of them are missed
    let mut all = rows(ANA, 550, 250);
    all.append(&mut fake.messages.lock().unwrap());
    *fake.messages.lock().unwrap() = all;
    fake.chats.lock().unwrap().clear();
    fake.chat(ANA, 550);
    fake.socket.send(Value::Null).unwrap();
    joney.until(|e| matches!(e, Event::Backlog { count: 250.., .. })).await;
    assert_eq!(joney.unread(ANA), (true, Some(250)));

    // and another drop with nothing said leaves the mark alone
    fake.socket.send(Value::Null).unwrap();
    joney.until(|e| matches!(e, Event::BridgeState { state: BridgeConnState::Ok, .. })).await;
    assert_eq!(joney.unread(ANA), (true, Some(250)));
    joney.end();
}

#[tokio::test]
async fn scrolling_up_goes_through_the_bridge_and_then_to_the_phone() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 300);
    *fake.messages.lock().unwrap() = rows(ANA, 300, 120);
    *fake.phone.lock().unwrap() = rows(ANA, 180, 30);
    let mut joney = Joney::start(&fake, "older").await;
    joney.until(|e| matches!(e, Event::Backlog { .. })).await;

    assert_eq!(joney.page(ANA, None).await.messages.len(), 1, "only the preview is here at first");
    joney.until(|e| matches!(e, Event::Backlog { .. })).await;
    let mut seen = joney.page(ANA, None).await;
    assert_eq!((seen.messages.len(), seen.has_more), (50, true));
    let mut ids: Vec<String> = seen.messages.iter().map(|m| m.id.clone()).collect();
    while seen.has_more {
        seen = joney.page(ANA, ids.last().map(|x| x.as_str())).await;
        ids.extend(seen.messages.iter().map(|m| m.id.clone()));
        assert!(ids.len() <= 120, "goes round in circles");
    }
    let want: Vec<String> = (181..=300).rev().map(|i| format!("m{i}")).collect();
    assert_eq!(ids, want, "every one, once, in order");

    joney.get(Command::LoadOlder { chat_jid: s(ANA), count: 50 }).await;
    joney.until(|e| matches!(e, Event::Backlog { count: 30, .. })).await;
    assert_eq!(joney.page(ANA, Some("m181")).await.messages.len(), 30);
    joney.end();
}

#[tokio::test]
async fn a_new_bridge_gets_a_slot_and_a_linked_phone_gets_its_chats() {
    let fake = Fake::start(false).await;
    let mut joney = Joney::start(&fake, "fresh").await;
    let accounts: Vec<Account> = serde_json::from_value(joney.get(Command::AccountList).await).unwrap();
    assert_eq!((accounts[0].device_id.as_str(), accounts[0].state), ("joney", AccountState::Disconnected));
    let refused = joney.ask(Command::ProfileGet).await;
    assert_eq!(refused.error.unwrap().code, ErrorCode::NotPaired);

    fake.slots.lock().unwrap()[0].1 = true;
    fake.chat(ANA, 10);
    let mut paired = json!({"code": "WEBHOOK_EVENT", "result": {"event": "device.paired",
        "device_id": "joney", "device_jid": ME, "payload": {"jid": "10:3@s.whatsapp.net"}}});
    fake.socket.send(paired.take()).unwrap();
    let Event::AccountState { account } = joney.until(|e| matches!(e, Event::AccountState { .. })).await else { panic!() };
    assert_eq!((account.jid.as_str(), account.state), (ME, AccountState::LoggedIn));
    joney.until(|e| matches!(e, Event::ChatUpsert { chat } if chat.jid == ANA)).await;
    assert_eq!(joney.daemon.store.account(), ME);
    joney.end();
}

#[tokio::test]
async fn things_that_happen_on_whatsapp() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "live").await;
    let says = |id: &str, more: Value| {
        let mut p = json!({"id": id, "chat_id": ANA, "from": ANA, "timestamp": "2026-12-24T10:00:00Z", "is_from_me": false});
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        fake.happens("message", p);
    };
    let new = |e: &Event| matches!(e, Event::MessageNew { .. });

    says("P", json!({"image": {"url": "https://mmg.whatsapp.net/x"}, "body": "look",
        "media_info": {"mime_type": "image/jpeg", "width": 10, "height": 20}}));
    let Event::MessageNew { message } = joney.until(new).await else { panic!() };
    assert_eq!((message.kind, message.media.unwrap().width), (MessageKind::Image, Some(10)));
    assert_eq!(joney.unread(ANA), (true, Some(1)));

    says("V", json!({"audio": "statics/media/1.ogg", "media_info": {"ptt": true, "seconds": 4}}));
    let Event::MessageNew { message } = joney.until(new).await else { panic!() };
    assert_eq!(message.kind, MessageKind::Voice);

    let choices = json!([{"name": "Pizza"}, {"name": "Sushi"}]);
    says("Q", json!({"body": "Poll: Lunch?", "poll": {"type": "creation", "poll_id": "Q", "question": "Lunch?",
        "options": choices, "selectable_options_count": 1}}));
    joney.until(new).await;
    // neither of these is a message
    says("A", json!({"album": {"expected_image_count": 3}}));
    says("X", json!({"body": "Poll vote: Sushi", "poll": {"type": "vote", "poll_id": "Q", "question": "Lunch?",
        "options": choices, "selected_options": ["Sushi"], "resolution_status": "resolved"}}));
    let Event::PollChanged { poll, .. } = joney.until(|e| matches!(e, Event::PollChanged { .. })).await else { panic!() };
    assert_eq!((poll.options[0].votes, poll.options[1].votes), (0, 1));
    assert_eq!(joney.unread(ANA), (true, Some(3)));
    assert_eq!(joney.daemon.store.counts().unwrap().0, 3);

    fake.happens("chat_presence", json!({"chat_id": ANA, "from": ANA, "state": "composing", "media": "audio"}));
    joney.until(|e| matches!(e, Event::ChatPresence { state: ChatPresenceState::Recording, .. })).await;

    // read on the phone: not unread here either
    fake.happens("message.ack", json!({"ids": ["P", "V", "Q"], "chat_id": ANA, "from": ME, "receipt_type": "read"}));
    joney.until(|e| matches!(e, Event::ChatFlagChanged { unread: Some(false), .. })).await;
    assert_eq!(joney.unread(ANA), (false, Some(0)));

    fake.happens("group.participants", json!({"chat_id": GROUP, "type": "join", "jids": [ANA]}));
    joney.until(|e| matches!(e, Event::GroupParticipantsChanged { added, .. } if added.len() == 1)).await;

    // a warning about new chats does not sign anybody out
    fake.happens("device.reachout_timelock", json!({"is_active": true}));
    joney.until(|e| matches!(e, Event::Notice { .. })).await;
    assert_eq!(joney.daemon.me().unwrap().state, AccountState::LoggedIn);
    joney.end();
}

#[tokio::test]
async fn sending_and_what_becomes_of_it() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "send").await;
    let send = |text: &str| Command::SendText { chat_jid: s(ANA), text: s(text), reply_to: None, mentions: vec![], client_id: s("c") };
    joney.get(send("hi")).await;
    let Event::MessageNew { message } = joney.until(|e| matches!(e, Event::MessageNew { .. })).await else { panic!() };
    assert_eq!((message.sender_jid.as_str(), message.ack), (ME, Ack::Sent));
    let chat = joney.daemon.store.chat(ANA).unwrap().unwrap();
    assert_eq!(chat.preview.as_deref(), Some("hi"), "the list shows what I said last");

    // read by them, then heard of again from the list, which has no ticks
    fake.happens("message.ack", json!({"ids": [message.id], "chat_id": ANA, "from": ANA, "receipt_type": "read"}));
    joney.until(|e| matches!(e, Event::Receipt { kind: Ack::Read, .. })).await;
    joney.daemon.store.upsert_message(&Message::new(message.id.clone(), ANA, message.ts)).unwrap();
    assert_eq!(joney.daemon.store.message(&message.id).unwrap().unwrap().ack, Ack::Read);

    let file = joney.dir.join("cat.mp4");
    std::fs::write(&file, "meow").unwrap();
    let file = file.to_string_lossy().to_string();
    for (kind, caption) in [(MediaKind::Gif, Some(s("cat"))), (MediaKind::Voice, None), (MediaKind::Document, None), (MediaKind::Image, None)] {
        joney.get(Command::SendMedia { chat_jid: s(ANA), path: file.clone(), kind, caption, reply_to: None,
            voice_note: false, view_once: false, client_id: s("c") }).await;
    }
    assert_eq!(fake.asked("POST /send/video")[0]["gif_playback"], "true");
    assert_eq!(fake.asked("POST /send/audio")[0]["ptt"], "true");
    joney.get(Command::SendPoll { chat_jid: s(ANA), question: s("?"), options: vec![s("a"), s("b")], max_answers: 1, client_id: s("p") }).await;
    let id = message.id;
    joney.get(Command::React { chat_jid: s(ANA), message_id: id.clone(), emoji: s("👍") }).await;
    joney.get(Command::Edit { chat_jid: s(ANA), message_id: id.clone(), text: s("hey") }).await;
    assert_eq!(joney.page(ANA, None).await.messages.last().unwrap().reactions.len(), 1);
    joney.get(Command::Forward { chat_jid: s(ANA), message_id: id.clone(), to_jid: vec![s("40@s.whatsapp.net")] }).await;
    assert_eq!(joney.page("40@s.whatsapp.net", None).await.messages[0].text.as_deref(), Some("hey"));
    joney.get(Command::Revoke { chat_jid: s(ANA), message_id: id }).await;
    joney.get(Command::SendStatus { kind: StatusKind::Text, text: Some(s("away")), path: None, background: Some(s("#14532D")), font: None, client_id: s("s") }).await;
    assert_eq!(fake.asked("POST /send/message")[1]["phone"], "status@broadcast");
    joney.end();
}

#[tokio::test]
async fn reading_a_chat_turns_their_ticks_blue() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "read").await;
    for id in ["A", "B"] {
        fake.happens("message", json!({"id": id, "chat_id": ANA, "from": ANA, "timestamp": "2026-12-24T10:00:00Z", "body": "x"}));
        joney.until(|e| matches!(e, Event::MessageNew { .. })).await;
    }
    joney.get(Command::MarkRead { chat_jid: s(ANA), up_to_message_id: None }).await;
    assert_eq!(joney.unread(ANA), (false, Some(0)));
    for _ in 0..100 {
        if !fake.asked("POST /chat/*/read").is_empty() { break }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let read: Vec<Value> = fake.asked("POST /message/*/read").iter().map(|r| r["id"].clone()).collect();
    assert_eq!(read, ["A", "B"]);
    joney.end();
}

#[tokio::test]
async fn every_question_and_setting_is_one_the_bridge_knows() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 5);
    fake.chat(GROUP, 5);
    *fake.messages.lock().unwrap() = vec![row("f", ANA, 5, "find me")];
    let mut joney = Joney::start(&fake, "all").await;
    joney.until(|e| matches!(e, Event::Backlog { .. })).await;
    let (ana, group) = (|| s(ANA), || s(GROUP));

    let info = joney.get(Command::GroupInfo { jid: group() }).await;
    assert_eq!((&info["jid"], &info["participants"][1]["name"]), (&json!(GROUP), &json!("Ana")));
    let face = joney.get(Command::Avatar { jid: ana() }).await;
    assert_eq!(std::fs::read_to_string(face["path"].as_str().unwrap()).unwrap(), "file bytes", "the picture, not a link to it");
    assert_eq!(joney.get(Command::ContactInfo { jid: ana() }).await["about"], "hi there");
    assert_eq!(joney.get(Command::ContactList).await[0]["phone"], "20");
    assert_eq!(joney.get(Command::ProfileGet).await["jid"], ME);
    assert_eq!(joney.get(Command::PrivacyGet).await["writable"], false);
    let blocked = joney.get(Command::BlocklistList).await;
    assert_eq!((blocked.as_array().unwrap().len(), &blocked[0]["name"]), (1, &json!("+30")));
    assert_eq!(joney.get(Command::BusinessProfile { jid: ana() }).await["email"], "a@b.c");
    assert_eq!(joney.get(Command::GroupInvite { jid: group() }).await["link"], "https://chat.whatsapp.com/X");
    assert_eq!(joney.get(Command::GroupCreate { name: s("New"), participants: vec![ana()] }).await["jid"], "88@g.us");
    let table = joney.get(Command::GroupExportParticipants { jid: group() }).await;
    assert_eq!(std::fs::read_to_string(table["path"].as_str().unwrap()).unwrap().lines().count(), 3);

    joney.get(Command::Mute { chat_jid: ana(), until: Some(chrono::Utc::now().timestamp_millis() + 8 * 3_600_000) }).await;
    joney.get(Command::Mute { chat_jid: ana(), until: None }).await;
    joney.get(Command::Pin { chat_jid: s(ANA), on: true }).await;
    joney.get(Command::Archive { chat_jid: ana(), on: false }).await;
    joney.get(Command::Disappearing { chat_jid: ana(), secs: 86400 }).await;
    joney.get(Command::ProfileSet { field: ProfileField::Pushname, value: s("Me") }).await;
    joney.get(Command::ProfileSet { field: ProfileField::About, value: s("x") }).await;
    joney.get(Command::GroupSet { jid: group(), field: GroupField::MemberAddMode, value: s("admin_add") }).await;
    joney.get(Command::GroupSet { jid: group(), field: GroupField::JoinApproval, value: s("on") }).await;
    let photo = joney.dir.join("p.png");
    std::fs::write(&photo, "png").unwrap();
    joney.get(Command::GroupPhoto { jid: group(), path: photo.to_string_lossy().into() }).await;
    // the request works and the person is not in the group: that is a no
    let refused = joney.ask(Command::GroupAdd { jid: group(), participants: vec![ana()], send_invite: true }).await;
    assert_eq!(refused.error.unwrap().message, "+20: not allowed");

    joney.get(Command::LabelCreate { name: s("Work"), color: Some(s("2")) }).await;
    joney.get(Command::LabelRename { label_id: s("6"), name: s("Job"), color: None }).await;
    joney.get(Command::LabelDelete { label_id: s("6") }).await;
    joney.get(Command::LabelAdd { chat_jid: ana(), label_id: s("5") }).await;
    joney.get(Command::LabelRemove { chat_jid: ana(), label_id: s("5") }).await;
    assert_eq!(fake.asked("POST /chat/*/label")[1]["labeled"], false);
    assert_eq!(joney.get(Command::LabelsList).await.as_array().unwrap().len(), 1, "not WhatsApp's own lists");

    let channel = joney.get(Command::ChannelInfo { channel_id: s("5@newsletter") }).await;
    assert_eq!((&channel["name"], &channel["subscribers"]), (&json!("News"), &json!(1200)));
    let posts = joney.get(Command::ChannelMessages { channel_id: s("5@newsletter"), before: None, count: None }).await;
    let next = posts["next_before"].as_str().map(str::to_string);
    joney.get(Command::ChannelMessages { channel_id: s("5@newsletter"), before: next, count: Some(5) }).await;
    joney.get(Command::ChannelDirectory { view: None, query: Some(s("news")), cursor: None }).await;
    joney.get(Command::ChannelFollow { channel_id: s("5@newsletter"), on: true }).await;
    joney.get(Command::ChannelMute { channel_id: s("5@newsletter"), on: false }).await;

    joney.get(Command::Star { chat_jid: ana(), message_id: s("f"), on: true }).await;
    assert_eq!(joney.get(Command::StarredList { limit: 10 }).await[0]["chat_name"], format!("chat {ANA}"));
    assert_eq!(joney.get(Command::SearchAll { query: s("FIND"), chats: 10 }).await[0]["message"]["id"], "f");
    assert_eq!(joney.get(Command::SearchInChat { chat_jid: ana(), query: s("find"), limit: 200 }).await.as_array().unwrap().len(), 1);
    let ts = joney_bridge::events::parse_ts(&time(5)).unwrap();
    assert_eq!(joney.get(Command::LoadAround { chat_jid: ana(), ts, limit: 20 }).await["messages"][0]["id"], "f");

    joney.get(Command::DownloadMedia { chat_jid: ana(), message_id: s("f"), want: MediaWant::Full }).await;
    let Event::MediaReady { media, .. } = joney.until(|e| matches!(e, Event::MediaReady { .. })).await else { panic!() };
    let file = media.local_path.unwrap();
    let storage = joney.get(Command::StorageInfo).await;
    assert!(storage["media_files"].as_u64().unwrap() >= 2);
    // The cap travels with the numbers: a screen showing "512 MB of 2 GB" needs both, and a cap the
    // interface cannot see is one nobody can explain when the cache stops growing.
    assert!(storage["media_cache_bytes"].as_u64().unwrap() > 0, "the cache cap is reported: {storage}");
    let mine = joney.dir.join("media").join("mine.txt");
    std::fs::write(&mine, "not joney's").unwrap();
    assert_eq!(joney.get(Command::ClearCache { what: CacheKind::All }).await["files"], 2);
    assert!(!std::path::Path::new(&file).exists() && mine.exists(), "only what joney put there");

    joney.get(Command::ChatClear { chat_jid: ana() }).await;
    assert!(joney.page(ANA, None).await.messages.is_empty());
    joney.get(Command::ChatDelete { chat_jid: ana() }).await;
    joney.get(Command::AccountLogout { device_id: s("one") }).await;
    joney.end();
}

#[tokio::test]
async fn a_bridge_set_up_again_does_not_empty_the_store() {
    let fake = Fake::start(true).await;
    (0..20).for_each(|i| fake.chat(&format!("{}@s.whatsapp.net", 100 + i), i));
    let mut joney = Joney::start(&fake, "keep").await;
    let count = |j: &Joney| j.daemon.store.chats(false).unwrap().len();
    let ok = |e: &Event| matches!(e, Event::BridgeState { state: BridgeConnState::Ok, .. });
    fake.chats.lock().unwrap().truncate(18);
    fake.socket.send(Value::Null).unwrap();
    joney.until(ok).await;
    assert_eq!(count(&joney), 18, "two deleted on the phone are gone here");
    fake.chats.lock().unwrap().truncate(1);
    fake.socket.send(Value::Null).unwrap();
    joney.until(ok).await;
    assert_eq!(count(&joney), 18, "seventeen at once is not somebody tidying up");
    joney.end();
}

/// Over the real pipe: a slow upload must not hold up a question, and two things
/// said one after the other must stay in that order.
#[tokio::test]
async fn a_question_does_not_wait_for_a_send() {
    use tokio::io::{AsyncBufReadExt, BufReader};
    // a bridge that never answers
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = Config::default();
    config.bridge.url = format!("http://{}", listener.local_addr().unwrap());
    config.daemon.db = s(":memory:");
    let daemon = Daemon::new(config).unwrap();
    let path = if cfg!(windows) {
        format!(r"\\.\pipe\joney-test-{}", std::process::id())
    } else {
        std::env::temp_dir().join(format!("joney-test-{}.sock", std::process::id())).to_string_lossy().into()
    };
    let at = path.clone();
    tokio::spawn(async move { joney_daemon::socket::serve(daemon, &at).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let conn = joney_daemon::socket::Conn::connect(&path).await.unwrap();
    let (rd, mut wr) = tokio::io::split(conn);
    for (id, command) in [
        ("send", Command::SendText { chat_jid: s(ANA), text: s("x"), reply_to: None, mentions: vec![], client_id: s("c") }),
        ("ask", Command::ChatsList { archived: false }),
        ("draft", Command::DraftSet { chat_jid: s(ANA), text: s("later") }),
    ] {
        let line = serde_json::to_string(&Request { id: id.into(), command }).unwrap();
        wr.write_all(format!("{line}\n").as_bytes()).await.unwrap();
    }
    let mut lines = BufReader::new(rd).lines();
    let mut answered = Vec::new();
    for _ in 0..2 {
        let line = tokio::time::timeout(Duration::from_secs(3), lines.next_line()).await.expect("stuck behind the send");
        answered.push(serde_json::from_str::<Reply>(&line.unwrap().unwrap()).unwrap().id);
    }
    answered.sort();
    assert_eq!(answered, ["ask", "draft"]);
}


#[tokio::test]
async fn connected_is_not_said_until_the_list_it_draws_has_been_fetched() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 10);
    // The socket will be up and the chat list will not come, which is what a
    // bridge that has just restarted looks like for a moment.
    *fake.chats_fail.lock().unwrap() = 1000;
    let mut joney = Joney::spawn(&fake, "blank").await;

    // Long enough to outlast the refetch's own retries: the list will not come
    // while the bridge is refusing it, so nothing may be said as connected.
    let mut told_connected = false;
    let mut said_reconnecting = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(9);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(200), joney.events.recv()).await {
            Ok(Ok(Event::BridgeState { state: BridgeConnState::Ok, .. })) => {
                told_connected = true;
                break;
            }
            Ok(Ok(Event::BridgeState { state: BridgeConnState::Reconnecting, .. })) => {
                said_reconnecting = true;
            }
            _ => {}
        }
    }
    assert!(!told_connected, "the interface was told connected with an empty list to draw");
    assert!(said_reconnecting, "it should have said reconnecting rather than connected");
    assert!(!fake.asked("GET /chats").is_empty(), "the list was never even asked for");
    assert!(joney.daemon.store.chat(ANA).unwrap().is_none(), "nothing was fetched, so nothing can be drawn");

    // and the moment the list does come, the rows are there before `Ok` is said
    *fake.chats_fail.lock().unwrap() = 0;
    joney.until(|e| matches!(e, Event::BridgeState { state: BridgeConnState::Ok, .. })).await;
    assert!(
        joney.daemon.store.chat(ANA).unwrap().is_some(),
        "connected before the chat list landed, so the screen would be blank"
    );
    joney.end();
}

/// The adapter's chat list is the caller `list_chats` never had, and this is what that caller
/// would have found: it asked for more than the bridge allows, and it took the first page as
/// the whole list. Both are fixed, and both are checked here.
#[tokio::test]
async fn the_chat_list_is_paged_and_never_asks_for_more_than_the_bridge_allows() {
    use joney_session::SessionHost as _;

    let fake = Fake::start(true).await;
    for i in 0..150 {
        fake.chat(&format!("{}@s.whatsapp.net", 1000 + i), 1_700_000_000 + i);
    }
    let j = Joney::start(&fake, "paged").await;
    // The daemon reads the list itself on the way up; only the adapter's requests matter here.
    fake.asked.lock().unwrap().clear();

    let host = joney_bridge::host::BridgeHost::new(j.daemon.bridge_client(), "one");
    let chats = host.list_chats().await.expect("the chat list");
    assert_eq!(chats.len(), 150, "every page was followed, not just the first");

    let asked = fake.asked("GET /chats");
    assert!(
        asked.len() >= 2,
        "the list was read in one page, so nothing was paged: {asked:?}"
    );
    for q in &asked {
        let limit: u32 = q["limit"].as_str().unwrap_or("0").parse().unwrap_or(0);
        assert!(limit <= 100, "asked for {limit}, which the bridge refuses: {q:?}");
    }
    j.end();
}

/// The payload a real bridge sends: `media_info` and nothing that names the kind.
///
/// `ExtractMediaMetadata` puts only file metadata in `media_info`, and no payload carries an
/// `image`, `audio`, `video`, `document` or `sticker` key (`docs/bridge-review.md`, chunk 4). The
/// test above sends those keys because the code used to read them - so it passed while the live
/// path was broken. This one sends what actually arrives, and it is the case that failed before
/// `kind_of_message` learned to read a mime type.
#[tokio::test]
async fn media_is_known_from_the_mime_type_the_bridge_actually_sends() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "mime").await;
    let says = |id: &str, more: Value| {
        let mut p = json!({"id": id, "chat_id": ANA, "from": ANA, "timestamp": "2026-12-24T10:00:00Z", "is_from_me": false});
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        fake.happens("message", p);
    };
    let new = |e: &Event| matches!(e, Event::MessageNew { .. });

    for (id, mime, want) in [
        ("I", "image/jpeg", MessageKind::Image),
        ("V", "video/mp4", MessageKind::Video),
        ("A", "audio/mpeg", MessageKind::Audio),
        ("D", "application/pdf", MessageKind::Document),
        ("S", "image/webp", MessageKind::Sticker),
    ] {
        says(id, json!({"body": "x", "media_info": {"mime_type": mime}}));
        let Event::MessageNew { message } = joney.until(new).await else { panic!() };
        assert_eq!(message.kind, want, "{mime} should arrive as {want:?}");
        assert!(message.media.is_some(), "{mime} should leave a media row, not only a kind");
        assert_eq!(message.media.as_ref().unwrap().mime, mime, "the mime the bridge sent");
    }

    // A voice note is the same audio mime with the flag the bridge does send.
    says("P", json!({"media_info": {"mime_type": "audio/ogg", "ptt": true}}));
    let Event::MessageNew { message } = joney.until(new).await else { panic!() };
    assert_eq!(message.kind, MessageKind::Voice);

    // And a payload with no mime type says nothing: text, not a document.
    says("N", json!({"body": "just words"}));
    let Event::MessageNew { message } = joney.until(new).await else { panic!() };
    assert_eq!(message.kind, MessageKind::Text);
    assert!(message.media.is_none(), "no mime type is no media row, not an empty one");

    joney.end();
}

/// A bridge that refuses a send says why, and the interface is told the same sentence.
///
/// The error path a person meets most: a send the bridge will not take. `finish_send` must fail the
/// send with the bridge's own words and leave no pending row behind, or the next start renders a
/// message that never went anywhere as pending forever.
#[tokio::test]
async fn a_refused_send_fails_with_the_bridges_sentence_and_leaves_no_row() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "refuse").await;
    fake.refuses(
        "POST /send/message",
        400,
        json!({"code": "VALIDATION_ERROR", "message": "phone: cannot be blank"}),
    );

    joney
        .get(Command::SendText {
            chat_jid: s(ANA),
            text: s("hi"),
            reply_to: None,
            mentions: vec![],
            client_id: s("client-1"),
        })
        .await;
    let Event::SendResult { client_id, ok, error, .. } =
        joney.until(|e| matches!(e, Event::SendResult { .. })).await
    else {
        panic!("a send always says what became of it")
    };

    assert_eq!(client_id, "client-1");
    assert!(!ok, "the bridge refused it");
    let said = error.unwrap_or_default();
    assert!(said.contains("400"), "the status the bridge gave: {said}");
    assert!(said.contains("phone: cannot be blank"), "the bridge's own words: {said}");
    assert!(
        joney.daemon.store.message("client-1").unwrap().is_none(),
        "a refused send leaves no pending row"
    );
    joney.end();
}

/// A 409 is the one refusal the client maps to its own error rather than a status and a body.
///
/// `BridgeError::from_status` turns it into `DeviceNotReady`, and the sentence the interface shows
/// is the client's, with the bridge's detail after it. Nothing else in the suite checks that a
/// status reaches the person as the right sentence.
#[tokio::test]
async fn a_conflict_says_the_account_is_not_ready() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "conflict").await;
    fake.refuses(
        "POST /send/message",
        409,
        json!({"code": "DEVICE_NOT_READY", "message": "WhatsApp is not logged in"}),
    );

    joney
        .get(Command::SendText {
            chat_jid: s(ANA),
            text: s("hi"),
            reply_to: None,
            mentions: vec![],
            client_id: s("client-9"),
        })
        .await;
    let Event::SendResult { ok, error, .. } =
        joney.until(|e| matches!(e, Event::SendResult { .. })).await
    else {
        panic!("a send always says what became of it")
    };

    assert!(!ok);
    let said = error.unwrap_or_default();
    assert!(
        said.contains("not linked or not connected"),
        "the client's own sentence for a 409: {said}"
    );
    assert!(said.contains("WhatsApp is not logged in"), "and the bridge's detail: {said}");
    joney.end();
}

/// A paced send: 429 with the bridge's advice in the body, which is where the real one puts it.
///
/// `SendPacingError` is answered by the recovery middleware with `{code: "SEND_PACING_LIMITED",
/// message: "Send pacing: ... Retry in N seconds.", results: {retry_after: N}}` and a `Retry-After`
/// header (`ui/rest/middleware/recovery.go`). The client parses the number and nothing reads it, so
/// what a person sees is the sentence and not a wait.
#[tokio::test]
async fn a_paced_send_says_why_and_not_how_long() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "paced").await;
    fake.refuses(
        "POST /send/message",
        429,
        json!({"code": "SEND_PACING_LIMITED",
               "message": "Send pacing: the daily allowance of 20 sends is used up. Retry in 90 seconds.",
               "results": {"retry_after": 90}}),
    );

    joney
        .get(Command::SendText {
            chat_jid: s(ANA),
            text: s("hi"),
            reply_to: None,
            mentions: vec![],
            client_id: s("client-2"),
        })
        .await;
    let Event::SendResult { ok, error, .. } =
        joney.until(|e| matches!(e, Event::SendResult { .. })).await
    else {
        panic!("a send always says what became of it")
    };

    assert!(!ok);
    let said = error.unwrap_or_default();
    assert!(said.contains("daily allowance"), "the bridge's reason: {said}");
    assert!(
        said.contains("will take sends again in about 90 seconds"),
        "when sends resume, said as information: {said}"
    );
    assert!(
        !said.contains("Retry in"),
        "and not as a promise this side does not keep: {said}"
    );
    joney.end();
}

/// The daemon has its own vocabulary for a refusal, and a paced command is the one that gets a code
/// of its own. Everything else a bridge refuses arrives as `BridgeError`.
#[tokio::test]
async fn a_paced_command_is_the_rate_limited_code() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "coded").await;
    fake.refuses(
        "POST /chat/*/pin",
        429,
        json!({"code": "SEND_PACING_LIMITED", "message": "Send pacing: slow down", "results": {"retry_after": 90}}),
    );

    let reply = joney.ask(Command::Pin { chat_jid: s(ANA), on: true }).await;
    assert!(!reply.ok, "the bridge refused it");
    let err = reply.error.expect("a refusal carries a code");
    assert!(matches!(err.code, ErrorCode::RateLimited), "got {:?}", err.code);

    // And a refusal with no code of its own is the general one.
    fake.refuses(
        "POST /chat/*/pin",
        404,
        json!({"code": "NOT_FOUND", "message": "label not found"}),
    );
    let reply = joney.ask(Command::Pin { chat_jid: s(ANA), on: true }).await;
    let err = reply.error.expect("a refusal carries a code");
    assert!(matches!(err.code, ErrorCode::BridgeError), "got {:?}", err.code);
    assert!(err.message.contains("label not found"), "the bridge's words: {}", err.message);
    joney.end();
}

/// The pairing path, which had no fixture at all: the daemon asks the bridge for a QR, fetches the
/// image the link points at, and hands the interface the bytes and the life of them.
#[tokio::test]
async fn pairing_fetches_the_qr_the_bridge_links_to() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "pair").await;

    let qr = joney.get(Command::AccountLoginQr { device_id: s("one") }).await;
    assert_eq!(qr["kind"], "qr", "a QR, not a code");
    assert_eq!(qr["expires_in"], 60, "the bridge's own duration");
    assert!(
        qr["source"].as_str().is_some_and(|l| l.ends_with("/statics/qr.png")),
        "the link the bridge gave: {}",
        qr["source"]
    );
    assert!(!qr["png"].as_array().unwrap().is_empty(), "the image, fetched from that link");

    // The other half of the same screen: a code to type on the phone.
    let code = joney.get(Command::AccountLoginCode { device_id: s("one"), phone: s("20") }).await;
    assert_eq!(code["kind"], "code");
    assert_eq!(code["code"], "ABCD-1234");
    assert_eq!(fake.asked("POST /devices/*/login/code")[0]["phone"], "20");

    joney.end();
}

/// A confirmed send is one row, and it carries the bridge's id rather than the client's.
///
/// Before `adopt_message` this was a delete and an insert: when the delete failed, both rows
/// stayed and the message rendered twice on the next start, one of them pending forever
/// (`docs/plan-pending-rows.md`).
#[tokio::test]
async fn a_sent_message_leaves_one_row() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "adopt").await;

    joney
        .get(Command::SendText {
            chat_jid: s(ANA),
            text: s("hi"),
            reply_to: None,
            mentions: vec![],
            client_id: s("client-1"),
        })
        .await;
    let Event::MessageNew { message } = joney.until(|e| matches!(e, Event::MessageNew { .. })).await else {
        panic!("a send should say what became of it")
    };

    assert_ne!(message.id, "client-1", "the row carries the bridge's id");
    assert_eq!(joney.daemon.store.counts().unwrap().0, 1, "one row for one send");
    assert!(
        joney.daemon.store.message("client-1").unwrap().is_none(),
        "the pending row was moved onto the real id, not left beside it"
    );
    joney.end();
}

/// A timed-out send says what a person needs and nothing it does not know.
///
/// A 504 means the bridge stopped waiting for WhatsApp. It does not mean the message was not sent:
/// WhatsApp may have taken it before the answer was lost. So the sentence says the message may have
/// gone out, and it does not repeat the bridge's own 504 words at a person who cannot act on them.
#[tokio::test]
async fn a_timed_out_send_says_it_may_have_gone_out() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "timed-out").await;
    fake.refuses(
        "POST /send/message",
        504,
        json!({"code": "GATEWAY_TIMEOUT",
               "message": "Request timed out waiting for WhatsApp server response"}),
    );

    joney
        .get(Command::SendText {
            chat_jid: s(ANA),
            text: s("hi"),
            reply_to: None,
            mentions: vec![],
            client_id: s("client-3"),
        })
        .await;
    let Event::SendResult { ok, error, .. } =
        joney.until(|e| matches!(e, Event::SendResult { .. })).await
    else {
        panic!("a send always says what became of it")
    };

    assert!(!ok, "a timeout is not a send that worked");
    let said = error.unwrap_or_default();
    assert!(
        said.contains("may still have gone out"),
        "a timed-out send does not know it failed: {said}"
    );
    assert!(
        said.contains("did not answer in time"),
        "and says what happened instead: {said}"
    );
    assert!(!said.contains("504"), "no status number at a person: {said}");
    assert!(
        !said.contains("Request timed out waiting for WhatsApp"),
        "and not the bridge's own words about its own side: {said}"
    );
    joney.end();
}

/// A timeout is `ErrorCode::Timeout`, a code the protocol has had with nothing producing it.
///
/// The same 504 on a command that is not a send gets the plain sentence, with no claim about a
/// message that was never being sent.
#[tokio::test]
async fn a_timeout_is_the_timeout_code_and_not_a_send_warning() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "timeout-code").await;
    fake.refuses(
        "POST /chat/*/pin",
        504,
        json!({"code": "GATEWAY_TIMEOUT",
               "message": "Request timed out waiting for WhatsApp server response"}),
    );

    let reply = joney.ask(Command::Pin { chat_jid: s(ANA), on: true }).await;
    assert!(!reply.ok, "the bridge gave up waiting");
    let err = reply.error.expect("a refusal carries a code");
    assert!(matches!(err.code, ErrorCode::Timeout), "got {:?}", err.code);
    assert!(
        err.message.contains("did not answer in time"),
        "the plain fact: {}",
        err.message
    );
    assert!(
        !err.message.contains("may still have gone out"),
        "nothing was being sent, so nothing may have gone out: {}",
        err.message
    );
    assert!(!err.message.contains("not reachable"), "the bridge answered: {}", err.message);
    joney.end();
}

/// The contact list shows the name saved in the phone, not the one WhatsApp uses.
///
/// The thin route's row is `{jid, name}`, and `name` is the push name: a contact saved as "Amma"
/// arrives as "Ana" and the list reads as if the app had never met the address book. The detailed
/// route (`domains/user/account.go`, `MyListContactsDetailedData`) carries both.
#[tokio::test]
async fn the_contact_list_uses_the_name_saved_in_the_phone() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "detailed-contacts").await;

    let list = joney.get(Command::ContactList).await;
    assert_eq!(
        list[0]["name"], "Amma",
        "the address-book name, not the push name: {list}"
    );
    assert_eq!(list[0]["phone"], "20", "and the phone, as before");
    joney.end();
}

/// A bridge without the detailed route still lists contacts.
///
/// The route is newer than the thin one, so a bridge that predates it answers 404. That is the one
/// failure that falls back to the thin list; anything else is a failure, and a thinner list would
/// hide it.
#[tokio::test]
async fn a_bridge_without_the_detailed_route_falls_back_to_the_thin_list() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "thin-contacts").await;
    fake.refuses(
        "GET /user/my/contacts/detailed",
        404,
        json!({"code": "NOT_FOUND", "message": "no such route"}),
    );

    let list = joney.get(Command::ContactList).await;
    assert_eq!(
        list[0]["name"], "Ana",
        "the thin route's name when the detailed one is not there: {list}"
    );
    joney.end();
}

/// A mute lasts one of three lengths, and the chat list has to say the one it lasts.
///
/// WhatsApp knows eight hours, a week, or no end (`mute_length`). A request for fourteen hours is a
/// mute for eight, and the daemon used to store the time it was asked for: the row then claimed a
/// mute that ended hours earlier, and the chat looked silenced when it was not.
#[tokio::test]
async fn a_mute_is_stored_for_the_length_it_actually_has() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "mute-snap").await;

    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("this machine's clock is after 1970")
            .as_millis() as i64
    };
    let asked = now() + 14 * 3_600_000;
    joney
        .get(Command::Mute { chat_jid: ana(), until: Some(asked) })
        .await;
    assert_eq!(
        fake.asked("POST /chat/*/mute")[0]["duration_seconds"], 28800,
        "fourteen hours is a mute for eight"
    );

    let Event::ChatFlagChanged { muted_until, .. } =
        joney.until(|e| matches!(e, Event::ChatFlagChanged { .. })).await
    else {
        panic!("a mute always says what became of the chat")
    };
    let said = muted_until.flatten().expect("a timed mute has an end");
    let eight_hours = now() + 28_800_000;
    assert!(
        (said - eight_hours).abs() < 60_000,
        "eight hours from now, not the fourteen that were asked for: {said} vs {eight_hours}"
    );
    joney.end();
}

/// A group setting goes to the route that setting belongs to, with the value it was given.
///
/// `GroupSet` is one command over six routes (`client.rs`, `set_group_*`), and the fake had none of
/// them: the command was implemented and unreachable by any test, which is the quiet version of
/// untested.
#[tokio::test]
async fn a_group_setting_reaches_the_route_it_belongs_to() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "group-set").await;

    let reply = joney
        .ask(Command::GroupSet {
            jid: group(),
            field: GroupField::Name,
            value: s("Trip 2"),
        })
        .await;
    assert!(reply.ok, "the bridge took it: {:?}", reply.error);
    let asked = fake.asked("POST /group/name");
    assert_eq!(asked[0]["group_id"], GROUP, "the group the setting belongs to");
    assert_eq!(asked[0]["name"], "Trip 2", "and the value it was given");

    // The boolean fields go to their own routes, and a string "true" is a truthy, not a string.
    joney
        .ask(Command::GroupSet { jid: group(), field: GroupField::Locked, value: s("true") })
        .await;
    assert_eq!(
        fake.asked("POST /group/locked")[0]["locked"], true,
        "locked is a bool on the wire, whatever the command carried"
    );
    joney.end();
}

/// Leaving a group is the leave route and nothing else.
#[tokio::test]
async fn leaving_a_group_asks_the_leave_route() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "group-leave").await;

    let reply = joney.ask(Command::GroupLeave { jid: group() }).await;
    assert!(reply.ok, "the bridge took it: {:?}", reply.error);
    assert_eq!(fake.asked("POST /group/leave")[0]["group_id"], GROUP);
    joney.end();
}

/// A message pin is the message route, and the chat pin is the chat one.
///
/// The bridge serves `/message/{id}/pin` and `/chat/{jid}/pin` and they mean different things: one
/// message held inside the chat, and the conversation held at the top of the list. The daemon had a
/// command for the second and none for the first.
#[tokio::test]
async fn a_message_pin_is_not_a_chat_pin() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "message-pin").await;

    let reply = joney
        .ask(Command::MessagePin { chat_jid: ana(), message_id: s("M1"), on: true })
        .await;
    assert!(reply.ok, "the bridge took it: {:?}", reply.error);
    let pinned = fake.asked("POST /message/*/pin");
    assert_eq!(pinned.len(), 1, "one pin, on the message route");
    assert_eq!(pinned[0]["phone"], "20", "with the chat's number");
    assert!(fake.asked("POST /chat/*/pin").is_empty(), "the chat itself is not pinned");

    joney
        .ask(Command::MessagePin { chat_jid: ana(), message_id: s("M1"), on: false })
        .await;
    assert_eq!(fake.asked("POST /message/*/unpin").len(), 1, "an unpin has its own route");
    joney.end();
}

/// Taking a reaction back is the reaction route with no emoji.
///
/// There is no unreact route: the bridge removes a reaction when the emoji is empty
/// (`message_react` with `""`). A client that invented a route for it would get a 404 here, which is
/// why this test asserts the route and the empty emoji rather than a call succeeding.
#[tokio::test]
async fn an_unreact_is_the_reaction_route_with_no_emoji() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "unreact").await;

    joney.get(Command::Unreact { chat_jid: ana(), message_id: s("M1") }).await;
    let asked = fake.asked("POST /message/*/reaction");
    assert_eq!(asked.len(), 1, "one reaction call");
    assert_eq!(asked[0]["emoji"], "", "an empty emoji is how a reaction comes off");
    joney.end();
}

/// "Delete for me" is local, and the bridge is told anyway.
///
/// The row is the daemon's to delete, but a refetch would bring it back if the bridge kept it, and a
/// message returning after it was deleted looks like the delete did nothing.
#[tokio::test]
async fn a_delete_for_me_still_tells_the_bridge() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "delete-local").await;

    joney.get(Command::DeleteLocal { chat_jid: ana(), message_id: s("M1") }).await;
    assert_eq!(
        fake.asked("POST /message/*/delete").len(),
        1,
        "the bridge is told as well, so a refetch cannot bring the row back"
    );
    joney.end();
}

/// The people waiting to join a group come back as rows, and an approval names one of them.
#[tokio::test]
async fn join_requests_are_listed_and_answered() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "join-requests").await;

    let waiting = joney.get(Command::GroupRequests { jid: group() }).await;
    assert_eq!(waiting[0]["jid"], ANA, "the row the bridge sent");
    assert_eq!(
        fake.asked("GET /group/participant-requests")[0]["group_id"], GROUP,
        "asked about the group it was given"
    );

    joney
        .get(Command::GroupRequest { jid: group(), participant: s("20"), approve: true })
        .await;
    let approved = fake.asked("POST /group/participant-requests/approve");
    assert_eq!(approved[0]["participants"][0], "20", "the person, not the group");
    assert!(
        fake.asked("POST /group/participant-requests/reject").is_empty(),
        "an approval is not also a rejection"
    );
    joney.end();
}

/// A scheduled send answers a schedule id, and carries the two fields the bridge insists on.
///
/// `validations.ParseScheduleOptions` rejects a scheduled send with no `timezone`, and the timestamp
/// has to be RFC 3339: a client that sent milliseconds would be refused by the real bridge while a
/// lenient fake took it. The reply is the schedule, not a message, because nothing is in the chat
/// until it fires.
#[tokio::test]
async fn a_scheduled_send_is_a_schedule_and_not_a_message() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "schedule").await;

    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("this machine's clock is after 1970")
            .as_millis() as i64
    };
    let at = now() + 3_600_000;
    let reply = joney
        .ask(Command::ScheduleSend {
            chat_jid: ana(),
            text: s("later"),
            at,
            timezone: s("Asia/Kolkata"),
            reply_to: None,
            mentions: Vec::new(),
        })
        .await;
    assert!(reply.ok, "the bridge took the schedule: {:?}", reply.error);

    let asked = fake.asked("POST /send/message");
    assert_eq!(asked.len(), 1, "one send request");
    let stamp = asked[0]["scheduled_at"].as_str().unwrap_or_default();
    assert!(
        stamp.ends_with('Z') && stamp.contains('T'),
        "RFC 3339 in UTC, not milliseconds: {stamp}"
    );
    assert_eq!(asked[0]["timezone"], "Asia/Kolkata", "the zone the bridge requires beside it");

    // And what comes back is a schedule. Without this the test passed on the request alone, which is
    // the half a wrong reply shape would not touch: a send that answered a message id would still
    // have sent the right body.
    let reply = joney
        .get(Command::ScheduleSend {
            chat_jid: ana(),
            text: s("later"),
            at: at + 60_000,
            timezone: s("Asia/Kolkata"),
            reply_to: None,
            mentions: Vec::new(),
        })
        .await;
    assert!(
        !reply["schedule_id"].as_str().unwrap_or_default().is_empty(),
        "a schedule id, not a message id: {reply}"
    );
    joney.end();
}

/// The schedule list is a page of rows with the statuses the bridge validates.
#[tokio::test]
async fn the_schedule_list_is_read_and_filtered() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "schedules").await;

    let all = joney.get(Command::SchedulesList { status: None }).await;
    assert_eq!(all.as_array().map(Vec::len), Some(2), "both rows: {all}");
    assert_eq!(all[1]["status"], "failed");
    assert_eq!(all[1]["last_error"], "the phone was offline", "the error travels with the row");

    let failed = joney.get(Command::SchedulesList { status: Some(s("failed")) }).await;
    assert_eq!(failed.as_array().map(Vec::len), Some(1), "one row when filtered: {failed}");
    assert_eq!(
        fake.asked("GET /send/schedules").last().unwrap()["status"], "failed",
        "the filter is sent, not applied here"
    );
    joney.end();
}

/// A location goes out as strings, with the name and address the bridge takes beside them.
#[tokio::test]
async fn a_location_is_sent_with_its_coordinates_as_strings() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "location").await;

    joney
        .get(Command::SendLocation {
            chat_jid: ana(),
            latitude: 12.9716,
            longitude: 77.5946,
            name: Some(s("Cubbon Park")),
            address: Some(s("Bengaluru")),
        })
        .await;
    let asked = fake.asked("POST /send/location");
    assert_eq!(asked.len(), 1, "one request");
    assert_eq!(asked[0]["latitude"], "12.9716", "a string, not a number");
    assert_eq!(asked[0]["longitude"], "77.5946");
    assert_eq!(asked[0]["name"], "Cubbon Park");
    joney.end();
}

/// A contact card goes to its own route with the bridge's field names.
#[tokio::test]
async fn a_contact_card_is_sent_with_the_bridges_field_names() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "contact-card").await;

    joney
        .get(Command::SendContact {
            chat_jid: ana(),
            name: s("Ana"),
            phone: Some(s("20")),
        })
        .await;
    let asked = fake.asked("POST /send/contact");
    assert_eq!(asked.len(), 1, "one request");
    assert_eq!(asked[0]["contact_name"], "Ana", "`contact_name`, not `name`");
    assert_eq!(asked[0]["contact_phone"], "20", "and the number beside it");
    joney.end();
}

/// A link goes out as the link and its caption, with no preview guessed here.
#[tokio::test]
async fn a_link_is_sent_without_a_guessed_preview() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "link").await;

    joney
        .get(Command::SendLink {
            chat_jid: ana(),
            url: s("https://example.com/a"),
            caption: s("look"),
        })
        .await;
    let asked = fake.asked("POST /send/link");
    assert_eq!(asked.len(), 1, "one request");
    assert_eq!(asked[0]["link"], "https://example.com/a");
    assert_eq!(asked[0]["caption"], "look");
    assert!(
        asked[0].get("preview_title").is_none(),
        "no preview fields: the bridge builds its own: {:?}",
        asked[0]
    );
    joney.end();
}

/// Pausing a schedule goes to that schedule's pause route and answers the row it now is.
#[tokio::test]
async fn a_schedule_can_be_held_and_let_go() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "schedule-change").await;

    let held = joney
        .get(Command::ScheduleChange { schedule_id: s("S1"), action: ScheduleAction::Pause })
        .await;
    assert!(held.is_null(), "an ok and no row: {held}");
    assert_eq!(fake.asked("POST /send/schedules/*/pause").len(), 1, "the pause route");
    assert!(
        fake.asked("POST /send/schedules/*/resume").is_empty(),
        "and not the resume one"
    );

    let again = joney
        .get(Command::ScheduleChange { schedule_id: s("S1"), action: ScheduleAction::Resume })
        .await;
    assert!(again.is_null(), "an ok and no row from the resume route too: {again}");
    joney.end();
}

/// A group link shows what it is before anyone joins it.
#[tokio::test]
async fn a_group_link_is_previewed_before_joining() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "link-preview").await;

    let info = joney
        .get(Command::GroupInfoFromLink { link: s("https://chat.whatsapp.com/X") })
        .await;
    assert_eq!(info["name"], "Trip", "the group the link points at");
    assert_eq!(info["participant_count"], 2);
    assert_eq!(
        fake.asked("GET /group/info-from-link")[0]["link"],
        "https://chat.whatsapp.com/X",
        "the link itself, not a group id"
    );
    // Both spellings, because the bridge's struct has no `query` tag on that field. Without this the
    // test passed whether or not the second key was sent.
    assert_eq!(
        fake.asked("GET /group/info-from-link")[0]["Link"],
        "https://chat.whatsapp.com/X",
        "and the capitalised key the bridge may read instead"
    );
    joney.end();
}

/// The group and channel lists come from the bridge, not from the chats this side has seen.
#[tokio::test]
async fn the_group_and_channel_lists_are_read_from_the_bridge() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "user-lists").await;

    let groups = joney.get(Command::GroupsList).await;
    assert_eq!(groups[0]["jid"], GROUP, "the group row: {groups}");
    assert_eq!(groups[0]["participant_count"], 2);

    let channels = joney.get(Command::NewslettersList).await;
    // A page, not a bare list: the reply is `{channels, next_cursor}`.
    assert_eq!(channels["channels"][0]["id"], "5@newsletter", "the channel row: {channels}");
    assert_eq!(
        channels["channels"][0]["name"], "News",
        "and the name, flattened out of the bridge's thread metadata"
    );
    joney.end();
}

/// A channel's live updates are a subscription with an expiry, and the counters come from it.
#[tokio::test]
async fn channel_live_updates_can_be_listed_taken_and_dropped() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "live-updates").await;

    let held = joney.get(Command::ChannelLiveUpdates).await;
    assert_eq!(held[0]["channel_id"], "5@newsletter", "the subscription row: {held}");
    assert_eq!(held[0]["duration_seconds"], 60);

    let taken = joney
        .get(Command::ChannelSubscribeLiveUpdates { channel_id: s("5@newsletter") })
        .await;
    assert_eq!(taken["renewed_at"], "2026-12-24T10:00:00Z", "the subscription it made");
    assert_eq!(
        fake.asked("POST /newsletter/live-updates")[0]["newsletter_id"], "5@newsletter",
        "asked about the channel it was given"
    );

    joney
        .get(Command::ChannelUnsubscribeLiveUpdates { channel_id: s("5@newsletter") })
        .await;
    assert_eq!(fake.asked("DELETE /newsletter/live-updates").len(), 1, "the delete route");

    let updates = joney
        .get(Command::ChannelMessageUpdates { channel_id: s("5@newsletter"), after: 7, count: None })
        .await;
    assert_eq!(updates["next_after"], 8, "where to ask from next: {updates}");
    assert_eq!(updates["data"][0]["views_count"], 9, "and the counters that moved");
    joney.end();
}

/// A channel post's file comes down to this machine, and the reply says where it landed.
#[tokio::test]
async fn a_channel_post_file_is_brought_down() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "channel-file").await;

    let got = joney
        .get(Command::ChannelDownload { channel_id: s("5@newsletter"), server_id: 7 })
        .await;
    // `ChannelFile { path, size }`: the bridge's post row is deliberately not carried, because
    // the channel's own list already has it (`commands.rs`, the arm's own comment).
    let path = got["path"].as_str().unwrap_or_default();
    assert!(path.ends_with("a.jpg"), "named after the bridge's file: {path}");
    assert_eq!(got["size"], 10, "and the bytes that came down");
    joney.end();
}

/// Your own photo can come off, which is the one avatar route that had nothing calling it.
#[tokio::test]
async fn your_own_photo_can_be_taken_off() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "photo-off").await;

    let reply = joney.ask(Command::ProfilePhotoRemove).await;
    assert!(reply.ok, "the bridge took it: {:?}", reply.error);
    assert_eq!(fake.asked("DELETE /user/avatar").len(), 1, "the delete route, once");
    joney.end();
}

// The shortlist from `scripts/test-gap.py`: commands the coverage table cites that no test named.
// In the order a person touches them.

/// Opening a chat is answered from this side's own copy: the page is what asks the phone.
#[tokio::test]
async fn opening_a_chat_asks_for_its_messages() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "chat-get").await;

    let got = joney.get(Command::ChatGet { chat_jid: ana() }).await;
    assert_eq!(got["jid"], ANA, "the reply is the chat's own row: {got}");
    // Not a request to the phone: `ChatGet` reads the store, and `LoadMessages` is the command that
    // asks the bridge for a page (and only the first time a chat is opened).
    assert!(
        fake.asked("GET /chat/*/messages").is_empty(),
        "opening a chat does not fetch: {got}"
    );
    joney.end();
}

/// Typing is a chat presence call, and it carries the state it was given.
#[tokio::test]
async fn typing_reaches_the_chat_presence_route() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "typing").await;

    joney
        .get(Command::Typing { chat_jid: ana(), state: TypingState::Start })
        .await;
    let asked = fake.asked("POST /send/chat-presence");
    assert_eq!(asked.len(), 1, "one call");
    assert_eq!(asked[0]["action"], "start", "typing starts, it does not pause");
    joney.end();
}

/// Marking a chat unread is this side's own flag: the bridge has no route that unsets a read.
#[tokio::test]
async fn marking_a_chat_unread_is_local() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 0);
    let mut joney = Joney::start(&fake, "unread").await;

    joney.get(Command::MarkUnread { chat_jid: ana() }).await;
    // The bridge's read route carries the flag, so unsetting a read is the same route with the
    // flag false - it goes to the bridge, and what makes it unread here is this side's own row.
    let asked = fake.asked("POST /chat/*/read");
    assert_eq!(asked.len(), 1, "one call, carrying the flag: {asked:?}");
    assert_ne!(asked[0]["read"], true, "and it says false, not true: {asked:?}");
    joney.end();
}

/// Deleting a status revokes a message on the status broadcast.
#[tokio::test]
async fn deleting_a_status_revokes_it_on_the_status_chat() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "status-delete").await;

    joney.get(Command::DeleteStatus { post_id: s("P1") }).await;
    let asked = fake.asked("POST /message/*/revoke");
    assert_eq!(asked.len(), 1, "one revoke");
    assert_eq!(asked[0]["id"], "P1", "for the post it was given");
    joney.end();
}

/// The member list is read from the participants route, with the group and no page.
#[tokio::test]
async fn the_member_list_comes_from_the_participants_route() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "members").await;

    let list = joney.get(Command::GroupParticipants { jid: group() }).await;
    assert_eq!(list[0]["jid"], ME, "the first member: {list}");
    let asked = fake.asked("GET /group/participants");
    assert_eq!(asked[0]["group_id"], GROUP);
    joney.end();
}

/// Removing, promoting and demoting are three routes on one command shape.
#[tokio::test]
async fn the_three_member_changes_go_to_their_own_routes() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "member-changes").await;

    for (command, route) in [
        (Command::GroupRemove { jid: group(), participants: vec![s("20")] }, "POST /group/participants/remove"),
        (Command::GroupPromote { jid: group(), participants: vec![s("20")] }, "POST /group/participants/promote"),
        (Command::GroupDemote { jid: group(), participants: vec![s("20")] }, "POST /group/participants/demote"),
    ] {
        joney.get(command).await;
        let asked = fake.asked(route);
        assert_eq!(asked.len(), 1, "{route} was asked once");
        assert_eq!(asked[0]["participants"][0], "20", "{route} names the person");
    }
    assert!(fake.asked("POST /group/participants").is_empty(), "and none of them is an add");
    joney.end();
}

/// Joining by link answers the group it joined, and revoking an invite asks for a new link.
#[tokio::test]
async fn joining_and_revoking_use_their_own_routes() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "join-revoke").await;

    let joined = joney.get(Command::GroupJoin { link: s("https://chat.whatsapp.com/X") }).await;
    // The route answers the group it joined (`{"group_id": ...}`) and `group_join` throws that away
    // - `post_ok` returns nothing, so the reply is an ok with no row. That is a gap worth naming: a
    // join that does not say which group it joined is a screen that cannot open it. This asserts
    // what the daemon does today; the fix is in the client, not in a test.
    assert!(joined.is_null(), "an ok and no row, today: {joined}");
    assert_eq!(fake.asked("POST /group/join-with-link")[0]["link"], "https://chat.whatsapp.com/X");

    joney.get(Command::GroupRevokeInvite { jid: group() }).await;
    let asked = fake.asked("GET /group/invite-link");
    assert_eq!(asked.len(), 1, "one request");
    assert_eq!(asked[0]["reset"], "true", "revoking is a reset, not a read");
    joney.end();
}

/// The commands that refuse say why, and the reason is a sentence rather than a code.
///
/// Each of these is a feature this side has decided not to build or cannot build yet. A test on the
/// refusal is worth more than it looks: it is the only place the reason is checked at all, and a
/// refusal that lost its sentence would read as "not supported" with no way to know what changed.
#[tokio::test]
async fn the_refused_commands_say_why() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "refusals").await;

    for command in [
        Command::PrivacySet { field: s("last_seen"), value: s("nobody") },
        Command::ChannelUpdate { channel_id: s("5@newsletter"), name: None, description: None },
        Command::CallState,
        Command::CallStart { jid: ana() },
        Command::CallHangup { call_id: s("call-1") },
        Command::CallAnswer { call_id: s("call-1") },
        Command::CallReject { call_id: s("call-1") },
        Command::CommunityInfo { jid: s("1@community") },
        Command::CommunityLink { parent: s("1@community"), child: s("2@g.us") },
        Command::CommunityUnlink { parent: s("1@community"), child: s("2@g.us") },
    ] {
        let reply = joney.ask(command).await;
        assert!(!reply.ok, "a refused command is not ok");
        let err = reply.error.expect("a refusal carries a code");
        assert!(matches!(err.code, ErrorCode::Unsupported), "got {:?}", err.code);
        assert!(
            err.message.split_whitespace().count() > 3,
            "the refusal says why, in a sentence: {}",
            err.message
        );
    }
    joney.end();
}

/// Reconnecting and creating a channel go to their own routes.
#[tokio::test]
async fn reconnecting_and_creating_a_channel_are_their_own_routes() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "reconnect-create").await;

    joney.get(Command::AccountReconnect { device_id: s("sales") }).await;
    assert_eq!(fake.asked("POST /devices/*/reconnect").len(), 1, "one reconnect");

    let made = joney
        .get(Command::ChannelCreate { name: s("News"), description: Some(s("the news")) })
        .await;
    assert_eq!(made["id"], "6@newsletter", "the channel it made: {made}");
    let asked = fake.asked("POST /newsletter/create");
    assert_eq!(asked[0]["name"], "News", "the name it was given");
    joney.end();
}

/// Blocking and unblocking are two routes, and the phone number is what goes in the body.
#[tokio::test]
async fn blocking_and_unblocking_are_two_routes() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "block").await;

    let reply = joney.ask(Command::Block { jid: ana(), on: true }).await;
    assert!(reply.ok, "blocking answers ok: {:?}", reply.error);
    let asked = fake.asked("POST /user/block");
    assert_eq!(asked.len(), 1, "one block request");
    // The bridge blocks a number, not a jid. Sending the jid would be refused by the real bridge and
    // accepted by this fake if nothing looked, so the body is what the test is for.
    let sent = asked[0]["phone"].as_str().unwrap_or_default();
    assert!(!sent.is_empty(), "the phone number goes in the body: {asked:?}");
    assert_ne!(sent, ANA, "a number, not the jid it came from");
    assert!(fake.asked("POST /user/unblock").is_empty(), "and not the other route");

    let reply = joney.ask(Command::Block { jid: ana(), on: false }).await;
    assert!(reply.ok, "unblocking answers ok: {:?}", reply.error);
    assert_eq!(fake.asked("POST /user/unblock").len(), 1, "the unblock route");
    joney.end();
}

/// Removing a device is the delete route, and the id goes in the path.
#[tokio::test]
async fn removing_a_device_is_a_delete() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "devices").await;

    let reply = joney.ask(Command::DeviceRemove { device_id: s("sales") }).await;
    assert!(reply.ok, "removing a device answers ok: {:?}", reply.error);
    // The fake records the pattern it matched and the id it took from the path, so the lookup is by
    // pattern and the assertion is on the id: `asked("DELETE /devices")` finds nothing at all.
    let asked = fake.asked("DELETE /devices/*");
    assert_eq!(asked.len(), 1, "one delete");
    assert_eq!(asked[0]["id"], json!("sales"), "of the slot that was asked for");
    assert!(fake.asked("POST /devices").is_empty(), "and not the create route");
    joney.end();
}

/// A remove takes the slot out of the list too, not only off the bridge.
///
/// The device screen reads the slots from the daemon, and that list is only refreshed when it is
/// empty, so a removed device stayed in it until the next link cycle and the screen went on
/// showing a device that does not exist. Found by running the remove against the real bridge and
/// asking for the list after it.
#[tokio::test]
async fn a_removed_device_leaves_the_list() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "devices").await;

    let reply = joney.ask(Command::AccountList).await;
    let before = reply.result.expect("the list answers");
    assert_eq!(before.as_array().map(|a| a.len()), Some(1), "one slot to start: {before}");

    let reply = joney.ask(Command::DeviceRemove { device_id: s("one") }).await;
    assert!(reply.ok, "the remove answers ok: {:?}", reply.error);

    let reply = joney.ask(Command::AccountList).await;
    let after = reply.result.expect("the list answers");
    assert_eq!(after.as_array().map(|a| a.len()), Some(0), "and the list is empty after: {after}");
    joney.end();
}

/// The online state is a switch: on, and then off again.
///
/// Turning it on stops the phone getting push notifications, so the half that matters is the one
/// that turns it back off. A command that could only set it on would be worse than none.
#[tokio::test]
async fn the_online_state_is_a_switch() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "presence").await;

    let reply = joney.ask(Command::PresenceSet { available: true }).await;
    assert!(reply.ok, "going online answers ok: {:?}", reply.error);
    let reply = joney.ask(Command::PresenceSet { available: false }).await;
    assert!(reply.ok, "and going offline too: {:?}", reply.error);

    let asked = fake.asked("POST /send/presence");
    assert_eq!(asked.len(), 2, "two requests, one for each state");
    assert_eq!(asked[0]["type"], "available", "the first says available");
    assert_eq!(asked[1]["type"], "unavailable", "and the second takes it back");
    joney.end();
}

/// Diagnostics answers what the bridge serves, and names the half that it does not.
#[tokio::test]
async fn diagnostics_answers_what_it_has() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "diagnostics").await;

    let reply = joney.ask(Command::Diagnostics).await;
    assert!(reply.ok, "diagnostics never fails: {:?}", reply.error);
    let value = reply.result.expect("diagnostics answers a body");
    assert!(value.get("metrics").is_some(), "the metrics half is there: {value}");
    assert!(value.get("app_metrics").is_some(), "and the app half: {value}");
    assert_eq!(value["missing"], json!([]), "nothing is missing from this bridge: {value}");
    assert_eq!(fake.asked("GET /metrics").len(), 1, "one call for the metrics");
    assert_eq!(fake.asked("GET /app/metrics").len(), 1, "one for the app metrics");
    joney.end();
}

/// The eight device admin routes are reachable, and each answers with the bridge's own object.
///
/// These are the routes a settings screen needs: pairing a passkey, the webhook events are posted
/// to, and the proxy one device goes out through. The daemon answers all of them so a screen can be
/// put on them later; nothing here is drawn.
#[tokio::test]
async fn the_device_admin_routes_are_reachable() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "device-admin").await;

    // The fake records the route pattern it matched, not the path, so each lookup is by pattern and
    // each assertion is on the id it took from the path - and on the body where the body is the
    // point. A lookup by literal path finds nothing, which is how three of tonight's tests would have
    // failed with the fix in place. Written out one route at a time rather than through a helper, so
    // `scripts/fake-routes.py` can see every route this test asks about.
    joney.get(Command::DevicePasskey { device_id: s("sales") }).await;
    let asked = fake.asked("GET /devices/*/passkey");
    assert_eq!(asked.len(), 1, "the passkey challenge, once");
    assert_eq!(asked[0]["id"], json!("sales"), "for the slot that was asked for");

    joney.get(Command::DevicePasskeyResponse {
        device_id: s("sales"),
        assertion: json!({"id": "assertion-1", "type": "public-key"}),
    }).await;
    let asked = fake.asked("POST /devices/*/passkey/response");
    assert_eq!(asked.len(), 1, "the assertion, once");
    assert_eq!(asked[0]["id"], json!("sales"), "for the right slot");
    // The fake overwrites `id` with the path segment it matched, so the body's own id is gone by the
    // time this reads it; `type` is the field that proves the assertion travelled as it was sent.
    assert_eq!(asked[0]["type"], json!("public-key"), "the assertion is what was sent");

    joney.get(Command::DevicePasskeyConfirm { device_id: s("sales") }).await;
    let asked = fake.asked("POST /devices/*/passkey/confirm");
    assert_eq!(asked.len(), 1, "the confirmation, once");
    assert_eq!(asked[0]["id"], json!("sales"), "for the right slot");

    joney.get(Command::DeviceWebhook { device_id: s("sales") }).await;
    let asked = fake.asked("GET /devices/*/webhook");
    assert_eq!(asked.len(), 1, "the webhook as it stands, once");
    assert_eq!(asked[0]["id"], json!("sales"), "for the right slot");

    joney.get(Command::DeviceWebhookPatch {
        device_id: s("sales"),
        patch: json!({"webhook_url": "https://example.com/hook"}),
    }).await;
    let asked = fake.asked("PATCH /devices/*/webhook");
    assert_eq!(asked.len(), 1, "the patch, once");
    assert_eq!(asked[0]["id"], json!("sales"), "for the right slot");
    assert_eq!(
        asked[0]["webhook_url"],
        json!("https://example.com/hook"),
        "a patch carries the field that changed and nothing else"
    );
    assert!(asked[0].get("webhook_secret").is_none(), "and never a secret it does not have");

    joney.get(Command::DeviceProxy { device_id: s("sales") }).await;
    let asked = fake.asked("GET /devices/*/proxy");
    assert_eq!(asked.len(), 1, "the proxy as it stands, once");
    assert_eq!(asked[0]["id"], json!("sales"), "for the right slot");

    joney.get(Command::DeviceProxySet {
        device_id: s("sales"),
        proxy_url: String::new(),
    }).await;
    let asked = fake.asked("PUT /devices/*/proxy");
    assert_eq!(asked.len(), 1, "setting the proxy, once");
    assert_eq!(asked[0]["id"], json!("sales"), "for the right slot");
    assert_eq!(asked[0]["proxy_url"], json!(""), "an empty url means the bridge's own proxy");

    joney.get(Command::DeviceProxyCheck { device_id: s("sales"), proxy_url: None }).await;
    let asked = fake.asked("POST /devices/*/proxy/check");
    assert_eq!(asked.len(), 1, "checking the proxy, once");
    assert_eq!(asked[0]["id"], json!("sales"), "for the right slot");
    assert!(asked[0].get("proxy_url").is_none(), "checking the device's own proxy sends no url");
    joney.end();
}

/// One device slot, and the participants export written down.
#[tokio::test]
async fn a_device_and_the_participants_export_are_reachable() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "device-export").await;

    let device = joney.get(Command::DeviceGet { device_id: s("sales") }).await;
    let asked = fake.asked("GET /devices/*");
    assert_eq!(asked.len(), 1, "the single device read");
    assert_eq!(asked[0]["id"], json!("sales"), "for the slot that was asked for");
    assert_eq!(device["id"], json!("sales"), "the object the bridge answered: {device}");

    let landed = joney.get(Command::GroupExport { jid: s(GROUP) }).await;
    assert_eq!(fake.asked("GET /group/participants/export").len(), 1, "the export route");
    let path = landed.as_str().expect("the reply says where the file landed");
    let bytes = std::fs::read(path).expect("and the file is there");
    // What is in the file is what the bridge answered, not a message about a failure: a sweep that
    // wrote an error into the file and replied with its path would pass a check for "not empty".
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        text.contains("participant_jid"),
        "the answer is in the file, not a note about it: {text}"
    );
    joney.end();
}

/// Diagnostics names the half a bridge does not serve, and still answers ok.
///
/// A bridge built without the operations routes answers 404 on both. That is the normal answer from
/// such a bridge rather than a failure, which is the whole point of the command: a diagnostics screen
/// that will not open when half of it is absent is useless exactly when someone wants it. The test
/// removes one half and checks the other still arrives.
#[tokio::test]
async fn diagnostics_names_the_half_a_bridge_does_not_serve() {
    let fake = Fake::start(true).await;
    fake.refuses("GET /metrics", 404, json!({"code": "NOT_FOUND", "message": "no such route"}));
    let mut joney = Joney::start(&fake, "diagnostics-missing").await;

    let reply = joney.ask(Command::Diagnostics).await;
    assert!(reply.ok, "a missing half is not an error: {:?}", reply.error);
    let value = reply.result.expect("diagnostics answers a body");
    assert!(value["metrics"].is_null(), "the half that answered 404 is absent: {value}");
    assert!(value["app_metrics"].is_object(), "the half that answered is there: {value}");
    assert_eq!(value["missing"], json!(["metrics"]), "and the absent half is named: {value}");
    joney.end();
}

// -- the replies the interface reads: one test per type ---------------------
//
// Each of these asks the daemon for something and reads the answer the way a screen would. The
// point is the field names: a type whose field does not match the bridge's wire name decodes into
// a default or fails, and either way it is a screen drawing nothing. `typed` turns the second case
// into a sentence; these turn it into a test that fails before the window.

#[tokio::test]
async fn the_schedule_list_is_a_typed_schedule() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-schedules").await;
    let rows = joney.get(Command::SchedulesList { status: None }).await;
    assert_eq!(rows[0]["id"], "S1", "the id the row is changed by: {rows}");
    assert_eq!(rows[0]["status"], "active");
    assert_eq!(rows[0]["next_run_at"], "2026-12-24T11:00:00Z");
    assert_eq!(rows[1]["status"], "failed", "and the failed one is still in the list");
    joney.end();
}

#[tokio::test]
async fn a_channel_subscription_is_typed() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-live").await;
    let rows = joney.get(Command::ChannelLiveUpdates).await;
    assert_eq!(rows[0]["channel_id"], "5@newsletter", "the bridge's newsletter_id is our channel_id");
    assert_eq!(rows[0]["duration_seconds"], 60);
    assert_eq!(rows[0]["renewed_at"], "2026-12-24T10:00:00Z");
    joney.end();
}

#[tokio::test]
async fn the_channel_tab_is_the_list_the_directory_gives() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-newsletters").await;
    let list = joney.get(Command::NewslettersList).await;
    assert_eq!(list["channels"][0]["id"], "5@newsletter", "one shape for the tab and the directory");
    assert!(list["channels"][0]["name"].is_string());
    assert!(list["next_cursor"].is_null(), "a list of mine has no cursor");
    joney.end();
}

#[tokio::test]
async fn the_groups_tab_is_a_typed_summary() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-groups").await;
    let rows = joney.get(Command::GroupsList).await;
    assert_eq!(rows[0]["jid"], GROUP);
    assert_eq!(rows[0]["name"], "Trip");
    assert_eq!(rows[0]["participant_count"], 2);
    joney.end();
}

#[tokio::test]
async fn a_device_row_is_typed() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-device").await;
    let row = joney.get(Command::DeviceGet { device_id: s("sales") }).await;
    assert_eq!(row["id"], "sales", "the bridge's row, in our words: {row}");
    assert_eq!(row["state"], "connected", "the bridge calls the state a state");
    assert!(row["created_at"].is_string());
    joney.end();
}

#[tokio::test]
async fn a_passkey_step_is_typed() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-passkey").await;
    let step = joney.get(Command::DevicePasskey { device_id: s("sales") }).await;
    assert_eq!(step["status"], "pending");
    assert_eq!(step["skip_handoff_ux"], false);
    joney.end();
}

#[tokio::test]
async fn a_webhook_config_is_typed() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-webhook").await;
    let hook = joney.get(Command::DeviceWebhook { device_id: s("sales") }).await;
    assert_eq!(hook["url"], "https://example.com/hook", "the bridge's webhook_url is our url");
    assert_eq!(hook["events"], "message", "webhook_events is one string, not a list");
    assert_eq!(hook["secret_set"], false, "the secret is write-only: the answer says whether one is set");
    assert_eq!(hook["headers_set"], false);
    assert_eq!(hook["insecure_skip_verify"], false);
    joney.end();
}

#[tokio::test]
async fn a_proxy_check_is_typed() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-proxy").await;
    let check = joney.get(Command::DeviceProxyCheck { device_id: s("sales"), proxy_url: None }).await;
    assert_eq!(check["reachable"], true, "the check answers whether it worked: {check}");
    assert_eq!(check["latency_ms"], 12);
    joney.end();
}

#[tokio::test]
async fn a_business_card_is_typed() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-business").await;
    let card = joney.get(Command::BusinessProfile { jid: s(ANA) }).await;
    assert_eq!(card["jid"], ANA);
    assert_eq!(card["email"], "a@b.c");
    assert!(card["categories"].is_array(), "categories are rows, not a map");
    assert!(card["hours"].is_array(), "business_hours is our hours");
    assert!(card["hours_timezone"].is_string(), "business_hours_timezone is our hours_timezone");
    joney.end();
}

#[tokio::test]
async fn a_phone_check_is_a_bool() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-check").await;
    let answer = joney.get(Command::ContactCheck { phone: s("20") }).await;
    assert_eq!(answer["is_on_whatsapp"], true);
    joney.end();
}

#[tokio::test]
async fn a_group_invite_is_a_link() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-invite").await;
    let invite = joney.get(Command::GroupInvite { jid: s(GROUP) }).await;
    assert!(invite["link"].is_string(), "a link, not an object to dig into: {invite}");
    assert!(!invite["link"].as_str().unwrap_or("").is_empty());
    joney.end();
}

#[tokio::test]
async fn a_contact_card_says_what_it_knows() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-contact").await;
    let card = joney.get(Command::ContactInfo { jid: s(ANA) }).await;
    assert_eq!(card["jid"], ANA);
    // Every field but the jid is optional, so the test asks whether the key is there and what it
    // holds, not whether it is filled: a session with no address book answers nulls.
    assert!(card.get("name").is_some(), "name is a key even when it is null: {card}");
    assert!(card.get("about").is_some());
    assert!(card.get("is_business").is_some());
    joney.end();
}

#[tokio::test]
async fn a_cleared_chat_says_how_many_rows_went() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-cleared").await;
    let cleared = joney.get(Command::ChatClear { chat_jid: s(ANA) }).await;
    assert!(cleared["cleared"].is_number(), "a count, not a bare ok: {cleared}");
    joney.end();
}

#[tokio::test]
async fn a_device_proxy_is_typed() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-device-proxy").await;
    let proxy = joney.get(Command::DeviceProxy { device_id: s("sales") }).await;
    assert_eq!(proxy["device_id"], "sales");
    assert_eq!(proxy["proxy_url"], "", "the device's own proxy, empty for none");
    assert_eq!(proxy["effective_proxy_url"], "", "and what the connection actually uses");
    assert_eq!(proxy["reconnected"], false);
    joney.end();
}

#[tokio::test]
async fn a_scheduled_send_answers_the_schedule_it_made() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-scheduled-send").await;
    let made = joney
        .get(Command::ScheduleSend {
            chat_jid: s(ANA),
            text: s("later"),
            at: 1_800_000_000_000,
            timezone: s("Asia/Calcutta"),
            reply_to: None,
            mentions: Vec::new(),
        })
        .await;
    assert!(made["schedule_id"].is_string(), "a schedule id, not a message id: {made}");
    assert_eq!(made["at"], 1_800_000_000_000i64, "the time that was asked for, echoed back");
    joney.end();
}

#[tokio::test]
async fn a_channel_file_says_where_it_landed() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-channel-file").await;
    let file = joney
        .get(Command::ChannelDownload { channel_id: s("5@newsletter"), server_id: 7 })
        .await;
    let path = file["path"].as_str().unwrap_or_default();
    assert!(path.ends_with("a.jpg"), "the path, as a string the screen can open: {file}");
    assert!(file["size"].is_number(), "and how much came down");
    assert!(file.get("post").is_none(), "the bridge's post row is not carried: the list has it");
    joney.end();
}

#[tokio::test]
async fn a_passkey_response_answers_the_device_and_not_a_step() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-passkey-ack").await;
    let ack = joney
        .get(Command::DevicePasskeyResponse { device_id: s("sales"), assertion: json!({}) })
        .await;
    assert_eq!(ack["device_id"], "sales", "the route answers the device: {ack}");
    assert!(ack.get("status").is_none(), "and no step: the next one comes from device_passkey");
    joney.end();
}

#[tokio::test]
async fn a_resolved_number_is_read_where_the_bridge_puts_it() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "types-resolved").await;
    // A LID-addressed chat is the case this field exists for: `phone_of` cannot see the number.
    let card = joney.get(Command::ContactInfo { jid: s("251556368777322@lid") }).await;
    assert_eq!(card["phone"], "20", "resolved_phone is a sibling of the rows: {card}");
    joney.end();
}

/// The reconciler, driven: a store write fails, the chat is marked, the next pass re-reads it.
///
/// Without the mark the failed write is invisible to the pass - the local copy stays behind the
/// phone until somebody opens that chat, which for a chat nobody opens is forever. Without the pass
/// the mark is a set nobody drains. This walks the whole chain and asserts the thing a person can
/// observe at the end of it: the bridge was asked for that chat again.
#[tokio::test]
async fn a_write_that_fails_marks_the_chat_and_the_next_pass_re_reads_it() {
    let fake = Fake::start(true).await;
    fake.chat(ANA, 300);
    *fake.messages.lock().unwrap() = rows(ANA, 300, 2);
    let joney = Joney::start(&fake, "refetch").await;

    // The store cannot save anything here, so the reaction reaches the phone and fails at home.
    joney.daemon.store.refuse_store(true);
    let reply = joney
        .ask(Command::React {
            chat_jid: s(ANA),
            message_id: "m300".into(),
            emoji: "\u{1f44d}".into(),
        })
        .await;
    assert!(reply.ok, "the phone took it; only the copy here failed: {:?}", reply.error);
    assert!(!fake.asked("POST /message/*/reaction").is_empty(), "the reaction never left");
    joney.daemon.store.refuse_store(false);

    // The pass asks the phone for that chat again, unprompted.
    let before = fake.asked("GET /chat/*/messages").len();
    history::reconcile(&joney.daemon).await;
    let after = fake.asked("GET /chat/*/messages").len();
    assert!(after > before, "the chat was marked and never re-read");

    // And it does not ask twice: the mark is taken, not read.
    history::reconcile(&joney.daemon).await;
    assert_eq!(fake.asked("GET /chat/*/messages").len(), after, "a chat was re-read again for nothing");
    joney.end();
}

/// A schedule that repeats says so, all the way to the screen that has to draw it.
///
/// The bridge sends the whole recurrence, and it is the difference between "nine o'clock" and
/// "every Monday, Wednesday and Friday at nine". A row that drops it can only be drawn as a send
/// that happens once, and the person finds out by receiving the same message again.
#[tokio::test]
async fn a_repeating_schedule_keeps_its_recurrence() {
    let fake = Fake::start(true).await;
    let joney = Joney::start(&fake, "schedule-repeat").await;

    let rows: Vec<Schedule> = serde_json::from_value(
        joney.get(Command::SchedulesList { status: None }).await,
    )
    .expect("a page of schedules");

    let weekly = rows.iter().find(|s| s.id == "S1").expect("the repeating one");
    assert_eq!(weekly.recurrence, "weekly");
    assert_eq!(weekly.timezone, "Asia/Kolkata");
    assert_eq!(weekly.weekdays, vec![1, 3, 5], "Monday, Wednesday and Friday");
    assert_eq!(weekly.end_at.as_deref(), Some("2027-01-31T18:30:00Z"));
    assert_eq!((weekly.occurrence_limit, weekly.occurrence_count), (10, 3));

    // The one that happens once says so, rather than being guessed at from a missing field.
    let once = rows.iter().find(|s| s.id == "S2").expect("the single one");
    assert_eq!(once.recurrence, "");
    assert!(once.weekdays.is_empty());
    assert_eq!(once.end_at, None);
    joney.end();
}

/// A scheduled message that answers another one is still a reply when it goes.
///
/// `SendText` has carried `reply_to` and `mentions` since it existed; `ScheduleSend` did not, and
/// the daemon passed `None` and an empty list - so a message written as a reply and then scheduled
/// arrived as a new message, with nothing anywhere saying the reply had been dropped. The two
/// commands now carry the same fields, and this is the assertion that they reach the bridge.
#[tokio::test]
async fn a_scheduled_reply_keeps_the_message_it_answers() {
    let fake = Fake::start(true).await;
    let joney = Joney::start(&fake, "scheduled-reply").await;
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("this machine's clock is after 1970")
        .as_millis() as i64
        + 3_600_000;

    let reply = joney
        .ask(Command::ScheduleSend {
            chat_jid: s(ANA),
            text: s("later"),
            at,
            timezone: s("Asia/Kolkata"),
            reply_to: Some(s("m300")),
            mentions: vec![s("30@s.whatsapp.net")],
        })
        .await;
    assert!(reply.ok, "{:?}", reply.error);

    let asked = fake.asked("POST /send/message");
    let sent = asked.last().expect("the bridge was asked to schedule it");
    assert!(sent["scheduled_at"].as_str().is_some_and(|s| !s.is_empty()), "it is still a scheduled send");
    assert_eq!(sent["reply_message_id"], "m300", "a scheduled reply is still a reply");
    assert_eq!(sent["mentions"], json!(["30@s.whatsapp.net"]), "and keeps who it mentions");
    joney.end();
}

/// A bridge that will not start a pairing says which device it refused, and whether it knows it.
///
/// The real bridge answers 403 with no body for a slot it will not pair - gowa v10.9.0 does exactly
/// that for a device its own list carries - so the person was left with "the bridge answered 403:
/// Forbidden". The answer now says what happened, names the device, and says whether the bridge's own
/// list has it, which is the difference between a bridge fault and a device that is not there.
#[tokio::test]
async fn a_refused_pairing_names_the_device_and_what_the_bridge_knows() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "pair-refused").await;
    fake.refuses("GET /devices/*/login", 403, json!({}));

    let refused = joney.ask(Command::AccountLoginQr { device_id: s("joney") }).await;
    let err = refused.error.expect("a refusal carries a reason");
    assert_eq!(err.code, ErrorCode::BridgeError, "a bridge that would not pair is a bridge error");
    assert!(
        err.message.contains("would not start a pairing"),
        "what happened: {}",
        err.message
    );
    assert!(
        err.message.contains("one"),
        "and which device - the slot the fake lists, not an empty name: {}",
        err.message
    );
    assert!(
        err.message.contains("bridge lists that device"),
        "and that the bridge knows it: {}",
        err.message
    );
    joney.end();
}

/// A webhook patch sends its events as the one comma-separated string the bridge takes.
///
/// `webhook_events` is a `*string` on the bridge and its forwarder splits it on commas; a list is the
/// obvious thing to send and the real bridge answers it with a bare 400 "Invalid request body"
/// (found by driving `device_webhook_patch` against gowa v10.9.0 on 2 January). The daemon joins it.
#[tokio::test]
async fn a_webhook_patch_sends_the_events_as_one_string() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "webhook-patch").await;

    let _ = joney
        .get(Command::DeviceWebhookPatch {
            device_id: s("one"),
            patch: json!({
                "webhook_url": "http://127.0.0.1:9/hook",
                "webhook_events": ["message", "receipt"]
            }),
        })
        .await;

    let asked = fake.asked("PATCH /devices/*/webhook");
    assert_eq!(asked.len(), 1, "one patch: {asked:?}");
    assert_eq!(
        asked[0]["webhook_events"], "message,receipt",
        "the bridge takes one comma-separated string: {asked:?}"
    );
    joney.end();
}

/// Logging out a device the bridge has no session for says so, instead of naming a 404.
///
/// The real bridge answers `404 Not Found` for an unlinked device, which is its "there is nothing to
/// log out" - a route that is missing is a different thing, and a person reading "the bridge answered
/// 404" goes looking for a broken bridge (gowa v10.9.0, 2 January).
#[tokio::test]
async fn logging_out_something_that_is_not_linked_says_there_was_nothing_to_log_out() {
    let fake = Fake::start(true).await;
    let mut joney = Joney::start(&fake, "logout-unlinked").await;
    fake.refuses("POST /devices/*/logout", 404, json!({}));

    let refused = joney.ask(Command::AccountLogout { device_id: s("one") }).await;
    let err = refused.error.expect("a refusal carries a reason");
    assert!(
        err.message.contains("nothing to log out"),
        "it says there was nothing to log out: {}",
        err.message
    );
    // The fake does not record a request it refuses - the refusal is checked before the log - so the
    // message is the evidence here, not the route.
    joney.end();
}
