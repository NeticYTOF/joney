//! What the interface knows, and what happens when something arrives or
//! somebody does something.
//!
//! There are three places the keys can be: the chat list, the messages, and the
//! box you write in. No letter is ever a command. In the list a letter searches,
//! and everywhere else it goes in the box, which is what people expect of a chat
//! app. Everything a key can do can be clicked as well.
//!
//! Commands for the daemon are put in [`App::out`] and the event loop sends them.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use joney_protocol::{
    Account, Ack, BridgeConnState, Chat, ChatKind, ChatPresenceState, Command, Contact, Event, MediaKind, MediaState, TypingState,
    MediaWant, Message, MessageKind, NoticeLevel, Pairing, PresenceState, Reply, Timestamp,
};
use ratatui::layout::Rect;

use crate::motion::{Clock, Motion, SOFT};
use crate::scenery::World;
use crate::pictures::Pictures;
use crate::popup::{Act, Kind, Popup, Row};
use crate::text::Field;
use crate::themes::{self, Skin, THEMES};

/// How many messages an open chat keeps while it is being read at the bottom.
/// Scrolling back asks for more, a page at a time.
pub const WINDOW: usize = 200;
/// And how many it will hold for somebody who keeps scrolling back.
const MOST: usize = 2000;
const PAGE: u32 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    List,
    /// A message is picked.
    Talk,
    Write,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    All,
    Unread,
    Groups,
    /// One of the account's labels, by id, with the name it is drawn under. The
    /// two travel together so nothing has to look the name up again to draw it.
    Label(String, String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Bad,
}

/// Something on screen that can be clicked.
#[derive(Debug, Clone)]
pub enum Hit {
    Chat(String),
    Filter(Filter),
    Search,
    Write,
    Send,
    Message(String),
    Do(Act),
    PopupRow(usize),
    /// The inside of a popup, where a click means nothing.
    Popup,
    CancelReply,
    Newest,
}

/// How many chat rows have their picture asked for when the list arrives. 5.9
/// asks for the visible rows only, and a page of the list is what is visible.
const AVATARS: usize = 24;

/// The find line under the open chat's header: the query being typed, and what
/// the chat's own index answered.
#[derive(Debug, Clone, Default)]
pub struct Find {
    pub query: crate::text::Field,
    /// The matches, oldest first, as ids.
    pub hits: Vec<String>,
    /// Which of them the thread is on.
    pub at: usize,
    /// Whether enter has been pressed, which is what hands the keys to n and N.
    pub asked: bool,
}

impl Find {
    /// What the header's line says while the find line is open.
    pub fn line(&self) -> String {
        let asked = self.query.text.trim();
        if asked.is_empty() {
            return String::from("find in this chat");
        }
        if !self.asked {
            return format!("find {asked} · enter to look");
        }
        if self.hits.is_empty() {
            return format!("find {asked} · nothing");
        }
        format!("find {asked} · {} of {}", self.at + 1, self.hits.len())
    }
}

#[derive(Debug, Default)]
pub struct OpenChat {
    pub jid: String,
    pub name: String,
    pub kind: ChatKind,
    /// Oldest first.
    pub messages: Vec<Message>,
    pub has_more: bool,
    pub loading: bool,
    pub picked: Option<String>,
    /// Rows up from the newest message.
    pub scroll: Cell<usize>,
    /// The newest message as of the last frame, so that new ones do not push the
    /// page about under somebody reading further up.
    pub tail: RefCell<Option<String>>,
    /// The first message that had not been read when the chat was opened.
    pub fresh: Option<String>,
    unread: usize,
    /// A page of older messages is on its way.
    fetching: bool,
    /// The store has run out, and the phone was asked for more.
    asked_phone: bool,
}

/// Linking this device to a phone.
#[derive(Debug, Clone)]
pub struct Linking {
    pub qr: Option<crate::pictures::Qr>,
    pub until: Option<Instant>,
    pub code: Option<(String, String)>,
    pub problem: Option<String>,
}

pub struct App {
    pub chats: Vec<Chat>,
    pub loaded: bool,
    pub query: Field,
    pub filter: Filter,
    /// The chat the arrow keys are on.
    pub cursor: Option<String>,
    pub open: Option<OpenChat>,
    pub focus: Focus,
    pub composer: Field,
    pub replying: Option<String>,
    pub editing: Option<String>,
    pub popup: Option<Popup>,
    /// The group card for the group being looked at, when it is open.
    pub group: Option<crate::group::GroupCard>,
    /// The starred messages screen, when it is open.
    pub starred: Option<crate::starred::Starred>,
    /// The blocklist, when it is open.
    pub blocked: Option<crate::blocked::Blocked>,
    /// The disappearing timer chooser, when it is open.
    pub disappearing: Option<crate::disappearing::DisappearingPicker>,
    /// The labels card, when it is open.
    pub labels: Option<crate::labels::LabelPicker>,
    /// The chat whose labels were asked for, until the list comes back.
    pub chat_labels: Option<String>,
    /// Whether the other side has been told that a message is being written.
    pub typing_sent: bool,
    /// The number being asked about, until WhatsApp answers.
    pub checking: Option<String>,
    /// Which groups refuse this account's messages, and why: whether posting is
    /// limited to admins, and whether the account is one. Read from `group_info`,
    /// which is the only place the client learns it.
    pub group_rules: std::collections::HashMap<String, (bool, bool)>,
    /// Who the composer has put an `@` in front of, by the name as typed. A
    /// mention only counts while its name is still in the text, so this is
    /// filtered at send time rather than tracked as the text changes.
    pub mentioned: Vec<(String, String)>,
    /// The find line: what is being looked for in the open chat, and what the
    /// chat's own index said it found.
    pub find: Option<Find>,
    /// The accounts card, when it is open. The accounts themselves are in
    /// `accounts`, which is what the daemon's own list fills.
    pub accounts_card: Option<crate::accounts::Accounts>,
    /// The pictures that have been read, by jid. The cache on disk means one
    /// read per chat, not one per frame.
    pub avatars: std::collections::HashMap<String, crate::avatar::Avatar>,
    /// The chats whose picture has been asked for, so it is asked once.
    pub avatar_asked: std::collections::HashSet<String>,
    /// The poll composer, while a poll is being put together.
    pub poll: Option<crate::poll_compose::PollCompose>,
    /// What happened to one message, when that card is open.
    pub info: Option<crate::info::InfoCard>,
    /// The settings card, when it is open.
    pub settings: Option<crate::settings::Settings>,
    /// The diagnostics card, when it is open.
    pub diagnostics: Option<crate::diagnostics::Diagnostics>,
    /// The list of channels this account follows, when it is open.
    pub channels: Option<crate::channel::ChannelList>,
    /// One channel's card, when it is open.
    pub channel: Option<crate::channel::ChannelCard>,
    /// Who this chat is with, when that card is open.
    pub contact: Option<crate::contact::ContactInfo>,
    /// The status composer, when it is open.
    pub status: Option<crate::status::StatusComposer>,
    /// The jump-to-date box, when it is open.
    pub jump: Option<crate::jump::JumpToDate>,
    /// The poll picker, when a poll with more than one answer is open.
    pub poll_vote: Option<crate::poll::PollPicker>,
    /// The new-group card, when it is open.
    pub group_create: Option<crate::groupcreate::GroupCreate>,
    pub accounts: Vec<Account>,
    pub link: BridgeConnState,
    pub link_detail: Option<String>,
    pub linking: Option<Linking>,
    /// A message to land on once the page that holds it arrives.
    pub pending_jump: Option<String>,
    pub toast: Option<(String, Tone, Instant)>,
    pub typing: HashMap<String, (ChatPresenceState, Instant)>,
    pub online: HashMap<String, (bool, Option<Timestamp>)>,
    pub members: HashMap<String, u32>,
    pub failed: HashSet<String>,
    /// Sends on their way, by the id the daemon echoes back.
    pub pending: HashMap<String, String>,
    /// A chat being emptied; the daemon's answer does not say which.
    clearing: Option<String>,
    pub out: Vec<Command>,
    /// Text for the clipboard, for the loop to hand to the terminal.
    pub clip: Option<String>,
    /// A file to open with whatever the system opens it with.
    pub reveal: Option<String>,
    /// The theme or the motion setting was changed and wants saving.
    pub unsaved: bool,
    pub quit: bool,
    pub focused: bool,
    pub theme: usize,
    pub motion: Motion,
    /// The wallpaper's time, and what lives in it.
    pub clock: Clock,
    pub world: RefCell<World>,
    pub pictures: RefCell<Pictures>,
    pub hits: RefCell<Vec<(Rect, Hit)>>,
    pub pointer: Option<(u16, u16)>,
    pub list_top: Cell<usize>,
    /// The chat the list was last scrolled to show.
    pub list_at: RefCell<Option<String>>,
    /// How far the open chat can be scrolled, as of the last frame.
    pub reach: Cell<usize>,
    /// How many rows of it are showing.
    pub page: Cell<usize>,
    /// The picked message has moved and should be brought into view.
    pub seek: Cell<bool>,
    pub bubbles: RefCell<crate::ui::talk::Cache>,
    /// Where the bubbles were drawn last, for what lives in the wallpaper to keep clear of.
    pub words: RefCell<Vec<Rect>>,
    melt: (Skin, u32),
    session: String,
    sent: u64,
}

impl Default for App {
    fn default() -> Self {
        let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        App {
            chats: Vec::new(),
            loaded: false,
            query: Field::default(),
            filter: Filter::All,
            cursor: None,
            open: None,
            focus: Focus::List,
            composer: Field::default(),
            replying: None,
            editing: None,
            popup: None,
            group: None,
            starred: None,
            blocked: None,
            disappearing: None,
            labels: None,
            chat_labels: None,
            typing_sent: false,
            checking: None,
            accounts_card: None,
            group_rules: std::collections::HashMap::new(),
            mentioned: Vec::new(),
            find: None,
            avatars: std::collections::HashMap::new(),
            avatar_asked: std::collections::HashSet::new(),
            poll: None,
            info: None,
            settings: None,
            diagnostics: None,
            channels: None,
            channel: None,
            contact: None,
            status: None,
            jump: None,
            poll_vote: None,
            group_create: None,
            accounts: Vec::new(),
            link: BridgeConnState::Reconnecting,
            link_detail: None,
            linking: None,
            pending_jump: None,
            toast: None,
            typing: HashMap::new(),
            online: HashMap::new(),
            members: HashMap::new(),
            failed: HashSet::new(),
            pending: HashMap::new(),
            clearing: None,
            out: Vec::new(),
            clip: None,
            reveal: None,
            unsaved: false,
            quit: false,
            focused: true,
            theme: 0,
            motion: Motion::default(),
            clock: Clock::default(),
            world: RefCell::default(),
            pictures: RefCell::default(),
            hits: RefCell::default(),
            pointer: None,
            list_top: Cell::new(0),
            list_at: RefCell::default(),
            reach: Cell::new(0),
            page: Cell::new(10),
            seek: Cell::new(false),
            bubbles: RefCell::default(),
            words: RefCell::default(),
            melt: (Skin::of(&THEMES[0]), 0),
            // two runs must never give two messages the same id
            session: format!("{:x}", started.as_millis()),
            sent: 0,
        }
    }
}

/// The answer to a timer change: the chat it was about, and what it holds now.
#[derive(serde::Deserialize)]
struct TimerAnswer {
    chat_jid: String,
    #[allow(dead_code)]
    secs: i64,
}

/// The answer to a blocklist read: the numbers the server says are blocked.
#[derive(serde::Deserialize)]
struct BlocklistAnswer {
    blocked: Vec<String>,
}

impl App {
    /// Ask for the things a fresh screen needs.
    pub fn startup_commands() -> Vec<Command> {
        vec![Command::Subscribe, Command::AccountList, Command::ChatsList { archived: false }, Command::DaemonStatus]
    }

    // -- colours -----------------------------------------------------------

    /// The colours of this moment, which are between two themes for a third of a
    /// second after one is changed.
    pub fn skin(&self) -> Skin {
        let goal = Skin::of(&THEMES[self.theme]);
        if self.melt.1 == 0 { goal } else { self.melt.0.between(goal, self.melted()) }
    }

    /// How much of the current theme has arrived.
    pub fn melted(&self) -> f32 {
        if self.melt.1 == 0 { 1.0 } else { self.motion.spring(&format!("melt{}", self.melt.1), 0.0, 1.0, 11.0) }
    }

    pub fn wear(&mut self, theme: usize) {
        let theme = theme % THEMES.len();
        if theme != self.theme {
            self.melt = (self.skin(), self.melt.1 + 1);
            self.theme = theme;
            self.clock.enter();
        }
    }

    // -- replies -------------------------------------------------------------

    pub fn on_reply(&mut self, reply: Reply) {
        let command = reply.cmd.as_deref().unwrap_or_default().to_owned();
        if !reply.ok {
            let why = reply.error.map_or_else(|| "something went wrong".into(), |e| e.message);
            match command.as_str() {
                "account_login_qr" | "account_login_code" => {
                    if let Some(l) = &mut self.linking {
                        l.problem = Some(why);
                        l.until = None;
                    }
                }
                "load_messages" => {
                    if let Some(open) = &mut self.open {
                        (open.loading, open.fetching) = (false, false);
                    }
                    self.say(&why, Tone::Bad);
                }
                // asked for in the background; nobody is waiting to hear about it
                "presence_subscribe" | "draft_set" | "group_info" | "daemon_status" => {}
                _ => self.say(&why, Tone::Bad),
            }
            return;
        }
        if command == "chat_clear" {
            let cleared = self.clearing.take();
            if let Some(open) = self.open.as_mut().filter(|o| Some(&o.jid) == cleared.as_ref()) {
                open.messages.clear();
                (open.picked, open.has_more) = (None, false);
            }
            if let Some(chat) = self.chats.iter_mut().find(|c| Some(&c.jid) == cleared.as_ref()) {
                (chat.preview, chat.preview_kind) = (None, None);
            }
        }
        let Some(result) = reply.result else { return };
        match command.as_str() {
            "chats_list" => {
                if let Ok(list) = serde_json::from_value::<joney_protocol::ChatList>(result) {
                    self.chats = list.chats;
                    self.loaded = true;
                    self.sort_chats();
                    // 5.9: pictures are fetched per visible row, not for the whole
                    // list. The list draws what it is given, so the first page of
                    // rows is what is asked for.
                    let wanted: Vec<String> =
                        self.chats.iter().take(AVATARS).map(|chat| chat.jid.clone()).collect();
                    for jid in wanted {
                        self.want_avatar(&jid);
                    }
                }
            }
            "load_messages" => {
                if let Ok(page) = serde_json::from_value(result) {
                    self.on_page(page);
                }
            }
            "account_list" => {
                if let Ok(accounts) = serde_json::from_value::<Vec<Account>>(result) {
                    self.accounts = accounts;
                    if !self.accounts.is_empty() && self.accounts.iter().all(|a| a.jid.is_empty()) {
                        self.start_linking();
                    }
                }
            }
            "daemon_status" => {
                if let Ok(status) = serde_json::from_value::<joney_protocol::DaemonStatus>(result)
                    && status.bridge_reachable
                    && self.link == BridgeConnState::Reconnecting
                {
                    self.link = BridgeConnState::Ok;
                }
            }
            "chat_get" => {
                if let Ok(chat) = serde_json::from_value(result) {
                    self.upsert_chat(chat);
                }
            }
            "send_status" => {
                if self.status.is_some() {
                    self.status = None;
                    self.say("Status posted.", Tone::Plain);
                }
            }
            "avatar" => {
                // the daemon writes the picture and answers where; what is kept
                // is the 32 by 32 blob, not the picture (spec 5.9). The answer
                // does not say which chat it is for, so only one is asked at a
                // time and this is that one.
                if let (Some(jid), Some(path)) = (
                    result.get("jid").and_then(serde_json::Value::as_str),
                    result.get("path").and_then(serde_json::Value::as_str),
                ) && let Ok(bytes) = std::fs::read(path)
                    && let Ok(avatar) = crate::avatar::decode(&bytes)
                {
                    crate::avatar::write_cached(&jid, &avatar);
                    self.avatars.insert(jid, avatar);
                }
            }
            "business_profile" => {
                if let Some(card) = &mut self.contact {
                    let on = result.get("is_business").and_then(serde_json::Value::as_bool).unwrap_or(false);
                    let about = result
                        .get("about")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    card.set_business(on, about);
                }
            }
            "contact_info" => {
                if let (Ok(card), Some(here)) = (
                    serde_json::from_value::<joney_protocol::ContactCard>(result),
                    &mut self.contact,
                ) {
                    here.set_contact(card);
                }
            }
            "channel_directory" => {
                if let (Ok(list), Some(card)) = (
                    serde_json::from_value::<joney_protocol::ChannelList>(result),
                    &mut self.channels,
                ) {
                    card.set_channels(list.channels);
                }
            }
            "channel_info" => {
                if let (Ok(info), Some(card)) = (
                    serde_json::from_value::<joney_protocol::ChannelInfo>(result),
                    &mut self.channel,
                ) {
                    card.set_info(info);
                }
            }
            "channel_messages" => {
                if let Ok(page) = serde_json::from_value(result) {
                    self.on_page(page);
                }
            }
            "channel_create" => {
                if self.channels.is_some() {
                    self.out.push(Command::ChannelDirectory { view: None, query: None, cursor: None });
                }
            }
            "privacy_get" | "privacy_set" => {
                if let (Ok(privacy), Some(card)) = (
                    serde_json::from_value::<joney_protocol::PrivacySettings>(result),
                    &mut self.settings,
                ) {
                    card.set_privacy(privacy);
                }
            }
            "status_privacy" => {
                if let (Ok(audience), Some(card)) = (
                    serde_json::from_value::<joney_protocol::StatusAudience>(result),
                    &mut self.status,
                ) {
                    card.set_audience(audience.rule, audience.listed);
                }
            }
            "channel_follow" => {
                // the card draws what the server says about a channel, so the
                // answer is said out loud and the card is asked again
                let on = result.get("following").and_then(serde_json::Value::as_bool).unwrap_or(false);
                self.say(
                    if on { "Following that channel." } else { "No longer following it." },
                    Tone::Plain,
                );
                if let Some(id) = self.channel.as_ref().map(|card| card.id.clone()) {
                    self.out.push(Command::ChannelInfo { id });
                }
            }
            "channel_mute" => {
                let on = result.get("muted").and_then(serde_json::Value::as_bool).unwrap_or(false);
                self.say(if on { "Muted." } else { "Unmuted." }, Tone::Plain);
                if let Some(id) = self.channel.as_ref().map(|card| card.id.clone()) {
                    self.out.push(Command::ChannelInfo { id });
                }
            }
            "group_export_participants" => {
                // spec 10.16: a csv, the path shown, no confirm
                if let Ok(members) =
                    serde_json::from_value::<Vec<joney_protocol::GroupParticipant>>(result)
                {
                    match self.write_members(&members) {
                        Ok(path) => {
                            self.say(format!("Saved {} members to {path}", members.len()), Tone::Plain);
                        }
                        Err(e) => self.say(format!("Couldn't save the members: {e}"), Tone::Bad),
                    }
                }
            }
            "group_invite" => {
                // the card draws the link it was given, and only when it has one
                if let (Some(link), Some(card)) = (
                    result.get("link").and_then(serde_json::Value::as_str),
                    &mut self.group,
                ) {
                    card.set_invite(link.to_string());
                }
            }
            "group_revoke_invite" => {
                // the old link is dead now, so the card asks for the new one and
                // draws that instead of showing a link that no longer works
                self.say("The old link no longer works. Asking for a new one.", Tone::Plain);
                if let Some(jid) = self.group.as_ref().map(|card| card.jid.clone()) {
                    self.out.push(Command::GroupInvite { jid });
                }
            }
            "group_join" => {
                self.say("Joined the group.", Tone::Plain);
                self.out.push(Command::ChatsList { archived: false });
            }
            "group_create" => {
                // the card has done its job; the list comes back with the new group in it
                self.group_create = None;
                self.out.push(Command::ChatsList { archived: false });
                self.say("group made", Tone::Plain);
            }
            "profile_get" => {
                if let (Ok(profile), Some(card)) = (
                    serde_json::from_value::<joney_protocol::AccountProfile>(result),
                    &mut self.settings,
                ) {
                    card.set_profile(profile);
                }
            }
            "daemon_status" => {
                if let (Ok(status), Some(card)) = (
                    serde_json::from_value::<joney_protocol::DaemonStatus>(result),
                    &mut self.diagnostics,
                ) {
                    card.set_status(status);
                }
            }
            "clear_cache" => {
                // the numbers on the card are the ones the cache clear changed
                if self.diagnostics.is_some() {
                    self.out.push(Command::StorageInfo);
                }
            }
            "storage_info" => {
                if let (Ok(storage), Some(card)) = (
                    serde_json::from_value::<joney_protocol::StorageInfo>(result),
                    &mut self.diagnostics,
                ) {
                    card.set_storage(storage);
                }
            }
            "message_info" => {
                if let Some(card) = &mut self.info {
                    match serde_json::from_value::<joney_protocol::MessageInfo>(result) {
                        Ok(info) => card.set_info(info),
                        Err(e) => card.set_error(format!("the server sent message info this app cannot read: {e}")),
                    }
                }
            }
            "labels_list" => {
                if let Ok(labels) = serde_json::from_value::<Vec<joney_protocol::Label>>(result) {
                    let was = match &self.filter {
                        Filter::Label(id, _) => Some(id.clone()),
                        _ => None,
                    };
                    let mut card = crate::labels::LabelPicker::new(labels);
                    card.select_filter(was.as_deref());
                    // a filter whose label is gone goes back to every chat
                    if let Some(id) = &was
                        && !card.labels.iter().any(|label| &label.id == id)
                    {
                        self.filter = Filter::All;
                        card.select_filter(None);
                    }
                    // a chat asked for its labels on the way in: the picker opens
                    // once the list is in
                    let wanted = self.chat_labels.take().and_then(|jid| {
                        self.chat(&jid)
                            .map(|chat| crate::popup::Popup::chat_labels(chat, &card.labels))
                    });
                    self.labels = Some(card);
                    if let Some(popup) = wanted {
                        self.popup = Some(popup);
                    }
                }
            }
            // the server is what assigns a label's id and what removes it, so the
            // list is asked for again rather than edited here
            "label_create" | "label_rename" | "label_delete" => {
                if self.labels.is_some() {
                    self.out.push(Command::LabelsList);
                }
            }
            "disappearing" => {
                // The answer names the chat and the timer it was given: the
                // chooser closes only for the chat it asked about.
                if let (Ok(answer), Some(picker)) = (
                    serde_json::from_value::<TimerAnswer>(result),
                    self.disappearing.as_ref(),
                ) {
                    if picker.chat_jid == answer.chat_jid {
                        self.disappearing = None;
                        self.say("The timer is set.", Tone::Plain);
                    }
                }
            }
            "blocklist_list" => {
                if let Some(card) = &mut self.blocked {
                    match serde_json::from_value::<BlocklistAnswer>(result) {
                        Ok(answer) => card.set_ids(answer.blocked),
                        Err(e) => card.set_error(format!("the server sent a blocklist this app cannot read: {e}")),
                    }
                }
            }
            // The server answers with whether the number is blocked now, not with
            // what the key asked for, so the list is asked again rather than
            // edited here.
            "block" => {
                if self.blocked.is_some() {
                    self.out.push(Command::BlocklistList);
                }
            }
            "starred_list" => {
                if let (Ok(found), Some(list)) = (serde_json::from_value::<joney_protocol::SearchResults>(result), &mut self.starred) {
                    list.set_hits(found.hits);
                }
            }
            "group_requests" => {
                if let (Ok(people), Some(card)) = (serde_json::from_value::<Vec<joney_protocol::GroupParticipant>>(result), &mut self.group) {
                    card.set_requests(people);
                }
            }
            "group_info" => {
                if let Ok(group) = serde_json::from_value::<joney_protocol::GroupInfo>(result) {
                    let count = group.participant_count.max(group.participants.len() as u32);
                    if let Some(card) = &mut self.group
                        && card.jid == group.jid
                    {
                        card.set_info(group.clone());
                    }
                    self.members.insert(group.jid.clone(), count);
                    // an announcement group refuses everybody but its admins, and
                    // that is the one rule the client can see before it types
                    let mine = self.accounts.first().map(|a| a.jid.clone()).unwrap_or_default();
                    let admin = group
                        .participants
                        .iter()
                        .any(|p| p.jid == mine && (p.is_admin || p.is_super_admin));
                    self.group_rules
                        .insert(group.jid.clone(), (group.is_announce, admin));
                    // a group has a picture too, and the card draws it
                    self.want_avatar(&group.jid);
                }
            }
            "contact_list" => {
                if let (Ok(contacts), Some(popup)) = (serde_json::from_value::<Vec<Contact>>(result), &mut self.popup)
                    && popup.kind == Kind::Contacts
                {
                    popup.fill_contacts(contacts);
                }
            }
            "search_in_chat" => {
                if let Ok(found) = serde_json::from_value::<Vec<Message>>(result) {
                    if let Some(popup) = &mut self.popup
                        && popup.kind == Kind::Find
                    {
                        popup.fill_found(&found);
                    }
                    // the find line walks the same hits, in the thread's own
                    // order, and lands on the first of them
                    let hits: Vec<String> = found.iter().rev().map(|m| m.id.clone()).collect();
                    let first = hits.first().cloned();
                    if let Some(find) = &mut self.find {
                        find.hits = hits;
                        find.at = 0;
                    }
                    if let Some(id) = first {
                        self.jump_to(&id);
                    }
                }
            }
            "search_all" => {
                if let Ok(found) = serde_json::from_value::<joney_protocol::SearchResults>(result) {
                    if let Some(popup) = &mut self.popup
                        && popup.kind == Kind::Find
                    {
                        popup.fill_hits(&found.hits);
                    }
                    // the search only covers what has been synced here, so the
                    // number looked at is said rather than left to be guessed
                    self.say(format!("{} messages looked at.", found.searched), Tone::Plain);
                }
            }
            "account_reconnect" => {
                self.say("Asking the daemon to reconnect.", Tone::Plain);
            }
            "account_logout" => {
                self.say("Logged out.", Tone::Plain);
                self.out.push(Command::AccountList);
            }
            "contact_check" => {
                // the bridge hands back the endpoint's own results, which carry
                // one fact: whether WhatsApp has that number
                let on = result.get("is_on_whatsapp").and_then(serde_json::Value::as_bool);
                match (on, self.checking.take()) {
                    (Some(true), Some(phone)) => {
                        self.popup = None;
                        self.open_chat(&format!("{phone}@s.whatsapp.net"), None);
                    }
                    (Some(false), _) => {
                        self.say("That number isn't on WhatsApp.", Tone::Bad);
                    }
                    _ => {
                        self.say("WhatsApp didn't say whether that number is on it.", Tone::Bad);
                    }
                }
            }
            "account_login_qr" | "account_login_code" => {
                if let Ok(pairing) = serde_json::from_value::<Pairing>(result) {
                    self.on_pairing(pairing);
                }
            }
            _ => {}
        }
    }

    /// A page of messages, which may be the newest, an older one, or one that was
    /// asked for by a chat that has since been closed.
    pub fn on_page(&mut self, page: joney_protocol::MessagePage) {
        let Some(open) = &mut self.open else { return };
        if page.messages.iter().any(|m| m.chat_jid != open.jid) {
            return;
        }
        let older = std::mem::take(&mut open.fetching);
        if older || open.loading || !page.from_store {
            open.has_more = page.has_more;
        }
        open.loading = false;
        for message in page.messages {
            match open.messages.iter_mut().find(|m| m.id == message.id) {
                Some(known) => *known = message,
                None => open.messages.push(message),
            }
        }
        open.messages.sort_by_key(|m| m.ts);
        // a jump that was waiting for this page lands now
        if let Some(id) = self.pending_jump.clone()
            && open.messages.iter().any(|m| m.id == id)
        {
            open.picked = Some(id);
            self.pending_jump = None;
        }
        let unread = std::mem::take(&mut open.unread);
        if unread > 0 {
            open.fresh = open.messages.iter().rev().filter(|m| !m.from_me).take(unread).last().map(|m| m.id.clone());
        }
        if open.messages.len() > MOST {
            open.messages.drain(..open.messages.len() - MOST);
            open.has_more = false;
        }
    }

    fn on_pairing(&mut self, pairing: Pairing) {
        let mut paired = false;
        if let Some(linking) = &mut self.linking {
            linking.problem = None;
            match pairing {
                Pairing::Qr { png, expires_in, .. } => match crate::pictures::Qr::read(&png) {
                    Some(qr) => {
                        linking.qr = Some(qr);
                        linking.until = Some(Instant::now() + Duration::from_secs(expires_in.max(5).into()));
                    }
                    None => linking.problem = Some("The code that came back could not be read.".into()),
                },
                Pairing::Code { code, phone } => linking.code = Some((code, phone)),
                Pairing::QrCode { code, expires_in } => match crate::qr::Matrix::encode(&code) {
                    Some(matrix) => {
                        linking.qr = Some(crate::pictures::Qr::from_matrix(&matrix));
                        linking.until = Some(Instant::now() + Duration::from_secs(expires_in.max(5).into()));
                    }
                    None => linking.problem = Some("The code that came back could not be drawn.".into()),
                },
                Pairing::Paired { .. } => paired = true,
            }
        }
        if paired {
            self.linking = None;
            self.say("Linked. Your chats are on their way.", Tone::Plain);
            self.out.push(Command::ChatsList { archived: false });
        }
    }

    pub fn start_linking(&mut self) {
        let Some(account) = self.accounts.first() else {
            self.say("joney has no account to link yet. Is the bridge running?", Tone::Bad);
            return;
        };
        self.out.push(Command::AccountLoginQr { device_id: account.device_id.clone() });
        self.popup = None;
        self.linking = Some(Linking { qr: None, until: None, code: None, problem: None });
    }

    /// Ask for a chat's picture, unless it is already here or already asked for.
    /// The cache on disk is read first, so a picture fetched once is not fetched
    /// again on the next run.
    fn want_avatar(&mut self, jid: &str) {
        if self.avatars.contains_key(jid) || !self.avatar_asked.insert(jid.to_string()) {
            return;
        }
        if let Some(avatar) = crate::avatar::read_cached(jid) {
            self.avatars.insert(jid.to_string(), avatar);
            return;
        }
        self.out.push(Command::Avatar { jid: jid.to_string() });
    }

    /// The members as a csv, in the directory joney was started from. The path is
    /// said out loud because a file nobody can find is not an export.
    fn write_members(
        &self,
        members: &[joney_protocol::GroupParticipant],
    ) -> std::io::Result<String> {
        let jid = self.group.as_ref().map(|card| card.jid.clone()).unwrap_or_default();
        let file = format!("{}-members.csv", crate::ui::bare_jid(&jid));
        let mut text = String::from("name,number,admin\n");
        for member in members {
            let number = joney_protocol::phone_of(&member.jid);
            let admin = if member.is_super_admin {
                "owner"
            } else if member.is_admin {
                "admin"
            } else {
                ""
            };
            let name = member.name.replace('"', "\"\"");
            text.push_str(&format!("\"{name}\",{number},{admin}\n"));
        }
        std::fs::write(&file, text)?;
        Ok(std::path::Path::new(&file)
            .canonicalize()
            .map(|path| path.display().to_string())
            .unwrap_or(file))
    }

    /// Whether the open chat refuses this account's messages: an announcement
    /// group where the account is not an admin. Said rather than guessed, and
    /// said before the words are typed rather than after the send fails.
    pub fn may_not_post(&self) -> bool {
        let Some(open) = &self.open else { return false };
        open.kind == ChatKind::Group
            && self
                .group_rules
                .get(&open.jid)
                .is_some_and(|(announce, mine)| *announce && !*mine)
    }

    /// WhatsApp Web tells the other side that a message is being written, and
    /// its phone shows "typing…" until it is told otherwise. The daemon carries
    /// that as one command each way, so it is said once when the box stops being
    /// empty and once when it is empty again. A phone that goes away mid-word
    /// lets its own twenty seconds run out, which is what the web does too.
    fn typing_state(&mut self) {
        let writing = self.can_write() && !self.composer.text.trim().is_empty();
        if writing == self.typing_sent {
            return;
        }
        self.typing_sent = writing;
        let Some(jid) = self.open.as_ref().map(|open| open.jid.clone()) else { return };
        // a channel is read-only and a status is not a chat: neither has anybody
        // on the other end to tell
        if !self.chat(&jid).is_some_and(|chat| matches!(chat.kind, ChatKind::Dm | ChatKind::Group)) {
            return;
        }
        self.out.push(Command::Typing {
            chat_jid: jid,
            state: if writing { TypingState::Start } else { TypingState::Stop },
        });
    }

    /// Things that happen because time went by.
    pub fn tick(&mut self) {
        let now = Instant::now();
        if self.toast.as_ref().is_some_and(|(_, _, until)| now >= *until) {
            self.toast = None;
        }
        // a phone that goes away while typing never says it stopped
        self.typing.retain(|_, (_, since)| now.duration_since(*since) < Duration::from_secs(20));
        let stale = self.linking.as_ref().is_some_and(|l| l.code.is_none() && l.until.is_some_and(|u| now >= u));
        if stale && let Some(account) = self.accounts.first() {
            self.out.push(Command::AccountLoginQr { device_id: account.device_id.clone() });
            if let Some(l) = &mut self.linking {
                l.until = None;
            }
        }
    }

    // -- pushes ----------------------------------------------------------------

    pub fn on_event(&mut self, event: Event) {
        match event {
            Event::MessageNew { message } => self.on_message(message),
            Event::MessageEdit { id, text, edited_at, .. } => {
                if let Some(m) = self.message_mut(&id) {
                    (m.text, m.edited_at) = (Some(text), Some(edited_at));
                }
            }
            Event::MessageRevoked { id, .. } => {
                if let Some(m) = self.message_mut(&id) {
                    m.kind = MessageKind::Revoked;
                    (m.text, m.media, m.reply_preview) = (None, None, None);
                    m.reactions.clear();
                }
            }
            Event::MessageDeleted { id, .. } => {
                if let Some(open) = &mut self.open {
                    open.messages.retain(|m| m.id != id);
                    self.unpick(&id);
                }
            }
            Event::ReactionChanged { message_id, reactions, .. } => {
                if let Some(m) = self.message_mut(&message_id) {
                    m.reactions = reactions;
                    self.motion.knock(&format!("react:{message_id}"), SOFT);
                }
            }
            Event::Receipt { message_ids, kind, .. } => {
                for id in message_ids {
                    // receipts can come out of order, and a blue tick never goes grey again
                    if let Some(m) = self.message_mut(&id)
                        && rank(kind) > rank(m.ack)
                    {
                        m.ack = kind;
                    }
                }
            }
            Event::ChatUpsert { chat } => self.upsert_chat(chat),
            Event::ChatRemoved { jid } => {
                self.chats.retain(|c| c.jid != jid);
                if self.open.as_ref().is_some_and(|o| o.jid == jid) {
                    self.close_chat();
                }
            }
            Event::ChatFlagChanged { jid, archived, pinned, muted_until, unread, unread_count } => {
                if let Some(chat) = self.chats.iter_mut().find(|c| c.jid == jid) {
                    chat.archived = archived.unwrap_or(chat.archived);
                    chat.pinned = pinned.unwrap_or(chat.pinned);
                    chat.muted_until = muted_until.unwrap_or(chat.muted_until);
                    chat.unread = unread.unwrap_or(chat.unread);
                    chat.unread_count = unread_count.unwrap_or(chat.unread_count);
                }
                self.sort_chats();
            }
            Event::NewsletterUpdate { jid, message_id, reactions: _, views, forwards } => {
                // a channel post's counters arrive one post at a time; a
                // channel-level change asks the card for the channel again
                if let Some(id) = message_id.as_deref()
                    && let Some(open) = &mut self.open
                    && open.jid == jid
                    && let Some(message) = open.messages.iter_mut().find(|m| m.id == id)
                {
                    if views.is_some() {
                        message.views = views;
                    }
                    if forwards.is_some() {
                        message.forwards = forwards;
                    }
                }
                if message_id.is_none()
                    && let Some(id) = self.channel.as_ref().map(|card| card.id.clone())
                    && id == jid
                {
                    self.out.push(Command::ChannelInfo { id });
                }
            }
            Event::PollVotesChanged { chat_jid, message_id, my_votes } => {
                // a vote is the server's to confirm, not the press's: the poll
                // shows what the account answered only once the daemon says so
                if let Some(open) = &mut self.open
                    && open.jid == chat_jid
                    && let Some(message) = open.messages.iter_mut().find(|m| m.id == message_id)
                    && let Some(poll) = &mut message.poll
                {
                    poll.my_votes = my_votes;
                }
            }
            Event::ChatPresence { jid, state } => {
                if state == ChatPresenceState::Paused {
                    self.typing.remove(&jid);
                } else {
                    self.typing.insert(jid, (state, Instant::now()));
                }
            }
            Event::Presence { jid, state, last_seen } => {
                self.online.insert(jid, (state == PresenceState::Available, last_seen));
            }
            Event::SendResult { client_id, ok, message_id, error } => self.on_sent(&client_id, ok, message_id, error),
            Event::Backlog { chat_jid, .. } => {
                // older messages have landed in the store; they are not here until asked for
                if let Some(open) = &mut self.open
                    && open.jid == chat_jid
                {
                    let before = if open.asked_phone { open.messages.first().map(|m| m.id.clone()) } else { None };
                    open.fetching = before.is_some();
                    self.out.push(Command::LoadMessages { chat_jid, before, limit: PAGE });
                }
            }
            Event::MediaProgress { message_id, .. } => {
                if let Some(media) = self.message_mut(&message_id).and_then(|m| m.media.as_mut()) {
                    media.state = MediaState::Downloading;
                }
            }
            Event::MediaReady { message_id, media, .. } => {
                if let Some(m) = self.message_mut(&message_id) {
                    m.media = Some(media);
                }
            }
            Event::BridgeState { state, detail } => {
                let back = state == BridgeConnState::Ok && self.link != BridgeConnState::Ok;
                (self.link, self.link_detail) = (state, detail);
                if back {
                    // whatever was said while the line was down is not sent again
                    self.out.push(Command::ChatsList { archived: false });
                    if let Some(open) = &self.open {
                        self.out.push(Command::LoadMessages { chat_jid: open.jid.clone(), before: None, limit: PAGE });
                    }
                }
            }
            Event::AccountState { account } => {
                if !account.jid.is_empty() && self.linking.take().is_some() {
                    self.say("Linked. Your chats are on their way.", Tone::Plain);
                    self.out.push(Command::ChatsList { archived: false });
                }
                match self.accounts.iter_mut().find(|a| a.device_id == account.device_id) {
                    Some(slot) => *slot = account,
                    None => self.accounts.push(account),
                }
            }
            Event::Notice { level, text } => {
                // the notice does not name the file, so whatever was coming did not
                if text.starts_with("couldn't download") {
                    let coming = self.open.iter_mut().flat_map(|o| &mut o.messages).filter_map(|m| m.media.as_mut());
                    coming.filter(|m| m.state == MediaState::Downloading).for_each(|m| m.state = MediaState::Failed);
                }
                self.say(&text, if level == NoticeLevel::Info { Tone::Plain } else { Tone::Bad });
            }
            _ => {}
        }
    }

    fn on_message(&mut self, message: Message) {
        if let Some(chat) = self.chats.iter_mut().find(|c| c.jid == message.chat_jid) {
            chat.last_message_at = chat.last_message_at.max(message.ts);
            chat.preview = Some(joney_protocol::one_line(&gist(&message), 120));
            chat.preview_kind = Some(preview_kind(message.kind));
        }
        self.sort_chats();
        self.typing.remove(&message.chat_jid);
        let Some(open) = self.open.as_mut().filter(|o| o.jid == message.chat_jid) else { return };
        // the real one takes the place of the one drawn when enter was pressed
        if message.from_me
            && let Some(at) = open.messages.iter().position(|m| self.pending.contains_key(&m.id) && m.text == message.text)
        {
            open.messages.remove(at);
        } else if !open.messages.iter().any(|m| m.id == message.id) {
            self.motion.knock("land", 16.0);
        }
        match open.messages.iter_mut().find(|m| m.id == message.id) {
            Some(known) => *known = message.clone(),
            None => {
                let at = open.messages.partition_point(|m| m.ts <= message.ts);
                open.messages.insert(at, message.clone());
            }
        }
        if open.scroll.get() == 0 && open.messages.len() > WINDOW {
            open.messages.drain(..open.messages.len() - WINDOW);
            open.has_more = true;
        }
        if !message.from_me && self.focused {
            self.out.push(Command::MarkRead { chat_jid: message.chat_jid, up_to_message_id: Some(message.id) });
        }
    }

    fn on_sent(&mut self, client_id: &str, ok: bool, message_id: Option<String>, error: Option<String>) {
        self.pending.remove(client_id);
        if ok {
            let real = message_id.as_deref().is_some_and(|id| self.message(id).is_some());
            if let Some(open) = &mut self.open {
                if real {
                    open.messages.retain(|m| m.id != client_id);
                } else if let Some(m) = open.messages.iter_mut().find(|m| m.id == client_id) {
                    m.ack = Ack::Sent;
                    m.id = message_id.unwrap_or_else(|| client_id.to_owned());
                }
            }
        } else {
            self.failed.insert(client_id.to_owned());
            let why = error.map(|e| format!(" ({e})")).unwrap_or_default();
            self.say(&format!("That message wasn't sent{why}. Click it to try again."), Tone::Bad);
        }
    }

    fn upsert_chat(&mut self, chat: Chat) {
        match self.chats.iter_mut().find(|c| c.jid == chat.jid) {
            Some(known) => {
                let (pinned, muted, draft) = (known.pinned, known.muted_until, known.draft.take());
                *known = chat;
                (known.pinned, known.muted_until, known.draft) = (pinned, muted, draft);
            }
            None => self.chats.push(chat),
        }
        self.sort_chats();
    }

    fn sort_chats(&mut self) {
        self.chats.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.last_message_at.cmp(&a.last_message_at)));
    }

    // -- looking things up -------------------------------------------------------

    pub fn message(&self, id: &str) -> Option<&Message> {
        self.open.as_ref()?.messages.iter().find(|m| m.id == id)
    }

    fn message_mut(&mut self, id: &str) -> Option<&mut Message> {
        self.open.as_mut()?.messages.iter_mut().find(|m| m.id == id)
    }

    pub fn chat(&self, jid: &str) -> Option<&Chat> {
        self.chats.iter().find(|c| c.jid == jid)
    }

    pub fn my_jid(&self) -> &str {
        self.accounts.first().map_or("", |a| a.jid.as_str())
    }

    /// The chats the search box and the chips leave.
    pub fn visible(&self) -> Vec<&Chat> {
        let wanted = self.query.text.trim().to_lowercase();
        self.chats
            .iter()
            .filter(|c| !c.archived || !wanted.is_empty())
            .filter(|c| wanted.is_empty() || c.name.to_lowercase().contains(&wanted))
            .filter(|c| match &self.filter {
                Filter::All => true,
                Filter::Unread => c.unread || self.open.as_ref().is_some_and(|o| o.jid == c.jid),
                Filter::Groups => c.kind == ChatKind::Group,
                Filter::Label(id, _) => c.labels.iter().any(|label| label == id),
            })
            .collect()
    }

    /// Where the arrow keys are in what is showing.
    pub fn cursor_at(&self, visible: &[&Chat]) -> usize {
        self.cursor.as_ref().and_then(|jid| visible.iter().position(|c| c.jid == *jid)).unwrap_or(0)
    }

    pub fn can_write(&self) -> bool {
        if self.may_not_post() {
            return false;
        }
        self.open.as_ref().is_some_and(|o| !matches!(o.kind, ChatKind::Channel | ChatKind::Status))
    }

    pub fn say(&mut self, what: &str, tone: Tone) {
        let stay = if tone == Tone::Bad { 8 } else { 4 };
        self.toast = Some((what.to_owned(), tone, Instant::now() + Duration::from_secs(stay)));
    }

    // -- doing things ------------------------------------------------------------

    pub fn open_chat(&mut self, jid: &str, name: Option<&str>) {
        if self.open.as_ref().is_some_and(|o| o.jid == jid) {
            self.focus = if self.can_write() { Focus::Write } else { Focus::Talk };
            return;
        }
        self.keep_draft();
        let known = self.chat(jid).cloned();
        let name = known.as_ref().map(|c| c.name.clone()).or(name.map(Into::into)).unwrap_or_else(|| jid.to_owned());
        let kind = known.as_ref().map_or_else(|| ChatKind::of_jid(jid), |c| c.kind);
        self.composer = Field::with(known.as_ref().and_then(|c| c.draft.clone()).unwrap_or_default());
        let unread = known.as_ref().and_then(|c| c.unread_count).unwrap_or(0) as usize;
        self.open = Some(OpenChat { jid: jid.to_owned(), name, kind, unread, loading: true, ..Default::default() });
        self.cursor = Some(jid.to_owned());
        self.focus = if self.can_write() { Focus::Write } else { Focus::Talk };
        self.out.push(Command::LoadMessages { chat_jid: jid.to_owned(), before: None, limit: PAGE });
        if known.is_some_and(|c| c.unread || c.unread_count.unwrap_or(0) > 0) {
            self.out.push(Command::MarkRead { chat_jid: jid.to_owned(), up_to_message_id: None });
        }
        // the header carries this chat's picture, so it is asked for as the chat
        // opens rather than when somebody goes looking for the contact card
        self.want_avatar(jid);
        match kind {
            ChatKind::Dm => self.out.push(Command::PresenceSubscribe { jid: jid.to_owned() }),
            ChatKind::Group if !self.members.contains_key(jid) => self.out.push(Command::GroupInfo { jid: jid.to_owned() }),
            _ => {}
        }
    }

    /// Put away what was being written, so it is there next time.
    pub fn keep_draft(&mut self) {
        (self.replying, self.editing) = (None, None);
        let Some(open) = &self.open else { return };
        let text = std::mem::take(&mut self.composer).text;
        let draft = (!text.trim().is_empty()).then_some(text);
        let jid = open.jid.clone();
        if let Some(chat) = self.chats.iter_mut().find(|c| c.jid == jid)
            && chat.draft != draft
        {
            chat.draft = draft.clone();
            self.out.push(Command::DraftSet { chat_jid: jid, text: draft.unwrap_or_default() });
        }
    }

    pub fn close_chat(&mut self) {
        self.keep_draft();
        self.open = None;
        self.focus = Focus::List;
    }

    fn send(&mut self) {
        let text = self.composer.text.trim().to_owned();
        if text.is_empty() || !self.can_write() {
            return;
        }
        if let Some(id) = self.editing.take() {
            let Some(chat_jid) = self.open.as_ref().map(|o| o.jid.clone()) else { return };
            self.composer.clear();
            self.out.push(Command::Edit { chat_jid, message_id: id, text });
            return;
        }
        let reply_to = self.replying.take();
        self.composer.clear();
        self.post(text, reply_to);
    }

    fn post(&mut self, text: String, reply_to: Option<String>) {
        let quoted = reply_to.as_deref().and_then(|id| self.message(id)).map(|m| joney_protocol::one_line(&gist(m), 120));
        let client_id = self.next_id();
        let Some(open) = &mut self.open else { return };
        let mut m = Message::new(client_id.clone(), open.jid.clone(), chrono::Utc::now().timestamp_millis());
        m.from_me = true;
        m.text = Some(text.clone());
        (m.reply_to, m.reply_preview) = (reply_to.clone(), quoted);
        m.ack = Ack::Pending;
        open.messages.push(m);
        open.scroll.set(0);
        open.picked = None;
        self.pending.insert(client_id.clone(), text.clone());
        self.motion.knock("sent", 6.0);
        self.motion.knock("land", 16.0);
        // an @ that is still in the message is a mention; one the person
        // deleted, or typed over, is not
        let mentions: Vec<String> = self
            .mentioned
            .iter()
            .filter(|(name, _)| text.contains(&format!("@{name}")))
            .map(|(_, jid)| jid.clone())
            .collect();
        self.mentioned.clear();
        self.out.push(Command::SendText { chat_jid: open.jid.clone(), text, reply_to, mentions, client_id });
    }

    fn next_id(&mut self) -> String {
        self.sent += 1;
        format!("local-{}-{}", self.session, self.sent)
    }

    fn attach(&mut self, path: &str) {
        let path = path.trim().trim_matches('"').to_owned();
        if !std::path::Path::new(&path).is_file() {
            self.say("There is no file there.", Tone::Bad);
            return;
        }
        let ending = path.rsplit('.').next().unwrap_or_default().to_lowercase();
        let kind = match ending.as_str() {
            "png" | "jpg" | "jpeg" | "webp" => MediaKind::Image,
            "mp4" | "mov" | "mkv" => MediaKind::Video,
            "mp3" | "ogg" | "m4a" | "wav" => MediaKind::Audio,
            _ => MediaKind::Document,
        };
        let caption = std::mem::take(&mut self.composer).text;
        let client_id = self.next_id();
        let reply_to = self.replying.take();
        let Some(open) = &self.open else { return };
        self.out.push(Command::SendMedia {
            chat_jid: open.jid.clone(),
            path,
            kind,
            caption: (!caption.trim().is_empty()).then_some(caption),
            reply_to,
            voice_note: false,
            view_once: false,
            client_id,
        });
        self.say("Sending your file…", Tone::Plain);
    }

    /// Everything a menu row or a button can do.
    /// Send a key to the status composer. It owns the keys while it is open.
    fn status_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut post: Option<Command> = None;

        let mut close = false;
        if let Some(composer) = &mut self.status {
            match key.code {
                KeyCode::Esc => close = true,
                KeyCode::Backspace => composer.backspace(),

                KeyCode::Enter => {
                    if composer.can_post() && !composer.too_long() {
                        // one medium or text, never both: the file decides which
                        let (kind, text, path) = match composer.path.clone() {
                            Some(path) => (joney_protocol::StatusKind::Image, None, Some(path)),
                            None => (
                                joney_protocol::StatusKind::Text,
                                Some(composer.text.clone()),
                                None,
                            ),
                        };
                        post = Some(Command::SendStatus {
                            kind,
                            text,
                            path,
                            background: None,
                            font: None,
                            client_id: format!("status-{}", chrono::Utc::now().timestamp_millis()),
                        });
                    }
                }
                KeyCode::Char(c) => composer.type_char(c),
                _ => {}
            }
        }

        if let Some(command) = post {
            self.out.push(command);
        }
        if close {
            self.status = None;
        }
        true
    }
    /// Send a key to the contact card. It owns the keys while it is open, and its
    /// keys act on the person rather than on a message.
    fn contact_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut close = false;
        let mut block: Option<(String, String)> = None;
        let mut clear: Option<(String, String)> = None;
        let mut copy: Option<String> = None;
        let mut labels = false;
        if let Some(card) = &self.contact {
            let jid = card.jid.clone();
            let name = card.name.clone();
            let number = card.number();
            match key.code {
                KeyCode::Esc | KeyCode::Char('m') => close = true,
                KeyCode::Char('b') => block = Some((jid, name)),
                KeyCode::Char('x') => clear = Some((jid, name)),
                KeyCode::Char('y') => copy = Some(number),
                KeyCode::Char('l') => labels = true,
                _ => {}
            }
        }
        if close {
            self.contact = None;
        }
        if let Some(text) = copy {
            self.act(Act::Copy(text));
        }
        if labels {
            self.contact = None;
            self.act(Act::Labels);
        }
        if let Some((jid, name)) = block {
            self.popup = Some(crate::popup::Popup::confirm(
                &format!("Block {name}?"),
                "They can no longer message you here or on your phone. You can unblock from the blocklist.",
                "Block",
                Command::Block { jid, on: true },
            ));
        }
        if let Some((jid, name)) = clear {
            self.popup = Some(crate::popup::Popup::confirm(
                &format!("Clear {}?", name),
                "Every message in this chat goes from joney. Your phone keeps them.",
                "Clear",
                Command::ChatClear { chat_jid: jid },
            ));
        }
        true
    }
    /// Send a key to the channel list. It owns the keys while it is open.
    fn channels_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut open: Option<(String, String)> = None;
        let mut create: Option<String> = None;
        let mut close = false;
        if let Some(card) = &mut self.channels {
            match key.code {
                KeyCode::Esc => close = true,
                KeyCode::Up => card.up(),
                KeyCode::Down => card.down(),
                KeyCode::Char('n') if card.creating.is_none() => card.start_creating(),
                KeyCode::Backspace => card.backspace_name(),
                KeyCode::Enter => {
                    if let Some(name) = card.name_to_create() {
                        create = Some(name);
                    } else if let Some(channel) = card.chosen() {
                        open = Some((channel.id.clone(), channel.name.clone()));
                    }
                }
                KeyCode::Char(c) => card.type_name(c),
                _ => {}
            }
        }
        if let Some(name) = create {
            self.out.push(Command::ChannelCreate { name, description: None });
        }
        if let Some((id, name)) = open {
            self.channels = None;
            self.open_chat(&id, Some(&name));
        }
        if close {
            self.channels = None;
        }
        true
    }

    /// The find line takes the keys while it is open: a query to type, then n
    /// and N to walk what the chat's index found. Enter goes back to the query.
    fn find_key(&mut self, key: KeyEvent, command: bool) -> bool {
        if self.find.is_none() {
            return false;
        }
        if command {
            return true;
        }
        if key.code == KeyCode::Esc {
            self.find = None;
            return true;
        }
        let asked = self.find.as_ref().is_some_and(|find| find.asked);
        if !asked {
            match key.code {
                KeyCode::Enter => {
                    let query = self
                        .find
                        .as_ref()
                        .map(|find| find.query.text.trim().to_owned())
                        .unwrap_or_default();
                    if query.is_empty() {
                        return true;
                    }
                    if let Some(open) = &self.open {
                        self.out.push(Command::SearchInChat {
                            chat_jid: open.jid.clone(),
                            query,
                            limit: 200,
                        });
                    }
                    if let Some(find) = &mut self.find {
                        find.asked = true;
                    }
                }
                KeyCode::Backspace => {
                    if let Some(find) = &mut self.find {
                        find.query.text.pop();
                    }
                }
                KeyCode::Char(c) => {
                    if let Some(find) = &mut self.find {
                        find.query.put(&c.to_string());
                    }
                }
                _ => {}
            }
            return true;
        }
        match key.code {
            KeyCode::Char('n') => self.step_find(1),
            KeyCode::Char('N') => self.step_find(-1),
            // enter goes back to the query, so a wrong word can be fixed
            KeyCode::Enter => {
                if let Some(find) = &mut self.find {
                    find.asked = false;
                }
            }
            _ => {}
        }
        true
    }

    /// Walk the matches and land on the one chosen, round the end the way the
    /// web does.
    fn step_find(&mut self, by: isize) {
        let Some(find) = &mut self.find else { return };
        if find.hits.is_empty() {
            return;
        }
        let count = find.hits.len() as isize;
        find.at = (find.at as isize + by).rem_euclid(count) as usize;
        let id = find.hits[find.at].clone();
        self.jump_to(&id);
    }

    /// Send a key to the accounts card: the two things the daemon can be asked
    /// for, and nothing for the three it cannot.
    fn accounts_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut send: Option<Command> = None;
        let mut close = false;
        if let Some(card) = &mut self.accounts_card {
            match key.code {
                KeyCode::Esc => close = true,
                KeyCode::Up => card.up(),
                KeyCode::Down => card.down(self.accounts.len()),
                KeyCode::Char('r') => {
                    if let Some(device) = card.chosen(&self.accounts).map(|a| a.device_id.clone()) {
                        send = Some(Command::AccountReconnect { device_id: device });
                    }
                }
                KeyCode::Char('l') => {
                    if let Some(device) = card.ask_logout(&self.accounts) {
                        send = Some(Command::AccountLogout { device_id: device });
                    }
                }
                _ => {}
            }
        }
        if close {
            self.accounts_card = None;
        }
        if let Some(command) = send {
            self.out.push(command);
        }
        true
    }

    /// Send a key to a channel's card. Its own keys follow, unfollow and mute, and
    /// each of them asks once before it sends, the way the card's footer says.
    fn channel_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut send: Option<Command> = None;
        let mut load: Option<String> = None;
        let mut close = false;
        if let Some(card) = &mut self.channel {
            let id = card.id.clone();
            let muted = card.info.as_ref().and_then(|info| info.muted).unwrap_or(false);
            match key.code {
                KeyCode::Esc => close = true,
                // the card's own line says enter loads the last posts, so it does
                KeyCode::Enter => load = Some(id.clone()),
                KeyCode::Char('f') => {
                    if card.ask(crate::channel::Pending::Follow).is_some() {
                        send = Some(Command::ChannelFollow { id, on: true });
                    }
                }
                KeyCode::Char('u') => {
                    if card.ask(crate::channel::Pending::Unfollow).is_some() {
                        send = Some(Command::ChannelFollow { id, on: false });
                    }
                }
                KeyCode::Char('m') => {
                    let pending = if muted { crate::channel::Pending::Unmute } else { crate::channel::Pending::Mute };
                    if card.ask(pending).is_some() {
                        send = Some(Command::ChannelMute { id, on: !muted });
                    }
                }
                _ => {}
            }
        }
        if let Some(id) = load {
            // a channel's posts are asked of the server, not of the store: open the
            // channel as a chat and ask for the last page of it
            self.channel = None;
            self.open_chat(&id, None);
            self.out.push(Command::ChannelMessages { id, before: None, count: None });
        }
        if let Some(command) = send {
            self.out.push(command);
        }
        if close {
            self.channel = None;
        }
        true
    }
    /// Send a key to the settings card. It owns the keys while it is open.
    fn settings_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut change: Option<(&'static str, &'static str)> = None;
        let mut close = false;
        let mut ask: Option<crate::popup::Prompt> = None;
        if let Some(card) = &mut self.settings {
            match key.code {
                KeyCode::Esc => close = true,
                KeyCode::Up => card.up(),
                KeyCode::Down => card.down(),
                KeyCode::Enter => change = card.next_value(),
                KeyCode::Char('n') => ask = Some(crate::popup::Prompt::ProfileName),
                KeyCode::Char('a') => ask = Some(crate::popup::Prompt::ProfileAbout),
                _ => {}
            }
        }
        if let Some(intent) = ask {
            let (title, placeholder) = match &intent {
                crate::popup::Prompt::ProfileName => ("your name", "the name your contacts see"),
                _ => ("your about", "the line under your name"),
            };
            self.popup = Some(crate::popup::Popup::prompt(intent, title, placeholder));
        }
        if let Some((field, value)) = change {
            self.out.push(Command::PrivacySet {
                field: field.to_string(),
                value: value.to_string(),
            });
        }
        if close {
            self.settings = None;
        }
        true
    }

    /// Send a key to the diagnostics card. It reports; x clears the cache, and the
    /// card's own line says it takes a second press.
    fn diagnostics_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut clear = false;
        if let Some(card) = &mut self.diagnostics {
            match key.code {
                KeyCode::Esc => self.diagnostics = None,
                KeyCode::Char('x') => {
                    if card.asking_clear {
                        card.asking_clear = false;
                        clear = true;
                    } else {
                        card.asking_clear = true;
                    }
                }
                _ => {}
            }
        }
        if clear {
            self.out.push(Command::ClearCache);
        }
        true
    }
    /// Send a key to the message info card. It owns the keys while it is open,
    /// and the only one it acts on is esc: the card is a report, not a form.
    fn info_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        if key.code == KeyCode::Esc {
            self.info = None;
        }
        true
    }
    /// Send a key to the poll composer. It owns the keys while it is up: what is
    /// typed is the poll, not the draft, and enter moves to the next step.
    fn poll_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        match key.code {
            KeyCode::Esc => {
                if self.poll.as_mut().is_some_and(|poll| poll.back()) {
                    self.poll = None;
                }
            }
            KeyCode::Backspace => {
                if let Some(poll) = &mut self.poll {
                    poll.backspace();
                }
            }
            KeyCode::Enter => {
                let command = self.poll.as_mut().and_then(|poll| poll.enter());
                if let Some(command) = command {
                    self.poll = None;
                    self.out.push(command);
                }
            }
            KeyCode::Char(c) => {
                if let Some(poll) = &mut self.poll {
                    poll.type_char(c);
                }
            }
            _ => {}
        }
        true
    }
    /// Send a key to the labels card. It owns the keys while it is open.
    fn labels_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut close = false;
        let mut fresh = false;
        let mut rename: Option<(String, String)> = None;
        let mut delete: Option<(String, String)> = None;
        let mut use_filter: Option<Option<(String, String)>> = None;
        if let Some(card) = &mut self.labels {
            match key.code {
                KeyCode::Esc => close = true,
                KeyCode::Up => card.up(),
                KeyCode::Down => card.down(),
                KeyCode::Char('n') => fresh = true,
                KeyCode::Char('r') => {
                    if let Some(label) = card.current() {
                        rename = Some((label.id.clone(), label.name.clone()));
                    }
                }
                KeyCode::Char('d') => {
                    if let Some(label) = card.current() {
                        delete = Some((label.id.clone(), label.name.clone()));
                    }
                }
                KeyCode::Enter => {
                    use_filter = Some(match card.chosen() {
                        Some(id) if id.is_empty() => None,
                        Some(id) => {
                            let name = card.current().map(|label| label.name.clone()).unwrap_or_default();
                            Some((id, name))
                        }
                        None => None,
                    });
                }
                _ => {}
            }
        }
        if close {
            self.labels = None;
        }
        if fresh {
            self.popup = Some(crate::popup::Popup::prompt(
                crate::popup::Prompt::LabelNew,
                "new label",
                "the name",
            ));
        }
        if let Some((id, name)) = rename {
            self.popup = Some(crate::popup::Popup::prompt(
                crate::popup::Prompt::LabelRename(id),
                format!("rename {name}"),
                "the new name",
            ));
        }
        if let Some((id, name)) = delete {
            self.popup = Some(crate::popup::Popup::confirm(
                &format!("Delete {name}?"),
                "The label goes from WhatsApp. The chats in it stay.",
                "Delete",
                Command::LabelDelete { id },
            ));
        }
        if let Some(choice) = use_filter {
            self.filter = match choice {
                Some((id, name)) => Filter::Label(id, name),
                None => Filter::All,
            };
            self.labels = None;
        }
        true
    }
    /// Send a key to the timer chooser. It owns the keys while it is open.
    fn disappearing_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut send: Option<(String, i64)> = None;
        let mut close = false;
        if let Some(picker) = &mut self.disappearing {
            match key.code {
                KeyCode::Esc => close = true,
                KeyCode::Up => picker.prev(),
                KeyCode::Down => picker.next(),
                // the timer is part of the account, so it takes two presses
                KeyCode::Enter => {
                    if picker.asking {
                        let (_, secs) = picker.chosen();
                        send = Some((picker.chat_jid.clone(), secs));
                    } else {
                        picker.asking = true;
                    }
                }
                _ => {}
            }
        }
        if let Some((chat_jid, secs)) = send {
            self.out.push(Command::Disappearing { chat_jid, secs });
        }
        if close {
            self.disappearing = None;
        }
        true
    }
    /// Send a key to the blocklist. It owns the keys while it is open.
    /// Send a key to the new-group card. It owns the keys while it is open.
    fn group_create_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let Some(mut card) = self.group_create.take() else {
            return true;
        };
        match key.code {
            KeyCode::Esc => {}
            KeyCode::Tab => {
                card.tab();
                self.group_create = Some(card);
            }
            KeyCode::Backspace => {
                card.backspace();
                self.group_create = Some(card);
            }
            KeyCode::Enter => {
                if card.can_create() {
                    self.out.push(Command::GroupCreate {
                        name: card.name.trim().to_string(),
                        participants: card.participants(),
                    });
                } else {
                    card.set_error(String::from("a group needs a name and at least one person"));
                    self.group_create = Some(card);
                }
            }
            KeyCode::Char(c) => {
                card.type_char(c);
                self.group_create = Some(card);
            }
            _ => self.group_create = Some(card),
        }
        true
    }
    /// Send a key to the poll picker. It owns the keys while it is open.
    fn poll_vote_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let Some(mut picker) = self.poll_vote.take() else {
            return true;
        };
        match key.code {
            KeyCode::Esc => {}
            KeyCode::Up => {
                picker.prev();
                self.poll_vote = Some(picker);
            }
            KeyCode::Down => {
                picker.next();
                self.poll_vote = Some(picker);
            }
            KeyCode::Char(' ') => {
                let _ = picker.toggle();
                self.poll_vote = Some(picker);
            }
            KeyCode::Enter => {
                let jid = self.open.as_ref().map(|open| open.jid.clone()).unwrap_or_default();
                if !jid.is_empty() {
                    self.out.push(Command::PollVote {
                        chat_jid: jid,
                        message_id: picker.message_id.clone(),
                        options: picker.chosen(),
                    });
                }
            }
            _ => self.poll_vote = Some(picker),
        }
        true
    }
    /// Send a key to the jump-to-date box. It owns the keys while it is open.
    fn jump_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let Some(mut box_) = self.jump.take() else {
            return true;
        };
        let mut land: Option<(String, i64)> = None;
        match key.code {
            KeyCode::Esc => return true,
            KeyCode::Backspace => box_.backspace(),
            KeyCode::Char(c) => box_.type_char(c),
            KeyCode::Enter => match box_.day_end_ms() {
                Ok(end) => {
                    let hit = self.open.as_ref().and_then(|open| {
                        open.messages
                            .iter()
                            .filter(|m| m.ts <= end)
                            .max_by_key(|m| m.ts)
                            .map(|m| (m.id.clone(), m.ts))
                    });
                    match hit {
                        Some((id, ts)) => land = Some((id, ts)),
                        None => box_.error = Some(String::from("nothing that old is loaded here")),
                    }
                }
                Err(said) => box_.error = Some(said),
            },
            _ => {}
        }
        match land {
            Some((id, ts)) => {
                self.act(Act::LandOn { id, ts });
            }
            None => self.jump = Some(box_),
        }
        true
    }
    fn blocked_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut ask = false;
        let mut close = false;
        if let Some(card) = &mut self.blocked {
            match key.code {
                KeyCode::Esc => close = true,
                KeyCode::Up => card.up(),
                KeyCode::Down => card.down(),
                // the first u asks, the second one unblocks
                KeyCode::Char('u') => ask = true,
                _ => {}
            }
        }
        if ask {
            if let Some(jid) = self.blocked.as_mut().and_then(|card| card.ask_unblock()) {
                self.out.push(Command::Block { jid, on: false });
            }
        }
        if close {
            self.blocked = None;
        }
        true
    }
    /// Send a key to the starred list. It owns the keys while it is open.
    fn starred_key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut go: Option<(String, String)> = None;
        let mut unstar: Option<Command> = None;
        let mut close = false;
        if let Some(list) = &mut self.starred {
            match key.code {
                KeyCode::Esc => close = true,
                KeyCode::Up => list.up(),
                KeyCode::Down => list.down(),
                // u takes the star off, which is the key the card's own footer
                // advertises; the row goes when the store says so
                KeyCode::Char('u') => {
                    if let Some(hit) = list.selected_hit() {
                        unstar = Some(Command::Star {
                            chat_jid: hit.chat_jid.clone(),
                            message_id: hit.message.id.clone(),
                            on: false,
                        });
                        list.remove_selected();
                    }
                }
                KeyCode::Enter => {
                    if let Some(hit) = list.selected_hit() {
                        go = Some((hit.chat_jid.clone(), hit.message.id.clone()));
                    }
                }
                _ => {}
            }
        }
        if close {
            self.starred = None;
        }
        if let Some(command) = unstar {
            self.out.push(command);
        }
        if let Some((jid, id)) = go {
            let name = self.starred.as_ref().and_then(|l| l.selected_hit()).map(|h| h.chat_name.clone());
            self.starred = None;
            self.open_chat(&jid, name.as_deref());
            self.pending_jump = Some(id);
        }
        true
    }
    /// Open the group card for a group, and ask for what fills it.
    fn open_group(&mut self, jid: String) {
        self.group = Some(crate::group::GroupCard::loading(jid.clone()));
        self.out.push(Command::GroupInfo { jid: jid.clone() });
        self.out.push(Command::GroupRequests { jid });
    }

    /// Send a key to the group card. The card owns the keys while it is open,
    /// so this always takes the key and the card decides what it means.
    fn group_key(&mut self, key: KeyEvent) -> bool {
        // keys the whole interface owns still work: quit, help, themes
        if key.modifiers.contains(KeyModifiers::CONTROL) || matches!(key.code, KeyCode::F(_)) {
            return false;
        }
        let mut send: Option<Command> = None;
        let mut close = false;
        if let Some(card) = &mut self.group {
            let typing = card.adding.is_some() || card.naming.is_some() || card.topic_edit.is_some();
            if typing {
                match key.code {
                    KeyCode::Esc => {
                        card.adding = None;
                        card.naming = None;
                        card.topic_edit = None;
                    }
                    KeyCode::Backspace => {
                        if card.adding.is_some() {
                            card.backspace_digit();
                        } else if card.naming.is_some() {
                            card.backspace_name();
                        } else {
                            card.backspace_topic();
                        }
                    }
                    KeyCode::Enter => {
                        let jid = card.jid.clone();
                        if card.adding.is_some() {
                            if let Some(participants) = card.numbers_to_add() {
                                let send_invite = card.add_with_invite;
                                send = Some(Command::GroupAdd { jid, participants, send_invite });
                            }
                            card.adding = None;
                        } else if card.naming.is_some() {
                            if let Some(value) = card.name_to_set() {
                                send = Some(Command::GroupSet { jid, field: joney_protocol::GroupField::Name, value });
                            }
                        } else if let Some(value) = card.topic_to_set() {
                            send = Some(Command::GroupSet { jid, field: joney_protocol::GroupField::Topic, value });
                        }
                    }
                    // the add prompt's own line promises v: it sends the invite
                    // instead of adding silently, so it must not type a letter
                    // into the numbers being collected
                    KeyCode::Char('v') if card.adding.is_some() => card.toggle_invite(),
                    KeyCode::Char(c) => {
                        if card.adding.is_some() {
                            card.type_digit(c);
                        } else if card.naming.is_some() {
                            card.type_name_char(c);
                        } else {
                            card.type_topic_char(c);
                        }
                    }
                    _ => {}
                }
                return true;
            }
            match key.code {
                KeyCode::Esc => {
                    // the join-request list closes before the card does
                    if card.requests.is_some() {
                        card.close_requests();
                    } else {
                        close = true;
                    }
                }
                KeyCode::Up => {
                    if card.requests.is_some() {
                        card.request_up();
                    } else {
                        card.up();
                    }
                }
                KeyCode::Down => {
                    if card.requests.is_some() {
                        card.request_down();
                    } else {
                        card.down();
                    }
                }
                // R asks who is waiting to join, and y and x answer them: letting
                // someone in changes the group, so the card asks twice.
                KeyCode::Char('R') => {
                    send = Some(Command::GroupRequests { jid: card.jid.clone() });
                }
                KeyCode::Char('y') => {
                    if let Some((_, who)) = card.ask_request(true) {
                        send = Some(Command::GroupRequest { jid: card.jid.clone(), participant: who, approve: true });
                    }
                }
                KeyCode::Char('x') => {
                    if let Some((_, who)) = card.ask_request(false) {
                        send = Some(Command::GroupRequest { jid: card.jid.clone(), participant: who, approve: false });
                    }
                }
                KeyCode::Char('a') => card.start_adding(),
                // the invite link changes nothing, so it needs no second press
                KeyCode::Char('i') => {
                    send = Some(Command::GroupInvite { jid: card.jid.clone() });
                }
                // a new link stops the old one working for anybody it was sent
                // to, which is the whole point of asking for one
                KeyCode::Char('I') => {
                    send = Some(Command::GroupRevokeInvite { jid: card.jid.clone() });
                }
                // the four rules are the account's, so each one asks twice
                KeyCode::Char('L') => {
                    if let Some(rule) = card.ask_rule(crate::group::Rule::Locked) {
                        send = Some(Command::GroupSet {
                            jid: card.jid.clone(),
                            field: rule.field(),
                            value: rule.value(!card.rule_is_on(rule)),
                        });
                    }
                }
                KeyCode::Char('A') => {
                    if let Some(rule) = card.ask_rule(crate::group::Rule::Announce) {
                        send = Some(Command::GroupSet {
                            jid: card.jid.clone(),
                            field: rule.field(),
                            value: rule.value(!card.rule_is_on(rule)),
                        });
                    }
                }
                KeyCode::Char('J') => {
                    if let Some(rule) = card.ask_rule(crate::group::Rule::JoinApproval) {
                        send = Some(Command::GroupSet {
                            jid: card.jid.clone(),
                            field: rule.field(),
                            value: rule.value(!card.rule_is_on(rule)),
                        });
                    }
                }
                KeyCode::Char('M') => {
                    if let Some(rule) = card.ask_rule(crate::group::Rule::MemberAdd) {
                        send = Some(Command::GroupSet {
                            jid: card.jid.clone(),
                            field: rule.field(),
                            value: rule.value(!card.rule_is_on(rule)),
                        });
                    }
                }
                // "e save the members": the card has no file dialog, so this asks
                // the daemon for the list it can write out
                KeyCode::Char('e') => {
                    send = Some(Command::GroupExportParticipants { jid: card.jid.clone() });
                }
                KeyCode::Char('n') => card.start_naming(),
                KeyCode::Char('t') => card.start_topic(),
                KeyCode::Char('r') => {
                    if let Some((_, who)) = card.ask(crate::group::Change::Remove) {
                        send = Some(Command::GroupRemove { jid: card.jid.clone(), participants: vec![who] });
                    }
                }
                KeyCode::Char('p') => {
                    if let Some((change, who)) = card.ask(crate::group::Change::Promote) {
                        let jid = card.jid.clone();
                        send = Some(match change {
                            crate::group::Change::Demote => Command::GroupDemote { jid, participants: vec![who] },
                            _ => Command::GroupPromote { jid, participants: vec![who] },
                        });
                    }
                }
                KeyCode::Char('l') => {
                    if card.ask_leave() {
                        send = Some(Command::GroupLeave { jid: card.jid.clone() });
                    }
                }
                _ => {}
            }
        }
        if close {
            self.group = None;
        }
        if let Some(command) = send {
            self.out.push(command);
        }
        true
    }
    pub fn act(&mut self, act: Act) {
        let jid = self.open.as_ref().map(|o| o.jid.clone()).unwrap_or_default();
        let popup = self.popup.take();
        match act {
            Act::Nothing => self.popup = popup,
            Act::Close => {}
            Act::Open { jid, name } => {
                self.query.clear();
                self.open_chat(&jid, Some(&name));
            }
            Act::Help => self.popup = Some(Popup::help()),
            Act::Themes => self.popup = Some(Popup::themes(self.theme)),
            Act::Theme(at) => {
                self.wear(at);
                self.unsaved = true;
            }
            Act::NextTheme => {
                self.wear(self.theme + 1);
                self.unsaved = true;
                self.say(&format!("{}: {}", THEMES[self.theme].name, THEMES[self.theme].about), Tone::Plain);
            }
            Act::ToggleMotion => {
                self.motion.on.set(!self.motion.on.get());
                self.unsaved = true;
                self.say(if self.motion.on.get() { "Motion is on." } else { "Motion is off." }, Tone::Plain);
            }
            Act::NewChat => {
                self.popup = Some(Popup::contacts());
                self.out.push(Command::ContactList);
            }
            Act::MainMenu => self.popup = Some(Popup::main_menu(self.motion.on.get())),
            Act::ChatMenu(jid) => {
                if let Some(chat) = self.chat(&jid) {
                    self.popup = Some(Popup::chat_menu(chat));
                }
            }
            Act::MessageMenu(id) => {
                if let Some(m) = self.message(&id) {
                    self.popup = Some(Popup::message_menu(m, self.failed.contains(&id) || m.ack == joney_protocol::Ack::Failed));
                }
            }
            Act::GroupCard(jid) => self.open_group(jid),
            Act::Blocked => {
                self.blocked = Some(crate::blocked::Blocked::loading());
                self.out.push(Command::BlocklistList);
            }
            Act::Disappearing(jid) => {
                if let Some(chat) = self.chat(&jid).cloned() {
                    // A group's row carries the timer the account reports, so a
                    // zero there is off. A one-to-one chat is not told, and the
                    // chooser says so rather than calling it off.
                    let now = (chat.kind == ChatKind::Group).then_some(chat.ephemeral_secs);
                    self.disappearing = Some(crate::disappearing::DisappearingPicker::new(
                        chat.jid.clone(),
                        chat.name.clone(),
                        now,
                    ));
                }
            }
            Act::Status => {
                self.status = Some(crate::status::StatusComposer::new());
                // who sees a status is the phone's to say, so it is asked
                self.out.push(Command::StatusPrivacy);
            }
            Act::StatusAttach => {
                if self.status.is_some() {
                    self.popup = Some(crate::popup::Popup::prompt(
                        crate::popup::Prompt::StatusPhoto,
                        "photo or video",
                        "the path to the file",
                    ));
                }
            }
            Act::ContactInfo(jid) => {
                let name = self.chat(&jid).map(|chat| chat.name.clone()).unwrap_or_else(|| crate::ui::bare_jid(&jid));
                self.contact = Some(crate::contact::ContactInfo::loading(jid.clone(), name));
                self.out.push(Command::ContactInfo { jid: jid.clone() });
                // asked for at the same time, because the card says whether this
                // is a business account and what its about line is
                self.out.push(Command::BusinessProfile { jid: jid.clone() });
                self.want_avatar(&jid);
            }
            Act::Accounts => {
                self.accounts_card = Some(crate::accounts::Accounts::default());
                self.out.push(Command::AccountList);
            }
            Act::Channels => {
                self.channels = Some(crate::channel::ChannelList::loading());
                self.out.push(Command::ChannelDirectory { view: None, query: None, cursor: None });
            }
            Act::ChannelCard(id) => {
                self.channel = Some(crate::channel::ChannelCard::loading(id.clone()));
                self.want_avatar(&id);
                self.out.push(Command::ChannelInfo { id });
            }
            Act::Settings => {
                self.settings = Some(crate::settings::Settings::loading());
                self.out.push(Command::PrivacyGet);
                self.out.push(Command::ProfileGet);
            }
            Act::Diagnostics => {
                self.diagnostics = Some(crate::diagnostics::Diagnostics::loading());
                self.out.push(Command::DaemonStatus);
                self.out.push(Command::StorageInfo);
            }
            Act::MessageInfo(id) => {
                let found = self.message(&id).map(|m| (m.chat_jid.clone(), m.id.clone()));
                if let Some((chat_jid, message_id)) = found {
                    self.info = Some(crate::info::InfoCard::loading(chat_jid.clone(), message_id.clone()));
                    self.out.push(Command::MessageInfo { chat_jid, message_id });
                }
            }
            Act::PollCompose => {
                if let Some(open) = &self.open {
                    // the id ties the poll to this attempt, so a retry is a new
                    // poll rather than the same one twice
                    let client_id = format!("poll-{}", chrono::Utc::now().timestamp_millis());
                    self.poll = Some(crate::poll_compose::PollCompose::new(
                        open.jid.clone(),
                        open.name.clone(),
                        client_id,
                    ));
                }
            }
            Act::ChatLabels(jid) => {
                // a chat's labels are the account's list, so ask for it unless the
                // labels card already holds one
                let known = self
                    .labels
                    .as_ref()
                    .map(|card| card.labels.clone())
                    .filter(|labels| !labels.is_empty());
                match known {
                    Some(labels) => {
                        let popup = self.chat(&jid).map(|chat| Popup::chat_labels(chat, &labels));
                        if popup.is_some() {
                            self.popup = popup;
                        }
                    }
                    None => {
                        self.chat_labels = Some(jid);
                        self.out.push(Command::LabelsList);
                    }
                }
            }
            Act::ToggleLabel { chat_jid, label_id, on } => {
                self.out.push(if on {
                    Command::LabelAdd {
                        chat_jid: chat_jid.clone(),
                        label_id: label_id.clone(),
                    }
                } else {
                    Command::LabelRemove {
                        chat_jid: chat_jid.clone(),
                        label_id: label_id.clone(),
                    }
                });
                // the picker stays open so several can be set in a row; its mark moves
                if let Some(popup) = &mut self.popup
                    && let Some(row) = popup.rows.iter_mut().find(|row| {
                        matches!(&row.act, Act::ToggleLabel { label_id: id, .. } if id == &label_id)
                    })
                {
                    row.detail = if on { String::from("on") } else { String::new() };
                    row.act = Act::ToggleLabel { chat_jid, label_id, on: !on };
                }
            }
            Act::Labels => {
                self.labels = Some(crate::labels::LabelPicker::new(Vec::new()));
                self.out.push(Command::LabelsList);
            }
            Act::Starred => {
                self.starred = Some(crate::starred::Starred::loading());
                self.out.push(Command::StarredList { limit: crate::starred::LIMIT });
            }
            Act::LandOn { id, ts } => {
                // a search hit can be older than the page the chat holds: ask for
                // the page around it rather than paging back from the top
                let here = self.open.as_ref().is_some_and(|open| open.messages.iter().any(|m| m.id == id));
                if here {
                    self.jump_to(&id);
                } else if !jid.is_empty() {
                    self.pending_jump = Some(id);
                    self.out.push(Command::LoadAround { chat_jid: jid, ts, limit: 40 });
                }
            }
            Act::CheckNumber(phone) => {
                self.checking = Some(phone.clone());
                self.out.push(Command::ContactCheck { phone });
            }
            Act::OpenHit { jid, name, id, ts } => {
                self.popup = None;
                self.open_chat(&jid, Some(&name));
                // a hit is usually older than the page a chat opens on, so the
                // page around it is asked for rather than paging back from the top
                if self.open.as_ref().is_some_and(|open| open.messages.iter().any(|m| m.id == id)) {
                    self.jump_to(&id);
                } else {
                    self.pending_jump = Some(id);
                    self.out.push(Command::LoadAround { chat_jid: jid, ts, limit: 40 });
                }
            }
            Act::Unlink => {
                // unlinking is not undoable from here: the confirm says what it costs
                if let Some(account) = self.accounts.first() {
                    self.popup = Some(Popup::confirm(
                        "Unlink this device?",
                        "This terminal forgets the session and has to be paired again. The phone keeps every message.",
                        "Unlink",
                        Command::AccountLogout { device_id: account.device_id.clone() },
                    ));
                }
            }
            Act::Find => {
                // with a chat open the search is that chat's; with none open it
                // is every chat's, as the web's search box is
                self.popup = Some(if self.open.is_some() {
                    Popup::find()
                } else {
                    Popup::find_everywhere()
                });
            }
            Act::JumpDate => self.jump = Some(crate::jump::JumpToDate::new()),
            Act::JoinGroup => {
                self.popup = Some(Popup::prompt(
                    crate::popup::Prompt::JoinLink,
                    "Join a group",
                    "https://chat.whatsapp.com/...",
                ));
            }
            Act::NewGroup => {
                self.group_create = Some(crate::groupcreate::GroupCreate::new());
            }
            Act::PollVoteMenu(id) => {
                let poll = self.message(&id).and_then(|m| m.poll.clone());
                if let Some(poll) = poll {
                    self.poll_vote = Some(crate::poll::PollPicker::new(id, &poll));
                }
            }
            Act::Attach => self.popup = Some(Popup::attach()),
            Act::EmojiMenu(to) => self.popup = Some(Popup::emoji(to)),
            Act::Emoji(emoji) => {
                self.composer.put(&emoji);
                self.focus = Focus::Write;
            }
            Act::React(id, emoji) => {
                let mine = self.my_jid().to_owned();
                let same = self.message(&id).is_some_and(|m| {
                    m.reactions.iter().any(|r| r.emoji == emoji && (r.sender_jid == mine || r.sender_name == "you"))
                });
                self.out.push(if same {
                    Command::Unreact { chat_jid: jid, message_id: id }
                } else {
                    Command::React { chat_jid: jid, message_id: id, emoji }
                });
                self.back_to_box();
            }
            Act::Reply(id) => {
                (self.replying, self.editing) = (Some(id), None);
                self.back_to_box();
            }
            Act::JumpTo(id) => {
                self.popup = None;
                self.jump_to(&id);
            }
            Act::Edit(id) => {
                self.composer = Field::with(self.message(&id).and_then(|m| m.text.clone()).unwrap_or_default());
                (self.editing, self.replying) = (Some(id), None);
                self.back_to_box();
            }
            Act::Copy(text) => {
                self.clip = Some(text);
                self.say("Copied.", Tone::Plain);
            }
            Act::Star(id, on) => {
                if let Some(m) = self.message_mut(&id) {
                    m.starred = on;
                }
                self.out.push(Command::Star { chat_jid: jid, message_id: id, on });
            }
            Act::Forward(id) => self.popup = Some(Popup::forward(&id, &self.chats)),
            Act::ForwardTo { id, to, name } => {
                self.out.push(Command::Forward { chat_jid: jid, message_id: id, to_jid: vec![to] });
                self.say(&format!("Forwarded to {name}."), Tone::Plain);
            }
            Act::Retry(id) => {
                self.failed.remove(&id);
                if let Some(open) = &mut self.open
                    && let Some(at) = open.messages.iter().position(|m| m.id == id)
                {
                    let m = open.messages.remove(at);
                    self.post(m.text.unwrap_or_default(), m.reply_to);
                }
            }
            Act::Media(id) => self.open_media(&id),
            Act::Vote(id, option) => self.out.push(Command::PollVote { chat_jid: jid, message_id: id, options: vec![option] }),
            Act::Pin(jid, on) => self.out.push(Command::Pin { chat_jid: jid, on }),
            Act::MuteMenu(jid) => self.popup = Some(Popup::mute(&jid)),
            Act::Mute(jid, hours) => {
                // no time at all is what takes a mute off
                let until = hours.map(|h| chrono::Utc::now().timestamp_millis() + h * 3_600_000);
                self.out.push(Command::Mute { chat_jid: jid, until });
            }
            Act::Archive(jid, on) => {
                if on && self.open.as_ref().is_some_and(|o| o.jid == jid) {
                    self.close_chat();
                }
                self.out.push(Command::Archive { chat_jid: jid, on });
            }
            Act::Unread(jid, on) => self.out.push(if on {
                Command::MarkUnread { chat_jid: jid }
            } else {
                Command::MarkRead { chat_jid: jid, up_to_message_id: None }
            }),
            Act::Ask { title, note, yes, then } => self.popup = Some(Popup::confirm(&title, &note, &yes, *then)),
            Act::Send(command) => {
                if let Command::ChatClear { chat_jid } = &command {
                    self.clearing = Some(chat_jid.clone());
                }
                self.out.push(command);
            }
            Act::Link => self.start_linking(),
            Act::LinkByPhone => self.popup = Some(Popup::phone()),
            Act::StopLinking => self.linking = None,
            Act::Quit => self.quit = true,
        }
    }

    fn back_to_box(&mut self) {
        if let Some(open) = &mut self.open {
            open.picked = None;
        }
        self.focus = Focus::Write;
    }

    fn unpick(&mut self, id: &str) {
        if let Some(open) = &mut self.open
            && open.picked.as_deref() == Some(id)
        {
            open.picked = None;
            self.focus = Focus::Write;
        }
    }

    fn open_media(&mut self, id: &str) {
        let Some(m) = self.message(id) else { return };
        let (chat_jid, media) = (m.chat_jid.clone(), m.media.clone());
        match media {
            Some(media) if media.state == MediaState::Ready => self.reveal = media.local_path,
            Some(media) if media.state == MediaState::Expired => {
                self.say("WhatsApp doesn't have this file any more.", Tone::Bad);
            }
            Some(_) => {
                if let Some(media) = self.message_mut(id).and_then(|m| m.media.as_mut()) {
                    media.state = MediaState::Downloading;
                }
                self.out.push(Command::DownloadMedia { chat_jid, message_id: id.to_owned(), want: MediaWant::Full });
            }
            None => {}
        }
    }

    pub fn scroll(&mut self, by: i32) {
        let reach = self.reach.get();
        let Some(open) = &mut self.open else { return };
        let to = open.scroll.get().saturating_add_signed(by as isize).min(reach);
        open.scroll.set(to);
        // near the top is soon enough to fetch what is above it
        if by > 0 && to + 6 >= reach {
            self.older();
        }
    }

    fn older(&mut self) {
        let Some(open) = &mut self.open else { return };
        let Some(first) = open.messages.first() else { return };
        if open.fetching || open.loading {
            return;
        }
        if open.has_more {
            open.fetching = true;
            self.out.push(Command::LoadMessages { chat_jid: open.jid.clone(), before: Some(first.id.clone()), limit: PAGE });
        } else if !open.asked_phone && open.messages.len() >= 20 {
            open.asked_phone = true;
            self.out.push(Command::LoadOlder { chat_jid: open.jid.clone(), count: PAGE });
            self.say("Asking your phone for older messages…", Tone::Plain);
        }
    }

    // -- keys --------------------------------------------------------------------

    pub fn key(&mut self, key: KeyEvent) {
        self.key_inner(key);
        // the box is emptied by sending, by esc and by backspacing, so the
        // presence is worked out after every key rather than in each of them
        self.typing_state();
    }

    fn key_inner(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        // altgr arrives as ctrl and alt together, and what it types is text
        let command = ctrl && !alt;
        // a popup is the topmost thing on screen, so it takes the keys before any
        // card does - a prompt opened from a card would otherwise type into the
        // card underneath it. The four global keys still win, as they do below.
        if self.popup.is_some() {
            match key.code {
                KeyCode::Char('q') if command => {
                    self.quit = true;
                    return;
                }
                KeyCode::F(1) => return self.act(Act::Help),
                KeyCode::F(3) => return self.act(Act::Themes),
                KeyCode::F(2) => return self.act(Act::NextTheme),
                _ => {}
            }
            return self.popup_key(key, command);
        }
        // the group card owns every key while it is open
        if self.find.is_some() && self.find_key(key, command) {
            return;
        }
        if self.group.is_some() && self.group_key(key) {
            return;
        }
        if self.accounts_card.is_some() && self.accounts_key(key) {
            return;
        }
        if self.starred.is_some() && self.starred_key(key) {
            return;
        }
        if self.blocked.is_some() && self.blocked_key(key) {
            return;
        }
        if self.disappearing.is_some() && self.disappearing_key(key) {
            return;
        }
        if self.labels.is_some() && self.labels_key(key) {
            return;
        }
        if self.poll.is_some() && self.poll_key(key) {
            return;
        }
        if self.info.is_some() && self.info_key(key) {
            return;
        }
        if self.contact.is_some() && self.contact_key(key) {
            return;
        }
        if self.status.is_some() && self.status_key(key) {
            return;
        }
        if self.channels.is_some() && self.channels_key(key) {
            return;
        }
        if self.channel.is_some() && self.channel_key(key) {
            return;
        }
        if self.group_create.is_some() && self.group_create_key(key) {
            return;
        }
        if self.poll_vote.is_some() && self.poll_vote_key(key) {
            return;
        }
        if self.jump.is_some() && self.jump_key(key) {
            return;
        }
        if self.settings.is_some() && self.settings_key(key) {
            return;
        }
        if self.diagnostics.is_some() && self.diagnostics_key(key) {
            return;
        }
        match key.code {
            KeyCode::Char('q') if command => return self.quit = true,
            KeyCode::F(2) if self.popup.is_none() => return self.act(Act::NextTheme),
            KeyCode::F(1) => return self.act(Act::Help),
            KeyCode::F(3) => return self.act(Act::Themes),
            _ => {}
        }
        if self.popup.is_some() {
            return self.popup_key(key, command);
        }
        if self.linking.is_some() {
            return match key.code {
                KeyCode::Esc => self.act(Act::StopLinking),
                KeyCode::Enter => self.act(Act::LinkByPhone),
                _ => {}
            };
        }
        match key.code {
            KeyCode::Char('x') if command => return self.act(Act::Blocked),
            KeyCode::Char('k') if command => return self.focus = Focus::List,
            KeyCode::Char('n') if command => return self.act(Act::NewChat),
            // with a chat open this searches that chat and with none open it
            // searches every chat, which is what the web's one search box does
            // the web's second search: every chat, from inside one as well as
            // from the list. A terminal that cannot say shift with a control key
            // sends plain ctrl-f, which is why that one still works on its own.
            KeyCode::Char('f' | 'F')
                if command && key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                return self.act(Act::Find);
            }
            KeyCode::Char('f') if command => {
                // in a chat the search is the find line, under the header; with
                // no chat open it is the card that searches every chat
                return if self.open.is_some() {
                    self.find = Some(Find::default());
                    self.focus = Focus::Talk;
                } else {
                    self.act(Act::Find)
                };
            }
            KeyCode::Char('p') if command && self.can_write() => return self.act(Act::PollCompose),
            KeyCode::Char('j') if command && self.open.is_some() => {
                return self.act(Act::JumpDate);
            }
            // the status box advertises ctrl-a for a photo, so ctrl-a is what it gets
            KeyCode::Char('a') if command && self.status.is_some() => {
                return self.act(Act::StatusAttach);
            }
            KeyCode::Char('e') if command && self.can_write() => return self.act(Act::EmojiMenu(None)),
            KeyCode::Char('o') if command && self.can_write() => return self.act(Act::Attach),
            KeyCode::Up | KeyCode::Down if alt => {
                self.step_chat(if key.code == KeyCode::Up { -1 } else { 1 });
                if let Some(jid) = self.cursor.clone() {
                    self.open_chat(&jid, None);
                }
                return;
            }
            KeyCode::PageUp => return self.scroll(self.page.get() as i32 - 2),
            KeyCode::PageDown => return self.scroll(2 - self.page.get() as i32),
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = match self.focus {
                    Focus::List if self.open.is_some() => Focus::Write,
                    _ => Focus::List,
                };
                return;
            }
            _ => {}
        }
        match self.focus {
            Focus::List => self.list_key(key, command),
            Focus::Talk => self.talk_key(key, command),
            Focus::Write => self.write_key(key, command),
        }
    }

    fn step_chat(&mut self, by: isize) {
        let visible = self.visible();
        if visible.is_empty() {
            return;
        }
        let at = match &self.cursor {
            Some(_) => self.cursor_at(&visible).saturating_add_signed(by).min(visible.len() - 1),
            None => 0,
        };
        self.cursor = Some(visible[at].jid.clone());
    }

    fn list_key(&mut self, key: KeyEvent, command: bool) {
        match key.code {
            KeyCode::Down => self.step_chat(1),
            KeyCode::Up => self.step_chat(-1),
            KeyCode::Enter => {
                let visible = self.visible();
                if let Some(jid) = visible.get(self.cursor_at(&visible)).map(|c| c.jid.clone()) {
                    self.query.clear();
                    self.open_chat(&jid, None);
                }
            }
            KeyCode::Esc if !self.query.text.is_empty() => self.query.clear(),
            KeyCode::Esc if self.filter != Filter::All => self.filter = Filter::All,
            KeyCode::Esc if self.open.is_some() => self.focus = Focus::Write,
            KeyCode::Right if self.query.text.is_empty() && self.open.is_some() => self.focus = Focus::Write,
            KeyCode::Char('c') if command => self.quit = true,
            _ => {
                if edit(&mut self.query, key, command) {
                    // the best match is the one enter should open
                    self.cursor = self.visible().first().map(|c| c.jid.clone());
                }
            }
        }
    }

    /// Go to the message the picked message answers.
    fn jump_to_quoted(&mut self) {
        let Some(open) = &self.open else { return };
        let Some(id) = open.picked.clone() else { return };
        let Some(m) = open.messages.iter().find(|m| m.id == id) else { return };
        let Some(target) = m.reply_to.clone() else {
            self.say("that message answers nothing", Tone::Plain);
            return;
        };
        self.jump_to(&target);
    }

    /// Put a message where the eye is. One that is not on this page yet is
    /// remembered, and older pages are asked for until it lands.
    pub fn jump_to(&mut self, id: &str) {
        let here = self.open.as_ref().is_some_and(|open| open.messages.iter().any(|m| m.id == id));
        if here {
            if let Some(open) = &mut self.open {
                open.picked = Some(id.to_string());
            }
            self.focus = Focus::Talk;
            self.seek.set(true);
            return;
        }
        self.pending_jump = Some(id.to_string());
        self.older();
    }

    fn talk_key(&mut self, key: KeyEvent, command: bool) {
        let picked = self.open.as_ref().and_then(|o| o.picked.clone());
        match key.code {
            KeyCode::Char('g') if picked.is_some() => self.jump_to_quoted(),
            KeyCode::Up => self.pick(-1),
            KeyCode::Down => self.pick(1),
            KeyCode::Esc if self.can_write() => self.back_to_box(),
            KeyCode::Esc => self.close_chat(),
            KeyCode::Enter => {
                if let Some(id) = picked {
                    self.act(Act::MessageMenu(id));
                }
            }
            KeyCode::Char('c') if command => match picked.and_then(|id| self.message(&id)?.text.clone()) {
                Some(text) => self.act(Act::Copy(text)),
                None => self.quit = true,
            },
            // anybody who starts typing means to write
            KeyCode::Char(_) if self.can_write() => {
                self.back_to_box();
                self.write_key(key, command);
            }
            _ => {}
        }
    }

    /// Walk the messages. Going down past the newest is going back to the box.
    fn pick(&mut self, by: isize) {
        let writes = self.can_write();
        let Some(open) = &mut self.open else { return };
        let Some(last) = open.messages.len().checked_sub(1) else { return };
        let at = open.picked.as_ref().and_then(|id| open.messages.iter().position(|m| m.id == *id));
        let to = match at {
            None => last,
            Some(at) if by > 0 && at == last => {
                if writes {
                    self.back_to_box();
                }
                return;
            }
            Some(at) => at.saturating_add_signed(by),
        };
        open.picked = Some(open.messages[to].id.clone());
        self.focus = Focus::Talk;
        self.seek.set(true);
        if to < 4 {
            self.older();
        }
    }

    fn write_key(&mut self, key: KeyEvent, command: bool) {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Enter if shift || key.modifiers.contains(KeyModifiers::ALT) => self.composer.put("\n"),
            KeyCode::Char('j') if command => self.composer.put("\n"),
            KeyCode::Enter => self.send(),
            KeyCode::Up if self.composer.text.is_empty() => self.pick(-1),
            KeyCode::Up => {
                // a line up in a message of several lines
                let line = self.composer.text[..self.composer.at].rfind('\n');
                self.composer.at = line.unwrap_or(0);
            }
            KeyCode::Down => {
                let rest = &self.composer.text[self.composer.at..];
                self.composer.at += rest.find('\n').map_or(rest.len(), |i| i + 1);
            }
            KeyCode::Esc if self.editing.is_some() => {
                self.editing = None;
                self.composer.clear();
            }
            KeyCode::Esc if self.replying.is_some() => self.replying = None,
            KeyCode::Esc => self.focus = Focus::List,
            KeyCode::Char('c') if command => {
                if self.composer.text.is_empty() {
                    self.quit = true;
                } else {
                    self.say("Ctrl+Q closes joney.", Tone::Plain);
                }
            }
            _ => {
                edit(&mut self.composer, key, command);
            }
        }
    }

    fn popup_key(&mut self, key: KeyEvent, command: bool) {
        // enter goes to every chat marked for a forward, when there are any, and
        // to the row under the cursor when there are none
        if key.code == KeyCode::Enter {
            let marked = self.popup.as_mut().and_then(Popup::take_forward);
            if let Some((id, to)) = marked {
                self.popup = None;
                if let Some(jid) = self.open.as_ref().map(|open| open.jid.clone()) {
                    self.say(&format!("Forwarded to {} chats.", to.len()), Tone::Plain);
                    self.out.push(Command::Forward { chat_jid: jid, message_id: id, to_jid: to });
                }
                return;
            }
        }
        let Some(popup) = &mut self.popup else { return };
        let across = if popup.is_grid() { crate::popup::ACROSS as isize } else { 1 };
        match key.code {
            KeyCode::Esc => return self.cancel_popup(),
            KeyCode::Char('c') if command => return self.cancel_popup(),
            KeyCode::Up => popup.step(-across),
            KeyCode::Down => popup.step(across),
            KeyCode::Left if popup.is_grid() || popup.kind == Kind::Confirm => popup.step(-1),
            KeyCode::Right | KeyCode::Tab if popup.is_grid() || popup.kind == Kind::Confirm => popup.step(1),
            KeyCode::Char(' ') if popup.kind == Kind::Forward => popup.mark(),
            KeyCode::PageUp => popup.step(-8 * across),
            KeyCode::PageDown => popup.step(8 * across),
            // a search over every chat is drawn in groups, so a key walks them
            KeyCode::Char('g') if command && popup.kind == Kind::Find => popup.next_group(1),
            KeyCode::Tab if popup.kind == Kind::Find => popup.next_group(1),
            KeyCode::BackTab if popup.kind == Kind::Find => popup.next_group(-1),
            KeyCode::F(2) => popup.step(1),
            KeyCode::Enter => return self.choose(),
            _ => {
                if let Some(field) = &mut popup.field
                    && edit(field, key, command)
                {
                    popup.at = 0;
                }
            }
        }
        self.preview_theme();
    }

    /// The theme under the cursor is tried on while the list is open.
    fn preview_theme(&mut self) {
        if let Some(popup) = &self.popup
            && let Kind::Themes { .. } = popup.kind
            && let Some(Row { act: Act::Theme(at), .. }) = popup.chosen()
        {
            let at = *at;
            self.wear(at);
        }
    }

    fn cancel_popup(&mut self) {
        if let Some(Popup { kind: Kind::Themes { was }, .. }) = self.popup.take() {
            self.wear(was);
        }
    }

    fn choose(&mut self) {
        let Some(popup) = &self.popup else { return };
        let typed = popup.field.as_ref().map(|f| f.text.trim().to_owned()).unwrap_or_default();
        match popup.kind {
            Kind::Attach => {
                self.popup = None;
                if !typed.is_empty() {
                    self.attach(&typed);
                }
            }
            Kind::Prompt => {
                let intent = popup.intent.clone();
                self.popup = None;
                if typed.is_empty() {
                    return;
                }
                match intent {
                    Some(crate::popup::Prompt::ProfileName) => {
                        self.out.push(Command::ProfileSet {
                            field: joney_protocol::ProfileField::Pushname,
                            value: typed.clone(),
                        });
                    }
                    Some(crate::popup::Prompt::ProfileAbout) => {
                        self.out.push(Command::ProfileSet {
                            field: joney_protocol::ProfileField::About,
                            value: typed.clone(),
                        });
                    }
                    Some(crate::popup::Prompt::StatusPhoto) => {
                        if let Some(composer) = &mut self.status {
                            composer.attach(std::path::PathBuf::from(typed.clone()));
                        }
                    }
                    Some(crate::popup::Prompt::LabelNew) => {
                        self.out.push(Command::LabelCreate { name: typed.clone(), color: None });
                    }
                    Some(crate::popup::Prompt::LabelRename(id)) => {
                        self.out.push(Command::LabelRename { id, name: typed.clone(), color: None });
                    }
                    Some(crate::popup::Prompt::JoinLink) => {
                        // a group is joined by its own link and by nothing else,
                        // so anything else is said to be what it is rather than
                        // sent and refused by WhatsApp
                        if typed.contains("chat.whatsapp.com/") {
                            self.out.push(Command::GroupJoin { link: typed.clone() });
                        } else {
                            self.say("That isn't a group invite link.", Tone::Bad);
                        }
                    }
                    None => {}
                }
            }
            Kind::Phone => {
                let phone: String = typed.chars().filter(char::is_ascii_digit).collect();
                if phone.len() < 8 {
                    self.say("Type the whole number with its country code, like 919876543210.", Tone::Bad);
                } else if let Some(account) = self.accounts.first() {
                    self.out.push(Command::AccountLoginCode { device_id: account.device_id.clone(), phone });
                    self.popup = None;
                }
            }
            Kind::Find if popup.asked != typed && !typed.is_empty() => {
                match &self.open {
                    Some(open) => {
                        let chat_jid = open.jid.clone();
                        self.out.push(Command::SearchInChat { chat_jid, query: typed.clone(), limit: 50 });
                    }
                    None => {
                        self.out.push(Command::SearchAll { query: typed.clone(), chats: 50 });
                    }
                }
                if let Some(popup) = &mut self.popup {
                    popup.searching(typed);
                }
            }
            _ => {
                if let Some(act) = popup.chosen().map(|r| r.act.clone()) {
                    self.act(act);
                }
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if let Some(popup) = &mut self.popup {
            if let Some(field) = &mut popup.field {
                field.put(&text.replace('\n', " "));
            }
        } else if self.focus == Focus::List {
            self.query.put(&text.replace('\n', " "));
        } else if self.can_write() {
            self.back_to_box();
            self.composer.put(&text);
        }
    }

    // -- the pointer ---------------------------------------------------------------

    /// What is under a point, the last thing drawn there first.
    pub fn under(&self, x: u16, y: u16) -> Option<Hit> {
        self.hits.borrow().iter().rev().find(|(r, _)| r.contains((x, y).into())).map(|(_, h)| h.clone())
    }

    pub fn mouse(&mut self, mouse: MouseEvent) {
        let (x, y) = (mouse.column, mouse.row);
        self.pointer = Some((x, y));
        let hit = self.under(x, y);
        match mouse.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = mouse.kind == MouseEventKind::ScrollUp;
                if let Some(popup) = &mut self.popup {
                    popup.step(if up { -1 } else { 1 });
                    self.preview_theme();
                } else if matches!(hit, Some(Hit::Chat(_) | Hit::Search | Hit::Filter(_))) {
                    let most = self.visible().len().saturating_sub(1);
                    let top = self.list_top.get();
                    self.list_top.set(if up { top.saturating_sub(1) } else { (top + 1).min(most) });
                } else {
                    self.scroll(if up { 3 } else { -3 });
                }
            }
            MouseEventKind::Down(button) => self.click(hit, button),
            _ => {}
        }
    }

    fn click(&mut self, hit: Option<Hit>, button: MouseButton) {
        let menu = button == MouseButton::Right;
        if self.popup.is_some() {
            match hit {
                Some(Hit::PopupRow(at)) => {
                    if let Some(popup) = &mut self.popup {
                        popup.at = at;
                    }
                    self.choose();
                }
                Some(Hit::Popup) => {}
                _ => self.cancel_popup(),
            }
            return;
        }
        match hit {
            Some(Hit::Chat(jid)) if menu => {
                self.cursor = Some(jid.clone());
                self.act(Act::ChatMenu(jid));
            }
            Some(Hit::Chat(jid)) => self.open_chat(&jid, None),
            Some(Hit::Filter(filter)) => self.filter = filter,
            Some(Hit::Search) => self.focus = Focus::List,
            Some(Hit::Write) => self.back_to_box(),
            Some(Hit::Send) => self.send(),
            Some(Hit::CancelReply) => {
                if self.editing.take().is_some() {
                    self.composer.clear();
                }
                self.replying = None;
            }
            Some(Hit::Message(id)) => {
                if let Some(open) = &mut self.open {
                    open.picked = Some(id.clone());
                }
                self.focus = Focus::Talk;
                let waiting = self.message(&id).and_then(|m| m.media.as_ref()).is_some_and(|m| matches!(m.state, MediaState::Remote | MediaState::Failed));
                self.act(if waiting && !menu { Act::Media(id) } else { Act::MessageMenu(id) });
            }
            Some(Hit::Do(act)) => self.act(act),
            Some(Hit::Newest) => {
                if let Some(open) = &mut self.open {
                    open.scroll.set(0);
                }
            }
            _ => {}
        }
        if let Some(popup) = self.popup.as_mut().filter(|p| p.kind == Kind::Menu) {
            popup.near = self.pointer;
        }
    }

    /// The window was looked at again, or was left.
    pub fn focus_changed(&mut self, focused: bool) {
        self.focused = focused;
        if !focused {
            self.pointer = None;
            return;
        }
        // what arrived in the open chat meanwhile has now been seen
        if let Some(jid) = self.open.as_ref().map(|o| o.jid.clone())
            && self.chat(&jid).is_some_and(|c| c.unread)
        {
            self.out.push(Command::MarkRead { chat_jid: jid, up_to_message_id: None });
        }
    }

    // -- settings ------------------------------------------------------------------

    pub fn settings(&self) -> String {
        serde_json::json!({ "theme": THEMES[self.theme].name, "motion": self.motion.on.get() }).to_string()
    }

    /// Take what was saved. Anything missing or strange is left as it was.
    pub fn apply_settings(&mut self, saved: &str) {
        let Ok(saved) = serde_json::from_str::<serde_json::Value>(saved) else { return };
        if let Some(theme) = saved["theme"].as_str().and_then(themes::find) {
            self.theme = theme;
        }
        if let Some(on) = saved["motion"].as_bool() {
            self.motion.on.set(on);
        }
    }
}

/// A key that changes a line of text. True when it did.
fn edit(field: &mut Field, key: KeyEvent, command: bool) -> bool {
    match key.code {
        KeyCode::Backspace if command => field.rub_word(),
        // what some terminals send for ctrl+backspace
        KeyCode::Char('w' | 'h') if command => field.rub_word(),
        KeyCode::Char('u') if command => field.clear(),
        KeyCode::Char('a') if command => field.home(),
        KeyCode::Char(_) if command => return false,
        KeyCode::Char(c) => field.put(c.encode_utf8(&mut [0; 4])),
        KeyCode::Backspace => field.backspace(),
        KeyCode::Delete => field.delete(),
        KeyCode::Left => {
            field.left();
            return false;
        }
        KeyCode::Right => {
            field.right();
            return false;
        }
        KeyCode::Home => {
            field.home();
            return false;
        }
        KeyCode::End => {
            field.end();
            return false;
        }
        _ => return false,
    }
    true
}

fn rank(ack: Ack) -> u8 {
    match ack {
        Ack::Pending => 0,
        Ack::Sent => 1,
        Ack::Delivered => 2,
        Ack::Read => 3,
        Ack::Played => 4,
        Ack::Failed => 0,
    }
}

/// A message in a few words, for the chat list and for quoting.
pub fn gist(m: &Message) -> String {
    let said = m.text.clone().filter(|t| !t.trim().is_empty());
    let length = || {
        let s = m.media.as_ref().and_then(|x| x.seconds).unwrap_or(0);
        format!("{}:{:02}", s / 60, s % 60)
    };
    match m.kind {
        MessageKind::Text | MessageKind::System => said.unwrap_or_default(),
        MessageKind::Image => said.unwrap_or_else(|| "Photo".into()),
        MessageKind::Video => said.unwrap_or_else(|| "Video".into()),
        MessageKind::Gif => "GIF".into(),
        MessageKind::Audio => "Audio".into(),
        MessageKind::Voice => format!("Voice message {}", length()),
        MessageKind::Document => {
            m.media.as_ref().and_then(|x| x.filename.clone()).or(said).unwrap_or_else(|| "Document".into())
        }
        MessageKind::Sticker => "Sticker".into(),
        MessageKind::Location => "Location".into(),
        MessageKind::LiveLocation => "Live location".into(),
        MessageKind::Contact | MessageKind::Contacts => "Contact".into(),
        MessageKind::Poll => m.poll.as_ref().map_or_else(|| "Poll".into(), |p| format!("Poll: {}", p.question)),
        MessageKind::Call => "Missed call".into(),
        MessageKind::Revoked => "This message was deleted".into(),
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
        MessageKind::System | MessageKind::Revoked => P::System,
        MessageKind::Call => P::Call,
    }
}

fn local(ts: Timestamp) -> Option<chrono::DateTime<chrono::Local>> {
    chrono::DateTime::from_timestamp_millis(ts).map(|t| t.with_timezone(&chrono::Local))
}

/// When a chat was last heard from, as short as it can be said.
/// The most characters a photo's caption takes, which is more than a text
/// status does: WhatsApp counts them separately.
pub const MAX_CAPTION_CHARS: usize = 1024;

/// What time a message was sent, in the app's own clock words.
pub fn message_time(ts: Timestamp) -> String {
    clock(ts)
}

pub fn chat_time(ts: Timestamp, now: Timestamp) -> String {
    let (Some(then), Some(now)) = (local(ts).filter(|_| ts != 0), local(now)) else { return String::new() };
    match (now.date_naive() - then.date_naive()).num_days() {
        i64::MIN..=0 => clock(ts),
        1 => "Yesterday".into(),
        2..=6 => then.format("%A").to_string(),
        _ => then.format("%d/%m/%y").to_string(),
    }
}

pub fn clock(ts: Timestamp) -> String {
    local(ts).map(|t| t.format("%-I:%M %p").to_string().to_lowercase()).unwrap_or_default()
}

/// The day a message was sent, for the chip over the first one of that day.
pub fn day(ts: Timestamp, now: Timestamp) -> String {
    let (Some(then), Some(now)) = (local(ts), local(now)) else { return String::new() };
    match (now.date_naive() - then.date_naive()).num_days() {
        i64::MIN..=0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => then.format("%A").to_string(),
        _ => then.format("%-d %B %Y").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use joney_protocol::{ChatList, MessagePage};

    const DM: &str = "c@s.whatsapp.net";

    fn chat(jid: &str, ts: Timestamp) -> Chat {
        Chat { jid: jid.into(), kind: ChatKind::of_jid(jid), name: jid.into(), last_message_at: ts, ..Default::default() }
    }

    fn message(id: &str, ts: i64, text: &str) -> Message {
        let mut m = Message::new(id, DM, ts);
        m.text = Some(text.into());
        m
    }

    fn talking() -> App {
        let mut app = App { chats: vec![chat(DM, 5), chat("team@g.us", 9)], ..Default::default() };
        app.open_chat(DM, None);
        app.out.clear();
        app
    }

    fn press(app: &mut App, code: KeyCode) {
        app.key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn typed(app: &mut App, text: &str) {
        text.chars().for_each(|c| press(app, KeyCode::Char(c)));
    }

    fn answer(cmd: &str, value: impl serde::Serialize) -> Reply {
        Reply { cmd: Some(cmd.into()), ..Reply::ok("1", value) }
    }

    #[test]
    fn space_marks_chats_and_enter_sends_to_all_of_them() {
        let mut app = talking();
        app.on_event(Event::MessageNew { message: message("m1", 1, "hello") });
        app.act(Act::Forward("m1".into()));
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char(' '));
        let popup = app.popup.as_ref().expect("the picker is open");
        assert_eq!(popup.marked.len(), 2, "two chats marked");
        assert_eq!(popup.rows[0].detail, "marked");
        assert!(popup.heading().ends_with("2 marked"), "the count is on the border");
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        let to: Vec<Vec<String>> = app
            .out
            .iter()
            .filter_map(|command| match command {
                Command::Forward { to_jid, .. } => Some(to_jid.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(to, vec![vec![String::from("team@g.us"), DM.to_string()]]);
        assert!(app.popup.is_none(), "the picker closes once it has sent");
    }

    #[test]
    fn space_twice_unmarks_and_enter_goes_to_the_cursor_row() {
        let mut app = talking();
        app.on_event(Event::MessageNew { message: message("m1", 1, "hello") });
        app.act(Act::Forward("m1".into()));
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char(' '));
        let popup = app.popup.as_ref().expect("the picker is open");
        assert!(popup.marked.is_empty(), "the second press takes the mark off");
        assert_eq!(popup.rows[0].detail, "");
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        let to: Vec<Vec<String>> = app
            .out
            .iter()
            .filter_map(|command| match command {
                Command::Forward { to_jid, .. } => Some(to_jid.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(to, vec![vec![String::from("team@g.us")]], "one chat, the row under the cursor");
    }
    fn ctrl(app: &mut App, c: char) {
        app.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    }

    #[test]
    fn the_starred_card_asks_for_the_list_and_esc_closes_it() {
        let mut app = talking();
        app.act(Act::Starred);
        assert!(matches!(app.out.first(), Some(Command::StarredList { .. })), "opening it asks the daemon");
        assert!(app.starred.is_some());
        press(&mut app, KeyCode::Esc);
        assert!(app.starred.is_none(), "esc closes it");
    }

    #[test]
    fn ctrl_j_takes_a_date_and_lands_on_the_last_message_of_that_day() {
        let mut app = talking();
        app.on_event(Event::MessageNew { message: message("m1", 1, "hello") });
        ctrl(&mut app, 'j');
        assert!(app.jump.is_some(), "the box is open");
        for c in "1970-01-01".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        assert!(app.jump.is_none(), "the box closes once the day is taken");
        assert!(
            app.open.as_ref().is_some_and(|open| open.picked.as_deref() == Some("m1")),
            "the last message of that day is the one picked"
        );
    }

    #[test]
    fn a_vote_is_shown_once_the_server_confirms_it() {
        let mut app = talking();
        let mut polled = message("m1", 1, "");
        polled.kind = MessageKind::Poll;
        polled.poll = Some(joney_protocol::Poll {
            question: String::from("where do we eat"),
            options: vec![joney_protocol::PollOption {
                name: String::from("the koi place"),
                votes: 0,
                voters: None,
            }],
            max_answers: 1,
            my_votes: Vec::new(),
        });
        app.on_event(Event::MessageNew { message: polled });
        app.on_event(Event::PollVotesChanged {
            chat_jid: DM.to_string(),
            message_id: String::from("m1"),
            my_votes: vec![String::from("the koi place")],
        });
        let poll = app
            .open
            .as_ref()
            .and_then(|open| open.messages.iter().find(|m| m.id == "m1"))
            .and_then(|m| m.poll.as_ref())
            .expect("the poll is in the chat");
        assert_eq!(
            poll.my_votes,
            vec![String::from("the koi place")],
            "the poll says what the account answered"
        );
    }

    #[test]
    fn a_poll_that_takes_two_answers_opens_the_picker_and_enter_sends_both() {
        let mut app = talking();
        let mut polled = message("m1", 1, "");
        polled.kind = MessageKind::Poll;
        polled.poll = Some(joney_protocol::Poll {
            question: String::from("where do we eat"),
            options: vec![
                joney_protocol::PollOption { name: String::from("the koi place"), votes: 0, voters: None },
                joney_protocol::PollOption { name: String::from("the noodle place"), votes: 0, voters: None },
            ],
            max_answers: 2,
            my_votes: Vec::new(),
        });
        app.on_event(Event::MessageNew { message: polled });
        app.act(Act::PollVoteMenu(String::from("m1")));
        assert!(app.poll_vote.is_some(), "the picker is open");
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Char(' '));
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        let votes: Vec<Vec<String>> = app
            .out
            .iter()
            .filter_map(|command| match command {
                Command::PollVote { options, .. } => Some(options.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            votes,
            vec![vec![String::from("the koi place"), String::from("the noodle place")]],
            "both answers go in one vote"
        );
        assert!(app.poll_vote.is_none(), "sending closes the picker");
    }

    #[test]
    fn the_new_group_card_takes_a_name_and_people_and_sends_one_group_create() {
        let mut app = talking();
        app.act(Act::NewGroup);
        assert!(app.group_create.is_some(), "the card is open");
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        assert!(app.out.is_empty(), "an empty card asks for nothing");
        assert!(app.group_create.is_some(), "and it stays open to be filled in");
        for c in "the koi club".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Tab);
        for c in "919876543210".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        let made: Vec<(String, Vec<String>)> = app
            .out
            .iter()
            .filter_map(|command| match command {
                Command::GroupCreate { name, participants } => {
                    Some((name.clone(), participants.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            made,
            vec![(String::from("the koi club"), vec![String::from("919876543210")])],
            "one group, with the name and the people that were typed"
        );
        assert!(app.group_create.is_none(), "the card closes once the group is asked for");
    }

    #[test]
    fn enter_on_a_channel_card_opens_it_and_asks_for_its_posts() {
        let mut app = talking();
        app.act(Act::ChannelCard(String::from("120363000000000002@newsletter")));
        assert!(app.channel.is_some(), "the card is open");
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        assert!(app.channel.is_none(), "the card closes and the channel opens");
        let asked: Vec<String> = app
            .out
            .iter()
            .filter_map(|command| match command {
                Command::ChannelMessages { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            asked,
            vec![String::from("120363000000000002@newsletter")],
            "one ask for the last posts"
        );
        assert!(
            app.open.as_ref().is_some_and(|open| open.jid == "120363000000000002@newsletter"),
            "and the channel is open as a chat"
        );
    }

    #[test]
    fn ctrl_x_opens_the_blocklist_and_u_twice_unblocks_the_number_under_the_cursor() {
        let mut app = talking();
        ctrl(&mut app, 'x');
        assert!(matches!(app.out.first(), Some(Command::BlocklistList)), "opening it asks the daemon");
        app.on_reply(answer("blocklist_list", serde_json::json!({ "blocked": ["919876543210@s.whatsapp.net"] })));
        let card = app.blocked.as_ref().expect("the card is open");
        assert_eq!(card.ids.len(), 1, "the card holds what the server said");
        app.out.clear();
        press(&mut app, KeyCode::Char('u'));
        assert!(app.out.is_empty(), "the first u only asks");
        press(&mut app, KeyCode::Char('u'));
        let unblocked: Vec<(String, bool)> = app
            .out
            .iter()
            .filter_map(|command| match command {
                Command::Block { jid, on } => Some((jid.clone(), *on)),
                _ => None,
            })
            .collect();
        assert_eq!(unblocked, vec![(String::from("919876543210@s.whatsapp.net"), false)]);
    }

    #[test]
    fn the_timer_chooser_takes_two_presses_and_closes_on_the_servers_answer() {
        let mut app = talking();
        app.act(Act::Disappearing(DM.into()));
        let picker = app.disappearing.as_ref().expect("the chooser is open");
        assert!(picker.now.is_none(), "a one-to-one chat's timer is not told");
        press(&mut app, KeyCode::Down);
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        assert!(app.out.is_empty(), "the first enter only asks");
        assert!(app.disappearing.as_ref().is_some_and(|p| p.asking));
        press(&mut app, KeyCode::Enter);
        let timers: Vec<(String, i64)> = app
            .out
            .iter()
            .filter_map(|command| match command {
                Command::Disappearing { chat_jid, secs } => Some((chat_jid.clone(), *secs)),
                _ => None,
            })
            .collect();
        assert_eq!(timers, vec![(String::from(DM), 86_400)], "24 hours, the row below off");
        app.on_reply(answer("disappearing", serde_json::json!({ "chat_jid": DM, "secs": 86_400 })));
        assert!(app.disappearing.is_none(), "the box closes once the account has said so");
    }
    #[test]
    fn the_chat_menu_puts_a_label_on_a_chat_and_takes_it_off() {
        let mut app = talking();
        app.act(Act::ChatMenu(DM.to_string()));
        let at = app
            .popup
            .as_ref()
            .expect("the chat menu is open")
            .rows
            .iter()
            .position(|row| matches!(&row.act, Act::ChatLabels(_)))
            .expect("the chat menu offers labels");
        app.popup.as_mut().expect("the chat menu is open").at = at;
        // enter opens the picker, asking for the account's labels on the way in
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.out.last(), Some(Command::LabelsList)),
            "opening it asks for the labels"
        );
        app.out.clear();
        app.on_reply(answer(
            "labels_list",
            serde_json::json!([
                { "id": "1", "name": "work", "color": null },
                { "id": "2", "name": "family", "color": null },
            ]),
        ));
        let popup = app.popup.as_ref().expect("the picker opens once the list is in");
        assert_eq!(popup.rows.len(), 2);
        assert_eq!(popup.rows[0].label, "work");
        // enter puts the first one on, and the picker stays open with its mark moved
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.out.last(), Some(Command::LabelAdd { label_id, .. }) if label_id == "1"),
            "enter on a label the chat does not have adds it"
        );
        assert_eq!(
            app.popup.as_ref().expect("the picker stays open").rows[0].detail,
            "on",
            "and its mark moves"
        );
        // enter again takes it off
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.out.last(), Some(Command::LabelRemove { label_id, .. }) if label_id == "1"),
            "enter on a label the chat has takes it off"
        );
        assert_eq!(app.popup.as_ref().expect("the picker stays open").rows[0].detail, "");
    }

    #[test]
    fn the_labels_card_makes_a_label_and_filters_the_list_by_one() {
        let mut app = talking();
        app.act(Act::Labels);
        assert!(matches!(app.out.first(), Some(Command::LabelsList)), "opening it asks the daemon");
        app.on_reply(answer(
            "labels_list",
            serde_json::json!([{ "id": "1", "name": "work", "color": null }]),
        ));
        assert_eq!(app.labels.as_ref().expect("the card is open").labels.len(), 1);
        // n asks for a name and enter sends it
        press(&mut app, KeyCode::Char('n'));
        assert!(app.popup.is_some(), "n opens the prompt");
        typed(&mut app, "family");
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        let made: Vec<String> = app
            .out
            .iter()
            .filter_map(|command| match command {
                Command::LabelCreate { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(made, vec![String::from("family")]);
        // enter on a label row filters the list by it and closes the card
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.filter, Filter::Label(String::from("1"), String::from("work")));
        assert!(app.labels.is_none(), "choosing a filter closes the card");
    }
    #[test]
    fn ctrl_p_builds_a_poll_one_step_at_a_time_and_sends_it() {
        let mut app = talking();
        ctrl(&mut app, 'p');
        assert!(app.poll.is_some(), "ctrl-p opens the poll composer");
        typed(&mut app, "lunch?");
        press(&mut app, KeyCode::Enter);
        typed(&mut app, "yes");
        press(&mut app, KeyCode::Enter);
        typed(&mut app, "no");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        let sent: Vec<(String, Vec<String>, u32)> = app
            .out
            .iter()
            .filter_map(|command| match command {
                Command::SendPoll { question, options, max_answers, .. } => {
                    Some((question.clone(), options.clone(), *max_answers))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            sent,
            vec![(String::from("lunch?"), vec![String::from("yes"), String::from("no")], 1)]
        );
        assert!(app.poll.is_none(), "the composer closes when the poll goes out");
    }
    #[test]
    fn message_info_asks_for_the_message_and_esc_closes_it() {
        let mut app = talking();
        app.on_event(Event::MessageNew { message: message("m1", 1, "hello") });
        app.act(Act::MessageInfo(String::from("m1")));
        assert!(
            app.out.iter().any(|command| matches!(command, Command::MessageInfo { .. })),
            "opening it asks the daemon"
        );
        assert!(app.info.is_some());
        press(&mut app, KeyCode::Esc);
        assert!(app.info.is_none(), "esc closes it");
    }
    #[test]
    fn settings_ask_for_privacy_and_profile_and_esc_closes() {
        let mut app = talking();
        app.act(Act::Settings);
        assert!(matches!(app.out.first(), Some(Command::PrivacyGet)), "opening it asks for privacy");
        assert!(matches!(app.out.get(1), Some(Command::ProfileGet)), "and for the profile");
        press(&mut app, KeyCode::Esc);
        assert!(app.settings.is_none(), "esc closes it");
    }

    #[test]
    fn diagnostics_ask_for_the_daemon_and_its_storage() {
        let mut app = talking();
        app.act(Act::Diagnostics);
        assert!(matches!(app.out.first(), Some(Command::DaemonStatus)));
        assert!(matches!(app.out.get(1), Some(Command::StorageInfo)));
        press(&mut app, KeyCode::Esc);
        assert!(app.diagnostics.is_none(), "esc closes it");
    }
    #[test]
    fn the_channel_list_asks_for_the_directory_and_enter_opens_one() {
        let mut app = talking();
        app.act(Act::Channels);
        assert!(
            matches!(app.out.first(), Some(Command::ChannelDirectory { .. })),
            "opening it asks the daemon"
        );
        app.on_reply(answer(
            "channel_directory",
            serde_json::json!({ "channels": [{
                "id": "120363000000000000@newsletter",
                "name": "the wire",
                "description": "",
                "subscribers": 12,
                "verified": false,
                "invite": null
            }] }),
        ));
        assert_eq!(app.channels.as_ref().expect("the list is open").channels.len(), 1);
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.open.as_ref().map(|open| open.jid.as_str()), Some("120363000000000000@newsletter"));
        assert!(app.channels.is_none(), "opening a channel closes the list");
    }
    #[test]
    fn the_contact_card_asks_for_the_person_and_esc_closes_it() {
        let mut app = talking();
        app.act(Act::ContactInfo(String::from(DM)));
        assert!(
            matches!(app.out.first(), Some(Command::ContactInfo { .. })),
            "opening it asks the daemon"
        );
        assert!(app.contact.is_some());
        press(&mut app, KeyCode::Esc);
        assert!(app.contact.is_none(), "esc closes it");
    }
    #[test]
    fn a_status_goes_out_with_its_text_and_esc_closes_the_composer() {
        let mut app = talking();
        app.act(Act::Status);
        assert!(app.status.is_some(), "the menu row opens the composer");
        typed(&mut app, "hello");
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        let sent: Vec<(String, Option<String>)> = app
            .out
            .iter()
            .filter_map(|command| match command {
                Command::SendStatus { kind, text, path, .. } => {
                    assert_eq!(*kind, joney_protocol::StatusKind::Text, "text with no file");
                    Some((text.clone().unwrap_or_default(), path.clone()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(sent, vec![(String::from("hello"), None)]);
        press(&mut app, KeyCode::Esc);
        assert!(app.status.is_none(), "esc closes it");
    }
    #[test]
    fn chats_sort_with_pins_first() {
        let mut app = App::default();
        app.on_reply(answer("chats_list", ChatList { chats: vec![chat("a@s.whatsapp.net", 10), chat("b@s.whatsapp.net", 20)] }));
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
    fn an_open_chat_keeps_one_window_while_it_is_read_at_the_bottom() {
        let mut app = talking();
        for i in 0..WINDOW + 20 {
            app.on_event(Event::MessageNew { message: message(&format!("m{i}"), i as i64, "x") });
        }
        let open = app.open.as_ref().unwrap();
        assert_eq!(open.messages.len(), WINDOW);
        assert_eq!(open.messages.last().unwrap().id, format!("m{}", WINDOW + 19));
        assert!(open.has_more, "what was dropped can be asked for again");
    }

    #[test]
    fn a_message_that_comes_twice_is_shown_once() {
        let mut app = talking();
        for _ in 0..2 {
            app.on_event(Event::MessageNew { message: message("m1", 1, "x") });
        }
        assert_eq!(app.open.as_ref().unwrap().messages.len(), 1);
    }

    #[test]
    fn older_messages_go_above_the_ones_already_there() {
        let mut app = talking();
        app.on_reply(answer("load_messages", MessagePage { messages: vec![message("n", 20, "new")], has_more: true, from_store: true }));
        app.reach.set(0);
        app.scroll(3);
        assert!(matches!(&app.out[..], [Command::LoadMessages { before: Some(id), .. }] if id == "n"));
        app.on_reply(answer("load_messages", MessagePage { messages: vec![message("o", 10, "old")], has_more: false, from_store: true }));
        let ids: Vec<_> = app.open.as_ref().unwrap().messages.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["o", "n"]);
    }

    #[test]
    fn a_page_for_another_chat_is_not_mixed_in() {
        let mut app = talking();
        let mut stray = message("s", 1, "x");
        stray.chat_jid = "team@g.us".into();
        app.on_reply(answer("load_messages", MessagePage { messages: vec![stray], has_more: false, from_store: true }));
        assert!(app.open.as_ref().unwrap().messages.is_empty());
    }

    #[test]
    fn messages_that_land_in_the_store_are_asked_for() {
        let mut app = talking();
        app.on_event(Event::Backlog { chat_jid: DM.into(), count: 30 });
        assert!(matches!(&app.out[..], [Command::LoadMessages { before: None, .. }]));
    }

    #[test]
    fn writing_in_a_chat_tells_the_other_side_and_sending_says_it_stopped() {
        let mut app = talking();
        app.open_chat(DM, None);
        app.out.clear();
        press(&mut app, KeyCode::Char('h'));
        assert!(
            matches!(
                app.out.last(),
                Some(Command::Typing { chat_jid, state: TypingState::Start }) if chat_jid.as_str() == DM
            ),
            "the first letter says a message is being written"
        );
        app.out.clear();
        press(&mut app, KeyCode::Char('i'));
        assert!(app.out.is_empty(), "and it is not said again for every letter");
        press(&mut app, KeyCode::Enter);
        assert!(
            app.out
                .iter()
                .any(|command| matches!(command, Command::Typing { state: TypingState::Stop, .. })),
            "sending empties the box, which says it stopped"
        );
    }

    #[test]
    fn the_status_screen_asks_who_will_see_it() {
        let mut app = talking();
        app.act(Act::Status);
        assert!(
            matches!(app.out.last(), Some(Command::StatusPrivacy)),
            "opening the composer asks the phone who sees a status"
        );
        app.on_reply(answer(
            "status_privacy",
            serde_json::json!({ "rule": "contacts", "listed": 0, "is_default": true }),
        ));
        assert_eq!(
            app.status.as_ref().map(|card| card.audience_line()),
            Some(String::from(" your status goes to contacts")),
            "and the card says it in the phone's own word"
        );
    }

    #[test]
    fn following_a_channel_is_said_and_the_card_is_asked_again() {
        let mut app = talking();
        app.act(Act::ChannelCard(String::from("120363000000000000@newsletter")));
        app.out.clear();
        // the card asks once before it follows, as its own footer says
        press(&mut app, KeyCode::Char('f'));
        press(&mut app, KeyCode::Char('f'));
        assert!(
            matches!(app.out.last(), Some(Command::ChannelFollow { on: true, .. })),
            "the second press follows"
        );
        app.on_reply(answer("channel_follow", serde_json::json!({ "following": true })));
        assert!(
            app.out.iter().any(|command| matches!(command, Command::ChannelInfo { .. })),
            "and the card is asked again, because it draws only what the server says"
        );
        assert!(
            app.toast.as_ref().is_some_and(|(words, _, _)| words.contains("Following")),
            "and it is said"
        );
    }

    #[test]
    fn exporting_the_members_writes_a_csv_and_says_where() {
        let mut app = talking();
        app.act(Act::GroupCard(DM.to_string()));
        app.on_reply(answer(
            "group_export_participants",
            serde_json::json!([
                { "jid": "919876543210@s.whatsapp.net", "name": "Riya", "is_admin": true, "is_super_admin": false },
                { "jid": "919000000000@s.whatsapp.net", "name": "Sam", "is_admin": false, "is_super_admin": false },
            ]),
        ));
        let (words, _, _) = app.toast.as_ref().expect("the path is said");
        assert!(words.contains("members") && words.contains(".csv"), "{words}");
        // the file it names is really there, with the members in it
        let path = words.split(" to ").nth(1).expect("the path is in the sentence").to_string();
        let csv = std::fs::read_to_string(&path).expect("the csv was written");
        assert!(csv.contains("Riya") && csv.contains("919876543210"), "{csv}");
        assert!(csv.starts_with("name,number,admin"), "{csv}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_invite_link_that_comes_back_is_kept_and_a_new_one_can_be_asked_for() {
        let mut app = talking();
        app.act(Act::GroupCard(DM.to_string()));
        app.out.clear();
        press(&mut app, KeyCode::Char('i'));
        assert!(
            matches!(app.out.last(), Some(Command::GroupInvite { .. })),
            "i asks for the link"
        );
        app.on_reply(answer(
            "group_invite",
            serde_json::json!({ "link": "https://chat.whatsapp.com/ABC123" }),
        ));
        assert_eq!(
            app.group.as_ref().and_then(|card| card.invite.clone()),
            Some(String::from("https://chat.whatsapp.com/ABC123")),
            "and the answer is what the card draws"
        );
        app.out.clear();
        press(&mut app, KeyCode::Char('I'));
        assert!(
            matches!(app.out.last(), Some(Command::GroupRevokeInvite { .. })),
            "I asks for a new link"
        );
        app.on_reply(answer("group_revoke_invite", serde_json::json!(null)));
        assert!(
            app.out.iter().any(|command| matches!(command, Command::GroupInvite { .. })),
            "and the new one is asked for straight away"
        );
    }

    #[test]
    fn an_announcement_group_refuses_the_box_when_the_account_is_not_an_admin() {
        let mut app = talking();
        let group = "120363000000000000@g.us";
        app.group_rules.insert(group.to_string(), (true, false));
        app.open_chat(group, Some("the koi group"));
        assert!(app.may_not_post(), "the rule says only admins post, and the account is not one");
        assert!(!app.can_write(), "so the box takes nothing");
        // the account being an admin is the other half of the same rule
        app.group_rules.insert(group.to_string(), (true, true));
        assert!(!app.may_not_post());
        assert!(app.can_write());
        // and a group where anybody may post is not affected
        app.group_rules.insert(group.to_string(), (false, false));
        assert!(app.can_write());
    }

    #[test]
    fn a_channel_post_takes_the_counters_the_daemon_reports() {
        let mut app = talking();
        let channel = "120363000000000000@newsletter";
        app.open_chat(channel, Some("the koi post"));
        let mut post = message("p1", 5, "koi");
        post.chat_jid = channel.to_string();
        app.on_event(Event::MessageNew { message: post });
        app.on_event(Event::NewsletterUpdate {
            jid: channel.to_string(),
            message_id: Some(String::from("p1")),
            reactions: Some(3),
            views: Some(1200),
            forwards: Some(4),
        });
        let message = app
            .open
            .as_ref()
            .and_then(|open| open.messages.iter().find(|m| m.id == "p1"))
            .expect("the post is in the channel");
        assert_eq!(message.views, Some(1200), "the view count is what was reported");
        assert_eq!(message.forwards, Some(4));
    }

    #[test]
    fn the_chat_list_asks_for_the_pictures_of_the_rows_it_draws() {
        let mut app = talking();
        app.out.clear();
        app.on_reply(answer(
            "chats_list",
            joney_protocol::ChatList { chats: vec![chat("a@s.whatsapp.net", 10), chat("b@s.whatsapp.net", 20)] },
        ));
        let asked: Vec<String> = app
            .out
            .iter()
            .filter_map(|command| match command {
                Command::Avatar { jid } => Some(jid.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(asked.len(), 2, "one picture per row the list draws: {asked:?}");
        // the same list again does not ask again
        app.out.clear();
        app.on_reply(answer(
            "chats_list",
            joney_protocol::ChatList { chats: vec![chat("a@s.whatsapp.net", 10), chat("b@s.whatsapp.net", 20)] },
        ));
        assert!(
            !app.out.iter().any(|command| matches!(command, Command::Avatar { .. })),
            "a picture already asked for is not asked for twice"
        );
    }

    #[test]
    fn a_message_carries_only_the_mentions_its_text_still_names() {
        let mut app = talking();
        app.mentioned = vec![
            (String::from("Riya"), String::from("91995550001@s.whatsapp.net")),
            (String::from("Sam"), String::from("91995550002@s.whatsapp.net")),
        ];
        for c in "@Riya please check".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        let sent = app
            .out
            .iter()
            .rev()
            .find_map(|command| match command {
                Command::SendText { mentions, text, .. } => Some((mentions.clone(), text.clone())),
                _ => None,
            })
            .expect("the message is sent");
        assert_eq!(sent.1, "@Riya please check");
        assert_eq!(
            sent.0,
            vec![String::from("91995550001@s.whatsapp.net")],
            "only the name still in the text is mentioned; Sam was never typed"
        );
        assert!(
            app.mentioned.is_empty(),
            "what was mentioned does not carry over to the next message"
        );
    }

    #[test]
    fn ctrl_shift_f_searches_every_chat_from_inside_one() {
        let mut app = talking();
        app.key(KeyEvent::new(
            KeyCode::Char('F'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        let popup = app.popup.as_ref().expect("the card that searches every chat opens");
        assert_eq!(
            popup.title, "Search every chat",
            "ctrl-shift-f is the every-chat search, not the find line"
        );
        assert!(app.find.is_none(), "the find line stays shut");
    }

    #[test]
    fn ctrl_f_in_a_chat_opens_the_find_line_and_n_walks_what_it_found() {
        let mut app = talking();
        app.key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert!(app.find.is_some(), "ctrl-f opens the find line in a chat");
        assert!(app.popup.is_none(), "and not a card");
        for c in "invoice".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.out.last(), Some(Command::SearchInChat { query, .. }) if query == "invoice"),
            "enter asks the chat's own index"
        );
        app.on_event(Event::MessageNew { message: message("m1", 1, "the invoice") });
        app.on_event(Event::MessageNew { message: message("m2", 2, "another invoice") });
        app.on_reply(answer(
            "search_in_chat",
            serde_json::json!([
                message("m2", 2, "another invoice"),
                message("m1", 1, "the invoice"),
            ]),
        ));
        assert_eq!(app.find.as_ref().map(|find| find.hits.len()), Some(2));
        assert_eq!(
            app.find.as_ref().map(|find| find.line()),
            Some(String::from("find invoice · 1 of 2")),
            "the header says which match the thread is on"
        );
        assert_eq!(
            app.open.as_ref().and_then(|open| open.picked.clone()),
            Some(String::from("m1")),
            "and it landed on the first one, oldest first"
        );
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.find.as_ref().map(|find| find.at), Some(1), "n goes to the next match");
        assert_eq!(
            app.open.as_ref().and_then(|open| open.picked.clone()),
            Some(String::from("m2"))
        );
        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.find.as_ref().map(|find| find.at), Some(0), "and round to the first again");
        press(&mut app, KeyCode::Esc);
        assert!(app.find.is_none(), "esc puts the find line away");
    }

    #[test]
    fn the_accounts_card_reconnects_and_logs_out_and_offers_nothing_else() {
        let mut app = talking();
        app.accounts = vec![joney_protocol::Account {
            device_id: String::from("dev-1"),
            jid: String::from("919876543210@s.whatsapp.net"),
            phone: String::from("919876543210"),
            display_name: String::from("Riya"),
            state: joney_protocol::AccountState::LoggedIn,
            is_business: false,
        }];
        app.act(Act::Accounts);
        assert!(
            matches!(app.out.last(), Some(Command::AccountList)),
            "opening it asks for the list"
        );
        app.out.clear();
        press(&mut app, KeyCode::Char('r'));
        assert!(
            matches!(app.out.last(), Some(Command::AccountReconnect { device_id }) if device_id == "dev-1"),
            "r reconnects the account under the cursor"
        );
        app.out.clear();
        press(&mut app, KeyCode::Char('l'));
        assert!(app.out.is_empty(), "logging out asks before it does anything");
        press(&mut app, KeyCode::Char('l'));
        assert!(
            matches!(app.out.last(), Some(Command::AccountLogout { device_id }) if device_id == "dev-1"),
            "the second press logs it out"
        );
        app.on_reply(answer("account_logout", serde_json::json!(null)));
        assert!(
            app.out.iter().any(|command| matches!(command, Command::AccountList)),
            "and the list comes back, because the states have changed"
        );
    }

    #[test]
    fn v_in_the_add_prompt_switches_to_sending_the_invite() {
        let mut app = talking();
        app.act(Act::GroupCard(DM.to_string()));
        press(&mut app, KeyCode::Char('a'));
        for c in "919876543210".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Char('v'));
        assert_eq!(
            app.group.as_ref().and_then(|card| card.adding.clone()),
            Some(String::from("919876543210")),
            "v does not type a letter into the numbers"
        );
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.out.last(), Some(Command::GroupAdd { send_invite: true, .. })),
            "and the add goes out as an invite, which is what the prompt said v does"
        );
    }

    #[test]
    fn opening_a_contact_card_asks_for_the_picture_once() {
        let mut app = talking();
        app.act(Act::ContactInfo(DM.to_string()));
        let asked = app
            .out
            .iter()
            .filter(|command| matches!(command, Command::Avatar { .. }))
            .count();
        assert_eq!(asked, 1, "the card asks for the picture as it opens");
        assert!(
            app.avatar_asked.contains(DM),
            "and remembers which chat it asked about, so it is asked once"
        );
        // asking again while an answer is outstanding does not ask twice
        app.act(Act::ContactInfo(DM.to_string()));
        let asked = app
            .out
            .iter()
            .filter(|command| matches!(command, Command::Avatar { .. }))
            .count();
        assert_eq!(asked, 1, "and not asked for again while the first is on its way");
    }

    #[test]
    fn the_contact_card_asks_whether_the_number_is_a_business() {
        let mut app = talking();
        app.act(Act::ContactInfo(DM.to_string()));
        assert!(
            app.out.iter().any(|command| matches!(command, Command::BusinessProfile { .. })),
            "the card asks for the business profile as it opens"
        );
        app.on_reply(answer(
            "business_profile",
            serde_json::json!({ "jid": DM, "name": "Riya", "is_business": true, "about": "open 9 to 5" }),
        ));
        let card = app.contact.as_ref().expect("the card is open");
        assert!(card.is_business, "and says so when the answer says so");
        assert_eq!(card.about.as_deref(), Some("open 9 to 5"));
    }

    #[test]
    fn a_group_link_from_the_menu_joins_the_group() {
        let mut app = talking();
        app.act(Act::JoinGroup);
        assert!(app.popup.is_some(), "the prompt opens");
        typed(&mut app, "https://chat.whatsapp.com/ABC123");
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.out.last(), Some(Command::GroupJoin { link }) if link.contains("ABC123")),
            "enter sends the link"
        );
        app.on_reply(answer("group_join", serde_json::json!(null)));
        assert!(
            app.out.iter().any(|command| matches!(command, Command::ChatsList { .. })),
            "and the list comes back with the group in it"
        );
    }

    #[test]
    fn something_that_is_not_a_group_link_is_not_sent() {
        let mut app = talking();
        app.act(Act::JoinGroup);
        typed(&mut app, "hello");
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        assert!(
            !app.out.iter().any(|command| matches!(command, Command::GroupJoin { .. })),
            "a word is not a link and is not sent as one"
        );
        assert!(
            app.toast.as_ref().is_some_and(|(words, _, _)| words.contains("isn't a group invite link")),
            "and it is said plainly"
        );
    }

    #[test]
    fn a_number_in_the_every_chat_search_offers_to_message_it() {
        let mut app = talking();
        app.close_chat();
        app.act(Act::Find);
        typed(&mut app, "919876543210");
        press(&mut app, KeyCode::Enter);
        app.on_reply(answer("search_all", serde_json::json!({ "hits": [], "searched": 412 })));
        let popup = app.popup.as_ref().expect("the search stays open");
        assert_eq!(
            popup.rows[0].label, "Message +919876543210",
            "a number is offered as a chat rather than searched for"
        );
        app.out.clear();
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.out.last(), Some(Command::ContactCheck { phone }) if phone == "919876543210"),
            "enter asks whether that number is on WhatsApp"
        );
        app.on_reply(answer("contact_check", serde_json::json!({ "is_on_whatsapp": true })));
        assert_eq!(
            app.open.as_ref().map(|open| open.jid.as_str()),
            Some("919876543210@s.whatsapp.net"),
            "and a number that is on WhatsApp opens as a chat"
        );
        assert!(app.popup.is_none(), "the search closes behind it");
    }

    #[test]
    fn a_number_whatsapp_does_not_have_is_said_so_and_no_chat_opens() {
        let mut app = talking();
        app.checking = Some(String::from("919000000000"));
        app.on_reply(answer("contact_check", serde_json::json!({ "is_on_whatsapp": false })));
        assert!(app.open.is_none(), "no chat opens for a number that isn't there");
        assert!(
            app.toast.as_ref().is_some_and(|(words, _, _)| words.contains("isn't on WhatsApp")),
            "and it is said plainly"
        );
    }

    #[test]
    fn a_search_with_no_chat_open_looks_in_every_chat_and_a_hit_opens_it() {
        let mut app = talking();
        // talking() opens a chat, and this is about what the search does with
        // none open
        app.close_chat();
        app.key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        assert_eq!(
            app.popup.as_ref().expect("the search is open").title,
            "Search every chat",
            "with no chat open the key says what it covers"
        );
        typed(&mut app, "invoice");
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.out.last(), Some(Command::SearchAll { query, .. }) if query == "invoice"),
            "and it asks the daemon about every chat"
        );
        app.out.clear();
        let hit = message("m-9", 1_700_000_000_000, "the invoice is late");
        app.on_reply(answer(
            "search_all",
            serde_json::json!({
                "hits": [{ "chat_jid": DM, "chat_name": "Riya", "message": hit }],
                "searched": 412,
            }),
        ));
        let popup = app.popup.as_ref().expect("the search stays open");
        assert_eq!(popup.rows.len(), 1);
        assert!(
            popup.rows[0].detail.starts_with("Riya"),
            "the row says which chat the message is in"
        );
        // enter on it opens that chat at the message
        press(&mut app, KeyCode::Enter);
        assert!(app.popup.is_none(), "the search closes");
        assert_eq!(app.open.as_ref().map(|open| open.jid.as_str()), Some(DM), "the chat opens");
        assert_eq!(
            app.open.as_ref().map(|open| open.name.as_str()),
            Some("Riya"),
            "with the name the search knew it by, not a raw jid in the header"
        );
        assert!(
            app.out
                .iter()
                .any(|command| matches!(command, Command::LoadAround { chat_jid, .. } if chat_jid == DM)),
            "and the page around the hit is asked for"
        );
        assert_eq!(app.pending_jump.as_deref(), Some("m-9"), "to land on the message itself");
    }

    #[test]
    fn typing_in_a_chat_writes_and_enter_sends() {
        let mut app = talking();
        typed(&mut app, "hello q");
        press(&mut app, KeyCode::Enter);
        assert!(app.composer.text.is_empty() && !app.quit);
        let Some(Command::SendText { text, client_id, .. }) = app.out.pop() else { panic!("nothing was sent") };
        assert_eq!(text, "hello q");
        // it is on screen at once, and the real one takes its place
        assert_eq!(app.message(&client_id).unwrap().ack, Ack::Pending);
        let mut real = message("real", i64::MAX / 2, "hello q");
        real.from_me = true;
        app.on_event(Event::MessageNew { message: real });
        app.on_event(Event::SendResult { client_id: client_id.clone(), ok: true, message_id: Some("real".into()), error: None });
        let open = app.open.as_ref().unwrap();
        assert_eq!(open.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["real"]);
    }

    #[test]
    fn a_message_that_was_not_sent_is_kept_and_can_be_tried_again() {
        let mut app = talking();
        typed(&mut app, "hi");
        press(&mut app, KeyCode::Enter);
        let id = app.open.as_ref().unwrap().messages[0].id.clone();
        app.on_event(Event::SendResult { client_id: id.clone(), ok: false, message_id: None, error: Some("offline".into()) });
        assert!(app.failed.contains(&id));
        app.out.clear();
        app.act(Act::Retry(id));
        assert!(matches!(&app.out[..], [Command::SendText { text, .. }] if text == "hi"));
        assert_eq!(app.open.as_ref().unwrap().messages.len(), 1);
    }

    #[test]
    fn nothing_is_sent_when_nothing_was_written() {
        let mut app = talking();
        typed(&mut app, "   ");
        press(&mut app, KeyCode::Enter);
        assert!(app.out.is_empty());
    }

    #[test]
    fn typing_in_the_list_searches_it() {
        let mut app = App { chats: vec![chat("alex@s.whatsapp.net", 9), chat("quinn@s.whatsapp.net", 5)], ..Default::default() };
        typed(&mut app, "qu");
        assert!(!app.quit);
        assert_eq!(app.visible().len(), 1);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.open.as_ref().unwrap().jid, "quinn@s.whatsapp.net");
        assert_eq!(app.focus, Focus::Write);
        assert!(app.query.text.is_empty());
    }

    #[test]
    fn escape_goes_back_and_never_closes_joney() {
        let mut app = talking();
        app.replying = Some("m".into());
        for _ in 0..8 {
            press(&mut app, KeyCode::Esc);
        }
        assert!(!app.quit && app.replying.is_none());
    }

    #[test]
    fn up_from_an_empty_box_picks_messages_and_typing_comes_back() {
        let mut app = talking();
        for i in 0..3 {
            app.on_event(Event::MessageNew { message: message(&format!("m{i}"), i, "x") });
        }
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.open.as_ref().unwrap().picked.as_deref(), Some("m1"));
        typed(&mut app, "k");
        assert_eq!((app.focus, app.composer.text.as_str()), (Focus::Write, "k"));
    }

    #[test]
    fn a_draft_is_there_when_the_chat_is_opened_again() {
        let mut app = talking();
        typed(&mut app, "half a thou");
        app.open_chat("team@g.us", None);
        assert!(app.composer.text.is_empty());
        app.open_chat(DM, None);
        assert_eq!(app.composer.text, "half a thou");
    }

    #[test]
    fn a_blue_tick_never_goes_grey() {
        let mut app = talking();
        app.on_event(Event::MessageNew { message: message("m", 1, "x") });
        for kind in [Ack::Read, Ack::Delivered] {
            app.on_event(Event::Receipt { message_ids: vec!["m".into()], chat_jid: DM.into(), kind, from_jid: DM.into() });
        }
        assert_eq!(app.message("m").unwrap().ack, Ack::Read);
    }

    #[test]
    fn deleting_asks_first() {
        let mut app = talking();
        let mut mine = message("m", 1, "x");
        mine.from_me = true;
        app.on_event(Event::MessageNew { message: mine });
        app.out.clear();
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Enter);
        let popup = app.popup.as_mut().unwrap();
        popup.at = popup.rows.iter().position(|r| r.label == "Delete for everyone").unwrap();
        press(&mut app, KeyCode::Enter);
        assert!(app.out.is_empty(), "it was only asked about");
        assert_eq!(app.popup.as_ref().unwrap().kind, Kind::Confirm);
        // and what enter does without looking is nothing
        press(&mut app, KeyCode::Enter);
        assert!(app.out.is_empty() && app.popup.is_none());
    }

    #[test]
    fn a_theme_is_tried_on_and_can_be_put_back() {
        let mut app = App::default();
        press(&mut app, KeyCode::F(3));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.theme, 1);
        press(&mut app, KeyCode::Esc);
        assert_eq!((app.theme, app.unsaved), (0, false));
        press(&mut app, KeyCode::F(3));
        typed(&mut app, "marig");
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!((THEMES[app.theme].name, app.unsaved), ("marigold", true));
        let mut next = App::default();
        next.apply_settings(&app.settings());
        assert_eq!(next.theme, app.theme);
        next.apply_settings("{\"theme\": 7}");
        assert_eq!(next.theme, app.theme);
    }

    #[test]
    fn times_are_short_and_a_chat_with_none_has_none() {
        let now = 1_700_000_000_000;
        assert_eq!(chat_time(0, now), "");
        assert!(chat_time(now, now).contains(':'));
        assert_eq!(chat_time(now - 86_400_000, now), "Yesterday");
    }
}
