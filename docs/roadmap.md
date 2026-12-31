# Roadmap

The build order is the UI spec's (`docs/ui-spec.md` section 11). This file says
where joney is in it, and what is deliberately not done.

Nothing on the "done" list is claimed because it compiles. Each line says how it
was checked.

## Done

**The workspace.** Five crates, `cargo check` and `cargo test` green on Windows
with rustc 1.98.1. Unit tests cover the protocol's wire shapes, the store's
paging and flag rules, the bridge's event parsing (including the four payload
shapes that are easy to get wrong), the config's defaults, and the UI's sorting,
window cap and key handling.

**The bridge client.** REST and websocket, matched field by field to the v10.9.0
`openapi.yaml` and `webhook-payload.md`. Basic auth (never sent to another host),
`X-Device-Id`, the `409`/`429` cases, and the statics fetch for QR images.

**The daemon.** sqlite store with windowed reads, an event fan-out, duplicate
suppression, the local socket on both platforms, and a reconnect loop that
fetches what was said while the line was down. Older messages come from the
bridge and then from the phone. The commands reach most of what the bridge can do:
channels, status posting, labels, group creation, search, polls, privacy (read
only). Checked by `crates/joney-daemon/tests/bridge.rs`, which runs the daemon
against a stand-in bridge that refuses any route or field not in the spec.

**The UI shell.** The frame (rail, list, thread, composer, status bar, banner),
the palette and glyphs from the spec, the chat list with previews and badges, a
thread with grouping-by-sender, ticks, reactions, edited and revoked markers, and
a composer that sends optimistically.

**Pairing.** QR (fetched as a PNG from the bridge's statics) and pairing code,
through `account_login_qr` / `account_login_code`. The QR is not drawn in the
terminal yet — that is the first item below.

## Next, in order

1. **Pairing screen** (`ui-spec` 10.2): decode the QR PNG and draw it in half
   blocks at 2 cells per module, with the countdown and the `p` for a pairing
   code. The data is already there; this is a drawing job.
2. **The line index** (9.1): message → first line, message → line count, cached
   per message while it is near the viewport, scroll position as a line number.
   This replaces the per-frame wrapping in `ui::draw`.
3. **Media tiles**: half-block images decoded at display size, an LRU capped at
   24 MB / 64 entries, and culling when a tile scrolls away.
4. **Overlays**: the overlay host, confirm dialogs, toasts, and the message
   action menu (10.12).
5. **Unread properly**: the built-in Unread label list as membership, the
   daemon's count as the badge, mark read on open.
6. **Search**: in-conversation first (10.6), then the bounded global fan-out.
7. **Attachments out** with the file browser (10.9).
8. **Group info and management** (10.15): the daemon's `group_*` commands work and
   are waiting for screens. So do those for channels, labels and status below.
9. **Channels** (10.17), including the directory and its opaque cursor.
10. **Polls, labels, starred** (10.13, 10.21, 10.22).
11. **Settings** (10.20), including the presence switch and its warning.
12. **Status posting** (10.18), read-only privacy, and the diagnostics screen
    (10.23) fed by `daemon_status`.
13. **Calls** (10.19): the bridge can ring, but joney has no way to carry sound.

## Not doing

- Video playback in the terminal.
- Map tiles for locations.
- WhatsApp's own GIF search: it is not in the bridge.
- Viewing other people's statuses: not in the bridge.
- Group voice and video calls: not in the bridge.
- Changing privacy settings, editing a channel, managing communities: not in the
  bridge.
- Anything that reads messages with a model.

## Testing posture

There is no live WhatsApp account behind any of this yet. The store, the protocol
and the event parser are covered by unit tests, and the daemon as a whole by the
stand-in bridge. That proves joney asks for what the spec describes. It does not
prove the bridge does what its spec says: nothing here has met a live one. `joney doctor` exists so the first live run starts with a
reachability answer instead of a guess.

The one thing that must never happen in a test is a write to a real account.
Any live check runs against a bridge instance with a throwaway slot, and a send
goes to a number that is not anyone's.
