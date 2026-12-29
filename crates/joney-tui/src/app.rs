//! The UI's state, and what a key does to it.
//!
//! This is the shell: the frame, the chat list, one thread, and a composer. It
//! is deliberately small and deliberately honest about what it does not have —
//! the overlays, pickers and info panes in `docs/ui-spec.md` come later, and
//! until then nothing here pretends to offer them.
//!
//! **What it holds, and what it does not.** The open chat keeps at most
//! [`WINDOW`] messages, because that is what the daemon hands over and because
//! a terminal shows a screenful. There is no per-message rendered buffer and no
//! copy of a body beyond the row the daemon sent. Scrolling past the window asks
//! the daemon for another page and drops the far end.

use std::collections::HashMap;

use joney_protocol::{
    Account, AccountState, Ack, BridgeConnState, Chat, ChatKind, Command, Event, MediaState,
    Message, MessageKind, Pairing, Reply, Timestamp,
};

/// How many messages the open chat keeps. The spec's cap is 5,000 for a UI that
/// has been scrolling for an hour; this shell keeps one window and refetches.
pub const WINDOW: usize = 200;

/// Which pane has the keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    List,
    Thread,
    Composer,
}

/// Where a thread is looking: how far up from the newest line, and which
/// message is at the top of the view.
///
/// The anchor is what makes new messages harmless: while it is set, the view
/// follows that message rather than the bottom, so reading history is not
/// interrupted by a chat that keeps arriving.
#[derive(Debug, Default, Clone)]
pub struct View {
    pub from_bottom: usize,
    pub anchor: Option<(String, usize)>,
}

/// A call the bridge has offered this device.
///
/// The bridge can say a call is coming in; taking it is not something this
/// client can do, so the line names the caller and says plainly that it cannot
/// be answered. Saying nothing would look like a phone that never rang.
#[derive(Debug, Clone)]
pub struct IncomingCall {
    pub call_id: String,
    /// The caller as the account names them, or their number when it has no
    /// name for them.
    pub who: String,
    /// When the offer arrived, so an offer nobody ended can be taken off the
    /// screen instead of ringing for ever.
    pub at: std::time::Instant,
}

/// How long a call offer stays on screen with no further word about it. A phone
/// rings for about this long; an offer that was never accepted, refused or
/// terminated would otherwise sit there as if the call were still coming.
pub const CALL_RING_SECS: u64 = 60;

/// How long a typing notice stays up on somebody else's screen without being
/// renewed. WhatsApp clients drop it themselves, so it has to be taken back
/// rather than left there, and the box has to wake to do it.
pub const TYPING_NOTICE_SECS: u64 = 10;

/// How long to wait for a picture's pixels before asking again, and how many
/// times to ask before leaving it as a placeholder.
pub const TILE_WAIT_SECS: u64 = 5;
pub const TILE_TRIES: u8 = 3;

/// One ask for a picture's pixels. The moment it went and how many times it has
/// gone are kept because an ask can be lost - a daemon that restarts drops
/// everything in flight - and a picture that was asked for once would otherwise
/// stay a placeholder for the life of the process.
#[derive(Debug, Clone, Copy)]
pub struct TileAsk {
    pub cols: u16,
    pub at: std::time::Instant,
    pub tries: u8,
    pub answered: bool,
}

/// How long until a deadline that a frame has to happen for: never zero, so a
/// wake always makes progress, and short for a deadline that has already gone
/// so the frame that clears it comes at once.
fn until(now: std::time::Instant, deadline: std::time::Instant) -> std::time::Duration {
    deadline
        .saturating_duration_since(now)
        .max(std::time::Duration::from_millis(20))
}

impl IncomingCall {
    /// The line above the panes.
    pub fn line(&self) -> String {
        format!("{} is calling \u{00b7} this client cannot answer calls", self.who)
    }
}

/// What the header says about the person on the other end: whether they are
/// online, or when they were last seen.
///
/// Only a direct chat has one. WhatsApp reports presence per person, so a group
/// header has nothing to put here and says nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Presence {
    pub online: bool,
    pub last_seen: Option<Timestamp>,
}

impl Presence {
    /// The words for the header.
    ///
    /// A person who is not online and whose last-seen this device was never told
    /// has nothing to say, and says nothing: a guessed time is worse than a
    /// blank, because it reads as something the other side said.
    pub fn line(&self, now: Timestamp) -> String {
        if self.online {
            return String::from("online");
        }
        let Some(ts) = self.last_seen.filter(|ts| *ts > 0) else {
            return String::new();
        };
        let (Some(t), Some(n)) = (
            chrono::DateTime::from_timestamp_millis(ts),
            chrono::DateTime::from_timestamp_millis(now),
        ) else {
            return String::new();
        };
        let local = t.with_timezone(&chrono::Local);
        let today = n.with_timezone(&chrono::Local).date_naive();
        if local.date_naive() == today {
            // The same day is the clock alone, the way the thread's own times
            // read: "last seen 12:40 am".
            return format!("last seen {}", message_time(ts));
        }
        let day = chat_time(ts, now);
        if day.is_empty() {
            String::new()
        } else {
            format!("last seen {}", day.to_lowercase())
        }
    }
}

/// A disappearing timer in words: the three WhatsApp offers by name, and any
/// other timer in the unit that fits it exactly, so a timer nobody expected is
/// stated rather than rounded into one of the three. A timer that is not a
/// timer says nothing.
pub fn timer_words(secs: i64) -> String {
    match secs {
        0 => String::new(),
        86_400 => String::from("24h"),
        604_800 => String::from("7d"),
        7_776_000 => String::from("90d"),
        n if n > 0 && n % 3600 == 0 => format!("{}h", n / 3600),
        n if n > 0 && n % 60 == 0 => format!("{}m", n / 60),
        n if n > 0 => format!("{n}s"),
        _ => String::new(),
    }
}

impl OpenChat {
    /// The header's dim slot: what is known about the person, and whether this
    /// chat's messages disappear. Both can be true at once in a direct chat with
    /// a timer, so the line carries both rather than one hiding the other.
    pub fn header_note(&self, now: Timestamp) -> String {
        let presence = self.presence.line(now);
        let timer = timer_words(self.ephemeral_secs);
        // A mute that has run out is not a mute, so it is drawn only while it
        // still holds: a header that said "muted" after the mute ended would
        // stop a person looking for the notification they never got.
        let muted = self.muted_until.is_some_and(|until| until > now);
        let mut parts: Vec<String> = Vec::new();
        if !presence.is_empty() {
            parts.push(presence);
        }
        if muted {
            parts.push(String::from("muted"));
        }
        if !timer.is_empty() {
            parts.push(format!("disappearing {timer}"));
        }
        parts.join(" \u{00b7} ")
    }
}

/// Finding a word in the open chat: the line under its header, the matches the
/// daemon found, and which one the cursor is on.
#[derive(Debug, Clone, Default)]
pub struct ThreadFind {
    pub query: String,
    /// The matching messages in this chat.
    pub ids: Vec<String>,
    pub at: usize,
    /// True between asking and the answer.
    pub waiting: bool,
    /// How many messages the daemon looked at, once it has answered.
    pub searched: Option<u64>,
}

impl ThreadFind {
    /// `2 of 3`, or why there is nothing to count.
    pub fn counter(&self) -> String {
        if self.ids.is_empty() {
            if self.waiting {
                return String::from("…");
            }
            if self.query.trim().is_empty() {
                return String::new();
            }
            return String::from("no matches");
        }
        format!("{} of {}", self.at + 1, self.ids.len())
    }
}

/// One open conversation.
#[derive(Debug, Default)]
pub struct OpenChat {
    pub jid: String,
    pub name: String,
    /// The first message that was unread when the chat was opened, if any: the
    /// thread draws a line above it, the way WhatsApp Web does, so a person can
    /// see where they left off. It stays put while the chat is open, because a
    /// line that vanished as soon as the chat was read would be no use.
    pub unread_from: Option<String>,
    /// Newest last, which is the order they are drawn in.
    pub messages: Vec<Message>,
    pub has_more: bool,
    pub loading: bool,
    /// How many messages have arrived below the message the reader is on. The
    /// thread header says the number, so a chat that keeps arriving while
    /// someone reads back does not grow where they cannot see it.
    pub below_fold: usize,
    /// Whether the person on the other end is online, or when they were last
    /// seen. Kept with the chat rather than with the row, because it is the
    /// header of the open chat that shows it.
    pub presence: Presence,
    /// How long this chat's messages last, in seconds; 0 is off. The daemon
    /// sends it with the chat, and the header says it, because a message that
    /// vanishes with no warning on screen reads as a bug in this client.
    pub ephemeral_secs: i64,
    /// When this chat's mute ends; `None` is not muted. The list row says a chat
    /// is muted, but the thread did not: a quiet conversation with no sign of why
    /// reads as a client that has stopped notifying for no reason.
    pub muted_until: Option<Timestamp>,
}

/// A message a search result asked to land on, waiting for the page that
/// holds it.
///
/// `asked` records that the store has already been asked for the window around
/// the message's time, so a message that is not on this device is reported once
/// instead of being asked for on every page that arrives.
#[derive(Debug, Clone, Default)]
pub struct PendingJump {
    pub id: String,
    pub ts: Timestamp,
    pub asked: bool,
}

/// What the status line says while somebody else is typing, and while they are
/// recording a voice note. They are named once because the line is only cleared
/// when it is holding one of them.
pub const SENDING_LINE: &str = "sending…";
/// The line the app starts on, before anything has happened. A routine note may
/// replace it: it is not news, it is the absence of any.
/// One transient note, and when it goes.
#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub until: std::time::Instant,
}

/// Three at a time: the spec asks for three toasts maximum.
pub const TOAST_LIMIT: usize = 3;

/// Long enough to read a sentence, short enough not to sit in front of the
/// screen: four seconds, counted from when it was said.
pub const TOAST_LIFETIME: std::time::Duration = std::time::Duration::from_secs(4);

pub const STARTUP_LINE: &str = "connecting…";
pub const TYPING_LINE: &str = "typing…";
pub const RECORDING_LINE: &str = "recording audio…";

/// The whole UI state.
/// The draft a chat is holding, or nothing. Free rather than a method so it can
/// be read while the open chat is borrowed.
fn draft_for(chats: &[joney_protocol::Chat], jid: &str) -> String {
    chats
        .iter()
        .find(|chat| chat.jid == jid)
        .and_then(|chat| chat.draft.clone())
        .unwrap_or_default()
}

/// The most characters one message can carry: WhatsApp's own limit, counted in
/// characters rather than bytes, so a message of two-byte characters is not
/// refused for being twice its size.
pub const MAX_MESSAGE_CHARS: usize = 65_536;

/// The largest file WhatsApp takes: 2 GB, its own limit. A file over it would be
/// uploaded and then refused, which costs the whole upload, so it stops here.
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// The most digits a phone number can have: WhatsApp's own limit. A number
/// longer than this cannot belong to anybody, so the box stops taking them.
pub const MAX_PHONE_DIGITS: usize = 15;

/// The most characters a caption can carry with a photo, video or file:
/// WhatsApp's own limit, counted in characters rather than bytes.
pub const MAX_CAPTION_CHARS: usize = 1_024;

/// The most characters the account's about line can carry: WhatsApp's own
/// limit, counted in characters rather than bytes.
/// The line that says a privacy rule is being changed. It is cleared when the
/// account's answer lands, because the change has either been taken or refused
/// by then and a row that went on saying "changing" would be claiming work that
/// had already finished.
pub const CHANGING_PRIVACY_LINE: &str = "changing a privacy setting…";

pub const MAX_ABOUT_CHARS: usize = 139;

/// The most characters the account's own name can carry: WhatsApp's own limit,
/// counted in characters rather than bytes.
pub const MAX_PROFILE_NAME_CHARS: usize = 25;

/// A label name in the box: one being made, or the new name of one being
/// renamed.
#[derive(Debug, Clone, PartialEq)]
pub enum LabelName {
    New,
    Rename(String),
}

pub struct App {
    pub chats: Vec<Chat>,
    pub selected: usize,
    pub open: Option<OpenChat>,
    pub focus: Focus,
    pub composer: String,
    pub accounts: Vec<Account>,
    pub status: String,
    pub banner: Option<String>,
    /// The daemon's protocol when it is not the one this client speaks. The
    /// banner says it, and this keeps a status reply from taking it down.
    pub protocol_mismatch: Option<String>,
    /// The notes that came and are going, newest last. The status line carries
    /// what stays; these are the confirmations that only need a moment.
    pub toasts: Vec<Toast>,
    /// A call this device has been offered. Answering it is not something this
    /// client can do, so the banner says a call is happening rather than the
    /// screen staying quiet while a phone rings.
    pub call: Option<IncomingCall>,
    pub bridge: BridgeConnState,
    pub bridge_detail: Option<String>,
    pub quit: bool,
    /// Sends in flight, by the id the daemon echoes back.
    pub pending: HashMap<String, String>,
    pub next_client_id: u64,
    pub daemon_version: String,
    /// Set when the terminal is too small to draw anything useful.
    pub too_small: Option<(u16, u16)>,
    /// A pairing offer on screen. While this is set, it owns the frame.
    pub pairing: Option<crate::pairing::PairingScreen>,
    /// Where the open thread is looking. The unit is a line, not a message
    /// (ui-spec 9.1), and the anchor is the message at the top of the view, so
    /// that a message arriving at the bottom does not move what is being read.
    pub view: std::cell::RefCell<View>,
    /// The line index for the open thread. `RefCell` because drawing needs to
    /// update it and drawing gets the state by shared reference.
    pub index: std::cell::RefCell<crate::index::LineIndex>,
    /// Commands this state wants sent, drained by the event loop after every
    /// reply, push and key. A reply cannot send anything itself, so it queues
    /// here and the loop sends it.
    pub outbox: Vec<Command>,
    /// Decoded images, by the path the daemon wrote them to. `RefCell` because
    /// drawing looks them up while the frame is built from a shared reference.
    pub tiles: std::cell::RefCell<crate::tile::TileCache>,
    /// How wide each picture was asked for, so a redraw does not ask again at
    /// the same size, and a resize asks again at the new one.
    pub tile_asks: std::cell::RefCell<std::collections::HashMap<String, TileAsk>>,
    /// The one thing on top of the frame, if anything is. While it is set it
    /// owns the keyboard.
    pub overlay: Option<crate::overlay::Overlay>,
    /// The search box, when one is up. It owns the keyboard while it is.
    pub search: Option<crate::search::Search>,
    /// Finding a word in the open chat, drawn as a line under its header.
    pub thread_find: Option<ThreadFind>,
    /// The file picker, when one is up. It owns the keyboard while it is.
    pub picker: Option<crate::picker::Picker>,
    /// The group card, when one is up. It owns the keyboard while it is.
    pub group: Option<crate::group::GroupCard>,
    /// The channel card, when one is up. It is read-only and owns the keyboard
    /// while it is.
    pub channel: Option<crate::channel::ChannelCard>,
    /// The channels this account follows, when that list is up.
    pub channels: Option<crate::channel::ChannelList>,
    /// A file attached and waiting for its caption: the path and the kind of
    /// thing it is. WhatsApp Web's attach is the same box, so the words typed
    /// while this is set go with the file, and an empty box sends it with none.
    pub pending_file: Option<(String, joney_protocol::MediaKind)>,
    /// The status composer, when one is up. It owns the keyboard while it is.
    pub status_composer: Option<crate::status::StatusComposer>,
    /// The jump-to-date box, when one is up. It owns the keyboard while it is.
    pub jump: Option<crate::jump::JumpToDate>,
    /// The new-group card, when one is up. It owns the keyboard while it is.
    pub group_create: Option<crate::groupcreate::GroupCreate>,
    /// The chat a block was asked for, waiting for a second press.
    pub block_ask: Option<String>,
    /// The blocklist, when the card is up. It owns the keyboard while it is.
    pub blocked: Option<crate::blocked::Blocked>,
    /// A destructive list action waiting for a second press.
    pub danger_ask: Option<(String, Danger)>,
    /// The chat this device asked to delete. A chat removed here and a chat
    /// removed by the phone arrive as the same event, and the status says which
    /// one happened, so the answer is kept until it is used.
    pub deleting: Option<String>,
    /// A change to a chat that lives on the account - pinned or archived -
    /// waiting for a second press, and the chat it is for.
    pub chat_ask: Option<(ChatChange, String)>,
    /// Why the file picker is open: to send a file to the open chat, or to
    /// attach one to the status being written.
    pub picker_for: PickerFor,
    /// The status that was sent and is waiting for its id, so its answer is not
    /// mistaken for a message's.
    pub pending_status: Option<String>,
    /// Whether a new group is waiting for the answer that names it, so its answer
    /// is not mistaken for a contact's.
    pub pending_group_create: bool,
    /// Whether a group photo is on its way, so its answer can say so.
    pub pending_photo: bool,
    /// A disappearing chooser waiting on the group's own answer: the chat, and
    /// the name to show in it.
    pub pending_disappearing: Option<(String, String)>,
    /// Whether the people waiting to join a group have been asked for, so a
    /// list of people is not mistaken for the labels or the member list.
    pub pending_requests: bool,
    /// The starred list, when one is up. It owns the keyboard while it is.
    pub starred: Option<crate::starred::Starred>,
    /// The day the date box asked for, while the page that answers it is on its
    /// way. A page that holds nothing from that day landed on the messages
    /// before it, and the screen says so.
    pub pending_jump_day: Option<String>,
    /// A disappearing timer that has been asked for and not yet answered: the
    /// chat, its name, and the timer in words. The screen says the timer is set
    /// only when the account's answer names that chat.
    pub pending_timer: Option<(String, String, String)>,
    /// The chooser for where a forwarded message goes, when one is up. It owns
    /// the keyboard while it is.
    pub forward: Option<crate::forward::ForwardPicker>,
    /// The message-actions menu, when one is up. It owns the keyboard while it
    /// is, and every action it offers is about the message it was opened on.
    pub actions: Option<crate::actions::ActionsMenu>,
    /// The reaction picker, when one is up. It owns the keyboard while it is,
    /// and the emoji it sends goes on the message it was opened on.
    pub react: Option<crate::react::ReactPicker>,
    /// The poll picker, when one is up. It owns the keyboard while it is, and
    /// the vote it sends is about the poll it was opened on.
    pub poll: Option<crate::poll::PollPicker>,
    /// The settings card, when one is up: the account's own profile, its
    /// privacy rules, and the two things this client can change about it.
    pub settings: Option<crate::settings::Settings>,
    /// The disappearing-message chooser, when one is up: it is about the chat
    /// under the cursor in the list.
    pub disappearing: Option<crate::disappearing::DisappearingPicker>,
    /// Whether the box is holding a new about text for this account rather than
    /// a message for a chat. Enter saves it instead of sending it.
    pub about_edit: bool,
    /// True while the box is holding this account's own name, which is a
    /// setting rather than a message.
    pub name_edit: bool,
    /// A change to what this account says about itself, waiting for the second
    /// press that sends it.
    pub profile_ask: Option<(joney_protocol::ProfileField, String)>,
    /// The diagnostics card, when one is up. It is read-only.
    pub diagnostics: Option<crate::diagnostics::Diagnostics>,
    /// The account's labels, as the store knows them.
    pub labels: Vec<joney_protocol::Label>,
    /// The label the chat list is narrowed to, if any.
    pub label_filter: Option<String>,
    /// The label chooser, when one is up.
    pub label_picker: Option<crate::labels::LabelPicker>,
    /// A label name being typed, in the box where words are typed.
    pub label_name: Option<LabelName>,
    /// The label a delete was asked for, waiting for the second press.
    pub label_delete: Option<String>,
    /// The message info card, when one is up. It is read-only and owns the
    /// keyboard while it is.
    pub info: Option<crate::info::InfoCard>,
    /// The message the thread's actions apply to: starring, replying, info.
    /// The thread scrolls by line, so this is a second, coarser position that
    /// moves a whole message at a time.
    pub cursor: Option<String>,
    /// The message the next send quotes, while a reply is being written. One
    /// reply is about one message in one thread, so it is cleared by the send,
    /// by Escape, and by opening another chat.
    pub reply_to: Option<String>,
    /// Whether the cursor moved since the last frame. The window follows the
    /// cursor when it moves, and stays where a person put it when they scroll by
    /// hand.
    pub cursor_moved: bool,
    /// The message a read receipt was last sent up to, so opening a chat and
    /// paging through it does not send the same receipt again.
    pub last_receipt: Option<String>,
    /// A message a search result asked to land on. A result is about one
    /// message, and the page a chat opens with is the newest one, which may not
    /// hold it.
    pub pending_jump: Option<PendingJump>,
    /// An edit that is in flight: the chat it belongs to, the message it
    /// changes, and the words it would put there. A reply that says it failed
    /// gives all three back, because the box was cleared for it and the edit
    /// target was taken. The chat travels with the message id: an id names a
    /// message only inside its own conversation.
    pub unsent_edit: Option<(String, String, String)>,
    /// A number being typed for a chat that is not in the list yet: WhatsApp
    /// Web's new chat. The digits typed so far, and nothing else.
    pub new_chat: Option<String>,
    /// The poll being typed, when one is: a question, its answers, and how
    /// many of them one person may pick.
    pub poll_compose: Option<crate::poll_compose::PollCompose>,
    /// Where the next character goes in the box, counted in characters from the
    /// start. It sits at the end while a message is being written; a person who
    /// moves it is fixing something in the middle rather than adding to the end.
    pub composer_caret: usize,
    /// Whether the list is showing the archived chats rather than the inbox.
    /// Without a way in, an archived chat simply left the list and nothing could
    /// bring it back, which makes archiving a one-way door.
    pub show_archived: bool,
    /// Whether the other person is currently being told this account is typing.
    /// One notice per run of typing, not one per key.
    pub typing_sent: bool,
    /// When that notice last had a key behind it, so a run nobody renewed is
    /// taken back instead of left on the other person's screen.
    pub typing_at: Option<std::time::Instant>,
    /// When the typing line on the status row was last renewed by somebody
    /// else's client. It is taken back after the same ten seconds as this box's
    /// own notice, because a sender that never says it stopped would otherwise
    /// leave "typing" on this screen for as long as the chat stays open.
    pub typing_line_at: Option<std::time::Instant>,
    /// The message whose text is in the box, when the box is editing one rather
    /// than writing a new message: the chat, and the message in it. The chat is
    /// carried so an edit begun in one conversation can never be sent to
    /// another, where the same id would name a different message or none.
    pub editing: Option<(String, String)>,
    /// The thread's inner width at the last frame. Drawing is the only thing
    /// that knows it, and asking for pixels happens after a frame for that
    /// reason.
    pub thread_width: std::cell::Cell<u16>,
}

/// A list action that cannot be taken back by pressing escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Danger {
    /// Remove the chat from this device.
    Delete,
    /// Empty the chat's history on this device, keeping the chat.
    Clear,
}

/// Why the file picker is open. One picker, two jobs, and the key that opened it
/// decides which: a picked file goes to the open chat unless a status asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PickerFor {
    #[default]
    Send,
    Status,
    /// A file picked to be a group's photo.
    Photo,
}

/// The widest an inline photo is ever asked for, in cells.
pub const TILE_MAX_COLS: u16 = 64;

/// The narrowest: below this a picture is a smudge, so a narrow pane keeps this
/// width and clips instead.
pub const TILE_MIN_COLS: u16 = 8;

/// How tall an inline photo is asked for, in cells. Fixed on purpose: the thread
/// reserves these rows when it measures itself, so a tile that arrives after the
/// frame was laid out cannot move the lines under it. A picture wider than it is
/// tall simply uses fewer of them.
pub const TILE_ROWS: u16 = 12;

/// The width to ask for in a thread this wide, in cells, bucketed to eight so
/// that dragging a window edge does not ask for a new decode of every picture
/// on screen at every pixel.
pub fn tile_cols(thread_width: u16) -> u16 {
    let usable = thread_width.saturating_sub(2).clamp(TILE_MIN_COLS, TILE_MAX_COLS);
    (usable / 8) * 8
}

impl Default for App {
    fn default() -> Self {
        App {
            chats: Vec::new(),
            selected: 0,
            open: None,
            focus: Focus::List,
            composer: String::new(),
            accounts: Vec::new(),
            status: String::from(STARTUP_LINE),
            banner: None,
        protocol_mismatch: None,
        toasts: Vec::new(),
            call: None,
            bridge: BridgeConnState::Reconnecting,
            bridge_detail: None,
            quit: false,
            pending: HashMap::new(),
            next_client_id: 1,
            daemon_version: String::new(),
            too_small: None,
            pairing: None,
            view: std::cell::RefCell::new(View::default()),
            index: std::cell::RefCell::new(crate::index::LineIndex::default()),
            outbox: Vec::new(),
            tiles: std::cell::RefCell::new(crate::tile::TileCache::for_screen()),
            tile_asks: std::cell::RefCell::new(std::collections::HashMap::new()),
            overlay: None,
            search: None,
        thread_find: None,
            picker: None,
            group: None,
        channel: None,
        channels: None,
        pending_file: None,
        status_composer: None,
        jump: None,
        group_create: None,
        block_ask: None,
        blocked: None,
        danger_ask: None,
        deleting: None,
        picker_for: PickerFor::Send,
        pending_status: None,
        pending_group_create: false,
        pending_photo: false,
        pending_disappearing: None,
        pending_requests: false,
            starred: None,
        pending_timer: None,
        pending_jump_day: None,
            forward: None,
            actions: None,
            react: None,
            poll: None,
            cursor_moved: false,
            last_receipt: None,
            pending_jump: None,
            unsent_edit: None,
            new_chat: None,
poll_compose: None,
            composer_caret: 0,
            show_archived: false,
            typing_sent: false,
            typing_at: None,
            typing_line_at: None,
            settings: None,
        disappearing: None,
        about_edit: false,
        name_edit: false,
        profile_ask: None,
            diagnostics: None,
            labels: Vec::new(),
            label_filter: None,
            label_picker: None,
            label_name: None,
            label_delete: None,
            info: None,
            cursor: None,
            reply_to: None,
            editing: None,
            chat_ask: None,
            thread_width: std::cell::Cell::new(0),
        }
    }
}

/// A change to a chat that lives on the account rather than on this device.
/// Each asks for a second press, because a stray key must not pin or archive
/// somebody's chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatChange {
    Pin,
    Archive,
    /// Mute for the working day, which is what most mutes are.
    MuteForNow,
    /// Mute until someone unmutes it.
    MuteAlways,
}

/// How far a page key moves: the ten rows a list shows at once, near enough,
/// and a screen of a thread.
pub const PAGE_ROWS: usize = 10;

/// How long "mute for now" lasts: eight hours, the shortest of the three
/// choices WhatsApp Web offers, and the one people pick.
pub const MUTE_FOR_MS: i64 = 8 * 60 * 60 * 1000;

impl ChatChange {
    /// The key that asks for it.
    pub fn key(self) -> char {
        match self {
            ChatChange::Pin => 'p',
            ChatChange::Archive => 'e',
            ChatChange::MuteForNow => 'm',
            ChatChange::MuteAlways => 'M',
        }
    }

    /// Whether this change is one of the two mute choices.
    pub fn is_mute(self) -> bool {
        matches!(self, ChatChange::MuteForNow | ChatChange::MuteAlways)
    }

    /// What the second press would do, in the list's own words, given what the
    /// chat says about itself now.
    pub fn sentence(self, on: bool, name: &str) -> String {
        match (self, on) {
            (ChatChange::Pin, true) => format!("pin {name} to the top"),
            (ChatChange::Pin, false) => format!("unpin {name}"),
            (ChatChange::Archive, true) => format!("archive {name}"),
            (ChatChange::Archive, false) => format!("unarchive {name}"),
            (ChatChange::MuteForNow, true) => format!("mute {name} for 8 hours"),
            (ChatChange::MuteForNow, false) => format!("unmute {name}"),
            (ChatChange::MuteAlways, true) => format!("mute {name} until you unmute it"),
            (ChatChange::MuteAlways, false) => format!("unmute {name}"),
        }
    }
}

/// What the caller should do after a key.
pub enum Outcome {
    /// Nothing to send.
    None,
    /// Send this to the daemon.
    Send(Command),
    /// Quit.
    Quit,
    /// Put this text on the terminal's own clipboard. The event loop writes it
    /// out, because only it holds the terminal.
    Copy(String),
}

impl App {
    /// Ask for the things a fresh screen needs.
    pub fn startup_commands() -> Vec<Command> {
        vec![
            // The handshake goes first: a daemon built for another protocol can
            // answer some of what follows and not the rest, and that is worth
            // knowing before the screen starts behaving oddly.
            Command::Hello {
                protocol: joney_protocol::PROTOCOL_VERSION,
            },
            Command::Subscribe,
            Command::AccountList,
            Command::ChatsList { archived: false },
            Command::DaemonStatus,
            Command::LabelsList,
        ]
    }

    // -- replies --------------------------------------------------------

    pub fn on_reply(&mut self, reply: Reply) {
        // The timer the chooser asked for. The account's answer names the chat
        // it was set in, and only then does the line say the timer is set.
        if let Some((chat_jid, chat_name, word)) = self.pending_timer.clone()
            && reply
                .result
                .as_ref()
                .and_then(|result| result.get("chat_jid"))
                .and_then(|jid| jid.as_str())
                == Some(chat_jid.as_str())
        {
            self.pending_timer = None;
            // The thread header draws the timer from the chat row, which came
            // with the last chat list. The answer said what the timer is now, so
            // the row and the open chat take it: without this the header went on
            // saying "disappearing 24h" after the timer had been set to 7 days.
            if let Some(secs) = reply
                .result
                .as_ref()
                .and_then(|result| result.get("secs"))
                .and_then(|secs| secs.as_i64())
            {
                if let Some(chat) = self
                    .chats
                    .iter_mut()
                    .find(|chat| chat.jid == chat_jid)
                {
                    chat.ephemeral_secs = secs;
                }
                if let Some(open) = &mut self.open
                    && open.jid == chat_jid
                {
                    open.ephemeral_secs = secs;
                }
            }
            self.status = format!("{chat_name}: disappearing messages {word}");
        }
        // A star answer names the message it changed and where the star ended
        // up. The starred list holds its row until then, and drops it only when
        // the store says the star is gone.
        let star_answer = self.starred.as_ref().and_then(|list| {
            let pending = list.pending.as_deref()?;
            let result = reply.result.as_ref()?;
            if result.get("message_id").and_then(|id| id.as_str()) != Some(pending) {
                return None;
            }
            let starred = result.get("starred").and_then(|on| on.as_bool())?;
            Some((pending.to_string(), starred))
        });
        if let Some((message_id, starred)) = star_answer
            && let Some(list) = &mut self.starred
        {
            list.settled(&message_id, starred);
        }
        // A follow or mute answer says the channel took the change. The card
        // holds the mute state it was given and the line that said the change
        // was being made stops saying it; before this the line went on saying
        // "muting…" after the channel had already answered.
        let mut channel_change = false;
        if let Some(card) = &mut self.channel
            && let Some(result) = reply.result.as_ref()
        {
            let muted = result.get("muted").and_then(|on| on.as_bool());
            let followed = result.get("following").and_then(|on| on.as_bool());
            if muted.is_some() || followed.is_some() {
                if let Some(on) = muted
                    && let Some(info) = card.info.as_mut()
                {
                    info.muted = Some(on);
                }
                channel_change = true;
            }
        }
        if channel_change {
            self.status.clear();
        }
        // A star answer also settles the row in the open thread. Without this the
        // icon kept the star it had when the chat was read, so a second press
        // asked for the same change again and there was no way to take a star
        // off from the thread at all.
        if let Some(result) = reply.result.as_ref()
            && let Some(message_id) = result.get("message_id").and_then(|id| id.as_str())
            && let Some(starred) = result.get("starred").and_then(|on| on.as_bool())
            && let Some(open) = &mut self.open
            && let Some(message) = open.messages.iter_mut().find(|m| m.id == message_id)
        {
            message.starred = starred;
        }
        // Saving the account's name or about text answers with nothing at all,
        // so the line that said it was saving stayed on the row for good. An
        // empty answer is the answer.
        if reply.result.is_none() && self.status.starts_with("saving the ") {
            self.status.clear();
        }
        if !reply.ok {
            let what = reply
                .error
                .as_ref()
                .map(|e| e.message.clone())
                .unwrap_or_else(|| "something went wrong".into());
            self.status = what.clone();
            self.toast(&what);
            // An edit that failed gives its words and its message back: the box
            // was cleared for it, and the person was in the middle of fixing
            // something. Text typed since is left alone.
            if let Some((chat_jid, message_id, text)) = self.unsent_edit.take() {
                if self.composer.is_empty() {
                    self.composer = text;
                    self.caret_to_end();
                }
                self.editing = Some((chat_jid, message_id));
                self.status = format!("{what} · the edit is still in the box");
            }
            // A create that failed is no longer waiting for an answer that would
            // open its card.
            self.pending_group_create = false;
            // A list that could not be read is no longer being waited for; the
            // sentence in the status line says why.
            self.pending_requests = false;
            // A timer that was refused is not being waited for either: the
            // status line carries the reason and the chat keeps the timer it has.
            self.pending_timer = None;
            return;
        }
        let Some(result) = reply.result else {
            return;
        };
        // The account's own profile belongs to the settings card as well, and
        // it is a different answer from the privacy rules.
        if let Some(card) = &mut self.settings
            && let Ok(profile) =
                serde_json::from_value::<joney_protocol::AccountProfile>(result.clone())
        {
            card.set_profile(profile);
            return;
        }
        // The privacy answer belongs to the settings card.
        if let Some(card) = &mut self.settings
            && let Ok(privacy) =
                serde_json::from_value::<joney_protocol::PrivacySettings>(result.clone())
        {
            card.set_privacy(privacy);
            // The answer is in, so the line that said a change was being made
            // stops saying it: the change was taken or refused, and the card
            // now draws whichever is true.
            if self.status == CHANGING_PRIVACY_LINE {
                self.status.clear();
            }
            return;
        }

        // A cache clear answers with what it removed. The storage line is asked
        // again, so the card draws what is on disk now rather than what was
        // there before the clear.
        if let Ok(cleared) = serde_json::from_value::<joney_protocol::CacheCleared>(result.clone())
        {
            self.status = if cleared.files == 0 {
                String::from("there was nothing in the media cache")
            } else {
                format!(
                    "cleared {} files \u{00b7} {} freed",
                    cleared.files,
                    crate::diagnostics::Diagnostics::size(cleared.bytes)
                )
            };
            self.outbox.push(Command::StorageInfo);
            return;
        }

        // Diagnostics answers. Both arrive while the card is up, and either one
        // on its own is worth drawing.
        if let Some(card) = &mut self.diagnostics {
            if let Ok(status) =
                serde_json::from_value::<joney_protocol::DaemonStatus>(result.clone())
            {
                card.set_status(status);
                return;
            }
            if let Ok(storage) = serde_json::from_value::<joney_protocol::StorageInfo>(result.clone())
            {
                card.set_storage(storage);
                return;
            }
        }

        // Who is waiting to join a group belongs to the group card that asked
        // for it. It is a list of people, so it is told apart from the other
        // answers by the card having asked, not by its shape alone.
        if self.pending_requests
            && let Some(card) = &mut self.group
            && let Ok(people) =
                serde_json::from_value::<Vec<joney_protocol::GroupParticipant>>(result.clone())
        {
            self.pending_requests = false;
            card.set_requests(people);
            return;
        }

        // The label list. It is asked for once at startup and kept: labels
        // change rarely, and a filter that vanished mid-use would be worse than
        // a stale one.
        if let Ok(labels) = serde_json::from_value::<Vec<joney_protocol::Label>>(result.clone())
            && labels.iter().all(|label| !label.id.is_empty())
        {
            self.labels = labels;
            // A label edit answers with the list as it is now. The line that said
            // the edit was being made has done its work and stops saying it, or
            // it stayed on the row after the label had been made, renamed or
            // deleted.
            if self.status == "deleting the label…"
                || self.status.starts_with("making the label ")
                || self.status.starts_with("renaming the label ")
            {
                self.status.clear();
            }
            return;
        }

        // A message-info answer belongs to the card that asked for it.
        if let Some(card) = &mut self.info
            && let Ok(info) = serde_json::from_value::<joney_protocol::MessageInfo>(result.clone())
            && info.message.id == card.message_id
        {
            card.set_info(info);
            return;
        }

        // A starred answer belongs to the list that asked for it.
        if let Some(list) = &mut self.starred
            && let Ok(hits) =
                serde_json::from_value::<Vec<joney_protocol::SearchHit>>(result.clone())
        {
            list.set_hits(hits);
            return;
        }

        // A group answer the disappearing chooser asked for opens it on the
        // timer the group is actually on, rather than saying it was not told.
        if let Some((jid, name)) = self.pending_disappearing.clone()
            && let Ok(info) = serde_json::from_value::<joney_protocol::GroupInfo>(result.clone())
            && info.jid == jid
        {
            self.pending_disappearing = None;
            self.disappearing = Some(crate::disappearing::DisappearingPicker::new(
                jid,
                name,
                Some(info.disappearing_secs),
            ));
            return;
        }

        // A group answer belongs to the card that asked for it.
        if let Some(card) = &mut self.group
            && let Ok(info) = serde_json::from_value::<joney_protocol::GroupInfo>(result.clone())
            && info.jid == card.jid
        {
            card.set_info(info);
            if self.pending_photo {
                self.pending_photo = false;
                self.status = String::from("group photo changed");
            }
            return;
        }

        // A posted status answers with the id and time the server gave it and
        // nothing else, which is how it is told apart from a message.
        if self.pending_status.is_some()
            && let serde_json::Value::Object(answer) = &result
            && answer.len() == 2
            && answer.contains_key("id")
            && answer.contains_key("ts")
        {
            self.pending_status = None;
            self.status = String::from("status posted");
            return;
        }

        // A block or unblock answers with the server's own list. The card redraws
        // from it when it is up, and the line that said the change was being made
        // stops saying it whether or not the card is: a block from the thread left
        // "blocking Meera…" on the row with nothing left to clear it.
        if let serde_json::Value::Object(answer) = &result
            && let Some(ids) = answer.get("blocked").and_then(|v| v.as_array())
        {
            let ids: Vec<String> = ids
                .iter()
                .filter_map(|id| id.as_str().map(str::to_string))
                .collect();
            if let Some(card) = &mut self.blocked {
                card.set_ids(ids);
            }
            if self.status == "unblocking…" || self.status.starts_with("blocking ") {
                self.status.clear();
            }
            return;
        }

        // A cleared history answers with how many messages went.
        if let serde_json::Value::Object(answer) = &result
            && let Some(cleared) = answer.get("cleared").and_then(|v| v.as_u64())
        {
            self.status = format!(
                "cleared {cleared} {}",
                if cleared == 1 { "message" } else { "messages" }
            );
            return;
        }

        // A group that was just made answers with its jid and name and nothing
        // else. The card is opened on it, because the chat list is fed by the
        // sync and a group made a second ago may not be in it yet: the card is
        // the one screen that shows what the server actually made.
        if self.pending_group_create
            && let serde_json::Value::Object(answer) = &result
            && answer.len() == 2
            && let Some(jid) = answer.get("jid").and_then(|v| v.as_str())
            && let Some(name) = answer.get("name").and_then(|v| v.as_str())
        {
            self.pending_group_create = false;
            self.status = format!("created {name}");
            self.group = Some(crate::group::GroupCard::loading(jid.to_string()));
            self.outbox.push(Command::GroupInfo {
                jid: jid.to_string(),
            });
            return;
        }

        // Sending the invite link answers with how many went and the link
        // itself, so the sentence says what happened to each of them.
        if let serde_json::Value::Object(answer) = &result
            && let Some(sent) = answer.get("sent").and_then(|v| v.as_u64())
            && answer.contains_key("link")
        {
            let failed = answer
                .get("failed")
                .and_then(|v| v.as_array())
                .map(|list| list.len())
                .unwrap_or(0);
            self.status = if failed == 0 {
                format!("sent the invite link to {sent}")
            } else {
                format!("sent the invite link to {sent}, {failed} did not go")
            };
            return;
        }

        // An invite link belongs to the group card that asked for it, and it is
        // shown rather than announced: a link in a status line is a link nobody
        // can copy.
        if let serde_json::Value::Object(answer) = &result
            && answer.len() == 1
            && let Some(link) = answer.get("link").and_then(|v| v.as_str())
            && let Some(card) = &mut self.group
            && !link.is_empty()
        {
            card.set_invite(link.to_string());
            self.status = String::from("invite link shown");
            return;
        }

        // An exported member list answers with the file and how many rows are
        // in it, so the sentence says where the file is rather than that
        // something happened.
        if let serde_json::Value::Object(answer) = &result
            && answer.len() == 2
            && let Some(path) = answer.get("path").and_then(|v| v.as_str())
            && let Some(count) = answer.get("count").and_then(|v| v.as_u64())
        {
            self.status = format!(
                "saved {count} {} to {path}",
                if count == 1 { "member" } else { "members" }
            );
            return;
        }

        // Leaving a group answers with the jid that was left. The sentence says
        // the chat stays here, because a person who expected the row to vanish
        // would read a list that still shows it as a leave that failed.
        if let serde_json::Value::Object(answer) = &result
            && let Some(left) = answer.get("left").and_then(|v| v.as_str())
            && !left.is_empty()
        {
            self.status = String::from("left the group · the chat stays on this device");
            return;
        }

        // The find line's answer comes back as a reply, not an event: the
        // matches in this chat, and the cursor goes to the first of them so the
        // thread shows where it found something.
        if self.thread_find.is_some()
            && self.search.is_none()
            && let Ok(answer) =
                serde_json::from_value::<joney_protocol::SearchResults>(result.clone())
        {
            let jid = self.open.as_ref().map(|open| open.jid.clone());
            let ids: Vec<String> = answer
                .hits
                .iter()
                .filter(|hit| Some(hit.chat_jid.as_str()) == jid.as_deref())
                .map(|hit| hit.message.id.clone())
                .collect();
            if let Some(find) = self.thread_find.as_mut() {
                find.ids = ids;
                find.at = 0;
                find.waiting = false;
                find.searched = Some(answer.searched);
            }
            self.find_land();
            return;
        }

        // A block answers with the server's own list, so the sentence says what
        // is true now rather than what the key asked for.
        if let serde_json::Value::Object(answer) = &result
            && let Some(blocked) = answer.get("blocked_now").and_then(|v| v.as_bool())
        {
            self.status = if blocked {
                String::from("blocked")
            } else {
                String::from("not blocked")
            };
            return;
        }

        // A channel that was just created comes back as a channel, and the list
        // is asked for again so the new one is in it.
        if self.channels.is_some()
            && let Ok(channel) =
                serde_json::from_value::<joney_protocol::ChannelInfo>(result.clone())
            && !channel.id.is_empty()
        {
            self.status = format!("created {}", channel.name);
            self.outbox.push(Command::ChannelDirectory {
                view: Some("subscribed".into()),
                query: None,
                cursor: None,
            });
            return;
        }

        // The channel list is a different shape from one channel's card, and
        // it is only meaningful while the list is up.
        if let Some(list) = &mut self.channels
            && let Ok(answer) =
                serde_json::from_value::<joney_protocol::ChannelList>(result.clone())
        {
            list.set_channels(answer.channels);
            return;
        }

        // A channel answer belongs to the card that asked for it.
        if let Some(card) = &mut self.channel
            && let Ok(info) = serde_json::from_value::<joney_protocol::ChannelInfo>(result.clone())
            && info.id == card.id
        {
            card.set_info(info);
            return;
        }

        // A search answer is only meaningful while the box is up.
        if let Some(search) = &mut self.search
            && let Ok(results) =
                serde_json::from_value::<joney_protocol::SearchResults>(result.clone())
        {
            search.set_hits(results.hits, Some(results.searched));
            return;
        }

        // A pairing offer is its own shape, and it takes the screen.
        if let Ok(offer) = serde_json::from_value::<Pairing>(result.clone()) {
            // A scan that lands while the screen is still waiting ends the flow:
            // there is no code left to draw, and everything behind the pairing
            // screen is new, so the list is asked for again.
            if let Pairing::Paired { me } = &offer {
                self.pairing = None;
                self.status = format!("paired as {me}");
                self.outbox.push(Command::AccountList);
                self.outbox.push(Command::ChatsList { archived: false });
                return;
            }
            if let Some(screen) =
                crate::pairing::PairingScreen::new(&offer, std::time::Instant::now())
            {
                self.status = screen.status.clone();
                self.pairing = Some(screen);
            }
            return;
        }
        // Each reply is matched on its shape, because the protocol is a tagged
        // union on the way out and plain JSON on the way back.
        if let Ok(list) = serde_json::from_value::<joney_protocol::ChatList>(result.clone()) {
            self.chats = list.chats;
            // The daemon sorts too, but the UI owns its own order: pinned is a
            // local flag and a list that trusted the wire order would drift.
            self.sort_chats();
            self.clamp_selection();
            if self.chats.is_empty() {
                self.status = "no chats yet".into();
            } else {
                self.status.clear();
            }
            return;
        }
        if let Ok(page) = serde_json::from_value::<joney_protocol::MessagePage>(result.clone()) {
            let Some(open) = &mut self.open else { return };
            let mut page_messages = page.messages;
            page_messages.reverse(); // newest last
            // A page whose newest message is older than the oldest one already
            // in the thread is older history: it goes above what is there
            // rather than replacing it, so asking for older messages does not
            // throw away the ones being read.
            let older = !open.messages.is_empty()
                && page_messages.last().is_some_and(|newest| {
                    open.messages
                        .first()
                        .is_some_and(|oldest| newest.ts < oldest.ts)
                });
            if older {
                // The reader was looking at the oldest message that was there.
                // Anchoring the view to it means the older history appears above
                // them rather than dragging the window to the bottom.
                let anchor = open.messages.first().map(|oldest| oldest.id.clone());
                let mut merged = page_messages;
                merged.append(&mut open.messages);
                if merged.len() > WINDOW {
                    let drop = merged.len() - WINDOW;
                    merged.drain(..drop);
                }
                open.messages = merged;
                // The anchor is the message the reader was looking at. If the
                // window had to drop it, the view holds the oldest message still
                // here rather than one that has gone.
                let anchor = anchor
                    .filter(|id| open.messages.iter().any(|message| message.id == *id))
                    .or_else(|| open.messages.first().map(|message| message.id.clone()));
                if let Some(anchor) = anchor {
                    self.view.borrow_mut().anchor = Some((anchor, 0));
                }
            } else {
                open.messages = page_messages;
                // The newest message is where a thread's actions start. With no
                // cursor at all, star, reply, info and delete all say there is no
                // message under it, and the message a person opening a chat is
                // looking at is the newest one. The view is not moved for it.
                if self.cursor.is_none() {
                    self.cursor = open.messages.last().map(|message| message.id.clone());
                }
                // Where the unread run starts, taken from what the chat had read
                // when its page arrived. It is worked out once and kept: a line
                // that vanished the moment the chat was read would be no use.
                if open.unread_from.is_none() {
                    // The line goes where reading stopped, which is only known when
                    // the chat says where it stopped. With no such answer the line is
                    // not drawn at all: putting it at the first incoming message would
                    // call messages that were read unread, and a wrong line is worse
                    // than none.
                    let read_to = self
                        .chats
                        .iter()
                        .find(|chat| chat.jid == open.jid)
                        .and_then(|chat| chat.last_read_at);
                    if let Some(read_to) = read_to {
                        open.unread_from = open
                            .messages
                            .iter()
                            .find(|message| !message.from_me && message.ts > read_to)
                            .map(|message| message.id.clone());
                    }
                }
            }
            open.has_more = page.has_more;
            open.loading = false;
            self.status.clear();
            // Reading a chat is reading what is in it. Until now only a message
            // that arrived while the chat was open was receipted, so a chat
            // opened with unread messages stayed unread on the other person's
            // phone. The newest message from someone else is receipted once.
            if let Some(newest) = open.messages.last()
                && !newest.from_me
                && self.last_receipt.as_deref() != Some(newest.id.as_str())
            {
                self.last_receipt = Some(newest.id.clone());
                self.outbox.push(Command::MarkRead {
                    chat_jid: open.jid.clone(),
                    up_to_message_id: Some(newest.id.clone()),
                });
            }
            // The date box asked for a day. A page with nothing from that day
            // means the thread landed on the messages before it, and saying so
            // is better than a jump that looks like it did nothing.
            if let Some(day) = self.pending_jump_day.take() {
                let landed = self.open.as_ref().map(|open| {
                    let on_that_day = open.messages.iter().any(|message| {
                        crate::jump::JumpToDate::day_of(message.ts) == day
                    });
                    (on_that_day, open.messages.is_empty())
                });
                if let Some((false, empty)) = landed {
                    self.status = if empty {
                        format!("nothing on this device before {day}")
                    } else {
                        format!("no messages on {day} · showing the ones before it")
                    };
                }
            }
            self.land_pending_jump();
            return;
        }
        if let Ok(accounts) = serde_json::from_value::<Vec<Account>>(result.clone()) {
            self.accounts = accounts;
            // Nothing paired is not an empty chat list to explain away: the
            // first thing a person needs is a code to scan (ui-spec 10.1).
            if !self
                .accounts
                .iter()
                .any(|a| a.state == AccountState::LoggedIn)
                && self.pairing.is_none()
            {
                self.status = String::from("getting a code…");
                self.outbox.push(Command::AccountLoginQr {
                    device_id: String::new(),
                });
            }
            return;
        }
        // The handshake's answer says whether the two sides speak the same
        // protocol. A mismatch is said once, in the banner, rather than left to
        // be discovered screen by screen.
        if let Some(compatible) = result.get("compatible").and_then(|value| value.as_bool()) {
            if !compatible {
                let theirs = result
                    .get("protocol")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0);
                let text = format!(
                    "daemon protocol {theirs}, client {}: update one of them",
                    joney_protocol::PROTOCOL_VERSION
                );
                self.banner = Some(text.clone());
                self.protocol_mismatch = Some(text);
            }
            return;
        }
        if let Ok(status) = serde_json::from_value::<joney_protocol::DaemonStatus>(result.clone()) {
            self.daemon_version = status.version;
            if status.bridge_reachable {
                // A protocol mismatch is not a connection state: the banner stays
                // up until the two sides are the same build again.
                if self.protocol_mismatch.is_none() {
                    self.banner = None;
                }
        // A call belongs to the account that has just been unlinked, so it goes
        // with the rest of it.
        self.call = None;
            }
            return;
        }
        if let Ok(chat) = serde_json::from_value::<Chat>(result.clone()) {
            self.upsert_chat(chat);
            return;
        }
    }

    /// How long the frame loop may sleep with nothing arriving, which is the
    /// soonest of three things: a pairing screen counting down, a toast's moment
    /// running out, and the next minute, because the status row shows the time
    /// and draws it from the wall clock at the moment of the draw. The loop used
    /// to sleep for an hour, so a note meant to go after four seconds stayed up
    /// until the next message arrived, and the clock sat stale just as long.
    pub fn idle_wait(&self) -> std::time::Duration {
        if self.pairing.is_some() {
            return std::time::Duration::from_millis(250);
        }
        let now = std::time::Instant::now();
        // A quarter second past the boundary, so the draw lands on the new
        // minute rather than a hair before it.
        let to_minute = 60_000 - chrono::Local::now().timestamp_millis().rem_euclid(60_000) + 25;
        let mut wait = std::time::Duration::from_millis(to_minute.clamp(1, 60_000) as u64);
        // Everything else that goes away on its own: a toast's moment, the
        // typing notice this box has put on somebody else's screen, and a call
        // offer that stops ringing. Each one is taken back by a frame, so the
        // loop has to draw one when it runs out rather than when a message
        // happens to arrive.
        if let Some(deadline) = self.toasts.iter().map(|toast| toast.until).min() {
            wait = wait.min(until(now, deadline));
        }
        if let Some(at) = self.typing_at {
            wait = wait.min(until(
                now,
                at + std::time::Duration::from_secs(TYPING_NOTICE_SECS),
            ));
        }
        if let Some(at) = self.typing_line_at {
            wait = wait.min(until(
                now,
                at + std::time::Duration::from_secs(TYPING_NOTICE_SECS),
            ));
        }
        if let Some(call) = &self.call {
            wait = wait.min(until(
                now,
                call.at + std::time::Duration::from_secs(CALL_RING_SECS),
            ));
        }
        wait
    }

    /// Called on every frame tick while a pairing screen is up. A code that has
    /// expired is replaced by the next one the sidecar is already producing,
    /// asked for once so a stale screen does not spam the daemon.
    pub fn tick(&mut self) {
        // A toast goes when its moment passes, whatever else is on the screen.
        let now = std::time::Instant::now();
        self.toasts.retain(|toast| toast.until > now);
        // Somebody else's typing line goes after the same ten seconds as this
        // box's own notice: their client may never send "paused", and a line
        // that said they were typing an hour ago is a lie on the screen.
        if let Some(at) = self.typing_line_at {
            if now.duration_since(at).as_secs() >= TYPING_NOTICE_SECS {
                if self.status == TYPING_LINE || self.status == RECORDING_LINE {
                    self.status.clear();
                }
                self.typing_line_at = None;
            }
        }
        let Some(pairing) = &mut self.pairing else {
            return;
        };
        if pairing.refresh_asked || pairing.remaining(std::time::Instant::now()) > 0 {
            return;
        }
        pairing.refresh_asked = true;
        self.outbox.push(Command::AccountLoginQr {
            device_id: String::new(),
        });
    }

    /// Keep the message cursor somewhere real: the newest message when there is
    /// none, and the nearest message when the one it pointed at is gone.
    fn sync_cursor(&mut self) {
        let Some(open) = self.open.as_mut() else {
            self.cursor = None;
            return;
        };
        let alive = self
            .cursor
            .as_ref()
            .map(|id| open.messages.iter().any(|m| &m.id == id))
            .unwrap_or(false);
        if !alive {
            self.cursor = open.messages.last().map(|m| m.id.clone());
            self.cursor_moved = true;
        }
        // Sitting on the newest message means nothing is left below the fold,
        // so the count the header shows goes back to zero. Messages that arrived
        // while the reader was further up were not receipted, because a receipt
        // says somebody saw them; reaching the newest is where that becomes
        // true, so the receipt goes now.
        let at_newest = open
            .messages
            .last()
            .map(|last| self.cursor.as_deref() == Some(last.id.as_str()))
            .unwrap_or(true);
        let mut caught_up = None;
        if at_newest && open.below_fold > 0 {
            caught_up = Some((
                open.jid.clone(),
                open.messages.last().map(|message| message.id.clone()),
            ));
            open.below_fold = 0;
        }
        if let Some((jid, up_to)) = caught_up {
            self.clear_unread(&jid);
            self.outbox.push(Command::MarkRead {
                chat_jid: jid,
                up_to_message_id: up_to,
            });
        }
    }

    /// Tab: one message older. The cursor stays put at the oldest message.
    pub fn cursor_older(&mut self) -> Outcome {
        self.move_cursor(-1)
    }

    /// Shift-Tab: one message newer.
    pub fn cursor_newer(&mut self) -> Outcome {
        self.move_cursor(1)
    }

    fn move_cursor(&mut self, delta: isize) -> Outcome {
        let Some(open) = &self.open else {
            return Outcome::None;
        };
        if open.messages.is_empty() {
            return Outcome::None;
        }
        let current = self
            .cursor
            .as_ref()
            .and_then(|id| open.messages.iter().position(|m| &m.id == id))
            .unwrap_or(open.messages.len() - 1);
        let next = (current as isize + delta).clamp(0, open.messages.len() as isize - 1) as usize;
        self.cursor = Some(open.messages[next].id.clone());
        self.cursor_moved = true;
        Outcome::None
    }

    /// The message the cursor is on, if the thread has one.
    pub fn cursor_message(&self) -> Option<&joney_protocol::Message> {
        let open = self.open.as_ref()?;
        let id = self.cursor.as_ref()?;
        open.messages.iter().find(|m| &m.id == id)
    }

    /// `R` in a thread: quote the message under the cursor in the next send.
    /// The box takes the focus, because the next thing to type is the answer.
    pub fn reply_to_cursor(&mut self) -> Outcome {
        let Some(message) = self.cursor_message() else {
            self.status = String::from("no message under the cursor");
            return Outcome::None;
        };
        self.reply_to = Some(message.id.clone());
        self.focus = Focus::Composer;
        self.status = String::from("replying · esc cancels");
        Outcome::None
    }

    /// Ctrl-F in a thread: a line under the header that finds a word in the chat
    /// being read. The card is for every chat; this is for this one.
    pub fn open_thread_find(&mut self) -> Outcome {
        if self.open.is_none() {
            self.status = String::from("open a chat first");
            return Outcome::None;
        }
        self.thread_find = Some(ThreadFind::default());
        Outcome::None
    }

    pub fn close_thread_find(&mut self) {
        self.thread_find = None;
    }

    pub fn find_type(&mut self, ch: char) {
        if let Some(find) = self.thread_find.as_mut() {
            find.query.push(ch);
            find.waiting = true;
        }
        self.ask_thread_find();
    }

    pub fn find_backspace(&mut self) {
        if let Some(find) = self.thread_find.as_mut() {
            find.query.pop();
            find.waiting = true;
        }
        self.ask_thread_find();
    }

    /// Ask the daemon for the words now in the find line. Empty words are not a
    /// search: the matches go with them, the way the card's do.
    fn ask_thread_find(&mut self) {
        let Some(open) = self.open.as_ref() else {
            return;
        };
        let jid = open.jid.clone();
        let query = self
            .thread_find
            .as_ref()
            .map(|find| find.query.trim().to_string())
            .unwrap_or_default();
        if query.is_empty() {
            if let Some(find) = self.thread_find.as_mut() {
                find.ids.clear();
                find.at = 0;
                find.waiting = false;
            }
            return;
        }
        self.outbox.push(Command::SearchInChat {
            chat_jid: jid,
            query,
            limit: 50,
        });
    }

    /// The next match, and the cursor goes to it. It wraps, because a find that
    /// stopped at the end would make the last match the one nobody can reach.
    pub fn find_next(&mut self) {
        let Some(find) = self.thread_find.as_mut() else {
            return;
        };
        if find.ids.is_empty() {
            return;
        }
        find.at = (find.at + 1) % find.ids.len();
        self.find_land();
    }

    pub fn find_prev(&mut self) {
        let Some(find) = self.thread_find.as_mut() else {
            return;
        };
        if find.ids.is_empty() {
            return;
        }
        find.at = (find.at + find.ids.len() - 1) % find.ids.len();
        self.find_land();
    }

    /// Put the cursor on the match being shown, which is what scrolls the thread
    /// to it: the thread follows the cursor.
    fn find_land(&mut self) {
        let Some(find) = self.thread_find.as_ref() else {
            return;
        };
        let Some(id) = find.ids.get(find.at).cloned() else {
            return;
        };
        if self
            .open
            .as_ref()
            .is_some_and(|open| open.messages.iter().any(|message| message.id == id))
        {
            self.cursor = Some(id);
            self.cursor_moved = true;
        }
    }

    /// `J` in a thread, or the menu: move to the message this one replies to.
    /// A thread holds a window, not the whole conversation, so a quote older
    /// than the window is said to be missing rather than guessed at.
    pub fn jump_to_quote(&mut self) -> Outcome {
        let Some(message) = self.cursor_message() else {
            self.status = String::from("no message under the cursor");
            return Outcome::None;
        };
        let Some(quoted) = message.reply_to.clone() else {
            self.status = String::from("this message does not reply to one");
            return Outcome::None;
        };
        let Some(open) = &self.open else {
            self.status = String::from("open a chat first");
            return Outcome::None;
        };
        if !open.messages.iter().any(|message| message.id == quoted) {
            self.status = String::from("the message it replies to is older than this window");
            return Outcome::None;
        }
        self.cursor = Some(quoted);
        self.cursor_moved = true;
        self.status = String::from("jumped to the message it replies to");
        Outcome::None
    }

    /// The text of a message in the open thread, for copying. A message with no
    /// text of its own has nothing to copy, which is different from copying an
    /// empty string.
    pub fn copied_text(&self, id: &str) -> Option<String> {
        let open = self.open.as_ref()?;
        let message = open.messages.iter().find(|message| message.id == id)?;
        message
            .text
            .clone()
            .filter(|text| !text.trim().is_empty())
    }

    /// Whether this message carries media that is not on this device yet, so
    /// there is something to fetch. A photo the daemon already saved is not one.
    pub fn media_is_remote(&self, id: &str) -> bool {
        let Some(open) = &self.open else {
            return false;
        };
        let Some(message) = open.messages.iter().find(|message| message.id == id) else {
            return false;
        };
        let Some(media) = message.media.as_ref() else {
            return false;
        };
        !(media.state == joney_protocol::MediaState::Ready && media.local_path.is_some())
    }

    /// `o` in a thread: fetch the full file the message under the cursor
    /// carries. The daemon writes it, and the row learns the path when it
    /// answers.
    pub fn fetch_media_cursor(&mut self) -> Outcome {
        let Some(message) = self.cursor_message() else {
            self.status = String::from("no message under the cursor");
            return Outcome::None;
        };
        let (chat_jid, message_id) = (message.chat_jid.clone(), message.id.clone());
        if message.media.is_none() {
            self.status = String::from("that message carries no file");
            return Outcome::None;
        }
        if !self.media_is_remote(&message_id) {
            self.status = String::from("the file is already on this device");
            return Outcome::None;
        }
        self.status = String::from("fetching the file…");
        Outcome::Send(Command::DownloadMedia {
            chat_jid,
            message_id,
            want: joney_protocol::MediaWant::Full,
        })
    }

    /// The path a message's media was saved to, for copying. A message whose
    /// file was never downloaded has no path yet, which is different from a
    /// path that is empty.
    pub fn copied_path(&self, id: &str) -> Option<String> {
        let open = self.open.as_ref()?;
        let message = open.messages.iter().find(|message| message.id == id)?;
        message
            .media
            .as_ref()
            .and_then(|media| media.local_path.clone())
            .filter(|path| !path.trim().is_empty())
    }

    /// What the menu's copy row would take from this message.
    pub fn copy_target(&self, id: &str) -> crate::actions::CopyTarget {
        if self.copied_text(id).is_some() {
            crate::actions::CopyTarget::Text
        } else if self.copied_path(id).is_some() {
            crate::actions::CopyTarget::Path
        } else {
            crate::actions::CopyTarget::Nothing
        }
    }

    /// A cursor that names a message the window no longer holds is worse than no
    /// cursor: the mark is on screen, and every action key then says there is
    /// nothing under it. The oldest rows are the ones a window drops, so the
    /// cursor moves to the oldest row that is still there.
    fn keep_cursor_in_window(&mut self) {
        let Some(open) = &self.open else {
            return;
        };
        let present = self
            .cursor
            .as_deref()
            .is_some_and(|id| open.messages.iter().any(|message| message.id == id));
        if present {
            return;
        }
        self.cursor = open.messages.first().map(|message| message.id.clone());
    }

    /// A message the daemon has deleted on this device: it leaves the thread
    /// that is open, and the cursor moves to the one above it so the next press
    /// is about a message that is still there.
    fn message_gone(&mut self, chat_jid: &str, message_id: &str) {
        let Some(open) = &mut self.open else {
            return;
        };
        if open.jid != chat_jid {
            return;
        }
        let Some(index) = open.messages.iter().position(|m| m.id == message_id) else {
            return;
        };
        open.messages.remove(index);
        if self.cursor.as_deref() == Some(message_id) {
            self.cursor = open
                .messages
                .get(index.saturating_sub(1))
                .map(|message| message.id.clone());
        }
        // A picker is about one message. When that message goes there is
        // nothing left for it to act on, so it closes instead of sending a
        // command about a message that is no longer there. A reply that quoted
        // it goes the same way, so the box stops saying it is an answer. The
        // actions menu is not here: the event closes it before this runs, and it
        // has to, because a revoke takes the words away without taking the row.
        let mut closed = false;
        if self
            .react
            .as_ref()
            .is_some_and(|picker| picker.message_id == message_id)
        {
            self.react = None;
            closed = true;
        }
        if self
            .poll
            .as_ref()
            .is_some_and(|picker| picker.message_id == message_id)
        {
            self.poll = None;
            closed = true;
        }
        if self.reply_to.as_deref() == Some(message_id) {
            self.reply_to = None;
            closed = true;
        }
        if closed {
            self.status = String::from("that message was deleted");
        }
        // The box cannot edit a message that is gone, and an edit already in
        // flight has nowhere to land. The words come back as words for a new
        // message, which is the only honest thing left to do with them: an edit
        // sent to a message that no longer exists is refused, and the box would
        // have kept claiming it was about something the other side cannot see.
        let editing_gone = self
            .editing
            .as_ref()
            .is_some_and(|(chat, id)| chat == chat_jid && id == message_id);
        let in_flight = self
            .unsent_edit
            .as_ref()
            .is_some_and(|(chat, id, _)| chat == chat_jid && id == message_id);
        if editing_gone || in_flight {
            self.editing = None;
            if let Some((_, _, text)) = self.unsent_edit.take()
                && self.composer.is_empty()
            {
                self.composer = text;
                self.caret_to_end();
            }
            self.status =
                String::from("that message was deleted · the words are a new message now");
        }
    }

    /// The message being quoted, for the line above the box.
    pub fn quoted(&self) -> Option<&joney_protocol::Message> {
        let id = self.reply_to.as_ref()?;
        let open = self.open.as_ref()?;
        open.messages.iter().find(|message| &message.id == id)
    }

    /// `s` in a thread: star the message under the cursor, or clear its star.
    pub fn toggle_star(&mut self) -> Outcome {
        let Some(open) = &self.open else {
            return Outcome::None;
        };
        let chat_jid = open.jid.clone();
        let Some(message) = self.cursor_message() else {
            self.status = String::from("no message under the cursor");
            return Outcome::None;
        };
        let (message_id, starred) = (message.id.clone(), message.starred);
        self.status = if starred {
            String::from("unstarring…")
        } else {
            String::from("starring…")
        };
        Outcome::Send(Command::Star {
            chat_jid,
            message_id,
            on: !starred,
        })
    }

    /// `p` in a thread: say that a voice note has been played.
    ///
    /// WhatsApp sends a played receipt when a voice note finishes playing, and a
    /// terminal cannot hear one. So the person who downloaded it and listened is
    /// the one who knows, and this key is them saying so. It is refused for
    /// anything that is not somebody else's voice note, because a played
    /// receipt on a photo or on this account's own voice note means nothing.
    pub fn mark_played_cursor(&mut self) -> Outcome {
        let Some(open) = &self.open else {
            return Outcome::None;
        };
        let chat_jid = open.jid.clone();
        let Some(message) = self.cursor_message() else {
            self.status = String::from("no message under the cursor");
            return Outcome::None;
        };
        if message.kind != MessageKind::Voice {
            self.status = String::from("that is not a voice note");
            return Outcome::None;
        }
        if message.from_me {
            self.status = String::from("that voice note is yours");
            return Outcome::None;
        }
        let message_id = message.id.clone();
        self.status = String::from("saying you played it\u{2026}");
        Outcome::Send(Command::MarkPlayed {
            chat_jid,
            message_id,
        })
    }

    /// Ask for the pixels of every image in the open thread whose bytes are on
    /// disk and that has not been asked for yet.
    fn ask_for_tiles(&mut self) {
        let mut wanted: Vec<String> = Vec::new();
        if let Some(open) = &self.open {
            for message in &open.messages {
                if message.kind != MessageKind::Image {
                    continue;
                }
                let Some(media) = &message.media else {
                    continue;
                };
                if media.state != MediaState::Ready {
                    continue;
                }
                let Some(path) = media.local_path.clone() else {
                    continue;
                };
                wanted.push(path);
            }
        }
        let cols = tile_cols(self.thread_width.get());
        let now = std::time::Instant::now();
        let mut asked = self.tile_asks.borrow_mut();
        for path in wanted {
            let send = match asked.get(&path).copied() {
                // The same width, already answered: nothing to ask for.
                Some(ask) if ask.cols == cols && ask.answered => false,
                // The same width and still unanswered: wait for it, unless it
                // has been long enough that the ask was lost, and unless it has
                // been asked for as often as it is worth asking.
                Some(ask) if ask.cols == cols => {
                    if ask.tries >= TILE_TRIES
                        || now.duration_since(ask.at).as_secs() < TILE_WAIT_SECS
                    {
                        false
                    } else {
                        asked.insert(
                            path.clone(),
                            TileAsk {
                                cols,
                                at: now,
                                tries: ask.tries + 1,
                                answered: false,
                            },
                        );
                        true
                    }
                }
                // A different width is a different picture.
                _ => {
                    asked.insert(
                        path.clone(),
                        TileAsk {
                            cols,
                            at: now,
                            tries: 1,
                            answered: false,
                        },
                    );
                    true
                }
            };
            if send {
                self.outbox.push(Command::MediaTile {
                    path,
                    cols,
                    rows: TILE_ROWS,
                });
            }
        }
    }

    /// Put something on top of the frame.
    pub fn open_overlay(&mut self, overlay: crate::overlay::Overlay) {
        self.overlay = Some(overlay);
    }

    /// Enter, or y: do what the overlay names, if it named anything.
    pub fn accept_overlay(&mut self) -> Outcome {
        let Some(overlay) = self.overlay.take() else {
            return Outcome::None;
        };
        match overlay.accept() {
            crate::overlay::Answer::Accepted(crate::overlay::Action::Logout) => {
                self.status = String::from("unlinking this device…");
                Outcome::Send(Command::AccountLogout {
                    device_id: String::new(),
                })
            }
            crate::overlay::Answer::Accepted(crate::overlay::Action::ClearCache) => {
                self.status = String::from("clearing the media cache\u{2026}");
                Outcome::Send(Command::ClearCache)
            }
            _ => Outcome::None,
        }
    }

    /// Escape, or n: close it and do nothing.
    pub fn close_overlay(&mut self) -> Outcome {
        self.overlay = None;
        Outcome::None
    }

    /// Move the selection on an overlay that has one.
    pub fn overlay_choose(&mut self, yes: bool) -> Outcome {
        if let Some(overlay) = &mut self.overlay {
            overlay.choose(yes);
        }
        Outcome::None
    }

    /// Called once after a frame is drawn. Drawing is what knows how wide the
    /// thread is, so this is where a picture is asked for at the size it will
    /// actually be drawn.
    pub fn after_draw(&mut self) {
        self.ask_for_tiles();
        self.sync_cursor();
        self.check_typing(std::time::Instant::now());
        self.check_call(std::time::Instant::now());
        // The frame has been drawn, so any move it followed has been followed.
        self.cursor_moved = false;
    }

    /// Hand over the commands this state wants sent, and forget them.
    pub fn drain_pending(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.outbox)
    }

    // -- pushes ---------------------------------------------------------

    /// Whether an event changes the one message the info card is showing. A
    /// receipt, an edit, a revoke, a delete or a reaction all change what the
    /// card says about it.
    /// The message an event changes in place, when it changes one. A receipt is
    /// not one of these: it changes what is known about a message, not what the
    /// message says.
    fn changed_message(event: &Event) -> Option<&str> {
        match event {
            Event::MessageEdit { id, .. }
            | Event::MessageRevoked { id, .. }
            | Event::MessageDeleted { id, .. } => Some(id.as_str()),
            // A channel post whose counters changed is measured again: the line
            // under it is a row the index has to count.
            Event::NewsletterUpdate {
                message_id: Some(id),
                ..
            } => Some(id.as_str()),
            _ => None,
        }
    }

    fn touches_the_card(event: &Event, shown: &str) -> bool {
        match event {
            Event::MessageNew { message } => message.id == shown,
            Event::MessageEdit { id, .. }
            | Event::MessageRevoked { id, .. }
            | Event::MessageDeleted { id, .. } => id == shown,
            Event::ReactionChanged { message_id, .. } => message_id == shown,
            Event::Receipt { message_ids, .. } => message_ids.iter().any(|id| id == shown),
            _ => false,
        }
    }

    /// Whether a card or a box is up over the panes.
    ///
    /// The composer draws its own key line inside itself, and that line says what
    /// enter does in the box. While a card is up the keyboard belongs to the card,
    /// so the line would be describing a key that does something else. This is the
    /// list `ui::draw` draws from, in the same order, so the two cannot drift.
    pub fn overlay_up(&self) -> bool {
        self.settings.is_some()
            || self.diagnostics.is_some()
            || self.label_picker.is_some()
            || self.info.is_some()
            || self.starred.is_some()
            || self.forward.is_some()
            || self.actions.is_some()
            || self.disappearing.is_some()
            || self.react.is_some()
            || self.poll.is_some()
            || self.group.is_some()
            || self.channel.is_some()
            || self.channels.is_some()
            || self.status_composer.is_some()
            || self.jump.is_some()
            || self.group_create.is_some()
            || self.blocked.is_some()
            || self.picker.is_some()
            || self.search.is_some()
            || self.overlay.is_some()
    }

    pub fn on_event(&mut self, event: Event) {
        // A channel post's counters are not part of the message the chat endpoint
        // hands out: they arrive on their own, one post at a time, and land on the
        // message they name.
        if let Event::NewsletterUpdate {
            jid,
            message_id: Some(id),
            views,
            forwards,
            ..
        } = &event
        {
            if let Some(open) = self.open.as_mut()
                && &open.jid == jid
                && let Some(message) = open.messages.iter_mut().find(|m| &m.id == id)
            {
                // An update carrying one of the two leaves the other where it was:
                // a forward is not news about views.
                if views.is_some() {
                    message.views = *views;
                }
                if forwards.is_some() {
                    message.forwards = *forwards;
                }
            }
        }
        // The info card is a snapshot of one message, and a card that went on
        // saying "sent, not delivered" after the message was read would be
        // claiming a state that had stopped being true. When an event changes
        // that message, the card asks again, and the answer redraws it.
        if let Some(card) = &self.info
            && !card.message_id.is_empty()
            && Self::touches_the_card(&event, &card.message_id)
        {
            self.outbox.push(Command::MessageInfo {
                chat_jid: card.chat_jid.clone(),
                message_id: card.message_id.clone(),
            });
        }
        // The menu acts on one message, and it was built from that message as
        // it was. A delete takes the message away and a revoke takes its words,
        // so every row in it would act on something that has moved on. It
        // closes, the status says what happened, and pressing enter again opens
        // it on what the message is now. This is the one place that closes it:
        // a revoke leaves the row in place, so the code that handles a message
        // leaving the thread never runs for one.
        let acting_on = self.actions.as_ref().map(|menu| menu.message_id.clone());
        if let Some(acting_on) = acting_on {
            let what = match &event {
                Event::MessageDeleted { id, .. } if id == &acting_on => {
                    Some("that message was deleted")
                }
                Event::MessageRevoked { id, .. } if id == &acting_on => {
                    Some("that message was deleted for everyone")
                }
                _ => None,
            };
            if let Some(what) = what {
                self.actions = None;
                self.status = String::from(what);
            }
        }
        // A list on this screen is a snapshot of messages: the search box's
        // hits and the starred list hold the words each one had when the list
        // was asked for. An edit rewrites those words and a revoke or a delete
        // takes them away, so the row for that message goes and the list asks
        // again, rather than going on showing what it no longer says.
        if let Some(id) = Self::changed_message(&event) {
            // In the box the words are what decides whether a row belongs at
            // all, so the query goes again even when no row was showing this
            // message: an edit can make it match where it did not before.
            if let Some(search) = &mut self.search
                && !search.query.trim().is_empty()
            {
                search.forget(id);
                if let Some(command) = search.command() {
                    self.outbox.push(command);
                }
            }
            // A starred row is in that list because of its star, not its words,
            // so the list is asked again only when it was showing the message.
            if let Some(list) = &mut self.starred
                && list.hits.iter().any(|hit| hit.message.id == id)
            {
                list.remove_by_id(id);
                self.outbox.push(Command::StarredList {
                    limit: crate::starred::LIMIT,
                });
            }
        }
        match event {
            Event::MessageNew { message } => self.on_message(message),
            Event::MessageRevoked { id, chat_jid } => {
                // The chat is checked, not just the id: an id names a message
                // only inside its own conversation, and a push about a chat
                // that is not open has nothing here to change.
                let mut was_newest = false;
                if let Some(open) = &mut self.open
                    && open.jid == chat_jid
                {
                    let newest = open.messages.last().map(|m| m.id.clone());
                    if let Some(m) = open.messages.iter_mut().find(|m| m.id == id) {
                        was_newest = newest.as_deref() == Some(id.as_str());
                        m.kind = MessageKind::Revoked;
                        m.text = None;
                    }
                }
                // The row in the list shows the last thing said. When that was
                // this message, the row was showing words that have just been
                // taken away from everybody, so it says so instead of repeating
                // something the sender has deleted.
                if was_newest
                    && let Some(chat) = self.chats.iter_mut().find(|c| c.jid == chat_jid)
                {
                    chat.preview = Some(String::from("this message was deleted"));
                    chat.preview_kind = Some(preview_kind(MessageKind::Revoked));
                }
            }
            Event::MessageEdit {
                id,
                chat_jid,
                text,
                edited_at,
            } => {
                let mut row = None;
                if let Some(open) = &mut self.open
                    && open.jid == chat_jid
                {
                    let newest = open.messages.last().map(|m| m.id.clone());
                    if let Some(message) = open.messages.iter_mut().find(|m| m.id == id) {
                        if newest.as_deref() == Some(id.as_str()) {
                            row = Some((message.sender_name.clone(), message.from_me));
                        }
                        message.text = Some(text.clone());
                        message.edited_at = Some(edited_at);
                    }
                }
                // The row shows the last thing said, so a message that has been
                // reworded is a row that has been reworded: the old words would
                // sit there as if the sender had said them.
                if let Some((sender_name, from_me)) = row
                    && let Some(chat) = self.chats.iter_mut().find(|c| c.jid == chat_jid)
                {
                    chat.preview = Some(Self::row_preview(&text, &chat_jid, &sender_name, from_me));
                    chat.preview_kind = Some(preview_kind(MessageKind::Text));
                }
                // The edit landed, so a later failure elsewhere is not this one.
                // The chat is part of the match: an id on its own names a
                // message only inside the conversation it arrived in.
                let landed = self
                    .unsent_edit
                    .as_ref()
                    .map(|(chat, id, _)| (chat.as_str(), id.as_str()));
                if landed == Some((chat_jid.as_str(), id.as_str())) {
                    self.unsent_edit = None;
                }
            }
            Event::MessageDeleted { id, chat_jid } => {
                // The row was showing this message because it was the last thing
                // said, so it has to be rewritten after the message goes.
                let was_newest = self
                    .open
                    .as_ref()
                    .map(|open| {
                        open.jid == chat_jid
                            && open.messages.last().map(|m| m.id.as_str()) == Some(id.as_str())
                    })
                    .unwrap_or(false);
                // The thread that is open loses the message, and the cursor
                // moves up to one that is still there.
                self.message_gone(&chat_jid, &id);
                // The row shows whatever is last now, or nothing at all when the
                // chat has no messages left. It cannot keep words that have been
                // deleted.
                if was_newest {
                    let next = self
                        .open
                        .as_ref()
                        .filter(|open| open.jid == chat_jid)
                        .and_then(|open| open.messages.last())
                        .map(|message| {
                            (
                                preview_kind(message.kind),
                                Self::row_preview(
                                    &crate::ui::body_text(message),
                                    &chat_jid,
                                    &message.sender_name,
                                    message.from_me,
                                ),
                                message.ts,
                            )
                        });
                    let mut moved = false;
                    if let Some(chat) = self.chats.iter_mut().find(|c| c.jid == chat_jid) {
                        match next {
                            Some((kind, line, ts)) => {
                                chat.preview = Some(line);
                                chat.preview_kind = Some(kind);
                                // The row's time is the time of the last thing
                                // said, and it sorts the list. That message is
                                // gone, so the time follows the one before it.
                                // A window with nothing left says nothing about
                                // the chat's own time, so it is left alone.
                                if ts != chat.last_message_at {
                                    chat.last_message_at = ts;
                                    moved = true;
                                }
                            }
                            None => {
                                chat.preview = None;
                                chat.preview_kind = None;
                            }
                        }
                    }
                    if moved {
                        self.sort_chats();
                    }
                }
            }
            Event::ReactionChanged {
                message_id,
                chat_jid,
                reactions,
            } => {
                if let Some(open) = &mut self.open
                    && open.jid == chat_jid
                    && let Some(m) = open.messages.iter_mut().find(|m| m.id == message_id)
                {
                    m.reactions = reactions;
                }
            }
            Event::PollVotesChanged {
                chat_jid,
                message_id,
                my_votes,
            } => {
                if let Some(open) = &mut self.open
                    && open.jid == chat_jid
                    && let Some(m) = open.messages.iter_mut().find(|m| m.id == message_id)
                    && let Some(poll) = &mut m.poll
                {
                    poll.my_votes = my_votes;
                }
            }
            Event::Receipt {
                message_ids,
                chat_jid,
                kind,
                ..
            } => {
                if let Some(open) = &mut self.open
                    && open.jid == chat_jid
                {
                    for m in open.messages.iter_mut() {
                        if message_ids.contains(&m.id) {
                            m.ack = kind;
                        }
                    }
                }
            }
            Event::GroupParticipantsChanged { group_jid, .. } => {
                // A group card on screen lists who is in the group. Somebody
                // added or removed on the phone makes that list wrong, and it
                // would keep showing names of people who have left, so the card
                // asks the group again rather than being left as it was.
                if self
                    .group
                    .as_ref()
                    .map(|card| card.jid == group_jid)
                    .unwrap_or(false)
                {
                    self.outbox.push(Command::GroupInfo { jid: group_jid });
                }
            }
            Event::GroupInfoChanged { group_jid, .. } => {
                // A group's subject, description or timer can change from another
                // device. A card open on that group would keep showing the old
                // ones, so it asks again the same way it does for a membership
                // change.
                if self
                    .group
                    .as_ref()
                    .map(|card| card.jid == group_jid)
                    .unwrap_or(false)
                {
                    self.outbox.push(Command::GroupInfo { jid: group_jid });
                }
            }
            Event::ChatUpsert { chat } => {
                // The forward chooser holds a copy of the chat list, so a chat
                // renamed on the phone is renamed there too.
                if let Some(picker) = &mut self.forward {
                    picker.refresh_chat(&chat);
                }
                self.upsert_chat(chat);
            }
            Event::ChatRemoved { jid } => {
                self.chats.retain(|c| c.jid != jid);
                // A chat removed on the phone cannot be a place to forward to.
                // Its row goes, so the chooser cannot offer a destination that
                // is not there.
                if let Some(picker) = &mut self.forward {
                    picker.forget_chat(&jid);
                }
                // A search box scoped to that chat has nothing left to search,
                // and one that searched everywhere is showing rows from it that
                // can no longer be opened. The scoped box closes; the rows from
                // the chat go from the other.
                let scoped_here = self
                    .search
                    .as_ref()
                    .map(|search| search.in_chat.as_deref() == Some(jid.as_str()))
                    .unwrap_or(false);
                if scoped_here {
                    self.search = None;
                } else if let Some(search) = &mut self.search {
                    search.forget_chat(&jid);
                }
                // A chat deleted on the phone can be the one on screen. Leaving
                // the thread open would keep showing messages that no longer
                // exist anywhere, and the next key would act on a chat that is
                // gone, so the thread closes and says why. A chat this device
                // deleted says so instead of blaming the phone: the account was
                // only told where a host has a route for it.
                let asked = self.deleting.as_deref() == Some(jid.as_str());
                if asked {
                    self.deleting = None;
                }
                if self.open.as_ref().map(|open| open.jid == jid).unwrap_or(false) {
                    self.open = None;
                    self.focus = Focus::List;
                    self.status = if asked {
                        String::from("that chat is gone from this device")
                    } else {
                        String::from("that chat was deleted on the phone")
                    };
                }
            }
            Event::ChatFlagChanged {
                jid,
                archived,
                pinned,
                muted_until,
                unread,
                unread_count,
            } => {
                let mut moved = None;
                if let Some(chat) = self.chats.iter_mut().find(|c| c.jid == jid) {
                    if let Some(v) = archived {
                        chat.archived = v;
                    }
                    if let Some(v) = pinned {
                        chat.pinned = v;
                    }
                    if let Some(v) = muted_until {
                        chat.muted_until = v;
                    }
                    if let Some(v) = unread {
                        chat.unread = v;
                    }
                    if let Some(v) = unread_count {
                        chat.unread_count = v;
                    }
                    if archived.is_some() && chat.archived != self.show_archived {
                        moved = Some(chat.jid.clone());
                    }
                }
                // The open thread's header says whether this chat is muted, so a
                // mute set on the phone reaches it the same way the list's row
                // does rather than waiting for the next chat update.
                if let Some(v) = muted_until
                    && let Some(open) = self.open.as_mut()
                    && open.jid == jid
                {
                    open.muted_until = v;
                }
                // Archiving from the inbox, or unarchiving from the archive,
                // takes the chat out of the list on screen.
                if let Some(jid) = moved {
                    self.chats.retain(|c| c.jid != jid);
                    self.clamp_selection();
                }
                self.sort_chats();
            }
            Event::ChatPresence { jid, state } => {
                if self.open.as_ref().map(|o| o.jid.as_str()) == Some(jid.as_str()) {
                    let label = match state {
                        joney_protocol::ChatPresenceState::Typing => TYPING_LINE,
                        joney_protocol::ChatPresenceState::Recording => RECORDING_LINE,
                        joney_protocol::ChatPresenceState::Paused => "",
                    };
                    // The status line carries other things too - a send that
                    // failed, a file being fetched, the last thing that was done -
                    // and somebody else's typing must not wipe one of those out.
                    // A typing line replaces a typing line, and clears one.
                    let was_typing =
                        self.status == TYPING_LINE || self.status == RECORDING_LINE;
                    if label.is_empty() {
                        if was_typing {
                            self.status.clear();
                        }
                        self.typing_line_at = None;
                    } else if self.status.is_empty() || was_typing {
                        self.status = label.to_string();
                        self.typing_line_at = Some(std::time::Instant::now());
                    }
                }
            }
            Event::SendQueued { .. } => {
                self.status = SENDING_LINE.to_string();
            }
            Event::SendResult {
                client_id,
                ok,
                error,
                ..
            } => {
                let unsent = self.pending.remove(&client_id);
                if ok {
                    // Only the line this send put up is cleared. Something else
                    // may have said something while it was in flight - a file that
                    // failed to store, a notice - and a send that worked is not a
                    // reason to take that away.
                    // A file or a voice note says "sending photo.jpg…" rather
                    // than the bare line, and it is the same sentence about the
                    // same send: both are the send's own line and both go when
                    // the send lands. Two sends at once can only clear the other's
                    // line early, which says less than it did rather than
                    // claiming something untrue.
                    if self.status == SENDING_LINE || self.status.starts_with("sending ") {
                        self.status.clear();
                    }
                } else {
                    let why = error.unwrap_or_else(|| "not sent".into());
                    // A send that failed took the words out of the box and
                    // cleared the draft, so they are given back: a message
                    // nobody received is exactly the one still worth having.
                    // New text in the box is not overwritten by it.
                    match unsent {
                        Some(text) if self.composer.is_empty() => {
                            self.composer = text;
                            self.caret_to_end();
                            self.status =
                                format!("not sent · {why} · the text is back in the box");
                        }
                        _ => self.status = format!("not sent · {why}"),
                    }
                }
            }
            Event::Backlog { chat_jid, count } => {
                if self.open.as_ref().map(|o| o.jid.as_str()) == Some(chat_jid.as_str())
                    && self.line_is_free(&["loaded "])
                {
                    self.status = format!("loaded {count} messages");
                }
            }
            Event::MediaReady {
                message_id,
                chat_jid,
                media,
            } => {
                if let Some(open) = &mut self.open
                    && open.jid == chat_jid
                    && let Some(m) = open.messages.iter_mut().find(|m| m.id == message_id)
                {
                    m.media = Some(media);
                }
                // The percent the status line was showing is now wrong: the
                // file is here, so the line stops counting and says so.
                if self.open.as_ref().map(|open| open.jid.as_str()) == Some(chat_jid.as_str())
                    && self.status.starts_with("downloading")
                {
                    self.status = String::from("the file is on this device");
                }
                self.ask_for_tiles();
            }
            Event::TileReady {
                path,
                width,
                height,
                rgb,
            } => {
                // A tile that does not match its own size is dropped rather than
                // drawn as garbage; the line above it still says what it is.
                if let Some(tile) = crate::tile::Tile::from_rgb(&rgb, width, height) {
                    self.tiles.borrow_mut().insert(path.clone(), tile);
                }
                // The answer arrived, so the ask is settled and is not made
                // again at this width.
                if let Some(ask) = self.tile_asks.borrow_mut().get_mut(&path) {
                    ask.answered = true;
                }
            }
            Event::BridgeState { state, detail } => {
                self.bridge = state;
                self.bridge_detail = detail.clone();
                self.banner = match state {
                    BridgeConnState::Ok => None,
                    BridgeConnState::Offline => {
                        Some(detail.unwrap_or_else(|| "offline".into()))
                    }
                    BridgeConnState::Reconnecting => {
                        Some(format!("reconnecting · {}", detail.unwrap_or_default()))
                    }
                    BridgeConnState::LoggedOut => {
                        // The phone has thrown this device out, so what the
                        // account said goes with it and only the banner stays.
                        self.forget_the_previous_account();
                        Some(detail.unwrap_or_else(|| "this account was logged out".into()))
                    }
                };
                // The diagnostics card's session line is a snapshot of the
                // daemon's answer. The connection has just changed under it, so
                // it asks again rather than going on saying "connected".
                if self.diagnostics.is_some() {
                    self.outbox.push(Command::DaemonStatus);
                }
                // A file cannot be arriving while the bridge is down, and the
                // line would go on saying it was until something else happened.
                // It says what actually happened instead.
                if !matches!(&self.bridge, BridgeConnState::Ok) {
                    // Presence is something the bridge reports, so with it down
                    // this box cannot say anybody is online. Last seen stays,
                    // because it was true when it was said.
                    if let Some(open) = &mut self.open {
                        open.presence.online = false;
                    }
                    // A send that has not been answered cannot be said to be on
                    // its way while the bridge is down. The message is still
                    // held, so the line says what is known instead of keeping a
                    // claim the connection has just taken away.
                    if self.status == SENDING_LINE {
                        self.status = match &self.bridge {
                            BridgeConnState::Reconnecting => {
                                String::from("not confirmed yet \u{00b7} reconnecting")
                            }
                            _ => String::from("not confirmed yet \u{00b7} the bridge is offline"),
                        };
                    }
                    let claiming = self.status.starts_with("downloading")
                        || self.status.starts_with("fetching the file");
                    if claiming {
                        self.status = match &self.bridge {
                            BridgeConnState::Reconnecting => {
                                String::from("the file stopped coming \u{00b7} reconnecting")
                            }
                            _ => String::from(
                                "the file stopped coming \u{00b7} the bridge is offline",
                            ),
                        };
                    }
                }
            }
            Event::AccountState { account } => {
                match self.accounts.iter_mut().find(|a| a.device_id == account.device_id) {
                    Some(slot) => *slot = account,
                    None => self.accounts.push(account),
                }
            }
            Event::Notice { level, text } => {
                // The one notice the screen can act on: the daemon says events
                // were dropped because this UI fell behind, so the list it is
                // showing may be missing some. Asking for the list again is what
                // makes the words true; saying it and doing nothing would promise
                // a refresh that never happens.
                if text.starts_with("missed ") && text.contains("events") {
                    self.outbox.push(Command::ChatsList {
                        archived: self.show_archived,
                    });
                }
                self.status = text.clone();
                if matches!(level, joney_protocol::NoticeLevel::Error) {
                    self.toast(&text);
                }
            }
            Event::LabelChanged { labels } => {
                // A label added, renamed or deleted on the phone arrives here
                // and nowhere else: the box reads the account's labels once at
                // startup, so without this push it keeps the ones the account
                // had then. The filter is checked against the new set, because
                // a label deleted elsewhere leaves a list with nothing in it,
                // which reads as an account with no chats at all.
                self.labels = labels;
                if self.label_filter.is_some() && self.label_name().is_none() {
                    self.label_filter = None;
                    self.selected = 0;
                    self.status = String::from("that label is gone; showing every chat");
                }
                if self.label_picker.is_some() {
                    // The box on screen would keep listing the old labels, so it
                    // is built again from the new ones with the cursor left on
                    // the filter that is still in force.
                    let mut picker = crate::labels::LabelPicker::new(self.labels.clone());
                    picker.select_filter(self.label_filter.as_deref());
                    self.label_picker = Some(picker);
                }
            }
            Event::MediaProgress {
                message_id,
                chat_jid,
                percent,
            } => {
                // A file being fetched has no other sign of progress: the row
                // says what it is and nothing says how far along it is until
                // the bytes are all there. The chat and the message are both
                // checked, so a download in another chat moves nothing here.
                if let Some(open) = &self.open
                    && open.jid == chat_jid
                    && open.messages.iter().any(|m| m.id == message_id)
                    && self.line_is_free(&["downloading"])
                {
                    // A percentage is shown when one was measured. A daemon that
                    // does not know how far along it is says so in words rather
                    // than leaving a number on screen that nothing is moving.
                    self.status = match percent {
                        Some(percent) => format!("downloading {percent}%"),
                        None => String::from("downloading"),
                    };
                }
            }
            Event::Presence {
                jid,
                state,
                last_seen,
            } => {
                // Presence is the one thing in the header that changes with no
                // message behind it. Without this arm the line beside the name
                // said nothing however long the chat stayed open.
                if let Some(open) = &mut self.open
                    && open.jid == jid
                {
                    open.presence = Presence {
                        online: matches!(state, joney_protocol::PresenceState::Available),
                        last_seen,
                    };
                }
            }
            Event::CallOffer {
                call_id,
                from_jid,
                group_jid,
            } => {
                // A call is being offered to this device. The line names who is
                // calling and says it cannot be taken here, because the one thing
                // a person must not do is wait for a key that does not exist.
                let who = self.name_for_jid(group_jid.as_deref().unwrap_or(&from_jid));
                self.call = Some(IncomingCall {
                    call_id,
                    who,
                    at: std::time::Instant::now(),
                });
            }
            Event::CallState { call_id, state } => {
                // The offer ends when it is taken or refused on another device,
                // or when the caller gives up. The line goes, and the status bar
                // says how it ended rather than the call simply disappearing.
                if self
                    .call
                    .as_ref()
                    .map(|call| call.call_id == call_id)
                    .unwrap_or(false)
                {
                    self.call = None;
                    self.status = match state.as_str() {
                        "accept" => String::from("the call was answered on another device"),
                        "reject" => String::from("the call was declined on another device"),
                        "" | "terminate" => String::from("the call ended"),
                        other => format!("the call ended ({other})"),
                    };
                }
            }
            _ => {}
        }
    }

    /// The line under a chat's name in the list, for a message that is the last
    /// thing said. In a group it says who said it, by the same rule the daemon's
    /// own preview uses; a direct chat has one other person in it and says just
    /// the words.
    fn row_preview(text: &str, chat_jid: &str, sender_name: &str, from_me: bool) -> String {
        let who = sender_name.split_whitespace().next().unwrap_or("").trim();
        if chat_jid.ends_with("@g.us") && !from_me && !who.is_empty() {
            joney_protocol::one_line(&format!("{who}: {text}"), 120)
        } else {
            joney_protocol::one_line(text, 120)
        }
    }

    fn on_message(&mut self, message: Message) {
        // The chat row learns about it first, so the list stays truthful even
        // when a different chat is open.
        if let Some(chat) = self.chats.iter_mut().find(|c| c.jid == message.chat_jid) {
            // A message that arrives out of order is not the newest thing said, so
            // the row's time only moves forward and the line under it goes with
            // the time rather than with whichever message landed last.
            let is_newest = message.ts >= chat.last_message_at;
            chat.last_message_at = chat.last_message_at.max(message.ts);
            // Only words are written here. A message with no text - a photo with
            // no caption, a voice note - has a preview the daemon words itself
            // ("photo", "voice note 0:04") and sends with the row, so writing
            // this message's own empty text here would blank the row until the
            // list was fetched again.
            if is_newest && let Some(text) = message.text.as_deref() {
                // In a group the list is the only place a message appears without
                // its thread, so the row says who wrote it, by the same rule the
                // daemon's own preview line uses. A direct chat has one other
                // person in it and a message of this account's is the row's own.
                chat.preview = Some(Self::row_preview(
                    text,
                    &message.chat_jid,
                    &message.sender_name,
                    message.from_me,
                ));
                chat.preview_kind = Some(preview_kind(message.kind));
            }
        }
        self.sort_chats();

        if self.open.as_ref().map(|o| o.jid.as_str()) == Some(message.chat_jid.as_str()) {
            // A message that lands while the reader is sitting on the newest
            // one belongs on screen under it, not below the fold. Anywhere else
            // the reader has scrolled up to read, and the view stays where it is
            // rather than yanking them down to every new line.
            let at_newest = self
                .open
                .as_ref()
                .map(|o| match o.messages.last() {
                    Some(last) => {
                        self.cursor.as_deref() == Some(last.id.as_str())
                            // Scrolling by hand moves the view without moving the
                            // cursor, so the cursor alone would say the reader is
                            // at the bottom while they are reading further up.
                            && self.view.borrow().from_bottom == 0
                    }
                    None => true,
                })
                .unwrap_or(false);
            // Only a message the reader can see has been read. One that arrives
            // below the fold has not, and a receipt for it would put blue ticks
            // on somebody's message that nobody looked at. The count below the
            // fold says how many are waiting, and the receipt goes when the
            // reader gets there.
            if at_newest && !message.from_me {
                self.clear_unread(&message.chat_jid);
                self.outbox.push(Command::MarkRead {
                    chat_jid: message.chat_jid.clone(),
                    up_to_message_id: Some(message.id.clone()),
                });
            }
            let open = self.open.as_mut().expect("checked");
            let mut followed = None;
            let mut arrived_below = false;
            if !open.messages.iter().any(|m| m.id == message.id) {
                if at_newest {
                    followed = Some(message.id.clone());
                } else {
                    arrived_below = true;
                }
                open.messages.push(message);
                if open.messages.len() > WINDOW {
                    open.messages.drain(..open.messages.len() - WINDOW);
                }
            }
            if arrived_below {
                open.below_fold += 1;
            }
            self.keep_cursor_in_window();
            if let Some(id) = followed {
                self.cursor = Some(id);
                self.cursor_moved = true;
            }
        }
    }

    /// Drop a chat's unread badge. Both halves of it: WhatsApp's Unread label
    /// membership, and the count the daemon sent.
    fn clear_unread(&mut self, jid: &str) {
        if let Some(chat) = self.chats.iter_mut().find(|c| c.jid == jid) {
            chat.unread = false;
            chat.unread_count = None;
        }
    }

    /// Add or update one chat, in the view it belongs to.
    ///
    /// The list shows the inbox or the archive, never both, so a chat that has
    /// moved to the other one leaves this list rather than sitting in it with a
    /// flag that says otherwise.
    fn upsert_chat(&mut self, chat: Chat) {
        // A timer turned on or off on the phone arrives with the chat row, and
        // a thread open on that chat has to hear it: the header would otherwise
        // keep saying messages disappear in a chat that has stopped doing that.
        if let Some(open) = &mut self.open
            && open.jid == chat.jid
        {
            open.ephemeral_secs = chat.ephemeral_secs;
            open.muted_until = chat.muted_until;
        }
        let belongs = chat.archived == self.show_archived;
        let known = self.chats.iter().any(|c| c.jid == chat.jid);
        if known && !belongs {
            let jid = chat.jid.clone();
            self.chats.retain(|c| c.jid != jid);
            self.clamp_selection();
            // The thread of a chat that has just left this list stays open - the
            // chat still exists, and reading it is not a mistake - but its row is
            // gone from the list, so the status line says where it went rather
            // than letting the list look like it lost something.
            if self.open.as_ref().map(|open| open.jid == jid).unwrap_or(false) {
                self.status = if chat.archived {
                    String::from("that chat was archived on the phone, so it is in the archive now")
                } else {
                    String::from("that chat was unarchived on the phone, so it is in the inbox now")
                };
            }
            return;
        }
        if !known && !belongs {
            return;
        }
        let renamed = (chat.jid.clone(), chat.name.clone());
        match self.chats.iter_mut().find(|c| c.jid == chat.jid) {
            Some(existing) => {
                let pinned = existing.pinned;
                let muted = existing.muted_until;
                let draft = existing.draft.clone();
                *existing = chat;
                existing.pinned = pinned;
                existing.muted_until = muted;
                existing.draft = draft;
            }
            None => self.chats.push(chat),
        }
        // The open thread's header carries the chat's name, so a rename that
        // reached the list has to reach the thread too: otherwise the row says
        // one name and the header above the messages says another.
        if let Some(open) = self.open.as_mut()
            && open.jid == renamed.0
        {
            open.name = renamed.1;
        }
        self.sort_chats();
    }

    /// Put the list in order, keeping the cursor on the chat it was on.
    ///
    /// A message arriving in another chat reorders the list under a person who
    /// is about to press a key on the chat they chose. The cursor is an index,
    /// so without this it would silently point at a different chat and the next
    /// `d` or `m` would land on the wrong one. The row under the cursor is
    /// remembered by jid and found again after the sort.
    /// Keep the cursor on a row that exists.
    ///
    /// The cursor indexes the rows on screen, and a label filter or the archive
    /// view can make that list shorter than the chats behind it, so a bound taken
    /// from every chat would leave the cursor past the end: no row highlighted,
    /// and keys that need a chat saying to pick one.
    fn clamp_selection(&mut self) {
        let rows = self.visible_chats().len();
        self.selected = self.selected.min(rows.saturating_sub(1));
    }

    fn sort_chats(&mut self) {
        let anchor = self.selected_chat().map(|chat| chat.jid.clone());
        self.chats
            .sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.last_message_at.cmp(&a.last_message_at)));
        let position = anchor.and_then(|anchor| {
            self.visible_chats()
                .iter()
                .position(|chat| chat.jid == anchor)
        });
        if let Some(position) = position {
            self.selected = position;
        }
    }

    /// Say something that only needs a moment. The status line keeps what stays
    /// up; a toast goes when its moment passes, and three are all that are ever
    /// up at once, because a screen full of them is not a screen.
    pub(crate) fn toast(&mut self, text: &str) {
        self.toasts.push(Toast {
            text: text.to_string(),
            until: std::time::Instant::now() + TOAST_LIFETIME,
        });
        while self.toasts.len() > TOAST_LIMIT {
            self.toasts.remove(0);
        }
    }

    /// Whether the status line is free for a routine note: nothing on it, or one
    /// of the notes this caller owns already. A failure, a notice or anything else
    /// somebody said is not pushed aside by progress.
    fn line_is_free(&self, mine: &[&str]) -> bool {
        self.status.is_empty()
            || self.status == STARTUP_LINE
            || mine
                .iter()
                .any(|prefix| self.status.starts_with(prefix))
    }

    /// The chats the list is showing: all of them, or the ones in the chosen
    /// label. The selection indexes this, not `chats`, so a filter can never
    /// leave the cursor on a row that is not on screen.
    pub fn visible_chats(&self) -> Vec<&Chat> {
        match &self.label_filter {
            None => self.chats.iter().collect(),
            Some(label) => self
                .chats
                .iter()
                .filter(|chat| chat.labels.iter().any(|id| id == label))
                .collect(),
        }
    }

    /// The label's own name, for the line above the list.
    pub fn label_name(&self) -> Option<String> {
        let filter = self.label_filter.as_ref()?;
        self.labels
            .iter()
            .find(|label| &label.id == filter)
            .map(|label| label.name.clone())
    }

    /// Narrow the list to a label, or clear the filter with an empty id.
    pub fn set_label_filter(&mut self, filter: Option<String>) {
        self.label_filter = filter.filter(|id| !id.is_empty());
        self.selected = 0;
        self.status = match self.label_name() {
            Some(name) => format!("showing {name}"),
            None => "showing every chat".to_string(),
        };
    }

    pub fn selected_chat(&self) -> Option<&Chat> {
        self.visible_chats().get(self.selected).copied()
    }

    // -- keys -----------------------------------------------------------

    /// A printable character. Only the composer takes these.
    pub fn on_char(&mut self, c: char) -> Outcome {
        if self.focus == Focus::Composer {
            let at = self.caret();
            let mut text: String = self.composer.chars().take(at).collect();
            text.push(c);
            text.extend(self.composer.chars().skip(at));
            self.composer = text;
            self.composer_caret = at + 1;
            self.note_typing();
        }
        Outcome::None
    }

    /// Text that arrived as one paste, into the box where the caret is.
    ///
    /// A terminal with bracketed paste on sends a paste as one event, so before
    /// this a pasted link, a code or a paragraph did nothing at all. Only the
    /// box takes it, and only when nothing is on top of the box: a paste that
    /// landed in a card's field would be a surprise. The newlines a paste
    /// carries are kept - a pasted paragraph is a message with paragraphs in
    /// it - and a paste that would take the message past WhatsApp's limit is
    /// refused whole, with the words left where they were.
    pub fn on_paste(&mut self, text: &str) -> Outcome {
        if self.focus != Focus::Composer || self.overlay.is_some() {
            return Outcome::None;
        }
        // A carriage return is what a Windows clipboard puts at the end of a
        // line; the box's own newline is what a message carries.
        let pasted: String = text.chars().filter(|c| *c != '\r').collect();
        let at = self.caret();
        let mut whole: String = self.composer.chars().take(at).collect();
        whole.push_str(&pasted);
        whole.extend(self.composer.chars().skip(at));
        if whole.chars().count() > MAX_MESSAGE_CHARS {
            self.status = format!(
                "a message is at most {MAX_MESSAGE_CHARS} characters, so the paste was not taken"
            );
            return Outcome::None;
        }
        self.composer = whole;
        self.composer_caret = at + pasted.chars().count();
        self.note_typing();
        Outcome::None
    }

    /// The caret, kept inside the text whatever the text is now.
    fn caret(&self) -> usize {
        self.composer_caret.min(self.composer.chars().count())
    }

    /// ctrl-j in the box: a newline where the caret is, not always at the end.
    pub fn on_newline(&mut self) -> Outcome {
        if self.focus == Focus::Composer {
            self.on_char('\n');
        }
        Outcome::None
    }

    /// Left and right in the box move the caret, not the focus.
    pub fn move_caret(&mut self, by: isize) -> Outcome {
        let len = self.composer.chars().count() as isize;
        self.composer_caret = (self.caret() as isize + by).clamp(0, len) as usize;
        Outcome::None
    }

    /// Home and end in the box.
    pub fn caret_to(&mut self, end: bool) -> Outcome {
        self.composer_caret = if end { self.composer.chars().count() } else { 0 };
        Outcome::None
    }

    /// Put the caret at the end, which is where it belongs after the box is
    /// filled from somewhere else: a draft, or words given back by a failure.
    pub fn caret_to_end(&mut self) {
        self.composer_caret = self.composer.chars().count();
    }

    pub fn on_backspace(&mut self) -> Outcome {
        if self.focus == Focus::Composer {
            let at = self.caret();
            if at > 0 {
                let mut text: String = self.composer.chars().take(at - 1).collect();
                text.extend(self.composer.chars().skip(at));
                self.composer = text;
                self.composer_caret = at - 1;
            }
            if self.composer.is_empty() {
                self.stop_typing();
            } else {
                self.note_typing();
            }
        }
        Outcome::None
    }

    /// Tell the chat that this account is typing. The notice goes out once per
    /// run: WhatsApp shows it for a few seconds, and a key that follows is what
    /// keeps it alive, so a key per letter would be noise on the wire.
    fn note_typing(&mut self) {
        if self.focus != Focus::Composer || self.composer.is_empty() {
            return;
        }
        let Some(chat_jid) = self.open.as_ref().map(|open| open.jid.clone()) else {
            return;
        };
        self.typing_at = Some(std::time::Instant::now());
        if self.typing_sent {
            return;
        }
        self.typing_sent = true;
        self.outbox.push(Command::Typing {
            chat_jid,
            state: joney_protocol::TypingState::Start,
        });
    }

    /// Stop saying "typing": the message went, the box emptied, or the run went
    /// on long enough that WhatsApp would have dropped the indicator anyway.
    pub fn stop_typing(&mut self) {
        self.typing_at = None;
        if !self.typing_sent {
            return;
        }
        self.typing_sent = false;
        let Some(chat_jid) = self.open.as_ref().map(|open| open.jid.clone()) else {
            return;
        };
        self.outbox.push(Command::Typing {
            chat_jid,
            state: joney_protocol::TypingState::Stop,
        });
    }

    /// Called once a frame: a typing notice nobody renewed for ten seconds is
    /// taken back rather than left on somebody else's screen.
    pub fn check_typing(&mut self, now: std::time::Instant) {
        let Some(at) = self.typing_at else {
            return;
        };
        if now.duration_since(at).as_secs() >= TYPING_NOTICE_SECS {
            self.stop_typing();
        }
    }

    /// Called once a frame: a call offer nobody ended is taken off the screen
    /// after a minute, rather than sitting there as if the call were still
    /// ringing.
    pub fn check_call(&mut self, now: std::time::Instant) {
        let Some(call) = &self.call else {
            return;
        };
        if now.duration_since(call.at).as_secs() >= CALL_RING_SECS {
            self.call = None;
        }
    }

    /// The name for a jid: the chat's own name when the account has one, else
    /// the number it came from. A caller this device has no name for is named by
    /// their number rather than by a name nothing supports.
    fn name_for_jid(&self, jid: &str) -> String {
        if let Some(chat) = self.chats.iter().find(|chat| chat.jid == jid)
            && !chat.name.trim().is_empty()
        {
            return chat.name.clone();
        }
        let bare = jid.split('@').next().unwrap_or(jid);
        if bare.is_empty() {
            String::from(jid)
        } else {
            bare.to_string()
        }
    }

    /// Enter, per pane.
    pub fn on_enter(&mut self) -> Outcome {
        match self.focus {
            Focus::List => {
                if let Some(chat) = self.selected_chat() {
                    let jid = chat.jid.clone();
                    let name = chat.name.clone();
                    // Opening a chat is reading it, and that lives in open_chat
                    // so a search hit and the list behave the same way.
                    return self.open_chat(jid, name);
                }
                Outcome::None
            }
            Focus::Thread => {
                self.focus = Focus::Composer;
                Outcome::None
            }
            Focus::Composer => self.send_composer(),
        }
    }

    /// ctrl-v: send the attached recording as a voice note.
    ///
    /// A voice note is a recording, not a file with a name: it goes with no
    /// caption and WhatsApp draws it as something to play rather than a
    /// document to open. The attach has to be audio, and anything else says so
    /// instead of going out as the wrong thing.
    pub fn send_voice_note(&mut self) -> Outcome {
        let Some((path, kind)) = self.pending_file.clone() else {
            self.status =
                String::from("attach a recording first: ctrl-o picks a file, then ctrl-v sends it");
            return Outcome::None;
        };
        if kind != joney_protocol::MediaKind::Audio {
            self.status = String::from("a voice note is a recording, and that file is not audio");
            return Outcome::None;
        }
        // A voice note carries no caption, so words in the box would be thrown
        // away by the send. They stay where they are and the line says why.
        if !self.composer.trim().is_empty() {
            self.status =
                String::from("a voice note carries no caption; clear the box to send it as one");
            return Outcome::None;
        }
        let Some(open) = self.open.as_ref() else {
            return Outcome::None;
        };
        let chat_jid = open.jid.clone();
        let name = std::path::Path::new(&path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.clone());
        self.pending_file = None;
        self.composer.clear();
        self.composer_caret = 0;
        self.outbox.push(Command::DraftSet {
            chat_jid: chat_jid.clone(),
            text: String::new(),
        });
        self.next_client_id += 1;
        self.status = format!("sending {name} as a voice note…");
        Outcome::Send(Command::SendMedia {
            chat_jid,
            path,
            kind,
            caption: None,
            reply_to: None,
            voice_note: true,
            view_once: false,
            client_id: format!("local-{}-{name}", self.next_client_id),
        })
    }

    /// y in the message menu: send a failed message's words again.
    ///
    /// A send that failed leaves its words on a row with a cross and no way to
    /// try again. This puts them on the wire as a new send and takes the failed
    /// row off this device, so the thread does not keep a message that never went
    /// next to the one that did. Only a message this account sent, that failed,
    /// with words in it, is offered.
    pub fn retry_failed(&mut self, message_id: &str) -> Outcome {
        let Some(open) = self.open.as_ref() else {
            self.status = String::from("open a chat first");
            return Outcome::None;
        };
        let chat_jid = open.jid.clone();
        let Some(message) = open.messages.iter().find(|m| m.id == message_id) else {
            self.status = String::from("that message is not here any more");
            return Outcome::None;
        };
        if !message.from_me || message.ack != joney_protocol::Ack::Failed {
            self.status =
                String::from("only a message this account sent, that failed, can go again");
            return Outcome::None;
        }
        let failed_id = message.id.clone();
        let Some(text) = message.text.clone().filter(|text| !text.trim().is_empty()) else {
            self.status = String::from("that message has no words to send again");
            return Outcome::None;
        };
        self.outbox.push(Command::DeleteLocal {
            chat_jid: chat_jid.clone(),
            message_id: failed_id,
        });
        // A failed send puts its words back in the box, so the same words are
        // often sitting there. Sending them again would leave that copy behind as
        // a second copy of the same message waiting for an enter, so the box is
        // cleared when it holds exactly what is going.
        if self.composer.trim_end() == text {
            self.composer.clear();
            self.composer_caret = 0;
            self.outbox.push(Command::DraftSet {
                chat_jid: chat_jid.clone(),
                text: String::new(),
            });
        }
        self.next_client_id += 1;
        let client_id = format!("local-{}", self.next_client_id);
        self.pending.insert(client_id.clone(), text.clone());
        self.status = String::from("sending it again\u{2026}");
        Outcome::Send(Command::SendText {
            chat_jid,
            text,
            reply_to: None,
            mentions: Vec::new(),
            client_id,
        })
    }

    /// The kind of media a path looks like, from its extension. A file whose
    /// type is unknown is a document: WhatsApp sends it as a file, which is what
    /// it is, rather than guessing that it is a picture.
    pub fn media_kind(path: &std::path::Path) -> joney_protocol::MediaKind {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" => {
                joney_protocol::MediaKind::Image
            }
            "mp4" | "mov" | "mkv" | "webm" | "avi" => joney_protocol::MediaKind::Video,
            "opus" | "ogg" | "m4a" | "mp3" | "wav" => joney_protocol::MediaKind::Audio,
            _ => joney_protocol::MediaKind::Document,
        }
    }

    /// Take the file the picker chose and wait for its caption.
    ///
    /// WhatsApp Web's attach is the same box as a message: what is typed goes
    /// with the file as its caption, and an empty box sends the file with none.
    /// Nothing goes out until enter, so a file attached by mistake costs an
    /// escape rather than a message.
    pub fn attach_file(&mut self, path: std::path::PathBuf) -> Outcome {
        if self.open.is_none() {
            self.status = "open a chat first".into();
            return Outcome::None;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        // A file over the limit is refused before the attach, so nothing is
        // uploaded for a send that cannot happen. A path that cannot be read is
        // left to the upload to complain about: this is a limit, not a check
        // that the file is there.
        if let Ok(meta) = std::fs::metadata(&path)
            && meta.len() > MAX_FILE_BYTES
        {
            self.status = format!(
                "{name} is {} and WhatsApp takes files up to 2 GB",
                crate::picker::bytes(meta.len())
            );
            return Outcome::None;
        }
        let kind = Self::media_kind(&path);
        self.pending_file = Some((path.display().to_string(), kind));
        // The box is where the caption goes, so the keys belong to it now: a
        // file attached from the thread would otherwise wait for an enter that
        // the thread's own keys never send.
        self.focus = Focus::Composer;
        self.caret_to_end();
        // A recording has a second way out, and the line says so where it
        // matters rather than leaving the key to be found in the list.
        self.status = if kind == joney_protocol::MediaKind::Audio {
            format!(
                "{name} is ready; enter sends it with the box, ctrl-v as a voice note, esc cancels"
            )
        } else {
            format!("{name} is ready; enter sends it with the box, esc cancels")
        };
        Outcome::None
    }

    /// Open a chat by jid, wherever the request came from: the list, or a
    /// search hit whose chat may not be in the loaded list at all.
    pub fn open_chat(&mut self, jid: String, name: String) -> Outcome {
        // A draft belongs to the chat it was written in: the one being left is
        // saved first, and the one being opened brings its own back.
        self.save_draft();
        // The typing notice names the chat being left, so it is taken back
        // before the open chat changes: otherwise the notice for that chat is
        // never withdrawn, and the next keypress here sends nothing because the
        // box still believes a notice is up.
        self.stop_typing();
        self.composer = self
            .chats
            .iter()
            .find(|chat| chat.jid == jid)
            .and_then(|chat| chat.draft.clone())
            .unwrap_or_default();
        self.caret_to_end();
        // The selection indexes the rows on screen, and a label filter shortens
        // that list: a chat the filter hides would leave the cursor on somebody
        // else's row while the thread shows this one, so the filter is dropped
        // rather than pointing at the wrong chat.
        let visible = self.visible_chats().iter().position(|chat| chat.jid == jid);
        if let Some(visible) = visible {
            self.selected = visible;
        } else if let Some(index) = self.chats.iter().position(|chat| chat.jid == jid) {
            self.label_filter = None;
            self.selected = index;
        }
        // A chat's disappearing timer comes with its row, so the thread knows
        // before its first page arrives whether what it shows will last.
        let (ephemeral_secs, muted_until) = self
            .chats
            .iter()
            .find(|chat| chat.jid == jid)
            .map(|chat| (chat.ephemeral_secs, chat.muted_until))
            .unwrap_or((0, None));
        self.open = Some(OpenChat {
            jid: jid.clone(),
            name,
            loading: true,
            ephemeral_secs,
            muted_until,
            ..Default::default()
        });
        self.focus = Focus::Thread;
        // A reply waiting in the last chat is about that chat's message.
        self.reply_to = None;
        // An edit is the same: it names a message in the chat being left, and
        // the box here belongs to another conversation now.
        self.editing = None;
        // A file attached for the chat being left is not for this one either:
        // the caption it was waiting for was this conversation's box, and that
        // box is now somebody else's.
        self.pending_file = None;
        // A menu or a picker is about one message in the chat being left, and
        // it sends with whichever chat is open when the choice is made. Closing
        // them here is what stops a choice from naming a message in another
        // conversation.
        self.actions = None;
        self.react = None;
        self.poll = None;
        *self.view.borrow_mut() = View::default();
        self.index.borrow_mut().clear();
        self.status = "loading messages…".into();
        // A receipt is about one chat's messages: the next chat starts fresh.
        self.last_receipt = None;
        self.clear_unread(&jid);
        self.outbox.push(Command::MarkRead {
            chat_jid: jid.clone(),
            up_to_message_id: None,
        });
        // WhatsApp only reports that somebody is typing if it has been asked to
        // watch them, and it is asked per person, so a group has nobody to ask
        // for: its members are watched when their own chat is opened.
        if jid.ends_with("@s.whatsapp.net") {
            self.outbox.push(Command::PresenceSubscribe { jid: jid.clone() });
        }
        Outcome::Send(Command::LoadMessages {
            chat_jid: jid,
            before: None,
            limit: 50,
        })
    }

    /// A device that has been unlinked leaves nothing of the account behind.
    ///
    /// The banner and the account row stay, because they are how the person
    /// knows what happened and which number it happened to. Everything that
    /// holds what was said goes: the list, the previews, the open thread, the
    /// words in the box, the pictures, and every card that quotes a message.
    /// A logged-out account should not keep reading on the screen after the
    /// phone has thrown it out, which is what WhatsApp Web does for the same
    /// reason.
    fn forget_the_previous_account(&mut self) {
        self.chats.clear();
        self.selected = 0;
        self.open = None;
        self.cursor = None;
        self.cursor_moved = true;
        self.reply_to = None;
        self.editing = None;
        self.unsent_edit = None;
        self.pending.clear();
        self.composer.clear();
        self.composer_caret = 0;
        self.pending_file = None;
        self.search = None;
        self.overlay = None;
        self.actions = None;
        self.react = None;
        self.poll = None;
        self.poll_compose = None;
        self.forward = None;
        self.starred = None;
        self.info = None;
        self.jump = None;
        self.new_chat = None;
        self.status_composer = None;
        self.group = None;
        self.channel = None;
        self.channels = None;
        self.group_create = None;
        self.disappearing = None;
        self.label_picker = None;
        self.label_name = None;
        self.label_filter = None;
        self.label_delete = None;
        self.labels.clear();
        self.blocked = None;
        self.picker = None;
        self.settings = None;
        self.diagnostics = None;
        self.pairing = None;
        self.about_edit = false;
        self.name_edit = false;
        self.profile_ask = None;
        self.pending_status = None;
        self.pending_group_create = false;
        self.pending_photo = false;
        self.pending_disappearing = None;
        self.pending_requests = false;
        self.pending_jump = None;
        self.last_receipt = None;
        self.block_ask = None;
        self.danger_ask = None;
        self.chat_ask = None;
        self.show_archived = false;
        self.typing_sent = false;
        self.typing_at = None;
        self.tiles.borrow_mut().clear();
        self.tile_asks.borrow_mut().clear();
        *self.view.borrow_mut() = View::default();
        self.index.borrow_mut().clear();
        self.status = String::from("this account is logged out; link a device again to use it");
    }

    /// Open a chat at one message: what a search result asks for.
    ///
    /// Opening the chat is not enough, because the page it opens with is the
    /// newest one and the message found may be far above it. The jump is
    /// remembered here and landed by `land_pending_jump` once a page arrives.
    pub fn open_at(
        &mut self,
        jid: String,
        name: String,
        message_id: String,
        ts: Timestamp,
    ) -> Outcome {
        let outcome = self.open_chat(jid, name);
        self.pending_jump = Some(PendingJump {
            id: message_id,
            ts,
            asked: false,
        });
        outcome
    }

    /// Land on the message a search result asked for.
    ///
    /// When the page that arrived holds it, the cursor goes there and the view
    /// is anchored to it, so it is at the top of the screen rather than
    /// somewhere above it. When it does not, the window around its time is
    /// asked for once; a message that is still missing after that is not on this
    /// device, and saying so is better than leaving the cursor somewhere the
    /// person did not choose.
    fn land_pending_jump(&mut self) {
        let Some(pending) = self.pending_jump.take() else {
            return;
        };
        let Some(open) = self.open.as_ref() else {
            return;
        };
        if open.messages.iter().any(|message| message.id == pending.id) {
            self.cursor = Some(pending.id.clone());
            self.cursor_moved = true;
            let mut view = self.view.borrow_mut();
            *view = View::default();
            view.anchor = Some((pending.id, 0));
            return;
        }
        if pending.asked {
            self.status = String::from("that message is not on this device");
            return;
        }
        self.outbox.push(Command::LoadAround {
            chat_jid: open.jid.clone(),
            ts: pending.ts,
            limit: 50,
        });
        self.pending_jump = Some(PendingJump {
            asked: true,
            ..pending
        });
    }

    /// n in the list: start a chat with a number that is not in the list yet.
    ///
    /// The number is typed, not picked, which is the one way to reach somebody
    /// whose chat this account has never had.
    pub fn begin_new_chat(&mut self) {
        self.new_chat = Some(String::new());
        self.status = String::from("new chat · type a number, enter opens it, esc cancels");
    }

    /// P in the list: start a poll in the selected chat.
    ///
    /// A poll is a message like any other, so it is composed against a chat and
    /// not against the open thread: the row the cursor is on is the one it goes
    /// to, and the status line names it so there is no guessing.
    pub fn begin_poll(&mut self) {
        let Some(chat) = self.selected_chat().map(|c| (c.jid.clone(), c.name.clone())) else {
            self.status = String::from("pick a chat first");
            return;
        };
        self.next_client_id += 1;
        let client_id = format!("local-{}", self.next_client_id);
        let compose = crate::poll_compose::PollCompose::new(chat.0, chat.1, client_id);
        self.status = compose.line();
        self.poll_compose = Some(compose);
    }

    /// One character in the new-chat box. Only digits are kept: the separators
    /// people type between them would make a number that is not a number.
    pub fn new_chat_char(&mut self, c: char) {
        let Some(length) = self.new_chat.as_ref().map(|digits| digits.chars().count()) else {
            return;
        };
        if !c.is_ascii_digit() {
            return;
        }
        // A sixteenth digit cannot belong to a number, so the box says why it
        // is not taken rather than swallowing the key.
        if length >= MAX_PHONE_DIGITS {
            self.status = format!("a number is at most {MAX_PHONE_DIGITS} digits");
            return;
        }
        if let Some(digits) = &mut self.new_chat {
            digits.push(c);
        }
        self.new_chat_status();
    }

    /// Backspace in the new-chat box.
    pub fn new_chat_backspace(&mut self) {
        if let Some(digits) = &mut self.new_chat {
            digits.pop();
        }
        self.new_chat_status();
    }

    fn new_chat_status(&mut self) {
        let digits = self.new_chat.clone().unwrap_or_default();
        self.status = if digits.is_empty() {
            String::from("new chat · type a number, enter opens it, esc cancels")
        } else {
            format!("new chat · +{digits} · enter opens it, esc cancels")
        };
    }

    /// Enter in the new-chat box: open the chat with that number.
    ///
    /// Nothing is checked against the server first. A number that is not on
    /// WhatsApp answers with the real reason when the first message is sent,
    /// and a box that waited on the network to say so would be slower and no
    /// more true.
    pub fn open_new_chat(&mut self) -> Outcome {
        let Some(digits) = self.new_chat.clone() else {
            return Outcome::None;
        };
        if digits.chars().count() < 7 {
            self.status = String::from("that is not a number yet");
            return Outcome::None;
        }
        self.new_chat = None;
        let jid = format!("{digits}@s.whatsapp.net");
        let name = format!("+{digits}");
        self.open_chat(jid, name)
    }

    /// a in the list: look at the archived chats, or go back to the inbox.
    ///
    /// The daemon keeps archived chats out of the inbox list, so asking for them
    /// is a different question rather than a filter over what is already here.
    pub fn toggle_archived(&mut self) -> Outcome {
        self.show_archived = !self.show_archived;
        self.selected = 0;
        self.status = if self.show_archived {
            String::from("archived chats")
        } else {
            String::from("inbox")
        };
        Outcome::Send(Command::ChatsList {
            archived: self.show_archived,
        })
    }

    /// u in the list: mark the chat under the cursor unread again, so it can be
    /// found later. WhatsApp keeps this on the account rather than on the
    /// device, which is why it is a command and not a local flag.
    pub fn on_mark_unread(&mut self) -> Outcome {
        let Some(chat) = self.selected_chat() else {
            self.status = String::from("pick a chat first");
            return Outcome::None;
        };
        let jid = chat.jid.clone();
        self.status = String::from("marked unread");
        Outcome::Send(Command::MarkUnread { chat_jid: jid })
    }

    /// d in the list: delete the chat under the cursor, after asking once.
    pub fn on_delete(&mut self) -> Outcome {
        self.on_danger(Danger::Delete)
    }

    /// c in the list: empty the chat's history, keeping the chat.
    pub fn on_clear(&mut self) -> Outcome {
        self.on_danger(Danger::Clear)
    }

    /// The two destructive keys share one question, so pressing d and then c
    /// asks about clearing rather than deleting something nobody confirmed.
    fn on_danger(&mut self, kind: Danger) -> Outcome {
        let Some(chat) = self.selected_chat() else {
            return Outcome::None;
        };
        let jid = chat.jid.clone();
        let name = chat.name.clone();
        if self.danger_ask.as_ref() == Some(&(jid.clone(), kind)) {
            self.danger_ask = None;
            return match kind {
                Danger::Delete => {
                    self.status = format!("deleting {name}…");
                    self.deleting = Some(jid.clone());
                    Outcome::Send(Command::ChatDelete { chat_jid: jid })
                }
                Danger::Clear => {
                    self.status = format!("clearing {name}…");
                    Outcome::Send(Command::ChatClear { chat_jid: jid })
                }
            };
        }
        self.danger_ask = Some((jid, kind));
        self.status = match kind {
            Danger::Delete => format!("press d again to delete {name} from this device"),
            Danger::Clear => format!("press c again to clear {name}'s history on this device"),
        };
        Outcome::None
    }

    /// p and e in the list: pin the chat to the top, or archive it. Both live
    /// on the account rather than on this device, so both ask for a second
    /// press, and both say which way the press will go.
    pub fn on_chat_change(&mut self, change: ChatChange) -> Outcome {
        let Some(chat) = self.selected_chat() else {
            return Outcome::None;
        };
        let jid = chat.jid.clone();
        let name = chat.name.clone();
        // A mute key on a chat that is already muted is the way out of it: the
        // same key cannot both mute and unmute without saying which it will do.
        let muted = chat.muted_until.is_some();
        let now = chrono::Utc::now().timestamp_millis();
        // `on` is the state the press would leave the chat in, not the one it
        // is in now: the sentence and the command both read it that way.
        let on = match change {
            ChatChange::Pin => !chat.pinned,
            ChatChange::Archive => !chat.archived,
            ChatChange::MuteForNow | ChatChange::MuteAlways => !muted,
        };
        if self.chat_ask.as_ref() == Some(&(change, jid.clone())) {
            self.chat_ask = None;
            self.status = format!("{}…", change.sentence(on, &name));
            return Outcome::Send(match change {
                ChatChange::Pin => Command::Pin {
                    chat_jid: jid,
                    on,
                },
                ChatChange::Archive => Command::Archive {
                    chat_jid: jid,
                    on,
                },
                ChatChange::MuteForNow | ChatChange::MuteAlways => Command::Mute {
                    chat_jid: jid,
                    until: if !on {
                        None
                    } else if change == ChatChange::MuteAlways {
                        // Far enough out that it is a mute with no end anyone
                        // will reach, which is what "always" means to the server.
                        Some(now + 100 * 365 * 24 * 60 * 60 * 1000)
                    } else {
                        Some(now + MUTE_FOR_MS)
                    },
                },
            });
        }
        // One question at a time: asking for one of these replaces another.
        self.danger_ask = None;
        self.block_ask = None;
        self.chat_ask = Some((change, jid));
        self.status = format!("press {} again to {}", change.key(), change.sentence(on, &name));
        Outcome::None
    }

    /// b in the list: block the chat under the cursor, after asking once.
    /// Blocking changes the account and stops that person reaching this one, so
    /// a stray key must not do it.
    pub fn on_block(&mut self) -> Outcome {
        let Some(chat) = self.selected_chat() else {
            return Outcome::None;
        };
        let jid = chat.jid.clone();
        let name = chat.name.clone();
        if self.block_ask.as_deref() == Some(jid.as_str()) {
            self.block_ask = None;
            self.status = format!("blocking {name}…");
            return Outcome::Send(Command::Block { jid, on: true });
        }
        self.block_ask = Some(jid);
        self.status = String::from("press b again to block this chat");
        Outcome::None
    }

    /// Keep what is in the composer with the chat it was written in. A draft is
    /// this device's own (spec 3.4), so nothing about it goes to WhatsApp.
    /// Before the loop ends: the draft is kept with the chat it was written in,
    /// and the typing notice is taken back. A notice left up says this box is
    /// still typing to somebody whose message will never come.
    pub fn quitting(&mut self) {
        self.stop_typing();
        self.save_draft();
    }

    pub fn save_draft(&mut self) {
        let Some(open) = &self.open else {
            return;
        };
        let chat_jid = open.jid.clone();
        let text = self.composer.trim_end().to_string();
        // The row keeps it as well as the store. Coming back to a chat reads the
        // draft from the row, and the daemon's answer would arrive after that
        // read: without this, leaving a chat and coming back lost the words that
        // were being typed in it.
        if let Some(chat) = self.chats.iter_mut().find(|chat| chat.jid == chat_jid) {
            chat.draft = if text.is_empty() { None } else { Some(text.clone()) };
        }
        self.outbox.push(Command::DraftSet { chat_jid, text });
    }

    /// Put the open chat's draft back in the box, once a setting or an edit has
    /// had its say. What was being typed belongs to its chat, not to the thing
    /// that borrowed the box.
    fn restore_draft(&mut self) {
        let Some(open) = &self.open else {
            self.composer.clear();
            self.composer_caret = 0;
            return;
        };
        let jid = open.jid.clone();
        self.composer = draft_for(&self.chats, &jid);
        self.caret_to_end();
    }

    /// Take a label's name into the box: a new label, or the new name of one.
    pub fn begin_label_name(&mut self, kind: LabelName) {
        // Half a message in the box belongs to its chat: it is saved before the
        // box is taken, and comes back when the label is done with it.
        self.save_draft();
        self.composer.clear();
        self.composer_caret = 0;
        self.label_delete = None;
        self.label_name = Some(kind);
        self.focus = Focus::Composer;
        self.status = String::from("label name · enter saves · esc leaves it");
    }

    /// `d` on a label asks once and then deletes. A label that goes takes its
    /// chats out of that filter with it, so one keypress is too easy.
    pub fn ask_label_delete(&mut self, id: String) -> Outcome {
        if self.label_delete.as_deref() == Some(id.as_str()) {
            self.label_delete = None;
            self.status = String::from("deleting the label…");
            return Outcome::Send(Command::LabelDelete { id });
        }
        self.label_delete = Some(id);
        self.status = String::from("press d again to delete this label");
        Outcome::None
    }

    fn send_composer(&mut self) -> Outcome {
        // A status broadcast is not a conversation: a linked device is never given
        // other people's statuses and cannot post to them, so a send from here
        // would be a write that goes nowhere. Saying why is the whole of what this
        // client can do about the statuses it cannot read.
        if self
            .open
            .as_ref()
            .is_some_and(|open| ChatKind::of_jid(&open.jid) == ChatKind::Status)
        {
            self.status = String::from(
                "a linked device cannot post to a status broadcast; ctrl-t posts your own status",
            );
            return Outcome::None;
        }
        // A file waiting for its caption goes with whatever is in the box, and an
        // empty box is a file with no caption rather than nothing to send.
        if let Some((path, kind)) = self.pending_file.clone() {
            let caption = self.composer.trim_end().to_string();
            let length = caption.chars().count();
            if length > MAX_CAPTION_CHARS {
                self.status = format!(
                    "that caption is {length} characters, and a caption takes at most {MAX_CAPTION_CHARS}"
                );
                return Outcome::None;
            }
            let Some(open) = self.open.as_ref() else {
                return Outcome::None;
            };
            let chat_jid = open.jid.clone();
            let name = std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            self.pending_file = None;
            self.composer.clear();
            self.composer_caret = 0;
            self.outbox.push(Command::DraftSet {
                chat_jid: chat_jid.clone(),
                text: String::new(),
            });
            self.next_client_id += 1;
            self.status = format!("sending {name}…");
            return Outcome::Send(Command::SendMedia {
                chat_jid,
                path,
                kind,
                caption: if caption.is_empty() {
                    None
                } else {
                    Some(caption)
                },
                reply_to: self.reply_to.take(),
                voice_note: false,
                view_once: false,
                client_id: format!("local-{}-{name}", self.next_client_id),
            });
        }
        let text = self.composer.trim_end().to_string();
        if text.is_empty() {
            // An empty box says nothing as a message, but it is also not a label
            // name: saying which one it is missing is better than a key that
            // looks broken.
            if self.label_name.is_some() {
                self.status = String::from("a label needs a name");
            }
            return Outcome::None;
        }
        // The account's name and its about text are not messages: they change
        // what everybody with this number sees, so a typo would go out to all of
        // them on one keypress. The first enter only asks, with the words in the
        // prompt; the second one, with the same words, sends them.
        let profile_field = if self.about_edit {
            Some(joney_protocol::ProfileField::About)
        } else if self.name_edit {
            Some(joney_protocol::ProfileField::Pushname)
        } else {
            None
        };
        if let Some(field) = profile_field {
            let what = match field {
                joney_protocol::ProfileField::About => "about text",
                _ => "name",
            };
            // A value over WhatsApp's limit would be saved and refused, with
            // the box already emptied: it stops here, with the words still in
            // the box and the number in the line.
            let limit = match field {
                joney_protocol::ProfileField::About => MAX_ABOUT_CHARS,
                _ => MAX_PROFILE_NAME_CHARS,
            };
            let length = text.chars().count();
            if length > limit {
                self.status = format!(
                    "that {what} is {length} characters, and WhatsApp takes at most {limit}"
                );
                return Outcome::None;
            }
            if self.profile_ask.as_ref() == Some(&(field, text.clone())) {
                self.profile_ask = None;
                self.about_edit = false;
                self.name_edit = false;
                self.restore_draft();
                self.status = format!("saving the {what}…");
                // The card comes back with the answer in it, so the new value is
                // read off the account rather than assumed from the keypress.
                self.settings = Some(crate::settings::Settings::loading());
                // The card is what is on screen now, so the box behind it is not
                // where a keypress should land.
                self.focus = Focus::List;
                self.outbox.push(Command::ProfileGet);
                return Outcome::Send(Command::ProfileSet {
                    field,
                    value: text,
                });
            }
            self.profile_ask = Some((field, text.clone()));
            self.status = format!("press enter again to save “{text}” as this account's {what}");
            return Outcome::None;
        }
        // A label's name is not a message either: it makes a label or renames
        // one, and the box is emptied either way.
        if let Some(kind) = self.label_name.take() {
            self.restore_draft();
            match kind {
                LabelName::New => {
                    self.status = format!("making the label “{text}”…");
                    return Outcome::Send(Command::LabelCreate {
                        name: text,
                        color: None,
                    });
                }
                LabelName::Rename(id) => {
                    self.status = format!("renaming the label to “{text}”…");
                    return Outcome::Send(Command::LabelRename {
                        id,
                        name: text,
                        color: None,
                    });
                }
            }
        }
        // WhatsApp takes a limited number of characters in one message. Words
        // over it are refused here, with the number, rather than sent and failed
        // by the other end: the box keeps them to be split.
        let length = text.chars().count();
        if length > MAX_MESSAGE_CHARS {
            self.status = format!(
                "that is {length} characters, and one message takes at most {MAX_MESSAGE_CHARS}"
            );
            return Outcome::None;
        }
        // Nothing can be sent with no account paired, and the words in the box
        // are the one thing here that cannot be got back from anywhere else. The
        // box keeps them and the line says why nothing happened.
        if matches!(self.bridge, joney_protocol::BridgeConnState::LoggedOut) {
            self.status = String::from(
                "this account is logged out, so nothing can be sent; link a device again first",
            );
            return Outcome::None;
        }
        // The message is the end of the typing notice: nothing is being typed
        // once it has been sent.
        self.stop_typing();
        let Some(open) = &self.open else {
            return Outcome::None;
        };
        // An edit is not a new message: it goes to the message it came from, and
        // the box empties either way.
        if let Some((edit_chat, message_id)) = self.editing.take()
            && edit_chat == open.jid
        {
            let chat_jid = open.jid.clone();
            // The edit took the box from a draft, so the draft comes back now
            // that the edit has gone: what was being typed is still unsent.
            self.composer = draft_for(&self.chats, &chat_jid);
            self.composer_caret = self.composer.chars().count();
            self.status = String::from("saving the edit…");
            self.unsent_edit = Some((chat_jid.clone(), message_id.clone(), text.clone()));
            return Outcome::Send(Command::Edit {
                chat_jid,
                message_id,
                text,
            });
        }
        // A new message means the edit was left behind.
        self.unsent_edit = None;
        self.next_client_id += 1;
        let client_id = format!("local-{}", self.next_client_id);
        let chat_jid = open.jid.clone();
        self.pending.insert(client_id.clone(), text.clone());
        self.composer.clear();
        self.composer_caret = 0;
        // Sending is the end of the draft: what is left is nothing.
        self.outbox.push(Command::DraftSet {
            chat_jid: chat_jid.clone(),
            text: String::new(),
        });
        Outcome::Send(Command::SendText {
            chat_jid,
            text,
            // Taken rather than read: the reply is spent by the send, and a
            // second message is not a second answer to the same one.
            reply_to: self.reply_to.take(),
            mentions: Vec::new(),
            client_id,
        })
    }

    /// Esc: back one level, never quit.
    pub fn on_escape(&mut self) -> Outcome {
        // A file waiting for its caption is let go here first: escape is how an
        // attach is cancelled, and nothing has gone out yet.
        if let Some((path, _)) = self.pending_file.take() {
            let name = std::path::Path::new(&path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(path);
            self.status = format!("{name} is not being sent");
            return Outcome::None;
        }
        // An account change that was asked for is let go here, before anything
        // else: escape is how a second press is refused.
        if self.profile_ask.take().is_some() {
            self.status = String::from("nothing sent");
            return Outcome::None;
        }
        // The account's name in the box is let go the same way.
        if self.name_edit {
            self.name_edit = false;
            self.restore_draft();
            self.status = String::from("name left alone");
            return Outcome::None;
        }
        // A label name in the box is let go the same way the about text is.
        if self.label_name.is_some() {
            self.label_name = None;
            self.restore_draft();
            self.status = String::from("label name left alone");
            return Outcome::None;
        }
        // An about text in the box is let go before anything else: it is the
        // most recent thing asked for, and Escape is how it is left alone.
        if self.about_edit {
            self.about_edit = false;
            self.restore_draft();
            self.status = String::from("about left alone");
            return Outcome::None;
        }
        // An edit in the box is the most recent thing asked for, so Escape lets
        // it go first and the box goes back to being empty.
        if self.editing.is_some() {
            self.editing = None;
            self.restore_draft();
            self.status = String::from("edit cancelled");
            return Outcome::None;
        }
        // A reply waiting to be sent is the next thing Escape lets go of: the
        // box keeps what was typed.
        if self.reply_to.is_some() {
            self.reply_to = None;
            return Outcome::None;
        }
        match self.focus {
            Focus::Composer => {
                self.focus = Focus::Thread;
                Outcome::None
            }
            Focus::Thread => {
                self.save_draft();
                self.focus = Focus::List;
                self.open = None;
                // The next chat starts empty unless it has a draft of its own.
                self.composer.clear();
                Outcome::None
            }
            Focus::List => Outcome::None,
        }
    }

    /// Down in a thread scrolls one line towards the newest one.
    pub fn on_down(&mut self) -> Outcome {
        match self.focus {
            Focus::List => {
                // The rows on screen, not every chat there is: a label filter
                // can hide most of them, and a cursor that walked past the last
                // visible row would be on nothing.
                let rows = self.visible_chats().len();
                if self.selected + 1 < rows {
                    self.selected += 1;
                }
            }
            Focus::Thread => self.scroll_by(-1),
            Focus::Composer => {}
        }
        Outcome::None
    }

    /// PageDown: a screen at a time, in whichever list or thread has the keys.
    ///
    /// A long list and a long thread both need one, and neither had one: the
    /// only way down was a row or a line at a time.
    pub fn on_page_down(&mut self) -> Outcome {
        match self.focus {
            Focus::List => {
                let rows = self.visible_chats().len();
                if rows > 0 {
                    self.selected = (self.selected + PAGE_ROWS).min(rows - 1);
                }
            }
            Focus::Thread => self.scroll_by(-(PAGE_ROWS as isize)),
            Focus::Composer => {}
        }
        Outcome::None
    }

    /// PageUp in the list: a screen back. In a thread the same key asks for
    /// older history, which is a different thing and stays on its own key.
    pub fn on_page_up(&mut self) -> Outcome {
        if self.focus == Focus::List {
            self.selected = self.selected.saturating_sub(PAGE_ROWS);
        }
        Outcome::None
    }

    /// Up in a thread scrolls one line into the past, and the draw clamps it to
    /// how much history is actually loaded.
    pub fn on_up(&mut self) -> Outcome {
        match self.focus {
            Focus::List => self.selected = self.selected.saturating_sub(1),
            Focus::Thread => self.scroll_by(1),
            Focus::Composer => {}
        }
        Outcome::None
    }

    /// Move the open thread by whole lines. Scrolling by hand drops the anchor:
    /// from that moment the person's own position is what the view follows.
    fn scroll_by(&mut self, delta: isize) {
        let mut view = self.view.borrow_mut();
        view.from_bottom = if delta >= 0 {
            view.from_bottom.saturating_add(delta as usize)
        } else {
            view.from_bottom.saturating_sub((-delta) as usize)
        };
        view.anchor = None;
        // Scrolling by hand is the person choosing where to look: the window is
        // not dragged back to a cursor that has not moved.
        self.cursor_moved = false;
    }

    /// G in the thread: go back to the newest message.
    ///
    /// Scrolling up leaves the view anchored where the person put it, and
    /// nothing else brings it back down: a long scroll would otherwise need a
    /// page-down for every page scrolled. The cursor goes to the newest message
    /// too, so the next action is about what is at the bottom.
    pub fn jump_to_newest(&mut self) -> Outcome {
        let Some(open) = &self.open else {
            return Outcome::None;
        };
        let newest = open.messages.last().map(|message| message.id.clone());
        {
            let mut view = self.view.borrow_mut();
            view.from_bottom = 0;
            view.anchor = None;
        }
        if newest.is_some() {
            self.cursor = newest;
            self.cursor_moved = true;
        }
        Outcome::None
    }

    /// `r` on the open chat: mark it read and ask for anything newer.
    pub fn on_mark_read(&mut self) -> Outcome {
        // Which chat ctrl-r means is the one the person is looking at: the open
        // chat in the thread, the chat under the cursor in the list. From the
        // list it used to mark the open chat, which is a different chat from the
        // row the cursor is on.
        let (jid, up_to) = match self.focus {
            Focus::List => match self.selected_chat() {
                Some(chat) => (chat.jid.clone(), None),
                None => {
                    self.status = String::from("pick a chat first");
                    return Outcome::None;
                }
            },
            _ => match &self.open {
                Some(open) => (
                    open.jid.clone(),
                    open.messages.last().map(|m| m.id.clone()),
                ),
                None => return Outcome::None,
            },
        };
        self.clear_unread(&jid);
        if self.focus == Focus::List {
            self.status = String::from("marked read");
        }
        Outcome::Send(Command::MarkRead {
            chat_jid: jid,
            up_to_message_id: up_to,
        })
    }

    /// PageUp at the top of a thread: one more page, oldest-first cursor. In a
    /// channel the store holds only what has been backfilled, so the page comes
    /// from the server instead, keyed by the oldest post's server id.
    pub fn on_load_older(&mut self) -> Outcome {
        let channel = self
            .open
            .as_ref()
            .filter(|open| open.jid.ends_with("@newsletter"))
            .map(|open| {
                (
                    open.jid.clone(),
                    open.messages
                        .first()
                        .and_then(|message| message.id.parse::<i64>().ok()),
                )
            });
        if let Some((jid, oldest)) = channel {
            return match oldest {
                Some(before) => {
                    self.status = String::from("loading older posts…");
                    Outcome::Send(Command::ChannelMessages {
                        id: jid,
                        before: Some(before.to_string()),
                        count: Some(30),
                    })
                }
                None => {
                    // Nothing loaded yet, so there is no post id to ask past.
                    self.status = String::from("no older posts to ask for");
                    Outcome::None
                }
            };
        }
        match &self.open {
            Some(open) if !open.messages.is_empty() => {
                // A page that has already said there is nothing older would be
                // asked for again on every press, and the daemon would answer
                // with an empty page each time. The words say what is true of
                // this device: the store may simply not have more history, which
                // is not the same as the conversation having started here.
                if !open.has_more {
                    self.status = String::from("nothing older on this device");
                    return Outcome::None;
                }
                Outcome::Send(Command::LoadMessages {
                    chat_jid: open.jid.clone(),
                    before: Some(open.messages.first().expect("non-empty").id.clone()),
                    limit: 50,
                })
            }
            _ => Outcome::None,
        }
    }
}

pub fn preview_kind(kind: MessageKind) -> joney_protocol::PreviewKind {
    use joney_protocol::PreviewKind as P;
    match kind {
        MessageKind::Text => P::Text,
        MessageKind::Image => P::Image,
        MessageKind::Video => P::Video,
        MessageKind::Gif => P::Gif,
        MessageKind::Audio => P::Audio,
        MessageKind::Voice => P::Voice,
        MessageKind::Document => P::Document,
        MessageKind::Sticker => P::Sticker,
        MessageKind::Location | MessageKind::LiveLocation => P::Location,
        MessageKind::Contact | MessageKind::Contacts => P::Contact,
        MessageKind::Poll => P::Poll,
        MessageKind::System => P::System,
        MessageKind::Call => P::Call,
        MessageKind::Revoked => P::System,
    }
}

/// A chat row's time, in the spec's 12-hour rules.
pub fn chat_time(ts: Timestamp, now: Timestamp) -> String {
    if ts == 0 {
        return String::new();
    }
    let Some(t) = chrono::DateTime::from_timestamp_millis(ts) else {
        return String::new();
    };
    let Some(n) = chrono::DateTime::from_timestamp_millis(now) else {
        return String::new();
    };
    let local = t.with_timezone(&chrono::Local);
    let here = n.with_timezone(&chrono::Local);
    let today = here.date_naive();
    let day = local.date_naive();
    let days = (today - day).num_days();
    let clock = local.format("%-I:%M %p").to_string().to_lowercase();
    if days <= 0 {
        // A stamp ahead of the clock here is a wrong clock on the other side, not
        // a day to name. The time is the one thing still true about it.
        clock
    } else if days == 1 {
        "Yesterday".into()
    } else if days < 7 {
        local.format("%a").to_string()
    } else if local.format("%Y").to_string() == here.format("%Y").to_string() {
        // The year is the year of the frame's clock, not of the machine's: the
        // two are the same in the app, and only one of them can be tested.
        local.format("%d/%m").to_string()
    } else {
        local.format("%d/%m/%y").to_string()
    }
}

/// A message's time inside a thread: always the clock, 12-hour.
pub fn message_time(ts: Timestamp) -> String {
    chrono::DateTime::from_timestamp_millis(ts)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%-I:%M %p")
                .to_string()
                .to_lowercase()
        })
        .unwrap_or_default()
}

/// The tick for an own message.
pub fn ack_glyph(ack: Ack) -> &'static str {
    match ack {
        Ack::Pending => "◌",
        Ack::Sent => "✓",
        Ack::Delivered => "✓✓",
        Ack::Read => "✓✓",
        // A voice note that has been played is past read, so it says so: the
        // two were the same glyph, which made a played note look unread.
        Ack::Played => "✓✓♪",
        // Not a tick: nothing left this device. The row says so in words as well,
        // because a cross alone does not tell a person whether the message went
        // and the tick is wrong, or never went at all.
        Ack::Failed => "✕ not sent",
    }
}

#[test]
fn a_played_voice_note_does_not_look_the_same_as_one_that_was_only_read() {
    assert_eq!(ack_glyph(Ack::Delivered), "✓✓");
    assert_eq!(ack_glyph(Ack::Read), "✓✓");
    assert_eq!(
        ack_glyph(Ack::Played),
        "✓✓♪",
        "a played voice note says so instead of repeating the read tick"
    );
    assert_ne!(ack_glyph(Ack::Played), ack_glyph(Ack::Read));
    assert_eq!(
        ack_glyph(Ack::Failed),
        "✕ not sent",
        "a send that failed is not a tick at all, and says so in words"
    );
}

/// The glyph before a chat's name in the rail-facing list.
pub fn chat_glyph(kind: ChatKind) -> &'static str {
    match kind {
        ChatKind::Dm => "●",
        ChatKind::Group => "▸",
        ChatKind::Channel => "#",
        ChatKind::Status => "◐",
        ChatKind::Broadcast => "•",
    }
}

#[cfg(test)]
mod tests {
    /// The three pushes that change a message somebody already has on screen: a
    /// reaction, an edit and a revoke. Each carries the chat it belongs to, and
    /// a message id is only an id inside its own conversation.
    #[test]
    fn typing_starts_once_and_stops_when_the_message_goes() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "a@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        });
        app.focus = Focus::Composer;

        app.on_char('h');
        app.on_char('i');
        let queued = app.drain_pending();
        let starts: Vec<_> = queued
            .iter()
            .filter(|command| {
                matches!(
                    command,
                    Command::Typing {
                        state: joney_protocol::TypingState::Start,
                        ..
                    }
                )
            })
            .collect();
        assert_eq!(starts.len(), 1, "one notice per run of typing: {queued:?}");

        app.on_char('!');
        app.on_enter();
        let queued = app.drain_pending();
        assert!(
            queued.iter().any(|command| matches!(
                command,
                Command::Typing {
                    state: joney_protocol::TypingState::Stop,
                    ..
                }
            )),
            "sending ends it: {queued:?}"
        );
        assert!(!app.typing_sent);
    }

    #[test]
    fn emptying_the_box_and_letting_it_lie_both_stop_the_notice() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "a@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        });
        app.focus = Focus::Composer;
        app.on_char('h');
        app.on_backspace();
        let queued = app.drain_pending();
        assert!(
            queued.iter().any(|command| matches!(
                command,
                Command::Typing {
                    state: joney_protocol::TypingState::Stop,
                    ..
                }
            )),
            "an empty box is not typing: {queued:?}"
        );

        // A run nobody renewed for ten seconds is taken back too.
        app.on_char('h');
        app.drain_pending();
        let now = std::time::Instant::now() + std::time::Duration::from_secs(11);
        app.check_typing(now);
        let queued = app.drain_pending();
        assert!(
            queued.iter().any(|command| matches!(
                command,
                Command::Typing {
                    state: joney_protocol::TypingState::Stop,
                    ..
                }
            )),
            "eleven seconds of silence ends it: {queued:?}"
        );
    }

    #[test]
    fn opening_a_chat_asks_to_watch_that_person_for_typing() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: "9199@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        }];
        let outcome = app.open_chat("9199@s.whatsapp.net".into(), "Meera".into());
        assert!(matches!(outcome, Outcome::Send(Command::LoadMessages { .. })));

        let sent = app.drain_pending();
        assert!(
            sent.iter().any(|command| matches!(
                command,
                Command::PresenceSubscribe { jid } if jid == "9199@s.whatsapp.net"
            )),
            "the chat that was opened is watched: {sent:?}"
        );

        // A group has no single person to watch, so nothing is asked for.
        let mut group = App::default();
        group.chats = vec![joney_protocol::Chat {
            jid: "1203-456@g.us".into(),
            name: "the flat".into(),
            ..Default::default()
        }];
        group.open_chat("1203-456@g.us".into(), "the flat".into());
        let sent = group.drain_pending();
        assert!(
            !sent
                .iter()
                .any(|command| matches!(command, Command::PresenceSubscribe { .. })),
            "a group is not a person: {sent:?}"
        );
    }

    #[test]
    fn older_history_keeps_the_reader_where_they_were() {
        let mut app = App::default();
        let mut newer = joney_protocol::Message::new("m11", "c@s.whatsapp.net", 11);
        newer.text = Some("the newer one".into());
        let mut older = joney_protocol::Message::new("m10", "c@s.whatsapp.net", 10);
        older.text = Some("the older one".into());
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![older, newer],
            ..Default::default()
        });

        let mut m9 = joney_protocol::Message::new("m9", "c@s.whatsapp.net", 9);
        m9.text = Some("older still".into());
        app.on_reply(Reply::ok(
            "12",
            joney_protocol::MessagePage {
                messages: vec![m9],
                has_more: true,
                from_store: true,
            },
        ));

        let view = app.view.borrow();
        assert_eq!(
            view.anchor.as_ref().map(|(id, _)| id.as_str()),
            Some("m10"),
            "the view is pinned to the message that was at the top"
        );
    }

    #[test]
    fn asking_for_older_messages_puts_them_above_the_thread() {
        let mut app = App::default();
        let mut newer = joney_protocol::Message::new("m11", "c@s.whatsapp.net", 11);
        newer.text = Some("the newer one".into());
        let mut older = joney_protocol::Message::new("m10", "c@s.whatsapp.net", 10);
        older.text = Some("the older one".into());
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![older, newer],
            ..Default::default()
        });

        // The page the daemon answers with: newest first, all older than what is
        // already in the thread.
        let mut m9 = joney_protocol::Message::new("m9", "c@s.whatsapp.net", 9);
        m9.text = Some("older still".into());
        let mut m8 = joney_protocol::Message::new("m8", "c@s.whatsapp.net", 8);
        m8.text = Some("oldest".into());
        app.on_reply(Reply::ok(
            "12",
            joney_protocol::MessagePage {
                messages: vec![m9, m8],
                has_more: true,
                from_store: true,
            },
        ));

        let open = app.open.as_ref().expect("a chat is open");
        let ids: Vec<&str> = open.messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["m8", "m9", "m10", "m11"],
            "older history goes above what was already read"
        );
        assert!(open.has_more, "and there may be more above that");
    }

    #[test]
    fn archiving_a_chat_takes_it_out_of_the_inbox() {
        let mut app = App::default();
        app.chats = vec![chat("a@s.whatsapp.net", 20), chat("b@s.whatsapp.net", 10)];
        app.selected = 0;

        app.on_event(Event::ChatFlagChanged {
            jid: "a@s.whatsapp.net".into(),
            archived: Some(true),
            pinned: None,
            muted_until: None,
            unread: None,
            unread_count: None,
        });

        assert_eq!(
            app.chats.iter().map(|c| c.jid.as_str()).collect::<Vec<_>>(),
            vec!["b@s.whatsapp.net"],
            "the inbox no longer lists a chat that was archived"
        );

        // The archive view is the other way round: it holds that chat, and an
        // inbox chat arriving while it is up does not join it.
        app.show_archived = true;
        let mut archived = chat("a@s.whatsapp.net", 20);
        archived.archived = true;
        // The archive is a different question to the daemon, so its answer is
        // what fills the list.
        app.on_reply(Reply::ok(
            "5",
            joney_protocol::ChatList {
                chats: vec![archived],
            },
        ));
        assert_eq!(
            app.chats.iter().map(|c| c.jid.as_str()).collect::<Vec<_>>(),
            vec!["a@s.whatsapp.net"],
            "the archive shows the archived chat"
        );
        app.on_event(Event::ChatUpsert {
            chat: chat("c@s.whatsapp.net", 30),
        });
        assert_eq!(
            app.chats.iter().map(|c| c.jid.as_str()).collect::<Vec<_>>(),
            vec!["a@s.whatsapp.net"],
            "and not one from the inbox"
        );
    }

    #[test]
    fn a_page_key_moves_a_screen_and_the_cursor_stays_on_a_row() {
        let mut app = App::default();
        app.chats = (0..25)
            .map(|i| chat(&format!("{i}@s.whatsapp.net"), i))
            .collect();
        app.focus = Focus::List;

        app.on_page_down();
        assert_eq!(app.selected, 10, "a page down is a screen of rows");
        app.on_page_down();
        assert_eq!(app.selected, 20);
        app.on_page_down();
        assert_eq!(app.selected, 24, "and stops on the last chat");
        app.on_page_up();
        assert_eq!(app.selected, 14);

        // A filter hides most of the list: the cursor walks the rows that are
        // there, not the chats behind them.
        app.label_filter = Some("nothing".into());
        app.selected = 0;
        app.on_down();
        assert_eq!(
            app.selected, 0,
            "with nothing on screen the cursor has nowhere to go"
        );
        app.label_filter = None;
        app.selected = 23;
        app.on_down();
        assert_eq!(app.selected, 24);
    }

    #[test]
    fn the_caret_puts_a_letter_where_it_is_and_takes_one_from_before_it() {
        let mut app = App::default();
        app.focus = Focus::Composer;
        for c in "hello world".chars() {
            app.on_char(c);
        }
        assert_eq!(app.composer_caret, 11, "typing leaves the caret at the end");

        app.move_caret(-5);
        app.on_char('X');
        assert_eq!(
            app.composer, "hello Xworld",
            "a letter goes where the caret is, not at the end"
        );
        assert_eq!(app.composer_caret, 7, "and the caret follows it");

        app.caret_to(false);
        app.on_char('>');
        assert_eq!(app.composer, ">hello Xworld", "home is the start of the text");

        app.on_backspace();
        assert_eq!(
            app.composer, "hello Xworld",
            "backspace takes the character before the caret, not the last one"
        );
        assert_eq!(app.composer_caret, 0);

        // The caret cannot leave the text.
        app.move_caret(-3);
        assert_eq!(app.composer_caret, 0);
        app.caret_to(true);
        assert_eq!(app.composer_caret, 12, "end is the length of the text");
        app.move_caret(9);
        assert_eq!(app.composer_caret, 12);
    }

    #[test]
    fn a_deleted_message_stops_the_box_editing_it() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 10)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        message.text = Some("teh words".into());
        app.open.as_mut().expect("open").messages.push(message);
        app.cursor = Some("m1".into());
        app.editing = Some(("c@s.whatsapp.net".into(), "m1".into()));
        app.composer = String::from("the words");
        app.focus = Focus::Composer;

        // Somebody deletes the message from another device while it is being
        // fixed here.
        app.on_event(Event::MessageDeleted {
            id: "m1".into(),
            chat_jid: "c@s.whatsapp.net".into(),
        });

        assert!(app.editing.is_none(), "the box stops editing a message that is gone");
        assert_eq!(
            app.composer, "the words",
            "and the words stay, as words for a new message"
        );
        assert!(
            app.status.contains("deleted"),
            "the line says why: {}",
            app.status
        );
        match app.on_enter() {
            Outcome::Send(Command::SendText { text, .. }) => assert_eq!(text, "the words"),
            _ => panic!("the words go out as a new message, not an edit"),
        }
    }

    #[test]
    fn a_logged_out_device_leaves_nothing_of_the_account_on_screen() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 10)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        message.text = Some("what the phone has just taken away".into());
        app.open.as_mut().expect("open").messages.push(message);
        app.cursor = Some("m1".into());
        app.composer = String::from("half a reply");
        app.reply_to = Some("m1".into());
        app.search = Some(crate::search::Search::new(None));

        // The phone unlinks this device.
        app.on_event(Event::BridgeState {
            state: joney_protocol::BridgeConnState::LoggedOut,
            detail: Some("this account was logged out on the phone".into()),
        });

        assert!(app.chats.is_empty(), "the list goes with the account");
        assert!(app.open.is_none(), "and so does the thread it was reading");
        assert!(app.composer.is_empty(), "the box held words for that account");
        assert!(app.reply_to.is_none(), "a reply was about a message in it");
        assert!(app.search.is_none(), "a search box is words about messages");
        assert_eq!(
            app.banner.as_deref(),
            Some("this account was logged out on the phone"),
            "the banner stays, because it is how the person knows what happened"
        );
        assert!(
            matches!(app.bridge, joney_protocol::BridgeConnState::LoggedOut),
            "and the state says why nothing else is here"
        );
    }

    #[test]
    fn an_about_text_or_name_over_the_limit_is_refused_before_the_second_press() {
        let mut app = App::default();
        app.focus = Focus::Composer;
        app.about_edit = true;
        app.composer = "a".repeat(MAX_ABOUT_CHARS + 1);
        assert!(
            matches!(app.on_enter(), Outcome::None),
            "an about line over the limit goes nowhere"
        );
        assert!(
            app.profile_ask.is_none(),
            "and nothing is waiting for a second press"
        );
        assert_eq!(
            app.composer.chars().count(),
            MAX_ABOUT_CHARS + 1,
            "the words stay in the box"
        );
        assert!(
            app.status.contains("139"),
            "the line names the limit: {}",
            app.status
        );

        // The limit itself is a value it will ask about.
        app.composer = "a".repeat(MAX_ABOUT_CHARS);
        assert!(matches!(app.on_enter(), Outcome::None));
        assert!(app.profile_ask.is_some(), "the first press asks");
        app.profile_ask = None;

        // The name is a shorter field than the about line.
        app.about_edit = false;
        app.name_edit = true;
        app.composer = "n".repeat(MAX_PROFILE_NAME_CHARS + 1);
        assert!(
            matches!(app.on_enter(), Outcome::None),
            "a name over the limit goes nowhere"
        );
        assert!(
            app.profile_ask.is_none(),
            "and it is not asked about either"
        );
        assert!(
            app.status.contains("25"),
            "the line names the limit: {}",
            app.status
        );
    }

    #[test]
    fn a_number_stops_at_fifteen_digits_and_says_so() {
        let mut app = App::default();
        app.begin_new_chat();
        for c in "999999999999999".chars() {
            app.new_chat_char(c);
        }
        assert_eq!(
            app.new_chat.as_deref(),
            Some("999999999999999"),
            "fifteen digits are all a number has"
        );

        app.new_chat_char('9');
        assert_eq!(
            app.new_chat.as_deref(),
            Some("999999999999999"),
            "the sixteenth digit is not taken"
        );
        assert!(
            app.status.contains("15"),
            "and the line says why: {}",
            app.status
        );
    }

    #[test]
    fn a_file_over_the_size_limit_is_refused_before_it_is_attached() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });
        let dir = std::env::temp_dir().join("joney-size-test");
        std::fs::create_dir_all(&dir).expect("a temp directory");

        // A small file attaches, so the check is not refusing everything.
        let small = dir.join("small.txt");
        std::fs::write(&small, b"hello").expect("a file to attach");
        app.attach_file(small.clone());
        assert!(
            app.pending_file.is_some(),
            "a small file attaches: {}",
            app.status
        );
        app.pending_file = None;

        // A file over 2 GB is refused with its own size in the line, and nothing
        // is attached. The file is made by its length, so no two gigabytes are
        // written to the disk for the test.
        let big = dir.join("big.bin");
        let file = std::fs::File::create(&big).expect("a file to grow");
        file.set_len(MAX_FILE_BYTES + 1)
            .expect("a file over the limit");
        drop(file);
        app.attach_file(big.clone());
        assert!(
            app.pending_file.is_none(),
            "a file over the limit is not attached"
        );
        assert!(
            app.status.contains("2 GB"),
            "and the line names the limit: {}",
            app.status
        );

        let _ = std::fs::remove_file(&small);
        let _ = std::fs::remove_file(&big);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn a_recording_goes_as_a_voice_note_and_other_files_do_not() {
        use std::path::Path;
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });

        // Nothing attached: the line says how to get one.
        assert!(matches!(app.send_voice_note(), Outcome::None));
        assert!(app.status.contains("ctrl-o"), "{}", app.status);

        // A photo is not a recording, and does not go out as one.
        app.attach_file(Path::new("a.png").into());
        assert!(matches!(app.send_voice_note(), Outcome::None));
        assert!(
            app.pending_file.is_some(),
            "the attach stays, so it can still be sent as a file"
        );
        assert!(app.status.contains("not audio"), "{}", app.status);

        // Words in the box are not thrown away by a voice note: it carries no
        // caption, so the send waits until the box is empty.
        app.pending_file = None;
        app.attach_file(Path::new("a.opus").into());
        assert!(
            app.status.contains("ctrl-v"),
            "the line says a recording can go as a voice note: {}",
            app.status
        );
        app.composer = String::from("a caption that has nowhere to go");
        assert!(matches!(app.send_voice_note(), Outcome::None));
        assert!(
            !app.composer.is_empty(),
            "the words stay in the box rather than being dropped"
        );
        assert!(
            app.pending_file.is_some(),
            "and the attach is still there"
        );
        assert!(app.status.contains("no caption"), "{}", app.status);
        app.composer.clear();
        match app.send_voice_note() {
            Outcome::Send(Command::SendMedia {
                path,
                voice_note,
                caption,
                kind,
                ..
            }) => {
                assert_eq!(path, "a.opus");
                assert!(voice_note, "it goes as a voice note");
                assert_eq!(caption, None, "a voice note carries no caption");
                assert_eq!(kind, joney_protocol::MediaKind::Audio);
            }
            _ => panic!("a recording goes out"),
        }
        assert!(app.pending_file.is_none(), "and the attach is spent");
    }

    #[test]
    fn a_failed_message_can_go_again_and_only_a_failed_one_can() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });
        let mut failed = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        failed.from_me = true;
        failed.ack = joney_protocol::Ack::Failed;
        failed.text = Some(String::from("the words that did not go"));
        app.open.as_mut().expect("open").messages.push(failed);

        match app.retry_failed("m1") {
            Outcome::Send(Command::SendText { text, chat_jid, .. }) => {
                assert_eq!(text, "the words that did not go", "the same words go again");
                assert_eq!(chat_jid, "c@s.whatsapp.net");
            }
            _ => panic!("a failed message's words go out again"),
        }
        let queued = app.drain_pending();
        assert!(
            queued.iter().any(|command| matches!(
                command,
                Command::DeleteLocal { message_id, .. } if message_id == "m1"
            )),
            "and the row that never went is taken off this device"
        );

        // The words a failed send put back in the box are cleared when they are
        // the words going again, so the same message is not left waiting twice.
        let mut again = joney_protocol::Message::new("m4", "c@s.whatsapp.net", 40);
        again.from_me = true;
        again.ack = joney_protocol::Ack::Failed;
        again.text = Some(String::from("the words that did not go"));
        app.open.as_mut().expect("open").messages.push(again);
        app.composer = String::from("the words that did not go");
        assert!(matches!(
            app.retry_failed("m4"),
            Outcome::Send(Command::SendText { .. })
        ));
        assert!(
            app.composer.is_empty(),
            "the copy the failure put in the box goes with the retry"
        );

        // Words that are somebody's new message stay where they are.
        let mut third = joney_protocol::Message::new("m5", "c@s.whatsapp.net", 50);
        third.from_me = true;
        third.ack = joney_protocol::Ack::Failed;
        third.text = Some(String::from("the words that did not go"));
        app.open.as_mut().expect("open").messages.push(third);
        app.composer = String::from("something else entirely");
        assert!(matches!(
            app.retry_failed("m5"),
            Outcome::Send(Command::SendText { .. })
        ));
        assert_eq!(
            app.composer, "something else entirely",
            "a new message in the box is not thrown away by a retry"
        );

        // A message that went is not sent again by this key.
        let mut sent = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 20);
        sent.from_me = true;
        sent.ack = joney_protocol::Ack::Sent;
        sent.text = Some(String::from("this one went"));
        app.open.as_mut().expect("open").messages.push(sent);
        assert!(matches!(app.retry_failed("m2"), Outcome::None));
        assert!(app.status.contains("failed"), "{}", app.status);

        // And a failed one with no words has nothing to send.
        let mut empty = joney_protocol::Message::new("m3", "c@s.whatsapp.net", 30);
        empty.from_me = true;
        empty.ack = joney_protocol::Ack::Failed;
        app.open.as_mut().expect("open").messages.push(empty);
        assert!(matches!(app.retry_failed("m3"), Outcome::None));
        assert!(app.status.contains("no words"), "{}", app.status);
    }

    #[test]
    fn a_message_that_arrives_out_of_order_does_not_rewrite_the_row() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 100)];

        let mut newest = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 100);
        newest.sender_name = String::from("Meera");
        newest.text = Some(String::from("the newest thing"));
        app.on_message(newest);
        assert_eq!(
            app.chats[0].preview.as_deref(),
            Some("the newest thing"),
            "the row holds what was said last"
        );

        // A message from before it arrives late, as a retry can.
        let mut late = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 50);
        late.sender_name = String::from("Meera");
        late.text = Some(String::from("something older"));
        app.on_message(late);
        assert_eq!(
            app.chats[0].preview.as_deref(),
            Some("the newest thing"),
            "the older words do not become the row's line"
        );
        assert_eq!(
            app.chats[0].last_message_at, 100,
            "and the row's time does not go backwards"
        );
    }

    #[test]
    fn a_call_that_is_offered_says_who_and_that_it_cannot_be_answered() {
        let mut app = App::default();
        app.chats = vec![chat("9199@s.whatsapp.net", 10)];
        app.chats[0].name = String::from("Meera");

        app.on_event(joney_protocol::Event::CallOffer {
            call_id: String::from("c1"),
            from_jid: String::from("9199@s.whatsapp.net"),
            group_jid: None,
        });
        let call = app.call.as_ref().expect("the call is on screen");
        let line = call.line();
        assert!(line.contains("Meera"), "named, not by number: {line}");
        assert!(
            line.contains("cannot answer"),
            "and it says it cannot be taken: {line}"
        );

        // A caller this device has no name for is named by their number.
        app.on_event(joney_protocol::Event::CallOffer {
            call_id: String::from("c2"),
            from_jid: String::from("9188@s.whatsapp.net"),
            group_jid: None,
        });
        let line = app.call.as_ref().expect("the call is on screen").line();
        assert!(line.contains("9188"), "{line}");

        // The caller gives up: the line goes, and the status says how it ended.
        app.on_event(joney_protocol::Event::CallState {
            call_id: String::from("c2"),
            state: String::from("terminate"),
        });
        assert!(app.call.is_none(), "the offer is over");
        assert!(app.status.contains("ended"), "{}", app.status);

        // An end for another call leaves this one on screen.
        app.on_event(joney_protocol::Event::CallOffer {
            call_id: String::from("c3"),
            from_jid: String::from("9199@s.whatsapp.net"),
            group_jid: None,
        });
        app.on_event(joney_protocol::Event::CallState {
            call_id: String::from("other"),
            state: String::from("terminate"),
        });
        assert!(app.call.is_some(), "another call's end is not this call's");
    }

    #[test]
    fn a_call_nobody_ended_does_not_stay_on_screen_for_ever() {
        let mut app = App::default();
        app.on_event(joney_protocol::Event::CallOffer {
            call_id: String::from("c1"),
            from_jid: String::from("9199@s.whatsapp.net"),
            group_jid: None,
        });
        assert!(app.call.is_some());

        // A frame drawn a minute later: the offer has run out. A phone rings for
        // about that long, and a line that stayed would say a call was still
        // coming in an hour after it stopped.
        app.check_call(std::time::Instant::now() + std::time::Duration::from_secs(61));
        assert!(app.call.is_none(), "the offer runs out");
    }

    #[test]
    fn progress_does_not_push_a_failure_off_the_line() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        message.kind = joney_protocol::MessageKind::Video;
        message.media = Some(joney_protocol::Media::default());
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });

        // A send failed and the line says so. Progress on a file is not a reason
        // to take that away.
        app.status = String::from("not sent · the network is down");
        app.on_event(joney_protocol::Event::MediaProgress {
            message_id: String::from("m1"),
            chat_jid: String::from("c@s.whatsapp.net"),
            percent: Some(42),
        });
        assert!(app.status.contains("not sent"), "{}", app.status);
        app.on_event(joney_protocol::Event::Backlog {
            chat_jid: String::from("c@s.whatsapp.net"),
            count: 50,
        });
        assert!(app.status.contains("not sent"), "{}", app.status);

        // On a free line both still say what they have to say, and each replaces
        // its own note rather than stacking.
        app.status.clear();
        app.on_event(joney_protocol::Event::MediaProgress {
            message_id: String::from("m1"),
            chat_jid: String::from("c@s.whatsapp.net"),
            percent: Some(42),
        });
        assert_eq!(app.status, "downloading 42%");
        app.on_event(joney_protocol::Event::MediaProgress {
            message_id: String::from("m1"),
            chat_jid: String::from("c@s.whatsapp.net"),
            percent: Some(60),
        });
        assert_eq!(app.status, "downloading 60%");
        app.status.clear();
        app.on_event(joney_protocol::Event::Backlog {
            chat_jid: String::from("c@s.whatsapp.net"),
            count: 50,
        });
        assert_eq!(app.status, "loaded 50 messages");

        // A daemon that does not know how far along it is says so in words: a
        // number nobody measured is a claim, not progress.
        app.status.clear();
        app.on_event(joney_protocol::Event::MediaProgress {
            message_id: String::from("m1"),
            chat_jid: String::from("c@s.whatsapp.net"),
            percent: None,
        });
        assert_eq!(app.status, "downloading");
    }

    #[test]
    fn a_send_that_worked_clears_its_own_line_and_no_other() {
        let mut app = App::default();
        app.pending.insert(String::from("c1"), String::from("hi"));
        app.on_event(joney_protocol::Event::SendQueued {
            client_id: String::from("c1"),
            chat_jid: String::from("a@s.whatsapp.net"),
        });
        assert_eq!(app.status, SENDING_LINE);
        app.on_event(joney_protocol::Event::SendResult {
            client_id: String::from("c1"),
            ok: true,
            message_id: None,
            error: None,
        });
        assert!(app.status.is_empty(), "{}", app.status);

        // A line that is not the send's own is left alone.
        app.status = String::from("a conversation could not be stored");
        app.pending.insert(String::from("c2"), String::from("hi"));
        app.on_event(joney_protocol::Event::SendResult {
            client_id: String::from("c2"),
            ok: true,
            message_id: Some(String::from("m1")),
            error: None,
        });
        assert!(app.status.contains("could not be stored"), "{}", app.status);
    }

    /// The handshake is asked for first, and a daemon on another protocol is
    /// said once in the banner rather than discovered screen by screen. A
    /// status reply does not take it down, because it is not a connection state.
    #[test]
    fn a_daemon_on_another_protocol_is_said_in_the_banner() {
        assert!(
            matches!(
                App::startup_commands().first(),
                Some(Command::Hello { protocol }) if *protocol == joney_protocol::PROTOCOL_VERSION
            ),
            "the handshake goes first"
        );

        let mut app = App::default();
        app.on_reply(Reply::ok(
            "1",
            serde_json::json!({ "protocol": 99, "daemon": "0.0.0", "compatible": false }),
        ));
        let banner = app.banner.clone().expect("a banner about the protocol");
        assert!(banner.contains("99"), "{banner}");
        assert!(
            banner.contains(&joney_protocol::PROTOCOL_VERSION.to_string()),
            "the banner names both sides: {banner}"
        );

        app.on_reply(Reply::ok(
            "2",
            joney_protocol::DaemonStatus {
                version: String::from("0.0.0"),
                bridge_url: String::new(),
                bridge_reachable: true,
                bridge_version: String::new(),
                socket: String::new(),
                accounts: Vec::new(),
                messages_stored: 0,
                chats_stored: 0,
                ws_connected: true,
                ws_reconnects: 0,
                last_frame_at: None,
                events_since_start: 0,
            },
        ));
        assert_eq!(
            app.banner.as_deref(),
            Some(banner.as_str()),
            "a status reply leaves the mismatch up"
        );
    }

    #[test]
    fn a_daemon_on_the_same_protocol_says_nothing() {
        let mut app = App::default();
        app.on_reply(Reply::ok(
            "1",
            serde_json::json!({
                "protocol": joney_protocol::PROTOCOL_VERSION,
                "daemon": "0.1.0",
                "compatible": true,
            }),
        ));
        assert_eq!(app.banner, None, "nothing to say");
        assert_eq!(app.protocol_mismatch, None);
    }

    #[test]
    fn a_notice_that_events_were_missed_asks_for_the_list_again() {
        let mut app = App::default();
        app.on_event(joney_protocol::Event::Notice {
            level: joney_protocol::NoticeLevel::Warn,
            text: String::from("missed 12 events while the UI was busy; refreshing"),
        });
        let sent = app.drain_pending();
        assert!(
            sent.iter()
                .any(|command| matches!(command, Command::ChatsList { .. })),
            "the refresh the line promises is asked for: {sent:?}"
        );
        assert!(app.status.contains("missed"), "{}", app.status);

        // Every other notice is only words.
        app.on_event(joney_protocol::Event::Notice {
            level: joney_protocol::NoticeLevel::Warn,
            text: String::from("a conversation could not be stored"),
        });
        assert!(app.drain_pending().is_empty(), "nothing to ask for");
    }

    #[test]
    fn somebody_typing_does_not_wipe_a_line_that_matters() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        });

        // A send failed and the line says so. Somebody typing beside it is not
        // a reason to throw that away: the person still has to know it did not
        // go.
        app.status = String::from("not sent \u{00b7} the network is down");
        app.on_event(joney_protocol::Event::ChatPresence {
            jid: "c@s.whatsapp.net".into(),
            state: joney_protocol::ChatPresenceState::Typing,
        });
        assert!(app.status.contains("not sent"), "{}", app.status);
        app.on_event(joney_protocol::Event::ChatPresence {
            jid: "c@s.whatsapp.net".into(),
            state: joney_protocol::ChatPresenceState::Paused,
        });
        assert!(app.status.contains("not sent"), "{}", app.status);

        // An empty line is the typing indicator's to use, and it clears what it
        // set rather than leaving it there.
        app.status.clear();
        app.on_event(joney_protocol::Event::ChatPresence {
            jid: "c@s.whatsapp.net".into(),
            state: joney_protocol::ChatPresenceState::Recording,
        });
        assert_eq!(app.status, RECORDING_LINE);
        app.on_event(joney_protocol::Event::ChatPresence {
            jid: "c@s.whatsapp.net".into(),
            state: joney_protocol::ChatPresenceState::Paused,
        });
        assert!(app.status.is_empty(), "{}", app.status);

        // And a chat that is not open has nothing to say about this line.
        app.on_event(joney_protocol::Event::ChatPresence {
            jid: "d@s.whatsapp.net".into(),
            state: joney_protocol::ChatPresenceState::Typing,
        });
        assert!(app.status.is_empty(), "{}", app.status);
    }

    /// Somebody else's typing line is taken back after ten seconds, because a
    /// client may never send "paused": the line would otherwise say they were
    /// typing for as long as the chat stayed open. A line of this box's own that
    /// took the row since then is not wiped by that.
    #[test]
    fn somebody_elses_typing_line_goes_after_ten_seconds() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        });
        // A default app says "connecting" on the line, and a typing notice does
        // not talk over a line like that. An empty line is the indicator's.
        app.status.clear();
        app.on_event(joney_protocol::Event::ChatPresence {
            jid: "c@s.whatsapp.net".into(),
            state: joney_protocol::ChatPresenceState::Typing,
        });
        assert_eq!(app.status, TYPING_LINE);

        // Nine seconds in, the frame that takes it back is one second away.
        app.typing_line_at = Some(
            std::time::Instant::now() - std::time::Duration::from_secs(TYPING_NOTICE_SECS - 1),
        );
        assert!(
            app.idle_wait() <= std::time::Duration::from_secs(2),
            "the loop wakes for the typing line, got {:?}",
            app.idle_wait()
        );

        // And the frame ten seconds in takes it back.
        app.typing_line_at =
            Some(std::time::Instant::now() - std::time::Duration::from_secs(TYPING_NOTICE_SECS));
        app.tick();
        assert!(app.status.is_empty(), "the typing line goes: {}", app.status);
        assert!(app.typing_line_at.is_none(), "and is not remembered as up");

        // A line that matters, with the typing line's moment running out: the
        // expiry must drop the moment and leave the words alone.
        app.on_event(joney_protocol::Event::ChatPresence {
            jid: "c@s.whatsapp.net".into(),
            state: joney_protocol::ChatPresenceState::Typing,
        });
        app.status = String::from("not sent \u{00b7} the network is down");
        app.typing_line_at =
            Some(std::time::Instant::now() - std::time::Duration::from_secs(TYPING_NOTICE_SECS));
        app.tick();
        assert!(app.status.contains("not sent"), "{}", app.status);
        assert!(app.typing_line_at.is_none(), "the moment is dropped anyway");
    }

    #[test]
    fn a_chat_whose_messages_disappear_says_so_and_for_how_long() {
        let mut app = App::default();
        app.chats = vec![chat("a@s.whatsapp.net", 10)];
        app.chats[0].ephemeral_secs = 86_400;
        app.open_chat("a@s.whatsapp.net".into(), "Meera".into());
        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(open.ephemeral_secs, 86_400, "the timer comes with the chat");
        assert_eq!(open.header_note(0), "disappearing 24h");

        // Online and disappearing are both true at once, and the line says both
        // rather than one hiding the other.
        app.on_event(joney_protocol::Event::Presence {
            jid: "a@s.whatsapp.net".into(),
            state: joney_protocol::PresenceState::Available,
            last_seen: None,
        });
        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(open.header_note(0), "online \u{00b7} disappearing 24h");

        // A timer turned off on the phone reaches the open thread.
        let mut row = app.chats[0].clone();
        row.ephemeral_secs = 0;
        app.on_event(joney_protocol::Event::ChatUpsert { chat: row });
        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(open.ephemeral_secs, 0, "the thread hears the change");
        assert!(!open.header_note(0).contains("disappearing"));

        // The three timers WhatsApp offers by name, and a timer that is none of
        // them stated in its own unit rather than rounded into one.
        assert_eq!(timer_words(604_800), "7d");
        assert_eq!(timer_words(7_776_000), "90d");
        assert_eq!(timer_words(3_600), "1h");
        assert_eq!(timer_words(120), "2m");
        // A timer that is not a whole minute is not rounded into one.
        assert_eq!(timer_words(90), "90s");
        assert_eq!(timer_words(45), "45s");
        assert_eq!(timer_words(0), "");
        assert_eq!(timer_words(-5), "", "a timer that is not a timer");
    }

    #[test]
    fn presence_is_the_headers_and_only_for_the_chat_that_is_open() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        });

        app.on_event(joney_protocol::Event::Presence {
            jid: "c@s.whatsapp.net".into(),
            state: joney_protocol::PresenceState::Available,
            last_seen: None,
        });
        let open = app.open.as_ref().expect("a chat is open");
        assert!(open.presence.online, "the header has them online");
        assert_eq!(open.presence.line(1_700_000_000_000), "online");

        // Another chat's presence is not this chat's.
        app.on_event(joney_protocol::Event::Presence {
            jid: "d@s.whatsapp.net".into(),
            state: joney_protocol::PresenceState::Available,
            last_seen: None,
        });
        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(open.presence.line(1_700_000_000_000), "online");

        // Going offline with a last-seen gives the time, on the same day.
        let now = 1_700_000_000_000;
        app.on_event(joney_protocol::Event::Presence {
            jid: "c@s.whatsapp.net".into(),
            state: joney_protocol::PresenceState::Unavailable,
            last_seen: Some(now - 60_000),
        });
        let open = app.open.as_ref().expect("a chat is open");
        assert!(!open.presence.online);
        let line = open.presence.line(now);
        assert!(line.starts_with("last seen "), "{line}");
        assert!(line.contains(':'), "a time today is the clock: {line}");

        // A day earlier is named rather than given as a clock time that would
        // read as today.
        let line = open.presence.line(now + 86_400_000);
        assert_eq!(line, "last seen yesterday", "{line}");

        // Offline with no last-seen says nothing at all.
        app.on_event(joney_protocol::Event::Presence {
            jid: "c@s.whatsapp.net".into(),
            state: joney_protocol::PresenceState::Unavailable,
            last_seen: None,
        });
        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(open.presence.line(now), "", "no time is not a time to guess");
    }

    #[test]
    fn a_label_deleted_on_the_phone_takes_its_filter_with_it() {
        let mut app = App::default();
        app.chats = vec![chat("a@s.whatsapp.net", 10), chat("b@s.whatsapp.net", 20)];
        app.chats[0].labels = vec![String::from("work")];
        app.labels = vec![joney_protocol::Label {
            id: String::from("work"),
            name: String::from("Work"),
            color: None,
        }];
        app.set_label_filter(Some(String::from("work")));
        assert_eq!(app.visible_chats().len(), 1, "the filter keeps one chat");

        // The label is deleted on the phone. Nothing else carries that news,
        // and a filter left on it would show an empty list for ever.
        app.on_event(joney_protocol::Event::LabelChanged { labels: Vec::new() });
        assert!(app.labels.is_empty(), "the box has the account's labels");
        assert!(
            app.label_filter.is_none(),
            "and the filter goes with the label"
        );
        assert_eq!(app.visible_chats().len(), 2, "so every chat is back");
        assert!(app.status.contains("gone"), "{}", app.status);
        assert_eq!(app.selected, 0, "with the cursor on a row that exists");
    }

    #[test]
    fn the_label_box_learns_a_label_added_on_the_phone() {
        let mut app = App::default();
        app.labels = vec![joney_protocol::Label {
            id: String::from("work"),
            name: String::from("Work"),
            color: None,
        }];
        app.label_picker = Some(crate::labels::LabelPicker::new(app.labels.clone()));

        app.on_event(joney_protocol::Event::LabelChanged {
            labels: vec![
                joney_protocol::Label {
                    id: String::from("work"),
                    name: String::from("Work"),
                    color: None,
                },
                joney_protocol::Label {
                    id: String::from("trips"),
                    name: String::from("Trips"),
                    color: None,
                },
            ],
        });
        let picker = app.label_picker.as_ref().expect("the box is still open");
        assert_eq!(
            picker.labels.len(),
            2,
            "the label added on the phone is in the box on screen"
        );
        assert_eq!(picker.labels[1].name, "Trips");
    }

    #[test]
    fn a_download_says_how_far_along_it_is_and_stops_saying_it() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        message.kind = joney_protocol::MessageKind::Video;
        message.media = Some(joney_protocol::Media::default());
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });

        app.on_event(joney_protocol::Event::MediaProgress {
            message_id: "m1".into(),
            chat_jid: "c@s.whatsapp.net".into(),
            percent: Some(42),
        });
        assert_eq!(app.status, "downloading 42%");

        // A download in another chat has no line here to move, and neither has
        // one for a message this thread does not hold.
        app.status.clear();
        app.on_event(joney_protocol::Event::MediaProgress {
            message_id: "m9".into(),
            chat_jid: "d@s.whatsapp.net".into(),
            percent: Some(80),
        });
        assert!(app.status.is_empty(), "{}", app.status);
        app.on_event(joney_protocol::Event::MediaProgress {
            message_id: "m9".into(),
            chat_jid: "c@s.whatsapp.net".into(),
            percent: Some(80),
        });
        assert!(app.status.is_empty(), "{}", app.status);

        // The bytes land, and the percent goes with them rather than sitting
        // at whatever it last said.
        app.status = String::from("downloading 99%");
        app.on_event(joney_protocol::Event::MediaReady {
            message_id: "m1".into(),
            chat_jid: "c@s.whatsapp.net".into(),
            media: joney_protocol::Media {
                state: joney_protocol::MediaState::Ready,
                local_path: Some(String::from("C:/joney/media/video.mp4")),
                ..Default::default()
            },
        });
        assert!(!app.status.contains("downloading"), "{}", app.status);
        assert!(app.status.contains("on this device"), "{}", app.status);
    }

    #[test]
    fn the_cursor_stays_on_a_row_when_a_filter_shortens_the_list() {
        let mut app = App::default();
        app.chats = vec![
            chat("a@s.whatsapp.net", 10),
            chat("b@s.whatsapp.net", 20),
            chat("c@s.whatsapp.net", 30),
        ];
        app.chats[2].labels = vec![String::from("work")];
        app.labels = vec![joney_protocol::Label {
            id: String::from("work"),
            name: String::from("Work"),
            color: None,
        }];
        app.set_label_filter(Some(String::from("work")));
        assert_eq!(app.visible_chats().len(), 1, "the filter leaves one row");

        // Something put the cursor past the end of the rows on screen.
        app.selected = 2;
        assert!(app.selected_chat().is_none(), "which is no row at all");

        app.clamp_selection();
        assert_eq!(app.selected, 0, "the cursor comes back to the last row");
        assert_eq!(
            app.selected_chat().map(|chat| chat.jid.clone()).as_deref(),
            Some("c@s.whatsapp.net"),
            "and that row is the one the filter kept"
        );
    }

    #[test]
    fn opening_a_chat_a_label_filter_hides_drops_the_filter() {
        let mut app = App::default();
        app.chats = vec![chat("a@s.whatsapp.net", 10), chat("b@s.whatsapp.net", 20)];
        app.chats[0].labels = vec![String::from("work")];
        app.labels = vec![joney_protocol::Label {
            id: String::from("work"),
            name: String::from("Work"),
            color: None,
        }];
        app.set_label_filter(Some(String::from("work")));
        assert_eq!(app.visible_chats().len(), 1, "the filter hides the other chat");

        app.open_chat("b@s.whatsapp.net".into(), "Rahul".into());
        assert!(
            app.label_filter.is_none(),
            "the filter that hides the chat being read is dropped"
        );
        assert_eq!(
            app.selected_chat().map(|chat| chat.jid.clone()).as_deref(),
            Some("b@s.whatsapp.net"),
            "and the cursor is on the chat that was opened, not somebody else's row"
        );

        // A chat the filter keeps is selected where it sits in the filtered list.
        let mut app = App::default();
        app.chats = vec![chat("a@s.whatsapp.net", 10), chat("b@s.whatsapp.net", 20)];
        app.chats[0].labels = vec![String::from("work")];
        app.labels = vec![joney_protocol::Label {
            id: String::from("work"),
            name: String::from("Work"),
            color: None,
        }];
        app.set_label_filter(Some(String::from("work")));
        app.open_chat("a@s.whatsapp.net".into(), "Meera".into());
        assert_eq!(
            app.selected_chat().map(|chat| chat.jid.clone()).as_deref(),
            Some("a@s.whatsapp.net"),
            "a chat the filter keeps is the row under the cursor"
        );
    }

    #[test]
    fn a_group_row_names_who_spoke_when_the_message_is_pushed() {
        let mut app = App::default();
        app.chats = vec![chat("1@g.us", 10), chat("c@s.whatsapp.net", 10)];

        let mut message = joney_protocol::Message::new("m1", "1@g.us", 10);
        message.sender_name = String::from("Ravi Kumar");
        message.text = Some(String::from("hello"));
        app.on_message(message);
        assert_eq!(
            app.chats[0].preview.as_deref(),
            Some("Ravi: hello"),
            "a group row says who wrote it, by the first word of the name"
        );

        // This account's own message is the row's own, so it is not named.
        let mut mine = joney_protocol::Message::new("m2", "1@g.us", 20);
        mine.from_me = true;
        mine.sender_name = String::from("Aarav Singh");
        mine.text = Some(String::from("mine"));
        app.on_message(mine);
        assert_eq!(
            app.chats[0].preview.as_deref(),
            Some("mine"),
            "the row is theirs: no name"
        );

        // A direct chat has one other person in it, so naming them is noise.
        let mut direct = joney_protocol::Message::new("m3", "c@s.whatsapp.net", 30);
        direct.sender_name = String::from("Meera");
        direct.text = Some(String::from("hi"));
        app.on_message(direct);
        // By jid, not by place: the list is sorted by the newest message, so the
        // rows have moved since they were made.
        let preview = |app: &App, jid: &str| {
            app.chats
                .iter()
                .find(|chat| chat.jid == jid)
                .and_then(|chat| chat.preview.clone())
        };
        assert_eq!(
            preview(&app, "c@s.whatsapp.net").as_deref(),
            Some("hi"),
            "a direct row does not name the only other person"
        );
        assert_eq!(
            preview(&app, "1@g.us").as_deref(),
            Some("mine"),
            "and the group row still holds its own last message"
        );
    }

    #[test]
    fn a_file_attached_in_one_chat_does_not_go_to_another() {
        use std::path::Path;
        let mut app = App::default();
        app.chats = vec![
            chat("a@s.whatsapp.net", 10),
            chat("b@s.whatsapp.net", 20),
        ];
        app.open_chat("a@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        app.focus = Focus::Composer;
        app.attach_file(Path::new("a.png").into());
        assert!(app.pending_file.is_some(), "the file waits in this chat");

        // The person leaves for another chat with the attach still waiting.
        app.open_chat("b@s.whatsapp.net".into(), "Rahul".into());
        app.drain_pending();
        assert!(
            app.pending_file.is_none(),
            "the attach stays with the chat it was made in"
        );

        app.focus = Focus::Composer;
        app.composer = String::from("something else entirely");
        match app.on_enter() {
            Outcome::Send(Command::SendText { chat_jid, .. }) => {
                assert_eq!(
                    chat_jid, "b@s.whatsapp.net",
                    "the words go to the chat on screen"
                )
            }
            _ => panic!("the words here are a message, not a caption"),
        }
    }

    #[test]
    fn a_file_waits_for_its_caption_and_goes_with_it() {
        use std::path::Path;
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });
        app.focus = Focus::Composer;
        app.attach_file(Path::new("a.png").into());
        assert!(
            app.drain_pending().is_empty(),
            "nothing goes before the caption"
        );
        assert!(
            matches!(app.focus, Focus::Composer),
            "the box is where the caption goes, so the keys belong to it"
        );

        app.composer = String::from("look at this");
        match app.on_enter() {
            Outcome::Send(Command::SendMedia {
                caption, path, ..
            }) => {
                assert_eq!(
                    caption.as_deref(),
                    Some("look at this"),
                    "the words go with it"
                );
                assert_eq!(path, "a.png");
            }
            _ => panic!("enter sends the file with its caption"),
        }
        assert!(app.pending_file.is_none(), "the file went with the caption");
        assert!(app.composer.is_empty(), "and the box is empty");

        // A caption over the limit is refused, and the file stays waiting so the
        // words can be shortened rather than the attach lost.
        app.attach_file(Path::new("a.png").into());
        app.composer = "c".repeat(MAX_CAPTION_CHARS + 1);
        assert!(
            matches!(app.on_enter(), Outcome::None),
            "a caption over the limit goes nowhere"
        );
        assert!(app.pending_file.is_some(), "the file is still waiting");
        assert!(
            app.status.contains("1024"),
            "the line names the limit: {}",
            app.status
        );

        // Escape lets the file go without sending anything.
        assert!(matches!(app.on_escape(), Outcome::None));
        assert!(app.pending_file.is_none(), "the attach is cancelled");
    }

    #[test]
    fn a_message_over_the_limit_stays_in_the_box_and_says_so() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 10)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        app.focus = Focus::Composer;

        // The limit itself is still a message.
        app.composer = "a".repeat(MAX_MESSAGE_CHARS);
        assert!(
            matches!(app.on_enter(), Outcome::Send(Command::SendText { .. })),
            "exactly the limit goes"
        );

        // One character over is not.
        app.composer = "a".repeat(MAX_MESSAGE_CHARS + 1);
        match app.on_enter() {
            Outcome::None => {}
            _ => panic!("one character over the limit is not a message"),
        }
        assert_eq!(
            app.composer.chars().count(),
            MAX_MESSAGE_CHARS + 1,
            "the words stay in the box to be split"
        );
        assert!(
            app.status.contains("65536"),
            "and the line names the limit: {}",
            app.status
        );

        // Characters, not bytes: 65536 two-byte characters are one message, and
        // a guard counting bytes would refuse it at half the length.
        app.composer = "\u{e9}".repeat(MAX_MESSAGE_CHARS);
        assert!(
            matches!(app.on_enter(), Outcome::Send(Command::SendText { .. })),
            "a message of two-byte characters is still one message"
        );
    }

    #[test]
    fn a_logged_out_account_keeps_the_words_in_the_box() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 10)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        app.composer = String::from("are you there");
        app.focus = Focus::Composer;
        // The phone logs this device out while the words are being typed. The
        // state is set straight rather than sent as an event: the event also
        // clears the screen, which is the next test's job.
        app.bridge = joney_protocol::BridgeConnState::LoggedOut;

        match app.on_enter() {
            Outcome::None => {}
            _ => panic!("nothing can go out with no account paired"),
        }
        assert_eq!(
            app.composer, "are you there",
            "the words stay where they can go once a device is linked again"
        );
        assert!(
            app.status.contains("logged out"),
            "and the line says why nothing happened: {}",
            app.status
        );
    }

    #[test]
    fn an_edit_begun_in_one_chat_is_never_sent_to_another() {
        let mut app = App::default();
        app.chats = vec![
            chat("a@s.whatsapp.net", 10),
            chat("b@s.whatsapp.net", 20),
        ];
        app.open_chat("a@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        app.editing = Some(("a@s.whatsapp.net".into(), "m1".into()));
        app.composer = String::from("the correction");
        app.focus = Focus::Composer;

        // The person leaves for another chat with the edit still in the box.
        app.open_chat("b@s.whatsapp.net".into(), "Rahul".into());
        app.drain_pending();
        assert!(app.editing.is_none(), "the edit stays with the chat it began in");

        app.composer = String::from("something else entirely");
        app.focus = Focus::Composer;
        match app.on_enter() {
            Outcome::Send(Command::SendText { chat_jid, text, .. }) => {
                assert_eq!(chat_jid, "b@s.whatsapp.net", "the words go to the chat on screen");
                assert_eq!(text, "something else entirely");
            }
            _ => panic!("an edit from another chat is not sent here"),
        }

        // And if the box was still holding that edit, the id alone does not
        // make it an edit in this chat: the chat has to match too.
        app.editing = Some(("a@s.whatsapp.net".into(), "m1".into()));
        app.composer = String::from("half typed");
        app.focus = Focus::Composer;
        match app.on_enter() {
            Outcome::Send(Command::SendText { chat_jid, .. }) => {
                assert_eq!(chat_jid, "b@s.whatsapp.net");
            }
            _ => panic!("the wrong chat's edit is not sent as an edit"),
        }
    }

    #[test]
    fn an_edit_that_failed_gives_its_words_and_its_message_back() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 10)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.composer = "are we still on for eight".into();
        app.editing = Some(("c@s.whatsapp.net".into(), "m1".into()));
        app.focus = Focus::Composer;

        match app.on_enter() {
            Outcome::Send(Command::Edit { message_id, .. }) => {
                assert_eq!(message_id, "m1");
            }
            _ => panic!("expected an edit"),
        }
        assert!(app.composer.is_empty(), "the box is empty while it saves");

        app.on_reply(Reply::err(
                "7",
                joney_protocol::ErrorCode::BridgeError,
                "the session is not connected",
            ));

        assert_eq!(
            app.composer, "are we still on for eight",
            "the words come back"
        );
        assert_eq!(
            app.editing.as_ref().map(|(_, id)| id.as_str()),
            Some("m1"),
            "and the box is still editing that message"
        );
        assert!(
            app.status.contains("still in the box"),
            "and the line says so: {}",
            app.status
        );

        // Once the edit lands, a later failure elsewhere does not bring the
        // words back a second time.
        app.composer.clear();
        app.editing = Some(("c@s.whatsapp.net".into(), "m1".into()));
        app.on_enter();
        app.on_event(Event::MessageEdit {
            id: "m1".into(),
            chat_jid: "c@s.whatsapp.net".into(),
            text: "are we still on for eight".into(),
            edited_at: 5,
        });
        assert!(app.unsent_edit.is_none(), "the landed edit is not waiting");
        app.on_reply(Reply::err(
            "8",
            joney_protocol::ErrorCode::Store,
            "something else broke",
        ));
        assert!(app.composer.is_empty(), "an unrelated failure brings nothing back");
    }

    #[test]
    fn leaving_a_chat_and_coming_back_finds_the_words_still_there() {
        let mut app = App::default();
        let mut one = chat("a@s.whatsapp.net", 10);
        one.name = "Meera".into();
        let mut two = chat("b@s.whatsapp.net", 5);
        two.name = "Ravi".into();
        app.chats = vec![one, two];

        app.open_chat("a@s.whatsapp.net".into(), "Meera".into());
        app.composer = "half a thought".into();
        app.drain_pending();

        // Leave for the other chat and come back, which is what the arrow keys
        // and enter do.
        app.open_chat("b@s.whatsapp.net".into(), "Ravi".into());
        assert!(app.composer.is_empty(), "the other chat starts empty");
        app.open_chat("a@s.whatsapp.net".into(), "Meera".into());

        assert_eq!(
            app.composer, "half a thought",
            "the words are still in the chat they were typed in"
        );
    }

    #[test]
    fn quitting_keeps_the_draft_with_its_chat() {
        let mut app = App::default();
        let mut row = chat("c@s.whatsapp.net", 10);
        row.name = "Meera".into();
        app.chats = vec![row];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        app.composer = "half a thought".into();
        app.focus = Focus::Composer;

        // What the event loop does before it stops.
        app.save_draft();
        let queued = app.drain_pending();

        assert!(
            queued.iter().any(|command| matches!(
                command,
                Command::DraftSet { chat_jid, text } if chat_jid == "c@s.whatsapp.net" && text == "half a thought"
            )),
            "the words are written with the chat they were typed in: {queued:?}"
        );
        assert_eq!(
            app.chats[0].draft.as_deref(),
            Some("half a thought"),
            "and the row keeps them for the next visit"
        );
    }

    #[test]
    fn a_send_that_failed_gives_the_words_back() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 10)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.composer = "are we still on for seven".into();
        app.focus = Focus::Composer;

        let outcome = app.on_enter();
        let client_id = match outcome {
            Outcome::Send(Command::SendText { client_id, .. }) => client_id,
            _ => panic!("expected a send"),
        };
        assert!(app.composer.is_empty(), "sending empties the box");

        app.on_event(Event::SendResult {
            client_id,
            ok: false,
            message_id: None,
            error: Some("the session is not connected".into()),
        });

        assert_eq!(
            app.composer, "are we still on for seven",
            "the words come back rather than being lost"
        );
        assert!(
            app.status.contains("not sent") && app.status.contains("back in the box"),
            "and the line says what happened: {}",
            app.status
        );

        // Typing something else first is not thrown away by the old text.
        app.composer = "never mind".into();
        app.on_event(Event::SendResult {
            client_id: "local-9".into(),
            ok: false,
            message_id: None,
            error: Some("the session is not connected".into()),
        });
        assert_eq!(app.composer, "never mind", "newer words are not overwritten");
    }

    #[test]
    fn a_photo_with_no_caption_leaves_the_row_preview_to_the_daemon() {
        let mut app = App::default();
        let mut row = chat("c@s.whatsapp.net", 10);
        row.preview = Some("the line before".into());
        row.preview_kind = Some(joney_protocol::PreviewKind::Text);
        app.chats = vec![row];

        // A photo with no caption arrives. The daemon words the row ("photo")
        // and sends it with the row; this event must not blank it first.
        let mut photo = Message::new("m1", "c@s.whatsapp.net", 20);
        photo.kind = MessageKind::Image;
        app.on_event(Event::MessageNew { message: photo });

        let row = &app.chats[0];
        assert_eq!(
            row.preview.as_deref(),
            Some("the line before"),
            "the row keeps a preview rather than losing it"
        );
        assert_eq!(row.last_message_at, 20, "and it moves to the newest message");

        // The row the daemon sends for the same photo is what it ends up with.
        let mut sent = chat("c@s.whatsapp.net", 20);
        sent.preview = Some("photo".into());
        sent.preview_kind = Some(joney_protocol::PreviewKind::Image);
        app.on_event(Event::ChatUpsert { chat: sent });
        assert_eq!(app.chats[0].preview.as_deref(), Some("photo"));
        assert_eq!(
            app.chats[0].preview_kind,
            Some(joney_protocol::PreviewKind::Image)
        );
    }

    #[test]
    fn a_new_message_follows_the_cursor_when_it_was_on_the_newest() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 20)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        let mut older = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        older.text = Some("one".into());
        let mut newest = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 20);
        newest.text = Some("two".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![newest, older],
                has_more: false,
                from_store: true,
            },
        ));
        assert_eq!(app.cursor.as_deref(), Some("m2"));
        app.cursor_moved = false;

        // The next message arrives while the reader is sitting on the newest
        // one, so it belongs on screen under it.
        let mut fresh = joney_protocol::Message::new("m3", "c@s.whatsapp.net", 30);
        fresh.text = Some("three".into());
        app.on_event(Event::MessageNew { message: fresh });
        assert_eq!(app.cursor.as_deref(), Some("m3"), "the cursor goes with it");
        assert!(app.cursor_moved, "and the view follows it down");

        // Which means a thread key works on what just arrived.
        match app.toggle_star() {
            Outcome::Send(Command::Star { message_id, .. }) => assert_eq!(message_id, "m3"),
            _ => panic!("the star lands on the message that just arrived"),
        }
    }

    #[test]
    fn a_new_message_leaves_the_cursor_where_the_reader_scrolled_to() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 20)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        let mut older = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        older.text = Some("one".into());
        let mut newest = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 20);
        newest.text = Some("two".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![newest, older],
                has_more: false,
                from_store: true,
            },
        ));
        // Scrolled up to read the older message.
        app.cursor = Some("m1".into());
        app.cursor_moved = false;

        let mut fresh = joney_protocol::Message::new("m3", "c@s.whatsapp.net", 30);
        fresh.text = Some("three".into());
        app.on_event(Event::MessageNew { message: fresh });

        assert_eq!(
            app.cursor.as_deref(),
            Some("m1"),
            "the cursor stays on the message being read"
        );
        assert!(!app.cursor_moved, "and the view is not yanked down to the new one");
        assert_eq!(
            app.open.as_ref().map(|o| o.messages.len()),
            Some(3),
            "while the message itself is in the thread, ready when the reader gets there"
        );
    }

    #[test]
    fn a_message_below_the_fold_is_counted_until_the_reader_gets_there() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 20)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        let mut older = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        older.text = Some("one".into());
        let mut newest = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 20);
        newest.text = Some("two".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![newest, older],
                has_more: false,
                from_store: true,
            },
        ));
        // Reading back up: the newest message is below the reader now.
        app.cursor = Some("m1".into());
        app.cursor_moved = false;

        let mut fresh = joney_protocol::Message::new("m3", "c@s.whatsapp.net", 30);
        fresh.text = Some("three".into());
        app.on_event(Event::MessageNew { message: fresh });
        let mut another = joney_protocol::Message::new("m4", "c@s.whatsapp.net", 40);
        another.text = Some("four".into());
        app.on_event(Event::MessageNew { message: another });

        assert_eq!(
            app.open.as_ref().map(|o| o.below_fold),
            Some(2),
            "both arrivals are counted below the reader"
        );
        assert_eq!(app.cursor.as_deref(), Some("m1"), "and the view did not move");

        // G goes to the newest message, and the count goes with it.
        app.jump_to_newest();
        app.sync_cursor();
        assert_eq!(app.cursor.as_deref(), Some("m4"));
        assert_eq!(
            app.open.as_ref().map(|o| o.below_fold),
            Some(0),
            "with the newest message under the cursor nothing is below it"
        );
    }

    #[test]
    fn a_message_that_follows_the_cursor_is_not_counted_below_it() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 20)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        let mut newest = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 20);
        newest.text = Some("two".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![newest],
                has_more: false,
                from_store: true,
            },
        ));
        app.cursor_moved = false;

        let mut fresh = joney_protocol::Message::new("m3", "c@s.whatsapp.net", 30);
        fresh.text = Some("three".into());
        app.on_event(Event::MessageNew { message: fresh });
        app.sync_cursor();

        assert_eq!(app.cursor.as_deref(), Some("m3"), "the view followed it");
        assert_eq!(
            app.open.as_ref().map(|o| o.below_fold),
            Some(0),
            "and nothing is counted below a cursor that went with it"
        );
    }

    #[test]
    fn opening_a_chat_puts_the_cursor_on_the_newest_message() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 20)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();

        let mut older = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        older.text = Some("one".into());
        let mut newest = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 20);
        newest.text = Some("two".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![newest, older],
                has_more: false,
                from_store: true,
            },
        ));

        assert_eq!(
            app.cursor.as_deref(),
            Some("m2"),
            "the cursor starts on the newest message"
        );
        assert!(!app.cursor_moved, "and the view is not dragged to it");

        // Which means a thread key works straight away.
        match app.toggle_star() {
            Outcome::Send(Command::Star { message_id, .. }) => assert_eq!(message_id, "m2"),
            _ => panic!("star acts on the newest message without moving first"),
        }

        // Older history arriving later does not take the cursor back up with it.
        let mut older_still = joney_protocol::Message::new("m0", "c@s.whatsapp.net", 5);
        older_still.text = Some("nought".into());
        app.on_reply(Reply::ok(
            "10",
            joney_protocol::MessagePage {
                messages: vec![older_still],
                has_more: false,
                from_store: true,
            },
        ));
        assert_eq!(app.cursor.as_deref(), Some("m2"));
    }

    #[test]
    fn no_unread_line_when_the_chat_never_said_where_reading_stopped() {
        let mut app = App::default();
        let mut row = chat("c@s.whatsapp.net", 30);
        row.name = "Meera".into();
        row.last_read_at = None;
        app.chats = vec![row];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();

        let mut unread = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 20);
        unread.text = Some("after".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![unread],
                has_more: false,
                from_store: true,
            },
        ));

        // The line claims the messages under it were not read. Nobody told this
        // device where reading stopped, so there is nothing to place it against
        // and it is not drawn.
        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(
            open.unread_from, None,
            "no line rather than a line in the wrong place"
        );
    }

    #[test]
    fn the_unread_run_starts_at_the_first_message_that_was_not_read() {
        let mut app = App::default();
        let mut row = chat("c@s.whatsapp.net", 30);
        row.name = "Meera".into();
        // Everything up to 15 has been read.
        row.last_read_at = Some(15);
        app.chats = vec![row];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();

        let mut read = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        read.text = Some("before".into());
        let mut unread = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 20);
        unread.text = Some("after".into());
        let mut mine = joney_protocol::Message::new("m3", "c@s.whatsapp.net", 30);
        mine.text = Some("mine".into());
        mine.from_me = true;
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![mine, unread, read],
                has_more: true,
                from_store: true,
            },
        ));

        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(
            open.unread_from.as_deref(),
            Some("m2"),
            "the line goes above the first message that had not been read"
        );

        // Older history arriving above it does not move it.
        let mut older = joney_protocol::Message::new("m0", "c@s.whatsapp.net", 5);
        older.text = Some("much older".into());
        app.on_reply(Reply::ok(
            "10",
            joney_protocol::MessagePage {
                messages: vec![older],
                has_more: false,
                from_store: true,
            },
        ));
        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(open.unread_from.as_deref(), Some("m2"));
    }

    #[test]
    fn a_search_hit_lands_on_its_message() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 10)];
        app.open_at("c@s.whatsapp.net".into(), "Meera".into(), "m2".into(), 2);
        app.drain_pending();

        let mut found = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 2);
        found.text = Some("two".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![found],
                has_more: true,
                from_store: true,
            },
        ));

        assert_eq!(
            app.cursor.as_deref(),
            Some("m2"),
            "the cursor is on the message the result named"
        );
        assert_eq!(
            app.view.borrow().anchor.as_ref().map(|(id, _)| id.as_str()),
            Some("m2"),
            "and the view is anchored to it, so it is on screen"
        );
        assert!(app.pending_jump.is_none(), "the jump is spent once landed");
    }

    #[test]
    fn a_hit_outside_the_page_asks_for_its_window_once() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 10)];
        app.open_at("c@s.whatsapp.net".into(), "Meera".into(), "old".into(), 5);
        app.drain_pending();

        let mut newest = joney_protocol::Message::new("m9", "c@s.whatsapp.net", 9);
        newest.text = Some("nine".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![newest.clone()],
                has_more: true,
                from_store: true,
            },
        ));

        let queued = app.drain_pending();
        assert!(
            queued
                .iter()
                .any(|command| matches!(command, Command::LoadAround { ts, .. } if *ts == 5)),
            "the window around the message is asked for: {queued:?}"
        );
        assert!(
            app.pending_jump.is_some(),
            "and the jump waits for the page that holds it"
        );

        // That window arrives without the message: it is not on this device.
        app.on_reply(Reply::ok(
            "10",
            joney_protocol::MessagePage {
                messages: vec![newest],
                has_more: true,
                from_store: true,
            },
        ));
        assert!(app.pending_jump.is_none(), "the jump does not wait forever");
        assert!(
            app.status.contains("not on this device"),
            "and says so: {}",
            app.status
        );
    }

    #[test]
    fn opening_a_chat_with_unread_messages_receipts_the_newest_one() {
        let mut app = App::default();
        app.chats = vec![joney_protocol::Chat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        }];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();

        // The page the daemon answers with: newest last, and not ours.
        let mut older = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        older.text = Some("one".into());
        let mut newest = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 2);
        newest.text = Some("two".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![newest, older],
                has_more: false,
                from_store: true,
            },
        ));

        let queued = app.drain_pending();
        assert!(
            queued.iter().any(|command| matches!(
                command,
                Command::MarkRead {
                    up_to_message_id: Some(id),
                    ..
                } if id == "m2"
            )),
            "the newest message is receipted when the chat is opened: {queued:?}"
        );

        // Paging the same chat again does not send the same receipt twice.
        let again = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 2);
        app.on_reply(Reply::ok(
            "10",
            joney_protocol::MessagePage {
                messages: vec![again],
                has_more: false,
                from_store: true,
            },
        ));
        let queued = app.drain_pending();
        assert!(
            !queued
                .iter()
                .any(|command| matches!(command, Command::MarkRead { .. })),
            "one receipt per message, not one per page: {queued:?}"
        );
    }

    #[test]
    fn a_chat_whose_newest_message_is_ours_is_not_receipted() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            loading: true,
            ..Default::default()
        });
        let mut mine = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        mine.from_me = true;
        mine.text = Some("mine".into());
        app.on_reply(Reply::ok(
            "11",
            joney_protocol::MessagePage {
                messages: vec![mine],
                has_more: false,
                from_store: true,
            },
        ));
        let queued = app.drain_pending();
        assert!(
            !queued
                .iter()
                .any(|command| matches!(command, Command::MarkRead { .. })),
            "there is nothing to receipt for our own message: {queued:?}"
        );
    }

    #[test]
    fn a_menu_closes_when_the_message_it_is_about_is_deleted() {
        let mut app = App::default();
        let first = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        let second = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 2);
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![first, second],
            ..Default::default()
        });
        app.cursor = Some("m1".into());

        // The menu is opened on m1, then m1 goes.
        let mut menu = crate::actions::ActionsMenu::new("m1".into(), "hello".into(), false);
        menu.mine = true;
        app.actions = Some(menu);
        app.reply_to = Some("m1".into());

        app.on_event(Event::MessageDeleted {
            id: "m1".into(),
            chat_jid: "c@s.whatsapp.net".into(),
        });

        assert!(app.actions.is_none(), "the menu has nothing to act on");
        assert_eq!(app.reply_to, None, "and the reply stops quoting it");
        assert_eq!(app.cursor.as_deref(), Some("m2"), "the cursor moved on");
        assert!(app.status.contains("deleted"), "{}", app.status);
    }

    #[test]
    fn a_reaction_picker_closes_when_its_message_is_deleted() {
        let mut app = App::default();
        let message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.cursor = Some("m1".into());
        app.react = Some(crate::react::ReactPicker::new("m1".into()));

        app.on_event(Event::MessageDeleted {
            id: "m1".into(),
            chat_jid: "c@s.whatsapp.net".into(),
        });

        assert!(app.react.is_none(), "a picker for a gone message closes");
    }

    #[test]
    fn a_push_for_another_chat_leaves_the_open_thread_alone() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "a@s.whatsapp.net", 1);
        message.text = Some("the thing I said".into());
        app.open = Some(OpenChat {
            jid: "a@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.cursor = Some("m1".into());

        let elsewhere = String::from("b@s.whatsapp.net");
        app.on_event(Event::ReactionChanged {
            message_id: "m1".into(),
            chat_jid: elsewhere.clone(),
            reactions: vec![joney_protocol::Reaction {
                emoji: "👍".into(),
                sender_jid: "b@s.whatsapp.net".into(),
                sender_name: "Ravi".into(),
                ts: 2,
            }],
        });
        app.on_event(Event::MessageEdit {
            id: "m1".into(),
            chat_jid: elsewhere.clone(),
            text: "something else entirely".into(),
            edited_at: 3,
        });
        app.on_event(Event::MessageRevoked {
            id: "m1".into(),
            chat_jid: elsewhere,
        });

        let open = app.open.as_ref().expect("a chat is open");
        let message = &open.messages[0];
        assert!(
            message.reactions.is_empty(),
            "a reaction in another chat is not this message's"
        );
        assert_eq!(
            message.text.as_deref(),
            Some("the thing I said"),
            "and an edit there does not rewrite it here"
        );
        assert_eq!(
            message.kind,
            MessageKind::Text,
            "nor is it taken back by a revoke in another chat"
        );

        // The same three, addressed to the chat that is open, do land.
        app.on_event(Event::ReactionChanged {
            message_id: "m1".into(),
            chat_jid: "a@s.whatsapp.net".into(),
            reactions: vec![joney_protocol::Reaction {
                emoji: "👍".into(),
                sender_jid: "b@s.whatsapp.net".into(),
                sender_name: "Ravi".into(),
                ts: 2,
            }],
        });
        app.on_event(Event::MessageEdit {
            id: "m1".into(),
            chat_jid: "a@s.whatsapp.net".into(),
            text: "the thing I said, twice".into(),
            edited_at: 3,
        });
        let open = app.open.as_ref().expect("a chat is open");
        let message = &open.messages[0];
        assert_eq!(message.reactions.len(), 1, "the reaction lands");
        assert_eq!(message.text.as_deref(), Some("the thing I said, twice"));

        app.on_event(Event::MessageRevoked {
            id: "m1".into(),
            chat_jid: "a@s.whatsapp.net".into(),
        });
        let open = app.open.as_ref().expect("a chat is open");
        assert_eq!(
            open.messages[0].kind,
            MessageKind::Revoked,
            "and so does a revoke"
        );
    }

    use super::*;

    fn chat(jid: &str, ts: Timestamp) -> Chat {
        Chat {
            jid: jid.into(),
            kind: ChatKind::of_jid(jid),
            name: jid.into(),
            last_message_at: ts,
            ..Default::default()
        }
    }

    #[test]
    fn a_message_in_another_chat_leaves_the_cursor_on_its_own_chat() {
        let mut app = App::default();
        app.chats = vec![
            chat("a@s.whatsapp.net", 300),
            chat("b@s.whatsapp.net", 200),
            chat("c@s.whatsapp.net", 100),
        ];
        app.sort_chats();
        app.selected = 1;
        assert_eq!(
            app.selected_chat().map(|c| c.jid.as_str()),
            Some("b@s.whatsapp.net")
        );

        app.on_event(Event::MessageNew {
            message: Message::new("m1", "c@s.whatsapp.net", 400),
        });

        assert_eq!(
            app.chats[0].jid, "c@s.whatsapp.net",
            "the chat with the newest message rises to the top"
        );
        assert_eq!(
            app.selected_chat().map(|c| c.jid.as_str()),
            Some("b@s.whatsapp.net"),
            "and the cursor stays on the chat it was on: d or m must not land on another one"
        );
    }

    #[test]
    fn a_scan_ends_the_pairing_screen_and_asks_for_the_list_again() {
        let mut app = App::default();
        app.pairing = Some(
            crate::pairing::PairingScreen::new(
                &Pairing::QrCode {
                    code: "2@abcdefghij".into(),
                    expires_in: 30,
                },
                std::time::Instant::now(),
            )
            .expect("a code offer always draws a screen"),
        );
        app.on_reply(Reply::ok(
            "1",
            Pairing::Paired {
                me: "919999999999@s.whatsapp.net".into(),
            },
        ));
        assert!(app.pairing.is_none(), "the code is gone once a scan lands");
        assert!(
            app.status.contains("paired as"),
            "status says who: {}",
            app.status
        );
        assert_eq!(
            app.outbox.len(),
            2,
            "the account list and the chats are refetched"
        );
    }

    #[test]
    fn an_expired_code_asks_for_the_next_one_once() {
        let mut app = App::default();
        app.pairing = Some(crate::pairing::PairingScreen::new(
            &Pairing::QrCode {
                code: "2@abcdefghij".into(),
                expires_in: 0,
            },
            std::time::Instant::now(),
        )
        .expect("a code offer always draws a screen"));
        app.tick();
        assert_eq!(app.outbox.len(), 1, "an expired code asks once");
        app.tick();
        assert_eq!(app.outbox.len(), 1, "and does not ask again for the same code");
    }

    #[test]
    fn a_live_code_asks_for_nothing() {
        let mut app = App::default();
        app.pairing = Some(crate::pairing::PairingScreen::new(
            &Pairing::QrCode {
                code: "2@abcdefghij".into(),
                expires_in: 30,
            },
            std::time::Instant::now(),
        )
        .expect("a code offer always draws a screen"));
        app.tick();
        assert!(app.outbox.is_empty());
    }

    #[test]
    fn chats_sort_with_pins_first() {
        let mut app = App::default();
        app.on_reply(Reply::ok(
            "1",
            joney_protocol::ChatList {
                chats: vec![chat("a@s.whatsapp.net", 10), chat("b@s.whatsapp.net", 20)],
            },
        ));
        assert_eq!(app.chats[0].jid, "b@s.whatsapp.net");
        app.on_event(Event::ChatFlagChanged {
            jid: "a@s.whatsapp.net".into(),
            archived: None,
            pinned: Some(true),
            muted_until: None,
            unread: None,
            unread_count: None,
        });
        assert_eq!(app.chats[0].jid, "a@s.whatsapp.net");
    }

    #[test]
    fn a_file_is_sent_to_the_open_chat_with_the_kind_its_extension_says() {
        use joney_protocol::MediaKind;
        use std::path::Path;
        assert_eq!(App::media_kind(Path::new("a.PNG")), MediaKind::Image);
        assert_eq!(App::media_kind(Path::new("a.mp4")), MediaKind::Video);
        assert_eq!(App::media_kind(Path::new("a.opus")), MediaKind::Audio);
        assert_eq!(
            App::media_kind(Path::new("a.zip")),
            MediaKind::Document,
            "an unknown type is a file, not a guess"
        );
        assert_eq!(App::media_kind(Path::new("noextension")), MediaKind::Document);

        let mut app = App::default();
        app.attach_file(Path::new("a.png").into());
        assert!(app.outbox.is_empty(), "nothing to send it to");

        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });
        app.focus = Focus::Composer;
        app.attach_file(Path::new("a.png").into());
        assert!(
            app.drain_pending().is_empty(),
            "the file waits for its caption"
        );
        assert!(app.pending_file.is_some(), "it is waiting");
        match app.on_enter() {
            Outcome::Send(Command::SendMedia {
                chat_jid,
                path,
                kind,
                caption,
                ..
            }) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net");
                assert_eq!(path, "a.png");
                assert_eq!(kind, MediaKind::Image);
                assert_eq!(caption, None, "an empty box is a file with no caption");
            }
            _ => panic!("the file goes on enter"),
        }
        assert!(app.status.contains("a.png"), "{}", app.status);
    }

    #[test]
    fn older_posts_in_a_channel_are_asked_for_from_the_oldest_one() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "1203630@newsletter".into(),
            messages: vec![
                Message::new("100", "1203630@newsletter", 10),
                Message::new("101", "1203630@newsletter", 20),
            ],
            ..Default::default()
        });
        match app.on_load_older() {
            Outcome::Send(Command::ChannelMessages { id, before, count }) => {
                assert_eq!(id, "1203630@newsletter");
                assert_eq!(before.as_deref(), Some("100"), "past the oldest post");
                assert_eq!(count, Some(30));
            }
            _ => panic!("expected a channel posts request"),
        }
        assert!(app.status.contains("older posts"), "{}", app.status);
    }

    #[test]
    fn a_channel_with_nothing_loaded_has_no_post_id_to_ask_past() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "1203630@newsletter".into(),
            ..Default::default()
        });
        assert!(matches!(app.on_load_older(), Outcome::None));
        assert_eq!(app.status, "no older posts to ask for");
    }

    #[test]
    fn older_posts_in_an_ordinary_chat_still_come_from_the_store() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "a@s.whatsapp.net".into(),
            messages: vec![Message::new("m1", "a@s.whatsapp.net", 10)],
            has_more: true,
            ..Default::default()
        });
        assert!(
            matches!(
                app.on_load_older(),
                Outcome::Send(Command::LoadMessages { .. })
            ),
            "a person's chat pages from the store, not the server"
        );
    }

    /// At the start of the history there is nothing to ask for, and asking anyway
    /// spends a round trip to be told nothing. The status says where the history
    /// ends, in the words that are true here: the store may not hold more.
    #[test]
    fn at_the_start_of_the_history_nothing_older_is_asked_for() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "a@s.whatsapp.net".into(),
            messages: vec![Message::new("m1", "a@s.whatsapp.net", 10)],
            has_more: false,
            ..Default::default()
        });
        assert!(
            matches!(app.on_load_older(), Outcome::None),
            "nothing is asked for past the start of the history"
        );
        assert_eq!(app.status, "nothing older on this device");
    }

    /// G is the way back to the newest message, and the count in the header is
    /// what tells a reader there is something to come back for. Landing on the
    /// newest has to clear that count and send the receipt for what it passed, or
    /// the header keeps claiming messages the reader is looking at.
    #[test]
    fn g_clears_what_arrived_below_and_receipts_it() {
        let mut app = App::default();
        let mut first = Message::new("m1", "c@s.whatsapp.net", 10);
        first.sender_name = String::from("Meera");
        let mut second = Message::new("m2", "c@s.whatsapp.net", 20);
        second.sender_name = String::from("Meera");
        app.open = Some(OpenChat {
            jid: String::from("c@s.whatsapp.net"),
            name: String::from("Meera"),
            messages: vec![first, second],
            below_fold: 2,
            ..Default::default()
        });
        app.cursor = Some(String::from("m1"));
        app.focus = Focus::Thread;
        app.drain_pending();

        app.jump_to_newest();
        app.after_draw();

        assert_eq!(
            app.open.as_ref().map(|open| open.below_fold),
            Some(0),
            "the count of what arrived below goes back to nothing"
        );
        assert!(
            app.drain_pending()
                .iter()
                .any(|command| matches!(command, Command::MarkRead { .. })),
            "and the messages it passed are receipted"
        );
    }

    /// A chat this device deleted and a chat the phone deleted arrive as the
    /// same event, and the status has to say which one happened: the delete key
    /// only promises that the chat is gone from here.
    #[test]
    fn a_chat_deleted_here_says_so_rather_than_blaming_the_phone() {
        let mut app = App::default();
        app.on_reply(Reply::ok(
            "1",
            joney_protocol::ChatList {
                chats: vec![chat("a@s.whatsapp.net", 10)],
            },
        ));
        app.selected = 0;
        app.open = Some(OpenChat {
            jid: String::from("a@s.whatsapp.net"),
            name: String::from("Aarav"),
            ..Default::default()
        });

        assert!(matches!(app.on_delete(), Outcome::None), "the first press asks");
        match app.on_delete() {
            Outcome::Send(Command::ChatDelete { chat_jid }) => {
                assert_eq!(chat_jid, "a@s.whatsapp.net")
            }
            _ => panic!("the second press deletes"),
        }

        app.on_event(Event::ChatRemoved {
            jid: String::from("a@s.whatsapp.net"),
        });
        assert!(app.open.is_none(), "the thread of a deleted chat closes");
        assert!(
            app.status.contains("this device"),
            "the status says where it is gone from: {}",
            app.status
        );
        assert!(
            !app.status.contains("phone"),
            "and does not blame the phone for it: {}",
            app.status
        );
    }

    #[test]
    fn deleting_and_clearing_each_ask_first_and_do_not_share_an_answer() {
        let mut app = App::default();
        app.on_reply(Reply::ok(
            "1",
            joney_protocol::ChatList {
                chats: vec![chat("a@s.whatsapp.net", 10)],
            },
        ));
        app.selected = 0;

        assert!(matches!(app.on_delete(), Outcome::None));
        assert_eq!(
            app.danger_ask,
            Some(("a@s.whatsapp.net".to_string(), Danger::Delete))
        );
        // Pressing c now asks about clearing, and the delete nobody confirmed
        // does not fire.
        assert!(matches!(app.on_clear(), Outcome::None));
        assert_eq!(
            app.danger_ask,
            Some(("a@s.whatsapp.net".to_string(), Danger::Clear))
        );
        match app.on_clear() {
            Outcome::Send(Command::ChatClear { chat_jid }) => {
                assert_eq!(chat_jid, "a@s.whatsapp.net")
            }
            _ => panic!("expected a clear"),
        }
        assert_eq!(app.danger_ask, None);

        assert!(matches!(app.on_delete(), Outcome::None));
        match app.on_delete() {
            Outcome::Send(Command::ChatDelete { chat_jid }) => {
                assert_eq!(chat_jid, "a@s.whatsapp.net")
            }
            _ => panic!("expected a delete"),
        }
    }

    #[test]
    fn a_cleared_history_says_how_many_messages_went() {
        let mut app = App::default();
        app.on_reply(Reply::ok("1", serde_json::json!({ "cleared": 12 })));
        assert_eq!(app.status, "cleared 12 messages");
        app.on_reply(Reply::ok("2", serde_json::json!({ "cleared": 1 })));
        assert_eq!(app.status, "cleared 1 message");
    }

    #[test]
    fn blocking_a_chat_asks_first_and_says_what_the_server_took() {
        let mut app = App::default();
        app.on_reply(Reply::ok(
            "1",
            joney_protocol::ChatList {
                chats: vec![chat("a@s.whatsapp.net", 10)],
            },
        ));
        app.selected = 0;
        assert!(matches!(app.on_block(), Outcome::None), "the first press asks");
        assert_eq!(app.block_ask.as_deref(), Some("a@s.whatsapp.net"));
        assert!(app.status.contains("press b again"), "{}", app.status);

        match app.on_block() {
            Outcome::Send(Command::Block { jid, on }) => {
                assert_eq!(jid, "a@s.whatsapp.net");
                assert!(on);
            }
            other => panic!("expected a block, got {}", matches!(other, Outcome::None)),
        }
        assert_eq!(app.block_ask, None, "the question is answered");

        app.on_reply(Reply::ok(
            "2",
            serde_json::json!({ "blocked_now": true, "count": 1 }),
        ));
        assert_eq!(app.status, "blocked");
    }

    #[test]
    fn a_draft_stays_with_the_chat_it_was_written_in() {
        let mut app = App::default();
        let mut with_draft = chat("a@s.whatsapp.net", 10);
        with_draft.draft = Some("half a thought".into());
        app.on_reply(Reply::ok(
            "1",
            joney_protocol::ChatList {
                chats: vec![with_draft, chat("b@s.whatsapp.net", 5)],
            },
        ));

        app.open_chat("a@s.whatsapp.net".into(), "A".into());
        assert_eq!(
            app.composer, "half a thought",
            "the draft comes back with its chat"
        );

        // Typing more and leaving saves the whole thing, not the old draft.
        app.composer.push_str(" and more");
        app.focus = Focus::Thread;
        app.on_escape();
        let queued = app.drain_pending();
        let saved = queued
            .iter()
            .find_map(|command| match command {
                Command::DraftSet { chat_jid, text } => Some((chat_jid.clone(), text.clone())),
                _ => None,
            })
            .expect("leaving the thread saves the draft");
        assert_eq!(saved.0, "a@s.whatsapp.net");
        assert_eq!(saved.1, "half a thought and more");
        assert!(app.composer.is_empty(), "the box does not carry it away");

        // The other chat has no draft, so it opens empty.
        app.open_chat("b@s.whatsapp.net".into(), "B".into());
        assert!(app.composer.is_empty());
    }

    #[test]
    fn sending_ends_the_draft() {
        let mut app = App::default();
        app.on_reply(Reply::ok(
            "1",
            joney_protocol::ChatList {
                chats: vec![chat("a@s.whatsapp.net", 10)],
            },
        ));
        app.open_chat("a@s.whatsapp.net".into(), "A".into());
        app.composer = "hello".into();
        app.focus = Focus::Composer;
        app.on_enter();
        let queued = app.drain_pending();
        let cleared = queued.iter().any(|command| {
            matches!(command, Command::DraftSet { text, .. } if text.is_empty())
        });
        assert!(cleared, "the stored draft is cleared: {queued:?}");
    }

    #[test]
    fn opening_a_chat_clears_its_badge_and_queues_a_read_receipt() {
        let mut app = App::default();
        app.on_reply(Reply::ok(
            "1",
            joney_protocol::ChatList {
                chats: vec![chat("a@s.whatsapp.net", 10)],
            },
        ));
        app.chats[0].unread = true;
        app.chats[0].unread_count = Some(4);

        let outcome = app.on_enter();
        assert!(
            matches!(outcome, Outcome::Send(Command::LoadMessages { .. })),
            "opening still asks for the messages"
        );
        assert!(!app.chats[0].unread, "the badge goes the moment it is opened");
        assert_eq!(app.chats[0].unread_count, None);
        let queued = app.drain_pending();
        let receipt = queued
            .iter()
            .find(|command| matches!(command, Command::MarkRead { .. }))
            .expect("the receipt is queued");
        match receipt {
            Command::MarkRead {
                chat_jid,
                up_to_message_id,
            } => {
                assert_eq!(chat_jid, "a@s.whatsapp.net");
                assert_eq!(*up_to_message_id, None, "read up to now");
            }
            other => panic!("{other:?}"),
        }
        assert!(
            queued.iter().any(|command| matches!(
                command,
                Command::PresenceSubscribe { jid } if jid == "a@s.whatsapp.net"
            )),
            "and the person is watched for typing: {queued:?}"
        );
    }

    #[test]
    fn a_message_is_read_in_the_open_chat_and_left_alone_elsewhere() {
        let mut app = App::default();
        app.on_reply(Reply::ok(
            "1",
            joney_protocol::ChatList {
                chats: vec![chat("a@s.whatsapp.net", 10), chat("b@s.whatsapp.net", 5)],
            },
        ));
        app.open = Some(OpenChat {
            jid: "a@s.whatsapp.net".into(),
            ..Default::default()
        });
        for c in &mut app.chats {
            c.unread = true;
        }

        let mut elsewhere = Message::new("m1", "b@s.whatsapp.net", 20);
        elsewhere.text = Some("hi".into());
        app.on_event(Event::MessageNew {
            message: elsewhere,
        });
        assert!(
            app.drain_pending().is_empty(),
            "a message in a chat nobody is looking at is not read"
        );

        let mut here = Message::new("m2", "a@s.whatsapp.net", 21);
        here.text = Some("hello".into());
        app.on_event(Event::MessageNew { message: here });
        let queued = app.drain_pending();
        assert_eq!(queued.len(), 1, "{queued:?}");
        match &queued[0] {
            Command::MarkRead {
                chat_jid,
                up_to_message_id,
            } => {
                assert_eq!(chat_jid, "a@s.whatsapp.net");
                assert_eq!(up_to_message_id.as_deref(), Some("m2"));
            }
            other => panic!("{other:?}"),
        }
        let open_chat = app
            .chats
            .iter()
            .find(|c| c.jid == "a@s.whatsapp.net")
            .expect("the chat");
        assert!(!open_chat.unread, "and its badge goes with it");
    }

    /// A message that arrives while the reader is scrolled up is not receipted:
    /// the view stays where the reader put it, so nobody has seen the message,
    /// and blue ticks on it would be a claim about somebody else's screen that
    /// this box cannot make. The receipt goes when the reader reaches it.
    #[test]
    fn a_message_below_the_fold_is_not_receipted_until_it_is_seen() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 20)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        let mut newest = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 20);
        newest.text = Some("two".into());
        let mut older = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        older.text = Some("one".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![newest, older],
                has_more: false,
                from_store: true,
            },
        ));
        // Scrolled up to read the older message.
        app.cursor = Some("m1".into());
        app.cursor_moved = false;
        app.drain_pending();

        let mut fresh = joney_protocol::Message::new("m3", "c@s.whatsapp.net", 30);
        fresh.text = Some("three".into());
        app.on_event(Event::MessageNew { message: fresh });
        let queued = app.drain_pending();
        assert!(
            !queued
                .iter()
                .any(|command| matches!(command, Command::MarkRead { .. })),
            "a message off the screen is not receipted: {queued:?}"
        );
        assert_eq!(
            app.open.as_ref().map(|o| o.below_fold),
            Some(1),
            "and the row says one is waiting below"
        );

        // Reaching the newest message is when the receipt becomes true.
        app.cursor = Some("m3".into());
        app.cursor_moved = false;
        app.after_draw();
        let queued = app.drain_pending();
        match queued.iter().find_map(|command| match command {
            Command::MarkRead {
                chat_jid,
                up_to_message_id,
            } => Some((chat_jid.clone(), up_to_message_id.clone())),
            _ => None,
        }) {
            Some((jid, up_to)) => {
                assert_eq!(jid, "c@s.whatsapp.net");
                assert_eq!(up_to.as_deref(), Some("m3"));
            }
            None => panic!("the held back receipt goes: {queued:?}"),
        }
        assert_eq!(
            app.open.as_ref().map(|o| o.below_fold),
            Some(0),
            "and nothing is left below"
        );

        // The same thing by the key the "new below" hint names, rather than by
        // moving the cursor by hand: reaching the newest receipts what waited.
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 20)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        // Two messages, and the reader is on the older one: the next message to
        // arrive lands below the fold rather than following the cursor.
        let mut first = Message::new("m1", "c@s.whatsapp.net", 10);
        first.text = Some("one".into());
        let mut second = Message::new("m2", "c@s.whatsapp.net", 15);
        second.text = Some("two".into());
        {
            let open = app.open.as_mut().expect("open");
            open.messages.push(first);
            open.messages.push(second);
        }
        app.cursor = Some(String::from("m1"));
        app.cursor_moved = false;
        let mut fresh = Message::new("m3", "c@s.whatsapp.net", 20);
        fresh.text = Some("three".into());
        app.on_event(Event::MessageNew { message: fresh });
        app.drain_pending();
        assert_eq!(app.open.as_ref().map(|o| o.below_fold), Some(1));

        app.jump_to_newest();
        app.after_draw();
        let queued = app.drain_pending();
        let receipt = queued.iter().find_map(|command| match command {
            Command::MarkRead {
                chat_jid,
                up_to_message_id,
            } => Some((chat_jid.clone(), up_to_message_id.clone())),
            _ => None,
        });
        assert_eq!(
            receipt,
            Some((String::from("c@s.whatsapp.net"), Some(String::from("m3")))),
            "reaching the newest receipts what was waiting: {queued:?}"
        );
    }

    #[test]
    fn the_open_chat_keeps_one_window() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });
        for i in 0..WINDOW + 20 {
            let mut m = Message::new(format!("m{i}"), "c@s.whatsapp.net", i as i64);
            m.text = Some("x".into());
            app.on_event(Event::MessageNew { message: m });
        }
        assert_eq!(app.open.as_ref().unwrap().messages.len(), WINDOW);
        assert_eq!(
            app.open.as_ref().unwrap().messages.last().unwrap().id,
            format!("m{}", WINDOW + 19)
        );
    }

    #[test]
    fn a_duplicate_message_is_not_drawn_twice() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });
        let m = Message::new("m1", "c@s.whatsapp.net", 1);
        app.on_event(Event::MessageNew { message: m.clone() });
        app.on_event(Event::MessageNew { message: m });
        assert_eq!(app.open.as_ref().unwrap().messages.len(), 1);
    }

    #[test]
    fn pinning_is_asked_for_and_the_second_press_says_which_way() {
        let mut app = App::default();
        let mut row = chat("c@s.whatsapp.net", 0);
        row.name = "Meera".into();
        app.chats = vec![row];
        app.selected = 0;
        assert!(matches!(
            app.on_chat_change(ChatChange::Pin),
            Outcome::None
        ));
        assert!(
            app.status.contains("press p again to pin Meera"),
            "the question names the way it will go: {}",
            app.status
        );
        match app.on_chat_change(ChatChange::Pin) {
            Outcome::Send(Command::Pin { chat_jid, on }) => {
                assert_eq!(chat_jid, "c@s.whatsapp.net");
                assert!(on, "an unpinned chat is pinned");
            }
            _ => panic!("expected a pin"),
        }
        assert_eq!(app.chat_ask, None);
    }

    #[test]
    fn a_chat_that_is_already_pinned_offers_to_unpin_it() {
        let mut app = App::default();
        let mut row = chat("c@s.whatsapp.net", 0);
        row.name = "Meera".into();
        row.pinned = true;
        app.chats = vec![row];
        app.selected = 0;
        app.on_chat_change(ChatChange::Pin);
        assert!(
            app.status.contains("press p again to unpin Meera"),
            "{}",
            app.status
        );
        match app.on_chat_change(ChatChange::Pin) {
            Outcome::Send(Command::Pin { on, .. }) => assert!(!on),
            _ => panic!("expected a pin"),
        }
    }

    #[test]
    fn archiving_is_a_different_question_from_pinning() {
        let mut app = App::default();
        let mut row = chat("c@s.whatsapp.net", 0);
        row.name = "Meera".into();
        app.chats = vec![row];
        app.selected = 0;
        app.on_chat_change(ChatChange::Pin);
        app.on_chat_change(ChatChange::Archive);
        assert!(
            app.status.contains("press e again to archive Meera"),
            "the second question replaced the first: {}",
            app.status
        );
        match app.on_chat_change(ChatChange::Archive) {
            Outcome::Send(Command::Archive { on, .. }) => assert!(on),
            _ => panic!("expected an archive"),
        }
    }

    #[test]
    fn muting_asks_first_and_names_how_long() {
        let mut app = App::default();
        let mut row = chat("c@s.whatsapp.net", 0);
        row.name = "Meera".into();
        app.chats = vec![row];
        app.selected = 0;
        let before = chrono::Utc::now().timestamp_millis();
        assert!(matches!(
            app.on_chat_change(ChatChange::MuteForNow),
            Outcome::None
        ));
        assert!(
            app.status.contains("press m again to mute Meera for 8 hours"),
            "{}",
            app.status
        );
        match app.on_chat_change(ChatChange::MuteForNow) {
            Outcome::Send(Command::Mute { until, .. }) => {
                let until = until.expect("a mute for now has an end");
                assert!(
                    until >= before + MUTE_FOR_MS && until <= before + MUTE_FOR_MS + 5_000,
                    "eight hours from now: {until}"
                );
            }
            _ => panic!("expected a mute"),
        }
    }

    #[test]
    fn muting_always_has_no_reachable_end_and_a_muted_chat_offers_the_way_out() {
        let mut app = App::default();
        let mut row = chat("c@s.whatsapp.net", 0);
        row.name = "Meera".into();
        row.muted_until = Some(i64::MAX / 2);
        app.chats = vec![row];
        app.selected = 0;
        app.on_chat_change(ChatChange::MuteAlways);
        assert!(
            app.status.contains("press M again to unmute Meera"),
            "a muted chat is offered the way out: {}",
            app.status
        );
        match app.on_chat_change(ChatChange::MuteAlways) {
            Outcome::Send(Command::Mute { until, .. }) => assert_eq!(until, None),
            _ => panic!("expected a mute"),
        }
    }

    #[test]
    fn a_deleted_message_leaves_the_thread_and_the_cursor_moves_up() {
        let mut app = App::default();
        let mut first = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        first.text = Some("the first".into());
        let mut second = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 2);
        second.text = Some("the second".into());
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![first, second],
            ..Default::default()
        });
        app.cursor = Some("m2".into());

        app.on_event(joney_protocol::Event::MessageDeleted {
            id: "m2".into(),
            chat_jid: "c@s.whatsapp.net".into(),
        });

        let open = app.open.as_ref().expect("the thread stays open");
        assert_eq!(open.messages.len(), 1, "the deleted message is gone");
        assert_eq!(open.messages[0].id, "m1");
        assert_eq!(
            app.cursor.as_deref(),
            Some("m1"),
            "the cursor is on a message that is still there"
        );
    }

    #[test]
    fn a_delete_in_another_chat_leaves_this_thread_alone() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        message.text = Some("the first".into());
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.on_event(joney_protocol::Event::MessageDeleted {
            id: "m9".into(),
            chat_jid: "other@s.whatsapp.net".into(),
        });
        assert_eq!(
            app.open.as_ref().map(|open| open.messages.len()),
            Some(1),
            "another chat's message is not this thread's business"
        );
    }

    #[test]
    fn escape_never_quits() {
        let mut app = App::default();
        app.focus = Focus::List;
        assert!(!matches!(app.on_escape(), Outcome::Quit));
        app.focus = Focus::Composer;
        app.on_escape();
        assert_eq!(app.focus, Focus::Thread);
    }

    #[test]
    fn sending_clears_the_composer_and_keeps_an_id() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });
        app.focus = Focus::Composer;
        app.composer = "hello".into();
        match app.on_enter() {
            Outcome::Send(Command::SendText { text, client_id, .. }) => {
                assert_eq!(text, "hello");
                assert!(client_id.starts_with("local-"));
            }
            _ => panic!("expected a send"),
        }
        assert!(app.composer.is_empty());
        assert_eq!(app.pending.len(), 1);
    }

    #[test]
    fn a_reply_quotes_the_message_under_the_cursor_and_the_send_carries_it() {
        let mut app = App::default();
        let mut message =
            joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1_700_000_000_000);
        message.text = Some("the thing I said".into());
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.cursor = Some("m1".into());
        app.focus = Focus::Thread;
        app.reply_to_cursor();
        assert_eq!(app.reply_to.as_deref(), Some("m1"));
        assert_eq!(
            app.quoted().and_then(|m| m.text.as_deref()),
            Some("the thing I said"),
            "the box can name what it is answering"
        );
        app.composer = "answering".into();
        match app.on_enter() {
            Outcome::Send(Command::SendText { reply_to, .. }) => {
                assert_eq!(reply_to.as_deref(), Some("m1"), "the send quotes it");
            }
            _ => panic!("expected a send"),
        }
        assert_eq!(app.reply_to, None, "the reply is spent once it is sent");
    }

    #[test]
    fn escape_lets_go_of_a_reply_before_it_leaves_the_thread() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });
        app.focus = Focus::Thread;
        app.reply_to = Some("m1".into());
        app.on_escape();
        assert_eq!(app.reply_to, None);
        assert!(app.open.is_some(), "the thread is still open");
    }

    #[test]
    fn a_reply_does_not_follow_into_another_chat() {
        let mut app = App::default();
        app.reply_to = Some("m1".into());
        app.open_chat("other@s.whatsapp.net".into(), "someone".into());
        assert_eq!(app.reply_to, None, "a reply is about one message in one chat");
    }

    #[test]
    fn empty_composer_sends_nothing() {
        let mut app = App::default();
        app.open = Some(OpenChat {
            jid: "c@s.whatsapp.net".into(),
            ..Default::default()
        });
        app.focus = Focus::Composer;
        app.composer = "   ".into();
        assert!(matches!(app.on_enter(), Outcome::None));
    }

    /// A window that drops its oldest message must not leave the cursor naming
    /// one that has gone: the mark would still be on screen, and every action key
    /// would say there is nothing under it.
    #[test]
    fn a_message_arriving_past_the_window_moves_the_cursor_with_it() {
        let mut app = App::default();
        app.open_chat(String::from("c@s.whatsapp.net"), String::from("Rahul"));
        app.focus = Focus::Thread;
        {
            let open = app.open.as_mut().expect("open");
            for i in 0..WINDOW {
                let mut message =
                    joney_protocol::Message::new(format!("m{i}"), "c@s.whatsapp.net", i as i64);
                message.text = Some(format!("message {i}"));
                open.messages.push(message);
            }
        }
        // The reader is at the top of the window, on the oldest message there.
        app.cursor = Some(String::from("m0"));

        let mut fresh = joney_protocol::Message::new("new", "c@s.whatsapp.net", 10_000);
        fresh.text = Some(String::from("just arrived"));
        app.on_event(joney_protocol::Event::MessageNew { message: fresh });

        let open = app.open.as_ref().expect("open");
        assert_eq!(open.messages.len(), WINDOW, "the window keeps its size");
        assert!(
            !open.messages.iter().any(|message| message.id == "m0"),
            "the oldest message left the window"
        );
        let cursor = app.cursor.clone().expect("a cursor");
        assert!(
            open.messages.iter().any(|message| message.id == cursor),
            "the cursor names a message that is still there, got {cursor}"
        );
    }

    /// An ask for a picture's pixels can be lost, and the picture then has to be
    /// asked for again rather than staying a placeholder for the life of the
    /// process. An answer that arrives settles it, and a picture that keeps
    /// failing is not asked for for ever.
    #[test]
    fn a_tile_that_never_arrives_is_asked_for_again() {
        let mut app = App::default();
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 1);
        message.kind = joney_protocol::MessageKind::Image;
        let mut media = joney_protocol::Media::default();
        media.state = joney_protocol::MediaState::Ready;
        media.local_path = Some(String::from("a.png"));
        message.media = Some(media);
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            messages: vec![message],
            ..Default::default()
        });
        app.thread_width.set(80);
        let path = String::from("a.png");

        app.ask_for_tiles();
        assert_eq!(app.drain_pending().len(), 1, "one ask for the picture");

        // The same frame again, and one a second later: nothing more to ask.
        app.ask_for_tiles();
        assert!(app.drain_pending().is_empty(), "no second ask while it waits");

        // Five seconds on, the ask has been lost, so it goes again.
        if let Some(ask) = app.tile_asks.borrow_mut().get_mut(&path) {
            ask.at = std::time::Instant::now() - std::time::Duration::from_secs(TILE_WAIT_SECS + 1);
        }
        app.ask_for_tiles();
        assert_eq!(app.drain_pending().len(), 1, "the lost ask is made again");

        // An answer settles it, so a later frame does not ask again.
        app.on_event(joney_protocol::Event::TileReady {
            path: path.clone(),
            width: 1,
            height: 1,
            rgb: vec![0, 0, 0],
        });
        if let Some(ask) = app.tile_asks.borrow_mut().get_mut(&path) {
            ask.at = std::time::Instant::now() - std::time::Duration::from_secs(TILE_WAIT_SECS + 1);
        }
        app.ask_for_tiles();
        assert!(
            app.drain_pending().is_empty(),
            "an answered ask is not made again"
        );

        // A picture that keeps failing is asked for a few times and then left.
        app.tile_asks.borrow_mut().insert(
            path.clone(),
            TileAsk {
                cols: tile_cols(80),
                at: std::time::Instant::now() - std::time::Duration::from_secs(TILE_WAIT_SECS + 1),
                tries: TILE_TRIES,
                answered: false,
            },
        );
        app.ask_for_tiles();
        assert!(
            app.drain_pending().is_empty(),
            "the ask gives up rather than hammering the daemon"
        );
    }

    /// A file cannot be arriving while the bridge is down. The line used to go
    /// on saying "downloading 42%" until something else happened to arrive, with
    /// only the banner saying otherwise.
    #[test]
    fn a_download_claim_stops_when_the_bridge_goes_down() {
        let mut app = App::default();
        app.status = String::from("downloading 42%");
        app.on_event(joney_protocol::Event::BridgeState {
            state: joney_protocol::BridgeConnState::Offline,
            detail: Some(String::from("the socket closed")),
        });
        assert_eq!(
            app.status,
            "the file stopped coming \u{00b7} the bridge is offline"
        );

        // A line that is not a download claim is left alone.
        app.status = String::from("not sent \u{00b7} the network is down");
        app.on_event(joney_protocol::Event::BridgeState {
            state: joney_protocol::BridgeConnState::Reconnecting,
            detail: None,
        });
        assert!(app.status.contains("not sent"), "{}", app.status);

        // And a download asked for before the bridge came back says so too.
        app.status = String::from("fetching the file\u{2026}");
        app.on_event(joney_protocol::Event::BridgeState {
            state: joney_protocol::BridgeConnState::Reconnecting,
            detail: None,
        });
        assert_eq!(
            app.status,
            "the file stopped coming \u{00b7} reconnecting"
        );
    }

    /// "online" is something the bridge reports, so it cannot survive the bridge
    /// going down: the header would say somebody was there when this box has no
    /// connection to know. Last seen is a fact from before and stays.
    #[test]
    fn a_bridge_that_goes_down_stops_claiming_somebody_is_online() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: "c@s.whatsapp.net".into(),
            name: "Meera".into(),
            ..Default::default()
        });
        app.on_event(joney_protocol::Event::Presence {
            jid: "c@s.whatsapp.net".into(),
            state: joney_protocol::PresenceState::Available,
            last_seen: None,
        });
        let now = 1_700_000_000_000;
        assert_eq!(
            app.open.as_ref().map(|open| open.presence.line(now)),
            Some(String::from("online"))
        );

        app.on_event(joney_protocol::Event::BridgeState {
            state: joney_protocol::BridgeConnState::Offline,
            detail: Some(String::from("the socket closed")),
        });
        let line = app
            .open
            .as_ref()
            .map(|open| open.presence.line(now))
            .unwrap_or_default();
        assert!(
            !line.contains("online"),
            "the header stops saying online: {line:?}"
        );
    }

    /// The typing notice names one chat. Leaving that chat mid word has to take
    /// the notice with it, or the person left behind keeps seeing "typing" until
    /// their own client gives up, and the chat just opened never sends one.
    #[test]
    fn leaving_a_chat_mid_word_takes_the_typing_notice_with_it() {
        let mut app = App::default();
        app.chats = vec![chat("a@s.whatsapp.net", 10), chat("b@s.whatsapp.net", 10)];
        app.open_chat("a@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        app.focus = Focus::Composer;
        app.composer = String::from("hel");
        app.note_typing();
        let queued = app.drain_pending();
        assert!(
            queued.iter().any(|command| matches!(
                command,
                Command::Typing {
                    state: joney_protocol::TypingState::Start,
                    ..
                }
            )),
            "the first chat is told this box is typing: {queued:?}"
        );

        app.open_chat("b@s.whatsapp.net".into(), "Ravi".into());
        let queued = app.drain_pending();
        let stopped = queued.iter().find_map(|command| match command {
            Command::Typing {
                chat_jid,
                state: joney_protocol::TypingState::Stop,
            } => Some(chat_jid.clone()),
            _ => None,
        });
        assert_eq!(
            stopped.as_deref(),
            Some("a@s.whatsapp.net"),
            "the notice is taken back, and it names the chat being left: {queued:?}"
        );
        assert!(!app.typing_sent, "the new chat starts clean");

        // And the new chat sends its own notice on the next key.
        app.focus = Focus::Composer;
        app.composer = String::from("hi");
        app.note_typing();
        let queued = app.drain_pending();
        assert!(
            queued.iter().any(|command| matches!(
                command,
                Command::Typing {
                    chat_jid,
                    state: joney_protocol::TypingState::Start,
                } if chat_jid == "b@s.whatsapp.net"
            )),
            "the chat that is now open says it is typing: {queued:?}"
        );
    }

    /// Quitting mid word takes the typing notice back. The draft is kept, but
    /// the other person is not left watching a box that has gone.
    #[test]
    fn quitting_mid_word_takes_the_typing_notice_back() {
        let mut app = App::default();
        app.chats = vec![chat("a@s.whatsapp.net", 10)];
        app.open_chat("a@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        app.focus = Focus::Composer;
        app.composer = String::from("half a thought");
        app.note_typing();
        app.drain_pending();

        app.quitting();
        let queued = app.drain_pending();
        assert!(
            queued.iter().any(|command| matches!(
                command,
                Command::Typing {
                    state: joney_protocol::TypingState::Stop,
                    ..
                }
            )),
            "the notice is taken back: {queued:?}"
        );
        let draft = app
            .chats
            .iter()
            .find(|chat| chat.jid == "a@s.whatsapp.net")
            .and_then(|chat| chat.draft.clone());
        assert_eq!(
            draft.as_deref(),
            Some("half a thought"),
            "and the words are kept"
        );
    }

    /// The row in the list shows the last thing said. When that message is
    /// deleted for everybody the row cannot go on showing its words, and when it
    /// is edited the row has to show the new words.
    #[test]
    fn the_row_follows_the_newest_message_being_deleted_or_edited() {
        let mut app = App::default();
        app.chats = vec![chat("a@s.whatsapp.net", 20)];
        app.open_chat("a@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        let mut older = Message::new("m1", "a@s.whatsapp.net", 10);
        older.text = Some("the first thing".into());
        let mut newest = Message::new("m2", "a@s.whatsapp.net", 20);
        newest.text = Some("the last thing".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![newest, older],
                has_more: false,
                from_store: true,
            },
        ));
        app.chats[0].preview = Some(String::from("the last thing"));

        // An older message going leaves the row alone: it is not the last thing
        // said.
        app.on_event(Event::MessageRevoked {
            id: String::from("m1"),
            chat_jid: String::from("a@s.whatsapp.net"),
        });
        assert_eq!(
            app.chats[0].preview.as_deref(),
            Some("the last thing"),
            "an older message going is not the row's business"
        );

        // The newest one going is.
        app.on_event(Event::MessageRevoked {
            id: String::from("m2"),
            chat_jid: String::from("a@s.whatsapp.net"),
        });
        assert_eq!(
            app.chats[0].preview.as_deref(),
            Some("this message was deleted"),
            "the row stops repeating words that are gone"
        );

        // And an edit of the newest shows the new words.
        app.on_event(Event::MessageEdit {
            id: String::from("m2"),
            chat_jid: String::from("a@s.whatsapp.net"),
            text: String::from("the last thing, reworded"),
            edited_at: 30,
        });
        assert_eq!(
            app.chats[0].preview.as_deref(),
            Some("the last thing, reworded"),
            "the row shows what the sender actually said"
        );
    }

    /// A message deleted on this device leaves the row that was showing it with
    /// something true to say: the message before it, or nothing when the chat is
    /// empty.
    #[test]
    fn deleting_the_newest_message_rewrites_the_row() {
        let mut app = App::default();
        app.chats = vec![chat("a@s.whatsapp.net", 20)];
        app.open_chat("a@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();
        let mut older = Message::new("m1", "a@s.whatsapp.net", 10);
        older.text = Some("the first thing".into());
        let mut newest = Message::new("m2", "a@s.whatsapp.net", 20);
        newest.text = Some("the last thing".into());
        app.on_reply(Reply::ok(
            "9",
            joney_protocol::MessagePage {
                messages: vec![newest, older],
                has_more: false,
                from_store: true,
            },
        ));
        app.chats[0].preview = Some(String::from("the last thing"));

        app.on_event(Event::MessageDeleted {
            id: String::from("m2"),
            chat_jid: String::from("a@s.whatsapp.net"),
        });
        assert_eq!(
            app.chats[0].preview.as_deref(),
            Some("the first thing"),
            "the row shows the message before the one that went"
        );
        assert_eq!(
            app.chats[0].last_message_at, 10,
            "and its time is the time of the message that is still there"
        );

        app.on_event(Event::MessageDeleted {
            id: String::from("m1"),
            chat_jid: String::from("a@s.whatsapp.net"),
        });
        assert_eq!(
            app.chats[0].preview, None,
            "and a chat with nothing left has no row line"
        );
    }

    /// A privacy change puts "changing a privacy setting" on the line. When the
    /// account answers, that line has finished its work and must stop claiming
    /// it: the card now draws the value that was taken or refused.
    #[test]
    fn the_line_stops_saying_a_setting_is_changing_when_the_answer_lands() {
        let mut app = App::default();
        app.settings = Some(crate::settings::Settings::loading());
        app.status = String::from(CHANGING_PRIVACY_LINE);

        let privacy = serde_json::json!({
            "last_seen": "contacts",
            "profile_photo": "all",
            "about": "contact_blacklist",
            "status": "contacts",
            "read_receipts": "all",
            "group_add": "contact_blacklist",
            "writable": true
        });
        app.on_reply(Reply::ok("1", privacy));

        assert!(
            app.settings.as_ref().is_some_and(|card| card.privacy.is_some()),
            "the card took the answer"
        );
        assert!(
            app.status.is_empty(),
            "and the line stopped claiming a change was in flight: {:?}",
            app.status
        );
    }

    /// The info card says what happened to one message. When that message
    /// changes under it - a receipt arrives, it is edited, it is revoked - the
    /// card must ask again, or it goes on saying "sent, not delivered" about a
    /// message that has since been read.
    /// The starred list's row goes when the store's answer names it, and stays
    /// when the answer is about something else.
    /// A follow or mute answer says the channel took it: the card holds the mute
    /// state and the line stops saying the change is being made.
    #[test]
    fn a_channel_change_settles_the_card_and_the_line() {
        let mut app = App::default();
        let mut card = crate::channel::ChannelCard::loading(String::from("ch1"));
        card.set_info(joney_protocol::ChannelInfo {
            id: String::from("ch1"),
            name: String::from("the news"),
            description: String::new(),
            subscribers: 10,
            verified: false,
            invite: None,
            muted: None,
        });
        app.channel = Some(card);
        app.status = String::from("muting…");

        app.on_reply(joney_protocol::Reply::ok(
            "1",
            serde_json::json!({ "muted": true }),
        ));
        assert!(
            app.status.is_empty(),
            "the change landed, so the line clears: {:?}",
            app.status
        );
        assert_eq!(
            app.channel
                .as_ref()
                .expect("card")
                .info
                .as_ref()
                .expect("info")
                .muted,
            Some(true),
            "and the card holds what the channel said"
        );
    }

    /// A jump to a day with nothing on it lands on the messages before it, and
    /// the line says so rather than leaving the jump looking like it did
    /// nothing. A jump that lands on the day says nothing extra.
    #[test]
    fn a_jump_that_lands_on_another_day_says_which_day_it_was_asked_for() {
        let mut message = joney_protocol::Message::new("m1", "c@s.whatsapp.net", 10);
        message.text = Some(String::from("the words"));
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: String::from("c@s.whatsapp.net"),
            name: String::from("Meera"),
            ..Default::default()
        });
        app.pending_jump_day = Some(String::from("1999-12-31"));
        app.on_reply(joney_protocol::Reply::ok(
            "1",
            joney_protocol::MessagePage {
                messages: vec![message.clone()],
                has_more: false,
                from_store: false,
            },
        ));
        assert!(
            app.status.contains("no messages on 1999-12-31"),
            "the line names the day that was asked for: {:?}",
            app.status
        );

        // The same page, asked for by the day it actually holds, says nothing.
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: String::from("c@s.whatsapp.net"),
            name: String::from("Meera"),
            ..Default::default()
        });
        app.pending_jump_day = Some(crate::jump::JumpToDate::day_of(10));
        app.on_reply(joney_protocol::Reply::ok(
            "2",
            joney_protocol::MessagePage {
                messages: vec![message],
                has_more: false,
                from_store: false,
            },
        ));
        assert!(
            app.status.is_empty(),
            "a jump that landed on the day needs no excuse: {:?}",
            app.status
        );
    }

    /// The diagnostics card is a snapshot, and its session line went on saying
    /// "connected" after the bridge had dropped. A connection change asks the
    /// daemon again while the card is up.
    #[test]
    fn the_diagnostics_card_asks_again_when_the_connection_changes() {
        let mut app = App::default();
        app.diagnostics = Some(crate::diagnostics::Diagnostics::loading());

        app.on_event(Event::BridgeState {
            state: joney_protocol::BridgeConnState::Offline,
            detail: Some(String::from("the bridge stopped answering")),
        });
        let queued = app.drain_pending();
        assert!(
            queued
                .iter()
                .any(|command| matches!(command, Command::DaemonStatus)),
            "the card asks how things are now: {queued:?}"
        );

        // With no card up there is nothing to redraw, so nothing is asked.
        let mut app = App::default();
        app.on_event(Event::BridgeState {
            state: joney_protocol::BridgeConnState::Ok,
            detail: None,
        });
        assert!(
            app.drain_pending().is_empty(),
            "and a closed card costs nothing"
        );
    }

    /// A file send says which file it is sending, and that line has to clear when
    /// the send lands like the bare one does.
    #[test]
    fn a_file_send_clears_its_own_line() {
        let mut app = App::default();
        app.status = String::from("sending photo.jpg…");
        app.on_event(joney_protocol::Event::SendResult {
            client_id: String::from("c1"),
            ok: true,
            message_id: Some(String::from("m1")),
            error: None,
        });
        assert!(
            app.status.is_empty(),
            "the send landed, so the line clears: {:?}",
            app.status
        );

        // A line about something else is left alone, as with the bare line.
        let mut app = App::default();
        app.status = String::from("holding that for you");
        app.on_event(joney_protocol::Event::SendResult {
            client_id: String::from("c2"),
            ok: true,
            message_id: Some(String::from("m2")),
            error: None,
        });
        assert_eq!(app.status, "holding that for you");
    }

    /// A label edit answers with the list, and the line that said the edit was
    /// being made has to stop saying it.
    #[test]
    fn a_label_answer_clears_the_line_that_announced_it() {
        for line in [
            "making the label \u{201c}trips\u{201d}…",
            "renaming the label to \u{201c}travel\u{201d}…",
            "deleting the label…",
        ] {
            let mut app = App::default();
            app.status = String::from(line);
            app.on_reply(joney_protocol::Reply::ok(
                "1",
                Vec::<joney_protocol::Label>::new(),
            ));
            assert!(
                app.status.is_empty(),
                "the label change landed, so the line clears: {line:?}"
            );
        }

        // Any other line is not this answer's business.
        let mut app = App::default();
        app.status = String::from("holding that for you");
        app.on_reply(joney_protocol::Reply::ok(
            "2",
            Vec::<joney_protocol::Label>::new(),
        ));
        assert_eq!(app.status, "holding that for you");
    }

    /// Saving the account's name or about text answers with nothing, so the line
    /// has to clear on that answer or it stays for good.
    #[test]
    fn saving_the_profile_clears_its_line() {
        let mut app = App::default();
        app.status = String::from("saving the about text…");
        app.on_reply(joney_protocol::Reply::ok_empty("1"));
        assert!(
            app.status.is_empty(),
            "an empty answer is the answer: {:?}",
            app.status
        );

        // Any other line is not this answer's business.
        let mut app = App::default();
        app.status = String::from("holding that for you");
        app.on_reply(joney_protocol::Reply::ok_empty("2"));
        assert_eq!(app.status, "holding that for you");
    }

    /// A block or unblock answers with the server's list, and the line that said
    /// the change was being made has to stop saying it: blocking from the thread
    /// used to leave "blocking Meera…" on the row for good.
    #[test]
    fn a_block_answer_clears_the_line_that_announced_it() {
        let mut app = App::default();
        app.status = String::from("blocking Meera…");
        app.on_reply(joney_protocol::Reply::ok(
            "1",
            serde_json::json!({ "blocked": ["919800000001@s.whatsapp.net"] }),
        ));
        assert!(
            app.status.is_empty(),
            "the block landed, so the line clears: {:?}",
            app.status
        );

        let mut app = App::default();
        app.status = String::from("unblocking…");
        app.on_reply(joney_protocol::Reply::ok(
            "2",
            serde_json::json!({ "blocked": [] }),
        ));
        assert!(app.status.is_empty(), "and so does an unblock: {:?}", app.status);

        // A line about something else is not this answer's business.
        let mut app = App::default();
        app.status = String::from("holding that for you");
        app.on_reply(joney_protocol::Reply::ok(
            "3",
            serde_json::json!({ "blocked": [] }),
        ));
        assert_eq!(app.status, "holding that for you");
    }

    /// The thread header draws the timer from the chat row, so the answer that
    /// sets a timer has to reach that row too, or the header keeps the old one.
    #[test]
    fn the_answer_that_sets_a_timer_reaches_the_thread_header() {
        let mut app = App::default();
        app.open = Some(crate::app::OpenChat {
            jid: String::from("c@s.whatsapp.net"),
            name: String::from("Aarav"),
            ..Default::default()
        });
        app.pending_timer = Some((
            String::from("c@s.whatsapp.net"),
            String::from("Aarav"),
            String::from("7 days"),
        ));
        assert!(
            !app.open
                .as_ref()
                .expect("open")
                .header_note(0)
                .contains("disappearing"),
            "the chat had no timer before"
        );

        app.on_reply(joney_protocol::Reply::ok(
            "1",
            serde_json::json!({ "chat_jid": "c@s.whatsapp.net", "secs": 604_800 }),
        ));
        let open = app.open.as_ref().expect("open");
        assert_eq!(open.ephemeral_secs, 604_800, "the header holds the new timer");
        assert!(
            open.header_note(0).contains("disappearing 7d"),
            "and says it: {}",
            open.header_note(0)
        );
    }

    /// The line says the timer is set only when the answer names the chat it
    /// was set in, and a refusal leaves the chat with the timer it had.
    #[test]
    fn the_timer_line_waits_for_the_answer() {
        let mut app = App::default();
        app.pending_timer = Some((
            String::from("c@s.whatsapp.net"),
            String::from("Aarav"),
            String::from("24 hours"),
        ));

        // An answer about another chat leaves the wait alone.
        app.on_reply(joney_protocol::Reply::ok(
            "1",
            serde_json::json!({ "chat_jid": "d@s.whatsapp.net", "secs": 86_400 }),
        ));
        assert!(
            app.pending_timer.is_some(),
            "another chat's answer is not this timer's"
        );

        app.on_reply(joney_protocol::Reply::ok(
            "2",
            serde_json::json!({ "chat_jid": "c@s.whatsapp.net", "secs": 86_400 }),
        ));
        assert_eq!(app.status, "Aarav: disappearing messages 24 hours");
        assert!(app.pending_timer.is_none(), "and the wait is over");

        // A refusal says why, and stops waiting.
        app.pending_timer = Some((
            String::from("c@s.whatsapp.net"),
            String::from("Aarav"),
            String::from("7 days"),
        ));
        app.on_reply(joney_protocol::Reply::err(
            "3",
            joney_protocol::ErrorCode::BridgeError,
            "the host said no",
        ));
        assert!(app.pending_timer.is_none(), "a refusal ends the wait");
        assert!(
            app.status.contains("the host said no"),
            "and the line says why: {:?}",
            app.status
        );
    }

    #[test]
    fn the_star_answer_drops_the_row_it_names() {
        let mut app = App::default();
        let mut list = crate::starred::Starred::loading();
        let mut hits = Vec::new();
        for (id, chat) in [("m1", "a@s.whatsapp.net"), ("m2", "b@s.whatsapp.net")] {
            let mut message = joney_protocol::Message::new(id, chat, 1);
            message.text = Some(String::from("words"));
            hits.push(joney_protocol::SearchHit {
                chat_jid: chat.to_string(),
                chat_name: String::from("Aarav"),
                message,
            });
        }
        list.set_hits(hits);
        list.pending = Some(String::from("m1"));
        app.starred = Some(list);

        // An answer about another message leaves this row alone.
        app.on_reply(joney_protocol::Reply::ok(
            "1",
            serde_json::json!({ "message_id": "m2", "starred": false }),
        ));
        assert_eq!(
            app.starred.as_ref().expect("list").hits.len(),
            2,
            "another message's answer is not this row's"
        );

        app.on_reply(joney_protocol::Reply::ok(
            "2",
            serde_json::json!({ "message_id": "m1", "starred": false }),
        ));
        let list = app.starred.as_ref().expect("list");
        assert_eq!(list.hits.len(), 1, "the row the store unstarred is gone");
        assert_eq!(list.hits[0].message.id, "m2");
        assert!(list.pending.is_none(), "and nothing is being waited on");
    }

    /// A list on the screen is a snapshot of messages, and an edit or a delete
    /// makes a line in it no longer true. The row goes and the list asks again,
    /// so the screen never keeps words the message has stopped saying.
    #[test]
    fn an_edited_message_leaves_the_lists_that_were_showing_it() {
        let mut app = App::default();
        let mut hits = Vec::new();
        for (id, chat) in [("m1", "a@s.whatsapp.net"), ("m2", "b@s.whatsapp.net")] {
            let mut message = joney_protocol::Message::new(id, chat, 1);
            message.text = Some(String::from("words"));
            hits.push(joney_protocol::SearchHit {
                chat_jid: chat.to_string(),
                chat_name: String::from("Aarav"),
                message,
            });
        }
        let mut search = crate::search::Search::new(None);
        search.query = String::from("words");
        search.set_hits(hits.clone(), Some(10));
        search.selected = 1;
        app.search = Some(search);
        let mut list = crate::starred::Starred::loading();
        list.set_hits(hits);
        app.starred = Some(list);
        app.drain_pending();

        app.on_event(Event::MessageEdit {
            id: String::from("m2"),
            chat_jid: String::from("b@s.whatsapp.net"),
            text: String::from("other words"),
            edited_at: 2,
        });

        let search = app.search.as_ref().expect("box");
        assert_eq!(search.hits.len(), 1, "the edited row left the box");
        assert_eq!(search.hits[0].message.id, "m1");
        assert_eq!(search.selected, 0, "and the cursor is not past the end");
        assert!(search.waiting, "the box says it is asking again");
        let starred = app.starred.as_ref().expect("list");
        assert_eq!(starred.hits.len(), 1, "the starred row went with it");
        assert_eq!(starred.hits[0].message.id, "m1");
        let queued = app.drain_pending();
        assert!(
            queued
                .iter()
                .any(|command| matches!(command, Command::SearchAll { .. })),
            "the query goes again"
        );
        assert!(
            queued
                .iter()
                .any(|command| matches!(command, Command::StarredList { .. })),
            "and the starred list"
        );

        // A delete is the same rule with nothing left to show.
        app.on_event(Event::MessageDeleted {
            id: String::from("m1"),
            chat_jid: String::from("a@s.whatsapp.net"),
        });
        assert!(
            app.search.as_ref().expect("box").hits.is_empty(),
            "the deleted row goes too"
        );
        assert!(
            app.starred.as_ref().expect("list").hits.is_empty(),
            "and it leaves the starred list"
        );
    }

    /// The actions menu is a list of things to do to one message, built from
    /// that message. A delete or a revoke leaves nothing for those rows to act
    /// on, so the menu closes rather than offering an edit of a message that is
    /// gone.
    #[test]
    fn the_actions_menu_closes_when_its_message_goes() {
        let mut app = App::default();
        app.actions = Some(crate::actions::ActionsMenu::new(
            String::from("m1"),
            String::from("hello"),
            false,
        ));

        // A push about another message leaves it alone.
        app.on_event(Event::MessageDeleted {
            id: String::from("m2"),
            chat_jid: String::from("c@s.whatsapp.net"),
        });
        assert!(
            app.actions.is_some(),
            "another message's delete is not this one"
        );

        app.on_event(Event::MessageDeleted {
            id: String::from("m1"),
            chat_jid: String::from("c@s.whatsapp.net"),
        });
        assert!(app.actions.is_none(), "the menu closes with its message");
        assert_eq!(
            app.status, "that message was deleted",
            "and the status says why it went"
        );

        // A revoke is the same rule: the words are gone, so the rows built from
        // them are not offered any more.
        app.actions = Some(crate::actions::ActionsMenu::new(
            String::from("m1"),
            String::from("hello"),
            false,
        ));
        app.on_event(Event::MessageRevoked {
            id: String::from("m1"),
            chat_jid: String::from("c@s.whatsapp.net"),
        });
        assert!(app.actions.is_none(), "a revoked message closes it too");
        assert_eq!(app.status, "that message was deleted for everyone");
    }

    /// A vote landing on a poll changes the card itself: the mark moves to the
    /// option this account picked, and with no counts known the card grows the
    /// line that says the answer is all a linked device is told. The message is
    /// not the newest one in the thread, which is exactly where a stale height
    /// would push the rows below it off the divider.
    #[test]
    fn a_vote_that_grows_a_poll_card_is_measured_again() {
        let mut app = App::default();
        app.chats = vec![chat("c@s.whatsapp.net", 10)];
        app.open_chat("c@s.whatsapp.net".into(), "Meera".into());
        app.drain_pending();

        let mut question = joney_protocol::Message::new("p1", "c@s.whatsapp.net", 10);
        question.kind = joney_protocol::MessageKind::Poll;
        question.poll = Some(joney_protocol::Poll {
            question: String::from("Where?"),
            options: vec![
                joney_protocol::PollOption {
                    name: String::from("Here"),
                    votes: 0,
                    voters: None,
                },
                joney_protocol::PollOption {
                    name: String::from("There"),
                    votes: 0,
                    voters: None,
                },
            ],
            max_answers: 1,
            my_votes: Vec::new(),
        });
        let mut after = joney_protocol::Message::new("m2", "c@s.whatsapp.net", 20);
        after.text = Some(String::from("after"));
        {
            let open = app.open.as_mut().expect("open");
            open.messages.push(question);
            open.messages.push(after);
        }
        app.index.borrow_mut().sync(
            &app.open.as_ref().expect("open").messages,
            40,
            true,
            None,
        );
        let before = app.index.borrow().total();

        app.on_event(Event::PollVotesChanged {
            chat_jid: String::from("c@s.whatsapp.net"),
            message_id: String::from("p1"),
            my_votes: vec![String::from("Here")],
        });
        app.index.borrow_mut().sync(
            &app.open.as_ref().expect("open").messages,
            40,
            true,
            None,
        );
        assert!(
            app.index.borrow().total() > before,
            "the index measured the card again: {} against {}",
            app.index.borrow().total(),
            before
        );
    }

    /// The forward chooser is a copy of the chat list taken when it opened. A
    /// chat removed on the phone would keep its row and offer a destination that
    /// is not there, and a chat renamed there would keep the old name.
    #[test]
    fn the_forward_chooser_follows_the_chat_list() {
        let mut app = App::default();
        let mut kept = chat("kept@s.whatsapp.net", 5);
        kept.name = String::from("Old name");
        app.forward = Some(crate::forward::ForwardPicker::new(
            vec![chat("gone@s.whatsapp.net", 10), kept.clone()],
            String::from("m1"),
            String::from("hello"),
        ));
        app.forward.as_mut().expect("picker").selected = 1;

        app.on_event(Event::ChatRemoved {
            jid: String::from("gone@s.whatsapp.net"),
        });
        let picker = app.forward.as_ref().expect("picker");
        assert_eq!(picker.chats.len(), 1, "the removed chat's row went");
        assert_eq!(picker.chats[0].jid, "kept@s.whatsapp.net");
        assert_eq!(picker.selected, 0, "and the cursor is not past the end");

        kept.name = String::from("New name");
        app.on_event(Event::ChatUpsert { chat: kept });
        assert_eq!(
            app.forward.as_ref().expect("picker").chats[0].name,
            "New name",
            "the row takes the account's newest name"
        );
    }

    /// A search box is about messages, and it can be about one chat. When that
    /// chat leaves the account the box has nothing to search, and a box that
    /// searched everywhere is showing rows that can no longer be opened.
    #[test]
    fn a_chat_that_goes_takes_its_search_rows_with_it() {
        let make_hit = |id: &str, chat: &str| {
            let mut message = joney_protocol::Message::new(id, chat, 1);
            message.text = Some(String::from("words"));
            joney_protocol::SearchHit {
                chat_jid: chat.to_string(),
                chat_name: String::from("Aarav"),
                message,
            }
        };
        let mut app = App::default();
        let mut scoped = crate::search::Search::new(Some(String::from("gone@s.whatsapp.net")));
        scoped.query = String::from("words");
        scoped.set_hits(vec![make_hit("m1", "gone@s.whatsapp.net")], Some(4));
        app.search = Some(scoped);
        app.on_event(Event::ChatRemoved {
            jid: String::from("gone@s.whatsapp.net"),
        });
        assert!(
            app.search.is_none(),
            "a box scoped to the chat that went closes"
        );

        // Everywhere, the box stays, and only the rows from that chat go.
        let mut everywhere = crate::search::Search::new(None);
        everywhere.query = String::from("words");
        everywhere.set_hits(
            vec![
                make_hit("m1", "gone@s.whatsapp.net"),
                make_hit("m2", "kept@s.whatsapp.net"),
            ],
            Some(4),
        );
        everywhere.selected = 1;
        app.search = Some(everywhere);
        app.on_event(Event::ChatRemoved {
            jid: String::from("gone@s.whatsapp.net"),
        });
        let search = app.search.as_ref().expect("box");
        assert_eq!(search.hits.len(), 1, "the row from the gone chat went");
        assert_eq!(search.hits[0].message.id, "m2");
        assert_eq!(search.selected, 0, "and the cursor is not past the end");
    }

    /// The status line says "sending" until an answer lands. When the bridge
    /// goes down there is nothing left to confirm the send, and a line that
    /// went on saying it was on its way would be claiming something the screen
    /// had just been told is not happening.
    #[test]
    fn a_send_stops_claiming_to_be_on_its_way_when_the_bridge_goes() {
        let mut app = App::default();
        app.status = SENDING_LINE.to_string();
        app.on_event(Event::BridgeState {
            state: joney_protocol::BridgeConnState::Offline,
            detail: Some(String::from("the phone is not reachable")),
        });
        assert!(
            app.status.contains("not confirmed"),
            "the line stops claiming the send is going: {}",
            app.status
        );

        // Reconnecting says so, rather than blaming the account.
        app.status = SENDING_LINE.to_string();
        app.on_event(Event::BridgeState {
            state: joney_protocol::BridgeConnState::Reconnecting,
            detail: None,
        });
        assert!(
            app.status.contains("reconnecting"),
            "a reconnect is not the same as being offline: {}",
            app.status
        );

        // A status that is not about a send is left alone.
        app.status = String::from("marked unread");
        app.on_event(Event::BridgeState {
            state: joney_protocol::BridgeConnState::Offline,
            detail: None,
        });
        assert_eq!(app.status, "marked unread", "other lines are not rewritten");
    }

    #[test]
    fn the_info_card_asks_again_when_its_message_changes() {
        let mut app = App::default();
        app.info = Some(crate::info::InfoCard::loading(
            String::from("c@s.whatsapp.net"),
            String::from("m1"),
        ));

        // A receipt for another message leaves this card alone.
        app.on_event(Event::Receipt {
            message_ids: vec![String::from("m2")],
            chat_jid: String::from("c@s.whatsapp.net"),
            kind: joney_protocol::Ack::Read,
            from_jid: String::from("d@s.whatsapp.net"),
        });
        assert!(
            app.drain_pending().is_empty(),
            "a receipt for a different message is not this card's business"
        );

        // A receipt for the message on the card asks for it again, in the chat
        // it is in.
        app.on_event(Event::Receipt {
            message_ids: vec![String::from("m1")],
            chat_jid: String::from("c@s.whatsapp.net"),
            kind: joney_protocol::Ack::Read,
            from_jid: String::from("d@s.whatsapp.net"),
        });
        let queued = app.drain_pending();
        match queued.as_slice() {
            [Command::MessageInfo {
                chat_jid,
                message_id,
            }] => {
                assert_eq!(chat_jid, "c@s.whatsapp.net", "the chat the message is in");
                assert_eq!(message_id, "m1", "and the message the card shows");
            }
            other => panic!("the card asks for its message again: {other:?}"),
        }
    }

    #[test]
    fn times_follow_the_spec() {
        let now = 1_700_000_000_000;
        assert_eq!(chat_time(0, now), "", "no stamp is no time, not midnight");
        assert!(chat_time(now, now).contains(':'), "today is the clock");

        // Every stamp is built off the local date of `now`, so the ladder is the
        // same in any timezone the test happens to run in.
        let here = chrono::DateTime::from_timestamp_millis(now)
            .expect("a stamp")
            .with_timezone(&chrono::Local);
        let at = |days_ago: i64| {
            (here.date_naive() - chrono::Duration::days(days_ago))
                .and_hms_opt(9, 0, 0)
                .expect("a time")
                .and_local_timezone(chrono::Local)
                .single()
                .expect("one local time")
                .timestamp_millis()
        };
        assert_eq!(chat_time(at(1), now), "Yesterday");
        let three = here.date_naive() - chrono::Duration::days(3);
        assert_eq!(
            chat_time(at(3), now),
            three.format("%a").to_string(),
            "inside the week it is the weekday"
        );
        let earlier = here.date_naive() - chrono::Duration::days(40);
        assert_eq!(
            chat_time(at(40), now),
            earlier.format("%d/%m").to_string(),
            "this year it is the date, and the year is not needed"
        );
        let last_year = here.date_naive() - chrono::Duration::days(400);
        assert_eq!(
            chat_time(at(400), now),
            last_year.format("%d/%m/%y").to_string(),
            "an older year keeps its year"
        );
        // A stamp ahead of now is a wrong clock somewhere, not a day to name.
        let ahead = chat_time(at(-2), now);
        assert!(ahead.contains(':'), "a future stamp shows its clock: {ahead}");
    }

    /// The frame loop sleeps until the app says otherwise, so the app has to say
    /// the soonest of the things that change a frame with nothing arriving: the
    /// next minute for the clock on the status row, a toast's moment, the typing
    /// notice this box sent to somebody else, and a call offer that stops
    /// ringing. Each one is a deadline a frame has to happen for.
    /// A mute lives on the chat row, and the thread header is the other place a
    /// person looks for it. It says so while the mute holds and stops saying so
    /// when it runs out.
    #[test]
    fn the_header_says_a_chat_is_muted_while_the_mute_holds() {
        let now = 1_700_000_000_000;
        let mut open = OpenChat {
            jid: String::from("a@s.whatsapp.net"),
            name: String::from("Meera"),
            muted_until: Some(now + 3_600_000),
            ephemeral_secs: 86_400,
            ..Default::default()
        };
        let note = open.header_note(now);
        assert!(note.contains("muted"), "the header says the chat is quiet: {note}");
        assert!(
            note.contains("disappearing 24h"),
            "and still says the timer, so one does not hide the other: {note}"
        );
        open.muted_until = Some(now - 1);
        let note = open.header_note(now);
        assert!(!note.contains("muted"), "a mute that ended says nothing: {note}");
        assert!(note.contains("disappearing 24h"), "{note}");
    }

    #[test]
    fn the_loop_wakes_for_every_deadline_the_screen_has() {
        let mut app = App::default();
        let clock = app.idle_wait();
        assert!(
            clock <= std::time::Duration::from_secs(60),
            "with nothing pending the loop wakes for the next minute, got {clock:?}"
        );
        assert!(
            clock >= std::time::Duration::from_millis(20),
            "and not so soon that it spins, got {clock:?}"
        );

        // A toast sooner than the minute is what the loop wakes for, and one
        // that has already gone wakes it at once so the frame can drop it.
        app.toast("a note");
        for toast in &mut app.toasts {
            toast.until = std::time::Instant::now() + std::time::Duration::from_secs(1);
        }
        assert!(
            app.idle_wait() <= std::time::Duration::from_secs(1),
            "a toast sooner than the minute wins, got {:?}",
            app.idle_wait()
        );
        for toast in &mut app.toasts {
            toast.until = std::time::Instant::now() - std::time::Duration::from_millis(1);
        }
        assert!(
            app.idle_wait() <= std::time::Duration::from_millis(20),
            "an expired toast wakes the loop at once, got {:?}",
            app.idle_wait()
        );
        app.toasts.clear();

        // A typing notice nine seconds old has a second left on somebody else's
        // screen, and the frame that takes it back has to come then.
        app.typing_at = Some(
            std::time::Instant::now() - std::time::Duration::from_secs(TYPING_NOTICE_SECS - 1),
        );
        assert!(
            app.idle_wait() <= std::time::Duration::from_secs(2),
            "the typing notice is taken back on time, got {:?}",
            app.idle_wait()
        );
        app.typing_at = None;

        // A call that has been ringing for all but a second of its minute.
        app.on_event(joney_protocol::Event::CallOffer {
            call_id: String::from("c1"),
            from_jid: String::from("9199@s.whatsapp.net"),
            group_jid: None,
        });
        if let Some(call) = app.call.as_mut() {
            call.at = std::time::Instant::now() - std::time::Duration::from_secs(CALL_RING_SECS - 1);
        }
        assert!(
            app.idle_wait() <= std::time::Duration::from_secs(2),
            "the call offer is taken off on time, got {:?}",
            app.idle_wait()
        );
    }
}
