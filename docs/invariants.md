# The rules this daemon keeps

1 January 2027. These came out of two line-by-line reviews and the fixes that
followed, all in one night. They are written down because each one was a real defect
first, and because a well-meaning simplification can put one back without any test
failing loudly enough to say why it mattered.

Each rule: what it is, why it exists, where it is enforced, and what catches it if
somebody undoes it.

## 1. Say it once: compare before writing, then write and say it

A sidecar that reconnects reports the same state again, and a message that arrives
twice is the bridge's business, not the screen's. Every write that is followed by an
event compares what is there with what is about to be written, and returns in
silence when they are the same.

Enforced: `session_link.rs::say_account` (state, jid and phone compared before
`update_account` and `Event::AccountState`), and the store's own upserts.
Caught by: `the_same_state_twice_is_said_once`.

## 2. Three outcomes, not two

A store write answers three things: it wrote a new row, the row was already there, or
it failed. Code that collapses the third into the second turns a full disk into a
quiet chat. This was the single most expensive shape of the night: `unwrap_or(false)`
on a message upsert made every incoming message a duplicate whenever the store was
unhappy.

Enforced: `history.rs::take_in` and the incoming-message path in `link.rs`.
Caught by: the warning notice in both, and the store tests.

## 3. A failure is said once per event, where somebody can act on it

Not once per row (a page of fifty messages is one sentence, not fifty), and not
never. A log line is for whoever reads logs; a notice is for the person at the
screen, and only when the failure changes what they see.

Enforced: `history.rs::say_lost`, the notices in `commands.rs`, and the logged
warnings in `link.rs` and `state.rs`.
Caught by: reading the arms; there is no test that asserts a log line, and there
should not be.

## 4. Nothing retries without a bound

A dead session, a missing sidecar, a pipe that will not accept: each of these was a
loop with a flat short wait, which is a busy daemon and a screen that says
"reconnecting" for ever. Every retry now grows to a cap, and the ones that cannot
succeed say so instead of retrying.

Enforced: `link.rs::run` (`refused`, backoff to 30s, `LoggedOut` after two empty
cycles), `session_link.rs::run` (`FIRST_WAIT` doubling to `LONGEST_WAIT`),
`socket.rs::accept_retry` (`GIVE_UP_AFTER` 100).
Caught by: the bridge tests for the dead session, and the two unit tests on
`accept_retry`.

## 5. Nothing is said connected until what it draws is current

`BridgeState::Ok` means "connected and your view is current". It is emitted only
after the chat list has landed in the store. A list that will not come fails the
cycle, so the screen shows reconnecting rather than a connected and empty list, which
reads as lost chats.

Enforced: `link.rs`, step 4 of `connect_and_pump`, and `read_chats`.
Caught by: `connected_is_not_said_until_the_list_it_draws_has_been_fetched`, which
holds `GET /chats` shut and watches for nine seconds.

## 6. Files are written beside their name and renamed onto it

A crash or a full disk leaves nothing, or the whole file, never half a file at a path
the store will later treat as the whole of it.

Enforced: `commands.rs::save`, the bridge download (`fetch_to_file` into a `.part`
then rename), and the store's own store-move.
Not yet: the sidecar writes its own media into the OS temp directory with no rename.
That is `sidecar-review.md` and it is open.

## 7. A schema change is additive, or it keeps the old store

Never `DROP TABLE`. A missing column is added; a change sqlite cannot make in place
(the account column is part of every primary key) moves the old file aside to
`<store>.before-accounts` and starts beside it. Nothing is deleted either way.

Enforced: `store.rs::init` (the rule is written above the table definitions) and
`keep_an_old_store_aside`.

## 8. An empty answer is not the end of a history

A short page from the bridge is the end of a chat. An empty one is only "nothing
right now", which is what a bridge that has just restarted also says. Only a short,
non-empty page marks a chat exhausted, because nothing clears that mark except asking
the phone.

Enforced: `history.rs::newest` and `older`.
Caught by: nothing yet. This one wants a test: a first page of nothing followed by a
page of messages must leave the chat able to ask again.

## 9. A client that stops reading loses its own connection

The writer gives each line thirty seconds and drops the connection when it does not
go, which closes the channel and ends the work queued behind it. Asks are capped per
connection so one window cannot queue work there is no room for. Other connections
keep being served.

Enforced: `socket.rs`, `WRITE_TIMEOUT` and the `asks` semaphore.

## 10. A socket somebody is serving is not deleted

`serve` connects first. If something answers, it refuses to start rather than taking
the socket out from under a live daemon. Only an unanswered file is removed.

Enforced: `socket.rs`, the unix `platform::serve`.

## 11. A host that cannot do something says so in a sentence

No host method quietly returns an empty result. The bridge host refuses the event
stream and unknown media kinds with the reason in the sentence; the daemon answers
`Unsupported` for the routes the bridge does not have (channels' edit, privacy write,
communities, calls).

Enforced: `joney-bridge/src/host.rs`, and the `ErrorCode::Unsupported` arms in
`commands.rs`.
Why it matters for the interface: `docs/ui-handover-pin-and-keep.md` tells it to show
that sentence rather than replace it with a generic failure.

## 12. The store is not re-entered

Its lock cannot be taken twice by one thread, and the daemon is one process with one
store, so a store call from inside another one is a client that stops answering. A
thread-local flag and a drop guard turn that into a panic that says why.

Enforced: `store.rs`, `INSIDE_STORE` and `LeftTheStore`.

## The shape behind all twelve

Nearly every real defect that night was one of three things: a failure that was
silent, a retry with no bound, or state said before it was true. The rules above are
the same three said from the other side, and a change that reintroduces one of them
will usually look simpler than what it replaces.
