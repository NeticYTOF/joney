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

## Second pass: the send path

`usecase/send.go`, 2,166 lines. Every send verb is a thin wrapper over one function,
`sendAndStore` (`:340`), and that function decides what a send's 200 actually promises.

**6. The response goes out before the message is stored or forwarded.**

```go
service.pending.Go(func() {
    ...
    err := store(ts, content, msg)          // local chat storage
    if err != nil { logrus.Warnf("Failed to store sent message %s to %s: %v", ts.ID, ..., err) }
    if mirror != nil { mirror() }
    if hook == nil { return }
    if err := hook.ForwardSentMessage(...); err != nil {
        logrus.Warnf("Failed to forward sent message %s to webhook: %v", ts.ID, err)
    }
})
writing = true
return ts, pollErr
```

The send itself is acknowledged before this - whatsmeow's `SendMessage` returns a timestamp, and the
comment at `:368` says an in-flight send waits for its acknowledgement under the request deadline.
What is deferred is everything joney reads back: the row in the bridge's own chat storage, and the
webhook that tells our daemon the message exists. Both failures are log lines and nothing else.

So a `200` from `POST /send/message` means "WhatsApp took it", not "the bridge has it" and not "your
webhook will hear about it". The window between the response and the store write is a window in
which `GET /chat/:chat_jid/messages` does not have the message the client just sent.

**7. A malformed status colour is silently black.** `statusColor` (`:650`):

```go
rgb, _ := strconv.ParseUint(color[1:], 16, 24)
return proto.Uint32(0xff000000 | uint32(rgb))
```

A colour that will not parse leaves `rgb` at zero, so the status posts black rather than failing.
joney sends the background colour on a text status, so a bad value on our side is a status that
goes out looking wrong with no error anywhere.

**8. The store is retried once, and only when there is a mirror.** `:504-510`: `if err != nil &&
mirror != nil { err = store(...) }`. Not a bug, but a retry that depends on an unrelated argument is
worth knowing before anyone reasons about store reliability from this code.

**9. `ParseJID` does not report failure.** `normalizeStoredSender` (`:539`) documents it: a malformed
value is passed through untouched, so a stored sender that will not parse is carried into the quote
rather than dropped or flagged.

## What joney should do from our side

We cannot patch the vendored tree, so each finding above turns into a rule for our side.

**On the connect finding (1).** `usecase/app.go:80` drops the connect error and falls through to
`ErrSessionSaved`. That is an error return, not a success - but it is indistinguishable from
"connected and already logged in", and the login route's 200 says "Login success" regardless. Our
client does not mention either error code anywhere (`ErrSessionSaved`, `AlreadyLoggedIn` have no
match in `crates/`), so today both arrive as a generic bridge error and nothing on our side checks
what the device is actually doing.

The rule: **treat the login response as a request accepted, not as a state.** After `POST
/devices/:id/login` or `/login/code`, and after any `ErrSessionSaved`, poll `GET
/devices/:device_id/status` and only let the interface say "paired" when that answer says the device
is logged in. That endpoint exists for exactly this (`ui/rest/device.go:190`, `GetStatus`), it reads
the client's own state rather than a flow's intent, and it is one request. The daemon already reads
device status for `AccountList`; the login path should use the same read instead of its own.

**On the send path (6).** Our own row is the only guaranteed record of a message we sent - already
the design, and this is the reason for it, now with a line to point at. Two consequences worth
writing into the send path's comments: a refetch immediately after sending may not find the message,
and the sent-message webhook may never arrive even when the send succeeded.

**On the colour (7).** Validate the background colour on our side before it goes over the wire. A
string that is not `#rrggbb` should be refused by the daemon, because the bridge will not refuse it.

**On the webhook forwarder** - next pass. `ForwardSentMessage` failing is a log line here; what our
daemon does when a webhook is dropped is the other half of that.

## Third pass: the webhook forwarder

`infrastructure/whatsapp/webhook_forward.go`, 2,102 lines. This is the path an event takes from
whatsmeow to our daemon. Two functions carry it: `forwardPayload` (`:111`) decides whether and where,
`forwardToWebhooks` (`:485`) delivers.

**10. There is no retry for a webhook.** Delivery is one pass: a context with `WithoutCancel` and a
budget, one goroutine per URL, `wg.Wait()`, and the result logged. The retry queue in this file
(`enqueueChatwootForwardRetry`, `RunChatwootForwardRetryWorker`) is for Chatwoot only - the CRM
integration joney does not use. A webhook that fails is gone; nothing re-sends it.

**11. Partial delivery is reported as success.**

```go
if successes < total {
    logrus.Warnf("Webhook deliveries for %s succeeded: %d/%d", eventName, successes, total)
    // Return error only if ALL webhooks failed
    if successes == 0 { return fmt.Errorf("all %d webhook(s) failed for %s", total, eventName) }
}
```

With two URLs configured and one down, the caller gets `nil`. Nothing above can distinguish that
from full delivery, so there is no layer that could decide to retry the one that failed.

**12. Three ways an event is dropped without anyone being told.** `forwardPayload` returns `nil`
- when an outgoing webhook has no policy (`:129-131`), silently;
- when the device lookup is ambiguous, i.e. two slots on one number (`:158-161`), with a warn;
- when a policy changed between deciding to send and sending (`:170-174`), with an error that the
  caller logs.

The first is the one to know about: it is a send that returns `nil` without a log line at all.

### What this means for joney, and how it ties back

The webhook is lossy in four ways now counted - no retry, partial success reported as success, the
ambiguous-device skip, and the outgoing-no-policy skip - on top of the send path's finding that the
forward runs after the response and only logs its failure.

So our daemon cannot treat the webhook as a reliable feed, and it does not: it refreshes chats on
connect and computes which chats are *behind* by comparing what the phone has against the store.
That mechanism is the recovery path for every drop above - which makes tonight's other finding more
important than it looked. `Command::ChatsList` computes `Vec<Behind>` and throws it away
(`docs/open-findings.md`), so the one command a person is most likely to run after a reconnect is
the one that finds the missing chats and does not ask for them.

The two findings belong together: the bridge drops events, and our list command discards the answer
to "what did I miss". The fix for the second is one line, and it is already queued.

### Not read in this file

`syncPayloadToChatwoot` (176 lines), the auth-note machinery (`NoteMessageRevokeAuthorization` and
friends), and the poll/location/contact content builders - all of them Chatwoot or display shaping
rather than delivery. The delivery path above is the whole of what reaches joney.

## Fourth pass: the payload builders, and a method that did not work

`pkg/utils/whatsapp.go`, 1,870 lines. Mostly small extractors: `ExtractMessageTextFromProto`,
`ExtractMediaCaption`, `ExtractMediaInfo`, `ExtractEphemeralExpiration`, `ExtractContextInfo`,
`BuildEventMessage`, `UnwrapMessage`, plus the download, MIME and filename machinery.

The question for this pass is the reverse of the others: not "what does the bridge do with what we
send" but **"which field does our side read that nothing fills"** - because a field nobody sets reads
exactly like a field that is empty, and that is how `about` went wrong.

### The method that did not work

I took every JSON name `crates/joney-bridge/src/models.rs` deserialises (170 fields), and searched
the Go source for each name as a string literal. Seven came back absent: `results`, `reactions`,
`pn`, `linked_parent_jid`, `subscribers_count`, `next_before`, `next_cursor`.

Then I checked where those seven come from. All seven are Go struct tags:

    domains\chat\chat.go:74          Reactions []ReactionInfo `json:"reactions,omitempty"`
    domains\user\account.go:134      PN string `json:"pn,omitempty"`
    domains\group\group.go:184       LinkedParentJID string `json:"linked_parent_jid,omitempty"`
    domains\newsletter\metadata.go:23 SubscriberCount int `json:"subscribers_count,string"`
    domains\newsletter\newsletter.go:92 NextBefore int `json:"next_before,omitempty"`
    domains\newsletter\newsletter.go:135 NextCursor string `json:"next_cursor,omitempty"`
    pkg\utils\response.go:11         Results any `json:"results,omitempty"`

So the search could not have found anything: Go produces these keys from tags, and a literal search
for the key never sees the tag. The method was wrong, not the code. Written down here because the
next person will reach for the same grep.

### What this pass did establish

- `subscribers_count` is `json:"subscribers_count,string"` in Go - a number encoded as a string - and
  `models.rs:341` declares it `String`. They agree, which means somebody already checked this one
  boundary by hand.
- `UnwrapMessage` unwraps `ViewOnceMessage`, `ViewOnceMessageV2` and `ViewOnceMessageV2Extension`
  before any other code sees the message, so a view-once message arrives as its inner content. Our
  side does receive `view_once` (`models.rs` carries it, `link.rs` maps it onto the media it stores),
  so that path is whole - but it is worth knowing that the wrapper is gone by the time the payload is
  built, because anything reading the raw proto later will not find it.
- There are extractors for every kind our models read: text, caption, media info, ephemeral
  expiration, context (the quote), mentions, and the forwarded flag.

### The real pass, next

For each of the 170 fields: find the builder that fills it, and read what it puts there. A tag-aware
search gets the *site*; only reading it answers whether the value can be empty when our side assumes
it is not. The risk class is narrow and worth naming: fields our models treat as present (a `String`,
not an `Option<String>`) that the builder leaves at the zero value on some path. Those are the ones
that would arrive as `""` and read as an empty name, an empty id, or an empty jid.

That is 170 fields and a real sitting, not the tail of a night.

## Field sitting, chunk 1: the message payload

The message payload is the map `infrastructure/whatsapp/event_message.go` and its siblings build and
hand to the webhook. Our side reads it as `MessagePayload` in `crates/joney-bridge/src/models.rs`,
31 fields.

**What our side branches on.** `link.rs` decides what a message *is* by asking which of these fields
is present:

    p.image.is_some()  p.video.is_some() || p.video_note.is_some()  p.audio.is_some()
    p.document.is_some()  p.sticker.is_some()  p.location.is_some() || p.live_location.is_some()
    p.contact.is_some() || p.contacts_array.is_some()

So a field that is never filled does not degrade gracefully - it means the branch never fires and the
message is drawn as something else, or as nothing. That is the `about` class with visible
consequences, which is why this chunk matters.

**Two methods that each saw half the picture, and neither is a finding.** Searching
`infrastructure/whatsapp` for `payload["x"] =` found 96 keys and reported 11 of our fields as never
assigned. Searching one file for `"key":` found 11 keys and would have reported 20. Neither is the
whole search: this code assigns some keys with `payload["x"] = y` and others inside `map[string]any`
literals, in more than one file. Tree-wide, counting both forms:

    image 24, contact 16, sticker 15, document 14, audio 11, location 10, contacts_array 7,
    video_note 6, live_location 2, rest 0, source 0

So the keys are produced. `rest` and `source` are the two that appear in no map literal anywhere -
both are read by our side (`link.rs:820` walks `p.rest` to decide whether a text-less message is
worth showing at all).

**Chunk 1's open question, stated precisely.** For each of the eleven: which function assigns it,
and does that function run on the inbound path our daemon receives? `image`, `audio`, `sticker`,
`document` and `video_note` are the five that decide `MediaKind`, so they come first. `rest` and
`source` are next, because nothing assigns them in a map literal and both are read.

**Not yet done:** the other 156 fields (device, chat, group, newsletter, call, status, poll), and the
`String`-versus-`Option<String>` check - a field our model says is present that arrives as `""`.

## Field sitting, chunk 2: `rest` and `source` - both alarms retired

Chunk 1 left two fields flagged: `rest` and `source`, neither assigned anywhere in the Go tree, and
`rest` read by `link.rs:820` to decide whether a text-less message is worth showing at all. Both are
retired, and the reason for each is on our side of the boundary.

**`rest` is not a wire field.** `models.rs`:

```rust
/// Whatever else was in there: an order, a list, an album heading.
#[serde(flatten)]
pub rest: serde_json::Map<String, serde_json::Value>,
```

`#[serde(flatten)]` collects every key the other fields did not claim. Nothing in the bridge assigns
it because nothing can - it is our own name for the remainder. The search that flagged it was
looking for a key we invented. `link.rs:820` walking `p.rest` is therefore correct and always has
content to walk when the payload carries anything unusual, which is exactly what it was written for.

**`source` is a field nothing sends and nothing reads.** `pub source: Option<String>` in the same
struct; no Go tag, no map literal, and no use of `p.source` anywhere in `crates/`. It is optional, so
it deserialises as `None` forever and changes nothing. Dead weight rather than a defect - worth
deleting when the model is next touched, not worth a change of its own.

**What chunk 2 actually cost and taught.** Two of the eleven fields that looked most dangerous were
artefacts of the search: one a Rust-side construct, one a dead optional. The lesson is the same one
chunk 1 recorded from the other direction - a key that appears nowhere in the other codebase may
never have been meant to travel.

**Next chunk:** the five that decide `MediaKind` - `image`, `video`, `video_note`, `audio`,
`document`, `sticker` - each traced to the function that assigns it and to whether that function runs
on the inbound path our daemon receives.

## Field sitting, chunk 3: the media fields are never sent, and our tests build them anyway

Tree-wide, every assignment of the form `[...]["key"] = `:

    payload["media_info"]      infrastructure/whatsapp/event_message_metadata.go:23
    payload["video"] = true    infrastructure/whatsapp/event_call.go:76   (a call payload, not a message)
    data["document"] = ...     infrastructure/whatsapp/chatwoot_rest_send.go:162   (Chatwoot, not a message)

`image`, `audio`, `video_note`, `sticker` and `document` are assigned nowhere on a message payload.
Only `media_info` is. Every other `"image":` in the tree is a switch case or a MIME map - reading a
kind, not writing one.

**So the branch our side decides media with cannot fire on a real payload.**

```rust
let media_kind = if p.image.is_some() {
    Some(MediaKind::Image)
} else if p.video.is_some() || p.video_note.is_some() {
    ...
} else if p.audio.is_some() { ... } else if p.document.is_some() { ... }
```

Nothing in the bridge sets any of those fields, so on an inbound message this chain falls through to
whatever comes after it - which, from the read so far, means the kind comes from somewhere else or
not at all. That is the next thing to establish, not something to assume either way.

**The part that matters most: our tests build the payload the code expects.**

`link.rs:1165`, `:1181`, `:1191` construct `p.audio = Some("statics/media/1.ogg")`,
`p.document = Some(json!({...}))`, `p.contact = Some(json!({...}))` - hand-made payloads that set
exactly the fields the branch tests for. Those tests pass and would keep passing if the bridge never
sent a single one of them. This is the "a test that passes with and without the fix" trap, one layer
out: the fixture is a model of what the bridge does not do.

**Not yet established:** what `media_info` carries, and where `MediaKind` actually comes from on the
inbound path. That is chunk 4, and it decides whether this is a dead branch or a missing feature.

## Field sitting, chunk 4: media arrives as text, and the chain is complete

The question was what `media_info` carries and where `MediaKind` comes from. Both answered, and the
answer is the bad one.

**What the bridge sends.** `event_message_metadata.go:23` sets `payload["media_info"] =
utils.ExtractMediaMetadata(msg)`, and `pkg/utils/whatsapp_metadata.go` builds that map with a switch
over the message type. The map it returns holds only file metadata:

    mime_type, file_length, file_sha256, width, height, seconds, ptt, file_name, is_animated

There is no `media_type` key. The switch knows whether it is an image or a sticker - it branches on
exactly that - and then does not put the answer in the payload.

**What our side reads.** `message_from_payload` (`link.rs:932`) decides the kind from
`p.image`, `p.video || p.video_note`, `p.audio`, `p.document`, `p.sticker` - five fields the bridge
never sets, as chunk 3 established. `MediaInfo` on our side has no `media_type` field either, so even
if the bridge sent one it would be dropped.

**The result, end to end.** On the webhook path, a photo, a video, a voice note, a document and a
sticker all take the `None` branch: `kind` falls through poll, location, contact, contacts, and lands
on `MessageKind::Text` with `media: None`. The message shows as text - its caption if it has one,
nothing if it does not - and the file is not in the row at all. Nothing in the daemon can then
download it, because `DownloadMedia` needs a message that knows it has media.

So the answer to "if images are arriving as plain text messages then nothing about media works" is:
on this path, yes. The five fields that decide it are never sent, and the one field that could
(`mime_type`) is sent but never used to decide anything.

**What is not yet established, and matters for the fix.** Messages fetched from `GET
/chat/:chat_jid/messages` may go through a different model that carries a stored `media_type` from
the bridge's own chat storage. If they do, a refetch recovers the kind and this is a degraded live
path rather than a broken one. That is the next single check, and it changes the size of the fix:

- if the REST path carries the kind, the fix is ours: derive `media_kind` from `media_info.mime_type`
  (image/*, video/*, audio/* with `ptt`, application/pdf and friends, sticker by mime) and keep the
  webhook path honest;
- if it does not, nothing in joney has ever received a media kind, and every media feature needs
  re-reading against that.

**Everything tonight that assumed media worked needs re-reading either way.** The media rows in
`docs/coverage.md` mark send as built and receive as built; receive is built and the kind is lost
before it gets here.
