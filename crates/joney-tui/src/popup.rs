//! Everything that opens over the window. They are all one thing: a title, some
//! words, perhaps a line to type in, and rows to choose from.

use joney_protocol::{Chat, ChatKind, Command, Contact, Message, MessageKind};

use crate::app::{clock, gist};
use crate::text::Field;
use crate::themes::THEMES;

/// How many emoji there are in a row.
pub const ACROSS: usize = 8;

/// What a row or a button does.
#[derive(Debug, Clone)]
pub enum Act {
    Nothing,
    Close,
    Open { jid: String, name: String },
    Help,
    Themes,
    Theme(usize),
    NextTheme,
    ToggleMotion,
    NewChat,
    MainMenu,
    ChatMenu(String),
    /// Open the group card for this group.
    GroupCard(String),
    /// Ask before unlinking this device.
    Unlink,
    /// Go to a message the search found, loading the page around it when it is
    /// older than what the open chat holds.
    LandOn { id: String, ts: joney_protocol::Timestamp },
    /// Open the chat a search over every chat found, at the message it found.
    /// The name comes with it, because a hit can be in a chat this client has
    /// never listed and a header of raw jid would be no help.
    OpenHit { jid: String, name: String, id: String, ts: joney_protocol::Timestamp },
    /// Ask WhatsApp whether a number is on it, then open the chat if it is.
    CheckNumber(String),
    /// The list of starred messages.
    Starred,
    /// The numbers this account has blocked.
    Blocked,
    /// How long this chat's messages last.
    Disappearing(String),
    /// The labels this chat carries, to put one on or take one off.
    ChatLabels(String),
    /// Put a label on this chat, or take it off.
    ToggleLabel { chat_jid: String, label_id: String, on: bool },
    /// The account's labels, and the filter they set.
    Labels,
    /// Compose a poll in the open chat.
    PollCompose,
    /// What happened to one message: its receipts, its star, its edits.
    MessageInfo(String),
    /// The accounts joney holds, and the two things it can ask about them.
    Accounts,
    /// The account's profile and privacy, and the two things this client can change.
    Settings,
    /// What this terminal knows about itself.
    Diagnostics,
    /// The channels this account follows.
    Channels,
    /// What one channel says about itself.
    ChannelCard(String),
    /// Who this chat is with.
    ContactInfo(String),
    /// Post a status.
    Status,
    /// Jump to the last message of a day.
    JumpDate,
    /// Pick several answers on a poll.
    PollVoteMenu(String),
    /// Make a group: a name, and the people to put in it.
    NewGroup,
    /// Join a group from the link someone sent.
    JoinGroup,
    /// Attach a photo or a video to the status being written.
    StatusAttach,
    MessageMenu(String),
    Find,
    Attach,
    /// For the box, or for a message to react to.
    EmojiMenu(Option<String>),
    Emoji(String),
    React(String, String),
    Reply(String),
    /// Go to the message a message answers.
    JumpTo(String),
    Edit(String),
    Copy(String),
    Star(String, bool),
    Forward(String),
    ForwardTo { id: String, to: String, name: String },
    Retry(String),
    Media(String),
    Vote(String, String),
    Pin(String, bool),
    MuteMenu(String),
    /// For so many hours, or not any more.
    Mute(String, Option<i64>),
    Archive(String, bool),
    Unread(String, bool),
    Ask { title: String, note: String, yes: String, then: Box<Command> },
    Send(Command),
    Link,
    LinkByPhone,
    StopLinking,
    Quit,
}

/// A question whose answer is typed in, and what to do with the answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Prompt {
    /// A new label, with the name typed in.
    LabelNew,
    /// A photo or video to post with a status, by path.
    StatusPhoto,
    /// The name contacts see.
    ProfileName,
    /// The line under that name.
    ProfileAbout,
    /// A new name for the label with this id.
    LabelRename(String),
    /// The link to a group to join.
    JoinLink,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Menu,
    Help,
    /// The theme to go back to if none is chosen.
    Themes { was: usize },
    Emoji,
    Contacts,
    Forward,
    Find,
    Attach,
    Phone,
    Confirm,
    /// A question whose answer is typed in. What to do with it is `Popup::intent`.
    Prompt,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub label: String,
    pub detail: String,
    pub act: Act,
    /// It takes something away.
    pub grave: bool,
    /// It names a group of rows rather than being one: a chat in a search over
    /// every chat. It is drawn as a heading and cannot be chosen, so the cursor
    /// steps over it.
    pub heading: bool,
}

impl Row {
    pub(crate) fn new(label: impl Into<String>, detail: impl Into<String>, act: Act) -> Row {
        Row { label: label.into(), detail: detail.into(), act, grave: false, heading: false }
    }

    /// A row that names a group of the rows under it. Its act is never taken:
    /// nothing can choose it, and a click on it lands on the row below.
    pub(crate) fn head(label: impl Into<String>, detail: impl Into<String>) -> Row {
        Row { heading: true, ..Row::new(label, detail, Act::Close) }
    }

    fn grave(label: &str, act: Act) -> Row {
        Row { grave: true, ..Row::new(label, "", act) }
    }
}

#[derive(Debug, Clone)]
pub struct Popup {
    pub kind: Kind,
    pub title: String,
    pub note: String,
    pub field: Option<Field>,
    pub placeholder: &'static str,
    pub rows: Vec<Row>,
    /// Which of the rows that are showing is chosen.
    pub at: usize,
    /// The last thing that was searched for.
    pub asked: String,
    /// Where it was opened from, when that was a click.
    pub near: Option<(u16, u16)>,
    /// The chats marked to forward to, when this is a forward picker.
    pub marked: Vec<String>,
    /// What to do with what is typed in, when this is a prompt.
    pub intent: Option<Prompt>,
}

impl Popup {
    fn new(kind: Kind, title: impl Into<String>, rows: Vec<Row>) -> Popup {
        Popup { kind, title: title.into(), note: String::new(), field: None, placeholder: "", rows, at: 0, asked: String::new(), near: None, marked: Vec::new(), intent: None }
    }

    fn typed(mut self, placeholder: &'static str) -> Popup {
        (self.field, self.placeholder) = (Some(Field::default()), placeholder);
        self
    }

    fn noted(mut self, note: impl Into<String>) -> Popup {
        self.note = note.into();
        self
    }

    pub fn is_grid(&self) -> bool {
        self.kind == Kind::Emoji
    }

    /// The rows that match what is typed. A search has already been answered by
    /// the daemon, and is not filtered twice.
    pub fn showing(&self) -> Vec<&Row> {
        let wanted = match (&self.kind, &self.field) {
            (Kind::Find, _) | (_, None) => String::new(),
            (_, Some(field)) => field.text.trim().to_lowercase(),
        };
        self.rows
            .iter()
            .filter(|r| wanted.is_empty() || r.label.to_lowercase().contains(&wanted) || r.detail.to_lowercase().contains(&wanted))
            .collect()
    }

    pub fn chosen(&self) -> Option<&Row> {
        let rows = self.showing();
        // a heading is a name, not something to choose: the cursor steps over it
        let at = rows
            .iter()
            .enumerate()
            .skip(self.at)
            .find(|(_, row)| !row.heading)
            .map(|(i, _)| i)?;
        rows.get(at).copied()
    }

    /// Move to the newest hit of the next group, or of the one before it. The
    /// heading names a chat and the row under it is that chat's newest hit, so
    /// the cursor lands on the row rather than on the name. It wraps, because a
    /// group walked off the end should come back round rather than stop dead.
    pub fn next_group(&mut self, by: isize) {
        let rows = self.showing();
        let heads: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.heading)
            .map(|(i, _)| i)
            .collect();
        if heads.is_empty() {
            return;
        }
        // the group the cursor is in: the last heading at or before it
        let here = heads.iter().rposition(|i| *i <= self.at).unwrap_or(0) as isize;
        let group = (here + by).rem_euclid(heads.len() as isize) as usize;
        self.at = (heads[group] + 1).min(rows.len() - 1);
    }

    pub fn step(&mut self, by: isize) {
        let rows = self.showing();
        let order: Vec<usize> = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| !row.heading)
            .map(|(i, _)| i)
            .collect();
        if order.is_empty() {
            return;
        }
        // from a heading the step lands on the first row under it, not past it
        let here = order
            .iter()
            .position(|i| *i >= self.at)
            .unwrap_or(order.len() - 1);
        let next = here.saturating_add_signed(by).min(order.len() - 1);
        self.at = order[next];
    }

    // -- the ones there are ----------------------------------------------------

    pub fn main_menu(motion: bool) -> Popup {
        Popup::new(Kind::Menu, "joney", vec![
            Row::new("New chat", "Ctrl+N", Act::NewChat),
            Row::new("New group", "", Act::NewGroup),
            Row::new("Join a group", "", Act::JoinGroup),
            Row::new("Themes", "F3", Act::Themes),
            Row::new(if motion { "Turn motion off" } else { "Turn motion on" }, "", Act::ToggleMotion),
            Row::new("Link a phone", "", Act::Link),
            Row::new("Accounts", "", Act::Accounts),
            Row::new("Unlink this device", "", Act::Unlink),
            Row::new("Starred messages", "", Act::Starred),
            Row::new("Blocked numbers", "", Act::Blocked),
            Row::new("Labels", "", Act::Labels),
            Row::new("Channels", "", Act::Channels),
            Row::new("Post a status", "", Act::Status),
            Row::new("Settings", "", Act::Settings),
            Row::new("Diagnostics", "", Act::Diagnostics),
            Row::new("Help", "F1", Act::Help),
            Row::new("Quit", "Ctrl+Q", Act::Quit),
        ])
    }

    pub fn themes(was: usize) -> Popup {
        let rows = THEMES.iter().enumerate().map(|(i, t)| Row::new(t.name, t.about, Act::Theme(i))).collect();
        let mut popup = Popup::new(Kind::Themes { was }, "Themes", rows).typed("Search themes");
        popup.at = was;
        popup
    }

    pub fn help() -> Popup {
        let row = |key: &str, what: &str| Row::new(what, key, Act::Close);
        Popup::new(Kind::Help, "How joney works", vec![
            row("just type", "Write to the open chat"),
            row("Enter", "Send, or open what is chosen"),
            row("Shift+Enter", "Start a new line"),
            row("Esc", "Go back"),
            row("Tab", "Switch between chats and writing"),
            row("Up", "Choose a message, then Enter for its menu"),
            row("Alt+Up / Down", "Go to the next chat"),
            row("Page Up / Down", "Scroll"),
            row("Ctrl+K", "Go to the chat list"),
            row("Ctrl+F", "Search this chat or every chat"),
            row("Ctrl+Shift+F", "Search every chat"),
            row("Ctrl+N", "Start a new chat"),
            row("Ctrl+E", "Emoji"),
            row("Ctrl+O", "Send a file"),
            row("F2 / F3", "Next theme / all themes"),
            row("Ctrl+Q", "Quit"),
        ])
        .noted("You can click anything. Right-click a chat or a message for its menu.")
    }

    pub fn contacts() -> Popup {
        Popup::new(Kind::Contacts, "New chat", Vec::new()).typed("Search your contacts").noted("Getting your contacts…")
    }

    pub fn fill_contacts(&mut self, mut contacts: Vec<Contact>) {
        contacts.sort_by_key(|c| c.name.to_lowercase());
        self.note = if contacts.is_empty() { "No contacts came back from your phone.".into() } else { String::new() };
        self.rows = contacts
            .into_iter()
            .map(|c| {
                let name = if c.name.is_empty() { c.phone.clone() } else { c.name };
                Row::new(name.clone(), c.phone, Act::Open { jid: c.jid, name })
            })
            .collect();
    }

    pub fn find() -> Popup {
        Popup::new(Kind::Find, "Search this chat", Vec::new()).typed("What are you looking for?").noted("Type a word and press Enter.")
    }

    pub fn find_everywhere() -> Popup {
        Popup::new(Kind::Find, "Search every chat", Vec::new())
            .typed("What are you looking for?")
            .noted("Type a word and press Enter.")
    }

    pub fn searching(&mut self, what: String) {
        self.note = format!("Looking for \"{what}\"…");
        self.asked = what;
        self.rows.clear();
    }

    pub fn fill_found(&mut self, found: &[Message]) {
        self.note = match found.len() {
            0 => format!("Nothing here says \"{}\".", self.asked),
            1 => "1 message".into(),
            n => format!("{n} messages"),
        };
        self.at = 0;
        self.rows = found
            .iter()
            .map(|m| {
                let who = if m.from_me { "You" } else { &m.sender_name };
                let said = gist(m);
                Row::new(
                    joney_protocol::one_line(&said, 80),
                    format!("{who}, {}", clock(m.ts)),
                    Act::LandOn { id: m.id.clone(), ts: m.ts },
                )
            })
            .collect();
    }

    /// What a search over every chat found. Each row names its chat, because
    /// two chats can say the same thing and the row has to say which one it is.
    pub fn fill_hits(&mut self, found: &[joney_protocol::SearchHit]) {
        self.note = match found.len() {
            0 => format!("Nothing anywhere says \"{}\".", self.asked),
            1 => "1 message".into(),
            n => format!("{n} messages"),
        };
        self.at = 0;
        // Grouped by chat, the way the web does it: the chat's name and how many
        // of its messages matched, then those messages. The daemon's order is
        // kept, so each chat's hits stay newest first.
        let mut rows: Vec<Row> = Vec::new();
        for (jid, name, hits) in groups(found.iter().map(|hit| (hit.chat_jid.as_str(), hit.chat_name.as_str()))) {
            rows.push(Row::head(
                name,
                match hits {
                    1 => String::from("1 hit"),
                    n => format!("{n} hits"),
                },
            ));
            for hit in found.iter().filter(|hit| hit.chat_jid == jid) {
                let m = &hit.message;
                let said = gist(m);
                rows.push(Row::new(
                    joney_protocol::one_line(&said, 60),
                    format!("{}, {}", said_by(m), clock(m.ts)),
                    Act::OpenHit {
                        jid: hit.chat_jid.clone(),
                        name: hit.chat_name.clone(),
                        id: m.id.clone(),
                        ts: m.ts,
                    },
                ));
            }
        }
        self.rows = rows;
        // a number is not a word to look for: the web offers to message it, and
        // so does this, above whatever the search found
        if let Some(phone) = Popup::number_in(&self.asked) {
            self.rows
                .insert(0, Row::new(format!("Message +{phone}"), "", Act::CheckNumber(phone)));
        }
        if self.rows.is_empty() {
            self.rows.push(Row::new("Close", "", Act::Close));
        }
    }

/// Who said it, in the words a row uses: "me" for the account's own messages,
/// the name the daemon sent, or the number when it sent none.
fn said_by(m: &joney_protocol::Message) -> String {
    if m.from_me {
        return String::from("me");
    }
    if m.sender_name.trim().is_empty() {
        return format!("+{}", joney_protocol::phone_of(&m.sender_jid));
    }
    m.sender_name.clone()
}

/// The chats a search over every chat answered from, in the order they first
/// answered, each with how many of its messages matched. Pure, so the grouping
/// can be tested without a whole message behind it.
fn groups<'a, I>(found: I) -> Vec<(&'a str, &'a str, usize)>
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut out: Vec<(&str, &str, usize)> = Vec::new();
    for (jid, name) in found {
        match out.iter_mut().find(|(known, _, _)| *known == jid) {
            Some((_, _, count)) => *count += 1,
            None => out.push((jid, name, 1)),
        }
    }
    out
}

/// The digits of a phone number, when what was typed is one. WhatsApp takes a
/// number with its country code and no punctuation, so that is what is asked
/// about; anything else is a word to search for.
pub fn number_in(asked: &str) -> Option<String> {
    let digits: String = asked.chars().filter(|c| !matches!(c, ' ' | '-' | '(' | ')' | '+')).collect();
    let looks = !digits.is_empty()
        && digits.chars().all(|c| c.is_ascii_digit())
        && (7..=15).contains(&digits.len());
    looks.then_some(digits)
}

    pub fn attach() -> Popup {
        Popup::new(Kind::Attach, "Send a file", Vec::new())
            .typed("C:\\Users\\you\\Pictures\\photo.jpg")
            .noted("Paste or drag in where the file is, then press Enter. What you had written goes with it.")
    }

    pub fn phone() -> Popup {
        Popup::new(Kind::Phone, "Link with your phone number", Vec::new())
            .typed("919876543210")
            .noted("Your number with its country code. You will get a code to type into WhatsApp.")
    }

    pub fn forward(id: &str, chats: &[Chat]) -> Popup {
        let rows = chats
            .iter()
            .filter(|c| matches!(c.kind, ChatKind::Dm | ChatKind::Group))
            .map(|c| Row::new(c.name.clone(), "", Act::ForwardTo { id: id.into(), to: c.jid.clone(), name: c.name.clone() }))
            .collect();
        Popup::new(Kind::Forward, "Forward to", rows).typed("Search your chats")
    }

    /// A question with one line to type the answer on. The `intent` is what the
    /// answer is for, so the popup does not have to guess from its title.
    pub fn prompt(intent: Prompt, title: impl Into<String>, placeholder: &'static str) -> Popup {
        let mut popup = Popup::new(Kind::Prompt, title, Vec::new()).typed(placeholder);
        popup.intent = Some(intent);
        popup
    }
    /// Mark or unmark the row under the cursor. Only a forward picker marks: the
    /// mark is the chat that row would send to, and the row says so in its detail
    /// slot so the state is readable before enter.
    pub fn mark(&mut self) {
        if self.kind != Kind::Forward {
            return;
        }
        let to = match self.rows.get(self.at).map(|row| &row.act) {
            Some(Act::ForwardTo { to, .. }) => to.clone(),
            _ => return,
        };
        let marked = match self.marked.iter().position(|jid| jid == &to) {
            Some(index) => {
                self.marked.remove(index);
                false
            }
            None => {
                self.marked.push(to);
                true
            }
        };
        if let Some(row) = self.rows.get_mut(self.at) {
            row.detail = if marked { String::from("marked") } else { String::new() };
        }
    }

    /// The title with the number of marked chats on it. The count sits on the
    /// border so it is read before enter commits, not after.
    pub fn heading(&self) -> String {
        match self.marked.len() {
            0 => self.title.clone(),
            n => format!("{} · {} marked", self.title, n),
        }
    }

    /// The message to send and every chat marked for it, when enter should go to
    /// the marked set rather than to the row under the cursor.
    pub fn take_forward(&mut self) -> Option<(String, Vec<String>)> {
        if self.kind != Kind::Forward || self.marked.is_empty() {
            return None;
        }
        let id = self.rows.iter().find_map(|row| match &row.act {
            Act::ForwardTo { id, .. } => Some(id.clone()),
            _ => None,
        })?;
        Some((id, std::mem::take(&mut self.marked)))
    }
    /// Nothing is chosen for you: the safe answer is the one enter gives.
    pub fn confirm(title: &str, note: &str, yes: &str, then: Command) -> Popup {
        Popup::new(Kind::Confirm, title, vec![Row::new("Cancel", "", Act::Close), Row::grave(yes, Act::Send(then))]).noted(note)
    }

    pub fn mute(jid: &str) -> Popup {
        Popup::new(Kind::Menu, "Mute for", vec![
            Row::new("8 hours", "", Act::Mute(jid.into(), Some(8))),
            Row::new("A week", "", Act::Mute(jid.into(), Some(168))),
            Row::new("Always", "", Act::Mute(jid.into(), Some(87_600))),
        ])
    }

    /// The labels a chat can carry, with the ones it already has marked. Enter
    /// puts one on or takes one off and the picker stays open, as it does on the
    /// web.
    pub fn chat_labels(chat: &Chat, labels: &[joney_protocol::Label]) -> Popup {
        if labels.is_empty() {
            return Popup::new(
                Kind::Menu,
                "Labels",
                vec![Row::new("No labels yet", "make one", Act::Labels)],
            )
            .noted("a label is made in the labels card, then put on a chat from here");
        }
        let rows = labels
            .iter()
            .map(|label| {
                let on = chat.labels.iter().any(|has| has == &label.id);
                Row::new(
                    label.name.clone(),
                    if on { "on" } else { "" },
                    Act::ToggleLabel {
                        chat_jid: chat.jid.clone(),
                        label_id: label.id.clone(),
                        on: !on,
                    },
                )
            })
            .collect();
        Popup::new(Kind::Menu, format!("Labels for {}", chat.name), rows)
            .noted("enter puts the label on or takes it off")
    }

    pub fn chat_menu(chat: &Chat) -> Popup {
        let jid = || chat.jid.clone();
        let muted = chat.muted_until.is_some_and(|until| until > chrono::Utc::now().timestamp_millis());
        let mut rows = vec![
            Row::new(if chat.pinned { "Unpin" } else { "Pin to the top" }, "", Act::Pin(jid(), !chat.pinned)),
            if muted {
                Row::new("Unmute", "", Act::Mute(jid(), None))
            } else {
                Row::new("Mute", "", Act::MuteMenu(jid()))
            },
            Row::new(if chat.unread { "Mark as read" } else { "Mark as unread" }, "", Act::Unread(jid(), !chat.unread)),
            Row::new(if chat.archived { "Take out of the archive" } else { "Archive" }, "", Act::Archive(jid(), !chat.archived)),
        ];
        if chat.kind == joney_protocol::ChatKind::Group {
            rows.push(Row::new("Group info", "", Act::GroupCard(jid())));
        }
        if chat.kind == joney_protocol::ChatKind::Dm {
            rows.push(Row::new("Contact info", "", Act::ContactInfo(jid())));
        }
        if chat.kind == joney_protocol::ChatKind::Channel {
            rows.push(Row::new("Channel info", "", Act::ChannelCard(jid())));
        }
        rows.push(Row::new("Labels", "", Act::ChatLabels(jid())));
        rows.push(Row::new(
            "Disappearing messages",
            "",
            Act::Disappearing(jid()),
        ));
        rows.push(Row::grave("Clear messages", Act::Ask {
            title: format!("Clear {}?", chat.name),
            note: "Every message in this chat goes from joney. Your phone keeps them.".into(),
            yes: "Clear".into(),
            then: Box::new(Command::ChatClear { chat_jid: jid() }),
        }));
        rows.push(Row::grave("Delete chat", Act::Ask {
            title: format!("Delete {}?", chat.name),
            note: "The chat goes from joney and from your phone. The other side keeps theirs.".into(),
            yes: "Delete".into(),
            then: Box::new(Command::ChatDelete { chat_jid: jid() }),
        }));
        Popup::new(Kind::Menu, chat.name.clone(), rows)
    }

    pub fn message_menu(m: &Message, failed: bool) -> Popup {
        let id = || m.id.clone();
        let delete_here = Act::Ask {
            title: "Delete for you?".into(),
            note: "It goes from joney. Everybody else still has it.".into(),
            yes: "Delete".into(),
            then: Box::new(Command::DeleteLocal { chat_jid: m.chat_jid.clone(), message_id: id() }),
        };
        let mut rows = Vec::new();
        if failed {
            rows.push(Row::new("Try again", "", Act::Retry(id())));
            rows.extend(m.text.clone().map(|t| Row::new("Copy", "", Act::Copy(t))));
            rows.push(Row::grave("Delete", Act::Send(Command::DeleteLocal { chat_jid: m.chat_jid.clone(), message_id: id() })));
            return Popup::new(Kind::Menu, "This wasn't sent", rows);
        }
        if m.kind != MessageKind::Revoked && m.kind != MessageKind::System {
            rows.push(Row::new("Reply", "", Act::Reply(id())));
            if let Some(answered) = m.reply_to.clone() {
                rows.push(Row::new("Go to the message it answers", "", Act::JumpTo(answered)));
            }
            rows.push(Row::new("React", "", Act::EmojiMenu(Some(id()))));
            if m.media.is_some() {
                rows.push(Row::new("Open", "", Act::Media(id())));
            }
            // A voice note is the one message whose read receipt is "played", and
            // the phone never guesses it: only the person who heard it can say so.
            if m.kind == MessageKind::Voice {
                rows.push(Row::new("Say it was played", "", Act::Send(Command::MarkPlayed {
                    chat_jid: m.chat_jid.clone(),
                    message_id: id(),
                })));
            }
            // One answer is a row per option; several answers is the picker,
            // because a menu can only send one thing at a time and a poll that
            // takes two needs two choices sent together.
            if let Some(poll) = &m.poll {
                if poll.max_answers > 1 {
                    rows.push(Row::new("Pick answers", "", Act::PollVoteMenu(id())));
                } else {
                    for option in &poll.options {
                        rows.push(Row::new(
                            format!("Vote for {}", option.name),
                            "",
                            Act::Vote(id(), option.name.clone()),
                        ));
                    }
                }
            }
            rows.extend(m.text.clone().map(|t| Row::new("Copy", "", Act::Copy(t))));
            rows.push(Row::new("Forward", "", Act::Forward(id())));
            rows.push(Row::new(if m.starred { "Take the star off" } else { "Star" }, "", Act::Star(id(), !m.starred)));
            if m.from_me {
                rows.push(Row::new("Message info", "", Act::MessageInfo(id())));
            }
            // whatsapp lets a message be changed for fifteen minutes
            let age = chrono::Utc::now().timestamp_millis() - m.ts;
            if m.from_me && m.kind == MessageKind::Text && age < 15 * 60_000 {
                rows.push(Row::new("Edit", "", Act::Edit(id())));
            }
        }
        rows.push(Row::grave("Delete for me", delete_here));
        if m.from_me && m.kind != MessageKind::Revoked {
            rows.push(Row::grave("Delete for everyone", Act::Ask {
                title: "Delete for everyone?".into(),
                note: "It goes from every phone in this chat. They will see that a message was deleted.".into(),
                yes: "Delete".into(),
                then: Box::new(Command::Revoke { chat_jid: m.chat_jid.clone(), message_id: id() }),
            }));
        }
        Popup::new(Kind::Menu, joney_protocol::one_line(&gist(m), 30), rows)
    }

    pub fn emoji(to: Option<String>) -> Popup {
        let rows = EMOJI
            .iter()
            .map(|(emoji, words)| {
                let act = match &to {
                    Some(id) => Act::React(id.clone(), (*emoji).into()),
                    None => Act::Emoji((*emoji).into()),
                };
                Row::new(*emoji, *words, act)
            })
            .collect();
        Popup::new(Kind::Emoji, if to.is_some() { "React" } else { "Emoji" }, rows).typed("Search, like heart or laugh")
    }
}

/// The ones people send, the usual reactions first. All of them are two cells
/// wide in every terminal, which the ones made of several parts are not.
#[rustfmt::skip]
const EMOJI: &[(&str, &str)] = &[
    ("👍", "thumbs up yes ok like"), ("💛", "heart love yellow"), ("😂", "laugh cry funny lol"), ("😮", "wow surprised shock"),
    ("😢", "sad cry tear"), ("🙏", "please thanks pray"), ("🔥", "fire hot lit"), ("🎉", "party tada congratulations"),
    ("😀", "happy smile grin"), ("😄", "happy smile laugh"), ("😅", "sweat phew nervous laugh"), ("🤣", "rofl laugh floor"),
    ("😊", "blush smile warm"), ("😉", "wink"), ("😍", "love heart eyes"), ("😘", "kiss love"),
    ("🥰", "love hearts smile"), ("😋", "yum tasty"), ("😎", "cool sunglasses"), ("🤔", "thinking hmm"),
    ("🙄", "eye roll"), ("😴", "sleep tired"), ("😭", "sob cry loud"), ("😡", "angry mad"),
    ("🤯", "mind blown"), ("😱", "scream scared"), ("🥺", "pleading please puppy"), ("😬", "grimace awkward"),
    ("🤗", "hug"), ("🤝", "handshake deal"), ("🫡", "salute yes sir"), ("🤷", "shrug dunno"),
    ("👎", "thumbs down no"), ("👏", "clap applause"), ("🙌", "hooray hands"), ("💪", "strong muscle"),
    ("👀", "eyes look"), ("👋", "wave hello bye"), ("🤞", "fingers crossed luck"), ("👌", "ok perfect"),
    ("💔", "broken heart"), ("💙", "heart blue love"), ("💚", "heart green love"), ("💜", "heart purple love"),
    ("💯", "hundred perfect"), ("✨", "sparkles nice"), ("⭐", "star"), ("🎂", "cake birthday"),
    ("🎁", "gift present"), ("🌸", "flower blossom"), ("🌙", "moon night"), ("🌈", "rainbow"),
    ("☕", "coffee tea chai"), ("🍕", "pizza food"), ("🍻", "beer cheers"), ("🍔", "burger food"),
    ("🐶", "dog"), ("🐱", "cat"), ("🐟", "fish koi"), ("🚀", "rocket ship launch"),
    ("🚗", "car drive"), ("🏠", "home house"), ("📍", "pin place here"), ("📞", "phone call"),
    ("💻", "laptop computer work"), ("📷", "camera photo"), ("🎵", "music note song"), ("⏰", "alarm clock time"),
    ("✅", "done check yes"), ("❌", "no cross wrong"), ("❓", "question what"), ("💤", "sleep zzz"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_over_every_chat_names_each_chat_once_and_counts_its_hits() {
        let found = groups([
            ("design", "Design crew"),
            ("accounts", "Accounts"),
            ("design", "Design crew"),
        ]);
        assert_eq!(
            found,
            vec![("design", "Design crew", 2), ("accounts", "Accounts", 1)],
            "a chat appears once, where it first answered, with every hit counted"
        );
    }

    #[test]
    fn ctrl_g_lands_on_the_first_hit_of_each_group() {
        let mut popup = Popup::new(
            Kind::Find,
            "Search every chat",
            vec![
                Row::head("Design crew", "2 hits"),
                Row::new("the invoice is attached", "rahul, 12:01", Act::Close),
                Row::new("sent the invoice on", "me, 12:04", Act::Close),
                Row::head("Accounts", "1 hit"),
                Row::new("invoice paid, thanks", "priya, 09:12", Act::Close),
            ],
        );
        popup.next_group(1);
        assert_eq!(
            popup.chosen().map(|row| row.label.as_str()),
            Some("invoice paid, thanks"),
            "the next group's newest hit"
        );
        popup.next_group(1);
        assert_eq!(
            popup.chosen().map(|row| row.label.as_str()),
            Some("the invoice is attached"),
            "walking off the end comes back round to the first group"
        );
        popup.next_group(-1);
        assert_eq!(
            popup.chosen().map(|row| row.label.as_str()),
            Some("invoice paid, thanks"),
            "and back the other way"
        );
    }

    #[test]
    fn the_cursor_steps_over_a_heading_rather_than_choosing_it() {
        let mut popup = Popup::new(
            Kind::Find,
            "Search every chat",
            vec![
                Row::head("Design crew", "2 hits"),
                Row::new("the invoice is attached", "rahul, 12:01", Act::Close),
                Row::new("sent the invoice on", "me, 12:04", Act::Close),
                Row::head("Accounts", "1 hit"),
                Row::new("invoice paid, thanks", "priya, 09:12", Act::Close),
            ],
        );
        // it opens on the first row that can be chosen, not on the heading
        assert_eq!(
            popup.chosen().map(|row| row.label.as_str()),
            Some("the invoice is attached")
        );
        popup.step(1);
        assert_eq!(
            popup.chosen().map(|row| row.label.as_str()),
            Some("sent the invoice on")
        );
        // and the next step lands under the second heading rather than on it
        popup.step(1);
        assert_eq!(
            popup.chosen().map(|row| row.label.as_str()),
            Some("invoice paid, thanks")
        );
        popup.step(1);
        assert_eq!(
            popup.chosen().map(|row| row.label.as_str()),
            Some("invoice paid, thanks"),
            "the last row is the end of the list"
        );
    }

    #[test]
    fn a_number_is_read_out_of_what_was_typed() {
        assert_eq!(number_in("919876543210").as_deref(), Some("919876543210"));
        assert_eq!(
            number_in("+91 98765 43210").as_deref(),
            Some("919876543210"),
            "the spaces a number is written with are not part of it"
        );
        assert_eq!(number_in("+91-98765-43210").as_deref(), Some("919876543210"));
        assert_eq!(number_in("(91) 98765 43210").as_deref(), Some("919876543210"));
        assert_eq!(number_in("hello"), None, "a word is a word to search for");
        assert_eq!(number_in("12345"), None, "five digits is not a number to message");
        assert_eq!(number_in(""), None);
    }

    #[test]
    fn every_emoji_offered_is_two_cells_wide() {
        for (emoji, _) in EMOJI {
            assert_eq!(crate::text::width(emoji), 2, "{emoji}");
        }
    }

    #[test]
    fn rows_are_found_by_what_they_say_or_what_they_mean() {
        let mut popup = Popup::emoji(None);
        popup.field = Some(Field::with("fire"));
        assert_eq!(popup.chosen().unwrap().label, "🔥");
        popup.field = Some(Field::with("no such thing"));
        assert!(popup.chosen().is_none());
        popup.step(5);
        assert_eq!(popup.at, 0);
    }

    #[test]
    fn asking_starts_on_the_answer_that_does_nothing() {
        let popup = Popup::confirm("Sure?", "", "Yes", Command::DaemonStatus);
        assert!(matches!(popup.chosen().unwrap().act, Act::Close));
    }
}
