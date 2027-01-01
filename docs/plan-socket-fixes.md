# The four parked socket fixes, in the order to land them

1 January. Four tests in `tests/socket_invariants.rs` carry `#[ignore = "fix N not landed"]`. This
is what the code does today for each, and the order to settle them.

**Read this before the window:** the ignores are older than the code in at least two cases. Fix 5 has
landed and its two tests are still ignored; fix 4 has landed at a different number from the one its
test waits for. So the first job is not writing fixes, it is un-ignoring them and running them - and
a red result there may mean a stale test rather than a missing fix.

## What the code does now

| fix | test | state of the code |
| --- | --- | --- |
| 5 | `the_socket_is_private_to_the_user` | **landed.** `socket.rs` sets `0o600` after bind and warns if it cannot. |
| 5 | `a_socket_file_belonging_to_another_daemon_is_not_deleted` | **landed.** `serve` connects to the path first: if something answers it returns `AddrInUse` with a sentence naming the other daemon; only an unanswered file is removed. |
| 4 | `a_client_that_stops_reading_does_not_stall_its_own_lanes` | **landed at 30 seconds**, not the ten the test waits for. `WRITE_TIMEOUT` is 30 s, then the connection is dropped and the channel closes. |
| 6 | `a_read_error_is_not_silent` | **not found.** The only `Notice` in `socket.rs` is for a lagged broadcast subscription, not for a read error. |

## The order

### 1. The socket being world-readable (fix 5, unix)

Already done. The work is: remove `#[ignore]` from `the_socket_is_private_to_the_user` and run it. If
it passes, the test was dead weight and the ignore was stale - which is a finding about the suite, not
the code. If it fails, the fix is incomplete and the failure names how.

### 2. Another daemon's socket file (fix 5, unix)

Same: remove `#[ignore]`, run. The code refuses to take over a live socket with a message that says
so, and only removes a file nobody answers on. The test's shape matches that.

These two are first because they are the two that are wrong *outside this program*: a world-readable
socket hands the account to any other user on the machine, and deleting a running daemon's socket
leaves a process alive, working and unreachable while a second one takes its name.

### 3. A read error that says nothing (fix 6)

Not landed. Where it goes: the read loop in `handle_connection` (`socket.rs:106`), the arm that ends
the connection when reading a line fails. It should emit one `Event::Notice` at `NoticeLevel::Warn`
before the connection is dropped - the same shape the lagged-broadcast arm already uses, which is
why the test asks for exactly that. One arm, one notice, no new state.

The reason it matters: a window that goes deaf mid-request has nothing to tell the person, and the
alternative is a screen that stops updating for no visible reason.

### 4. A client that stops reading (fix 4)

The code and the test disagree about the number, and the number is the whole invariant. Decide which
is policy:

- if 30 seconds is the policy, the test's ten-second deadline is stale and should be thirty plus a
  margin - but then the invariant is "the daemon gives up on a client that has stopped reading",
  without the ten;
- if ten seconds is the policy, `WRITE_TIMEOUT` becomes 10 s and the comment above it stays true.

Pick one and make the other match. It is not a fix so much as settling which sentence is the true
one. Last in the order because a slow reader is a stuck window, not a leak of authority.

## What the window does with all four

1. Un-ignore 5's two tests; run. Expect green, and if not, the failure is the finding.
2. Write fix 6's notice, un-ignore its test, run.
3. Settle 4's number, un-ignore its test, run.
4. Only then read the suite's green as a verdict on the socket layer - all six, not two.
