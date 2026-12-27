//! The seam between joney's backend and whatever holds the WhatsApp session.
//!
//! Two things can hold a session: the GOWA bridge, which joney started with,
//! and the sidecar over whatsmeow, which it is moving to. The backend must not
//! care which. This crate is the only place that decides what "holding a
//! session" means, and it holds no implementation: the bridge implements it in
//! `joney-bridge`, the sidecar implements it in `joney-sidecar`.
//!
//! The rule the trait exists to enforce: a host that cannot do something says
//! so. There is no default method that returns a plausible empty value, and no
//! method returns `Ok(())` for work it did not do.

use std::future::Future;
use std::pin::Pin;

/// A host's answer, boxed so the trait stays object-safe. The daemon holds one
/// `Arc<dyn SessionHost>` and does not know which implementation it has.
pub type SessionFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, SessionError>> + Send + 'a>>;

/// A pairing offer. The two hosts produce different shapes, so both are here
/// rather than one being faked into the other.
#[derive(Debug, Clone, PartialEq)]
pub enum Pairing {
    /// The raw string a phone scans, from the sidecar. Whoever draws it decides
    /// how: the TUI already has a QR encoder.
    Code { code: String, expires_in: u32 },
    /// The phone scanned and the session is paired, so there is no code left to
    /// draw. `me` is the jid it paired as.
    Paired { me: String },
    /// A PNG the bridge rendered and served. Kept because that is genuinely
    /// what GOWA hands back, and re-encoding it would be pointless work.
    Png {
        png: Vec<u8>,
        expires_in: u32,
        source: String,
    },
}

/// Whether there is a session, and whether it is up.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionState {
    /// A device is paired. False means someone has to scan a code.
    pub paired: bool,
    /// The session is connected right now.
    pub connected: bool,
    /// The account the session belongs to, when it is known.
    pub me: String,
}

/// One message, as the session reported it.
///
/// No formatting, no truncation, no decoding: what arrived, exactly as the
/// session saw it.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionMessage {
    pub chat: String,
    pub id: String,
    pub from: String,
    pub from_me: bool,
    pub text: String,
    pub ts: i64,
    pub push_name: String,
}

/// A delivery, read or played receipt for one or more messages.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionReceipt {
    pub chat: String,
    pub from: String,
    pub ids: Vec<String>,
    /// `delivered`, `read` or `played`. A kind this build does not know is
    /// passed through rather than dropped, so the caller can say so.
    pub kind: String,
    pub ts: i64,
}

/// A message carries media, described without fetching a byte of it.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionMedia {
    pub chat: String,
    pub id: String,
    pub kind: String,
    pub mime: String,
    pub caption: String,
    pub size: i64,
    pub ts: i64,
}

/// Bytes that were fetched: where they landed, and how many.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionMediaFile {
    pub chat: String,
    pub id: String,
    pub path: String,
    pub size: i64,
}

/// A name for a person, as the address book has it.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionContact {
    pub jid: String,
    pub name: String,
}

/// A message that was taken back somewhere else.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRevoked {
    pub chat: String,
    pub id: String,
}

/// A message that was edited somewhere else, and its new text.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionEdited {
    pub chat: String,
    pub id: String,
    pub text: String,
    pub ts: i64,
}

/// Whether one person is online, and when they were last seen.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionPresence {
    pub from: String,
    /// `available` or `unavailable`.
    pub state: String,
    pub ts: i64,
}

/// Whether someone is typing in a chat, recording, or has stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionChatPresence {
    pub chat: String,
    pub from: String,
    /// `composing`, `recording` or `paused`.
    pub state: String,
}

/// One emoji on one message, from one person. An empty emoji means the
/// reaction was taken off.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionReaction {
    pub chat: String,
    pub id: String,
    pub from: String,
    pub emoji: String,
    pub ts: i64,
}

/// Something the session says without being asked.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    Message(SessionMessage),
    /// A conversation the session knows about, from a history sync or a chat
    /// list. Carries a name and a sort key, nothing more.
    Conversation(SessionChat),
    Contact(SessionContact),
    Media(SessionMedia),
    MediaFile(SessionMediaFile),
    Receipt(SessionReceipt),
    Reaction(SessionReaction),
    Revoked(SessionRevoked),
    Edited(SessionEdited),
    /// A label, as it stands after an edit from any device. WhatsApp sends the
    /// whole label with each edit, so this is the client's only way to know the
    /// labels an account has: there is no call that lists them.
    Label(SessionLabel),
    Presence(SessionPresence),
    ChatPresence(SessionChatPresence),
    /// A chat deleted on another device: the conversation itself, with its
    /// messages, is gone everywhere.
    ChatDeleted { jid: String },
    /// A chat cleared on another device, up to a moment: everything older than
    /// `before_ts` is gone, and anything newer is still there.
    ChatCleared { jid: String, before_ts: i64 },
    /// A whole chat marked read or unread on another device. `read` alone: the
    /// count a chat marked unread comes back with is not in this event, so a
    /// client must not invent one.
    ChatRead { jid: String, read: bool },
    /// A chat archived or unarchived on another device. The flag travels
    /// alone: it says nothing about the chat's name or its unread count.
    Archived { jid: String, archived: bool },
    State(SessionState),
    Paired { jid: String },
    Qr { code: String, expires_in: u32 },
}

/// A label, as the session reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionLabel {
    pub id: String,
    pub name: String,
    /// WhatsApp's own number for the colour, as text, because that is the shape
    /// the bridge gives a label's colour too.
    pub color: Option<String>,
    pub deleted: bool,
}

/// What WhatsApp said about a message that was accepted.
#[derive(Debug, Clone, PartialEq)]
pub struct SentText {
    /// WhatsApp's own message id, which the store keys the row on.
    pub id: String,
    /// The conversation it landed in.
    pub jid: String,
    /// When WhatsApp says it was sent, when the host knows.
    pub ts: Option<i64>,
}

/// What this account says about itself, as the session reports it: its number,
/// the name it goes by, its about text, and how many devices are linked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionProfile {
    pub jid: String,
    pub push_name: String,
    pub about: String,
    pub devices: usize,
}

/// One conversation, as the session sees it.
///
/// Deliberately thin. `unread` and `last_ts` are options because the bridge
/// cannot report them: `GET /chats` has no unread count and its timestamp is a
/// string this crate refuses to invent a number from. `None` means "this host
/// does not know", which the UI can say, and `Some(0)` means "none unread",
/// which the UI can also say. They are not the same thing.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionChat {
    pub jid: String,
    pub name: String,
    pub unread: Option<u32>,
    pub last_ts: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SessionError {
    /// The host is real and this capability is not in it yet, with the reason.
    #[error("{0}")]
    Unsupported(String),
    /// The host understood the request and would not do it, with its reason.
    #[error("{what}: {why}")]
    Refused { what: String, why: String },
    /// The host could not be reached or died.
    #[error("{0}")]
    Transport(String),
}

impl SessionError {
    pub fn unsupported(what: &str, why: &str) -> SessionError {
        SessionError::Unsupported(format!("{what} is not built in this session host: {why}"))
    }

    pub fn refused(what: &str, why: impl Into<String>) -> SessionError {
        SessionError::Refused {
            what: what.to_string(),
            why: why.into(),
        }
    }
}

/// What the backend needs from a session host.
///
/// This is the session-level half of the surface, not the message half: who is
/// paired, what conversations exist, how to pair and unlink. Sending, history
/// and media still go through the bridge client directly and will move behind
/// this trait as the sidecar grows them.
/// A decoded image, small enough to draw: at most `width` pixels across and
/// `height` down, `rgb` row major with three bytes a pixel.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionTile {
    pub width: u16,
    pub height: u16,
    pub rgb: Vec<u8>,
}

/// One member of a group, as the session reports them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionParticipant {
    pub jid: String,
    /// Admin and super admin both. The UI draws a mark, not a hierarchy.
    pub admin: bool,
}

/// A group, as the group itself describes it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionGroup {
    pub jid: String,
    pub subject: String,
    /// What the group says it is for, empty when it says nothing.
    pub topic: String,
    pub participants: Vec<SessionParticipant>,
    /// Only admins may change the group's info.
    pub locked: bool,
    /// Only admins may post.
    pub announce: bool,
    /// People have to be approved before they are in the group.
    pub join_approval: bool,
    /// Who may add people: whatsmeow's own words, empty when the server did not
    /// say.
    pub member_add_mode: String,
    /// How long the group's messages last, in seconds. Zero is off, and a
    /// one-to-one chat has no such answer at all.
    pub disappearing_secs: u32,
}

/// The account's privacy settings, in the transport's own words.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionPrivacy {
    pub last_seen: String,
    pub profile_photo: String,
    pub status: String,
    pub read_receipts: String,
    pub group_add: String,
}

/// Who an account's statuses go to, in the transport's own rule words.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionStatusAudience {
    pub rule: String,
    pub listed: u32,
    pub is_default: bool,
}

/// A channel, as the channel describes itself. `subscribers` is the server's
/// count, not one this client keeps; `invite` is the code from its link, when
/// the server gives one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SessionChannel {
    pub id: String,
    pub name: String,
    pub description: String,
    pub subscribers: u64,
    pub verified: bool,
    pub invite: Option<String>,
    /// The account's own mute state, when the server said. `None` is "not
    /// known", which is not the same as "not muted".
    pub muted: Option<bool>,
}

pub trait SessionHost: Send + Sync {
    /// Which host this is, for diagnostics: "bridge" or "sidecar".
    fn name(&self) -> &'static str;

    /// Start pairing and return the first offer.
    fn pair_start(&self) -> SessionFuture<'_, Pairing>;

    /// Whether there is a session, and whether it is up.
    fn state(&self) -> SessionFuture<'_, SessionState>;

    /// The conversations the session knows about. An empty list is only ever
    /// returned when the list is genuinely empty.
    fn list_chats(&self) -> SessionFuture<'_, Vec<SessionChat>>;

    /// Unlink the device.
    fn logout(&self) -> SessionFuture<'_, ()>;

    /// Send one file from a path on this machine. The host reads it; only the
    /// path travels through the seam.
    fn send_media(
        &self,
        to: &str,
        path: &str,
        kind: &str,
        caption: &str,
        client_id: &str,
    ) -> SessionFuture<'_, SentText>;

    /// Fetch one message's media. The host writes it somewhere and answers with
    /// the path; a host that cannot fetch answers `Unsupported` with the reason.
    fn download_media(&self, chat: &str, id: &str) -> SessionFuture<'_, SessionMediaFile>;

    /// Decode a media file the host already wrote into a small RGB grid, at most
    /// `cols` cells wide and `rows` cells tall. The full image never exists in
    /// the backend's memory: the grid is the whole answer. A host that cannot
    /// decode answers `Unsupported` with the reason rather than a blank tile.
    fn media_tile(&self, path: &str, cols: u16, rows: u16) -> SessionFuture<'_, SessionTile>;

    /// What a group says about itself: its subject and who is in it. A host that
    /// cannot ask answers `Unsupported` with the reason rather than an empty
    /// group, which would look like a group with nobody in it.
    fn group_info(&self, jid: &str) -> SessionFuture<'_, SessionGroup>;

    /// The account's privacy settings. A host that cannot read them says so; it
    /// does not answer with empty strings, which read as "everyone" to anyone
    /// looking at the screen.
    fn privacy(&self) -> SessionFuture<'_, SessionPrivacy>;

    /// Change one privacy setting, and answer every setting the server returned
    /// so a screen shows the account's state rather than the value a key asked
    /// for.
    fn privacy_set(&self, field: &str, value: &str) -> SessionFuture<'_, SessionPrivacy>;

    /// Who this account's statuses go to. A host that cannot read it says so
    /// rather than answering "everyone", which would be a privacy claim.
    fn status_privacy(&self) -> SessionFuture<'_, SessionStatusAudience>;

    /// What a channel says about itself: its name, what it is for, how many
    /// people follow it. A host that cannot ask answers `Unsupported` with the
    /// reason rather than an empty channel, which would look like a channel
    /// with no name and no followers.
    fn channel_info(&self, id: &str) -> SessionFuture<'_, SessionChannel>;

    /// The channels this account follows. An empty list means the account
    /// follows none; a host that cannot ask answers `Unsupported` with the
    /// reason, so an empty list is never a stand-in for "not built".
    fn channels(&self) -> SessionFuture<'_, Vec<SessionChannel>>;

    /// The numbers this account has blocked, as the server holds them.
    fn blocklist(&self) -> SessionFuture<'_, Vec<String>>;

    /// Block or unblock one number, and answer the list the server returned, so
    /// a screen shows the account's state rather than what the key assumed.
    fn block(&self, jid: &str, on: bool) -> SessionFuture<'_, Vec<String>>;

    /// Make a group with a name and the people in it, and answer the group that
    /// was made so the caller has its jid rather than a guess.
    fn group_create(
        &self,
        name: &str,
        participants: &[String],
    ) -> SessionFuture<'_, SessionGroup>;

    /// Leave a group. The chat stays on this device; the account stops being in
    /// it, which is why a screen asks first.
    fn group_leave(&self, jid: &str) -> SessionFuture<'_, ()>;

    /// A group's invite link, or a new one when `reset` is set, which is what
    /// revoking an invite is: the old link stops working and this one replaces
    /// it.
    fn group_invite(&self, jid: &str, reset: bool) -> SessionFuture<'_, String>;

    /// The people waiting to be let into a group. Only an admin sees any, and a
    /// host that cannot ask says so rather than answering an empty list, which
    /// would read as nobody waiting.
    fn group_requests(&self, jid: &str) -> SessionFuture<'_, Vec<SessionParticipant>>;

    /// Let one person waiting into a group, or turn them away. This changes the
    /// account rather than this device, which is why a screen asks first.
    fn group_request(
        &self,
        jid: &str,
        participant: &str,
        approve: bool,
    ) -> SessionFuture<'_, ()>;

    /// Take a message back from everyone. WhatsApp replaces it with a tombstone
    /// for every recipient, which is what "delete for everyone" does.
    fn revoke_message(&self, jid: &str, id: &str) -> SessionFuture<'_, ()>;

    /// Ask WhatsApp to report one person's presence and typing.
    fn presence_subscribe(&self, jid: &str) -> SessionFuture<'_, ()>;

    /// Mark messages read, or a voice message played. The sender and time are
    /// the last message's own, because WhatsApp keeps a receipt per chat, per
    /// sender and per moment.
    fn mark_read(
        &self,
        jid: &str,
        ids: &[String],
        sender: &str,
        ts: i64,
    ) -> SessionFuture<'_, ()>;

    /// Say that a voice note has been played. WhatsApp sends this itself when a
    /// voice note finishes playing, and a terminal cannot play one, so the
    /// person who listened is the one who says it. The sender and time are the
    /// voice note's own, the way a read receipt names them.
    ///
    /// A session with no route for it says so, rather than letting the call look
    /// like the network went down.
    fn mark_played(
        &self,
        _jid: &str,
        _id: &str,
        _sender: &str,
        _ts: i64,
    ) -> SessionFuture<'_, ()> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "a played voice note",
                "this session has no way to say a voice note was played",
            ))
        })
    }

    /// Set a chat's disappearing-message timer. Zero turns it off, which is
    /// what WhatsApp calls "off" rather than "forever".
    fn disappearing(&self, _jid: &str, _secs: i64) -> SessionFuture<'_, ()> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "a disappearing-message timer",
                "this session has no way to set a disappearing-message timer",
            ))
        })
    }

    /// Change what this account says about itself. Only the about text can be
    /// set from a linked device; a host with no route says so in words.
    fn profile_set(&self, _field: &str, _value: &str) -> SessionFuture<'_, ()> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "this account's about text",
                "this session has no way to change what the account says about itself",
            ))
        })
    }

    /// Create a label, rename one, or delete one. An empty id with a name
    /// creates one; a delete takes the id alone. The colour is WhatsApp's own
    /// number for it.
    ///
    /// A session with no route for it says so, rather than letting the call look
    /// like the network went down.
    fn label_edit(
        &self,
        _id: &str,
        _name: &str,
        _color: i32,
        _deleted: bool,
    ) -> SessionFuture<'_, ()> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "a label",
                "this session has no way to create, rename or delete a label",
            ))
        })
    }

    /// What this account says about itself: its number, the name it goes by,
    /// its about text, and how many devices are linked.
    fn profile(&self) -> SessionFuture<'_, SessionProfile> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "this account's profile",
                "this session has no way to read the account's own profile",
            ))
        })
    }

    /// Say whether this account is typing in a chat.
    fn typing(&self, jid: &str, state: &str) -> SessionFuture<'_, ()>;

    /// Vote on a poll, or take this account's vote back with an empty list.
    /// The sender and time are the poll message's own: WhatsApp identifies a
    /// poll by the message it arrived as, not by its id alone.
    fn poll_vote(
        &self,
        jid: &str,
        id: &str,
        sender: &str,
        ts: i64,
        from_me: bool,
        options: &[String],
    ) -> SessionFuture<'_, ()>;

    /// Put an emoji on a message, or take this account's own off when the
    /// emoji is empty. A reaction is per person per message, so a new one
    /// replaces the old.
    fn react_message(&self, jid: &str, id: &str, emoji: &str) -> SessionFuture<'_, ()>;

    /// Change the text of a message this account sent. WhatsApp keeps the
    /// original and marks the new one as an edit.
    fn edit_message(&self, jid: &str, id: &str, text: &str) -> SessionFuture<'_, ()>;

    /// Pin a chat, archive it, or mute it. These live on the account, not on
    /// this device, so a second device sees the same pin. `until` is the end of
    /// a mute in milliseconds; absent means muted until someone unmutes it.
    fn set_chat_flag(
        &self,
        jid: &str,
        what: &str,
        on: bool,
        until: Option<i64>,
    ) -> SessionFuture<'_, ()>;

    /// Change one thing about a group, and answer nothing: the caller reads the
    /// group again, so a screen shows what the server says rather than what was
    /// typed.
    fn group_set(&self, jid: &str, field: &str, value: &str) -> SessionFuture<'_, ()>;

    /// Add, remove, promote or demote people in a group, and answer the members
    /// the server returned so a screen shows who is in it now.
    fn group_members(
        &self,
        jid: &str,
        action: &str,
        participants: &[String],
    ) -> SessionFuture<'_, Vec<SessionParticipant>>;

    /// Create a channel and answer what it is, so the screen can open it rather
    /// than guess its id. A host that cannot create answers `Unsupported` with
    /// the reason.
    fn channel_create(
        &self,
        name: &str,
        description: Option<&str>,
    ) -> SessionFuture<'_, SessionChannel>;

    /// The last few posts of a channel, oldest first. They are ordinary
    /// `SessionMessage`s in the channel's own chat, so the backend stores and
    /// draws them like any other message. A host that cannot ask answers
    /// `Unsupported` with the reason rather than an empty list, which would read
    /// as a channel with no posts.
    fn channel_messages(
        &self,
        id: &str,
        before: Option<&str>,
        count: u32,
    ) -> SessionFuture<'_, Vec<SessionMessage>>;

    /// Follow or unfollow a channel. The answer repeats what the server
    /// accepted, so a screen shows that rather than the state a key assumed.
    fn channel_follow(&self, id: &str, on: bool) -> SessionFuture<'_, ()>;

    /// Mute or unmute a channel's notifications.
    fn channel_mute(&self, id: &str, on: bool) -> SessionFuture<'_, ()>;

    /// Post a status: text, or one photo or video from a path. The audience is
    /// the account's own status privacy, which this client reads and never sets.
    /// A host that cannot post answers `Unsupported` with the reason rather than
    /// pretending it went out.
    fn send_status(
        &self,
        kind: &str,
        text: &str,
        path: Option<&str>,
        background: Option<&str>,
        font: Option<&str>,
        client_id: &str,
    ) -> SessionFuture<'_, SentText>;

    /// The next thing the session says without being asked, waiting at most
    /// `timeout`. `None` means nothing arrived in time, which is not an error.
    ///
    /// A host that does not push (the bridge pushes through its websocket, which
    /// the daemon already runs) answers `Unsupported` with that reason.
    fn next_event(&self, timeout: std::time::Duration) -> SessionFuture<'_, Option<SessionEvent>>;

    /// Send one text message. `client_id` is the backend's handle on the
    /// optimistic row; a host that cannot send answers `Unsupported` with its
    /// reason rather than dropping the message.
    fn send_text(
        &self,
        to: &str,
        text: &str,
        client_id: &str,
    ) -> SessionFuture<'_, SentText>;

    /// Forward a message's text to another chat. WhatsApp marks the message as
    /// forwarded, so the person receiving it knows where it came from.
    fn forward_text(
        &self,
        to: &str,
        text: &str,
        client_id: &str,
    ) -> SessionFuture<'_, SentText>;

    /// Forward a message's file to another chat. The host re-uploads it, which
    /// is what WhatsApp does when a photo is passed on, and marks it forwarded.
    fn forward_media(
        &self,
        to: &str,
        path: &str,
        kind: &str,
        caption: &str,
        client_id: &str,
    ) -> SessionFuture<'_, SentText>;

    /// Send one text message that quotes another. The quoted sender and body are
    /// what WhatsApp draws above the message, and the daemon's store is the only
    /// place that has them, so they are passed rather than looked up.
    fn send_reply(
        &self,
        to: &str,
        text: &str,
        reply_to: &str,
        reply_sender: &str,
        reply_text: &str,
        client_id: &str,
    ) -> SessionFuture<'_, SentText>;

    /// Create a poll: a question, at least two answers, and how many of them one
    /// person may pick. A host that cannot make one answers `Unsupported` with
    /// its reason rather than sending a question with nothing under it.
    fn send_poll(
        &self,
        _to: &str,
        _question: &str,
        _options: Vec<String>,
        _max_answers: u32,
        _client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        Box::pin(async {
            Err(SessionError::unsupported(
                "a poll",
                "this session has no way to create a poll",
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The daemon holds `Arc<dyn SessionHost>`, so object safety is the trait's
    /// first requirement. This is the test that keeps it that way.
    struct Fixed {
        chats: Vec<SessionChat>,
    }

    impl SessionHost for Fixed {
        fn name(&self) -> &'static str {
            "fixed"
        }

        fn pair_start(&self) -> SessionFuture<'_, Pairing> {
            Box::pin(async {
                Err(SessionError::unsupported("pairing", "this host is a fixture"))
            })
        }

        fn state(&self) -> SessionFuture<'_, SessionState> {
            Box::pin(async {
                Ok(SessionState {
                    paired: true,
                    connected: true,
                    me: "9199@s.whatsapp.net".into(),
                })
            })
        }

        fn list_chats(&self) -> SessionFuture<'_, Vec<SessionChat>> {
            Box::pin(async { Ok(self.chats.clone()) })
        }

        fn logout(&self) -> SessionFuture<'_, ()> {
            Box::pin(async { Err(SessionError::refused("logout", "the fixture stays put")) })
        }

        fn forward_media(
            &self,
            _to: &str,
            _path: &str,
            _kind: &str,
            _caption: &str,
            _client_id: &str,
        ) -> SessionFuture<'_, SentText> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "forwarding a file",
                    "this host is a fixture",
                ))
            })
        }

        fn forward_text(
            &self,
            _to: &str,
            _text: &str,
            _client_id: &str,
        ) -> SessionFuture<'_, SentText> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "forwarding",
                    "this host is a fixture",
                ))
            })
        }

        fn send_reply(
            &self,
            _to: &str,
            _text: &str,
            _reply_to: &str,
            _reply_sender: &str,
            _reply_text: &str,
            _client_id: &str,
        ) -> SessionFuture<'_, SentText> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "replying",
                    "this host is a fixture",
                ))
            })
        }

        fn send_text(
            &self,
            _to: &str,
            _text: &str,
            _client_id: &str,
        ) -> SessionFuture<'_, SentText> {
            Box::pin(async { Err(SessionError::unsupported("sending", "the fixture is read-only")) })
        }

        fn next_event(
            &self,
            _timeout: std::time::Duration,
        ) -> SessionFuture<'_, Option<SessionEvent>> {
            Box::pin(async { Ok(None) })
        }

        fn download_media(&self, _chat: &str, _id: &str) -> SessionFuture<'_, SessionMediaFile> {
            Box::pin(async {
                Err(SessionError::unsupported("downloads", "the fixture holds no bytes"))
            })
        }

        fn media_tile(
            &self,
            _path: &str,
            _cols: u16,
            _rows: u16,
        ) -> SessionFuture<'_, SessionTile> {
            Box::pin(async {
                Err(SessionError::unsupported("tiles", "the fixture decodes nothing"))
            })
        }

        fn group_info(&self, _jid: &str) -> SessionFuture<'_, SessionGroup> {
            Box::pin(async {
                Err(SessionError::unsupported("groups", "the fixture has none"))
            })
        }

        fn privacy(&self) -> SessionFuture<'_, SessionPrivacy> {
            Box::pin(async {
                Err(SessionError::unsupported("privacy", "the fixture has none"))
            })
        }

        fn privacy_set(
            &self,
            _field: &str,
            _value: &str,
        ) -> SessionFuture<'_, SessionPrivacy> {
            Box::pin(async {
                Err(SessionError::unsupported("privacy", "the fixture writes nothing"))
            })
        }

        fn status_privacy(&self) -> SessionFuture<'_, SessionStatusAudience> {
            Box::pin(async {
                Err(SessionError::unsupported("status privacy", "the fixture has none"))
            })
        }

        fn channel_info(&self, _id: &str) -> SessionFuture<'_, SessionChannel> {
            Box::pin(async {
                Err(SessionError::unsupported("channels", "the fixture has none"))
            })
        }

        fn channels(&self) -> SessionFuture<'_, Vec<SessionChannel>> {
            Box::pin(async {
                Err(SessionError::unsupported("channels", "the fixture follows none"))
            })
        }

        fn channel_create(
            &self,
            _name: &str,
            _description: Option<&str>,
        ) -> SessionFuture<'_, SessionChannel> {
            Box::pin(async {
                Err(SessionError::unsupported("creating", "the fixture writes nothing"))
            })
        }

        fn blocklist(&self) -> SessionFuture<'_, Vec<String>> {
            Box::pin(async {
                Err(SessionError::unsupported("the blocklist", "the fixture has none"))
            })
        }

        fn block(&self, _jid: &str, _on: bool) -> SessionFuture<'_, Vec<String>> {
            Box::pin(async {
                Err(SessionError::unsupported("blocking", "the fixture writes nothing"))
            })
        }

        fn group_create(
            &self,
            _name: &str,
            _participants: &[String],
        ) -> SessionFuture<'_, SessionGroup> {
            Box::pin(async {
                Err(SessionError::unsupported("groups", "the fixture writes nothing"))
            })
        }

        fn group_leave(&self, _jid: &str) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(SessionError::unsupported("leaving", "the fixture writes nothing"))
            })
        }

        fn group_invite(&self, _jid: &str, _reset: bool) -> SessionFuture<'_, String> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "invite links",
                    "the fixture writes nothing",
                ))
            })
        }

        fn group_requests(
            &self,
            _jid: &str,
        ) -> SessionFuture<'_, Vec<SessionParticipant>> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "join requests",
                    "the fixture reads nothing",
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
                    "the fixture writes nothing",
                ))
            })
        }

        fn revoke_message(&self, _jid: &str, _id: &str) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "taking a message back",
                    "this host is a fixture",
                ))
            })
        }

        fn presence_subscribe(&self, _jid: &str) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "presence",
                    "this host is a fixture",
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
            Box::pin(async {
                Err(SessionError::unsupported(
                    "read receipts",
                    "this host is a fixture",
                ))
            })
        }

        fn typing(&self, _jid: &str, _state: &str) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "typing notices",
                    "this host is a fixture",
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
            Box::pin(async {
                Err(SessionError::unsupported(
                    "voting on a poll",
                    "this host is a fixture",
                ))
            })
        }

        fn react_message(&self, _jid: &str, _id: &str, _emoji: &str) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "reacting to a message",
                    "this host is a fixture",
                ))
            })
        }

        fn edit_message(&self, _jid: &str, _id: &str, _text: &str) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "editing a message",
                    "this host is a fixture",
                ))
            })
        }

        fn set_chat_flag(
            &self,
            _jid: &str,
            _what: &str,
            _on: bool,
            _until: Option<i64>,
        ) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "chat flags",
                    "this host is a fixture",
                ))
            })
        }

        fn group_set(&self, _jid: &str, _field: &str, _value: &str) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(SessionError::unsupported(
                    "group settings",
                    "the fixture writes nothing",
                ))
            })
        }

        fn group_members(
            &self,
            _jid: &str,
            _action: &str,
            _participants: &[String],
        ) -> SessionFuture<'_, Vec<SessionParticipant>> {
            Box::pin(async {
                Err(SessionError::unsupported("group members", "the fixture writes nothing"))
            })
        }

        fn channel_messages(
            &self,
            _id: &str,
            _before: Option<&str>,
            _count: u32,
        ) -> SessionFuture<'_, Vec<SessionMessage>> {
            Box::pin(async {
                Err(SessionError::unsupported("channel posts", "the fixture has none"))
            })
        }

        fn channel_follow(&self, _id: &str, _on: bool) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(SessionError::unsupported("following", "the fixture writes nothing"))
            })
        }

        fn channel_mute(&self, _id: &str, _on: bool) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(SessionError::unsupported("muting", "the fixture writes nothing"))
            })
        }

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
                Err(SessionError::unsupported("statuses", "the fixture posts nothing"))
            })
        }

        fn send_media(
            &self,
            _to: &str,
            _path: &str,
            _kind: &str,
            _caption: &str,
            _client_id: &str,
        ) -> SessionFuture<'_, SentText> {
            Box::pin(async {
                Err(SessionError::unsupported("sending files", "the fixture is read-only"))
            })
        }
    }

    #[tokio::test]
    async fn the_trait_is_object_safe_and_answers_through_a_box() {
        let host: std::sync::Arc<dyn SessionHost> = std::sync::Arc::new(Fixed {
            chats: vec![SessionChat {
                jid: "1@s.whatsapp.net".into(),
                name: "A".into(),
                unread: Some(2),
                last_ts: Some(9),
            }],
        });
        assert_eq!(host.name(), "fixed");
        let state = host.state().await.expect("state");
        assert!(state.paired && state.connected);
        let chats = host.list_chats().await.expect("chats");
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].unread, Some(2));
        let err = host.pair_start().await.expect_err("a fixture cannot pair");
        assert!(err.to_string().contains("not built"), "{err}");
    }

    #[test]
    fn a_refusal_names_what_was_refused_and_why() {
        let err = SessionError::refused("logout", "this store is not paired");
        assert_eq!(err.to_string(), "logout: this store is not paired");
    }

    #[test]
    fn unsupported_says_what_and_why_in_one_sentence() {
        let err = SessionError::unsupported("channels", "the sidecar has no newsletter path yet");
        assert_eq!(
            err.to_string(),
            "channels is not built in this session host: the sidecar has no newsletter path yet"
        );
    }
}
