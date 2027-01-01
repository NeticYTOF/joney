# Open findings

1 January 2027, against `162758c`. Everything here was read in the code and none of it
is fixed. The fixes are one line each where they are that small, and the ones that
need a run say so, because that is the difference between a change somebody can make
tonight and one that waits for a window.

The reviews these came from, with the reasoning, are `docs/coverage.md`,
`docs/plan-pin-and-keep.md`, `docs/invariants.md`, and the notes kept beside the
agent's work (`config-review.md`, `commands-review.md`, `state-review.md`,
`host-review.md`, `sidecar-review.md`, `sidecar-client-review.md`).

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
