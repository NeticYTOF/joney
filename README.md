# joney

a whatsapp client that lives in your terminal.

rust, ratatui for the screen, and a small local daemon that does the talking.

it talks to [go-whatsapp-web-multidevice](https://github.com/aldinokemal/go-whatsapp-web-multidevice)
(whatsmeow under it), which holds the actual whatsapp session. the one thing
joney fetches from whatsapp's servers itself is profile pictures, from the links
the bridge hands out.
the daemon reaches whatsapp through one of two hosts, picked by config: the [go-whatsapp-web-multidevice](https://github.com/aldinokemal/go-whatsapp-web-multidevice) bridge over http, or joney's own go sidecar (whatsmeow) over a named pipe. joney never touches whatsapp's servers itself.

## running it

with the bridge, on the same machine or anywhere it can be reached:

```
docker run --rm -p 3000:3000 aldinokemal2104/go-whatsapp-web-multidevice:latest
```

then

```
cargo run --release
```

the first run writes a config next to your app data (on windows `%APPDATA%\joney\config.toml`) with the bridge address in it. `joney doctor` checks that the host answers before you sit in front of a blank screen.

with the sidecar instead, build it once and point the config at it:

```
cd sidecar && go build -o joney-sidecar.exe .
```

```toml
[session]
host = "sidecar"
sidecar_path = 'C:\path\to\joney-sidecar.exe'
```

the sidecar holds its own whatsmeow session and sqlite store, so there is nothing else to run. the first launch shows a qr; one scan on the phone pairs it and the session survives restarts. `joney doctor` then prints `session sidecar` and what the device is doing.

## working today

either host gives you the frame, the chat list, one conversation, sending and receiving text, ticks, typing, read receipts, reactions, edits, deletes, media download, pin, mute, archive, and pairing by qr or by code.

what does not work yet is in `docs/roadmap.md`, in the order it will be built.
nothing there pretends to work: a command that cannot be done answers with
`unsupported` and a sentence saying so. none of it has met a real account yet.
the sidecar adds pairing by qr over the pipe, history sync streamed into the store conversation by conversation, oldest first, the address book as contacts, media up and down, receipts, and contact info from the address book.

what does not work yet is in `docs/roadmap.md`, in the order it will be built. the roadmap does not pretend otherwise. a command that is declared but not built answers with `unsupported` and a sentence saying so.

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

## the docs

docs/architecture.md explains why it is split this way, including the session seam.

docs/bridge.md is what the bridge can and cannot do, read from its own api.

docs/sidecar.md is the sidecar's frames, its storage, and what is proven against what is only built.

docs/memory.md is where every memory boundary is and what would break it.

docs/ui-spec.md is the interface joney is being built against.
