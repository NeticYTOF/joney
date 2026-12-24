# The sidecar

The sidecar is a small Go process that holds the WhatsApp session and nothing
else. It exists because the session has to live in a process that understands
WhatsApp, and because whatsmeow is Go.

It owns:

- the whatsmeow client,
- the device and its key store, in one SQLite file.

It does not own messages, chats, formatting, retries, media or the search
index. Those are the Rust backend's, and putting them here would make the
sidecar a second backend.

## The frames

Newline-delimited JSON. The backend writes requests on the sidecar's stdin; the
sidecar writes events on its stdout. Logs go to stderr, so stdout is frames
only.

Backend to sidecar:

```
{"t":"pair_start"}      start the QR flow
{"t":"list_chats"}      the conversations the session knows
{"t":"logout"}          unlink the device
{"t":"shutdown"}        exit
```

Sidecar to backend:

```
{"t":"ready","store":"...","paired":false,"me":""}
{"t":"qr","code":"2@...","timeout":60}
{"t":"pair","jid":"919...@s.whatsapp.net"}
{"t":"chats","chats":[{"jid":"...","name":"...","unread":0,"last_ts":0}]}
{"t":"state","connected":true,"logged_in":true}
{"t":"unsupported","what":"list_chats","why":"this store is not paired"}
{"t":"error","what":"connect","why":"..."}
{"t":"bye"}
```

`unsupported` and `error` always carry a sentence. An empty list is only ever
sent when the list really is empty, and `list_chats` says why instead of
returning one when it has nothing to give.

## Storage

One SQLite file: `<data>/session.db`, opened with `modernc.org/sqlite`, which
is pure Go. There is no C toolchain on the machine this was built on, and a
cgo dependency would make the sidecar a build problem on every machine after
it.

The data directory defaults to `%LOCALAPPDATA%\joney\session`, or
`$JONEY_HOME/session` when that is set. `-data` overrides both.

## What is proven, and what is not

Proven by running it, on this machine:

- the Go sidecar builds with no C toolchain,
- it opens the whatsmeow store and upgrades the schema,
- it connects to WhatsApp and receives a real QR code,
- the frame reaches Rust and the code is drawn.

Not proven, because it needs a phone:

- scanning the code, so no paired session exists yet,
- the chat list, which comes from the history sync WhatsApp pushes only after
  pairing. The code path is written and untested; `list_chats` refuses with a
  sentence rather than returning an empty list.

Not built yet:

- the socket transport. The sidecar speaks over stdio today, which is what the
  backend spawning it as a child gives for free. The spec says a local socket;
  that is a transport swap behind `joney_sidecar::Sidecar`, and it is the first
  thing the next session should pick up.
- sending anything. The sidecar has no send path at all yet. Messages still go
  through the GOWA bridge client until the sidecar grows one.

## Running the proof

```
cd sidecar
go build -o joney-sidecar.exe .

cargo run -p joney-sidecar --bin joney-sidecar-probe -- sidecar/joney-sidecar.exe
```

The probe prints the QR it received, then stops and says that a phone is the
next step. It never pairs an account and never writes to one.
