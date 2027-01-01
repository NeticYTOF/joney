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
