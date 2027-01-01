//! The session's own event stream, turned into store writes and pushes.
//!
//! When the sidecar holds the session, messages arrive as frames rather than
//! through the bridge's websocket. This is the loop that reads them, writes them
//! down and tells the UI. It runs only for a host that pushes; the bridge answers
//! `unsupported` because its stream already lives in [`crate::link`].

use std::sync::Arc;
use std::time::Duration;

use joney_protocol::{
    Account, AccountState, Ack, Chat, ChatKind, Event, Media, MediaKind, MediaState, Message,
    MessageKind, NoticeLevel,
};
use joney_session::{
    SessionChat, SessionEvent, SessionMedia, SessionMediaFile, SessionMessage, SessionReceipt,
    SessionState,
};

use crate::state::{Daemon, now_ms};

/// Turn one reported message into the protocol's shape.
///
/// Nothing is invented. A message with no text is a text message with an empty
/// body rather than a media message this code cannot see, and a timestamp the
/// session did not give is stamped now, which is the closest true thing available.
pub fn message_from_session(reported: &SessionMessage) -> Message {
    let ts = if reported.ts > 0 { reported.ts } else { now_ms() };
    let mut message = Message::new(reported.id.clone(), reported.chat.clone(), ts);
    message.sender_jid = reported.from.clone();
    message.sender_name = reported.push_name.clone();
    message.from_me = reported.from_me;
    message.kind = MessageKind::Text;
    message.text = if reported.text.is_empty() {
        None
    } else {
        Some(reported.text.clone())
    };
    // `ack` is about our own messages; for an incoming one it stays the default
    // and the UI does not draw a tick on someone else's message.
    message.ack = Ack::Sent;
    message
}

/// What a receipt kind means for a tick. A kind this build does not know is
/// `None`: the store is not told something it would have to guess.
pub fn ack_from_receipt(kind: &str) -> Option<Ack> {
    match kind {
        "delivered" => Some(Ack::Delivered),
        "read" => Some(Ack::Read),
        "played" => Some(Ack::Played),
        _ => None,
    }
}

/// Apply one receipt: set the ack on every message it names, then tell the UI.
pub fn apply_receipt(daemon: &Arc<Daemon>, receipt: &SessionReceipt) {
    let Some(ack) = ack_from_receipt(&receipt.kind) else {
        return;
    };
    if receipt.ids.is_empty() {
        return;
    }
    if daemon.store.set_ack(&receipt.ids, ack).is_err() {
        return;
    }
    daemon.emit(Event::Receipt {
        message_ids: receipt.ids.clone(),
        chat_jid: receipt.chat.clone(),
        kind: ack,
        from_jid: receipt.from.clone(),
    });
}

/// Turn a reported conversation into the protocol's shape.
///
/// The kind comes from the jid and nothing else, so a chat we have never seen
/// named still lands in the right list.
///
/// Unread is the session's count, and `unread_count` carries it as an `Option`, so `None`
/// reaches the interface as "unknown" rather than as a zero. The `unread` bool beside it
/// cannot say unknown - it is a bool - so a host that reports no count reads as "not unread"
/// there. That is a wart in the protocol rather than a decision: the count is the truth, and
/// the bool is a convenience that should go when the interface next changes.
pub fn chat_from_session(reported: &SessionChat) -> Chat {
    Chat {
        jid: reported.jid.clone(),
        kind: ChatKind::of_jid(&reported.jid),
        name: reported.name.clone(),
        last_message_at: reported.last_ts.unwrap_or(0),
        preview: None,
        preview_kind: None,
        archived: false,
        ephemeral_secs: 0,
        labels: Vec::new(),
        unread: reported.unread.map(|count| count > 0).unwrap_or(false),
        unread_count: reported.unread,
        pinned: false,
        muted_until: None,
        draft: None,
        last_read_at: None,
    }
}

/// The kind of payload a message carries, from the name the session used.
pub fn media_kind(kind: &str) -> Option<MediaKind> {
    match kind {
        "image" => Some(MediaKind::Image),
        "video" => Some(MediaKind::Video),
        "gif" => Some(MediaKind::Gif),
        "audio" => Some(MediaKind::Audio),
        "voice" => Some(MediaKind::Voice),
        "sticker" => Some(MediaKind::Sticker),
        "document" => Some(MediaKind::Document),
        _ => None,
    }
}

/// Record that a message carries media. The bytes are not fetched: the row says
/// `Remote`, which is what the UI draws as "tap to download".
pub fn apply_media(daemon: &Arc<Daemon>, reported: &SessionMedia) {
    let Some(kind) = media_kind(&reported.kind) else {
        // A kind this build cannot draw is not stored as a lie.
        return;
    };
    let media = Media {
        kind,
        mime: reported.mime.clone(),
        filename: None,
        bytes: reported.size.max(0) as u64,
        width: None,
        height: None,
        seconds: None,
        state: MediaState::Remote,
        local_path: None,
        thumb: None,
    };
    let _ = daemon.store.set_media(&reported.id, &media);
}

/// Record that the bytes are on disk, and tell the UI where.
pub fn apply_media_file(daemon: &Arc<Daemon>, file: &SessionMediaFile) {
    let Ok(Some(message)) = daemon.store.message(&file.id) else {
        return;
    };
    let Some(mut media) = message.media.clone() else {
        return;
    };
    media.state = MediaState::Ready;
    media.local_path = Some(file.path.clone());
    media.bytes = file.size.max(0) as u64;
    if daemon.store.set_media(&file.id, &media).is_ok() {
        daemon.emit(Event::MediaReady {
            message_id: file.id.clone(),
            chat_jid: file.chat.clone(),
            media,
        });
    }
}

/// The account row this session is about, or a fresh one for the configured
/// device when there is none yet.
fn account_for(daemon: &Daemon) -> Account {
    if let Some(account) = daemon.me() {
        return account;
    }
    Account {
        device_id: daemon.active_device().unwrap_or_default(),
        jid: String::new(),
        phone: String::new(),
        display_name: String::new(),
        state: AccountState::Disconnected,
        is_business: false,
    }
}

/// Write the account, and say so only when it changed.
///
/// A sidecar that reconnects reports the same state again; an event per report
/// would make the interface redraw for nothing, so the row is compared first and
/// a repeat is silence.
fn say_account(daemon: &Arc<Daemon>, next: Account) {
    if daemon.me().is_some_and(|now| {
        now.state == next.state && now.jid == next.jid && now.phone == next.phone
    }) {
        return;
    }
    daemon.update_account(next.clone());
    daemon.emit(Event::AccountState { account: next });
}

/// What the session says it is: not paired, paired and online, or paired and
/// offline. The jid only fills in when the session names one, so a state event
/// that carries none cannot blank a jid that is already known.
fn apply_session_state(daemon: &Arc<Daemon>, state: &SessionState) {
    let mut account = account_for(daemon);
    account.state = if !state.paired {
        AccountState::Disconnected
    } else if state.connected {
        AccountState::Connected
    } else {
        AccountState::LoggedIn
    };
    if let Some(me) = state.me.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        account.jid = me.to_string();
        account.phone = joney_bridge::phone_of(me).to_string();
    }
    say_account(daemon, account);
}

/// A phone just linked: the account is logged in, and the jid is the one the
/// session named.
fn apply_paired(daemon: &Arc<Daemon>, jid: String) {
    let mut account = account_for(daemon);
    account.state = AccountState::LoggedIn;
    if !jid.trim().is_empty() {
        account.phone = joney_bridge::phone_of(&jid).to_string();
        account.jid = jid;
    }
    say_account(daemon, account);
}

/// Read the session's stream for as long as the daemon lives.
pub async fn run(daemon: Arc<Daemon>) {
    /// The wait after the first failure, and the longest it grows to.
    const FIRST_WAIT: Duration = Duration::from_secs(1);
    const LONGEST_WAIT: Duration = Duration::from_secs(30);
    let mut reported_error = false;
    let mut wait = FIRST_WAIT;
    loop {
        let event = daemon.session.next_event(Duration::from_secs(30)).await;
        if event.is_ok() {
            // The stream answered, so it is working: a later failure is news
            // again, and the wait starts over instead of staying at the cap.
            reported_error = false;
            wait = FIRST_WAIT;
        }
        match event {
            Ok(Some(SessionEvent::Message(reported))) => {
                let mut message = message_from_session(&reported);
                // A history sync carries no push name; the address book is the
                // better name anyway, so it fills in when the session was silent.
                if message.sender_name.is_empty() {
                    if let Ok(Some(name)) = daemon.store.contact_name(&message.sender_jid) {
                        message.sender_name = name;
                    }
                }
                // The store answers whether the row was new; either way the
                // event goes out, and a repeat is the store's business.
                match daemon.store.upsert_message(&message) {
                    Ok(_) => daemon.emit(Event::MessageNew { message }),
                    Err(e) => daemon.emit(Event::Notice {
                        level: NoticeLevel::Warn,
                        text: format!("a message could not be stored: {e}"),
                    }),
                }
            }
            Ok(Some(SessionEvent::Receipt(receipt))) => apply_receipt(&daemon, &receipt),
            Ok(Some(SessionEvent::Unreadable(reported))) => {
                // The message is on the phone and will never appear here. A gap with
                // no explanation is the worst answer available, so it is said once,
                // naming the chat the way the chat list does.
                let where_ = daemon
                    .store
                    .chat(&reported.chat)
                    .ok()
                    .flatten()
                    .map(|c| if c.name.is_empty() { c.jid } else { c.name })
                    .unwrap_or_else(|| reported.chat.clone());
                let what = if reported.unavailable {
                    "was not sent to this device by the sender"
                } else {
                    "could not be decrypted"
                };
                daemon.emit(Event::Notice {
                    level: NoticeLevel::Warn,
                    text: format!(
                        "a message in {where_} {what} - it is on the phone and will not appear here"
                    ),
                });
            }
            Ok(Some(SessionEvent::Media(reported))) => apply_media(&daemon, &reported),
            Ok(Some(SessionEvent::MediaFile(file))) => apply_media_file(&daemon, &file),
            Ok(Some(SessionEvent::Contact(contact))) => {
                // A name that does not store is a chat list that draws the jid again, which
                // looks like an empty address book rather than one that would not write.
                if let Err(err) = daemon.store.upsert_contact(&contact.jid, &contact.name) {
                    tracing::warn!(error = %err, contact = %contact.jid, "a contact name could not be stored");
                }
            }
            Ok(Some(SessionEvent::Conversation(reported))) => {
                let chat = chat_from_session(&reported);
                match daemon.store.upsert_chat(&chat) {
                    Ok(()) => daemon.emit(Event::ChatUpsert { chat }),
                    Err(e) => daemon.emit(Event::Notice {
                        level: NoticeLevel::Warn,
                        text: format!("a conversation could not be stored: {e}"),
                    }),
                }
            }
            // The session knows whether it is paired and connected, and the
            // interface reads that from the account row. Dropping it here is what
            // let a logged-out sidecar look linked.
            Ok(Some(SessionEvent::State(state))) => apply_session_state(&daemon, &state),
            Ok(Some(SessionEvent::Paired { jid })) => apply_paired(&daemon, jid),
            // A QR nobody asked for is also the pairing screen's business.
            Ok(Some(SessionEvent::Qr { .. })) => {}
            Ok(None) => {}
            Err(e) => {
                // One notice per outage, not one per retry, and the wait grows: a
                // sidecar that is not running is not going to start because it was
                // asked every two seconds for the life of the daemon. The notice
                // comes back once the stream has answered again, so a sidecar that
                // dies, is restarted and dies again is not quietly forgiven.
                if !reported_error {
                    reported_error = true;
                    daemon.emit(Event::Notice {
                        level: NoticeLevel::Error,
                        text: format!("the session stream stopped: {e}"),
                    });
                }
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(LONGEST_WAIT);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reported(text: &str, ts: i64) -> SessionMessage {
        SessionMessage {
            chat: "919999999999@s.whatsapp.net".into(),
            id: "3EB1".into(),
            from: "919999999999@s.whatsapp.net".into(),
            from_me: false,
            text: text.into(),
            ts,
            push_name: "Aarav".into(),
        }
    }

    #[test]
    fn a_reported_message_becomes_a_stored_message_without_invention() {
        let message = message_from_session(&reported("hello", 1_700_000_000_123));
        assert_eq!(message.id, "3EB1");
        assert_eq!(message.chat_jid, "919999999999@s.whatsapp.net");
        assert_eq!(message.sender_jid, "919999999999@s.whatsapp.net");
        assert_eq!(message.sender_name, "Aarav");
        assert_eq!(message.text.as_deref(), Some("hello"));
        assert_eq!(message.ts, 1_700_000_000_123);
        assert!(!message.from_me);
        assert_eq!(message.kind, MessageKind::Text);
        assert!(message.media.is_none(), "no media was reported");
    }

    #[test]
    fn an_empty_body_is_no_text_rather_than_an_empty_string() {
        let message = message_from_session(&reported("", 1));
        assert_eq!(message.text, None);
    }

    #[test]
    fn a_reported_conversation_keeps_its_kind_name_and_count() {
        let group = chat_from_session(&SessionChat {
            jid: "120363000000000000@g.us".into(),
            name: "A group".into(),
            unread: Some(3),
            last_ts: Some(99),
        });
        assert_eq!(group.kind, ChatKind::Group);
        assert_eq!(group.name, "A group");
        assert_eq!(group.unread_count, Some(3));
        assert!(group.unread);
        assert_eq!(group.last_message_at, 99);

        let unknown_count = chat_from_session(&SessionChat {
            jid: "919999999999@s.whatsapp.net".into(),
            name: "Aarav".into(),
            unread: None,
            last_ts: None,
        });
        assert_eq!(unknown_count.kind, ChatKind::Dm);
        // Unknown stays unknown: the UI draws a dot, not a zero.
        assert_eq!(unknown_count.unread_count, None);
        assert!(!unknown_count.unread);
    }

    #[test]
    fn a_media_kind_this_build_cannot_draw_is_not_stored() {
        assert_eq!(media_kind("image"), Some(MediaKind::Image));
        assert_eq!(media_kind("voice"), Some(MediaKind::Voice));
        assert_eq!(media_kind("hologram"), None);
    }

    #[test]
    fn a_receipt_kind_maps_to_the_tick_it_means() {
        assert_eq!(ack_from_receipt("delivered"), Some(Ack::Delivered));
        assert_eq!(ack_from_receipt("read"), Some(Ack::Read));
        assert_eq!(ack_from_receipt("played"), Some(Ack::Played));
        // A kind we do not know is not guessed at.
        assert_eq!(ack_from_receipt("teleported"), None);
    }

    #[test]
    fn a_missing_timestamp_is_stamped_now_rather_than_zero() {
        let message = message_from_session(&reported("hi", 0));
        assert!(message.ts > 1_700_000_000_000, "{}", message.ts);
    }

    #[test]
    fn our_own_message_keeps_from_me() {
        let mut sent = reported("mine", 5);
        sent.from_me = true;
        let message = message_from_session(&sent);
        assert!(message.from_me);
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    use joney_session::{
        Pairing, SentText, SessionChat, SessionContact, SessionError, SessionFuture, SessionHost,
        SessionState,
    };
    use std::sync::Mutex;

    /// A host that says what it was given, once, and then goes quiet.
    struct Scripted {
        events: Mutex<Vec<SessionEvent>>,
    }

    impl Scripted {
        fn new(events: Vec<SessionEvent>) -> Arc<Scripted> {
            Arc::new(Scripted {
                events: Mutex::new(events),
            })
        }
    }

    impl SessionHost for Scripted {
        fn name(&self) -> &'static str {
            "scripted"
        }
        fn pair_start(&self) -> SessionFuture<'_, Pairing> {
            Box::pin(async { Err(SessionError::unsupported("pairing", "the script says no")) })
        }
        fn state(&self) -> SessionFuture<'_, SessionState> {
            Box::pin(async { Ok(SessionState::default()) })
        }
        fn list_chats(&self) -> SessionFuture<'_, Vec<SessionChat>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn logout(&self) -> SessionFuture<'_, ()> {
            Box::pin(async { Ok(()) })
        }
        fn send_text(&self, _: &str, _: &str, _: &str) -> SessionFuture<'_, SentText> {
            Box::pin(async { Err(SessionError::unsupported("sending", "the script says no")) })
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
                Err(SessionError::unsupported("sending files", "the script says no"))
            })
        }

        fn download_media(&self, _chat: &str, _id: &str) -> SessionFuture<'_, SessionMediaFile> {
            Box::pin(async {
                Err(SessionError::unsupported("downloads", "the script holds no bytes"))
            })
        }

        fn next_event(&self, _timeout: Duration) -> SessionFuture<'_, Option<SessionEvent>> {
            Box::pin(async move {
                // The guard must not live across an await: take the next event
                // out, drop the lock, then decide whether to wait.
                let next = {
                    let mut events = self.events.lock().expect("script lock");
                    if events.is_empty() {
                        None
                    } else {
                        Some(events.remove(0))
                    }
                };
                if next.is_none() {
                    // Quiet, not failed: the loop keeps waiting.
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Ok(next)
            })
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "joney-session-link-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[tokio::test]
    async fn a_reported_message_lands_in_the_store_and_is_pushed_to_the_ui() {
        let dir = scratch("store");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();

        let host = Scripted::new(vec![SessionEvent::Message(SessionMessage {
            chat: "919999999999@s.whatsapp.net".into(),
            id: "3EB1".into(),
            from: "919999999999@s.whatsapp.net".into(),
            from_me: false,
            text: "hello".into(),
            ts: 1_700_000_000_123,
            push_name: "Aarav".into(),
        })]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();

        let task = tokio::spawn(run(daemon.clone()));
        let pushed = tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .expect("no event was pushed")
            .expect("event");
        match pushed {
            Event::MessageNew { message } => {
                assert_eq!(message.id, "3EB1");
                assert_eq!(message.text.as_deref(), Some("hello"));
            }
            other => panic!("{other:?}"),
        }

        let stored = daemon
            .store
            .message("3EB1")
            .expect("store read")
            .expect("the message was not stored");
        assert_eq!(stored.text.as_deref(), Some("hello"));
        assert_eq!(stored.chat_jid, "919999999999@s.whatsapp.net");
        task.abort();
    }

    fn history_message(chat: &str, id: &str, text: &str, ts: i64) -> SessionMessage {
        SessionMessage {
            chat: chat.into(),
            id: id.into(),
            from: chat.into(),
            from_me: false,
            text: text.into(),
            ts,
            push_name: String::new(),
        }
    }

    #[tokio::test]
    async fn a_contact_name_fills_in_for_a_message_that_carried_none() {
        let dir = scratch("contacts");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919999999999@s.whatsapp.net";

        let host = Scripted::new(vec![
            SessionEvent::Contact(SessionContact {
                jid: jid.into(),
                name: "Aarav Singh".into(),
            }),
            SessionEvent::Message(history_message(jid, "m1", "hello", 100)),
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut stored = None;
        while stored.is_none() {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::MessageNew { message } = event {
                stored = Some(message);
            }
        }
        let message = stored.expect("a message");
        assert_eq!(message.sender_name, "Aarav Singh");
        assert_eq!(
            daemon.store.contact_name(jid).expect("store read").as_deref(),
            Some("Aarav Singh")
        );
        task.abort();
    }

    #[tokio::test]
    async fn media_is_described_when_it_arrives_and_ready_when_it_is_fetched() {
        let dir = scratch("media");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919999999999@s.whatsapp.net";

        let host = Scripted::new(vec![
            SessionEvent::Message(history_message(jid, "m1", "", 100)),
            SessionEvent::Media(SessionMedia {
                chat: jid.into(),
                id: "m1".into(),
                kind: "image".into(),
                mime: "image/jpeg".into(),
                caption: "look".into(),
                size: 1234,
                ts: 100,
            }),
            SessionEvent::MediaFile(SessionMediaFile {
                chat: jid.into(),
                id: "m1".into(),
                path: "fetched.jpg".into(),
                size: 1234,
            }),
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut ready = None;
        while ready.is_none() {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::MediaReady { media, .. } = event {
                ready = Some(media);
            }
        }
        let media = ready.expect("a media-ready event");
        assert_eq!(media.state, MediaState::Ready);
        assert_eq!(media.local_path.as_deref(), Some("fetched.jpg"));
        assert_eq!(media.kind, MediaKind::Image);
        assert_eq!(media.mime, "image/jpeg");

        let stored = daemon
            .store
            .message("m1")
            .expect("store read")
            .expect("the message was not stored");
        let stored_media = stored.media.expect("the row has no media");
        assert_eq!(stored_media.state, MediaState::Ready);
        assert_eq!(stored_media.local_path.as_deref(), Some("fetched.jpg"));
        task.abort();
    }

    #[tokio::test]
    async fn a_history_sync_lands_as_a_conversation_and_its_messages_in_order() {
        let dir = scratch("history");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let group = "120363000000000000@g.us";

        // The order the sidecar streams a sync in: the conversation, then its
        // messages oldest first.
        let host = Scripted::new(vec![
            SessionEvent::Conversation(SessionChat {
                jid: group.into(),
                name: "A group".into(),
                unread: Some(2),
                last_ts: Some(300),
            }),
            SessionEvent::Message(history_message(group, "m1", "first", 100)),
            SessionEvent::Message(history_message(group, "m2", "second", 200)),
            SessionEvent::Message(history_message(group, "m3", "third", 300)),
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut seen = 0;
        while seen < 4 {
            tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            seen += 1;
        }

        let stored = daemon
            .store
            .chat(group)
            .expect("store read")
            .expect("the conversation was not stored");
        assert_eq!(stored.name, "A group");
        assert_eq!(stored.unread_count, Some(2));
        assert_eq!(stored.last_message_at, 300);

        // The store hands a window back newest first, whatever order it was fed.
        let (rows, has_more) = daemon.store.messages(group, None, 10).expect("messages");
        assert!(!has_more);
        let ids: Vec<&str> = rows.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["m3", "m2", "m1"]);
        assert_eq!(rows[0].text.as_deref(), Some("third"));
        assert_eq!(rows[2].text.as_deref(), Some("first"));
        task.abort();
    }

    /// The directory finds channels by name. It will not guess a country to
    /// browse by, and it says so instead of answering with an empty list - that
    /// sentence is what the docs point at, so it is pinned here.
    #[tokio::test]
    async fn a_channel_directory_with_no_name_to_look_for_says_what_it_needs() {
        let dir = scratch("channel-name");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::ChannelDirectory {
                view: None,
                query: Some(String::from("   ")),
                cursor: None,
            },
        )
        .await;
        let error = reply.error.expect("a directory with nothing to look for is refused");
        assert_eq!(error.code, joney_protocol::ErrorCode::BadRequest);
        assert!(
            error.message.contains("found by name"),
            "the refusal says what it needs rather than showing an empty list: {}",
            error.message
        );
    }

    /// Clearing the avatar cache removes the files joney wrote and counts them,
    /// and it leaves anything else in that folder alone: the media folder can be
    /// pointed anywhere, so it is never simply emptied.
    #[tokio::test]
    async fn clearing_the_avatar_cache_takes_only_what_joney_wrote() {
        let dir = scratch("clear-avatars");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let avatars = dir.join("media").join("avatars");
        std::fs::create_dir_all(&avatars).expect("avatar folder");
        let ours = avatars.join("someone.img");
        let theirs = avatars.join("notes.txt");
        std::fs::write(&ours, [0u8; 12]).expect("write");
        std::fs::write(&theirs, b"not joney's").expect("write");
        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::ClearCache {
                what: joney_protocol::CacheKind::Avatars,
            },
        )
        .await;
        assert!(reply.error.is_none(), "clearing the avatar cache is answered");
        assert!(!ours.exists(), "the picture joney wrote is gone");
        assert!(theirs.exists(), "a file joney did not write is left where it was");
    }

    /// Clearing a chat is local: the store keeps the rows behind a watermark,
    /// answers how many it cleared, and the chat shows nothing afterwards. The
    /// count in the answer is what the interface reports, so it is worth pinning
    /// that it is the rows that were there and not a fixed number.
    #[tokio::test]
    async fn clearing_a_chat_says_how_many_rows_went_and_leaves_nothing_showing() {
        let dir = scratch("clear-chat");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let daemon = Daemon::with_session(config, Scripted::new(Vec::new())).expect("daemon");

        let jid = String::from("919999999999@s.whatsapp.net");
        let chat = Chat {
            jid: jid.clone(),
            kind: ChatKind::of_jid(&jid),
            ..Default::default()
        };
        daemon.store.upsert_chat(&chat).expect("chat");
        let mut message = joney_protocol::Message::new("3EB1", &jid, 1_700_000_000_000);
        message.text = Some(String::from("hello"));
        daemon.store.upsert_message(&message).expect("message");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::ChatClear {
                chat_jid: jid.clone(),
            },
        )
        .await;
        assert!(reply.ok, "clearing a chat is answered: {:?}", reply.error);
        let answer = reply.result.clone().expect("clearing a chat answers with a count");
        assert_eq!(answer["cleared"], 1, "the answer counts the row that was there: {answer}");

        let (rows, _more) = daemon.store.messages(&jid, None, 10).expect("messages");
        assert!(
            rows.is_empty(),
            "a cleared chat shows nothing, found {} rows",
            rows.len()
        );
    }

    /// The session says it is not paired. That has to reach the account row, or
    /// the interface keeps offering a client that looks linked and is not.
    #[test]
    fn a_state_that_says_unpaired_makes_the_account_disconnected() {
        let dir = scratch("state-unpaired");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let daemon = Daemon::with_session(config, Scripted::new(Vec::new())).expect("daemon");
        let mut events = daemon.events.subscribe();

        apply_session_state(
            &daemon,
            &SessionState {
                paired: false,
                connected: false,
                me: None,
            },
        );

        assert_eq!(
            daemon.me().map(|a| a.state),
            Some(AccountState::Disconnected),
            "the row says what the session said"
        );
        assert!(
            matches!(events.try_recv(), Ok(Event::AccountState { .. })),
            "and the interface was told"
        );
    }

    /// A sidecar that reconnects reports the same state again. The row is written
    /// once and the interface hears it once, so the banner cannot flash on a
    /// repeat that says nothing new.
    #[test]
    fn the_same_state_twice_is_said_once() {
        let dir = scratch("state-repeat");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let daemon = Daemon::with_session(config, Scripted::new(Vec::new())).expect("daemon");
        let mut events = daemon.events.subscribe();

        let state = SessionState {
            paired: true,
            connected: true,
            me: Some(String::from("919999999999@s.whatsapp.net")),
        };
        apply_session_state(&daemon, &state);
        apply_session_state(&daemon, &state);

        let mut said = 0;
        while let Ok(Event::AccountState { .. }) = events.try_recv() {
            said += 1;
        }
        assert_eq!(said, 1, "one change, one event");
        assert_eq!(
            daemon.me().map(|a| (a.state, a.jid)),
            Some((AccountState::Connected, String::from("919999999999@s.whatsapp.net"))),
            "and the jid came with it"
        );
    }

    /// The wiring: a state event on the session's stream reaches the account, not
    /// just the function that maps it.
    #[tokio::test]
    async fn a_session_state_reaches_the_account_row() {
        let dir = scratch("state-wire");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(vec![SessionEvent::State(SessionState {
            paired: false,
            connected: false,
            me: None,
        })]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        tokio::spawn(super::run(daemon.clone()));

        let wait = async {
            loop {
                if let Ok(Event::AccountState { .. }) = events.recv().await {
                    return;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(5), wait)
            .await
            .expect("the state reached the account");
        assert_eq!(
            daemon.me().map(|a| a.state),
            Some(AccountState::Disconnected)
        );
    }

    /// A draft is local state. It is set, it reads back, and blank text takes it
    /// away rather than storing an empty one - the composer's own rule, kept
    /// where the store cannot disagree with it.
    #[tokio::test]
    async fn a_draft_is_set_read_back_and_taken_away_by_blank_text() {
        let dir = scratch("draft");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let daemon = Daemon::with_session(config, Scripted::new(Vec::new())).expect("daemon");
        let jid = String::from("919999999999@s.whatsapp.net");
        let chat = Chat {
            jid: jid.clone(),
            kind: ChatKind::of_jid(&jid),
            ..Default::default()
        };
        daemon.store.upsert_chat(&chat).expect("chat");
        let mut message = joney_protocol::Message::new("3EB1", &jid, 1_700_000_000_000);
        message.text = Some(String::from("hello"));
        daemon.store.upsert_message(&message).expect("message");

        let set = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::DraftSet {
                chat_jid: jid.clone(),
                text: String::from("half a thought"),
            },
        )
        .await;
        assert!(set.ok, "setting a draft is answered: {:?}", set.error);
        assert_eq!(
            daemon.store.chat(&jid).expect("chat").expect("the chat is there").draft.as_deref(),
            Some("half a thought"),
            "the draft is in the store, where a restart can find it"
        );

        let cleared = crate::commands::handle(
            daemon.clone(),
            String::from("2"),
            joney_protocol::Command::DraftSet {
                chat_jid: jid.clone(),
                text: String::from("   "),
            },
        )
        .await;
        assert!(cleared.ok, "clearing a draft is answered: {:?}", cleared.error);
        assert_eq!(
            daemon.store.chat(&jid).expect("chat").expect("the chat is there").draft,
            None,
            "blank text is no draft, not an empty one"
        );
    }

    /// A star is joney's own set, because the bridge never lists one. The
    /// starred screen reads the store, so the store is what this pins.
    #[tokio::test]
    async fn starring_a_message_lists_it_and_unstarring_takes_it_back() {
        let dir = scratch("star");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let daemon = Daemon::with_session(config, Scripted::new(Vec::new())).expect("daemon");
        let jid = String::from("919999999999@s.whatsapp.net");
        let chat = Chat {
            jid: jid.clone(),
            kind: ChatKind::of_jid(&jid),
            ..Default::default()
        };
        daemon.store.upsert_chat(&chat).expect("chat");
        let mut message = joney_protocol::Message::new("3EB1", &jid, 1_700_000_000_000);
        message.text = Some(String::from("hello"));
        daemon.store.upsert_message(&message).expect("message");

        let on = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::Star {
                chat_jid: jid.clone(),
                message_id: String::from("3EB1"),
                on: true,
            },
        )
        .await;
        assert!(on.ok, "starring is answered: {:?}", on.error);
        let listed = daemon.store.starred(10).expect("starred");
        assert_eq!(listed.len(), 1, "one message is starred");
        assert_eq!(listed[0].1.id, "3EB1");

        let off = crate::commands::handle(
            daemon.clone(),
            String::from("2"),
            joney_protocol::Command::Star {
                chat_jid: jid.clone(),
                message_id: String::from("3EB1"),
                on: false,
            },
        )
        .await;
        assert!(off.ok, "unstarring is answered: {:?}", off.error);
        assert!(
            daemon.store.starred(10).expect("starred").is_empty(),
            "nothing is starred afterwards"
        );
    }

    /// "Delete for me" takes the row out of the store whatever the bridge says
    /// about it. The bridge call is best effort by design, so this also pins
    /// that a bridge that is not there does not stop the local delete.
    #[tokio::test]
    async fn deleting_for_me_takes_the_row_out_of_the_store() {
        let dir = scratch("delete-local");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let daemon = Daemon::with_session(config, Scripted::new(Vec::new())).expect("daemon");
        let jid = String::from("919999999999@s.whatsapp.net");
        let chat = Chat {
            jid: jid.clone(),
            kind: ChatKind::of_jid(&jid),
            ..Default::default()
        };
        daemon.store.upsert_chat(&chat).expect("chat");
        let mut message = joney_protocol::Message::new("3EB1", &jid, 1_700_000_000_000);
        message.text = Some(String::from("hello"));
        daemon.store.upsert_message(&message).expect("message");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::DeleteLocal {
                chat_jid: jid.clone(),
                message_id: String::from("3EB1"),
            },
        )
        .await;
        assert!(reply.ok, "deleting for me is answered: {:?}", reply.error);
        assert!(
            daemon.store.message("3EB1").expect("message").is_none(),
            "the row is gone from the store"
        );
        let (rows, _more) = daemon.store.messages(&jid, None, 10).expect("messages");
        assert!(rows.is_empty(), "and gone from the chat: {} rows", rows.len());
    }

    /// Pairing is asked of the host that holds the session, not of the bridge.
    /// The scripted host refuses with its own sentence, and that sentence coming
    /// back is the proof this arm takes the sidecar route: the bridge route would
    /// fail with a connection error instead.
    #[tokio::test]
    async fn a_pairing_code_is_asked_of_the_session_host_rather_than_the_bridge() {
        let dir = scratch("pair-route");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::AccountLoginQr {
                device_id: String::from("1"),
            },
        )
        .await;
        let error = reply.error.expect("the scripted host will not pair");
        assert!(
            error.message.contains("the script says no"),
            "the refusal comes from the session host, which is the route this arm takes: {}",
            error.message
        );
    }

    /// A search over every chat answers rather than refusing. The merge that
    /// brought this tree together had a refusal arm for it on one side and the
    /// real arm on the other, and this pins which one won.
    #[tokio::test]
    async fn a_search_across_chats_is_answered_rather_than_refused() {
        let dir = scratch("search-all");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::SearchAll {
                query: String::from("invoice"),
                chats: 3,
            },
        )
        .await;
        assert!(
            reply.error.is_none(),
            "the search runs against the local index, which is empty here rather than missing"
        );
    }
}
