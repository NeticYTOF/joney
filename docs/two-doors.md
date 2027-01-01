# Two doors to one action

The seam audit compares joney to the bridge. This compares joney to itself: the same intent reached
by more than one path, where each path is individually well formed, compiles, and only one of them
is complete. Every finding here is of a kind that a type checker, a fake bridge and a seam audit all
pass without a word.

## The two that were wrong

**A voice note sent through the sidecar went out as an audio file.** `SendMedia` picks a path: the
sidecar sends the file itself when it holds the session and the message is not a reply or a
view-once, and the bridge's richer call handles the rest. The bridge path turns `voice_note` into
the `Voice` kind; the sidecar path never read it, and the sidecar sets `PTT` from the kind string
(`sidecar/session.go`, `case "audio", "voice"`). Fixed in `01712af`: both paths decide the kind the
same way.

**A scheduled message could not be a reply.** `ScheduleSend` carried the chat, the text, the time
and the zone, and the daemon passed `None` and an empty list for the reply and the mentions - so a
message written as a reply and then scheduled went out as a new message with nothing said. `SendText`
had carried both all along. Fixed in `01712af`: the command carries them, `#[serde(default)]` so an
older client is unaffected.

## The doors that are missing rather than doubled

**Set, and never read back.**

| Action | Write door | Read door |
|---|---|---|
| Archive a chat | `Archive { on: true }` | none: every `ChatsList` in the UI asks for `archived: false` and the list hides archived rows, so an archived chat comes back only by searching for it |
| Star a message | `Star { on: true }` | none: `StarredList` is implemented in the daemon and never sent |

**Implemented in the backend, with no door in the interface at all.**

- `LabelsList`, `LabelCreate`, `LabelAdd`, `LabelRemove`: no label command is ever sent, so labels
  arrive only through the `LabelChanged` event and cannot be applied from the interface.
- `BlocklistList` and `Block`: nothing blocks, and nothing lists what is blocked.
- `GroupsList` and `ChannelList`: nothing lists groups or channels. A group's own info is fetched
  when it is opened (`GroupInfo`), so the group *screen* has data; the list that would lead to it
  has none.

`Command::Subscribe` is a no-op (`Reply::ok_empty`), so none of these arrive as initial state
either. The screens in the spec (10.15, 10.18, 10.25, 10.26) are specced and unbuilt; what this
audit adds is that the backend half is already there, so building them needs no backend work.

## The ones that cannot diverge, and why

Worth copying:

- **Opening a chat** is one function, `App::open_chat`. The list, the hit test, the DM command and
  every other entrance call it, so all of them load messages, mark read, subscribe to presence and
  fetch group info identically. A second entrance that forgot one of those cannot be written without
  writing a second function.
- **Marking read** is one command with two callers - on open (`up_to_message_id: None`) and on a
  message arriving in the open chat (`Some(id)`) - and both go through `MarkRead`.
- **Fetching older history** looks like two commands (`LoadMessages { before }` and `LoadOlder`) but
  is a sequence: `LoadMessages` while the store has more, `LoadOlder` once, to ask the phone. Not two
  doors to one action.
- **Star, pin, mute, archive, unread** are each constructed once, inside `App::act`, and both the
  menu and the key bindings call `act`. One door with two handles.

## What is still open

- The demo mode (`demo.rs`) answers every command by hand. A divergence there is invisible to a real
  bridge, and it is the one place where "it worked in the demo" is not evidence.
- The voice-note fix has no test: proving it needs a sidecar session in the bridge harness, which
  only ever builds a bridge session. Named here rather than left to be assumed.
