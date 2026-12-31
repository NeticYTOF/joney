//!
//! The group card (ui-spec 10.15): what the group says about itself, and who is
//! in it.
//!
//! The card reads a group and changes it. Everything that changes it is a
//! separate action with its own confirm - a member change, a rename, the rules,
//! the topic, the photo, leaving - and the screen answers each one with what the
//! server now reports rather than with what was asked for.

use joney_protocol::{GroupInfo, GroupParticipant};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::tile::centred;
use crate::themes::Skin;
use crate::ui::{card, truncate};

/// How many members are on screen at once.
pub const VISIBLE: usize = 14;

/// The most characters a group's name can carry: WhatsApp's own limit,
/// counted in characters rather than bytes.
pub const MAX_GROUP_NAME_CHARS: usize = 100;

/// The most characters a group's description can carry: WhatsApp's own limit,
/// counted in characters rather than bytes.
pub const MAX_GROUP_TOPIC_CHARS: usize = 512;

/// What to call one member: the name the server sent, or their number when it
/// sent none. A raw jid is a wire address - "9199...@s.whatsapp.net" - and a
/// person reading the list wants the number, not the server it lives on.
fn member_name(person: &joney_protocol::GroupParticipant) -> String {
    let name = person.name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    crate::ui::bare_jid(&person.jid)
}

/// The card, as the screen holds it.
#[derive(Debug, Clone, Default)]
pub struct GroupCard {
    pub jid: String,
    /// The group's own description, once it has arrived.
    pub info: Option<GroupInfo>,
    /// Why it did not arrive, when it did not.
    pub error: Option<String>,
    /// Which member the cursor is on. Only used for scrolling the list.
    pub selected: usize,
    /// Whether leaving has been asked for and is waiting for a second press.
    pub leaving: bool,
    /// A change to a member that is waiting for a second press, and the member it
    /// is for. Changing who is in a group changes the account, so one key must
    /// not do it.
    pub asking: Option<(Change, String)>,
    /// The numbers being typed to add, while they are being typed.
    pub adding: Option<String>,
    /// Whether the people being typed should be sent an invite instead of added
    /// silently. Adding is what people usually mean; the invite is the half that
    /// gets skipped when someone's privacy settings stop the add, and the person
    /// typing the numbers is the only one who can choose it.
    pub add_with_invite: bool,
    /// The group's invite link, once the server has answered with one. Asking
    /// for it changes nothing, so no second press is involved.
    pub invite: Option<String>,
    /// Who is waiting to be let in, once the server has answered. Asking for
    /// the list changes nothing either, so it needs no second press.
    pub requests: Option<Vec<GroupParticipant>>,
    /// Which person waiting to join the cursor is on.
    pub request_cursor: usize,
    /// A join request waiting for a second press: whether the press would let
    /// them in, and who it is for. Letting someone into a group changes the
    /// account, so one key must not do it.
    pub asking_request: Option<(bool, String)>,
    /// The new name being typed, while it is being typed. It starts as the name
    /// the group has, so a small correction is a small edit.
    pub naming: Option<String>,
    /// A rule change waiting for a second press. A group's rules are the
    /// account's, not this device's, so one key must not change them.
    pub pending_rule: Option<Rule>,
    /// The topic being typed, while it is being typed. It starts as the topic
    /// the group has, and an empty box deletes the description.
    pub topic_edit: Option<String>,
}

/// One of the group's own rules, as the card is about to change it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    Locked,
    Announce,
    JoinApproval,
    MemberAdd,
}

impl Rule {
    /// The key that asks for it.
    pub fn key(self) -> &'static str {
        match self {
            Rule::Locked => "L",
            Rule::Announce => "A",
            Rule::JoinApproval => "J",
            Rule::MemberAdd => "M",
        }
    }

    /// What the second press would do, in the card's own words, given what the
    /// group says now.
    pub fn sentence(self, on: bool) -> &'static str {
        match (self, on) {
            (Rule::Locked, false) => "lock the group's info to admins",
            (Rule::Locked, true) => "let everyone change the group's info",
            (Rule::Announce, false) => "let only admins post",
            (Rule::Announce, true) => "let everyone post",
            (Rule::JoinApproval, false) => "make joining need approval",
            (Rule::JoinApproval, true) => "let anyone join",
            (Rule::MemberAdd, false) => "let only admins add people",
            (Rule::MemberAdd, true) => "let everyone add people",
        }
    }

    /// The field the daemon takes for this rule.
    pub fn field(self) -> joney_protocol::GroupField {
        match self {
            Rule::Locked => joney_protocol::GroupField::Locked,
            Rule::Announce => joney_protocol::GroupField::Announce,
            Rule::JoinApproval => joney_protocol::GroupField::JoinApproval,
            Rule::MemberAdd => joney_protocol::GroupField::MemberAddMode,
        }
    }

    /// The value the server takes for this rule. Three of them are a bool; who
    /// may add people is one of whatsmeow's own two words, so the card says the
    /// word rather than translating it into a flag the daemon would have to
    /// translate back.
    pub fn value(self, on: bool) -> String {
        match self {
            Rule::MemberAdd => {
                if on {
                    String::from("admin_add")
                } else {
                    String::from("all_member_add")
                }
            }
            _ => on.to_string(),
        }
    }
}

/// A change to who is in the group, as the card is about to make it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Remove,
    Promote,
    Demote,
}

impl Change {
    /// The key that asks for it.
    pub fn key(self) -> &'static str {
        match self {
            Change::Remove => "r",
            Change::Promote | Change::Demote => "p",
        }
    }

    /// What the second press would do, in the card's own words, so the sentence
    /// names the member rather than a verb the person has to map onto a row.
    pub fn sentence(self, name: &str) -> String {
        match self {
            Change::Remove => format!("remove {name}"),
            Change::Promote => format!("make {name} an admin"),
            Change::Demote => format!("stop {name} being an admin"),
        }
    }
}

impl GroupCard {
    pub fn loading(jid: String) -> GroupCard {
        GroupCard {
            jid,
            ..Default::default()
        }
    }

    pub fn set_info(&mut self, info: GroupInfo) {
        self.selected = self.selected.min(info.participants.len().saturating_sub(1));
        self.info = Some(info);
        self.error = None;
        // The answer is the group as it is now, so a question asked before it
        // arrived was about a list that has been replaced.
        self.asking = None;
        // A rename that has been answered is done, and the card now carries the
        // name the server accepted.
        self.naming = None;
        // A rule that has been answered is done too: the answer is the group as
        // the server reports it, which is what the question was about.
        self.pending_rule = None;
        // And a topic edit is done once the group answers with its own topic.
        self.topic_edit = None;
        // A reading of the group says nothing about who is waiting, and a list
        // read before it may be out of date, so it is dropped rather than shown
        // as if it were current.
        self.close_requests();
    }

    pub fn set_invite(&mut self, link: String) {
        self.invite = Some(link);
    }

    /// The people waiting to be let in. An empty list is a real answer: it says
    /// nobody is waiting, which is not the same as not having asked.
    pub fn set_requests(&mut self, people: Vec<GroupParticipant>) {
        self.request_cursor = self.request_cursor.min(people.len().saturating_sub(1));
        self.requests = Some(people);
        // The list is the server's answer, so a question asked before it arrived
        // was about a row that has since been replaced.
        self.asking_request = None;
    }

    /// The person waiting to join under the cursor, if the list is open.
    pub fn chosen_request(&self) -> Option<&GroupParticipant> {
        self.requests.as_ref()?.get(self.request_cursor)
    }

    pub fn request_down(&mut self) {
        if let Some(people) = &self.requests
            && !people.is_empty()
        {
            self.request_cursor = (self.request_cursor + 1).min(people.len() - 1);
        }
    }

    pub fn request_up(&mut self) {
        self.request_cursor = self.request_cursor.saturating_sub(1);
    }

    /// Ask to let the person under the cursor in, or turn them away. The first
    /// press only asks: who is in a group is the account's, not this device's.
    pub fn ask_request(&mut self, approve: bool) -> Option<(bool, String)> {
        let who = self.chosen_request()?.jid.clone();
        if self.asking_request == Some((approve, who.clone())) {
            self.asking_request = None;
            return Some((approve, who));
        }
        // A second question replaces the first: only one thing waits at a time.
        self.asking_request = Some((approve, who));
        None
    }

    /// Close the waiting list, because it is a reading of the group and a fresh
    /// one is a keystroke away.
    pub fn close_requests(&mut self) {
        self.requests = None;
        self.request_cursor = 0;
        self.asking_request = None;
    }

    /// Start renaming the group, with the name it has already in the box.
    pub fn start_naming(&mut self) {
        self.asking = None;
        self.naming = Some(
            self.info
                .as_ref()
                .map(|info| info.name.clone())
                .unwrap_or_default(),
        );
    }

    /// Start editing the topic, with what the group says already in the box.
    pub fn start_topic(&mut self) {
        self.asking = None;
        self.pending_rule = None;
        self.topic_edit = Some(
            self.info
                .as_ref()
                .and_then(|info| info.topic.clone())
                .unwrap_or_default(),
        );
    }

    pub fn type_topic_char(&mut self, c: char) {
        if let Some(topic) = &mut self.topic_edit {
            topic.push(c);
        }
    }

    pub fn backspace_topic(&mut self) {
        if let Some(topic) = &mut self.topic_edit {
            topic.pop();
        }
    }

    /// The topic to send. Empty is a real answer here: it removes the
    /// description, which is a thing people do.
    pub fn topic_to_set(&self) -> Option<String> {
        self.topic_edit.as_ref().map(|topic| topic.trim().to_string())
    }

    pub fn type_name_char(&mut self, c: char) {
        if let Some(name) = &mut self.naming {
            name.push(c);
        }
    }

    pub fn backspace_name(&mut self) {
        if let Some(name) = &mut self.naming {
            name.pop();
        }
    }

    /// The name to send, if there is one worth sending.
    pub fn name_to_set(&self) -> Option<String> {
        self.naming
            .as_ref()
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
    }

    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
        self.info = None;
        // Nothing can be asked about members the card could not read.
        self.asking = None;
    }

    /// Ask to leave. The first press only asks: leaving a group is not
    /// something a stray key should do.
    pub fn ask_leave(&mut self) -> bool {
        if self.leaving {
            self.leaving = false;
            return true;
        }
        // Leaving replaces any member question: only one thing waits at a time.
        self.asking = None;
        self.leaving = true;
        false
    }

    /// The member under the cursor, if there is one.
    pub fn chosen(&self) -> Option<&GroupParticipant> {
        self.info.as_ref()?.participants.get(self.selected)
    }

    /// A member's name, or its jid when the address book has no name for it.
    fn name_of(&self, jid: &str) -> String {
        self.info
            .as_ref()
            .and_then(|info| info.participants.iter().find(|p| p.jid == jid))
            .map(|p| {
                if p.name.trim().is_empty() {
                    p.jid.clone()
                } else {
                    p.name.clone()
                }
            })
            .unwrap_or_else(|| jid.to_string())
    }

    /// Ask for a change to the member under the cursor. The first press only
    /// asks; the same press again answers yes, and a different one replaces the
    /// question rather than adding to it. Nothing is sent until this returns the
    /// change and the member it is for.
    pub fn ask(&mut self, change: Change) -> Option<(Change, String)> {
        let jid = self.chosen()?.jid.clone();
        if matches!(&self.asking, Some((asked, who)) if *asked == change && *who == jid) {
            self.asking = None;
            return Some((change, jid));
        }
        self.pending_rule = None;
        self.asking = Some((change, jid));
        None
    }

    /// Ask to change one of the group's rules. The first press only asks; the
    /// same press again answers yes, and a different one replaces the question.
    /// Nothing is sent until this returns the rule.
    pub fn ask_rule(&mut self, rule: Rule) -> Option<Rule> {
        if self.pending_rule == Some(rule) {
            self.pending_rule = None;
            return Some(rule);
        }
        self.asking = None;
        self.pending_rule = Some(rule);
        None
    }

    /// What the group says about a rule right now, as the card was told it.
    pub fn rule_is_on(&self, rule: Rule) -> bool {
        match (&self.info, rule) {
            (Some(info), Rule::Locked) => info.is_locked,
            (Some(info), Rule::Announce) => info.is_announce,
            (Some(info), Rule::JoinApproval) => info.is_join_approval_required,
            (Some(info), Rule::MemberAdd) => {
                info.member_add_mode.as_deref() == Some("admin_add")
            }
            _ => false,
        }
    }

    /// Start typing the numbers to add. The prompt replaces any question, so two
    /// presses cannot leave two things waiting.
    pub fn start_adding(&mut self) {
        self.asking = None;
        self.adding = Some(String::new());
        // Each add starts from adding them: an invite is a deliberate choice,
        // not a mode that carries over to the next person.
        self.add_with_invite = false;
    }

    /// Send an invite instead of adding them silently, or back to adding.
    pub fn toggle_invite(&mut self) {
        self.add_with_invite = !self.add_with_invite;
    }

    pub fn type_digit(&mut self, c: char) {
        if let Some(numbers) = &mut self.adding {
            numbers.push(c);
        }
    }

    pub fn backspace_digit(&mut self) {
        if let Some(numbers) = &mut self.adding {
            numbers.pop();
        }
    }

    /// The numbers to add, split the way the new-group card splits them. Nothing
    /// typed is nothing to send.
    pub fn numbers_to_add(&self) -> Option<Vec<String>> {
        let people = crate::groupcreate::split_people(self.adding.as_deref()?);
        if people.is_empty() { None } else { Some(people) }
    }

    pub fn down(&mut self) {
        let count = self
            .info
            .as_ref()
            .map(|info| info.participants.len())
            .unwrap_or(0);
        if self.selected + 1 < count {
            self.selected += 1;
        }
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// The line under the title: the size of the group, said plainly.
    pub fn summary(&self) -> String {
        match &self.info {
            Some(info) => {
                let members = info.participant_count.max(info.participants.len() as u32);
                if info.admin_count > 0 {
                    format!(
                        "{members} members, {} admin{}",
                        info.admin_count,
                        if info.admin_count == 1 { "" } else { "s" }
                    )
                } else {
                    format!("{members} members")
                }
            }
            None => match &self.error {
                Some(_) => "couldn't read this group".to_string(),
                None => "asking the server…".to_string(),
            },
        }
    }

    fn lines(&self, width: usize, rows: usize, s: &Skin) -> Vec<Line<'static>> {
        // the picture sits at the top left, so the first rows start after it
        let lead = usize::from(crate::avatar::CELLS_ACROSS) + 1;
        let mut out = Vec::new();
        // a line that shares its row with the picture has that much less room
        let room = |n: usize| {
            if n < usize::from(crate::avatar::CELLS_DOWN) {
                width.saturating_sub(lead)
            } else {
                width
            }
        };
        out.push(Line::from(Span::styled(
            format!(" {}", truncate(&self.summary(), room(out.len()))),
            Style::default().fg(s.dim.into()),
        )));
        // The group's own rules, said plainly: a person deciding whether to post
        // needs to know before they type, and a locked group cannot be renamed.
        if let Some(info) = &self.info {
            let mut rules: Vec<&str> = Vec::new();
            if info.is_locked {
                rules.push("only admins can change its info");
            }
            if info.is_announce {
                rules.push("only admins can post");
            }
            if info.is_join_approval_required {
                rules.push("joining needs approval");
            }
            if info.member_add_mode.as_deref() == Some("admin_add") {
                rules.push("only admins can add people");
            }
            // One rule a line: joined with a dot they would be cut off at the
            // card's width, and a half-said rule is worse than two short ones.
            for rule in rules {
                out.push(Line::from(Span::styled(
                    format!(" {}", truncate(rule, room(out.len()))),
                    Style::default().fg(s.faint.into()),
                )));
            }
            // How long the group's messages last. The daemon reads this from the
            // group itself, so zero here really is off rather than "not told".
            let expiry = match info.disappearing_secs {
                0 => String::from("messages do not expire"),
                secs => format!("messages last {}", spell_duration(secs)),
            };
            out.push(Line::from(Span::styled(
                format!(" {}", truncate(&expiry, room(out.len()))),
                Style::default().fg(s.faint.into()),
            )));
        }
        if let Some(topic) = self
            .info
            .as_ref()
            .and_then(|info| info.topic.as_deref())
            .filter(|topic| !topic.trim().is_empty())
        {
            out.push(Line::from(Span::styled(
                format!(" {}", truncate(topic, room(out.len()))),
                Style::default().fg(s.faint.into()),
            )));
        }
        if let Some(link) = &self.invite {
            out.push(Line::from(Span::styled(
                format!(" invite {}", truncate(link, room(out.len()).saturating_sub(8))),
                Style::default().fg(s.text.into()),
            )));
        }
        // Who is waiting to be let in. The count is the fact; the first few
        // names are there so a person can tell whether it is who they expect
        // without opening anything else.
        if let Some(people) = &self.requests {
            let said = match people.len() {
                0 => String::from(" nobody is waiting to join"),
                1 => String::from(" 1 person is waiting to join"),
                n => format!(" {n} people are waiting to join"),
            };
            out.push(Line::from(Span::styled(
                truncate(&said, room(out.len())),
                Style::default().fg(s.text.into()),
            )));
            let start = self.request_cursor.saturating_sub(3);
            for (index, person) in people.iter().enumerate().skip(start).take(4) {
                let name = if person.name.trim().is_empty() {
                    person.jid.clone()
                } else {
                    person.name.clone()
                };
                let style = if index == self.request_cursor {
                    Style::default()
                        .fg(s.paper.into())
                        .bg(s.accent.into())
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(s.faint.into())
                };
                out.push(Line::from(Span::styled(
                    format!("   {}", truncate(&name, room(out.len()).saturating_sub(4))),
                    style,
                )));
            }
            let shown = people.len().saturating_sub(start).min(4);
            if people.len() > shown {
                out.push(Line::from(Span::styled(
                    format!("   and {} more", people.len() - shown),
                    Style::default().fg(s.faint.into()),
                )));
            }
        }
        out.push(Line::from(Span::styled(
            "─".repeat(width),
            Style::default().fg(s.line.into()),
        )));

        // The actions the card offers, and the question while one waits. Only one
        // question is shown at a time, because only one thing can be waiting.
        if self.leaving {
            out.push(Line::from(Span::styled(
                " press l again to leave this group",
                Style::default().fg(s.bad.into()),
            )));
        } else if let Some(topic) = &self.topic_edit {
            let room = width.saturating_sub(9);
            out.push(Line::from(Span::styled(
                format!(" topic {}", truncate(topic, room)),
                Style::default().fg(s.text.into()),
            )));
            out.push(Line::from(Span::styled(
                " enter saves · an empty box removes it · esc cancels",
                Style::default().fg(s.dim.into()),
            )));
        } else if let Some(name) = &self.naming {
            let room = width.saturating_sub(8);
            out.push(Line::from(Span::styled(
                format!(" name {}", truncate(name, room)),
                Style::default().fg(s.text.into()),
            )));
            out.push(Line::from(Span::styled(
                " enter renames the group · esc cancels",
                Style::default().fg(s.dim.into()),
            )));
        } else if let Some(numbers) = &self.adding {
            let room = width.saturating_sub(8);
            out.push(Line::from(Span::styled(
                format!(" add {}", truncate(numbers, room)),
                Style::default().fg(s.text.into()),
            )));
            if self.add_with_invite {
                out.push(Line::from(Span::styled(
                    " enter sends them the invite link · esc cancels",
                    Style::default().fg(s.dim.into()),
                )));
                out.push(Line::from(Span::styled(
                    " v adds them directly instead",
                    Style::default().fg(s.dim.into()),
                )));
            } else {
                out.push(Line::from(Span::styled(
                    " enter adds them · esc cancels",
                    Style::default().fg(s.dim.into()),
                )));
                out.push(Line::from(Span::styled(
                    " v sends them the invite link instead",
                    Style::default().fg(s.dim.into()),
                )));
            }
        } else if let Some(rule) = self.pending_rule {
            out.push(Line::from(Span::styled(
                format!(
                    " press {} again to {}",
                    rule.key(),
                    rule.sentence(self.rule_is_on(rule))
                ),
                Style::default().fg(s.bad.into()),
            )));
        } else if let Some((change, who)) = &self.asking {
            out.push(Line::from(Span::styled(
                format!(
                    " press {} again to {}",
                    change.key(),
                    change.sentence(&self.name_of(who))
                ),
                Style::default().fg(s.bad.into()),
            )));
        } else if let Some((approve, who)) = &self.asking_request {
            let name = self
                .requests
                .as_ref()
                .and_then(|people| people.iter().find(|p| &p.jid == who))
                .map(|p| {
                    if p.name.trim().is_empty() {
                        p.jid.clone()
                    } else {
                        p.name.clone()
                    }
                })
                .unwrap_or_else(|| who.clone());
            out.push(Line::from(Span::styled(
                format!(
                    " press {} again to {}",
                    if *approve { "y" } else { "x" },
                    if *approve {
                        format!("let {name} in")
                    } else {
                        format!("turn {name} away")
                    }
                ),
                Style::default().fg(s.bad.into()),
            )));
        } else if self.requests.is_some() {
            // The list's own keys. Nothing else is offered while it is open,
            // because a key that is not on the card is a key nobody finds.
            out.push(Line::from(Span::styled(
                " y let in · x turn away",
                Style::default().fg(s.dim.into()),
            )));
            out.push(Line::from(Span::styled(
                " esc closes the list",
                Style::default().fg(s.dim.into()),
            )));
        } else {
            out.push(Line::from(Span::styled(
                " r remove · p promote or demote",
                Style::default().fg(s.dim.into()),
            )));
            out.push(Line::from(Span::styled(
                " a add · e save the members",
                Style::default().fg(s.dim.into()),
            )));
            out.push(Line::from(Span::styled(
                " i invite link · I a new one",
                Style::default().fg(s.dim.into()),
            )));
            out.push(Line::from(Span::styled(
                " n rename · t topic",
                Style::default().fg(s.dim.into()),
            )));
            out.push(Line::from(Span::styled(
                " L lock the info · A who may post",
                Style::default().fg(s.dim.into()),
            )));
            out.push(Line::from(Span::styled(
                " J joining needs approval · M who may add",
                Style::default().fg(s.dim.into()),
            )));
            out.push(Line::from(Span::styled(
                " R who is waiting to join",
                Style::default().fg(s.dim.into()),
            )));
            out.push(Line::from(Span::styled(
                " l leave the group",
                Style::default().fg(s.dim.into()),
            )));
            // The card takes the keyboard and lists seven keys, and none of them
            // said how to get out without doing any of it.
            out.push(Line::from(Span::styled(
                " esc closes",
                Style::default().fg(s.dim.into()),
            )));
        }

        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(" {error}"),
                Style::default().fg(s.bad.into()),
            )));
            return out;
        }
        let Some(info) = &self.info else {
            out.push(Line::from(Span::styled(
                " asking the server…",
                Style::default().fg(s.faint.into()),
            )));
            return out;
        };
        if info.participants.is_empty() {
            out.push(Line::from(Span::styled(
                " the group reports no members",
                Style::default().fg(s.faint.into()),
            )));
            return out;
        }

        // The member list is the last thing on the card, and a group can have
        // hundreds of members: the page is what is left of the frame after every
        // line already drawn above it. A fixed page of fourteen drew past the
        // bottom of a 64x16 frame, so the cursor could walk onto a member nobody
        // could see and enter would act on them.
        let page = VISIBLE.min(rows.saturating_sub(out.len())).max(1);
        let start = self.selected.saturating_sub(page - 1);
        for (index, person) in info
            .participants
            .iter()
            .enumerate()
            .skip(start)
            .take(page)
        {
            let chosen = index == self.selected;
            let style = if chosen {
                Style::default()
                    .fg(s.paper.into())
                    .bg(s.accent.into())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(s.text.into())
            };
            let name = member_name(person);
            let mark = if person.is_admin || person.is_super_admin {
                "admin"
            } else {
                ""
            };
            let room = width.saturating_sub(mark.chars().count() + 3);
            out.push(Line::from(vec![
                Span::styled(format!(" {}", truncate(&name, room)), style),
                Span::styled(
                    if mark.is_empty() {
                        String::new()
                    } else {
                        format!("  {mark}")
                    },
                    if chosen {
                        style
                    } else {
                        Style::default().fg(s.dim.into())
                    },
                ),
            ]));
        }
        out
    }

    pub fn draw(&self, buf: &mut Buffer, area: Rect, s: &Skin) {
        self.draw_with(buf, area, s, None);
    }

    /// The same card with the group's picture in its corner. A group has a face
    /// the way a person does, so it is drawn the same way: the picture when the
    /// daemon has one, the initials when it does not, and never a hole.
    pub fn draw_with(
        &self,
        buf: &mut Buffer,
        area: Rect,
        s: &Skin,
        avatar: Option<&crate::avatar::Avatar>,
    ) {
        let width = 56.min(area.width);
        let rows = area.height.saturating_sub(2) as usize;
        let lines = self.lines(width.saturating_sub(2) as usize, rows, s);
        let height = (lines.len() as u16 + 2).min(area.height);
        let rect = centred(area, width, height);

        for y in rect.y..rect.y.saturating_add(rect.height) {
            for x in rect.x..rect.x.saturating_add(rect.width) {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_symbol(" ");
                    cell.set_fg(s.text.into());
                    cell.set_bg(s.panel.into());
                }
            }
        }

        let title = self
            .info
            .as_ref()
            .map(|info| info.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| crate::ui::bare_jid(&self.jid));
        let inner = card(buf, rect, &title, s);
        let lines = beside(lines, usize::from(crate::avatar::CELLS_ACROSS) + 1);
        Paragraph::new(lines).render(inner, buf);
        // the picture goes on last, so nothing the card says can paint over it
        let tile = Rect {
            x: inner.x,
            y: inner.y,
            width: crate::avatar::CELLS_ACROSS,
            height: crate::avatar::CELLS_DOWN,
        };
        crate::avatar::draw_tile(buf, tile, &title, avatar, s);
    }
}

/// The first rows of the card share their width with the picture in the corner,
/// so they start after it.
fn beside(lines: Vec<Line<'static>>, lead: usize) -> Vec<Line<'static>> {
    let tall = usize::from(crate::avatar::CELLS_DOWN);
    lines
        .into_iter()
        .enumerate()
        .map(|(i, line)| {
            if i >= tall {
                return line;
            }
            let mut spans = vec![Span::raw(" ".repeat(lead))];
            spans.extend(line.spans);
            Line::from(spans)
        })
        .collect()
}

/// A disappearing timer in the words the chooser uses. WhatsApp takes four
/// answers and no others, so anything else is said in seconds rather than
/// rounded into a word that would be wrong.
fn spell_duration(secs: i64) -> String {
    match secs {
        86_400 => String::from("24 hours"),
        604_800 => String::from("7 days"),
        7_776_000 => String::from("90 days"),
        other => format!("{other} seconds"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_member_with_no_name_is_named_by_their_number_not_their_wire_address() {
        let mut person = joney_protocol::GroupParticipant {
            jid: String::from("91995550123@s.whatsapp.net"),
            name: String::new(),
            is_admin: false,
            is_super_admin: false,
        };
        assert_eq!(
            member_name(&person),
            "+91995550123",
            "a phone number reads with its plus, the way the list names one"
        );

        // A name the server did send is used, trimmed.
        person.name = String::from("  Meera ");
        assert_eq!(member_name(&person), "Meera");

        // A jid with nothing to strip is still something to show.
        person.name.clear();
        person.jid = String::from("no-server-part");
        assert_eq!(member_name(&person), "no-server-part");
    }

    use joney_protocol::GroupParticipant;

    fn person(jid: &str, name: &str, admin: bool) -> GroupParticipant {
        GroupParticipant {
            jid: jid.into(),
            name: name.into(),
            is_admin: admin,
            is_super_admin: false,
        }
    }

    fn info() -> GroupInfo {
        GroupInfo {
            jid: "1@g.us".into(),
            name: "the group".into(),
            topic: Some("what this is for".into()),
            participant_count: 2,
            admin_count: 1,
            participants: vec![
                person("9@s.whatsapp.net", "Aarav", true),
                person("8@s.whatsapp.net", "", false),
            ],
            ..Default::default()
        }
    }

    fn text(buf: &Buffer, width: u16, height: u16) -> String {
        let mut out = String::new();
        for y in 0..height {
            for x in 0..width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn the_group_card_draws_its_face_beside_the_words() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw_with(&mut buf, Rect::new(0, 0, 70, 20), s, None);
        let drawn = text(&buf, 70, 20);
        // the corner where a person's picture goes is filled with the group's
        // initials rather than left a hole, and the words start after it
        let line = drawn
            .lines()
            .find(|line| line.contains("2 members, 1 admin"))
            .expect("the summary is drawn");
        let at = line.find("2 members").expect("the summary is on its line");
        assert!(
            line[..at].chars().any(|c| !c.is_whitespace()),
            "the face is drawn before the words: {line:?}"
        );
        assert!(
            line[..at].chars().count() >= usize::from(crate::avatar::CELLS_ACROSS),
            "the words start clear of it: {line:?}"
        );
    }

    #[test]
    fn the_card_says_how_long_the_group_s_messages_last() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        let mut facts = info();
        facts.disappearing_secs = 604_800;
        card.set_info(facts);
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(drawn.contains("messages last 7 days"), "{drawn}");

        // And a group with no timer says so, because the answer is real now.
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(drawn.contains("messages do not expire"), "{drawn}");
    }

    #[test]
    fn a_card_that_has_not_answered_says_it_is_asking() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let card = GroupCard::loading("1@g.us".into());
        assert_eq!(card.summary(), "asking the server…");
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        let drawn = text(&buf, 70, 20);
        assert!(
            !drawn.contains("@g.us"),
            "the title is not a wire address: {drawn}"
        );
        assert!(drawn.contains("asking the server"), "{drawn}");
    }

    #[test]
    fn a_card_with_members_names_them_and_marks_the_admins() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        assert_eq!(card.summary(), "2 members, 1 admin");
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        let drawn = text(&buf, 70, 20);
        assert!(drawn.contains("the group"), "the title: {drawn}");
        assert!(drawn.contains("Aarav"), "a member: {drawn}");
        assert!(drawn.contains("admin"), "the mark: {drawn}");
        assert!(
            !drawn.contains("@s.whatsapp.net"),
            "a member with no name is shown by their number, not their wire address: {drawn}"
        );
        assert!(drawn.contains("what this is for"), "the topic: {drawn}");
    }

    #[test]
    fn a_failure_is_a_sentence_not_an_empty_group() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_error("this store is not paired".into());
        assert_eq!(card.summary(), "couldn't read this group");
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        assert!(text(&buf, 70, 20).contains("this store is not paired"));
    }

    #[test]
    fn the_cursor_moves_within_the_members_and_stops_at_the_ends() {
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.down();
        assert_eq!(card.selected, 1);
        card.down();
        assert_eq!(card.selected, 1, "there is nobody below the last member");
        card.up();
        card.up();
        assert_eq!(card.selected, 0);
    }

    #[test]
    fn leaving_is_asked_for_and_the_second_press_says_yes() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        assert!(
            text(&buf, 70, 24).contains("l leave"),
            "the card offers leaving: {}",
            text(&buf, 70, 24)
        );

        assert!(!card.ask_leave(), "the first press only asks");
        assert!(card.leaving);
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        assert!(
            text(&buf, 70, 24).contains("press l again to leave this group"),
            "the card asks before it acts"
        );
        assert!(card.ask_leave(), "the second press says yes");
        assert!(!card.leaving);
    }

    #[test]
    fn a_rule_change_is_asked_for_and_the_second_press_says_yes() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        assert_eq!(
            card.ask_rule(Rule::Locked),
            None,
            "the first press only asks"
        );
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        assert!(
            text(&buf, 70, 24).contains("press L again to lock the group's info"),
            "the question says which way it goes: {}",
            text(&buf, 70, 24)
        );
        assert_eq!(
            card.ask_rule(Rule::Locked),
            Some(Rule::Locked),
            "the second press says yes"
        );
    }

    #[test]
    fn a_rule_the_group_already_has_offers_the_other_way() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        let mut locked = info();
        locked.is_locked = true;
        card.set_info(locked);
        assert_eq!(card.ask_rule(Rule::Locked), None);
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        assert!(
            text(&buf, 70, 24).contains("press L again to let everyone change"),
            "a locked group offers to unlock: {}",
            text(&buf, 70, 24)
        );
    }

    #[test]
    fn a_group_that_only_admins_may_post_says_so() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        let mut locked = info();
        locked.is_locked = true;
        locked.is_announce = true;
        card.set_info(locked);
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(
            drawn.contains("only admins can change its info"),
            "a locked group says it is locked: {drawn}"
        );
        assert!(
            drawn.contains("only admins can post"),
            "an announce group says who may post: {drawn}"
        );
    }

    #[test]
    fn a_group_with_no_rules_says_nothing_about_them() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(
            !drawn.contains("only admins"),
            "an open group does not claim a rule it does not have: {drawn}"
        );
    }

    #[test]
    fn a_topic_starts_from_what_the_group_says_and_can_be_cleared() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.start_topic();
        assert_eq!(
            card.topic_to_set().as_deref(),
            Some("what this is for"),
            "the box starts with the topic the group has"
        );
        for _ in 0.."what this is for".len() {
            card.backspace_topic();
        }
        assert_eq!(
            card.topic_to_set(),
            Some(String::new()),
            "an emptied box is a real answer: it removes the description"
        );
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        assert!(
            text(&buf, 70, 24).contains("an empty box removes it"),
            "the prompt says what an empty box does: {}",
            text(&buf, 70, 24)
        );
    }

    #[test]
    fn a_rename_starts_from_the_name_the_group_has() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.start_naming();
        assert_eq!(card.name_to_set().as_deref(), Some("the group"));
        card.type_name_char('!');
        assert_eq!(card.name_to_set().as_deref(), Some("the group!"));
        card.backspace_name();
        assert_eq!(card.name_to_set().as_deref(), Some("the group"));
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        assert!(
            text(&buf, 70, 24).contains("enter renames the group"),
            "the prompt says what enter does: {}",
            text(&buf, 70, 24)
        );
    }

    #[test]
    fn an_empty_name_is_not_sent() {
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.start_naming();
        for _ in 0.."the group".len() {
            card.backspace_name();
        }
        assert_eq!(card.name_to_set(), None, "a group cannot have no name");
    }

    #[test]
    fn an_invite_link_is_drawn_once_the_server_answers() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        let mut before = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut before, Rect::new(0, 0, 70, 24), s);
        assert!(
            !text(&before, 70, 24).contains("chat.whatsapp.com"),
            "no link is invented before the server answers"
        );
        card.set_invite("https://chat.whatsapp.com/ABC123".into());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(
            drawn.contains("invite https://chat.whatsapp.com/ABC123"),
            "the link is shown: {drawn}"
        );
    }

    #[test]
    fn a_member_change_is_asked_for_and_the_second_press_says_yes() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        assert_eq!(card.ask(Change::Remove), None, "the first press only asks");
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        assert!(
            text(&buf, 70, 24).contains("press r again to remove Aarav"),
            "the card names the member it would remove: {}",
            text(&buf, 70, 24)
        );
        assert_eq!(
            card.ask(Change::Remove),
            Some((Change::Remove, "9@s.whatsapp.net".to_string())),
            "the second press says yes, for the member under the cursor"
        );
        assert!(!card.leaving, "a member change is not a leave");
    }

    #[test]
    fn a_different_press_replaces_the_question() {
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        assert_eq!(card.ask(Change::Remove), None);
        assert_eq!(
            card.ask(Change::Promote),
            None,
            "promote now waits, not remove"
        );
        assert_eq!(
            card.ask(Change::Remove),
            None,
            "asking for remove again starts over"
        );
        assert_eq!(
            card.ask(Change::Remove),
            Some((Change::Remove, "9@s.whatsapp.net".to_string()))
        );
    }

    #[test]
    fn the_numbers_to_add_are_split_and_empties_are_dropped() {
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.start_adding();
        assert_eq!(card.numbers_to_add(), None, "an empty prompt adds nobody");
        for c in "919812345678, 919800000000,".chars() {
            card.type_digit(c);
        }
        assert_eq!(
            card.numbers_to_add(),
            Some(vec![
                "919812345678".to_string(),
                "919800000000".to_string()
            ])
        );
        card.backspace_digit();
        assert_eq!(
            card.numbers_to_add(),
            Some(vec![
                "919812345678".to_string(),
                "919800000000".to_string()
            ]),
            "backspacing a comma changes nothing that matters"
        );
    }

    #[test]
    fn a_group_with_no_members_says_so_rather_than_drawing_nothing() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        let mut empty = info();
        empty.participants.clear();
        empty.participant_count = 0;
        empty.admin_count = 0;
        card.set_info(empty);
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 20));
        card.draw(&mut buf, Rect::new(0, 0, 70, 20), s);
        assert!(text(&buf, 70, 20).contains("no members"));
    }

    #[test]
    fn who_is_waiting_to_join_is_named_once_the_server_answers() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.set_requests(vec![
            person("919000000001@s.whatsapp.net", "Ravi", false),
            person("919000000002@s.whatsapp.net", "", false),
        ]);
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(
            drawn.contains("2 people are waiting to join"),
            "the count: {drawn}"
        );
        assert!(drawn.contains("Ravi"), "a name: {drawn}");
        assert!(
            drawn.contains("919000000002"),
            "a person with no name is shown by their number, not as a blank row: {drawn}"
        );
    }

    #[test]
    fn a_group_with_nobody_waiting_says_so_rather_than_nothing() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.set_requests(Vec::new());
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(drawn.contains("nobody is waiting to join"), "{drawn}");
    }

    #[test]
    fn one_person_waiting_is_not_said_as_people() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.set_requests(vec![person("919000000001@s.whatsapp.net", "Ravi", false)]);
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(drawn.contains("1 person is waiting to join"), "{drawn}");
    }

    #[test]
    fn letting_someone_in_is_asked_for_and_the_second_press_says_yes() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.set_requests(vec![
            person("919000000001@s.whatsapp.net", "Ravi", false),
            person("919000000002@s.whatsapp.net", "Meera", false),
        ]);
        assert_eq!(card.ask_request(true), None, "the first press only asks");
        assert_eq!(
            card.asking_request,
            Some((true, "919000000001@s.whatsapp.net".into()))
        );
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 26));
        card.draw(&mut buf, Rect::new(0, 0, 70, 26), s);
        let drawn = text(&buf, 70, 26);
        assert!(
            drawn.contains("press y again to let Ravi in"),
            "the question names the person: {drawn}"
        );
        assert_eq!(
            card.ask_request(true),
            Some((true, "919000000001@s.whatsapp.net".into())),
            "the second press answers"
        );
        assert_eq!(card.asking_request, None);
    }

    #[test]
    fn turning_someone_away_is_a_different_question_from_letting_them_in() {
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.set_requests(vec![person("919000000001@s.whatsapp.net", "Ravi", false)]);
        assert_eq!(card.ask_request(true), None);
        assert_eq!(
            card.ask_request(false),
            None,
            "turning away is not the press that was asked for, so it asks its own"
        );
        assert_eq!(
            card.asking_request,
            Some((false, "919000000001@s.whatsapp.net".into()))
        );
    }

    #[test]
    fn the_cursor_moves_within_the_waiting_list_and_stops_at_the_ends() {
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.set_requests(vec![
            person("919000000001@s.whatsapp.net", "Ravi", false),
            person("919000000002@s.whatsapp.net", "Meera", false),
        ]);
        card.request_down();
        assert_eq!(card.chosen_request().map(|p| p.name.as_str()), Some("Meera"));
        card.request_down();
        assert_eq!(
            card.chosen_request().map(|p| p.name.as_str()),
            Some("Meera"),
            "there is nobody below the last person waiting"
        );
        card.request_up();
        assert_eq!(card.chosen_request().map(|p| p.name.as_str()), Some("Ravi"));
    }

    #[test]
    fn an_answer_from_the_server_drops_a_question_about_the_old_list() {
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.set_requests(vec![person("919000000001@s.whatsapp.net", "Ravi", false)]);
        card.ask_request(true);
        assert!(card.asking_request.is_some());
        card.set_requests(vec![person("919000000002@s.whatsapp.net", "Meera", false)]);
        assert_eq!(card.asking_request, None, "the row it was about is gone");
        assert_eq!(card.chosen_request().map(|p| p.name.as_str()), Some("Meera"));
    }

    #[test]
    fn an_invite_is_a_choice_the_prompt_states() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.start_adding();
        for c in "919000000001".chars() {
            card.type_digit(c);
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(drawn.contains("enter adds them"), "{drawn}");
        assert!(
            drawn.contains("v sends them the invite link instead"),
            "{drawn}"
        );
        card.toggle_invite();
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 24));
        card.draw(&mut buf, Rect::new(0, 0, 70, 24), s);
        let drawn = text(&buf, 70, 24);
        assert!(
            drawn.contains("enter sends them the invite link"),
            "{drawn}"
        );
        assert!(drawn.contains("v adds them directly instead"), "{drawn}");
    }

    #[test]
    fn a_new_add_starts_from_adding_them_rather_than_inviting() {
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.start_adding();
        card.toggle_invite();
        assert!(card.add_with_invite);
        card.adding = None;
        card.start_adding();
        assert!(!card.add_with_invite, "the next add starts from adding them");
    }

    /// The card is only as tall as the frame. A group with a topic, a waiting list
    /// and the actions it offers is the tallest card in the app, so at the smallest
    /// frame it must still show a key line: a card that fills the screen with facts
    /// and hides how to leave it is a card a person gets stuck in.
    #[test]
    fn the_card_at_the_smallest_frame_still_shows_a_key_line() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        let mut facts = info();
        facts.topic = Some("a topic that runs on for a while, the way a real one does".into());
        card.set_info(facts);
        card.set_requests(
            (0..6)
                .map(|i| person(&format!("91900000000{i}@s.whatsapp.net"), "", false))
                .collect(),
        );
        // Six members and the cursor on the last: the member list is the last
        // thing on the card, so its page has to fit under everything above it.
        let mut crowded = info();
        crowded.participants = (0..6)
            .map(|i| person(&format!("91900000000{i}@s.whatsapp.net"), "", false))
            .collect();
        card.set_info(crowded);
        for _ in 0..5 {
            card.down();
        }
        let mut buf = Buffer::empty(Rect::new(0, 0, 64, 16));
        card.draw(&mut buf, Rect::new(0, 0, 64, 16), s);
        let drawn = text(&buf, 64, 16);
        for row in drawn.lines() {
            println!("|{row}|");
        }
        assert!(drawn.contains("esc"), "a key line is on the card: {drawn}");
        assert!(
            drawn.contains("919000000005"),
            "and the member the cursor is on: {drawn}"
        );
    }

    #[test]
    fn a_long_waiting_list_says_how_many_are_not_shown() {
        let s = &crate::themes::Skin::of(&crate::themes::THEMES[0]);
        let mut card = GroupCard::loading("1@g.us".into());
        card.set_info(info());
        card.set_requests(
            (0..6)
                .map(|i| person(&format!("91900000000{i}@s.whatsapp.net"), "", false))
                .collect(),
        );
        let mut buf = Buffer::empty(Rect::new(0, 0, 70, 26));
        card.draw(&mut buf, Rect::new(0, 0, 70, 26), s);
        let drawn = text(&buf, 70, 26);
        assert!(drawn.contains("6 people are waiting to join"), "{drawn}");
        assert!(drawn.contains("and 2 more"), "{drawn}");
    }
}
