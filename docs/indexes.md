# Indexes: every query, what it needs, and whether it has one

Written at the end of 1 January, after the media cache work. The store's test data is a few hundred
rows, so a query that scans everything is instant here and is a stall on a real history - the one
dataset none of this has touched. This is the list of queries that could scan, the index each one
needs, and the ones that were missing.

## What the store has

| Table | Index | Covers |
|---|---|---|
| `messages` | primary key `(account, id)` | one message by id, and the rowid lookups after a search |
| `messages` | `messages_by_chat (account, chat_jid, ts DESC, id DESC)` | a thread page, `span`, `around`, `incoming_since` |
| `messages` | `messages_by_starred (account, starred, ts DESC)` | the starred list |
| `messages` | `messages_pending (account, chat_jid) WHERE ack = 'pending'` | **added tonight**: `sweep_pending`, at every start |
| `messages` | `messages_with_local_file (account) WHERE media LIKE '%local_path%'` | **added tonight**: `referenced_files`, after every download |
| `messages` | FTS5 trigram index `messages_fts` | search, by substring |
| `chats` | primary key `(account, jid)` | one chat, and every flag update |
| `reactions` | primary key `(account, message_id, sender_jid)` | the reactions on a message, and the delete of one person's |
| `edits` | `edits_by_message (account, message_id, at DESC)` | **added tonight**: the edit history behind one message |
| `votes` | primary key `(account, poll_id, voter)` | the tally for a poll |
| `contacts` | primary key `(account, jid)` | a contact's saved name |
| `labels` | primary key `(id)` | the label list |
| `accounts` | primary key `(device_id)` | the slots |

## The three that were missing

**`sweep_pending` ran a full scan of `messages` at every start.** It looks for rows whose `ack` is
still `pending` so a send that was confirmed but never had its pending twin removed does not render
twice. Nothing indexed `ack`, so every start walked every message he has. A partial index keeps the
cost proportional to what it is about: a handful of pending rows rather than the whole table.

**`referenced_files` ran a full scan at every download.** The media cache may only delete a file the
store does not point at, so after each download it asks which paths are still referenced - and the
only way it could ask was `media LIKE '%local_path%'` over every row. On a history of a few hundred
thousand messages that is a scan per photo. The partial index holds only the rows that have a local
path, which is thousands rather than everything.

SQLite uses a partial index when the query's own `WHERE` matches the index's. That is why the
predicates in the schema are written exactly as the queries write them - `ack = 'pending'` and
`media LIKE '%local_path%'` - and why changing either one in the query without changing it here
silently goes back to a scan.

**The edits lookup had no index at all.** `edits WHERE account = ? AND message_id = ? ORDER BY at
DESC` scanned the table for every message a thread drew. The table is small, which is why it never
showed, but the fix is one line.

## What is deliberately not indexed

- **The chat list order.** `chats WHERE account = ? AND archived = ? ORDER BY pinned DESC,
  last_message_at DESC` scans the account's chats and sorts them. A chat list is thousands of rows at
  most, and the sort is over integers, so an index would cost a write on every message that moves a
  chat up and buy a sort of a few thousand rows. Not worth it until a measurement says otherwise.
- **Contacts by name.** `ORDER BY name` over an address book is a sort of a few thousand strings, on a
  screen that opens rarely.
- **`deleted = 0` on the thread query.** The chat index cannot filter on it, so a page reads rows and
  skips the deleted ones. Deleted rows are rare - `delete_local` and nothing else - and adding the
  flag to the index would widen every entry to save skipping a handful.

## The cost of adding these

A store opened for the first time after this builds three indexes, and on a real history that is a
pause at startup - a scan once, rather than a scan forever. It happens inside `Store::open`, before
anything else runs, and `CREATE INDEX IF NOT EXISTS` means it happens once per store.

## How this stays true

`the_queries_that_could_scan_a_big_table_have_an_index` in `store.rs` checks the five names a
big-table query depends on. Nothing else in the suite can catch a dropped index, because a scan of a
few hundred rows is instant. The list of names is the contract: a query that needs a new one adds its
name there.
