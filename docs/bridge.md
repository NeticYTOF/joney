# The bridge: what it actually gives us

Everything here was read from `aldinokemal/go-whatsapp-web-multidevice` at
**v10.9.0**: `docs/openapi.yaml` and `docs/webhook-payload.md` in that repo. Not
from memory, and not from the dashboard's behaviour.

joney talks to it over REST plus one websocket. It never speaks WhatsApp's own
protocol, and it never guesses a field that is not in the spec.

## Auth and addressing

- **Basic auth** on every request when the bridge was started with
  `APP_BASIC_AUTH`. joney sends it on REST and on the websocket handshake.
- **`X-Device-Id`** on everything device-scoped. The bridge holds several device
  slots (one per paired account); the header says which one a call is about.
- **`/statics/*`** (QR images, downloaded media) needs the same basic auth when
  `GET /app/info` reports `statics_require_auth`.
- `409 DEVICE_NOT_READY` means the slot needs a pairing or a reconnect. joney
  reports that as `not_paired`, not as a generic failure.
- `429` with `SEND_PACING_LIMITED` or `WA_REACHOUT_TIMELOCK` is WhatsApp's own
  pacing; the body carries `retry_after` in seconds.

## Endpoints joney uses

| what | endpoint |
|---|---|
| is it up, what can it do | `GET /app/info`, `GET /health` |
| accounts | `GET /devices`, `GET /devices/{id}/status`, `POST /devices`, `DELETE /devices/{id}` |
| pairing | `GET /devices/{id}/login` (QR url + `qr_duration`), `POST /devices/{id}/login/code`, `POST /devices/{id}/logout`, `POST /devices/{id}/reconnect` |
| chat list | `GET /chats` (`limit`, `offset`, `archived`, `label_id`, `search`, `include_labels`) |
| messages | `GET /chat/{jid}/messages` (`limit`, `offset`, `search`, `start_time`, `end_time`, `media_only`), `POST /chat/{jid}/history` |
| chat flags | `POST /chat/{jid}/read`, `/pin`, `/mute`, `/archive`, `/disappearing`, `/delete`, `/label` |
| sending | `POST /send/message`, `/send/image`, `/send/file`, `/send/audio`, `/send/video`, `/send/sticker`, `/send/poll`, `/send/contact`, `/send/link`, `/send/location` |
| presence | `POST /send/presence`, `POST /send/chat-presence`, `POST /user/presence/subscribe` |
| message actions | `POST /message/{id}/reaction`, `/update`, `/revoke`, `/delete`, `/star`, `/unstar`, `/read`, `/played`, `/poll-vote`, `/forward` |
| media | `GET /message/{id}/download?phone=<chat jid>` |
| contacts | `GET /user/info`, `/user/avatar`, `/user/check`, `/user/my/contacts`, `/user/my/groups`, `/user/business-profile`, `/user/my/privacy`, `POST /user/block`, `/user/unblock`, `POST /user/pushname`, `/user/about` |
| labels | `GET /labels`, `POST /labels`, `PATCH /labels/{id}`, `DELETE /labels/{id}` |
| groups | `GET /group/info`, `GET /group/participants`, `POST /group/participants{,/remove,/promote,/demote}`, `/group/invite-link`, `/group/leave`, `/group/name`, `/group/topic`, `/group/photo`, `/group/locked`, `/group/announce`, `/group/member-add-mode`, `/group/join-approval`, `/group/participant-requests*` |
| channels | `GET /user/my/newsletters`, `/newsletter/info`, `/newsletter/messages`, `/newsletter/directory`, `POST /newsletter/follow`, `/unfollow`, `/mute`, `/unmute` |
| calls (beta) | `POST /call/start`, `/call/answer`, `/call/hangup`, `/call/reject`, `GET /call/status`, `/call/logs` |

## The websocket

`GET /ws?device_id=<id>&events=*`. Each frame is
`{"code":"WEBHOOK_EVENT","message":"<event>","result":{…}}` where `result` is the
same body an HTTP webhook would deliver: `event`, `device_id`, `device_jid`,
`timestamp`, `payload`.

Event names the bridge emits: `message`, `message.reaction`, `message.revoked`,
`message.edited`, `message.ack`, `message.deleted`, `chat_presence`, `presence`,
`group.participants`, `group.info`, `group.joined`, `label.edit`,
`label.association`, `newsletter.joined`, `newsletter.left`,
`newsletter.message`, `newsletter.mute`, `call.offer`, `call.accept`,
`call.reject`, `call.terminate`, `device.paired`, `device.connected`,
`device.disconnected`, `device.logged_out`, `device.temporary_ban`,
`device.reachout_timelock`.

Two properties that shape the daemon:

- **Nothing is replayed.** Events missed while the socket is down are gone, but
  the messages are in the bridge's store. On reconnect joney refetches the chat
  list and, for every chat that moved on, reads back to the last message it has
  (`crates/joney-daemon/src/history.rs`). Those count as unread.
- **A socket that falls behind is disconnected by the server.** joney treats
  that as a reconnect, not an error.

Shapes that are easy to get wrong, taken from the docs:

- `message.ack` carries **`ids`** (an array) plus `receipt_type`
  (`delivered` / `read` / `played`).
- `message.edited` names the edited message **`original_message_id`**, not `id`.
- `message.revoked` names it **`revoked_message_id`**.
- `chat_presence` says **`composing`** / **`paused`**, not `start` / `stop`.
  Recording a voice note is `composing` with `media: "audio"`.
- A live photo, video or voice note is a **key** on the message (`image`,
  `video`, `video_note`, `audio`, `document`, `sticker`) with `media_info` beside
  it. The REST row says `media_type` instead.
- A poll vote is a **`message`** event with `poll.type: "vote"`. It is not a
  message and must not be shown or counted as one.
- `group.participants` says `type` (`join` / `leave` / `promote` / `demote`) and
  `jids`, with the group in `chat_id`.
- Reading a chat on the phone arrives as a `read` or `read-self` ack **from your
  own jid**.

And of REST:

- `results` is **left out** when there is nothing to say. That is a success.
- A page is at most 100 rows.
- `POST /chat/{jid}/read` only sets the chat's mark. The blue ticks come from
  `POST /message/{id}/read`, once per message.
- `POST /chat/{jid}/history` only asks the phone. What comes back lands in the
  bridge's store with no event, so joney looks there for half a minute.
- `POST /group/participants` can succeed as a request and fail for each person;
  the answer has a line per person.
- `GET /user/avatar` answers with a link to WhatsApp's own servers. joney fetches
  it **without** the bridge's password.
- Mute takes 8 hours, a week, or forever, and nothing else.

## Names that differ on purpose

Two places where a field is called one thing in Rust and another on the wire. Both are load-bearing,
and both look like untidiness to a reader who has not seen the Go.

**`WebhookConfig` in `joney-protocol`.** The fields are `url`, `secret_set`, `headers_set`,
`events`, `insecure_skip_verify`; the bridge sends `webhook_url`, `webhook_secret_set`,
`webhook_headers_set`, `webhook_events`, `webhook_insecure_skip_verify` (`webhookFields` in
`ui/rest/device.go`). Each field carries `#[serde(alias = "...")]` for the wire name. Delete the
aliases so the two agree and the struct deserialises to all-defaults with no error: an empty url and
three `false` flags, on a bridge that answered correctly. The settings screen then shows a device
with no webhook configured, which is a lie nobody can see.

**`GroupParticipantsPayload.action`.** The Rust field is `action`, the wire key is `type`, and
`#[serde(rename = "type")]` is what joins them. The values are `join`, `leave`, `promote` and
`demote` (`event_group.go`), which is what `link.rs` matches on.

The rule that follows: a field name is not evidence. Before calling a name a mismatch, read the
struct's serde attributes *and* the builder that produces the payload. Three of the four "findings"
in the seam audit were this - a field hidden in an embedded `BaseRequest`, a `rename`, and these
aliases - and every one of them would have been a wrong report.

## What the bridge does not give us

This is the honest table. Each row is a thing WhatsApp Web shows that the bridge
does not expose, and what joney does instead.

| WhatsApp Web has | bridge reality | joney |
|---|---|---|
| last-message preview in the list | `GET /chats` returns jid, name, time, archived, ephemeral, labels, no preview | the daemon asks for one message for each of the 60 most recent chats it knows nothing about, once, and keeps the row current from events after that |
| unread count | no count anywhere | the daemon counts what arrives and what was missed while the line was down; reading on the phone clears it. On the very first look everything is taken as read |
| pinned state | settable, never returned | local: the daemon persists it and re-applies it |
| muted state | settable, never returned | local, same caveat |
| ticks on your own messages | not in the REST message row | `message.ack` events only; before one, `sent` |
| "edited" marker | not on the stored message | the daemon remembers `message.edited`; edits from before joney ran are invisible |
| starred list | settable, never listed | local set: "starred on this device" |
| profile and group photos | `GET /user/avatar` gives a link | fetched once and kept on disk |
| viewing other people's statuses | not exposed | posting and deleting only; the screen says so in one line |
| privacy settings | `GET /user/my/privacy` is read-only | read-only screen with the reason shown |
| WhatsApp's linked-device list | not exposed | the screen lists bridge device slots and says that is what they are |
| global message search | only `?search=` inside one chat | joney's own store for everything, plus the bridge for the N most recent chats |
| communities | `group/info` says whether a group belongs to one; no list and no admin routes | answers `unsupported` with that sentence |
| calls | signalling for 1:1 voice, beta | answers `unsupported`: there is no audio path in joney |
| view-once media | handed over like any other file | honour-system gate in the UI |
| sending a GIF | `gif_playback` on `/send/video` | an mp4 is sent with it; a real `.gif` file is not converted |
| typing and presence | receive works, but an "available" device stops the phone getting push notifications | presence is a setting, default off, with that consequence written next to it |

Anything not in that table is fully supported and should be built without
apology.

## One field that is a string when it looks like a list

`device_webhook_patch`'s `webhook_events` is a `*string` on the bridge, and its forwarder splits it
on commas (`infrastructure/whatsapp/webhook_forward.go`). A list of event names is the obvious thing
to send, and the real bridge answers it with a bare `400 Invalid request body` - found by driving the
command against gowa v10.9.0 on 2 January. The daemon joins a list into that string, and refuses a
list holding something that is not a name with a sentence that says what the field wants. Everything
else in the patch keeps the bridge's names: `webhook_url`, `webhook_secret`,
`webhook_insecure_skip_verify`, `webhook_headers`.
