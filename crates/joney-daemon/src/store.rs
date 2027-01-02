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
    #[error("file: {0}")]
    Io(#[from] std::io::Error),
    /// The store was told to refuse this call. Only a test turns this on.
    #[error("the store was told to refuse this call")]
    Refused,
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
    /// A test knob: while this is on, every store call fails.
    ///
    /// There is one funnel (`with`), so this cannot refuse only the writes. A test that needs a
    /// write to fail turns it on for the one call that must fail and off again, which is enough to
    /// drive the path where the copy here cannot be saved and the phone has the truth.
    refuse: Arc<std::sync::atomic::AtomicBool>,
}

thread_local! {
    /// Whether this thread is already inside a store call. The store's lock cannot
    /// be taken twice by one thread, so a second call from inside the first is a
    /// deadlock rather than an error - and because the daemon is one process with
    /// one store, what the person sees is a client that stops answering. This
    /// turns that into a panic that says what happened.
    static INSIDE_STORE: std::cell::Cell<bool> = std::cell::Cell::new(false);
}

/// Clears the flag however the call ends, including by unwinding.
struct LeftTheStore;

impl Drop for LeftTheStore {
    fn drop(&mut self) {
        INSIDE_STORE.with(|inside| inside.set(false));
    }
}

/// Move a store written by a build that did not scope rows to an account out of
/// the way, so this one can start beside it.
///
/// The columns themselves could be added with `ALTER TABLE ... ADD COLUMN`, and
/// that is exactly what a missing `cleared_at` gets below. `account` is different:
/// it is part of every row's primary key, and sqlite cannot change a primary key.
/// A store with the column bolted on would be one the code could not upsert into -
/// every write failing at runtime - which is a worse failure than a fresh store.
///
/// Neither choice deletes anything: the old file is kept under a name that says
/// what it is, so anybody who wants those rows can still open them.
fn keep_an_old_store_aside(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    // A file that will not open at all is not this function's business: it is
    // reported by the open that follows, with the path in hand.
    let Ok(conn) = Connection::open(path) else {
        return Ok(());
    };
    let has_chats: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'chats'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let has_account: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('chats') WHERE name = 'account'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(1);
    drop(conn);
    if has_chats == 0 || has_account != 0 {
        return Ok(());
    }
    // The newest rows may still be in the write-ahead log rather than in the file. Folding them in
    // before it moves is what makes the kept copy the whole store instead of the store minus its
    // last writes - and it is the only moment that can be done, because after the rename the log
    // beside the old name belongs to nothing.
    if let Ok(conn) = Connection::open(path) {
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    }
    let mut kept = path.as_os_str().to_owned();
    kept.push(".before-accounts");
    let kept = std::path::PathBuf::from(kept);
    std::fs::rename(path, &kept)?;
    // And the two sidecar files go with it. Left behind, a fresh store opened at the old name would
    // find a log written by another database sitting next to it, and the kept copy would have lost
    // its own.
    for suffix in ["-wal", "-shm"] {
        let mut from = path.as_os_str().to_owned();
        from.push(suffix);
        let from = std::path::PathBuf::from(from);
        if from.exists() {
            let mut to = kept.as_os_str().to_owned();
            to.push(suffix);
            let _ = std::fs::rename(&from, std::path::PathBuf::from(to));
        }
    }
    tracing::warn!(
        store = %kept.display(),
        "this store was written by an older joney that did not scope rows to an account, and this build cannot use it; it has been kept under that name and a fresh store started"
    );
    Ok(())
}

/// The columns a table gained after it first shipped.
///
/// `CREATE TABLE IF NOT EXISTS` leaves an existing table exactly as it is, so a column added to the
/// schema above never reaches a store that was created before it - every query naming that column
/// then fails on the first read. This is the list that closes the gap, and it is additive on purpose:
/// a column is added, nothing is dropped and nothing is rewritten. `(table, column, definition)`, and
/// the definition has to carry a default because an existing row has to get a value.
const ADDED_COLUMNS: &[(&str, &str, &str)] = &[
    ("chats", "ephemeral_secs", "INTEGER NOT NULL DEFAULT 0"),
    ("chats", "labels", "TEXT NOT NULL DEFAULT '[]'"),
    ("chats", "unread", "INTEGER NOT NULL DEFAULT 0"),
    ("chats", "unread_count", "INTEGER"),
    ("chats", "pinned", "INTEGER NOT NULL DEFAULT 0"),
    ("chats", "muted_until", "INTEGER"),
    ("chats", "draft", "TEXT"),
    ("chats", "last_read_at", "INTEGER"),
    ("chats", "cleared_at", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "reply_preview", "TEXT"),
    ("messages", "edited_at", "INTEGER"),
    ("messages", "starred", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "forwarded", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "view_once", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "expires_at", "INTEGER"),
    ("messages", "poll", "TEXT"),
    ("messages", "location", "TEXT"),
    ("messages", "contacts", "TEXT"),
    ("messages", "deleted", "INTEGER NOT NULL DEFAULT 0"),
    ("messages", "client_id", "TEXT"),
];

/// Bring an existing store up to the schema above, one column at a time.
///
/// Every step is additive and idempotent: a column that is already there is skipped, so this runs on
/// every open and does nothing on a store that is already current. It returns the columns it added so
/// the caller can log them - a store that silently changed shape at startup is the kind of thing
/// someone should be able to find afterwards.
fn migrate(c: &Connection) -> Result<Vec<String>> {
    let mut added = Vec::new();
    for (table, column, definition) in ADDED_COLUMNS {
        let exists: i64 = c.query_row(
            &format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = ?1"),
            // `params!` rather than an array literal: the tuple iteration hands out `&&str`, and a
            // bare array of those is a shape rusqlite does not take as parameters.
            params![column],
            |r| r.get(0),
        )?;
        if exists == 0 {
            c.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"))?;
            added.push(format!("{table}.{column}"));
        }
    }
    Ok(added)
}

/// What a startup sweep did, for the line it logs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Swept {
    pub duplicates_removed: usize,
    pub unconfirmed: usize,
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
        keep_an_old_store_aside(path)?;
        let conn = Connection::open(path)?;
        Self::init(&conn)?;
        Ok(Store {
            conn: Arc::new(Mutex::new(conn)),
            account: Arc::new(std::sync::RwLock::new(String::new())),
            refuse: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        })
    }

    /// An in-memory store, for tests and for `joney doctor`.
    pub fn in_memory() -> Result<Store> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        Ok(Store {
            conn: Arc::new(Mutex::new(conn)),
            account: Arc::new(std::sync::RwLock::new(String::new())),
            refuse: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        })
    }

    fn init(conn: &Connection) -> Result<()> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // A lock held for a moment - `joney doctor` reading the store while the
        // daemon writes to it - is not a failure, and without this sqlite answers
        // SQLITE_BUSY immediately and the person reads "database is locked" for a
        // condition that would have cleared in milliseconds.
        conn.pragma_update(None, "busy_timeout", 5_000)?;
        // Nothing here drops a table, and nothing added here may. A schema change
        // is either additive - the `cleared_at` column at the end of this function
        // is the pattern - or it is one sqlite cannot make in place, in which case
        // the store has already been kept aside by `keep_an_old_store_aside` and
        // this one is new. Taking somebody's history with a DROP is not a
        // migration, and the interface would not even be able to say it happened.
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
                cleared_at       INTEGER NOT NULL DEFAULT 0,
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

            -- the bridge reports votes one at a time and never the tally
            CREATE TABLE IF NOT EXISTS votes (
                account TEXT NOT NULL DEFAULT '',
                poll_id TEXT NOT NULL,
                voter   TEXT NOT NULL,
                picks   TEXT NOT NULL,
                PRIMARY KEY (account, poll_id, voter)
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
        // The upgrade step, in its own function: a store written by an older build keeps its tables,
        // so every column added since is added here. The `cleared_at` case that used to sit inline is
        // one line of this list now, which is the point - the next column is a list entry rather than
        // a new special case that someone has to remember to write.
        match migrate(&conn) {
            Ok(added) if !added.is_empty() => {
                tracing::info!(columns = ?added, "the store was brought up to the current schema");
            }
            Ok(_) => {}
            Err(err) => {
                // A column that cannot be added is not a reason to lose the store, but it is a
                // reason to say so: the queries that need it will fail, and this is the line that
                // explains why.
                tracing::error!(error = %err, "the store could not be brought up to the current schema");
                return Err(err);
            }
        }
        // Starred messages are rare and the list asks for them newest first, so the
        // index has to start with the flag: without it sqlite walks the chat index
        // looking for the few rows that match.
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS messages_by_starred ON messages(account, starred, ts DESC)",
        )?;
        // Three queries scanned the whole message table without these, and none of them shows up in
        // a test: the store here is a few hundred rows.
        //
        // `sweep_pending` runs at every start looking for rows still pending, and `referenced_files`
        // runs after every download looking for rows with a local path. That second query reads only
        // `media`, so the index is on `media` and not on `account`: keyed on `account` it could be
        // found by the predicate and then cost a table lookup per row to fetch the one column the
        // query asked for. On a real history those are
        // a full scan of every message he has, at start and at every photo. Both are partial
        // indexes, so the cost stays proportional to the rows they are about rather than to the
        // table: pending sends are a handful, downloaded files are thousands, messages are
        // everything. SQLite uses a partial index when the query's own WHERE matches it, which is
        // why the predicates below are written exactly as the queries write them.
        //
        // The edits table is small but its lookup had no index at all: `edits WHERE account AND
        // message_id ORDER BY at DESC` scanned it for every message the thread drew.
        //
        // A store opened for the first time after this builds all three, which on a real history is
        // a one-time pause at startup. That is the trade: a pause once, or a scan forever.
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS messages_pending
                 ON messages(account, chat_jid) WHERE ack = 'pending';
             CREATE INDEX IF NOT EXISTS messages_with_local_file
                 ON messages(media) WHERE media LIKE '%local_path%';
             CREATE INDEX IF NOT EXISTS edits_by_message
                 ON edits(account, message_id, at DESC);",
        )?;
        // The search index. Contentless, so it holds the index and not a second copy
        // of every message - this client is meant to be small - and keyed by the
        // message's rowid so nothing is joined on a string. Trigram rather than the
        // default tokeniser because the search this replaces is a substring match:
        // an index that stopped finding half a word would read as a regression to
        // whoever used it, and nobody would connect it to this change.
        let had_fts: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'messages_fts'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
                 text, filename, content='', contentless_delete=1, tokenize='trigram'
             );",
        )?;
        if had_fts == 0 {
            // A store that has been here a while has messages this index has never
            // seen. The backfill walks them a batch at a time; until it is done, the
            // state says so, and a search that finds less than it should is honest
            // about why.
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('fts_state', 'empty')
                 ON CONFLICT(key) DO NOTHING",
                [],
            )?;
        }
        Ok(())
    }

    /// Run something against the database.
    ///
    /// The lock is not one a thread can take twice: calling another method of
    /// the store from inside `f` stops the daemon for good. Take the connection
    /// `f` is given and pass it on instead.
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

    /// Index one batch of messages that were written before the index existed.
    ///
    /// Answers the last rowid it covered, or `None` when it has reached the end. The
    /// caller does one batch at a time and keeps the store free in between: this is a
    /// background pass, not a startup cost, and a message written while it runs is
    /// indexed by its own upsert, so no range is left with a hole.
    pub fn index_batch(&self, from_rowid: i64, limit: u32) -> Result<Option<i64>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT rowid, COALESCE(text, ''), media FROM messages
                 WHERE rowid > ?1 ORDER BY rowid LIMIT ?2",
            )?;
            let rows: Vec<(i64, String, Option<String>)> = st
                .query_map(params![from_rowid, limit], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let Some(last) = rows.last().map(|r| r.0) else {
                return Ok(None);
            };
            for (rowid, text, media) in rows {
                let filename = media
                    .and_then(|raw| serde_json::from_str::<Media>(&raw).ok())
                    .and_then(|m| m.filename)
                    .unwrap_or_default();
                c.execute("DELETE FROM messages_fts WHERE rowid = ?1", params![rowid])?;
                if text.trim().is_empty() && filename.trim().is_empty() {
                    continue;
                }
                c.execute(
                    "INSERT INTO messages_fts (rowid, text, filename) VALUES (?1, ?2, ?3)",
                    params![rowid, text, filename],
                )?;
            }
            c.execute(
                "INSERT INTO meta (key, value) VALUES ('fts_state', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![format!("to:{last}")],
            )?;
            Ok(Some(last))
        })
    }

    /// How far the search index has been built: `empty`, `to:<rowid>`, or `done`.
    pub fn fts_state(&self) -> Result<Option<String>> {
        self.meta_get("fts_state")
    }

    pub fn set_fts_state(&self, state: &str) -> Result<()> {
        self.meta_set("fts_state", state)
    }

    /// Make every store call fail, for a test that needs one to. `false` puts it back.
    pub fn refuse_store(&self, on: bool) {
        self.refuse.store(on, std::sync::atomic::Ordering::Relaxed);
    }

    fn with<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        if self.refuse.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StoreError::Refused);
        }
        INSIDE_STORE.with(|inside| {
            assert!(
                !inside.get(),
                "a store call was made from inside another one: that takes the lock twice on \
                 one thread and stops the daemon for good. Take the connection `f` is given \
                 and pass it on instead."
            );
            inside.set(true);
        });
        let _left = LeftTheStore;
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

    // -- freshness ------------------------------------------------------

    /// Record that the store is current as of `ms`.
    ///
    /// Nothing reads this yet, on purpose: how to show "as of when" is the
    /// interface's decision and the interface is not ours. Recording it now means
    /// the day it wants to, the fact is there instead of needing a migration and a
    /// guess about what the past looked like.
    pub fn mark_synced(&self, ms: i64) -> Result<()> {
        self.meta_set("last_sync_at", &ms.to_string())
    }

    /// When the store last heard from the bridge, if it ever has.
    pub fn synced_at(&self) -> Result<Option<i64>> {
        Ok(self.meta_get("last_sync_at")?.and_then(|v| v.parse().ok()))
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
        self.with(|c| one_chat(c, &self.account(), jid))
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
                "UPDATE chats SET preview = ?3, preview_kind = ?4,
                    last_message_at = MAX(last_message_at, ?5)
                 WHERE account = ?1 AND jid = ?2",
                params![self.account(), jid, preview, kind, last_message_at],
            )?;
            Ok(())
        })
    }

    pub fn remove_chat(&self, jid: &str) -> Result<()> {
        self.with(|c| {
            let account = self.account();
            forget_index_for_chat(c, &account, jid)?;
            forget_messages(c, &account, jid)?;
            c.execute("DELETE FROM chats WHERE account = ?1 AND jid = ?2", params![account, jid])?;
            Ok(())
        })
    }

    // -- messages -------------------------------------------------------

    /// Store a message, or add what is new about one that is already here. Says
    /// whether it was new.
    ///
    /// The same message comes from several places that each know something the
    /// others do not: the list has no ticks and calls a voice note audio, the
    /// socket has both and says it once. So this only ever learns; see [`learn`].
    pub fn upsert_message(&self, m: &Message) -> Result<bool> {
        self.with(|c| {
            let account = self.account();
            let cleared: i64 = c
                .query_row(
                    "SELECT cleared_at FROM chats WHERE account = ?1 AND jid = ?2",
                    params![account, m.chat_jid],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or(0);
            // the bridge still has what was cleared here, and hands it over
            if cleared > 0 && m.ts <= cleared {
                return Ok(false);
            }
            let known = one_message(c, &account, &m.id)?;
            let stored = known.as_ref().map_or_else(|| m.clone(), |old| learn(old, m));
            // One message is four statements: the row, its index entry, its reactions, and the chat's
            // newest-message mark. Apart, a failure in the middle leaves a message that is here and
            // cannot be found by searching, or a chat ordered by a timestamp that never landed - and
            // the caller is told the message was lost when part of it was stored.
            let tx = c.unchecked_transaction()?;
            write_message(&tx, &account, &stored)?;
            reindex(&tx, &account, &stored.id)?;
            for r in &m.reactions {
                put_reaction(&tx, &account, &m.id, r)?;
            }
            tx.execute(
                "UPDATE chats SET last_message_at = MAX(last_message_at, ?3)
                 WHERE account = ?1 AND jid = ?2",
                params![account, m.chat_jid, m.ts],
            )?;
            tx.commit()?;
            Ok(known.is_none())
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
            for m in &mut out {
                m.reactions = reactions_on(c, &self.account(), &m.id)?;
            }
            Ok((out, has_more))
        })
    }

    pub fn message(&self, id: &str) -> Result<Option<Message>> {
        self.with(|c| one_message(c, &self.account(), id))
    }

    /// The oldest and the newest message here, by time.
    pub fn span(&self, chat_jid: &str) -> Result<Option<(Timestamp, Timestamp)>> {
        self.with(|c| {
            Ok(c.query_row(
                "SELECT MIN(ts), MAX(ts) FROM messages WHERE account = ?1 AND chat_jid = ?2",
                params![self.account(), chat_jid],
                |r| Ok(r.get::<_, Option<i64>>(0)?.zip(r.get(1)?)),
            )?)
        })
    }

    /// The messages either side of a moment, newest first, and whether there is
    /// anything older than the last of them.
    pub fn around(&self, chat_jid: &str, ts: Timestamp, limit: u32) -> Result<(Vec<Message>, bool)> {
        let half = (limit.clamp(2, 500) / 2) as usize;
        self.with(|c| {
            let account = self.account();
            let mut out = pick(
                c,
                "account = ?1 AND chat_jid = ?2 AND ts >= ?3 ORDER BY ts ASC, id ASC LIMIT ?4",
                params![account, chat_jid, ts, half as i64],
            )?;
            out.reverse();
            let mut older = pick(
                c,
                "account = ?1 AND chat_jid = ?2 AND ts < ?3 ORDER BY ts DESC, id DESC LIMIT ?4",
                params![account, chat_jid, ts, half as i64 + 1],
            )?;
            let more = older.len() > half;
            older.truncate(half);
            out.append(&mut older);
            for m in &mut out {
                m.reactions = reactions_on(c, &account, &m.id)?;
            }
            Ok((out, more))
        })
    }

    /// Messages whose text or file name matches `query`, newest first, in one chat or
    /// in all of them.
    ///
    /// The store's lock is held for neither phase for long. The candidate ids come
    /// from one index query that reads no message rows; the rows are then loaded a
    /// batch at a time, re-taking the lock per batch. A search over a large history is
    /// a series of short waits rather than one stall, and between them the daemon
    /// answers everything else, including the write of an incoming message.
    pub fn search(&self, chat_jid: Option<&str>, query: &str, limit: u32) -> Result<Vec<Message>> {
        let wanted = query.trim();
        if wanted.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        // A trigram index needs three characters before it can answer anything. Below
        // that the bounded scan below does, and this says so rather than pretending
        // the two paths are the same thing.
        if wanted.chars().count() < 3 {
            return self.search_short(chat_jid, wanted, limit);
        }
        let candidates = self.candidate_rowids(&fts_literal(wanted), limit.saturating_mul(4).max(64))?;
        let mut out = Vec::new();
        for batch in candidates.chunks(50) {
            if out.len() >= limit as usize {
                break;
            }
            out.append(&mut self.messages_by_rowid(chat_jid, batch)?);
        }
        out.truncate(limit as usize);
        Ok(out)
    }

    /// The rowids the index says might match. One index query, no message rows read,
    /// no JSON parsed: this is the only part of a search that needs the lock and it
    /// is the part that is fast.
    fn candidate_rowids(&self, literal: &str, want: u32) -> Result<Vec<i64>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?1 ORDER BY rank LIMIT ?2",
            )?;
            let rows = st.query_map(params![literal, want], |r| r.get::<_, i64>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<i64>>>()?)
        })
    }

    /// Load one batch of candidate rows, newest first, filtered to the account and the
    /// chat. Called once per batch so the lock is released between them.
    fn messages_by_rowid(&self, chat_jid: Option<&str>, rowids: &[i64]) -> Result<Vec<Message>> {
        if rowids.is_empty() {
            return Ok(Vec::new());
        }
        let list = rowids.iter().map(|r| r.to_string()).collect::<Vec<_>>().join(",");
        self.with(|c| {
            let mut st = c.prepare(&format!(
                "SELECT {COLUMNS} FROM messages
                 WHERE account = ?1 AND (?2 IS NULL OR chat_jid = ?2) AND rowid IN ({list})
                 ORDER BY ts DESC, id DESC"
            ))?;
            let rows = st.query_map(params![self.account(), chat_jid], row_to_message)?;
            Ok(rows.collect::<rusqlite::Result<Vec<Message>>>()?)
        })
    }

    /// The path for a query the index cannot answer: one or two characters.
    ///
    /// It is a bounded scan, not a search, and it says so: at most two thousand rows
    /// are looked at, so a single character cannot cost a whole history. Everything
    /// else about it is the code this replaced, which is why it is safe to leave here
    /// as the small-query path.
    fn search_short(&self, chat_jid: Option<&str>, wanted: &str, limit: u32) -> Result<Vec<Message>> {
        let wanted = wanted.to_lowercase();
        self.with(|c| {
            // sqlite only folds the case of plain letters, so it is not asked to
            let mut st = c.prepare(&format!(
                "SELECT {COLUMNS} FROM messages
                 WHERE account = ?1 AND (?2 IS NULL OR chat_jid = ?2)
                   AND (text IS NOT NULL OR media IS NOT NULL)
                 ORDER BY ts DESC, id DESC LIMIT 2000"
            ))?;
            let mut rows = st.query(params![self.account(), chat_jid])?;
            let mut out = Vec::new();
            while let Some(r) = rows.next()? {
                let has = |said: &str| said.to_lowercase().contains(&wanted);
                let text = r.get_ref(7)?.as_str_or_null().unwrap_or_default().is_some_and(has);
                let named = || -> rusqlite::Result<bool> {
                    let media: Option<Media> = from_json(r.get(10)?);
                    Ok(media.and_then(|m| m.filename).is_some_and(|f| has(&f)))
                };
                if text || named()? {
                    out.push(row_to_message(r)?);
                    if out.len() >= limit as usize {
                        break;
                    }
                }
            }
            Ok(out)
        })
    }

    /// The newest `limit` messages from other people since `after`, newest first.
    pub fn incoming_since(&self, chat_jid: &str, after: Timestamp, limit: u32) -> Result<Vec<Message>> {
        self.with(|c| {
            pick(
                c,
                "account = ?1 AND chat_jid = ?2 AND from_me = 0 AND ts > ?3
                 ORDER BY ts DESC, id DESC LIMIT ?4",
                params![self.account(), chat_jid, after, limit],
            )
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
                // a late "delivered" must never downgrade a "read"
                tx.execute(
                    "UPDATE messages SET ack = ?2
                     WHERE account = ?3 AND id = ?1
                       AND NOT (ack IN ('read','played') AND ?2 IN ('delivered','sent'))
                       AND NOT (ack = 'played' AND ?2 = 'read')
                       AND NOT (ack = 'delivered' AND ?2 = 'sent')",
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
                .optional()?
                .flatten();
            // a photo can be given a caption it did not have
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
            // The old text must stop matching and the new one start.
            reindex(c, &self.account(), id)?;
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
            // Three statements that have to go together: the reactions, the index entry and the row.
            // Apart, a failure after the index delete leaves a message that is still on screen and
            // can no longer be found by searching.
            let tx = c.unchecked_transaction()?;
            tx.execute("DELETE FROM reactions WHERE account = ?1 AND message_id = ?2", params![account, id])?;
            forget_index(&tx, &account, id)?;
            tx.execute("DELETE FROM messages WHERE account = ?1 AND id = ?2", params![account, id])?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Move a pending row onto the id the bridge gave the message, so there is one row from the
    /// moment the send is confirmed rather than a delete and an insert that can fail apart.
    ///
    /// Returns false when there was no pending row - the send's own row never stored, or this is a
    /// second attempt at the same id. Either way the caller's upsert still runs.
    pub fn adopt_message(&self, client_id: &str, real_id: &str) -> Result<bool> {
        if client_id == real_id {
            return Ok(false);
        }
        self.with(|c| {
            let account = self.account();
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "UPDATE reactions SET message_id = ?3 WHERE account = ?1 AND message_id = ?2",
                params![account, client_id, real_id],
            )?;
            let moved = tx.execute(
                "UPDATE messages SET id = ?3 WHERE account = ?1 AND id = ?2",
                params![account, client_id, real_id],
            )?;
            // The index entry under the old id goes here; the row is reindexed when it is written
            // under the new one.
            forget_index(&tx, &account, client_id)?;
            tx.commit()?;
            Ok(moved > 0)
        })
    }

    /// Clear the rows a crashed or interrupted send left behind.
    ///
    /// A send that was confirmed but whose pending row was never removed leaves two rows for one
    /// message: the pending one, and the real one the bridge named. That renders twice on the next
    /// start, one of them pending forever. `adopt_message` stops new ones; this clears the history.
    ///
    /// A pending row with no real row to match is left alone and counted: `Ack` has no `Failed`,
    /// and "we do not know whether this was sent" is what pending already says.
    pub fn sweep_pending(&self) -> Result<Swept> {
        let pending: Vec<(String, String, i64, String, Option<String>)> = self.with(|c| {
            let account = self.account();
            let mut st = c.prepare(
                "SELECT id, chat_jid, ts, kind, text FROM messages
                 WHERE account = ?1 AND ack = 'pending'",
            )?;
            let rows = st.query_map(params![account], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })?;

        let mut swept = Swept::default();
        let mut claimed: Vec<String> = Vec::new();
        for (id, chat_jid, ts, kind, text) in pending {
            let real: Option<String> = self.with(|c| {
                let account = self.account();
                let mut st = c.prepare(
                    "SELECT id FROM messages
                     WHERE account = ?1 AND chat_jid = ?2 AND from_me = 1 AND ack <> 'pending'
                       AND kind = ?3 AND text IS ?4 AND abs(ts - ?5) <= 120000
                     ORDER BY abs(ts - ?5) LIMIT 16",
                )?;
                let rows = st.query_map(params![account, chat_jid, kind, text, ts], |r| {
                    r.get::<_, String>(0)
                })?;
                for row in rows {
                    let candidate = row?;
                    // One real row cannot be the answer for two pending ones.
                    if !claimed.contains(&candidate) {
                        return Ok(Some(candidate));
                    }
                }
                Ok(None)
            })?;
            match real {
                Some(candidate) => {
                    self.delete_message(&id)?;
                    claimed.push(candidate);
                    swept.duplicates_removed += 1;
                }
                None => swept.unconfirmed += 1,
            }
        }
        Ok(swept)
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
            // A revoked message has no text and no file name left: its index row goes
            // with them, or a search would still find what was deleted for everyone.
            reindex(c, &self.account(), id)?;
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
            if !emoji.is_empty() {
                let r = Reaction {
                    emoji: emoji.into(),
                    sender_jid: sender_jid.into(),
                    sender_name: sender_name.into(),
                    ts,
                };
                put_reaction(c, &self.account(), message_id, &r)?;
            } else {
                c.execute(
                    "DELETE FROM reactions WHERE account = ?3 AND message_id = ?1 AND sender_jid = ?2",
                    params![message_id, sender_jid, self.account()],
                )?;
            }
            Ok(())
        })
    }

    pub fn reactions(&self, message_id: &str) -> Result<Vec<Reaction>> {
        self.with(|c| reactions_on(c, &self.account(), message_id))
    }

    // -- polls ----------------------------------------------------------

    /// Record what one person picked and count the poll again. An empty list is
    /// a vote taken back. `None` when the poll itself is not here.
    pub fn vote(&self, poll_id: &str, voter: &str, me: bool, picks: &[String]) -> Result<Option<Message>> {
        // my own vote comes back under whichever of my addresses the bridge likes
        let voter = if me { "me" } else { voter };
        self.with(|c| {
            let account = self.account();
            c.execute(
                "INSERT INTO votes (account, poll_id, voter, picks) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(account, poll_id, voter) DO UPDATE SET picks = excluded.picks",
                params![account, poll_id, voter, serde_json::to_string(picks)?],
            )?;
            recount(c, &account, poll_id, None)
        })
    }

    /// The choices of a poll changed; the votes on it did not.
    pub fn set_poll_options(&self, poll_id: &str, names: &[String]) -> Result<Option<Message>> {
        self.with(|c| recount(c, &self.account(), poll_id, Some(names)))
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


    /// Empty a chat's history, keeping the chat row itself.
    pub fn clear_chat(&self, jid: &str) -> Result<usize> {
        self.with(|c| {
            let account = self.account();
            // The bridge keeps its copy, so what is gone has to stay gone: nothing
            // up to this moment is taken in again.
            //
            // The watermark, the index, the rows and the chat's own flags are one act. Apart, a
            // failure after the watermark is set leaves messages that are still here, no longer
            // searchable, and that the bridge will never hand back because `cleared_at` says they
            // were cleared - history nothing can restore.
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "UPDATE chats SET cleared_at = MAX(cleared_at, last_message_at, COALESCE(
                    (SELECT MAX(ts) FROM messages WHERE account = ?1 AND chat_jid = ?2), 0))
                 WHERE account = ?1 AND jid = ?2",
                params![account, jid],
            )?;
            forget_index_for_chat(&tx, &account, jid)?;
            let n = forget_messages(&tx, &account, jid)?;
            tx.execute(
                "UPDATE chats SET preview = NULL, preview_kind = NULL, unread = 0,
                    unread_count = 0 WHERE account = ?1 AND jid = ?2",
                params![account, jid],
            )?;
            tx.commit()?;
            Ok(n)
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
            let account = self.account();
            let found = pick(
                c,
                "account = ?1 AND starred = 1 ORDER BY ts DESC LIMIT ?2",
                params![account, limit.clamp(1, 500)],
            )?;
            let mut out = Vec::new();
            for message in found {
                if let Some(chat) = one_chat(c, &account, &message.chat_jid)? {
                    out.push((chat, message));
                }
            }
            Ok(out)
        })
    }

    // -- files ----------------------------------------------------------

    /// Forget where downloaded files are, for every account, and say where they
    /// were. Only files inside `dir`: something the user sent is still theirs.
    pub fn forget_files(&self, dir: &Path) -> Result<Vec<std::path::PathBuf>> {
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            let mut gone = Vec::new();
            {
                let mut st = tx.prepare("SELECT rowid, media FROM messages WHERE media LIKE '%local_path%'")?;
                let mut rows = st.query([])?;
                while let Some(r) = rows.next()? {
                    let Some(mut media) = from_json::<Media>(r.get(1)?) else { continue };
                    let Some(path) = media.local_path.take().map(std::path::PathBuf::from) else { continue };
                    if !path.starts_with(dir) {
                        continue;
                    }
                    media.state = joney_protocol::MediaState::Remote;
                    tx.execute(
                        "UPDATE messages SET media = ?2 WHERE rowid = ?1",
                        params![r.get::<_, i64>(0)?, serde_json::to_string(&media)?],
                    )?;
                    gone.push(path);
                }
            }
            tx.commit()?;
            Ok(gone)
        })
    }

    /// The paths of files this store still points at.
    ///
    /// A downloaded medium is a file plus a row that says where it is, so the cache sweep may only
    /// delete a file no row mentions. Removing one would leave a message that claims to be downloaded
    /// and opens nothing.
    pub fn referenced_files(&self) -> Result<std::collections::HashSet<String>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT media FROM messages WHERE media LIKE '%local_path%'")?;
            let mut rows = st.query([])?;
            let mut out = std::collections::HashSet::new();
            while let Some(r) = rows.next()? {
                let Some(media) = from_json::<Media>(r.get(0)?) else { continue };
                if let Some(path) = media.local_path {
                    out.insert(path);
                }
            }
            Ok(out)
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

/// The columns [`row_to_message`] reads, in its order.
const COLUMNS: &str = "id, chat_jid, sender_jid, sender_name, ts, from_me, kind, text, reply_to,
    reply_preview, media, edited_at, starred, forwarded, view_once, expires_at, ack, poll,
    location, contacts";

/// Put one message into the search index, or take it out.
///
/// Called from inside a `with`, on the connection it is given, so the index write
/// lands in the same transaction as the row write: the index can never be a step
/// ahead of the store or behind it. A message with neither text nor a file name has
/// nothing to find, so it gets no index row at all.
/// What the person typed, as a literal for FTS5.
///
/// FTS5's MATCH has a query language of its own, with `NEAR`, `-` and quotes that
/// mean things. A search box is not the place for any of it: what was typed is what
/// is looked for, so it goes in as one quoted phrase with any internal quote doubled.
fn fts_literal(query: &str) -> String {
    format!("\"{}\"", query.replace('"', "\"\""))
}

fn reindex(c: &Connection, account: &str, id: &str) -> Result<()> {
    let found: Option<(i64, String, Option<String>)> = c
        .query_row(
            "SELECT rowid, COALESCE(text, ''), media FROM messages WHERE account = ?1 AND id = ?2",
            params![account, id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((rowid, text, media)) = found else {
        return Ok(());
    };
    let filename = media
        .and_then(|raw| serde_json::from_str::<Media>(&raw).ok())
        .and_then(|m| m.filename)
        .unwrap_or_default();
    c.execute("DELETE FROM messages_fts WHERE rowid = ?1", params![rowid])?;
    if text.trim().is_empty() && filename.trim().is_empty() {
        return Ok(());
    }
    c.execute(
        "INSERT INTO messages_fts (rowid, text, filename) VALUES (?1, ?2, ?3)",
        params![rowid, text, filename],
    )?;
    Ok(())
}

/// Take one message out of the index, before its row is deleted.
fn forget_index(c: &Connection, account: &str, id: &str) -> Result<()> {
    c.execute(
        "DELETE FROM messages_fts WHERE rowid IN
            (SELECT rowid FROM messages WHERE account = ?1 AND id = ?2)",
        params![account, id],
    )?;
    Ok(())
}

/// Take a whole chat out of the index. Called before the rows go, because a
/// contentless index cannot be pruned afterwards by a subquery that no longer finds
/// anything - which is exactly how a cleared chat keeps answering searches.
fn forget_index_for_chat(c: &Connection, account: &str, jid: &str) -> Result<()> {
    c.execute(
        "DELETE FROM messages_fts WHERE rowid IN
            (SELECT rowid FROM messages WHERE account = ?1 AND chat_jid = ?2)",
        params![account, jid],
    )?;
    Ok(())
}

fn pick(c: &Connection, rest: &str, with: impl rusqlite::Params) -> Result<Vec<Message>> {
    let mut st = c.prepare(&format!("SELECT {COLUMNS} FROM messages WHERE {rest}"))?;
    let rows = st.query_map(with, row_to_message)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn one_message(c: &Connection, account: &str, id: &str) -> Result<Option<Message>> {
    let mut found = pick(c, "account = ?1 AND id = ?2", params![account, id])?.pop();
    if let Some(m) = &mut found {
        m.reactions = reactions_on(c, account, id)?;
    }
    Ok(found)
}

fn one_chat(c: &Connection, account: &str, jid: &str) -> Result<Option<Chat>> {
    Ok(c.query_row(
        "SELECT jid, kind, name, last_message_at, preview, preview_kind, archived,
                ephemeral_secs, labels, unread, unread_count, pinned, muted_until,
                draft, last_read_at
         FROM chats WHERE account = ?1 AND jid = ?2",
        params![account, jid],
        row_to_chat,
    )
    .optional()?)
}

fn reactions_on(c: &Connection, account: &str, id: &str) -> Result<Vec<Reaction>> {
    let mut st = c.prepare_cached(
        "SELECT emoji, sender_jid, sender_name, ts FROM reactions
         WHERE account = ?1 AND message_id = ?2 ORDER BY ts",
    )?;
    let rows = st.query_map(params![account, id], |r| {
        Ok(Reaction {
            emoji: r.get(0)?,
            sender_jid: r.get(1)?,
            sender_name: r.get(2)?,
            ts: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn put_reaction(c: &Connection, account: &str, id: &str, r: &Reaction) -> Result<()> {
    c.execute(
        "INSERT INTO reactions (account, message_id, sender_jid, emoji, sender_name, ts)
         VALUES (?1,?2,?3,?4,?5,?6)
         ON CONFLICT(account, message_id, sender_jid) DO UPDATE SET
            emoji = excluded.emoji, sender_name = excluded.sender_name, ts = excluded.ts",
        params![account, id, r.sender_jid, r.emoji, r.sender_name, r.ts],
    )?;
    Ok(())
}

/// Every message of a chat, and what hangs off them.
fn forget_messages(c: &Connection, account: &str, jid: &str) -> Result<usize> {
    for (table, column) in [("reactions", "message_id"), ("edits", "message_id"), ("votes", "poll_id")] {
        c.execute(
            &format!(
                "DELETE FROM {table} WHERE account = ?1 AND {column} IN
                    (SELECT id FROM messages WHERE account = ?1 AND chat_jid = ?2)"
            ),
            params![account, jid],
        )?;
    }
    Ok(c.execute(
        "DELETE FROM messages WHERE account = ?1 AND chat_jid = ?2",
        params![account, jid],
    )?)
}

/// Count a poll's votes again, with new choices if there are any.
fn recount(c: &Connection, account: &str, id: &str, names: Option<&[String]>) -> Result<Option<Message>> {
    let Some(mut message) = one_message(c, account, id)? else {
        return Ok(None);
    };
    let Some(poll) = &mut message.poll else {
        return Ok(None);
    };
    if let Some(names) = names {
        let blank = |name: &String| joney_protocol::PollOption {
            name: name.clone(),
            votes: 0,
            voters: None,
        };
        poll.options = names.iter().map(blank).collect();
    }
    let mut st = c.prepare("SELECT voter, picks FROM votes WHERE account = ?1 AND poll_id = ?2")?;
    let votes: Vec<(String, String)> = st
        .query_map(params![account, id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    poll.options.iter_mut().for_each(|o| o.votes = 0);
    poll.my_votes.clear();
    for (voter, picks) in votes {
        let picks: Vec<String> = serde_json::from_str(&picks)?;
        for option in poll.options.iter_mut().filter(|o| picks.contains(&o.name)) {
            option.votes += 1;
        }
        if voter == "me" {
            poll.my_votes = picks;
        }
    }
    write_message(c, account, &message)?;
    Ok(Some(message))
}

/// What is known about a message once `new` has been heard as well.
fn learn(old: &Message, new: &Message) -> Message {
    let mut m = new.clone();
    let or = |new: &str, old: &str| if new.is_empty() { old.to_string() } else { new.to_string() };
    m.sender_jid = or(&new.sender_jid, &old.sender_jid);
    m.sender_name = or(&new.sender_name, &old.sender_name);
    // The list has a word for a file and nothing for the rest: a poll or a place
    // comes out of it as text, a voice note as audio, a gif as video. And a
    // deleted message stays deleted, whatever a copy of it still says.
    let vague = matches!(
        (old.kind, new.kind),
        (_, MessageKind::Text)
            | (MessageKind::Voice, MessageKind::Audio)
            | (MessageKind::Gif, MessageKind::Video)
            | (MessageKind::Revoked, _)
    );
    if vague {
        m.kind = old.kind;
    }
    if old.kind == MessageKind::Revoked || new.kind == MessageKind::Revoked {
        (m.kind, m.text, m.media) = (MessageKind::Revoked, None, None);
    } else {
        if m.text.is_none() || (old.edited_at.is_some() && new.edited_at.is_none()) {
            m.text = old.text.clone();
        }
        m.media = match (&old.media, &new.media) {
            // the file is here, or it is a voice note that knows how long it is
            (Some(o), Some(n)) if o.local_path.is_some() || n.mime.is_empty() => Some(o.clone()),
            (o, n) => n.clone().or_else(|| o.clone()),
        };
    }
    let rank = |a: Ack| a as u8;
    if rank(old.ack) > rank(new.ack) {
        m.ack = old.ack;
    }
    m.starred |= old.starred;
    m.view_once |= old.view_once;
    m.forwarded = m.forwarded.max(old.forwarded);
    m.edited_at = m.edited_at.or(old.edited_at);
    m.expires_at = m.expires_at.or(old.expires_at);
    m.reply_to = m.reply_to.or_else(|| old.reply_to.clone());
    m.reply_preview = m.reply_preview.or_else(|| old.reply_preview.clone());
    // votes are counted here, so a poll that is known is never read again
    m.poll = old.poll.clone().or(m.poll);
    m.location = m.location.or_else(|| old.location.clone());
    m.contacts = m.contacts.or_else(|| old.contacts.clone());
    m
}

fn write_message(c: &Connection, account: &str, m: &Message) -> Result<()> {
    let word = |v: serde_json::Result<serde_json::Value>| v.map(|v| v.as_str().unwrap_or_default().to_string());
    c.execute(
        "INSERT INTO messages (id, chat_jid, sender_jid, sender_name, ts, from_me, kind, text,
                               reply_to, reply_preview, media, edited_at, starred, forwarded,
                               view_once, expires_at, ack, poll, location, contacts, account)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)
         ON CONFLICT(account, id) DO UPDATE SET
            sender_jid = excluded.sender_jid, sender_name = excluded.sender_name,
            ts = excluded.ts, kind = excluded.kind, text = excluded.text,
            reply_to = excluded.reply_to, reply_preview = excluded.reply_preview,
            media = excluded.media, edited_at = excluded.edited_at, starred = excluded.starred,
            forwarded = excluded.forwarded, view_once = excluded.view_once,
            expires_at = excluded.expires_at, ack = excluded.ack, poll = excluded.poll,
            location = excluded.location, contacts = excluded.contacts",
        params![
            m.id,
            m.chat_jid,
            m.sender_jid,
            m.sender_name,
            m.ts,
            m.from_me as i32,
            word(serde_json::to_value(m.kind))?,
            m.text,
            m.reply_to,
            m.reply_preview,
            opt_json(&m.media)?,
            m.edited_at,
            m.starred as i32,
            m.forwarded,
            m.view_once as i32,
            m.expires_at,
            word(serde_json::to_value(m.ack))?,
            opt_json(&m.poll)?,
            opt_json(&m.location)?,
            opt_json(&m.contacts)?,
            account,
        ],
    )?;
    Ok(())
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

    /// The same message arrives from the list and again from the socket, and
    /// the second copy must not become a second row. The answer says which copy
    /// this was, which is what lets the caller decide whether to announce it.
    #[test]
    fn the_same_message_twice_is_one_row_and_the_second_says_it_was_known() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();

        let first = msg("m1", "a@s.whatsapp.net", 100, "hello");
        assert!(
            s.upsert_message(&first).unwrap(),
            "the first copy of a message is new"
        );

        let again = msg("m1", "a@s.whatsapp.net", 100, "hello");
        assert!(
            !s.upsert_message(&again).unwrap(),
            "the second copy of the same id is known, not new"
        );

        let (rows, more) = s.messages("a@s.whatsapp.net", None, 10).unwrap();
        assert_eq!(rows.len(), 1, "one row, not two: {:?}", rows.len());
        assert_eq!(rows[0].id, "m1");
        assert!(!more, "there is nothing older behind a single message");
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

    /// A send that is confirmed leaves one row, not a pending one beside its real one.
    #[test]
    fn a_sent_message_leaves_one_row() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        let mut pending = msg("client-1", "a@s.whatsapp.net", 1_000, "hi");
        pending.ack = joney_protocol::Ack::Pending;
        s.upsert_message(&pending).unwrap();

        assert!(s.adopt_message("client-1", "real-1").unwrap(), "there was a pending row to move");
        let mut real = msg("real-1", "a@s.whatsapp.net", 1_000, "hi");
        real.ack = joney_protocol::Ack::Sent;
        s.upsert_message(&real).unwrap();

        assert!(s.message("client-1").unwrap().is_none(), "the client id is gone");
        assert_eq!(s.counts().unwrap().0, 1, "one row, not two");
        assert!(!s.adopt_message("client-1", "real-2").unwrap(), "nothing left to move");
    }

    /// A pending row that became a real one is removed; the real one stays.
    #[test]
    fn a_pending_row_with_a_real_row_is_swept() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        let mut pending = msg("client-1", "a@s.whatsapp.net", 1_000, "hi");
        pending.ack = joney_protocol::Ack::Pending;
        s.upsert_message(&pending).unwrap();
        let mut real = msg("real-1", "a@s.whatsapp.net", 31_000, "hi");
        real.from_me = true;
        real.ack = joney_protocol::Ack::Sent;
        s.upsert_message(&real).unwrap();

        let swept = s.sweep_pending().unwrap();
        assert_eq!(swept.duplicates_removed, 1, "the duplicate was found");
        assert_eq!(swept.unconfirmed, 0);
        assert!(s.message("client-1").unwrap().is_none(), "the pending row is gone");
        assert!(s.message("real-1").unwrap().is_some(), "the real row survives");
    }

    /// A pending row with nothing to match is left alone and counted.
    #[test]
    fn a_pending_row_with_no_match_survives() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        let mut pending = msg("client-1", "a@s.whatsapp.net", 1_000, "hi");
        pending.ack = joney_protocol::Ack::Pending;
        s.upsert_message(&pending).unwrap();

        let swept = s.sweep_pending().unwrap();
        assert_eq!((swept.duplicates_removed, swept.unconfirmed), (0, 1));
        assert!(s.message("client-1").unwrap().is_some(), "a row we cannot explain is not deleted");
    }

    /// The negative that makes the first one mean something: somebody else's message with the
    /// same text is not the one this pending row became.
    #[test]
    fn a_row_from_somebody_else_is_not_a_match() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        let mut pending = msg("client-1", "a@s.whatsapp.net", 1_000, "hi");
        pending.ack = joney_protocol::Ack::Pending;
        s.upsert_message(&pending).unwrap();
        let mut theirs = msg("theirs-1", "a@s.whatsapp.net", 1_000, "hi");
        theirs.ack = joney_protocol::Ack::Sent;
        theirs.from_me = false;
        s.upsert_message(&theirs).unwrap();

        let swept = s.sweep_pending().unwrap();
        assert_eq!((swept.duplicates_removed, swept.unconfirmed), (0, 1));
        assert!(s.message("client-1").unwrap().is_some());
    }

    /// Two pending rows cannot both claim one real row.
    #[test]
    fn two_pending_rows_cannot_claim_one_real_row() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        for id in ["client-1", "client-2"] {
            let mut pending = msg(id, "a@s.whatsapp.net", 1_000, "hi");
            pending.ack = joney_protocol::Ack::Pending;
            s.upsert_message(&pending).unwrap();
        }
        let mut real = msg("real-1", "a@s.whatsapp.net", 1_000, "hi");
        // A row you sent is `from_me`, and the sweep pairs a pending row only with one of yours:
        // without this the setup is a stranger's message and the pair it asks for cannot exist.
        real.from_me = true;
        real.ack = joney_protocol::Ack::Sent;
        s.upsert_message(&real).unwrap();

        let swept = s.sweep_pending().unwrap();
        assert_eq!(swept.duplicates_removed, 1, "one of them is the duplicate");
        assert_eq!(swept.unconfirmed, 1, "the other has no real row left to claim");
        assert!(s.message("real-1").unwrap().is_some(), "the real row is never the one deleted");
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
    fn a_thinner_copy_teaches_nothing_wrong() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        let mut full = msg("m1", "a@s.whatsapp.net", 1, "");
        full.text = None;
        full.kind = MessageKind::Voice;
        full.media = Some(Media { seconds: Some(9), local_path: Some("x.ogg".into()), ..Default::default() });
        assert!(s.upsert_message(&full).unwrap(), "new the first time");
        s.set_ack(&["m1".into()], Ack::Played).unwrap();

        let mut thin = msg("m1", "a@s.whatsapp.net", 1, "");
        thin.text = None;
        thin.kind = MessageKind::Audio;
        thin.media = Some(Media::default());
        thin.reactions = vec![Reaction { emoji: "🔥".into(), sender_jid: "u".into(), sender_name: "U".into(), ts: 2 }];
        assert!(!s.upsert_message(&thin).unwrap(), "and not the second");

        let got = &s.messages("a@s.whatsapp.net", None, 5).unwrap().0[0];
        assert_eq!((got.kind, got.ack), (MessageKind::Voice, Ack::Played));
        assert_eq!(got.media.as_ref().unwrap().local_path.as_deref(), Some("x.ogg"));
        assert_eq!(got.reactions.len(), 1, "a page comes with its reactions");

        s.mark_revoked("m1").unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 1, "secret")).unwrap();
        assert!(s.message("m1").unwrap().unwrap().text.is_none(), "deleted stays deleted");
    }

    /// A message with a body, in a chat, indexed by its own upsert.
    fn a_store_with_one_message() -> (Store, String, String) {
        let store = Store::in_memory().unwrap();
        store.set_account("acct");
        let chat = String::from("9199@s.whatsapp.net");
        let mut message = Message::new("m1", chat.clone(), 1_000);
        message.text = Some(String::from("hello there"));
        assert!(store.upsert_message(&message).unwrap(), "it is new");
        (store, chat, String::from("m1"))
    }

    #[test]
    fn clearing_a_chat_takes_its_messages_out_of_the_index() {
        let (store, chat, _) = a_store_with_one_message();
        assert_eq!(store.search(Some(&chat), "hello", 10).unwrap().len(), 1);
        store.clear_chat(&chat).unwrap();
        assert!(
            store.search(Some(&chat), "hello", 10).unwrap().is_empty(),
            "a cleared chat must not keep answering searches"
        );
    }

    #[test]
    fn a_revoked_message_leaves_the_index() {
        let (store, chat, id) = a_store_with_one_message();
        store.mark_revoked(&id).unwrap();
        assert!(
            store.search(Some(&chat), "hello", 10).unwrap().is_empty(),
            "a message deleted for everyone must stop being findable"
        );
    }

    #[test]
    fn an_edited_message_is_found_by_its_new_text_and_not_its_old() {
        let (store, chat, id) = a_store_with_one_message();
        store.edit_text(&id, "goodbye then", 2_000).unwrap();
        assert!(store.search(Some(&chat), "hello", 10).unwrap().is_empty(), "the old text is gone");
        assert_eq!(store.search(Some(&chat), "goodbye", 10).unwrap().len(), 1);
    }

    #[test]
    fn a_deleted_message_leaves_the_index() {
        let (store, chat, id) = a_store_with_one_message();
        store.delete_message(&id).unwrap();
        assert!(store.search(Some(&chat), "hello", 10).unwrap().is_empty());
    }

    #[test]
    fn a_fragment_of_a_word_still_finds_it() {
        let (store, chat, _) = a_store_with_one_message();
        assert_eq!(
            store.search(Some(&chat), "ell", 10).unwrap().len(),
            1,
            "the trigram index is what keeps a half-word search working"
        );
    }

    #[test]
    fn a_message_is_found_by_its_file_name() {
        let store = Store::in_memory().unwrap();
        store.set_account("acct");
        let chat = String::from("9199@s.whatsapp.net");
        let mut message = Message::new("m2", chat.clone(), 1_000);
        message.media = Some(Media {
            filename: Some(String::from("holiday-photo.jpg")),
            ..Default::default()
        });
        store.upsert_message(&message).unwrap();
        assert_eq!(store.search(Some(&chat), "holiday", 10).unwrap().len(), 1);
    }

    #[test]
    fn a_two_character_query_still_answers() {
        let (store, chat, _) = a_store_with_one_message();
        assert_eq!(
            store.search(Some(&chat), "he", 10).unwrap().len(),
            1,
            "the index cannot answer this, so the bounded scan does"
        );
    }

    #[test]
    fn a_search_does_not_answer_for_another_chat() {
        let (store, chat, _) = a_store_with_one_message();
        assert!(store.search(Some("1@s.whatsapp.net"), "hello", 10).unwrap().is_empty());
        assert_eq!(store.search(None, "hello", 10).unwrap().len(), 1);
        assert_eq!(store.search(Some(&chat), "hello", 10).unwrap().len(), 1);
    }

    #[test]
    fn starred_messages_come_with_their_chat() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 1, "x")).unwrap();
        s.set_star("m1", true).unwrap();
        let found = s.starred(10).unwrap();
        assert_eq!((found[0].0.name.as_str(), found[0].1.id.as_str()), ("Chat", "m1"));
    }

    #[test]
    fn a_cleared_chat_stays_clear() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 5, "x")).unwrap();
        assert_eq!(s.clear_chat("a@s.whatsapp.net").unwrap(), 1);
        assert!(!s.upsert_message(&msg("m1", "a@s.whatsapp.net", 5, "x")).unwrap());
        assert!(s.upsert_message(&msg("m2", "a@s.whatsapp.net", 6, "y")).unwrap());
        assert_eq!(s.messages("a@s.whatsapp.net", None, 9).unwrap().0.len(), 1);
    }

    #[test]
    fn votes_are_counted_and_can_be_taken_back() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("g@g.us")).unwrap();
        let mut m = msg("p", "g@g.us", 1, "");
        m.kind = MessageKind::Poll;
        let option = |n: &str| joney_protocol::PollOption { name: n.into(), votes: 0, voters: None };
        m.poll = Some(Poll { question: "?".into(), options: vec![option("a"), option("b")], max_answers: 1, my_votes: vec![] });
        s.upsert_message(&m).unwrap();
        s.vote("p", "u1", false, &["a".into()]).unwrap();
        let poll = s.vote("p", "x", true, &["a".into()]).unwrap().unwrap().poll.unwrap();
        assert_eq!((poll.options[0].votes, poll.my_votes), (2, vec!["a".to_string()]));
        let poll = s.vote("p", "u1", false, &[]).unwrap().unwrap().poll.unwrap();
        assert_eq!(poll.options[0].votes, 1);
        assert!(s.vote("nope", "u1", false, &[]).unwrap().is_none());
    }

    /// The search index is an FTS5 table. A sqlite built without FTS5 cannot create
    /// one at all, so the store would fail to open and the failure would look like a
    /// broken schema rather than a missing compile option. This asks the build itself,
    /// in the one place that can, before anything else depends on the index existing.
    #[test]
    fn this_sqlite_can_do_fts5() {
        let s = Store::in_memory().unwrap();
        let compiled: i64 = s
            .with(|c| {
                Ok(c.query_row("SELECT sqlite_compileoption_used('ENABLE_FTS5')", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(
            compiled, 1,
            "this sqlite was built without FTS5: the search index cannot exist and every \
             search would have to scan"
        );
        let tables: i64 = s
            .with(|c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'messages_fts'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(tables, 1, "an open store has no messages_fts table");
    }

    /// The rule the search path exists for: a search never holds the store's lock for its
    /// length. A write on another thread has to make progress while a search runs.
    ///
    /// The wait is bounded everywhere, so a regression fails here instead of hanging the
    /// suite. The negative is worth proving in the window: make `search` hold the lock for
    /// its whole length and this must fail with `during == 0`.
    #[test]
    fn a_write_during_a_search_still_finishes() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        use std::sync::mpsc;
        use std::time::Duration;

        let s = std::sync::Arc::new(Store::in_memory().unwrap());
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        for i in 0..2000 {
            s.upsert_message(&msg(
                &format!("m{i}"),
                "a@s.whatsapp.net",
                i,
                "the quick brown fox",
            ))
            .unwrap();
        }

        let go = std::sync::Arc::new(AtomicBool::new(false));
        let writes = std::sync::Arc::new(AtomicU64::new(0));
        let (tx, rx) = mpsc::channel::<()>();
        {
            let s = s.clone();
            let go = go.clone();
            let writes = writes.clone();
            std::thread::spawn(move || {
                while !go.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                for i in 0..2000 {
                    if s.upsert_message(&msg(
                        &format!("during{i}"),
                        "a@s.whatsapp.net",
                        1_000_000 + i,
                        "written while a search is running",
                    ))
                    .is_err()
                    {
                        return;
                    }
                    writes.fetch_add(1, Ordering::SeqCst);
                    let _ = tx.send(());
                }
            });
        }

        go.store(true, Ordering::SeqCst);
        // Let the writer get going, so the measurement below is about the search and not
        // about how long a thread takes to start.
        std::thread::sleep(Duration::from_millis(50));
        let before = writes.load(Ordering::SeqCst);
        let hits = s.search(None, "quick", 2000).unwrap();
        let during = writes.load(Ordering::SeqCst) - before;

        assert!(
            !hits.is_empty(),
            "the search found the messages it was searching for"
        );
        assert!(
            during > 0,
            "no write landed while the search ran, so it held the lock for its length \
             ({before} writes had landed before it started)"
        );
        // Drain what the writer sent, so it is never blocked on a full channel.
        while rx.try_recv().is_ok() {}
    }

    #[test]
    fn search_ignores_case_in_any_alphabet() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        s.upsert_chat(&chat("b@s.whatsapp.net")).unwrap();
        s.upsert_message(&msg("m1", "a@s.whatsapp.net", 1, "ПРИВЕТ 100%")).unwrap();
        s.upsert_message(&msg("m2", "b@s.whatsapp.net", 2, "привет")).unwrap();
        assert_eq!(s.search(None, "Привет", 10).unwrap().len(), 2);
        assert_eq!(s.search(Some("a@s.whatsapp.net"), "привет", 10).unwrap().len(), 1);
        assert_eq!(s.search(None, "0%", 10).unwrap().len(), 1);
        assert!(s.search(None, "  ", 10).unwrap().is_empty());
    }

    #[test]
    fn around_a_moment() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        for i in 0..10 {
            s.upsert_message(&msg(&format!("m{i}"), "a@s.whatsapp.net", i, "t")).unwrap();
        }
        let (page, more) = s.around("a@s.whatsapp.net", 5, 4).unwrap();
        let ids: Vec<_> = page.iter().map(|m| m.id.as_str()).collect();
        assert_eq!((ids, more), (vec!["m6", "m5", "m4", "m3"], true));
        assert_eq!(s.span("a@s.whatsapp.net").unwrap(), Some((0, 9)));
        assert_eq!(s.span("nobody").unwrap(), None);
    }

    #[test]
    fn only_joneys_own_files_are_forgotten() {
        let s = Store::in_memory().unwrap();
        s.upsert_chat(&chat("a@s.whatsapp.net")).unwrap();
        for (id, path) in [("m1", "cache/a.jpg"), ("m2", "holiday/a.jpg")] {
            let mut m = msg(id, "a@s.whatsapp.net", 1, "x");
            m.media = Some(Media { local_path: Some(path.into()), state: joney_protocol::MediaState::Ready, ..Default::default() });
            s.upsert_message(&m).unwrap();
        }
        assert_eq!(s.forget_files(Path::new("cache")).unwrap(), vec![Path::new("cache/a.jpg")]);
        assert!(s.message("m1").unwrap().unwrap().media.unwrap().local_path.is_none());
        assert!(s.message("m2").unwrap().unwrap().media.unwrap().local_path.is_some());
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

    /// The indexes a big-table query depends on, checked by name.
    ///
    /// A query that scans a few hundred test rows is instant and a scan of a real history is not, so
    /// nothing in the rest of this suite can catch a dropped index. This is the one place that says
    /// which names have to exist.
    #[test]
    fn the_queries_that_could_scan_a_big_table_have_an_index() {
        let path = std::env::temp_dir().join(format!("joney-indexes-{}.sqlite3", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let store = Store::open(&path).expect("a store");
        let names: Vec<String> = store
            .with(|c| {
                let mut st = c.prepare(
                    "SELECT name FROM sqlite_master WHERE type = 'index'
                       AND tbl_name IN ('messages', 'edits') ORDER BY name",
                )?;
                let rows = st.query_map([], |r| r.get::<_, String>(0))?;
                Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
            })
            .expect("the index list");
        for wanted in [
            "messages_by_chat",       // a thread, newest first
            "messages_by_starred",    // the starred list
            "messages_pending",       // sweep_pending, at every start
            "messages_with_local_file", // referenced_files, after every download
            "edits_by_message",       // the edit history behind one message
        ] {
            assert!(
                names.iter().any(|n| n == wanted),
                "{wanted} is missing: a query that needs it would scan the whole table. Have: {names:?}"
            );
        }
        let _ = std::fs::remove_file(&path);
    }

    /// A store written by an older build opens, gains what it is missing, and keeps every row.
    ///
    /// This is the upgrade path, and it is the thing that has to be right before any of tonight's
    /// work reaches a real history: the schema above is a set of `CREATE TABLE IF NOT EXISTS`, which
    /// leaves an existing table exactly as it is. An old store keeps its old shape, so every column
    /// added since has to be added by `migrate` or the first read that names one fails - on his
    /// laptop, with his messages in it, which is the one dataset nothing here has touched.
    #[test]
    fn an_older_store_opens_gains_what_it_is_missing_and_keeps_its_rows() {
        let path = std::env::temp_dir().join(format!("joney-upgrade-{}.sqlite3", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            // A store from before the columns in `ADDED_COLUMNS`: the tables with only the columns
            // a thread needed to draw, and no indexes at all.
            let old = rusqlite::Connection::open(&path).expect("an old store");
            old.execute_batch(
                "CREATE TABLE chats (
                     account TEXT NOT NULL DEFAULT '', jid TEXT NOT NULL, kind TEXT NOT NULL,
                     name TEXT NOT NULL DEFAULT '', last_message_at INTEGER NOT NULL DEFAULT 0,
                     preview TEXT, preview_kind TEXT, archived INTEGER NOT NULL DEFAULT 0,
                     PRIMARY KEY (account, jid));
                 CREATE TABLE messages (
                     account TEXT NOT NULL DEFAULT '', id TEXT NOT NULL, chat_jid TEXT NOT NULL,
                     sender_jid TEXT NOT NULL DEFAULT '', sender_name TEXT NOT NULL DEFAULT '',
                     ts INTEGER NOT NULL, from_me INTEGER NOT NULL DEFAULT 0,
                     kind TEXT NOT NULL DEFAULT 'text', text TEXT, reply_to TEXT, media TEXT,
                     ack TEXT NOT NULL DEFAULT 'sent',
                     PRIMARY KEY (account, id));
                 INSERT INTO chats (account, jid, kind, name, last_message_at)
                     VALUES ('10@s.whatsapp.net', '20@s.whatsapp.net', 'dm', 'Ana', 5);
                 INSERT INTO messages (account, id, chat_jid, ts, text)
                     VALUES ('10@s.whatsapp.net', 'M1', '20@s.whatsapp.net', 5, 'hello from before');",
            )
            .expect("the old schema");
        }

        let store = Store::open(&path).expect("an old store opens");
        store.set_account("10@s.whatsapp.net");

        let columns: Vec<String> = store
            .with(|c| {
                let mut st = c.prepare("SELECT name FROM pragma_table_info('messages')")?;
                let rows = st.query_map([], |r| r.get::<_, String>(0))?;
                Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
            })
            .expect("the column list");
        for wanted in ["starred", "deleted", "client_id", "poll", "location", "contacts"] {
            assert!(
                columns.iter().any(|c| c == wanted),
                "{wanted} was not added to the old table: {columns:?}"
            );
        }

        // Nothing was lost, and a column that did not exist reads as its default rather than
        // failing the query.
        let chats = store.chats(false).expect("the chat list reads");
        assert_eq!(chats.len(), 1, "the chat written before the upgrade is still there");
        assert_eq!(chats[0].name, "Ana");
        assert!(!chats[0].unread, "an added column gets its default on an old row");
        let (messages, more) = store
            .messages("20@s.whatsapp.net", None, 10)
            .expect("the thread reads");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].text.as_deref(), Some("hello from before"));
        assert!(!more, "one message is one page");

        // And the indexes the upgrade is for are built on the old tables.
        let indexes: Vec<String> = store
            .with(|c| {
                let mut st = c.prepare(
                    "SELECT name FROM sqlite_master WHERE type = 'index'
                       AND tbl_name IN ('messages', 'edits')",
                )?;
                let rows = st.query_map([], |r| r.get::<_, String>(0))?;
                Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
            })
            .expect("the index list");
        for wanted in ["messages_by_chat", "messages_pending", "messages_with_local_file"] {
            assert!(
                indexes.iter().any(|n| n == wanted),
                "{wanted} was not built on the old table: {indexes:?}"
            );
        }
        let _ = std::fs::remove_file(&path);
    }
}
