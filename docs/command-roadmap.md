# The 64 commands nothing sends: sorted

The mirror of `docs/ui-handover.md`: commands the daemon answers that no screen asks for. Sorted
against `docs/ui-spec.md`, which owns the screens.

Three verdicts:

- **gap** - the spec asks for the screen and the interface does not have it.
- **deliberate** - the spec does not ask, or a terminal cannot do it, or the daemon refuses it.
- **spec gap** - the screen needs the command but the spec's own section 2.2 list never names it. A
  screen built from 2.2 alone will find itself without the command it needs.

## The twenty singles

| Command | Verdict | Why |
|---|---|---|
| `ChatGet` | deliberate | The chat list already holds the row the screen draws; a per-chat read is a round trip for data in hand. |
| `SendPoll` | gap | Spec 10.13. The daemon validates and sends; 2.2 names only `poll_vote`, so the screen and the command both need adding. |
| `MarkPlayed` | gap | Spec 10.10. A played receipt for a voice note; nothing in the interface plays audio, so this sits behind playback rather than behind a screen. |
| `Typing` | gap | Spec 2.2 and 10.7. The daemon serves start/stop; the interface sends neither, so a contact never sees "typing" from this client. Needs a throttle, not a key binding. |
| `Disappearing` | gap | Spec 10.15/10.16. Per-chat timer, served, no screen. |
| `ContactInfo` | gap | Spec 10.14. The contact card. The daemon fills what it knows and leaves the rest unknown on a sidecar rather than guessing. |
| `ContactCheck` | deliberate | "Is this number on WhatsApp" belongs to a new-chat-by-number flow the spec does not have. |
| `Avatar` | gap | Spec 10.14/10.23. The daemon fetches the picture, writes it to a file and returns the path. Drawing it needs an image protocol; the fetch half is done and unused. |
| `Block` | gap + spec gap | The block key is in the spec's contact card (`b block`), the daemon implements block and unblock, and 2.2 does not name the command. |
| `BlocklistList` | gap + spec gap | Same pair: the privacy screen's blocked list has no command in 2.2. |
| `BusinessProfile` | gap | Spec 10.14. The "business account" line in the contact card. Served, undrawn. |
| `MessageInfo` | gap + spec gap | Spec 10.12. The info overlay's delivery state and message id come from here; 2.2 never names it. |
| `StarredList` | gap + spec gap | Spec 10.26. The interface stars messages - `Star` is one of the 32 it sends - and has no view that lists them. |
| `SearchAll` | gap | Spec 10.6. The spec calls it `search`, the daemon calls it `search_all`. In-chat search is built; global search is not. |
| `LoadAround` | gap | Spec 10.6, and the sharper half of it: the interface reads `Event::Backlog` but never sends `LoadAround`, so a search hit cannot be jumped to. The handler is there; the request is not. |
| `StorageInfo` | gap | Spec 10.22 Storage section. Owned by the settings screen as a whole, which does not exist. |
| `ClearCache` | gap | Same screen, same reason. |
| `AccountLogout` | gap | Spec 10.3. The interface can link an account (`AccountLoginQr`, `AccountLoginCode`) and cannot unlink one. |
| `AccountReconnect` | gap | Spec 10.3. Paired with logout: a device that dropped cannot be reconnected from the interface. |
| `Hello` | deliberate | The daemon answers it with protocol and daemon version; the socket only classifies it (not a send, so not rate-limited as one). Nothing requires it before other commands. It becomes load-bearing the day the daemon refuses an unknown protocol version, and that day should come before 1.0. |

## The grouped ones

- **Groups (15)** - gap. Spec 10.15/10.16 own the member list and the admin panel. `GroupParticipants`
  is also the read that makes `GroupParticipantsChanged` safe to ignore (see `docs/ui-brief-events.md`).
- **Labels (6)** - gap. Spec 10.25, the whole screen.
- **Channels (7)** - gap. Spec 10.18/10.19.
- **Calls (4)** - deliberate. `CallStart` and `CallState` are two of the four `Unsupported` commands;
  answer, reject and hangup reach the bridge, but 10.21 declares calls unsupported on purpose. Worth
  keeping in view anyway: `CallOffer` arrives whether or not a screen exists, so a call can ring into
  nothing.
- **Profile and privacy (4)** - gap. Spec 10.23/10.24. `PrivacySet` is one of the four `Unsupported`
  commands, so the privacy screen is read-only until the bridge grows the write.
- **Community (3)** - gap, read-only by spec 10.17.
- **Status (4)** - gap. Spec 10.20; send, delete, list and privacy are all implemented.

## What this list is for

The daemon's command surface is roughly twice the interface's. That is not a fault on either side
tonight - the backend was built to the spec and the interface to a first slice of it - but it does mean
two things worth knowing before the next slice:

1. Seven of the spec's own screens need a command that 2.2 does not name (`send_poll`, `message_info`,
   `starred_list`, `block`, `blocklist_list`, `storage_info`, `clear_cache`). Building from 2.2 alone
   hits that wall late.
2. The interface already sends `SearchInChat` and already reads `Event::Backlog`, which is the shape of
   a finished jump-to-hit with `LoadAround` missing in the middle.
