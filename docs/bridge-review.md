# The Go bridge, read as a whole: first pass

1 January, first installment. `.bridge/src/src` is a vendored Go project - 284 non-test files,
60,076 lines - and it is the layer between joney and WhatsApp. joney's own client
(`crates/joney-bridge/src/client.rs`) calls 76 routes out of the 143 this service registers, and
until now those routes were read one at a time, for whatever a given feature needed.

This is not a fix list. It is the map, the method, and the first findings; anything that turns into
a fix goes into the window queue.

**It is not ours to change.** `git ls-files .bridge` returns nothing: the whole tree is untracked,
vendored into his checkout and outside the repository. So every finding here is either (a) something
joney's side must stop assuming, or (b) something to raise upstream - never a patch from us. That is
worth knowing before the window, because the queue has no room for a fix that cannot be committed.

## The shape of it

    cmd/                 wiring: rest.go registers the routes, root.go the CLI, doctor.go the checks
    ui/rest/             143 routes, one handler each, thin: parse, call a usecase, respond
    ui/mcp/              a second front end (MCP) over the same usecases, with its own OAuth
    usecase/             the business logic: send, message, chat, group, newsletter, schedule, blast
    infrastructure/whatsapp/   whatsmeow: device manager, event handler, webhook forwarder
    infrastructure/chatstorage/ a local SQLite copy of chats and messages
    infrastructure/chatwoot/    a CRM integration joney does not use
    pkg/utils/           helpers, including safe_http and the whatsapp payload builders
    validations/         request validation

Three routes carry most of joney's traffic: `POST /send/message` (and its media siblings),
`GET /chat/:chat_jid/messages`, and `GET /chats`. The event path back is
`infrastructure/whatsapp/webhook_forward.go`, 2,102 lines, which is the largest single file after
`usecase/send.go`.

The handler layer is uniform enough that a finding in one handler is worth checking in the others
by the same shape - which is why the list below is short and the class matters more than the count.

## Method

1. Every route registered, with its handler and file:line, so a route joney calls can be followed
   to the code that answers it.
2. Every `_ =` in `ui/rest` and `usecase`: a failure that was deliberately not looked at.
3. For the handlers joney uses, the order of three things inside one function: the call that does
   the work, the local write that records it, and the response that says it happened.

## Findings

**1. A failed connect is swallowed and then reported as "session saved".**
`usecase/app.go:80`:

```go
_ = client.Connect()
instance.UpdateStateFromClient()
if client.IsLoggedIn() {
    return response, pkgError.ErrAlreadyLoggedIn
}
return response, pkgError.ErrSessionSaved
```

The connect error has nowhere to go, so the branch below it cannot tell "connected and already
logged in" from "could not connect at all". Both fall through to `ErrSessionSaved`, which the caller
reads as "the session is fine, no QR needed". joney calls the login route and draws what it is told;
a reconnect that fails at this point looks like a healthy session until something else times out.

**2. The local chat copy is written with its error dropped, then the response says success.**
`usecase/chat.go:421` and `:485`:

```go
existingChat.EphemeralExpiration = request.TimerSeconds
_ = service.chatStorageRepo.StoreChat(existingChat)
...
response.Status = "success"
```

The timer change did reach the phone, so "success" is true about WhatsApp. What is not true is the
local copy, which is what `GET /chats` and `GET /chat/:chat_jid/messages` answer from. So a client
that sets a disappearing timer and then re-reads the chat gets the old value with no indication
that anything failed. Same shape as the Rust side's announced-before-written class: the half that
is announced is the half that succeeded.

**3. A multipart field error is dropped, so a call can proceed with no audio.**
`ui/rest/call.go:33`: `request.Audio, _ = c.FormFile("audio")`. A missing or malformed field is
indistinguishable from an empty one, and the request goes on to start a call.

**4. A URL is canonicalised with its error dropped.**
`ui/rest/chatwoot_config.go:145`: `req.ChatwootURL, _ = chatwoot.CanonicalizeChatwootURL(...)`, so a
URL the canonicaliser rejected is stored as returned. joney does not use Chatwoot, so this is a
note for the vendored project rather than for us.

**5. `usecase/chat.go` has two more of the same shape.** `:421` and `:485` are the same
`StoreChat`-then-success pair in two different chat operations (the disappearing timer and one
other); both want the same treatment.

## What this does not cover

- `usecase/send.go` (2,166 lines), `infrastructure/whatsapp/webhook_forward.go` (2,102) and
  `pkg/utils/whatsapp.go` (1,870) are the three biggest files and the three that matter most for
  joney's send path. They were not read in this pass. The send path is where "answers before it
  knows" would matter most - whether `POST /send/message` returns after whatsmeow accepts the
  message or after it is acknowledged - and that question is open.
- `infrastructure/chatwoot`, `pgimport`, `ui/mcp` and `infrastructure/voip`: joney calls none of
  them. Read only far enough to know that.
- No test was run. The vendored project's own suite is large and is not ours to run on his machine
  tonight.

## Next, in order

1. `usecase/send.go`: the send path end to end, for the "returns before it knows" question.
2. `webhook_forward.go`: what is forwarded, what is dropped, and what happens when the webhook
   target refuses - joney's daemon is the target.
3. `pkg/utils/whatsapp.go`: the payload builders, because a field joney expects to read but the
   builder never fills is a silent absence on our side, the same way the `about` field was.
4. Then the remaining 76 routes joney calls, checked against the handlers this pass mapped.
