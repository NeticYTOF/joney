# Open findings

1 January 2027, against `162758c`. Everything here was read in the code and none of it
is fixed. The fixes are one line each where they are that small, and the ones that
need a run say so, because that is the difference between a change somebody can make
tonight and one that waits for a window.

The reviews these came from, with the reasoning, are `docs/coverage.md`,
`docs/plan-pin-and-keep.md`, `docs/invariants.md`, and the notes kept beside the
agent's work (`config-review.md`, `commands-review.md`, `state-review.md`,
`host-review.md`, `sidecar-review.md`, `sidecar-client-review.md`).

## The one that is not small

**Search reads every message, under the store's lock.** *Fixed in `4fd16f6` and
`4e595ed`, unverified: the index, the maintenance, the resumable backfill, and the
query that loads rows a batch at a time. Both are written now. `this_sqlite_can_do_fts5` (`ac02b45`) asks the build directly and checks
the table exists. `a_write_during_a_search_still_finishes` starts a writer thread, snapshots
its count, runs a search over two thousand messages and asserts the count moved while the
search ran, with every wait bounded so a regression fails rather than hangs. Neither is proven:
the timing test's negative needs a run with the lock held.* `store.rs:717-748` prepares
`SELECT ... FROM messages WHERE account = ?1 AND (?2 IS NULL OR chat_jid = ?2) AND
(text IS NOT NULL OR media IS NOT NULL) ORDER BY ts DESC, id DESC` with no `LIMIT`,
then walks every row in Rust, lowercases the text, parses each row's media JSON
(`r.get(10)`) and compares in memory, stopping only when it has found `limit` hits.

Three things follow, and the third is the one that hurts:

- A search with no hits reads the whole account's history, and each row it reads
  parses a JSON column. `SearchAll` asks for 500 hits, so on a large history that is
  a full scan plus a parse per row.
- There is no index that helps. The one index in the schema is
  `messages_by_chat`; the case-insensitive compare happens in Rust precisely because
  sqlite cannot fold case, so nothing in the query can be indexed anyway.
- It all happens inside `self.with(...)`, which holds the store's single mutex for
  the entire scan. Every other command in the daemon waits behind it: the chat list,
  a message window, and the write of an incoming message. On a big history that is
  not a slow search, it is a client that stops answering while somebody types.

The protocol's own comment says search runs "over the local index", and there is no
index. Fix shape, in the order worth doing: an FTS5 table over message text and media
file name, maintained where messages are upserted, deleted and edited, queried with
`MATCH` and a `LIMIT`; or, if FTS5 is not wanted, a lowercased copy column with an
index and `LIKE` so the scan stays in C, plus a `LIMIT` and a bound on rows examined.
Either way the scan must not hold the store's mutex for its whole length.

This is the largest open finding in the tree, and it is the one a person would feel
first on a real account.

## Wants a run to settle

**`me()` can answer with another account.** `state.rs:276-284` looks up the
configured device and, when it is not in the list, returns `accounts.first()`. Two
things read it: `speak_for`, which points the store at a jid, and the link's "is this
account logged in" test. Returning `None` is the fix, and `account_for` in
`session_link.rs` already handles `None`. It waits because three bridge tests build a
daemon whose configured device is deliberately not in the list.

**Rule 8 has no test.** `history.rs::newest` and `older` only mark a chat exhausted on
a short non-empty page, and nothing proves it. The test wanted: a first page of
nothing followed by a page of messages must leave the chat able to ask again.

## Small, and safe to make now

**The config file's `0o600` is swallowed.** `config.rs:154` sets the permission with
`let _ =`. The file holds the bridge's basic-auth password. Log it with the path, as
`socket.rs` does for the socket.

**A mistyped `bridge.url` becomes loopback.** `config.rs:161-162` falls back to
`http://127.0.0.1:3000` when the configured URL does not parse, so a typo sends the
daemon to whatever bridge is on the default port. The default config parses, so the
fallback only ever fires for a configured value that is broken: refuse to start on a
non-empty URL that will not parse, and name the value.

**`kind_of` classifies by default.** `commands.rs:244-297` ends with
`_ => Kind::Change`, so a command added later and not listed there silently stops
keeping order with sends. Delete the catch-all and let the compiler refuse a new
variant until somebody decides which lane it belongs in.

**`MediaWant` is discarded** on the bridge download (`let _ = want;` in
`commands.rs`), so a thumbnail request fetches the whole file. Needs the bridge's own
parameter for it before the fix is obvious.

**`MediaProgress` claims 5% and never moves.** Either say "downloading" with no number
or leave it; the bridge reports no progress.

**`list_chats` has no caller and asks for 200.** `joney-bridge/src/host.rs:96` asks
the bridge for 200 chats in one page where the cap is 100, so the first caller gets a
validation error. Either delete it from the trait or make it page and use it.

**The sidecar writes media into the OS temp directory with no rename.**
`sidecar/session.go:355-360` writes straight to `os.TempDir()`, so a Ready row can
point at a file /tmp is entitled to sweep. `docs/plan-pin-and-keep.md` has the
protocol context; the fix is either the sidecar writing where it is told through a
`.part` and a rename, or the daemon moving what it is handed.

**The sidecar frame reader has no line limit.** `joney-sidecar/src/lib.rs:353` reads a
line of any size into memory before parsing it. Cap it a few megabytes above anything
realistic and answer with the size when it is exceeded.

**A parse error echoes the whole line.** `joney-sidecar/src/lib.rs:366` puts the frame
in the error text, and that error becomes a notice on the interface. Keep the parse
error and the first hundred characters.

**`ready()` has a loop that never loops.** `joney-sidecar/src/lib.rs:414-428`: the `?`
returns on every outcome, so the deadline arithmetic is decoration. Either tolerate a
stray frame before `ready` with `continue`, or drop the loop and state one timeout.

**Starred messages have no index either.** `store.rs:1000-1005` asks for
`WHERE account = ?1 AND starred = 1 ORDER BY ts DESC LIMIT ?2` with no index on
`starred`, so it walks the chat index looking for the rare starred row. The `LIMIT`
keeps it from being the same problem as search - nothing is parsed per row and the
result is bounded - but it is the same family, and the migration that adds the search
index should add `(account, starred, ts)` in the same pass.

**The data directory can be the working directory.** `config.rs:208-212` falls back to
`.` when neither the data nor the config directory resolves, which puts the store,
media, config and socket wherever the daemon was started from. Log which directory was
chosen when it is the fallback.

**The Unix socket path can be too long.** `config.rs:246` puts the socket under the
home directory when `XDG_RUNTIME_DIR` is unset, and `sun_path` is 104 bytes. Say so at
start when the path is over 100, and suggest `JONEY_HOME` or `[daemon] socket`.

## Blocked on something else

**Pinning a message, keeping one, and group history on add.** The first two are
planned in `docs/plan-pin-and-keep.md` and wait for the window that compiles the
fourteen commits of 1 January. The third is not exposed by the pinned whatsmeow and
is dropped rather than invented.

**Eight features blocked by the bridge.** Listed in `docs/coverage.md`: pinning a
message, keep-in-chat, broadcast lists, location and contact cards, sticker packs,
catalogs, group history on add, and the phone's other linked devices. None can be
built against the bridge host as it stands.

## Channel events: four names for one nothing (fixed 1 Jan, unverified)

`NewsletterMessage`, `NewsletterJoined`, `NewsletterLeft` and `NewsletterMute` all emitted
the same `NewsletterUpdate` payload, with `reactions`, `views` and `forwards` set to
`None` (`link.rs:609-632`), so the interface could not tell a new post from a mute change
from a leave, and every one of them had to refetch the channel. One event now carries a
`kind` of `message`, `joined`, `left` or `mute` (`NewsletterKind` in the protocol crate),
emitted from one helper. Written in the no-compile window; not built.

Still open behind it: the bridge drops the rest of what the webhook carries - `name` and
`description` on a join, `role` on a leave, `mute` on a mute change, the posts on a
message (the bridge's own `docs/webhook-payload.md:1126-1138` lists them). So `kind` is
all the event can say today, and the fields the old payload promised were never going to
be filled by anything.

## The daemon log goes nowhere on the normal path (fixed 1 Jan, unverified)

`joney` with no argument runs the UI, which starts the daemon itself, and
`spawn_daemon_process` (`lib.rs:104-112`) gives that child `Stdio::null()` for stdout and
stderr, while `init_tracing` (`crates/joney/src/main.rs:64-71`) writes every log line to
stderr. So a daemon started the way everybody starts it has no log at all: the warnings
this sweep added - a store write that failed, a socket that could not be locked to `0o600`,
a sidecar that died twice, a download that fell back to memory - are written to a null
device. Startup failures are covered, because `ensure_daemon` notices the child exited and
says to run `joney daemon` to see why; anything that goes wrong after the daemon is up has
nothing to read.

Tested since (`b102305`): `init_tracing_at(path)` and `log_file(path)` take the path, so a test
can point the layers at a temporary directory; three unit tests cover the file being made, the
rotation at a megabyte keeping `joney.log.1`, and info reaching the file while the terminal
stays at `warn`; and one integration test runs the daemon as its own process with a null device
for all three streams and `JONEY_HOME` in a temp directory, failing unless the log carries the
startup line. That test found a gap worth having: a cleanly started daemon logged nothing at
`info` at all, so the file existed and was empty. It now says `daemon starting` with the socket
and the store, `session host`, and `serving`.

Fixed in `crates/joney/src/main.rs`: `init_tracing` now writes two layers - the terminal at
`warn` (still raisable with `JONEY_LOG`) and `<config home>/joney.log` at `info`, rotated to
`joney.log.1` past a megabyte, through a `Mutex<File>` and no new dependency. `joney doctor`
prints the path and the last twenty lines after the store counts, so a bridge that is down
still shows the log before it fails. Not built or run.

The unhandled-bridge-event line moved from `debug!` to `info!` (`link.rs`), so it is now in
the file too: one line per event joney had no handler for, which is the first thing worth
knowing when something the phone did never arrives.

Both of the smaller things are fixed too. The link and session-link tasks are now watched
(`watch` in `lib.rs`): if either stops, panics or is cancelled, the daemon logs it at
`error` and emits an `Event::Notice` saying joney cannot reach WhatsApp until it is
restarted - a spawned task's panic is only reported through its `JoinHandle`, and nobody
held one. And `acquire_lock` now tells `WouldBlock` apart from any other lock error: only
the first means another daemon, and a filesystem that will not lock at all gets its own
message with the real error and a pointer at `JONEY_HOME`. Not built.

## The sidecar's Go side

Read in full on 1 January (`sidecar/main.go`, `sidecar/session.go`); nothing changed. The
defects, in the order they would bite:

- **A second pairing attempt is refused forever.** `pair()` sets `s.started` before checking
  whether the store is paired and never clears it, so after one failed or expired pairing
  every later `pair_start` answers "pairing is already running" when nothing is running.
- **Revokes and edits arrive as blank messages.** Every `events.Message` becomes a `message`
  frame; a revoke is an `events.Message` carrying a `ProtocolMessage`, so the backend stores
  a blank row under the protocol message's id for every delete and every edit.
- **A message that could not be decrypted vanishes.** No `events.Undecryptable` case, so
  "nothing arrived" and "we could not read it" look the same.
- **A logout leaves the chat list standing**, and `listChats` only refuses when the list is
  empty, so it answers with conversations from a session that no longer exists.
- **A read failure ends the process as if the backend had hung up**: `scanner.Err()` is never
  asked, and `writer.send` drops its encode error, so a dead pipe is never noticed.
- **A signal stops the context but not the process**: `signal.NotifyContext` swallows
  SIGTERM and only `sess.run` watches the context, so the read loop keeps waiting on stdin.

Its diagnostics were two `Fprintf(os.Stderr)` lines and `waLog.Noop` for whatsmeow, and its
stderr was inherited from the daemon - a null device when the UI started it. **Fixed, unverified
(`d39becc`, `97ecbbd`):** the daemon pipes the sidecar's stderr and forwards every line into its
own log with a `sidecar` field, and the sidecar gives whatsmeow a logger of its own that writes
to stderr at WARN (`JONEY_SIDECAR_LOG=DEBUG` raises it) - not `waLog.Stdout`, which writes to
stdout where the frames go.

**Fixed, unverified:** the pairing flag (`a21d5e6`), a logout clearing the chat list
(`a21d5e6`), `scanner.Err` and the dropped encode error (`a21d5e6`), and an undecryptable
message now reaching the person as a warning notice instead of vanishing (`fc74c22`: a new
`undecryptable` frame carrying whatsmeow's `IsUnavailable`, `Frame::Undecryptable`,
`SessionEvent::Unreadable`, and one notice naming the chat). **Planned, not written:**
revokes and edits becoming their own frames, and what a signal should do -
`docs/plan-revoke-and-signals.md`, with the checks to make in the pinned whatsmeow first.

Written up in `sidecar-go-review.md` on the author's machine, with what the file gets right.

## `Chat.unread` cannot say "unknown"

`Chat` carries `unread: bool` beside `unread_count: Option<u32>`. The count can say "this host
does not know"; the bool cannot, so a session that reports no count arrives at the interface as
`unread: false` - "not unread" - which is the zero the count was shaped to avoid. `chat_from_session`
in `session_link.rs` is where it happens, and the comment above it said the opposite until
1 January, when the sweep for dropped results found it.

Planned: `docs/plan-zero-means-unknown.md` collects this with the other fields that cannot say
"unknown". The fix is to drop the bool - the count beside it already carries the answer.

## `ChatsList` throws away the chats that are behind

`link::refresh_chats` returns `Vec<Behind>` - the chats whose newest message on the phone is newer
than the store's. The connect path uses it (`link.rs`, the `match refresh_chats(...)` arm, which
hands it to `history::catch_up`), and the reconnect path binds it. The `ChatsList` arm drops it on
the floor: it refreshes the store, answers with the list, and the chats it just learned are behind
wait for the next connect to be caught up.

So a person who opens the app on a connection that has been idle sees a chat list with stale
previews until something else triggers a catch-up. Not wrong data - the store is the truth it has -
but the code computed exactly what was missing and then did not use it.

The fix is one line at the `ChatsList` arm: spawn `history::catch_up` with what the refresh
returned, the way the connect path does. Not done tonight because it changes what a list command
starts in the background, and nothing has been compiled to see it work.

## A status reply that reports zero when it means "could not read"

`Command::DaemonStatus` fills `messages_stored` and `chats_stored` from `store.counts()`, and the
fields are `u64`, so a store error has nowhere to go but zero. The reply now logs the failure at
warn, but a diagnostics screen reading it still shows a daemon with no messages in it, which is
the one thing that would make somebody think their history was gone.

Same shape as `Chat.unread` above: the type cannot carry "unknown", so the value silently becomes
the most alarming possible number. Planned with it in `docs/plan-zero-means-unknown.md`; the fix is
`Option<u64>` on both fields.

## Announced before the write landed

Found 1 January, third leg of the sweep. The shape is: a store write fails, the failure is logged,
and the event or reply that says it happened goes out anyway. The interface then holds a state the
store does not, and the next start puts it back the way it was - a chat that vanishes, a badge that
returns, a reaction that undoes itself, a name that reverts.

Twelve fixed in `5798e9c`: four `ChatUpsert`s emitted after a failed `upsert_chat` (a new chat from
an incoming message, a group rename, a label change, a created group) now emit only on Ok, with a
notice on Err, the way the conversation arm in `session_link.rs` already did it; eight more (mark
read, pin/archive/mute, react, unreact, edit, revoke, a sent message that could not be saved, the
label refresh) keep their announcement because the phone really was told, and add a warning notice
saying this copy did not change.

Two left, on purpose:

- **The queued row in `SendText`.** `SendQueued` goes out whether or not the optimistic row stored,
  and a comment gives the reason: the send is happening either way, and the row is what the next
  start reads. That is a defensible call, but it means a message can be queued in memory only. If
  the window ever shows a queued message surviving a restart while its row is missing, this is why.
- **`delete_message` in `finish_send`.** Both branches log a failure and carry on. In the success
  branch a failed delete leaves the pending row beside the real one, so the message renders twice
  on the next start, one of them pending forever; in the failure branch the pending row stays with
  nothing left to remove it. Both want a retry or a sweep of pending rows at startup, which is
  store work rather than an announcement, so neither is a notice.

The next time this class is swept, the cheap test is the order of three things inside one arm:
`store.` write, `client.` call, `emit(`/`Reply::`. An emit or a reply before the write, or a write
before a bridge call that can refuse it, is the thing to read closely.

## From the fake-bridge audit, late on 1 January

Two things the audit of the fixture turned up that are about this side rather than the fake.

**`retry_after` is parsed and nothing reads it.** `BridgeError::from_status` reads
`results.retry_after` out of a 429 body (`client.rs:101`) and the number appears nowhere else in the
tree. The bridge computes it rounded up so that a client which waits that long is admitted
(`pkg/error/whatsapp_error.go`, `RetryAfterSeconds`), and the sentence a person sees is
"Send pacing: ... Retry in 90 seconds." while nothing waits ninety seconds. Either the wait belongs
somewhere that is not written, or the sentence promises something the client does not do. That is a
decision, not a line: a retry that long belongs in a queue, not in a send that has already returned.

**Two of the six socket invariants cannot run on this machine.** `a_socket_file_belonging_to_another_daemon_is_not_deleted`
and `the_socket_is_private_to_the_user` are `#[cfg(unix)]`, so on Windows they are not compiled - not
skipped, absent. The socket file being `0o600` and the refusal to take over another daemon's socket
are proven nowhere here. `WINDOW-PLAN.md` said five of six ran and expected five passes; the truth is
three, and the plan is corrected.

A third, smaller one: the fake's checks are by parameter name and never by type, so a body whose
values are the wrong shape passes the suite and is a 400 at the bridge. That is written into the
fixture (`tests/bridge.rs`, the note above `struct Fake`) rather than here, because it is a property
of the test double and not of the client.

## The 504 path, late on 1 January

**This side gives up before the bridge does.** The bridge's request deadline is 45 s
(`middleware.DefaultRequestTimeout`), and the client's own timeout is 20 s (`BridgeConfig::local`).
For anything that takes between the two, the bridge would still have answered, so the daemon was
reading its own deadline as "the bridge is not reachable" - a sentence that sends a person to check a
process that is running fine. `transport()` in `client.rs` tells the two apart now (`f0cd23d`), so a
slow WhatsApp reads as a timeout. Whether 20 s is the right number is a separate question: it is
shorter than the bridge's own patience, so a send the bridge would have completed in 30 s is
abandoned here, and the message may still have gone out.

**A timeout over the session path loses its code.** `refuse_session` maps every `SessionError` to
`ErrorCode::BridgeError`, and the host flattens each `BridgeError` into `SessionError::Transport` with
the sentence only. So the same timeout reports `timeout` when the daemon calls the client directly and
`bridge_error` when it goes through the session. The sentence is right both ways; the code is not.
Fixing it needs `SessionError` to carry the kind, which is a change to the seam rather than a line.

**`ErrorCode::Timeout` had no producer at all** before `f0cd23d`, on either side of a real 504: the
protocol has had the code, `ErrorCode::BridgeError` is what every refusal arrived as, and the
interface has a branch for a state the daemon never sent.

## The contact list, late on 1 January

**The interface can only ever show the thin name.** `Client::contacts` calls `GET /user/my/contacts`,
whose rows are `{jid, name}` (`domains/user/account.go`, `MyListContactsResponseData`). The bridge has
a second route, `GET /user/my/contacts/detailed`, whose rows carry `full_name`, `first_name`,
`push_name` and `business_name`. A contact saved in the phone as "Amma" whose WhatsApp name is
something else reaches the screen as one of the two and the screen cannot offer the other. The
detailed route is in no client method and no command.

**A fixture that omits a page proves less than it looks.** The fake answered the contact list, the
labels and the blocklist with rows and no `pagination`. Every one of those real answers is a
`pagination.Page`, and the client's `Rows`/`ContactList` default the field, so nothing failed: the
fixture was answering a shape the real bridge cannot produce, and the tests over those routes were
green on a response that does not exist. Fixed in `6c67384` and `c35927b`.

The same question is open for `GET /user/info`, where the fake answers `{"data": [...]}` and the real
handler returns an `InfoResponse` that is not a page. One of the two is wrong, and the fixture is the
cheap place to settle it.
## Four routes nobody calls, late on 1 January

`GET /user/my/groups`, `GET /user/my/newsletters`, `GET /user/check` and
`POST /user/presence/subscribe` had no answer in the fake at all, so nothing could have caught a
client reading any of them wrongly. They have real answers now (`3961ceb`), and the two the client
does call are read as the structs they are rather than as a raw `Value` and a bare status.

What is left is not a bug but a gap: no command reaches any of the four. A group list from
`/user/my/groups` and a newsletter list from `/user/my/newsletters` are two screens the bridge can
already serve, and `check` and `presence/subscribe` are the two questions a "new chat" screen asks
before it writes anything. That is roadmap material, and it belongs next to the twenty single
commands in `docs/command-roadmap.md`.
## Mute, late on 1 January

**The stored end of a mute was the one that was asked for.** `MuteChatResponse` carries
`muted_until`, and the client does not read it: `chat_mute` is a `post_ok`. The daemon fills the gap
with its own arithmetic, and until now that arithmetic was wrong in the same direction as the
request - `mute_length` snaps fourteen hours to eight, and the row stored fourteen. Fixed by storing
the snapped length (`a_mute_is_stored_for_the_length_it_actually_has`).

The bridge's own `muted_until` stays unread, on purpose: WhatsApp has three mute lengths and this
side snaps to them, so the stored end is right for every value the mute can take, and reading back a
number this side just computed would cost a date parse to learn nothing. What that answer also
carries and nothing reads is `muted`: a bridge that refused the mute would still read here as a mute
that happened. That one is a real gap, and it is the next thing in this file to look at.

**A channel answer is a whole channel.** `newsletter.Metadata` is a value in every field but
`viewer_metadata`, so the info, list and directory answers all carry `state`, the full
`thread_metadata` and the settings. The directory answered a bare `{"id": ...}`, so a client reading a
channel's name out of a directory page got the default here and a real name against a live bridge
(`e1dbda1`). The messages answer was missing `views_count` and `forwards_count`, which have no
`omitempty`. `MessageInfo.referral_metadata` is modelled now rather than dropped; nothing renders it.
**`Muted` in the mute answer is an echo, not a verdict.** `MuteChat` sets `response.Muted = muted`
straight from the request (`usecase/chat.go`), so there is nothing to read there: a refused mute is
an error status, which the daemon already turns into a refusal, and never a 200 with `muted: false`.
The same function shows where the snapping lives: the bridge does `time.Duration(DurationSeconds)`,
with no rounding, so the eight hours, the week and "no end" are this side's `mute_length`. That is
why the stored end is this side's to compute and not a number to read back.

**The message actions are read as statuses.** `Revoke`, `Update`, `React`, `MarkAsRead` and
`MarkAsPlayed` answer a `GenericResponse`, and `Delete`, `Star` and `Unstar` answer no results at all;
every client method over them is a `post_ok`, which is right for both. The fake's envelope always
carries `results`, which the real one omits for those three, so the fixture would pass a method that
read a body the bridge never sends. Noted in the fixture itself.
## Scheduling, late on 1 January

**"Send later" is one optional field on every send, not a separate API.** Every send request embeds
`ScheduleOptions` (`domains/send/schedule.go`): `scheduled_at`, `timezone`, `recurrence`, `weekdays`,
`day_of_month`, `end_at`, `occurrence_limit`. An empty `scheduled_at` is the immediate send this side
already does, so the `/send/schedules` block is smaller than it looked: the client never sends that
field, and it is the one a "send at nine" needs.

**The answer says it was scheduled, and this side drops the part that says when.** `send.GenericResponse`
carries `schedule_id`, `scheduled_at` and `next_run_at`. The client's `SendResult` keeps `schedule_id`
and drops the other two, and `finish_send` records `message_id`, which a scheduled send does not have.
A scheduled send would therefore be stored here as a send with no id. Nothing sends one today, so
nothing is broken yet, and the field is the first thing to add when something does.

**The decision, 1 January: a scheduled send is not in the transcript until it fires.** It lives in
the schedules list and nowhere else. When it fires it is an ordinary message in its chat, and a repeat
is simply the next ordinary message. When one fails while nobody is looking, the chat it was meant for
gets one local line saying the scheduled message failed and why, and the schedule row keeps the error.
Never a message that silently did not happen.

**There is no event for a scheduled send, and that settles the trigger.** The bridge's whole event
list is `infrastructure/whatsapp/webhook_events.go`, 27 names, and none of them is about schedules. A
scheduled send that fires arrives as an ordinary `message` event, which is exactly what the decision
above wants; a scheduled send that fails emits nothing at all. So the local line the decision asks for
has to be found rather than received: the daemon polls `GET /send/schedules` on a slow timer, and only
while at least one schedule is pending - an empty list means no timer and nothing running.

**The repeating part was the design question.** `Schedule` has `recurrence`, `weekdays`,
`day_of_month`, `end_at`, `occurrence_limit`, `occurrence_count`, `next_run_at`, `attempts` and
`last_error`: the bridge will repeat a message on a calendar. A chat client that offers that has to
answer what a repeating message is in the transcript, and that is the question before the command.
## The group link's query key, late on 1 January

`GetGroupInfoFromLinkRequest` is `Link string ` + "`json:\"link\" form:\"link\"`" + ` and the handler binds it with
`c.Bind().Query` (`ui/rest/group.go`). Every sibling request in `domains/group` that is bound from the
query string carries an explicit `query:` tag - `GetGroupParticipantsRequest`, `GetGroupInfoRequest`,
`GetGroupInviteLinkRequest` - so this one looks like an oversight rather than a different convention.
If Fiber falls back to the field name, the key is `Link`; if it falls back to the form tag, it is
`link`. The client sends both and says why. That is not a fix on this side, it is a way of not being
wrong about the other side's bug.
