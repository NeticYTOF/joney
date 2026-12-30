//! Shoot every card the app draws, into a plain buffer, with no daemon and no
//! session: a fixture app, the client's own renderer, and the frame's text out.
//!
//! Run with: cargo run --example frames -p joney-tui

use joney_protocol::{
    AccountProfile, ChannelInfo, Chat, ChatKind, ContactCard, Label, Message, MessageKind,
    PrivacySettings, Timestamp,
};
use joney_tui::app::{App, Filter};
use joney_tui::popup::Popup;
use joney_tui::themes::{Skin, THEMES};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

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

fn shoot(app: &App, title: &str, width: u16, height: u16) {
    let backend = TestBackend::new(width, height);
    let mut term = Terminal::new(backend).expect("a test terminal");
    term.draw(|frame| joney_tui::ui::draw(frame, app)).expect("a frame");
    let buffer = term.backend().buffer().clone();
    println!("=== {title} ({width}x{height})");
    for y in 0..height {
        let mut row = String::new();
        for x in 0..width {
            row.push_str(buffer[(x, y)].symbol());
        }
        println!("{}", row.trim_end());
    }
    println!("=== end {title}");
}

fn main() {
    let _ = (Skin::of(&THEMES[0]), Filter::All);

    let mut starred = joney_tui::starred::Starred::loading();
    let mut photo = message("m3", "120363000000000001@g.us", 300, "");
    photo.kind = MessageKind::Image;
    starred.set_hits(vec![
        joney_protocol::SearchHit {
            chat_jid: "919876543210@s.whatsapp.net".into(),
            chat_name: "Rachael".into(),
            message: message("m1", "919876543210@s.whatsapp.net", 100, "the koi are in the pond"),
        },
        joney_protocol::SearchHit {
            chat_jid: "120363000000000001@g.us".into(),
            chat_name: "the build group".into(),
            message: photo,
        },
    ]);
    let mut app = fixture();
    app.starred = Some(starred);
    shoot(&app, "starred", 100, 26);

    let mut blocked = joney_tui::blocked::Blocked::loading();
    blocked.set_ids(vec![
        "919000000018@s.whatsapp.net".into(),
        "919000000019@s.whatsapp.net".into(),
        "919000000020@s.whatsapp.net".into(),
    ]);
    let mut app = fixture();
    app.blocked = Some(blocked);
    shoot(&app, "blocked", 100, 24);

    let mut app = fixture();
    app.disappearing = Some(joney_tui::disappearing::DisappearingPicker::new(
        "120363000000000001@g.us".into(),
        "the build group".into(),
        Some(86_400),
    ));
    shoot(&app, "disappearing", 100, 24);

    let mut app = fixture();
    app.labels = Some(joney_tui::labels::LabelPicker::new(vec![
        Label { id: "1".into(), name: "work".into(), color: Some("#3b7dd8".into()) },
        Label { id: "2".into(), name: "family".into(), color: Some("#d84b3b".into()) },
    ]));
    shoot(&app, "labels", 100, 24);

    let mut app = fixture();
    app.info = Some(joney_tui::info::InfoCard::loading(
        "919876543210@s.whatsapp.net".into(),
        "m1".into(),
    ));
    shoot(&app, "message info", 100, 26);

    let mut settings = joney_tui::settings::Settings::loading();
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
    shoot(&app, "settings", 100, 28);

    let mut app = fixture();
    app.diagnostics = Some(joney_tui::diagnostics::Diagnostics::loading());
    shoot(&app, "diagnostics", 100, 26);

    let channel = ChannelInfo {
        id: "120363000000000002@newsletter".into(),
        name: "the wire".into(),
        description: "one line a day".into(),
        subscribers: 12,
        verified: false,
        invite: Some("0029AbCdEf".into()),
        muted: Some(false),
    };
    let mut list = joney_tui::channel::ChannelList::loading();
    list.set_channels(vec![channel.clone()]);
    let mut app = fixture();
    app.channels = Some(list);
    shoot(&app, "channels", 100, 24);

    let mut card = joney_tui::channel::ChannelCard::loading(channel.id.clone());
    card.set_info(channel.clone());
    let mut app = fixture();
    app.channel = Some(card);
    shoot(&app, "channel card", 100, 26);

    let mut contact = joney_tui::contact::ContactInfo::loading(
        "919876543210@s.whatsapp.net".into(),
        "Rachael".into(),
    );
    contact.set_contact(ContactCard { name: "Rachael".into(), phone: Some("+91 98765 43210".into()) });
    let mut app = fixture();
    app.contact = Some(contact);
    shoot(&app, "contact", 100, 24);

    let mut app = fixture();
    let mut composer = joney_tui::status::StatusComposer::new();
    for c in "the koi are in the pond".chars() {
        composer.type_char(c);
    }
    app.status = Some(composer);
    shoot(&app, "status", 100, 24);

    let mut app = fixture();
    let mut poll = joney_tui::poll_compose::PollCompose::new(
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
    app.poll = Some(poll);
    shoot(&app, "poll compose", 100, 24);

    let mut app = fixture();
    let mut popup = Popup::forward("m1", &app.chats);
    popup.mark();
    popup.step(1);
    popup.mark();
    app.popup = Some(popup);
    shoot(&app, "forward, two marked", 100, 26);
}
