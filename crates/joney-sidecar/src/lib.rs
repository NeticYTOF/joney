//! The Rust half of the sidecar link.
//!
//! The sidecar is a Go process that holds the WhatsApp session and nothing
//! else. It speaks newline-delimited JSON: the backend writes a request frame,
//! the sidecar writes event frames. This crate is the only place that knows
//! those frames exist.
//!
//! Two rules hold the shape honest:
//!
//! - Every frame the sidecar sends is typed here, and an unknown frame is a
//!   typed error rather than a shrug. A new sidecar frame cannot slip through
//!   unnoticed.
//! - Nothing here invents a value. A frame that says `unsupported` becomes an
//!   error the backend reports; it never becomes an empty success.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub mod host;

/// Where the sidecar speaks.
///
/// Stdio is what a child process gives for free. A named pipe is what the spec
/// asks for on Windows, and it is better: the frames stay out of the process's
/// own stdout, so a log line can never be mistaken for a frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Transport {
    Stdio,
    #[cfg(windows)]
    Pipe(String),
}

/// Who a status goes to, as the transport spells the rule.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusAudience {
    pub rule: String,
    pub listed: u32,
    pub is_default: bool,
}

/// A channel as the server describes it. `subscribers` is the server's own
/// count, which it sends as a number; `verified` is WhatsApp's check mark.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelFrame {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub subscribers: u64,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub invite: Option<String>,
    #[serde(default)]
    pub muted: Option<bool>,
}

/// One post of a channel as the sidecar sends it: an id to key it by, the text,
/// and when it was posted. Media on a post is not carried here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPostFrame {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub ts: i64,
}

/// Privacy settings as the transport spells them: "all", "contacts",
/// "contact_blacklist" and so on. They are passed through rather than mapped to
/// names of ours, because a wrong mapping sets the wrong thing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyFrame {
    #[serde(default)]
    pub last_seen: String,
    #[serde(default)]
    pub profile_photo: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub read_receipts: String,
    #[serde(default)]
    pub group_add: String,
}

/// One group as the sidecar reports it: what it says about itself, and who is
/// in it. A tuple was enough until the topic arrived; four things are clearer
/// named.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupFacts {
    pub subject: String,
    pub topic: String,
    pub participants: Vec<GroupParticipant>,
    pub rules: GroupRules,
    /// How long the group's messages last, in seconds. Zero is off.
    pub disappearing_secs: u32,
}

/// A group's own rules, as the sidecar reports them. False or empty means the
/// server did not say, which for a WhatsApp group means the rule is off.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupRules {
    pub locked: bool,
    pub announce: bool,
    pub join_approval: bool,
    pub member_add_mode: String,
}

/// One member of a group. `admin` covers admin and super admin both: what the
/// UI draws is a mark next to a name, not a hierarchy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupParticipant {
    pub jid: String,
    #[serde(default)]
    pub admin: bool,
}

/// Image bytes on the wire are base64, because the sidecar is Go and Go
/// marshals a []byte that way. A JSON array of three thousand numbers would
/// cost more to build and to parse than the string does.
mod base64_bytes {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        base64::engine::general_purpose::STANDARD
            .decode(text.as_bytes())
            .map_err(serde::de::Error::custom)
    }
}

/// A frame the sidecar sends to the backend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Frame {
    /// First frame, always: where the session store is and whether it is
    /// already paired.
    #[serde(rename = "ready")]
    Ready {
        store: String,
        #[serde(default)]
        paired: bool,
        #[serde(default)]
        me: String,
    },
    /// A QR code to draw. `code` is the raw string the phone scans; the TUI
    /// turns it into a matrix itself.
    #[serde(rename = "qr")]
    Qr {
        code: String,
        #[serde(default)]
        timeout: u32,
    },
    /// Pairing finished.
    #[serde(rename = "pair")]
    Pair {
        jid: String,
        #[serde(default)]
        pushname: String,
    },
    /// The account's privacy settings, in WhatsApp's own words.
    #[serde(rename = "privacy")]
    Privacy { privacy: PrivacyFrame },
    /// Who the account's statuses go to: the rule in force, and how many people
    /// it names.
    #[serde(rename = "status_privacy")]
    StatusPrivacy {
        #[serde(default)]
        status_rule: String,
        #[serde(default)]
        status_listed: u32,
        #[serde(default)]
        status_default: bool,
    },
    /// A channel, as the channel describes itself.
    #[serde(rename = "channel")]
    Channel { channel: ChannelFrame },
    /// The channels the account follows.
    #[serde(rename = "channels")]
    Channels {
        #[serde(default)]
        channels: Vec<ChannelFrame>,
    },
    /// The numbers this account has blocked.
    #[serde(rename = "blocklist")]
    Blocklist {
        #[serde(default)]
        ids: Vec<String>,
    },
    /// A group this account is no longer in.
    #[serde(rename = "group_left")]
    GroupLeft {
        #[serde(default)]
        jid: String,
    },
    /// A group's invite link, or the new one after a reset.
    #[serde(rename = "group_invite")]
    GroupInvite {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        link: String,
    },
    /// The people waiting to be let into a group.
    #[serde(rename = "group_requests")]
    GroupRequests {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        participants: Vec<GroupParticipant>,
    },
    /// A message this account took back from everyone.
    #[serde(rename = "revoked")]
    Revoked {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        id: String,
    },
    /// A message this account edited, and the id it kept.
    #[serde(rename = "edited")]
    Edited {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        id: String,
    },
    /// A reaction this account put on a message, or took off when the emoji
    /// is empty.
    #[serde(rename = "reacted")]
    Reacted {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        emoji: String,
    },
    /// A reaction that arrived on a message, from anyone including this
    /// account. An empty emoji means it was taken off.
    #[serde(rename = "reaction")]
    Reaction {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        from: String,
        #[serde(default)]
        emoji: String,
        #[serde(default)]
        ts: i64,
    },
    /// A vote this account cast on a poll, or took back when the list is
    /// empty.
    #[serde(rename = "poll_voted")]
    PollVoted {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        options: Vec<String>,
    },
    /// A message was taken back by whoever sent it, on another device.
    #[serde(rename = "message_revoked")]
    MessageRevoked {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
    },
    /// A message was edited somewhere else, and this is its new text.
    #[serde(rename = "message_edited")]
    MessageEdited {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        ts: i64,
    },
    /// Someone came online or went away, and when they were last seen.
    #[serde(rename = "presence")]
    Presence {
        #[serde(default)]
        from: String,
        #[serde(default)]
        state: String,
        #[serde(default)]
        ts: i64,
    },
    /// Someone is typing in a chat, recording a voice note, or has stopped.
    #[serde(rename = "chat_presence")]
    ChatPresence {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        from: String,
        #[serde(default)]
        state: String,
    },
    /// Presence for one person is now being reported.
    #[serde(rename = "presence_subscribed")]
    PresenceSubscribed {
        #[serde(default)]
        jid: String,
    },
    /// The server took a read receipt for these messages.
    #[serde(rename = "read_marked")]
    ReadMarked {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        ids: Vec<String>,
    },
    /// The server took a played receipt for this voice note.
    #[serde(rename = "played_marked")]
    PlayedMarked {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        ids: Vec<String>,
    },
    /// The server took a disappearing-message timer for this chat.
    #[serde(rename = "disappearing_set")]
    DisappearingSet {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        seconds: i64,
    },
    /// The server took a change to what this account says about itself.
    #[serde(rename = "profile_set")]
    ProfileSet {
        #[serde(default)]
        about: String,
        #[serde(default)]
        pushname: String,
    },
    /// The server took a change to a label.
    #[serde(rename = "label_edit")]
    LabelEdit {
        #[serde(default)]
        id: String,
    },
    /// What this account says about itself.
    /// A label, as it stands after an edit from any device.
    #[serde(rename = "label")]
    Label {
        #[serde(default)]
        id: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        color: i32,
        #[serde(default)]
        deleted: bool,
    },
    #[serde(rename = "profile")]
    Profile {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        pushname: String,
        #[serde(default)]
        about: String,
        #[serde(default)]
        devices: usize,
    },
    /// The account's typing state in a chat was sent.
    #[serde(rename = "typing_set")]
    TypingSet {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        state: String,
    },
    /// A chat flag the account took: which chat, which flag, and whether it is
    /// now on.
    #[serde(rename = "chat_flag")]
    ChatFlag {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        what: String,
        #[serde(default)]
        on: bool,
    },
    /// A group change the server accepted, and the value it now has.
    #[serde(rename = "group_set")]
    GroupSet {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        subject: String,
    },
    /// A status the server accepted.
    #[serde(rename = "status_posted")]
    StatusPosted {
        #[serde(default)]
        client_id: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        ts: i64,
    },
    /// A follow that the server accepted.
    #[serde(rename = "channel_follow")]
    ChannelFollow {
        #[serde(default)]
        id: String,
        #[serde(default)]
        on: bool,
    },
    /// A mute that the server accepted.
    #[serde(rename = "channel_mute")]
    ChannelMute {
        #[serde(default)]
        id: String,
        #[serde(default)]
        on: bool,
    },
    /// The posts a channel backfill found. `id` is the channel the answer is
    /// for, because a batch has to say which question it answers.
    #[serde(rename = "channel_messages")]
    ChannelMessages {
        #[serde(default)]
        id: String,
        #[serde(default)]
        posts: Vec<ChannelPostFrame>,
    },
    /// A group as the group itself describes it.
    #[serde(rename = "group")]
    Group {
        jid: String,
        #[serde(default)]
        subject: String,
        #[serde(default)]
        participants: Vec<GroupParticipant>,
        /// The group's own rules. A field the sidecar leaves out is off, which is
        /// what the server means by absent.
        #[serde(default)]
        locked: bool,
        #[serde(default)]
        announce: bool,
        #[serde(default)]
        join_approval: bool,
        #[serde(default)]
        member_add_mode: String,
        #[serde(default)]
        topic: String,
        /// The group's disappearing-message timer in seconds; zero is off.
        #[serde(default)]
        disappearing: i64,
    },
    /// An image decoded to a grid small enough to draw. `rgb` is row major,
    /// three bytes a pixel, and `width` x `height` pixels.
    #[serde(rename = "tile")]
    Tile {
        path: String,
        width: u16,
        height: u16,
        #[serde(with = "base64_bytes")]
        rgb: Vec<u8>,
    },
    /// The chat list the session has been told about.
    #[serde(rename = "chats")]
    Chats { chats: Vec<Chat> },
    /// Connection state changed, or was asked for.
    #[serde(rename = "state")]
    State {
        #[serde(default)]
        connected: bool,
        #[serde(default)]
        logged_in: bool,
        #[serde(default)]
        me: String,
    },
    /// A message was accepted by WhatsApp. `client_id` is the backend's own
    /// handle on the optimistic row, handed straight back.
    #[serde(rename = "sent")]
    Sent {
        #[serde(default)]
        client_id: String,
        // Required, not defaulted: a send confirmed with a blank id looks sent
        // until somebody tries to edit, revoke or react to that message later.
        id: String,
        #[serde(default)]
        jid: String,
        #[serde(default)]
        ts: i64,
    },
    /// One message arrived. The sidecar does not store or format it; the
    /// backend decides what it means.
    #[serde(rename = "message")]
    Message {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        from: String,
        #[serde(default)]
        from_me: bool,
        #[serde(default)]
        text: String,
        #[serde(default)]
        ts: i64,
        #[serde(default)]
        push_name: String,
    },
    /// A conversation the history sync mentioned. The backend stores it; the
    /// sidecar keeps only the name it needs to sort by.
    #[serde(rename = "conversation")]
    Conversation {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        unread: u32,
        #[serde(default)]
        ts: i64,
    },
    /// A chat deleted from another device.
    #[serde(rename = "chat_delete")]
    ChatDelete {
        #[serde(default)]
        chat: String,
    },
    /// A chat cleared from another device, up to a moment.
    #[serde(rename = "chat_clear")]
    ChatClear {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        ts: i64,
    },
    /// A whole chat marked read or unread from another device.
    #[serde(rename = "chat_read")]
    ChatRead {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        read: bool,
    },
    /// A chat archived or unarchived from another device. It carries the flag
    /// alone, so a chat this client has never seen is not invented here.
    #[serde(rename = "chat_archive")]
    ChatArchive {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        archived: bool,
    },
    /// One message out of a history sync, in the order the sync was read.
    #[serde(rename = "history_message")]
    HistoryMessage {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        from: String,
        #[serde(default)]
        from_me: bool,
        #[serde(default)]
        text: String,
        #[serde(default)]
        ts: i64,
    },
    /// A message carries media. Metadata only; the bytes are fetched on request.
    #[serde(rename = "media")]
    Media {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        mime: String,
        #[serde(default)]
        caption: String,
        #[serde(default)]
        size: i64,
        #[serde(default)]
        ts: i64,
    },
    /// A download finished: the bytes are at `path`.
    #[serde(rename = "media_file")]
    MediaFile {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        path: String,
        #[serde(default)]
        size: i64,
    },
    /// A name for a person, from the address book.
    #[serde(rename = "contact")]
    Contact {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        name: String,
    },
    /// WhatsApp told us a message was delivered, read or played.
    #[serde(rename = "receipt")]
    Receipt {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        from: String,
        #[serde(default)]
        ids: Vec<String>,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        ts: i64,
    },
    /// A request the sidecar cannot answer, with the reason. Never an empty
    /// success.
    #[serde(rename = "unsupported")]
    Unsupported { what: String, why: String },
    /// Something failed. `client_id` is present when the failure answers a send.
    #[serde(rename = "error")]
    Error {
        what: String,
        why: String,
        #[serde(default)]
        client_id: String,
    },
    /// The sidecar is exiting.
    #[serde(rename = "bye")]
    Bye,
}

/// One conversation, as the session sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chat {
    pub jid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub unread: u32,
    #[serde(default)]
    pub last_ts: i64,
}

/// What this account says about itself, as the sidecar answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileAnswer {
    pub jid: String,
    pub push_name: String,
    pub about: String,
    pub devices: usize,
}

/// A request the backend sends to the sidecar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Request {
    PairStart,
    State,
    ListChats,
    SendText {
        to: String,
        text: String,
        #[serde(default)]
        client_id: String,
        /// The message this one quotes, who sent it, and what it said. Absent
        /// for a plain send and skipped on the wire, so that frame is unchanged.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_sender: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_text: Option<String>,
        /// Whether this is a forward, which WhatsApp marks above the message.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        forwarded: bool,
    },
    /// Create a poll: a question, the answers to it, and how many of them one
    /// person may pick. WhatsApp builds the poll from those three.
    SendPoll {
        to: String,
        question: String,
        options: Vec<String>,
        #[serde(default)]
        max_answers: u32,
        #[serde(default)]
        client_id: String,
    },
    DownloadMedia {
        chat: String,
        id: String,
    },
    /// Read the account's privacy settings.
    PrivacyGet,
    /// Read who the account's statuses go to.
    StatusPrivacy,
    /// Change one privacy setting.
    PrivacySet { field: String, value: String },
    /// Ask the server what a channel says about itself.
    ChannelInfo { id: String },
    /// Ask which channels this account follows.
    Channels,
    /// Post a status: text, or one photo or video from a path.
    SendStatus {
        #[serde(default)]
        kind: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        background: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font: Option<String>,
        #[serde(default)]
        client_id: String,
    },
    /// Follow or unfollow a channel.
    ChannelFollow { id: String, on: bool },
    /// Mute or unmute a channel.
    ChannelMute { id: String, on: bool },
    /// Read the blocklist.
    Blocklist,
    /// Block or unblock one number.
    Block { jid: String, on: bool },
    /// Make a group.
    GroupCreate {
        name: String,
        #[serde(default)]
        participants: Vec<String>,
    },
    /// Leave a group.
    GroupLeave { jid: String },
    /// Ask for a group's invite link, or for a new one.
    GroupInvite {
        jid: String,
        #[serde(default)]
        reset: bool,
    },
    /// List the people waiting to be let into a group.
    GroupRequests { jid: String },
    /// Let one person waiting into a group, or turn them away. The sidecar
    /// answers with the people still waiting, which this reads and discards:
    /// the daemon reads the group again for the card.
    GroupRequest {
        jid: String,
        participant: String,
        approve: bool,
    },
    /// Change one thing about a group.
    GroupSet {
        jid: String,
        field: String,
        value: String,
    },
    /// Take a message back from everyone.
    RevokeMessage {
        jid: String,
        id: String,
    },
    /// Change the text of a message this account sent.
    EditMessage {
        jid: String,
        id: String,
        text: String,
    },
    /// Ask WhatsApp to report one person's presence and typing.
    PresenceSubscribe { jid: String },
    /// Mark messages read. The sender and time are the last message's own: a
    /// receipt is per chat, per sender and per moment.
    MarkRead {
        jid: String,
        #[serde(default)]
        ids: Vec<String>,
        #[serde(default)]
        sender: String,
        #[serde(default)]
        ts: i64,
    },
    /// Say that a voice note was played. WhatsApp keeps a played receipt per
    /// message, so this names the one message, its sender and its time.
    MarkPlayed {
        jid: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        sender: String,
        #[serde(default)]
        ts: i64,
    },
    /// Ask what this account says about itself.
    ProfileGet,
    /// Change what this account says about itself. Only the about text can be
    /// set from a linked device.
    ProfileSet {
        field: String,
        value: String,
    },
    /// Create a label, rename one, or delete one. An empty id with a name
    /// creates one; a delete takes the id alone. The colour is WhatsApp's own
    /// number for it.
    LabelEdit {
        #[serde(default)]
        id: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        color: i32,
        #[serde(default)]
        deleted: bool,
    },
    /// Set the disappearing-message timer for one chat, in seconds.
    Disappearing {
        jid: String,
        #[serde(default)]
        secs: i64,
    },
    /// Say whether this account is typing in a chat.
    Typing {
        jid: String,
        state: String,
    },
    /// Vote on a poll. The sender and time are the poll message's own, because
    /// WhatsApp identifies a poll by the message it arrived as.
    PollVote {
        jid: String,
        id: String,
        sender: String,
        ts: i64,
        from_me: bool,
        options: Vec<String>,
    },
    /// Put an emoji on a message, or take this account's own off when the
    /// emoji is empty.
    ReactMessage {
        jid: String,
        id: String,
        emoji: String,
    },
    /// Pin a chat, archive it, or mute it. These are app-state patches, so the
    /// account keeps them and a second device sees the same pin. The sidecar
    /// answers this one frame with the same name it replies with, `chat_flag`;
    /// sending `set_chat_flag` got "the sidecar does not know that frame", so
    /// pinning, muting and archiving never worked on this host.
    #[serde(rename = "chat_flag")]
    SetChatFlag {
        jid: String,
        what: String,
        on: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        until: Option<i64>,
    },
    /// Add, remove, promote or demote people in a group.
    GroupMembers {
        jid: String,
        action: String,
        #[serde(default)]
        participants: Vec<String>,
    },
    /// Create a channel.
    ChannelCreate {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    /// Ask a channel for its last few posts.
    ChannelMessages {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
        #[serde(default)]
        count: u32,
    },
    /// Ask the server what a group says about itself.
    GroupInfo { jid: String },
    /// Decode an image file the sidecar wrote into a small RGB grid.
    MediaTile {
        path: String,
        cols: u16,
        rows: u16,
    },
    SendMedia {
        to: String,
        path: String,
        kind: String,
        #[serde(default)]
        caption: String,
        #[serde(default)]
        client_id: String,
        /// Whether this is a forward, which WhatsApp marks above the message.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        forwarded: bool,
    },
    Logout,
    Shutdown,
}

impl Request {
    pub fn to_line(&self) -> String {
        let mut line = serde_json::to_string(self).expect("request frames always serialize");
        line.push('\n');
        line
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SidecarError {
    #[error("the sidecar binary could not be started: {0}")]
    Spawn(String),
    #[error("the sidecar closed its output")]
    Closed,
    #[error("the sidecar answered {what} with: {why}")]
    Refused { what: String, why: String },
    #[error("the sidecar reported {what}: {why}")]
    Failed { what: String, why: String },
    #[error("the sidecar sent a frame this build does not understand: {0}")]
    Unknown(String),
    #[error("no {0} frame arrived within {1:?}")]
    Timeout(String, Duration),
    #[error("the sidecar could not be written to: {0}")]
    Write(String),
}

/// A running sidecar process and the frames coming out of it.
/// One step of a pairing flow, as the sidecar reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QrStep {
    /// A code the phone can scan, and how long it is good for.
    Code { code: String, expires_in: u32 },
    /// The phone scanned and the session is paired. `jid` is who it paired as.
    Paired { jid: String },
}

pub struct Sidecar {
    child: Child,
    writer: Box<dyn Write + Send>,
    frames: Receiver<Result<Frame, String>>,
    path: PathBuf,
}

impl Sidecar {
    /// Spawn the sidecar at `exe` over stdio, storing its session under `data`.
    pub fn spawn(exe: &Path, data: &Path) -> Result<Sidecar, SidecarError> {
        Sidecar::spawn_with(exe, data, &[])
    }

    /// The same, with extra arguments. The tests use this to point the fake
    /// sidecar at a mode; the product passes nothing beyond the data directory.
    pub fn spawn_with(
        exe: &Path,
        data: &Path,
        extra: &[&str],
    ) -> Result<Sidecar, SidecarError> {
        Sidecar::spawn_transport(exe, data, extra, Transport::Stdio)
    }

    /// The same, over the transport you choose.
    pub fn spawn_transport(
        exe: &Path,
        data: &Path,
        extra: &[&str],
        transport: Transport,
    ) -> Result<Sidecar, SidecarError> {
        let mut command = Command::new(exe);
        command.arg("-data").arg(data).args(extra);
        match &transport {
            Transport::Stdio => {
                command.stdout(Stdio::piped());
            }
            #[cfg(windows)]
            Transport::Pipe(name) => {
                command.arg("-socket").arg(name);
                // Frames go down the pipe; anything on stdout is a bug, and
                // leaving it piped and unread could block the child.
                command.stdout(Stdio::null());
            }
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| SidecarError::Spawn(format!("{}: {e}", exe.display())))?;

        let (writer, reader): (Box<dyn Write + Send>, Box<dyn BufRead + Send>) = match transport {
            Transport::Stdio => {
                let stdin = child.stdin.take().ok_or(SidecarError::Closed)?;
                let stdout = child.stdout.take().ok_or(SidecarError::Closed)?;
                (Box::new(stdin), Box::new(BufReader::new(stdout)))
            }
            #[cfg(windows)]
            Transport::Pipe(name) => {
                let file = open_pipe(&name)?;
                let reader = file
                    .try_clone()
                    .map_err(|e| SidecarError::Spawn(format!("clone the pipe: {e}")))?;
                (Box::new(file), Box::new(BufReader::new(reader)))
            }
        };

        let (tx, frames) = mpsc::channel();
        std::thread::Builder::new()
            .name("sidecar-frames".into())
            .spawn(move || {
                let mut reader = reader;
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => return,
                        Ok(_) => {}
                        Err(e) => {
                            let _ = tx.send(Err(format!("read failed: {e}")));
                            return;
                        }
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let parsed =
                        serde_json::from_str::<Frame>(trimmed).map_err(|e| format!("{e}: {trimmed}"));
                    if tx.send(parsed).is_err() {
                        return;
                    }
                }
            })
            .map_err(|e| SidecarError::Spawn(e.to_string()))?;

        Ok(Sidecar {
            child,
            writer,
            frames,
            path: exe.to_path_buf(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Send a request frame.
    pub fn send(&mut self, request: &Request) -> Result<(), SidecarError> {
        self.writer
            .write_all(request.to_line().as_bytes())
            .and_then(|()| self.writer.flush())
            .map_err(|e| SidecarError::Write(e.to_string()))
    }

    /// Write a raw frame. Tests use it for requests the typed enum does not
    /// cover; nothing in the product calls it.
    pub fn send_raw(&mut self, line: &str) -> Result<(), SidecarError> {
        self.writer
            .write_all(line.as_bytes())
            .and_then(|()| self.writer.flush())
            .map_err(|e| SidecarError::Write(e.to_string()))
    }

    /// The next frame, waiting at most `timeout`.
    pub fn next_frame(&self, timeout: Duration) -> Result<Frame, SidecarError> {
        match self.frames.recv_timeout(timeout) {
            Ok(Ok(frame)) => Ok(frame),
            Ok(Err(why)) => Err(SidecarError::Unknown(why)),
            Err(RecvTimeoutError::Timeout) => Err(SidecarError::Timeout("frame".into(), timeout)),
            Err(RecvTimeoutError::Disconnected) => Err(SidecarError::Closed),
        }
    }

    /// Wait for the `ready` frame every session starts with.
    pub fn ready(&self, timeout: Duration) -> Result<Frame, SidecarError> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("ready".into(), timeout));
            }
            match self.next_frame(left)? {
                frame @ Frame::Ready { .. } => return Ok(frame),
                // A sidecar that fails before it is ready says why.
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                other => return Err(SidecarError::Unknown(format!("{other:?} before ready"))),
            }
        }
    }

    /// Wait for the first QR code, which is the point at which the session is
    /// talking to WhatsApp and needs a phone.
    /// What one frame means for a pairing flow: a code to draw, or a session
    /// that is now paired and needs no code at all. Anything else is `None` and
    /// the caller keeps reading.
    pub fn qr_step(frame: Frame) -> Option<QrStep> {
        match frame {
            Frame::Qr { code, timeout } => Some(QrStep::Code {
                code,
                expires_in: timeout,
            }),
            Frame::Pair { jid, .. } => Some(QrStep::Paired { jid }),
            _ => None,
        }
    }

    pub fn next_pairing(&self, timeout: Duration) -> Result<QrStep, SidecarError> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("qr".into(), timeout));
            }
            let frame = self.next_frame(left)?;
            if let Some(step) = Self::qr_step(frame.clone()) {
                return Ok(step);
            }
            match frame {
                Frame::Error { what, why, .. } | Frame::Unsupported { what, why } => {
                    return Err(SidecarError::Failed { what, why });
                }
                Frame::Bye => return Err(SidecarError::Closed),
                // State and ready frames are expected on the way; the loop
                // keeps reading rather than treating them as an answer to a
                // question they do not answer.
                _ => continue,
            }
        }
    }

    /// Ask for the chat list, turning a refusal into an error with its reason.
    pub fn list_chats(&mut self, timeout: Duration) -> Result<Vec<Chat>, SidecarError> {
        self.send(&Request::ListChats)?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("chats".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Chats { chats } => return Ok(chats),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Send one text message, and wait for WhatsApp to accept it.
    ///
    /// The `client_id` is the backend's handle on the optimistic row and comes
    /// back on both `sent` and on a failure, so a send is never ambiguous.
    pub fn send_text(
        &mut self,
        to: &str,
        text: &str,
        client_id: &str,
        timeout: Duration,
    ) -> Result<Sent, SidecarError> {
        self.send(&Request::SendText {
            to: to.to_string(),
            text: text.to_string(),
            client_id: client_id.to_string(),
            reply_to: None,
            reply_sender: None,
            reply_text: None,
            forwarded: false,
        })?;
        self.wait_sent("send_text", client_id, timeout)
    }

    /// Send one text message as a forward, which WhatsApp marks above the
    /// message so the person receiving it knows where it came from.
    pub fn send_forwarded(
        &mut self,
        to: &str,
        text: &str,
        client_id: &str,
        timeout: Duration,
    ) -> Result<Sent, SidecarError> {
        self.send(&Request::SendText {
            to: to.to_string(),
            text: text.to_string(),
            client_id: client_id.to_string(),
            reply_to: None,
            reply_sender: None,
            reply_text: None,
            forwarded: true,
        })?;
        self.wait_sent("send_text", client_id, timeout)
    }

    /// Send one text message that quotes another. The quoted sender and body go
    /// along because WhatsApp draws them above the message and the sidecar keeps
    /// no store of message bodies.
    pub fn send_reply(
        &mut self,
        to: &str,
        text: &str,
        reply_to: &str,
        reply_sender: &str,
        reply_text: &str,
        client_id: &str,
        timeout: Duration,
    ) -> Result<Sent, SidecarError> {
        self.send(&Request::SendText {
            to: to.to_string(),
            text: text.to_string(),
            client_id: client_id.to_string(),
            reply_to: Some(reply_to.to_string()),
            reply_sender: Some(reply_sender.to_string()),
            reply_text: Some(reply_text.to_string()),
            forwarded: false,
        })?;
        self.wait_sent("send_text", client_id, timeout)
    }

    /// Create a poll. WhatsApp builds it from the question, the answers and how
    /// many of them one person may pick, so those three are all that travel.
    pub fn send_poll(
        &mut self,
        to: &str,
        question: &str,
        options: Vec<String>,
        max_answers: u32,
        client_id: &str,
        timeout: Duration,
    ) -> Result<Sent, SidecarError> {
        self.send(&Request::SendPoll {
            to: to.to_string(),
            question: question.to_string(),
            options,
            max_answers,
            client_id: client_id.to_string(),
        })?;
        self.wait_sent("send_poll", client_id, timeout)
    }

    /// Send one file. The sidecar uploads it and sends the message that points
    /// at it, so nothing but the path crosses the pipe.
    pub fn send_media(
        &mut self,
        to: &str,
        path: &str,
        kind: &str,
        caption: &str,
        client_id: &str,
        timeout: Duration,
    ) -> Result<Sent, SidecarError> {
        self.send(&Request::SendMedia {
            to: to.to_string(),
            path: path.to_string(),
            kind: kind.to_string(),
            caption: caption.to_string(),
            client_id: client_id.to_string(),
            forwarded: false,
        })?;
        self.wait_sent("send_media", client_id, timeout)
    }

    /// Send one file as a forward. The sidecar re-uploads it, which is what
    /// WhatsApp does when a photo is passed on.
    pub fn send_media_forwarded(
        &mut self,
        to: &str,
        path: &str,
        kind: &str,
        caption: &str,
        client_id: &str,
        timeout: Duration,
    ) -> Result<Sent, SidecarError> {
        self.send(&Request::SendMedia {
            to: to.to_string(),
            path: path.to_string(),
            kind: kind.to_string(),
            caption: caption.to_string(),
            client_id: client_id.to_string(),
            forwarded: true,
        })?;
        self.wait_sent("send_media", client_id, timeout)
    }

    /// Wait for the `sent` frame that answers this send.
    fn wait_sent(
        &self,
        what: &'static str,
        client_id: &str,
        timeout: Duration,
    ) -> Result<Sent, SidecarError> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout(what.into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Sent {
                    client_id: id,
                    id: message_id,
                    jid,
                    ts,
                } => {
                    if !client_id.is_empty() && id != client_id {
                        continue;
                    }
                    return Ok(Sent {
                        id: message_id,
                        jid,
                        ts,
                    });
                }
                Frame::Error {
                    what,
                    why,
                    client_id: id,
                } => {
                    if !client_id.is_empty() && !id.is_empty() && id != client_id {
                        continue;
                    }
                    return Err(SidecarError::Failed { what, why });
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Ask for one message's media bytes. The sidecar writes them to a file and
    /// answers with the path; the bytes never cross the pipe.
    pub fn download_media(
        &mut self,
        chat: &str,
        id: &str,
        timeout: Duration,
    ) -> Result<(String, i64), SidecarError> {
        self.send(&Request::DownloadMedia {
            chat: chat.to_string(),
            id: id.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("media_file".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::MediaFile {
                    id: file_id,
                    path,
                    size,
                    ..
                } => {
                    if file_id != id {
                        continue;
                    }
                    return Ok((path, size));
                }
                // A download failure names the message on the wire; the frame
                // type keeps that field optional, and the answer to one download
                // is the next failure, so it is taken as ours.
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Read who the account's statuses go to.
    pub fn status_privacy(&mut self, timeout: Duration) -> Result<StatusAudience, SidecarError> {
        self.send(&Request::StatusPrivacy)?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("status_privacy".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::StatusPrivacy {
                    status_rule,
                    status_listed,
                    status_default,
                } => {
                    return Ok(StatusAudience {
                        rule: status_rule,
                        listed: status_listed,
                        is_default: status_default,
                    });
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Ask the server what a channel says about itself. A jid that is not a
    /// channel comes back as a refusal with the sidecar's own sentence.
    pub fn channel_info(&mut self, id: &str, timeout: Duration) -> Result<ChannelFrame, SidecarError> {
        self.send(&Request::ChannelInfo {
            id: id.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("channel_info".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Channel { channel } => return Ok(channel),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// The numbers this account has blocked.
    pub fn blocklist(&mut self, timeout: Duration) -> Result<Vec<String>, SidecarError> {
        self.send(&Request::Blocklist)?;
        self.await_blocklist("blocklist", timeout)
    }

    /// Block or unblock one number, and answer the list the server returned.
    pub fn block(
        &mut self,
        jid: &str,
        on: bool,
        timeout: Duration,
    ) -> Result<Vec<String>, SidecarError> {
        self.send(&Request::Block {
            jid: jid.to_string(),
            on,
        })?;
        self.await_blocklist("block", timeout)
    }

    /// Wait for a blocklist answer. Both routes answer with the whole list, so
    /// there is one thing to wait for.
    fn await_blocklist(
        &mut self,
        what: &'static str,
        timeout: Duration,
    ) -> Result<Vec<String>, SidecarError> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout(what.into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Blocklist { ids } => return Ok(ids),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Make a group. The answer is the group that was made.
    pub fn group_create(
        &mut self,
        name: &str,
        participants: &[String],
        timeout: Duration,
    ) -> Result<(String, String), SidecarError> {
        self.send(&Request::GroupCreate {
            name: name.to_string(),
            participants: participants.to_vec(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("group_create".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Group { jid, subject, .. } => return Ok((jid, subject)),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Add, remove, promote or demote people in a group, and answer the members
    /// the server returned.
    pub fn group_members(
        &mut self,
        jid: &str,
        action: &str,
        participants: &[String],
        timeout: Duration,
    ) -> Result<Vec<GroupParticipant>, SidecarError> {
        self.send(&Request::GroupMembers {
            jid: jid.to_string(),
            action: action.to_string(),
            participants: participants.to_vec(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("group_members".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Group {
                    jid: answered,
                    participants,
                    ..
                } => {
                    if answered == jid {
                        return Ok(participants);
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Leave a group, and wait for the server to accept it.
    pub fn group_leave(&mut self, jid: &str, timeout: Duration) -> Result<(), SidecarError> {
        self.send(&Request::GroupLeave {
            jid: jid.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("group_leave".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::GroupLeft { jid: answered } => {
                    if answered == jid {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Create a channel. The answer is the channel itself, so the caller has its
    /// id rather than a guess at one.
    pub fn channel_create(
        &mut self,
        name: &str,
        description: Option<&str>,
        timeout: Duration,
    ) -> Result<ChannelFrame, SidecarError> {
        self.send(&Request::ChannelCreate {
            name: name.to_string(),
            description: description.map(str::to_string),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("channel_create".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Channel { channel } => return Ok(channel),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// The channels this account follows. An empty answer is a real one: it
    /// means none, not that the question failed.
    pub fn channels(&mut self, timeout: Duration) -> Result<Vec<ChannelFrame>, SidecarError> {
        self.send(&Request::Channels)?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("channels".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Channels { channels } => return Ok(channels),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// A channel's last few posts, oldest first as the server sent them.
    pub fn channel_messages(
        &mut self,
        id: &str,
        before: Option<&str>,
        count: u32,
        timeout: Duration,
    ) -> Result<Vec<ChannelPostFrame>, SidecarError> {
        self.send(&Request::ChannelMessages {
            id: id.to_string(),
            before: before.map(str::to_string),
            count,
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("channel_messages".into(), timeout));
            }
            match self.next_frame(left)? {
                // A batch answers the question it was asked; a batch for another
                // channel is not this caller's.
                Frame::ChannelMessages { id: answered, posts } => {
                    if answered == id {
                        return Ok(posts);
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Post a text status, and wait for WhatsApp to accept it.
    pub fn send_status(
        &mut self,
        kind: &str,
        text: &str,
        path: Option<&str>,
        background: Option<&str>,
        font: Option<&str>,
        client_id: &str,
        timeout: Duration,
    ) -> Result<Sent, SidecarError> {
        self.send(&Request::SendStatus {
            kind: kind.to_string(),
            text: text.to_string(),
            path: path.map(str::to_string),
            background: background.map(str::to_string),
            font: font.map(str::to_string),
            client_id: client_id.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("send_status".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::StatusPosted { id, ts, .. } => {
                    return Ok(Sent {
                        id,
                        // A status is addressed to the broadcast list, which is
                        // where the sidecar says it went.
                        jid: String::new(),
                        ts,
                    });
                }
                // A photo or video status goes out through the file-send path,
                // which answers `sent` like any other upload. The client id it
                // echoes is what says this one is ours.
                Frame::Sent {
                    client_id: answered,
                    id,
                    jid,
                    ts,
                } if answered == client_id => {
                    return Ok(Sent { id, jid, ts });
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Ask for a group's invite link, or for a new one, and wait for the server
    /// to answer with it.
    pub fn group_invite(
        &mut self,
        jid: &str,
        reset: bool,
        timeout: Duration,
    ) -> Result<String, SidecarError> {
        self.send(&Request::GroupInvite {
            jid: jid.to_string(),
            reset,
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("group_invite".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::GroupInvite {
                    jid: answered,
                    link,
                } => {
                    if answered == jid {
                        return Ok(link);
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// List the people waiting to be let into a group, and wait for the server
    /// to answer with them.
    pub fn group_requests(
        &mut self,
        jid: &str,
        timeout: Duration,
    ) -> Result<Vec<GroupParticipant>, SidecarError> {
        self.send(&Request::GroupRequests {
            jid: jid.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("group_requests".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::GroupRequests {
                    jid: answered,
                    participants,
                } => {
                    if answered == jid {
                        return Ok(participants);
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Let one person waiting into a group, or turn them away, and wait for the
    /// sidecar to say the server took it. The people still waiting come back in
    /// the answer, which the caller discards: the daemon reads the group again
    /// so the card redraws from what the server says.
    pub fn group_request(
        &mut self,
        jid: &str,
        participant: &str,
        approve: bool,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::GroupRequest {
            jid: jid.to_string(),
            participant: participant.to_string(),
            approve,
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("group_request".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::GroupRequests { jid: answered, .. } => {
                    if answered == jid {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Take a message back from everyone, and wait for the sidecar to say the
    /// server took it.
    pub fn revoke_message(
        &mut self,
        jid: &str,
        id: &str,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::RevokeMessage {
            jid: jid.to_string(),
            id: id.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("revoke_message".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Revoked { id: answered, .. } => {
                    if answered == id {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Ask for one person's presence, and wait for the sidecar to say the
    /// server took the request.
    pub fn presence_subscribe(&mut self, jid: &str, timeout: Duration) -> Result<(), SidecarError> {
        self.send(&Request::PresenceSubscribe {
            jid: jid.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("presence_subscribe".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::PresenceSubscribed { jid: answered } => {
                    if answered == jid {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Mark messages read, and wait for the sidecar to say the server took it.
    pub fn mark_read(
        &mut self,
        jid: &str,
        ids: &[String],
        sender: &str,
        ts: i64,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::MarkRead {
            jid: jid.to_string(),
            ids: ids.to_vec(),
            sender: sender.to_string(),
            ts,
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("mark_read".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::ReadMarked { jid: answered, .. } => {
                    if answered == jid {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Say that a voice note was played, and wait for the sidecar to say the
    /// server took it.
    pub fn mark_played(
        &mut self,
        jid: &str,
        id: &str,
        sender: &str,
        ts: i64,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::MarkPlayed {
            jid: jid.to_string(),
            id: id.to_string(),
            sender: sender.to_string(),
            ts,
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("mark_played".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::PlayedMarked { jid: answered, .. } => {
                    if answered == jid {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Set a chat's disappearing-message timer, and wait for the server to take
    /// it.
    pub fn disappearing(
        &mut self,
        jid: &str,
        secs: i64,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::Disappearing {
            jid: jid.to_string(),
            secs,
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("disappearing".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::DisappearingSet { jid: answered, .. } => {
                    if answered == jid {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Change what this account says about itself, and wait for the server to
    /// take it.
    pub fn profile_set(
        &mut self,
        field: &str,
        value: &str,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::ProfileSet {
            field: field.to_string(),
            value: value.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("profile_set".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::ProfileSet { .. } => return Ok(()),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Create, rename or delete a label, and wait for the server to take it.
    pub fn label_edit(
        &mut self,
        id: &str,
        name: &str,
        color: i32,
        deleted: bool,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::LabelEdit {
            id: id.to_string(),
            name: name.to_string(),
            color,
            deleted,
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("label_edit".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::LabelEdit { .. } => return Ok(()),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Ask what this account says about itself, and wait for the answer.
    pub fn profile(&mut self, timeout: Duration) -> Result<ProfileAnswer, SidecarError> {
        self.send(&Request::ProfileGet)?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("profile_get".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Profile {
                    jid,
                    pushname,
                    about,
                    devices,
                } => {
                    return Ok(ProfileAnswer {
                        jid,
                        push_name: pushname,
                        about,
                        devices,
                    });
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Say whether this account is typing in a chat.
    pub fn typing(&mut self, jid: &str, state: &str, timeout: Duration) -> Result<(), SidecarError> {
        self.send(&Request::Typing {
            jid: jid.to_string(),
            state: state.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("typing".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::TypingSet { jid: answered, .. } => {
                    if answered == jid {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Vote on a poll, and wait for the sidecar to say the server took it.
    pub fn poll_vote(
        &mut self,
        jid: &str,
        id: &str,
        sender: &str,
        ts: i64,
        from_me: bool,
        options: &[String],
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::PollVote {
            jid: jid.to_string(),
            id: id.to_string(),
            sender: sender.to_string(),
            ts,
            from_me,
            options: options.to_vec(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("poll_vote".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::PollVoted { id: answered, .. } => {
                    if answered == id {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Put an emoji on a message, and wait for the sidecar to say the server
    /// took it.
    pub fn react_message(
        &mut self,
        jid: &str,
        id: &str,
        emoji: &str,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::ReactMessage {
            jid: jid.to_string(),
            id: id.to_string(),
            emoji: emoji.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("react_message".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Reacted { id: answered, .. } => {
                    if answered == id {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Change the text of a message this account sent, and wait for the sidecar
    /// to say the server took it.
    pub fn edit_message(
        &mut self,
        jid: &str,
        id: &str,
        text: &str,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::EditMessage {
            jid: jid.to_string(),
            id: id.to_string(),
            text: text.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("edit_message".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Edited { id: answered, .. } => {
                    if answered == id {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Pin, archive or mute a chat, and wait for the sidecar to say the account
    /// took it. `until` is the end of a mute in milliseconds; absent means the
    /// chat stays muted until someone unmutes it.
    pub fn set_chat_flag(
        &mut self,
        jid: &str,
        what: &str,
        on: bool,
        until: Option<i64>,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::SetChatFlag {
            jid: jid.to_string(),
            what: what.to_string(),
            on,
            until,
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("chat_flag".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::ChatFlag { jid: answered, .. } => {
                    if answered == jid {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Change one thing about a group, and wait for the server to accept it.
    pub fn group_set(
        &mut self,
        jid: &str,
        field: &str,
        value: &str,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::GroupSet {
            jid: jid.to_string(),
            field: field.to_string(),
            value: value.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("group_set".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::GroupSet {
                    jid: answered, ..
                } => {
                    if answered == jid {
                        return Ok(());
                    }
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Follow or unfollow a channel, and wait for the server to accept it.
    pub fn channel_follow(
        &mut self,
        id: &str,
        on: bool,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::ChannelFollow {
            id: id.to_string(),
            on,
        })?;
        self.await_channel_write("channel_follow", id, on, timeout)
    }

    /// Mute or unmute a channel, and wait for the server to accept it.
    pub fn channel_mute(
        &mut self,
        id: &str,
        on: bool,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        self.send(&Request::ChannelMute {
            id: id.to_string(),
            on,
        })?;
        self.await_channel_write("channel_mute", id, on, timeout)
    }

    /// Wait for the answer to a channel write. The answer names the channel and
    /// the state the server took, so a reply for a different channel or the
    /// opposite state is not taken as ours.
    fn await_channel_write(
        &mut self,
        what: &'static str,
        id: &str,
        on: bool,
        timeout: Duration,
    ) -> Result<(), SidecarError> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout(what.into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::ChannelFollow { id: answered, on: accepted }
                | Frame::ChannelMute { id: answered, on: accepted }
                    if answered == id && accepted == on =>
                {
                    return Ok(())
                }
                Frame::ChannelFollow { .. } | Frame::ChannelMute { .. } => continue,
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Change one privacy setting, and read back what the server took.
    pub fn privacy_set(
        &mut self,
        field: &str,
        value: &str,
        timeout: Duration,
    ) -> Result<PrivacyFrame, SidecarError> {
        self.send(&Request::PrivacySet {
            field: field.to_string(),
            value: value.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("privacy_set".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Privacy { privacy } => return Ok(privacy),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Read the account's privacy settings.
    pub fn privacy(&mut self, timeout: Duration) -> Result<PrivacyFrame, SidecarError> {
        self.send(&Request::PrivacyGet)?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("privacy_get".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Privacy { privacy } => return Ok(privacy),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Ask the server what a group says about itself: its subject and who is in
    /// it. This is a request every time, because whatsmeow keeps no copy.
    pub fn group_info(
        &mut self,
        jid: &str,
        timeout: Duration,
    ) -> Result<GroupFacts, SidecarError> {
        self.send(&Request::GroupInfo {
            jid: jid.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("group_info".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Group {
                    jid: answered,
                    subject,
                    participants,
                    locked,
                    announce,
                    join_approval,
                    member_add_mode,
                    topic,
                    disappearing,
                } => {
                    if answered != jid {
                        continue;
                    }
                    let rules = GroupRules {
                        locked,
                        announce,
                        join_approval,
                        member_add_mode,
                    };
                    return Ok(GroupFacts {
                        subject,
                        topic,
                        participants,
                        rules,
                        disappearing_secs: disappearing.max(0) as u32,
                    });
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Ask the sidecar to decode a media file it wrote into a small RGB grid.
    /// The answer is the grid size and the bytes, three a pixel, row major.
    pub fn media_tile(
        &mut self,
        path: &str,
        cols: u16,
        rows: u16,
        timeout: Duration,
    ) -> Result<(u16, u16, Vec<u8>), SidecarError> {
        self.send(&Request::MediaTile {
            path: path.to_string(),
            cols,
            rows,
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("media_tile".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Tile {
                    path: tile_path,
                    width,
                    height,
                    rgb,
                } => {
                    if tile_path != path {
                        continue;
                    }
                    return Ok((width, height, rgb));
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Ask the sidecar to exit, then make sure it has.
    pub fn shutdown(mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        let _ = self.send(&Request::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(status)) => return Ok(Some(status)),
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(e),
            }
        }
        let _ = self.child.kill();
        self.child.wait().map(Some)
    }
}

/// What WhatsApp said about a message that was accepted.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub id: String,
    pub jid: String,
    pub ts: i64,
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        // A sidecar outliving its backend would hold the session against a
        // second start.
        let _ = self.send(&Request::Shutdown);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
fn open_pipe(name: &str) -> Result<std::fs::File, SidecarError> {
    let path = format!(r"\\.\pipe\{name}");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(&path) {
            Ok(file) => return Ok(file),
            Err(e) => {
                if Instant::now() >= deadline {
                    return Err(SidecarError::Spawn(format!("{path}: {e}")));
                }
                // The sidecar has to be listening before the pipe exists.
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pair_frame_is_the_end_of_the_flow_not_another_code() {
        let frame: Frame = serde_json::from_str(r#"{"t":"pair","jid":"9199@s.whatsapp.net"}"#)
            .expect("a pair frame");
        assert_eq!(
            Sidecar::qr_step(frame),
            Some(QrStep::Paired {
                jid: "9199@s.whatsapp.net".to_string()
            })
        );
    }

    #[test]
    fn requests_serialize_to_the_frames_the_sidecar_reads() {
        assert_eq!(Request::PairStart.to_line(), "{\"t\":\"pair_start\"}\n");
        assert_eq!(Request::State.to_line(), "{\"t\":\"state\"}\n");
        assert_eq!(Request::ListChats.to_line(), "{\"t\":\"list_chats\"}\n");
        assert_eq!(Request::Logout.to_line(), "{\"t\":\"logout\"}\n");
        assert_eq!(Request::Shutdown.to_line(), "{\"t\":\"shutdown\"}\n");
        assert_eq!(
            Request::SendMedia {
                to: "9199@s.whatsapp.net".into(),
                path: "a.jpg".into(),
                kind: "image".into(),
                caption: "hi".into(),
                client_id: "c1".into(),
                forwarded: false,
            }
            .to_line(),
            "{\"t\":\"send_media\",\"to\":\"9199@s.whatsapp.net\",\"path\":\"a.jpg\",\"kind\":\"image\",\"caption\":\"hi\",\"client_id\":\"c1\"}\n"
        );
        assert_eq!(
            Request::SendMedia {
                to: "9199@s.whatsapp.net".into(),
                path: "a.jpg".into(),
                kind: "image".into(),
                caption: "".into(),
                client_id: "c2".into(),
                forwarded: true,
            }
            .to_line(),
            "{\"t\":\"send_media\",\"to\":\"9199@s.whatsapp.net\",\"path\":\"a.jpg\",\"kind\":\"image\",\"caption\":\"\",\"client_id\":\"c2\",\"forwarded\":true}\n"
        );
        assert_eq!(Request::PrivacyGet.to_line(), "{\"t\":\"privacy_get\"}\n");
        assert_eq!(
            Request::PrivacySet {
                field: "last_seen".into(),
                value: "contacts".into(),
            }
            .to_line(),
            "{\"t\":\"privacy_set\",\"field\":\"last_seen\",\"value\":\"contacts\"}\n"
        );
        assert_eq!(
            Request::StatusPrivacy.to_line(),
            "{\"t\":\"status_privacy\"}\n"
        );
        assert_eq!(
            Request::GroupInfo {
                jid: "1@g.us".into()
            }
            .to_line(),
            "{\"t\":\"group_info\",\"jid\":\"1@g.us\"}\n"
        );
        assert_eq!(
            Request::GroupInvite {
                jid: "1@g.us".into(),
                reset: false,
            }
            .to_line(),
            "{\"t\":\"group_invite\",\"jid\":\"1@g.us\",\"reset\":false}\n"
        );
        assert_eq!(
            Request::GroupRequests {
                jid: "1@g.us".into(),
            }
            .to_line(),
            "{\"t\":\"group_requests\",\"jid\":\"1@g.us\"}\n"
        );
        assert_eq!(
            Request::GroupRequest {
                jid: "1@g.us".into(),
                participant: "9199@s.whatsapp.net".into(),
                approve: true,
            }
            .to_line(),
            "{\"t\":\"group_request\",\"jid\":\"1@g.us\",\"participant\":\"9199@s.whatsapp.net\",\"approve\":true}\n"
        );
        assert_eq!(
            Request::GroupRequest {
                jid: "1@g.us".into(),
                participant: "9199@s.whatsapp.net".into(),
                approve: false,
            }
            .to_line(),
            "{\"t\":\"group_request\",\"jid\":\"1@g.us\",\"participant\":\"9199@s.whatsapp.net\",\"approve\":false}\n"
        );
        assert_eq!(
            Request::SetChatFlag {
                jid: "9199@s.whatsapp.net".into(),
                what: "pin".into(),
                on: true,
                until: None,
            }
            .to_line(),
            "{\"t\":\"chat_flag\",\"jid\":\"9199@s.whatsapp.net\",\"what\":\"pin\",\"on\":true}\n"
        );
        assert_eq!(
            Request::SetChatFlag {
                jid: "9199@s.whatsapp.net".into(),
                what: "mute".into(),
                on: true,
                until: Some(1_700_000_000_000),
            }
            .to_line(),
            "{\"t\":\"chat_flag\",\"jid\":\"9199@s.whatsapp.net\",\"what\":\"mute\",\"on\":true,\"until\":1700000000000}\n"
        );
        assert_eq!(
            Request::GroupSet {
                jid: "1@g.us".into(),
                field: "name".into(),
                value: "the group".into(),
            }
            .to_line(),
            "{\"t\":\"group_set\",\"jid\":\"1@g.us\",\"field\":\"name\",\"value\":\"the group\"}\n"
        );
        assert_eq!(
            Request::ChannelInfo {
                id: "1203630@newsletter".into()
            }
            .to_line(),
            "{\"t\":\"channel_info\",\"id\":\"1203630@newsletter\"}\n"
        );
        assert_eq!(Request::Channels.to_line(), "{\"t\":\"channels\"}\n");
        assert_eq!(
            Request::Blocklist.to_line(),
            "{\"t\":\"blocklist\"}\n"
        );
        assert_eq!(
            Request::Block {
                jid: "9199@s.whatsapp.net".into(),
                on: true,
            }
            .to_line(),
            "{\"t\":\"block\",\"jid\":\"9199@s.whatsapp.net\",\"on\":true}\n"
        );
        assert_eq!(
            Request::GroupCreate {
                name: "the group".into(),
                participants: vec!["9199@s.whatsapp.net".into()],
            }
            .to_line(),
            "{\"t\":\"group_create\",\"name\":\"the group\",\"participants\":[\"9199@s.whatsapp.net\"]}\n"
        );
        assert_eq!(
            Request::GroupLeave {
                jid: "1@g.us".into()
            }
            .to_line(),
            "{\"t\":\"group_leave\",\"jid\":\"1@g.us\"}\n"
        );
        assert_eq!(
            Request::GroupMembers {
                jid: "1@g.us".into(),
                action: "add".into(),
                participants: vec!["9199@s.whatsapp.net".into()],
            }
            .to_line(),
            "{\"t\":\"group_members\",\"jid\":\"1@g.us\",\"action\":\"add\",\"participants\":[\"9199@s.whatsapp.net\"]}\n"
        );
        assert_eq!(
            Request::ChannelCreate {
                name: "notes".into(),
                description: Some("what I am building".into()),
            }
            .to_line(),
            "{\"t\":\"channel_create\",\"name\":\"notes\",\"description\":\"what I am building\"}\n"
        );
        assert_eq!(
            Request::SendStatus {
                kind: "text".into(),
                text: "hello".into(),
                path: None,
                background: None,
                font: None,
                client_id: "c1".into(),
            }
            .to_line(),
            "{\"t\":\"send_status\",\"kind\":\"text\",\"text\":\"hello\",\"client_id\":\"c1\"}\n"
        );
        assert_eq!(
            Request::SendStatus {
                kind: "image".into(),
                text: "".into(),
                path: Some("C:\\a.jpg".into()),
                background: None,
                font: None,
                client_id: "c2".into(),
            }
            .to_line(),
            "{\"t\":\"send_status\",\"kind\":\"image\",\"text\":\"\",\"path\":\"C:\\\\a.jpg\",\"client_id\":\"c2\"}\n"
        );
        assert_eq!(
            Request::ChannelFollow {
                id: "1203630@newsletter".into(),
                on: true,
            }
            .to_line(),
            "{\"t\":\"channel_follow\",\"id\":\"1203630@newsletter\",\"on\":true}\n"
        );
        assert_eq!(
            Request::ChannelMute {
                id: "1203630@newsletter".into(),
                on: false,
            }
            .to_line(),
            "{\"t\":\"channel_mute\",\"id\":\"1203630@newsletter\",\"on\":false}\n"
        );
        assert_eq!(
            Request::ChannelMessages {
                id: "1203630@newsletter".into(),
                before: None,
                count: 30,
            }
            .to_line(),
            "{\"t\":\"channel_messages\",\"id\":\"1203630@newsletter\",\"count\":30}\n"
        );
        assert_eq!(
            Request::ChannelMessages {
                id: "1203630@newsletter".into(),
                before: Some("99".into()),
                count: 10,
            }
            .to_line(),
            "{\"t\":\"channel_messages\",\"id\":\"1203630@newsletter\",\"before\":\"99\",\"count\":10}\n"
        );
        assert_eq!(
            Request::MediaTile {
                path: "a.jpg".into(),
                cols: 40,
                rows: 20,
            }
            .to_line(),
            "{\"t\":\"media_tile\",\"path\":\"a.jpg\",\"cols\":40,\"rows\":20}\n"
        );
        assert_eq!(
            Request::SendPoll {
                to: "9199@s.whatsapp.net".into(),
                question: "where do we eat".into(),
                options: vec!["thai".into(), "noodles".into()],
                max_answers: 1,
                client_id: "p1".into(),
            }
            .to_line(),
            "{\"t\":\"send_poll\",\"to\":\"9199@s.whatsapp.net\",\"question\":\"where do we eat\",\"options\":[\"thai\",\"noodles\"],\"max_answers\":1,\"client_id\":\"p1\"}\n"
        );
        assert_eq!(
            Request::SendText {
                to: "9199@s.whatsapp.net".into(),
                text: "hi".into(),
                client_id: "c1".into(),
                reply_to: None,
                reply_sender: None,
                reply_text: None,
                forwarded: false,
            }
            .to_line(),
            "{\"t\":\"send_text\",\"to\":\"9199@s.whatsapp.net\",\"text\":\"hi\",\"client_id\":\"c1\"}\n",
            "a plain send is the frame it always was: the reply and forward fields are skipped"
        );
        assert_eq!(
            Request::SendText {
                to: "9199@s.whatsapp.net".into(),
                text: "hi".into(),
                client_id: "c3".into(),
                reply_to: None,
                reply_sender: None,
                reply_text: None,
                forwarded: true,
            }
            .to_line(),
            "{\"t\":\"send_text\",\"to\":\"9199@s.whatsapp.net\",\"text\":\"hi\",\"client_id\":\"c3\",\"forwarded\":true}\n"
        );
        assert_eq!(
            Request::SendText {
                to: "9199@s.whatsapp.net".into(),
                text: "hi".into(),
                client_id: "c2".into(),
                reply_to: Some("ABC".into()),
                reply_sender: Some("9188@s.whatsapp.net".into()),
                reply_text: Some("what they said".into()),
                forwarded: false,
            }
            .to_line(),
            "{\"t\":\"send_text\",\"to\":\"9199@s.whatsapp.net\",\"text\":\"hi\",\"client_id\":\"c2\",\"reply_to\":\"ABC\",\"reply_sender\":\"9188@s.whatsapp.net\",\"reply_text\":\"what they said\"}\n"
        );
    }

    #[test]
    fn every_sidecar_frame_parses_into_its_own_variant() {
        let cases = [
            (r#"{"t":"ready","store":"C:\\j\\session.db","paired":false}"#, "ready"),
            (r#"{"t":"qr","code":"2@abc,def,ghi","timeout":60}"#, "qr"),
            (r#"{"t":"pair","jid":"9199@s.whatsapp.net"}"#, "pair"),
            (r#"{"t":"chats","chats":[{"jid":"9199@s.whatsapp.net","name":"A","unread":2,"last_ts":17}]}"#, "chats"),
            (r#"{"t":"state","connected":true,"logged_in":true}"#, "state"),
            (r#"{"t":"sent","client_id":"c1","id":"3EB0","jid":"9199@s.whatsapp.net","ts":17}"#, "sent"),
            (r#"{"t":"media","chat":"9199@s.whatsapp.net","id":"3EB3","kind":"image","mime":"image/jpeg","caption":"look","size":1234,"ts":22}"#, "media"),
            (r#"{"t":"media_file","chat":"9199@s.whatsapp.net","id":"3EB3","path":"a.jpg","size":1234}"#, "media_file"),
            (r#"{"t":"contact","jid":"9199@s.whatsapp.net","name":"Aarav"}"#, "contact"),
            (
                r#"{"t":"tile","path":"a.jpg","width":2,"height":1,"rgb":"AQIDBAUG"}"#,
                "tile",
            ),
            (
                r#"{"t":"group","jid":"1@g.us","subject":"the group","participants":[{"jid":"9@s.whatsapp.net","admin":true},{"jid":"8@s.whatsapp.net"}]}"#,
                "group",
            ),
            (
                r#"{"t":"privacy","privacy":{"last_seen":"contacts","profile_photo":"contacts","status":"contacts","read_receipts":"all","group_add":"contact_blacklist"}}"#,
                "privacy",
            ),
            (
                r#"{"t":"status_privacy","status_rule":"blacklist","status_listed":3}"#,
                "status_privacy",
            ),
            (
                r#"{"t":"channel","channel":{"id":"1203630@newsletter","name":"Aarav's channel","description":"notes","subscribers":4200,"verified":true,"invite":"AABBCC"}}"#,
                "channel",
            ),
            (
                r#"{"t":"channels","channels":[{"id":"1203630@newsletter","name":"one"},{"id":"1203631@newsletter","name":"two"}]}"#,
                "channels",
            ),
            (
                r#"{"t":"channel_messages","id":"1203630@newsletter","posts":[{"id":"101","text":"hello","ts":1700000000000}]}"#,
                "channel_messages",
            ),
            (
                r#"{"t":"status_posted","client_id":"c1","id":"3EB9","ts":1700000000000}"#,
                "status_posted",
            ),
            (r#"{"t":"group_left","jid":"1@g.us"}"#, "group_left"),
            (
                r#"{"t":"blocklist","ids":["9199@s.whatsapp.net"]}"#,
                "blocklist",
            ),
            (
                r#"{"t":"group_invite","jid":"1@g.us","link":"https://chat.whatsapp.com/ABC"}"#,
                "group_invite",
            ),
            (
                r#"{"t":"group_set","jid":"1@g.us","subject":"the group"}"#,
                "group_set",
            ),
            (
                r#"{"t":"group_requests","jid":"1@g.us","participants":[{"jid":"9@s.whatsapp.net"}]}"#,
                "group_requests",
            ),
            (
                r#"{"t":"channel_follow","id":"1203630@newsletter","on":true}"#,
                "channel_follow",
            ),
            (
                r#"{"t":"channel_mute","id":"1203630@newsletter"}"#,
                "channel_mute",
            ),
            (r#"{"t":"conversation","chat":"9199@s.whatsapp.net","name":"Aarav","unread":2,"ts":20}"#, "conversation"),
            (r#"{"t":"history_message","chat":"9199@s.whatsapp.net","id":"3EB2","from":"9199@s.whatsapp.net","from_me":false,"text":"old","ts":21}"#, "history_message"),
            (r#"{"t":"receipt","chat":"9199@s.whatsapp.net","from":"9199@s.whatsapp.net","ids":["3EB1"],"kind":"read","ts":19}"#, "receipt"),
            (r#"{"t":"message","chat":"9199@s.whatsapp.net","id":"3EB1","from":"9199@s.whatsapp.net","from_me":false,"text":"hello","ts":18,"push_name":"Aarav"}"#, "message"),
            (r#"{"t":"unsupported","what":"list_chats","why":"not paired"}"#, "unsupported"),
            (r#"{"t":"error","what":"send_text","why":"no route","client_id":"c1"}"#, "error"),
            (
                r#"{"t":"chat_flag","jid":"9199@s.whatsapp.net","what":"pin","on":true}"#,
                "chat_flag",
            ),
            (
                r#"{"t":"edited","jid":"9199@s.whatsapp.net","id":"ABC"}"#,
                "edited",
            ),
            (
                r#"{"t":"revoked","jid":"9199@s.whatsapp.net","id":"ABC"}"#,
                "revoked",
            ),
            (r#"{"t":"bye"}"#, "bye"),
        ];
        for (json, tag) in cases {
            let frame: Frame = serde_json::from_str(json).unwrap_or_else(|e| panic!("{tag}: {e}"));
            let matched = match (&frame, tag) {
                (Frame::Ready { .. }, "ready")
                | (Frame::Qr { .. }, "qr")
                | (Frame::Pair { .. }, "pair")
                | (Frame::Chats { .. }, "chats")
                | (Frame::State { .. }, "state")
                | (Frame::Sent { .. }, "sent")
                | (Frame::Message { .. }, "message")
                | (Frame::Receipt { .. }, "receipt")
                | (Frame::Conversation { .. }, "conversation")
                | (Frame::Contact { .. }, "contact")
                | (Frame::Tile { .. }, "tile")
                | (Frame::Group { .. }, "group")
                | (Frame::Privacy { .. }, "privacy")
                | (Frame::StatusPrivacy { .. }, "status_privacy")
                | (Frame::Channel { .. }, "channel")
                | (Frame::Channels { .. }, "channels")
                | (Frame::ChannelMessages { .. }, "channel_messages")
                | (Frame::StatusPosted { .. }, "status_posted")
                | (Frame::GroupLeft { .. }, "group_left")
                | (Frame::GroupInvite { .. }, "group_invite")
                | (Frame::GroupSet { .. }, "group_set")
                | (Frame::GroupRequests { .. }, "group_requests")
                | (Frame::ChatFlag { .. }, "chat_flag")
                | (Frame::Edited { .. }, "edited")
                | (Frame::Revoked { .. }, "revoked")
                | (Frame::Blocklist { .. }, "blocklist")
                | (Frame::ChannelFollow { .. }, "channel_follow")
                | (Frame::ChannelMute { .. }, "channel_mute")
                | (Frame::Media { .. }, "media")
                | (Frame::MediaFile { .. }, "media_file")
                | (Frame::HistoryMessage { .. }, "history_message")
                | (Frame::Unsupported { .. }, "unsupported")
                | (Frame::Error { .. }, "error")
                | (Frame::Bye, "bye") => true,
                _ => false,
            };
            assert!(matched, "{tag} parsed as {frame:?}");
        }
    }

    #[test]
    fn a_status_privacy_frame_keeps_the_rule_and_how_many_it_names() {
        let frame: Frame = serde_json::from_str(
            r#"{"t":"status_privacy","status_rule":"blacklist","status_listed":3}"#,
        )
        .expect("a status privacy frame");
        match frame {
            Frame::StatusPrivacy {
                status_rule,
                status_listed,
                status_default,
            } => {
                assert_eq!(status_rule, "blacklist");
                assert_eq!(status_listed, 3);
                assert!(!status_default, "the field is absent, so it is false");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_posted_status_keeps_the_id_the_server_gave_it() {
        let frame: Frame = serde_json::from_str(
            r#"{"t":"status_posted","client_id":"c1","id":"3EB9","ts":1700000000000}"#,
        )
        .expect("a posted status");
        match frame {
            Frame::StatusPosted { client_id, id, ts } => {
                assert_eq!(client_id, "c1");
                assert_eq!(id, "3EB9");
                assert_eq!(ts, 1_700_000_000_000);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_unfollow_answer_without_its_flag_is_read_as_off() {
        // The sidecar omits `on` when it is false, so an unfollow arrives bare.
        // Reading that as "on" would draw the opposite of what happened.
        let frame: Frame =
            serde_json::from_str(r#"{"t":"channel_follow","id":"1@newsletter"}"#)
                .expect("an unfollow answer");
        match frame {
            Frame::ChannelFollow { id, on } => {
                assert_eq!(id, "1@newsletter");
                assert!(!on);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_channel_backfill_keeps_its_posts_and_says_which_channel_they_are_for() {
        let frame: Frame = serde_json::from_str(
            r#"{"t":"channel_messages","id":"1203630@newsletter","posts":[{"id":"101","text":"hello","ts":1700000000000},{"id":"100","text":"older"}]}"#,
        )
        .expect("a channel backfill");
        match frame {
            Frame::ChannelMessages { id, posts } => {
                assert_eq!(id, "1203630@newsletter");
                assert_eq!(posts.len(), 2);
                assert_eq!(posts[0].id, "101");
                assert_eq!(posts[0].text, "hello");
                assert_eq!(posts[0].ts, 1_700_000_000_000);
                assert_eq!(posts[1].ts, 0, "a post with no time says zero, not now");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_channel_list_keeps_the_order_the_server_sent() {
        let frame: Frame = serde_json::from_str(
            r#"{"t":"channels","channels":[{"id":"1203630@newsletter","name":"one"},{"id":"1203631@newsletter","name":"two"}]}"#,
        )
        .expect("a channel list");
        match frame {
            Frame::Channels { channels } => {
                assert_eq!(channels.len(), 2);
                assert_eq!(channels[0].name, "one");
                assert_eq!(channels[1].id, "1203631@newsletter");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_empty_channel_list_is_an_answer_not_a_failure() {
        // The sidecar omits an empty slice, so following no channels arrives as
        // a bare frame. That must decode to an empty list, not an error.
        let frame: Frame =
            serde_json::from_str(r#"{"t":"channels"}"#).expect("a bare channel list");
        match frame {
            Frame::Channels { channels } => assert!(channels.is_empty()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_channel_frame_keeps_the_name_the_count_and_the_check_mark() {
        let frame: Frame = serde_json::from_str(
            r#"{"t":"channel","channel":{"id":"1203630@newsletter","name":"Aarav's channel","description":"notes","subscribers":4200,"verified":true,"invite":"AABBCC"}}"#,
        )
        .expect("a channel frame");
        match frame {
            Frame::Channel { channel } => {
                assert_eq!(channel.id, "1203630@newsletter");
                assert_eq!(channel.name, "Aarav's channel");
                assert_eq!(channel.subscribers, 4200);
                assert!(channel.verified);
                assert_eq!(channel.invite.as_deref(), Some("AABBCC"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_channel_frame_with_no_invite_is_still_a_channel() {
        // The sidecar omits empty fields, so a channel nobody gave a link for
        // arrives without them. Missing must not be an error.
        let frame: Frame = serde_json::from_str(r#"{"t":"channel","channel":{"id":"1@newsletter"}}"#)
            .expect("a bare channel frame");
        match frame {
            Frame::Channel { channel } => {
                assert_eq!(channel.name, "");
                assert_eq!(channel.subscribers, 0);
                assert_eq!(channel.invite, None);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_privacy_frame_keeps_the_transports_own_words() {
        let frame: Frame = serde_json::from_str(
            r#"{"t":"privacy","privacy":{"last_seen":"contacts","profile_photo":"contacts","status":"contacts","read_receipts":"all","group_add":"contact_blacklist"}}"#,
        )
        .expect("a privacy frame");
        match frame {
            Frame::Privacy { privacy } => {
                assert_eq!(privacy.last_seen, "contacts");
                assert_eq!(privacy.group_add, "contact_blacklist");
                assert_eq!(privacy.read_receipts, "all");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_group_frame_keeps_the_subject_and_who_is_in_it() {
        let frame: Frame = serde_json::from_str(
            r#"{"t":"group","jid":"1@g.us","subject":"the group","locked":true,"participants":[{"jid":"9@s.whatsapp.net","admin":true},{"jid":"8@s.whatsapp.net"}]}"#,
        )
        .expect("a group frame");
        match frame {
            Frame::Group {
                jid,
                subject,
                participants,
                locked,
                announce,
                join_approval,
                member_add_mode,
                topic,
                disappearing,
            } => {
                assert_eq!(jid, "1@g.us");
                assert_eq!(
                    disappearing, 0,
                    "a group frame that says nothing about a timer is off"
                );
                assert_eq!(subject, "the group");
                assert_eq!(participants.len(), 2);
                assert!(participants[0].admin);
                assert!(!participants[1].admin, "a plain member is not an admin");
                assert!(locked, "the frame says the group is locked");
                assert!(!announce, "a field the sidecar leaves out is not a yes");
                assert!(!join_approval, "nor is an absent approval flag");
                assert_eq!(topic, "", "a group that says nothing has no topic");
                assert_eq!(member_add_mode, "", "nor is an absent add mode a value");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_tile_frame_keeps_its_pixels_in_row_order() {
        // Base64, exactly as the sidecar sends it. The array form this test used
        // to assume is the shape the first real end-to-end run proved wrong.
        let frame: Frame = serde_json::from_str(
            r#"{"t":"tile","path":"a.jpg","width":2,"height":2,"rgb":"AAAA////CQkJAQID"}"#,
        )
        .unwrap();
        match frame {
            Frame::Tile {
                path,
                width,
                height,
                rgb,
            } => {
                assert_eq!(path, "a.jpg");
                assert_eq!((width, height), (2, 2));
                assert_eq!(rgb.len(), 12, "three bytes a pixel");
                assert_eq!(&rgb[3..6], &[255, 255, 255], "second pixel is white");
                assert_eq!(&rgb[9..12], &[1, 2, 3], "last pixel is its own colour");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_qr_frame_keeps_its_code_verbatim() {
        let frame: Frame =
            serde_json::from_str(r#"{"t":"qr","code":"2@AbC+/=,x,y","timeout":20}"#).unwrap();
        match frame {
            Frame::Qr { code, timeout } => {
                assert_eq!(code, "2@AbC+/=,x,y");
                assert_eq!(timeout, 20);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_unknown_frame_is_an_error_not_a_shrug() {
        let err = serde_json::from_str::<Frame>(r#"{"t":"something_new"}"#).unwrap_err();
        assert!(err.to_string().contains("something_new"));
    }

    /// A send confirmed without a message id is a broken host, not a sent
    /// message: the row would look delivered and have nothing to edit, revoke or
    /// react to later. The frame fails to parse and the error names the field.
    #[test]
    fn a_sent_frame_without_a_message_id_is_refused() {
        let line = r#"{"t":"sent","client_id":"c1","jid":"9199@s.whatsapp.net","ts":1}"#;
        let err = serde_json::from_str::<Frame>(line).unwrap_err();
        assert!(
            err.to_string().contains("id"),
            "the message should name the missing field, got: {err}"
        );
    }

    #[test]
    fn a_refusal_carries_its_reason() {
        let err = SidecarError::Refused {
            what: "list_chats".into(),
            why: "this store is not paired".into(),
        };
        assert_eq!(
            err.to_string(),
            "the sidecar answered list_chats with: this store is not paired"
        );
    }

    /// The sidecar is a Go program with its own switch over frame names, and
    /// nothing but this test compares the two sides. `SetChatFlag` went out as
    /// `set_chat_flag` while the sidecar answered `chat_flag`, so pinning,
    /// muting and archiving were refused with "the sidecar does not know that
    /// frame" on the host this client runs. Every request the client can send
    /// has to be a case the sidecar answers.
    #[test]
    fn every_request_is_a_frame_the_sidecar_answers() {
        let go = include_str!("../../../sidecar/main.go");
        let mut answered: Vec<String> = Vec::new();
        for line in go.lines() {
            let line = line.trim();
            let Some(rest) = line.strip_prefix("case ") else {
                continue;
            };
            for part in rest.split(',') {
                let part = part.trim().trim_end_matches(':').trim();
                if let Some(name) = part.strip_prefix('"').and_then(|p| p.strip_suffix('"')) {
                    answered.push(name.to_string());
                }
            }
        }
        assert!(
            answered.len() >= 30,
            "the Go switch should have been found, saw {} names",
            answered.len()
        );

        let source = include_str!("lib.rs");
        let start = source
            .find("pub enum Request {")
            .expect("the request enum is here");
        let mut names: Vec<String> = Vec::new();
        let mut renamed: Option<String> = None;
        for line in source[start..].lines().skip(1) {
            if line == "}" {
                break;
            }
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("#[serde(rename = \"") {
                renamed = rest.split('\"').next().map(str::to_string);
                continue;
            }
            let first = line
                .split(|c: char| c.is_whitespace() || c == '{' || c == ',')
                .next();
            let Some(first) = first else { continue };
            let is_variant = first.starts_with(|c: char| c.is_ascii_uppercase())
                && first.chars().all(|c| c.is_ascii_alphanumeric());
            if !is_variant {
                renamed = None;
                continue;
            }
            names.push(match renamed.take() {
                Some(name) => name,
                None => {
                    let mut out = String::new();
                    for (i, c) in first.char_indices() {
                        if i > 0 && c.is_ascii_uppercase() {
                            out.push('_');
                        }
                        out.push(c.to_ascii_lowercase());
                    }
                    out
                }
            });
        }
        assert!(
            names.len() >= 40,
            "the request enum should have been found, saw {} variants",
            names.len()
        );
        let unknown: Vec<&String> = names
            .iter()
            .filter(|name| !answered.contains(name))
            .collect();
        assert!(
            unknown.is_empty(),
            "the sidecar answers no case for these requests: {unknown:?}"
        );
    }

    /// The other half of the guard above: the daemon parses the sidecar's frames
    /// by name, and a frame this enum does not know is dropped without a word.
    /// Every `T:` the Go side sends has to be a variant here.
    #[test]
    fn every_frame_the_sidecar_sends_is_one_this_crate_parses() {
        let source = include_str!("lib.rs");
        let start = source
            .find("pub enum Frame {")
            .expect("the frame enum is here");
        let mut known: Vec<String> = Vec::new();
        let mut renamed: Option<String> = None;
        for line in source[start..].lines().skip(1) {
            if line == "}" {
                break;
            }
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("#[serde(rename = \"") {
                renamed = rest.split('\"').next().map(str::to_string);
                continue;
            }
            let first = line
                .split(|c: char| c.is_whitespace() || c == '{' || c == '(' || c == ',')
                .next();
            let Some(first) = first else { continue };
            let is_variant = first.starts_with(|c: char| c.is_ascii_uppercase())
                && first.chars().all(|c| c.is_ascii_alphanumeric());
            if !is_variant {
                renamed = None;
                continue;
            }
            known.push(match renamed.take() {
                Some(name) => name,
                None => {
                    let mut out = String::new();
                    for (i, c) in first.char_indices() {
                        if i > 0 && c.is_ascii_uppercase() {
                            out.push('_');
                        }
                        out.push(c.to_ascii_lowercase());
                    }
                    out
                }
            });
        }
        assert!(
            known.len() >= 40,
            "the frame enum should have been found, saw {}",
            known.len()
        );

        let mut sent: Vec<String> = Vec::new();
        for go in [
            include_str!("../../../sidecar/main.go"),
            include_str!("../../../sidecar/session.go"),
        ] {
            let mut rest = go;
            while let Some(at) = rest.find("Frame{") {
                rest = &rest[at + "Frame{".len()..];
                let window = &rest[..rest.len().min(240)];
                let Some(t) = window.find("T:") else { continue };
                let after = window[t + 2..].trim_start();
                let Some(after) = after.strip_prefix('"') else { continue };
                let Some(end) = after.find('"') else { continue };
                let name = &after[..end];
                if !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit())
                {
                    sent.push(name.to_string());
                }
            }
        }
        assert!(
            sent.len() >= 40,
            "the Go frames should have been found, saw {}",
            sent.len()
        );
        let unknown: Vec<&String> = sent.iter().filter(|name| !known.contains(name)).collect();
        assert!(
            unknown.is_empty(),
            "the sidecar sends frames this crate does not parse: {unknown:?}"
        );
    }
}
