# Reading back the work that has not been compiled

Everything from `12ae6c6` to `c124aa5` was written without a compiler. This is the read-back: the
pending-row work, the zero-means-unknown change, the media-kind fix, the socket notice and the tests
that were un-ignored. It found two things that matter and one that needs a decision.

## 1. `Swept` was declared inside `impl Store`, which is a parse error (fixed)

The struct went in between `adopt_message` and `sweep_pending`, four spaces in. An inherent impl may
contain associated functions and associated constants; the reference says so in as many words
("Inherent implementations can contain associated functions (including methods) and associated
constants"), and a `struct` item there is a parse error, not a lint. Nothing else in the crate was
going to compile until it moved.

It is at module level now, immediately before `impl Store`. No other change was needed: the method
returns it by value and `state.rs` reads its fields without naming the type.

## 2. A live media message got the right kind and no media row (fixed)

`message_from_payload` decides the kind twice over: `media_kind` from the five legacy keys
(`p.image`, `p.video`, `p.audio`, `p.document`, `p.sticker`), and then `kind`, which falls back to
`kind_of_message(mime, ptt, gif)` when none of them is set. The row's `Media` was built from
`media_kind`:

    let media = media_kind.map(|kind| Media { kind, mime: ..., ... });

The bridge sets none of those five keys - that is `docs/bridge-review.md` chunk 4, and the reason
`12ae6c6` exists - so on the live path `media_kind` is always `None`. The kind came out right and the
media row was always dropped. From the consumers: the thread draws no media block (`ui/talk.rs` guards
on `m.media`), so no file name, size or duration; `preview_for` cannot say "voice note 1:15"; and the
download path fills in a `Media::default()`, whose `kind` is `Image` because that is the enum's
default - so a downloaded voice note's media row says Image while the message says Voice.

The media kind now follows the same decision the kind did:

    let media_kind = media_kind.or_else(|| media_kind_of(kind));

and `media_kind_of` is the `MessageKind -> MediaKind` match that was already there for the other
direction. The two cannot drift because there is one decision now.

The test that should have caught this was one assertion short.
`media_is_known_from_the_mime_type_the_bridge_actually_sends` asserted `message.kind` for five mime
types and never asked whether a media row existed. It asserts the row now, and its mime, and that a
payload with no mime type still has no media row.

## 3. Fix 6's test is still ignored, and its reason is now false (open)

`a_read_error_is_not_silent` still carries `#[ignore = "fix 6 not landed"]`. Fix 6 landed in
`b79028f`: the read-error arm emits a warn `Notice` before it closes the connection.
`docs/plan-socket-fixes.md` step 2 says "write fix 6's notice, un-ignore its test, run". Half of that
step is done, and the notice is the only one of the three socket changes with no running test.

The choice at the window: un-ignore it and let it speak, or record why it stays ignored. Leaving a
stale reason on it is the one option that costs the next reader a wrong belief.

## What would still pass with the fix removed

Read against the question "does this test fail if the change is reverted":

| Test | Fails without its fix? |
|---|---|
| `store::a_sent_message_leaves_one_row` | yes - it calls `adopt_message` and asserts its return |
| `store::a_pending_row_with_a_real_row_is_swept` | yes - the sweep's counts are the assertion |
| `store::a_pending_row_with_no_match_survives` | yes - the negative half |
| `store::a_row_from_somebody_else_is_not_a_match` | yes - `from_me = 0` is the whole point |
| `store::two_pending_rows_cannot_claim_one_real_row` | yes - the `claimed` set is the whole point |
| `bridge::a_sent_message_leaves_one_row` | **no** - it pins the outcome (one row, the bridge's id), which the old delete-then-insert also produced |
| `bridge::media_is_known_from_the_mime_type_...` | yes for the kind; **no** for the media row until this review added the assertion |
| `link::a_voice_note_is_a_voice_note_not_an_audio_file` | **no** - it sets `p.audio`, one of the keys the bridge never sends, so it passes with the media bug in place |
| `link::a_document_keeps_its_name` | **no** - same reason, it sets `p.document` |
| `protocol`'s `kind_of_message` cases | yes - they are the function |

The two `link.rs` tests are the fixture problem in its original form: they build a payload the way the
code used to expect one. They are not wrong, but they cannot fail for the reason that matters. The
bridge test is the one that models what actually arrives, and it needed the second assertion.

## Signatures checked against their declarations, not their call sites

- `kind_of_message(Option<&str>, Option<&str>, Option<bool>, Option<bool>)` against
  `MediaInfo { mime_type: Option<String>, ptt: Option<bool>, gif_playback: Option<bool>, .. }` - the
  call passes `info.mime_type.as_deref()`, `info.ptt`, `info.gif_playback`. They match.
- `finish_send(daemon: &Arc<Daemon>, client_id: &str, chat_jid: &str, result: Result<SentId, String>,
  build: F)` against all four call sites, which all pass `&daemon` and a `|sent, ts|` closure.
- `adopt_message(&str, &str) -> Result<bool>`, `sweep_pending() -> Result<Swept>`,
  `counts() -> Result<(u64, u64)>` against the arms that consume them; `DaemonStatus.messages_stored`
  is `Option<u64>` and both counts are wrapped in `Some`.
- `Store::with(f: impl FnOnce(&Connection) -> Result<T>)` - so `unchecked_transaction` is available on
  `&Connection` (rusqlite 0.37) and `forget_index(&tx, ...)` derefs. `Timestamp` is `i64`, which is
  what the sweep's tuple and its `abs(ts - ?5)` arithmetic assume.
- `MediaKind` and `MessageKind` are both `Copy`, so the double use of `media_kind` (match, then
  `map`) is not a move error.

## Cosmetic, and safe to leave

There is no `deny(warnings)` in the workspace and the gate runs `cargo check --tests` and `cargo test`
without `-D warnings`, so none of these stop the build:

- the `DaemonStatus` arm carries two comment blocks saying the same thing, one at four spaces inside a
  twelve-space arm;
- `ContactList`'s sidecar comment is at the wrong indent, which breaks the block visually;
- `channel_info`'s `unwrap_or_else` closure is indented to column 28;
- `socket_invariants.rs` keeps two `#[ignore]`-shaped attribute lines at four-space indent.

## What reading cannot settle

- exhaustiveness of every match the `Option<u64>` change touched - the two that mattered
  (`DaemonStatus`, `ContactList`) are exhaustive;
- the `#[cfg(unix)]` socket tests do not run on this machine at all, so fix 5's two tests prove nothing
  here whatever they say (`docs/test-review.md`);
- anything behind a trait bound I did not trace to its impl.

## The fifteen commands, read back the way the first batch was

For each command added on 1 January after the handover, the question was: which test would still pass
if the fix were removed? Two answers were "the test", and both are rewritten.

| command | the test | without the fix |
| --- | --- | --- |
| `schedule_send` | `a_scheduled_send_is_a_schedule_and_not_a_message` | **passed.** It asserted the request body and never the reply. Now it also reads the schedule id out of the answer. |
| `schedules_list` | `the_schedule_list_is_read_and_filtered` | fails: the filter would not be in the request, and the failed row's error is asserted. |
| `schedule_change` | `a_schedule_can_be_held_and_let_go` | fails: the wrong route is a 404 at the fake. |
| `message_pin` | `a_message_pin_is_not_a_chat_pin` | fails: it asserts the message route and the absence of the chat one. |
| `send_location` | `a_location_is_sent_with_its_coordinates_as_strings` | fails: a number is not the string it asserts. |
| `send_contact` | `a_contact_card_is_sent_with_the_bridges_field_names` | fails: `contact_name` is asserted by name. |
| `send_link` | `a_link_is_sent_without_a_guessed_preview` | fails: a preview field would appear. |
| `group_info_from_link` | `a_group_link_is_previewed_before_joining` | **passed** on the second key: the fake allowed either. Now it asserts both. |
| `groups_list` | `the_group_and_channel_lists_are_read_from_the_bridge` | fails: the row's jid and count are asserted. |
| `newsletters_list` | same test | fails: the name inside the thread metadata is asserted. |
| `channel_live_updates` | `channel_live_updates_can_be_listed_taken_and_dropped` | fails: the subscription's id and duration are asserted. |
| `channel_subscribe_live_updates` | same test | fails: the request body and the renewed stamp are asserted. |
| `channel_unsubscribe_live_updates` | same test | fails: it counts the delete route. |
| `channel_message_updates` | same test | fails: `next_after` and the moved counter are asserted. |
| `channel_download` | `a_channel_post_file_is_brought_down` | fails: the size only exists if the bytes came down. |

The pattern in the two that passed is worth naming, because it is the one that recurs: a test that
asserts what this side *sent* and not what came back cannot see a wrong answer shape, and the fix in
both cases was on the answer side.
