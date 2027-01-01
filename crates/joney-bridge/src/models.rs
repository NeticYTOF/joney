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
///
/// `results` is left out entirely when there is nothing to say.
#[derive(Debug, Clone, Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct Envelope<T> {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub message: String,
    #[serde(default = "Option::default")]
    pub results: Option<T>,
}

/// A list that may arrive as `null`, which is how Go writes an empty one.
fn rows<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(d)?.unwrap_or_default())
}

/// `{"data": [...]}`, the shape of every plain list.
#[derive(Debug, Clone, Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
pub struct Rows<T> {
    #[serde(default = "Vec::new", deserialize_with = "rows")]
    pub data: Vec<T>,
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

pub type DeviceList = Rows<DeviceInfo>;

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
    #[serde(deserialize_with = "rows")]
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ChatPage {
    #[serde(deserialize_with = "rows")]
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
    #[serde(deserialize_with = "rows")]
    pub reactions: Vec<WireReaction>,
    pub call_metadata: Option<String>,
    pub context_metadata: Option<String>,
    /// Set when the message came from a link's referral (`MessageInfo.ReferralMetadata`). Nothing
    /// renders it yet; it is here so the field is not dropped between the bridge and this side.
    pub referral_metadata: Option<String>,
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

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MessagePage {
    #[serde(deserialize_with = "rows")]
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
    /// Set when the send was scheduled: when it will run, and when it runs next if it repeats
    /// (`send.GenericResponse`).
    pub scheduled_at: String,
    pub next_run_at: String,
}

/// One live-updates subscription (`newsletter.LiveUpdatesSubscription`): a channel whose counters
/// this device is told about, until it expires.
#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct LiveUpdates {
    pub newsletter_id: String,
    pub duration_seconds: u32,
    pub expires_at: String,
    pub renewed_at: String,
    pub last_error: String,
}

/// `GET /newsletter/live-updates` is `pagination.Page[LiveUpdatesSubscription]`.
pub type LiveUpdatesPage = Rows<LiveUpdates>;

/// `GET /newsletter/messages/{server_id}/download`: the bridge's file for one channel post
/// (`newsletter.DownloadMediaResponse`), which carries `server_id` and `mime_type` where the message
/// one carries neither.
#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ChannelMedia {
    pub server_id: u64,
    pub message_id: String,
    pub status: String,
    pub media_type: String,
    pub mime_type: String,
    pub filename: String,
    pub file_path: String,
    pub file_url: String,
    pub file_size: u64,
}

/// `GET /newsletter/message-updates`: the posts whose counters moved, and where to ask from next.
#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct MessageUpdates {
    #[serde(deserialize_with = "rows")]
    pub data: Vec<ChannelPost>,
    pub next_after: Option<u64>,
}

/// `GET /user/my/newsletters` answers a page of `Newsletter`.
pub type NewsletterPage = Rows<Newsletter>;

/// `GET /send/schedules`: one scheduled send (`send.Schedule`).
///
/// The status is one of `active`, `running`, `paused`, `completed`, `failed`, `cancelled`
/// (`validations/schedule_validation.go`). The recurrence fields are not read yet: nothing here
/// repeats a send.
#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Schedule {
    pub id: String,
    pub message_type: String,
    pub phone: String,
    pub summary: String,
    pub status: String,
    pub scheduled_at: String,
    pub next_run_at: String,
    pub last_error: String,
    /// Empty for a send that happens once. Otherwise the bridge's own word: `daily`, `weekly` or
    /// `monthly`.
    pub recurrence: String,
    /// The zone `scheduled_at` and `next_run_at` are in, so a row can be drawn without guessing
    /// from the machine's own clock.
    pub timezone: String,
    /// Which days a weekly recurrence lands on, 0 = Sunday. Empty for the other kinds.
    pub weekdays: Vec<u32>,
    /// The day a monthly recurrence lands on. 0 for the other kinds.
    pub day_of_month: u32,
    /// When the series stops, if it was given an end.
    pub end_at: Option<String>,
    /// How many times the series may run, and how many times it has.
    pub occurrence_limit: u32,
    pub occurrence_count: u32,
}

/// `GET /send/schedules` answers a page of them.
pub type SchedulePage = Rows<Schedule>;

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
    pub color: Option<i64>,
    /// `CUSTOM` and `PREDEFINED` can be put on a chat. WhatsApp keeps its own
    /// lists (`UNREAD`, `GROUPS`, ...) in the same place.
    #[serde(rename = "type")]
    pub kind: String,
}

pub type LabelList = Rows<WireLabel>;

/// One person from `GET /user/info`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UserInfo {
    pub name: String,
    /// Set for a business that WhatsApp has verified.
    pub verified_name: String,
    /// The "about" line, not a status post.
    pub status: String,
    pub picture_id: String,
    /// The number the bridge resolved, which is the only place it appears when the chat is
    /// addressed by an LID (`InfoResponse` in `domains/user/account.go`).
    pub resolved_phone: String,
}

/// `GET /user/check`: whether a number is on WhatsApp at all (`CheckResponse`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CheckResponse {
    pub is_on_whatsapp: bool,
}

/// `POST /user/presence/subscribe`: the bridge says whether the subscription was taken, and for
/// which jid (`SubscribePresenceResponse`). A `false` is a refusal, not a success.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct PresenceSubscribed {
    pub subscribed: bool,
    pub jid: String,
}

/// `GET /user/my/privacy`. There is no route that writes any of it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Privacy {
    pub group_add: String,
    pub last_seen: String,
    pub status: String,
    pub profile: String,
    pub read_receipts: String,
}

/// One row of `GET /user/my/blocklist`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Blocked {
    pub lid: String,
    pub pn: String,
    pub active: bool,
}

/// `GET /user/my/contacts`.
pub type ContactList = Rows<WireContact>;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WireContact {
    pub jid: String,
    pub name: String,
}

/// `GET /user/my/contacts/detailed`: the same rows with the contact-store names in fields of
/// their own (`domains/user/account.go`, `MyListContactsDetailedData`), so a client can tell the
/// name saved in the phone from the contact's own push name. Every one of them is `omitempty` on
/// the bridge, so a row can carry none of them.
pub type ContactDetailedList = Rows<WireContactDetailed>;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WireContactDetailed {
    pub jid: String,
    pub lid: String,
    pub full_name: String,
    pub first_name: String,
    pub push_name: String,
    pub business_name: String,
}

impl WireContactDetailed {
    /// The name a person would recognise: the one saved in their phone first, then the first name
    /// from the same place, and only then what WhatsApp itself calls the contact.
    pub fn best_name(&self) -> String {
        [&self.full_name, &self.first_name, &self.push_name, &self.business_name]
            .into_iter()
            .find(|name| !name.trim().is_empty())
            .cloned()
            .unwrap_or_default()
    }
}

/// One row of `GET /user/my/groups` (`user.GroupSummary`). `participants` is only there when the
/// request asked for it, so it is left out of this model rather than read as an empty list.
#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct GroupSummary {
    pub jid: String,
    pub name: String,
    pub participant_count: u32,
    pub created_at: String,
}

/// `GET /user/my/groups` answers a page of them.
pub type GroupSummaryPage = Rows<GroupSummary>;

/// `GET /group/info-from-link`: what a link shows before anyone joins (`GetGroupInfoFromLinkResponse`).
#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct GroupFromLink {
    pub group_id: String,
    pub name: String,
    pub topic: String,
    pub created_at: String,
    pub participant_count: u32,
    pub is_locked: bool,
    pub is_announce: bool,
    pub is_ephemeral: bool,
    pub description: String,
}

/// `GET /group/info`. Who is in the group is a question of its own.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GroupInfo {
    pub jid: String,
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
}

/// One row of `GET /group/participants`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GroupMember {
    pub jid: String,
    pub phone_number: String,
    pub lid: String,
    pub display_name: String,
    pub is_admin: bool,
    pub is_super_admin: bool,
}

/// How one person's add, removal or promotion went. The request as a whole
/// succeeds even when WhatsApp refuses everybody in it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ParticipantResult {
    pub participant: String,
    pub status: String,
    pub message: String,
}

/// A channel, as `/newsletter/info` and the directory give it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Newsletter {
    pub id: String,
    pub thread_metadata: Thread,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Thread {
    pub invite: String,
    pub name: Worded,
    pub description: Worded,
    /// A number, written as a string.
    pub subscribers_count: String,
    pub verification: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Worded {
    pub text: String,
}

#[derive(Debug, Clone, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct ChannelPost {
    pub server_id: u64,
    pub message_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub timestamp: String,
    pub views_count: u64,
    pub forwards_count: u64,
    pub reaction_counts: Option<std::collections::BTreeMap<String, u64>>,
    pub text: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ChannelPage {
    #[serde(deserialize_with = "rows")]
    pub data: Vec<ChannelPost>,
    pub next_before: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ChannelDirectory {
    #[serde(deserialize_with = "rows")]
    pub data: Vec<Newsletter>,
    pub next_cursor: String,
    pub has_more: bool,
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
    pub replied_to_id: Option<String>,
    pub quoted_body: Option<String>,
    pub forwarding_score: Option<i32>,
    pub view_once: Option<bool>,
    pub media_info: Option<MediaInfo>,
    /// The kind of file is which of these six is there. The value is a path or
    /// an object, and joney asks for the file by message id either way.
    pub image: Option<serde_json::Value>,
    pub video: Option<serde_json::Value>,
    pub video_note: Option<serde_json::Value>,
    pub audio: Option<serde_json::Value>,
    pub document: Option<serde_json::Value>,
    pub sticker: Option<serde_json::Value>,
    pub forwarded: Option<bool>,
    /// Whatever else was in there: an order, a list, an album heading.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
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
    pub file_name: Option<String>,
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
    pub chat_id: String,
    pub from: String,
    /// `delivered`, `read`, `read-self` or `played`.
    pub receipt_type: String,
    pub ids: Vec<String>,
}

/// A `chat_presence` payload.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ChatPresencePayload {
    pub chat_id: String,
    pub from: String,
    pub state: String,
    /// `audio` while a voice note is being recorded: the state still says
    /// `composing`.
    pub media: String,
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
    pub chat_id: String,
    pub jids: Vec<String>,
    /// `join`, `leave`, `promote` or `demote`.
    #[serde(rename = "type")]
    pub action: String,
}

/// A `group.info` payload.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GroupInfoPayload {
    pub chat_id: String,
    pub changes: Vec<String>,
    /// The new name, when that is what changed.
    pub name: Option<String>,
}

/// A device lifecycle payload (`device.connected`, `device.logged_out`, …).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DevicePayload {
    /// Which slot, and whose number: both come from around the payload, not
    /// from inside it.
    pub device_id: String,
    pub jid: String,
    pub reason: Option<String>,
    /// Only on a reach-out timelock: whether it is starting or over.
    pub is_active: Option<bool>,
}

/// A call payload.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CallPayload {
    pub call_id: String,
    pub from: String,
    pub group_jid: Option<String>,
    pub reason: Option<String>,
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
    /// RFC 3339. The bridge requires `timezone` beside it (`validations.ParseScheduleOptions`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_color: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_color: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub font: Option<&'a str>,
}

/// `POST /send/link`: a link and its caption (`send.LinkRequest`). The preview fields are left out
/// rather than sent empty: the bridge builds its own when it is not told what to show.
#[derive(Debug, Clone, Serialize)]
pub struct SendLinkBody<'a> {
    pub phone: &'a str,
    pub link: &'a str,
    pub caption: &'a str,
}

/// `POST /send/contact`: one contact card (`send.ContactRequest`).
#[derive(Debug, Clone, Serialize)]
pub struct SendContactBody<'a> {
    pub phone: &'a str,
    pub contact_name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact_phone: Option<&'a str>,
}

/// `POST /send/location`. The bridge takes the coordinates as strings, not numbers.
#[derive(Debug, Clone, Serialize)]
pub struct SendLocationBody<'a> {
    pub phone: &'a str,
    pub latitude: &'a str,
    pub longitude: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<&'a str>,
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
    pub timer_seconds: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryBody {
    pub count: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelBody<'a> {
    pub label_id: &'a str,
    pub labeled: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelEditBody<'a> {
    pub name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceAddBody<'a> {
    pub device_id: &'a str,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoginCodeBody<'a> {
    pub phone: &'a str,
}

#[derive(Debug, Clone, Serialize)]
pub struct PresenceSubscribeBody<'a> {
    pub phone: &'a str,
}
