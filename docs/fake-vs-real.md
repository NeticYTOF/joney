# The fake bridge, against the real one's Go source

The fixture the daemon's tests talk to is `Fake` in `tests/bridge.rs`. It answers 54 routes. The real
bridge is GOWA, Go and Fiber, in `.bridge/src/src` (601 Go files, untracked). This pass read the
route registrations (`ui/rest/*.go`), the response structs (`domains/*/*.go`), the envelope and error
types (`pkg/utils/response.go`, `pkg/error/*.go`), the pagination helper
(`domains/pagination/page.go`) and the per-handler parameter parsing, and compared each fake answer
with the handler behind it.

## What the fake already had right

- **The envelope.** `utils.ResponseData{code, message, results}`, `results` left out when empty, and a
  validation failure as `400` with `code: "VALIDATION_ERROR"`. The fake's 400 and its success shape
  are exactly this.
- **The websocket frame.** `BroadcastMessage{code, message, result}` with the device id kept
  server-side (`json:"-"`). The fake's `{"code": "WEBHOOK_EVENT", "message": event, "result": {...}}`
  is the real frame.
- **Labels.** `{id, name, color, type}` is the whole `chat.Label` struct.
- **Privacy and blocklist.** The fake's five privacy keys are the five fields of
  `MyPrivacySettingResponse`, and its blocklist rows are `BlocklistItem`, including the `pn` that is
  omitted when empty.
- **Required body fields.** `read` and `muted` are `*bool` in the real request structs, with a comment
  saying a body without them must be rejected rather than read as false. The fake requires both.

## What was wrong, and is fixed

1. **`limit` had an upper bound of 100.** It does not. `pageQueryInt` rejects `limit` or `count` of
   zero *when the parameter is present*, and nothing rejects a large one: the store caps a page at
   1000 in silence (`sqlite_repository_chats.go`). The fake now rejects only a zero, and applies the
   real `Slice` semantics - a zero limit means every row from the offset on.
2. **Pagination metadata was `{total}`.** The real `Metadata` is `{limit, offset, total}`. Both list
   routes now send all three.
3. **`GET /chat/:jid/messages` returned `{data}` alone.** The real `GetChatMessagesResponse` is
   `{data, pagination, chat_info}`. The fake now sends the page metadata and the chat row, so a client
   that reads them is not reading a key the fake never produces.
4. **`POST /chat/:jid/history` returned `{status}`.** `RequestChatHistoryResponse` carries
   `status, chat_jid, requested_count, anchor_message_id, anchor_timestamp`.
5. **`GET /group/participants` had no pagination and no name.** `GetGroupParticipantsResponse` embeds
   `pagination.Page`, so the reply carries `{data, pagination, group_id, name}`; each participant also
   carries `is_super_admin`, which Go always marshals.
6. **Two request parameters were missing from the tables**, so the fake would have refused a real
   request: `has_media` on `GET /chats`, and `media_only`, `is_from_me`, `include_labels` on
   `GET /chat/:jid/messages`. All four are read by the real handlers.
7. **Fields the real structs always send were absent** from several canned answers - `is_connected`
   and `is_business` on a device's status, `picture_id` and `devices` on user info, `id` and `type`
   on an avatar, the five empty business-profile fields, `group_id` on an invite link, and
   `message_id`, `status`, `file_path`, `file_size` on a download. Go marshals a zero value rather
   than omitting the key, so a client that reads one of these and finds it missing is reading a
   response the bridge cannot produce.
8. **`GET /group/info` sent four fields of twenty.** `GroupInfoResponse` always sends the flags -
   `is_locked`, `is_announce`, `is_ephemeral`, `disappearing_timer`, `is_incognito`,
   `is_join_approval_required`, `member_add_mode`, `addressing_mode`, `is_parent`,
   `is_default_sub_group`, `is_suspended` - plus `owner_jid`, `topic` and the zero timestamps. The
   fake now sends them at their Go zero values, which is what a bridge with nothing to say sends.

## What is still a guess, and now says so in the file

The list sits at the top of the fake, above `struct Fake`:

- the `500` code `INTERNAL` - the real codes are typed and named, and the code a recovered panic
  carries was not traced;
- the `404` body - Fiber's default is plain text, not JSON;
- the `status` sentence on a send and a download;
- the per-participant array from `POST /group/participants`, and the mute-duration rule
  (0, 28800, 604800), which the request struct documents but whose enforcement was not read;
- refusing an unknown query parameter at all. Fiber ignores one. That check stays because it catches
  a typo the real bridge would swallow, but it is the fake being stricter than reality, not a model
  of it.

## What this changes about the tests

Nothing in the daemon's parsing should move: no response model in `joney-bridge` uses
`deny_unknown_fields`, so extra keys are ignored, and the added keys are ones the real bridge always
sends. The one behaviour that could: the fake no longer refuses a large `limit`, so the chat-list
paging test now proves the daemon's own clamp rather than the fake's refusal. That was always the
weaker of the two, and it is the honest one.

## Second pass: the catch-all routes

Every route that was falling through to the fake's `{code, message}` arm has now been read in its
handler and answered with what the handler sends.

- **Message actions.** Revoke, read, update, poll-vote and reaction answer with
  `GenericResponse{message_id, status}`. Star, unstar and delete answer with **no results at all** -
  the catch-all was already right for those three.
- **Group writes.** Group photo answers with `SetGroupPhotoResponse{picture_id, message}`.
  member-add-mode and join-approval answer with a message and no results.
- **A device logout** answers with `{"device_id": ...}` and the message "Logout requested".
- **User writes and newsletter.** pushname, about, follow and unmute answer with a message and no
  results, which the catch-all already did.
- **A 500 says `INTERNAL_SERVER_ERROR`**, the code `pkg/error/generic_error.go` gives the generic
  server error. The fake said `INTERNAL`, which the bridge never sends.
- **`duration_seconds` is not validated.** The fake refused anything but 0, 28800 or 604800. Those
  three values are documented on the request struct and enforced nowhere: the field is only read and
  passed on. The fake accepts what the bridge accepts now.
- **`POST /group/participants`** answers `[]ParticipantStatus{participant, status, message}` - the
  array shape is the real one, and only the words inside it are unread.
- **`GET /app/info`** sends a map of 29 keys, not a version. The fake now sends all of them.

### What is still a guess

- the `message` of an envelope where the handler passes a service's `response.Status` through, and the
  `status` inside a `GenericResponse` - both are sentences built in the usecase, and only some were
  read;
- the body a recovered panic carries: the generic 500 code is real, but the middleware that turns a
  panic into a response was not read;
- the 404 body: Fiber's default is plain text;
- the capability values in `/app/info`, which are a bridge with VoIP off;
- refusing an unknown query parameter, which the real API does not do.

## The event bodies, which are two shapes and not one

The fake sent one event body for everything: `{event, device_id, device_jid, timestamp, payload}`.
The bridge sends two.

- **A message-family event** carries `{event, device_jid, timestamp, payload}` and **no `device_id`**,
  with `timestamp` copied out of the payload rather than stamped
  (`infrastructure/whatsapp/event_message.go`, `WebhookEvent.body()`).
- **A device event** carries `{event, payload, timestamp, device_id}`, adds `device_jid` only when
  the slot has one, and stamps its own `timestamp` (`event_device.go`, `forwardDeviceEvent`).

`happens()` now sends each. The old union meant a `device_id` was available on a message event,
which the real bridge never sends there - harmless today, because only the device events read it,
and exactly the kind of fixture field that stops being harmless when someone starts reading it.

## The request parameters, struct by struct

The route table's third column is what the fake accepts. Read against every request struct in
`domains/*/`, ten parameters the real handlers read were missing, so the fake would have refused a
request the bridge accepts:

| Route | Missing |
|---|---|
| `POST /send/message` | `allow_reshare` |
| `POST /send/image` | `mentions`, `image_url`, `compress`, `hd`, `allow_reshare` |
| `POST /send/video` | `mentions`, `video_url`, `compress`, `hd`, `allow_reshare` |
| `POST /send/audio` | `audio_url`, `mime_type` |
| `POST /send/file` | `file_url`, `mime_type`, `mentions` |
| `POST /message/:id/forward` | `duration`, `force_reupload` |
| `GET /user/avatar` | `is_community` |
| `GET /group/participants` | `limit`, `offset` |
| `POST /group/participants` | `invite_caption` |
| `GET /newsletter/info` | `invite` |

The two required-field sets held up: `read`, `muted`, `pinned`, `archived`, `timer_seconds`,
`label_id`/`labeled`, `push_name`, `about`, `name`, `title`/`participants`, `group_id`,
`newsletter_id`, `question`/`options`/`max_answer` and `phone` are all fields the real structs have.
`color` on a new label is the one place the fake is looser than the struct, which marks it required -
a missing colour is 0 to Go either way.

## The error path, read at last

`ui/rest/middleware/recovery.go` is the middleware that turns a panic into a response, and it settles
what the fake was guessing at:

- a plain panic becomes **500, `INTERNAL_SERVER_ERROR`**, with `fmt.Sprintf("%v", err)` as the message;
- a bind failure becomes **400, `VALIDATION_ERROR`**, "Invalid request body" or "Invalid request query";
- a `GenericError` - `ValidationError`, `DeviceStateError`, `notFoundError` and the rest - becomes its
  own status and code, so a validation panic is 400 `VALIDATION_ERROR` and a missing label is 404
  `NOT_FOUND`;
- a context deadline becomes 504 `GATEWAY_TIMEOUT`, and `ErrRecipientNotOnWhatsApp` becomes the
  `InvalidJID` status and code.

The fake's 400 and 500 were already the right shapes; the 500's code is now the bridge's own.

The same reading fixed a smaller thing. `pageQueryInt` rejects a zero `limit` or `count` only in the
handlers that use it - the chat lists, the newsletter lists, calls, schedules and blasts - and
`pagination_test.go` says the rest return everything for `limit=0`. The fake rejected a zero on every
route with a `limit`, which would have refused a request `GET /labels` accepts. It rejects a zero only
on the three routes here that really do.

## The limit of the whole fixture: names, not types

Every check in the fake is by parameter name. `c.Bind().Body` fails when a field has the wrong type,
and the recovery middleware turns that into 400 "Invalid request body" - so a client that sends
`mentions` as a string where the struct wants a slice is refused by the real bridge and accepted here.
The fake never looks at a value's shape.

That is written into the file now. It is the one class of mistake this fixture cannot catch, and it is
worth knowing before trusting a green run: everything above is about which keys exist, and nothing is
about whether the values are the right kind.

## The daemon's own requests, against the same structs

The fixture cannot catch a wrong-typed body (see the limit above), so the only way to know is to read
the client and the structs together. `crates/joney-bridge/src/client.rs` makes 29 calls with a path.

**Three send routes the fake did not answer.** `send_media` posts to `/send/{kind}`, and the kind can
be `sticker`; the client also posts to `/send/presence` and `/send/chat-presence`. None of the three
was in the table, so each would have come back 404 with "no such route" recorded. All three answer
`Message: response.Status, Results: response` in their handlers, which is the shape the fake's send
arm already gives.

**The body fields hold up.** `SendTextBody` is `phone, message, reply_message_id, mentions, duration,
background_color, text_color, font`, all of which `MessageRequest` has, with the optional ones
skipped rather than sent as null. `duration` is `*int` on the Go side and `Option<i64>` here, so a
missing one is nothing on both. `SendPollBody` matches `PollRequest`. `ReadBody`, `PinBody`,
`MuteBody`, `ArchiveBody`, `DisappearingBody`, `LabelBody` and `LabelEditBody` match their structs
field for field. `read` and `muted` are sent as plain bools, which is what the pointers want - always
present, never a null.

**One field name differs, deliberately.** `PresenceBody` sends `kind` and renames it to `type`, which
is what `PresenceRequest` calls it. That is the only place the two names disagree, and the rename is
in the struct.

**Media is multipart, not JSON.** `send_media` sends `phone`, the file under the field name its kind
maps to (`image`, `video`, `audio`, `sticker`, `file`), and then `caption`, `reply_message_id`,
`view_once`, `ptt` or `gif_playback` where they apply. Every one of those is a field on the request
struct for that route.

**Still unmodelled:** `GET /devices/:id/login` and `POST /devices/:id/login/code`. The daemon's login
path has no fixture, so nothing in the suite exercises it.

## The sentences, which are the usecases' and not the handlers'

The `status` inside a `GenericResponse` and the `message` beside it are built one level down, in the
usecase, so reading the handlers was not enough. `usecase/chat.go` says `"success"` for every chat
mutation and `"requested"` for a history ask. `usecase/message.go` builds
`"Mark as read success <id>"`, `"Mark as played success <id>"`, `"Poll vote sent"`,
`"Revoke success <phone> (server timestamp: <ts>)"`, `"Update message success <phone> (...)"` and
`"Reaction sent to <phone> (...)"`. `usecase/send.go` builds `"Message sent to <phone> (...)"` and
`"Send presence success <type>"`.

The fake builds those now, with its own fixed stamp standing in for a server timestamp it cannot
know. The words and the shape are the bridge's; the stamp is the one thing in them that is not.

## The pairing path, which had nothing behind it

`GET /devices/:id/login` and `POST /devices/:id/login/code` were the only two routes the client can
reach that the fake did not answer, and they are the first thing a new person meets.

`LoginDevice` does not return the QR image; it returns `{device_id, qr_link, qr_duration}`, and
`BridgeHost::pair_start` fetches the image from that link. The fake links to its own `/statics/qr.png`,
which it already serves. `LoginDeviceWithCode` returns `{device_id, pair_code}`.

A test now walks the whole path: ask for a QR, check the duration and the link, check the bytes came
back, then ask for a pairing code and check it and the phone the bridge was given.

## The error paths, which no test had ever walked

The fake answered 200 to everything its table allowed. A client that never sees the bridge refuse is a
client whose refusal handling has never run, and this one has real handling: `BridgeError::from_status`
turns a 401 into `Unauthorized`, a 409 into `DeviceNotReady { detail }`, a 429 into
`RateLimited { message, retry_after }`, and anything else into `Status { status, body }`, where the
body is the `message` of the bridge's own `{code, message}` envelope.

The fake can now refuse one route on demand - `refuses(route, status, code, message)` - with the body
shape `ResponseData` really has. Two tests walk the paths:

- **A 400 on a send.** The interface is told the bridge's own words, the status is in the sentence, and
  no pending row is left behind. That last part matters: a pending row whose send was refused renders
  as a message that never went anywhere, pending forever, on the next start.
- **A 409 on a send.** The client maps it to `DeviceNotReady`, so the sentence a person sees is the
  client's ("this account is not linked or not connected") with the bridge's detail after it - not a
  bare status code. Nothing else in the suite checked that a status reaches a person as the right
  sentence.

The 404 and 429 paths are still unwalked: nothing in the suite makes the bridge return either.
## Route for route, for the routes this side calls, as of 1 January

Every route **the client calls** has an entry in the fake's `ROUTES` table and an answer, and every
answer is the struct the handler returns: the fields, the `omitempty`s, the `,string` numbers, the
`pagination` blocks and the `Results: nil` cases. That took a night of reading the Go source, and it
does not need repeating: start from the table, not from a fresh audit.

The bridge serves 125 routes. 26 of them have no entry in the fake, and every one of those has no
client method either, so no test could reach it. `scripts/route-diff.py` prints both numbers from the
sources rather than from memory, and `docs/command-roadmap.md` carries the list and what each group is
for. Adding
one to the fixture before adding its client method would be a guess with a test around it.

What is *not* covered is named where it lives: the fake checks parameter names and never types, it
always carries a `results` key, and the `omitempty` question for a field no client reads is settled
by the struct rather than by a test.
