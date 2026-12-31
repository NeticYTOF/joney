//! The cards the app draws, set up on a fixture app, so the frames example and
//! the skin test shoot the same screens.
//!
//! No daemon and no session: a made-up app, fixed names, fixed times.

use joney_protocol::{
    AccountProfile, Ack, ChannelInfo, Chat, ChatKind, ContactCard, DaemonStatus, Label, Message,
    MessageInfo, MessageKind, PrivacySettings, SearchHit, StorageInfo, Timestamp,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::App;
use crate::themes::Skin;

/// One card, and the room it was drawn in.
pub struct Shot {
    pub name: &'static str,
    pub width: u16,
    pub height: u16,
    pub app: App,
}

fn chat(jid: &str, name: &str, ts: Timestamp) -> Chat {
    Chat {
        jid: jid.into(),
        kind: ChatKind::of_jid(jid),
        name: name.into(),
        last_message_at: ts,
        ..Default::default()
    }
}

fn message(id: &str, jid: &str, ts: i64, text: &str) -> Message {
    let mut m = Message::new(id, jid, ts);
    m.text = Some(text.into());
    m
}

/// A chat list with a conversation open, and nothing else going on.
fn fixture() -> App {
    let mut app = App::default();
    app.chats = vec![
        chat("919876543210@s.whatsapp.net", "Rachael", 900),
        chat("120363000000000001@g.us", "the build group", 800),
        chat("120363000000000002@newsletter", "the wire", 700),
    ];
    app.open_chat("919876543210@s.whatsapp.net", None);
    for (id, ts, text) in [
        ("m1", 100, "the koi are in the pond"),
        ("m2", 200, "and the water is clear"),
    ] {
        let mut m = message(id, "919876543210@s.whatsapp.net", ts, text);
        m.sender_name = "Rachael".into();
        app.on_event(joney_protocol::Event::MessageNew { message: m });
    }
    app.out.clear();
    app
}

fn shot(name: &'static str, width: u16, height: u16, app: App) -> Shot {
    Shot { name, width, height, app }
}

/// Every card the port brought over, in the order the frames were shot.
pub fn shots() -> Vec<Shot> {
    let mut out = Vec::new();

    let mut starred = crate::starred::Starred::loading();
    let mut photo = message("m3", "120363000000000001@g.us", 300, "");
    photo.kind = MessageKind::Image;
    starred.set_hits(vec![
        SearchHit {
            chat_jid: "919876543210@s.whatsapp.net".into(),
            chat_name: "Rachael".into(),
            message: message("m1", "919876543210@s.whatsapp.net", 100, "the koi are in the pond"),
        },
        SearchHit {
            chat_jid: "120363000000000001@g.us".into(),
            chat_name: "the build group".into(),
            message: photo,
        },
    ]);
    let mut app = fixture();
    app.starred = Some(starred);
    out.push(shot("starred", 100, 26, app));

    let mut blocked = crate::blocked::Blocked::loading();
    blocked.set_ids(vec![
        "919000000018@s.whatsapp.net".into(),
        "919000000019@s.whatsapp.net".into(),
        "919000000020@s.whatsapp.net".into(),
    ]);
    let mut app = fixture();
    app.blocked = Some(blocked);
    out.push(shot("blocked", 100, 24, app));

    let mut app = fixture();
    app.disappearing = Some(crate::disappearing::DisappearingPicker::new(
        "120363000000000001@g.us".into(),
        "the build group".into(),
        Some(86_400),
    ));
    out.push(shot("disappearing", 100, 24, app));

    let mut app = fixture();
    app.labels = Some(crate::labels::LabelPicker::new(vec![
        Label { id: "1".into(), name: "work".into(), color: Some("#3b7dd8".into()) },
        Label { id: "2".into(), name: "family".into(), color: Some("#d84b3b".into()) },
    ]));
    out.push(shot("labels", 100, 24, app));

    let mut card = crate::info::InfoCard::loading(
        "919876543210@s.whatsapp.net".into(),
        "m1".into(),
    );
    let mut sent = message("m1", "919876543210@s.whatsapp.net", 100, "the koi are in the pond");
    sent.sender_name = "Rachael".into();
    card.set_info(MessageInfo {
        message: sent,
        ack: Ack::Read,
        starred: false,
        edited_at: None,
        edits: Vec::new(),
    });
    let mut app = fixture();
    app.info = Some(card);
    out.push(shot("message info", 100, 26, app));

    let mut settings = crate::settings::Settings::loading();
    settings.set_privacy(PrivacySettings {
        last_seen: "contacts".into(),
        profile_photo: "contacts".into(),
        status: "contacts".into(),
        read_receipts: "all".into(),
        group_add: "contacts".into(),
        about: "contacts".into(),
        writable: true,
    });
    settings.set_profile(AccountProfile {
        jid: "919876543210@s.whatsapp.net".into(),
        push_name: "Aarav".into(),
        about: "building things".into(),
        devices: 2,
    });
    let mut app = fixture();
    app.settings = Some(settings);
    out.push(shot("settings", 100, 28, app));

    let mut diag = crate::diagnostics::Diagnostics::loading();
    diag.set_status(DaemonStatus {
        version: "0.4.2".into(),
        bridge_url: "http://127.0.0.1:3000".into(),
        bridge_reachable: true,
        bridge_version: "v8".into(),
        socket: "joneyd.sock".into(),
        messages_stored: 1204,
        chats_stored: 18,
        ws_connected: true,
        ..Default::default()
    });
    diag.set_storage(StorageInfo {
        db_bytes: 8_388_608,
        media_bytes: 125_829_120,
        media_files: 412,
        messages: 1204,
        chats: 18,
    });
    let mut app = fixture();
    app.diagnostics = Some(diag);
    out.push(shot("diagnostics", 100, 26, app));

    let channel = ChannelInfo {
        id: "120363000000000002@newsletter".into(),
        name: "the wire".into(),
        description: "one line a day".into(),
        subscribers: 12,
        verified: false,
        invite: Some("0029AbCdEf".into()),
        muted: Some(false),
    };
    let mut list = crate::channel::ChannelList::loading();
    list.set_channels(vec![channel.clone()]);
    let mut app = fixture();
    app.channels = Some(list);
    out.push(shot("channels", 100, 24, app));

    let mut card = crate::channel::ChannelCard::loading(channel.id.clone());
    card.set_info(channel.clone());
    let mut app = fixture();
    app.channel = Some(card);
    out.push(shot("channel card", 100, 26, app));

    let mut contact = crate::contact::ContactInfo::loading(
        "919876543210@s.whatsapp.net".into(),
        "Rachael".into(),
    );
    contact.set_contact(ContactCard {
        name: "Rachael".into(),
        phone: Some("+91 98765 43210".into()),
    });
    let mut app = fixture();
    app.contact = Some(contact);
    out.push(shot("contact", 100, 24, app));

    let mut composer = crate::status::StatusComposer::new();
    for c in "the koi are in the pond".chars() {
        composer.type_char(c);
    }
    let mut app = fixture();
    app.status = Some(composer);
    out.push(shot("status", 100, 24, app));

    let mut poll = crate::poll_compose::PollCompose::new(
        "919876543210@s.whatsapp.net".into(),
        "Rachael".into(),
        "poll-1".into(),
    );
    for c in "lunch?".chars() {
        poll.type_char(c);
    }
    poll.enter();
    for c in "yes".chars() {
        poll.type_char(c);
    }
    let mut app = fixture();
    app.poll = Some(poll);
    out.push(shot("poll compose", 100, 24, app));

    let mut app = fixture();
    let mut popup = crate::popup::Popup::forward("m1", &app.chats);
    popup.mark();
    popup.step(1);
    popup.mark();
    app.popup = Some(popup);
    out.push(shot("forward, two marked", 100, 26, app));

    out
}

/// Draw whichever card this app is holding, into `buf`, with `s`. False when the
/// app holds no card at all.
pub fn paint(app: &App, buf: &mut Buffer, area: Rect, s: &Skin) -> bool {
    if let Some(c) = &app.starred {
        c.draw(buf, area, s);
    } else if let Some(c) = &app.blocked {
        c.draw(buf, area, s);
    } else if let Some(c) = &app.disappearing {
        c.draw(buf, area, s);
    } else if let Some(c) = &app.labels {
        c.draw(buf, area, s);
    } else if let Some(c) = &app.info {
        c.draw(buf, area, s);
    } else if let Some(c) = &app.settings {
        c.draw(buf, area, s);
    } else if let Some(c) = &app.diagnostics {
        c.draw(buf, area, s);
    } else if let Some(c) = &app.channels {
        c.draw(buf, area, s);
    } else if let Some(c) = &app.channel {
        c.draw(buf, area, s);
    } else if let Some(c) = &app.accounts_card {
        c.draw(buf, area, s, &app.accounts);
    } else if let Some(c) = &app.contact {
        let avatar = app.avatars.get(&c.jid);
        c.draw(buf, area, s, avatar);
    } else if let Some(c) = &app.status {
        c.draw(buf, area, s);
    } else {
        return false;
    }
    true
}
