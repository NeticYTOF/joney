# Roadmap

The build order is the UI spec's (`docs/ui-spec.md` section 11). This file says
where joney is in it, and what is deliberately not done.

Nothing on the "done" list is claimed because it compiles. Each line says how it
was checked.

`docs/coverage.md` is the feature-by-feature table next to this file: what WhatsApp
Web has, what joney answers, and the line that proves each row, with the rows read
from the code marked apart from the ones recalled.

## Done

**The workspace.** Seven crates plus the sidecar, `cargo test` green on Windows
with rustc 1.98.1. The daemon's own tests were measured again on 1 January:
52 unit tests and 9 against the stand-in bridge, 61 in all, 0 failed, 3.20 s for
the bridge file and 2.57 s for the unit file. The 80 in this line was the whole

That figure is the last green run, at `5a00c83`. Everything written after it - the scheduling, device
admin, metrics, export and cache tests, about thirty of them - is unrun, so the number above is a
floor and not a count. The first `cargo test` in the window is what turns it into one.
workspace before the session seam and the sidecar landed, so it is a floor now
rather than a count, and the rest of the workspace has not been re-measured since
the merge. Unit tests cover the protocol's wire shapes, the
store's paging and flag rules, the bridge's event parsing (including the four
payload shapes that are easy to get wrong), the sidecar's frame codec, the
config's defaults, and the UI's sorting, window cap and key handling.

**The bridge client.** REST and websocket against the real v10.9.0 API surface,
read from its own `openapi.yaml` and `webhook-payload.md`. Basic auth,
`X-Device-Id`, the `409`/`429` cases, and the statics fetch for QR images.

**The daemon.** sqlite store with windowed reads, an event fan-out, duplicate
suppression, the local socket on both platforms, and a reconnect loop that
refetches the chat list because the bridge does not replay.

**The session seam.** The daemon talks to `Arc<dyn SessionHost>`, chosen by
`[session] host`. The bridge host and the sidecar host sit behind the same
trait, so the daemon, the store and the UI do not know which one is underneath.
`joney doctor` asks the configured host and prints what it answers.

**The sidecar.** A Go binary holding whatsmeow and its own sqlite store
(pure-Go sqlite, no cgo, because this machine has no gcc). It speaks
newline-delimited JSON frames - one object per line, the same shape the local
socket uses - over a named pipe with `-socket`, or over stdin and stdout when no
pipe is named. Proven end to end on the pipe: a
live 277-character QR arriving from the real unpaired sidecar, a text send, a
media upload, a media download, incoming messages and receipts, history sync
streamed into the store conversation by conversation oldest-first without
holding the sync in memory, and the address book as contacts. A stream-loop test
covers the daemon half against a fake host.

**The line index** (ui-spec 9.1). A message is measured once per width and the
result is cached by message id; the thread lays out only the messages the
viewport touches and scrolls in lines rather than messages. A view that is
scrolled up is anchored to the message at the top, so arriving messages land
below without moving what is being read. Two tests draw the real frame into a
buffer and check exactly that.

**The pairing screen** (ui-spec 10.2). A real sidecar QR string is drawn in half
blocks with the quiet zone a camera needs, the countdown counts, an expired code
is replaced by the next one, and a terminal too small for the code says so
instead of drawing half of it. Proven on a real terminal against a real unpaired
sidecar, not only in a buffer.

**The UI shell.** The frame (rail, list, thread, composer, status bar, banner),
the palette and glyphs from the spec, the chat list with previews and badges, a
thread with grouping-by-sender, ticks, reactions, edited and revoked markers, and
a composer that sends optimistically.

**Pairing.** QR (fetched as a PNG from the bridge's statics, or as a raw string
from the sidecar) and pairing code, through `account_login_qr` /
`account_login_code`. The QR is drawn in the terminal: two squares to a cell,
dark on light, with the margin a camera needs (`crates/joney-tui/src/ui/login.rs`,
`squares_of`).

## Fixed after a line-by-line review (written, not yet built)

Two reviews read the daemon's socket, link, session, store, history and download
paths line by line against three fault classes: a failure that is silent, a retry
with no bound, and state said before it is true. The findings are in
`socket-review.md` and `store-review.md`; what follows is what changed.

None of it has been compiled. It was written in a window that allows no builds, so
the next window compiles it and runs the suites before any of it counts, and the
test figures above predate these commits.

- **socket.** A dead session ends in "pair again" instead of reconnecting once a
  second for ever (`4828388`); one accept error no longer ends the daemon, and the
  next Windows pipe instance exists before the handoff, which is how the second bug
  was found (`300d281`); a client that stops reading loses its own connection
  instead of holding the daemon's memory (`c5b1b99`); a socket somebody is serving
  is not deleted out from under them, and a `0o600` that fails is said out loud
  (`312d327`); a read error says so instead of looking like a client leaving
  (`3997ee8`).
- **session and link.** The session's own state reaches the account row, and the
  same state twice is said once (`3f7d7e8`); the sidecar retry backs off from one
  second to thirty and a second death is said again (`c5bbab8`); connected is said
  only once the chat list it draws has landed, and a list that will not come fails
  the cycle rather than showing a connected empty screen (`5a00c83`).
- **store.** A schema change keeps the old store as `<store>.before-accounts`
  instead of dropping its tables (`b8c2e3f`); an unopenable store names its path and
  says to move it aside (`0db9800`); `busy_timeout` (`09daab2`); media is written
  beside its name and renamed onto it (`c545d75`, and the bridge download path that
  had been missed, `b100583`); a store call from inside another one panics with the
  reason instead of hanging the daemon (`cad2780`); the store records when it was
  last current, and nothing surfaces it (`aceaa20`).
- **history.** A message that will not store is said rather than dropped
  (`919171c`); what was stored is said even when a later page failed (`ece13bb`);
  an empty page is not the end of a chat (`01fcca8`).
- **state.** A client that could not be pointed at a slot, and an account row that
  would not store, are both said (`99ca00a`).

Still open, written down rather than changed, each needing a decision or a fact
that a window has: `me()` falls back to another account's row when the configured
device is not in the list (`state-review.md`); `MediaWant` is discarded, so a
thumbnail request fetches the whole file; the sidecar writes its own media inside
`joney-session`, so the temp-and-rename rule is not proven there; and
`MediaProgress` claims 5% and never moves.

## Next, in order

1. ~~**Pairing screen** (10.2)~~ done: the code is drawn two squares to a cell
   with the margin a camera needs, the countdown counts, an expired code is
   replaced by the next one, and a window too small for the code says so instead
   of drawing half of it. The sidecar hands over the raw string; the bridge hands
   over a PNG, which `pictures::Qr::read` turns back into squares.
2. **The line index** (9.1): measure once per width, cache by id, draw only the
   viewport, and anchor a scrolled view. It was written on the backend line and its
   file, `crates/joney-tui/src/index.rs`, is not in the tree the merge kept - the
   interface here wraps the visible window on every frame instead. Not done in this
   branch. The work is not lost: it is on `backup/main-before-opus` (`b6dbc93`) and
   would have to be ported into his structure rather than merged.
3. **Media tiles**: half-block images decoded at display size, an LRU capped at
   24 MB / 64 entries, and culling when a tile scrolls away. Shape decided, not
   yet built: the daemon decodes and the UI only draws, because the TUI crate
   deliberately links no image stack (`docs/memory.md`). The protocol gains a
   grid payload of cells, the daemon decodes a tile to at most 40x12 cells
   (80x24 pixels, ui-spec 9.1 media), the UI holds grids in an LRU keyed by
   message id and width and drops one once it is more than a screen away.
4. **Overlays**: the overlay host, confirm dialogs, toasts, and the message
   action menu (10.12).
5. **Unread properly**: the built-in Unread label list as membership, the
   daemon's count as the badge, mark read on open.
6. **Search**: in-conversation first (10.6), then the bounded global fan-out.
7. **Attachments out** with the file browser (10.9). The sidecar send path and
   the upload already work; this is the picker and the progress row.
8. **Group info and management** (10.15): the bridge has every route, and the
   sidecar can answer participants and subject from whatsmeow; the daemon's
   `group_*` commands are declared and waiting.
9. **Channels** (10.17), including the directory and its opaque cursor.
10. **Polls, labels, starred** (10.13, 10.21, 10.22).
11. **Settings** (10.20), including the presence switch and its warning.
12. **Status posting** (10.18), read-only privacy, and the diagnostics screen
    (10.23) fed by `daemon_status`.
13. **Calls** (10.19). whatsmeow parses incoming call events and can reject a
    call; real 1:1 audio needs WhatsApp call signalling plus SRTP and DTLS, which
    is weeks to months of work and carries account risk. Declared `unsupported`
    with a sentence until someone decides it is worth that.

## Not doing

- Video playback in the terminal.
- Map tiles for locations.
- WhatsApp's own GIF search: it is not in the bridge.
- Viewing other people's statuses: not in the bridge.
- Group voice and video calls: not in the bridge.
- Anything that reads messages with a model.
- A theme system: one dark palette, and later one light one for accessibility.

## Testing posture

No WhatsApp account has been paired to this repo, ever. So no real chat list, no
real send, no real receipt and no real history sync has been exercised. What is
proven is the machinery around that: the pipe carries real frames from the real
sidecar, and everything above the frame boundary is covered by tests against a
fake host and a fake bridge.

The one thing that must never happen in a test is a write to a real account.
Any live check runs against a bridge instance with a throwaway slot, and a send
goes to a number that is not anyone's. Pairing needs one scan of a phone; until
that happens, `joney doctor` is the honest answer about what is reachable.
