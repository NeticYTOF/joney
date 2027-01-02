//! A pretend phone, for looking round joney without linking a real one and for
//! drawing pictures of it. Everybody in it is made up, nothing leaves the
//! computer, and nothing is kept.

use std::collections::HashMap;
use std::time::Duration;

use joney_protocol::{
    Account, AccountState, Ack, BridgeConnState, Chat, ChatKind, ChatList, ChatPresenceState, Command, Contact, Event,
    GroupInfo, GroupParticipant, Media, MediaKind, MediaState, Message, MessageKind, MessagePage, Poll, PollOption, PresenceState, Push,
    Reaction, Reply, Request, Timestamp,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::ipc::{Conn, Incoming};

const ME: &str = "15550100@s.whatsapp.net";
const MINUTE: i64 = 60_000;

pub struct Phone {
    chats: Vec<Chat>,
    talk: HashMap<String, Vec<Message>>,
    sent: u32,
}

/// Something to say, and how many milliseconds from now.
pub type Later = (u64, Incoming);

fn jid(n: u32) -> String {
    format!("1555020{n:02}@s.whatsapp.net")
}

const CREW: &str = "120363000000000001@g.us";
const FAMILY: &str = "120363000000000002@g.us";

impl Phone {
    pub fn new(now: Timestamp) -> Phone {
        let mut phone = Phone { chats: Vec::new(), talk: HashMap::new(), sent: 0 };
        phone.crew(now);
        phone.mira(now);
        phone.others(now);
        phone
    }

    fn add(&mut self, jid: &str, name: &str, unread: u32, pinned: bool, messages: Vec<Message>) {
        let mut chat = Chat { jid: jid.into(), kind: ChatKind::of_jid(jid), name: name.into(), pinned, ..Default::default() };
        if let Some(last) = messages.last() {
            chat.last_message_at = last.ts;
            chat.preview = Some(joney_protocol::one_line(&crate::app::gist(last), 120));
            chat.preview_kind = Some(crate::app::preview_kind(last.kind));
        }
        (chat.unread, chat.unread_count) = (unread > 0, Some(unread));
        self.chats.push(chat);
        self.talk.insert(jid.into(), messages);
    }

    fn crew(&mut self, now: Timestamp) {
        let mut say = Script::new(CREW, now - 26 * 60 * MINUTE);
        say.they(1, "Mira", "ok who is bringing the speaker on saturday");
        say.they(2, "Tomas", "me. it still has sand in it from last time");
        say.me("it adds bass", Ack::Read);
        say.at(now - 58 * MINUTE);
        say.they(3, "Ines", "Weather looks *perfect* btw, 24 and no wind");
        say.they(3, "Ines", "Route is here if anybody gets lost: https://example.com/beach_road_map");
        let route = say.last();
        say.they(2, "Tomas", "lost? on one road?");
        say.react("😂", 3);
        say.me("Last year you drove to the wrong beach, waited an hour, and told us _we_ were late", Ack::Read);
        say.react("💯", 1);
        let burn = say.last();
        say.answer(burn, 2, "Tomas", "that beach was better and I stand by it");
        say.poll(3, "Ines", "What are we eating?", &[("Tacos", 5), ("Burgers", 2), ("Whatever Tomas burns", 3)]);
        say.they(1, "Mira", "I can pick two people up from the station at 9. After that you're on your own, there are only so many seats once the cool box is in.");
        say.answer(route, 1, "Mira", "saved, thanks!");
        say.me("9 works. I'll bring ice", Ack::Delivered);
        self.add(CREW, "Beach crew", 0, true, say.done);
    }

    fn mira(&mut self, now: Timestamp) {
        let mut say = Script::new(&jid(1), now - 3 * 24 * 60 * MINUTE);
        say.them("did you ever finish that terminal thing");
        say.me("almost!! it has fish now", Ack::Read);
        say.them("...why does it have fish");
        say.me("why wouldn't it", Ack::Read);
        say.at(now - 34 * MINUTE);
        say.file("boarding-pass.pdf", 214_000);
        say.them("can you print this for me? my printer has given up on life");
        say.me("Sure, I'll drop it off tonight", Ack::Read);
        say.voice(42);
        say.them("also bring the good umbrella ☂️");
        self.add(&jid(1), "Mira Oduya", 2, false, say.done);
    }

    fn others(&mut self, now: Timestamp) {
        let h = 60 * MINUTE;
        let family = [("Dad", "who moved the ladder"), ("Aunt Jo", "Dinner is at seven. Bring nothing. I mean it.")];
        let mut say = Script::new(FAMILY, now - 2 * h);
        family.iter().enumerate().for_each(|(i, (who, words))| say.they(10 + i as u32, who, words));
        self.add(FAMILY, "Family", 5, false, say.done);
        for (n, name, ago, unread, words) in [
            (4, "Kofi", 4 * h, 0, "the match is at 8, not 9!"),
            (5, "Bakery on 5th", 7 * h, 1, "Your order is ready to pick up"),
            (6, "Lena Fischer", 27 * h, 0, "Thank you so much 💛"),
            (7, "Sam (work)", 30 * h, 0, "Pushed the fix, have a look when you can"),
            (8, "Priya", 50 * h, 0, "haha no way"),
            (9, "Dr. Alvarez", 75 * h, 0, "See you on the 14th at 10:30"),
            (12, "Noor", 100 * h, 0, "sending it now"),
            (13, "Gym", 200 * h, 0, "We miss you! Come back any time"),
            (14, "Old flatmate", 400 * h, 0, "found your blue mug"),
        ] {
            let mut say = Script::new(&jid(n), now - ago);
            say.them(words);
            self.add(&jid(n), name, unread, false, say.done);
        }
        let chat = |s: &mut Phone, jid: &str| s.chats.iter().position(|c| c.jid == jid).expect("it was just added");
        let gym = chat(self, &jid(13));
        self.chats[gym].muted_until = Some(now + 9000 * h);
        let kofi = chat(self, &jid(4));
        self.chats[kofi].draft = Some("wait, which channel".into());
    }

    /// What the daemon would say back to a command, and when.
    pub fn answer(&mut self, id: &str, command: &Command, now: Timestamp) -> Vec<Later> {
        let mut out = Vec::new();
        let mut result = serde_json::Value::Null;
        let give = |v: &dyn erased::Json| v.value();
        let mut push = |after: u64, event: Event| out.push((after, Incoming::Push(Push { event })));
        match command {
            Command::Subscribe => {
                push(0, Event::BridgeState { state: BridgeConnState::Ok, detail: None });
                push(0, Event::ChatPresence { jid: FAMILY.into(), state: ChatPresenceState::Typing });
                push(6000, Event::ChatPresence { jid: FAMILY.into(), state: ChatPresenceState::Paused });
            }
            Command::AccountList => {
                result = give(&vec![Account {
                    device_id: "demo".into(),
                    jid: ME.into(),
                    phone: "15550100".into(),
                    display_name: "You".into(),
                    state: AccountState::LoggedIn,
                    is_business: false,
                }]);
            }
            Command::ChatsList { .. } => result = give(&ChatList { chats: self.chats.clone() }),
            Command::LoadMessages { chat_jid, before, .. } => {
                let all = self.talk.get(chat_jid).cloned().unwrap_or_default();
                let mut messages = if before.is_some() { Vec::new() } else { all };
                messages.reverse();
                result = give(&MessagePage { chat_jid: chat_jid.clone(), messages, has_more: false, from_store: true });
            }
            Command::PresenceSubscribe { jid } => {
                push(200, Event::Presence { jid: jid.clone(), state: PresenceState::Available, last_seen: None });
            }
            Command::GroupInfo { jid } => {
                let person = |(at, name): (usize, &str)| GroupParticipant {
                    jid: if at == 0 { ME.into() } else { self::jid(at as u32) },
                    name: name.into(),
                    is_admin: at == 1,
                    is_super_admin: false,
                };
                let crew = ["You", "Mira", "Tomas", "Ines", "Kabir", "Joon", "Sefa", "Lena"];
                let names = if jid == CREW { &crew[..] } else { &crew[..6] };
                let participants: Vec<_> = names.iter().copied().enumerate().map(person).collect();
                let participant_count = participants.len() as u32;
                let admin_count = participants.iter().filter(|p| p.is_admin).count() as u32;
                // The daemon fills these from the bridge. Drawn from defaults, the group screen had
                // no name on it and said nobody was an admin while the roster marked one.
                let name = self.chats.iter().find(|c| c.jid == *jid).map(|c| c.name.clone()).unwrap_or_default();
                result = give(&GroupInfo { jid: jid.clone(), name, participant_count, admin_count, participants, ..Default::default() });
            }
            Command::ContactList => {
                let named = self.chats.iter().filter(|c| c.kind == ChatKind::Dm);
                let list = named.map(|c| Contact { jid: c.jid.clone(), name: c.name.clone(), phone: ChatKind::phone_of(&c.jid).to_string() });
                result = give(&list.collect::<Vec<_>>());
            }
            Command::SearchInChat { chat_jid, query, .. } => {
                let wanted = query.to_lowercase();
                let hits = self.talk.get(chat_jid).into_iter().flatten().rev();
                let hits = hits.filter(|m| m.text.as_ref().is_some_and(|t| t.to_lowercase().contains(&wanted)));
                result = give(&hits.cloned().collect::<Vec<_>>());
            }
            Command::MarkRead { chat_jid, .. } => push(0, self.flag(chat_jid, |c| (c.unread, c.unread_count) = (false, Some(0)))),
            Command::MarkUnread { chat_jid } => push(0, self.flag(chat_jid, |c| c.unread = true)),
            Command::Pin { chat_jid, on } => push(0, self.flag(chat_jid, |c| c.pinned = *on)),
            Command::Mute { chat_jid, until } => push(0, self.flag(chat_jid, |c| c.muted_until = *until)),
            Command::Archive { chat_jid, on } => push(0, self.flag(chat_jid, |c| c.archived = *on)),
            Command::ChatDelete { chat_jid } => {
                self.chats.retain(|c| c.jid != *chat_jid);
                push(0, Event::ChatRemoved { jid: chat_jid.clone() });
            }
            Command::ChatClear { chat_jid } => {
                // The daemon answers with how many it cleared, and marks the chat read as it does:
                // forgetting the messages and nothing else left the unread dot on an empty chat.
                let cleared = self.talk.remove(chat_jid).map_or(0, |t| t.len()) as u64;
                push(0, self.flag(chat_jid, |c| (c.unread, c.unread_count) = (false, Some(0))));
                result = give(&joney_protocol::ChatCleared { cleared });
            }
            Command::SendText { chat_jid, text, reply_to, client_id, .. } => {
                self.sent += 1;
                // The daemon says a send is queued before it tries and then says how it went. The
                // queued state is what the interface draws while the phone is thinking, and the demo
                // never exercised it. The daemon also sends no message of its own for a message you
                // wrote - the row the interface already has is the record - so neither does this.
                push(0, Event::SendQueued { client_id: client_id.clone(), chat_jid: chat_jid.clone() });
                let real = format!("demo-sent-{}", self.sent);
                let mut m = Message::new(real.clone(), chat_jid.clone(), now);
                (m.from_me, m.sender_jid, m.text, m.reply_to) = (true, ME.into(), Some(text.clone()), reply_to.clone());
                m.ack = Ack::Sent;
                let all = self.talk.entry(chat_jid.clone()).or_default();
                m.reply_preview = all.iter().find(|o| Some(&o.id) == reply_to.as_ref()).map(crate::app::gist);
                all.push(m.clone());
                push(360, Event::SendResult { client_id: client_id.clone(), ok: true, message_id: Some(real.clone()), error: None });
                for (after, kind) in [(900, Ack::Delivered), (1700, Ack::Read)] {
                    push(after, Event::Receipt { message_ids: vec![real.clone()], chat_jid: chat_jid.clone(), kind, from_jid: chat_jid.clone() });
                }
                // whoever it is, they have something to say about it
                let words = ["haha ok", "wait really?", "love that", "telling everybody", "👀", "say more"][self.sent as usize % 6];
                let mut back = Message::new(format!("demo-back-{}", self.sent), chat_jid.clone(), now + 4200);
                (back.sender_jid, back.sender_name) = if chat_jid.ends_with("@g.us") { (jid(3), "Ines".into()) } else { (chat_jid.clone(), String::new()) };
                back.text = Some(words.into());
                self.talk.entry(chat_jid.clone()).or_default().push(back.clone());
                push(2300, Event::ChatPresence { jid: chat_jid.clone(), state: ChatPresenceState::Typing });
                push(4200, Event::MessageNew { message: back });
            }
            Command::React { chat_jid, message_id, .. } | Command::Unreact { chat_jid, message_id } => {
                if let Some(m) = self.talk.get_mut(chat_jid).and_then(|t| t.iter_mut().find(|m| m.id == *message_id)) {
                    m.reactions.retain(|r| r.sender_jid != ME);
                    if let Command::React { emoji, .. } = command {
                        m.reactions.push(Reaction { emoji: emoji.clone(), sender_jid: ME.into(), sender_name: "you".into(), ts: now });
                    }
                    push(60, Event::ReactionChanged { message_id: m.id.clone(), chat_jid: chat_jid.clone(), reactions: m.reactions.clone() });
                }
            }
            Command::Edit { chat_jid, message_id, text } => {
                push(60, Event::MessageEdit { id: message_id.clone(), chat_jid: chat_jid.clone(), text: text.clone(), edited_at: now });
            }
            Command::Revoke { chat_jid, message_id } => {
                push(60, Event::MessageRevoked { id: message_id.clone(), chat_jid: chat_jid.clone() });
            }
            Command::DeleteLocal { chat_jid, message_id } => {
                push(0, Event::MessageDeleted { id: message_id.clone(), chat_jid: chat_jid.clone() });
            }
            Command::DraftSet { chat_jid, text } => {
                // The daemon keeps the draft on the chat and hands the whole row back, which is how
                // the list draws it. Saying nothing kept the demo's draft nowhere while the reply
                // said it was kept.
                let draft = if text.trim().is_empty() { None } else { Some(text.clone()) };
                if let Some(chat) = self.chats.iter_mut().find(|c| c.jid == *chat_jid) {
                    chat.draft = draft;
                    push(0, Event::ChatUpsert { chat: chat.clone() });
                }
            }
            Command::Star { .. } | Command::Forward { .. } => {}
            _ => {
                let no = Reply::err(id, joney_protocol::ErrorCode::Unsupported, "That needs a real phone. This is the demo.");
                out.push((0, Incoming::Reply(Reply { cmd: Some(command.name().into()), ..no })));
                return out;
            }
        }
        let reply = Reply { cmd: Some(command.name().into()), ..Reply::ok(id, result) };
        out.insert(0, (0, Incoming::Reply(reply)));
        out
    }

    fn flag(&mut self, jid: &str, change: impl FnOnce(&mut Chat)) -> Event {
        let mut now = Chat::default();
        if let Some(chat) = self.chats.iter_mut().find(|c| c.jid == jid) {
            change(chat);
            now = chat.clone();
        }
        Event::ChatFlagChanged {
            jid: jid.into(),
            archived: Some(now.archived),
            pinned: Some(now.pinned),
            muted_until: Some(now.muted_until),
            unread: Some(now.unread),
            unread_count: Some(now.unread_count),
        }
    }
}

mod erased {
    /// Anything that can be put in a reply.
    pub trait Json {
        fn value(&self) -> serde_json::Value;
    }
    impl<T: serde::Serialize> Json for T {
        fn value(&self) -> serde_json::Value {
            serde_json::to_value(self).unwrap_or_default()
        }
    }
}

/// Writes a conversation, a minute or two to a message.
struct Script {
    chat: String,
    ts: Timestamp,
    done: Vec<Message>,
}

impl Script {
    fn new(chat: &str, ts: Timestamp) -> Script {
        Script { chat: chat.into(), ts, done: Vec::new() }
    }

    fn at(&mut self, ts: Timestamp) {
        self.ts = ts;
    }

    fn push(&mut self, change: impl FnOnce(&mut Message)) {
        let mut m = Message::new(format!("{}-{}", self.chat, self.done.len()), self.chat.clone(), self.ts);
        m.sender_jid = self.chat.clone();
        change(&mut m);
        self.done.push(m);
        self.ts += MINUTE;
    }

    fn they(&mut self, n: u32, who: &str, words: &str) {
        self.push(|m| (m.sender_jid, m.sender_name, m.text) = (jid(n), who.into(), Some(words.into())));
    }

    fn them(&mut self, words: &str) {
        self.push(|m| m.text = Some(words.into()));
    }

    fn me(&mut self, words: &str, ack: Ack) {
        self.push(|m| (m.from_me, m.sender_jid, m.text, m.ack) = (true, ME.into(), Some(words.into()), ack));
    }

    fn last(&self) -> usize {
        self.done.len() - 1
    }

    fn answer(&mut self, to: usize, n: u32, who: &str, words: &str) {
        let (id, said) = (self.done[to].id.clone(), crate::app::gist(&self.done[to]));
        self.they(n, who, words);
        if let Some(m) = self.done.last_mut() {
            (m.reply_to, m.reply_preview) = (Some(id), Some(said));
        }
    }

    fn react(&mut self, emoji: &str, people: u32) {
        if let Some(m) = self.done.last_mut() {
            m.reactions = (0..people).map(|n| Reaction { emoji: emoji.into(), sender_jid: jid(n), sender_name: String::new(), ts: m.ts }).collect();
        }
    }

    fn poll(&mut self, n: u32, who: &str, question: &str, options: &[(&str, u32)]) {
        let options = options.iter().map(|(name, votes)| PollOption { name: (*name).into(), votes: *votes, voters: None });
        let poll = Poll { question: question.into(), options: options.collect(), max_answers: 1, my_votes: vec!["Tacos".into()] };
        self.push(|m| (m.sender_jid, m.sender_name, m.kind, m.poll) = (jid(n), who.into(), MessageKind::Poll, Some(poll)));
    }

    fn media(&mut self, kind: MessageKind, media: Media) {
        self.push(|m| (m.kind, m.media) = (kind, Some(media)));
    }

    fn file(&mut self, name: &str, bytes: u64) {
        self.media(MessageKind::Document, Media {
            kind: MediaKind::Document,
            mime: "application/pdf".into(),
            filename: Some(name.into()),
            bytes,
            width: None,
            height: None,
            seconds: None,
            state: MediaState::Remote,
            local_path: None,
            thumb: None,
        });
    }

    fn voice(&mut self, seconds: u32) {
        self.media(MessageKind::Voice, Media {
            kind: MediaKind::Voice,
            mime: "audio/ogg".into(),
            filename: None,
            bytes: 96_000,
            width: None,
            height: None,
            seconds: Some(seconds),
            state: MediaState::Remote,
            local_path: None,
            thumb: None,
        });
    }
}

/// A connection with the pretend phone on the other end. It speaks the same
/// lines the daemon does, so the interface cannot tell.
pub fn conn() -> Conn {
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(theirs);
        let (tell, mut told) = tokio::sync::mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Some(line) = told.recv().await {
                if write.write_all(line.as_bytes()).await.is_err() || write.write_all(b"\n").await.is_err() {
                    break;
                }
            }
        });
        let mut phone = Phone::new(chrono::Utc::now().timestamp_millis());
        let mut lines = BufReader::new(read).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(Request { id, command }) = serde_json::from_str(&line) else { continue };
            for (after, what) in phone.answer(&id, &command, chrono::Utc::now().timestamp_millis()) {
                let line = match what {
                    Incoming::Reply(r) => serde_json::to_string(&r),
                    Incoming::Push(p) => serde_json::to_string(&p),
                };
                let (Ok(line), tell) = (line, tell.clone()) else { continue };
                if after == 0 {
                    let _ = tell.send(line);
                } else {
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(after)).await;
                        let _ = tell.send(line);
                    });
                }
            }
        }
    });
    Conn::over(ours)
}

/// Let the pretend phone answer everything an app has asked, at once.
pub fn settle(app: &mut crate::app::App, phone: &mut Phone, until: u64) {
    let now = chrono::Utc::now().timestamp_millis();
    while !app.out.is_empty() {
        for command in std::mem::take(&mut app.out) {
            for (after, what) in phone.answer("1", &command, now) {
                match what {
                    Incoming::Reply(r) => app.on_reply(r),
                    Incoming::Push(p) if after <= until => app.on_event(p.event),
                    Incoming::Push(_) => {}
                }
            }
        }
    }
}
