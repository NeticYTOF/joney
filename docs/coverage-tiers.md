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

**The device-admin routes, driven against the real bridge on 2 January** (no session needed for any
of them):

| what | command | what the real bridge answered |
| --- | --- | --- |
| one device slot | `device_get` | `{id, state, created_at}` with `display_name`, `jid` and `phone_number` as `null` until linked |
| its webhook config | `device_webhook` | `{url, events, secret_set, headers_set, insecure_skip_verify}` - the bridge's names are `webhook_*`; the daemon's reply renames them |
| its proxy | `device_proxy` | `{device_id, proxy_url, effective_proxy_url, reconnected}` |
| its passkey | `device_passkey` | `{status: "none", challenge: null, code: "", skip_handoff_ux: false}` |
| setting a proxy | `device_proxy_set` | the same row with `effective_proxy_url` set, `reconnected: false` |
| checking a dead proxy | `device_proxy_check` | `{reachable: false, error: "connection failed", latency_ms: 1, status_code: null}` |
| a webhook patch | `device_webhook_patch` | **`webhook_events` is one comma-separated string, not a list.** A list gets a bare 400 "Invalid request body" - the field is a `*string` and the forwarder splits it on commas. The daemon joins a list now, and the test asserts the string that reaches the bridge |
| a passkey assertion that is not one | `device_passkey_response` | the bridge's own validation, carried through: `400 id: cannot be blank; type: cannot be blank` |
| reconnecting an unlinked slot | `account_reconnect` | `not_paired`: "this account is not linked or not connected: WhatsApp is not logged in" - the right code, in the bridge's words |
| logging out an unlinked slot | `account_logout` | `the bridge answered 404: Not Found`, which is the bridge's "nothing to log out" and reads like a broken route. A message worth fixing |

**Fixed, and this is the finding of the tier: the daemon asked the bridge to pair a device called
`""`.** `account_login_qr` answered `{"code":"bridge_error","message":"the bridge answered 404: Not
Found"}`, although the daemon listed a device named `joney` and opened its socket for it. The device id
came from `config.bridge.device_id`, which is empty by default, while the link creates its slot under a
name of its own (`link.rs`) - so the request was `GET /devices//login`, and the bridge answered 404,
which read as a broken bridge rather than as a request for the wrong slot.

The host now asks the bridge for its list when the config names no device, and pairs through the slot
the daemon actually speaks for (`host.rs`, `pair_start`; `joney_bridge::DEFAULT_DEVICE` is the one name
the link creates). Proven against gowa v10.9.0 with no phone linked:

    account_login_qr -> {"ok": true, "result": {"expires_in": 30, "kind": "qr", "png": [137, 80, 78, 71, ...]}}

A real PNG, fetched from the bridge's own `qr_link` (`http://127.0.0.1:3000/statics/qrcode/scan-qr-...png`).
**Pairing works; only scanning the code needs his phone.**

Two wrong reads on the way, kept because together they cost the hour: first I posted `{"name":"probe"}`
to `POST /devices`, got a UUID back and concluded the bridge ignores the caller's id - the field is
`device_id`, and `name` is not a field at all; then I concluded the bridge refuses to pair a placeholder
device. Both times the daemon was asking for a slot that was not the one it was using. A field-name
diff is not evidence, and a refusal is not a diagnosis until the request is read.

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
    # then drive the pipe: subscribe, account_list, account_login_qr (a QR comes back), diagnostics,
    # and a send_text (refused, with the bridge's own words)

Stop both afterwards. Nothing in this tier links an account, so nothing in it can send a message.
