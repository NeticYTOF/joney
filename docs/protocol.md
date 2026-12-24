# The daemon/UI wire

One JSON object per line, both directions, over a per-user local socket: a Unix
domain socket on Unix, a named pipe (`\\.\pipe\joney-<user>`) on Windows.

`docs/ui-spec.md` section 2 is the contract; this file records the choices that
document leaves open and the state of each command.

## Envelopes

A request carries its own `id` and the command's fields, flat:

```json
{"id":"7","cmd":"load_messages","chat_jid":"9198…@s.whatsapp.net","limit":50}
```

A reply echoes the id:

```json
{"id":"7","ok":true,"result":{"messages":[],"has_more":false,"from_store":true}}
{"id":"7","ok":false,"error":{"code":"not_paired","message":"device needs pairing"}}
```

A push has no id:

```json
{"event":"MessageNew","message":{…}}
```

Event names are the spec's, in PascalCase. Command names are the spec's, in
snake_case.

## Timestamps

**Every timestamp is an integer of Unix milliseconds, UTC.** The daemon never
sends a formatted string: the UI's clock rules (12-hour, always) live in the UI,
and a formatted string would be wrong the moment the locale or the timezone
changes.

## Errors

`code` is one of `bad_request`, `unsupported`, `not_found`, `bridge_unavailable`,
`bridge_error`, `not_paired`, `rate_limited`, `store`, `io`, `timeout`,
`wrong_chat_kind`. `message` is a sentence for a person. Both are always present:
a code cannot be shown, a message cannot be switched on.

`unsupported` means the command is declared and not built. It is never silent.

## Requests and pushes

A client sends `{"cmd":"subscribe"}` once. Before that it gets replies only; after
that it gets pushes too. This lets a script use the socket without being flooded.

## What the preview is

`Chat.preview` is the last message's body, already truncated to 120 characters
with `one_line`, and `preview_kind` says what kind of message it was. The bridge
does not return a preview at all (`docs/bridge.md`), so the daemon asks for one
message per chat that the UI asks about — `load_messages{limit:1}` is that
request — and caches the answer forever. A row the UI has never asked about shows
its time and nothing else, which is honest and is what the spec wants.

## Command status

Built and tested:

| command | notes |
|---|---|
| `chats_list` | from sqlite; kicks one background refresh when the list has never been filled |
| `load_messages` | sqlite first, then one background bridge fetch that reports `Backlog` |
| `load_older` | asks the phone through `POST /chat/{jid}/history` |
| `chat_get` | one row |
| `send_text` | optimistic row, `SendQueued`, then `SendResult` + the real `MessageNew` |
| `send_media` | image, video, audio, voice note (`ptt`), document, sticker |
| `react` / `unreact` | reflected locally at once, confirmed by the bridge's own event |
| `edit` / `revoke` / `delete_local` | store and bridge kept in step |
| `star` | local only, because the bridge never lists stars |
| `forward` | text or a downloaded file, one target at a time |
| `mark_read` / `mark_unread` / `mark_played` | |
| `typing` | failures are silent; it is the least important thing on screen |
| `pin` / `mute` / `archive` | bridge call plus the daemon's own flag |
| `disappearing` | |
| `label_add` / `label_remove` / `labels_list` | |
| `download_media` | spawned; `MediaProgress`, then `MediaReady` with a path |
| `presence_subscribe` | |
| `contact_list` / `contact_info` / `avatar` | avatar bytes are written to disk and the path returned |
| `group_info` / `group_participants` / `group_invite` / `group_leave` | |
| `account_list` / `account_login_qr` / `account_login_code` / `account_logout` / `account_reconnect` | QR comes back as PNG bytes plus the URL it came from |
| `profile_set` | pushname and about; photo needs an upload and is not built |
| `daemon_status` | the diagnostics screen's data |
| `subscribe` | |

Declared and answered with `unsupported` (see `docs/roadmap.md` for the order):

`group_add`, `group_remove`, `group_promote`, `group_demote`, `group_set`,
`group_revoke_invite`, `group_join`, `group_requests`, `group_request`,
`newsletter_follow`, `newsletter_unfollow`, `newsletter_mute`,
`newsletter_directory`, `newsletter_messages`, `call_start`, `call_answer`,
`call_reject`, `call_hangup`, `poll_vote`, `profile_set{photo}`.

## Socket lifecycle

- The daemon starts, binds the socket, and serves.
- A connection is two tasks: a reader that answers commands, and a writer fed by
  a queue carrying both replies and pushes. A slow command cannot delay a push
  behind it.
- If a connection falls behind on pushes, it is told how many events it missed
  (`Notice` with level `warn`) instead of being silently wrong. The UI refetches.
- A stale Unix socket from a crashed daemon is removed on start; a Windows pipe
  name disappears with the process.
