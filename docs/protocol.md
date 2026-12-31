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

Two rules, both visible in the code:

- **Declared is not working.** A command that exists in the enum and has no
  implementation answers `{"ok":false,"error":{"code":"unsupported","message":"…"}}`
  with a sentence naming what is missing. Never an empty success, never a
  plausible fake.
- **The surface is complete before the implementations are.** The UI is built
  against the full list below, so every screen has a shape to call.

Built and tested (answer with real data):

`hello`, `subscribe`, `chats_list`, `chat_get`, `load_messages`, `load_older`,
`send_text`, `send_media`, `send_poll`, `react`, `unreact`, `edit`, `revoke`,
`delete_local`, `forward`, `star`, `mark_read`, `mark_unread`, `mark_played`,
`typing`, `pin`, `mute`, `archive`, `disappearing`, `label_add`, `label_remove`,
`labels_list`, `poll_vote`, `download_media`, `media_tile` (one tile of a
downloaded picture, decoded for the pane), `presence_subscribe`,
`contact_list`, `contact_info`, `avatar`, `group_info`,
`group_add`, `group_remove`, `group_promote`, `group_demote`, `group_set`
(name, topic, locked, announce, member add mode, join approval, disappearing),
`group_invite`, `group_revoke_invite`, `group_invite_people`, `group_join`,
`group_leave`,
`group_requests`, `group_request`, `account_list`, `account_login_qr`,
`account_login_code`, `account_logout`, `account_reconnect`, `profile_set`
(pushname, about, photo), `daemon_status`, `chat_delete`, `chat_clear`,
`draft_set`, `block`, `contact_check`, `business_profile`, `message_info`,
`starred_list`, `search_in_chat`, `search_all`, `load_around`, `storage_info`.

Built for a sidecar session, and answering `unsupported` with a sentence for a
bridge session (their arms say which route the bridge uses instead):

`privacy_get`, `privacy_set`, `status_privacy`, `send_status`, `block`,
`blocklist_list`, `group_create`, `group_leave`, `channel_info`,
`channel_create`, `channel_follow`, `channel_mute`, `channel_messages`,
`channel_directory` (the subscribed view only; the search across all channels
needs a cursor whatsmeow does not expose).

A session-host switch is the only difference between those two groups: the
daemon picks a route by the host's name, so a command built for one host answers
for that host and says why for the other, rather than pretending or failing
silently.

**One command changes route by its arguments, not by the host.** `send_text`
goes through whichever host holds the session, except when it carries a
non-empty `mentions[]`: the sidecar's `send_text` has no field for them, so a
message with a mention is sent over the bridge instead, with the mention jids
attached. If no bridge answers, that send fails where it is rather than falling
back to the session host, because a mention that quietly became plain text is
worse than a message that did not go. A message with no mention never leaves the
session host. Both directions are pinned by
`crates/joney-daemon/src/session_link.rs`.

Declared, answering `unsupported` with a sentence:

`channel_update`, `delete_status`, `label_create`, `label_rename`,
`label_delete`, `group_export_participants`, `profile_get`,
`community_info`, `community_link`, `community_unlink`, `clear_cache`,
`call_start`, `call_answer`, `call_reject`, `call_hangup`, `call_state`.

One of those can never be built and says so in its sentence: `status_list`
(other people's statuses are delivered to the phone, not to a linked device).
`channel_update` is the other kind of never: whatsmeow has no route to rename a
channel or change its description, so a linked device cannot do it and the
sentence says that rather than "not built yet".

**Calls** carry one shared sentence, `CALLS_NOT_BUILT` in
`crates/joney-daemon/src/commands.rs`, because a real call needs WhatsApp's call
signalling plus an SRTP/DTLS media path that no library in this stack implements.

## Events the daemon pushes

`MessageNew`, `MessageEdit`, `MessageRevoked`, `MessageDeleted`,
`ReactionChanged`, `Receipt`, `ChatUpsert`, `ChatRemoved`, `ChatFlagChanged`,
`Presence`, `ChatPresence`, `GroupParticipantsChanged`, `GroupInfoChanged`,
`LabelChanged`, `NewsletterUpdate`, `CallOffer`, `CallState`, `AccountState`,
`SendQueued`, `SendResult`, `MediaProgress`, `MediaReady`, `Backlog`,
`BridgeState`, `QueueDepth`, `Notice`.

## Socket lifecycle

- The daemon starts, binds the socket, and serves.
- A connection is two tasks: a reader that answers commands, and a writer fed by
  a queue carrying both replies and pushes. A slow command cannot delay a push
  behind it.
- If a connection falls behind on pushes, it is told how many events it missed
  (`Notice` with level `warn`) instead of being silently wrong. The UI refetches.
- A stale Unix socket from a crashed daemon is removed on start; a Windows pipe
  name disappears with the process.
