//! Getting messages out of the bridge's own store and into joney's.
//!
//! There are three reasons to go and look, and nothing here looks for a fourth:
//!
//! - **the line was down.** The bridge does not replay events, so whatever was
//!   said in the meantime is only in its store. [`catch_up`] walks back from
//!   the newest message until it meets one that is already here.
//! - **a chat was opened** that joney has seen little of. [`open`] gets the
//!   newest page.
//! - **somebody scrolled up** past what is here. [`older`] gets the page before,
//!   and [`ask_phone`] asks the phone when the bridge has no more either.

use std::sync::Arc;
use std::time::Duration;

use joney_bridge::BridgeError;
use joney_bridge::models::WireMessage;
use joney_protocol::{Event, Message, NoticeLevel, Timestamp};

use crate::commands::wire_to_message;
use crate::link::{preview_for, preview_kind_of};
use crate::state::Daemon;

/// The most the bridge gives in one go.
const PAGE: u32 = 100;
/// How far back a gap is followed. Past this somebody was away for a thousand
/// messages, and scrolling up gets the rest.
const PAGES: u32 = 10;
/// How many chats that have never been opened get a preview line.
const PREVIEWS: usize = 60;

/// A chat the bridge knows more about than joney does.
pub struct Behind {
    pub jid: String,
    /// The newest message here when the line came back. It has to be read before
    /// anything new arrives, or the first new message would look like the end of
    /// the gap.
    pub newest: Option<Timestamp>,
}

/// Store a page, and say which of it was new and how much would not go in.
///
/// A row that will not store is not a message that was never said: it is the store
/// failing, and dropping it quietly is how a chat comes to look like nothing was
/// said while the bridge keeps answering. The count is returned rather than
/// announced here so one page is one sentence instead of one per row.
fn take_in(daemon: &Daemon, page: &[WireMessage]) -> (Vec<Message>, usize) {
    let mut fresh = Vec::new();
    let mut lost = 0usize;
    for message in page.iter().map(wire_to_message) {
        match daemon.store.upsert_message(&message) {
            Ok(true) => fresh.push(message),
            Ok(false) => {}
            Err(err) => {
                lost += 1;
                tracing::warn!(error = %err, chat = %message.chat_jid, "a message could not be stored");
            }
        }
    }
    (fresh, lost)
}

/// Say that rows would not go in, once for the page rather than once per row.
fn say_lost(daemon: &Daemon, lost: usize) {
    if lost == 0 {
        return;
    }
    daemon.emit(Event::Notice {
        level: NoticeLevel::Warn,
        text: format!("{lost} messages could not be stored · the local store may be full"),
    });
}

/// The newest messages of a chat, back to `newest` if there is one, or a single
/// page of `limit` if there is not.
/// The rows are returned whether or not a later page failed: they are in the store
/// either way, and a caller that drops them on the error leaves the interface
/// believing a chat is empty while the store has the messages.
async fn newest(
    daemon: &Daemon,
    jid: &str,
    newest: Option<Timestamp>,
    limit: u32,
) -> (Vec<Message>, Result<(), BridgeError>) {
    let client = daemon.bridge_client();
    let size = if newest.is_some() { PAGE } else { limit.clamp(1, PAGE) };
    let mut fresh = Vec::new();
    let mut lost = 0usize;
    for n in 0..PAGES {
        let page = match client.messages(jid, size, n * size, None, None).await {
            Ok(page) => page,
            Err(err) => {
                say_lost(daemon, lost);
                return (fresh, Err(err));
            }
        };
        let oldest = page.data.iter().map(|w| wire_to_message(w).ts).min();
        let (mut stored, missed) = take_in(daemon, &page.data);
        fresh.append(&mut stored);
        lost += missed;
        // An empty page says the bridge has nothing right now, which is also what a
        // bridge that has just restarted says; only a short page is evidence that
        // the chat has no more. Marking the chat exhausted on an empty answer hid
        // the rest of a history for the life of the process, because nothing clears
        // the mark except asking the phone.
        if page.data.is_empty() {
            break;
        }
        if newest.is_none() && fresh.len() >= limit as usize {
            // Enough for what was asked: a preview wants one line.
            break;
        }
        if (page.data.len() as u32) < size {
            daemon.mark_exhausted(jid, true);
            break;
        }
        if newest.is_none_or(|known| oldest.is_none_or(|o| o <= known)) {
            break;
        }
    }
    say_lost(daemon, lost);
    (fresh, Ok(()))
}

/// Fill in what was missed. Runs beside everything else and never fails loudly:
/// a chat that could not be read is read when it is opened.
pub async fn catch_up(daemon: Arc<Daemon>, behind: Vec<Behind>) {
    let slots = Arc::new(tokio::sync::Semaphore::new(4));
    let mut work = tokio::task::JoinSet::new();
    let mut previews = 0;
    for chat in behind {
        if chat.newest.is_none() {
            previews += 1;
            if previews > PREVIEWS {
                continue;
            }
        }
        let (daemon, slots) = (daemon.clone(), slots.clone());
        work.spawn(async move {
            let _slot = slots.acquire_owned().await;
            let (fresh, outcome) = newest(&daemon, &chat.jid, chat.newest, 1).await;
            // What did land is said even when a later page failed, because those
            // rows are in the store and a chat that grows without the interface
            // hearing about it is the state this file exists to prevent.
            landed(&daemon, &chat.jid, &fresh, chat.newest);
            if let Err(err) = outcome {
                tracing::warn!(error = %err, chat = %chat.jid, "could not catch up");
            }
        });
    }
    while work.join_next().await.is_some() {}
}

/// Bring a chat's row up to date with messages that just arrived in bulk, and
/// tell the UI.
fn landed(daemon: &Daemon, jid: &str, fresh: &[Message], since: Option<Timestamp>) {
    if fresh.is_empty() {
        return;
    }
    if let Ok((page, _)) = daemon.store.messages(jid, None, 1)
        && let Some(last) = page.first()
    {
        let text = preview_for(last, daemon.preview_chars());
        let _ = daemon.store.set_chat_preview(jid, &text, preview_kind_of(last), last.ts);
    }
    let Some(chat) = daemon.store.chat(jid).ok().flatten() else { return };
    let read = chat.last_read_at.unwrap_or(0);
    // On the very first look nobody can say what has been read and what has not,
    // and a page can reach back past the gap to messages that are only new here.
    let unread = since.map_or(0, |since| {
        let missed = |m: &&Message| !m.from_me && m.ts > read && m.ts >= since;
        fresh.iter().filter(missed).count() as u32
    });
    if unread > 0 {
        let count = chat.unread_count.unwrap_or(0) + unread;
        if let Err(err) = daemon
            .store
            .set_chat_flags(jid, None, None, None, Some(true), Some(Some(count)), None)
        {
            // The chat row is read back a few lines down and pushed to the screen,
            // so a failed write here shows the old count rather than this one.
            tracing::warn!(error = %err, chat = %jid, "an unread count could not be stored");
        }
    }
    if let Some(chat) = daemon.store.chat(jid).ok().flatten() {
        daemon.emit(Event::ChatUpsert { chat });
    }
    daemon.emit(Event::Backlog {
        chat_jid: jid.to_string(),
        count: fresh.len() as u32,
    });
}

/// Re-read the chats whose local copy is behind the phone, one page each.
///
/// This is the other half of every "could not be saved here" notice: the write failed, the phone
/// has the truth, and this asks the bridge for it again. A chat that cannot be read is logged and
/// dropped from the set rather than retried in a loop - the next failed write marks it again, and a
/// bridge that is down should not become a spin.
pub async fn reconcile(daemon: &Arc<Daemon>) {
    for jid in daemon.take_refetch() {
        if let Err(err) = open(daemon, &jid, PAGE).await {
            tracing::warn!(error = %err, chat = %jid, "a chat could not be re-read after a failed write");
        }
    }
}

/// The newest page of a chat somebody just opened.
pub async fn open(daemon: &Daemon, jid: &str, limit: u32) -> Result<(), BridgeError> {
    let (fresh, outcome) = newest(daemon, jid, None, limit).await;
    // A chat that was opened gets drawn from whatever arrived, and the failure is
    // reported after that rather than instead of it.
    landed(daemon, jid, &fresh, None);
    outcome
}

/// The page before the oldest message here. Says how many were new; none means
/// the bridge has nothing older.
pub async fn older(daemon: &Daemon, jid: &str, limit: u32) -> Result<u32, BridgeError> {
    let Some((oldest, _)) = daemon.store.span(jid).ok().flatten() else {
        let (fresh, outcome) = newest(daemon, jid, None, limit).await;
        outcome?;
        return Ok(fresh.len() as u32);
    };
    let client = daemon.bridge_client();
    let size = limit.clamp(20, PAGE);
    // The bridge keeps whole seconds and includes the one it is asked about, so
    // the page starts with messages that are here already.
    // `saturating_add`, because `oldest` is a number out of the store: a row whose timestamp is the
    // largest an i64 holds would panic a debug build on the way to asking for a page, and a store
    // that has been edited or a bridge that once sent nonsense is enough to put one there.
    let until = chrono::DateTime::from_timestamp_millis(oldest.saturating_add(999))
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    for n in 0..PAGES {
        let page = client.messages(jid, size, n * size, None, Some(&until)).await?;
        let (stored, lost) = take_in(daemon, &page.data);
        say_lost(daemon, lost);
        let fresh = stored.len() as u32;
        // The same rule as the newest page: a short page is the end of the
        // history, an empty one is only the end of what the bridge can answer now.
        let end = (page.data.len() as u32) < size;
        if end && !page.data.is_empty() {
            daemon.mark_exhausted(jid, true);
        }
        if fresh > 0 || end {
            return Ok(fresh);
        }
    }
    Ok(0)
}

/// Ask the phone for what the bridge never had.
///
/// The bridge says only that it has asked. What comes back lands in its store
/// without a word, so this looks there for a while.
pub async fn ask_phone(daemon: Arc<Daemon>, jid: String, count: u32) {
    let say = |level, text: &str| daemon.emit(Event::Notice { level, text: text.into() });
    if let Err(err) = daemon.bridge_client().request_history(&jid, count).await {
        return say(NoticeLevel::Error, &format!("couldn't load messages · {err}"));
    }
    for wait in [1, 2, 3, 5, 8, 11] {
        tokio::time::sleep(Duration::from_secs(wait)).await;
        match older(&daemon, &jid, count).await {
            Ok(0) => {}
            Ok(count) => {
                daemon.mark_exhausted(&jid, false);
                daemon.emit(Event::Backlog { chat_jid: jid, count });
                return;
            }
            Err(err) => tracing::warn!(error = %err, "looking for older messages"),
        }
    }
    say(NoticeLevel::Info, "nothing older came back · may be offline, or this is where the chat starts");
}
