//! A fake sidecar: the same frames, none of WhatsApp.
//!
//! It exists so the Rust half of the link can be tested without a phone, an
//! account or a network. It speaks exactly what `docs/sidecar.md` documents, so
//! if the real sidecar ever drifts from that document, these tests are what
//! notices.
//!
//! `-mode unpaired` (the default) refuses a chat list, the way a real unpaired
//! store does. `-mode paired` answers with two conversations. `-mode noise`
//! emits a frame the Rust side has never seen, to prove it says so.

use std::io::{self, BufRead, Write};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // The mode comes from the command line, or from the environment when a test
    // reaches the fake through a host that spawns it with no arguments.
    let mode = args
        .iter()
        .position(|a| a == "-mode")
        .and_then(|i| args.get(i + 1).cloned())
        .or_else(|| std::env::var("JONEY_FAKE_MODE").ok())
        .unwrap_or_else(|| "unpaired".into());
    let mut paired = mode == "paired";

    let out = io::stdout();
    let mut out = out.lock();
    let send = |out: &mut io::StdoutLock, line: String| {
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    };

    send(
        &mut out,
        format!(r#"{{"t":"ready","store":"fake","paired":{paired}}}"#),
    );
    if mode == "noise" {
        send(&mut out, r#"{"t":"something_new","value":1}"#.into());
    }
    if mode == "die" {
        // A sidecar that says it is ready and then exits: the host has to notice
        // the pipe is gone rather than wait on it forever.
        return;
    }

    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let frame: serde_json::Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                send(&mut out, format!(r#"{{"t":"error","what":"bad_frame","why":"{e}"}}"#));
                continue;
            }
        };
        match frame.get("t").and_then(|t| t.as_str()).unwrap_or("") {
            "pair_start" => {
                send(&mut out, r#"{"t":"qr","code":"2@FAKE-CODE-1234","timeout":60}"#.into());
            }
            "list_chats" => {
                if paired {
                    send(
                        &mut out,
                        r#"{"t":"chats","chats":[{"jid":"919999999999@s.whatsapp.net","name":"Aarav","unread":1,"last_ts":5},{"jid":"120363000000000000@g.us","name":"A group","unread":0,"last_ts":9}]}"#.into(),
                    );
                } else {
                    send(
                        &mut out,
                        r#"{"t":"unsupported","what":"list_chats","why":"this store is not paired, so there is no chat list to give"}"#.into(),
                    );
                }
            }
            "inject_message" => {
                send(
                    &mut out,
                    r#"{"t":"message","chat":"919999999999@s.whatsapp.net","id":"FAKE-3EB1","from":"919999999999@s.whatsapp.net","from_me":false,"text":"hello","ts":1700000000123,"push_name":"Aarav"}"#.into(),
                );
            }
            "inject_receipt" => {
                send(
                    &mut out,
                    r#"{"t":"receipt","chat":"919999999999@s.whatsapp.net","from":"919999999999@s.whatsapp.net","ids":["FAKE-3EB1"],"kind":"read","ts":1700000000456}"#.into(),
                );
            }
            "inject_media" => {
                send(
                    &mut out,
                    r#"{"t":"message","chat":"919999999999@s.whatsapp.net","id":"FAKE-3EB3","from":"919999999999@s.whatsapp.net","from_me":false,"text":"","ts":1700000000222}"#.into(),
                );
                send(
                    &mut out,
                    r#"{"t":"media","chat":"919999999999@s.whatsapp.net","id":"FAKE-3EB3","kind":"image","mime":"image/jpeg","caption":"look","size":1234,"ts":1700000000222}"#.into(),
                );
            }
            "download_media" => {
                let wanted = frame.get("id").and_then(|v| v.as_str()).unwrap_or("");
                send(
                    &mut out,
                    format!(
                        r#"{{"t":"media_file","chat":"919999999999@s.whatsapp.net","id":"{wanted}","path":"fake.jpg","size":1234}}"#
                    ),
                );
            }
            "state" => {
                send(
                    &mut out,
                    format!(
                        r#"{{"t":"state","connected":{paired},"logged_in":{paired},"me":"919999999999@s.whatsapp.net"}}"#
                    ),
                );
            }
            "send_text" => {
                let to = frame.get("to").and_then(|v| v.as_str()).unwrap_or("");
                let client_id = frame.get("client_id").and_then(|v| v.as_str()).unwrap_or("");
                if !paired {
                    send(
                        &mut out,
                        format!(
                            r#"{{"t":"error","what":"send_text","why":"this store is not paired, so there is nothing to send from","client_id":"{client_id}"}}"#
                        ),
                    );
                } else {
                    send(
                        &mut out,
                        format!(
                            r#"{{"t":"sent","client_id":"{client_id}","id":"FAKE-3EB0","jid":"{to}","ts":1700000000000}}"#
                        ),
                    );
                }
            }
            "send_media" => {
                let to = frame.get("to").and_then(|v| v.as_str()).unwrap_or("");
                let client_id = frame.get("client_id").and_then(|v| v.as_str()).unwrap_or("");
                let kind = frame.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                if !paired {
                    send(
                        &mut out,
                        format!(
                            r#"{{"t":"error","what":"send_media","why":"this store is not paired, so there is nothing to send from","client_id":"{client_id}"}}"#
                        ),
                    );
                } else if kind == "unknown" {
                    send(
                        &mut out,
                        format!(
                            r#"{{"t":"error","what":"send_media","why":"that kind of file is not sent by this sidecar: {kind}","client_id":"{client_id}"}}"#
                        ),
                    );
                } else {
                    send(
                        &mut out,
                        format!(
                            r#"{{"t":"sent","client_id":"{client_id}","id":"FAKE-MEDIA","jid":"{to}","ts":1700000000001}}"#
                        ),
                    );
                }
            }
            "logout" => {
                if paired {
                    paired = false;
                    send(&mut out, r#"{"t":"state","connected":false,"logged_in":false}"#.into());
                } else {
                    send(
                        &mut out,
                        r#"{"t":"unsupported","what":"logout","why":"this store is not paired"}"#.into(),
                    );
                }
            }
            "shutdown" => {
                send(&mut out, r#"{"t":"bye"}"#.into());
                return;
            }
            other => {
                send(
                    &mut out,
                    format!(r#"{{"t":"unsupported","what":"{other}","why":"the fake does not know that frame"}}"#),
                );
            }
        }
    }
}
