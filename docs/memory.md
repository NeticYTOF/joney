# Memory: where the boundaries are, and what would break them

The UI has a budget: 45 MB idle with a chat open, 120 MB with 5,000 messages
loaded, and a frame in under 16 ms. Those are budgets, not aspirations, so the
places that could quietly blow them are written down here and marked in the code.

Each section names the file and function that holds the line, and the change that
would cross it.

## 1. The UI does not link anything heavy

`crates/joney-tui/Cargo.toml` depends on the protocol crate, ratatui, crossterm,
tokio, serde and chrono. It does **not** depend on `joney-daemon` or
`joney-bridge`.

**Would break it:** adding `joney-daemon` as a dependency to reach a type or a
helper. That pulls sqlite (a C library), reqwest and a TLS stack into the process
with the budget. The transport is duplicated on purpose in
`crates/joney-tui/src/ipc.rs`; that duplication is the cheaper side of the trade.

## 2. A chat is never loaded whole

- `Store::messages` (`crates/joney-daemon/src/store.rs`) takes a window and
  fetches `limit + 1` rows, using the extra row only to answer "is there more".
  There is deliberately no `all_messages` and no `SELECT * FROM messages WHERE
  chat_jid = ?` anywhere in the codebase.
- `App::on_message` (`crates/joney-tui/src/app.rs`) keeps at most `WINDOW` (200)
  messages for the open chat and drops the oldest.
- Opening a chat asks for 50. `PageUp` asks for one more page around the oldest
  message the UI holds.

**Would break it:** adding a "load all" command, or a UI loop that keeps
requesting pages until `has_more` is false.

## 3. History is not prefetched

- `commands::handle` for `LoadMessages` answers from sqlite, and goes to the
  bridge for one page when a chat is opened for the first time or scrolled past
  what is stored.
- `history::catch_up` runs after a (re)connect and only for chats that moved on:
  back to the last message joney has, at most ten pages of 100, four chats at a
  time. Chats it knows nothing about get one message, and only the 60 most recent.
- The phone is asked for older messages only when somebody asks for them.

**Would break it:** following a gap without the page limit, or a background job
that fills in the history of chats nobody has opened.

## 4. Media is fetched on request, at the size asked for

- `commands::download_media` runs only because the UI sent `DownloadMedia`, and
  writes one file to disk. The message row then carries a `local_path`.
- `Media.thumb` is only ever populated when the bridge already had a thumbnail.
  Nothing fetches one to draw a list row.
- The daemon never decodes an image. The UI decodes at display size and holds an
  LRU; that work is not built yet (roadmap), and when it lands it must decode at
  the target size rather than full resolution.

**Would break it:** fetching media on `MessageNew`, or keeping the bytes in the
event instead of a path.

## 5. Previews are one line, made once

`link::apply_message` truncates the preview to `preview_chars` (120) with
`joney_protocol::one_line` before storing it. The UI never measures or slices a
body for the list.

**Would break it:** sending a full body to the UI for the list row and letting it
truncate per frame.

## 6. Events are single rows, not snapshots

`Event::MessageNew` carries one message. `ChatUpsert` carries one chat.
`Backlog` carries a count, and the UI decides whether to refetch.

**Would break it:** emitting the whole chat list on every change, or a
`ChatSnapshot` that carries every message.

## 7. One timer, and only when something is in flight

The UI draws on events: keys, replies, pushes. There is no polling timer and no
per-widget animation timer. When the spinner work lands it is one 12 fps timer
that runs only while something is genuinely in flight.

**Would break it:** a `tick` that redraws every 16 ms "to stay smooth".

## 8. The daemon's own footprint

The daemon is a separate process, so its memory is not the UI's budget, but it
follows the same rules: sqlite with WAL, one row per message, one file per
downloaded medium, and a bounded dedup window (1,024 keys) so a burst of
redelivery cannot grow it without bound.

## What is not built yet

The UI's line index (spec 9.1), the decoded-image LRU, and per-message wrap
caching are the parts of the memory contract that belong to the UI and are not in
this first cut. `ui::draw` wraps the visible window per frame, which is fine at a
50-message window and is the thing the line index will replace. It is listed in
`docs/roadmap.md` so it does not get forgotten.
