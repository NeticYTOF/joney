# The fake's answers, audited

The fake bridge in `crates/joney-daemon/tests/bridge.rs` answers 105 route arms. A test against it
proves the daemon's side of a conversation, and it proves nothing at all when the fake's answer is a
placeholder: the arm fills in defaults, the assertion checks the default, and the test passes
against a bridge that does not exist.

This is the sweep, route by route, of which answers are the bridge's model and which are stubs. The
rule for "stub": the answer carries fewer fields than the model the real bridge returns, so a field
the daemon reads can only be its default.

## Fixed tonight

These were stubs and are now the shapes their Go models give them. Each is covered by a test that
asserts the field a screen reads.

| route | was | now |
| --- | --- | --- |
| `GET /devices/*` | `{"id", "status"}` | `Device` from `domains/device/device.go`: id, phone_number, display_name, state, jid, sender_ref, created_at |
| `GET`, `PATCH /devices/*/webhook` | `{"webhook_url", "webhook_secret_set", "webhook_headers_set", "webhook_events": [], ...}` | `DeviceWebhookConfig` from `chatstorage.go`: url, secret, events as one string, headers as a map |
| `GET`, `PUT /devices/*/proxy` | `{"proxy_url"}` | `ProxySettings` from `domains/device/interfaces.go`: device_id, proxy_url, effective_proxy_url, reconnected |
| `POST /devices/*/proxy/check` | `{"proxy_url"}` | `ProxyCheck`: proxy_url, reachable, status_code, latency_ms, error |
| `GET`, `POST /newsletter/live-updates` | rows without `last_error` | `LiveUpdates` with its last_error |

## Small answers that are the whole model

These look like stubs by size and are not: the model has one field, and the answer has it.

`GET /user/check` (`is_on_whatsapp`), `POST /user/presence/subscribe` (`subscribed`, `jid`),
`GET /group/invite-link` (`invite_link`, `group_id`), `POST /group` (`group_id`),
`POST /group/join-with-link` (`group_id`), `POST /chat/*/label` (`chat_jid`, `label_id`,
`labeled`), `POST /message/*/read` and `POST /message/*/pin` (`message_id`, `status`),
`POST /user/presence` (`status`), `GET /user/avatar` (`url`, `id`, `type`), `POST /group/photo`
(`picture_id`, `message`), `GET /devices/*/status` (`device_id`, `is_logged_in`, `jid`),
`GET /devices/*/login` (`device_id`, `qr_link`, `qr_duration`), `POST /devices/*/login/code`
(`device_id`, `pair_code`), `GET /metrics` and `GET /app/metrics` (the daemon reads neither, it only
reports which answered).

## Empty bodies

`Value::Null` or an empty object, where the real bridge answers nothing useful either and the
daemon's arm is a `done()`. These are honest: there is no field for a test to be wrong about.

`POST /chat/*/delete`, `POST /message/*/star`, `POST /user/about`, `POST /user/pushname`,
`POST /newsletter/follow`, `POST /newsletter/unfollow`, `POST /newsletter/mute`,
`POST /newsletter/unmute`, `DELETE /newsletter/live-updates`, `POST /group/name`,
`POST /group/topic`, `POST /group/locked`, `POST /group/announce`, `POST /group/leave`,
`POST /group/member-add-mode`, `POST /group/join-approval`, `POST /devices/*/logout`,
`POST /devices/*/reconnect`, `DELETE /devices/*`, `POST /group/participants`,
`POST /group/participant-requests/approve`, `POST /group/participant-requests/reject`,
`POST /group/participants/promote`, `POST /group/participants/demote`,
`POST /group/participants/remove`, `POST /devices/*/passkey/response`,
`POST /devices/*/passkey/confirm`.

One of those is not like the others: `POST /devices/*/passkey/response` answers `{"device_id"}`
where the real handler returns the next challenge step. `PasskeyChallenge` decodes it into
`status: ""`, which reads as "no step" - which is what the daemon does with it today, so the test
that covers it is a test of the route and not of the answer.

## Held against the handler, route by route

Every route below was read in the bridge's Go source and compared with the fake's answer, field by
field. Two defects came out of it, both fixed: `resolved_phone` was read from the wrong level of
`InfoResponse`, and pause/resume/cancel parsed a row from a route that answers `Results: nil`.

| family | source read | state |
| --- | --- | --- |
| devices: get, webhook, proxy, proxy check, passkey challenge, passkey response and confirm | `ui/rest/device.go`, `domains/device/interfaces.go`, `chatstorage.go` | matches; webhook answers `_set` flags, passkey response answers `device_id` only |
| chat: list, messages, read, pin, mute, disappearing | `ui/rest/chat.go`, `domains/chat/chat.go` | matches |
| group: participants, add/remove/promote/demote, settings | `ui/rest/group.go`, `domains/group/group.go` | matches; `ParticipantStatus` has `add_request` as optional and the fake leaves it out |
| user: info, check, avatar | `ui/rest/user.go`, `domains/user/account.go` | matches after the `resolved_phone` fix |
| newsletter: info, create, live updates, directory, message updates, download | `domains/newsletter`, the fake's `channel()` | matches |
| send: text, media, link, contact, location, poll, scheduled | `domains/send/send.go` (`GenericResponse`) | matches, including the scheduled answer with no message id |
| schedules: list, get, pause, resume, cancel | `ui/rest/schedule.go` | matches after the pause/resume/cancel fix |
| labels: list, create, rename, delete | `ui/rest/label.go` | matches |

Not yet held against a handler: the status family, community, calls, and the remaining group
settings routes. Those are the remainder of the sweep.

## What this became

It is a check now: `ANSWER_FIELDS` in `tests/bridge.rs` names the fields an answer must carry for
twenty-four routes, and `check_answer` puts a missing one in `wrong`, which the harness checks at the
end of every test. A route named `data.*.field` checks every row of a page, because a row field is
where a stub hides best: the page key is there, the rows are empty, and every test asserts a default.

That rule is what found the last one. `GET /user/info` answers `{data: [...], resolved_phone}` in
`domains/user/account.go`, with the resolved number a sibling of the rows; the client read only
`data`, so `resolved_phone` was empty for every LID-addressed chat - the one case it exists for.
The fake had the same gap, which is why nothing noticed.
