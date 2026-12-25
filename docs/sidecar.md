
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
{"t":"pair_start"}                              start the QR flow
{"t":"state"}                                   what the session is right now
{"t":"list_chats"}                              the conversations the session knows
{"t":"send_text","to":"<jid>","text":"...","client_id":"..."}
{"t":"send_media","to":"<jid>","path":"...","kind":"image","caption":"...","client_id":"..."}
{"t":"download_media","chat":"<jid>","id":"<id>"}
{"t":"media_tile","path":"...","cols":40,"rows":20}
{"t":"group_info","jid":"<jid>"}
{"t":"group_create","name":"...","participants":["<jid>"]}
{"t":"group_leave","jid":"<jid>"}
{"t":"privacy_get"}                             the account's privacy settings
{"t":"privacy_set","field":"last_seen","value":"contacts"}
{"t":"status_privacy"}                          who this account's statuses go to
{"t":"send_status","kind":"text","text":"...","background":"#rrggbb","client_id":"..."}
{"t":"channels"}                                the channels this account follows
{"t":"channel_info","id":"<jid>"}
{"t":"channel_messages","id":"<jid>","before":"<post id>","count":30}
{"t":"channel_follow","id":"<jid>","on":true}
{"t":"channel_mute","id":"<jid>","on":true}
{"t":"channel_create","name":"...","description":"..."}
{"t":"blocklist"}                               the numbers this account blocked
{"t":"block","jid":"<jid>","on":true}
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
{"t":"tile","path":"...","width":40,"height":20,"rgb":"<base64>"}
{"t":"group","jid":"...","subject":"...","participants":[{"jid":"...","admin":true}]}
{"t":"group_left","jid":"..."}
{"t":"privacy","privacy":{"last_seen":"contacts","profile_photo":"contacts","status":"contacts","read_receipts":"all","group_add":"contact_blacklist"}}
{"t":"status_privacy","status_rule":"blacklist","status_listed":3,"status_default":false}
{"t":"status_posted","client_id":"...","id":"3EB9...","jid":"status@broadcast","ts":1700000000000}
{"t":"channel","channel":{"jid":"...@newsletter","name":"...","description":"...","subscribers":4200,"verified":true,"invite":"AABBCC","muted":false}}
{"t":"channels","channels":[{"jid":"...@newsletter","name":"..."}]}
{"t":"channel_messages","id":"...@newsletter","posts":[{"id":"101","text":"hello","ts":1700000000000}]}
{"t":"channel_follow","id":"...@newsletter","on":true}
{"t":"channel_mute","id":"...@newsletter","on":true}
{"t":"blocklist","ids":["919...@s.whatsapp.net"]}
{"t":"unsupported","what":"list_chats","why":"this store is not paired"}
{"t":"error","what":"connect","why":"..."}
{"t":"bye"}
```

`unsupported` and `error` always carry a sentence. An empty list is only ever
sent when the list really is empty, and `list_chats` says why instead of
returning one when it has nothing to give.

Three rules the frames follow, learned the hard way:

- **An empty field is absent.** Go omits empty values, so `"on":false` never
  appears and a bare frame means off. The Rust side defaults every optional
  field for that reason; a decoder that treats absence as an error breaks on the
  first unfollow.
- **A missing fact is not a value.** `muted` is absent when the server sent no
  viewer metadata, because `false` there would be a claim about the account. The
  Rust side carries it as an `Option` all the way to the screen.
- **A batch is not a stream.** `channel_messages` answers with its posts inside
  the answer frame rather than as `message` frames: the request that asked for
  them holds the pipe, so frames it does not expect would be dropped.

`tile.rgb` is base64, because the sidecar is Go and Go marshals a `[]byte` that
way. The Rust decoder expects a base64 string, and the codec test asserts the
bytes the Go side actually emits. That mismatch once passed every unit test on
the Rust side while the real binary sent base64 and Rust expected an array of
numbers, so the test is written against the other side's output now.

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
  sentence rather than returning an empty list,
- every route added for channels, statuses, blocking, groups and privacy: they
  are built and their frames are asserted, but no real account has answered one.

Media in:

- a message that carries media is reported twice: the message itself, then a
  `media` frame describing the payload - kind, mime, caption, size. No bytes are
  fetched. The backend stores it `Remote`, which the UI draws as "tap to
  download".
- `download_media` asks for one message's bytes when someone asks. The sidecar
  downloads them, writes them to a file and answers with `media_file` and the
  path. **The bytes never cross the pipe.**
- `media_tile` decodes a file the sidecar already wrote into a grid at display
  size and answers a `tile`. The full image never exists in the backend's
  memory: the grid is the whole answer.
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
- the daemon does consume them: `session_link::run` reads the stream and stores
  what arrives, so with `[session] host = "sidecar"` the store and the UI are
  fed by whatsmeow rather than by the bridge's websocket.

Sending:

- the sidecar sends text (`send_text`) and files (`send_media`), and the frame
  carries the backend's `client_id` back on both `sent` and on a failure, so an
  optimistic row is never left ambiguous.
- the daemon routes a plain `send_text` through the session host, so with
  `[session] host = "sidecar"` the message really does leave through whatsmeow.
  A send with a reply or with mentions still goes to the bridge client, because
  the seam's shape is one text to one chat and the sidecar has not grown those
  yet. That is stated in the arm rather than hidden.
- a photo or video status goes through the same upload path as a file send, with
  `status@broadcast` as the address, so the two cannot disagree about what a
  photo is.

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
