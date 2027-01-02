# joney

a whatsapp client that lives in your terminal.

rust and ratatui for the screen, and a small local daemon that does the talking. the daemon
reaches whatsapp through one of two hosts, picked in the config: the
[go-whatsapp-web-multidevice](https://github.com/aldinokemal/go-whatsapp-web-multidevice) bridge
over http, or joney's own go sidecar, whatsmeow under it, over a named pipe. the session lives in
that host either way, and joney never talks to whatsapp's servers itself.

the screen is only a frame over the daemon. close the terminal and the store, the socket and the
session keep their state; open it again and you are where you were.

## running it

with the bridge, on this machine or anywhere it can be reached:

```
docker run --rm -p 3000:3000 aldinokemal2104/go-whatsapp-web-multidevice:latest
```

then

```
cargo run --release
```

the first run writes a config next to your app data (on windows `%APPDATA%\joney\config.toml`)
with the bridge address in it. `joney doctor` asks the host what it can do before you sit in front
of a blank screen.

with the sidecar instead, build it once and point the config at it:

```
cd sidecar && go build -o joney-sidecar.exe .
```

```toml
[session]
host = "sidecar"
sidecar_path = 'C:\path\to\joney-sidecar.exe'
```

the sidecar holds its own whatsmeow session and its own sqlite store, so there is nothing else to
run. the first launch shows a qr; one scan pairs it, and the session survives a restart. `joney
doctor` then prints `session sidecar` and what the device is doing.

## what works

the frame, the chat list, one conversation, text in and out with ticks, read receipts, and media
coming down. pairing by qr, over either host.

the sidecar adds pairing over the pipe, the history sync streamed into the store one conversation
at a time, the address book as contacts, and media in both directions.

not all of it. some commands answer `unsupported` with a sentence saying so rather than doing
nothing and looking fine, and `docs/coverage.md` is the table of which is which.

## rough edges

named because they are real, not because they are fun to admit:

the timestamps. whatsapp's history sync carries seconds and the wire carries milliseconds, and the
sidecar passed the first straight into the second. the first time anyone paired a phone, every
conversation would have been dated 1970 and sorted under the newest message. found by reading the
go side, fixed on january 2nd, not compiled yet.

pairing and the history sync have never met a real account. the code paths are written and read;
no phone has scanned a code through them.

the sidecar is killed on the way out before it can say goodbye to whatsapp, so the session sits on
their side until the next start. the graceful path exists in `shutdown` and nothing on the drop
path calls it.

the frame table in `docs/sidecar.md` lists six of the eight requests the sidecar answers.
`send_media` and `download_media` are described further down that file but missing from the table.

the newest changes on this branch have not been compiled. the build gate runs at 04:00 on january
3rd, and until it passes, take everything above as read rather than run.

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

`docs/architecture.md` explains why it is split this way, including the session seam.

`docs/bridge.md` is what the bridge can and cannot do, read from its own api.

`docs/sidecar.md` is the sidecar's frames, its storage, and what is proven against what is only
built.

`docs/memory.md` is where every memory boundary is and what would break it.

`docs/coverage.md` is the command table: what answers, what refuses, and why.

`docs/command-roadmap.md` is the rest, in the order it will be built.

`docs/ui-spec.md` is the interface joney is being built against.
