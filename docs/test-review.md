# The test suite, audited

1 January. The daemon and protocol crates first, because they are what the window leans on at 4am.
106 tests: 89 in `joney-daemon`, 17 in `joney-protocol`.

## What was looked for

Three things, each a way a test can be present and still not check anything:

1. **A test that cannot fail** - no assertion, no `unwrap`/`expect` on something that could be
   `Err`, no `panic!`. A test like that passes when it compiles.
2. **A test that names a constant instead of a literal** - the assertion compares against a value
   the test itself declared, so it can only ever confirm that the code preserves what it was given.
3. **A name that claims more than the assertions check** - "every", "never", "both", "only" in the
   name of a test with one assertion about one case.

## What it found

**Nothing that cannot fail.** Every one of the 106 has an assertion or something that panics on a
failure. That is the good news and it is worth stating plainly, because this class is the one that
looks worst from the outside.

**Constants are fixtures, not tautologies.** The only assertions against named constants are in
`tests/bridge.rs`, against `ANA`, `ME` and `GROUP` - the fake bridge's own JIDs, declared once and
used both in the scripted payloads and in the assertions. That is the right way to write them, and
it has one consequence worth naming so nobody "fixes" it later: `assert_eq!(chat.jid, ANA)` proves
the JID travels through the daemon unchanged, not that it is the right JID. The test cannot tell a
wrong fixture from a right one, and it is not supposed to.

**Three names claimed a check the test does not make** (`ec3aabf`):

- `every_command_name_in_the_spec_is_a_name_serde_knows` and
  `every_event_name_in_the_spec_is_a_name_serde_knows` do not read the specification. They carry a
  copied list and assert serde knows each name. A command the document gains is noticed only when a
  person copies it in. Both are now `..._this_crate_knows_...`, with the caveat in the doc comment.
- `a_search_over_every_chat_is_answered_rather_than_refused` sends `chats: 3` to a scripted host.
  "Over every chat" was a claim about scope the test does not make. It is
  `a_search_across_chats_...` now.

## What is still open

- **The event list has no length assertion.** Its command twin asserts 95, so adding a name without
  the number is a failure. The event test asserts nothing about its 27, so a name added and a name
  forgotten are both silent. One line to add, and it belongs in the same edit that touches the list
  next.
- **`tests/socket_invariants.rs` (6 tests) and `tests/bridge.rs` (11) were read for names and
  assertion counts but not opened line by line.** They are the two files where a name claiming more
  would matter most, because they describe behaviour under failure: `two_clients_at_once_do_not_kill_the_daemon`
  has two assertions for a claim about concurrency, and `a_client_that_stops_reading_does_not_stall_its_own_lanes`
  has one for a claim about isolation. Both may be fine - the fake bridge and the socket harness do
  most of the work - but "may be fine" is not what this audit is for.
- **Nothing in `crates/joney-tui`.** That is the interface side and it is not mine to change; if the
  same audit is wanted there it is somebody else's pass.
- **No test was run.** Everything above is static reading, like the rest of the night.

## The lesson worth keeping

A test name is documentation that nobody re-reads against the body. "Every command in the spec" read
as a guarantee for months of commits; the body checks a list. The rename costs nothing and removes a
claim that was never true. The next time a test is named with "every", "all" or "never", the body
should contain the loop or the negative case that earns it.

## Second pass: `socket_invariants.rs` and `bridge.rs`, line by line

### `tests/socket_invariants.rs` - 6 tests, 4 of them ignored

This is the finding of the audit, and it is about the gate rather than about any one test.

    IGNORED  fix 4 not landed   a_client_that_stops_reading_does_not_stall_its_own_lanes
    IGNORED  fix 6 not landed   a_read_error_is_not_silent
    IGNORED  fix 5 not landed   a_socket_file_belonging_to_another_daemon_is_not_deleted
    IGNORED  fix 5 not landed   the_socket_is_private_to_the_user

Four tests that name socket invariants do not run. The two that do are
`a_dead_session_ends_in_a_sign_in_and_not_in_a_loop` and
`two_clients_at_once_do_not_kill_the_daemon` (Windows only). So "the tests pass" at 4am is
compatible with a socket that stalls a client which stops reading, deletes another daemon's socket
file, leaves the socket world-readable, and says nothing when a read fails mid-request. Each ignored
test names the fix it waits for, which is the honest way to park them - but the file reads like a
safety net and is not attached to anything.

That is worth knowing before the gate is read as a verdict on the socket layer. It is a verdict on
two of six invariants.

### `tests/bridge.rs` - 11 tests, none ignored, and the names are earned

The seven I read in full each carry the negative or the count that its name claims:

- `the_chat_list_is_paged_and_never_asks_for_more_than_the_bridge_allows` seeds 150 chats and
  asserts all 150 arrive, that there were at least two pages, and that no request asked for more
  than the bridge allows. Both halves of the name, checked.
- `what_was_said_while_the_line_was_down_arrives` moves a chat from 300 to 550 messages and asserts
  `unread == (true, Some(250))`, then asserts a drop with nothing new leaves the mark alone. The
  second assertion is the one that makes the first mean something.
- `a_bridge_set_up_again_does_not_empty_the_store` truncates the phone's list from 20 to 18 and
  asserts 18 survive, then truncates to 1 and asserts **18 still survive** - "seventeen at once is
  not somebody tidying up". That is a guard written by somebody who had been bitten.
- `reading_a_chat_turns_their_ticks_blue` asserts the unread flag clears *and* that the bridge
  received read receipts for exactly `["A", "B"]`.
- `a_question_does_not_wait_for_a_send` points the daemon at a socket that never answers, writes
  three commands, and asserts the two that are not the send are answered within three seconds and
  in order.
- `connected_is_not_said_until_the_list_it_draws_has_been_fetched` makes the chat list fail a
  thousand times and asserts nothing is said as connected. The negative, on the thing that matters
  most to a person staring at a login screen.
- `a_new_bridge_gets_a_slot_and_a_linked_phone_gets_its_chats` asserts `Disconnected` and a
  `NotPaired` refusal *before* pairing, then pairs.

**Not read by body:** `things_that_happen_on_whatsapp` (8 assertions),
`sending_and_what_becomes_of_it` (8), `every_question_and_setting_is_one_the_bridge_knows` (23) and
`scrolling_up_goes_through_the_bridge_and_then_to_the_phone` (5). Their assertion counts are in
proportion to their names, which is all that can be said from the outside; the four bodies are the
first thing to read in the next pass, and `every_question_and_setting_...` most of all, because 23
assertions over "every question and setting" is either a thorough table or a list that has stopped
keeping up.
