# What is proven, and against what

Three tiers. A row in `docs/whatsapp-web-coverage.md` that says **built** is in tier 1; tiers 2 and 3
are what it has not met yet.

## Tier 1 - the fake bridge, in the gate

Every `built` row's test runs in `full` (`scripts/gate.py`). On 2 January the gate compiled the whole
tree for the first time and ran **299 tests, 0 failed, 1 ignored** at 05:16:50, and again green at
05:29:43 after the socket fix. The ignored one was `a_read_error_is_not_silent`; it has since been
fixed, run and un-ignored.

What tier 1 proves: the daemon sends the request the client says it sends, reads the answer the client
says it reads, and the reply and event shapes are the ones the interface is written against. What it
cannot prove: that the fake's idea of the bridge is the bridge's idea. The fake was written from the
same documents as the client, so a misreading is a misreading in both.

## Tier 2 - the real bridge, unpaired, on this machine

`\.bridge\gowa.exe` (v10.9.0) runs without a phone: `APP_HOST=127.0.0.1` is required, because it
refuses to start on `0.0.0.0` without basic auth. No account is linked, so nothing here can touch
anybody's WhatsApp.

**Proven on 2 January, by driving the daemon against it:**

| what | command | what came back |
| --- | --- | --- |
| the bridge is reachable and says what it is | `doctor`, link | `bridge ok v10.9.0 (base path "")`; log `bridge socket connected device=joney` |
| what the bridge can do | `GET /app/info` | 40 capability flags, `version v10.9.0`, `max_file_size`, `ws_events`, `login_code_body` |
| device slots | `account_list` | the slot the daemon made, `state: disconnected` |
| metrics, and the half a bridge does not serve | `diagnostics` | real counters (`devices`, `system`, `go_version`, `uptime_seconds`) with `metrics: null` and `missing: ["metrics"]` - the command says which half it has |
| a send with no account | `send_text` | `SendQueued`, then `SendResult { ok: false, error: "this account is not linked or not connected: WhatsApp client is not initialized" }` - the bridge's own words, carried to the interface |

**Broken, and this is the finding of the tier: pairing does not work against a real bridge.**
`account_login_qr` answers `{"code":"bridge_error","message":"the bridge answered 404: Not Found"}`,
although the daemon lists a device named `joney` and opens its socket for it. Two facts from the Go
source and a direct probe:

- `POST /devices` on this bridge does **not** honour the name in the body: posting `{"name":"probe"}`
  returns `{"id":"5f8f84a2-94be-4dff-81d5-a75457764c71","display_name":""}`. The id is the bridge's,
  not the caller's.
- `GET /devices/{id}/login` answers **404** when the usecase cannot find the device, and the handler
  is a thin pass-through to it (`ui/rest/device.go`, `LoginDevice`).

So the daemon's `client.device_add("joney")` (`link.rs:167`) is asking for a device id the bridge will
not give it, and the login then looks for a device the bridge does not have. The next step is to read
the bridge's `AddDevice` usecase and use the id it returns, then ask for the login on that id - and to
prove it by getting a `qr_link` back without scanning anything. **This is provable without his phone
and has not been done yet.**

## Tier 3 - needs his phone

Everything that needs a real chat: send and receive, media down and up, receipts and presence,
groups and their settings, channels, status, calls. Also the `--yes` half of `scripts/smoke.py`, which
sends one real message and leaves a real schedule behind if it is not cancelled.

That is a morning thing, with him, not a 5am thing.

## How to run tier 2 again

    $env:APP_HOST = "127.0.0.1"; $env:APP_PORT = "3000"
    .\.bridge\gowa.exe rest          # in a scratch directory; it writes storages/ there
    $env:JONEY_HOME = <a scratch home>
    .\target\debug\joney.exe daemon  # in another window
    .\target\debug\joney.exe doctor
    # then drive the pipe: subscribe, account_list, account_login_qr, diagnostics, send_text

Stop both afterwards. Nothing in this tier links an account, so nothing in it can send a message.
