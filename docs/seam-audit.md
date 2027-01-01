# The seam audit: what was checked, and what was not

The Rust client against go-whatsapp-web-multidevice v10.9.0. The question is the one neither
compiler asks: a field that is named differently on the two sides compiles, passes a test with a
fake that was written to agree, and fails only against the real bridge.

## How it was done

Both sides were read, never one from the other's assumption. For a request: the payload the client
builds, the handler the route is registered to, the struct that handler binds, and that struct's
`json` tags - following embedded structs, because `MessageRequest` carries `phone` in `BaseRequest`
and `scheduled_at` in `ScheduleOptions`. For a response: the handler's `Results:` expression -
a struct, a literal map, or a map built into a variable and handed over later - against the type
the client decodes it into. For a webhook: the `create…Payload` function that builds the map,
against the struct in `crates/joney-bridge/src/models.rs`.

Three things make a name comparison lie, and all three came up (see `docs/bridge.md`):

- a field inside an **embedded Go struct** (`phone` in `BaseRequest`);
- a Rust field with **`#[serde(rename)]`** (`GroupParticipantsPayload.action` is `type` on the wire);
- a Rust field with **`#[serde(alias)]`** (`WebhookConfig`'s five `webhook_*` names).

## Covered

| Area | What was compared | Result |
|---|---|---|
| Requests | 41 route calls in `client.rs`, inline payloads and typed bodies, against the bound Go request struct | every field sent is read |
| Webhooks | `message`, `message.edited`, `message.revoked`, `message.deleted`, `message.ack`, `chat_presence`, `presence`, `group.participants` (names and the action values) | agree |
| Device responses | login, login/code, logout, reconnect, passkey, webhook, proxy, proxy check, add, list, status | agree |
| Chat responses | `ChatInfo`/`WireChat` (8), `MessageInfo`/`WireMessage` (17) | agree, field for field |
| Group responses | `GroupInfoResponse`/`GroupInfo` (13 of 24 read), `GroupParticipant`/`GroupMember` (6) | agree |
| Other responses | `Label`/`WireLabel`, contacts (list and detailed), `Schedule` (now 15 of 20 read), newsletters | agree |
| Error bodies | `ResponseData` envelope, `results.retry_after`, the recovery middleware's codes | agree |

## The one bug it found

The client mapped HTTP status alone, and the bridge uses one status for several meanings:
**409** is `DEVICE_NOT_READY`, `DEVICE_ALREADY_EXISTS` and `CALL_STATE_CONFLICT`; **429** is
`SEND_PACING_LIMITED` and `WA_REACHOUT_TIMELOCK`, and `pkg/error/whatsapp_error.go` says outright
that the code is what tells a client the difference. All of them were reported as the first of
their pair, so a taken device slot said "this account is not linked" and a WhatsApp reach-out
timelock said "sending is paced". Fixed in `a3320b2`: the code is read with the status, and the
rule is a comment above the match - a status code is a category, the `code` is the meaning.

## Sent by the bridge, ignored by joney

Not bugs - the client simply reads fewer fields than the bridge sends. Each is a screen that
cannot say something true until it is carried:

- `Schedule`: `attempts`, `last_run_at`, `last_message_id`, `created_at`, `updated_at`.
- `GroupInfo`: `is_incognito`, `addressing_mode`, `is_suspended`, `is_default_sub_group`,
  `owner_jid`, `owner_pn`, `name_set_at`, `topic_set_at`, `created_at`, `creator_country_code`.
- Newsletter rows: `state.type`, `viewer_metadata.mute` and `.role`, `picture`, `preview`,
  `creation_time`, and the `settings.reaction_codes` value.
- Message rows on the wire: `chat_lid` and `from_lid`, kept beside the resolved phone number.

## Not covered, deliberately

- **The eight `/call/*` routes.** The client has no call methods at all; `Command::Call*` answers
  `ErrorCode::Unsupported` with the reasons, and nothing on this side would decode a call response.
- **`/blast`.** No client method, no daemon command.
- **The chatwoot routes.** About thirty routes in `ui/rest/chatwoot*.go` that joney never calls.

## What this audit is worth

It says the names and shapes agree today, for the routes joney actually uses. It does not say the
bridge's *behaviour* agrees: a route that answers the right field names with the wrong meaning
passes every check here. The tests in `crates/joney-daemon/tests/bridge.rs` are the other half,
and they are only as good as the fake's answers being the bridge's own - which is why each route's
answer in that file is either taken from the handler or marked as a guess.
