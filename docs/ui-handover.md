# What the daemon sends that the interface does not read

Written 31 December 2026, against `9b344fa`-era tree (head `0340f52`).

**This is a static finding, not an observation.** It comes from reading the code:
each event below is constructed by the daemon and its name appears nowhere in
`crates/joney-tui/src`. Nothing here was seen on a running client - the tree had
not been compiled when this was written, and no frames were drawn. Treat it as a
list of places to look, and confirm each one on a real session before calling it
a bug.

For each: the event, where it is emitted, what a person would notice missing, and
what the interface would have to do about it. None of this is built here. The
interface belongs to Opus; this file is a handover.

Two more events are being added and are handed over separately, in
`docs/ui-handover-pin-and-keep.md`: `MessagePinned` and `MessageKept`. They are not on
the list below because nothing emits them yet - the plan for them is
`docs/plan-pin-and-keep.md`.

## The seven

### 1. `CallOffer` - someone is calling

- Emitted: `crates/joney-daemon/src/link.rs:498`, from `BridgeEvent::CallOffer`.
- Missing: a WhatsApp call arrives and the client shows nothing at all. No ring,
  no banner, no row. The call continues on the phone, unseen.
- What the interface needs: somewhere to show an incoming call with the caller's
  name and two answers, decline and accept. Accepting cannot work yet - see
  `docs/protocol.md`, calls are refused by design and the sentence says why - so
  the honest screen offers decline and says the rest is not built.

### 2. `CallState` - a call changed state

- Emitted: `crates/joney-daemon/src/link.rs:519`.
- Missing: the state of a call that is already on screen never changes, so an
  offer that ends, or a call that is answered on the phone, leaves a stale banner
  forever.
- What the interface needs: update the same call row `CallOffer` created, keyed by
  `call_id`, and clear it when the state is terminal.

### 3. `GroupInfoChanged` - a group was renamed or re-described

- Emitted: `crates/joney-daemon/src/link.rs:458`, from `BridgeEvent::GroupInfo`.
- Missing: the open group card keeps the old name and topic until it is reopened.
  The chat list row does update, because `ChatUpsert` also goes out - so the
  list and the card disagree with each other, which is worse than both being
  stale.
- What the interface needs: if a group card is open for that `group_jid`, refresh
  its name and topic in place.

### 4. `GroupParticipantsChanged` - someone joined, left, was promoted or demoted

- Emitted: `crates/joney-daemon/src/link.rs:444`, with the four lists `added`,
  `removed`, `promoted`, `demoted`.
- Missing: the member list on the group card is whatever it was when the card
  opened. On a busy group it is wrong within minutes, and a promotion to admin
  (which changes what the card offers to do) is not reflected.
- What the interface needs: refetch the participant list when the card is open for
  that `group_jid`, or apply the four lists directly. Refetching is simpler and
  the card is a screen, not a stream.

### 5. `LabelChanged` - the label set changed

- Emitted: `crates/joney-daemon/src/link.rs:155`, after `store.replace_labels`.
- Missing: the store has the new labels; the labels panel keeps the old ones until
  the client restarts. A label renamed on the phone shows its old name in the
  filter list, and one deleted there can still be applied and will fail.
- What the interface needs: replace the label list in memory with the payload. It
  is the whole set, so no merging is needed.

### 6. `NewsletterUpdate` - a channel got a post, or was joined, left or muted

- Emitted: `crates/joney-daemon/src/link.rs:613-616`, one line per bridge event, through
  the `newsletter` helper just below them.
- Shape: `{ jid, kind }`, where `kind` is `message`, `joined`, `left` or `mute`. It used
  to be three arms emitting the same payload with `reactions`, `views` and `forwards` on
  it, all three always `None`; those fields are gone rather than left looking like data
  that might arrive.
- Missing: a channel's unread badge and last-post line do not move while the client is
  open. The message itself is stored, so opening the channel shows it - the list just
  never says there is anything new.
- What the interface needs: switch on `kind`. `message` means refetch that channel's
  posts; `joined` and `left` mean the channel belongs in or out of the list; `mute` means
  refetch its flags. This one is the least urgent of the seven: nothing is lost, it is
  only quiet.

### 7. `SendQueued` - a message is waiting to go

- Emitted: `crates/joney-daemon/src/commands.rs`, in the send path.
- Missing: a send that was queued rather than sent looks identical to one that
  went. The tick on the message is the only clue, and a queued message may show
  the same tick as a sent one.
- What the interface needs: a distinct state on the row - "waiting" - until the
  `SendResult` for the same `client_id` arrives.

## Also found, and smaller

- `QueueDepth` is declared in `crates/joney-protocol/src/lib.rs` and is neither
  emitted by the daemon nor read by the interface. It is a variant that exists for
  nobody; either it gets a sender or it should go.
- `SendResult` and `MediaProgress` are emitted and the interface does read them,
  so they are not on this list. They are named here only so the next sweep does
  not re-report them.

## How this list was made, so it can be re-made

Every `Event` variant in `crates/joney-protocol/src/lib.rs` was collected, then
every `Event::X` constructed anywhere outside `crates/joney-tui`, then every
`Event::X` named anywhere inside `crates/joney-tui/src`. The difference is the
seven above. When the interface starts handling one, it drops off this list; when
a new event is added to the daemon without a reader, it appears here.
