# Memory: where the boundaries are, and what would break them

The UI has a budget: 45 MB idle with a chat open, 120 MB with 5,000 messages
loaded, and a frame in under 16 ms. Those are budgets, not aspirations, so the
places that could quietly blow them are written down here and marked in the code.

Each section names the file and function that holds the line, and the change that
would cross it.

## 1. The UI does not link anything heavy

`crates/joney-tui/Cargo.toml` depends on the protocol crate, ratatui, crossterm,
tokio, serde, serde_json, chrono, anyhow, base64, unicode-width,
unicode-segmentation and `image` with the png, jpeg and webp decoders. It does
**not** depend on `joney-daemon` or `joney-bridge`. The image decoder is the one
heavy dependency and it is deliberate: `pictures.rs` shrinks a photo to two pixels
a cell on a thread of its own and keeps at most forty of them, about 2 MB, instead
of holding anything at full resolution.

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
- The daemon never decodes an image. The UI does: `pictures.rs` reads a photo,
  shrinks it to the size it is shown at - two pixels to a cell - on a thread of its
  own, and keeps the last forty, about 2 MB. The QR code goes through the same
  decoder, into the squares it is made of, so the code is drawn at exactly one
  size and still scans.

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
redelivery cannot grow it without bound. Every container it does hold is in §9,
with the bound and what would cross it, because "it is a separate process" is how
a leak goes unnoticed.

## 9. Every container in the daemon and the store, and what bounds it

Audited once, at the end of a night of building. A container is listed whether or
not it is bounded: the ones that are not are the point of the list.

| Container | Where | Grows by | Bound | Verdict |
|---|---|---|---|---|
| Event fan-out | `Daemon::events`, `broadcast::channel(512)` in `Daemon::with_session` | one slot per event until the ring wraps | 512 events, and a slow subscriber lags rather than buffering | bounded by count, not by size: the payload is what makes it big |
| Duplicate suppression | `Dedup` in `state.rs` | one key per event | `CAP = 1024`, oldest evicted with its key | bounded |
| Outbound socket queue | `socket.rs`, `mpsc::channel::<String>(512)` | one string per reply the UI has not read | 512, then the writer waits | bounded, and the backpressure is deliberate |
| Per-connection lane | `lane()` in `socket.rs`, `mpsc::channel(LANE_DEPTH)` | one entry per request that arrives faster than the daemon answers | 64, then the read loop waits | bounded (was unbounded) |
| Announced schedule failures | `ANNOUNCED` in `commands.rs` | one id per failed schedule | cleared when the schedule list has nothing pending | bounded (was unbounded) |
| History bookkeeping | `History { opened, exhausted }` in `state.rs` | one entry per chat the daemon has read | number of chats on the account | bounded by the account, never pruned |
| Accounts | `Daemon::accounts` | one per device slot | the bridge's slots | bounded, single digits |
| Store page cache | sqlite, `Store::open` | pages read | sqlite's default 2 MB: no `cache_size` pragma is set | bounded, and left low on purpose |
| Store reads | every `Store` list function | the rows a query returns | every one takes a `limit` and truncates before returning | bounded, checked function by function |
| Media cache | `daemon_media_dir`, one file per download | one file per photo, video or document | `media_cache_mb`, 512 by default: `cache::prune` takes the oldest files first and never one the store still points at | bounded on disk (was unbounded) |
| Store file | sqlite, WAL | one row per message, forever | **none**: only `chat_clear` and `chat_delete` remove rows | disk, by design |
| Bridge client pool | `Client` in `joney-bridge` | idle connections per host | reqwest's default pool | bounded |
| Catch-up during a reconnect | `history::catch_up` | pages held while a chat is read | ten pages of 100, four chats at a time | transient |

**The two that were unbounded, and are not any more.**

`lane()` gave each UI connection an `unbounded_channel`. One connection's requests
are carried out in order, and nothing limited how many could be waiting: a UI that
retried a command in a loop, or a client that wrote faster than the daemon answered,
grew that queue for as long as it kept writing. It is bounded now, at 64, and a full
lane makes the read loop wait - the connection stops accepting work rather than the
process holding it. Waiting rather than dropping matters: a dropped request is a
command the user gave that nothing carried out, and the ordering the lane exists for
would be lost.

The `Ask` kind was never exposed to this: those go through a semaphore that caps how
many are in flight, so the unbounded lane only ever held sends and changes.

`ANNOUNCED` keeps the id of every schedule it has reported as failed, so a failure is
said once, and nothing removed an id. A daemon that ran for weeks and saw many failed
schedules accumulated them: tens of bytes each, trivial in memory but a set with no
ceiling in a process meant to be long-lived. The watcher stops when nothing is
pending, and that is where it is cleared now: an empty list means no failed schedule
can still be waiting to be announced.

**The media cache is capped; the store file is not, on purpose.**

`cache::prune` runs after every download lands and trims the cache to
`daemon.media_cache_mb` (512 MiB by default), oldest first. One rule decides what it
may take: a file the store still points at is kept, whatever its age. A downloaded
medium is a file plus a row that says where it is, so deleting the file and leaving
the row would give a message that claims to be downloaded and opens nothing, which
reads as a bug in the app rather than a cache eviction. The consequence is that a
cache made entirely of referenced files stays over its cap: the cap is a target, not
a promise to break the app to hit it. `sweep_plan` is pure so that both rules - the
order and the exception - are tested without a disk.

The store file is not trimmed at all. It holds every message the user has, which is
their data and not a cache; a retention policy for it is their decision, and nothing
here deletes a message to save space. It is not in the process's memory either -
sqlite pages are read on demand and the page cache is its default 2 MB - so it does
not touch the 45 MB. `StorageInfo` shows how big it is and `clear_cache` empties the
media cache; neither touches a message.

**What would break this.** Adding a `HashMap` keyed by message id, or a `Vec` that
accumulates replies for a screen, in the daemon. The dedup window exists because a
`HashSet` keyed by message id is the obvious thing to write and it never stops
growing. If a container is added here, it gets a row in this table or it does not
ship.

## What is not built yet

The UI's line index (spec 9.1) and per-message wrap caching are the parts of the
memory contract that belong to the UI and are not in this tree. `ui::draw` wraps
the visible window on every frame, which is fine at a 50-message window and is the
thing the line index will replace. It is listed in `docs/roadmap.md` so it does not
get forgotten.

The decoded-image cache is built: `pictures.rs` keeps forty pictures at the size
they are shown, which is the 2 MB this file budgeted for.
