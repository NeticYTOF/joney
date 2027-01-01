# Pending rows: stop making duplicates, and sweep the ones that exist

Written 1 January. Ready to execute in a window without deciding anything: every choice below is
made here, with the reason, so the window types it and runs the tests.

## The defect

`finish_send` (`commands.rs`) finishes a send with two operations that can fail independently:

```rust
if let Err(err) = daemon.store.delete_message(client_id) { warn }
let message = keep_sent(daemon, message);      // upsert_message under the bridge's real id
```

The optimistic row was stored under the **client id** (`Message::new(client_id.clone(), ...)`,
`ack = Pending`). The real row is stored under the **bridge id**. Nothing on the real row records
the client id, so the two rows are only related by having been written in the same function.

If the delete fails, both rows stay. The next start reads both and the message renders twice, once
of them pending forever. The failure branch has the same hole: a failed delete leaves the pending
row with nothing left to remove it.

## Part 1: stop creating them

Add to `store.rs`, beside `delete_message`:

```rust
/// Move a pending row onto the id the bridge gave the message, so there is one row
/// from the moment the send is confirmed. Returns false when there was no pending row.
pub fn adopt_message(&self, client_id: &str, real_id: &str) -> Result<bool>
```

Inside one transaction, in this order:

1. `UPDATE reactions SET message_id = ?2 WHERE account = ?1 AND message_id = ?1`
2. `UPDATE messages SET id = ?2 WHERE account = ?1 AND id = ?1`, and take `rows_affected`
3. `forget_index(c, &account, client_id)` - the search index entry for the old id goes; the row is
   reindexed when `upsert_message` writes it under the new id.

Return `Ok(rows_affected > 0)`.

In `finish_send`'s `Ok(sent)` branch, replace the delete-then-insert with adopt-then-insert:

```rust
match daemon.store.adopt_message(client_id, &message.id) {
    Ok(_) => {}
    Err(err) => {
        tracing::warn!(error = %err, client_id = %client_id, "a pending row could not be moved to its real id");
    }
}
let message = keep_sent(daemon, message);
```

`keep_sent` already upserts under `message.id`, so after an adopt it updates the same row in place;
when there was no pending row it inserts one. Exactly one row either way. If the adopt itself
fails, the upsert still runs and the startup sweep cleans up what is left - which is why the sweep
stays.

## Part 2: the startup sweep

Add to `store.rs`:

```rust
pub struct Swept { pub duplicates_removed: usize, pub unconfirmed: usize }
pub fn sweep_pending(&self) -> Result<Swept>
```

Called once in the daemon's startup path, **after migrations and before the bridge connects**, so
no live send can race it.

1. Read every pending row for this account:
   `SELECT id, chat_jid, ts, kind, text, media FROM messages WHERE account = ?1 AND ack = 'pending'`
   (`'pending'` is the stored form: `set_ack` writes `serde_json` of `Ack`, so the column holds
   `pending`, `sent`, `delivered`, `read`, `played`.)
2. For each, look for the real row it became:
   `SELECT id FROM messages WHERE account = ?1 AND chat_jid = ?2 AND from_me = 1 AND ack <> 'pending'
    AND kind = ?3 AND text IS ?4 AND abs(ts - ?5) <= 120000 ORDER BY abs(ts - ?5) LIMIT 1`
   with `?4` bound as `NULL` when the pending row's text is NULL, so a media message matches on a
   NULL text rather than on the string "null". Track the real ids already claimed by an earlier
   pending row in a `HashSet` and skip them, so two pending rows can never both claim one real row.
3. **Match found:** `delete_message(pending_id)` and count `duplicates_removed`.
4. **No match:** leave the row alone and count `unconfirmed`. Do not invent an ack variant for it:
   `Ack` has no `Failed`, adding one is a protocol change the interface has to render, and "we do not
   know whether this was sent" is exactly what a pending row already says. The count is reported.
5. Return the counts. The caller logs
   `tracing::warn!(duplicates_removed, unconfirmed, "pending rows swept")`
   and, when either count is non-zero, emits one `Event::Notice` at `NoticeLevel::Warn`:
   "N messages from before the last stop were still marked as sending" (duplicates) and
   "N messages may or may not have been sent" (unconfirmed). On a cold start nobody is subscribed
   yet, so the log line is the durable record and the notice is the best effort.

### The one heuristic, and why it is acceptable

The match is chat, sender, kind, text and a two-minute window - there is no client id on the real
row to match on. A false match deletes a pending row that belonged to a different send of the same
text in the same chat within two minutes; the visible result is that one of two identical rows
disappears. A miss leaves the status quo. Both outcomes are better than rendering twice, and Part 1
means new data cannot produce a duplicate at all, so the sweep only ever sees history.

## Part 3: tests, written with the change

- `a_sent_message_leaves_one_row` - fake bridge accepts a send; assert one row under the bridge id
  and no row under the client id.
- `a_pending_row_with_a_real_row_is_swept` - insert a pending row and a real row with the same chat,
  kind and text, ts 30 s apart; sweep; assert the real row survives and the pending one is gone.
- `a_pending_row_with_no_match_survives` - one pending row, nothing else; sweep; assert the row is
  still there and `unconfirmed == 1`.
- `a_row_from_somebody_else_is_not_a_match` - the negative that makes the first one mean something:
  a real row with the same text, `from_me = 0`; sweep; assert the pending row survives.
- `two_pending_rows_cannot_claim_one_real_row` - two pending rows and one real row; assert exactly
  one is removed and one survives as unconfirmed.

Each of these runs against the fake bridge in `tests/bridge.rs` and the temp store it already builds;
no new harness.

## Order in the window

1. `adopt_message` and its unit test.
2. `finish_send` switched over; `a_sent_message_leaves_one_row`.
3. `sweep_pending` and its three tests, then the startup call.
4. Run the daemon suite; the fake bridge's refusal of `limit > 100` and its empty `device_id` are
   unchanged by this.

If anything in the window finds that `reactions.message_id` has a foreign key or an index that
rejects the update, stop and report rather than working around it: the store has no `PRAGMA
foreign_keys` in the migration, but that is worth confirming at the first error, not assuming.
