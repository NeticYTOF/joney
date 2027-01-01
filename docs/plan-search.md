# Plan: search that does not stop the client

1 January 2027, against `2440238`. Written, not applied: it goes in after the window
that compiles the fourteen commits of 1 January. The finding it answers is the first
section of `docs/open-findings.md`.

## What is wrong, in one paragraph

`store.rs::search` prepares a `SELECT` over `messages` with no `LIMIT`, walks every
row for the account or the chat, lowercases the text, parses each row's media JSON and
compares in memory, all inside `with(...)`, which holds the store's single mutex. So
one search is a full scan, a JSON parse per row, and a daemon that answers nothing
else until it finishes. On a large history the person sees a client that has stopped.

## Does the sqlite in this build have FTS5

Yes, checked rather than assumed. `Cargo.toml:43` asks for
`rusqlite = { version = "0.37", features = ["bundled"] }`, which pulls
`libsqlite3-sys 0.35.0`, and its bundled build compiles sqlite with
`-DSQLITE_ENABLE_FTS5` (`build.rs:132`, alongside FTS3/4, JSON1 and RTREE). That is
the path this workspace takes, so FTS5 is compiled in.

One line settles it at runtime the first time the window runs anything, and it belongs
in the test that opens a store:
`SELECT sqlite_compileoption_used('ENABLE_FTS5')` answers 1. If it ever answers 0, the
fallback at the end of this file is what gets built instead.

## The index

One FTS5 table, keyed by the message's rowid so nothing has to be joined on a string:

```sql
CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
    text,
    filename,
    content='',
    tokenize='trigram'
);
```

- `tokenize='trigram'` rather than the default `unicode61`, because the search that
  exists today is a substring match and a trigram index keeps that true: `MATCH 'ell'`
  finds "hello". `unicode61` would quietly change what the search means, and a person
  who searches for half a word would stop finding it.
- `content=''` makes it a contentless index: it stores only the index, not a second
  copy of every message. That is the whole point for a client that is meant to be
  small, and it costs the ability to read the text back out of the index, which
  nothing needs - the rows come from `messages`.
- Trigram tokenising needs at least three characters to be useful. A query of one or
  two characters falls back to the bounded `LIKE` path described below.

**Maintenance, and every place it has to happen.** A contentless table cannot be
updated in place, so each write does a delete and an insert:

- `upsert_message`: after the row is written, `DELETE FROM messages_fts WHERE rowid = ?`
  then `INSERT INTO messages_fts(rowid, text, filename) VALUES (?,?,?)`, with the
  filename taken from the media JSON when there is one.
- `edit_text`: the same pair, with the new text.
- `delete_message`: `DELETE FROM messages_fts WHERE rowid = ?`.
- `mark_revoked`: the text is gone from the row, so the index row goes too.
- `remove_chat` and the clear path: delete every index row for that chat's messages.
  This is the one that will be forgotten, and forgetting it means a deleted chat keeps
  answering searches.
- A row with neither text nor a filename gets no index row at all.

The deletes and inserts go in the same transaction as the row write, so the index can
never be a step ahead of or behind the store.

## The query, and the rule that matters more than the index

Two phases, and the lock is held for neither of them for long:

1. Under the lock: `SELECT rowid FROM messages_fts WHERE messages_fts MATCH ?1
   ORDER BY rank LIMIT ?2`, with a cap of a few hundred candidates. This is index
   work only: no message rows are read and no JSON is parsed.
2. Release the lock. Take the candidate rowids in batches (fifty at a time), and for
   each batch re-take the lock, `SELECT ... FROM messages WHERE rowid IN (...) AND
   account = ? AND (? IS NULL OR chat_jid = ?)`, and release it again.

The rule: a search never holds the store's mutex across its own work. Between batches
the daemon answers everything else, including the write of an incoming message. A
search that takes ten batches is ten short waits rather than one long stall.

`SearchAll` keeps its own shape: a bounded number of hits, newest first, with the chat
names filled in afterwards from a separate read rather than inside the scan.

## The migration for a store that already exists

The table is additive, so nothing is dropped and the old file stays usable by an older
build:

1. `init` creates `messages_fts` if it is not there, and writes
   `meta['fts_state'] = 'empty'` when it has just created it.
2. A backfill task starts beside the link, not before it: search works during the
   backfill, it just finds only what has been indexed so far. It walks `messages` by
   rowid in batches of five hundred, inserting index rows, and after each batch writes
   `meta['fts_state'] = 'to:<rowid>'`. An interrupted backfill resumes from that
   number rather than starting again.
3. A message written while the backfill is running maintains its own index row through
   the upsert path above, so the backfill's range and the live writes cannot leave a
   hole: the upsert is an `INSERT OR REPLACE` by rowid, so meeting the same row twice
   is not a duplicate.
4. When the walk reaches the end, `meta['fts_state'] = 'done'`. One notice when it
   starts and one when it finishes, because a search that finds less than it should
   during the first minutes is worth saying once rather than being discovered.

The first start after this change therefore does one extra pass over the store in the
background. On a store of a hundred thousand messages that is seconds of I/O, spread
across batches so the client stays responsive while it happens.

## The fallback, if FTS5 were ever unavailable

A lowercased copy column (`text_lower`) filled at write time, an index on it, and
`LIKE '%' || ?1 || '%'` with a `LIMIT`. That is still a scan - sqlite cannot index a
leading-wildcard `LIKE` - so it is cheaper by a constant factor, not by a complexity
class, and it would be dishonest to call it fixed. It is worth having as the
documented fallback precisely so nobody reaches for it as if it solved the problem.

## Tests

1. A message inserted is found by a word in its text, and by a fragment of it
   (`ell` finds "hello"), which is what proves the trigram choice.
2. A message inserted with a filename and no text is found by its filename.
3. After `edit_text`, the old text no longer matches and the new one does.
4. After `delete_message`, it no longer matches.
5. After the chat is removed, nothing in it matches - the case that is easiest to
   forget.
6. A query of two characters still answers, through the fallback path.
7. A store built with rows already in it gets a backfill that indexes them, and a
   backfill interrupted after one batch resumes rather than starting over: set
   `fts_state` to `to:<rowid>`, run it, and check that the rows before that rowid are
   not re-indexed and the ones after it are.
8. **The one that keeps the rule honest:** with a store of several thousand messages,
   a search in one task and an `upsert_message` in another must both finish, and the
   write must not wait for the whole search. A timeout on the write is enough: if it
   does not complete while the search is running, the lock is being held and the test
   fails.

## What this costs

- Disk: the trigram index is the largest thing in the store, larger than the messages
  it indexes for short messages. That is the price of substring search being fast, and
  it is a cache that can be rebuilt.
- One background pass on first start after the change.
- The search's meaning is now "contains, with at least three characters". Below three
  characters it is the old bounded scan, and it says so in the code rather than
  pretending the two paths are the same.
