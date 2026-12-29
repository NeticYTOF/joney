//! Typed models for the bridge's wire format.
//!
//! Every struct here is copied from `docs/openapi.yaml` in
//! `aldinokemal/go-whatsapp-web-multidevice` at v10.9.0, not from memory of it.
//! Field names are the JSON names, with `snake_case` left alone where the bridge
//! already uses it.
//!
//! Two rules that keep this honest:
//!
//! 1. A field the bridge does not send is `Option`, never a fabricated default
//!    that would read as real data. `Chat::name` is the exception: an unnamed
//!    chat is a fact, not a gap.
//! 2. Nothing here is invented to fill a gap in the bridge. If WhatsApp Web
//!    shows it and the bridge does not send it, it does not appear in this file
//!    (`docs/bridge.md` lists those gaps).

use serde::{Deserialize, Serialize};

/// The bridge's envelope around every response: `{code, message, results}`.
#[derive(Debug, Clone, Deserialize)]
pub struct Envelope<T> {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub message: String,
    pub results: T,
}

/// `GET /app/info` results.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AppInfo {
    pub version: String,
    pub os: String,
    pub base_path: String,
    pub statics_require_auth: bool,
    pub max_file_size: u64,
    pub max_video_size: u64,
    pub max_image_size: u64,
    pub chatwoot_enabled: bool,
    pub remove_avatar: bool,
    pub newsletter_management: bool,
    pub profile_about: bool,
    pub group_membership_settings: bool,
    pub poll_vote: bool,
    pub chat_mute: bool,
    pub delete_chat: bool,
    pub status_styling: bool,
    pub custom_link_preview: bool,
    pub blast_sends: bool,
}

/// One row of `GET /devices`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DeviceInfo {
    pub id: String,
    pub phone_number: String,
    pub display_name: String,
    pub state: String,
    pub jid: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DeviceList {
    pub data: Vec<DeviceInfo>,
}

/// `GET /devices/{id}/status`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DeviceStatus {
    pub device_id: String,
    pub is_connected: bool,
    pub is_logged_in: bool,
    pub jid: String,
    pub is_business: bool,
}

/// `GET /devices/{id}/login`: a QR image URL and how long it lives.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LoginQr {
    pub device_id: String,
    pub qr_link: String,
    pub qr_duration: u32,
}

/// `POST /devices/{id}/login/code`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LoginCode {
    pub device_id: String,
    pub pair_code: String,
}

/// `POST /devices`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DeviceAdded {
    pub id: String,
    pub display_name: String,
    pub state: String,
    pub jid: String,
    pub created_at: String,
}

/// Pagination as the bridge reports it. `total` is the count for the whole
/// query, which is how `has_more` is decided without guessing.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Pagination {
    pub limit: u32,
    pub offset: i64,
    pub total: i64,
}

/// One chat row from `GET /chats`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WireChat {
    pub jid: String,
    pub name: String,
    pub last_message_time: String,
    pub ephemeral_expiration: i64,
    pub created_at: String,
    pub updated_at: String,
    pub archived: bool,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ChatPage {
    pub data: Vec<WireChat>,
    pub pagination: Pagination,
}

/// One message row from `GET /chat/{jid}/messages`.
///
/// This is the thin REST view: no poll, no location, no contacts, no ack state.
/// Those only ever arrive on the websocket, which is why the daemon keeps its
/// own row and merges (`docs/bridge.md`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WireMessage {
    pub id: String,
    pub chat_jid: String,
    pub sender_jid: String,
    pub sender_display_name: String,
    pub content: String,
    pub timestamp: String,
    pub is_from_me: bool,
    pub media_type: Option<String>,
    pub reactions: Vec<WireReaction>,
    pub call_metadata: Option<String>,
    pub context_metadata: Option<String>,
    pub filename: Option<String>,
    pub url: Option<String>,
    pub file_length: Option<u64>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WireReaction {
    pub emoji: String,
    pub sender_jid: String,
    pub sender_display_name: String,
    pub is_from_me: bool,
    pub timestamp: String,
}

/// One post in a channel, as `GET /newsletter/messages` and
/// `GET /newsletter/message-updates` report it.
///
/// The counters are the whole point of the type: the words and the media come
/// from the chat endpoint, and these two numbers do not.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WireNewsletterMessage {
    /// The channel's own ordering key. `message-updates` is asked for "after"
    /// one of these.
    pub server_id: Option<i64>,
    /// WhatsApp's message id, the same id the chat endpoint hands out.
    pub message_id: String,
    /// Reported only to a channel's admins, and 0 to everyone else, which is why
    /// it is an `Option` here rather than a number to trust.
    pub views_count: Option<i64>,
    pub forwards_count: Option<i64>,
    pub reaction_counts: std::collections::HashMap<String, i64>,
    pub text: Option<String>,
    pub timestamp: Option<String>,
}

/// One page of `GET /newsletter/messages` or `/newsletter/message-updates`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct NewsletterMessagePage {
    pub data: Vec<WireNewsletterMessage>,
    /// The next page backwards, for the messages endpoint.
    pub next_before: Option<i64>,
    /// The next page forwards, for the updates endpoint.
    pub next_after: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MessagePage {
    pub data: Vec<WireMessage>,
    pub pagination: Pagination,
    pub chat_info: WireChat,
}

/// `POST /send/*` and friends: the id of the message that went out.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SendResult {
    pub message_id: String,
    pub status: String,
    pub schedule_id: String,
}

/// `GET /message/{id}/download`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MediaDownload {
    pub status: String,
    pub message_id: String,
    pub media_type: String,
    pub filename: String,
    pub file_path: String,
    pub file_url: String,
    pub file_size: u64,
}

/// A label from `GET /labels`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WireLabel {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LabelList {
    pub data: Vec<WireLabel>,
}

/// `GET /user/info`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UserInfo {
    pub name: String,
    pub phone: String,
    pub status: String,
    pub picture: String,
    pub is_business: bool,
}

/// `GET /user/my/contacts`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ContactList {
    pub data: Vec<WireContact>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WireContact {
    pub jid: String,
    pub name: String,
    pub phone: String,
}

/// `GET /group/info`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GroupInfo {
    pub group_id: String,
    pub name: String,
    pub topic: String,
    pub participant_count: u32,
    pub admin_count: u32,
    pub is_locked: bool,
    pub is_announce: bool,
    pub is_ephemeral: bool,
    pub disappearing_timer: i64,
    pub is_join_approval_required: bool,
    pub member_add_mode: String,
    pub is_parent: bool,
    pub linked_parent_jid: String,
    pub participants: Vec<GroupMember>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GroupMember {
    pub jid: String,
    pub name: String,
    pub is_admin: bool,
    pub is_super_admin: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GroupParticipants {
    pub data: Vec<GroupMember>,
}

/// One frame of the bridge's websocket.
///
/// The socket wraps the same body an HTTP webhook would deliver, so
/// `result` is a [`WebhookBody`].
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WsFrame {
    pub code: String,
    pub message: String,
    pub result: Option<WebhookBody>,
}

/// The webhook body: what happened, to which device, with which payload.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WebhookBody {
    pub event: String,
    pub device_id: Option<String>,
    pub device_jid: Option<String>,
    pub timestamp: Option<String>,
    pub payload: serde_json::Value,
}

/// The parts of a `message` payload the daemon reads. Anything not here stays
/// in the raw `payload` for the fields this struct does not name yet.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MessagePayload {
    pub id: String,
    pub chat_id: String,
    pub from: String,
    pub from_lid: Option<String>,
    pub sender_display_name: Option<String>,
    pub from_name: Option<String>,
    pub timestamp: String,
    pub is_from_me: bool,
    pub body: String,
    pub media_type: Option<String>,
    pub filename: Option<String>,
    pub file_length: Option<u64>,
    pub replied_to_id: Option<String>,
    pub quoted_body: Option<String>,
    pub forwarding_score: Option<i32>,
    pub view_once: Option<bool>,
    pub media_info: Option<MediaInfo>,
    pub poll: Option<serde_json::Value>,
    pub location: Option<serde_json::Value>,
    pub live_location: Option<serde_json::Value>,
    pub contact: Option<serde_json::Value>,
    pub contacts_array: Option<serde_json::Value>,
    pub expiration: Option<i64>,
    pub is_business: Option<bool>,
    pub verified_name: Option<String>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MediaInfo {
    pub mime_type: Option<String>,
    pub file_length: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub seconds: Option<u32>,
    pub ptt: Option<bool>,
    pub gif_playback: Option<bool>,
}

/// A `message.ack` receipt payload.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AckPayload {
    pub id: String,
    pub chat_id: String,
    pub from: String,
    pub receipt_type: String,
    pub timestamp: String,
    #[serde(alias = "message_ids")]
    pub ids: Vec<String>,
}

/// A `chat_presence` payload.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ChatPresencePayload {
    pub chat_id: String,
    pub from: String,
    pub state: String,
    /// The bridge spells the typing action as `composing` / `paused` in some
    /// builds and `start` / `stop` in others; both are read.
    pub action: Option<String>,
}

/// A `presence` payload.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PresencePayload {
    pub from: String,
    pub state: String,
    pub last_seen: Option<String>,
}

/// A `group.participants` payload.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GroupParticipantsPayload {
    pub group_id: String,
    pub participants: Vec<String>,
    pub action: String,
}

/// A `group.info` payload.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GroupInfoPayload {
    pub group_id: String,
    pub changes: Vec<String>,
}

/// A device lifecycle payload (`device.connected`, `device.logged_out`, …).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DevicePayload {
    pub device_id: String,
    pub jid: String,
    pub state: String,
    pub reason: Option<String>,
}

/// A call payload.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CallPayload {
    pub call_id: String,
    pub from: String,
    pub group_jid: Option<String>,
    pub state: Option<String>,
}

/// Which participant change to make. Four routes, one shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupAction {
    Add,
    Remove,
    Promote,
    Demote,
}

/// `POST /send/*` request bodies that are JSON rather than multipart.
#[derive(Debug, Clone, Serialize)]
pub struct SendTextBody<'a> {
    pub phone: &'a str,
    pub message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_message_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_color: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_color: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<&'a str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SendPollBody<'a> {
    pub phone: &'a str,
    pub question: &'a str,
    pub options: Vec<String>,
    pub max_answer: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct PresenceBody<'a> {
    #[serde(rename = "type")]
    pub kind: &'a str,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatPresenceBody<'a> {
    pub phone: &'a str,
    pub action: &'a str,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReactionBody<'a> {
    pub phone: &'a str,
    pub emoji: &'a str,
}

#[derive(Debug, Clone, Serialize)]
pub struct EditBody<'a> {
    pub phone: &'a str,
    pub message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_type: Option<&'a str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReadBody {
    pub read: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PinBody {
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MuteBody {
    pub muted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArchiveBody {
    pub archived: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DisappearingBody {
    pub duration: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryBody {
    pub count: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelBody<'a> {
    pub label_id: &'a str,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceAddBody<'a> {
    pub display_name: &'a str,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoginCodeBody<'a> {
    pub phone: &'a str,
}

#[derive(Debug, Clone, Serialize)]
pub struct PresenceSubscribeBody<'a> {
    pub phone: &'a str,
}
