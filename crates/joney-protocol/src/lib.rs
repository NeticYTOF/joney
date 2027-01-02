//! The contract between joney's daemon and joney's UI.
//!
//! The UI owns nothing but rendering and keys. It never speaks to the bridge,
//! never touches the network, and never holds a message body it did not ask
//! for. Everything it draws arrives on a local socket as one of the shapes in
//! this crate: a [`Reply`] to a [`Request`], or a [`Push`] carrying an [`Event`].
//!
//! This crate is deliberately dependency-free apart from serde. Both the daemon
//! and the UI link it, so anything heavy here would be paid for twice, and the
//! UI has a 45 MB idle budget to keep (`docs/memory.md`).
//!
//! # Wire format
//!
//! One JSON object per line, both directions, over a local socket (a Unix
//! domain socket, a named pipe on Windows). A request carries its own `id` and
//! the daemon answers with the same `id`:
//!
//! ```text
//! {"id":"7","cmd":"load_messages","chat_jid":"9198…@s.whatsapp.net","limit":50}
//! {"id":"7","ok":true,"result":{"messages":[],"has_more":false}}
//! {"event":"MessageNew","message":{…}}
//! ```
//!
//! # Timestamps
//!
//! Every timestamp on this wire is an integer of **Unix milliseconds, UTC**
//! ([`Timestamp`]). The UI formats them; the daemon never sends a string it has
//! already formatted, because the UI's clock rules (12-hour, always) live in
//! the UI.

use serde::{Deserialize, Serialize};

/// Unix milliseconds, UTC. See the module docs.
pub type Timestamp = i64;

/// The protocol revision this crate speaks.
///
/// Bumped when a field changes meaning or a command's shape changes. The UI
/// sends it in `hello` and refuses to run against a daemon that answers with a
/// different number, which is a better failure than a half-understood frame.
pub const PROTOCOL_VERSION: u32 = 2;

// ---------------------------------------------------------------------------
// Entities
// ---------------------------------------------------------------------------

/// What kind of conversation a chat is.
///
/// Derived from the JID suffix and nothing else, so it is always available even
/// for a chat the bridge has never given us a name for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatKind {
    /// `…@s.whatsapp.net` or `…@lid`: a one-to-one conversation.
    #[default]
    Dm,
    /// `…@g.us`: a group.
    Group,
    /// `…@newsletter`: a channel.
    Channel,
    /// `status@broadcast`: status posts.
    Status,
    /// Anything else the bridge hands us, kept rather than dropped.
    Broadcast,
}

impl ChatKind {
    /// Classify a JID by its suffix.
    pub fn of_jid(jid: &str) -> ChatKind {
        if jid.ends_with("@g.us") {
            ChatKind::Group
        } else if jid.ends_with("@newsletter") {
            ChatKind::Channel
        } else if jid == "status@broadcast" {
            ChatKind::Status
        } else if jid.ends_with("@s.whatsapp.net") || jid.ends_with("@lid") || jid.ends_with("@c.us") {
            ChatKind::Dm
        } else {
            ChatKind::Broadcast
        }
    }

    /// The digits of a phone JID, or the empty string for anything else.
    pub fn phone_of(jid: &str) -> &str {
        match jid.split_once('@') {
            Some((user, host)) if host.starts_with("s.whatsapp.net") || host == "c.us" => user,
            _ => "",
        }
    }
}

/// The one-line summary a chat row shows under its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewKind {
    Text,
    Image,
    Video,
    Audio,
    Voice,
    Document,
    Sticker,
    Gif,
    Location,
    Contact,
    Poll,
    System,
    Call,
}

/// A conversation as the list shows it.
///
/// `preview`, `preview_kind`, `unread_count`, `pinned`, `muted_until`, `draft`
/// and `last_read_at` are the daemon's own knowledge: the bridge does not return
/// them (`docs/bridge.md`, "what the bridge does not give us"). They are filled
/// in as the daemon learns them and stay `None`/`false` until then, which is
/// what lets the UI show "no preview yet" honestly instead of a blank that
/// looks like an empty chat.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Chat {
    pub jid: String,
    pub kind: ChatKind,
    pub name: String,
    pub last_message_at: Timestamp,
    /// Already truncated to 120 chars by the daemon. The UI never measures.
    pub preview: Option<String>,
    pub preview_kind: Option<PreviewKind>,
    pub archived: bool,
    /// Disappearing-message timer in seconds; 0 is off.
    pub ephemeral_secs: i64,
    pub labels: Vec<String>,
    /// From WhatsApp's own Unread list. Membership, not a count.
    pub unread: bool,
    /// The daemon's own count of incoming messages newer than `last_read_at`.
    /// `None` means "unknown", which the UI draws as a dot.
    pub unread_count: Option<u32>,
    /// Local-only: the bridge will accept a pin but never reports one.
    pub pinned: bool,
    /// Local-only, same reason.
    pub muted_until: Option<Timestamp>,
    pub draft: Option<String>,
    pub last_read_at: Option<Timestamp>,
}

/// The kind of a message. One variant per thing a bubble can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Text,
    Image,
    Video,
    Gif,
    Audio,
    Voice,
    Document,
    Sticker,
    Location,
    LiveLocation,
    Contact,
    Contacts,
    Poll,
    System,
    Call,
    Revoked,
}

impl MessageKind {
    /// Whether this kind carries a [`Media`] payload.
    pub fn has_media(self) -> bool {
        matches!(
            self,
            MessageKind::Image
                | MessageKind::Video
                | MessageKind::Gif
                | MessageKind::Audio
                | MessageKind::Voice
                | MessageKind::Document
                | MessageKind::Sticker
        )
    }
}

/// Where a media blob is in its life. The UI draws this; it never triggers a
/// fetch on its own (`docs/memory.md`, "media").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaState {
    /// Known to exist, bytes not fetched. The normal state of history.
    Remote,
    Downloading,
    Ready,
    Failed,
    /// WhatsApp has dropped it; it will never be downloadable.
    Expired,
}

/// A media payload's metadata, and a path once the bytes are on disk.
///
/// `local_path` is the only way the UI ever gets bytes, and it is set only when
/// `state` is [`MediaState::Ready`]. There is no "fetch this for me" in the
/// entity: a download is a command the UI sends deliberately.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Media {
    pub kind: MediaKind,
    pub mime: String,
    pub filename: Option<String>,
    pub bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub seconds: Option<u32>,
    pub state: MediaState,
    pub local_path: Option<String>,
    /// At most 32x32 RGB, and only when the daemon already had one. Never a
    /// reason to fetch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb: Option<Vec<u8>>,
}

impl Default for MediaState {
    fn default() -> Self {
        MediaState::Remote
    }
}

/// The media flavour, narrower than [`MessageKind`] because a document is not a
/// sticker even though both are files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    #[default]
    Image,
    Video,
    Gif,
    Audio,
    Voice,
    Document,
    Sticker,
}

/// One emoji on one message, by one person.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reaction {
    pub emoji: String,
    pub sender_jid: String,
    pub sender_name: String,
    pub ts: Timestamp,
}

/// A poll attached to a message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Poll {
    pub question: String,
    pub options: Vec<PollOption>,
    pub max_answers: u32,
    /// Option names this account picked.
    pub my_votes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PollOption {
    pub name: String,
    pub votes: u32,
    /// Only loaded on demand, for a poll the user opened.
    pub voters: Option<Vec<String>>,
}

/// A location or live location, as much as the bridge tells us.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Location {
    pub latitude: f64,
    pub longitude: f64,
    pub name: Option<String>,
    pub address: Option<String>,
    /// True while a live location is still being shared.
    pub live: bool,
}

/// A shared contact card.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContactCard {
    pub name: String,
    pub phone: Option<String>,
}

/// Delivery state of a message **this account sent**. Incoming messages are
/// always `Sent`, because nobody reports a receipt for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ack {
    /// Accepted by the daemon, not yet by the bridge. The optimistic row.
    Pending,
    Sent,
    Delivered,
    Read,
    Played,
}

impl Default for Ack {
    fn default() -> Self {
        Ack::Sent
    }
}

/// One message.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub chat_jid: String,
    pub sender_jid: String,
    pub sender_name: String,
    pub ts: Timestamp,
    pub from_me: bool,
    pub kind: MessageKind,
    pub text: Option<String>,
    pub reply_to: Option<String>,
    /// Quoted body, one line, daemon-truncated.
    pub reply_preview: Option<String>,
    pub media: Option<Media>,
    pub reactions: Vec<Reaction>,
    pub edited_at: Option<Timestamp>,
    /// Local-only.
    pub starred: bool,
    /// WhatsApp's forwarding score; 0 when the message was not forwarded.
    pub forwarded: i32,
    pub view_once: bool,
    pub expires_at: Option<Timestamp>,
    /// Own messages only.
    pub ack: Ack,
    pub poll: Option<Poll>,
    pub location: Option<Location>,
    pub contacts: Option<Vec<ContactCard>>,
}

impl Message {
    /// A minimal message, for the fields every kind shares.
    pub fn new(id: impl Into<String>, chat_jid: impl Into<String>, ts: Timestamp) -> Message {
        Message {
            id: id.into(),
            chat_jid: chat_jid.into(),
            sender_jid: String::new(),
            sender_name: String::new(),
            ts,
            from_me: false,
            kind: MessageKind::Text,
            text: None,
            reply_to: None,
            reply_preview: None,
            media: None,
            reactions: Vec::new(),
            edited_at: None,
            starred: false,
            forwarded: 0,
            view_once: false,
            expires_at: None,
            ack: Ack::Sent,
            poll: None,
            location: None,
            contacts: None,
        }
    }
}

/// A bridge device slot: the account list, in the spec's words.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub device_id: String,
    pub jid: String,
    pub phone: String,
    pub display_name: String,
    pub state: AccountState,
    pub is_business: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    Disconnected,
    Connecting,
    Connected,
    LoggedIn,
}

impl AccountState {
    /// Parse the bridge's own vocabulary, defaulting to `disconnected`.
    pub fn parse(s: &str) -> AccountState {
        match s {
            "connecting" => AccountState::Connecting,
            "connected" => AccountState::Connected,
            "logged_in" => AccountState::LoggedIn,
            _ => AccountState::Disconnected,
        }
    }
}

/// A pairing offer: either a QR to draw or a code to type on the phone.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Pairing {
    /// `png` is the bridge's QR image, decoded once by the daemon. `expires_in`
    /// is seconds until it is worthless.
    Qr {
        png: Vec<u8>,
        expires_in: u32,
        /// The URL it came from, so a failure can name what it tried.
        source: String,
    },
    Code {
        code: String,
        phone: String,
    },
    /// The raw string a phone scans, from a host that does not render images.
    /// The UI draws it itself, which is the whole point of keeping it a string.
    QrCode {
        code: String,
        expires_in: u32,
    },
}

/// A label, as `GET /labels` gives it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Label {
    pub id: String,
    pub name: String,
    pub color: Option<String>,
}

/// A group's members and settings, as far as the bridge exposes them.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GroupInfo {
    pub jid: String,
    pub name: String,
    pub topic: Option<String>,
    pub participant_count: u32,
    pub admin_count: u32,
    pub is_locked: bool,
    pub is_announce: bool,
    pub is_ephemeral: bool,
    pub disappearing_secs: i64,
    pub is_join_approval_required: bool,
    pub member_add_mode: Option<String>,
    pub is_parent: bool,
    pub linked_parent_jid: Option<String>,
    pub participants: Vec<GroupParticipant>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupParticipant {
    pub jid: String,
    pub name: String,
    pub is_admin: bool,
    pub is_super_admin: bool,
}

/// A contact row from `GET /user/my/contacts`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Contact {
    pub jid: String,
    pub name: String,
    pub phone: String,
}

/// What `/app/info` says the bridge can do. The daemon caches this and the UI
/// uses it to hide features the running bridge does not have, instead of
/// offering buttons that fail.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BridgeCaps {
    pub version: String,
    pub statics_require_auth: bool,
    pub max_file_size: u64,
    pub max_video_size: u64,
    pub max_image_size: u64,
    pub newsletter_management: bool,
    pub profile_about: bool,
    pub group_membership_settings: bool,
    pub poll_vote: bool,
    pub chat_mute: bool,
    pub delete_chat: bool,
    pub status_styling: bool,
}

// ---------------------------------------------------------------------------
// Commands: UI -> daemon
// ---------------------------------------------------------------------------

/// Everything the UI can ask for.
///
/// Names match `docs/ui-spec.md` section 2.2 exactly, so a UI written against
/// that document compiles against this enum without translation.
///
/// **Implemented** and **declared** are different things: `docs/roadmap.md`
/// tracks which of these the daemon actually serves today. An unimplemented
/// command is answered with [`ErrorCode::Unsupported`], never silently ignored.
#[derive(Debug, Clone, Serialize, Deserialize)]
// Asymmetric on purpose. A command is written by our own client against this spec, so a field
// nobody knows is a typo and should fail at the seam rather than be dropped and leave the
// command doing something slightly different from what was asked. An event comes from the
// other side of the world and has to tolerate a field that side adds next month.
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    // --- reading ---------------------------------------------------------
    /// The chat list, from the store, never from the network.
    ChatsList {
        /// Include archived chats. Default false.
        #[serde(default)]
        archived: bool,
    },
    /// A window of one chat's messages, newest first in the reply.
    LoadMessages {
        chat_jid: String,
        /// Message id to page from, exclusive. Omit for the newest page.
        before: Option<String>,
        limit: u32,
    },
    /// Ask the phone for older history. Answers immediately; messages arrive as
    /// a `Backlog` event.
    LoadOlder { chat_jid: String, count: u32 },
    /// One chat's row, refreshed.
    ChatGet { chat_jid: String },

    // --- sending ---------------------------------------------------------
    SendText {
        chat_jid: String,
        text: String,
        reply_to: Option<String>,
        #[serde(default)]
        mentions: Vec<String>,
        /// Echoed back in `SendQueued`/`SendResult` so the UI can reconcile its
        /// optimistic row.
        client_id: String,
    },
    SendMedia {
        chat_jid: String,
        path: String,
        kind: MediaKind,
        caption: Option<String>,
        reply_to: Option<String>,
        #[serde(default)]
        voice_note: bool,
        #[serde(default)]
        view_once: bool,
        client_id: String,
    },
    /// Create a poll. The spec's screen 10.13 needs this and section 2.2 of the
    /// spec forgot it, so it is added here rather than left to be invented.
    /// A link, with the caption it goes out with.
    ///
    /// The bridge can carry a preview title, description and thumbnail too; those are left to it
    /// rather than guessed here, because a wrong preview is worse than the one WhatsApp builds.
    SendLink { chat_jid: String, url: String, caption: String },
    /// A contact card: a name, and the number if there is one.
    SendContact { chat_jid: String, name: String, phone: Option<String> },

/// A pin in the chat: a place, with the name and address it was known by if there were any.
    SendLocation {
        chat_jid: String,
        latitude: f64,
        longitude: f64,
        name: Option<String>,
        address: Option<String>,
    },
    SendPoll {
        chat_jid: String,
        question: String,
        options: Vec<String>,
        max_answers: u32,
        client_id: String,
    },
    React { chat_jid: String, message_id: String, emoji: String },
    Unreact { chat_jid: String, message_id: String },
    Edit { chat_jid: String, message_id: String, text: String },
    /// Delete for everyone.
    Revoke { chat_jid: String, message_id: String },
    /// Delete for this device only.
    DeleteLocal { chat_jid: String, message_id: String },
    Forward { chat_jid: String, message_id: String, to_jid: Vec<String> },
    Star { chat_jid: String, message_id: String, on: bool },
    /// A text the bridge will send later.
    ///
    /// Not a send that waits: the bridge keeps the schedule, answers with its id, and nothing appears
    /// in the chat until it fires. `timezone` is an IANA name and is required beside `at`, because the
    /// bridge will not accept a scheduled send without one.
    /// Write now, send later. The same message a `SendText` carries, including the reply it
    /// answers and the people it mentions: a scheduled reply that went out as a new message would
    /// be the composer quietly losing what the person had set up.
    ScheduleSend {
        chat_jid: String,
        text: String,
        at: Timestamp,
        timezone: String,
        #[serde(default)]
        reply_to: Option<String>,
        #[serde(default)]
        mentions: Vec<String>,
    },
    /// The scheduled sends this device has, optionally by status.
    SchedulesList { status: Option<String> },
    /// Hold a scheduled send back, let it go again, or take it off the list.
    ScheduleChange { schedule_id: String, action: ScheduleAction },
    /// One message pinned inside its chat. Not the chat pin: `Pin` puts the conversation at the top
    /// of the list, and the bridge serves them on different routes.
    MessagePin { chat_jid: String, message_id: String, on: bool },

    // --- receipts and presence -------------------------------------------
    MarkRead { chat_jid: String, up_to_message_id: Option<String> },
    MarkUnread { chat_jid: String },
    MarkPlayed { chat_jid: String, message_id: String },
    Typing { chat_jid: String, state: TypingState },

    // --- chat flags -------------------------------------------------------
    Pin { chat_jid: String, on: bool },
    /// `until` is a timestamp, and `None` takes a mute off. WhatsApp knows 8
    /// hours, a week and always, so the daemon asks for the nearest that is
    /// long enough.
    Mute { chat_jid: String, until: Option<Timestamp> },
    Archive { chat_jid: String, on: bool },
    Disappearing { chat_jid: String, secs: i64 },
    /// Vote on a poll. An empty list withdraws the vote.
    PollVote {
        chat_jid: String,
        message_id: String,
        options: Vec<String>,
    },
    LabelAdd { chat_jid: String, label_id: String },
    LabelRemove { chat_jid: String, label_id: String },

    // --- media ------------------------------------------------------------
    DownloadMedia { chat_jid: String, message_id: String, want: MediaWant },

    // --- contacts, groups, labels ----------------------------------------
    PresenceSubscribe { jid: String },
    ContactList,
    ContactInfo { jid: String },
    Avatar { jid: String },
    GroupInfo { jid: String },
    GroupParticipants { jid: String },
    GroupAdd {
        jid: String,
        participants: Vec<String>,
        /// Ask WhatsApp to send the invite message instead of adding silently.
        #[serde(default)]
        send_invite: bool,
    },
    GroupRemove { jid: String, participants: Vec<String> },
    GroupPromote { jid: String, participants: Vec<String> },
    GroupDemote { jid: String, participants: Vec<String> },
    GroupSet { jid: String, field: GroupField, value: String },
    GroupInvite { jid: String },
    GroupRevokeInvite { jid: String },
    GroupJoin { link: String },
    /// What a group link shows before anyone joins it.
    GroupInfoFromLink { link: String },
    /// Take your own profile photo off. `DELETE /user/avatar`, which existed with nothing calling it.
    ProfilePhotoRemove,
    /// Every group this account is in, from the bridge rather than from the chats seen so far.
    GroupsList,
    /// The channels this account follows.
    NewslettersList,
    /// The channel live-update subscriptions this device has.
    ChannelLiveUpdates,
    /// Ask to be told about a channel's counters.
    ChannelSubscribeLiveUpdates { channel_id: String },
    /// Stop being told.
    ChannelUnsubscribeLiveUpdates { channel_id: String },
    /// The posts of a channel whose counters moved after a given server id.
    ChannelMessageUpdates { channel_id: String, after: u64, count: Option<u32> },
    /// The file behind one channel post, brought down to this machine.
    ChannelDownload { channel_id: String, server_id: u64 },
    GroupLeave { jid: String },
    GroupRequests { jid: String },
    GroupRequest { jid: String, participant: String, approve: bool },
    LabelsList,

    // --- calls ------------------------------------------------------------
    CallStart { jid: String },
    CallAnswer { call_id: String },
    CallReject { call_id: String },
    CallHangup { call_id: String },

    // --- account ----------------------------------------------------------
    AccountList,
    AccountLoginQr { device_id: String },
    AccountLoginCode { device_id: String, phone: String },
    AccountLogout { device_id: String },
    AccountReconnect { device_id: String },
    /// Remove a device slot. `DELETE /devices/{id}`: the slot goes, the phone it was paired to is
    /// unlinked by the bridge. Nothing about the account changes on this side.
    DeviceRemove { device_id: String },
    /// One device slot on its own, the same object the list holds.
    DeviceGet { device_id: String },
    /// The group's members as CSV. The bridge answers the file itself, so the daemon writes it down
    /// and the reply says where it landed, the way a channel post's file does.
    GroupExport { jid: String },
    /// The passkey challenge for a device slot, and where the pairing got to.
    DevicePasskey { device_id: String },
    /// The WebAuthn assertion the phone's passkey produced. The body is the browser's own shape, so
    /// it travels as JSON rather than as a struct this side would have to keep in step with.
    DevicePasskeyResponse { device_id: String, assertion: serde_json::Value },
    /// The pairing was confirmed on the phone.
    DevicePasskeyConfirm { device_id: String },
    /// The webhook this device's events are posted to.
    DeviceWebhook { device_id: String },
    /// A partial webhook update: only the fields present change, which is why this is JSON.
    DeviceWebhookPatch { device_id: String, patch: serde_json::Value },
    /// The proxy one device goes out through.
    DeviceProxy { device_id: String },
    /// Set it. An empty `proxy_url` puts the device back on the bridge's own proxy.
    DeviceProxySet { device_id: String, proxy_url: String },
    /// Check a proxy without saving it; with no url, check the one the device has.
    DeviceProxyCheck { device_id: String, proxy_url: Option<String> },
    /// The bridge's own counters. Never fails: see `Diagnostics`.
    Diagnostics,
    /// The account-wide online state. `POST /send/presence` with `available` or `unavailable`.
    ///
    /// A command rather than something the daemon does once at connect: turning this on stops the
    /// phone getting push notifications, so it is the user's to switch, and they have to be able to
    /// switch it back.
    PresenceSet { available: bool },
    ProfileSet { field: ProfileField, value: String },

    // --- sending the rest ------------------------------------------------
    /// Post a status. One medium or text, never both.
    SendStatus {
        kind: StatusKind,
        text: Option<String>,
        path: Option<String>,
        background: Option<String>,
        font: Option<String>,
        client_id: String,
    },
    DeleteStatus { post_id: String },

    // --- labels -----------------------------------------------------------
    LabelCreate { name: String, color: Option<String> },
    LabelRename { label_id: String, name: String, color: Option<String> },
    LabelDelete { label_id: String },

    // --- groups, the rest of what a linked device can do -------------------
    GroupCreate { name: String, participants: Vec<String> },
    GroupExportParticipants { jid: String },

    // --- channels ---------------------------------------------------------
    ChannelInfo { channel_id: String },
    ChannelCreate { name: String, description: Option<String> },
    ChannelUpdate { channel_id: String, name: Option<String>, description: Option<String> },
    ChannelFollow { channel_id: String, on: bool },
    ChannelMute { channel_id: String, on: bool },
    ChannelMessages { channel_id: String, before: Option<String>, count: Option<u32> },
    ChannelDirectory { view: Option<String>, query: Option<String>, cursor: Option<String> },

    // --- profile, privacy, blocklist ---------------------------------------
    ProfileGet,
    /// Read the account's privacy settings.
    PrivacyGet,
    /// Write one of them. The bridge cannot; the sidecar can.
    PrivacySet { field: String, value: String },
    BlocklistList,
    Block { jid: String, on: bool },

    // --- communities -------------------------------------------------------
    /// Read a community: parent, announcement group, sub-groups. There is no
    /// creation and no community-level admin on a linked device (spec 3.2).
    CommunityInfo { jid: String },
    CommunityLink { parent: String, child: String },
    CommunityUnlink { parent: String, child: String },

    // --- calls: declared, not working --------------------------------------
    /// The current call's state, for the call screen.
    CallState,

    // --- beyond the spec's 2.2, needed by its own screens -------------------
    /// Delete a chat and its history on this device (screen 8.3, Delete).
    ChatDelete { chat_jid: String },
    /// Empty a chat's history, keeping the chat.
    ChatClear { chat_jid: String },
    /// Save a draft. Local by design (spec 3.4).
    DraftSet { chat_jid: String, text: String },
    /// Is this number on WhatsApp? Screen 10.11 asks before offering a chat.
    ContactCheck { phone: String },
    BusinessProfile { jid: String },
    /// Everything the message-info overlay shows (screen 10.12).
    MessageInfo { chat_jid: String, message_id: String },
    /// Starred on this device (screen 10.22).
    StarredList { limit: u32 },
    /// Search inside one chat, over the local index.
    SearchInChat { chat_jid: String, query: String, limit: u32 },
    /// Search the local index across chats. Not a fan-out (spec 3.3, 10.6).
    SearchAll { query: String, chats: u32 },
    /// One page around a timestamp, for jump-to-date (Ctrl-J).
    LoadAround { chat_jid: String, ts: Timestamp, limit: u32 },
    /// What the store and the media cache use (screen 10.20, storage).
    StorageInfo,
    ClearCache { what: CacheKind },
    /// A group's photo, from a file path.
    GroupPhoto { jid: String, path: String },
    /// Other people's statuses: declared because WhatsApp Web has them, and
    /// answered as unsupported because a linked device is not given them.
    StatusList,
    StatusPrivacy,

    // --- daemon -----------------------------------------------------------
    /// The first thing a client says. Answers with the daemon's
    /// [`PROTOCOL_VERSION`] and its own version.
    Hello { protocol: u32 },
    /// Health of the daemon itself: the diagnostics screen's data.
    DaemonStatus,
    /// Subscribe to the push stream. The socket sends events only after this,
    /// so a client can choose to read replies only.
    Subscribe,
    /// Stop the daemon. It answers first and ends just after the answer, so whoever asked hears
    /// that it worked rather than a socket closing under them. `joney stop` is the only caller: an
    /// interface has no business sending this.
    Shutdown,
}

/// What can be done to a scheduled send that has not fired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleAction {
    Pause,
    Resume,
    Cancel,
}

impl ScheduleAction {
    /// The word the bridge's route uses.
    pub fn route(self) -> &'static str {
        match self {
            ScheduleAction::Pause => "pause",
            ScheduleAction::Resume => "resume",
            ScheduleAction::Cancel => "cancel",
        }
    }
}

impl Command {
    /// The wire name of this command, the same string that travels in `cmd`.
    pub fn name(&self) -> &'static str {
        match self {
            Command::ChatsList { .. } => "chats_list",
            Command::LoadMessages { .. } => "load_messages",
            Command::LoadOlder { .. } => "load_older",
            Command::ChatGet { .. } => "chat_get",
            Command::SendText { .. } => "send_text",
            Command::SendMedia { .. } => "send_media",
            Command::SendLink { .. } => "send_link",
            Command::SendContact { .. } => "send_contact",
            Command::SendLocation { .. } => "send_location",
            Command::SendPoll { .. } => "send_poll",
            Command::React { .. } => "react",
            Command::Unreact { .. } => "unreact",
            Command::Edit { .. } => "edit",
            Command::Revoke { .. } => "revoke",
            Command::DeleteLocal { .. } => "delete_local",
            Command::Forward { .. } => "forward",
            Command::Star { .. } => "star",
            Command::MessagePin { .. } => "message_pin",
            Command::ScheduleSend { .. } => "schedule_send",
            Command::SchedulesList { .. } => "schedules_list",
            Command::ScheduleChange { .. } => "schedule_change",
            Command::MarkRead { .. } => "mark_read",
            Command::MarkUnread { .. } => "mark_unread",
            Command::MarkPlayed { .. } => "mark_played",
            Command::Typing { .. } => "typing",
            Command::Pin { .. } => "pin",
            Command::Mute { .. } => "mute",
            Command::Archive { .. } => "archive",
            Command::Disappearing { .. } => "disappearing",
            Command::PollVote { .. } => "poll_vote",
            Command::LabelAdd { .. } => "label_add",
            Command::LabelRemove { .. } => "label_remove",
            Command::DownloadMedia { .. } => "download_media",
            Command::PresenceSubscribe { .. } => "presence_subscribe",
            Command::ContactList => "contact_list",
            Command::ContactInfo { .. } => "contact_info",
            Command::Avatar { .. } => "avatar",
            Command::GroupInfo { .. } => "group_info",
            Command::GroupParticipants { .. } => "group_participants",
            Command::GroupAdd { .. } => "group_add",
            Command::GroupRemove { .. } => "group_remove",
            Command::GroupPromote { .. } => "group_promote",
            Command::GroupDemote { .. } => "group_demote",
            Command::GroupSet { .. } => "group_set",
            Command::GroupInvite { .. } => "group_invite",
            Command::GroupRevokeInvite { .. } => "group_revoke_invite",
            Command::GroupJoin { .. } => "group_join",
            Command::GroupInfoFromLink { .. } => "group_info_from_link",
            Command::ProfilePhotoRemove => "profile_photo_remove",
            Command::GroupsList => "groups_list",
            Command::NewslettersList => "newsletters_list",
            Command::ChannelLiveUpdates => "channel_live_updates",
            Command::ChannelSubscribeLiveUpdates { .. } => "channel_subscribe_live_updates",
            Command::ChannelUnsubscribeLiveUpdates { .. } => "channel_unsubscribe_live_updates",
            Command::ChannelMessageUpdates { .. } => "channel_message_updates",
            Command::ChannelDownload { .. } => "channel_download",
            Command::GroupLeave { .. } => "group_leave",
            Command::GroupRequests { .. } => "group_requests",
            Command::GroupRequest { .. } => "group_request",
            Command::LabelsList => "labels_list",
            Command::ChannelInfo { .. } => "channel_info",
            Command::ChannelCreate { .. } => "channel_create",
            Command::ChannelUpdate { .. } => "channel_update",
            Command::ChannelFollow { .. } => "channel_follow",
            Command::ChannelMute { .. } => "channel_mute",
            Command::ChannelMessages { .. } => "channel_messages",
            Command::ChannelDirectory { .. } => "channel_directory",
            Command::CallStart { .. } => "call_start",
            Command::CallAnswer { .. } => "call_answer",
            Command::CallReject { .. } => "call_reject",
            Command::CallHangup { .. } => "call_hangup",
            Command::AccountList => "account_list",
            Command::AccountLoginQr { .. } => "account_login_qr",
            Command::AccountLoginCode { .. } => "account_login_code",
            Command::AccountLogout { .. } => "account_logout",
            Command::AccountReconnect { .. } => "account_reconnect",
            Command::DeviceRemove { .. } => "device_remove",
            Command::Diagnostics => "diagnostics",
            Command::DeviceGet { .. } => "device_get",
            Command::GroupExport { .. } => "group_export",
            Command::DevicePasskey { .. } => "device_passkey",
            Command::DevicePasskeyResponse { .. } => "device_passkey_response",
            Command::DevicePasskeyConfirm { .. } => "device_passkey_confirm",
            Command::DeviceWebhook { .. } => "device_webhook",
            Command::DeviceWebhookPatch { .. } => "device_webhook_patch",
            Command::DeviceProxy { .. } => "device_proxy",
            Command::DeviceProxySet { .. } => "device_proxy_set",
            Command::DeviceProxyCheck { .. } => "device_proxy_check",
            Command::PresenceSet { .. } => "presence_set",
            Command::ProfileSet { .. } => "profile_set",
            Command::SendStatus { .. } => "send_status",
            Command::DeleteStatus { .. } => "delete_status",
            Command::LabelCreate { .. } => "label_create",
            Command::LabelRename { .. } => "label_rename",
            Command::LabelDelete { .. } => "label_delete",
            Command::GroupCreate { .. } => "group_create",
            Command::GroupExportParticipants { .. } => "group_export_participants",
            Command::ProfileGet => "profile_get",
            Command::PrivacyGet => "privacy_get",
            Command::PrivacySet { .. } => "privacy_set",
            Command::BlocklistList => "blocklist_list",
            Command::Block { .. } => "block",
            Command::CommunityInfo { .. } => "community_info",
            Command::CommunityLink { .. } => "community_link",
            Command::CommunityUnlink { .. } => "community_unlink",
            Command::CallState => "call_state",
            Command::ChatDelete { .. } => "chat_delete",
            Command::ChatClear { .. } => "chat_clear",
            Command::DraftSet { .. } => "draft_set",
            Command::ContactCheck { .. } => "contact_check",
            Command::BusinessProfile { .. } => "business_profile",
            Command::MessageInfo { .. } => "message_info",
            Command::StarredList { .. } => "starred_list",
            Command::SearchInChat { .. } => "search_in_chat",
            Command::SearchAll { .. } => "search_all",
            Command::LoadAround { .. } => "load_around",
            Command::StorageInfo => "storage_info",
            Command::ClearCache { .. } => "clear_cache",
            Command::GroupPhoto { .. } => "group_photo",
            Command::StatusList => "status_list",
            Command::StatusPrivacy => "status_privacy",
            Command::Hello { .. } => "hello",
            Command::DaemonStatus => "daemon_status",
            Command::Subscribe => "subscribe",
            Command::Shutdown => "shutdown",
        }
    }
}

/// What a cache clear should remove. Only ever decoded or downloaded files;
/// never the message store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheKind {
    Media,
    Avatars,
    Decoded,
    All,
}

/// One message's history, for the message-info overlay.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageInfo {
    pub message: Message,
    pub ack: Ack,
    pub starred: bool,
    pub edited_at: Option<Timestamp>,
    /// Newest first: what the message used to say, and when it changed.
    pub edits: Vec<EditEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditEntry {
    pub old_text: String,
    pub at: Timestamp,
}

/// One search hit, with enough context to draw a result row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub chat_jid: String,
    pub chat_name: String,
    pub message: Message,
}

/// What the store and the caches are using.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StorageInfo {
    pub db_bytes: u64,
    pub media_bytes: u64,
    pub media_files: u64,
    /// The cap the media cache is kept under. A screen showing "512 MB of 2 GB" needs both numbers,
    /// and a cap the interface cannot see is one nobody can explain when the cache stops growing.
    pub media_cache_bytes: u64,
    pub messages: u64,
    pub chats: u64,
}

/// What the bridge says about itself, and which of it this bridge does not serve.
///
/// `GET /metrics` and `GET /app/metrics` are operations routes: a bridge built without them answers
/// 404, and that is not a failure. It means this bridge does not serve them, so each half is `None`
/// and `missing` names it. A diagnostics screen that refuses to open when half of it is absent is
/// useless exactly when a person wants it, so this command has no error path.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Diagnostics {
    pub metrics: Option<serde_json::Value>,
    pub app_metrics: Option<serde_json::Value>,
    pub missing: Vec<String>,
}

/// The linked account's own profile.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Profile {
    pub jid: String,
    pub phone: String,
    pub name: String,
    pub about: String,
    pub is_business: bool,
}

/// Privacy settings, in the transport's own words ("contacts", "everyone",
/// "nobody") rather than an enum of ours, because a wrong mapping silently
/// sets the wrong thing.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PrivacySettings {
    pub last_seen: String,
    pub profile_photo: String,
    pub about: String,
    pub status: String,
    pub read_receipts: String,
    pub group_add: String,
    /// False when the transport can only read these.
    pub writable: bool,
}

/// A community, read-only.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CommunityInfo {
    pub jid: String,
    pub name: String,
    pub is_parent: bool,
    pub parent_jid: Option<String>,
    pub announcement_jid: Option<String>,
    pub subgroups: Vec<GroupLink>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupLink {
    pub jid: String,
    pub name: String,
}

/// A channel's metadata.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub subscribers: u64,
    pub verified: bool,
    pub invite: Option<String>,
}

/// One page of a channel's posts. A post is numbered by the channel, and
/// `next_before` is that number, not a message id.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelPosts {
    pub posts: Vec<ChannelPost>,
    pub next_before: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelPost {
    pub message_id: String,
    pub ts: Timestamp,
    pub kind: String,
    pub text: String,
    /// Zero unless this account runs the channel.
    pub views: u64,
    pub forwards: u64,
    pub reactions: Vec<(String, u64)>,
}

/// Channels found by name.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelList {
    pub channels: Vec<ChannelInfo>,
    pub next_cursor: Option<String>,
}

/// What a cache clear got back.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Cleared {
    pub files: u64,
    pub bytes: u64,
}

/// Which size of media to fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaWant {
    Thumb,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TypingState {
    Start,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupField {
    Name,
    Topic,
    Photo,
    Locked,
    Announce,
    MemberAddMode,
    JoinApproval,
    Disappearing,
}

/// What a status post carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusKind {
    Text,
    Image,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileField {
    Pushname,
    About,
    Photo,
}

// ---------------------------------------------------------------------------
// Results: daemon -> UI, in reply to one command
// ---------------------------------------------------------------------------

/// What `load_messages` answers with. The messages are newest-first, because
/// that is the order the bridge returns and the order a chat opens in; the UI
/// reverses for display.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MessagePage {
    /// The chat this page is for.
    ///
    /// A reply is matched to its request by the command's name, not by the request's id, so
    /// nothing else in this reply says which conversation the answer belongs to - and an empty
    /// page for one chat was indistinguishable from an empty page for another, which reset the
    /// loading state of whichever chat happened to be open.
    #[serde(default)]
    pub chat_jid: String,
    pub messages: Vec<Message>,
    /// True when the daemon has more older messages in its store.
    pub has_more: bool,
    /// True when the answer came from disk without touching the network.
    pub from_store: bool,
}

/// The chat list reply.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatList {
    pub chats: Vec<Chat>,
}

/// The daemon's own view of itself, for the diagnostics screen.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub version: String,
    pub bridge_url: String,
    pub bridge_reachable: bool,
    pub bridge_version: String,
    pub socket: String,
    pub accounts: Vec<Account>,
    /// `None` when the store would not answer. A health reply has to say something even when the
    /// store is ill, so these are optional rather than zero: zero on this screen reads as a daemon
    /// holding no history, which is the most alarming thing it could say
    /// (`docs/plan-zero-means-unknown.md`).
    pub messages_stored: Option<u64>,
    pub chats_stored: Option<u64>,
    pub ws_connected: bool,
    pub ws_reconnects: u64,
    pub last_frame_at: Option<Timestamp>,
    pub events_since_start: u64,
}

// ---------------------------------------------------------------------------
// Events: daemon -> UI, unsolicited
// ---------------------------------------------------------------------------

/// Tells `null` apart from not being there at all. Without it "no longer muted"
/// arrives as "nothing about muting changed".
fn said<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// Which of the four channel things happened.
///
/// The bridge reports four - a post, a follow, an unfollow, a mute change - and the
/// daemon sends one event carrying this, so the interface switches on one name and
/// reads which it was. The bridge gives the channel's jid and nothing else, so this
/// is everything the event can say beyond which channel it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewsletterKind {
    /// A live counter update for a post: something new in the channel.
    Message,
    /// We started following the channel.
    Joined,
    /// We stopped following the channel.
    Left,
    /// The channel's mute setting changed, in either direction.
    Mute,
}

/// Everything the daemon pushes.
///
/// The names are the spec's, and the UI switches on them. An event the daemon
/// cannot produce yet is simply never sent; nothing in this enum is sent as a
/// placeholder.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "PascalCase")]
pub enum Event {
    MessageNew {
        message: Message,
    },
    MessageEdit {
        id: String,
        chat_jid: String,
        text: String,
        edited_at: Timestamp,
    },
    MessageRevoked {
        id: String,
        chat_jid: String,
    },
    MessageDeleted {
        id: String,
        chat_jid: String,
    },
    ReactionChanged {
        message_id: String,
        chat_jid: String,
        reactions: Vec<Reaction>,
    },
    /// Somebody voted, or the choices changed.
    PollChanged {
        message_id: String,
        chat_jid: String,
        poll: Poll,
    },
    Receipt {
        message_ids: Vec<String>,
        chat_jid: String,
        kind: Ack,
        from_jid: String,
    },
    ChatUpsert {
        chat: Chat,
    },
    ChatRemoved {
        jid: String,
    },
    ChatFlagChanged {
        jid: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        archived: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pinned: Option<bool>,
        #[serde(default, deserialize_with = "said", skip_serializing_if = "Option::is_none")]
        muted_until: Option<Option<Timestamp>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        unread: Option<bool>,
        #[serde(default, deserialize_with = "said", skip_serializing_if = "Option::is_none")]
        unread_count: Option<Option<u32>>,
    },
    Presence {
        jid: String,
        state: PresenceState,
        last_seen: Option<Timestamp>,
    },
    ChatPresence {
        jid: String,
        state: ChatPresenceState,
    },
    GroupParticipantsChanged {
        group_jid: String,
        added: Vec<String>,
        removed: Vec<String>,
        promoted: Vec<String>,
        demoted: Vec<String>,
    },
    GroupInfoChanged {
        group_jid: String,
        fields: Vec<String>,
    },
    LabelChanged {
        labels: Vec<Label>,
    },
    NewsletterUpdate {
        jid: String,
        kind: NewsletterKind,
    },
    CallOffer {
        call_id: String,
        from_jid: String,
        group_jid: Option<String>,
    },
    CallState {
        call_id: String,
        state: String,
    },
    AccountState {
        account: Account,
    },
    SendQueued {
        client_id: String,
        chat_jid: String,
    },
    SendResult {
        client_id: String,
        ok: bool,
        message_id: Option<String>,
        error: Option<String>,
    },
    MediaProgress {
        message_id: String,
        chat_jid: String,
        percent: u8,
    },
    MediaReady {
        message_id: String,
        chat_jid: String,
        media: Media,
    },
    /// Older messages arrived for a chat the UI has open.
    Backlog {
        chat_jid: String,
        count: u32,
    },
    /// The bridge connection came up, went down, or is retrying. The UI's
    /// banner reads this and nothing else.
    BridgeState {
        state: BridgeConnState,
        /// Human line for the banner, e.g. "retrying in 4s".
        detail: Option<String>,
    },
    /// How many sends are waiting on the transport. The status bar's right
    /// slot shows it when it is not zero.
    QueueDepth {
        depth: u32,
    },
    /// A one-line announcement for the status bar or a toast.
    Notice {
        level: NoticeLevel,
        text: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenceState {
    Available,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatPresenceState {
    Typing,
    Recording,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BridgeConnState {
    Ok,
    Offline,
    Reconnecting,
    LoggedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warn,
    Error,
}

// ---------------------------------------------------------------------------
// Envelopes
// ---------------------------------------------------------------------------

/// One request from the UI. `id` is the client's own, echoed in the reply.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    #[serde(flatten)]
    pub command: Command,
}

/// One scheduled send, as the bridge keeps it.
///
/// The two stamps stay strings: they are the bridge's own clock in RFC3339, and parsing them here
/// would be a second opinion about a time the bridge already decided.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Schedule {
    pub id: String,
    pub message_type: String,
    pub phone: String,
    pub summary: String,
    pub status: String,
    pub scheduled_at: String,
    pub next_run_at: String,
    pub last_error: String,
    /// Empty when the send happens once. Otherwise `daily`, `weekly` or `monthly` - the bridge's
    /// own words, because a screen that says "every Monday" is reading these three fields and not
    /// inventing a schedule of its own.
    pub recurrence: String,
    /// The zone `scheduled_at` and `next_run_at` are in. Without it a row can only be drawn in
    /// whatever zone the machine happens to be in, which is wrong for a send somebody scheduled
    /// from a phone somewhere else.
    pub timezone: String,
    /// The days a weekly recurrence lands on, 0 = Sunday. Empty for every other kind.
    pub weekdays: Vec<u32>,
    /// The day a monthly recurrence lands on. 0 for every other kind.
    pub day_of_month: u32,
    /// When the series stops, if it was given an end.
    pub end_at: Option<String>,
    /// How many times the series may run, and how many times it has. A series that has run its
    /// limit is finished even though `status` still says active until the bridge says otherwise.
    pub occurrence_limit: u32,
    pub occurrence_count: u32,
}

/// A channel with live updates on.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelSubscription {
    pub channel_id: String,
    pub duration_seconds: u32,
    pub expires_at: String,
    pub renewed_at: String,
    pub last_error: String,
}

/// A group, as the groups list draws it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GroupSummary {
    pub jid: String,
    pub name: String,
    pub participant_count: u32,
}

/// What the daemon can say about one person.
///
/// Only the jid is a promise. An address book knows a name, the bridge knows a name, and neither
/// has an about or a business badge for everybody, so those are absent rather than empty.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContactInfo {
    pub jid: String,
    pub name: Option<String>,
    pub phone: Option<String>,
    pub about: Option<String>,
    pub is_business: Option<bool>,
}

/// A group's invite link.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GroupInvite {
    pub link: String,
}

/// How many local rows a clear took out. The chat stays; only its messages go.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatCleared {
    pub cleared: u64,
}

/// A status that was posted: the bridge's id for it, which is what deletes it later.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StatusPosted {
    pub post_id: String,
}

/// A channel post's file, where it landed here.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelFile {
    pub path: String,
    pub size: u64,
}

/// A scheduled send the bridge accepted: the schedule, not a message.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScheduleSent {
    pub schedule_id: String,
    pub scheduled_at: String,
    pub next_run_at: String,
    /// The time the client asked for, in milliseconds, echoed so a screen can redraw the row it
    /// drew optimistically without trusting its own clock again.
    pub at: i64,
}

/// Whether a number is on WhatsApp. The only thing the bridge answers, so the only thing here.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct PhoneCheck {
    pub is_on_whatsapp: bool,
}

/// One linked device, as the bridge describes it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub phone_number: Option<String>,
    pub display_name: Option<String>,
    /// The bridge's own word for the connection state.
    pub state: String,
    pub jid: Option<String>,
    /// RFC3339 from the bridge's clock.
    pub created_at: String,
}

/// What the passkey response and confirm routes answer: the device, and nothing else.
///
/// The next step is not in this answer - `ui/rest/device.go` returns `{"device_id": ...}` and the
/// bridge broadcasts the confirmation as an event. A client that wants the next step asks
/// `device_passkey` again.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceAck {
    pub device_id: String,
}

/// A passkey step the bridge wants the user to take.
///
/// `challenge` stays JSON on purpose: it is a WebAuthn public-key request, the platform
/// authenticator consumes it verbatim, and nothing on this side has any business reading inside it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PasskeyChallenge {
    /// `none`, `awaiting_response` or `awaiting_confirmation`.
    pub status: String,
    pub code: Option<String>,
    pub skip_handoff_ux: bool,
    pub challenge: Option<serde_json::Value>,
}

/// A device's webhook as `ui/rest/device.go` answers it.
///
/// The credentials are write-only on every management route: the handler answers `_set` flags, not
/// the secret and not the headers. That is the shape here, and it is why the flags are booleans
/// rather than the values the storage model holds.
///
/// **Every field is named one thing here and another on the wire, and the `alias` is the whole
/// reason that works.** The bridge sends `webhook_url`, `webhook_secret_set`,
/// `webhook_headers_set`, `webhook_events` and `webhook_insecure_skip_verify`
/// (`webhookFields` in `ui/rest/device.go`); the fields are `url`, `secret_set`, `headers_set`,
/// `events` and `insecure_skip_verify` because the `webhook_` prefix says nothing once the type
/// is called `WebhookConfig`. Remove the aliases to make the names "match" and every field
/// deserialises to its default - an empty url, three `false` flags - with no error anywhere, and
/// the webhook settings screen goes blank while the bridge is answering perfectly. A tidy-up that
/// deletes an alias as redundant is exactly the change that does it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebhookConfig {
    #[serde(alias = "webhook_url")]
    pub url: String,
    #[serde(alias = "webhook_secret_set")]
    pub secret_set: bool,
    #[serde(alias = "webhook_headers_set")]
    pub headers_set: bool,
    #[serde(alias = "webhook_events")]
    pub events: String,
    #[serde(alias = "webhook_insecure_skip_verify")]
    pub insecure_skip_verify: bool,
}

/// Which proxy a device uses, and which one the connection actually took.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeviceProxy {
    pub device_id: String,
    /// The device's own proxy; empty means it uses the global one.
    pub proxy_url: String,
    /// What the connection uses: the device's, else the global one, else empty for direct.
    pub effective_proxy_url: String,
    /// True when a connected device was reconnected to apply a change.
    pub reconnected: bool,
}

/// Whether WhatsApp Web could be reached through a proxy.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProxyCheck {
    pub proxy_url: String,
    pub reachable: bool,
    pub status_code: Option<i64>,
    pub latency_ms: i64,
    pub error: Option<String>,
}

/// What WhatsApp shows on a business account's card.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BusinessProfile {
    pub jid: String,
    pub email: String,
    pub address: String,
    pub categories: Vec<BusinessCategory>,
    /// The bridge's own key/value options, passed through: they are labels it chose, not ours.
    pub profile_options: std::collections::BTreeMap<String, String>,
    #[serde(alias = "business_hours_timezone")]
    pub hours_timezone: String,
    #[serde(alias = "business_hours")]
    pub hours: Vec<BusinessHours>,
}

/// One of a business's categories.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BusinessCategory {
    pub id: String,
    pub name: String,
}

/// One row of a business's opening hours.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BusinessHours {
    pub day_of_week: String,
    /// `open`, `close` or `appointment_only`, in the bridge's own words.
    pub mode: String,
    pub open_time: String,
    pub close_time: String,
}

/// The daemon's answer to one request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reply {
    pub id: String,
    /// Echoes the command that was answered, so a client never has to guess
    /// which shape came back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<String>,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<CommandError>,
}

impl Reply {
    /// A successful reply carrying a serialisable payload.
    pub fn ok(id: impl Into<String>, value: impl Serialize) -> Reply {
        Reply {
            id: id.into(),
            cmd: None,
            ok: true,
            result: serde_json::to_value(value).ok(),
            error: None,
        }
    }

    /// A successful reply with nothing to say.
    pub fn ok_empty(id: impl Into<String>) -> Reply {
        Reply {
            id: id.into(),
            cmd: None,
            ok: true,
            result: None,
            error: None,
        }
    }

    /// A failed reply.
    pub fn err(id: impl Into<String>, code: ErrorCode, message: impl Into<String>) -> Reply {
        Reply {
            id: id.into(),
            cmd: None,
            ok: false,
            result: None,
            error: Some(CommandError {
                code,
                message: message.into(),
            }),
        }
    }
}

/// A command that failed, with a code the UI can act on and a sentence a person
/// can read. Both are required: a code alone cannot be shown, a message alone
/// cannot be switched on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandError {
    pub code: ErrorCode,
    pub message: String,
}

/// Why a command failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    /// The daemon knows the command and has not built it yet.
    Unsupported,
    NotFound,
    /// The bridge could not be reached.
    BridgeUnavailable,
    /// The bridge answered, with an error.
    BridgeError,
    /// The account needs pairing or has been logged out.
    NotPaired,
    /// WhatsApp's own send pacing.
    RateLimited,
    /// The local store failed.
    Store,
    Io,
    Timeout,
    /// Not implemented for this kind of chat.
    WrongChatKind,
}

/// One push. Everything unsolicited goes through here.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Push {
    pub event: Event,
}

impl Push {
    pub fn new(event: Event) -> Push {
        Push { event }
    }
}

// ---------------------------------------------------------------------------
// Helpers shared by both halves
// ---------------------------------------------------------------------------

/// Truncate a body to one line of at most `max` characters, for previews and
/// quoted replies.
///
/// This lives here rather than in the UI because the daemon owes the UI
/// pre-truncated strings (spec section 2.3): the list must never measure and
/// slice on every frame.
pub fn one_line(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(max.min(text.len()));
    let mut count = 0;
    for ch in text.chars() {
        if ch == '\n' || ch == '\r' {
            if !out.ends_with(' ') {
                out.push(' ');
            }
            continue;
        }
        if count == max {
            out.push('…');
            break;
        }
        out.push(ch);
        count += 1;
    }
    out.trim_end().to_string()
}

/// What a message is, from whatever the bridge said about it.
///
/// Two sources answer this and they must not disagree. A row from the REST message list carries a
/// `media_type` string - `"image"`, `"video_note"`, `"ptt"`, `"poll"` - which doubles as the kind.
/// A live payload carries no kind at all: only `media_info`, with a mime type and two flags
/// (`docs/bridge-review.md`, chunk 4). One function answers both, so a message cannot arrive as a
/// picture and become a text when it is refetched.
///
/// `None` means nothing said what this is. It does not mean text - the caller decides what to do
/// with a message that has no kind, and both callers currently fall back to `Text`.
pub fn kind_of_message(
    media_type: Option<&str>,
    mime: Option<&str>,
    ptt: Option<bool>,
    gif_playback: Option<bool>,
) -> Option<MessageKind> {
    if let Some(kind) = media_type.and_then(media_type_kind) {
        return Some(kind);
    }
    mime_kind(mime, ptt, gif_playback)
}

/// The bridge's `media_type` vocabulary, as a kind. `None` for a value it does not use, so the
/// mime type gets its say rather than being overruled by a string nobody recognises.
fn media_type_kind(media_type: &str) -> Option<MessageKind> {
    match media_type.to_ascii_lowercase().as_str() {
        "image" => Some(MessageKind::Image),
        "video" | "video_note" => Some(MessageKind::Video),
        "audio" => Some(MessageKind::Audio),
        "ptt" | "voice" => Some(MessageKind::Voice),
        "document" => Some(MessageKind::Document),
        "sticker" => Some(MessageKind::Sticker),
        "location" => Some(MessageKind::Location),
        "live_location" => Some(MessageKind::LiveLocation),
        "contact" => Some(MessageKind::Contact),
        "contacts" => Some(MessageKind::Contacts),
        "poll" => Some(MessageKind::Poll),
        "call" => Some(MessageKind::Call),
        "revoked" => Some(MessageKind::Revoked),
        "text" => Some(MessageKind::Text),
        _ => None,
    }
}

/// The kind of a piece of media, from the only field a live payload has for it.
///
/// A mime type is a weak signal - `image/webp` is how WhatsApp sends a sticker and also how it
/// sends a webp photo - and it is still better than the text message that arrives without it.
fn mime_kind(mime: Option<&str>, ptt: Option<bool>, gif_playback: Option<bool>) -> Option<MessageKind> {
    let mime = mime?.trim().to_ascii_lowercase();
    if mime.is_empty() {
        return None;
    }
    if mime == "image/webp" {
        return Some(MessageKind::Sticker);
    }
    if mime.starts_with("image/") {
        return Some(MessageKind::Image);
    }
    if mime.starts_with("video/") {
        return Some(if gif_playback == Some(true) {
            MessageKind::Gif
        } else {
            MessageKind::Video
        });
    }
    if mime.starts_with("audio/") {
        return Some(if ptt == Some(true) {
            MessageKind::Voice
        } else {
            MessageKind::Audio
        });
    }
    // Anything else with a mime type and a file behind it is a file: WhatsApp documents carry
    // application/pdf, text/csv, application/zip and so on.
    Some(MessageKind::Document)
}

/// A message kind from the bridge's `media_type` string alone, for the REST message rows.
pub fn kind_from_media_type(media_type: Option<&str>) -> MessageKind {
    kind_of_message(media_type, None, None, None).unwrap_or(MessageKind::Text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The variant's own name, for a message that says which one failed.
    fn code_as_name(code: ErrorCode) -> &'static str {
        match code {
            ErrorCode::BadRequest => "BadRequest",
            ErrorCode::Unsupported => "Unsupported",
            ErrorCode::NotFound => "NotFound",
            ErrorCode::BridgeUnavailable => "BridgeUnavailable",
            ErrorCode::BridgeError => "BridgeError",
            ErrorCode::NotPaired => "NotPaired",
            ErrorCode::RateLimited => "RateLimited",
            ErrorCode::Store => "Store",
            ErrorCode::Io => "Io",
            ErrorCode::Timeout => "Timeout",
            ErrorCode::WrongChatKind => "WrongChatKind",
        }
    }

    /// The same message, through both paths: a row from the REST list and a live payload. They
    /// have to agree, or a message changes what it is when it is refetched.
    #[test]
    fn a_live_payload_and_a_refetched_row_agree() {
        let cases: &[(Option<&str>, Option<&str>, Option<bool>, Option<bool>, MessageKind)] = &[
            (Some("image"), Some("image/jpeg"), None, None, MessageKind::Image),
            (Some("video"), Some("video/mp4"), None, None, MessageKind::Video),
            (Some("video_note"), Some("video/mp4"), None, None, MessageKind::Video),
            (Some("audio"), Some("audio/ogg"), None, None, MessageKind::Audio),
            (Some("ptt"), Some("audio/ogg"), Some(true), None, MessageKind::Voice),
            (Some("document"), Some("application/pdf"), None, None, MessageKind::Document),
            (Some("sticker"), Some("image/webp"), None, None, MessageKind::Sticker),
        ];
        for (media_type, mime, ptt, gif, want) in cases {
            let from_row = kind_from_media_type(*media_type);
            let from_live = kind_of_message(None, *mime, *ptt, *gif).unwrap_or(MessageKind::Text);
            assert_eq!(from_row, *want, "the row path for {media_type:?}");
            assert_eq!(from_live, *want, "the live path for {mime:?}");
            assert_eq!(from_row, from_live, "{media_type:?} and {mime:?} disagree");
        }
    }

    /// A mime type on its own is enough, and none at all says nothing rather than "document".
    #[test]
    fn a_mime_type_is_enough_and_a_missing_one_is_not_a_document() {
        assert_eq!(kind_of_message(None, Some("IMAGE/PNG"), None, None), Some(MessageKind::Image));
        assert_eq!(kind_of_message(None, Some("video/mp4"), None, Some(true)), Some(MessageKind::Gif));
        assert_eq!(kind_of_message(None, Some("audio/mpeg"), None, None), Some(MessageKind::Audio));
        assert_eq!(kind_of_message(None, None, None, None), None);
        assert_eq!(kind_of_message(None, Some(""), None, None), None);
        assert_eq!(kind_of_message(None, Some("   "), None, None), None);
    }

    /// The row's string wins when it is one the bridge uses, and an unknown one does not overrule
    /// the mime type.
    #[test]
    fn the_row_string_is_believed_over_the_mime_type() {
        assert_eq!(kind_of_message(Some("sticker"), Some("image/jpeg"), None, None), Some(MessageKind::Sticker));
        assert_eq!(kind_of_message(Some("text"), Some("image/jpeg"), None, None), Some(MessageKind::Text));
        assert_eq!(kind_of_message(Some("nonsense"), Some("image/jpeg"), None, None), Some(MessageKind::Image));
        assert_eq!(kind_of_message(Some("nonsense"), None, None, None), None);
    }

    #[test]
    fn jid_kinds() {
        assert_eq!(ChatKind::of_jid("919812345678@s.whatsapp.net"), ChatKind::Dm);
        assert_eq!(ChatKind::of_jid("120363012345678901@g.us"), ChatKind::Group);
        assert_eq!(ChatKind::of_jid("120363012345678901@newsletter"), ChatKind::Channel);
        assert_eq!(ChatKind::of_jid("status@broadcast"), ChatKind::Status);
        assert_eq!(ChatKind::of_jid("251556368777322@lid"), ChatKind::Dm);
        assert_eq!(ChatKind::of_jid("weird@something"), ChatKind::Broadcast);
    }

    #[test]
    fn phone_only_for_phone_jids() {
        assert_eq!(ChatKind::phone_of("919812345678@s.whatsapp.net"), "919812345678");
        assert_eq!(ChatKind::phone_of("251556368777322@lid"), "");
    }

    #[test]
    fn request_flattens_its_command() {
        let raw = r#"{"id":"7","cmd":"load_messages","chat_jid":"a@s.whatsapp.net","limit":50}"#;
        let req: Request = serde_json::from_str(raw).unwrap();
        assert_eq!(req.id, "7");
        match req.command {
            Command::LoadMessages { chat_jid, before, limit } => {
                assert_eq!(chat_jid, "a@s.whatsapp.net");
                assert!(before.is_none());
                assert_eq!(limit, 50);
            }
            other => panic!("wrong command: {other:?}"),
        }
    }

    /// The request's own `id` and the command's fields share one JSON object, so a command field
    /// called `id` is two keys with one name in it. serde writes both and one wins: the reply goes
    /// out against the wrong id, or the command names the wrong schedule, and both sides look
    /// right. Twelve commands carried `id` until it was renamed to say what it names.
    #[test]
    fn a_command_names_its_target_and_leaves_the_request_id_alone() {
        let raw = r#"{"id":"7","cmd":"schedule_change","schedule_id":"S1","action":"pause"}"#;
        let req: Request = serde_json::from_str(raw).unwrap();
        assert_eq!(req.id, "7");
        let s = serde_json::to_string(&req).unwrap();
        assert_eq!(s.matches("\"id\"").count(), 1, "one id key in the object, not two: {s}");
        assert!(s.contains(r#""id":"7""#), "{s}");
        assert!(s.contains(r#""schedule_id":"S1""#), "{s}");
        assert!(s.contains(r#""cmd":"schedule_change""#), "{s}");
        let back: Request = serde_json::from_str(&s).unwrap();
        match back.command {
            Command::ScheduleChange { schedule_id, .. } => assert_eq!(schedule_id, "S1"),
            other => panic!("wrong command: {other:?}"),
        }
    }

    #[test]
    fn send_text_round_trips_with_defaults() {
        let raw = r#"{"id":"1","cmd":"send_text","chat_jid":"a@s.whatsapp.net","text":"hi","reply_to":null,"client_id":"c1"}"#;
        let req: Request = serde_json::from_str(raw).unwrap();
        let back = serde_json::to_string(&req).unwrap();
        let again: Request = serde_json::from_str(&back).unwrap();
        assert!(matches!(again.command, Command::SendText { .. }));
    }

    #[test]
    fn events_use_the_spec_names() {
        let p = Push::new(Event::ChatRemoved { jid: "x".into() });
        let s = serde_json::to_string(&p).unwrap();
        assert!(s.contains(r#""event":"ChatRemoved""#), "{s}");
        let m = Push::new(Event::MessageRevoked { id: "1".into(), chat_jid: "c".into() });
        let s = serde_json::to_string(&m).unwrap();
        assert!(s.contains(r#""event":"MessageRevoked""#), "{s}");
    }

    /// Every event name in `docs/protocol.md` has to be a name serde knows. The interface
    /// switches on these strings and nothing else checks them, so a rename that missed the
    /// document would surface as an event the UI never receives, which looks like a daemon
    /// that stopped sending rather than a protocol that changed.
    ///
    /// A name that is known but whose payload is missing is fine here: this asks whether the
    /// name exists, not whether an event can be built from an empty object.
    /// The asymmetry, tested: a command with a field nobody knows is refused, and an event with
    /// one is read. The command half is the interesting one - `Command` is an internally tagged
    /// enum flattened into `Request`, and serde does not promise `deny_unknown_fields` works
    /// through that. This test is what settles it; if it fails in the window, the check moves
    /// into the daemon's request parsing rather than the attribute staying in and doing nothing.
    /// The interface branches on these strings to decide between showing a message and showing a
    /// failure, and until now not one of them was checked. A rename would move a case from "tell
    /// them what happened" to "something else went wrong", which nobody would trace back here.
    #[test]
    fn every_error_code_has_the_string_the_interface_branches_on() {
        const CODES: &[(&str, ErrorCode)] = &[
            ("bad_request", ErrorCode::BadRequest),
            ("unsupported", ErrorCode::Unsupported),
            ("not_found", ErrorCode::NotFound),
            ("bridge_unavailable", ErrorCode::BridgeUnavailable),
            ("bridge_error", ErrorCode::BridgeError),
            ("not_paired", ErrorCode::NotPaired),
            ("rate_limited", ErrorCode::RateLimited),
            ("store", ErrorCode::Store),
            ("io", ErrorCode::Io),
            ("timeout", ErrorCode::Timeout),
            ("wrong_chat_kind", ErrorCode::WrongChatKind),
        ];
        assert_eq!(CODES.len(), 11, "every variant is listed here");
        for (wire, code) in CODES {
            let said = serde_json::to_value(code).expect("an error code serialises");
            assert_eq!(said.as_str(), Some(*wire), "{} travels as {said}", code_as_name(*code));
            let back: ErrorCode = serde_json::from_value(said).expect("and reads back");
            assert_eq!(back, *code);
        }
    }

    /// `name()` and the serde tag are two separate lists of the same strings: the daemon answers
    /// with `name()`, and a client matches that reply to the request it sent by the tag. A typo
    /// in either is a reply the client cannot match to anything.
    ///
    /// These are the variants that need no payload to build. The rest cannot be built here
    /// without inventing their fields, and the match in `name()` is exhaustive, so a variant
    /// cannot be forgotten - only misspelled, which this catches for the ones it can reach.
    #[test]
    fn a_commands_name_matches_the_tag_it_travels_under() {
        let commands = [
            Command::ContactList,
            Command::LabelsList,
            Command::AccountList,
            Command::DeviceRemove { device_id: String::new() },
            Command::Diagnostics,
            Command::DeviceGet { device_id: String::new() },
            Command::GroupExport { jid: String::new() },
            Command::DevicePasskey { device_id: String::new() },
            Command::DevicePasskeyResponse { device_id: String::new(), assertion: serde_json::Value::Null },
            Command::DevicePasskeyConfirm { device_id: String::new() },
            Command::DeviceWebhook { device_id: String::new() },
            Command::DeviceWebhookPatch { device_id: String::new(), patch: serde_json::Value::Null },
            Command::DeviceProxy { device_id: String::new() },
            Command::DeviceProxySet { device_id: String::new(), proxy_url: String::new() },
            Command::DeviceProxyCheck { device_id: String::new(), proxy_url: None },
            Command::PresenceSet { available: true },
            Command::ProfileGet,
            Command::PrivacyGet,
            Command::BlocklistList,
            Command::CallState,
            Command::StorageInfo,
            Command::StatusList,
            Command::StatusPrivacy,
            Command::DaemonStatus,
            Command::Subscribe,
        ];
        assert_eq!(commands.len(), 25, "the variants that need no payload");
        for command in commands {
            let wire = serde_json::to_value(&command).expect("a command serialises");
            assert_eq!(
                wire["cmd"].as_str(),
                Some(command.name()),
                "{} travels under a different name than it calls itself",
                command.name()
            );
        }
    }

    /// A command with a field nobody knows is read, and that is a gap rather than a choice.
    ///
    /// `Request` flattens the command, and serde's flatten collects the leftovers and drops them:
    /// `deny_unknown_fields` cannot see through it. So a typo in a command field travels to the
    /// daemon as a default. What catches it today is `scripts/proto-fields.py`, which checks every
    /// `Command::X { .. }` literal in the workspace against the enum (312 literals, 124 variants) -
    /// a static check, and only for the code in this repository. Refusing it on the wire needs a
    /// hand-written `Deserialize` for `Request`; named here so the gap is not mistaken for a
    /// guarantee, and this test asserts the truth so the day it changes, it says so.
    #[test]
    fn a_command_with_a_field_nobody_knows_is_read_and_that_is_the_gap() {
        let bad = r#"{"id":"1","cmd":"subscribe","typo":true}"#;
        let request: Request = serde_json::from_str(bad).expect("read, leftovers dropped");
        assert!(matches!(request.command, Command::Subscribe), "the command still travels");
    }

    #[test]
    fn an_event_with_a_field_nobody_knows_is_still_read() {
        let wire = r#"{"event":"Notice","level":"info","text":"hi","from_the_future":1}"#;
        let event: Event = serde_json::from_str(wire).expect("an event from a newer daemon");
        assert!(matches!(event, Event::Notice { .. }));
    }

    /// The command names in `docs/protocol.md`, checked against serde. The document is the
    /// contract the interface is built against, so a name in one and not the other is a
    /// command the UI sends and the daemon answers as unknown - which reads as a broken build
    /// rather than as a renamed command. The list is taken from the document, not from memory.
    ///
    /// The length is asserted too, so a name added to the list without the number is a failure
    /// rather than a quiet widening.
    ///
    /// What this does not do is read the specification: nothing here opens the document the names
    /// were copied from, so a command the document gains is only noticed when a person copies it
    /// into this list. The name used to say "every command name in the spec", which claimed the
    /// check that is missing; it now says what it checks. `docs/protocol.md` carries the rules,
    /// not the list.
    #[test]
    fn every_command_name_this_crate_knows_is_a_name_serde_knows() {
        const NAMES: &[&str] = &[
            "hello", "subscribe", "chats_list", "chat_get", "load_messages", "load_older",
            "schedule_change", "profile_photo_remove", "group_info_from_link", "channel_live_updates",
            "channel_subscribe_live_updates", "channel_unsubscribe_live_updates",
            "channel_message_updates", "channel_download", "groups_list", "newsletters_list", "send_text", "send_media", "send_link", "send_contact", "send_location", "send_poll", "react", "unreact", "edit",
            "revoke", "delete_local", "forward", "star", "message_pin", "schedule_send", "schedules_list", "mark_read", "mark_unread",
            "mark_played", "typing", "pin", "mute", "archive", "disappearing",
            "label_add", "label_remove", "labels_list", "poll_vote", "download_media", "presence_subscribe",
            "contact_list", "contact_info", "avatar", "group_info", "group_participants", "group_add",
            "group_remove", "group_promote", "group_demote", "group_set", "group_invite", "group_revoke_invite",
            "group_join", "group_leave", "group_requests", "group_request", "account_list", "account_login_qr",
            "account_login_code", "account_logout", "account_reconnect", "profile_set", "daemon_status", "chat_delete",
            "chat_clear", "draft_set", "block", "contact_check", "business_profile", "message_info",
            "starred_list", "search_in_chat", "search_all", "load_around", "storage_info", "clear_cache",
            "channel_info", "channel_create", "channel_follow", "channel_mute", "channel_messages", "channel_directory",
            "send_status", "delete_status", "label_create", "label_rename", "label_delete", "group_create",
            "group_export_participants", "group_photo", "profile_get", "privacy_get", "blocklist_list", "channel_update",
            "privacy_set", "community_info", "community_link", "community_unlink", "status_list", "status_privacy",
            "call_start", "call_answer", "call_reject", "call_hangup", "call_state",
        ];
        assert_eq!(
            NAMES.len(),
            111,
            "the document lists 95; the sixteen added since are named in the changelog"
        );
        for name in NAMES {
            let wire = format!(r#"{{"cmd":"{name}"}}"#);
            let said = match serde_json::from_str::<Request>(&wire) {
                Ok(_) => continue,
                Err(e) => e.to_string(),
            };
            assert!(
                !said.contains("unknown variant"),
                "{name} is in the spec and serde does not know it: {said}"
            );
        }
    }

    /// The same caveat as the command list above: this is the list this crate carries, not the
    /// document. Nothing here reads the specification, and the length is not asserted either, so a
    /// name copied in and a name forgotten are both silent.
    #[test]
    fn every_event_name_this_crate_knows_is_a_name_serde_knows() {
        const NAMES: &[&str] = &[
            "MessageNew",
            "MessageEdit",
            "MessageRevoked",
            "MessageDeleted",
            "ReactionChanged",
            "PollChanged",
            "Receipt",
            "ChatUpsert",
            "ChatRemoved",
            "ChatFlagChanged",
            "Presence",
            "ChatPresence",
            "GroupParticipantsChanged",
            "GroupInfoChanged",
            "LabelChanged",
            "NewsletterUpdate",
            "CallOffer",
            "CallState",
            "AccountState",
            "SendQueued",
            "SendResult",
            "MediaProgress",
            "MediaReady",
            "Backlog",
            "BridgeState",
            "QueueDepth",
            "Notice",
        ];
        assert_eq!(NAMES.len(), 27, "the document lists 27 events");
        for name in NAMES {
            let wire = format!(r#"{{"event":"{name}"}}"#);
            let said = match serde_json::from_str::<Event>(&wire) {
                Ok(_) => continue,
                Err(e) => e.to_string(),
            };
            assert!(
                !said.contains("unknown variant"),
                "{name} is in the spec and serde does not know it: {said}"
            );
        }
    }

    #[test]
    fn an_unmute_is_not_silence() {
        let flags = |muted_until| Event::ChatFlagChanged {
            jid: "a".into(),
            archived: None,
            pinned: None,
            muted_until,
            unread: None,
            unread_count: None,
        };
        for sent in [None, Some(None), Some(Some(5))] {
            let wire = serde_json::to_string(&flags(sent)).unwrap();
            let Event::ChatFlagChanged { muted_until, .. } = serde_json::from_str(&wire).unwrap() else { panic!() };
            assert_eq!(muted_until, sent, "{wire}");
        }
    }

    #[test]
    fn one_line_collapses_and_truncates() {
        assert_eq!(one_line("a\nb", 10), "a b");
        assert_eq!(one_line("abcdef", 3), "abc…");
        assert_eq!(one_line("  x  ", 10), "  x");
    }

    #[test]
    fn reply_shapes() {
        let ok = Reply::ok("1", MessagePage::default());
        let s = serde_json::to_string(&ok).unwrap();
        assert!(s.contains(r#""ok":true"#), "{s}");
        assert!(!s.contains("error"), "{s}");
        let bad = Reply::err("2", ErrorCode::Unsupported, "not yet");
        let s = serde_json::to_string(&bad).unwrap();
        assert!(s.contains(r#""code":"unsupported""#), "{s}");
    }
}
