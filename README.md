# joney

a whatsapp client that lives in your terminal.

rust, ratatui for the screen, and a small local daemon that does the talking.

the daemon reaches whatsapp through one of two hosts, picked by config: the
[go-whatsapp-web-multidevice](https://github.com/aldinokemal/go-whatsapp-web-multidevice)
bridge over http, or joney's own go sidecar (whatsmeow) over a named pipe. joney
never touches whatsapp's servers itself.

## running it

with the bridge, on the same machine or anywhere it can be reached:

```
docker run --rm -p 3000:3000 aldinokemal2104/go-whatsapp-web-multidevice:latest
```

then

```
cargo run --release
```

if you are building on a machine with less than about 4 GB of memory free, cap
the parallelism: `cargo build -j 2`. Without it, a dozen rustc processes at once
get killed mid-compile and the compiler reports nonsense like "cannot find
Option in this scope", which reads like a broken toolchain and is not one.

the first run writes a config next to your app data (on windows
`%APPDATA%\joney\config.toml`) with the bridge address in it. `joney doctor`
checks that the host answers before you sit in front of a blank screen.

with the sidecar instead, build it once and point the config at it:

```
cd sidecar && go build -o joney-sidecar.exe .
```

```toml
[session]
host = "sidecar"
sidecar_path = 'C:\path\to\joney-sidecar.exe'
```

the sidecar holds its own whatsmeow session and sqlite store, so there is
nothing else to run. the first launch shows a qr; one scan on the phone pairs it
and the session survives restarts. `joney doctor` then prints
`session sidecar` and what the device is doing.

## what works today

the frame, the chat list with previews and badges, a thread with grouping,
ticks, reactions, edited and revoked markers, and a composer that sends
optimistically. pairing by qr or by code. inline pictures as half-block tiles.
search in the open chat and across chats. drafts that stay with their chat.
jump to the last message of a day (ctrl-j). starred messages, the message info
overlay, labels as a filter, polls drawn with their votes.

through the sidecar as well: history sync streamed into the store conversation
by conversation, oldest first, the address book as contacts, media up and down,
receipts, groups (read one, make one, leave one, add/remove/promote/demote
members, rename one, ask for its invite link, save its member list to a file),
channels (what one says about itself, the ones you follow, their last
posts, follow/unfollow/mute, create one), text and photo/video statuses, privacy
settings you can change, the blocklist, and blocking a number from the list.

keys: `?` lists them all, and every card says what its own keys do. anything
that changes your account asks for a second press first.

what does not work yet is in `docs/roadmap.md`, in the order it will be built.
nothing there pretends to work: a command that is declared but not built answers
with `unsupported` and a sentence saying so, and where whatsapp or the library
makes something impossible rather than unbuilt, the sentence says that instead.

## the shape

```
crates/joney-protocol   the contract between the daemon and the ui
crates/joney-session    the seam: one trait, a bridge host and a sidecar host
crates/joney-bridge     the client for the whatsapp bridge (rest + websocket)
crates/joney-sidecar    the client for the sidecar, over a named pipe
crates/joney-daemon     the store, the event stream, the local socket
crates/joney-tui        the terminal interface
crates/joney            the binary
sidecar/                the go sidecar: whatsmeow, its store, the pipe server
```

docs/architecture.md explains why it is split this way, including the session
seam. docs/bridge.md is what the bridge can and cannot do, read from its own api.
docs/sidecar.md is the sidecar's frames, its storage, and what is proven against
what is only built. docs/memory.md is where every memory boundary is and what
would break it. docs/ui-spec.md is the interface joney is being built against.
