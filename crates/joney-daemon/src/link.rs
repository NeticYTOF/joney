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
    NewsletterKind,
    Account, AccountState, Ack, Chat, ChatKind, ChatPresenceState, Event, Media, MediaKind,
    MediaState, Message, MessageKind, PresenceState, Timestamp,
};
use joney_protocol::{BridgeConnState, NoticeLevel};

use crate::history::{self, Behind};
use crate::state::{Daemon, now_ms};

/// How one attempt to hold the bridge ended.
///
/// The distinction that matters is not the close code - the bridge's codes are
/// its own business and a clean close is what a restart looks like - but whether
/// the socket ever carried anything. A socket that opens and closes without one
/// event, twice in a row, is a session that will not work again; a socket that
/// served and then closed is a network or a restart.
#[derive(Debug, PartialEq, Eq)]
enum Cycle {
    /// The socket carried at least one event. Whether it then closed on its own
    /// or is still open does not matter here: a session that served is a session
    /// that works, and the next attempt is a network question, not a pairing one.
    Served,
    /// It connected and closed before a single event.
    ClosedWithoutEvents,
}

/// Run the link forever. This is a task, not a function: it never returns except
/// when the process is shutting down.
pub async fn run(daemon: Arc<Daemon>) {
    // Before the first connection, and beside it: index what was in the store before
    // the search index existed. One batch at a time, so the client keeps answering.
    tokio::spawn(backfill_search(daemon.clone()));
    // The other half of every "could not be saved here" notice: the write failed, the phone
    // has the truth, and this asks the bridge for it again.
    tokio::spawn(reconcile_loop(daemon.clone()));
    let mut backoff = 1u64;
    let mut refused = 0u32;
    loop {
        match connect_and_pump(daemon.clone()).await {
            Ok(Cycle::Served) => {
                backoff = 1;
                refused = 0;
            }
            Ok(Cycle::ClosedWithoutEvents) => {
                refused += 1;
                backoff = 1;
                // A device slot that exists and is not logged in, and a socket
                // that will not carry anything: the session is dead, and no
                // amount of retrying will pair it. Say so, and hold the retry at
                // the cap so this cannot turn into a once-a-second loop.
                let logged_in =
                    daemon.me().is_some_and(|a| a.state == AccountState::LoggedIn);
                if refused >= 2 && !logged_in {
                    daemon.emit(Event::BridgeState {
                        state: BridgeConnState::LoggedOut,
                        detail: Some(String::from(
                            "the bridge is up and will not keep a session for this device; pair again",
                        )),
                    });
                    backoff = 30;
                }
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

/// Build the search index over a store that predates it.
///
/// A store with nothing to do returns at once. Otherwise this walks the messages in
/// batches of five hundred, writing its place into `meta` after each one, so a daemon
/// that is killed mid-backfill resumes from where it stopped rather than starting
/// over. The person is told once when it starts and once when it finishes, because a
/// search that finds less than it should for a few minutes is worth one sentence.
/// Every twenty seconds, re-read the chats whose local copy is behind the phone.
async fn reconcile_loop(daemon: Arc<Daemon>) {
    loop {
        tokio::time::sleep(Duration::from_secs(20)).await;
        history::reconcile(&daemon).await;
    }
}

async fn backfill_search(daemon: Arc<Daemon>) {
    let Ok(Some(state)) = daemon.store.fts_state() else {
        return;
    };
    if state == "done" {
        return;
    }
    let mut from = state
        .strip_prefix("to:")
        .and_then(|n| n.parse::<i64>().ok())
        .unwrap_or(0);
    daemon.emit(Event::Notice {
        level: NoticeLevel::Info,
        text: String::from("indexing messages for search · results are incomplete until it finishes"),
    });
    loop {
        match daemon.store.index_batch(from, 500) {
            Ok(Some(last)) => {
                from = last;
                // Between batches the store is free, which is the whole point of
                // doing this in batches rather than in one pass at startup.
                tokio::task::yield_now().await;
            }
            Ok(None) => {
                let _ = daemon.store.set_fts_state("done");
                daemon.emit(Event::Notice {
                    level: NoticeLevel::Info,
                    text: String::from("search is indexed"),
                });
                return;
            }
            Err(err) => {
                tracing::warn!(error = %err, "the search backfill stopped; it will start again next time");
                return;
            }
        }
    }
}

async fn connect_and_pump(daemon: Arc<Daemon>) -> anyhow::Result<Cycle> {
    let client = daemon.bridge_client();

    // 1. Prove the bridge answers, and learn what it can do.
    let info = client.app_info().await?;
    daemon.set_bridge_status(|s| {
        s.reachable = true;
        s.version = info.version.clone();
        s.last_error = None;
    });

    // 2. Which slot are we? A bridge that has just been installed has none, and
    // a phone can only be linked to one that exists.
    if refresh_accounts(&daemon).await?.is_empty() {
        client.device_add(joney_bridge::DEFAULT_DEVICE).await?;
        refresh_accounts(&daemon).await?;
    }
    let Some(device) = daemon.active_device() else {
        anyhow::bail!("no device slot on the bridge");
    };
    speak_for(&daemon, &device);
    let client = daemon.bridge_client();

    // 3. Listen.
    let mut socket = joney_bridge::Socket::connect(client.config(), &device).await?;
    daemon.set_bridge_status(|s| s.ws_connected = true);
    tracing::info!(device = %device, "bridge socket connected");
    daemon.forget_history();

    // 4. The chat list, because events missed while we were away are not replayed.
    // It is read on every connect, not only when the account row already says
    // `LoggedIn`: a bridge that restarted with its account row empty is exactly
    // when the interface would be told `Ok` over a list nobody had fetched, and a
    // connected screen with nothing on it reads as lost chats rather than as a
    // connection. `Ok` is announced only once the rows are in the store, so a
    // screen that sees it knows its view is current rather than merely connected.
    if !settle(&daemon).await {
        let paired = daemon
            .me()
            .is_some_and(|a| a.state != AccountState::Disconnected || !a.jid.is_empty());
        if paired {
            anyhow::bail!("the chat list could not be read, so the interface would look connected and empty");
        }
    }
    daemon.emit(Event::BridgeState {
        state: BridgeConnState::Ok,
        detail: None,
    });

    // 5. Pump. Whether anything came through decides how this cycle is read when
    // it ends.
    let mut served = false;
    while let Some(event) = socket.next_event().await {
        served = true;
        apply(&daemon, event).await;
    }
    daemon.set_bridge_status(|s| {
        s.ws_connected = false;
        s.reconnects += 1;
    });
    Ok(if served {
        Cycle::Served
    } else {
        Cycle::ClosedWithoutEvents
    })
}

/// Point everything at one slot. Every row from here on belongs to its account:
/// switching accounts opens the other one's chats instead of mixing two people's.
fn speak_for(daemon: &Daemon, device: &str) {
    daemon.set_device(Some(device.to_string()));
    if let Some(account) = daemon.accounts().iter().find(|a| a.device_id == device) {
        daemon.store.set_account(&account.jid);
    }
}

/// Everything a linked account needs once: its chats, what was missed, its
/// labels, and being seen online if that was asked for.
///
/// Says whether the chat list landed, because that is the whole of what `Ok`
/// means to the interface: connected *and* current. The rest of it - labels,
/// presence - is not what the screen is made of and does not hold `Ok` back.
async fn settle(daemon: &Arc<Daemon>) -> bool {
    let landed = read_chats(daemon).await;
    let daemon = daemon.clone();
    tokio::spawn(async move {
        refresh_labels(&daemon).await;
        if daemon.config.read().is_ok_and(|c| c.client.presence) {
            let _ = daemon.bridge_client().send_presence(true).await;
        }
    });
    landed
}

/// The rows the interface draws. Three attempts, because a bridge that has just
/// restarted is briefly not ready to answer this, and because the alternative -
/// giving up and showing a connected screen with nothing on it - is the one
/// outcome that reads as "my chats are gone".
async fn read_chats(daemon: &Arc<Daemon>) -> bool {
    for attempt in 0..3u32 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(u64::from(attempt) * 2)).await;
        }
        match refresh_chats(daemon).await {
            Ok(behind) => {
                // The store is current as of this moment, and now says so. Nothing
                // reads it yet; the interface decides how to show it.
                let _ = daemon.store.mark_synced(now_ms());
                tokio::spawn(history::catch_up(daemon.clone(), behind));
                return true;
            }
            Err(err) => tracing::warn!(error = %err, attempt, "chat refresh failed"),
        }
    }
    false
}

/// A phone was just linked. It sends its history over the next minute or two and
/// the bridge does not say when it is done, so the list is read again as it grows.
async fn settle_in(daemon: Arc<Daemon>) {
    for wait in [1, 4, 10, 20, 40, 80] {
        tokio::time::sleep(Duration::from_secs(wait)).await;
        settle(&daemon).await;
    }
}

/// The labels that can be put on a chat. WhatsApp keeps its own lists (unread,
/// groups, favourites) among them, and those cannot.
pub async fn refresh_labels(daemon: &Daemon) {
    let Ok(labels) = daemon.bridge_client().labels().await else { return };
    let labels: Vec<joney_protocol::Label> = labels
        .into_iter()
        .filter(|l| matches!(l.kind.as_str(), "" | "NONE" | "CUSTOM" | "PREDEFINED"))
        .map(|l| joney_protocol::Label {
            id: l.id,
            name: l.name,
            color: l.color.map(|c| c.to_string()),
        })
        .collect();
    if let Err(err) = daemon.store.replace_labels(&labels) {
        // The event below tells the interface the label set changed. If the store did not take
        // it, the panel shows labels the next start will not have, so it says so.
        tracing::warn!(error = %err, "the label set could not be stored");
        daemon.emit(Event::Notice {
            level: NoticeLevel::Warn,
            text: "the labels changed on your phone but could not be saved here".into(),
        });
    }
    daemon.emit(Event::LabelChanged { labels });
}

/// A JID without the `:12` that says which of a person's devices it is.
fn bare(jid: &str) -> String {
    match jid.split_once('@') {
        Some((user, host)) => format!("{}@{host}", user.split(':').next().unwrap_or(user)),
        None => jid.to_string(),
    }
}

/// Ask the bridge for its slots and keep the local list in step.
pub async fn refresh_accounts(daemon: &Arc<Daemon>) -> anyhow::Result<Vec<Account>> {
    let client = daemon.bridge_client();
    let devices = client.devices().await?;
    let mut out = Vec::with_capacity(devices.len());
    for d in devices {
        let status = client.device_status(&d.id).await.ok();
        out.push(Account {
            device_id: d.id.clone(),
            jid: bare(
                status
                    .as_ref()
                    .map(|s| s.jid.as_str())
                    .filter(|j| !j.is_empty())
                    .unwrap_or(&d.jid),
            ),
            phone: d.phone_number.clone(),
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
///
/// Says which chats have messages that are not here, so somebody can get them.
pub async fn refresh_chats(daemon: &Arc<Daemon>) -> anyhow::Result<Vec<Behind>> {
    let client = daemon.bridge_client();
    let page_size = daemon
        .config
        .read()
        .map(|c| c.client.chats_page)
        .unwrap_or(200)
        .clamp(1, 100);
    let mut offset = 0u32;
    let mut behind = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    loop {
        let page = client.chats(None, None, None, page_size, offset, true).await?;
        if page.data.is_empty() {
            break;
        }
        for wire in &page.data {
            // A chat with no address is not a chat: it cannot be opened, replied to or found again,
            // and stored it becomes a row in the list that nothing can ever act on. A bridge that
            // has lost a field, or renamed one, is exactly how this arrives.
            if wire.jid.trim().is_empty() {
                tracing::warn!(
                    name = %wire.name,
                    "the bridge listed a chat with no jid; leaving it out"
                );
                continue;
            }
            seen.push(wire.jid.clone());
            let chat = chat_from_wire(wire);
            let before = daemon.store.chat(&chat.jid).ok().flatten();
            let materially_different = match &before {
                None => true,
                Some(old) => {
                    old.name != chat.name
                        || old.last_message_at != chat.last_message_at
                        || old.archived != chat.archived
                        || old.ephemeral_secs != chat.ephemeral_secs
                        || old.labels != chat.labels
                }
            };
            // A refresh must not invent local state: pinned, muted, drafts and
            // the read watermark are joney's, and the bridge has no opinion.
            let mut merged = chat.clone();
            if let Some(old) = &before {
                merged.pinned = old.pinned;
                merged.muted_until = old.muted_until;
                merged.draft = old.draft.clone();
                merged.last_read_at = old.last_read_at;
                merged.unread = old.unread;
                merged.unread_count = old.unread_count;
                merged.preview = old.preview.clone();
                merged.preview_kind = old.preview_kind;
            }
            daemon.store.upsert_chat(&merged)?;
            if materially_different {
                daemon.emit(Event::ChatUpsert { chat: merged });
            }
            let newest = daemon.store.span(&wire.jid)?.map(|(_, newest)| newest);
            if newest.is_none_or(|n| n < chat.last_message_at) {
                behind.push(Behind { jid: wire.jid.clone(), newest });
            }
        }
        offset += page.data.len() as u32;
        if page.data.len() < page_size as usize || offset as i64 >= page.pagination.total {
            break;
        }
    }
    // A chat the bridge no longer lists has been removed on the phone, and a row
    // that opens onto nothing is worse than no row. But a bridge that was set up
    // again from scratch lists hardly anything, and that must not take years of
    // messages with it: a few gone is somebody tidying up, many is not.
    let stored = [false, true].map(|archived| daemon.store.chats(archived).unwrap_or_default()).concat();
    let gone: Vec<&Chat> = stored.iter().filter(|c| !seen.contains(&c.jid)).collect();
    if !seen.is_empty() && gone.len() <= 5 {
        for chat in gone {
            if let Err(err) = daemon.store.remove_chat(&chat.jid) {
                // The row is still on disk, so the next ChatsList brings it back
                // after the interface has removed it. Said rather than left to be
                // discovered as a chat that will not stay gone.
                tracing::warn!(error = %err, chat = %chat.jid, "a removed chat could not be removed from the store");
            }
            daemon.emit(Event::ChatRemoved { jid: chat.jid.clone() });
        }
    } else if !gone.is_empty() {
        tracing::warn!(missing = gone.len(), "the bridge lists far fewer chats than are here; keeping them");
    }
    Ok(behind)
}

fn chat_from_wire(wire: &joney_bridge::models::WireChat) -> Chat {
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
    } else if user.len() > 4 {
        format!("…{}", &user[user.len() - 4..])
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
                daemon.emit(Event::MessageRevoked { id: message_id, chat_jid });
            }
        }
        BridgeEvent::Deleted {
            chat_jid,
            message_id,
            ..
        } => {
            if daemon.store.delete_message(&message_id).is_ok() {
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
                "read" | "read-self" => Ack::Read,
                "played" => Ack::Played,
                _ => return,
            };
            // The same event says two things: somebody read what I wrote, or I
            // read what they wrote, on my phone.
            let me = daemon.me().map(|a| a.jid).unwrap_or_default();
            let mine = ack.receipt_type == "read-self"
                || (!me.is_empty() && bare(&ack.from) == me)
                || ack.ids.iter().any(|id| daemon.store.message(id).ok().flatten().is_some_and(|m| !m.from_me));
            if mine {
                if kind == Ack::Read {
                    read_elsewhere(daemon, &ack.chat_id, &ack.ids);
                }
            } else if daemon.store.set_ack(&ack.ids, kind).is_ok() {
                daemon.emit(Event::Receipt {
                    message_ids: ack.ids,
                    chat_jid: ack.chat_id,
                    kind,
                    from_jid: ack.from,
                });
            }
        }
        BridgeEvent::ChatPresence(p) => {
            let state = match p.state.as_str() {
                "composing" if p.media == "audio" => ChatPresenceState::Recording,
                "composing" => ChatPresenceState::Typing,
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
                "join" => added = g.jids,
                "leave" => removed = g.jids,
                "promote" => promoted = g.jids,
                "demote" => demoted = g.jids,
                _ => {}
            }
            daemon.emit(Event::GroupParticipantsChanged {
                group_jid: g.chat_id,
                added,
                removed,
                promoted,
                demoted,
            });
        }
        BridgeEvent::GroupInfo(g) => {
            if let (Some(name), Ok(Some(mut chat))) = (g.name, daemon.store.chat(&g.chat_id)) {
                chat.name = name;
                match daemon.store.upsert_chat(&chat) {
                    Ok(()) => daemon.emit(Event::ChatUpsert { chat }),
                    Err(err) => {
                        // not a chat to draw with a name the next start will not have.
                        tracing::warn!(error = %err, chat = %chat.jid, "a renamed group could not be stored");
                        daemon.emit(Event::Notice {
                            level: NoticeLevel::Warn,
                            text: format!("a group rename could not be stored: {err}"),
                        });
                    }
                }
            }
            daemon.emit(Event::GroupInfoChanged {
                group_jid: g.chat_id,
                fields: g.changes,
            });
        }
        BridgeEvent::LabelEdit => refresh_labels(daemon).await,
        BridgeEvent::LabelAssociation { chat_jid, label_id, on } => {
            if let Ok(Some(mut chat)) = daemon.store.chat(&chat_jid) {
                chat.labels.retain(|l| *l != label_id);
                if on {
                    chat.labels.push(label_id);
                }
                match daemon.store.upsert_chat(&chat) {
                    Ok(()) => daemon.emit(Event::ChatUpsert { chat }),
                    Err(err) => {
                        // The same: the panel would show a label set the next start does not have.
                        tracing::warn!(error = %err, chat = %chat.jid, "a label change could not be stored");
                        daemon.emit(Event::Notice {
                            level: NoticeLevel::Warn,
                            text: format!("a label change could not be stored: {err}"),
                        });
                    }
                }
            }
        }
        // Four channel events from the bridge, one event to the interface, and the
        // kind says which of the four it was: "a new post" reads differently from
        // "muted", and the payload the bridge gives is only ever the jid.
        BridgeEvent::NewsletterMessage { id } => newsletter(daemon, id, NewsletterKind::Message),
        BridgeEvent::NewsletterJoined { id } => newsletter(daemon, id, NewsletterKind::Joined),
        BridgeEvent::NewsletterLeft { id } => newsletter(daemon, id, NewsletterKind::Left),
        BridgeEvent::NewsletterMute { id } => newsletter(daemon, id, NewsletterKind::Mute),
        BridgeEvent::CallOffer(c) => {
            daemon.emit(Event::CallOffer {
                call_id: c.call_id,
                from_jid: c.from,
                group_jid: c.group_jid,
            });
        }
        BridgeEvent::CallAccept(c) => call_state(daemon, c.call_id, "accepted".into()),
        BridgeEvent::CallReject(c) => call_state(daemon, c.call_id, "rejected".into()),
        BridgeEvent::CallTerminate(c) => {
            call_state(daemon, c.call_id, c.reason.unwrap_or_else(|| "ended".into()))
        }
        BridgeEvent::Device { kind, payload } => apply_device(daemon, &kind, payload).await,
        BridgeEvent::GroupJoined { .. } => refresh_soon(daemon),
        BridgeEvent::Unhandled { event, .. } => {
            // `info`, not `debug`: the log file runs at `info` and this is the one line
            // that says a new kind of bridge event arrived, which is the first thing worth
            // knowing when something the phone did never shows up here.
            tracing::info!(event = %event, "bridge event with no handler yet");
        }
    }
}

/// One channel event, whatever the bridge called it.
fn newsletter(daemon: &Daemon, jid: String, kind: NewsletterKind) {
    daemon.emit(Event::NewsletterUpdate { jid, kind });
}

fn call_state(daemon: &Daemon, call_id: String, state: String) {
    daemon.emit(Event::CallState { call_id, state });
}

/// Read the chat list again beside everything else: something is in it that
/// joney has no name for yet.
fn refresh_soon(daemon: &Arc<Daemon>) {
    let daemon = daemon.clone();
    tokio::spawn(async move {
        if let Ok(behind) = refresh_chats(&daemon).await {
            history::catch_up(daemon, behind).await;
        }
    });
}

/// These were read on the phone, so they are not unread here either.
fn read_elsewhere(daemon: &Daemon, jid: &str, ids: &[String]) {
    let known = ids.iter().filter_map(|id| daemon.store.message(id).ok().flatten()).map(|m| m.ts);
    let Ok(Some(chat)) = daemon.store.chat(jid) else { return };
    let read = known.max().unwrap_or_else(now_ms).max(chat.last_read_at.unwrap_or(0));
    // never more than there were: the store also holds messages from before
    // anybody was counting
    let left = daemon.store.incoming_since(jid, read, 999).map_or(0, |m| m.len() as u32);
    let left = left.min(chat.unread_count.unwrap_or(0));
    if let Err(err) = daemon
        .store
        .set_chat_flags(jid, None, None, None, Some(left > 0), Some(Some(left)), Some(read))
    {
        // The event below says the badge is gone. If the write failed, a reload brings
        // it back and the person reads that as the read not having happened.
        tracing::warn!(error = %err, chat = %jid, "a read watermark could not be stored");
    }
    daemon.emit(Event::ChatFlagChanged {
        jid: jid.to_string(),
        archived: None,
        pinned: None,
        muted_until: None,
        unread: Some(left > 0),
        unread_count: Some(Some(left)),
    });
}

/// What happened to the account itself.
async fn apply_device(daemon: &Arc<Daemon>, kind: &str, p: joney_bridge::models::DevicePayload) {
    let why = p.reason.map(|r| format!(": {r}")).unwrap_or_default();
    let state = match kind {
        "device.paired" | "device.connected" => AccountState::LoggedIn,
        "device.disconnected" | "device.logged_out" | "device.temporary_ban" => AccountState::Disconnected,
        "device.reachout_timelock" => {
            // sent again when it is over
            if p.is_active != Some(false) {
                daemon.emit(Event::Notice {
                    level: NoticeLevel::Warn,
                    text: "WhatsApp is not letting this account start new chats for a while · it usually lifts on its own".into(),
                });
            }
            return;
        }
        _ => return,
    };
    let known = daemon.accounts().into_iter().find(|a| a.device_id == p.device_id);
    let was = known.as_ref().map(|a| (a.state, a.jid.clone()));
    let mut account = known.unwrap_or(Account {
        device_id: p.device_id.clone(),
        jid: String::new(),
        phone: String::new(),
        display_name: String::new(),
        state,
        is_business: false,
    });
    account.state = state;
    if !p.jid.is_empty() {
        account.jid = bare(&p.jid);
        account.phone = joney_bridge::phone_of(&account.jid).to_string();
    }
    let fresh = was != Some((state, account.jid.clone()));
    daemon.update_account(account.clone());
    daemon.emit(Event::AccountState { account });
    match kind {
        "device.paired" => {
            speak_for(daemon, &p.device_id);
            daemon.forget_history();
            tokio::spawn(settle_in(daemon.clone()));
        }
        // whatever arrived while the bridge itself was cut off
        "device.connected" if fresh => {
            settle(daemon).await;
        }
        "device.logged_out" => daemon.emit(Event::BridgeState {
            state: BridgeConnState::LoggedOut,
            detail: Some(format!("this account was logged out{why}")),
        }),
        "device.temporary_ban" => daemon.emit(Event::Notice {
            level: NoticeLevel::Error,
            text: format!("WhatsApp has banned this account for a while{why} · waiting it out is the only thing that lifts it"),
        }),
        _ => {}
    }
}

/// A vote, or a change to the choices. Both arrive as messages and neither is
/// one: they change a poll that is already on the screen.
fn apply_poll(daemon: &Daemon, p: &joney_bridge::models::MessagePayload, poll: &serde_json::Value) {
    let Some(id) = poll["poll_id"].as_str() else { return };
    let strings = |v: &serde_json::Value| -> Option<Vec<String>> {
        v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
    };
    let changed = if poll["type"] == "vote" {
        // left out when the vote could not be read, which is not an empty vote
        let Some(picks) = strings(&poll["selected_options"]) else { return };
        if poll["resolution_status"] == "definition_missing" {
            return;
        }
        daemon.store.vote(id, &p.from, p.is_from_me, &picks)
    } else {
        let names = parse_poll(poll.clone()).map(|p| p.options.into_iter().map(|o| o.name).collect::<Vec<_>>());
        let Some(names) = names else { return };
        daemon.store.set_poll_options(id, &names)
    };
    if let Ok(Some(message)) = changed {
        poll_changed(daemon, message);
    }
}

pub fn poll_changed(daemon: &Daemon, message: Message) {
    if let Some(poll) = message.poll {
        daemon.emit(Event::PollChanged {
            message_id: message.id,
            chat_jid: message.chat_jid,
            poll,
        });
    }
}

async fn apply_message(daemon: &Arc<Daemon>, p: joney_bridge::models::MessagePayload) {
    let ts = joney_bridge::events::parse_ts(&p.timestamp).unwrap_or_else(now_ms);
    // A message with no id cannot be kept as itself. The store keys a message on its id, so every
    // one of these lands on the same row and each overwrites the last, and the duplicate filter
    // below would call the second one a repeat of the first - so a bridge that loses the id field
    // turns a conversation into its last line, silently. Better said than eaten.
    if p.id.trim().is_empty() {
        tracing::warn!(ts = %ts, "a message arrived with no id; leaving it out");
        return;
    }
    // The bridge can deliver the same message twice; the second one would look
    // like the person said it again.
    if !daemon.first_sight(format!("message:{}:{}", p.id, ts)) {
        return;
    }

    if let Some(poll) = p.poll.as_ref().filter(|poll| poll["type"].as_str().is_some_and(|t| t != "creation")) {
        return apply_poll(daemon, &p, poll);
    }

    let mut message = message_from_payload(&p, ts);
    if message.kind == MessageKind::Text && message.text.is_none() {
        // An order or a list is a message joney has no picture of, and it says
        // so. An album heading or a stray key exchange is not a message.
        let odd = |(key, v): (&String, &serde_json::Value)| {
            v.is_object() && !matches!(key.as_str(), "album" | "conversion" | "referral" | "raw")
        };
        if !p.rest.iter().any(odd) {
            return;
        }
        message.text = Some("This message can't be shown here. Open it on your phone.".into());
    }
    if message.sender_name.is_empty() {
        message.sender_name = display_fallback(&message.sender_jid);
    }

    // The chat row has to exist before the message can point at it.
    if daemon.store.chat(&message.chat_jid).ok().flatten().is_none() {
        let chat = Chat {
            jid: message.chat_jid.clone(),
            kind: ChatKind::of_jid(&message.chat_jid),
            // in a group, or when it was me who wrote, the sender is not the chat
            name: if ChatKind::of_jid(&message.chat_jid) != ChatKind::Dm || message.from_me {
                refresh_soon(daemon);
                display_fallback(&message.chat_jid)
            } else {
                message.sender_name.clone()
            },
            last_message_at: ts,
            ..Default::default()
        };
        match daemon.store.upsert_chat(&chat) {
            Ok(()) => daemon.emit(Event::ChatUpsert { chat }),
            Err(err) => {
                // Same shape as the conversation arm in session_link: a chat the store did not take is
                tracing::warn!(error = %err, chat = %chat.jid, "a chat row could not be stored");
                daemon.emit(Event::Notice {
                    level: NoticeLevel::Warn,
                    text: format!("a conversation could not be stored: {err}"),
                });
            }
        }
    }

    // `false` is a message that is here already, from the list or from sending it.
    // An error is not that: the message is here, the store would not take it, and
    // nothing else will ever say so. It is still shown, because showing it is the
    // half that works.
    match daemon.store.upsert_message(&message) {
        Ok(true) => {}
        Ok(false) => return,
        Err(err) => {
            tracing::warn!(error = %err, chat = %message.chat_jid, "an incoming message could not be stored");
            daemon.emit(Event::Notice {
                level: NoticeLevel::Warn,
                text: format!("a message could not be stored · {err}"),
            });
        }
    }

    // Preview and unread: the two things the bridge will not compute for us.
    let preview_chars = daemon.preview_chars();
    let preview = preview_for(&message, preview_chars);
    let chat_before = daemon.store.chat(&message.chat_jid).ok().flatten();
    if let Err(err) = daemon.store.set_chat_preview(
        &message.chat_jid,
        &preview,
        preview_kind_of(&message),
        message.ts,
    ) {
        // The chat list draws this preview. Dropped, a failed write left the list showing the
        // message before this one with nothing said about it.
        tracing::warn!(error = %err, chat = %message.chat_jid, "a preview could not be stored");
    }

    if !message.from_me
        && let Some(chat) = &chat_before
        && chat.last_read_at.unwrap_or(0) < message.ts
    {
        let count = chat.unread_count.unwrap_or(0) + 1;
        // The count is read before the write and was announced after it, whatever the write did:
        // a number on screen that the store does not have, gone on the next start. It is only
        // announced when it landed.
        match daemon.store.set_chat_flags(
            &message.chat_jid,
            None,
            None,
            None,
            Some(true),
            Some(Some(count)),
            None,
        ) {
            Ok(()) => daemon.emit(Event::ChatFlagChanged {
                jid: message.chat_jid.clone(),
                archived: None,
                pinned: None,
                muted_until: None,
                unread: Some(true),
                unread_count: Some(Some(count)),
            }),
            Err(err) => {
                tracing::warn!(error = %err, chat = %message.chat_jid, "an unread count could not be stored");
                daemon.emit(Event::Notice {
                    level: NoticeLevel::Warn,
                    text: "a message arrived but its unread count could not be saved".into(),
                });
            }
        }
    }

    if let Some(chat) = daemon.store.chat(&message.chat_jid).ok().flatten() {
        daemon.emit(Event::ChatUpsert { chat });
    }
    daemon.emit(Event::MessageNew {
        message: message.clone(),
    });
}

/// The media half of a message kind, for the row's `Media`. `None` for a kind with no file behind
/// it, which is what keeps a text or a poll from carrying an empty media row.
fn media_kind_of(kind: MessageKind) -> Option<MediaKind> {
    match kind {
        MessageKind::Image => Some(MediaKind::Image),
        MessageKind::Video => Some(MediaKind::Video),
        MessageKind::Gif => Some(MediaKind::Gif),
        MessageKind::Audio => Some(MediaKind::Audio),
        MessageKind::Voice => Some(MediaKind::Voice),
        MessageKind::Document => Some(MediaKind::Document),
        MessageKind::Sticker => Some(MediaKind::Sticker),
        _ => None,
    }
}

/// A bridge message payload, as the daemon's row.
pub fn message_from_payload(p: &joney_bridge::models::MessagePayload, ts: Timestamp) -> Message {
    let info = p.media_info.clone().unwrap_or_default();
    // The five fields below are what the bridge's own documentation suggests it sends, and it
    // sends none of them: `ExtractMediaMetadata` puts only file metadata in `media_info`, and no
    // payload carries an `image`, `audio`, `sticker`, `video` or `document` key. See
    // `docs/bridge-review.md`. The fields are kept because a host that does send them is believed
    // over a guess, and the mime type - which is sent - decides the kind when they are absent.
    let media_kind = if p.image.is_some() {
        Some(MediaKind::Image)
    } else if p.video.is_some() || p.video_note.is_some() {
        Some(if info.gif_playback == Some(true) { MediaKind::Gif } else { MediaKind::Video })
    } else if p.audio.is_some() {
        Some(if info.ptt == Some(true) { MediaKind::Voice } else { MediaKind::Audio })
    } else if p.document.is_some() {
        Some(MediaKind::Document)
    } else if p.sticker.is_some() {
        Some(MediaKind::Sticker)
    } else {
        None
    };

    let kind = match media_kind {
        Some(MediaKind::Image) => MessageKind::Image,
        Some(MediaKind::Video) => MessageKind::Video,
        Some(MediaKind::Gif) => MessageKind::Gif,
        Some(MediaKind::Audio) => MessageKind::Audio,
        Some(MediaKind::Voice) => MessageKind::Voice,
        Some(MediaKind::Document) => MessageKind::Document,
        Some(MediaKind::Sticker) => MessageKind::Sticker,
        None => {
            // The live payload carries no kind of its own; the mime type is the only thing that
            // says what it is, and the same function answers the refetched row (protocol's
            // `kind_of_message`), so the two cannot disagree.
            if let Some(kind) = joney_protocol::kind_of_message(
                None,
                info.mime_type.as_deref(),
                info.ptt,
                info.gif_playback,
            ) {
                kind
            } else if p.poll.is_some() {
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

    // The media row follows the same decision the kind did. It used to be built from the legacy
    // keys alone, so a live payload - which sets none of them - got the right kind and no media
    // row at all: no file name, no duration, and nothing for a download to fill in.
    let media_kind = media_kind.or_else(|| media_kind_of(kind));

    let named = p.document.as_ref().and_then(|d| d["filename"].as_str());
    let media = media_kind.map(|kind| Media {
        kind,
        mime: info.mime_type.unwrap_or_default(),
        filename: info.file_name.or_else(|| named.map(str::to_string)),
        bytes: info.file_length.unwrap_or(0),
        width: info.width,
        height: info.height,
        seconds: info.seconds,
        state: MediaState::Remote,
        local_path: None,
        thumb: None,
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
        forwarded: p.forwarding_score.unwrap_or(0).max((p.forwarded == Some(true)) as i32),
        view_once: p.view_once.unwrap_or(false),
        expires_at: p.expiration.filter(|e| *e > 0).map(|e| ts + e * 1000),
        ack: Ack::Sent,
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
pub fn preview_kind_of(m: &Message) -> Option<joney_protocol::PreviewKind> {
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

/// The one-line summary a chat row shows. Documents and stickers get a word,
/// because their "text" is a filename and the row is not the place for it.
pub fn preview_for(m: &Message, max: usize) -> String {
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
        MessageKind::Voice => {
            let secs = m.media.as_ref().and_then(|x| x.seconds).unwrap_or(0);
            format!("voice note {}:{:02}", secs / 60, secs % 60)
        }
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
        max_answers: raw.get("selectable_options_count").and_then(|v| v.as_u64()).unwrap_or(1) as u32,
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
        live: raw.get("is_live").and_then(|v| v.as_bool()).unwrap_or(false),
    })
}

fn parse_contacts(raw: serde_json::Value) -> Option<Vec<joney_protocol::ContactCard>> {
    let one = |v: &serde_json::Value| joney_protocol::ContactCard {
        name: v
            .get("display_name")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string(),
        phone: v.get("phone_number").and_then(|x| x.as_str()).map(str::to_string),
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
        // What the bridge actually sends: `media_info` and no `audio` key (`docs/bridge-review.md`,
        // chunk 4). The legacy key is what let this test pass while the live path dropped the row.
        let mut p = payload();
        p.body = String::new();
        p.media_info = Some(joney_bridge::models::MediaInfo {
            mime_type: Some("audio/ogg".into()),
            ptt: Some(true),
            seconds: Some(12),
            ..Default::default()
        });
        let m = message_from_payload(&p, 1000);
        assert_eq!(m.kind, MessageKind::Voice);
        let media = m.media.expect("a voice note with no media row has nothing to play");
        assert_eq!(media.seconds, Some(12));
        assert_eq!(media.mime, "audio/ogg");
        assert!(m.text.is_none());
    }

    #[test]
    fn a_document_keeps_its_name() {
        // The name arrives in `media_info.file_name`, not in a `document` key, and the caption
        // stays the message's own text.
        let mut p = payload();
        p.media_info = Some(joney_bridge::models::MediaInfo {
            mime_type: Some("application/pdf".into()),
            file_name: Some("report.pdf".into()),
            ..Default::default()
        });
        let m = message_from_payload(&p, 1000);
        assert_eq!(m.kind, MessageKind::Document);
        assert_eq!(m.media.unwrap().filename.as_deref(), Some("report.pdf"));
        assert_eq!(m.text.as_deref(), Some("hello"), "the caption");
    }

    #[test]
    fn a_shared_contact_has_a_name_and_a_number() {
        let mut p = payload();
        p.contact = Some(serde_json::json!({"display_name": "3Care", "phone_number": "+62 132"}));
        let card = &message_from_payload(&p, 1000).contacts.unwrap()[0];
        assert_eq!((card.name.as_str(), card.phone.as_deref()), ("3Care", Some("+62 132")));
    }

    #[test]
    fn jids_lose_their_device() {
        assert_eq!(bare("9198:12@s.whatsapp.net"), "9198@s.whatsapp.net");
        assert_eq!(bare("9198@s.whatsapp.net"), "9198@s.whatsapp.net");
        assert_eq!(bare(""), "");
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
    fn unnamed_chats_get_something_readable() {
        assert_eq!(display_fallback("919812345678@s.whatsapp.net"), "+919812345678");
        assert_eq!(display_fallback("251556368777322@lid"), "…7322");
        assert_eq!(display_fallback("status@broadcast"), "Status");
    }
}

