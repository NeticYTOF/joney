//! The local store: what joney remembers so the UI never waits on the network.
//!
//! SQLite, one file, WAL on. The rules that make it worth having:
//!
//! - **A chat is never loaded whole.** [`Store::messages`] takes a window and
//!   returns at most `limit + 1` rows, and the extra row is only used to answer
//!   "is there more". There is deliberately no `all_messages`.
//! - **Message bodies are stored once.** The UI gets copies of the rows it asked
//!   for and nothing else; nothing here hands out a chat's whole history.
//! - **Local-only state is local.** Pinned, muted, starred, drafts and the read
//!   watermark are joney's, because the bridge does not return them
//!   (`docs/bridge.md`).
//!
//! The connection is behind a mutex and every call is short. The daemon is not a
//! database server; if a query ever needs to be slow it belongs in a task of its
//! own, not in a lock.

use std::path::Path;
use std::sync::{Arc, Mutex};

use joney_protocol::{
    Account, AccountState, Ack, Chat, ChatKind, Label, Media, Message, MessageKind, Poll, Reaction,
    Timestamp,
};
use rusqlite::{Connection, OptionalExtension, params};

/// Errors from the store, kept separate from bridge errors so a failure can say
/// which half broke.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

type Result<T> = std::result::Result<T, StoreError>;

/// A handle to the store. Cheap to clone; all clones share one connection.
#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    /// Which account the rows being read and written belong to. The UI shows
    /// one account at a time (spec 10.3: switching reloads from that account's
    /// store), so the store scopes every query to the account the daemon is
    /// currently speaking for. Adding this column now costs a line; adding it
    /// after a hundred thousand rows costs a migration and a week of bugs.
    account: Arc<std::sync::RwLock<String>>,
}

impl Store {
    /// Open (or create) the store at `path`. `:memory:` works for tests.
    pub fn open(path: impl AsRef<Path>) -> Result<Store> {
        let path = path.as_ref();
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
        {
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        Self::init(&conn)?;
        Ok(Store {
            conn: Arc::new(Mutex::new(conn)),
            account: Arc::new(std::sync::RwLock::new(String::new())),
        })
    }

    /// An in-memory store, for tests and for `joney doctor`.
    pub fn in_memory() -> Result<Store> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        Ok(Store {
            conn: Arc::new(Mutex::new(conn)),
            account: Arc::new(std::sync::RwLock::new(String::new())),
        })
    }

    fn init(conn: &Connection) -> Result<()> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // There is no shipped data yet, so a schema change is handled by
        // starting the local store over rather than by a migration. Once joney
        // is in someone's hands this becomes a real migration step, keyed on the
        // version in `meta`.
        let has_account: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('chats') WHERE name = 'account'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(1);
        if has_account == 0 {
            conn.execute_batch(
                "DROP TABLE IF EXISTS messages; DROP TABLE IF EXISTS chats;
                 DROP TABLE IF EXISTS reactions; DROP TABLE IF EXISTS edits;",
            )?;
        }
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS meta (
                key   TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS accounts (
                device_id    TEXT PRIMARY KEY,
                jid          TEXT NOT NULL DEFAULT '',
                phone        TEXT NOT NULL DEFAULT '',
                display_name TEXT NOT NULL DEFAULT '',
                state        TEXT NOT NULL DEFAULT 'disconnected',
                is_business  INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS chats (
                account          TEXT NOT NULL DEFAULT '',
                jid              TEXT NOT NULL,
                kind             TEXT NOT NULL,
                name             TEXT NOT NULL DEFAULT '',
                last_message_at  INTEGER NOT NULL DEFAULT 0,
                preview          TEXT,
                preview_kind     TEXT,
                archived         INTEGER NOT NULL DEFAULT 0,
                ephemeral_secs   INTEGER NOT NULL DEFAULT 0,
                labels           TEXT NOT NULL DEFAULT '[]',
                unread           INTEGER NOT NULL DEFAULT 0,
                unread_count     INTEGER,
                pinned           INTEGER NOT NULL DEFAULT 0,
                muted_until      INTEGER,
                draft            TEXT,
                last_read_at     INTEGER,
                PRIMARY KEY (account, jid)
            );

            CREATE TABLE IF NOT EXISTS messages (
                account      TEXT NOT NULL DEFAULT '',
                id           TEXT NOT NULL,
                chat_jid     TEXT NOT NULL,
                sender_jid   TEXT NOT NULL DEFAULT '',
                sender_name  TEXT NOT NULL DEFAULT '',
                ts           INTEGER NOT NULL,
                from_me      INTEGER NOT NULL DEFAULT 0,
                kind         TEXT NOT NULL DEFAULT 'text',
                text         TEXT,
                reply_to     TEXT,
                reply_preview TEXT,
                media        TEXT,
                edited_at    INTEGER,
                starred      INTEGER NOT NULL DEFAULT 0,
                forwarded    INTEGER NOT NULL DEFAULT 0,
                view_once    INTEGER NOT NULL DEFAULT 0,
                expires_at   INTEGER,
                ack          TEXT NOT NULL DEFAULT 'sent',
                poll         TEXT,
                location     TEXT,
                contacts     TEXT,
                deleted      INTEGER NOT NULL DEFAULT 0,
                client_id    TEXT,
                PRIMARY KEY (account, id)
            );

            -- the only access pattern a thread has: newest first inside a chat
            CREATE INDEX IF NOT EXISTS messages_by_chat
                ON messages (account, chat_jid, ts DESC, id DESC);

            CREATE TABLE IF NOT EXISTS reactions (
                account     TEXT NOT NULL DEFAULT '',
                message_id  TEXT NOT NULL,
                sender_jid  TEXT NOT NULL,
                emoji       TEXT NOT NULL,
                sender_name TEXT NOT NULL DEFAULT '',
                ts          INTEGER NOT NULL,
                PRIMARY KEY (account, message_id, sender_jid)
            );

            CREATE TABLE IF NOT EXISTS edits (
                account    TEXT NOT NULL DEFAULT '',
                message_id TEXT NOT NULL,
                old_text   TEXT NOT NULL,
                at         INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS labels (
                id    TEXT PRIMARY KEY,
                name  TEXT NOT NULL,
                color TEXT
            );

            -- Names from the phone's address book. A contact's own push name is
            -- what they call themselves; this is what the owner calls them, and
            -- for a chat list the second one is right.
            CREATE TABLE IF NOT EXISTS contacts (
                account TEXT NOT NULL,
                jid     TEXT NOT NULL,
                name    TEXT NOT NULL,
                PRIMARY KEY (account, jid)
            );
            "#,
        )?;
        Ok(())
    }

    /// Remember what the address book calls someone.
    ///
    /// An empty name is ignored rather than stored: a blank row would look like
    /// "this person has no name" and hide the push name behind it.
    pub fn upsert_contact(&self, jid: &str, name: &str) -> Result<()> {
        if jid.trim().is_empty() || name.trim().is_empty() {
            return Ok(());
        }
        self.with(|c| {
            c.execute(
                "INSERT INTO contacts (account, jid, name) VALUES (?1, ?2, ?3)
                 ON CONFLICT(account, jid) DO UPDATE SET name = excluded.name",
                params![self.account(), jid, name],
            )?;
            Ok(())
        })
    }

    /// Every contact the address book gave us, for a contact list that works
    /// without the bridge.
    pub fn contacts(&self) -> Result<Vec<(String, String)>> {
        self.with(|c| {
            let mut st =
                c.prepare("SELECT jid, name FROM contacts WHERE account = ?1 ORDER BY name")?;
            let mut rows = st.query(params![self.account()])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push((row.get(0)?, row.get(1)?));
            }
            Ok(out)
        })
    }

    /// What the address book calls someone, if it knows them.
    pub fn contact_name(&self, jid: &str) -> Result<Option<String>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT name FROM contacts WHERE account = ?1 AND jid = ?2")?;
            let mut rows = st.query(params![self.account(), jid])?;
            match rows.next()? {
                Some(row) => Ok(Some(row.get(0)?)),
                None => Ok(None),
            }
        })
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let guard = self.conn.lock().expect("store mutex poisoned");
        f(&guard)
    }

    /// Point the store at an account. Every read and write from here on is
    /// scoped to it.
    pub fn set_account(&self, account: &str) {
        let mut guard = self.account.write().expect("account lock poisoned");
        if guard.as_str() != account {
            guard.clear();
            guard.push_str(account);
        }
    }

    pub fn account(&self) -> String {
        self.account.read().expect("account lock poisoned").clone()
    }

    // -- meta -----------------------------------------------------------

    pub fn meta_get(&self, key: &str) -> Result<Option<String>> {
        self.with(|c| {
            Ok(c.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
                .optional()?)
        })
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
            Ok(())
        })
    }

    // -- accounts -------------------------------------------------------

    pub fn upsert_account(&self, a: &Account) -> Result<()> {
        let state = match a.state {
            AccountState::Disconnected => "disconnected",
            AccountState::Connecting => "connecting",
            AccountState::Connected => "connected",
            AccountState::LoggedIn => "logged_in",
        };
        self.with(|c| {
            c.execute(
                "INSERT INTO accounts (device_id, jid, phone, display_name, state, is_business)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(device_id) DO UPDATE SET
                    jid = excluded.jid, phone = excluded.phone,
                    display_name = excluded.display_name, state = excluded.state,
                    is_business = excluded.is_business",
                params![a.device_id, a.jid, a.phone, a.display_name, state, a.is_business as i32],
            )?;
            Ok(())
        })
    }

    pub fn accounts(&self) -> Result<Vec<Account>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT device_id, jid, phone, display_name, state, is_business
                 FROM accounts ORDER BY rowid",
            )?;
            let rows = st.query_map([], |r| {
                Ok(Account {
                    device_id: r.get(0)?,
                    jid: r.get(1)?,
                    phone: r.get(2)?,
                    display_name: r.get(3)?,
                    state: AccountState::parse(&r.get::<_, String>(4)?),
                    is_business: r.get::<_, i32>(5)? != 0,
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    pub fn forget_account(&self, device_id: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM accounts WHERE device_id = ?1", [device_id])?;
            Ok(())
        })
    }

    // -- chats ----------------------------------------------------------

    pub fn upsert_chat(&self, chat: &Chat) -> Result<()> {
        let labels = serde_json::to_string(&chat.labels)?;
        let kind = chat_kind_str(chat.kind);
        let preview_kind = chat
            .preview_kind
            .map(|k| serde_json::to_value(k).unwrap_or_default())
            .and_then(|v| v.as_str().map(str::to_string));
        self.with(|c| {
            c.execute(
                "INSERT INTO chats (jid, kind, name, last_message_at, preview, preview_kind,
                                    archived, ephemeral_secs, labels, unread, unread_count,
                                    pinned, muted_until, draft, last_read_at, account)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
                 ON CONFLICT(account, jid) DO UPDATE SET
                    kind = excluded.kind,
                    name = excluded.name,
                    last_message_at = excluded.last_message_at,
                    preview = COALESCE(excluded.preview, chats.preview),
                    preview_kind = COALESCE(excluded.preview_kind, chats.preview_kind),
                    archived = excluded.archived,
                    ephemeral_secs = excluded.ephemeral_secs,
                    labels = excluded.labels,
                    unread = excluded.unread,
                    unread_count = COALESCE(excluded.unread_count, chats.unread_count)",
                params![
                    chat.jid,
                    kind,
                    chat.name,
                    chat.last_message_at,
                    chat.preview,
                    preview_kind,
                    chat.archived as i32,
                    chat.ephemeral_secs,
                    labels,
                    chat.unread as i32,
                    chat.unread_count,
                    chat.pinned as i32,
                    chat.muted_until,
                    chat.draft,
                    chat.last_read_at,
                    self.account(),
                ],
            )?;
            Ok(())
        })
    }

    /// The chat list: pinned first, then newest, exactly the order the UI draws.
    ///
    /// `archived` picks which half of the list, because the UI never wants both
    /// in one pane.
    pub fn chats(&self, archived: bool) -> Result<Vec<Chat>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT jid, kind, name, last_message_at, preview, preview_kind, archived,
                        ephemeral_secs, labels, unread, unread_count, pinned, muted_until,
                        draft, last_read_at
                 FROM chats WHERE account = ?1 AND archived = ?2
                 ORDER BY pinned DESC, last_message_at DESC",
            )?;
            let rows = st.query_map(params![self.account(), archived as i32], row_to_chat)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// One chat by jid. This is called for every incoming message, so it is a
    /// single indexed row and not a scan of the list.
    pub fn chat(&self, jid: &str) -> Result<Option<Chat>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT jid, kind, name, last_message_at, preview, preview_kind, archived,
                        ephemeral_secs, labels, unread, unread_count, pinned, muted_until,
                        draft, last_read_at
                 FROM chats WHERE account = ?1 AND jid = ?2",
            )?;
            let mut rows = st.query(params![self.account(), jid])?;
            match rows.next()? {
                Some(r) => Ok(Some(row_to_chat(r)?)),
                None => Ok(None),
            }
        })
    }

    /// Update the flags the daemon owns, leaving everything else alone.
    pub fn set_chat_flags(
        &self,
        jid: &str,
        archived: Option<bool>,
        pinned: Option<bool>,
        muted_until: Option<Option<Timestamp>>,
        unread: Option<bool>,
        unread_count: Option<Option<u32>>,
        last_read_at: Option<Timestamp>,
    ) -> Result<()> {
        self.with(|c| {
            let account = self.account();
            if let Some(v) = archived {
                c.execute("UPDATE chats SET archived = ?3 WHERE account = ?1 AND jid = ?2", params![account, jid, v as i32])?;
            }
            if let Some(v) = pinned {
                c.execute("UPDATE chats SET pinned = ?3 WHERE account = ?1 AND jid = ?2", params![account, jid, v as i32])?;
            }
            if let Some(v) = muted_until {
                c.execute("UPDATE chats SET muted_until = ?3 WHERE account = ?1 AND jid = ?2", params![account, jid, v])?;
            }
            if let Some(v) = unread {
                c.execute("UPDATE chats SET unread = ?3 WHERE account = ?1 AND jid = ?2", params![account, jid, v as i32])?;
            }
            if let Some(v) = unread_count {
                c.execute("UPDATE chats SET unread_count = ?3 WHERE account = ?1 AND jid = ?2", params![account, jid, v])?;
            }
            if let Some(v) = last_read_at {
                c.execute("UPDATE chats SET last_read_at = ?3 WHERE account = ?1 AND jid = ?2", params![account, jid, v])?;
            }
            Ok(())
        })
    }

    pub fn set_chat_preview(
        &self,
        jid: &str,
        preview: &str,
        kind: Option<joney_protocol::PreviewKind>,
        last_message_at: Timestamp,
    ) -> Result<()> {
        let kind = kind
            .map(|k| serde_json::to_value(k).unwrap_or_default())
            .and_then(|v| v.as_str().map(str::to_string));
        self.with(|c| {
            c.execute(
                // A message that arrives out of order is not the newest thing
                // said: its words do not become the row's line, and the row's time
                // still only moves forward.
                "UPDATE chats SET
                    preview = CASE WHEN ?5 >= last_message_at THEN ?3 ELSE preview END,
                    preview_kind = CASE WHEN ?5 >= last_message_at THEN ?4 ELSE preview_kind END,
                    last_message_at = MAX(last_message_at, ?5)
                 WHERE account = ?1 AND jid = ?2",
                params![self.account(), jid, preview, kind, last_message_at],
            )?;
            Ok(())
        })
    }

    /// Write the row's line and time as they are now, even when the time goes
    /// backwards. Only a message going away can do that: what was the newest is
    /// gone, so the row belongs to the message before it. set_chat_preview
    /// refuses to move backwards, which is right for a message arriving out of
    /// order and wrong for this.
    pub fn reset_chat_preview(
        &self,
        jid: &str,
        preview: &str,
        kind: Option<joney_protocol::PreviewKind>,
        last_message_at: Timestamp,
    ) -> Result<()> {
        let kind = kind
            .map(|k| serde_json::to_value(k).unwrap_or_default())
            .and_then(|v| v.as_str().map(str::to_string));
        self.with(|c| {
            c.execute(
                "UPDATE chats SET preview = ?3, preview_kind = ?4, last_message_at = ?5
                 WHERE account = ?1 AND jid = ?2",
                params![self.account(), jid, preview, kind, last_message_at],
            )?;
            Ok(())
        })
    }

    pub fn remove_chat(&self, jid: &str) -> Result<()> {
        self.with(|c| {
            let account = self.account();
            c.execute("DELETE FROM messages WHERE account = ?1 AND chat_jid = ?2", params![account, jid])?;
            c.execute("DELETE FROM chats WHERE account = ?1 AND jid = ?2", params![account, jid])?;
            Ok(())
        })
    }

    // -- messages -------------------------------------------------------

    /// Hide one message on this device. The row stays with `deleted` set, so a
    /// later sync of the same message does not bring it back into view.
    pub fn mark_message_deleted(&self, id: &str) -> Result<bool> {
        self.with(|c| {
            let changed = c.execute(
                "UPDATE messages SET deleted = 1 WHERE id = ?1",
                rusqlite::params![id],
            )?;
            Ok(changed > 0)
        })
    }

    pub fn upsert_message(&self, m: &Message) -> Result<()> {
        // A message can be written more than once: when it is sent or arrives,
        // and again when a sync or a receipt reports it. The second write must
        // not walk anything backwards. A delivered or read tick does not go back
        // to a single one because a sync only knows the message was sent, and a
        // row that already knows it carries a photo does not become plain text.
        let mut merged = m.clone();
        if let Ok(Some(old)) = self.message(&merged.id) {
            merged.ack = Self::furthest_ack(old.ack, merged.ack);
            if old.kind == joney_protocol::MessageKind::Revoked {
                // A message taken back stays taken back. A sync can hand over the
                // same id again with the words still in it, and writing those back
                // would restore what somebody deleted for everyone: the row would
                // draw as a tombstone while the words sat in the store and turned
                // up in search.
                merged.kind = old.kind;
                merged.text = None;
                merged.media = None;
            } else {
                if merged.kind == joney_protocol::MessageKind::Text
                    && old.kind != joney_protocol::MessageKind::Text
                {
                    merged.kind = old.kind;
                }
                if merged.media.is_none() {
                    merged.media = old.media;
                }
                if old.edited_at.is_some() && merged.edited_at.is_none() {
                    // The row already carries a newer version of these words: a
                    // sync hands over the message as it was first sent, and the
                    // edit that came after is the one to keep, or the thread
                    // would go back to the old words while still marked edited.
                    merged.text = old.text;
                    merged.edited_at = old.edited_at;
                } else if let (Some(old_at), Some(new_at)) = (old.edited_at, merged.edited_at)
                    && new_at < old_at
                {
                    // The bridge replays history, so an older edit can arrive
                    // after a newer one. The row keeps the words the phone is
                    // showing instead of walking back to the ones before them.
                    merged.text = old.text;
                    merged.edited_at = Some(old_at);
                } else if merged.text.is_none() {
                    merged.text = old.text;
                }
            }
        }
        let m = &merged;
        let kind = serde_json::to_value(m.kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "text".into());
        let ack = serde_json::to_value(m.ack)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "sent".into());
        let media = opt_json(&m.media)?;
        let poll = opt_json(&m.poll)?;
        let location = opt_json(&m.location)?;
        let contacts = opt_json(&m.contacts)?;
        self.with(|c| {
            c.execute(
                "INSERT INTO messages (id, chat_jid, sender_jid, sender_name, ts, from_me, kind,
                                       text, reply_to, reply_preview, media, edited_at, starred,
                                       forwarded, view_once, expires_at, ack, poll, location,
                                       contacts, deleted, client_id, account)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,0,NULL,?21)
                 ON CONFLICT(account, id) DO UPDATE SET
                    text = COALESCE(excluded.text, messages.text),
                    kind = excluded.kind,
                    media = COALESCE(excluded.media, messages.media),
                    edited_at = COALESCE(excluded.edited_at, messages.edited_at),
                    ack = excluded.ack,
                    reply_to = COALESCE(excluded.reply_to, messages.reply_to),
                    reply_preview = COALESCE(excluded.reply_preview, messages.reply_preview),
                    poll = COALESCE(excluded.poll, messages.poll),
                    location = COALESCE(excluded.location, messages.location),
                    contacts = COALESCE(excluded.contacts, messages.contacts),
                    expires_at = COALESCE(excluded.expires_at, messages.expires_at)",
                params![
                    m.id,
                    m.chat_jid,
                    m.sender_jid,
                    m.sender_name,
                    m.ts,
                    m.from_me as i32,
                    kind,
                    m.text,
                    m.reply_to,
                    m.reply_preview,
                    media,
                    m.edited_at,
                    m.starred as i32,
                    m.forwarded,
                    m.view_once as i32,
                    m.expires_at,
                    ack,
                    poll,
                    location,
                    contacts,
                    self.account(),
                ],
            )?;
            // keep the chat row's ordering honest
            c.execute(
                "UPDATE chats SET last_message_at = MAX(last_message_at, ?3)
                 WHERE account = ?1 AND jid = ?2",
                params![self.account(), m.chat_jid, m.ts],
            )?;
            Ok(())
        })
    }

    /// Which of two acks is further along.
///
/// A failed send is the last thing known about that message, so it is not walked
/// back to pending; a success after a failure is progress, and is taken.
fn furthest_ack(old: joney_protocol::Ack, new: joney_protocol::Ack) -> joney_protocol::Ack {
    use joney_protocol::Ack;
    if new == Ack::Failed {
        return Ack::Failed;
    }
    if old == Ack::Failed {
        return new;
    }
    fn rank(ack: Ack) -> u8 {
        match ack {
            Ack::Pending => 0,
            Ack::Sent => 1,
            Ack::Delivered => 2,
            Ack::Read => 3,
            Ack::Played => 4,
            Ack::Failed => 5,
        }
    }
    if rank(new) >= rank(old) { new } else { old }
}

/// The window of a chat that ends at `ts`: the newest message at or before
    /// it, and the ones before that. This is what jump-to-date asks for, and it
    /// is the same shape as a page so the caller draws it the same way. A time
    /// with nothing before it gives an empty window rather than the newest
    /// messages, which would put the reader somewhere they did not ask to be.
    pub fn messages_around(
        &self,
        chat_jid: &str,
        ts: i64,
        limit: u32,
    ) -> Result<(Vec<Message>, bool)> {
        let limit = limit.clamp(1, 500);
        self.with(|c| {
            let sql = "SELECT id, chat_jid, sender_jid, sender_name, ts, from_me, kind, text,
                              reply_to, reply_preview, media, edited_at, starred, forwarded,
                              view_once, expires_at, ack, poll, location, contacts
                       FROM messages
                       WHERE account = ?4 AND chat_jid = ?1 AND deleted = 0 AND ts <= ?3
                       ORDER BY ts DESC, id DESC
                       LIMIT ?2";
            let mut st = c.prepare(sql)?;
            let fetch = limit + 1;
            let mut rows = st.query(params![chat_jid, fetch, ts, self.account()])?;
            let mut out = Vec::new();
            while let Some(r) = rows.next()? {
                out.push(row_to_message(r)?);
            }
            let has_more = out.len() as u32 > limit;
            out.truncate(limit as usize);
            Ok((out, has_more))
        })
    }

    /// One window of a chat, newest first. `before` is an exclusive cursor on
    /// message id. The reply says whether the store has more behind it, without
    /// the caller ever seeing the rest.
    pub fn messages(
        &self,
        chat_jid: &str,
        before: Option<&str>,
        limit: u32,
    ) -> Result<(Vec<Message>, bool)> {
        let limit = limit.clamp(1, 500);
        self.with(|c| {
            // One statement, four bindings, whichever way the window is paged.
            // A null cursor means "the newest page"; otherwise the row must be
            // strictly older, with ties broken by id so a burst in the same
            // millisecond pages deterministically.
            let sql = "SELECT id, chat_jid, sender_jid, sender_name, ts, from_me, kind, text,
                              reply_to, reply_preview, media, edited_at, starred, forwarded,
                              view_once, expires_at, ack, poll, location, contacts
                       FROM messages
                       WHERE account = ?4 AND chat_jid = ?1 AND deleted = 0
                         AND (?3 IS NULL
                              OR (ts, id) < (SELECT ts, id FROM messages
                                             WHERE id = ?3 AND account = ?4))
                       ORDER BY ts DESC, id DESC
                       LIMIT ?2";
            let mut st = c.prepare(sql)?;
            let fetch = limit + 1;
            let mut rows = st.query(params![chat_jid, fetch, before, self.account()])?;
            let mut out = Vec::new();
            while let Some(r) = rows.next()? {
                out.push(row_to_message(r)?);
            }
            let has_more = out.len() as u32 > limit;
            out.truncate(limit as usize);
            Ok((out, has_more))
        })
    }

    pub fn message(&self, id: &str) -> Result<Option<Message>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT id, chat_jid, sender_jid, sender_name, ts, from_me, kind, text, reply_to,
                        reply_preview, media, edited_at, starred, forwarded, view_once,
                        expires_at, ack, poll, location, contacts
                 FROM messages WHERE account = ?2 AND id = ?1",
            )?;
            let mut rows = st.query(params![id, self.account()])?;
            match rows.next()? {
                Some(r) => Ok(Some(row_to_message(r)?)),
                None => Ok(None),
            }
        })
    }

    pub fn set_ack(&self, ids: &[String], ack: Ack) -> Result<()> {
        let ack = serde_json::to_value(ack)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "sent".into());
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            for id in ids {
                // A late receipt must never walk a message backwards: a
                // delivered does not undo a read, and neither of them undoes the
                // played mark a voice note earns. The order here is the same one
                // the store uses when a message is written twice.
                tx.execute(
                    "UPDATE messages SET ack = ?2
                     WHERE account = ?3 AND id = ?1
                       AND NOT (ack = 'read' AND ?2 IN ('delivered','sent'))
                       AND NOT (ack = 'played' AND ?2 IN ('read','delivered','sent'))",
                    params![id, ack, self.account()],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn set_star(&self, id: &str, on: bool) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE messages SET starred = ?2 WHERE account = ?3 AND id = ?1",
                params![id, on as i32, self.account()],
            )?;
            Ok(())
        })
    }

    pub fn set_media(&self, id: &str, media: &Media) -> Result<()> {
        let json = serde_json::to_string(media)?;
        self.with(|c| {
            c.execute(
                "UPDATE messages SET media = ?2 WHERE account = ?3 AND id = ?1",
                params![id, json, self.account()],
            )?;
            Ok(())
        })
    }

    pub fn edit_text(&self, id: &str, text: &str, at: Timestamp) -> Result<()> {
        self.with(|c| {
            let old: Option<String> = c
                .query_row(
                    "SELECT text FROM messages WHERE account = ?2 AND id = ?1",
                    params![id, self.account()],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(old) = old {
                c.execute(
                    "INSERT INTO edits (account, message_id, old_text, at) VALUES (?1, ?2, ?3, ?4)",
                    params![self.account(), id, old, at],
                )?;
            }
            c.execute(
                "UPDATE messages SET text = ?2, edited_at = ?3 WHERE account = ?4 AND id = ?1",
                params![id, text, at, self.account()],
            )?;
            Ok(())
        })
    }

    pub fn edit_history(&self, id: &str) -> Result<Vec<(String, Timestamp)>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT old_text, at FROM edits WHERE account = ?2 AND message_id = ?1 ORDER BY at DESC",
            )?;
            let rows = st.query_map(params![id, self.account()], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Delete for this device only: the row goes, the chat stays.
    pub fn delete_message(&self, id: &str) -> Result<()> {
        self.with(|c| {
            let account = self.account();
            c.execute("DELETE FROM reactions WHERE account = ?1 AND message_id = ?2", params![account, id])?;
            c.execute("DELETE FROM messages WHERE account = ?1 AND id = ?2", params![account, id])?;
            Ok(())
        })
    }

    /// Mark a message as revoked: the row stays in place, saying it was deleted,
    /// because that is what the other side sees too.
    pub fn mark_revoked(&self, id: &str) -> Result<()> {
        let kind = serde_json::to_value(MessageKind::Revoked)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "revoked".into());
        self.with(|c| {
            c.execute(
                "UPDATE messages SET kind = ?2, text = NULL, media = NULL
                 WHERE account = ?3 AND id = ?1",
                params![id, kind, self.account()],
            )?;
            Ok(())
        })
    }

    // -- reactions ------------------------------------------------------

    /// Replace one person's reaction on one message. An empty emoji removes it,
    /// which is how WhatsApp says "unreact".
    pub fn set_reaction(
        &self,
        message_id: &str,
        sender_jid: &str,
        sender_name: &str,
        emoji: &str,
        ts: Timestamp,
    ) -> Result<()> {
        self.with(|c| {
            // A reaction carries the moment it was made, and a sync can hand over
            // an older one after a newer one has arrived - somebody changing their
            // mind, then the sync replaying the first choice. Only a reaction at
            // least as new as the one held is applied, so the last word stays the
            // last word.
            if emoji.is_empty() {
                c.execute(
                    "DELETE FROM reactions WHERE account = ?3 AND message_id = ?1
                       AND sender_jid = ?2 AND ts <= ?4",
                    params![message_id, sender_jid, self.account(), ts],
                )?;
            } else {
                c.execute(
                    "INSERT INTO reactions (message_id, sender_jid, emoji, sender_name, ts, account)
                     VALUES (?1,?2,?3,?4,?5,?6)
                     ON CONFLICT(account, message_id, sender_jid) DO UPDATE SET
                        emoji = excluded.emoji, sender_name = excluded.sender_name,
                        ts = excluded.ts
                     WHERE excluded.ts >= reactions.ts",
                    params![message_id, sender_jid, emoji, sender_name, ts, self.account()],
                )?;
            }
            Ok(())
        })
    }

    pub fn reactions(&self, message_id: &str) -> Result<Vec<Reaction>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT emoji, sender_jid, sender_name, ts FROM reactions
                 WHERE account = ?2 AND message_id = ?1 ORDER BY ts",
            )?;
            let rows = st.query_map(params![message_id, self.account()], |r| {
                Ok(Reaction {
                    emoji: r.get(0)?,
                    sender_jid: r.get(1)?,
                    sender_name: r.get(2)?,
                    ts: r.get(3)?,
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    // -- labels ---------------------------------------------------------

    pub fn replace_labels(&self, labels: &[Label]) -> Result<()> {
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute("DELETE FROM labels", [])?;
            for l in labels {
                tx.execute(
                    "INSERT INTO labels (id, name, color) VALUES (?1, ?2, ?3)",
                    params![l.id, l.name, l.color],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn labels(&self) -> Result<Vec<Label>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT id, name, color FROM labels ORDER BY name")?;
            let rows = st.query_map([], |r| {
                Ok(Label {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    color: r.get(2)?,
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }


    /// Keep a label as the account last described it. WhatsApp sends the whole
    /// label with every edit, so the row is simply written again.
    pub fn upsert_label(&self, label: &Label) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO labels (id, name, color) VALUES (?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET name = ?2, color = ?3",
                rusqlite::params![label.id, label.name, label.color],
            )?;
            Ok(())
        })
    }

    /// Take a label out when the account says it is gone.
    pub fn delete_label(&self, id: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM labels WHERE id = ?1", [id])?;
            Ok(())
        })
    }

    /// Empty a chat's history, keeping the chat row itself.
    pub fn clear_chat(&self, jid: &str) -> Result<usize> {
        self.with(|c| {
            let account = self.account();
            let n = c.execute(
                "DELETE FROM messages WHERE account = ?1 AND chat_jid = ?2",
                params![account, jid],
            )?;
            c.execute(
                "UPDATE chats SET preview = NULL, preview_kind = NULL, unread = 0,
                    unread_count = 0 WHERE account = ?1 AND jid = ?2",
                params![account, jid],
            )?;
            Ok(n)
        })
    }

    /// Empty the part of a chat's history that is older than a moment, which is
    /// what WhatsApp's own "clear chat" does: the chat stays, and anything that
    /// arrived after the clear is still there. The ids of what went are returned
    /// so the screen can drop exactly those rows.
    pub fn clear_chat_before(&self, jid: &str, before_ts: i64) -> Result<Vec<String>> {
        self.with(|c| {
            let account = self.account();
            let mut ids = Vec::new();
            {
                let mut st = c.prepare(
                    "SELECT id FROM messages
                     WHERE account = ?1 AND chat_jid = ?2 AND ts < ?3",
                )?;
                let rows = st.query_map(params![account, jid, before_ts], |row| {
                    row.get::<_, String>(0)
                })?;
                for row in rows {
                    ids.push(row?);
                }
            }
            if !ids.is_empty() {
                c.execute(
                    "DELETE FROM messages
                     WHERE account = ?1 AND chat_jid = ?2 AND ts < ?3",
                    params![account, jid, before_ts],
                )?;
                // If that took the last message, the chat's preview line is a
                // quote from a message that is no longer there: the list would
                // show a chat with nothing in it as if it had something.
                let left: i64 = c.query_row(
                    "SELECT COUNT(*) FROM messages WHERE account = ?1 AND chat_jid = ?2",
                    params![account, jid],
                    |row| row.get(0),
                )?;
                if left == 0 {
                    c.execute(
                        "UPDATE chats SET preview = NULL, preview_kind = NULL
                         WHERE account = ?1 AND jid = ?2",
                        params![account, jid],
                    )?;
                }
            }
            Ok(ids)
        })
    }

    /// Store or clear a draft. Drafts are joney's own (spec 3.4).
    pub fn set_draft(&self, jid: &str, draft: Option<String>) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE chats SET draft = ?3 WHERE account = ?1 AND jid = ?2",
                params![self.account(), jid, draft],
            )?;
            Ok(())
        })
    }

    /// Messages starred on this device, newest first, with their chats.
    pub fn starred(&self, limit: u32) -> Result<Vec<(Chat, Message)>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT m.id, m.chat_jid, m.sender_jid, m.sender_name, m.ts, m.from_me, m.kind,
                        m.text, m.reply_to, m.reply_preview, m.media, m.edited_at, m.starred,
                        m.forwarded, m.view_once, m.expires_at, m.ack, m.poll, m.location,
                        m.contacts
                 FROM messages m
                 WHERE m.account = ?1 AND m.starred = 1 AND m.deleted = 0
                 ORDER BY m.ts DESC LIMIT ?2",
            )?;
            let mut rows = st.query(params![self.account(), limit.clamp(1, 500)])?;
            let mut messages = Vec::new();
            while let Some(r) = rows.next()? {
                messages.push(row_to_message(r)?);
            }
            Ok(messages)
        })
        .and_then(|messages: Vec<Message>| {
            // Same reason as `search`: the chat lookup needs the lock the query
            // is still holding, so it waits until the query is done.
            let mut out = Vec::new();
            for message in messages {
                if let Some(chat) = self.chat(&message.chat_jid)? {
                    out.push((chat, message));
                }
            }
            Ok(out)
        })
    }

    /// Search the messages this device holds, in one chat or across all of them.
    ///
    /// This is the local index the spec means by "search" (10.6): what has been
    /// synced here, not the phone's whole history, which is why the answer says
    /// how many messages were looked at. Matching is a case-insensitive
    /// substring over the text; an FTS table is the next step if this gets slow,
    /// and `LIKE` is what the store can honestly do today without a migration.
    pub fn search(
        &self,
        chat_jid: Option<&str>,
        query: &str,
        limit: u32,
    ) -> Result<Vec<(Chat, Message)>> {
        let needle = query.trim();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = format!("%{}%", escape_like(needle));
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT id, chat_jid, sender_jid, sender_name, ts, from_me, kind, text,
                        reply_to, reply_preview, media, edited_at, starred, forwarded,
                        view_once, expires_at, ack, poll, location, contacts
                 FROM messages
                 WHERE account = ?1 AND deleted = 0 AND text IS NOT NULL
                   AND text LIKE ?2 ESCAPE '\\'
                   AND (?3 IS NULL OR chat_jid = ?3)
                 ORDER BY ts DESC, id DESC
                 LIMIT ?4",
            )?;
            let mut rows = st.query(params![
                self.account(),
                pattern,
                chat_jid,
                limit.clamp(1, 500)
            ])?;
            let mut messages = Vec::new();
            while let Some(r) = rows.next()? {
                messages.push(row_to_message(r)?);
            }
            Ok(messages)
        })
        .and_then(|messages: Vec<Message>| {
            // The chat lookup takes the connection lock too, so it happens after
            // the query has let go of it. Doing it inside would deadlock the
            // store against itself.
            let mut out = Vec::new();
            for message in messages {
                if let Some(chat) = self.chat(&message.chat_jid)? {
                    out.push((chat, message));
                }
            }
            Ok(out)
        })
    }

    /// How many messages this device holds in total, which is the honest scope
    /// line under a search: not "all of WhatsApp", the number searched.
    pub fn message_count(&self) -> Result<u64> {
        self.with(|c| {
            let count: i64 = c.query_row(
                "SELECT COUNT(*) FROM messages WHERE account = ?1 AND deleted = 0",
                params![self.account()],
                |r| r.get(0),
            )?;
            Ok(count as u64)
        })
    }

    // -- counters -------------------------------------------------------

    pub fn counts(&self) -> Result<(u64, u64)> {
        self.with(|c| {
            let account = self.account();
            let messages: i64 = c.query_row(
                "SELECT COUNT(*) FROM messages WHERE account = ?1",
                params![account],
                |r| r.get(0),
            )?;
            let chats: i64 = c.query_row(
                "SELECT COUNT(*) FROM chats WHERE account = ?1",
                params![account],
                |r| r.get(0),
            )?;
            Ok((messages as u64, chats as u64))
        })
    }
}

fn opt_json<T: serde::Serialize>(v: &Option<T>) -> Result<Option<String>> {
    match v {
        Some(v) => Ok(Some(serde_json::to_string(v)?)),
        None => Ok(None),
    }
}

fn from_json<T: serde::de::DeserializeOwned>(raw: Option<String>) -> Option<T> {
    raw.and_then(|s| serde_json::from_str(&s).ok())
}

fn row_to_chat(r: &rusqlite::Row<'_>) -> rusqlite::Result<Chat> {
    let labels: String = r.get(8)?;
    let preview_kind: Option<String> = r.get(5)?;
    Ok(Chat {
        jid: r.get(0)?,
        kind: chat_kind_from(&r.get::<_, String>(1)?),
        name: r.get(2)?,
        last_message_at: r.get(3)?,
        preview: r.get(4)?,
        preview_kind: preview_kind
            .and_then(|k| serde_json::from_value(serde_json::Value::String(k)).ok()),
        archived: r.get::<_, i32>(6)? != 0,
        ephemeral_secs: r.get(7)?,
        labels: serde_json::from_str(&labels).unwrap_or_default(),
        unread: r.get::<_, i32>(9)? != 0,
        unread_count: r.get(10)?,
        pinned: r.get::<_, i32>(11)? != 0,
        muted_until: r.get(12)?,
        draft: r.get(13)?,
        last_read_at: r.get(14)?,
    })
}

/// Escape the wildcards a `LIKE` treats specially, so a search for "50%" looks
/// for those three characters instead of matching everything.
fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn row_to_message(r: &rusqlite::Row<'_>) -> rusqlite::Result<Message> {
    let kind: String = r.get(6)?;
    let ack: String = r.get(16)?;
    Ok(Message {
        id: r.get(0)?,
        chat_jid: r.get(1)?,
        sender_jid: r.get(2)?,
        sender_name: r.get(3)?,
        ts: r.get(4)?,
        from_me: r.get::<_, i32>(5)? != 0,
        kind: serde_json::from_value(serde_json::Value::String(kind)).unwrap_or(MessageKind::Text),
        text: r.get(7)?,
        reply_to: r.get(8)?,
        reply_preview: r.get(9)?,
        media: from_json(r.get(10)?),
        edited_at: r.get(11)?,
        starred: r.get::<_, i32>(12)? != 0,
        forwarded: r.get(13)?,
        // A channel post's counters are live numbers, asked for when the channel
        // opens: a stored view count would be stale the moment it landed, so they
        // are not columns and a row read back starts without them.
        views: None,
        forwards: None,
        view_once: r.get::<_, i32>(14)? != 0,
        expires_at: r.get(15)?,
        ack: serde_json::from_value(serde_json::Value::String(ack)).unwrap_or(Ack::Sent),
        poll: from_json::<Poll>(r.get(17)?),
        location: from_json(r.get(18)?),
        contacts: from_json(r.get(19)?),
        reactions: Vec::new(),
    })
}

fn chat_kind_str(k: ChatKind) -> &'static str {
    match k {
        ChatKind::Dm => "dm",
        ChatKind::Group => "group",
        ChatKind::Channel => "channel",
        ChatKind::Status => "status",
        ChatKind::Broadcast => "broadcast",
    }
}

fn chat_kind_from(s: &str) -> ChatKind {
    match s {
        "group" => ChatKind::Group,
        "channel" => ChatKind::Channel,
        "status" => ChatKind::Status,
        "broadcast" => ChatKind::Broadcast,
        _ => ChatKind::Dm,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(jid: &str) -> Chat {
        Chat {
            jid: jid.into(),
            kind: ChatKind::of_jid(jid),
            name: "Chat".into(),
            last_message_at: 0,
            ..Default::default()
        }
    }

    fn msg(id: &str, jid: &str, ts: i64, text: &str) -> Message {
        let mut m = Message::new(id, jid, ts);
        m.text = Some(text.into());
        m
    }

    #[test]
    fn an_older_preview_does_not_replace_a_newer_one() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.set_chat_preview("a@s.whatsapp.net", "the newest thing", None, 100)
            .unwrap();

        // A message from before it arrives late, as a retry can.
        s.set_chat_preview("a@s.whatsapp.net", "something older", None, 50)
            .unwrap();
        let row = s.chat("a@s.whatsapp.net").unwrap().expect("the row");
        assert_eq!(
            row.preview.as_deref(),
            Some("the newest thing"),
            "the older words do not become the row's line"
        );
        assert_eq!(row.last_message_at, 100, "and the time does not go back");

        // A newer one does replace it.
        s.set_chat_preview("a@s.whatsapp.net", "newer still", None, 150)
            .unwrap();
        let row = s.chat("a@s.whatsapp.net").unwrap().expect("the row");
        assert_eq!(row.preview.as_deref(), Some("newer still"));
        assert_eq!(row.last_message_at, 150);
    }

    #[test]
    fn a_jump_to_a_time_lands_on_the_message_at_or_before_it() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        for (id, ts) in [("m1", 10), ("m2", 20), ("m3", 30), ("m4", 40)] {
            s.upsert_message(&msg(id, "a@s.whatsapp.net", ts, id)).unwrap();
        }

        let (window, more) = s.messages_around("a@s.whatsapp.net", 30, 2).unwrap();
        assert_eq!(
            window.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["m3", "m2"],
            "newest first, ending at the time asked for"
        );
        assert!(more, "m1 is still behind it");

        let (window, more) = s.messages_around("a@s.whatsapp.net", 5, 10).unwrap();
        assert!(window.is_empty(), "nothing was said before that time");
        assert!(!more);

        let (window, _) = s.messages_around("a@s.whatsapp.net", 100, 10).unwrap();
        assert_eq!(window.len(), 4, "a time after everything is the whole chat");
    }

    #[test]
    fn search_finds_a_message_by_a_piece_of_its_text() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 10, "the Invoice is late"))
            .unwrap();
        s.upsert_message(&msg("m2", "a@s.whatsapp.net", 20, "lunch?"))
            .unwrap();

        let hits = s.search(Some("a@s.whatsapp.net"), "invoice", 10).unwrap();
        assert_eq!(hits.len(), 1, "one match, case-insensitively");
        assert_eq!(hits[0].1.id, "m1");
        assert_eq!(hits[0].0.jid, "a@s.whatsapp.net", "the chat comes with it");
        assert_eq!(s.message_count().unwrap(), 2, "and the scope is countable");
    }

    #[test]
    fn search_keeps_to_its_chat_when_it_is_given_one() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_chat(&chat("b@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 10, "invoice"))
            .unwrap();
        s.upsert_message(&msg("m2", "b@s.whatsapp.net", 20, "invoice"))
            .unwrap();

        assert_eq!(
            s.search(Some("a@s.whatsapp.net"), "invoice", 10).unwrap().len(),
            1
        );
        assert_eq!(
            s.search(None, "invoice", 10).unwrap().len(),
            2,
            "and without one it searches every chat on this device"
        );
    }

    #[test]
    fn a_wildcard_in_the_query_is_a_character_not_a_pattern() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 10, "up 50% this month"))
            .unwrap();
        s.upsert_message(&msg("m2", "a@s.whatsapp.net", 20, "nothing to see"))
            .unwrap();

        let hits = s.search(None, "50%", 10).unwrap();
        assert_eq!(hits.len(), 1, "a percent sign matches itself");
        assert_eq!(hits[0].1.id, "m1");
        assert_eq!(
            s.search(None, "%", 10).unwrap().len(),
            1,
            "and it does not match every row"
        );
    }

    #[test]
    fn an_empty_query_finds_nothing_rather_than_everything() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 10, "hello"))
            .unwrap();
        assert!(s.search(None, "   ", 10).unwrap().is_empty());
    }

    #[test]
    fn chats_sort_pinned_then_newest() {
        let s = Store::in_memory().unwrap();
        let mut a = chat("a@s.whatsapp.net");
        a.last_message_at = 100;
        let mut b = chat("b@s.whatsapp.net");
        b.last_message_at = 200;
        let mut c = chat("c@s.whatsapp.net");
        c.last_message_at = 50;
        c.pinned = true;
        s.upsert_chat(&a).unwrap();
        s.upsert_chat(&b).unwrap();
        s.upsert_chat(&c).unwrap();
        let list = s.chats(false).unwrap();
        let order: Vec<_> = list.iter().map(|c| c.jid.as_str()).collect();
        assert_eq!(order, vec!["c@s.whatsapp.net", "b@s.whatsapp.net", "a@s.whatsapp.net"]);
    }

    #[test]
    fn message_windows_page_without_loading_everything() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        for i in 0..10 {
            s.upsert_message(&msg(&format!("m{i}"), "a@s.whatsapp.net", i, &format!("t{i}")))
                .unwrap();
        }
        let (page, more) = s.messages("a@s.whatsapp.net", None, 4).unwrap();
        assert_eq!(page.len(), 4);
        assert!(more);
        assert_eq!(page[0].id, "m9", "newest first");
        let (page2, more2) = s.messages("a@s.whatsapp.net", Some("m6"), 4).unwrap();
        assert_eq!(page2.first().unwrap().id, "m5");
        assert!(more2);
        let (page3, more3) = s.messages("a@s.whatsapp.net", Some("m2"), 4).unwrap();
        assert_eq!(page3.len(), 2);
        assert!(!more3);
    }

    #[test]
    fn read_receipts_never_downgrade() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 1, "x")).unwrap();
        s.set_ack(&["m1".into()], Ack::Read).unwrap();
        s.set_ack(&["m1".into()], Ack::Delivered).unwrap();
        assert_eq!(s.message("m1").unwrap().unwrap().ack, Ack::Read);
    }

    #[test]
    fn unreact_removes_the_row() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 1, "x")).unwrap();
        s.set_reaction("m1", "u@s.whatsapp.net", "Rahul", "👍", 5).unwrap();
        assert_eq!(s.reactions("m1").unwrap().len(), 1);
        s.set_reaction("m1", "u@s.whatsapp.net", "Rahul", "", 6).unwrap();
        assert!(s.reactions("m1").unwrap().is_empty());
    }

    #[test]
    fn revoke_keeps_the_row_and_drops_the_body() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 1, "secret")).unwrap();
        s.mark_revoked("m1").unwrap();
        let m = s.message("m1").unwrap().unwrap();
        assert_eq!(m.kind, MessageKind::Revoked);
        assert!(m.text.is_none());
    }

    #[test]
    fn edit_keeps_the_old_text() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 1, "before")).unwrap();
        s.edit_text("m1", "after", 99).unwrap();
        assert_eq!(s.message("m1").unwrap().unwrap().text.as_deref(), Some("after"));
        assert_eq!(s.edit_history("m1").unwrap()[0].0, "before");
    }

    /// An edit can arrive after a newer one, because the bridge replays history
    /// and a sync hands over the message as it was before the last edit. The row
    /// has to keep the words the phone is showing rather than walk backwards to
    /// the older ones, which nobody would see change back.
    #[test]
    fn an_edit_that_arrives_late_does_not_undo_a_newer_one() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();

        let mut second = msg("m1", "a@s.whatsapp.net", 1, "the second words");
        second.edited_at = Some(200);
        s.upsert_message(&second).unwrap();

        let mut first = msg("m1", "a@s.whatsapp.net", 1, "the first words");
        first.edited_at = Some(100);
        s.upsert_message(&first).unwrap();

        let got = s.message("m1").unwrap().unwrap();
        assert_eq!(
            got.text.as_deref(),
            Some("the second words"),
            "the newer edit is the one the row keeps"
        );
        assert_eq!(got.edited_at, Some(200), "and the row stays marked edited");
    }

    #[test]
    fn deleting_a_message_hides_it_from_the_window() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 1, "x")).unwrap();
        s.delete_message("m1").unwrap();
        assert!(s.messages("a@s.whatsapp.net", None, 10).unwrap().0.is_empty());
    }

    #[test]
    fn upserting_a_chat_keeps_its_local_flags() {
        let s = Store::in_memory().unwrap();
        let mut c = chat("a@s.whatsapp.net");
        s.upsert_chat(&c).unwrap();
        s.set_chat_flags("a@s.whatsapp.net", None, Some(true), None, None, None, None)
            .unwrap();
        c.name = "Renamed".into();
        c.preview = Some("hi".into());
        s.upsert_chat(&c).unwrap();
        let got = s.chat("a@s.whatsapp.net").unwrap().unwrap();
        assert!(got.pinned, "a bridge refresh must not drop a local pin");
        assert_eq!(got.name, "Renamed");
        assert_eq!(got.preview.as_deref(), Some("hi"));
    }
}
