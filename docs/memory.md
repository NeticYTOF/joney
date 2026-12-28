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

- `commands::handle` for `LoadMessages` answers from sqlite first and only
  fetches from the bridge when the window is empty, and then in a spawned task
  that reports through `Backlog`.
- `link::refresh_chats` fetches the chat list only, never messages.
- Nothing in the daemon touches a chat the UI has not asked about.

**Would break it:** a background job that walks every chat and fills previews or
history. The spec's number is 30 requests for a screenful of rows, not 300.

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

## Where the contract stands

All three parts of the UI's share of it are built:

- the line index (spec 9.1): a message is measured once per width and the result
  is cached by message id, so the per-frame wrap work is the visible window only.
  A view scrolled up is anchored to the message at the top, so arriving messages
  land below without moving what is being read.
- the decoded-image cache: a tile is held in a cache with the spec's caps, 24 MB
  and 64 entries, and a pane that changes width asks for its tiles again at the
  new size rather than scaling the old ones.
- inline pictures are drawn from that cache into rows reserved before the message
  is laid out, so a tile arriving never reflows the thread.

What proves it: tests draw the real frame into a buffer and check the anchoring
and the reserved rows, and one checks the caps directly rather than trusting the
constructor.

## Measured

Taken with the release binary (`cargo build --release -p joney`) against seeded
stores of three sizes, sampling private memory and working set 5 s and 60 s
after the window opens. Private memory is the number that matters here: the
working set counts mapped pages and read 11.5 MB and 22.9 MB across two runs of
the same store, so it says nothing about what the client is holding.

| store | ui private | daemon private |
| --- | --- | --- |
| 20 chats, 5,000 messages | 3.2 MB | 3.8-3.9 MB |
| 100 chats, 5,400 messages | 3.4-3.6 MB | 4.0-4.1 MB |
| 100 chats, 45,000 messages | 3.3-3.4 MB | 5.8-5.9 MB |
| 100 chats, 200,000 messages | 3.4-3.5 MB | 5.8-5.9 MB |

Nothing grew between the 5 s and the 60 s sample in any of the eight processes.

Read as rates: the UI does not grow with the account at all. The daemon reads
about 3.9 MB for a small account and about 5.9 MB for a hundred chats, and what
moves it is the chat count, not the messages: 45,000 and 200,000 messages read
the same 5.9 MB, so the extra couple of megabytes is a bounded cache filling
rather than a per-message structure. A hundred thousand messages is not a memory
problem for either process.

First frame from the same binary: 716 ms against the 5,000-message store and
617 ms against the 200,000-message one, so opening a window does not get slower
with the size of the account.
