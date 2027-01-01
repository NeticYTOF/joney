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

## The routes with no client method, late on 1 January

Computed by diffing the bridge's route table against the fake's. 45 routes, and the
groups say what each one is for. Every one of them also has no client method, so this is the same
list as the commands this side has never sent, in the order the bridge offers them.

- `DELETE /user/avatar`
- `GET /app/metrics`
- `GET /call/logs`
- `GET /call/recording`
- `GET /call/status`
- `GET /devices/*`
- `GET /devices/*/passkey`
- `GET /devices/*/proxy`
- `GET /devices/*/webhook`
- `GET /group/info-from-link`
- `GET /group/participant-requests`
- `GET /group/participants/export`
- `GET /metrics`
- `GET /send/schedules`
- `GET /send/schedules/*`
- `POST /call/answer`
- `POST /call/hangup`
- `POST /call/media`
- `POST /call/reject`
- `POST /call/start`
- `POST /devices/*/passkey/confirm`
- `POST /devices/*/passkey/response`
- `POST /devices/*/proxy/check`
- `POST /group/announce`
- `POST /group/join-with-link`
- `POST /group/leave`
- `POST /group/locked`
- `POST /group/name`
- `POST /group/participant-requests/approve`
- `POST /group/participant-requests/reject`
- `POST /group/participants/demote`
- `POST /group/participants/promote`
- `POST /group/participants/remove`
- `POST /group/topic`
- `POST /message/*/pin`
- `POST /message/*/unpin`
- `POST /send/contact`
- `POST /send/interactive`
- `POST /send/link`
- `POST /send/location`
- `POST /send/schedules/*/cancel`
- `POST /send/schedules/*/pause`
- `POST /send/schedules/*/resume`
- `POST /user/avatar`
- `PUT /devices/*/proxy`

Two things to read before picking from it. `/call/*` exists in the bridge, and the VoIP build flag is
what decides whether a running instance has it (`app/info`'s `voip`), so `CallState` and
`CallHangup` are capability-gated rather than missing: refusing them outright is the wrong answer for
a bridge built with calls on. And `/send/schedules/*` is a scheduler this side has no concept of,
which is a design question before it is a command.

## Scheduling, the two sizes, late on 1 January

The `/send/schedules/*` routes are the last block with no client method, and reading them splits the
job in two.

**Small: one field on every send.** `ScheduleOptions` is embedded in every send request, so
`scheduled_at` (with `timezone`, and optionally `recurrence` and its friends) is all a "send at nine"
needs on top of the send this side already does. The answer carries `schedule_id`, `scheduled_at` and
`next_run_at`; the client keeps the first and drops the other two, and `finish_send` records a
`message_id` a scheduled send does not have. That is the cheap half, and it is one field plus the
record of what was scheduled.

**Big: a repeating send, and a list of them.** `Schedule` repeats on a calendar and reports
`occurrence_count`, `next_run_at`, `attempts` and `last_error`, and `GET /send/schedules` pages the
lot with `pause`, `resume` and `cancel` on each. The question to answer first is what a repeating
message is in a chat transcript, and what the interface shows when a scheduled send fails at 9am while
nobody is looking. `docs/open-findings.md` has the shapes.
