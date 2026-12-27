
# Architecture

Three pieces, and the boundaries between them are the design.

```
┌──────────────┐   REST + websocket   ┌───────────────┐   local socket    ┌──────────────┐
│  GOWA bridge │◄────────────────────►│ joney daemon  │◄─────────────────►│  joney UI    │
│  (whatsmeow) │                      │  (rust)       │   JSON per line   │  (ratatui)   │
└──────────────┘                      └───────────────┘                   └──────────────┘
                                             │
                                        sqlite store
                                        media on disk
```

- The **bridge** is the only thing that talks to WhatsApp. It is a separate
  process (`go-whatsapp-web-multidevice`), usually on the same machine.
- The **daemon** is joney's backend. It holds the bridge session, keeps a local
  store, multiplexes the websocket, downloads media when asked, and serves a
  small local interface.
- The **UI** draws, takes keys, and sends commands. It has no network code and
  no database.

## Why a separate process for the daemon

Two reasons, both practical.

The UI has a hard memory budget (45 MB idle). Linking an HTTP client with TLS, a
sqlite driver and a JSON pipeline into the process that draws the screen spends
that budget before a single message is on screen. Keeping them apart means the
process with the budget links almost nothing: `joney-tui` depends on the protocol
crate, ratatui and crossterm, and nothing else from this project.

A crashed or restarted UI also should not cost the session. The daemon keeps
running, keeps receiving, and the next `joney` attaches to the same store.

## The crates

| crate | what it owns | what it must never do |
|---|---|---|
| `joney-protocol` | the entities, commands and events both halves speak | depend on anything heavy; it is linked twice |
| `joney-bridge` | the bridge's REST and websocket, typed | decide policy: no retries, no caching, no interpretation |
| `joney-daemon` | store, event fan-out, command handling, the socket | hold a whole chat, or decode media nobody asked for |
| `joney-tui` | the frame, panes, keys | touch the network, or open the store |
| `joney` | the binary: `ui`, `daemon`, `doctor` | contain logic of its own |

## Data flow

**Incoming message.** The bridge's websocket emits `message` → `joney-bridge`
parses it into a typed payload → the daemon writes the row, updates the chat's
preview and unread count, and emits `MessageNew` plus `ChatUpsert` → every
attached UI receives both and patches its own state.

**Opening a chat.** The UI sends `load_messages{limit:50}` → the daemon answers
from sqlite immediately → if the window is empty it spawns a bridge fetch, stores
what comes back, and emits `Backlog` → the UI re-asks and gets the page. The UI
never waits on the network to draw a chat it has seen before.

**Sending.** The UI draws the message immediately with `◌`, sends `send_text`
with a `client_id` → the daemon stores an optimistic row, asks the bridge, then
emits `SendResult` and the real `MessageNew`. A failure emits `SendResult{ok:false}`
with the bridge's own words, and the row is removed.

**Reconnecting.** The bridge's socket does not replay missed events. When it
drops, the daemon says `reconnecting` with a retry time, refetches the chat list
when it reconnects, and lets the UI refetch the open chat. There is no attempt to
reconstruct the gap.

## Why the protocol crate is separate

The UI and the daemon both need the same shapes. Putting them in a third crate
means the UI does not link the daemon's dependencies, and the compiler enforces
that the two halves agree: a field added on one side is a compile error on the
other, not a `null` at runtime.

## Threads and tasks

The daemon is one tokio runtime: the socket listener, one task per UI connection,
one writer task per connection, and the bridge link. All shared state is behind
locks that are held only for memory writes, never across an `.await` that talks
to the bridge. That is what keeps a slow bridge from freezing the UI.

The UI is one tokio runtime with a crossterm event stream, one socket client, and
the draw loop. There is no timer: a frame is drawn when something changes.

## The session seam

Two things can hold the WhatsApp session: the GOWA bridge, which joney started
with, and the Go sidecar over whatsmeow, which it is moving to. The backend must
not care which, so the session-level surface sits behind one trait in
`joney-session`:

```rust
pub trait SessionHost: Send + Sync {
    fn name(&self) -> &'static str;
    fn pair_start(&self) -> SessionFuture<'_, Pairing>;
    fn state(&self) -> SessionFuture<'_, SessionState>;
    fn list_chats(&self) -> SessionFuture<'_, Vec<SessionChat>>;
    fn logout(&self) -> SessionFuture<'_, ()>;
}
```

`joney-session` holds the trait and the types and no implementation. The bridge
implements it in `joney-bridge::host::BridgeHost`; the sidecar implements it in
`joney-sidecar::host::SidecarHost`. The daemon will hold one
`Arc<dyn SessionHost>` and be told which by config.

The rule the trait exists to enforce: a host that cannot do something says so.
There is no default method returning a plausible empty value. `SessionChat`
carries `unread: Option<u32>` and `last_ts: Option<i64>` for exactly this
reason: the bridge has no unread count at all, so `None` means "this host does
not know", which is not the same thing as `Some(0)`.

The daemon holds the handle and uses it for pairing, logout, session state, the
chat list and a plain text send. History, media, group admin and the rest still
go through the bridge client directly and move behind the trait as the sidecar
grows them.

Where the trait is used, it is used for real: with `[session] host = "sidecar"`,
a plain send leaves through whatsmeow rather than the bridge. A send with a reply
or with mentions stays on the bridge client, because the seam's shape is one
text to one chat; the code says so at the arm instead of pretending the two
paths are the same.

## The reads seam, and the stream seam

The session trait covers what a host does with a session. It does not cover the
three things the daemon needs to keep its store in step with the account - the
chat list, the account's labels, one group's name and timer - nor the device
slots, nor the bridge's own version. Those sat on the bridge client directly,
which meant a test of the event handler needed a bridge. They now sit behind two
small traits in the daemon, `reads::Reads` and `sockets::SocketOpener`, with the
bridge client as the only implementation outside tests.

The rule is the session seam's rule: a host that cannot answer says so. Each read
that can be missing has a default that returns an error, not an empty list, so a
failed read cannot be mistaken for an empty account. `device_status` answers
`Option`, because "this slot did not answer" and "this slot says nothing" are
different facts and the code treats them differently.

`Daemon::with_parts` and `Daemon::with_sockets` are the doors a test comes in
by: the product builds both from the config, and a test supplies a stub. What
that buys is the paths a user would notice: the label list and the chat rows a
label change refreshes, a group's name and timer read back onto its row, which
chats a refresh takes off the list, which slot the client speaks for, what a
connect does when the bridge has no slot, and what it does with the events a
stream sends before it ends.

The opener holds the bridge's address and token and never the device, because the
device is what `open` is asked for. That is why choosing an account does not have
to rebuild it, and why a test's stream survives the choice.
