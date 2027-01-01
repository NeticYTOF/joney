# joney: two things the sidecar needs decided before they are written

1 January 2027, against `fc74c22`. The two Go findings that are not a small fix: which event a
revoke or an edit should become, and what a signal should do. Both are written here as plans,
with the checks to make first, because both are decisions about the wire rather than repairs.

## 1. Revokes and edits arrive as blank messages

**Today.** `handle` sends every `events.Message` to `emitMessage`, which reads only
`Conversation` and `ExtendedTextMessage`. A revoke is an `events.Message` carrying a
`ProtocolMessage`, an edit is an `events.Message` carrying an `EditedMessage`, and a sender key
distribution is an `events.Message` carrying `SenderKeyDistributionMessage`. Each one emits a
`message` frame with an empty `Text` and no media, under the protocol message's own id, so the
store gains a blank row for every delete and every edit.

**Check first, in the pinned whatsmeow** (`go.mau.fi/whatsmeow@v0.0.0-20261222190848-64f7de68a738`,
already in the module cache):

- `types/events/message.go` for `MessageInfo.Edit` and `types.EditAttributeSenderRevoke` - the
  newer versions mark a revoke on the info rather than only in the proto.
- `proto/waE2E/WAWebProtobufsE2E.pb.go` for `ProtocolMessage_REVOKE` and
  `ProtocolMessage_Type`'s other members, which is the set that must not become rows.
- `types/events/events.go` for whether a dedicated event exists for either, which would be
  cleaner than inspecting the proto here.

**Decision.** Two frames, not a filter:

- `revoke` - the chat, the id of the message being revoked, the sender, the time.
- `edit` - the chat, the id being edited, the new text, the time.

Everything else in the protocol family is dropped without a frame: key distribution, app state
sync keys, history notifications and the like are transport, not conversation, and a frame for
each would be noise the backend has to filter.

**Why two frames rather than dropping the events.** Dropping leaves the row standing: the
message still shows its old text in joney after it was deleted on the phone, which is worse
than a blank row because it looks right. And the daemon already has both events on the bridge
path - `MessageRevoked` and `MessageEdit` in `joney-protocol`, emitted by `link.rs` from the
bridge's own webhook frames - so the store and the UI know what to do with them already. The
sidecar path should produce the same two events, which also means a person cannot tell which
host they are on by how a delete behaves.

**Shape of the work, in order.**

1. Go: `emitRevoke` and `emitEdit` beside `emitMessage`, and a switch in `emitMessage`'s
   caller so a protocol message never reaches it. The blank-frame bug disappears as a side
   effect, which is the test that it is fixed.
2. Rust: `Frame::Revoke { chat, id, from, ts }` and `Frame::Edit { chat, id, text, ts }`, every
   field `#[serde(default)]`, plus a parse test for each.
3. `SessionEvent::Revoked` and `SessionEvent::Edited` in `joney-session`, with the structs.
4. `session_link`: map them to `Event::MessageRevoked` and `Event::MessageEdit`, and when the
   target id is not in the store, say so in a notice instead of inventing a row - a revoke for
   a message joney never had is normal (it was revoked before the first sync) and must not
   produce anything.
5. Tests: a `session_link` test that a revoke of a known id removes the row and emits the
   event, and one that a revoke of an unknown id emits only a notice.

**Not in scope.** Revokes of media, and the `deleted` flag the bridge path sets. If the bridge
path and the sidecar path disagree about what a revoke does to a media row, that is a third
decision, and `docs/coverage.md` already lists revoke as partly built for that reason.

## 2. A signal stops the context but not the process

**Today.** `main.go` builds `signal.NotifyContext(ctx, os.Interrupt, syscall.SIGTERM)`. The only
thing watching that context is `sess.run`, which disconnects the client and returns; the main
goroutine is blocked in `scanner.Scan()` on stdin and stays there until the pipe closes. So on
anything but Windows the sidecar outlives the signal with a dead context, connected to nothing
and reading a pipe nobody is writing.

**What Windows actually does.** `os.Interrupt` is delivered for CTRL_C and CTRL_BREAK;
`syscall.SIGTERM` is accepted by `signal.Notify` and never delivered, because Windows has no
SIGTERM. A parent that stops the child does it with `TerminateProcess`, which runs no Go code at
all - so on Windows there is no graceful path to design, only a fast one, and the daemon already
restarts the sidecar with backoff.

**Decision.** Do the one thing that works on both:

- A goroutine that waits on `ctx.Done()` and closes the transport: `conn.Close()` for the pipe,
  `os.Stdin.Close()` for the stdio case. That unblocks `scanner.Scan()`, and the shutdown runs
  through the same path as an EOF.
- A `stopping` flag set before the close, so the new `scanner.Err()` check can tell "we closed
  it ourselves" from "the pipe broke" - the same shape as the re-entrancy flag in the store,
  and for the same reason: a deliberate close must not be reported as a fault.
- The shutdown itself stays what it is: `sess.close()` (which disconnects the client and lets
  whatsmeow flush its store), and a `bye` frame if the transport is still writable.

**What this does not fix.** `waLog.Noop` and the two `Fprintf` lines are the sidecar's whole
log, and its stderr is the daemon's, which is a null device when the UI started it. A signal
handler that logs is worth nothing until that is fixed; the daemon's log file is the place for
both, and that is the earlier finding, not this one.
