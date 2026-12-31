//! The session's own event stream, turned into store writes and pushes.
//!
//! When the sidecar holds the session, messages arrive as frames rather than
//! through the bridge's websocket. This is the loop that reads them, writes them
//! down and tells the UI. It runs only for a host that pushes; the bridge answers
//! `unsupported` because its stream already lives in [`crate::link`].

use std::sync::Arc;
use std::time::Duration;

use joney_protocol::{
    Ack, Chat, ChatKind, ChatPresenceState, Event, Media, MediaKind, MediaState, Message,
    MessageKind, NoticeLevel, PresenceState,
};
use joney_session::{
    SessionChat, SessionChatPresence, SessionEdited, SessionEvent, SessionMedia, SessionMediaFile,
    SessionMessage, SessionPresence, SessionReaction, SessionReceipt, SessionRevoked,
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

/// The name to show for a person: what the session called them, then the
/// address book, then the number itself.
///
/// A blank name is the one answer that is never right. In a group thread it
/// reads as a message from nobody, and the same blank lands in the reaction
/// list. The session's push name wins because it is the name that person is
/// using right now, which is the one WhatsApp Web shows.
pub fn name_or_number(reported: &str, contact: Option<&str>, jid: &str) -> String {
    let reported = reported.trim();
    if !reported.is_empty() {
        return reported.to_string();
    }
    if let Some(contact) = contact.map(str::trim)
        && !contact.is_empty()
    {
        return contact.to_string();
    }
    if jid.trim().is_empty() {
        return String::new();
    }
    crate::link::display_fallback(jid)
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
/// Keep a label the account reported, or take it away when the edit deleted it.
/// The list this client shows is built here: WhatsApp has no call that lists
/// labels, so the edits are the only account of them there is.
fn apply_label(daemon: &Daemon, label: &joney_session::SessionLabel) {
    let stored = if label.deleted {
        daemon.store.delete_label(&label.id)
    } else {
        daemon.store.upsert_label(&joney_protocol::Label {
            id: label.id.clone(),
            name: label.name.clone(),
            color: label.color.clone(),
        })
    };
    match stored {
        Ok(()) => {
            if let Ok(labels) = daemon.store.labels() {
                daemon.emit(Event::LabelChanged { labels });
            }
        }
        // A label that could not be kept is said out loud: a list that quietly
        // forgets one is worse than a notice.
        Err(e) => daemon.emit(Event::Notice {
            level: NoticeLevel::Warn,
            text: format!("a label could not be stored: {e}"),
        }),
    }
}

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

/// Apply a revoke made somewhere else: the row keeps its place as a tombstone,
/// which is what WhatsApp shows, and the UI is told.
pub fn apply_revoked(daemon: &Arc<Daemon>, revoked: &SessionRevoked) {
    if daemon.store.mark_revoked(&revoked.id).is_err() {
        return;
    }
    refresh_preview(daemon, &revoked.chat);
    daemon.emit(Event::MessageRevoked {
        id: revoked.id.clone(),
        chat_jid: revoked.chat.clone(),
    });
}

/// Apply an edit made somewhere else: the new text replaces the old, and the
/// message keeps the time it was edited at.
pub fn apply_edited(daemon: &Arc<Daemon>, edited: &SessionEdited) {
    if daemon
        .store
        .edit_text(&edited.id, &edited.text, edited.ts)
        .is_err()
    {
        return;
    }
    refresh_preview(daemon, &edited.chat);
    daemon.emit(Event::MessageEdit {
        id: edited.id.clone(),
        chat_jid: edited.chat.clone(),
        text: edited.text.clone(),
        edited_at: edited.ts,
    });
}

/// Bring a chat row's last line back in line with the messages under it.
///
/// A message that changes after it arrived leaves the row showing something
/// that is no longer true: an edit leaves the old words, a revoke leaves words
/// that were taken back, a delete leaves a line that is gone. The row is rebuilt
/// from the newest message the chat still has, which is the same rule the
/// arriving path uses. `set_chat_preview` never moves the row's time backwards,
/// so an older message cannot drag the row back.
pub fn refresh_preview(daemon: &Arc<Daemon>, chat_jid: &str) {
    let Ok(Some(chat)) = daemon.store.chat(chat_jid) else {
        return;
    };
    let newest = daemon
        .store
        .messages(chat_jid, None, 1)
        .ok()
        .and_then(|(mut page, _)| page.pop());
    let (preview, kind) = match &newest {
        Some(message) => (
            crate::link::preview_line(chat_jid, message, daemon.preview_chars()),
            crate::link::preview_kind_of(message),
        ),
        None => (String::new(), None),
    };
    if chat.preview.as_deref() == Some(preview.as_str()) && chat.preview_kind == kind {
        return;
    }
    let ts = newest
        .as_ref()
        .map(|message| message.ts)
        .unwrap_or(chat.last_message_at);
    // The row is written from what the store holds now, not from what arrived
    // last: a message that has gone takes its time with it, so this is the one
    // place where the row's time may move backwards.
    if daemon
        .store
        .reset_chat_preview(chat_jid, &preview, kind, ts)
        .is_err()
    {
        return;
    }
    if let Ok(Some(chat)) = daemon.store.chat(chat_jid) {
        daemon.emit(Event::ChatUpsert { chat });
    }
}

/// Apply one typing notice: it is the other person's state, not a stored fact,
/// so it goes straight to the UI.
pub fn apply_chat_presence(daemon: &Arc<Daemon>, presence: &SessionChatPresence) {
    let state = match presence.state.as_str() {
        "composing" | "start" => ChatPresenceState::Typing,
        "recording" => ChatPresenceState::Recording,
        _ => ChatPresenceState::Paused,
    };
    daemon.emit(Event::ChatPresence {
        jid: presence.chat.clone(),
        state,
    });
}

/// Apply one presence report: online or away, and when they were last seen.
pub fn apply_presence(daemon: &Arc<Daemon>, presence: &SessionPresence) {
    let state = if presence.state == "available" {
        PresenceState::Available
    } else {
        PresenceState::Unavailable
    };
    daemon.emit(Event::Presence {
        jid: presence.from.clone(),
        state,
        last_seen: if presence.ts > 0 {
            Some(presence.ts)
        } else {
            None
        },
    });
}

/// Apply one reaction: write it on the message, then tell the UI. An empty
/// emoji takes the person's reaction off, which is what WhatsApp sends when it
/// is removed.
pub fn apply_reaction(daemon: &Arc<Daemon>, reaction: &SessionReaction) {
    let contact = daemon.store.contact_name(&reaction.from).ok().flatten();
    let name = name_or_number("", contact.as_deref(), &reaction.from);
    if daemon
        .store
        .set_reaction(
            &reaction.id,
            &reaction.from,
            &name,
            &reaction.emoji,
            reaction.ts,
        )
        .is_err()
    {
        return;
    }
    if let Ok(reactions) = daemon.store.reactions(&reaction.id) {
        daemon.emit(Event::ReactionChanged {
            message_id: reaction.id.clone(),
            chat_jid: reaction.chat.clone(),
            reactions,
        });
    }
}

/// Turn a reported conversation into the protocol's shape.
///
/// The kind comes from the jid and nothing else, so a chat we have never seen
/// named still lands in the right list. Unread is the session's count; `None`
/// stays `None` so the UI can say "unknown" rather than draw a zero.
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

/// Write one arriving message down, and update the chat row it belongs to.
///
/// A message is two things at once: a row in the thread, and the newest line of
/// a chat. The bridge path has always done both; the session path only did the
/// first, so a sidecar account's chat list never showed a new preview or an
/// unread badge for a chat that was not open.
pub fn apply_arrived(daemon: &Arc<Daemon>, message: Message) {
    // A sidecar sends again what it already sent when it reconnects. The same
    // message twice would read as the person saying it again, and would raise
    // the badge twice, so the second sight of one id is dropped.
    if !daemon.first_sight(format!("message:{}", message.id)) {
        return;
    }
    // Read the chat before the message is written: storing a message moves the
    // chat's own last-message time, and the badge decision is about what the
    // chat knew before this one arrived.
    let chat_before = daemon.store.chat(&message.chat_jid).ok().flatten();
    // A message can arrive from someone this client has never talked to. The
    // chat row has to exist before the message can point at it, so it is made
    // here the way the bridge path makes it: named after whoever wrote, or by
    // the number when the session did not say.
    if chat_before.is_none() {
        let who = if message.sender_name.trim().is_empty() {
            crate::link::display_fallback(&message.sender_jid)
        } else {
            message.sender_name.clone()
        };
        let chat = Chat {
            jid: message.chat_jid.clone(),
            kind: ChatKind::of_jid(&message.chat_jid),
            name: if message.chat_jid.ends_with("@g.us") {
                crate::link::display_fallback(&message.chat_jid)
            } else {
                who
            },
            last_message_at: message.ts,
            // The message that made the chat is also the one nobody has read.
            unread: !message.from_me,
            unread_count: if message.from_me { None } else { Some(1) },
            ..Default::default()
        };
        let _ = daemon.store.upsert_chat(&chat);
        daemon.emit(Event::ChatUpsert { chat });
    }
    if daemon.store.upsert_message(&message).is_err() {
        daemon.emit(Event::Notice {
            level: NoticeLevel::Warn,
            text: String::from("a message could not be stored"),
        });
        return;
    }
    let preview_chars = daemon.preview_chars();
    let preview = crate::link::preview_line(&message.chat_jid, &message, preview_chars);
    let _ = daemon.store.set_chat_preview(
        &message.chat_jid,
        &preview,
        crate::link::preview_kind_of(&message),
        message.ts,
    );

    // Only a message newer than anything the chat already knew about raises the
    // badge. A history sync reports the count itself and then hands over the
    // messages that count already covers, so counting those again would double
    // it.
    if !message.from_me
        && let Some(chat) = &chat_before
        && chat.last_message_at < message.ts
        && chat.last_read_at.unwrap_or(0) < message.ts
    {
        // A count nobody has is not zero. A chat whose unread count was never
        // reported stays without one, so the badge says unread without a number
        // instead of claiming exactly one.
        let count = chat.unread_count.map(|count| count + 1);
        let _ = daemon.store.set_chat_flags(
            &message.chat_jid,
            None,
            None,
            None,
            Some(true),
            Some(count),
            None,
        );
        daemon.emit(Event::ChatFlagChanged {
            jid: message.chat_jid.clone(),
            archived: None,
            pinned: None,
            muted_until: None,
            unread: Some(true),
            unread_count: Some(count),
        });
    }

    if let Some(chat) = daemon.store.chat(&message.chat_jid).ok().flatten() {
        daemon.emit(Event::ChatUpsert { chat });
    }
    daemon.emit(Event::MessageNew { message });
}

/// Read the session's stream for as long as the daemon lives.
pub async fn run(daemon: Arc<Daemon>) {
    let mut reported_error = false;
    loop {
        match daemon.session.next_event(Duration::from_secs(30)).await {
            Ok(Some(SessionEvent::Message(reported))) => {
                // A frame that names no chat has nowhere to go: filing it would
                // invent a conversation under an empty address. One with no id
                // could never be told apart from the next copy of itself, so a
                // resync would keep whichever arrived first. Both are dropped
                // and said out loud rather than stored as if they were fine.
                if reported.chat.trim().is_empty() || reported.id.trim().is_empty() {
                    daemon.emit(Event::Notice {
                        level: NoticeLevel::Warn,
                        text: "a message arrived with no chat in it, and was dropped".into(),
                    });
                    continue;
                }
                let mut message = message_from_session(&reported);
                // A history sync carries no push name, so the address book fills
                // in, and a stranger the book has never heard of is shown by
                // their number rather than by nothing at all.
                let contact = daemon
                    .store
                    .contact_name(&message.sender_jid)
                    .ok()
                    .flatten();
                message.sender_name =
                    name_or_number(&message.sender_name, contact.as_deref(), &message.sender_jid);
                apply_arrived(&daemon, message);
            }
            Ok(Some(SessionEvent::Receipt(receipt))) => apply_receipt(&daemon, &receipt),
            Ok(Some(SessionEvent::Reaction(reaction))) => apply_reaction(&daemon, &reaction),
            Ok(Some(SessionEvent::Revoked(revoked))) => apply_revoked(&daemon, &revoked),
            Ok(Some(SessionEvent::Edited(edited))) => apply_edited(&daemon, &edited),
            Ok(Some(SessionEvent::ChatPresence(presence))) => {
                apply_chat_presence(&daemon, &presence)
            }
            Ok(Some(SessionEvent::Presence(presence))) => apply_presence(&daemon, &presence),
            Ok(Some(SessionEvent::Media(reported))) => apply_media(&daemon, &reported),
            Ok(Some(SessionEvent::MediaFile(file))) => apply_media_file(&daemon, &file),
            Ok(Some(SessionEvent::Contact(contact))) => {
                let _ = daemon.store.upsert_contact(&contact.jid, &contact.name);
                // A new name for somebody this account already has a chat with
                // changes what that chat is called. The row is rewritten and the
                // list told, rather than the name sitting in the store until
                // something else happens to refetch the chat.
                if !contact.name.trim().is_empty()
                    && let Ok(Some(mut chat)) = daemon.store.chat(&contact.jid)
                    && chat.name != contact.name
                {
                    chat.name = contact.name.clone();
                    if daemon.store.upsert_chat(&chat).is_ok() {
                        daemon.emit(Event::ChatUpsert { chat });
                    }
                }
            }
            Ok(Some(SessionEvent::Conversation(reported))) => {
                let mut chat = chat_from_session(&reported);
                // A sync knows a chat's name and how much of it is unread, and
                // nothing else about it. The flags this device holds - archived,
                // pinned, muted, a timer, labels, a draft, where the reading got
                // to - are not in the frame, and writing the frame's defaults over
                // them would silently undo what the person set here: an archived
                // chat would jump back into the inbox on the next sync.
                if let Ok(Some(existing)) = daemon.store.chat(&chat.jid) {
                    chat.archived = existing.archived;
                    chat.pinned = existing.pinned;
                    chat.muted_until = existing.muted_until;
                    chat.ephemeral_secs = existing.ephemeral_secs;
                    chat.labels = existing.labels;
                    chat.draft = existing.draft;
                    chat.last_read_at = existing.last_read_at;
                    chat.preview = existing.preview;
                    chat.preview_kind = existing.preview_kind;
                    chat.last_message_at = chat.last_message_at.max(existing.last_message_at);
                    // An empty name is not a name: it is a frame that did not
                    // carry one, so the name here is kept.
                    if chat.name.trim().is_empty() {
                        chat.name = existing.name;
                    }
                }
                match daemon.store.upsert_chat(&chat) {
                    Ok(()) => daemon.emit(Event::ChatUpsert { chat }),
                    Err(e) => daemon.emit(Event::Notice {
                        level: NoticeLevel::Warn,
                        text: format!("a conversation could not be stored: {e}"),
                    }),
                }
            }
            // A state change with no account row to attach it to is not worth a
            // toast; the pairing screen reads state directly.
            Ok(Some(SessionEvent::Archived { jid, archived })) => {
                // A chat archived on the phone leaves this client's inbox too.
                // A chat this client has never seen is still a real chat the
                // person has, so it is made here rather than dropping the flag.
                let mut chat = match daemon.store.chat(&jid) {
                    Ok(Some(chat)) => chat,
                    _ => Chat {
                        jid: jid.clone(),
                        kind: ChatKind::of_jid(&jid),
                        name: crate::link::display_fallback(&jid),
                        ..Default::default()
                    },
                };
                if chat.archived != archived {
                    chat.archived = archived;
                    if daemon.store.upsert_chat(&chat).is_ok() {
                        daemon.emit(Event::ChatUpsert { chat });
                    }
                }
            }
            Ok(Some(SessionEvent::ChatRead { jid, read })) => {
                // A chat read on the phone is read here too. A chat marked
                // unread comes back with no count, so the badge says "unread"
                // without a number rather than inventing one.
                if let Ok(Some(mut chat)) = daemon.store.chat(&jid) {
                    let count = if read { Some(0) } else { None };
                    if chat.unread != !read || chat.unread_count != count {
                        chat.unread = !read;
                        chat.unread_count = count;
                        if daemon.store.upsert_chat(&chat).is_ok() {
                            daemon.emit(Event::ChatUpsert { chat });
                        }
                    }
                }
            }
            Ok(Some(SessionEvent::ChatCleared { jid, before_ts })) => {
                // A clear from the phone took everything older than that moment.
                // Each row that went is named to the screen, so the open thread
                // drops those and keeps what arrived after the clear.
                match daemon.store.clear_chat_before(&jid, before_ts) {
                    Ok(ids) => {
                        let cleared = !ids.is_empty();
                        for id in ids {
                            daemon.emit(Event::MessageDeleted {
                                id,
                                chat_jid: jid.clone(),
                            });
                        }
                        // A badge counts messages, so a chat left with none has
                        // nothing to count: without this the list would keep
                        // saying three unread about a thread that is empty.
                        let empty = daemon
                            .store
                            .messages(&jid, None, 1)
                            .map(|(page, _)| page.is_empty())
                            .unwrap_or(false);
                        if empty && cleared {
                            let _ = daemon.store.set_chat_flags(
                                &jid,
                                None,
                                None,
                                None,
                                Some(false),
                                Some(Some(0)),
                                None,
                            );
                            if let Ok(Some(chat)) = daemon.store.chat(&jid) {
                                daemon.emit(Event::ChatUpsert { chat });
                            }
                        }
                    }
                    Err(e) => daemon.emit(Event::Notice {
                        level: NoticeLevel::Warn,
                        text: format!("a clear from the phone could not be applied: {e}"),
                    }),
                }
            }
            Ok(Some(SessionEvent::ChatDeleted { jid })) => {
                // A chat deleted on the phone is deleted here: the row and its
                // messages go, and the list is told to drop it rather than
                // keeping an empty conversation that no longer exists anywhere.
                match daemon.store.remove_chat(&jid) {
                    Ok(()) => daemon.emit(Event::ChatRemoved { jid }),
                    Err(e) => daemon.emit(Event::Notice {
                        level: NoticeLevel::Warn,
                        text: format!("a chat deleted on the phone could not be removed here: {e}"),
                    }),
                }
            }
            Ok(Some(SessionEvent::Label(label))) => apply_label(&daemon, &label),
            Ok(Some(SessionEvent::State(_))) | Ok(Some(SessionEvent::Paired { .. })) => {}
            // A QR nobody asked for is also the pairing screen's business.
            Ok(Some(SessionEvent::Qr { .. })) => {}
            Ok(None) => {}
            Err(e) => {
                // One notice, not one per retry: a dead sidecar would otherwise
                // fill the screen with the same sentence every few seconds.
                if !reported_error {
                    reported_error = true;
                    daemon.emit(Event::Notice {
                        level: NoticeLevel::Error,
                        text: format!("the session stream stopped: {e}"),
                    });
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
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
    fn a_person_is_named_by_their_push_name_then_the_book_then_their_number() {
        let jid = "919812345678@s.whatsapp.net";
        assert_eq!(name_or_number("Aarav", Some("Aarav Singh"), jid), "Aarav");
        assert_eq!(name_or_number("  ", Some("Ravi"), jid), "Ravi");
        assert_eq!(name_or_number("", None, jid), "+919812345678");
        assert_eq!(name_or_number("", Some("   "), jid), "+919812345678");
        // An @lid has no readable number: the last four digits name it instead.
        assert_eq!(
            name_or_number("", None, "204812345678901@lid"),
            "…8901"
        );
        assert_eq!(name_or_number("", None, ""), "");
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

    /// A host that says what it was given, once, and then goes quiet. Its name
    /// is the switch the daemon reads to pick a route, so a double standing in
    /// for a sidecar host says "sidecar": that is how a route guarded on the
    /// host's name gets tested at all.
    struct Scripted {
        name: &'static str,
        events: Mutex<Vec<SessionEvent>>,
        /// Every group change the daemon asked for, in the order it asked: the
        /// only way a test can say what reached the wire.
        asks: Mutex<Vec<(String, String, String)>>,
        /// Every read receipt the daemon asked for, in the order it asked: the
        /// chat, who the messages were from, and which messages.
        reads: Mutex<Vec<(String, String, Vec<String>)>>,
        /// Every played receipt the daemon asked for: the chat, the voice note,
        /// and who sent it.
        plays: Mutex<Vec<(String, String, String)>>,
        /// Every label edit the daemon asked for: the id, the name, the colour
        /// and whether it was a delete.
        labels: Mutex<Vec<(String, String, i32, bool)>>,
        /// What pair_start answers, if a test wants an answer at all.
        pairing: Mutex<Option<Pairing>>,
        /// What the privacy read and write answer, if a test wants an answer.
        privacy: Mutex<Option<joney_session::SessionPrivacy>>,
    }

    impl Scripted {
        fn new(events: Vec<SessionEvent>) -> Arc<Scripted> {
            Scripted::named("scripted", events)
        }

        /// A scripted host that calls itself something else, for the paths that
        /// ask the host which it is.
        fn named(name: &'static str, events: Vec<SessionEvent>) -> Arc<Scripted> {
            Arc::new(Scripted {
                name,
                events: Mutex::new(events),
                asks: Mutex::new(Vec::new()),
                reads: Mutex::new(Vec::new()),
                plays: Mutex::new(Vec::new()),
                labels: Mutex::new(Vec::new()),
                pairing: Mutex::new(None),
                privacy: Mutex::new(None),
            })
        }

        /// Answer pair_start with this, once.
        fn with_pairing(&self, answer: Pairing) {
            *self.pairing.lock().expect("pairing") = Some(answer);
        }

        /// The same double, standing in for a sidecar session.
        fn as_sidecar(events: Vec<SessionEvent>) -> Arc<Scripted> {
            Arc::new(Scripted {
                name: "sidecar",
                events: Mutex::new(events),
                asks: Mutex::new(Vec::new()),
                reads: Mutex::new(Vec::new()),
                plays: Mutex::new(Vec::new()),
                labels: Mutex::new(Vec::new()),
                pairing: Mutex::new(None),
                privacy: Mutex::new(None),
            })
        }

        /// Answer the privacy read and write with this.
        fn with_privacy(&self, answer: joney_session::SessionPrivacy) {
            *self.privacy.lock().expect("privacy") = Some(answer);
        }
    }

    impl SessionHost for Scripted {
        fn name(&self) -> &'static str {
            self.name
        }
        fn pair_start(&self) -> SessionFuture<'_, Pairing> {
            Box::pin(async {
                match self.pairing.lock().expect("pairing").take() {
                    Some(answer) => Ok(answer),
                    None => Err(SessionError::unsupported("pairing", "the script says no")),
                }
            })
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
        fn forward_media(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
        ) -> SessionFuture<'_, SentText> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "forwarding a file",
                    "the scripted host sends nothing",
                ))
            })
        }

        fn forward_text(
            &self,
            _: &str,
            _: &str,
            _: &str,
        ) -> SessionFuture<'_, SentText> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "forwarding",
                    "the scripted host sends nothing",
                ))
            })
        }

        fn send_reply(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
            _: &str,
        ) -> SessionFuture<'_, SentText> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "replying",
                    "the scripted host sends nothing",
                ))
            })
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

        fn media_tile(
            &self,
            _path: &str,
            _cols: u16,
            _rows: u16,
        ) -> SessionFuture<'_, joney_session::SessionTile> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "tiles",
                    "the scripted host decodes nothing",
                ))
            })
        }

        fn status_privacy(&self) -> SessionFuture<'_, joney_session::SessionStatusAudience> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "status privacy",
                    "the scripted host has none",
                ))
            })
        }

        fn privacy_set(
            &self,
            _field: &str,
            _value: &str,
        ) -> SessionFuture<'_, joney_session::SessionPrivacy> {
            let answer = self.privacy.lock().expect("privacy").clone();
            Box::pin(async move {
                match answer {
                    Some(privacy) => Ok(privacy),
                    None => Err(joney_session::SessionError::unsupported(
                        "privacy",
                        "the scripted host writes nothing",
                    )),
                }
            })
        }

        fn privacy(&self) -> SessionFuture<'_, joney_session::SessionPrivacy> {
            let answer = self.privacy.lock().expect("privacy").clone();
            Box::pin(async move {
                match answer {
                    Some(privacy) => Ok(privacy),
                    None => Err(joney_session::SessionError::unsupported(
                        "privacy",
                        "the scripted host has none",
                    )),
                }
            })
        }

        fn channel_info(&self, _id: &str) -> SessionFuture<'_, joney_session::SessionChannel> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "channels",
                    "the scripted host has none",
                ))
            })
        }

        fn channels(&self) -> SessionFuture<'_, Vec<joney_session::SessionChannel>> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "channels",
                    "the scripted host follows none",
                ))
            })
        }

        fn blocklist(&self) -> SessionFuture<'_, Vec<String>> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "the blocklist",
                    "the scripted host has none",
                ))
            })
        }

        fn block(&self, _jid: &str, _on: bool) -> SessionFuture<'_, Vec<String>> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "blocking",
                    "the scripted host writes nothing",
                ))
            })
        }

        fn group_create(
            &self,
            _name: &str,
            _participants: &[String],
        ) -> SessionFuture<'_, joney_session::SessionGroup> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "groups",
                    "the scripted host writes nothing",
                ))
            })
        }

        fn group_members(
            &self,
            _jid: &str,
            _action: &str,
            _participants: &[String],
        ) -> SessionFuture<'_, Vec<joney_session::SessionParticipant>> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "group members",
                    "the scripted host writes nothing",
                ))
            })
        }

        fn group_leave(&self, _jid: &str) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "leaving",
                    "the scripted host writes nothing",
                ))
            })
        }

        fn group_invite(&self, _jid: &str, _reset: bool) -> SessionFuture<'_, String> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "invite links",
                    "the scripted host writes nothing",
                ))
            })
        }

        fn group_requests(
            &self,
            _jid: &str,
        ) -> SessionFuture<'_, Vec<joney_session::SessionParticipant>> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "join requests",
                    "the scripted host reads nothing",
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
                Err(joney_session::SessionError::unsupported(
                    "join requests",
                    "the scripted host writes nothing",
                ))
            })
        }

        fn revoke_message(&self, _jid: &str, _id: &str) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "taking a message back",
                    "the scripted host writes nothing",
                ))
            })
        }

        fn presence_subscribe(&self, jid: &str) -> SessionFuture<'_, ()> {
            let ask = (String::from("presence"), jid.to_string(), String::new());
            self.asks.lock().expect("asks").push(ask);
            Box::pin(async { Ok(()) })
        }

        fn mark_read(
            &self,
            jid: &str,
            ids: &[String],
            sender: &str,
            _ts: i64,
        ) -> SessionFuture<'_, ()> {
            let ask = (
                String::from("mark_read"),
                jid.to_string(),
                ids.join(","),
            );
            self.asks.lock().expect("asks").push(ask);
            self.reads
                .lock()
                .expect("reads")
                .push((jid.to_string(), sender.to_string(), ids.to_vec()));
            Box::pin(async { Ok(()) })
        }

        fn disappearing(&self, jid: &str, secs: i64) -> SessionFuture<'_, ()> {
            self.asks.lock().expect("asks").push((
                String::from("disappearing"),
                jid.to_string(),
                secs.to_string(),
            ));
            Box::pin(async { Ok(()) })
        }

        fn label_edit(&self, id: &str, name: &str, color: i32, deleted: bool) -> SessionFuture<'_, ()> {
            self.labels
                .lock()
                .expect("labels")
                .push((id.to_string(), name.to_string(), color, deleted));
            Box::pin(async { Ok(()) })
        }

        fn edit_message(&self, jid: &str, id: &str, text: &str) -> SessionFuture<'_, ()> {
            self.asks.lock().expect("asks").push((
                String::from("edit"),
                jid.to_string(),
                format!("{id}:{text}"),
            ));
            Box::pin(async { Ok(()) })
        }

        fn profile_set(&self, field: &str, value: &str) -> SessionFuture<'_, ()> {
            self.asks.lock().expect("asks").push((
                String::from("profile_set"),
                field.to_string(),
                value.to_string(),
            ));
            Box::pin(async { Ok(()) })
        }

        fn profile(&self) -> SessionFuture<'_, joney_session::SessionProfile> {
            Box::pin(async {
                Ok(joney_session::SessionProfile {
                    jid: String::from("919800000001@s.whatsapp.net"),
                    push_name: String::from("Aarav"),
                    about: String::from("on the terminal"),
                    devices: 2,
                })
            })
        }

        fn mark_played(
            &self,
            jid: &str,
            id: &str,
            sender: &str,
            _ts: i64,
        ) -> SessionFuture<'_, ()> {
            self.plays.lock().expect("plays").push((
                jid.to_string(),
                id.to_string(),
                sender.to_string(),
            ));
            Box::pin(async { Ok(()) })
        }

        fn typing(&self, jid: &str, state: &str) -> SessionFuture<'_, ()> {
            let ask = (String::from("typing"), jid.to_string(), state.to_string());
            self.asks.lock().expect("asks").push(ask);
            Box::pin(async { Ok(()) })
        }

        fn poll_vote(
            &self,
            jid: &str,
            id: &str,
            _sender: &str,
            _ts: i64,
            _from_me: bool,
            options: &[String],
        ) -> SessionFuture<'_, ()> {
            self.asks.lock().expect("asks").push((
                String::from("poll_vote"),
                jid.to_string(),
                format!("{id}:{}", options.join(",")),
            ));
            Box::pin(async { Ok(()) })
        }

        fn react_message(&self, _jid: &str, _id: &str, _emoji: &str) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "reacting to a message",
                    "the scripted host writes nothing",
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
                Err(joney_session::SessionError::unsupported(
                    "chat flags",
                    "the scripted host writes nothing",
                ))
            })
        }

        fn group_set(&self, jid: &str, field: &str, value: &str) -> SessionFuture<'_, ()> {
            self.asks.lock().expect("asks").push((
                jid.to_string(),
                field.to_string(),
                value.to_string(),
            ));
            Box::pin(async { Ok(()) })
        }

        fn channel_create(
            &self,
            _name: &str,
            _description: Option<&str>,
        ) -> SessionFuture<'_, joney_session::SessionChannel> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "creating",
                    "the scripted host writes nothing",
                ))
            })
        }

        fn channel_messages(
            &self,
            _id: &str,
            _before: Option<&str>,
            _count: u32,
        ) -> SessionFuture<'_, Vec<joney_session::SessionMessage>> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "channel posts",
                    "the scripted host has none",
                ))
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
                Err(joney_session::SessionError::unsupported(
                    "statuses",
                    "the scripted host posts nothing",
                ))
            })
        }

        fn channel_follow(&self, _id: &str, _on: bool) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "following",
                    "the scripted host writes nothing",
                ))
            })
        }

        fn channel_mute(&self, _id: &str, _on: bool) -> SessionFuture<'_, ()> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "muting",
                    "the scripted host writes nothing",
                ))
            })
        }

        fn group_info(&self, _jid: &str) -> SessionFuture<'_, joney_session::SessionGroup> {
            Box::pin(async {
                Err(joney_session::SessionError::unsupported(
                    "groups",
                    "the scripted host has none",
                ))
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

    /// Every channel command has to reach the host. An arm that sits behind a
    /// catch-all answers without ever asking, and the compiler's warning about it
    /// is easy to miss, so each one is driven here and has to come back with the
    /// host's own refusal rather than a sentence the daemon wrote itself.
    #[tokio::test]
    async fn every_channel_command_reaches_the_session_host() {
        let dir = scratch("channels");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let daemon =
            Daemon::with_session(config, Scripted::as_sidecar(Vec::new())).expect("daemon");

        let commands = vec![
            joney_protocol::Command::ChannelInfo {
                id: "1@newsletter".into(),
            },
            joney_protocol::Command::ChannelDirectory {
                view: Some("subscribed".into()),
                query: None,
                cursor: None,
            },
            joney_protocol::Command::ChannelMessages {
                id: "1@newsletter".into(),
                before: None,
                count: Some(5),
            },
            joney_protocol::Command::ChannelFollow {
                id: "1@newsletter".into(),
                on: true,
            },
            joney_protocol::Command::ChannelMute {
                id: "1@newsletter".into(),
                on: true,
            },
            // The four member changes, guarded the same way: each has a bridge
            // arm above it, so a wrong order would send a sidecar session to the
            // bridge client.
            joney_protocol::Command::GroupAdd {
                jid: "1@g.us".into(),
                participants: vec!["9199@s.whatsapp.net".into()],
                send_invite: false,
            },
            joney_protocol::Command::GroupRemove {
                jid: "1@g.us".into(),
                participants: vec!["9199@s.whatsapp.net".into()],
            },
            joney_protocol::Command::GroupPromote {
                jid: "1@g.us".into(),
                participants: vec!["9199@s.whatsapp.net".into()],
            },
            joney_protocol::Command::GroupDemote {
                jid: "1@g.us".into(),
                participants: vec!["9199@s.whatsapp.net".into()],
            },
            // Not a channel command, but guarded the same way, and it was the
            // same class of bug: a route nobody could reach.
            joney_protocol::Command::SendStatus {
                kind: joney_protocol::StatusKind::Text,
                text: Some("hello".into()),
                path: None,
                background: None,
                font: None,
                client_id: "c1".into(),
            },
        ];
        for command in commands {
            let name = command.name();
            let reply = crate::commands::handle(daemon.clone(), "r1".into(), command).await;
            let text = serde_json::to_string(&reply).expect("reply json");
            assert!(
                text.contains("scripted host"),
                "{name} never reached the host: {text}"
            );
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

    /// Reads that answer from a list instead of a phone.
    struct StubReads {
        chats: Vec<joney_protocol::Chat>,
        labels: Vec<joney_protocol::Label>,
        group: Option<crate::reads::GroupRead>,
    }

    impl crate::reads::Reads for StubReads {
        fn chat_page<'a>(
            &'a self,
            _page_size: u32,
            _offset: u32,
        ) -> crate::reads::ReadFuture<'a, crate::reads::ChatPage> {
            Box::pin(async move {
                Ok(crate::reads::ChatPage {
                    chats: self.chats.clone(),
                    total: self.chats.len() as i64,
                })
            })
        }

        fn label_list<'a>(&'a self) -> crate::reads::ReadFuture<'a, Vec<joney_protocol::Label>> {
            Box::pin(async move { Ok(self.labels.clone()) })
        }

        fn group_read<'a>(
            &'a self,
            _jid: &'a str,
        ) -> crate::reads::ReadFuture<'a, crate::reads::GroupRead> {
            Box::pin(async move {
                match &self.group {
                    Some(info) => Ok(crate::reads::GroupRead {
                        name: info.name.clone(),
                        is_ephemeral: info.is_ephemeral,
                        disappearing_timer: info.disappearing_timer,
                    }),
                    None => Err(anyhow::anyhow!("this stub has no group read")),
                }
            })
        }
    }

    fn one_label() -> Vec<joney_protocol::Label> {
        vec![joney_protocol::Label {
            id: String::from("L1"),
            name: String::from("Family"),
            color: None,
        }]
    }

    fn one_labelled_chat() -> Vec<joney_protocol::Chat> {
        vec![joney_protocol::Chat {
            jid: String::from("919812345678@s.whatsapp.net"),
            name: String::from("Ravi"),
            labels: vec![String::from("L1")],
            ..Default::default()
        }]
    }

    fn daemon_over(name: &str, reads: StubReads) -> std::sync::Arc<Daemon> {
        let dir = scratch(name);
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        Daemon::with_parts(config, Scripted::new(vec![]), std::sync::Arc::new(reads))
            .expect("daemon")
    }

    fn group_read(name: &str, is_ephemeral: bool, disappearing_timer: i64) -> crate::reads::GroupRead {
        crate::reads::GroupRead {
            name: String::from(name),
            is_ephemeral,
            disappearing_timer,
        }
    }

    fn a_group_row(name: &str, ephemeral_secs: i64) -> joney_protocol::Chat {
        joney_protocol::Chat {
            jid: String::from("120363000000000000@g.us"),
            kind: joney_protocol::ChatKind::Group,
            name: String::from(name),
            ephemeral_secs,
            ..Default::default()
        }
    }

    /// Apply one group-info change to a daemon whose store already holds the row,
    /// and answer every ChatUpsert it emitted for that group.
    async fn group_change(
        reads: StubReads,
        changes: &[&str],
        name: &str,
        existing_secs: i64,
    ) -> Vec<joney_protocol::Chat> {
        let daemon = daemon_over(name, reads);
        daemon
            .store
            .upsert_chat(&a_group_row("the row as it was", existing_secs))
            .expect("seed the row");
        let mut events = daemon.events.subscribe();
        crate::link::apply(
            &daemon,
            joney_bridge::BridgeEvent::GroupInfo(joney_bridge::models::GroupInfoPayload {
                group_id: String::from("120363000000000000@g.us"),
                changes: changes.iter().map(|c| String::from(*c)).collect(),
            }),
        )
        .await;
        let mut seen = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let Event::ChatUpsert { chat } = event {
                seen.push(chat);
            }
        }
        seen
    }

    #[tokio::test]
    async fn a_group_rename_is_read_back_onto_the_chat_row() {
        let seen = group_change(
            StubReads {
                chats: Vec::new(),
                labels: Vec::new(),
                group: Some(group_read("the new name", false, 0)),
            },
            &["subject"],
            "group-rename",
            0,
        )
        .await;
        let row = seen.first().expect("the row is shown again with its new name");
        assert_eq!(row.name, "the new name", "the name the account now carries");
        assert_eq!(
            row.ephemeral_secs, 0,
            "and a rename says nothing about how long messages last"
        );
    }

    #[tokio::test]
    async fn a_group_timer_change_is_read_back_and_leaves_the_name_alone() {
        let seen = group_change(
            StubReads {
                chats: Vec::new(),
                labels: Vec::new(),
                group: Some(group_read("the row as it was", true, 86_400)),
            },
            &["ephemeral"],
            "group-timer",
            0,
        )
        .await;
        let row = seen.first().expect("the row is shown again with its new timer");
        assert_eq!(row.ephemeral_secs, 86_400, "one day, as the account says");
        assert_eq!(row.name, "the row as it was", "and the name is untouched");
    }

    #[tokio::test]
    async fn a_group_timer_that_is_off_is_zero_even_when_the_number_is_not() {
        let seen = group_change(
            StubReads {
                chats: Vec::new(),
                labels: Vec::new(),
                group: Some(group_read("the row as it was", false, 86_400)),
            },
            &["disappearing_timer"],
            "group-timer-off",
            86_400,
        )
        .await;
        let row = seen.first().expect("the row is shown again");
        assert_eq!(
            row.ephemeral_secs, 0,
            "the flag decides: a timer that is off is zero seconds"
        );
    }

    fn a_chat(jid: &str, name: &str) -> joney_protocol::Chat {
        joney_protocol::Chat {
            jid: String::from(jid),
            name: String::from(name),
            ..Default::default()
        }
    }

    /// Reads that refuse, the way a bridge having a bad minute does.
    struct FailingReads;

    impl crate::reads::Reads for FailingReads {
        fn chat_page<'a>(
            &'a self,
            _page_size: u32,
            _offset: u32,
        ) -> crate::reads::ReadFuture<'a, crate::reads::ChatPage> {
            Box::pin(async { Err(anyhow::anyhow!("the bridge did not answer")) })
        }

        fn label_list<'a>(&'a self) -> crate::reads::ReadFuture<'a, Vec<joney_protocol::Label>> {
            Box::pin(async { Err(anyhow::anyhow!("the bridge did not answer")) })
        }

        fn group_read<'a>(
            &'a self,
            _jid: &'a str,
        ) -> crate::reads::ReadFuture<'a, crate::reads::GroupRead> {
            Box::pin(async { Err(anyhow::anyhow!("the bridge did not answer")) })
        }
    }

    /// Reads that answer the device list and nothing else.
    struct DeviceReads {
        devices: Vec<crate::reads::DeviceRead>,
        status: Option<crate::reads::DeviceStatusRead>,
    }

    impl crate::reads::Reads for DeviceReads {
        fn chat_page<'a>(
            &'a self,
            _page_size: u32,
            _offset: u32,
        ) -> crate::reads::ReadFuture<'a, crate::reads::ChatPage> {
            Box::pin(async { Err(anyhow::anyhow!("this stub has no chat list")) })
        }

        fn label_list<'a>(&'a self) -> crate::reads::ReadFuture<'a, Vec<joney_protocol::Label>> {
            Box::pin(async { Err(anyhow::anyhow!("this stub has no labels")) })
        }

        fn group_read<'a>(
            &'a self,
            _jid: &'a str,
        ) -> crate::reads::ReadFuture<'a, crate::reads::GroupRead> {
            Box::pin(async { Err(anyhow::anyhow!("this stub has no group read")) })
        }

        fn devices<'a>(&'a self) -> crate::reads::ReadFuture<'a, Vec<crate::reads::DeviceRead>> {
            Box::pin(async move {
                Ok(self
                    .devices
                    .iter()
                    .map(|d| crate::reads::DeviceRead {
                        id: d.id.clone(),
                        jid: d.jid.clone(),
                        phone: d.phone.clone(),
                        display_name: d.display_name.clone(),
                        state: d.state.clone(),
                    })
                    .collect())
            })
        }

        fn device_status<'a>(
            &'a self,
            _id: &'a str,
        ) -> crate::reads::ReadFuture<'a, Option<crate::reads::DeviceStatusRead>> {
            Box::pin(async move {
                Ok(self.status.as_ref().map(|s| crate::reads::DeviceStatusRead {
                    jid: s.jid.clone(),
                    is_business: s.is_business,
                }))
            })
        }
    }

    fn one_device(jid: &str) -> Vec<crate::reads::DeviceRead> {
        vec![crate::reads::DeviceRead {
            id: String::from("dev-1"),
            jid: String::from(jid),
            phone: String::from("919800000001"),
            display_name: String::from("Aarav's phone"),
            state: String::from("logged_in"),
        }]
    }

    fn daemon_over_reads(
        name: &str,
        reads: std::sync::Arc<dyn crate::reads::Reads>,
    ) -> std::sync::Arc<Daemon> {
        let dir = scratch(name);
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        Daemon::with_parts(config, Scripted::new(vec![]), reads).expect("daemon")
    }

    /// Reads that answer what the bridge is and what slots it has, and nothing
    /// else, so the connect path can be driven without a socket.
    struct ConnectReads {
        devices: Vec<crate::reads::DeviceRead>,
    }

    impl crate::reads::Reads for ConnectReads {
        fn chat_page<'a>(
            &'a self,
            _page_size: u32,
            _offset: u32,
        ) -> crate::reads::ReadFuture<'a, crate::reads::ChatPage> {
            Box::pin(async { Err(anyhow::anyhow!("this stub has no chat list")) })
        }

        fn label_list<'a>(&'a self) -> crate::reads::ReadFuture<'a, Vec<joney_protocol::Label>> {
            Box::pin(async { Err(anyhow::anyhow!("this stub has no labels")) })
        }

        fn group_read<'a>(
            &'a self,
            _jid: &'a str,
        ) -> crate::reads::ReadFuture<'a, crate::reads::GroupRead> {
            Box::pin(async { Err(anyhow::anyhow!("this stub has no group read")) })
        }

        fn app_info<'a>(&'a self) -> crate::reads::ReadFuture<'a, crate::reads::AppInfoRead> {
            Box::pin(async {
                Ok(crate::reads::AppInfoRead {
                    version: String::from("10.9.0"),
                })
            })
        }

        fn devices<'a>(&'a self) -> crate::reads::ReadFuture<'a, Vec<crate::reads::DeviceRead>> {
            Box::pin(async move {
                Ok(self
                    .devices
                    .iter()
                    .map(|d| crate::reads::DeviceRead {
                        id: d.id.clone(),
                        jid: d.jid.clone(),
                        phone: d.phone.clone(),
                        display_name: d.display_name.clone(),
                        state: d.state.clone(),
                    })
                    .collect())
            })
        }
    }

    fn a_slot(id: &str, state: joney_protocol::AccountState) -> joney_protocol::Account {
        joney_protocol::Account {
            device_id: String::from(id),
            jid: String::new(),
            phone: String::new(),
            display_name: String::new(),
            state,
            is_business: false,
        }
    }

    #[tokio::test]
    async fn the_slot_the_client_speaks_for_is_the_configured_one_then_a_linked_one_then_the_first() {
        use joney_protocol::AccountState;

        let daemon = daemon_over_reads(
            "active-device",
            std::sync::Arc::new(ConnectReads {
                devices: Vec::new(),
            }),
        );
        assert!(
            daemon.active_device().is_none(),
            "no slots and nothing configured is no slot at all, not a guess"
        );

        daemon.set_accounts(vec![
            a_slot("first", AccountState::Disconnected),
            a_slot("second", AccountState::LoggedIn),
        ]);
        assert_eq!(
            daemon.active_device().as_deref(),
            Some("second"),
            "a linked slot beats an earlier slot that is not linked"
        );

        daemon
            .config
            .write()
            .expect("config")
            .bridge
            .device_id = String::from("first");
        assert_eq!(
            daemon.active_device().as_deref(),
            Some("first"),
            "a slot the person chose is what the client speaks for, linked or not"
        );

        daemon
            .config
            .write()
            .expect("config")
            .bridge
            .device_id = String::new();
        daemon.set_accounts(vec![
            a_slot("first", AccountState::Disconnected),
            a_slot("second", AccountState::Disconnected),
        ]);
        assert_eq!(
            daemon.active_device().as_deref(),
            Some("first"),
            "with none linked the first slot is still a slot"
        );

        daemon.set_accounts(Vec::new());
        assert!(
            daemon.active_device().is_none(),
            "and with none at all there is nothing to speak for"
        );
    }

    /// A stream that answers from a list and then ends.
    struct ScriptedStream {
        events: std::collections::VecDeque<joney_bridge::BridgeEvent>,
    }

    impl crate::sockets::EventStream for ScriptedStream {
        fn next_event<'a>(
            &'a mut self,
        ) -> crate::sockets::StreamFuture<'a, Option<joney_bridge::BridgeEvent>> {
            Box::pin(async move { Ok(self.events.pop_front()) })
        }
    }

    /// An opener that hands out one scripted stream.
    struct ScriptedSocket {
        events: Vec<joney_bridge::BridgeEvent>,
    }

    impl crate::sockets::SocketOpener for ScriptedSocket {
        fn open<'a>(
            &'a self,
            _device: &'a str,
        ) -> crate::sockets::StreamFuture<'a, Box<dyn crate::sockets::EventStream>> {
            Box::pin(async move {
                let stream = ScriptedStream {
                    events: self.events.iter().cloned().collect(),
                };
                Ok(Box::new(stream) as Box<dyn crate::sockets::EventStream>)
            })
        }
    }

    /// An opener that never gets a stream, the way a bridge that is not running
    /// answers.
    struct AlwaysFails;

    impl crate::sockets::SocketOpener for AlwaysFails {
        fn open<'a>(
            &'a self,
            _device: &'a str,
        ) -> crate::sockets::StreamFuture<'a, Box<dyn crate::sockets::EventStream>> {
            Box::pin(async { Err(anyhow::anyhow!("the bridge is not listening")) })
        }
    }

    /// A daemon whose session host will answer a pairing request.
    fn pairing_daemon(name: &str, answer: Pairing) -> std::sync::Arc<Daemon> {
        let dir = scratch(name);
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(vec![]);
        host.with_pairing(answer);
        Daemon::with_session(config, host).expect("daemon")
    }

    fn pairing_reply(reply: &joney_protocol::Reply) -> joney_protocol::Pairing {
        assert!(reply.ok, "the pairing request was answered: {:?}", reply.error);
        serde_json::from_value(reply.result.clone().expect("a result"))
            .expect("a pairing in the result")
    }

    #[tokio::test]
    async fn a_session_that_hands_back_a_code_shows_it_as_a_code_to_scan() {
        let daemon = pairing_daemon(
            "pair-code",
            Pairing::Code {
                code: String::from("2@abc,def,ghi"),
                expires_in: 60,
            },
        );
        let reply = crate::commands::handle(
            daemon,
            String::from("1"),
            joney_protocol::Command::AccountLoginQr {
                device_id: String::new(),
            },
        )
        .await;
        match pairing_reply(&reply) {
            joney_protocol::Pairing::QrCode { code, expires_in } => {
                assert_eq!(code, "2@abc,def,ghi", "the code is passed through untouched");
                assert_eq!(expires_in, 60, "and so is how long it lasts");
            }
            other => panic!("a code is not a picture: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_session_that_hands_back_a_png_shows_the_picture_and_where_it_came_from() {
        let daemon = pairing_daemon(
            "pair-png",
            Pairing::Png {
                png: vec![0x89, b'P', b'N', b'G'],
                expires_in: 20,
                source: String::from("the bridge"),
            },
        );
        let reply = crate::commands::handle(
            daemon,
            String::from("1"),
            joney_protocol::Command::AccountLoginQr {
                device_id: String::new(),
            },
        )
        .await;
        match pairing_reply(&reply) {
            joney_protocol::Pairing::Qr {
                png,
                expires_in,
                source,
            } => {
                assert_eq!(png, vec![0x89, b'P', b'N', b'G'], "the bytes are not re-encoded");
                assert_eq!(expires_in, 20);
                assert_eq!(source, "the bridge", "and the screen can say where it came from");
            }
            other => panic!("a picture is not a code: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_session_that_is_already_paired_says_so_instead_of_drawing_a_code() {
        let daemon = pairing_daemon(
            "pair-done",
            Pairing::Paired {
                me: String::from("919800000001@s.whatsapp.net"),
            },
        );
        let reply = crate::commands::handle(
            daemon,
            String::from("1"),
            joney_protocol::Command::AccountLoginQr {
                device_id: String::new(),
            },
        )
        .await;
        match pairing_reply(&reply) {
            joney_protocol::Pairing::Paired { me } => {
                assert_eq!(me, "919800000001@s.whatsapp.net", "the account it paired as");
            }
            other => panic!("there is no code left to draw: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_sidecar_refuses_a_phone_code_and_says_why() {
        let dir = scratch("pair-phone-code");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::named("sidecar", vec![]);
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let reply = crate::commands::handle(
            daemon,
            String::from("1"),
            joney_protocol::Command::AccountLoginCode {
                device_id: String::new(),
                phone: String::from("919800000001"),
            },
        )
        .await;

        let error = reply.error.expect("a phone code is refused on this host");
        assert!(
            error.message.contains("pairs by QR only"),
            "the refusal says what to do instead, got: {}",
            error.message
        );
    }

    #[tokio::test]
    async fn a_bridge_that_will_not_listen_is_retried_with_a_growing_pause() {
        let dir = scratch("reconnect-backoff");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let daemon = Daemon::with_sockets(
            config,
            Scripted::new(vec![]),
            std::sync::Arc::new(ConnectReads {
                devices: one_device("dev-1"),
            }),
            std::sync::Arc::new(AlwaysFails),
        )
        .expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(crate::link::run(daemon.clone()));

        let mut waits: Vec<String> = Vec::new();
        while waits.len() < 3 {
            let event = tokio::time::timeout(Duration::from_secs(15), events.recv())
                .await
                .expect("the reconnect loop went quiet")
                .expect("an event");
            if let Event::BridgeState {
                state: joney_protocol::BridgeConnState::Reconnecting,
                detail: Some(text),
            } = event
            {
                waits.push(text);
            }
        }
        task.abort();

        assert_eq!(
            waits,
            vec![
                String::from("retrying in 1s"),
                String::from("retrying in 2s"),
                String::from("retrying in 4s"),
            ],
            "each failed attempt waits twice as long as the one before it"
        );
        assert!(
            !daemon.bridge_status().reachable,
            "and a bridge that will not listen is not marked reachable"
        );
    }

    #[tokio::test]
    async fn the_connect_path_applies_what_the_stream_sends_and_notices_when_it_ends() {
        use joney_bridge::models::MessagePayload;

        let dir = scratch("connect-pump");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let chat = "919812345678@s.whatsapp.net";
        let daemon = Daemon::with_sockets(
            config,
            Scripted::new(vec![]),
            std::sync::Arc::new(ConnectReads {
                devices: one_device("dev-1"),
            }),
            std::sync::Arc::new(ScriptedSocket {
                events: vec![joney_bridge::BridgeEvent::Message(MessagePayload {
                    id: String::from("m1"),
                    chat_id: String::from(chat),
                    from: String::from(chat),
                    timestamp: String::from("2026-12-27T10:00:00Z"),
                    body: String::from("hello"),
                    ..Default::default()
                })],
            }),
        )
        .expect("daemon");
        let mut events = daemon.events.subscribe();

        crate::link::connect_and_pump(daemon.clone())
            .await
            .expect("a connect that ran to the end of its stream");

        let (rows, _) = daemon
            .store
            .messages(chat, None, 10)
            .expect("read the chat back");
        assert_eq!(rows.len(), 1, "the event the stream sent is in the store");
        assert_eq!(rows[0].text.as_deref(), Some("hello"));

        let (mut told_message, mut told_ok) = (false, false);
        while let Ok(event) = events.try_recv() {
            match event {
                Event::MessageNew { .. } => told_message = true,
                Event::BridgeState {
                    state: joney_protocol::BridgeConnState::Ok,
                    ..
                } => told_ok = true,
                _ => {}
            }
        }
        assert!(told_message, "and the screen was told about it");
        assert!(
            told_ok,
            "the connection is announced as ready only after the refetch"
        );

        let status = daemon.bridge_status();
        assert!(
            !status.ws_connected,
            "a stream that ended is not a live connection"
        );
        assert_eq!(status.reconnects, 1, "and it counts as a reconnect");
    }

    #[tokio::test]
    async fn a_bridge_with_no_slot_says_to_pair_one_instead_of_going_quiet() {
        let daemon = daemon_over_reads(
            "connect-no-slot",
            std::sync::Arc::new(ConnectReads {
                devices: Vec::new(),
            }),
        );
        let mut events = daemon.events.subscribe();

        let refused = crate::link::connect_and_pump(daemon.clone()).await;

        let message = format!("{}", refused.expect_err("a bridge with no slot is not a connection"));
        assert!(
            message.contains("no device slot"),
            "the refusal names what is missing, got: {message}"
        );
        assert!(
            daemon.bridge_status().reachable,
            "the bridge answered, so it is reachable even though there is no slot"
        );

        let mut detail = None;
        while let Ok(event) = events.try_recv() {
            if let Event::BridgeState {
                state: joney_protocol::BridgeConnState::Offline,
                detail: Some(text),
            } = event
            {
                detail = Some(text);
            }
        }
        let text = detail.expect("the screen is told the connection is offline");
        assert!(
            text.contains("pair one to start"),
            "and told what to do about it, got: {text}"
        );
    }

    #[tokio::test]
    async fn a_slot_whose_status_answers_takes_its_own_jid_and_business_flag() {
        let daemon = daemon_over_reads(
            "accounts-status",
            std::sync::Arc::new(DeviceReads {
                devices: one_device(""),
                status: Some(crate::reads::DeviceStatusRead {
                    jid: String::from("919800000001@s.whatsapp.net"),
                    is_business: true,
                }),
            }),
        );

        let accounts = crate::link::refresh_accounts(&daemon)
            .await
            .expect("the device list answers");

        assert_eq!(accounts.len(), 1);
        assert_eq!(
            accounts[0].jid, "919800000001@s.whatsapp.net",
            "the status knows the account's own jid when the listing does not"
        );
        assert!(accounts[0].is_business, "and whether it is a business account");
        assert_eq!(
            accounts[0].state,
            joney_protocol::AccountState::LoggedIn,
            "logged_in is the bridge's word for a linked device"
        );
        assert_eq!(
            daemon.accounts.read().expect("accounts").len(),
            1,
            "and the daemon keeps the list the screen reads"
        );
    }

    #[tokio::test]
    async fn a_slot_whose_status_is_silent_falls_back_to_the_listing() {
        let daemon = daemon_over_reads(
            "accounts-silent",
            std::sync::Arc::new(DeviceReads {
                devices: one_device("919800000001@s.whatsapp.net"),
                status: None,
            }),
        );

        let accounts = crate::link::refresh_accounts(&daemon)
            .await
            .expect("the device list answers");

        assert_eq!(
            accounts[0].jid, "919800000001@s.whatsapp.net",
            "the listing's jid stands when the status says nothing"
        );
        assert!(
            !accounts[0].is_business,
            "and a silent status is not a claim that the account is a business one"
        );
    }

    #[tokio::test]
    async fn a_label_change_that_cannot_be_read_says_so_instead_of_going_quiet() {
        let dir = scratch("label-read-fails");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let daemon = Daemon::with_parts(
            config,
            Scripted::new(vec![]),
            std::sync::Arc::new(FailingReads),
        )
        .expect("daemon");
        daemon
            .store
            .upsert_chat(&a_chat("919800000001@s.whatsapp.net", "still here"))
            .expect("seed");
        let mut events = daemon.events.subscribe();

        crate::link::apply(
            &daemon,
            joney_bridge::BridgeEvent::LabelAssociation {
                chat_jid: String::from("919800000001@s.whatsapp.net"),
            },
        )
        .await;

        let mut told = false;
        let mut removed = false;
        while let Ok(event) = events.try_recv() {
            match event {
                Event::Notice { text, .. } => {
                    if text.contains("could not be refreshed") {
                        told = true;
                    }
                }
                Event::ChatRemoved { .. } => removed = true,
                _ => {}
            }
        }
        assert!(
            told,
            "a chat list that could not be read is said out loud, not swallowed"
        );
        assert!(
            !removed,
            "and a failed read is not taken as the account having no chats"
        );
        assert!(
            daemon
                .store
                .chat("919800000001@s.whatsapp.net")
                .expect("read")
                .is_some(),
            "the list keeps what it had while the read is failing"
        );
    }

    #[tokio::test]
    async fn a_chat_the_account_no_longer_lists_is_taken_off_the_list() {
        let daemon = daemon_over(
            "chat-removal",
            StubReads {
                chats: vec![a_chat("919800000001@s.whatsapp.net", "still here")],
                labels: Vec::new(),
                group: None,
            },
        );
        daemon
            .store
            .upsert_chat(&a_chat("919800000001@s.whatsapp.net", "still here"))
            .expect("seed");
        daemon
            .store
            .upsert_chat(&a_chat("919800000002@s.whatsapp.net", "gone on the phone"))
            .expect("seed");
        let mut events = daemon.events.subscribe();

        crate::link::refresh_chats(&daemon)
            .await
            .expect("a refresh the account answers");

        let mut removed = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let Event::ChatRemoved { jid } = event {
                removed.push(jid);
            }
        }
        assert_eq!(
            removed,
            vec![String::from("919800000002@s.whatsapp.net")],
            "only the chat the account stopped listing is taken off"
        );
        assert!(
            daemon
                .store
                .chat("919800000001@s.whatsapp.net")
                .expect("read")
                .is_some(),
            "the one it still lists stays"
        );
        assert!(
            daemon
                .store
                .chat("919800000002@s.whatsapp.net")
                .expect("read")
                .is_none(),
            "and the other is gone from the store, not just from the screen"
        );
    }

    #[tokio::test]
    async fn an_empty_page_from_the_account_removes_nothing() {
        let daemon = daemon_over(
            "chat-empty-page",
            StubReads {
                chats: Vec::new(),
                labels: Vec::new(),
                group: None,
            },
        );
        daemon
            .store
            .upsert_chat(&a_chat("919800000001@s.whatsapp.net", "still here"))
            .expect("seed");
        let mut events = daemon.events.subscribe();

        crate::link::refresh_chats(&daemon)
            .await
            .expect("a refresh the account answers with nothing");

        let mut removed = false;
        while let Ok(event) = events.try_recv() {
            if let Event::ChatRemoved { .. } = event {
                removed = true;
            }
        }
        assert!(
            !removed,
            "an empty page is not the account saying every chat is gone"
        );
        assert!(
            daemon
                .store
                .chat("919800000001@s.whatsapp.net")
                .expect("read")
                .is_some(),
            "so the list keeps what it had"
        );
    }

    #[tokio::test]
    async fn a_label_put_on_a_chat_refreshes_the_chat_rows_too() {
        let daemon = daemon_over(
            "label-association",
            StubReads {
                chats: one_labelled_chat(),
                labels: one_label(),
                group: None,
            },
        );
        let mut events = daemon.events.subscribe();

        crate::link::apply(
            &daemon,
            joney_bridge::BridgeEvent::LabelAssociation {
                chat_jid: String::from("919812345678@s.whatsapp.net"),
            },
        )
        .await;

        let (mut labels_seen, mut chat_seen) = (false, false);
        while let Ok(event) = events.try_recv() {
            match event {
                Event::LabelChanged { labels } => {
                    assert_eq!(labels.len(), 1, "the account's one label");
                    assert_eq!(labels[0].name, "Family");
                    labels_seen = true;
                }
                Event::ChatUpsert { chat } => {
                    assert_eq!(
                        chat.labels,
                        vec![String::from("L1")],
                        "the row now carries the label that was put on it"
                    );
                    chat_seen = true;
                }
                _ => {}
            }
        }
        assert!(labels_seen, "the label list is stored and shown");
        assert!(
            chat_seen,
            "and the chat rows are read again: a label that went on a chat changes that chat's row"
        );
    }

    #[tokio::test]
    async fn a_label_edit_alone_does_not_read_the_chat_list() {
        let daemon = daemon_over(
            "label-edit",
            StubReads {
                chats: one_labelled_chat(),
                labels: one_label(),
                group: None,
            },
        );
        let mut events = daemon.events.subscribe();

        crate::link::apply(&daemon, joney_bridge::BridgeEvent::LabelEdit).await;

        let (mut labels_seen, mut chat_seen) = (false, false);
        while let Ok(event) = events.try_recv() {
            match event {
                Event::LabelChanged { .. } => labels_seen = true,
                Event::ChatUpsert { .. } => chat_seen = true,
                _ => {}
            }
        }
        assert!(labels_seen, "a label edit still shows the new list");
        assert!(
            !chat_seen,
            "but it touched no chat, so the chat list is not read again"
        );
    }

    #[tokio::test]
    async fn a_group_photo_reaches_the_host_as_a_path() {
        let dir = scratch("group-photo");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let path = dir.join("photo.jpg").to_string_lossy().into_owned();
        let reply = crate::commands::handle(
            daemon,
            "1".to_string(),
            joney_protocol::Command::GroupSet {
                jid: "1@g.us".to_string(),
                field: joney_protocol::GroupField::Photo,
                value: path.clone(),
            },
        )
        .await;

        assert_eq!(
            *host.asks.lock().expect("asks"),
            vec![("1@g.us".to_string(), "photo".to_string(), path.clone())],
            "the host is asked for the photo, by the path that was picked"
        );
        // The scripted host has no group to answer with, so the read-back fails.
        // What matters is which sentence came back: that the change went through,
        // not the refusal that says this host cannot change a group's photo.
        let why = reply
            .error
            .map(|e| e.message)
            .unwrap_or_else(|| String::from("no error"));
        assert!(
            why.contains("could not be read back"),
            "the photo was refused before it was sent: {why}"
        );
    }

    #[tokio::test]
    async fn clearing_the_cache_removes_the_media_and_leaves_the_store() {
        let dir = scratch("cache-clear");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        // A chat and a message in the store, and two files downloaded beside it.
        let chat = joney_protocol::Chat {
            jid: "919800000001@s.whatsapp.net".into(),
            name: "Aarav".into(),
            ..Default::default()
        };
        daemon.store.upsert_chat(&chat).expect("chat");
        let message = joney_protocol::Message::new("m1", "919800000001@s.whatsapp.net", 10);
        daemon.store.upsert_message(&message).expect("message");

        let media = dir.join("media");
        std::fs::create_dir_all(media.join("avatars")).expect("media dir");
        std::fs::write(media.join("photo.jpg"), b"0123456789").expect("photo");
        std::fs::write(media.join("avatars").join("a.jpg"), b"abc").expect("avatar");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::ClearCache,
        )
        .await;
        assert!(reply.error.is_none(), "clearing the cache is not refused");
        let cleared: joney_protocol::CacheCleared =
            serde_json::from_value(reply.result.expect("an answer")).expect("what was cleared");
        assert_eq!(cleared.files, 2, "both files went, the avatar with the photo");
        assert_eq!(cleared.bytes, 13, "and their bytes are counted");
        assert!(
            std::fs::read_dir(&media).expect("media").next().is_none(),
            "nothing is left in the media folder"
        );

        // The store is untouched: its rows are still there and so is its file.
        assert_eq!(
            daemon.store.counts().expect("counts"),
            (1, 1),
            "the message store kept its message and its chat"
        );
        assert!(
            dir.join("joney.sqlite3").exists(),
            "and the store's own file is still on disk"
        );
    }

    #[tokio::test]
    async fn a_media_folder_that_is_the_working_directory_is_refused() {
        let dir = scratch("cache-clear-cwd");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        // The config lost its way and the cache is the directory the daemon was
        // started in. Emptying that would take the whole checkout with it.
        config.daemon.media_dir = String::from(".");
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::ClearCache,
        )
        .await;
        let why = reply.error.map(|e| e.message).unwrap_or_default();
        assert!(
            why.contains("nothing was deleted"),
            "the refusal says nothing was deleted: {why}"
        );
        assert!(
            std::path::Path::new("Cargo.toml").exists(),
            "and the working directory is still there"
        );
    }

    #[tokio::test]
    async fn a_media_folder_that_holds_the_store_is_refused() {
        let dir = scratch("cache-clear-guard");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        // The cache pointed at the folder the store lives in. Clearing it would
        // delete the store, so it is refused and nothing is deleted.
        config.daemon.media_dir = dir.to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let chat = joney_protocol::Chat {
            jid: "919800000001@s.whatsapp.net".into(),
            name: "Aarav".into(),
            ..Default::default()
        };
        daemon.store.upsert_chat(&chat).expect("chat");
        std::fs::write(dir.join("downloaded.jpg"), b"ten bytes!").expect("a file in the cache");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::ClearCache,
        )
        .await;
        let why = reply.error.map(|e| e.message).unwrap_or_default();
        assert!(
            why.contains("nothing was deleted"),
            "the refusal says nothing was deleted: {why}"
        );
        assert!(
            dir.join("joney.sqlite3").exists(),
            "the store is still on disk"
        );
        assert!(
            dir.join("downloaded.jpg").exists(),
            "and so is the file the cache was pointing at"
        );
        assert_eq!(
            daemon.store.counts().expect("counts").1,
            1,
            "and the store still has its chat"
        );
    }

    #[tokio::test]
    async fn a_read_receipt_and_a_typing_notice_reach_a_sidecar_host() {
        let dir = scratch("receipts");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let reply = crate::commands::handle(
            daemon.clone(),
            "1".to_string(),
            joney_protocol::Command::MarkRead {
                chat_jid: "9199@s.whatsapp.net".to_string(),
                up_to_message_id: Some("3EB1".to_string()),
            },
        )
        .await;
        assert!(reply.error.is_none(), "a read receipt is not refused");

        let reply = crate::commands::handle(
            daemon,
            "2".to_string(),
            joney_protocol::Command::Typing {
                chat_jid: "9199@s.whatsapp.net".to_string(),
                state: joney_protocol::TypingState::Start,
            },
        )
        .await;
        assert!(reply.error.is_none(), "a typing notice is not refused");

        assert_eq!(
            *host.asks.lock().expect("asks"),
            vec![
                (
                    String::from("mark_read"),
                    String::from("9199@s.whatsapp.net"),
                    String::from("3EB1"),
                ),
                (
                    String::from("typing"),
                    String::from("9199@s.whatsapp.net"),
                    String::from("start"),
                ),
            ],
            "both went to the host that holds the session, not to a bridge"
        );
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
        // A chat row is made first when the chat is new, so the message event is
        // what is waited for rather than the first event off the stream.
        let pushed = loop {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("no event was pushed")
                .expect("event");
            if let Event::MessageNew { .. } = &event {
                break event;
            }
        };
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
    async fn the_same_message_twice_is_one_message_and_one_unread() {
        let dir = scratch("twice");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919999999999@s.whatsapp.net";

        let host = Scripted::as_sidecar(vec![
            SessionEvent::Message(history_message(jid, "m1", "only once", 300)),
            SessionEvent::Message(history_message(jid, "m1", "only once", 300)),
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        // Two messages were fed; only one is announced.
        let mut announced = 0;
        loop {
            let event = tokio::time::timeout(Duration::from_millis(800), events.recv()).await;
            match event {
                Ok(Ok(Event::MessageNew { .. })) => {
                    announced += 1;
                    if announced == 1 {
                        continue;
                    }
                }
                Ok(Ok(_)) => continue,
                // Quiet for a moment: the second copy would have arrived by now,
                // so the count below is the answer.
                _ => break,
            }
        }
        assert_eq!(announced, 1, "the same id is announced once");

        let chat = daemon
            .store
            .chat(jid)
            .expect("store read")
            .expect("the chat was made");
        assert_eq!(
            chat.unread_count,
            Some(1),
            "one message, one unread, not two"
        );
        task.abort();
    }

    #[tokio::test]
    async fn the_first_message_from_someone_new_makes_the_chat() {
        let dir = scratch("newchat");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "918888888888@s.whatsapp.net";

        // No conversation event: the message is the first this client hears of
        // the person, which is how a new number starts.
        let host = Scripted::as_sidecar(vec![SessionEvent::Message(SessionMessage {
            chat: jid.into(),
            id: "m1".into(),
            from: jid.into(),
            from_me: false,
            text: "hello, is this the right number".into(),
            ts: 500,
            push_name: "Sana".into(),
        })]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut made = None;
        while made.is_none() {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::ChatUpsert { chat } = event
                && chat.jid == jid
            {
                made = Some(chat);
            }
        }
        let chat = made.expect("a chat");
        assert_eq!(chat.name, "Sana", "named after whoever wrote");
        assert_eq!(chat.last_message_at, 500);

        let stored = daemon
            .store
            .chat(jid)
            .expect("store read")
            .expect("the chat is in the store, so the message has somewhere to live");
        assert!(stored.unread, "and it is unread, because nobody has looked");
        task.abort();
    }

    /// A send the bridge confirms without naming a message did go out. The row
    /// stays and is shown as sent, because calling it a failure would invite a
    /// second try at a message that already landed; the daemon says why the row
    /// cannot be edited or taken back.
    #[tokio::test]
    async fn a_send_confirmed_with_no_id_is_kept_and_warned_about() {
        let dir = scratch("noid");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "915555555555@s.whatsapp.net";
        let host = Scripted::as_sidecar(vec![]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();

        crate::commands::finish_send(
            &daemon,
            "client-1",
            jid,
            Ok(crate::commands::SentId { id: String::new() }),
            |sent, ts| {
                let mut m = Message::new(sent.id.clone(), jid.to_string(), ts);
                m.from_me = true;
                m.text = Some("hello".into());
                m.ack = joney_protocol::Ack::Sent;
                m
            },
        );

        let mut warned = false;
        while !warned {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::Notice { text, .. } = event
                && text.contains("no message id")
            {
                warned = true;
            }
        }
        assert!(
            daemon.store.message("local:client-1").ok().flatten().is_some(),
            "the message went out, so its row stays, under a local id that names nothing on the wire"
        );
        assert!(
            daemon.store.message("").ok().flatten().is_none(),
            "and nothing is filed under an empty id, where a second send would merge into it"
        );
    }

    /// A frame that names no chat has nowhere to go, so it is dropped with a
    /// warning instead of inventing a conversation under an empty address. The
    /// good message behind it still lands, which is what says the stream kept
    /// reading rather than stalling on the bad one.
    #[tokio::test]
    async fn a_message_naming_no_chat_is_dropped_and_said_out_loud() {
        let dir = scratch("nochat");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "917777777777@s.whatsapp.net";

        let host = Scripted::as_sidecar(vec![
            SessionEvent::Message(SessionMessage {
                chat: String::new(),
                id: "m0".into(),
                from: "916666666666@s.whatsapp.net".into(),
                from_me: false,
                text: "where does this go".into(),
                ts: 100,
                push_name: String::new(),
            }),
            SessionEvent::Message(SessionMessage {
                chat: jid.into(),
                id: "m1".into(),
                from: jid.into(),
                from_me: false,
                text: "this one has a home".into(),
                ts: 200,
                push_name: "Sana".into(),
            }),
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut warned = false;
        let mut landed = false;
        while !(warned && landed) {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            match event {
                Event::Notice { text, .. } if text.contains("no chat") => warned = true,
                Event::ChatUpsert { chat } if chat.jid == jid => landed = true,
                _ => {}
            }
        }
        match daemon.store.chat("") {
            Ok(None) => {}
            Ok(Some(_)) => panic!("a message was filed under an empty address"),
            // The store refusing an empty address outright is just as good.
            Err(_) => {}
        }
        task.abort();
    }

    #[tokio::test]
    async fn a_message_in_another_chat_updates_its_preview_and_badge() {
        let dir = scratch("preview");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919999999999@s.whatsapp.net";

        let host = Scripted::as_sidecar(vec![
            SessionEvent::Conversation(SessionChat {
                jid: jid.into(),
                name: "Meera".into(),
                unread: Some(0),
                last_ts: Some(100),
            }),
            SessionEvent::Message(history_message(jid, "m1", "are you coming", 200)),
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut stored = false;
        while !stored {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::MessageNew { .. } = event {
                stored = true;
            }
        }

        let chat = daemon
            .store
            .chat(jid)
            .expect("store read")
            .expect("the chat was stored");
        assert_eq!(
            chat.preview.as_deref(),
            Some("are you coming"),
            "the list shows what arrived"
        );
        assert_eq!(chat.last_message_at, 200, "and when");
        assert!(chat.unread, "and that it is unread");
        task.abort();
    }

    #[tokio::test]
    async fn an_edit_and_a_revoke_from_the_phone_land_in_the_store() {
        let dir = scratch("edits");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919999999999@s.whatsapp.net";

        let host = Scripted::as_sidecar(vec![
            SessionEvent::Message(history_message(jid, "m1", "the first go", 100)),
            SessionEvent::Edited(joney_session::SessionEdited {
                chat: jid.into(),
                id: "m1".into(),
                text: "the second go".into(),
                ts: 200,
            }),
            SessionEvent::Revoked(joney_session::SessionRevoked {
                chat: jid.into(),
                id: "m1".into(),
            }),
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut edited = false;
        let mut revoked = false;
        while !(edited && revoked) {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            match event {
                Event::MessageEdit { text, .. } => {
                    assert_eq!(text, "the second go");
                    edited = true;
                }
                Event::MessageRevoked { .. } => revoked = true,
                _ => {}
            }
        }
        let stored = daemon
            .store
            .message("m1")
            .expect("store read")
            .expect("the message was stored");
        assert_eq!(
            stored.kind,
            joney_protocol::MessageKind::Revoked,
            "the row is a tombstone, the way WhatsApp shows it"
        );
        task.abort();
    }

    #[tokio::test]
    async fn reading_a_chat_receipts_every_unread_message_one_per_sender() {
        // A name of its own: two tests sharing a scratch directory wipe each
        // other's store and the second one opens a locked database.
        let dir = scratch("receipts-per-sender");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let group = "120363000000000000@g.us";
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        // Three unread messages from two people, in a group.
        let mut chat = joney_protocol::Chat {
            jid: group.into(),
            kind: joney_protocol::ChatKind::Group,
            name: "The group".into(),
            ..Default::default()
        };
        chat.unread = true;
        chat.unread_count = Some(3);
        daemon.store.upsert_chat(&chat).expect("chat");
        for (id, sender, ts) in [
            ("m1", "919800000001@s.whatsapp.net", 10),
            ("m2", "919800000001@s.whatsapp.net", 20),
            ("m3", "919800000002@s.whatsapp.net", 30),
        ] {
            let mut message = joney_protocol::Message::new(id, group, ts);
            message.sender_jid = sender.into();
            message.text = Some(String::from("hello"));
            daemon.store.upsert_message(&message).expect("message");
        }

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::MarkRead {
                chat_jid: group.into(),
                up_to_message_id: Some("m3".into()),
            },
        )
        .await;
        assert!(reply.error.is_none(), "marking read is not refused");

        let reads = host.reads.lock().expect("reads").clone();
        assert_eq!(
            reads,
            vec![
                (
                    String::from(group),
                    String::from("919800000001@s.whatsapp.net"),
                    vec![String::from("m1"), String::from("m2")],
                ),
                (
                    String::from(group),
                    String::from("919800000002@s.whatsapp.net"),
                    vec![String::from("m3")],
                ),
            ],
            "every unread message is named, and one receipt per sender"
        );
    }

    #[tokio::test]
    async fn a_disappearing_timer_reaches_the_session() {
        let dir = scratch("disappearing");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");
        let chat = "919800000001@s.whatsapp.net";

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::Disappearing {
                chat_jid: String::from(chat),
                secs: 86_400,
            },
        )
        .await;
        assert!(reply.error.is_none(), "the sidecar took the timer");

        let asks = host.asks.lock().expect("asks").clone();
        assert!(
            asks.contains(&(
                String::from("disappearing"),
                String::from(chat),
                String::from("86400"),
            )),
            "the timer went to the session, not to a bridge that is not there: {asks:?}"
        );
    }

    #[tokio::test]
    async fn a_vote_is_kept_as_this_account_s_own_answer() {
        let dir = scratch("poll-vote");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");
        let chat = "919800000001@s.whatsapp.net";

        let mut message = joney_protocol::Message::new("m1", chat, 10);
        message.poll = Some(joney_protocol::Poll {
            question: String::from("where do we eat"),
            options: vec![joney_protocol::PollOption {
                name: String::from("thai"),
                votes: 0,
                voters: None,
            }],
            max_answers: 1,
            my_votes: Vec::new(),
        });
        daemon.store.upsert_message(&message).expect("stored");

        let mut events = daemon.events.subscribe();
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::PollVote {
                chat_jid: String::from(chat),
                message_id: String::from("m1"),
                options: vec![String::from("thai")],
            },
        )
        .await;
        assert!(reply.error.is_none(), "the sidecar took the vote");

        let kept = daemon
            .store
            .message("m1")
            .expect("read")
            .expect("the poll is still stored");
        assert_eq!(
            kept.poll.expect("a poll").my_votes,
            vec![String::from("thai")],
            "the row knows this account's own answer"
        );

        let event = tokio::time::timeout(Duration::from_secs(2), events.recv())
            .await
            .expect("an event")
            .expect("event");
        match event {
            Event::PollVotesChanged {
                message_id,
                my_votes,
                ..
            } => {
                assert_eq!(message_id, "m1");
                assert_eq!(my_votes, vec![String::from("thai")]);
            }
            other => panic!("a poll event, not {other:?}"),
        }
    }

    /// A store-backed daemon for the bridge events: a database in a scratch
    /// directory, and a scripted host with nothing to say.
    fn bridge_daemon(name: &str) -> Arc<Daemon> {
        let dir = scratch(name);
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        Daemon::with_session(config, host).expect("daemon")
    }

    /// Two messages in one chat, the newer one last, with the row saying what the
    /// newer one said.
    fn two_messages(daemon: &Arc<Daemon>, jid: &str) {
        let mut chat = joney_protocol::Chat {
            jid: jid.into(),
            kind: joney_protocol::ChatKind::of_jid(jid),
            name: String::from("Meera"),
            last_message_at: 20,
            ..Default::default()
        };
        chat.preview = Some(String::from("the last thing"));
        daemon.store.upsert_chat(&chat).expect("the chat");
        let mut older = joney_protocol::Message::new("M1", jid, 10);
        older.text = Some(String::from("the first thing"));
        let mut newest = joney_protocol::Message::new("M2", jid, 20);
        newest.text = Some(String::from("the last thing"));
        daemon.store.upsert_message(&older).expect("the first");
        daemon.store.upsert_message(&newest).expect("the last");
    }

    /// A message somebody else deleted for everybody is a tombstone where it
    /// stood, and the row in the list has to say that rather than keep repeating
    /// the words that were taken back. The other four paths that take a message
    /// away refresh the row; the bridge path did not.
    #[tokio::test]
    async fn a_bridge_revoke_leaves_the_row_saying_the_message_was_deleted() {
        let jid = "9198@s.whatsapp.net";
        let daemon = bridge_daemon("bridge-revoke-row");
        two_messages(&daemon, jid);

        crate::link::apply(
            &daemon,
            joney_bridge::events::BridgeEvent::Revoked {
                chat_jid: String::from(jid),
                message_id: String::from("M2"),
                from: String::from(jid),
                from_me: false,
                ts: String::from("2026-12-24T06:30:00Z"),
            },
        )
        .await;

        let row = daemon.store.chat(jid).ok().flatten().expect("the chat");
        assert_eq!(
            row.preview.as_deref(),
            Some("this message was deleted"),
            "the row stops repeating words that were taken back"
        );
    }

    /// An edit from another device, through the bridge, is a new row: the row
    /// shows the last thing said, and what it says has changed.
    #[tokio::test]
    async fn a_bridge_edit_rewrites_the_row() {
        let jid = "9198@s.whatsapp.net";
        let daemon = bridge_daemon("bridge-edit-row");
        two_messages(&daemon, jid);

        crate::link::apply(
            &daemon,
            joney_bridge::events::BridgeEvent::Edited {
                chat_jid: String::from(jid),
                message_id: String::from("M2"),
                body: String::from("the last thing, reworded"),
                from: String::from(jid),
                from_me: false,
                ts: String::from("2026-12-24T06:31:00Z"),
            },
        )
        .await;

        let row = daemon.store.chat(jid).ok().flatten().expect("the chat");
        assert_eq!(
            row.preview.as_deref(),
            Some("the last thing, reworded"),
            "the row shows what the message now says"
        );
    }

    /// A message deleted here through the bridge leaves the row with the message
    /// before it, rather than with words that are gone.
    #[tokio::test]
    async fn a_bridge_delete_leaves_the_row_on_the_message_before_it() {
        let jid = "9198@s.whatsapp.net";
        let daemon = bridge_daemon("bridge-delete-row");
        two_messages(&daemon, jid);

        crate::link::apply(
            &daemon,
            joney_bridge::events::BridgeEvent::Deleted {
                chat_jid: String::from(jid),
                message_id: String::from("M2"),
                ts: String::from("2026-12-24T06:30:00Z"),
            },
        )
        .await;

        let left = daemon
            .store
            .messages(jid, None, 5)
            .expect("the messages")
            .0;
        assert_eq!(
            left.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["M1"],
            "the deleted message is gone from the store"
        );
        let row = daemon.store.chat(jid).ok().flatten().expect("the chat");
        assert_eq!(
            row.preview.as_deref(),
            Some("the first thing"),
            "the row shows the message that is still there"
        );
        assert_eq!(row.last_message_at, 10, "and its time goes back with it");
    }

    #[tokio::test]
    async fn label_edits_reach_the_session_with_the_id_and_colour_they_carry() {
        let dir = scratch("labels");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        // Creating one sends an empty id: WhatsApp is what assigns it.
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::LabelCreate {
                name: String::from("Clients"),
                color: Some(String::from("4")),
            },
        )
        .await;
        assert!(reply.error.is_none(), "the sidecar took the new label");

        // Renaming one names the label it is, and takes a colour with it.
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("2"),
            joney_protocol::Command::LabelRename {
                id: String::from("7"),
                name: String::from("Customers"),
                color: Some(String::from("12")),
            },
        )
        .await;
        assert!(reply.error.is_none(), "the sidecar took the rename");

        // Deleting takes the id alone, and the name goes as nothing.
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("3"),
            joney_protocol::Command::LabelDelete {
                id: String::from("7"),
            },
        )
        .await;
        assert!(reply.error.is_none(), "the sidecar took the delete");

        let labels = host.labels.lock().expect("labels").clone();
        assert_eq!(
            labels,
            vec![
                (String::new(), String::from("Clients"), 4, false),
                (String::from("7"), String::from("Customers"), 12, false),
                (String::from("7"), String::new(), 0, true),
            ],
            "each edit went to the session as the edit it is"
        );

        // A colour that is not one WhatsApp takes is refused rather than
        // guessed at, and nothing goes out.
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("4"),
            joney_protocol::Command::LabelCreate {
                name: String::from("Odd"),
                color: Some(String::from("teal")),
            },
        )
        .await;
        assert!(reply.error.is_some(), "a colour that is not a number is refused");
        assert_eq!(
            host.labels.lock().expect("labels").len(),
            3,
            "and no edit went out for it"
        );
    }

    #[tokio::test]
    async fn a_label_from_the_account_is_what_the_list_answers() {
        let dir = scratch("labels-event");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        // WhatsApp sends the whole label with the edit, and that is the only
        // account of the labels an account has: there is no call that lists them.
        apply_label(
            &daemon,
            &joney_session::SessionLabel {
                id: String::from("7"),
                name: String::from("Clients"),
                color: Some(String::from("4")),
                deleted: false,
            },
        );
        let labels = daemon.store.labels().expect("labels");
        assert_eq!(labels.len(), 1, "the label is in the list: {labels:?}");
        assert_eq!(labels[0].name, "Clients", "with the name it came with");

        // A rename writes the row again rather than making a second one.
        apply_label(
            &daemon,
            &joney_session::SessionLabel {
                id: String::from("7"),
                name: String::from("Customers"),
                color: Some(String::from("4")),
                deleted: false,
            },
        );
        let labels = daemon.store.labels().expect("labels");
        assert_eq!(labels.len(), 1, "still one label: {labels:?}");
        assert_eq!(labels[0].name, "Customers", "under its new name");

        // And an edit that deletes takes the row out.
        apply_label(
            &daemon,
            &joney_session::SessionLabel {
                id: String::from("7"),
                name: String::new(),
                color: None,
                deleted: true,
            },
        );
        assert!(
            daemon.store.labels().expect("labels").is_empty(),
            "a deleted label is gone from the list"
        );
    }


    #[tokio::test]
    async fn a_label_edit_on_a_bridge_session_says_the_bridge_cannot() {
        let dir = scratch("labels-bridge");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::LabelCreate {
                name: String::from("Clients"),
                color: None,
            },
        )
        .await;
        let error = reply.error.expect("a bridge session cannot make a label");
        assert!(
            error.message.contains("bridge"),
            "the refusal names what can be done instead: {error:?}"
        );
        assert!(
            host.labels.lock().expect("labels").is_empty(),
            "and nothing was sent"
        );
    }

    #[tokio::test]
    async fn an_edit_on_a_sidecar_session_reaches_the_session() {
        let dir = scratch("edit-sidecar");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");
        let chat = "919800000001@s.whatsapp.net";

        let mut message = joney_protocol::Message::new("m1", chat, 10);
        message.from_me = true;
        message.text = Some(String::from("teh words"));
        daemon.store.upsert_message(&message).expect("message");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::Edit {
                chat_jid: String::from(chat),
                message_id: String::from("m1"),
                text: String::from("the words"),
            },
        )
        .await;
        assert!(reply.error.is_none(), "the sidecar took the edit");

        let asks = host.asks.lock().expect("asks").clone();
        assert!(
            asks.contains(&(
                String::from("edit"),
                String::from(chat),
                String::from("m1:the words"),
            )),
            "the edit went to the session, not to a bridge that is not there: {asks:?}"
        );
        let row = daemon
            .store
            .message("m1")
            .expect("store")
            .expect("the message");
        assert_eq!(row.text.as_deref(), Some("the words"));
    }

    #[tokio::test]
    async fn the_about_text_is_set_through_the_session_and_nothing_else_is() {
        let dir = scratch("about-set");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::ProfileSet {
                field: joney_protocol::ProfileField::About,
                value: String::from("on the terminal"),
            },
        )
        .await;
        assert!(reply.error.is_none(), "the sidecar took the about text");
        let asks = host.asks.lock().expect("asks").clone();
        assert!(
            asks.contains(&(
                String::from("profile_set"),
                String::from("about"),
                String::from("on the terminal"),
            )),
            "the about text went to the session: {asks:?}"
        );

        // A linked device cannot change the push name, and says so rather than
        // sending it to a bridge that is not there.
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("2"),
            joney_protocol::Command::ProfileSet {
                field: joney_protocol::ProfileField::Pushname,
                value: String::from("Aarav"),
            },
        )
        .await;
        let why = reply
            .error
            .as_ref()
            .map(|e| e.message.clone())
            .unwrap_or_default();
        assert!(
            why.contains("cannot change the push name"),
            "the refusal says which part a linked device cannot change: {why}"
        );
    }

    #[tokio::test]
    async fn the_account_profile_is_read_from_the_session() {
        let dir = scratch("account-profile");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::ProfileGet,
        )
        .await;
        assert!(reply.error.is_none(), "the sidecar answers it");
        let profile: joney_protocol::AccountProfile =
            serde_json::from_value(reply.result.expect("a result")).expect("an account profile");
        assert_eq!(profile.jid, "919800000001@s.whatsapp.net");
        assert_eq!(profile.push_name, "Aarav");
        assert_eq!(profile.about, "on the terminal");
        assert_eq!(profile.devices, 2, "and the device count is the server's");

        // A bridge session has no route for it, and says so rather than
        // answering with an empty profile.
        let dir = scratch("account-profile-bridge");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let daemon = Daemon::with_session(config, Scripted::new(Vec::new())).expect("daemon");
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("2"),
            joney_protocol::Command::ProfileGet,
        )
        .await;
        assert!(reply.error.is_some(), "a bridge session says it cannot");
    }

    #[tokio::test]
    async fn a_send_that_failed_leaves_its_row_saying_so() {
        let dir = scratch("failed-send");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let chat = "919800000001@s.whatsapp.net";

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::SendText {
                chat_jid: String::from(chat),
                text: String::from("hello"),
                reply_to: None,
                mentions: Vec::new(),
                client_id: String::from("local-1"),
            },
        )
        .await;
        assert!(
            reply.error.is_none(),
            "the command is accepted; it is the send that fails"
        );

        let rows = daemon
            .store
            .messages(chat, None, 10)
            .map(|(messages, _)| messages)
            .unwrap_or_default();
        assert_eq!(rows.len(), 1, "the row is still in the thread");
        assert_eq!(rows[0].id, "local-1");
        assert_eq!(
            rows[0].ack,
            joney_protocol::Ack::Failed,
            "and it says it never went out"
        );
        assert_eq!(rows[0].text.as_deref(), Some("hello"));
    }

    /// A mention is the one part of a send the sidecar cannot carry, so a
    /// message with one has to go to the bridge instead. This daemon has no
    /// bridge, so the difference shows up as the row not claiming it went out:
    /// if the mention were dropped, the sidecar would have taken the send and
    /// the row would say it was sent.
    #[tokio::test]
    async fn a_message_with_a_mention_goes_to_the_bridge_not_the_sidecar() {
        let dir = scratch("mention-route");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let chat = "919800000001@s.whatsapp.net";

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::SendText {
                chat_jid: String::from(chat),
                text: String::from("riyah, can you look"),
                reply_to: None,
                mentions: vec![String::from("919800000009@s.whatsapp.net")],
                client_id: String::from("local-1"),
            },
        )
        .await;
        assert!(
            reply.error.is_none(),
            "the command is accepted; it is the send that has nowhere to go"
        );

        let rows = daemon
            .store
            .messages(chat, None, 10)
            .map(|(messages, _)| messages)
            .unwrap_or_default();
        assert_eq!(rows.len(), 1, "the row is in the thread either way");
        assert_ne!(
            rows[0].ack,
            joney_protocol::Ack::Sent,
            "a mention cannot go through the sidecar, and there is no bridge here to carry it"
        );
    }

    /// The directory answers the followed list and nothing else: searching
    /// across all channels needs a cursor whatsmeow does not expose. Any other
    /// view is refused, and the sentence it is refused with is the answer the
    /// docs point at, which is why it is pinned here.
    #[tokio::test]
    async fn a_channel_directory_asking_for_any_view_but_the_followed_one_is_refused() {
        let dir = scratch("channel-view");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::ChannelDirectory {
                view: Some(String::from("trending")),
                query: Some(String::from("football")),
                cursor: None,
            },
        )
        .await;
        let error = reply.error.expect("a view nobody can answer is refused");
        assert_eq!(error.code, joney_protocol::ErrorCode::Unsupported);
        assert!(
            error.message.contains("directory cursor"),
            "the refusal names what is missing rather than saying 'not built yet': {}",
            error.message
        );
    }

    #[tokio::test]
    async fn a_poll_on_a_session_that_cannot_make_one_says_so() {
        let dir = scratch("poll-no-route");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let chat = "919800000001@s.whatsapp.net";
        let mut rx = daemon.events.subscribe();

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::SendPoll {
                chat_jid: String::from(chat),
                question: String::from("where do we eat"),
                options: vec![String::from("thai"), String::from("noodles")],
                max_answers: 1,
                client_id: String::from("local-poll"),
            },
        )
        .await;
        assert!(
            reply.error.is_none(),
            "the command is accepted; it is the poll that cannot be made"
        );

        let rows = daemon
            .store
            .messages(chat, None, 10)
            .map(|(messages, _)| messages)
            .unwrap_or_default();
        assert_eq!(rows.len(), 1, "the question is still in the thread");
        assert_eq!(
            rows[0].ack,
            joney_protocol::Ack::Failed,
            "and it says it never went out"
        );

        let mut said = None;
        while let Ok(event) = rx.try_recv() {
            if let joney_protocol::Event::SendResult {
                ok: false, error, ..
            } = event
            {
                said = error;
            }
        }
        let said = said.expect("the send result carries the reason");
        assert!(
            said.contains("no way to create a poll"),
            "the reason is the missing route, not the network: {said}"
        );
    }

    #[tokio::test]
    async fn a_reply_cannot_quote_a_message_from_another_chat() {
        let dir = scratch("reply-other-chat");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let mut quoted = joney_protocol::Message::new("m1", "919800000001@s.whatsapp.net", 10);
        quoted.sender_jid = "919800000001@s.whatsapp.net".into();
        quoted.text = Some(String::from("are we still on for eight"));
        daemon.store.upsert_message(&quoted).expect("message");

        // A reply in another chat naming that message is refused, and it leaves
        // no half-sent row behind.
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::SendText {
                chat_jid: String::from("919800000002@s.whatsapp.net"),
                text: String::from("yes"),
                reply_to: Some(String::from("m1")),
                mentions: Vec::new(),
                client_id: String::from("local-1"),
            },
        )
        .await;
        let why = reply
            .error
            .as_ref()
            .map(|e| e.message.clone())
            .unwrap_or_default();
        assert!(
            why.contains("not in that chat"),
            "the quote is refused: {why}"
        );
        let left = daemon
            .store
            .messages("919800000002@s.whatsapp.net", None, 10)
            .map(|(messages, _)| messages)
            .unwrap_or_default();
        assert!(left.is_empty(), "and nothing was stored as if it had been sent");

        // In its own chat the reply goes on to the session, which is where this
        // scripted host refuses it: the point is that the guard let it through.
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("2"),
            joney_protocol::Command::SendText {
                chat_jid: String::from("919800000001@s.whatsapp.net"),
                text: String::from("yes"),
                reply_to: Some(String::from("m1")),
                mentions: Vec::new(),
                client_id: String::from("local-2"),
            },
        )
        .await;
        let why = reply
            .error
            .as_ref()
            .map(|e| e.message.clone())
            .unwrap_or_default();
        assert!(
            !why.contains("not in that chat"),
            "its own chat is not refused for the quote: {why}"
        );
    }

    #[tokio::test]
    async fn message_info_is_about_the_message_in_the_chat_that_was_asked_about() {
        let dir = scratch("info-other-chat");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let mut message = joney_protocol::Message::new("m1", "919800000001@s.whatsapp.net", 10);
        message.sender_jid = "919800000001@s.whatsapp.net".into();
        message.text = Some(String::from("the words"));
        daemon.store.upsert_message(&message).expect("message");

        // Asking about it in its own chat answers with it.
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::MessageInfo {
                chat_jid: String::from("919800000001@s.whatsapp.net"),
                message_id: String::from("m1"),
            },
        )
        .await;
        assert!(reply.error.is_none(), "its own chat gets an answer");
        let info: joney_protocol::MessageInfo =
            serde_json::from_value(reply.result.expect("a result")).expect("message info");
        assert_eq!(info.message.id, "m1");

        // Asking about it from another chat is refused instead of answered with
        // a message that conversation does not hold.
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("2"),
            joney_protocol::Command::MessageInfo {
                chat_jid: String::from("919800000002@s.whatsapp.net"),
                message_id: String::from("m1"),
            },
        )
        .await;
        assert!(
            reply.error.is_some(),
            "a message from another chat is not this chat's message"
        );
    }

    /// A star change answers with the message it changed and where the star
    /// ended up. The list that asked holds its row until this lands, and it can
    /// only do that if the answer says which row it is about.
    /// A timer change answers with the chat it was made in and the seconds it
    /// was given, so the screen can wait for the account before it says the
    /// timer is set.
    #[tokio::test]
    async fn a_timer_answer_names_the_chat_it_was_set_in() {
        let dir = scratch("timer-answer");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let reply = crate::commands::handle(
            daemon,
            String::from("1"),
            joney_protocol::Command::Disappearing {
                chat_jid: String::from("919800000001@s.whatsapp.net"),
                secs: 86_400,
            },
        )
        .await;
        assert!(reply.error.is_none(), "the timer was set: {:?}", reply.error);
        let answer = reply.result.expect("an answer");
        assert_eq!(answer["chat_jid"], "919800000001@s.whatsapp.net");
        assert_eq!(answer["secs"], 86_400);
        assert!(
            host.asks
                .lock()
                .expect("asks")
                .iter()
                .any(|(what, _, secs)| what == "disappearing" && secs == "86400"),
            "and the host was asked for that timer"
        );
    }

    #[tokio::test]
    async fn a_star_answer_names_the_message_it_changed() {
        let dir = scratch("star-answer");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let mut message = joney_protocol::Message::new("m1", "919800000001@s.whatsapp.net", 10);
        message.sender_jid = "919800000001@s.whatsapp.net".into();
        message.text = Some(String::from("the words"));
        message.starred = true;
        daemon.store.upsert_message(&message).expect("message");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::Star {
                chat_jid: String::from("919800000001@s.whatsapp.net"),
                message_id: String::from("m1"),
                on: false,
            },
        )
        .await;
        assert!(reply.error.is_none(), "the star is cleared: {:?}", reply.error);
        let answer = reply.result.expect("an answer");
        assert_eq!(answer["message_id"], "m1", "it names the message");
        assert_eq!(answer["starred"], false, "and where the star ended up");
        let stored = daemon.store.message("m1").expect("read").expect("there");
        assert!(!stored.starred, "and the store holds it");
    }

    #[tokio::test]
    async fn a_played_receipt_for_a_message_in_another_chat_is_refused() {
        let dir = scratch("played-other-chat");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let mut note = joney_protocol::Message::new("m1", "919800000001@s.whatsapp.net", 10);
        note.sender_jid = "919800000001@s.whatsapp.net".into();
        note.kind = joney_protocol::MessageKind::Voice;
        daemon.store.upsert_message(&note).expect("message");

        // The message is in one chat, and the command says another.
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::MarkPlayed {
                chat_jid: String::from("919800000002@s.whatsapp.net"),
                message_id: String::from("m1"),
            },
        )
        .await;
        assert!(reply.error.is_some(), "the two halves disagree, so it is refused");
        assert!(
            host.plays.lock().expect("plays").is_empty(),
            "and nothing was sent with somebody else's sender on it"
        );

        // The bridge route is refused for the same reason, before it reaches a
        // client that would have taken the receipt to the wrong chat.
        let dir = scratch("played-other-chat-bridge");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let daemon = Daemon::with_session(config, Scripted::new(Vec::new())).expect("daemon");
        daemon.store.upsert_message(&note).expect("message");
        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("2"),
            joney_protocol::Command::MarkPlayed {
                chat_jid: String::from("919800000002@s.whatsapp.net"),
                message_id: String::from("m1"),
            },
        )
        .await;
        let why = reply
            .error
            .as_ref()
            .map(|e| e.message.clone())
            .unwrap_or_default();
        assert!(
            why.contains("not in that chat"),
            "the bridge route is refused the same way: {why}"
        );
    }

    #[tokio::test]
    async fn a_voice_note_played_is_sent_for_that_message_and_its_sender() {
        let dir = scratch("played-receipt");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let chat_jid = "919800000001@s.whatsapp.net";
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let mut note = joney_protocol::Message::new("m1", chat_jid, 10);
        note.sender_jid = chat_jid.into();
        note.kind = joney_protocol::MessageKind::Voice;
        daemon.store.upsert_message(&note).expect("message");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::MarkPlayed {
                chat_jid: chat_jid.into(),
                message_id: String::from("m1"),
            },
        )
        .await;
        assert!(reply.error.is_none(), "a played receipt is not refused");

        let plays = host.plays.lock().expect("plays").clone();
        assert_eq!(
            plays,
            vec![(
                String::from(chat_jid),
                String::from("m1"),
                String::from(chat_jid),
            )],
            "the receipt names the one voice note and who sent it"
        );
    }

    #[tokio::test]
    async fn a_group_message_lands_in_the_row_naming_who_wrote_it() {
        let dir = scratch("group-preview");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let group = "120363000000000000@g.us";

        let host = Scripted::new(vec![SessionEvent::Message(SessionMessage {
            chat: group.into(),
            id: "m1".into(),
            from: "919812345678@s.whatsapp.net".into(),
            from_me: false,
            text: "meet at seven".into(),
            ts: 100,
            push_name: "Ravi Kumar".into(),
        })]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut told = false;
        while !told {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::ChatUpsert { chat } = event
                && chat.preview.as_deref() == Some("Ravi: meet at seven")
            {
                told = true;
            }
        }
        let chat = daemon
            .store
            .chat(group)
            .expect("store read")
            .expect("the chat was made by the message");
        assert_eq!(chat.preview.as_deref(), Some("Ravi: meet at seven"));
        task.abort();
    }

    #[tokio::test]
    async fn a_revoked_message_rewrites_the_chat_row() {
        let dir = scratch("revoke-preview");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919999999999@s.whatsapp.net";

        let host = Scripted::new(vec![
            SessionEvent::Message(history_message(jid, "m1", "meet me at seven", 100)),
            SessionEvent::Revoked(joney_session::SessionRevoked {
                chat: jid.into(),
                id: "m1".into(),
            }),
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        // The row is what the list draws, so the test waits for the row the list
        // would be told about, not only for the stored state.
        let mut told = false;
        while !told {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::ChatUpsert { chat } = event
                && chat.preview.as_deref() == Some("this message was deleted")
            {
                told = true;
            }
        }
        let chat = daemon
            .store
            .chat(jid)
            .expect("store read")
            .expect("the chat was made by the message");
        assert_eq!(chat.preview.as_deref(), Some("this message was deleted"));
        assert_eq!(
            chat.preview_kind,
            Some(joney_protocol::PreviewKind::System),
            "a tombstone is not drawn as a sentence somebody said"
        );
        assert_eq!(chat.last_message_at, 100, "the row keeps the message's time");
        task.abort();
    }

    #[tokio::test]
    async fn an_edit_rewrites_the_chat_row_too() {
        let dir = scratch("edit-preview");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919999999999@s.whatsapp.net";

        let host = Scripted::new(vec![
            SessionEvent::Message(history_message(jid, "m1", "meet me at seven", 100)),
            SessionEvent::Edited(joney_session::SessionEdited {
                chat: jid.into(),
                id: "m1".into(),
                text: "meet me at eight".into(),
                ts: 200,
            }),
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut told = false;
        while !told {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::ChatUpsert { chat } = event
                && chat.preview.as_deref() == Some("meet me at eight")
            {
                told = true;
            }
        }
        let chat = daemon
            .store
            .chat(jid)
            .expect("store read")
            .expect("the chat");
        assert_eq!(
            chat.preview.as_deref(),
            Some("meet me at eight"),
            "the row shows the words as they are now, not as they arrived"
        );
        task.abort();
    }

    #[tokio::test]
    async fn a_typing_notice_from_the_sidecar_reaches_the_ui() {
        let dir = scratch("typing");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919999999999@s.whatsapp.net";

        let host = Scripted::as_sidecar(vec![
            SessionEvent::ChatPresence(joney_session::SessionChatPresence {
                chat: jid.into(),
                from: jid.into(),
                state: "composing".into(),
            }),
            SessionEvent::Presence(joney_session::SessionPresence {
                from: jid.into(),
                state: "available".into(),
                ts: 1_700_000_000_000,
            }),
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut typing = None;
        let mut online = None;
        while typing.is_none() || online.is_none() {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            match event {
                Event::ChatPresence { jid, state } => typing = Some((jid, state)),
                Event::Presence { jid, state, .. } => online = Some((jid, state)),
                _ => {}
            }
        }
        assert_eq!(typing.expect("typing").1, ChatPresenceState::Typing);
        assert_eq!(online.expect("presence").1, PresenceState::Available);
        task.abort();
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
    async fn a_played_voice_note_is_not_walked_back_by_a_late_receipt() {
        let dir = scratch("ack-order");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let chat = "919800000001@s.whatsapp.net";

        let mut m = joney_protocol::Message::new("m1", chat, 100);
        m.kind = joney_protocol::MessageKind::Voice;
        daemon.store.upsert_message(&m).expect("the message");

        let ids = vec![String::from("m1")];
        daemon
            .store
            .set_ack(&ids, joney_protocol::Ack::Played)
            .expect("played");
        daemon
            .store
            .set_ack(&ids, joney_protocol::Ack::Delivered)
            .expect("late delivered");
        assert_eq!(
            daemon.store.message("m1").expect("read").expect("a row").ack,
            joney_protocol::Ack::Played,
            "a late delivered does not undo the played mark"
        );
        daemon
            .store
            .set_ack(&ids, joney_protocol::Ack::Read)
            .expect("late read");
        assert_eq!(
            daemon.store.message("m1").expect("read").expect("a row").ack,
            joney_protocol::Ack::Played,
            "and a read after played keeps the played mark"
        );
    }

    #[tokio::test]
    async fn an_older_reaction_does_not_replace_a_newer_one() {
        let dir = scratch("reaction-order");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let chat = "919800000001@s.whatsapp.net";
        let from = "919800000002@s.whatsapp.net";

        let mut m = joney_protocol::Message::new("m1", chat, 100);
        m.text = Some(String::from("hello"));
        daemon.store.upsert_message(&m).expect("the message");

        // They liked it, then changed to a heart, and a sync replays the like.
        daemon
            .store
            .set_reaction("m1", from, "Aarav", "like", 200)
            .expect("first");
        daemon
            .store
            .set_reaction("m1", from, "Aarav", "love", 300)
            .expect("changed");
        daemon
            .store
            .set_reaction("m1", from, "Aarav", "like", 250)
            .expect("replayed");

        let reactions = daemon.store.reactions("m1").expect("read");
        assert_eq!(reactions.len(), 1, "one person, one reaction");
        assert_eq!(reactions[0].emoji, "love", "the last word stands");

        // And an old unreact does not take a newer reaction away.
        daemon
            .store
            .set_reaction("m1", from, "Aarav", "", 100)
            .expect("old unreact");
        assert_eq!(
            daemon.store.reactions("m1").expect("read").len(),
            1,
            "a removal older than the reaction does not remove it"
        );
    }

    #[tokio::test]
    async fn an_edit_survives_a_sync_that_hands_over_the_original_words() {
        let dir = scratch("edit-survives-sync");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let chat = "919800000001@s.whatsapp.net";

        let mut m = joney_protocol::Message::new("m1", chat, 100);
        m.text = Some(String::from("see you at seven"));
        daemon.store.upsert_message(&m).expect("first write");
        daemon
            .store
            .edit_text("m1", "see you at eight", 200)
            .expect("edited");

        // A sync hands the message over again as it was first sent.
        let mut again = joney_protocol::Message::new("m1", chat, 100);
        again.text = Some(String::from("see you at seven"));
        daemon.store.upsert_message(&again).expect("second write");

        let row = daemon.store.message("m1").expect("read").expect("a row");
        assert_eq!(
            row.text.as_deref(),
            Some("see you at eight"),
            "the edit is the version that stands"
        );
        assert_eq!(row.edited_at, Some(200), "and it is still marked edited");
    }

    #[tokio::test]
    async fn a_revoked_message_does_not_get_its_words_back_from_a_sync() {
        let dir = scratch("revoke-stays-revoked");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let chat = "919800000001@s.whatsapp.net";

        let mut m = joney_protocol::Message::new("m1", chat, 100);
        m.text = Some(String::from("forget I said that"));
        daemon.store.upsert_message(&m).expect("first write");
        daemon.store.mark_revoked("m1").expect("revoked");

        // A sync hands the same id over again, words and all.
        let mut again = joney_protocol::Message::new("m1", chat, 100);
        again.text = Some(String::from("forget I said that"));
        daemon.store.upsert_message(&again).expect("second write");

        let row = daemon.store.message("m1").expect("read").expect("a row");
        assert_eq!(row.kind, joney_protocol::MessageKind::Revoked);
        assert_eq!(
            row.text, None,
            "the words somebody took back are not put back by a sync"
        );
        assert!(
            daemon
                .store
                .search(None, "forget", 10)
                .expect("search")
                .is_empty(),
            "and search does not find them either"
        );
    }

    #[tokio::test]
    async fn a_message_reported_twice_does_not_lose_its_tick_or_its_photo() {
        let dir = scratch("no-walk-back");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let chat = "919800000001@s.whatsapp.net";

        // What this device knows: the message went out and was read, and it
        // carries a photo.
        let mut first = joney_protocol::Message::new("m1", chat, 100);
        first.ack = joney_protocol::Ack::Read;
        first.kind = joney_protocol::MessageKind::Image;
        daemon.store.upsert_message(&first).expect("first write");

        // What a sync says about the same message: sent, and no kind at all.
        let mut again = joney_protocol::Message::new("m1", chat, 100);
        again.ack = joney_protocol::Ack::Sent;
        daemon.store.upsert_message(&again).expect("second write");

        let row = daemon.store.message("m1").expect("read").expect("a row");
        assert_eq!(
            row.ack,
            joney_protocol::Ack::Read,
            "a read tick does not go back to a single one"
        );
        assert_eq!(
            row.kind,
            joney_protocol::MessageKind::Image,
            "and a photo does not become plain text"
        );
    }

    #[tokio::test]
    async fn a_chat_archived_on_the_phone_leaves_the_inbox_here() {
        let dir = scratch("archived-elsewhere");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919800000001@s.whatsapp.net";

        let host = Scripted::new(vec![SessionEvent::Archived {
            jid: jid.into(),
            archived: true,
        }]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        daemon
            .store
            .upsert_chat(&joney_protocol::Chat {
                jid: jid.into(),
                name: String::from("Aarav"),
                ..Default::default()
            })
            .expect("seed the chat");

        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut updated = None;
        while updated.is_none() {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::ChatUpsert { chat } = event {
                updated = Some(chat);
            }
        }
        let chat = updated.expect("the list is told");
        assert!(chat.archived, "the chat is archived, so the inbox drops it");
        assert_eq!(chat.name, "Aarav", "and nothing else about it changed");
        assert!(
            daemon
                .store
                .chat(jid)
                .expect("store read")
                .map(|c| c.archived)
                .unwrap_or(false),
            "the store agrees with what the list was told"
        );
        task.abort();
    }

    #[tokio::test]
    async fn a_clear_that_empties_a_chat_clears_its_badge() {
        let dir = scratch("clear-badge");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919800000001@s.whatsapp.net";

        let host = Scripted::new(vec![SessionEvent::ChatCleared {
            jid: jid.into(),
            before_ts: 300,
        }]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        daemon
            .store
            .upsert_chat(&joney_protocol::Chat {
                jid: jid.into(),
                name: String::from("Aarav"),
                unread: true,
                unread_count: Some(3),
                ..Default::default()
            })
            .expect("seed the chat");
        for (id, ts) in [("a", 100), ("b", 200)] {
            let mut m = joney_protocol::Message::new(id, jid, ts);
            m.text = Some(String::from("something"));
            daemon.store.upsert_message(&m).expect("seed the message");
        }

        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut chat = None;
        while chat.is_none() {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::ChatUpsert { chat: updated } = event {
                chat = Some(updated);
            }
        }
        let chat = chat.expect("the list is told");
        assert!(!chat.unread, "an empty chat has nothing unread");
        assert_eq!(chat.unread_count, Some(0), "and nothing to count");
        task.abort();
    }

    #[tokio::test]
    async fn a_clear_that_takes_the_last_message_takes_the_preview_with_it() {
        let dir = scratch("clear-last-preview");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919800000001@s.whatsapp.net";

        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");
        daemon
            .store
            .upsert_chat(&joney_protocol::Chat {
                jid: jid.into(),
                name: String::from("Aarav"),
                preview: Some(String::from("see you at eight")),
                ..Default::default()
            })
            .expect("seed the chat");
        let mut m = joney_protocol::Message::new("m1", jid, 100);
        m.text = Some(String::from("see you at eight"));
        daemon.store.upsert_message(&m).expect("seed the message");

        daemon.store.clear_chat_before(jid, 300).expect("clear");

        let chat = daemon
            .store
            .chat(jid)
            .expect("read")
            .expect("the chat stays");
        assert_eq!(
            chat.preview, None,
            "a preview from a message that is gone is a quote of nothing"
        );
    }

    #[tokio::test]
    async fn a_chat_deleted_on_the_phone_goes_from_here_too() {
        let dir = scratch("deleted-elsewhere");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919800000001@s.whatsapp.net";

        let host = Scripted::new(vec![SessionEvent::ChatDeleted { jid: jid.into() }]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        daemon
            .store
            .upsert_chat(&joney_protocol::Chat {
                jid: jid.into(),
                name: String::from("Aarav"),
                ..Default::default()
            })
            .expect("seed the chat");
        let mut m = joney_protocol::Message::new("m1", jid, 100);
        m.text = Some(String::from("gone with it"));
        daemon.store.upsert_message(&m).expect("seed the message");

        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut removed = None;
        while removed.is_none() {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::ChatRemoved { jid } = event {
                removed = Some(jid);
            }
        }
        assert_eq!(removed.as_deref(), Some(jid), "the list is told which chat");
        assert!(
            daemon.store.chat(jid).expect("read").is_none(),
            "the chat row is gone"
        );
        assert!(
            daemon.store.message("m1").expect("read").is_none(),
            "and so are its messages"
        );
        task.abort();
    }

    #[tokio::test]
    async fn a_chat_cleared_on_the_phone_takes_only_what_came_before() {
        let dir = scratch("cleared-elsewhere");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919800000001@s.whatsapp.net";

        let host = Scripted::new(vec![SessionEvent::ChatCleared {
            jid: jid.into(),
            before_ts: 300,
        }]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        for (id, ts) in [("old", 100), ("new", 500)] {
            let mut m = joney_protocol::Message::new(id, jid, ts);
            m.text = Some(String::from("something"));
            daemon.store.upsert_message(&m).expect("seed the message");
        }

        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut removed = Vec::new();
        while removed.is_empty() {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::MessageDeleted { id, .. } = event {
                removed.push(id);
            }
        }
        assert_eq!(removed, vec![String::from("old")], "only the older one went");
        assert!(
            daemon.store.message("old").expect("read").is_none(),
            "and it is gone from the store"
        );
        assert!(
            daemon.store.message("new").expect("read").is_some(),
            "while what arrived after the clear is still here"
        );
        task.abort();
    }

    #[tokio::test]
    async fn a_chat_read_on_the_phone_is_read_here() {
        let dir = scratch("read-elsewhere");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919800000001@s.whatsapp.net";

        let host = Scripted::new(vec![
            SessionEvent::ChatRead {
                jid: jid.into(),
                read: true,
            },
            SessionEvent::ChatRead {
                jid: jid.into(),
                read: false,
            },
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        daemon
            .store
            .upsert_chat(&joney_protocol::Chat {
                jid: jid.into(),
                name: String::from("Aarav"),
                unread: true,
                unread_count: Some(3),
                ..Default::default()
            })
            .expect("seed the chat");

        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut seen = Vec::new();
        while seen.len() < 2 {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::ChatUpsert { chat } = event {
                seen.push(chat);
            }
        }
        assert!(!seen[0].unread, "read on the phone means read here");
        assert_eq!(seen[0].unread_count, Some(0), "and nothing is left unread");
        assert_eq!(seen[0].name, "Aarav", "nothing else about it changed");
        assert!(seen[1].unread, "marked unread comes back");
        assert_eq!(
            seen[1].unread_count, None,
            "with no count invented for it, because the event carries none"
        );
        task.abort();
    }

    #[tokio::test]
    async fn a_conversation_from_a_sync_does_not_undo_what_this_device_set() {
        let dir = scratch("sync-keeps-flags");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "120363000000000000@g.us";

        let host = Scripted::new(vec![SessionEvent::Conversation(SessionChat {
            jid: jid.into(),
            name: "Family".into(),
            unread: Some(2),
            last_ts: Some(500),
        })]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        // The flags this device holds: archived, pinned, muted for an hour, on a
        // seven-day timer, with a label and a half-typed draft.
        daemon
            .store
            .upsert_chat(&joney_protocol::Chat {
                jid: jid.into(),
                name: String::from("the old name"),
                archived: true,
                pinned: true,
                muted_until: Some(4_000_000_000_000),
                ephemeral_secs: 604800,
                labels: vec![String::from("work")],
                draft: Some(String::from("half a thought")),
                last_message_at: 900,
                ..Default::default()
            })
            .expect("seed the chat");

        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut updated = None;
        while updated.is_none() {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::ChatUpsert { chat } = event {
                updated = Some(chat);
            }
        }
        let chat = updated.expect("the chat is updated");
        assert_eq!(chat.name, "Family", "the sync knows the new name");
        assert_eq!(chat.unread_count, Some(2), "and how much is unread");
        assert!(chat.archived, "an archived chat does not jump into the inbox");
        assert!(chat.pinned, "and a pinned one stays pinned");
        assert_eq!(chat.muted_until, Some(4_000_000_000_000));
        assert_eq!(chat.ephemeral_secs, 604800, "the timer is kept");
        assert_eq!(chat.labels, vec![String::from("work")]);
        assert_eq!(chat.draft.as_deref(), Some("half a thought"));
        assert_eq!(
            chat.last_message_at, 900,
            "a sync that is older than this device's newest message does not rewind it"
        );
        task.abort();
    }

    #[tokio::test]
    async fn a_contact_name_that_changes_renames_the_chat_it_belongs_to() {
        let dir = scratch("contact-rename");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let jid = "919999999999@s.whatsapp.net";

        let host = Scripted::new(vec![SessionEvent::Contact(SessionContact {
            jid: jid.into(),
            name: "Aarav Singh".into(),
        })]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        // The chat is already there under the number, which is what a chat with
        // somebody the address book does not know yet looks like.
        daemon
            .store
            .upsert_chat(&joney_protocol::Chat {
                jid: jid.into(),
                name: "+91 99999 99999".into(),
                ..Default::default()
            })
            .expect("seed the chat");

        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));

        let mut renamed = None;
        while renamed.is_none() {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::ChatUpsert { chat } = event {
                renamed = Some(chat);
            }
        }
        let chat = renamed.expect("the chat is renamed");
        assert_eq!(chat.name, "Aarav Singh");
        assert_eq!(
            daemon.store.chat(jid).expect("store read").map(|c| c.name),
            Some(String::from("Aarav Singh")),
            "and the store says what the list was told"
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
    async fn a_message_does_not_invent_an_unread_count() {
        let dir = scratch("no-invented-count");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let counted = "919900000001@s.whatsapp.net";
        let unknown = "919900000002@s.whatsapp.net";

        let host = Scripted::new(vec![
            SessionEvent::Message(history_message(unknown, "u1", "hello", 100)),
            SessionEvent::Message(history_message(counted, "c1", "hello", 100)),
        ]);
        let daemon = Daemon::with_session(config, host).expect("daemon");
        for (jid, count) in [(counted, Some(1)), (unknown, None)] {
            daemon
                .store
                .upsert_chat(&joney_protocol::Chat {
                    jid: jid.into(),
                    name: String::from("Somebody"),
                    unread: true,
                    unread_count: count,
                    last_message_at: 50,
                    ..Default::default()
                })
                .expect("seed the chat");
        }

        let mut events = daemon.events.subscribe();
        let task = tokio::spawn(run(daemon.clone()));
        let mut counts = Vec::new();
        while counts.len() < 2 {
            let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
                .await
                .expect("the stream went quiet")
                .expect("event");
            if let Event::ChatFlagChanged { unread_count, .. } = event {
                counts.push(unread_count);
            }
        }
        task.abort();

        // A chat that had a count has one more of them. A chat that had none
        // still has none: a count nobody reported is not one, and the badge
        // says unread without a number rather than claiming exactly one.
        assert!(counts.contains(&Some(Some(2))), "{counts:?}");
        assert!(counts.contains(&Some(None)), "{counts:?}");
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

    /// The sidecar host has a write route for these rules (`privacy_set`), so
    /// the card must be told it may offer a change. It answered `writable:
    /// false` while that route existed, and the card refuses enter on a
    /// read-only answer: the settings screen could not change a single rule on
    /// the one session type that can write, and its footer told the person to
    /// go and do it in WhatsApp instead.
    #[tokio::test]
    async fn the_sidecar_card_is_told_it_can_change_a_privacy_rule() {
        let dir = scratch("privacy-get-sidecar");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        host.with_privacy(joney_session::SessionPrivacy {
            last_seen: String::from("contacts"),
            profile_photo: String::from("all"),
            status: String::from("contacts"),
            read_receipts: String::from("all"),
            group_add: String::from("contact_blacklist"),
        });
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let reply = crate::commands::handle(
            daemon,
            String::from("1"),
            joney_protocol::Command::PrivacyGet,
        )
        .await;
        assert!(reply.error.is_none(), "the rules came back: {:?}", reply.error);
        let settings: joney_protocol::PrivacySettings =
            serde_json::from_value(reply.result.expect("an answer")).expect("a privacy answer");
        assert!(
            settings.writable,
            "the sidecar can write these rules, so the card may offer the change"
        );
        assert_eq!(
            settings.last_seen, "contacts",
            "and the rules are the ones the server gave"
        );
    }

    /// The bridge has no privacy write route at all, so its answer stays
    /// read-only: the card must not offer a change the host cannot make.
    #[tokio::test]
    async fn the_bridge_card_is_told_it_cannot_change_one() {
        let dir = scratch("privacy-get-bridge");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(Vec::new());
        host.with_privacy(joney_session::SessionPrivacy::default());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let reply = crate::commands::handle(
            daemon,
            String::from("1"),
            joney_protocol::Command::PrivacyGet,
        )
        .await;
        let error = reply.error.expect("the bridge has no privacy route");
        assert_eq!(error.code, joney_protocol::ErrorCode::Unsupported);
    }

    /// `label_remove` used to share `label_add`'s arm, so asking to take a chat
    /// out of a label put the chat into it. Neither host has a route that
    /// removes, so both say so and neither is asked to do anything.
    #[tokio::test]
    async fn taking_a_chat_out_of_a_label_is_refused_rather_than_adding_one() {
        for (what, host) in [
            ("bridge", Scripted::new(Vec::new())),
            ("sidecar", Scripted::as_sidecar(Vec::new())),
        ] {
            let dir = scratch(&format!("label-remove-{what}"));
            let mut config = crate::config::Config::default();
            config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
            config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
            let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

            let reply = crate::commands::handle(
                daemon,
                String::from("1"),
                joney_protocol::Command::LabelRemove {
                    chat_jid: String::from("919800000001@s.whatsapp.net"),
                    label_id: String::from("7"),
                },
            )
            .await;
            let error = reply.error.expect("a remove is refused on every host");
            assert_eq!(
                error.code,
                joney_protocol::ErrorCode::Unsupported,
                "{what}: the answer is a refusal, not a failed add"
            );
            assert!(
                error.message.contains("label"),
                "{what}: and it names the thing that is missing: {}",
                error.message
            );
            assert!(
                host.labels.lock().expect("labels").is_empty(),
                "{what}: nothing was sent"
            );
        }
    }

    /// The sidecar has label edits and no association frame, so an add there
    /// names the missing frame instead of reaching a bridge that is not running.
    #[tokio::test]
    async fn putting_a_chat_into_a_label_on_the_sidecar_says_the_frame_is_missing() {
        let dir = scratch("label-add-sidecar");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let reply = crate::commands::handle(
            daemon,
            String::from("1"),
            joney_protocol::Command::LabelAdd {
                chat_jid: String::from("919800000001@s.whatsapp.net"),
                label_id: String::from("7"),
            },
        )
        .await;
        let error = reply.error.expect("the sidecar cannot put a chat into a label");
        assert_eq!(error.code, joney_protocol::ErrorCode::Unsupported);
        assert!(
            error.message.contains("sidecar"),
            "the refusal names the host that is missing the frame: {}",
            error.message
        );
        assert!(
            host.labels.lock().expect("labels").is_empty(),
            "and nothing was sent"
        );
    }

    /// An id names a message only inside its own chat, so an edit that names a
    /// message in another one is refused before it leaves the machine.
    #[tokio::test]
    async fn an_edit_naming_a_message_in_another_chat_is_refused() {
        let dir = scratch("edit-wrong-chat");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let mut message = joney_protocol::Message::new("m1", "919800000001@s.whatsapp.net", 10);
        message.from_me = true;
        message.text = Some(String::from("teh words"));
        daemon.store.upsert_message(&message).expect("message");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::Edit {
                chat_jid: String::from("919800000002@s.whatsapp.net"),
                message_id: String::from("m1"),
                text: String::from("the words"),
            },
        )
        .await;
        let error = reply.error.expect("an edit in another chat is refused");
        assert_eq!(error.code, joney_protocol::ErrorCode::NotFound);
        assert!(
            error.message.contains("not in that chat"),
            "the refusal says what is wrong: {}",
            error.message
        );
        assert!(
            !host.asks.lock().expect("asks").iter().any(|a| a.0 == "edit"),
            "and nothing went to the session"
        );
        let row = daemon.store.message("m1").expect("store").expect("the message");
        assert_eq!(
            row.text.as_deref(),
            Some("teh words"),
            "the message still says what it said"
        );
    }

    /// An edit with no words in it is refused rather than sent as an empty one.
    #[tokio::test]
    async fn an_edit_with_no_words_is_refused() {
        let dir = scratch("edit-empty");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let reply = crate::commands::handle(
            daemon,
            String::from("1"),
            joney_protocol::Command::Edit {
                chat_jid: String::from("919800000001@s.whatsapp.net"),
                message_id: String::from("m1"),
                text: String::from("   "),
            },
        )
        .await;
        let error = reply.error.expect("an empty edit is refused");
        assert_eq!(error.code, joney_protocol::ErrorCode::BadRequest);
        assert!(
            !host.asks.lock().expect("asks").iter().any(|a| a.0 == "edit"),
            "and nothing went to the session"
        );
    }

    /// Paging past what the store holds asks the phone, which is a bridge call.
    /// A sidecar session has no frame for it, so it says so instead of reaching
    /// a bridge that is not running.
    #[tokio::test]
    async fn asking_the_phone_for_older_messages_on_the_sidecar_says_it_cannot() {
        let dir = scratch("older-sidecar");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");

        let reply = crate::commands::handle(
            daemon,
            String::from("1"),
            joney_protocol::Command::LoadOlder {
                chat_jid: String::from("919800000001@s.whatsapp.net"),
                count: 50,
            },
        )
        .await;
        let error = reply.error.expect("the sidecar cannot ask the phone");
        assert_eq!(error.code, joney_protocol::ErrorCode::Unsupported);
        assert!(
            error.message.contains("sidecar") && error.message.contains("history"),
            "the refusal says what the sidecar does have: {}",
            error.message
        );
    }

    /// An id names a message only inside its own chat. A star and a reaction both
    /// carry a chat and a message, and both act on the id alone, so a mismatched
    /// pair is refused before the store or the session hears about it.
    #[tokio::test]
    async fn a_star_or_a_reaction_for_another_chat_is_refused() {
        let dir = scratch("wrong-chat-actions");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::as_sidecar(Vec::new());
        let daemon = Daemon::with_session(config, host.clone()).expect("daemon");

        let home = "919800000001@s.whatsapp.net";
        let elsewhere = "919800000002@s.whatsapp.net";
        let mut message = joney_protocol::Message::new("m1", home, 10);
        message.from_me = false;
        message.text = Some(String::from("hello"));
        daemon.store.upsert_message(&message).expect("message");

        for command in [
            joney_protocol::Command::Star {
                chat_jid: String::from(elsewhere),
                message_id: String::from("m1"),
                on: true,
            },
            joney_protocol::Command::React {
                chat_jid: String::from(elsewhere),
                message_id: String::from("m1"),
                emoji: String::from("+"),
            },
        ] {
            let what = format!("{command:?}");
            let reply = crate::commands::handle(daemon.clone(), String::from("1"), command).await;
            let error = reply.error.expect("a mismatched pair is refused");
            assert_eq!(error.code, joney_protocol::ErrorCode::NotFound, "{what}");
            assert!(
                error.message.contains("not in that chat"),
                "{what}: the refusal says what is wrong: {}",
                error.message
            );
        }
        assert!(
            !host
                .asks
                .lock()
                .expect("asks")
                .iter()
                .any(|ask| ask.0 == "react"),
            "nothing went to the session"
        );
        let row = daemon.store.message("m1").expect("store").expect("the message");
        assert!(!row.starred, "and the message is not starred");
    }

    /// A chat kept unread is a flag on the account. When the host refuses, the
    /// row is not set: a list that says unread here and read there is worse than
    /// saying no, which is what the sidecar branch already did.
    #[tokio::test]
    async fn a_chat_is_not_marked_unread_when_the_host_refuses() {
        let dir = scratch("unread-refused");
        let mut config = crate::config::Config::default();
        config.daemon.db = dir.join("joney.sqlite3").to_string_lossy().into_owned();
        config.daemon.media_dir = dir.join("media").to_string_lossy().into_owned();
        let host = Scripted::new(Vec::new());
        let daemon = Daemon::with_session(config, host).expect("daemon");
        let chat = "919800000001@s.whatsapp.net";
        daemon
            .store
            .upsert_chat(&joney_protocol::Chat {
                jid: chat.into(),
                name: String::from("Aarav"),
                ..Default::default()
            })
            .expect("chat");

        let reply = crate::commands::handle(
            daemon.clone(),
            String::from("1"),
            joney_protocol::Command::MarkUnread {
                chat_jid: String::from(chat),
            },
        )
        .await;
        assert!(
            reply.error.is_some(),
            "a bridge that cannot take the flag is not a success"
        );
        let row = daemon.store.chat(chat).expect("read").expect("the chat");
        assert!(
            !row.unread,
            "and the row does not claim unread the account does not have"
        );
    }
}
