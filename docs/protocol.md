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

A reply echoes the id, and may also echo the command it answered as `cmd`, so a
client never has to guess which shape came back:

```json
{"id":"7","ok":true,"result":{"messages":[],"has_more":false,"from_store":true}}
{"id":"7","ok":false,"error":{"code":"not_paired","message":"device needs pairing"}}
```

A push has no id:

```json
{"event":"MessageNew","message":{…}}
```

**Unknown fields are asymmetric, on purpose.** A command carries `deny_unknown_fields`: it is
written by our own client against this document, so a field nobody knows is a typo, and dropping
it silently would leave the command doing something slightly different from what was asked. An
event carries no such rule: it comes from the other side, and a daemon has to read an event from a
newer bridge or a newer interface without refusing it over a field it has not met yet. A command
that fails says so at the seam; an event that carries extra says what it can.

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

`unsupported` means the command is declared and cannot be done. It is never silent.

## Requests and pushes

A client sends `{"cmd":"subscribe"}` once. Before that it gets replies only; after
that it gets pushes too. This lets a script use the socket without being flooded.

## What the preview is

`Chat.preview` is the last message's body, already truncated to 120 characters
with `one_line`, and `preview_kind` says what kind of message it was. The bridge
does not return a preview at all (`docs/bridge.md`), so when the daemon connects it
asks for one message for each of the 60 most recent chats it has nothing for. A row
past those shows its time and nothing else until it is opened.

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
`labels_list`, `poll_vote`, `download_media`, `presence_subscribe`,
`contact_list`, `contact_info`, `avatar`, `group_info`, `group_participants`,
`group_add`, `group_remove`, `group_promote`, `group_demote`, `group_set`
(name, topic, locked, announce, member add mode, join approval, disappearing),
`group_invite`, `group_revoke_invite`, `group_join`, `group_leave`,
`group_requests`, `group_request`, `account_list`, `account_login_qr`,
`account_login_code`, `account_logout`, `account_reconnect`, `profile_set`
(pushname, about, photo), `daemon_status`, `chat_delete`, `chat_clear`,
`draft_set`, `block`, `contact_check`, `business_profile`, `message_info`,
`starred_list`, `search_in_chat`, `search_all`, `load_around`, `storage_info`,
`clear_cache`, `channel_info`, `channel_create`, `channel_follow`,
`channel_mute`, `channel_messages`, `channel_directory`, `send_status`,
`delete_status`, `label_create`, `label_rename`, `label_delete`, `group_create`,
`group_export_participants`, `group_photo`, `profile_get`, `privacy_get`,
`blocklist_list`.

No command field is called `id`. The request's own `id` is flattened into the same
object as the command's fields, so a command field with that name is two keys with one name and
serde keeps whichever it writes last: the reply goes out against the wrong id, or the command
names the wrong schedule, and both sides look right. A command that acts on one thing says what it
acts on: `chat_jid`, `message_id`, `channel_id`, `label_id`, `schedule_id`.

Tested means against a stand-in bridge that refuses any route or field not in the
published spec (`crates/joney-daemon/tests/bridge.rs`), not a real account.

Declared, answering `unsupported` with a sentence:

`channel_update`, `privacy_set`, `community_info`, `community_link`,
`community_unlink`, `status_list`, `status_privacy`, `call_start`, `call_answer`,
`call_reject`, `call_hangup`, `call_state`. The bridge has no
route for them, except calls, which are explained below.

Two of those can never be built on a linked device and say so in their sentence:
`status_list` and `status_privacy` (other people's statuses are delivered to the
phone, not to a linked device).

**Calls** are refused by design. `call_start`, `call_answer`, `call_reject`,
`call_hangup` and `call_state` all answer `unsupported` with one shared sentence,
`CALLS_NOT_BUILT` in `crates/joney-daemon/src/commands.rs`:

> calls are declared and not built. A real call needs WhatsApp's call signalling and an SRTP/DTLS media path, neither of which any library in this stack implements; whatsmeow parses incoming call events and can reject, and that is all. Weeks to months for 1:1 audio, with real risk to the account.

That sentence is the contract, not a placeholder. A second sentence for the same
refusal is a merge regression: it tells the person who typed one command
something different from the person who typed the next.

## Events the daemon pushes

`MessageNew`, `MessageEdit`, `MessageRevoked`, `MessageDeleted`,
`ReactionChanged`, `PollChanged`, `Receipt`, `ChatUpsert`, `ChatRemoved`, `ChatFlagChanged`,
`Presence`, `ChatPresence`, `GroupParticipantsChanged`, `GroupInfoChanged`,
`LabelChanged`, `NewsletterUpdate`, `CallOffer`, `CallState`, `AccountState`,
`SendQueued`, `SendResult`, `MediaProgress`, `MediaReady`, `Backlog`,
`BridgeState`, `QueueDepth`, `Notice`.

`NewsletterUpdate` is one event with a `kind` of `message`, `joined`, `left` or `mute`.
The bridge reports four separate channel things; they arrive as one shape and the kind
says which it was, so the interface switches on one event name and labels the row from
the kind. The event carries nothing else beyond the channel's `jid`: the bridge does not
pass on the name, the role or the mute state that the webhook carries.

## Socket lifecycle

- The daemon starts, binds the socket, and serves.
- A connection has a reader, and a writer fed by a queue carrying both replies and
  pushes. Sends are done one after the other, and so are other changes, so that
  what is said first happens first. Questions wait for neither: a chat opens
  while a video uploads. Replies can therefore come out of order; match them by
  `id`.
- If a connection falls behind on pushes, it is told how many events it missed
  (`Notice` with level `warn`) instead of being silently wrong. The UI refetches.
- A stale Unix socket from a crashed daemon is removed on start; a Windows pipe
  name disappears with the process.

## The id nobody uses

A request carries an `id`, the reply echoes it, and the client does not read it. `on_reply` in
`crates/joney-tui/src/app.rs` switches on the command name instead, so two requests of the same
command in flight cannot be told apart: each handler has to re-check what it can - which chat a
page is for, which popup asked for the contacts - and anything it cannot check is luck.

Nothing has broken yet because nothing sends two of the same command at once. The first feature
that does - two chats opened quickly, a retry while the first is still out, a page asked for
twice - gets an answer it cannot attribute, and the failure looks like wrong data rather than a
bug: another chat's messages, a list from a moment ago, a row that never resolves.

So: if a reply can be matched by its id, match it by its id. A command name is a type; the id is
the instance. The same shape is worth looking for anywhere a client mints an id, puts it on the
wire, gets it back and then matches on something else.
