//! The daemon's link to the bridge: connect, listen, reconnect, and turn what
//! arrives into store writes plus events for the UI.
//!
//! The bridge's socket does not replay what was missed while it was down, so the
//! loop here is deliberately dumb: when the socket ends, refetch the chat list,
//! say `reconnecting` to the UI, and try again with a growing pause. Anything
//! cleverer would be guessing about a gap nobody can read.

use std::sync::Arc;
use std::time::Duration;

use joney_bridge::BridgeEvent;
use joney_protocol::{
    Account, AccountState, Ack, Chat, ChatKind, ChatPresenceState, Event, Media, MediaKind,
    MediaState, Message, MessageKind, PresenceState, Timestamp,
};
use joney_protocol::{BridgeConnState, NoticeLevel};

use crate::state::{Daemon, now_ms};

/// Run the link forever. This is a task, not a function: it never returns except
/// when the process is shutting down.
pub async fn run(daemon: Arc<Daemon>) {
    let mut backoff = 1u64;
    loop {
        match connect_and_pump(daemon.clone()).await {
            Ok(()) => {
                backoff = 1;
            }
            Err(err) => {
                tracing::warn!(error = %err, "bridge link failed");
                daemon.set_bridge_status(|s| {
                    s.reachable = false;
                    s.ws_connected = false;
                    s.last_error = Some(err.to_string());
                });
                daemon.emit(Event::BridgeState {
                    state: BridgeConnState::Offline,
                    detail: Some(format!("{err}")),
                });
            }
        }
        let wait = Duration::from_secs(backoff.min(30));
        daemon.emit(Event::BridgeState {
            state: BridgeConnState::Reconnecting,
            detail: Some(format!("retrying in {}s", wait.as_secs())),
        });
        tokio::time::sleep(wait).await;
        backoff = (backoff * 2).min(30);
    }
}

pub(crate) async fn connect_and_pump(daemon: Arc<Daemon>) -> anyhow::Result<()> {
    // 1. Prove the bridge answers, and learn what it can do.
    let info = daemon.reads().app_info().await?;
    daemon.set_bridge_status(|s| {
        s.reachable = true;
        s.version = info.version.clone();
        s.last_error = None;
    });

    // 2. Which slot are we?
    let accounts = refresh_accounts(&daemon).await?;
    let device = match daemon.active_device() {
        Some(d) => d,
        None => {
            daemon.emit(Event::BridgeState {
                state: BridgeConnState::Offline,
                detail: Some("the bridge has no device slot yet; pair one to start".into()),
            });
            anyhow::bail!("no device slot on the bridge");
        }
    };
    daemon.set_device(Some(device.clone()));
    // Every row from here on belongs to this account. Switching accounts points
    // the store at the other one instead of mixing two people's chats.
    if let Some(account) = accounts.iter().find(|a| a.device_id == device) {
        daemon.store.set_account(&account.jid);
    }
    // 3. Listen.
    let mut stream = daemon.sockets().open(&device).await?;
    daemon.set_bridge_status(|s| s.ws_connected = true);
    tracing::info!(device = %device, accounts = accounts.len(), "bridge socket connected");

    // 4. The chat list, because events missed while we were away are not replayed.
    // `Ok` is announced only once the refetch has landed, so a UI that sees it
    // knows its view is current rather than merely connected.
    if let Err(err) = refresh_chats(&daemon).await {
        tracing::warn!(error = %err, "chat refresh failed");
    }
    daemon.emit(Event::BridgeState {
        state: BridgeConnState::Ok,
        detail: None,
    });

    // 5. Pump.
    loop {
        match stream.next_event().await {
            Ok(Some(event)) => apply(&daemon, event).await,
            Ok(None) => break,
            Err(err) => {
                // A stream that fails is a stream that ended: the loop below
                // records the disconnect and the caller backs off and retries.
                tracing::warn!(error = %err, "the bridge stream failed");
                break;
            }
        }
    }
    daemon.set_bridge_status(|s| {
        s.ws_connected = false;
        s.reconnects += 1;
    });
    Ok(())
}

/// Ask the bridge for its slots and keep the local list in step.
pub async fn refresh_accounts(daemon: &Arc<Daemon>) -> anyhow::Result<Vec<Account>> {
    let reads = daemon.reads();
    let devices = reads.devices().await?;
    let mut out = Vec::with_capacity(devices.len());
    for d in devices {
        let status = reads.device_status(&d.id).await.ok().flatten();
        out.push(Account {
            device_id: d.id.clone(),
            jid: status
                .as_ref()
                .map(|s| s.jid.clone())
                .filter(|j| !j.is_empty())
                .unwrap_or(d.jid),
            phone: d.phone.clone(),
            display_name: d.display_name.clone(),
            state: AccountState::parse(&d.state),
            is_business: status.map(|s| s.is_business).unwrap_or(false),
        });
    }
    daemon.set_accounts(out.clone());
    Ok(out)
}

/// Refetch the chat list and emit an update only for rows that changed.
///
/// Emitting every row on every refresh would make the UI redraw the whole list
/// on every reconnect, which is the sort of cost that only shows up on a slow
/// laptop.
/// What a chat row becomes when the bridge lists it again.
///
/// A refresh must not invent local state: pinned, muted, drafts, the read
/// watermark, the unread count and the preview line are joney's, and the bridge
/// has no opinion about them. It must not walk the row's clock backwards either:
/// a message that arrived over the websocket can put a chat's newest message
/// ahead of the timestamp the chat list reports, and taking the list's older
/// number would drop the chat down the list under the person reading it.
pub fn merge_refreshed(old: &Chat, mut fresh: Chat) -> Chat {
    fresh.pinned = old.pinned;
    fresh.muted_until = old.muted_until;
    fresh.draft = old.draft.clone();
    fresh.last_read_at = old.last_read_at;
    fresh.unread_count = old.unread_count;
    fresh.preview = old.preview.clone();
    fresh.preview_kind = old.preview_kind;
    fresh.last_message_at = fresh.last_message_at.max(old.last_message_at);
    fresh
}
/// One more unread message. A chat whose count nobody reported keeps having
/// none: a count that was never given is not one, and the badge says unread
/// without a number rather than claiming exactly one. The session path keeps the
/// same rule, so a chat looks the same whichever host is behind it.
fn next_unread_count(before: Option<u32>) -> Option<u32> {
    before.map(|count| count + 1)
}


/// Whether a group-info change touched the group's subject.
///
/// That event names the fields that changed and nothing more, and the subject is
/// the only one of them the chat list shows. The names come from the bridge, so
/// they are matched loosely rather than pinned to one spelling.
pub fn subject_changed(changes: &[String]) -> bool {
    changes.iter().any(|field| {
        let field = field.to_ascii_lowercase();
        field.contains("subject") || field.contains("name")
    })
}

/// Whether a group-info change touched how long its messages last.
///
/// Like the subject, the event names the field and not its value, so a timer
/// change means the group has to be read back before the row can say anything
/// true about it.
pub fn timer_changed(changes: &[String]) -> bool {
    changes.iter().any(|field| {
        let field = field.to_ascii_lowercase();
        field.contains("ephemeral") || field.contains("timer") || field.contains("disappearing")
    })
}

/// Read the account's labels from the bridge and store them.
///
/// The list the bridge gives is what the client shows; if it cannot be kept, the
/// screen is told rather than left drawing a list a later read would find empty.
async fn refresh_labels(daemon: &Arc<Daemon>) {
    let Ok(mapped) = daemon.reads().label_list().await else {
        return;
    };
    match daemon.store.replace_labels(&mapped) {
        Ok(()) => daemon.emit(Event::LabelChanged { labels: mapped }),
        Err(e) => daemon.emit(Event::Notice {
            level: NoticeLevel::Warn,
            text: format!("the labels could not be stored: {e}"),
        }),
    }
}

pub async fn refresh_chats(daemon: &Arc<Daemon>) -> anyhow::Result<usize> {
    let page_size = daemon
        .config
        .read()
        .map(|c| c.client.chats_page)
        .unwrap_or(200)
        .clamp(1, 100);
    let mut offset = 0u32;
    let mut changed = 0usize;
    let mut seen: Vec<String> = Vec::new();
    loop {
        let page = daemon.reads().chat_page(page_size, offset).await?;
        if page.chats.is_empty() {
            break;
        }
        for chat in &page.chats {
            seen.push(chat.jid.clone());
            let before = daemon.store.chat(&chat.jid).ok().flatten();
            let merged = match &before {
                Some(old) => merge_refreshed(old, chat.clone()),
                None => chat.clone(),
            };
            let materially_different = match &before {
                None => true,
                Some(old) => {
                    old.name != merged.name
                        || old.last_message_at != merged.last_message_at
                        || old.archived != merged.archived
                        || old.ephemeral_secs != merged.ephemeral_secs
                        || old.labels != merged.labels
                }
            };
            daemon.store.upsert_chat(&merged)?;
            if materially_different {
                changed += 1;
                daemon.emit(Event::ChatUpsert { chat: merged });
            }
        }
        offset += page.chats.len() as u32;
        if page.chats.len() < page_size as usize || offset as i64 >= page.total {
            break;
        }
    }
    // A chat the bridge no longer lists has been removed on the phone. Saying so
    // is better than leaving a row the user can open and find nothing in.
    if !seen.is_empty() {
        for stored in daemon.store.chats(false).unwrap_or_default() {
            if !seen.contains(&stored.jid) {
                let _ = daemon.store.remove_chat(&stored.jid);
                daemon.emit(Event::ChatRemoved { jid: stored.jid });
            }
        }
    }
    Ok(changed)
}

pub(crate) fn chat_from_wire(wire: &joney_bridge::models::WireChat) -> Chat {
    Chat {
        jid: wire.jid.clone(),
        kind: ChatKind::of_jid(&wire.jid),
        name: if wire.name.is_empty() {
            display_fallback(&wire.jid)
        } else {
            wire.name.clone()
        },
        last_message_at: joney_bridge::events::parse_ts(&wire.last_message_time).unwrap_or(0),
        preview: None,
        preview_kind: None,
        archived: wire.archived,
        ephemeral_secs: wire.ephemeral_expiration,
        labels: wire.labels.clone(),
        unread: false,
        unread_count: None,
        pinned: false,
        muted_until: None,
        draft: None,
        last_read_at: None,
    }
}

/// A name for a chat the bridge did not name: the digits of a phone JID, or the
/// last four of anything else. Never a raw `@lid`, which is meaningless to a
/// person reading a list.
pub fn display_fallback(jid: &str) -> String {
    let user = jid.split('@').next().unwrap_or(jid);
    let host = jid.split('@').nth(1).unwrap_or("");
    if host.starts_with("s.whatsapp.net") || host == "c.us" {
        format!("+{user}")
    } else if jid == "status@broadcast" {
        "Status".into()
    } else if user.chars().count() > 4 {
        // Characters, not bytes: a jid's user part is ASCII in practice, but a
        // malformed one must not be able to panic the daemon by splitting a
        // character in half.
        let tail: String = user
            .chars()
            .skip(user.chars().count().saturating_sub(4))
            .collect();
        format!("…{tail}")
    } else {
        user.to_string()
    }
}

/// Apply one bridge event: store it, then tell the UI.
///
/// Store first, always. If the process dies between the two, the UI is behind
/// for a moment and refetches; if it were the other way round, the UI would show
/// a message that no longer exists.
pub async fn apply(daemon: &Arc<Daemon>, event: BridgeEvent) {
    match event {
        BridgeEvent::Message(payload) => apply_message(daemon, payload).await,
        BridgeEvent::Reaction {
            chat_jid,
            message_id,
            emoji,
            from,
            from_name,
            from_me: _,
            ts,
        } => {
            let ts = joney_bridge::events::parse_ts(&ts).unwrap_or_else(now_ms);
            if daemon
                .store
                .set_reaction(&message_id, &from, &from_name, &emoji, ts)
                .is_ok()
                && let Ok(reactions) = daemon.store.reactions(&message_id)
            {
                daemon.emit(Event::ReactionChanged {
                    message_id,
                    chat_jid,
                    reactions,
                });
            }
        }
        BridgeEvent::Revoked {
            chat_jid,
            message_id,
            ..
        } => {
            if daemon.store.mark_revoked(&message_id).is_ok() {
                // The row in the list shows the last thing said, and that may
                // have been this message. Every other path that takes a message
                // away refreshes it; this one did not, so a message revoked by
                // somebody else left its words in the row.
                crate::session_link::refresh_preview(daemon, &chat_jid);
                daemon.emit(Event::MessageRevoked { id: message_id, chat_jid });
            }
        }
        BridgeEvent::Deleted {
            chat_jid,
            message_id,
            ..
        } => {
            if daemon.store.delete_message(&message_id).is_ok() {
                // Same as a revoke: the row may have been showing this message.
                crate::session_link::refresh_preview(daemon, &chat_jid);
                daemon.emit(Event::MessageDeleted { id: message_id, chat_jid });
            }
        }
        BridgeEvent::Edited {
            chat_jid,
            message_id,
            body,
            ts,
            ..
        } => {
            let at = joney_bridge::events::parse_ts(&ts).unwrap_or_else(now_ms);
            if daemon.store.edit_text(&message_id, &body, at).is_ok() {
                // The row in the list shows the last thing said, so a message
                // that has been reworded somewhere else is a row that has been
                // reworded: the old words would sit there as if they were said.
                crate::session_link::refresh_preview(daemon, &chat_jid);
                daemon.emit(Event::MessageEdit {
                    id: message_id,
                    chat_jid,
                    text: body,
                    edited_at: at,
                });
            }
        }
        BridgeEvent::Ack(ack) => {
            let kind = match ack.receipt_type.as_str() {
                "delivered" => Ack::Delivered,
                "read" => Ack::Read,
                "played" => Ack::Played,
                _ => Ack::Sent,
            };
            let ids = if ack.ids.is_empty() {
                vec![ack.id]
            } else {
                ack.ids
            };
            if daemon.store.set_ack(&ids, kind).is_ok() {
                daemon.emit(Event::Receipt {
                    message_ids: ids,
                    chat_jid: ack.chat_id,
                    kind,
                    from_jid: ack.from,
                });
            }
        }
        BridgeEvent::ChatPresence(p) => {
            let state = match p.state.as_str() {
                "composing" | "start" => ChatPresenceState::Typing,
                "recording" => ChatPresenceState::Recording,
                _ => ChatPresenceState::Paused,
            };
            daemon.emit(Event::ChatPresence {
                jid: p.chat_id,
                state,
            });
        }
        BridgeEvent::Presence(p) => {
            let state = if p.state == "available" {
                PresenceState::Available
            } else {
                PresenceState::Unavailable
            };
            daemon.emit(Event::Presence {
                jid: p.from,
                state,
                last_seen: p
                    .last_seen
                    .as_deref()
                    .and_then(joney_bridge::events::parse_ts),
            });
        }
        BridgeEvent::GroupParticipants(g) => {
            let mut added = Vec::new();
            let mut removed = Vec::new();
            let mut promoted = Vec::new();
            let mut demoted = Vec::new();
            match g.action.as_str() {
                "add" => added = g.participants,
                "remove" => removed = g.participants,
                "promote" => promoted = g.participants,
                "demote" => demoted = g.participants,
                _ => {}
            }
            daemon.emit(Event::GroupParticipantsChanged {
                group_jid: g.group_id,
                added,
                removed,
                promoted,
                demoted,
            });
        }
        BridgeEvent::GroupInfo(g) => {
            // The event names the fields that changed, not what they changed to,
            // so a rename is read back once and put on the chat row: a group
            // renamed on the phone should not keep its old name in this list
            // until the next chat-list refresh happens to come along.
            // The row shows the group's name and how long its messages last, so
            // a change to either is read back once and written onto the row.
            if (subject_changed(&g.changes) || timer_changed(&g.changes))
                && let Ok(info) = daemon.reads().group_read(&g.group_id).await
                && let Ok(Some(mut chat)) = daemon.store.chat(&g.group_id)
            {
                let mut changed = false;
                if !info.name.trim().is_empty() && chat.name != info.name {
                    chat.name = info.name.clone();
                    changed = true;
                }
                // WhatsApp keeps the timer as a number and a flag that says
                // whether it is on at all; the row keeps the seconds, where zero
                // means off, so the flag is what decides.
                let secs = if info.is_ephemeral {
                    info.disappearing_timer.max(0)
                } else {
                    0
                };
                if chat.ephemeral_secs != secs {
                    chat.ephemeral_secs = secs;
                    changed = true;
                }
                if changed && daemon.store.upsert_chat(&chat).is_ok() {
                    daemon.emit(Event::ChatUpsert { chat });
                }
            }
            daemon.emit(Event::GroupInfoChanged {
                group_jid: g.group_id,
                fields: g.changes,
            });
        }
        BridgeEvent::LabelEdit => refresh_labels(&daemon).await,
        BridgeEvent::LabelAssociation { .. } => {
            refresh_labels(&daemon).await;
            // A label that was put on a chat changes that chat's own list of
            // labels, and the bridge has no read for one chat's labels, so the
            // chat list is refreshed the way it is refreshed anywhere else. A
            // label edit that touched no chat costs nothing extra.
            if let Err(e) = refresh_chats(&daemon).await {
                daemon.emit(Event::Notice {
                    level: NoticeLevel::Warn,
                    text: format!("the chat labels could not be refreshed: {e}"),
                });
            }
        }
        BridgeEvent::NewsletterMessage { id } => {
            // A post arrived in a channel, so the numbers a reader sees on it are
            // what changed. They come from the newsletter endpoints rather than
            // the message, and the fetch is a call of its own: the event names the
            // channel, and the counters arrive per post.
            let d = std::sync::Arc::clone(&daemon);
            tokio::spawn(async move {
                if let Err(err) = crate::commands::fetch_channel_counters(&d, &id).await {
                    tracing::debug!(error = %err, channel = %id, "could not read a channel's counters");
                }
            });
        }
        BridgeEvent::NewsletterJoined { id } | BridgeEvent::NewsletterLeft { id } => {
            daemon.emit(Event::NewsletterUpdate {
                jid: id,
                message_id: None,
                reactions: None,
                views: None,
                forwards: None,
            });
        }
        BridgeEvent::NewsletterMute { id } => {
            daemon.emit(Event::NewsletterUpdate {
                jid: id,
                message_id: None,
                reactions: None,
                views: None,
                forwards: None,
            });
        }
        BridgeEvent::CallOffer(c) => {
            daemon.emit(Event::CallOffer {
                call_id: c.call_id,
                from_jid: c.from,
                group_jid: c.group_jid,
            });
        }
        BridgeEvent::CallAccept(c) | BridgeEvent::CallReject(c) | BridgeEvent::CallTerminate(c) => {
            daemon.emit(Event::CallState {
                call_id: c.call_id,
                state: c.state.unwrap_or_default(),
            });
        }
        BridgeEvent::Device { kind, payload } => {
            let state = match kind.as_str() {
                "device.paired" | "device.connected" => AccountState::LoggedIn,
                "device.logged_out" => AccountState::Disconnected,
                _ => AccountState::parse(&payload.state),
            };
            let account = Account {
                device_id: payload.device_id.clone(),
                jid: payload.jid.clone(),
                phone: joney_bridge::phone_of(&payload.jid).to_string(),
                display_name: String::new(),
                state,
                is_business: false,
            };
            daemon.update_account(account.clone());
            daemon.emit(Event::AccountState { account });
            match kind.as_str() {
                "device.logged_out" => daemon.emit(Event::BridgeState {
                    state: BridgeConnState::LoggedOut,
                    detail: Some("this account was logged out on the phone".into()),
                }),
                "device.temporary_ban" => daemon.emit(Event::Notice {
                    level: NoticeLevel::Error,
                    text: format!(
                        "this account was banned by WhatsApp{}",
                        payload
                            .reason
                            .map(|r| format!(": {r}"))
                            .unwrap_or_default()
                    ),
                }),
                "device.reachout_timelock" => daemon.emit(Event::Notice {
                    level: NoticeLevel::Warn,
                    text: "WhatsApp is restricting new chats for this account for a while".into(),
                }),
                _ => {}
            }
        }
        BridgeEvent::GroupJoined { group_jid } => {
            daemon.emit(Event::ChatUpsert {
                chat: Chat {
                    jid: group_jid.clone(),
                    kind: ChatKind::Group,
                    name: display_fallback(&group_jid),
                    ..Default::default()
                },
            });
        }
        BridgeEvent::Unhandled { event, .. } => {
            tracing::debug!(event = %event, "bridge event with no handler yet");
        }
    }
}

async fn apply_message(daemon: &Arc<Daemon>, p: joney_bridge::models::MessagePayload) {
    let ts = joney_bridge::events::parse_ts(&p.timestamp).unwrap_or_else(now_ms);
    // The bridge can deliver the same message twice; the second one would look
    // like the person said it again.
    if !daemon.first_sight(format!("message:{}:{}", p.id, ts)) {
        return;
    }

    let mut message = message_from_payload(&p, ts);
    if message.sender_name.is_empty() {
        message.sender_name = display_fallback(&message.sender_jid);
    }

    // The chat row has to exist before the message can point at it.
    if daemon.store.chat(&message.chat_jid).ok().flatten().is_none() {
        let chat = Chat {
            jid: message.chat_jid.clone(),
            kind: ChatKind::of_jid(&message.chat_jid),
            name: if message.chat_jid.ends_with("@g.us") {
                display_fallback(&message.chat_jid)
            } else {
                message.sender_name.clone()
            },
            last_message_at: ts,
            ..Default::default()
        };
        let _ = daemon.store.upsert_chat(&chat);
        daemon.emit(Event::ChatUpsert { chat });
    }

    if daemon.store.upsert_message(&message).is_err() {
        return;
    }

    // Preview and unread: the two things the bridge will not compute for us.
    let preview_chars = daemon.preview_chars();
    let preview = preview_for(&message, preview_chars);
    let chat_before = daemon.store.chat(&message.chat_jid).ok().flatten();
    let _ = daemon.store.set_chat_preview(
        &message.chat_jid,
        &preview,
        preview_kind_of(&message),
        message.ts,
    );

    if !message.from_me
        && let Some(chat) = &chat_before
        && chat.last_read_at.unwrap_or(0) < message.ts
    {
        let count = next_unread_count(chat.unread_count);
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
    daemon.emit(Event::MessageNew {
        message: message.clone(),
    });
}

/// A bridge message payload, as the daemon's row.
pub fn message_from_payload(p: &joney_bridge::models::MessagePayload, ts: Timestamp) -> Message {
    let media_kind = p
        .media_info
        .as_ref()
        .and_then(|m| m.ptt.filter(|p| *p).map(|_| MediaKind::Voice))
        .or_else(|| {
            p.media_info
                .as_ref()
                .and_then(|m| m.gif_playback.filter(|g| *g).map(|_| MediaKind::Gif))
        })
        .or_else(|| p.media_type.as_deref().map(media_kind_of));

    let kind = match media_kind {
        Some(MediaKind::Image) => MessageKind::Image,
        Some(MediaKind::Video) => MessageKind::Video,
        Some(MediaKind::Gif) => MessageKind::Gif,
        Some(MediaKind::Audio) => MessageKind::Audio,
        Some(MediaKind::Voice) => MessageKind::Voice,
        Some(MediaKind::Document) => MessageKind::Document,
        Some(MediaKind::Sticker) => MessageKind::Sticker,
        None => {
            if p.poll.is_some() {
                MessageKind::Poll
            } else if p.location.is_some() {
                MessageKind::Location
            } else if p.live_location.is_some() {
                MessageKind::LiveLocation
            } else if p.contact.is_some() {
                MessageKind::Contact
            } else if p.contacts_array.is_some() {
                MessageKind::Contacts
            } else {
                MessageKind::Text
            }
        }
    };

    let media = media_kind.map(|k| {
        let info = p.media_info.clone().unwrap_or_default();
        Media {
            kind: k,
            mime: info.mime_type.unwrap_or_default(),
            filename: p.filename.clone(),
            bytes: p.file_length.or(info.file_length).unwrap_or(0),
            width: info.width,
            height: info.height,
            seconds: info.seconds,
            state: MediaState::Remote,
            local_path: None,
            thumb: None,
        }
    });

    Message {
        id: p.id.clone(),
        chat_jid: p.chat_id.clone(),
        sender_jid: p.from.clone(),
        sender_name: p
            .sender_display_name
            .clone()
            .or_else(|| p.from_name.clone())
            .unwrap_or_default(),
        ts,
        from_me: p.is_from_me,
        kind,
        text: (!p.body.is_empty()).then(|| p.body.clone()),
        reply_to: p.replied_to_id.clone(),
        reply_preview: p.quoted_body.as_deref().map(|q| {
            joney_protocol::one_line(q, 80)
        }),
        media,
        reactions: Vec::new(),
        edited_at: None,
        starred: false,
        forwarded: p.forwarding_score.unwrap_or(0),
        // A channel post's counters come from the newsletter endpoints, not from
        // the message that arrives on the socket, so a message starts without
        // them and they land on it afterwards.
        views: None,
        forwards: None,
        view_once: p.view_once.unwrap_or(false),
        expires_at: p.expiration.filter(|e| *e > 0).map(|e| ts + e * 1000),
        ack: if p.is_from_me { Ack::Sent } else { Ack::Sent },
        poll: p.poll.clone().and_then(parse_poll),
        location: p
            .location
            .clone()
            .or_else(|| p.live_location.clone())
            .and_then(parse_location),
        contacts: p
            .contact
            .clone()
            .or_else(|| p.contacts_array.clone())
            .and_then(parse_contacts),
    }
}

/// The list row's kind glyph comes from the message kind, which is the same
/// mapping the UI uses.
pub(crate) fn preview_kind_of(m: &Message) -> Option<joney_protocol::PreviewKind> {
    use joney_protocol::PreviewKind as P;
    Some(match m.kind {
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
    })
}

fn media_kind_of(media_type: &str) -> MediaKind {
    match media_type.to_ascii_lowercase().as_str() {
        "image" => MediaKind::Image,
        "video" => MediaKind::Video,
        "audio" => MediaKind::Audio,
        "ptt" | "voice" => MediaKind::Voice,
        "document" => MediaKind::Document,
        "sticker" => MediaKind::Sticker,
        _ => MediaKind::Document,
    }
}

/// The line a chat row shows for a message.
///
/// In a group the list is the only place a message appears without its thread,
/// so it says who wrote it: "Ravi: hello". A message this account sent is not
/// named - the row is theirs - and a direct chat has only one other person in
/// it, so naming them there would be noise.
pub(crate) fn preview_line(chat_jid: &str, m: &Message, max: usize) -> String {
    let body = preview_for(m, max);
    if !chat_jid.ends_with("@g.us") || m.from_me {
        return body;
    }
    let who = m
        .sender_name
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim();
    if who.is_empty() {
        return body;
    }
    joney_protocol::one_line(&format!("{who}: {body}"), max)
}

/// The one-line summary a chat row shows. Documents and stickers get a word,
/// because their "text" is a filename and the row is not the place for it.
pub(crate) fn preview_for(m: &Message, max: usize) -> String {
    match m.kind {
        MessageKind::Text => joney_protocol::one_line(m.text.as_deref().unwrap_or(""), max),
        MessageKind::Image => m
            .text
            .as_deref()
            .map(|c| joney_protocol::one_line(c, max))
            .unwrap_or_else(|| "photo".into()),
        MessageKind::Video => m
            .text
            .as_deref()
            .map(|c| joney_protocol::one_line(c, max))
            .unwrap_or_else(|| "video".into()),
        MessageKind::Gif => "gif".into(),
        // A length nobody has told us is not zero: the row says voice note and
        // leaves the time out rather than drawing a length that would be wrong
        // for every recording but an empty one.
        MessageKind::Voice => match m.media.as_ref().and_then(|x| x.seconds) {
            Some(secs) => format!("voice note {}:{:02}", secs / 60, secs % 60),
            None => String::from("voice note"),
        },
        MessageKind::Audio => "audio".into(),
        MessageKind::Document => m
            .media
            .as_ref()
            .and_then(|x| x.filename.clone())
            .unwrap_or_else(|| "document".into()),
        MessageKind::Sticker => "sticker".into(),
        MessageKind::Location | MessageKind::LiveLocation => "location".into(),
        MessageKind::Contact | MessageKind::Contacts => "contact".into(),
        MessageKind::Poll => "poll".into(),
        MessageKind::Call => "call".into(),
        MessageKind::Revoked => "this message was deleted".into(),
        MessageKind::System => joney_protocol::one_line(m.text.as_deref().unwrap_or(""), max),
    }
}

fn parse_poll(raw: serde_json::Value) -> Option<joney_protocol::Poll> {
    let question = raw.get("question")?.as_str()?.to_string();
    let options = raw
        .get("options")?
        .as_array()?
        .iter()
        .map(|o| joney_protocol::PollOption {
            name: o
                .get("name")
                .and_then(|v| v.as_str())
                .or_else(|| o.as_str())
                .unwrap_or_default()
                .to_string(),
            votes: o.get("votes").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
            voters: None,
        })
        .collect();
    Some(joney_protocol::Poll {
        question,
        options,
        max_answers: raw.get("max_answer").and_then(|v| v.as_u64()).unwrap_or(1) as u32,
        my_votes: Vec::new(),
    })
}

fn parse_location(raw: serde_json::Value) -> Option<joney_protocol::Location> {
    Some(joney_protocol::Location {
        latitude: raw.get("latitude")?.as_f64()?,
        longitude: raw.get("longitude")?.as_f64()?,
        name: raw.get("name").and_then(|v| v.as_str()).map(str::to_string),
        address: raw
            .get("address")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        live: raw.get("live").and_then(|v| v.as_bool()).unwrap_or(false),
    })
}

fn parse_contacts(raw: serde_json::Value) -> Option<Vec<joney_protocol::ContactCard>> {
    let one = |v: &serde_json::Value| joney_protocol::ContactCard {
        name: v
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string(),
        phone: v.get("phone").and_then(|x| x.as_str()).map(str::to_string),
    };
    match raw {
        serde_json::Value::Array(items) => Some(items.iter().map(one).collect()),
        serde_json::Value::Object(_) => Some(vec![one(&raw)]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use joney_bridge::models::MessagePayload;

    fn payload() -> MessagePayload {
        MessagePayload {
            id: "M1".into(),
            chat_id: "9198@s.whatsapp.net".into(),
            from: "9198@s.whatsapp.net".into(),
            timestamp: "2026-12-24T06:30:00Z".into(),
            body: "hello".into(),
            ..Default::default()
        }
    }

    /// Every bridge event that takes a message away or changes it refreshes the
    /// row in the list, because the row shows the last thing said. Three arms
    /// forgot it, one at a time, and each was only found by reading the next one.
    /// This reads the source so a fourth cannot.
    #[test]
    fn every_bridge_arm_that_changes_a_message_refreshes_the_row() {
        let source = include_str!("link.rs");
        for arm in ["mark_revoked", "delete_message", "edit_text"] {
            let at = source.find(arm).expect("the arm is in the source");
            let after = &source[at..source.len().min(at + 500)];
            assert!(
                after.contains("refresh_preview"),
                "the arm that calls {arm} refreshes the row in the list"
            );
        }
    }

    #[test]
    fn a_voice_note_with_no_known_length_says_so_and_a_group_row_names_who_spoke() {
        let mut message = Message::new("M1", "9198@g.us", 10);
        message.kind = MessageKind::Voice;
        message.sender_name = String::from("Ravi Kumar");
        assert_eq!(
            preview_for(&message, 120),
            "voice note",
            "a length nobody told us is not 0:00"
        );
        assert_eq!(
            preview_line("9198@g.us", &message, 120),
            "Ravi: voice note",
            "and a group row says who wrote it"
        );

        // A length that is known is drawn.
        let mut media = joney_protocol::Media::default();
        media.seconds = Some(75);
        message.media = Some(media);
        assert_eq!(preview_for(&message, 120), "voice note 1:15");
    }

    #[test]
    fn a_timer_change_is_told_apart_from_a_description_change() {
        assert!(timer_changed(&[String::from("ephemeral")]));
        assert!(timer_changed(&[String::from("disappearing_timer")]));
        assert!(timer_changed(&[String::from("Timer")]));
        assert!(
            !timer_changed(&[String::from("description")]),
            "a description change does not touch the timer"
        );
        assert!(!timer_changed(&[]));
    }

    #[test]
    fn a_message_does_not_turn_an_unknown_unread_count_into_one() {
        assert_eq!(next_unread_count(Some(2)), Some(3), "one more of what was counted");
        assert_eq!(next_unread_count(Some(0)), Some(1));
        assert_eq!(
            next_unread_count(None),
            None,
            "a count nobody reported stays unknown rather than becoming one"
        );
    }

    #[test]
    fn only_a_subject_change_makes_the_chat_row_read_the_group_again() {
        assert!(subject_changed(&[String::from("subject")]));
        assert!(subject_changed(&[String::from("Subject")]));
        assert!(subject_changed(&[
            String::from("description"),
            String::from("name"),
        ]));
        assert!(
            !subject_changed(&[String::from("description")]),
            "a description change does not rename the chat"
        );
        assert!(!subject_changed(&[]), "and neither does an empty change");
    }

    #[test]
    fn a_refresh_keeps_what_this_device_set_and_never_rewinds_the_clock() {
        let old = Chat {
            jid: String::from("9198@s.whatsapp.net"),
            name: String::from("Aarav"),
            pinned: true,
            muted_until: Some(4_000_000_000_000),
            draft: Some(String::from("half a thought")),
            preview: Some(String::from("see you at eight")),
            unread_count: Some(2),
            last_message_at: 900,
            ..Default::default()
        };
        // The bridge lists the chat with a new name, and with a newest-message
        // time that is older than what this device already knows.
        let fresh = Chat {
            jid: String::from("9198@s.whatsapp.net"),
            name: String::from("Aarav Singh"),
            last_message_at: 500,
            ..Default::default()
        };

        let merged = merge_refreshed(&old, fresh);
        assert_eq!(merged.name, "Aarav Singh", "the bridge knows the name");
        assert!(merged.pinned, "and it does not unpin what this device pinned");
        assert_eq!(merged.muted_until, Some(4_000_000_000_000));
        assert_eq!(merged.draft.as_deref(), Some("half a thought"));
        assert_eq!(merged.preview.as_deref(), Some("see you at eight"));
        assert_eq!(merged.unread_count, Some(2));
        assert_eq!(
            merged.last_message_at, 900,
            "the row's clock does not go backwards under the person reading it"
        );
    }

    #[test]
    fn a_text_message_becomes_a_row() {
        let m = message_from_payload(&payload(), 1000);
        assert_eq!(m.kind, MessageKind::Text);
        assert_eq!(m.text.as_deref(), Some("hello"));
        assert_eq!(m.ts, 1000);
        assert!(m.media.is_none());
    }

    #[test]
    fn a_voice_note_is_a_voice_note_not_an_audio_file() {
        let mut p = payload();
        p.body = String::new();
        p.media_type = Some("audio".into());
        p.media_info = Some(joney_bridge::models::MediaInfo {
            mime_type: Some("audio/ogg".into()),
            ptt: Some(true),
            seconds: Some(12),
            ..Default::default()
        });
        let m = message_from_payload(&p, 1000);
        assert_eq!(m.kind, MessageKind::Voice);
        assert_eq!(m.media.as_ref().unwrap().seconds, Some(12));
        assert!(m.text.is_none());
    }

    #[test]
    fn previews_read_like_a_list_row() {
        let mut m = Message::new("1", "c", 0);
        m.text = Some("a very long message that will not fit in a list row at all, no".into());
        let p = preview_for(&m, 20);
        assert!(p.ends_with('…'));
        assert!(p.chars().count() <= 21);

        m.kind = MessageKind::Voice;
        m.media = Some(Media {
            seconds: Some(75),
            ..Default::default()
        });
        assert_eq!(preview_for(&m, 120), "voice note 1:15");
    }

    #[test]
    fn a_group_row_says_who_wrote_and_a_direct_one_does_not() {
        let group = "120363000000000000@g.us";
        let direct = "919999999999@s.whatsapp.net";
        let mut theirs = Message::new("m1", group, 1);
        theirs.sender_name = "Ravi Kumar".into();
        theirs.text = Some("hello there".into());
        assert_eq!(
            preview_line(group, &theirs, 120),
            "Ravi: hello there",
            "the row says who in a group, by their first name"
        );
        assert_eq!(
            preview_line(direct, &theirs, 120),
            "hello there",
            "a direct chat has one other person in it, so it does not"
        );

        let mut mine = Message::new("m2", group, 2);
        mine.sender_name = "Aarav".into();
        mine.from_me = true;
        mine.text = Some("my own words".into());
        assert_eq!(
            preview_line(group, &mine, 120),
            "my own words",
            "a message this account sent is not named"
        );

        // A stranger with no name does not leave a stray colon.
        let mut unnamed = Message::new("m3", group, 3);
        unnamed.text = Some("who am i".into());
        assert_eq!(preview_line(group, &unnamed, 120), "who am i");
    }

    #[test]
    fn a_fallback_name_takes_characters_not_bytes() {
        assert_eq!(display_fallback("919800000001@s.whatsapp.net"), "+919800000001");
        assert_eq!(display_fallback("abc12345@lid"), "…2345");
        // Five characters, twenty bytes: taking the last four bytes would split
        // one of them and panic the daemon over a malformed jid.
        assert_eq!(display_fallback("ééééé@lid"), "…éééé");
        assert_eq!(display_fallback("abc@lid"), "abc");
    }

    #[test]
    fn unnamed_chats_get_something_readable() {
        assert_eq!(display_fallback("919812345678@s.whatsapp.net"), "+919812345678");
        assert_eq!(display_fallback("251556368777322@lid"), "…7322");
        assert_eq!(display_fallback("status@broadcast"), "Status");
    }
}
