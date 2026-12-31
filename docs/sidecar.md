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

Newline-delimited JSON: one object per line, encoded with Go's `json.Encoder`,
read on the Rust side a line at a time. By default the backend writes requests on
the sidecar's stdin and the sidecar writes events on its stdout; with `-socket
<path>` the same frames cross a named pipe instead, and stdin and stdout are free.
Logs go to stderr in both modes, so a frame stream is never polluted by them.

Backend to sidecar:

```
{"t":"pair_start"}                              start the QR flow
{"t":"state"}                                   what the session is right now
{"t":"list_chats"}                              the conversations the session knows
{"t":"send_text","to":"<jid>","text":"...","client_id":"..."}
{"t":"logout"}                                  unlink the device
{"t":"shutdown"}                                exit
```

Sidecar to backend:

```
{"t":"ready","store":"...","paired":false,"me":""}
{"t":"qr","code":"2@...","timeout":60}
{"t":"pair","jid":"919...@s.whatsapp.net"}
{"t":"chats","chats":[{"jid":"...","name":"...","unread":0,"last_ts":0}]}
{"t":"state","connected":true,"logged_in":true,"me":"919...@s.whatsapp.net"}
{"t":"sent","client_id":"...","id":"3EB0...","jid":"...","ts":1700000000000}
{"t":"message","chat":"...","id":"3EB1...","from":"...","from_me":false,"text":"hello","ts":1700000000123,"push_name":"Aarav"}
{"t":"receipt","chat":"...","from":"...","ids":["3EB1..."],"kind":"read","ts":1700000000456}
{"t":"conversation","chat":"...","name":"A group","unread":2,"ts":1700000000000}
{"t":"history_message","chat":"...","id":"3EB2...","from":"...","from_me":false,"text":"old","ts":1699999999000}
{"t":"contact","jid":"...","name":"Aarav Singh"}
{"t":"media","chat":"...","id":"3EB3...","kind":"image","mime":"image/jpeg","caption":"look","size":1234,"ts":1700000000222}
{"t":"media_file","chat":"...","id":"3EB3...","path":"...\\joney-3EB3","size":1234}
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

Media in:

- a message that carries media is reported twice: the message itself, then a
  `media` frame describing the payload - kind, mime, caption, size. No bytes are
  fetched. The backend stores it `Remote`, which the UI draws as "tap to
  download".
- `download_media` asks for one message's bytes when someone asks. The sidecar
  downloads them, writes them to a file and answers with `media_file` and the
  path. **The bytes never cross the pipe.**
- the sidecar keeps the protos of the last 64 media messages so a download can
  happen later; past that it says so rather than failing silently. That bounded
  map is the only thing it holds besides the session, and it is dropped on exit.

History sync:

- when WhatsApp pushes a history sync after pairing, the sidecar streams it: one
  `conversation` frame per conversation, then that conversation's messages as
  `history_message` frames, oldest first. It never holds the whole sync in
  memory: one conversation's slice is the most that is resident, and each
  message leaves as soon as it is read.
- the backend stores the conversations and the messages, so a sidecar session
  has a real chat list with something behind it.

Incoming messages:

- the sidecar reports every incoming message as a `message` frame: chat, id,
  sender, whether it is ours, the text, the timestamp and the push name. It
  stores nothing and formats nothing; that is the backend's job.
- the daemon does not consume those frames yet. Nothing reads the sidecar's
  stream today: the bridge's websocket still drives the UI. Consuming them is
  the next change, and it is the one that makes the sidecar the only session
  host rather than a second one.

Sending:

- the sidecar sends text messages (`send_text`), and the frame carries the
  backend's `client_id` back on both `sent` and on a failure, so an optimistic
  row is never left ambiguous. Tested against the fake sidecar in both states: a
  paired store returns the message id, an unpaired one refuses with its reason.
- the daemon routes a plain `send_text` through the session host, so with
  `[session] host = "sidecar"` the message really does leave through whatsmeow.
  A send with a reply or with mentions still goes to the bridge client, because
  the seam's shape is one text to one chat and the sidecar has not grown those
  yet. That is stated in the arm rather than hidden.

The transport:

- stdio is the default, and what a spawned child gives for free.
- a named pipe is the spec's transport on Windows, and it works: `-socket <name>`
  on the sidecar (go-winio), `Transport::Pipe` on the Rust side, and
  `joney-sidecar-probe --pipe <name>` proves it. A probe run over
  `joney-probe-7` printed a real 277-character QR from WhatsApp, so the frames
  really do travel down the pipe rather than through the process's stdout.
- Unix sockets are not built. `listenPipe` on a non-Windows build refuses with a
  sentence rather than pretending.

## Running the proof

```
cd sidecar
go build -o joney-sidecar.exe .

cargo run -p joney-sidecar --bin joney-sidecar-probe -- sidecar/joney-sidecar.exe
```

The probe prints the QR it received, then stops and says that a phone is the
next step. It never pairs an account and never writes to one.
