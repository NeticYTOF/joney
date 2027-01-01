# Plan: pin a message, and keep a message that would disappear

1 January 2027, against `066707e`. Written, not applied: the window that compiles the
fourteen commits of 1 January comes first, and these go in after it is green.

## What was checked, and what it settled

`sidecar/go.mod` pins `go.mau.fi/whatsmeow v0.0.0-20261222190848-64f7de68a738`. The
module was not in the module cache on this machine, so it was fetched with
`go mod download go.mau.fi/whatsmeow` in `sidecar/` and read from
`%GOPATH%\pkg\mod\go.mau.fi\whatsmeow@v0.0.0-20261222190848-64f7de68a738`.

- **Pin a message: exposed, without a helper.** `waE2E.PinInChatMessage` is in the
  protobuf (`proto/waE2E/WAWebProtobufsE2E.pb.go:1110-1115`, types
  `PIN_FOR_ALL` and `UNPIN_FOR_ALL`). There is no `BuildPin` in the root package, so
  the sidecar builds the message itself and sends it with `SendMessage`.
- **Keep-in-chat: exposed as a message type, and handled on receive.**
  `send.go:1042` handles an incoming `KeepInChatMessage` whose key is from me and
  whose type is `UNDO_KEEP_FOR_ALL`. There is no builder for sending one, so this is
  also hand-built. Whether WhatsApp accepts a linked device sending one is not
  something the library can tell us; that is the risk on this one.
- **Group history on add: not exposed. Dropped.**
  `UpdateGroupParticipants(ctx, jid, participants, action)` takes no history
  parameter, and `group.go` does not mention `HistorySync` at all. Building it by
  hand would mean inventing a route the pinned library does not offer, so it is out
  of this plan.

Both remaining features are bridge limitations, so both commands must answer
`Unsupported` with a sentence when the session host is the bridge, the way
`ChannelUpdate` does today. Neither is a gap in the daemon.

## 1. Pin a message in a chat

**Sidecar route.** A request frame `{"t":"pin","chat":"<jid>","id":"<message id>","on":true}`.
The sidecar looks the message up in its own store for the key and the sender, builds
`waE2E.Message{PinInChatMessage: &waE2E.PinInChatMessage{Key: key, Type: PIN_FOR_ALL
or UNPIN_FOR_ALL, SenderTimestampMS: now}}` and sends it with `SendMessage`. It
answers `{"t":"pinned","chat":...,"id":...,"on":true}` on success and
`{"t":"error","what":"pin",...}` on failure, in the same shape as every other frame.

**Protocol.** One command, `PinMessage { chat_jid, message_id, on: bool }`. One
event, `MessagePinned { chat_jid, message_id, on, by: String, at: Timestamp }`, so a
pin that arrives from the phone updates the same screen as one made here.

**Daemon.** `PinMessage` goes in the `Change` lane, not `Send`: it changes a chat's
state rather than talking to a person, and it must not reorder against sends. The
handler asks the session host; the bridge host answers `Unsupported` with "the bridge
has no route for pinning a message". On success it writes the flag to the store and
emits the event. The store gains one column on `chats`: `pinned_message` (TEXT, the
message id, empty when nothing is pinned), added additively like `cleared_at`.

**Test.** One daemon test with the fake sidecar host: `PinMessage` on a chat with a
message answers ok, `ChatGet` then reports the pinned id, and the event carries the
same id. A second, negative test: the bridge host answers `Unsupported` and the store
is unchanged, which is the pair that proves the command cannot silently claim a pin
the host did not make.

## 2. Keep a message that would disappear

**Sidecar route.** A request frame `{"t":"keep","chat":"<jid>","id":"<message id>","on":true}`.
The sidecar builds `waE2E.Message{KeepInChatMessage: &waE2E.KeepInChatMessage{Key: key,
KeepType: KEEP_FOR_ALL or UNDO_KEEP_FOR_ALL, TimestampMS: now}}` and sends it.
Answer frame `{"t":"kept",...}`.

**Protocol.** `KeepMessage { chat_jid, message_id, on: bool }` and an event
`MessageKept { chat_jid, message_id, on }`. The store needs no new column: a kept
message is already a message that stays, and the flag is a property of the message
row, so it goes in the existing per-message flags next to `starred`.

**Daemon.** `Change` lane, same shape as the pin. The bridge host answers
`Unsupported` with "keeping a disappearing message is not in the bridge's routes".

**Test.** One test with the fake host: a message in a disappearing chat is kept, the
row's kept flag is set, and the event says so; and the negative, that the bridge host
refuses and the row is unchanged.

## What would make these fail in a way the tests would not catch

The library cannot say whether WhatsApp's servers accept a hand-built
`PinInChatMessage` or `KeepInChatMessage` from a linked device. Both are message
types the phone sends, and whatsmeow parses both on receive, which is good evidence
they are real and not a guess. The honest position: build them behind the sidecar
host, keep the `Unsupported` answer on the bridge host, and treat the first live
attempt as the test that settles it. Neither is worth building before the fourteen
commits are green.
