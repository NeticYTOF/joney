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
