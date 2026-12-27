//! Seed a scratch store with one linked account, one chat and N messages.
//!
//! A dev tool for the memory numbers in `docs/roadmap.md`: it writes only to the
//! store path it is given and never touches a real account or a bridge. The
//! messages are plain text with a body the length of an ordinary WhatsApp line,
//! so a window of them costs what a real window costs.
//!
//! Usage: `cargo run --release --example seed_store -- <store-path> [count]`

use std::time::{SystemTime, UNIX_EPOCH};

use joney_daemon::store::Store;
use joney_protocol::{Account, AccountState, Chat, ChatKind, Message};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("give a store path")?;
    let count: usize = match args.next() {
        Some(n) => n.parse()?,
        None => 10_000,
    };

    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
    let store = Store::open(&path)?;

    store.upsert_account(&Account {
        device_id: "seed".into(),
        jid: "919999999999@s.whatsapp.net".into(),
        phone: "919999999999".into(),
        display_name: "seed".into(),
        state: AccountState::LoggedIn,
        is_business: false,
    })?;

    let jid = "919999999998@s.whatsapp.net";
    store.upsert_chat(&Chat {
        jid: jid.into(),
        kind: ChatKind::Dm,
        name: "seed chat".into(),
        last_message_at: now,
        preview: Some("a line from the seed".into()),
        ..Default::default()
    })?;

    let body = "this is a seeded line, about the length of a real message so the window costs what it costs";
    for i in 0..count {
        let mut m = Message::new(format!("seed-{i:07}"), jid, now - (count as i64 - i as i64) * 1000);
        m.sender_jid = "919999999998@s.whatsapp.net".into();
        m.sender_name = "seed".into();
        m.text = Some(format!("{i}: {body}"));
        store.upsert_message(&m)?;
    }

    println!("seeded {count} messages into {jid} at {path}");
    Ok(())
}
