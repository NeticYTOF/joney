# joney

a whatsapp client that lives in your terminal.

rust, ratatui for the screen, and a small local daemon that does the talking.

it talks to [go-whatsapp-web-multidevice](https://github.com/aldinokemal/go-whatsapp-web-multidevice)
(whatsmeow under it), which holds the actual whatsapp session. the one thing
joney fetches from whatsapp's servers itself is profile pictures, from the links
the bridge hands out.

## running it

start the bridge first, on the same machine or anywhere it can be reached:

```
docker run --rm -p 3000:3000 aldinokemal2104/go-whatsapp-web-multidevice:latest
```

then

```
cargo run --release
```

the first run writes a config next to your app data (on windows
`%APPDATA%\joney\config.toml`) with the bridge address in it. `joney doctor`
checks that the bridge answers before you sit in front of a blank screen.

## what works today

the frame, the chat list, one conversation, sending and receiving text, ticks,
typing, read receipts, reactions, edits, deletes, media download, pin, mute,
archive, and pairing by qr or by code.

what does not work yet is in `docs/roadmap.md`, in the order it will be built.
nothing there pretends to work: a command that cannot be done answers with
`unsupported` and a sentence saying so. none of it has met a real account yet.

## the shape

```
crates/joney-protocol   the contract between the daemon and the ui
crates/joney-bridge     the client for the whatsapp bridge (rest + websocket)
crates/joney-daemon     the store, the event stream, the local socket
crates/joney-tui        the terminal interface
crates/joney            the binary
```

docs/architecture.md explains why it is split this way.
docs/bridge.md is what the bridge can and cannot do, read from its own api.
docs/memory.md is where every memory boundary is and what would break it.
docs/ui-spec.md is the interface joney is being built against.
