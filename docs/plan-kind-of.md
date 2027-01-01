# joney: delete `kind_of`'s catch-all

1 January 2027, against `d499c87`. A plan, not code: the change is one deleted line and whatever
the compiler then asks for, so it belongs in a window rather than in a no-compile stretch.

## What is wrong

`socket.rs:280-333` sorts every command into one of three lanes:

- `Kind::Send` - goes out to people, who read it in the order it was written.
- `Kind::Change` - changes something.
- `Kind::Ask` - only wants to know.

The match ends with `_ => Kind::Change` (`socket.rs:331`), so any command nobody classified lands
on the change lane. Two things follow, and the second is worse than the first.

A **read** that lands there queues behind every change on that lane: a `ChatsList` added tomorrow
waits for a group create or a logout to finish, and the interface stalls for no reason anyone can
see from the outside.

A **send** that lands there breaks the ordering the send lane exists for. Two sends would be
serialised against changes instead of against each other, so a message written second can reach
WhatsApp first - which is the one bug in this program that a person would notice as their own
mistake rather than the program's.

The catch-all is not lazy, it is invisible: the compiler cannot tell anyone that a new `Command`
variant appeared, so the next variant added is silently wrong and stays wrong until somebody
reads this function again.

## The change

Delete `_ => Kind::Change`. The match then has to be exhaustive over `Command`, so `cargo check`
names every variant that is not classified - which is the point: a compile error instead of a
silent ordering bug.

`Command` has 96 wire names and the arms above cover about fifty, so expect roughly forty
variants to be named. That count is why this is a window job: the list is unknown until it runs,
and each one is a decision.

## How to classify, so the window is not forty judgement calls at 4am

- **Send** - anything whose content other people receive, where the order relative to other sends
  matters: text, media, poll, status, forward, edit, revoke, reaction, vote. The arms above are
  already this list.
- **Ask** - reads only. It changes nothing on the bridge and nothing in the store, and it must
  not wait for a change: lists, info, participants, profile, privacy, blocklist, search, status
  lists, storage info, account list, daemon status.
- **Change** - mutates joney or the account without being a message to people: archive, pin,
  mute, mark read, delete local, clear cache, group create/leave/set/participants, device
  pair/logout/reconnect, label edit, config write.

The judgement calls, named here so they are not made twice:

- `Typing` and `MarkPlayed` go to people but carry no content and no order that matters, so
  **Ask**: a typing indicator must never queue behind a forty-megabyte send.
- `PresenceSubscribe` and `MarkRead` are the same shape - **Ask**.
- `SendStatus` and `DeleteStatus` stay **Send**, as they are today: a status is content people
  see.
- `MediaWant`-style prefetch commands, if any exist by then, are **Ask**: they fetch, they do not
  change.

**When a variant is genuinely unclear, it goes to `Change` with a comment saying why it was
unclear.** Change is the safe default - it costs parallelism, not correctness - and the comment
is what stops the next person re-deciding it.

## What a red means

The only red is the compile error naming unclassified variants, and that is the change working.
Classify them; do not re-add `_`. If the compiler names something that is not a `Command` variant
- a type or an import - the file changed since this was written and the plan is stale, not wrong.

## What proves it afterwards

Nothing new is needed. The exhaustiveness is the guarantee, and the lane behaviour is already
covered by `a_question_does_not_wait_for_a_send` in `crates/joney-daemon/tests/bridge.rs`: a
question is answered while a send is still in flight. If that test still passes after the
deletion, the Ask lane is still doing its job.

## Effort

One function in one file, plus whatever comments the unclear cases earn. No API change, no
protocol change, no dependency. It is the cheapest correctness guarantee on the list and it is
also the one most likely to be deferred forever, because nothing is broken today.
