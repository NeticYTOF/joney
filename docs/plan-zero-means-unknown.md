# One decision: a value that cannot say "unknown"

Written 1 January. Not started: this is a protocol change and it waits for green.

## The decision

Every field in this protocol that carries a number or a flag is answering a question, and for some
of those questions "I do not know" is a real answer. Today those fields have nowhere to put it, so
unknown is silently written as the smallest, calmest, or most alarming value, depending on which
one the code happened to reach for. This document is the single place that fixes it, because it is
one decision and three separate fixes would get made three different ways.

## The precedent already in the tree

`Command::StorageInfo` refuses outright:

```rust
// A failed count is an error, not two zeros: zeros look like an
// empty store and would be a lie about the user's own history.
let (messages, chats) = match daemon.store.counts() {
    Ok(counts) => counts,
    Err(e) => return Reply::err(id, ErrorCode::Store, format!("couldn't read that · {e}")),
```

That is the right answer where a command can fail: the caller asked, the daemon could not find
out, so the daemon says so and the screen shows an error rather than a fact. Nothing else in the
protocol needs inventing - the rule is "if you cannot find out, say you could not", and
`StorageInfo` already follows it.

## The instances, and which shape each one wants

1. **`Chat.unread: bool`** (`session_link.rs`, `chat_from_session`). A session host that reports no
   unread count arrives as "not unread", which draws a chat as read when nobody knows. The count
   beside it, `unread_count: Option<u32>`, already carries the unknown correctly. Fix: drop the
   bool. An interface that wants a flag reads `unread_count.map(|n| n > 0)`, and gets `None` when
   the answer is unknown. Nothing is lost, because the bool was only ever the count with the
   information squeezed out of it.

2. **`DaemonStatus.messages_stored` / `chats_stored`** (`commands.rs`, the `DaemonStatus` arm). A
   store error becomes zero, and this reply goes to a diagnostics screen: it reads as a daemon
   holding no history, which is the one thing that would make somebody think their messages were
   gone. `StorageInfo` refuses here because it is a command with a caller. `DaemonStatus` is a
   health reply and should answer even when the store is ill, so the fix is `Option<u64>` on both
   fields, `None` meaning "the store did not answer" - and the interface draws that as unknown.

3. **`ContactList`** (`commands.rs`, the sidecar branch). `daemon.store.contacts().unwrap_or_default()`
   turns a failed address-book read into an empty list, which reads as "you have no contacts".
   Fix: refuse, the way `StorageInfo` does - the caller asked for a list and the daemon could not
   produce one, so an error is the truthful answer and the list stays on screen.

4. **`ContactInfo`**, sidecar branch. `.ok().flatten()` turns a store error into "no name known",
   which is a weaker lie than the others - a name is genuinely optional and the reply says so -
   but it should still log, and the same shape will turn up elsewhere.

The sweep that found these looked for `let _ =`, `unwrap_or(false)`, `unwrap_or_default()` and
`unwrap_or((0, 0))` where the result is then announced. It is worth running again after this
change lands, because the fix will make the remaining instances stand out: a field that becomes
`Option` will no longer compile where it is collapsed to a default, and each of those sites is a
decision to re-make on purpose.

## Why not tonight

Each instance touches the protocol crate, the daemon and the interface - and the interface is
Opus's side, which I do not write in. The change is small in lines and wide in surface, and nothing
in this tree has been compiled since `5a00c83`. It goes on the after-green list with the rest.

## Order when it starts

1. `Chat.unread` first: it is the one where a wrong value is most visible (a chat drawn as read).
2. `DaemonStatus` counts: two fields, one reply, one screen.
3. `ContactList`: refuse instead of defaulting.
4. Then the re-grep, and read each new compile error as a decision.

