
The build order is the UI spec's (`docs/ui-spec.md` section 11). This file says
where joney is in it, and what is deliberately not done.

Nothing on the "done" list is claimed because it compiles. Each line says how it
was checked.

## Done

**The workspace.** Six crates plus the sidecar, `cargo test` green on Windows
with rustc 1.98.1. Unit tests cover the protocol's wire shapes, the store's
paging and flag rules, the bridge's event parsing (including the four payload
shapes that are easy to get wrong), the sidecar's frame codec, the config's
defaults, and the UI's sorting, window cap and key handling.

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
length-prefixed JSON frames over a named pipe. Proven end to end on the pipe: a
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
`account_login_code`.

**Media tiles** (ui-spec 9.1). The sidecar decodes an image to a grid at display
size and the thread draws it in half blocks in rows reserved before the message
is laid out; the width follows the pane in buckets of eight, so a resize asks
again and a scroll does not. The tile frame is base64 on the wire and the Rust
side decodes it; that mismatch was found by running the real binary, which is
why the codec test now asserts the bytes the Go side actually emits.

**Overlays and the cards.** One overlay host with confirm dialogs (unlinking asks
first) and a help list of the keys that work. Group info (ctrl-g), message info
(ctrl-i, with sent and delivered kept apart), starred messages (ctrl-s, star with
`s`), the label chooser (ctrl-b), the settings card (ctrl-p, read-only privacy in
English), diagnostics (ctrl-d) and a channel card (ctrl-k). Every card says
"asking the server" until an answer arrives and says the refusal in a sentence
when one comes back, rather than drawing an empty version of itself. Each card
was checked by drawing the real frame into a buffer and asserting the text on
it.

**Reads the daemon answers today**: labels as a filter over the list, unread
counts with mark-read on open and on arrival, polls (question, options, votes,
who voted, the answer limit), the status audience and the privacy settings for a
sidecar session, what a group says about itself, and what a channel says about
itself.

**Sending files** (10.9): a picker that walks the filesystem and a `send_file`
path that names the media kind, proven through the sidecar's upload.

**Search** (10.6): the store's full-text index, in the open chat first and across
chats second, with the count of what was searched shown rather than implied.

**Channels** (10.17): what a channel says about itself (ctrl-k), the channels
this account follows, a channel's last posts loaded into the store as ordinary
messages so the thread draws them, older posts paged from the server past the
oldest one loaded, and follow, unfollow and mute, each asking for a second press
before it changes the account. A channel post is a message in a chat whose jid is
the channel, so nothing about the store had to change.

**Status posting** (10.18), text only: ctrl-t opens a composer, the post goes to
`status@broadcast` and whatsmeow fills the audience from the account's own status
privacy, which this client reads and never sets. A photo or video status and a
status font are refused with a sentence rather than sent as something else.

## Next, in order

1. **Photo and video statuses** (10.18): the upload path exists for sending a
   file, and a status needs the same upload with the message pointed at
   `status@broadcast`. Text statuses work today.
2. **Channel creation and renaming, and the directory's search** (10.17): the
   subscribed list, one channel's info, its posts and follow/mute all work; the
   search across all of WhatsApp's channels needs its cursor and is refused.
3. **Group management** (10.15): create, participant export, group photo, and the
   fields that change a group. Reading a group works today; nothing that writes
   does, and every write needs its own confirm.
4. **Privacy writes and the blocklist**: whatsmeow can set privacy, so the
   settings card becomes editable once that path exists. Until then it is
   read-only and says so.
5. **Jump to date** (ctrl-j, `LoadAround`): the store pages by timestamp already;
   the screen for it is not built.
6. **Communities** (10.16), the business profile card (10.11), and the account
   profile read.
7. **Calls** (10.19). whatsmeow parses incoming call events and can reject a
   call; real 1:1 audio needs WhatsApp call signalling plus SRTP and DTLS, which
   is weeks to months of work and carries account risk. Declared `unsupported`
   with a sentence until someone decides it is worth that.

## Not doing

- Video playback in the terminal.
- Map tiles for locations.
- WhatsApp's own GIF search: it is not in the bridge.
- Viewing other people's statuses: a linked device is not given them.
- Group voice and video calls: not in the bridge.
- Anything that reads messages with a model.
- A theme system: one dark palette, and later one light one for accessibility.

## Testing posture

No WhatsApp account has been paired to this repo, ever. So no real chat list, no
real send, no real receipt and no real history sync has been exercised. What is
proven is the machinery around that: the pipe carries real frames from the real
sidecar, and everything above the frame boundary is covered by tests against a
fake host and a fake bridge, and by drawing real frames into buffers and reading
the pixels back.

The one thing that must never happen in a test is a write to a real account.
Any live check runs against a bridge instance with a throwaway slot, and a send
goes to a number that is not anyone's. Pairing needs one scan of a phone; until
that happens, `joney doctor` is the honest answer about what is reachable.
