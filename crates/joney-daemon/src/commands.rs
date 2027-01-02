//! What the daemon does when the UI asks for something.
//!
//! Every arm answers within the spec's 50 ms budget: store reads are direct, and
//! anything that needs the network is either a small call the user is waiting on
//! (a send) or is spawned and reported through events. Nothing here blocks the
//! socket loop.
//!
//! An arm that is not built answers [`ErrorCode::Unsupported`] with a sentence
//! naming what is missing. That is deliberate: a UI that silently gets nothing
//! back cannot tell a slow bridge from an unimplemented feature.

use std::sync::Arc;

use joney_protocol::{
    AccountState, ChatKind, ChatList, Command, Contact, DaemonStatus, Diagnostics, ErrorCode, Event,
    GroupInfo, GroupParticipant, MediaState, MediaWant, Message, MessagePage, NoticeLevel, Pairing,
    Reply, Timestamp,
};

use joney_bridge::models::GroupAction;

use crate::history;
use crate::link;
use crate::state::{Daemon, now_ms};

/// What calls would actually cost. Kept as one string so every place that
/// declares them says the same thing, and so the claim is reviewable in one spot.
const CALLS_NOT_BUILT: &str = "calls are declared and not built. A real call needs WhatsApp's call signalling and an SRTP/DTLS media path, neither of which any library in this stack implements; whatsmeow parses incoming call events and can reject, and that is all. Weeks to months for 1:1 audio, with real risk to the account. The bridge does serve `/call/*` - start, answer, reject, hangup, media, recording, status, logs - when it was built with VoIP on, which is what `app/info` reports as `voip`; this refusal is about this side having no call plumbing, not about the bridge lacking the routes.";

/// Answer one command.
pub async fn handle(daemon: Arc<Daemon>, id: String, command: Command) -> Reply {
    match command {
        Command::Subscribe => Reply::ok_empty(id),

        // The reply goes first and the process ends just after it. There is no graceful path to
        // join yet - the accept loop is `serve`, which never returns - so the store is left in WAL
        // mode for the next open to recover and the lock is released by the operating system. What
        // matters is that the client that asked hears that it worked, rather than a socket closing
        // under it and looking like a crash.
        Command::Shutdown => {
            tokio::spawn(async {
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                std::process::exit(0);
            });
            Reply::ok_empty(id)
        }

        Command::Hello { protocol } => Reply::ok(
            id,
            serde_json::json!({
                "protocol": joney_protocol::PROTOCOL_VERSION,
                "daemon": env!("CARGO_PKG_VERSION"),
                "compatible": protocol == joney_protocol::PROTOCOL_VERSION,
            }),
        ),

        // -- reading ----------------------------------------------------
        Command::ChatsList { archived } => match daemon.store.chats(archived) {
            Ok(chats) => {
                // A list that has never been filled is worth one background
                // refresh; a list that has is not refetched behind the user's
                // back, because that is a poll in all but name.
                if chats.is_empty() {
                    let d = daemon.clone();
                    tokio::spawn(async move {
                        // The store is the answer either way, but a list that did not pick up what the
                        // phone has should not arrive looking freshly synced.
                        if let Err(err) = link::refresh_chats(&d).await {
                            tracing::warn!(error = %err, "the chat list could not be refreshed from the phone");
                        }
                    });
                }
                Reply::ok(id, ChatList { chats })
            }
            Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't read that from joney's own copy · {e} · restarting joney may clear it")),
        },

        Command::ChatGet { chat_jid } => match daemon.store.chat(&chat_jid) {
            Ok(Some(chat)) => Reply::ok(id, chat),
            Ok(None) => Reply::err(id, ErrorCode::NotFound, "no such chat here · it may have been deleted on the phone"),
            Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't read that from joney's own copy · {e} · restarting joney may clear it")),
        },

        Command::LoadMessages {
            chat_jid,
            before,
            limit,
        } => {
            // A chat that was never named reads back as an empty thread, which looks exactly like a
            // chat with nothing in it. The same rule as a send: there has to be an address.
            if let Err(why) = target_for(&chat_jid) {
                return Reply::err(id, ErrorCode::BadRequest, why);
            }
            let limit = limit.clamp(1, 500);
            let (mut messages, mut has_more) = match daemon.store.messages(&chat_jid, before.as_deref(), limit)
            {
                Ok(v) => v,
                Err(e) => return Reply::err(id, ErrorCode::Store, format!("couldn't read that from joney's own copy · {e} · restarting joney may clear it")),
            };
            // One message is how the list asks for a preview, and it must never
            // touch the network: the row may be one nobody looks at.
            if limit == 1 && !messages.is_empty() {
                return Reply::ok(id, MessagePage { chat_jid: chat_jid.clone(), messages, has_more, from_store: true });
            }

            // Scrolled past what is here. The bridge may have more, and the
            // person is looking at the place where it goes.
            if before.is_some() && !has_more && !daemon.exhausted(&chat_jid) {
                let missing = limit - messages.len() as u32;
                let fetched = history::older(&daemon, &chat_jid, missing).await;
                if let Err(err) = &fetched {
                    tracing::warn!(error = %err, chat = %chat_jid, "could not fetch older messages");
                }
                if fetched.is_ok_and(|n| n > 0)
                    && let Ok(page) = daemon.store.messages(&chat_jid, before.as_deref(), limit)
                {
                    (messages, has_more) = page;
                }
            }

            // First look at a chat since the line came up, with less than a page
            // to show: get the rest in the background and say when it lands. The
            // reply stays instant.
            if before.is_none() && (messages.len() as u32) < limit && daemon.first_open(&chat_jid) {
                let d = daemon.clone();
                let jid = chat_jid.clone();
                tokio::spawn(async move {
                    if let Err(err) = history::open(&d, &jid, limit).await {
                        tracing::warn!(error = %err, chat = %jid, "could not fetch messages");
                        d.not_opened(&jid);
                        d.emit(Event::Notice {
                            level: joney_protocol::NoticeLevel::Error,
                            text: format!("couldn't load messages · {err} · the phone may be offline; try again"),
                        });
                    }
                });
            }

            let has_more = has_more || (!messages.is_empty() && !daemon.exhausted(&chat_jid));
            Reply::ok(id, MessagePage { chat_jid: chat_jid.clone(), messages, has_more, from_store: true })
        }

        Command::LoadOlder { chat_jid, count } => {
            tokio::spawn(history::ask_phone(daemon.clone(), chat_jid, count.clamp(1, 500)));
            Reply::ok_empty(id)
        }

        Command::LoadAround { chat_jid, ts, limit } => {
            // a few pages back at most: a jump to three years ago is the phone's
            // business, and shows the oldest there is
            for _ in 0..10 {
                let here = daemon.store.span(&chat_jid).ok().flatten();
                if here.is_some_and(|(oldest, _)| oldest <= ts)
                    || daemon.exhausted(&chat_jid)
                    || !history::older(&daemon, &chat_jid, 100).await.is_ok_and(|n| n > 0)
                {
                    break;
                }
            }
            match daemon.store.around(&chat_jid, ts, limit) {
                Ok((messages, more)) => {
                    let has_more = more || (!messages.is_empty() && !daemon.exhausted(&chat_jid));
                    Reply::ok(id, MessagePage { chat_jid: chat_jid.clone(), messages, has_more, from_store: true })
                }
                Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't read that from joney's own copy · {e} · restarting joney may clear it")),
            }
        }

        // -- sending ----------------------------------------------------
        Command::SendText {
            chat_jid,
            text,
            reply_to,
            mentions,
            client_id,
        } => {
            // The sidecar path below suffixes the address itself and the bridge path uses the
            // checked target, so the refusal belongs here, before either has run.
            if let Err(why) = target_for(&chat_jid) {
                return Reply::err(id, ErrorCode::BadRequest, why);
            }
            let ts = now_ms();
            let mut optimistic = Message::new(client_id.clone(), chat_jid.clone(), ts);
            optimistic.from_me = true;
            optimistic.text = Some(text.clone());
            optimistic.reply_to = reply_to.clone();
            optimistic.ack = joney_protocol::Ack::Pending;
            if let Err(err) = daemon.store.upsert_message(&optimistic) {
                // The screen is told the send is queued either way; the store is
                // what the next start reads, so a queued message that did not store
                // is worth a line rather than silence.
                tracing::warn!(error = %err, client_id = %client_id, "a queued message could not be stored");
            }
            daemon.emit(Event::SendQueued {
                client_id: client_id.clone(),
                chat_jid: chat_jid.clone(),
            });

            // A plain text goes through whichever host holds the session. A
            // reply or mentions need the bridge's richer call, so those keep
            // using the client directly until the sidecar grows them.
            let result = if reply_to.is_none() && mentions.is_empty() {
                daemon
                    .session
                    .send_text(&chat_jid, &text, &client_id)
                    .await
                    .map(|sent| SentId { id: sent.id })
                    .map_err(|e| e.to_string())
            } else {
                let client = daemon.bridge_client();
                let target = match target_for(&chat_jid) {
                    Ok(target) => target,
                    Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
                };
                from_bridge_send(
                    client
                        .send_text(&target, &text, reply_to.as_deref(), mentions, None, None)
                        .await,
                )
            };

            finish_send(&daemon, &client_id, &chat_jid, result, |sent, ts| {
                let mut m = Message::new(sent.id.clone(), chat_jid.clone(), ts);
                m.from_me = true;
                m.text = Some(text.clone());
                m.reply_to = reply_to.clone();
                m.ack = joney_protocol::Ack::Sent;
                m
            });
            Reply::ok_empty(id)
        }

        Command::SendMedia {
            chat_jid,
            path,
            kind,
            caption,
            reply_to,
            voice_note,
            view_once,
            client_id,
        } => {
            // A sidecar session hands the path on without opening it, so the check belongs here
            // rather than only where the file is read.
            if path.trim().is_empty() {
                return Reply::err(
                    id,
                    ErrorCode::BadRequest,
                    String::from("no file was named: give the path of a file that exists"),
                );
            }
            // The sidecar path below sends straight from the address it is handed, so the chat is
            // checked here as well as at the bridge target further down.
            if let Err(why) = target_for(&chat_jid) {
                return Reply::err(id, ErrorCode::BadRequest, why);
            }
            // A sidecar session sends the file itself. A reply or a view-once
            // message still needs the bridge's richer call, so those fall through
            // to the path below.
            if daemon.session.name() == "sidecar" && reply_to.is_none() && !view_once {
                // A voice note is a kind rather than a flag, and the sidecar reads it from the
                // kind string (`sidecar/session.go`: `case "audio", "voice"`, and `PTT` is set
                // from it). The bridge path below already did this; without it here, a voice note
                // went out as an ordinary audio file on the path that carries most files - the
                // same action through two doors, one of them not knowing what it was sending.
                let kind = if voice_note { joney_protocol::MediaKind::Voice } else { kind };
                let kind_str = serde_json::to_value(kind)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_else(|| "document".into());
                daemon.emit(Event::SendQueued {
                    client_id: client_id.clone(),
                    chat_jid: chat_jid.clone(),
                });
                let result = daemon
                    .session
                    .send_media(
                        &chat_jid,
                        &path,
                        &kind_str,
                        caption.as_deref().unwrap_or(""),
                        &client_id,
                    )
                    .await
                    .map(|sent| SentId { id: sent.id })
                    .map_err(|e| e.to_string());
                let filename = std::path::Path::new(&path)
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_else(|| "file".into());
                let cap = caption.clone();
                let row_jid = chat_jid.clone();
                finish_send(&daemon, &client_id, &chat_jid, result, move |sent, ts| {
                    sent_media_row(
                        &sent.id,
                        ts,
                        kind,
                        &row_jid,
                        cap.as_deref(),
                        &filename,
                        &path,
                        reply_to.as_deref(),
                    )
                });
                return Reply::ok_empty(id);
            }

            let bytes = match tokio::fs::read(&path).await {
                Ok(b) => b,
                Err(e) => {
                    return Reply::err(
                        id,
                        ErrorCode::BadRequest,
                        format!("couldn't read {path}: {e}"),
                    );
                }
            };
            let filename = std::path::Path::new(&path)
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into());
            let kind = if voice_note { joney_protocol::MediaKind::Voice } else { kind };
            daemon.emit(Event::SendQueued {
                client_id: client_id.clone(),
                chat_jid: chat_jid.clone(),
            });
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            let result = client
                .send_media(
                    &target,
                    joney_bridge::Upload {
                        kind,
                        bytes,
                        filename: &filename,
                        caption: caption.as_deref(),
                        reply_to: reply_to.as_deref(),
                        view_once,
                    },
                )
                .await;
            let cap = caption.clone();
            let fname = filename.clone();
            let row_jid = chat_jid.clone();
            finish_send(&daemon, &client_id, &chat_jid, from_bridge_send(result), move |sent, ts| {
                let mut m = Message::new(sent.id.clone(), row_jid.clone(), ts);
                m.from_me = true;
                m.text = cap.clone();
                m.reply_to = reply_to.clone();
                m.kind = match kind {
                    joney_protocol::MediaKind::Image => joney_protocol::MessageKind::Image,
                    joney_protocol::MediaKind::Video => joney_protocol::MessageKind::Video,
                    joney_protocol::MediaKind::Gif => joney_protocol::MessageKind::Gif,
                    joney_protocol::MediaKind::Audio => joney_protocol::MessageKind::Audio,
                    joney_protocol::MediaKind::Voice => joney_protocol::MessageKind::Voice,
                    joney_protocol::MediaKind::Sticker => joney_protocol::MessageKind::Sticker,
                    joney_protocol::MediaKind::Document => joney_protocol::MessageKind::Document,
                };
                m.media = Some(joney_protocol::Media {
                    kind,
                    filename: Some(fname),
                    state: MediaState::Ready,
                    local_path: Some(path.clone()),
                    ..Default::default()
                });
                m
            });
            Reply::ok_empty(id)
        }

        Command::React {
            chat_jid,
            message_id,
            emoji,
        } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            match client.message_react(&message_id, &target, &emoji).await {
                Ok(()) => {
                    // Reflect it locally at once; the bridge's own event will
                    // arrive later and overwrite the same row.
                    let me = daemon.me().map(|a| a.jid).unwrap_or_default();
                    if let Err(err) = daemon
                        .store
                        .set_reaction(&message_id, &me, "you", &emoji, now_ms()) {
                        tracing::warn!(error = %err, "a reaction could not be stored");
                        // The copy is behind the phone now; the reconciling pass re-reads this chat.
                        daemon.mark_refetch(&chat_jid);
                        daemon.emit(Event::Notice {
                            level: NoticeLevel::Warn,
                            text: "your reaction reached your phone but could not be saved here · it will be gone from this window after a refresh".into(),
                        });
                    }
                    if let Ok(reactions) = daemon.store.reactions(&message_id) {
                        daemon.emit(Event::ReactionChanged {
                            message_id,
                            chat_jid,
                            reactions,
                        });
                    }
                    Reply::ok_empty(id)
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::Unreact {
            chat_jid,
            message_id,
        } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            match client.message_react(&message_id, &target, "").await {
                Ok(()) => {
                    let me = daemon.me().map(|a| a.jid).unwrap_or_default();
                    if let Err(err) = daemon
                        .store
                        .set_reaction(&message_id, &me, "you", "", now_ms()) {
                        tracing::warn!(error = %err, "a reaction could not be stored");
                        // The copy is behind the phone now; the reconciling pass re-reads this chat.
                        daemon.mark_refetch(&chat_jid);
                        daemon.emit(Event::Notice {
                            level: NoticeLevel::Warn,
                            text: "your reaction reached your phone but could not be saved here · it will be gone from this window after a refresh".into(),
                        });
                    }
                    if let Ok(reactions) = daemon.store.reactions(&message_id) {
                        daemon.emit(Event::ReactionChanged {
                            message_id,
                            chat_jid,
                            reactions,
                        });
                    }
                    Reply::ok_empty(id)
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::Edit {
            chat_jid,
            message_id,
            text,
        } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            // WhatsApp ignores a plain edit of a caption
            let captioned = match daemon.store.message(&message_id).ok().flatten().map(|m| m.kind) {
                Some(joney_protocol::MessageKind::Image) => Some("image"),
                Some(joney_protocol::MessageKind::Document) => Some("document"),
                _ => None,
            };
            match client.message_edit(&message_id, &target, &text, captioned).await {
                Ok(()) => {
                    let at = now_ms();
                    if let Err(err) = daemon.store.edit_text(&message_id, &text, at) {
                        tracing::warn!(error = %err, "an edit could not be stored");
                        // The copy is behind the phone now; the reconciling pass re-reads this chat.
                        daemon.mark_refetch(&chat_jid);
                        daemon.emit(Event::Notice {
                            level: NoticeLevel::Warn,
                            text: "the edit reached your phone but this copy still has the old text · it will read unedited here until joney restarts".into(),
                        });
                    }
                    daemon.emit(Event::MessageEdit {
                        id: message_id,
                        chat_jid,
                        text,
                        edited_at: at,
                    });
                    Reply::ok_empty(id)
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::Revoke {
            chat_jid,
            message_id,
        } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            match client.message_revoke(&message_id, &target).await {
                Ok(()) => {
                    if let Err(err) = daemon.store.mark_revoked(&message_id) {
                        // The phone has it revoked; the store did not hear that, so a refetch would put the text
                        // back. Said, not pretended - and said to the screen, not only to the log, because the
                        // screen is showing a deleted message that is still here.
                        tracing::warn!(error = %err, message = %message_id, "the revoked mark could not be stored");
                        // The copy is behind the phone now; the reconciling pass re-reads this chat.
                        daemon.mark_refetch(&chat_jid);
                        daemon.emit(Event::Notice {
                            level: NoticeLevel::Warn,
                            text: "the message was deleted on your phone but this copy still has it · it will go when joney next reads the chat".into(),
                        });
                    }
                    daemon.emit(Event::MessageRevoked {
                        id: message_id,
                        chat_jid,
                    });
                    Reply::ok_empty(id)
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::DeleteLocal {
            chat_jid,
            message_id,
        } => {
            // "Delete for me" is local by definition, but the bridge keeps the
            // row too; telling it keeps a later refetch from bringing it back.
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            if let Err(err) = client.message_delete(&message_id, &target).await {
                // The local row goes either way, because that is what was asked for.
                // What a refused bridge means is that the next refetch can bring the
                // message back, and a message coming back after it was deleted looks
                // like the delete did nothing - so it is said now, while it is true.
                tracing::warn!(error = %err, message = %message_id, "the bridge would not forget this message; a refetch may bring it back");
                daemon.emit(Event::Notice {
                    level: joney_protocol::NoticeLevel::Warn,
                    text: String::from(
                        "deleted here, but the bridge would not forget it · it may come back on the next refresh",
                    ),
                });
            }
            match daemon.store.delete_message(&message_id) {
                Ok(()) => {
                    daemon.emit(Event::MessageDeleted {
                        id: message_id,
                        chat_jid,
                    });
                    Reply::ok_empty(id)
                }
                Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't save that to joney's own copy · {e} · restarting joney may clear it")),
            }
        }

        Command::ScheduleSend { chat_jid, text, at, timezone, reply_to, mentions } => {
            // Not in the transcript until it fires: the bridge keeps the schedule, and what comes
            // back is a schedule id rather than a message.
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            let stamp = chrono::DateTime::from_timestamp_millis(at)
                .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
            let Some(stamp) = stamp else {
                return Reply::err(id, ErrorCode::BadRequest, String::from("that is not a time joney can read · give a date and time, and one still to come"));
            };
            match client
                .send_text(&target, &text, reply_to.as_deref(), mentions, None, Some((&stamp, &timezone)))
                .await
            {
                Ok(sent) => {
                    // Something is now pending, so the watcher has work to do. It stops itself when
                    // the list comes back with nothing pending.
                    watch_schedules(&daemon);
                    Reply::ok(
                        id,
                        joney_protocol::ScheduleSent {
                            schedule_id: sent.schedule_id,
                            scheduled_at: sent.scheduled_at,
                            next_run_at: sent.next_run_at,
                            at,
                        },
                    )
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::SendLink { chat_jid, url, caption } => {
            // A link message with no link in it is a message with nothing in it. The bridge takes
            // whatever it is handed, so the refusal belongs here rather than at the other end.
            if url.trim().is_empty() {
                return Reply::err(
                    id,
                    ErrorCode::BadRequest,
                    String::from("no link was named: a link message needs the address to send"),
                );
            }
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            let client_id = format!("link-{}", now_ms());
            let result = client.send_link(&target, &url, &caption).await;
            let result = from_bridge_send(result);
            finish_send(&daemon, &client_id, &chat_jid, result, |sent, ts| {
                let mut m = Message::new(sent.id.clone(), chat_jid.clone(), ts);
                m.from_me = true;
                m.text = Some(if caption.is_empty() { url.clone() } else { caption.clone() });
                m.ack = joney_protocol::Ack::Sent;
                m
            });
            Reply::ok_empty(id)
        }

        Command::SendContact { chat_jid, name, phone } => {
            // An empty string is not "no number": it is a field that reached the wire without being
            // filled, and a card carrying a number that is not one is worse than a card with none.
            let phone = phone.filter(|number| !number.trim().is_empty());
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            let client_id = format!("card-{}", now_ms());
            let result = client.send_contact(&target, &name, phone.as_deref()).await;
            let result = from_bridge_send(result);
            finish_send(&daemon, &client_id, &chat_jid, result, |sent, ts| {
                let mut m = Message::new(sent.id.clone(), chat_jid.clone(), ts);
                m.from_me = true;
                m.kind = joney_protocol::MessageKind::Contact;
                m.text = Some(match &phone {
                    Some(number) => format!("{name} · {number}"),
                    None => name.clone(),
                });
                m.ack = joney_protocol::Ack::Sent;
                m
            });
            Reply::ok_empty(id)
        }

        Command::SendLocation { chat_jid, latitude, longitude, name, address } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            let client_id = format!("loc-{}", now_ms());
            // The bridge takes the numbers as strings, and it is the bridge's own field names that
            // decide what a pin is: a place, a name and an address, with the last two optional.
            let result = client
                .send_location(
                    &target,
                    &latitude.to_string(),
                    &longitude.to_string(),
                    name.as_deref(),
                    address.as_deref(),
                )
                .await;
            let result = from_bridge_send(result);
            finish_send(&daemon, &client_id, &chat_jid, result, |sent, ts| {
                let mut m = Message::new(sent.id.clone(), chat_jid.clone(), ts);
                m.from_me = true;
                m.kind = joney_protocol::MessageKind::Location;
                m.text = Some(match (&name, &address) {
                    (Some(n), _) => n.clone(),
                    (None, Some(a)) => a.clone(),
                    (None, None) => format!("{latitude}, {longitude}"),
                });
                m.ack = joney_protocol::Ack::Sent;
                m
            });
            Reply::ok_empty(id)
        }

        Command::ScheduleChange { schedule_id: schedule, action } => {
            let client = daemon.bridge_client();
            let result = client.schedule_change(&schedule, action.route()).await;
            // A resume puts something back on the pending list, so the watcher has work again.
            // Pause and cancel do not start one: they only take work away.
            if result.is_ok() && matches!(action, joney_protocol::ScheduleAction::Resume) {
                watch_schedules(&daemon);
            }
            done(id, result)
        }

        Command::SchedulesList { status } => {
            let client = daemon.bridge_client();
            match client.schedules(status.as_deref()).await {
                Ok(rows) => Reply::ok(id, rows.into_iter().map(schedule).collect::<Vec<_>>()),
                Err(e) => refuse(id, e),
            }
        }

        Command::MessagePin { chat_jid, message_id, on } => {
            let client = daemon.bridge_client();
            let phone = number(&chat_jid);
            done(id, client.message_pin(&message_id, phone, on).await)
        }

        Command::Star { chat_jid, message_id, on } => {
            // Starred is joney's own set, because the bridge never lists one. It
            // does pass a star on, so the phone hears about it, and whether it
            // did is not worth waiting for.
            // The address is checked here rather than inside the task below: a task returns
            // nothing, so a refusal has to be made where there is still somebody to answer.
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            match daemon.store.set_star(&message_id, on) {
                Ok(()) => {
                    let client = daemon.bridge_client();
                    tokio::spawn(async move {
                        let sent = if on {
                            client.message_star(&message_id, &target).await
                        } else {
                            client.message_unstar(&message_id, &target).await
                        };
                        if let Err(err) = sent {
                            tracing::debug!(error = %err, "the star stays on this computer");
                        }
                    });
                    Reply::ok_empty(id)
                }
                Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't save that to joney's own copy · {e} · restarting joney may clear it")),
            }
        }

        Command::Forward { message_id, to_jid, .. } => {
            let message = match daemon.store.message(&message_id) {
                Ok(Some(m)) => m,
                Ok(None) => return Reply::err(id, ErrorCode::NotFound, "no such message here · it may have been deleted on the phone"),
                Err(e) => return Reply::err(id, ErrorCode::Store, format!("couldn't save that to joney's own copy · {e} · restarting joney may clear it")),
            };
            let client = daemon.bridge_client();
            let mut failures = Vec::new();
            for to in to_jid {
                let target = match target_for(&to) {
                    Ok(target) => target,
                    Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
                };
                match client.message_forward(&message_id, &target).await {
                    Ok(sent) => {
                        let mut copy = Message::new(sent.message_id, to, now_ms());
                        copy.kind = message.kind;
                        copy.text = message.text.clone();
                        copy.media = message.media.clone();
                        copy.location = message.location.clone();
                        copy.contacts = message.contacts.clone();
                        copy.forwarded = message.forwarded.max(0) + 1;
                        keep_sent(&daemon, copy);
                    }
                    Err(e) => failures.push(format!("{to}: {e}")),
                }
            }
            if failures.is_empty() {
                Reply::ok_empty(id)
            } else {
                Reply::err(id, ErrorCode::BridgeError, failures.join("; "))
            }
        }

        // -- receipts ---------------------------------------------------
        Command::MarkRead { chat_jid, up_to_message_id } => {
            if let Err(why) = target_for(&chat_jid) {
                return Reply::err(id, ErrorCode::BadRequest, why);
            }
            let before = daemon.store.chat(&chat_jid).ok().flatten();
            // Two different things: the chat's own flag, which my phone sees, and
            // a receipt for each message, which is the other side's blue ticks.
            let since = before.as_ref().and_then(|c| c.last_read_at).unwrap_or(0);
            let unread = before.as_ref().and_then(|c| c.unread_count).unwrap_or(0);
            let count = unread.max(up_to_message_id.is_some() as u32).min(200);
            let mut ids: Vec<String> = match count {
                0 => Vec::new(),
                n => daemon.store.incoming_since(&chat_jid, since, n).unwrap_or_default(),
            }
            .into_iter()
            .map(|m| m.id)
            .collect();
            if let Some(last) = up_to_message_id
                && !ids.contains(&last)
            {
                ids.push(last);
            }
            let receipts = matches!(ChatKind::of_jid(&chat_jid), ChatKind::Dm | ChatKind::Group);
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            tokio::spawn(async move {
                for id in ids.iter().rev().filter(|_| receipts) {
                    if let Err(err) = client.message_read(id, &target).await {
                        tracing::warn!(error = %err, "could not send a read receipt");
                        break;
                    }
                }
                let _ = client.chat_read(&target, true).await;
            });
            // up to the newest message here: the clocks of the two ends differ
            let newest = daemon.store.span(&chat_jid).ok().flatten().map_or(0, |(_, newest)| newest);
            if let Err(err) = daemon.store.set_chat_flags(
                &chat_jid,
                None,
                None,
                None,
                Some(false),
                Some(Some(0)),
                Some(newest.max(since)),
                ) {
                    // The receipts went to the phone; this copy did not change. Said, because the badge
                    // comes back on the next start otherwise and looks like a bug.
                    tracing::warn!(error = %err, "a chat flag could not be stored");
                    // The copy is behind the phone now; the reconciling pass re-reads this chat.
                    daemon.mark_refetch(&chat_jid);
                    daemon.emit(Event::Notice {
                        level: NoticeLevel::Warn,
                        text: "your phone has this as read, but this copy could not be updated".into(),
                    });
                }
            daemon.emit(Event::ChatFlagChanged {
                jid: chat_jid,
                archived: None,
                pinned: None,
                muted_until: None,
                unread: Some(false),
                unread_count: Some(Some(0)),
            });
            Reply::ok_empty(id)
        }

        Command::MarkUnread { chat_jid } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            let _ = client.chat_read(&target, false).await;
            if let Err(err) = daemon.store.set_chat_flags(
                &chat_jid,
                None,
                None,
                None,
                Some(true),
                None,
                None,
            ) {
                tracing::warn!(error = %err, "a chat flag could not be stored");
                // The copy is behind the phone now; the reconciling pass re-reads this chat.
                daemon.mark_refetch(&chat_jid);
            }
            daemon.emit(Event::ChatFlagChanged {
                jid: chat_jid,
                archived: None,
                pinned: None,
                muted_until: None,
                unread: Some(true),
                unread_count: None,
            });
            Reply::ok_empty(id)
        }

        Command::MarkPlayed {
            chat_jid,
            message_id,
        } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            done(id, client.message_played(&message_id, &target).await)
        }

        Command::Typing { chat_jid, state } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            let action = match state {
                joney_protocol::TypingState::Start => "start",
                joney_protocol::TypingState::Stop => "stop",
            };
            // A failed typing indicator is not worth a toast: it is the least
            // important thing on the screen.
            let _ = client.chat_presence(&target, action).await;
            Reply::ok_empty(id)
        }

        // -- chat flags -------------------------------------------------
        Command::Pin { chat_jid, on } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            if let Err(e) = client.chat_pin(&target, on).await {
                return refuse(id, e);
            }
            if let Err(err) = daemon
                .store
                .set_chat_flags(&chat_jid, None, Some(on), None, None, None, None) {
                tracing::warn!(error = %err, "a chat flag could not be stored");
                // The copy is behind the phone now; the reconciling pass re-reads this chat.
                daemon.mark_refetch(&chat_jid);
                daemon.emit(Event::Notice {
                    level: NoticeLevel::Warn,
                    text: "that change reached your phone but could not be saved here · it will be undone in this window after a refresh".into(),
                });
            }
            daemon.emit(Event::ChatFlagChanged {
                jid: chat_jid,
                archived: None,
                pinned: Some(on),
                muted_until: None,
                unread: None,
                unread_count: None,
            });
            Reply::ok_empty(id)
        }

        Command::Mute { chat_jid, until } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            let muted = until.is_some();
            let duration = until.map(|t| mute_length((t - now_ms()) / 1000));
            if let Err(e) = client.chat_mute(&target, muted, duration).await {
                return refuse(id, e);
            }
            // WhatsApp knows three mute lengths and snaps to the nearest, so a request for fourteen
            // hours is a mute for eight (`mute_length`). What the chat list stores has to be the end
            // the mute actually has, or the row claims a mute that has already ended and the chat
            // looks silenced when it is not. A duration of zero is "until it is unmuted", where the
            // request is the truth; the bridge's own `muted_until` would be better still and is
            // noted in `docs/open-findings.md`.
            let ends = match (muted, duration.unwrap_or(0)) {
                (false, _) => None,
                (true, 0) => until,
                (true, secs) => Some(now_ms() + secs * 1000),
            };
            if let Err(err) = daemon.store.set_chat_flags(
                &chat_jid,
                None,
                None,
                Some(ends),
                None,
                None,
                None,
            ) {
                tracing::warn!(error = %err, "a chat flag could not be stored");
                // The copy is behind the phone now; the reconciling pass re-reads this chat.
                daemon.mark_refetch(&chat_jid);
            }
            daemon.emit(Event::ChatFlagChanged {
                jid: chat_jid,
                archived: None,
                pinned: None,
                muted_until: Some(ends),
                unread: None,
                unread_count: None,
            });
            Reply::ok_empty(id)
        }

        Command::Archive { chat_jid, on } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            match client.chat_archive(&target, on).await {
                Ok(()) => {
                    if let Err(err) = daemon.store.set_chat_flags(
                        &chat_jid,
                        Some(on),
                        None,
                        None,
                        None,
                        None,
                        None,
                    ) {
                        tracing::warn!(error = %err, "a chat flag could not be stored");
                        // The copy is behind the phone now; the reconciling pass re-reads this chat.
                        daemon.mark_refetch(&chat_jid);
                    }
                    daemon.emit(Event::ChatFlagChanged {
                        jid: chat_jid,
                        archived: Some(on),
                        pinned: None,
                        muted_until: None,
                        unread: None,
                        unread_count: None,
                    });
                    Reply::ok_empty(id)
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::Disappearing { chat_jid, secs } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            done(id, client.chat_disappearing(&target, secs).await)
        }

        Command::LabelAdd { chat_jid, label_id } => label(&daemon, id, &chat_jid, &label_id, true).await,
        Command::LabelRemove { chat_jid, label_id } => label(&daemon, id, &chat_jid, &label_id, false).await,

        Command::LabelCreate { name, color } => match colour(color) {
            Ok(color) => match daemon.bridge_client().label_create(name.trim(), color).await {
                Ok(l) => {
                    link::refresh_labels(&daemon).await;
                    let color = l.color.map(|c| c.to_string());
                    Reply::ok(id, joney_protocol::Label { id: l.id, name: l.name, color })
                }
                Err(e) => refuse(id, e),
            },
            Err(why) => Reply::err(id, ErrorCode::BadRequest, why),
        },
        Command::LabelRename { label_id: label, name, color } => match colour(color) {
            Ok(color) => {
                let result = daemon.bridge_client().label_update(&label, name.trim(), color).await;
                link::refresh_labels(&daemon).await;
                done(id, result)
            }
            Err(why) => Reply::err(id, ErrorCode::BadRequest, why),
        },
        Command::LabelDelete { label_id: label } => {
            let result = daemon.bridge_client().label_delete(&label).await;
            link::refresh_labels(&daemon).await;
            done(id, result)
        }

        Command::LabelsList => match daemon.store.labels() {
            Ok(labels) => Reply::ok(id, labels),
            Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't read that from joney's own copy · {e} · restarting joney may clear it")),
        },

        // -- media ------------------------------------------------------
        Command::DownloadMedia {
            chat_jid,
            message_id,
            want,
        } => {
            let d = daemon.clone();
            let jid = chat_jid.clone();
            let mid = message_id.clone();
            tokio::spawn(async move {
                if let Err(err) = download_media(&d, &jid, &mid, want).await {
                    d.emit(Event::Notice {
                        level: joney_protocol::NoticeLevel::Error,
                        text: format!("couldn't download that file · {err} · try again; the phone may be offline"),
                    });
                }
            });
            Reply::ok_empty(id)
        }

        // -- contacts and groups ----------------------------------------
        Command::ContactList => {
            // A sidecar session never calls the bridge, so its contact list comes
            // from the address book the sync brought in.
            if daemon.session.name() == "sidecar" {
                // A failed read is not an empty address book. Refused, the way `StorageInfo` refuses
            // a count it could not read, because an empty list here looks like the truth.
            let known = match daemon.store.contacts() {
                Ok(known) => known,
                Err(e) => {
                    return Reply::err(id, ErrorCode::Store, format!("couldn't read that from joney's own copy · {e} · restarting joney may clear it"));
                }
            };
                let contacts: Vec<Contact> = known
                    .into_iter()
                    .map(|(jid, name)| Contact {
                        phone: joney_bridge::phone_of(&jid).to_string(),
                        jid,
                        name,
                    })
                    .collect();
                return Reply::ok(id, contacts);
            }
            let client = daemon.bridge_client();
            match client.contacts().await {
                Ok(list) => {
                    let contacts: Vec<Contact> = list
                        .into_iter()
                        .map(|c| Contact {
                            phone: joney_bridge::phone_of(&c.jid).to_string(),
                            jid: c.jid,
                            name: c.name,
                        })
                        .collect();
                    Reply::ok(id, contacts)
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::ContactInfo { jid } => {
            // With a sidecar there is no bridge to ask, and the address book is
            // the only thing that knows a name. Everything else stays unknown
            // rather than being filled with a guess.
            if daemon.session.name() == "sidecar" {
                // A store that will not answer is not a contact with no name: the reply says the name
            // is unknown either way, but the log should say which of the two it was.
            let name = match daemon.store.contact_name(&jid) {
                Ok(name) => name,
                Err(err) => {
                    tracing::warn!(error = %err, contact = %jid, "a contact name could not be read");
                    None
                }
            };
                return match name {
                    Some(name) => {
                        // Read the number before the jid is moved into the answer: a struct
                        // literal fills its fields in the order they are written.
                        let phone = Some(joney_bridge::phone_of(&jid))
                            .filter(|p| !p.is_empty())
                            .map(str::to_string);
                        Reply::ok(
                            id,
                            joney_protocol::ContactInfo {
                                jid,
                                name: Some(name),
                                phone,
                                about: None,
                                is_business: None,
                            },
                        )
                    }
                    None => Reply::err(
                        id,
                        ErrorCode::NotFound,
                        "that person is not in the address book this session has",
                    ),
                };
            }
            let client = daemon.bridge_client();
            let phone = number(&jid);
            match client.user_info(phone).await {
                Ok(info) => {
                    // An LID hides the number: `phone_of` is empty for one, and the bridge's
                    // `resolved_phone` is the only place the real number appears. Read before the
                    // jid moves into the answer.
                    let phone = Some(if joney_bridge::phone_of(&jid).is_empty() {
                        info.resolved_phone.clone()
                    } else {
                        joney_bridge::phone_of(&jid).to_string()
                    })
                    .filter(|p| !p.is_empty());
                    Reply::ok(
                        id,
                        joney_protocol::ContactInfo {
                            jid,
                            name: Some(info.name).filter(|n| !n.is_empty()),
                            phone,
                            about: Some(info.status).filter(|a| !a.is_empty()),
                            is_business: Some(!info.verified_name.is_empty()),
                        },
                    )
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::Avatar { jid } => {
            let client = daemon.bridge_client();
            let phone = number(&jid);
            let bytes = match client.user_avatar(phone).await {
                Ok(url) if url.is_empty() => {
                    return Reply::err(id, ErrorCode::NotFound, "there is no picture to see · this contact has none, or keeps it private");
                }
                Ok(url) => client.fetch_bytes(&url).await,
                Err(e) => Err(e),
            };
            match bytes {
                Ok(bytes) => {
                    let path = avatar_dir(&daemon).join(format!("{}.img", sanitise(&jid)));
                    match save(&path, &bytes).await {
                        Ok(()) => Reply::ok(id, serde_json::json!({ "path": path.to_string_lossy() })),
                        Err(e) => Reply::err(id, ErrorCode::Io, e.to_string()),
                    }
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::GroupInfo { jid } => {
            let client = daemon.bridge_client();
            // two questions to the bridge, and one screen
            let (info, members) = tokio::join!(client.group_info(&jid), client.group_participants(&jid));
            match (info, members) {
                (Ok(g), members) => {
                    if let Err(err) = &members {
                        // An empty member list draws as a group of nobody, which is a
                        // worse answer than one that says the list is missing.
                        tracing::warn!(error = %err, group = %jid, "the member list could not be read; showing the group without it");
                    }
                    Reply::ok(id, group_info(g, members.unwrap_or_default()))
                }
                (Err(e), _) => refuse(id, e),
            }
        }

        Command::GroupParticipants { jid } => match daemon.bridge_client().group_participants(&jid).await {
            Ok(list) => Reply::ok(id, list.into_iter().map(participant).collect::<Vec<_>>()),
            Err(e) => refuse(id, e),
        },

        Command::GroupCreate { name, participants } => {
            if name.trim().is_empty() {
                return Reply::err(id, ErrorCode::BadRequest, "a group needs a name");
            }
            match daemon.bridge_client().group_create(name.trim(), &participants).await {
                Ok(jid) => {
                    let chat = joney_protocol::Chat {
                        jid: jid.clone(),
                        kind: ChatKind::Group,
                        name: name.trim().to_string(),
                        last_message_at: now_ms(),
                        ..Default::default()
                    };
                    match daemon.store.upsert_chat(&chat) {
                        Ok(()) => daemon.emit(Event::ChatUpsert { chat }),
                        Err(err) => {
                            // A new group the store did not take is not a group to show.
                            tracing::warn!(error = %err, "a chat row could not be stored");
                            daemon.emit(Event::Notice {
                                level: NoticeLevel::Warn,
                                text: format!("a conversation could not be stored: {err}"),
                            });
                        }
                    }
                    Reply::ok(id, serde_json::json!({ "jid": jid }))
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::GroupExportParticipants { jid } => {
            match daemon.bridge_client().group_participants(&jid).await {
                Ok(list) => {
                    let path = daemon_media_dir(&daemon).join("exports").join(format!("{}.csv", sanitise(&jid)));
                    match save(&path, roster(&list).as_bytes()).await {
                        Ok(()) => Reply::ok(
                            id,
                            serde_json::json!({ "path": path.to_string_lossy(), "count": list.len() }),
                        ),
                        Err(e) => Reply::err(id, ErrorCode::Io, e.to_string()),
                    }
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::GroupPhoto { jid, path } => group_photo(&daemon, id, &jid, &path).await,

        Command::GroupInvite { jid } => {
            let client = daemon.bridge_client();
            match client.group_invite_link(&jid, false).await {
                Ok(link) => Reply::ok(id, joney_protocol::GroupInvite { link }),
                Err(e) => refuse(id, e),
            }
        }

        Command::GroupLeave { jid } => {
            let client = daemon.bridge_client();
            done(id, client.group_leave(&jid).await)
        }

        Command::GroupAdd { jid, participants, send_invite } => {
            group_change(&daemon, id, &jid, &participants, GroupAction::Add, send_invite).await
        }
        Command::GroupRemove { jid, participants } => {
            group_change(&daemon, id, &jid, &participants, GroupAction::Remove, false).await
        }
        Command::GroupPromote { jid, participants } => {
            group_change(&daemon, id, &jid, &participants, GroupAction::Promote, false).await
        }
        Command::GroupDemote { jid, participants } => {
            group_change(&daemon, id, &jid, &participants, GroupAction::Demote, false).await
        }

        Command::GroupSet { jid, field, value } => {
            let client = daemon.bridge_client();
            let result = match field {
                joney_protocol::GroupField::Name => client.set_group_name(&jid, &value).await,
                joney_protocol::GroupField::Topic => client.set_group_topic(&jid, &value).await,
                joney_protocol::GroupField::Locked => {
                    client.set_group_locked(&jid, truthy(&value)).await
                }
                joney_protocol::GroupField::Announce => {
                    client.set_group_announce(&jid, truthy(&value)).await
                }
                joney_protocol::GroupField::MemberAddMode => {
                    client.set_group_member_add_mode(&jid, &value).await
                }
                joney_protocol::GroupField::JoinApproval => {
                    client.set_group_join_approval(&jid, truthy(&value)).await
                }
                joney_protocol::GroupField::Disappearing => {
                    let secs = value.trim().parse::<i64>().unwrap_or(0);
                    client.chat_disappearing(&jid, secs).await
                }
                joney_protocol::GroupField::Photo => return group_photo(&daemon, id, &jid, &value).await,
            };
            done(id, result)
        }

        Command::GroupRevokeInvite { jid } => {
            let client = daemon.bridge_client();
            match client.group_invite_link(&jid, true).await {
                Ok(link) => Reply::ok(id, joney_protocol::GroupInvite { link }),
                Err(e) => refuse(id, e),
            }
        }

        Command::ChannelDownload { channel_id: channel, server_id } => {
            let client = daemon.bridge_client();
            let row = match client.channel_download(&channel, server_id).await {
                Ok(row) => row,
                Err(e) => return refuse(id, e),
            };
            if row.file_url.is_empty() {
                return Reply::err(
                    id,
                    ErrorCode::BridgeError,
                    String::from("the bridge has no file for that post"),
                );
            }
            // The bridge answers where the file is, not the bytes, so it comes down here the way a
            // message's does, and the reply says where it landed.
            let name = if row.filename.is_empty() {
                format!("{}-{server_id}", sanitise(&channel))
            } else {
                sanitise(&row.filename)
            };
            let path = daemon_media_dir(&daemon).join("channels").join(name);
            if let Some(parent) = path.parent()
                && let Err(e) = tokio::fs::create_dir_all(parent).await
            {
                return Reply::err(id, ErrorCode::Io, e.to_string());
            }
            match client.fetch_to_file(&row.file_url, &path).await {
                Ok(size) => {
                    crate::cache::prune(&daemon).await;
                    // The bridge's own post row is not carried: the channel's list already has
                    // it, and a second copy of a model this side does not own is a shape to keep
                    // in step for nothing.
                    Reply::ok(
                        id,
                        joney_protocol::ChannelFile {
                            path: path.to_string_lossy().to_string(),
                            size,
                        },
                    )
                }
                Err(e) => refuse(id, e),
            }
        }

        Command::ChannelLiveUpdates => match daemon.bridge_client().channel_live_updates().await {
            Ok(rows) => Reply::ok(id, rows.into_iter().map(channel_subscription).collect::<Vec<_>>()),
            Err(e) => refuse(id, e),
        },

        Command::ChannelSubscribeLiveUpdates { channel_id: channel } => {
            match daemon.bridge_client().channel_subscribe_live_updates(&channel).await {
                Ok(row) => Reply::ok(id, channel_subscription(row)),
                Err(e) => refuse(id, e),
            }
        }

        Command::ChannelUnsubscribeLiveUpdates { channel_id: channel } => {
            done(id, daemon.bridge_client().channel_unsubscribe_live_updates(&channel).await)
        }

        Command::ChannelMessageUpdates { channel_id: channel, after, count } => {
            match daemon.bridge_client().channel_message_updates(&channel, after, count).await {
                Ok(updates) => Reply::ok(id, updates),
                Err(e) => refuse(id, e),
            }
        }

        Command::ProfilePhotoRemove => {
            done(id, daemon.bridge_client().remove_profile_photo().await)
        }

        Command::GroupsList => match daemon.bridge_client().groups_list().await {
            Ok(rows) => Reply::ok(id, rows.into_iter().map(group_summary).collect::<Vec<_>>()),
            Err(e) => refuse(id, e),
        },

        Command::NewslettersList => match daemon.bridge_client().newsletters().await {
            // The same mapping the directory uses, so the tab and the directory draw one shape.
            Ok(rows) => Reply::ok(
                id,
                joney_protocol::ChannelList {
                    channels: rows.into_iter().map(channel_info).collect(),
                    next_cursor: None,
                },
            ),
            Err(e) => refuse(id, e),
        },

        Command::GroupInfoFromLink { link } => {
            match daemon.bridge_client().group_info_from_link(&link).await {
                Ok(info) => Reply::ok(id, info),
                Err(e) => refuse(id, e),
            }
        }

        Command::GroupJoin { link } => {
            let client = daemon.bridge_client();
            done(id, client.group_join(link).await)
        }

        Command::GroupRequests { jid } => {
            let client = daemon.bridge_client();
            match client.group_requests(&jid).await {
                Ok(list) => Reply::ok(id, list),
                Err(e) => refuse(id, e),
            }
        }

        Command::GroupRequest { jid, participant, approve } => {
            let client = daemon.bridge_client();
            done(id, client.group_request(&jid, &participant, approve).await)
        }

        Command::SendPoll { chat_jid, question, options, max_answers, client_id } => {
            if options.len() < 2 {
                return Reply::err(id, ErrorCode::BadRequest, "a poll needs at least two options");
            }
            daemon.emit(Event::SendQueued {
                client_id: client_id.clone(),
                chat_jid: chat_jid.clone(),
            });
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            let result = client
                .send_poll(&target, &question, options.clone(), max_answers)
                .await;
            let row_jid = chat_jid.clone();
            finish_send(&daemon, &client_id, &chat_jid, from_bridge_send(result), move |sent, ts| {
                let mut m = Message::new(sent.id.clone(), row_jid.clone(), ts);
                m.from_me = true;
                m.kind = joney_protocol::MessageKind::Poll;
                m.poll = Some(joney_protocol::Poll {
                    question: question.clone(),
                    options: options
                        .iter()
                        .map(|o| joney_protocol::PollOption {
                            name: o.clone(),
                            votes: 0,
                            voters: None,
                        })
                        .collect(),
                    max_answers,
                    my_votes: Vec::new(),
                });
                m.ack = joney_protocol::Ack::Sent;
                m
            });
            Reply::ok_empty(id)
        }

        Command::PollVote { chat_jid, message_id, options } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            let result = client.poll_vote(&message_id, &target, options.clone()).await;
            if result.is_ok()
                && let Ok(Some(message)) = daemon.store.vote(&message_id, "", true, &options)
            {
                link::poll_changed(&daemon, message);
            }
            done(id, result)
        }

        Command::PresenceSubscribe { jid } => {
            if let Err(why) = target_for(&jid) {
                return Reply::err(id, ErrorCode::BadRequest, why);
            }
            let client = daemon.bridge_client();
            let phone = number(&jid);
            // A subscription that did not happen means presence never arrives, and the
            // interface would go on showing whatever it last heard.
            if let Err(err) = client.presence_subscribe(phone).await {
                tracing::warn!(error = %err, "presence could not be subscribed to");
            }
            Reply::ok_empty(id)
        }

        // -- channels ---------------------------------------------------
        Command::ChannelInfo { channel_id: channel } => match daemon.bridge_client().channel_info(&channel).await {
            Ok(n) => Reply::ok(id, channel_info(n)),
            Err(e) => refuse(id, e),
        },
        Command::ChannelCreate { name, description } => {
            match daemon.bridge_client().channel_create(&name, description.as_deref()).await {
                Ok(n) => Reply::ok(id, channel_info(n)),
                Err(e) => refuse(id, e),
            }
        }
        Command::ChannelUpdate { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "the bridge can start a channel and cannot change one; its name and description are edited on the phone",
        ),
        Command::ChannelFollow { channel_id: channel, on } => {
            done(id, daemon.bridge_client().channel_follow(&channel, on).await)
        }
        Command::ChannelMute { channel_id: channel, on } => {
            done(id, daemon.bridge_client().channel_mute(&channel, on).await)
        }
        Command::ChannelMessages { channel_id: channel, before, count } => {
            let before = match before.map(|b| b.parse::<u64>()) {
                Some(Err(_)) => {
                    return Reply::err(id, ErrorCode::BadRequest, "`before` is the number `next_before` gave");
                }
                other => other.and_then(Result::ok),
            };
            match daemon.bridge_client().channel_messages(&channel, count.unwrap_or(30).clamp(1, 100), before).await {
                Ok(page) => Reply::ok(id, channel_posts(page)),
                Err(e) => refuse(id, e),
            }
        }
        Command::ChannelDirectory { query, cursor, .. } => {
            let query = query.unwrap_or_default();
            if query.trim().is_empty() {
                return Reply::err(
                    id,
                    ErrorCode::BadRequest,
                    "channels are found by name; browsing them needs a country, which joney does not guess",
                );
            }
            match daemon.bridge_client().channel_search(query.trim(), cursor.as_deref()).await {
                Ok(found) => Reply::ok(
                    id,
                    joney_protocol::ChannelList {
                        channels: found.data.into_iter().map(channel_info).collect(),
                        next_cursor: Some(found.next_cursor).filter(|c| found.has_more && !c.is_empty()),
                    },
                ),
                Err(e) => refuse(id, e),
            }
        }

        // -- status -----------------------------------------------------
        Command::SendStatus { kind, text, path, background, font, client_id } => {
            // The bridge parses this colour with `strconv.ParseUint(color[1:], 16, 24)` and drops
            // the error, so a string it cannot read posts black rather than failing. Refused here
            // instead, because this side is the one that can say no. Not `colour()`: that one
            // parses a label's numbered palette, and every valid `#rrggbb` would fail it.
            if let Some(bg) = background.as_deref()
                && let Err(why) = status_background(bg)
            {
                return Reply::err(id, ErrorCode::BadRequest, why);
            }
            let client = daemon.bridge_client();
            let result = match (kind, text, path) {
                (joney_protocol::StatusKind::Text, Some(text), None) if !text.trim().is_empty() => {
                    client.send_status_text(&text, background.as_deref(), font.as_deref()).await
                }
                (joney_protocol::StatusKind::Image | joney_protocol::StatusKind::Video, caption, Some(path)) => {
                    let (bytes, filename) = match read_file(&path).await {
                        Ok(file) => file,
                        Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
                    };
                    let kind = match kind {
                        joney_protocol::StatusKind::Video => joney_protocol::MediaKind::Video,
                        _ => joney_protocol::MediaKind::Image,
                    };
                    let file = joney_bridge::Upload {
                        kind,
                        bytes,
                        filename: &filename,
                        caption: caption.as_deref(),
                        reply_to: None,
                        view_once: false,
                    };
                    client.send_media(joney_bridge::STATUS, file).await
                }
                _ => {
                    return Reply::err(id, ErrorCode::BadRequest, "a status is either some text, or one picture or video");
                }
            };
            daemon.emit(Event::SendResult {
                client_id,
                ok: result.is_ok(),
                message_id: result.as_ref().ok().map(|s| s.message_id.clone()),
                error: result.as_ref().err().map(|e| e.to_string()),
            });
            match result {
                Ok(sent) => Reply::ok(id, joney_protocol::StatusPosted { post_id: sent.message_id }),
                Err(e) => refuse(id, e),
            }
        }
        Command::DeleteStatus { post_id } => {
            done(id, daemon.bridge_client().message_revoke(&post_id, joney_bridge::STATUS).await)
        }
        // One sentence for both used to say a linked device is never given other people's
        // statuses. The posts do arrive - as messages on the `status@broadcast` chat, which the
        // bridge downloads media for by default - so that sentence was wrong, and wrong in the
        // direction that stops anybody building it. What is missing is a projection, not the data.
        Command::StatusList => Reply::err(
            id,
            ErrorCode::Unsupported,
            "status posts arrive as messages in the status chat and are stored; nothing lists them \
             as statuses yet",
        ),
        // This one is not a status list at all: it is who may see yours, which is one of the
        // privacy settings `privacy_get` answers.
        Command::StatusPrivacy => Reply::err(
            id,
            ErrorCode::Unsupported,
            "who can see your status is one of the privacy settings; `privacy_get` answers them \
             read-only and `privacy_set` is not built",
        ),

        Command::BusinessProfile { jid } => match daemon.bridge_client().business_profile(number(&jid)).await {
            Ok(v) => typed::<joney_protocol::BusinessProfile>(id, v),
            Err(e) => refuse(id, e),
        },

        Command::ProfileGet => {
            let Some(me) = daemon.me().filter(|a| !a.jid.is_empty()) else {
                return Reply::err(id, ErrorCode::NotPaired, "no phone is linked yet · link one from the connect screen first");
            };
            match daemon.bridge_client().user_info(number(&me.jid)).await {
                Ok(info) => Reply::ok(
                    id,
                    joney_protocol::Profile {
                        phone: joney_bridge::phone_of(&me.jid).to_string(),
                        name: if me.display_name.is_empty() { info.name } else { me.display_name },
                        about: info.status,
                        is_business: me.is_business,
                        jid: me.jid,
                    },
                ),
                Err(e) => refuse(id, e),
            }
        }
        Command::PrivacyGet => match daemon.bridge_client().privacy().await {
            Ok(p) => Reply::ok(
                id,
                joney_protocol::PrivacySettings {
                    last_seen: p.last_seen,
                    profile_photo: p.profile,
                    // The client's model has five fields and `about` is not one of them. Whether
                    // the bridge sends one is unverified - an earlier comment here said it leaves
                    // it out, which the model cannot support: a field it does not name is simply
                    // dropped, silently, the same way the newsletter payload's fields were.
                    about: String::new(),
                    status: p.status,
                    read_receipts: p.read_receipts,
                    group_add: p.group_add,
                    writable: false,
                },
            ),
            Err(e) => refuse(id, e),
        },
        Command::PrivacySet { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "the bridge can read the privacy settings and cannot change them; that is done on the phone",
        ),
        Command::BlocklistList => match daemon.bridge_client().blocklist().await {
            Ok(list) => {
                let person = |b: joney_bridge::models::Blocked| {
                    let jid = if b.pn.is_empty() { b.lid } else { b.pn };
                    let known = daemon.store.chat(&jid).ok().flatten().map(|c| c.name);
                    Contact {
                        name: known.unwrap_or_else(|| link::display_fallback(&jid)),
                        phone: joney_bridge::phone_of(&jid).to_string(),
                        jid,
                    }
                };
                Reply::ok(id, list.into_iter().filter(|b| b.active).map(person).collect::<Vec<_>>())
            }
            Err(e) => refuse(id, e),
        },
        Command::CommunityInfo { .. }
        | Command::CommunityLink { .. }
        | Command::CommunityUnlink { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "the bridge says whether a group belongs to a community, and cannot list one or change it",
        ),
        Command::CallState => Reply::err(id, ErrorCode::Unsupported, CALLS_NOT_BUILT),

        Command::SearchAll { query, chats } => match daemon.store.search(None, &query, 500) {
            Ok(found) => {
                let mut hits: Vec<joney_protocol::SearchHit> = Vec::new();
                let mut names = std::collections::HashMap::new();
                for message in found {
                    if !names.contains_key(&message.chat_jid) {
                        if names.len() >= chats.max(1) as usize {
                            continue;
                        }
                        let chat = daemon.store.chat(&message.chat_jid).ok().flatten();
                        let name = chat.map_or_else(|| link::display_fallback(&message.chat_jid), |c| c.name);
                        names.insert(message.chat_jid.clone(), name);
                    }
                    hits.push(joney_protocol::SearchHit {
                        chat_name: names[&message.chat_jid].clone(),
                        chat_jid: message.chat_jid.clone(),
                        message,
                    });
                }
                Reply::ok(id, hits)
            }
            Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't read that from joney's own copy · {e} · restarting joney may clear it")),
        },

        Command::ClearCache { what } => {
            use joney_protocol::CacheKind;
            // Only files joney wrote itself. The media folder can be pointed
            // anywhere, so it is never simply emptied.
            let mut files = Vec::new();
            if matches!(what, CacheKind::Media | CacheKind::All) {
                match daemon.store.forget_files(&daemon_media_dir(&daemon)) {
                    Ok(gone) => files.extend(gone),
                    Err(e) => return Reply::err(id, ErrorCode::Store, format!("couldn't clear that from joney's own copy · {e} · restarting joney may clear it")),
                }
            }
            if matches!(what, CacheKind::Avatars | CacheKind::All)
                && let Ok(entries) = std::fs::read_dir(avatar_dir(&daemon))
            {
                let ours = |p: &std::path::PathBuf| p.extension().is_some_and(|e| e == "img");
                files.extend(entries.flatten().map(|e| e.path()).filter(ours));
            }
            let mut cleared = joney_protocol::Cleared::default();
            for path in files {
                let bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
                if std::fs::remove_file(&path).is_ok() {
                    cleared.files += 1;
                    cleared.bytes += bytes;
                }
            }
            Reply::ok(id, cleared)
        }

        // -- built now -----------------------------------------------------
        Command::ChatDelete { chat_jid } => {
            let client = daemon.bridge_client();
            let target = match target_for(&chat_jid) {
                Ok(target) => target,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            // if the phone still has it, taking it away here only hides it
            if let Err(e) = client.chat_delete(&target).await {
                return refuse(id, e);
            }
            match daemon.store.remove_chat(&chat_jid) {
                Ok(()) => {
                    daemon.emit(Event::ChatRemoved { jid: chat_jid });
                    Reply::ok_empty(id)
                }
                Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't save that to joney's own copy · {e} · restarting joney may clear it")),
            }
        }

        Command::ChatClear { chat_jid } => match daemon.store.clear_chat(&chat_jid) {
            Ok(n) => {
                daemon.emit(Event::ChatFlagChanged {
                    jid: chat_jid.clone(),
                    archived: None,
                    pinned: None,
                    muted_until: None,
                    unread: Some(false),
                    unread_count: Some(Some(0)),
                });
                Reply::ok(id, joney_protocol::ChatCleared { cleared: n as u64 })
            }
            Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't save that to joney's own copy · {e} · restarting joney may clear it")),
        },

        Command::DraftSet { chat_jid, text } => {
            let draft = if text.trim().is_empty() { None } else { Some(text) };
            match daemon.store.set_draft(&chat_jid, draft) {
                Ok(()) => {
                    if let Some(chat) = daemon.store.chat(&chat_jid).ok().flatten() {
                        daemon.emit(Event::ChatUpsert { chat });
                    }
                    Reply::ok_empty(id)
                }
                Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't save that to joney's own copy · {e} · restarting joney may clear it")),
            }
        }

        Command::Block { jid, on } => {
            let client = daemon.bridge_client();
            let phone = number(&jid);
            let result = if on {
                client.block(phone).await
            } else {
                client.unblock(phone).await
            };
            done(id, result)
        }

        Command::ContactCheck { phone } => {
            let client = daemon.bridge_client();
            match client.user_check(&phone).await {
                Ok(v) => Reply::ok(id, joney_protocol::PhoneCheck { is_on_whatsapp: v.is_on_whatsapp }),
                Err(e) => refuse(id, e),
            }
        }

        Command::MessageInfo { chat_jid, message_id } => {
            match daemon.store.message(&message_id) {
                Ok(Some(message)) => {
                    let edits = daemon
                        .store
                        .edit_history(&message_id)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(old_text, at)| joney_protocol::EditEntry { old_text, at })
                        .collect();
                    let _ = chat_jid;
                    Reply::ok(
                        id,
                        joney_protocol::MessageInfo {
                            ack: message.ack,
                            starred: message.starred,
                            edited_at: message.edited_at,
                            message,
                            edits,
                        },
                    )
                }
                Ok(None) => Reply::err(id, ErrorCode::NotFound, "no such message here · it may have been deleted on the phone"),
                Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't read that from joney's own copy · {e} · restarting joney may clear it")),
            }
        }

        Command::StarredList { limit } => match daemon.store.starred(limit) {
            Ok(rows) => {
                let hits: Vec<joney_protocol::SearchHit> = rows
                    .into_iter()
                    .map(|(chat, message)| joney_protocol::SearchHit {
                        chat_jid: chat.jid.clone(),
                        chat_name: chat.name.clone(),
                        message,
                    })
                    .collect();
                Reply::ok(id, hits)
            }
            Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't read that from joney's own copy · {e} · restarting joney may clear it")),
        },

        Command::SearchInChat { chat_jid, query, limit } => {
            let limit = limit.clamp(1, 100);
            // The bridge has more of the chat than joney does, and joney has it
            // when the bridge is away.
            let client = daemon.bridge_client();
            let theirs = match client.messages(&chat_jid, limit, 0, Some(&query), None).await {
                Ok(page) => page.data.iter().map(wire_to_message).collect(),
                Err(err) => {
                    tracing::warn!(error = %err, "searching only what is here");
                    Vec::new()
                }
            };
            match daemon.store.search(Some(&chat_jid), &query, limit) {
                Ok(mut found) => {
                    let known: std::collections::HashSet<String> = found.iter().map(|m| m.id.clone()).collect();
                    found.extend(theirs.into_iter().filter(|m| !known.contains(&m.id)));
                    found.sort_by_key(|m| std::cmp::Reverse(m.ts));
                    found.truncate(limit as usize);
                    Reply::ok(id, found)
                }
                Err(e) => Reply::err(id, ErrorCode::Store, format!("couldn't read that from joney's own copy · {e} · restarting joney may clear it")),
            }
        }

        Command::StorageInfo => {
            // A failed count is an error, not two zeros: zeros look like an
            // empty store and would be a lie about the user's own history.
            let (messages, chats) = match daemon.store.counts() {
                Ok(counts) => counts,
                Err(e) => return Reply::err(id, ErrorCode::Store, format!("couldn't read that from joney's own copy · {e} · restarting joney may clear it")),
            };
            let db_path = daemon
                .config
                .read()
                .map(|c| c.db_path())
                .unwrap_or_default();
            let db = std::fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
            let (media_bytes, media_files) = dir_size(&daemon_media_dir(&daemon));
            Reply::ok(
                id,
                joney_protocol::StorageInfo {
                    db_bytes: db,
                    media_bytes,
                    media_files,
                    media_cache_bytes: crate::cache::cap_bytes(&daemon),
                    messages,
                    chats,
                },
            )
        }

        // -- calls ------------------------------------------------------
        Command::CallStart { .. }
        | Command::CallAnswer { .. }
        | Command::CallReject { .. }
        | Command::CallHangup { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            CALLS_NOT_BUILT,
        ),

        // -- account ----------------------------------------------------
        Command::Diagnostics => {
            let client = daemon.bridge_client();
            // A 404 from either route is not a failure: a bridge built without the operations
            // routes answers nothing there, and a diagnostics screen that refuses to open on that
            // is useless exactly when someone wants it. Each half is answered if it can be, and the
            // half that is not is named in `missing`.
            let metrics = client.metrics().await.ok();
            let app_metrics = client.app_metrics().await.ok();
            let mut missing = Vec::new();
            if metrics.is_none() {
                missing.push(String::from("metrics"));
            }
            if app_metrics.is_none() {
                missing.push(String::from("app_metrics"));
            }
            Reply::ok(id, Diagnostics { metrics, app_metrics, missing })
        }
        Command::DeviceGet { device_id } => {
            let client = daemon.bridge_client();
            match client.device_get(&device_id).await {
                Ok(v) => typed::<joney_protocol::DeviceInfo>(id, v),
                Err(e) => refuse(id, e),
            }
        }
        Command::GroupExport { jid } => {
            let client = daemon.bridge_client();
            let bytes = match client.participants_export(&jid).await {
                Ok(bytes) => bytes,
                Err(e) => return refuse(id, e),
            };
            // The bridge answers the CSV itself, so it is written down and the reply says where,
            // the same way a channel post's file is brought down.
            let name = format!("{}.csv", sanitise(&jid));
            let path = daemon_media_dir(&daemon).join("exports").join(name);
            if let Some(parent) = path.parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    return Reply::err(id, ErrorCode::BridgeError, e.to_string());
                }
            }
            if let Err(e) = std::fs::write(&path, &bytes) {
                return Reply::err(id, ErrorCode::BridgeError, e.to_string());
            }
            Reply::ok(id, path.to_string_lossy().to_string())
        }
        Command::DevicePasskey { device_id } => {
            let client = daemon.bridge_client();
            match client.device_passkey(&device_id).await {
                Ok(v) => typed::<joney_protocol::PasskeyChallenge>(id, v),
                Err(e) => refuse(id, e),
            }
        }
        Command::DevicePasskeyResponse { device_id, assertion } => {
            let client = daemon.bridge_client();
            match client.device_passkey_response(&device_id, &assertion).await {
                Ok(v) => typed::<joney_protocol::DeviceAck>(id, v),
                Err(e) => refuse(id, e),
            }
        }
        Command::DevicePasskeyConfirm { device_id } => {
            let client = daemon.bridge_client();
            match client.device_passkey_confirm(&device_id).await {
                Ok(v) => typed::<joney_protocol::DeviceAck>(id, v),
                Err(e) => refuse(id, e),
            }
        }
        Command::DeviceWebhook { device_id } => {
            let client = daemon.bridge_client();
            match client.device_webhook(&device_id).await {
                Ok(v) => typed::<joney_protocol::WebhookConfig>(id, v),
                Err(e) => refuse(id, e),
            }
        }
        Command::DeviceWebhookPatch { device_id, patch } => {
            // `webhook_events` is one comma-separated string on the bridge - its forwarder does
            // `strings.Split(cfg.WebhookEvents, ",")` - and nothing said so. A list of event names is
            // the obvious thing to send, and the bridge answers it with a bare 400 "Invalid request
            // body". A list is joined here; a list holding something that is not a name is refused
            // here, where the answer can say what the field wants.
            let patch = match webhook_patch(patch) {
                Ok(patch) => patch,
                Err(why) => return Reply::err(id, ErrorCode::BadRequest, why),
            };
            let client = daemon.bridge_client();
            match client.device_webhook_patch(&device_id, &patch).await {
                Ok(v) => typed::<joney_protocol::WebhookConfig>(id, v),
                Err(e) => refuse(id, e),
            }
        }
        Command::DeviceProxy { device_id } => {
            let client = daemon.bridge_client();
            match client.device_proxy(&device_id).await {
                Ok(v) => typed::<joney_protocol::DeviceProxy>(id, v),
                Err(e) => refuse(id, e),
            }
        }
        Command::DeviceProxySet { device_id, proxy_url } => {
            let client = daemon.bridge_client();
            match client.device_proxy_set(&device_id, &proxy_url).await {
                Ok(v) => typed::<joney_protocol::DeviceProxy>(id, v),
                Err(e) => refuse(id, e),
            }
        }
        Command::DeviceProxyCheck { device_id, proxy_url } => {
            let client = daemon.bridge_client();
            match client.device_proxy_check(&device_id, proxy_url.as_deref()).await {
                Ok(v) => typed::<joney_protocol::ProxyCheck>(id, v),
                Err(e) => refuse(id, e),
            }
        }
        Command::DeviceRemove { device_id } => {
            let client = daemon.bridge_client();
            let reply = done(id, client.device_delete(&device_id).await);
            if reply.ok {
                // The slot is gone on the bridge, so it has to be gone here too: the device screen
                // reads this list, and a refresh only runs when the list is empty, so a removed
                // device would sit there until the next link cycle. Found by removing a device
                // against the real bridge and asking for the list after it.
                if let Err(err) = link::refresh_accounts(&daemon).await {
                    tracing::warn!(error = %err, "the device list could not be refreshed after a remove");
                }
            }
            reply
        }
        Command::PresenceSet { available } => {
            let client = daemon.bridge_client();
            done(id, client.send_presence(available).await)
        }
        Command::AccountList => {
            let accounts = daemon.accounts();
            if accounts.is_empty() {
                let d = daemon.clone();
                tokio::spawn(async move {
                    // Same as the chat list: the slots are answered from the store, and a failed
                    // refresh means they are the ones from last time.
                    if let Err(err) = link::refresh_accounts(&d).await {
                        tracing::warn!(error = %err, "the device slots could not be refreshed");
                    }
                });
            }
            Reply::ok(id, accounts)
        }

        Command::AccountLoginQr { device_id: _ } => {
            // Pairing goes through whichever host holds the session. A device slot is the
            // bridge's idea; a sidecar has exactly one session, so the slot is not passed on.
            //
            // A pairing offer is a request accepted, not a state: the bridge can report the
            // offer and then fail to connect, and its own `ErrSessionSaved` path does exactly
            // that (`usecase/app.go`, `docs/bridge-review.md`). The account list is the state,
            // so it is refreshed here and the interface reads `AccountState` from that.
            match daemon.session.pair_start().await {
                Ok(joney_session::Pairing::Code { code, expires_in }) => {
                    Reply::ok(id, Pairing::QrCode { code, expires_in })
                }
                Ok(joney_session::Pairing::Png {
                    png,
                    expires_in,
                    source,
                }) => Reply::ok(id, Pairing::Qr { png, expires_in, source }),
                Err(e) => refuse_session(id, e),
            }
        }

        Command::AccountLoginCode { device_id, phone } => {
            // A blank number is not a number to pair: the code that came back would be for nobody,
            // and the bridge would be the one deciding what an empty number means.
            if phone.trim().is_empty() {
                return Reply::err(
                    id,
                    ErrorCode::BadRequest,
                    String::from("no number was named: pairing by code needs the phone to pair"),
                );
            }
            let client = daemon.bridge_client();
            match client.login_code(&device_id, &phone).await {
                Ok(code) => Reply::ok(
                    id,
                    Pairing::Code {
                        code: code.pair_code,
                        phone,
                    },
                ),
                // A bridge refusal keeps its own codes here: unreachable, not
                // paired, rate limited. Those are what the interface acts on.
                Err(e) => refuse(id, e),
            }
        }

        Command::AccountLogout { device_id } => {
            // Unlink through the host that holds the session, then mark the
            // account row: the store is ours either way.
            match daemon.session.logout().await {
                Ok(()) => {
                    if let Some(account) = daemon
                        .accounts()
                        .into_iter()
                        .find(|a| a.device_id == device_id)
                    {
                        let mut account = account;
                        account.state = AccountState::Disconnected;
                        daemon.update_account(account.clone());
                        daemon.emit(Event::AccountState { account });
                    }
                    Reply::ok_empty(id)
                }
                Err(e) => refuse_session(id, e),
            }
        }

        Command::AccountReconnect { device_id } => {
            let client = daemon.bridge_client();
            done(id, client.device_reconnect(&device_id).await)
        }

        Command::ProfileSet { field, value } => {
            let client = daemon.bridge_client();
            let result = match field {
                joney_protocol::ProfileField::Pushname => client.set_pushname(&value).await,
                joney_protocol::ProfileField::About => client.set_about(&value).await,
                joney_protocol::ProfileField::Photo => {
                    // The value is a path: a photo is bytes, and bytes do not
                    // belong in a JSON command.
                    let path = std::path::Path::new(&value);
                    let filename = path
                        .file_name()
                        .map(|f| f.to_string_lossy().to_string())
                        .unwrap_or_else(|| "avatar.jpg".into());
                    match tokio::fs::read(path).await {
                        Ok(bytes) => client.set_profile_photo(bytes, &filename).await,
                        Err(e) => {
                            return Reply::err(
                                id,
                                ErrorCode::BadRequest,
                                format!("couldn't read {value}: {e}"),
                            );
                        }
                    }
                }
            };
            done(id, result)
        }

        // -- daemon -----------------------------------------------------
        Command::DaemonStatus => {
            // A store that will not answer is not a store with nothing in it, and this reply
    // goes straight to a diagnostics screen. The count cannot say unknown, so it says so
    // in the log at least; open-findings.md has the rest.
    // `None`, not zero: this reply goes straight to a diagnostics screen, and a zero there reads
    // as a daemon with no history rather than one that could not count it.
    let (messages, chats) = match daemon.store.counts() {
        Ok((messages, chats)) => (Some(messages), Some(chats)),
        Err(err) => {
            tracing::warn!(error = %err, "the store counts could not be read for a status reply");
            (None, None)
        }
    };
            let status = daemon.bridge_status();
            let config = daemon.config.read().map(|c| c.clone()).unwrap_or_default();
            Reply::ok(
                id,
                DaemonStatus {
                    version: env!("CARGO_PKG_VERSION").to_string(),
                    bridge_url: config.bridge.url.clone(),
                    bridge_reachable: status.reachable,
                    bridge_version: status.version,
                    socket: config.socket_path(),
                    accounts: daemon.accounts(),
                    messages_stored: messages,
                    chats_stored: chats,
                    ws_connected: status.ws_connected,
                    ws_reconnects: status.reconnects,
                    last_frame_at: status.last_frame_at,
                    events_since_start: daemon
                        .events_since_start
                        .load(std::sync::atomic::Ordering::Relaxed),
                },
            )
        }
    }
}

/// Finish a send: the optimistic row is replaced by the bridge's real one, or
/// removed and reported. Either way the UI is told exactly once.
/// The row a sent file becomes, whichever host sent it.
#[allow(clippy::too_many_arguments)]
fn sent_media_row(
    id: &str,
    ts: Timestamp,
    kind: joney_protocol::MediaKind,
    row_jid: &str,
    caption: Option<&str>,
    filename: &str,
    path: &str,
    reply_to: Option<&str>,
) -> Message {
    let mut m = Message::new(id.to_string(), row_jid.to_string(), ts);
    m.from_me = true;
    m.text = caption.map(str::to_string);
    m.reply_to = reply_to.map(str::to_string);
    m.kind = match kind {
        joney_protocol::MediaKind::Image => joney_protocol::MessageKind::Image,
        joney_protocol::MediaKind::Video => joney_protocol::MessageKind::Video,
        joney_protocol::MediaKind::Gif => joney_protocol::MessageKind::Gif,
        joney_protocol::MediaKind::Audio => joney_protocol::MessageKind::Audio,
        joney_protocol::MediaKind::Voice => joney_protocol::MessageKind::Voice,
        joney_protocol::MediaKind::Sticker => joney_protocol::MessageKind::Sticker,
        joney_protocol::MediaKind::Document => joney_protocol::MessageKind::Document,
    };
    m.media = Some(joney_protocol::Media {
        kind,
        filename: Some(filename.to_string()),
        state: MediaState::Ready,
        local_path: Some(path.to_string()),
        ..Default::default()
    });
    m
}

/// One send that landed: the id the host gave it.
struct SentId {
    id: String,
}

/// The bridge's own answer, in the one shape `finish_send` takes.
fn from_bridge(
    result: Result<joney_bridge::models::SendResult, joney_bridge::BridgeError>,
) -> Result<SentId, String> {
    result
        .map(|sent| SentId {
            id: sent.message_id,
        })
        .map_err(|e| e.plain())
}

/// The same, for a send: a timeout does not say whether the message went out.
fn from_bridge_send(
    result: Result<joney_bridge::models::SendResult, joney_bridge::BridgeError>,
) -> Result<SentId, String> {
    result
        .map(|sent| SentId {
            id: sent.message_id,
        })
        .map_err(|e| e.send_plain())
}

fn finish_send<F>(
    daemon: &Arc<Daemon>,
    client_id: &str,
    chat_jid: &str,
    result: Result<SentId, String>,
    build: F,
) where
    F: FnOnce(&SentId, Timestamp) -> Message,
{
    match result {
        Ok(sent) => {
            // The bridge does not echo what we send through it, so this row is
            // the only record until someone refetches.
            let message = build(&sent, now_ms());
            // The pending row becomes the real one rather than being deleted beside it: two
            // operations that fail apart leave the message rendered twice on the next start
            // (`docs/plan-pending-rows.md`). `keep_sent` then updates the same row in place.
            if let Err(err) = daemon.store.adopt_message(client_id, &message.id) {
                tracing::warn!(error = %err, client_id = %client_id, "a pending row could not be moved to its real id");
            }
            let message = keep_sent(daemon, message);
            daemon.emit(Event::SendResult {
                client_id: client_id.to_string(),
                ok: true,
                message_id: Some(message.id),
                error: None,
            });
        }
        Err(err) => {
            if let Err(why) = daemon.store.delete_message(client_id) {
                // The row that said "pending" is still there and nothing will take
                // it away now: the send failed and the message never existed.
                tracing::warn!(error = %why, client_id = %client_id, "a failed send left its pending row in the store");
            }
            let _ = chat_jid;
            daemon.emit(Event::SendResult {
                client_id: client_id.to_string(),
                ok: false,
                message_id: None,
                error: Some(err),
            });
        }
    }
}

/// Put a message that just went out where it belongs, as the chat's newest.
fn keep_sent(daemon: &Arc<Daemon>, mut message: Message) -> Message {
    message.from_me = true;
    message.ack = joney_protocol::Ack::Sent;
    if let Some(me) = daemon.me() {
        message.sender_jid = me.jid;
        message.sender_name = me.display_name;
    }
    if let Some(quoted) = message.reply_to.as_deref()
        && let Ok(Some(quoted)) = daemon.store.message(quoted)
    {
        message.reply_preview = quoted.text.map(|t| joney_protocol::one_line(&t, 80));
    }
    if daemon.store.chat(&message.chat_jid).is_ok_and(|c| c.is_none()) {
        // the first thing ever said to somebody
        if let Err(err) = daemon.store.upsert_chat(&joney_protocol::Chat {
            jid: message.chat_jid.clone(),
            kind: ChatKind::of_jid(&message.chat_jid),
            name: link::display_fallback(&message.chat_jid),
            ..Default::default()
        }) {
            tracing::warn!(error = %err, "a chat row could not be stored");
        }
    }
    if let Err(err) = daemon.store.upsert_message(&message) {
        // It went out - the bridge said so - and this copy does not have it. The send result still
        // says ok, because it was sent; this says the local copy is missing.
        tracing::warn!(error = %err, "a message could not be stored");
        daemon.emit(Event::Notice {
            level: NoticeLevel::Warn,
            text: "the message was sent, but this copy could not be saved".into(),
        });
    }
    let text = link::preview_for(&message, daemon.preview_chars());
    if let Err(err) = daemon
        .store
        .set_chat_preview(&message.chat_jid, &text, link::preview_kind_of(&message), message.ts) {
        tracing::warn!(error = %err, "a preview could not be stored");
    }
    if let Ok(Some(chat)) = daemon.store.chat(&message.chat_jid) {
        daemon.emit(Event::ChatUpsert { chat });
    }
    daemon.emit(Event::MessageNew { message: message.clone() });
    message
}

/// How often a pending schedule is looked at. Slow on purpose: the only thing this is for is finding
/// out that a scheduled send failed, and each look is a bridge call.
const SCHEDULE_POLL: std::time::Duration = std::time::Duration::from_secs(300);

/// The schedule ids already reported as failed, so a failure is said once.
///
/// A process-wide cell rather than a field on the daemon: there is one daemon per process, and this
/// is bookkeeping for a background task rather than state anything else reads. A restart forgets it,
/// which can repeat a failure line once; the schedule row keeps the error either way.
static ANNOUNCED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::OnceLock::new();

/// Whether the watcher is running, so a second scheduled send does not start a second one.
static WATCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Look at the schedule list until nothing is pending.
///
/// There is no event for a scheduled send: `infrastructure/whatsapp/webhook_events.go` has 27 names
/// and none is about schedules. A send that fires arrives as an ordinary message, which is what the
/// interface wants; a send that fails arrives as nothing, so the failure has to be found. This is the
/// finding: one bridge call every five minutes, and only while the list has something in it.
fn watch_schedules(daemon: &Arc<Daemon>) {
    use std::sync::atomic::Ordering;
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let weak = Arc::downgrade(daemon);
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(SCHEDULE_POLL).await;
            let Some(daemon) = weak.upgrade() else {
                // The daemon is gone, so the flag has to come back down: it is what stops a second
                // watcher starting, and leaving it set would mean the next daemon in this process
                // never gets one. Production runs one daemon, tests run several.
                WATCHING.store(false, Ordering::SeqCst);
                break;
            };
            let client = daemon.bridge_client();
            let pending = match client.schedules(None).await {
                Ok(rows) => rows,
                // A bridge that cannot answer is not a reason to spin: try again next time.
                Err(_) => continue,
            };
            let announced = ANNOUNCED.get_or_init(Default::default);
            for schedule in &pending {
                if schedule.status != "failed" {
                    continue;
                }
                let mut said = announced.lock().expect("announced mutex poisoned");
                if !said.insert(schedule.id.clone()) {
                    continue;
                }
                drop(said);
                // One local line in the chat it was meant for, and the row keeps the error.
                let mut line = Message::new(
                    format!("schedule-failed-{}", schedule.id),
                    schedule.phone.clone(),
                    now_ms(),
                );
                line.kind = joney_protocol::MessageKind::System;
                line.text = Some(failed_schedule_text(&schedule.last_error));
                line.ack = joney_protocol::Ack::Sent;
                if let Err(err) = daemon.store.upsert_message(&line) {
                    tracing::warn!(error = %err, "a failed schedule could not be written down");
                }
                daemon.emit(Event::MessageNew { message: line });
            }
            let any_pending = pending
                .iter()
                .any(|s| s.status == "active" || s.status == "running");
            if !any_pending {
                // Nothing is pending, so no failed schedule can still be waiting to be announced:
                // the set is cleared rather than left to grow for the life of the process.
                announced.lock().expect("announced mutex poisoned").clear();
                break;
            }
        }
        WATCHING.store(false, Ordering::SeqCst);
    });
}

/// What a chat is told when a scheduled send fails.
///
/// A send that fires arrives as an ordinary message, so the chat shows it with no help from this
/// side. A send that fails arrives as nothing: the only place it exists is the schedules list, and a
/// person looking at the chat cannot tell it apart from a send that has not fired yet. So the chat
/// gets one local line, and the reason when the bridge gave one. Never an empty string: a line that
/// says nothing is worse than no line.
fn failed_schedule_text(last_error: &str) -> String {
    if last_error.is_empty() {
        String::from("a scheduled message failed to send")
    } else {
        format!("a scheduled message failed to send: {last_error}")
    }
}

/// A bridge failure, as something the UI can act on and a person can read.
fn refuse(id: String, err: joney_bridge::BridgeError) -> Reply {
    use joney_bridge::BridgeError as E;
    let code = match &err {
        E::Unreachable(_) => ErrorCode::BridgeUnavailable,
        E::DeviceNotReady { .. } | E::NoDevice => ErrorCode::NotPaired,
        E::RateLimited { .. } => ErrorCode::RateLimited,
        E::Timeout { .. } => ErrorCode::Timeout,
        _ => ErrorCode::BridgeError,
    };
    Reply::err(id, code, err.plain())
}

/// A refusal from the host that holds the session. The code is the bridge's
/// vocabulary - the interface knows one set of codes - and the sentence is the
/// host's own. Keeping this separate from [`refuse`] is what stops a session
/// error being handed to a function that expects a bridge one, which is how the
/// merge broke the build.
fn refuse_session(id: String, err: joney_session::SessionError) -> Reply {
    Reply::err(id, ErrorCode::BridgeError, err.to_string())
}

fn done(id: String, result: Result<(), joney_bridge::BridgeError>) -> Reply {
    match result {
        Ok(()) => Reply::ok_empty(id),
        Err(e) => refuse(id, e),
    }
}

/// What the bridge's `phone` wants: the digits when there are any, and the whole
/// address of a group or a hidden number.
fn number(jid: &str) -> &str {
    match joney_bridge::phone_of(jid) {
        "" => jid,
        phone => phone,
    }
}

/// WhatsApp mutes for eight hours, a week, or for good, which is 0. A little
/// over is still that length: the clock moved while the question was asked.
/// The bridge's webhook patch takes `webhook_events` as one comma-separated string, not a list.
fn webhook_patch(mut patch: serde_json::Value) -> Result<serde_json::Value, String> {
    if !patch.is_object() {
        return Err(String::from("a webhook patch is an object of the fields to change"));
    }
    if let Some(items) = patch.get("webhook_events").and_then(|v| v.as_array()) {
        let mut words: Vec<String> = Vec::new();
        for item in items {
            match item.as_str() {
                Some(word) => words.push(word.to_string()),
                None => {
                    return Err(String::from(
                        "webhook_events is a list of event names, and one of them is not a name",
                    ));
                }
            }
        }
        patch["webhook_events"] = serde_json::Value::String(words.join(","));
    }
    Ok(patch)
}

fn mute_length(seconds: i64) -> i64 {
    // WhatsApp snaps to the nearest of its three lengths, so the boundary between two of them is
    // the midpoint, not the top of the shorter one. Fourteen hours is nearer eight hours than a
    // week, and a row that says "a week" about an eight-hour mute claims a silence that ends six
    // days after the phone's.
    const EIGHT_HOURS: i64 = 28_800;
    const WEEK: i64 = 604_800;
    const YEAR: i64 = 31_536_000;
    match seconds {
        s if s <= (EIGHT_HOURS + WEEK) / 2 => EIGHT_HOURS,
        s if s <= (WEEK + YEAR) / 2 => WEEK,
        _ => 0,
    }
}

/// A label's colour is one of WhatsApp's numbered ones.
fn colour(raw: Option<String>) -> Result<Option<i64>, String> {
    match raw {
        Some(c) => c.trim().parse().map(Some).map_err(|_| format!("a label's colour is a number, not {c:?}")),
        None => Ok(None),
    }
}

/// A status background is `#rrggbb`. The bridge takes `color[1:]` and parses it as hex with the
/// error dropped, so anything else - a name, a short hex, an empty string - posts a black status
/// with nothing said about it.
fn status_background(raw: &str) -> Result<(), String> {
    let bytes = raw.as_bytes();
    if bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(u8::is_ascii_hexdigit) {
        return Ok(());
    }
    Err(format!("a status background is #rrggbb, not {raw:?}"))
}

#[cfg(test)]
mod status_background_tests {
    use super::status_background;

    /// The bridge drops the parse error and posts black, so a bad value has to stop here.
    #[test]
    fn a_background_that_is_not_a_colour_is_refused() {
        assert!(status_background("#1a2b3c").is_ok());
        assert!(status_background("#FFFFFF").is_ok());
        assert!(status_background("red").is_err());
        assert!(status_background("#12345").is_err());
        assert!(status_background("1a2b3c").is_err());
        assert!(status_background("").is_err());
        assert!(status_background("#gggggg").is_err());
    }
}

async fn label(daemon: &Arc<Daemon>, id: String, chat_jid: &str, label_id: &str, on: bool) -> Reply {
    let target = joney_bridge::as_send_target(chat_jid);
    done(id, daemon.bridge_client().chat_label(&target, label_id, on).await)
}

async fn save(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    // Written beside the final name and renamed onto it, so a crash or a full disk
    // leaves either nothing or the whole file, never half a file sitting at a path
    // the store will later treat as all of it. The temporary is in the same
    // directory because a rename is only atomic within one.
    let mut temp = path.as_os_str().to_owned();
    temp.push(".part");
    let temp = std::path::PathBuf::from(temp);
    tokio::fs::write(&temp, bytes).await?;
    match tokio::fs::rename(&temp, path).await {
        Ok(()) => Ok(()),
        Err(err) => {
            // A temporary left behind is litter, not data: it is ours and it is
            // not what anybody asked for.
            let _ = tokio::fs::remove_file(&temp).await;
            Err(err)
        }
    }
}

/// The bridge's name for a chat, or the sentence to say when there is not one to name.
///
/// `as_send_target` puts `@s.whatsapp.net` on anything without an `@` in it, so a blank chat
/// address becomes `@s.whatsapp.net` - an address shaped like a jid, belonging to nobody, and
/// handed to the bridge as though somebody had named it. A blank or a spaced-out address is refused
/// here, before anything is queued, stored or sent. What is left is the bridge's to judge: it is
/// the side that knows which servers exist.
fn target_for(chat_jid: &str) -> Result<String, String> {
    let jid = chat_jid.trim();
    if jid.is_empty() {
        return Err(String::from(
            "no chat was named: a send needs the address of the chat to send to",
        ));
    }
    if jid.chars().any(char::is_whitespace) {
        return Err(String::from(
            "that chat address has a space in it, so it is not one",
        ));
    }
    if jid.split('@').next().unwrap_or("").is_empty() {
        return Err(String::from("that chat address has nothing in front of the @"));
    }
    Ok(joney_bridge::as_send_target(jid))
}

/// A file somebody named, and what to call it on the other side.
async fn read_file(path: &str) -> Result<(Vec<u8>, String), String> {
    // A blank path is not a file that has gone missing: it is a request that never named one, and
    // the operating system's sentence about it - "couldn't read : The system cannot find the path
    // specified" - leaves out the only word that would help.
    if path.trim().is_empty() {
        return Err(String::from("no file was named: give the path of a file that exists"));
    }
    let bytes = tokio::fs::read(path).await.map_err(|e| format!("couldn't read {path}: {e}"))?;
    let name = std::path::Path::new(path).file_name().map(|f| f.to_string_lossy().to_string());
    Ok((bytes, name.unwrap_or_else(|| "file".into())))
}

async fn group_photo(daemon: &Arc<Daemon>, id: String, jid: &str, path: &str) -> Reply {
    match read_file(path).await {
        Ok((bytes, name)) => done(id, daemon.bridge_client().set_group_photo(jid, bytes, &name).await),
        Err(why) => Reply::err(id, ErrorCode::BadRequest, why),
    }
}

/// The members of a group as a table. A name that starts like a formula is one,
/// to a spreadsheet, so it gets a quote in front.
fn roster(list: &[joney_bridge::models::GroupMember]) -> String {
    let cell = |raw: &str| {
        let safe = if raw.starts_with(['=', '+', '-', '@', '\t']) { format!("'{raw}") } else { raw.to_string() };
        format!("\"{}\"", safe.replace('"', "\"\""))
    };
    let mut out = String::from("name,phone,role,jid\n");
    for p in list {
        let role = match (p.is_super_admin, p.is_admin) {
            (true, _) => "owner",
            (_, true) => "admin",
            _ => "member",
        };
        out += &format!("{},{},{role},{}\n", cell(&p.display_name), cell(&p.phone_number), cell(&p.jid));
    }
    out
}

/// Turn the bridge's own JSON into a protocol type, or say that it did not fit.
///
/// The device routes answer shapes the bridge client does not model, so this is where the shape is
/// decided: a bridge that renames a field produces a sentence naming the field, rather than a
/// screen drawing a row of nulls.
fn typed<T: serde::de::DeserializeOwned + serde::Serialize>(id: String, v: serde_json::Value) -> Reply {
    match serde_json::from_value::<T>(v) {
        Ok(t) => Reply::ok(id, t),
        Err(e) => Reply::err(
            id,
            ErrorCode::BridgeError,
            format!("the bridge's answer did not fit this command: {e}"),
        ),
    }
}

fn schedule(s: joney_bridge::models::Schedule) -> joney_protocol::Schedule {
    joney_protocol::Schedule {
        id: s.id,
        message_type: s.message_type,
        phone: s.phone,
        summary: s.summary,
        status: s.status,
        scheduled_at: s.scheduled_at,
        next_run_at: s.next_run_at,
        last_error: s.last_error,
        recurrence: s.recurrence,
        timezone: s.timezone,
        weekdays: s.weekdays,
        day_of_month: s.day_of_month,
        end_at: s.end_at,
        occurrence_limit: s.occurrence_limit,
        occurrence_count: s.occurrence_count,
    }
}

fn channel_subscription(s: joney_bridge::models::LiveUpdates) -> joney_protocol::ChannelSubscription {
    joney_protocol::ChannelSubscription {
        channel_id: s.newsletter_id,
        duration_seconds: s.duration_seconds,
        expires_at: s.expires_at,
        renewed_at: s.renewed_at,
        last_error: s.last_error,
    }
}

fn group_summary(g: joney_bridge::models::GroupSummary) -> joney_protocol::GroupSummary {
    joney_protocol::GroupSummary {
        jid: g.jid,
        name: g.name,
        participant_count: g.participant_count,
    }
}

fn channel_info(n: joney_bridge::models::Newsletter) -> joney_protocol::ChannelInfo {
    let t = n.thread_metadata;
    joney_protocol::ChannelInfo {
        id: n.id,
        name: t.name.text,
        description: t.description.text,
        subscribers: t.subscribers_count.parse().unwrap_or_else(|_| {
            // A count that will not parse is not zero subscribers, but the field
            // is a number; the log is where the difference can be seen.
            tracing::warn!(count = %t.subscribers_count, "a subscriber count did not parse");
            0
        }),
        verified: t.verification.eq_ignore_ascii_case("verified"),
        invite: Some(t.invite).filter(|i| !i.is_empty()),
    }
}

fn channel_posts(page: joney_bridge::models::ChannelPage) -> joney_protocol::ChannelPosts {
    let post = |p: joney_bridge::models::ChannelPost| joney_protocol::ChannelPost {
        message_id: p.message_id,
        ts: joney_bridge::events::parse_ts(&p.timestamp).unwrap_or(0),
        kind: p.kind,
        text: p.text,
        views: p.views_count,
        forwards: p.forwards_count,
        reactions: p.reaction_counts.unwrap_or_default().into_iter().collect(),
    };
    joney_protocol::ChannelPosts {
        posts: page.data.into_iter().map(post).collect(),
        next_before: page.next_before.filter(|n| *n > 0).map(|n| n.to_string()),
    }
}

/// A REST message row, as the daemon's row.
///
/// The REST view is thin: no ack state, no poll, no view-once. Those only ever
/// arrive on the websocket, so a message fetched here is `Sent` and gets its
/// real state when the socket says so.
pub fn wire_to_message(wire: &joney_bridge::models::WireMessage) -> Message {
    let ts = joney_bridge::events::parse_ts(&wire.timestamp).unwrap_or_else(now_ms);
    let mut m = Message::new(wire.id.clone(), wire.chat_jid.clone(), ts);
    m.sender_jid = wire.sender_jid.clone();
    m.sender_name = if wire.sender_display_name.is_empty() {
        link::display_fallback(&wire.sender_jid)
    } else {
        wire.sender_display_name.clone()
    };
    m.from_me = wire.is_from_me;
    m.kind = joney_protocol::kind_from_media_type(wire.media_type.as_deref());
    m.text = (!wire.content.is_empty()).then(|| wire.content.clone());
    m.reactions = wire
        .reactions
        .iter()
        .map(|r| joney_protocol::Reaction {
            emoji: r.emoji.clone(),
            sender_jid: r.sender_jid.clone(),
            sender_name: r.sender_display_name.clone(),
            ts: joney_bridge::events::parse_ts(&r.timestamp).unwrap_or(ts),
        })
        .collect();
    if let Some(context) = &wire.context_metadata
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(context)
    {
        m.reply_to = v
            .get("replied_to_id")
            .and_then(|x| x.as_str())
            .map(str::to_string);
    }
    if m.kind.has_media() {
        m.media = Some(joney_protocol::Media {
            kind: match m.kind {
                joney_protocol::MessageKind::Image => joney_protocol::MediaKind::Image,
                joney_protocol::MessageKind::Video => joney_protocol::MediaKind::Video,
                joney_protocol::MessageKind::Gif => joney_protocol::MediaKind::Gif,
                joney_protocol::MessageKind::Voice => joney_protocol::MediaKind::Voice,
                joney_protocol::MessageKind::Audio => joney_protocol::MediaKind::Audio,
                joney_protocol::MessageKind::Sticker => joney_protocol::MediaKind::Sticker,
                _ => joney_protocol::MediaKind::Document,
            },
            filename: wire.filename.clone(),
            bytes: wire.file_length.unwrap_or(0),
            state: MediaState::Remote,
            ..Default::default()
        });
    }
    m
}

/// Download one message's media: ask the bridge to fetch it, then pull the bytes
/// and keep them. Only ever called because the user opened or asked for it.
async fn download_media(
    daemon: &Arc<Daemon>,
    chat_jid: &str,
    message_id: &str,
    want: MediaWant,
) -> anyhow::Result<()> {
    // A sidecar session fetches its own media: it holds the message proto and
    // the keys, so the bytes never travel through the bridge.
    if daemon.session.name() == "sidecar" {
        let fetched = daemon
            .session
            .download_media(chat_jid, message_id)
            .await
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let path = fetched.path;
        let size = fetched.size;
        let mut media = daemon
            .store
            .message(message_id)?
            .and_then(|m| m.media)
            .unwrap_or_default();
        media.state = MediaState::Ready;
        media.bytes = size.max(0) as u64;
        media.local_path = Some(path);
        daemon.store.set_media(message_id, &media)?;
        daemon.emit(Event::MediaReady {
            message_id: message_id.to_string(),
            chat_jid: chat_jid.to_string(),
            media,
        });
        return Ok(());
    }

    let client = daemon.bridge_client();
    let target = joney_bridge::as_send_target(chat_jid);
    daemon.emit(Event::MediaProgress {
        message_id: message_id.to_string(),
        chat_jid: chat_jid.to_string(),
        percent: 5,
    });
    let info = client.download_media(message_id, &target).await?;
    let dir = daemon_media_dir(daemon).join(sanitise(chat_jid));
    tokio::fs::create_dir_all(&dir).await?;
    // The message id leads the name: two people sending "photo.jpg" must not
    // overwrite each other, and a file's identity is the message it came with.
    let filename = if info.filename.is_empty() {
        format!("{}.bin", sanitise(message_id))
    } else {
        format!("{}-{}", sanitise(message_id), sanitise(&info.filename))
    };
    let path = dir.join(filename);
    // Streamed into a temporary beside the name and renamed when it is whole, so a
    // download that stops halfway leaves nothing that looks like a whole file. It
    // goes to disk as it arrives rather than through memory: a video is not a chat
    // message, and holding one whole is the largest allocation the daemon would
    // ever make.
    let mut temp = path.as_os_str().to_owned();
    temp.push(".part");
    let temp = std::path::PathBuf::from(temp);
    let written = match client.fetch_to_file(&info.file_url, &temp).await {
        Ok(written) => written,
        Err(err) => {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(err.into());
        }
    };
    tokio::fs::rename(&temp, &path).await?;

    let mut media = daemon
        .store
        .message(message_id)?
        .and_then(|m| m.media)
        .unwrap_or_default();
    media.state = MediaState::Ready;
    media.bytes = written;
    media.local_path = Some(path.to_string_lossy().to_string());
    if media.mime.is_empty() {
        media.mime = info.media_type.clone();
    }
    let _ = want;
    daemon.store.set_media(message_id, &media)?;
    // The cache has a cap, and this is the moment it can have grown past it. The row is written
    // first: a file with no row is the one case the sweep could delete too eagerly, so it never
    // exists for longer than this line.
    crate::cache::prune(daemon).await;
    daemon.emit(Event::MediaReady {
        message_id: message_id.to_string(),
        chat_jid: chat_jid.to_string(),
        media,
    });
    Ok(())
}

/// A boolean that arrived as a string, the way a settings screen sends it.
fn truthy(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "true" | "1" | "on" | "yes")
}

/// One participant change, whichever of the four it is.
async fn group_change(
    daemon: &Arc<Daemon>,
    id: String,
    jid: &str,
    participants: &[String],
    action: joney_bridge::models::GroupAction,
    send_invite: bool,
) -> Reply {
    if participants.is_empty() {
        return Reply::err(id, ErrorCode::BadRequest, "no participants named");
    }
    let client = daemon.bridge_client();
    match client.group_update_participants(jid, participants, action, send_invite).await {
        // it all "works" even when WhatsApp turned somebody away
        Ok(results) => {
            let refused = results.iter().filter(|r| !r.status.is_empty() && r.status != "success");
            let refused: Vec<String> = refused
                .map(|r| format!("{}: {}", link::display_fallback(&r.participant), r.message))
                .collect();
            if refused.is_empty() {
                Reply::ok_empty(id)
            } else {
                Reply::err(id, ErrorCode::BridgeError, refused.join("; "))
            }
        }
        Err(e) => refuse(id, e),
    }
}

/// Bytes and file count under a directory.
fn dir_size(dir: &std::path::Path) -> (u64, u64) {
    let mut bytes = 0u64;
    let mut files = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (0, 0);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let (b, f) = dir_size(&path);
            bytes += b;
            files += f;
        } else if let Ok(meta) = entry.metadata() {
            bytes += meta.len();
            files += 1;
        }
    }
    (bytes, files)
}

fn avatar_dir(daemon: &Arc<Daemon>) -> std::path::PathBuf {
    daemon_media_dir(daemon).join("avatars")
}

fn daemon_media_dir(daemon: &Arc<Daemon>) -> std::path::PathBuf {
    daemon
        .config
        .read()
        .map(|c| c.media_dir())
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
}

/// Strip anything that would make a file name interesting on Windows.
fn sanitise(raw: &str) -> String {
    raw.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '@' => '_',
            c => c,
        })
        .collect()
}

fn participant(p: joney_bridge::models::GroupMember) -> GroupParticipant {
    GroupParticipant {
        jid: p.jid,
        name: p.display_name,
        is_admin: p.is_admin,
        is_super_admin: p.is_super_admin,
    }
}

fn group_info(g: joney_bridge::models::GroupInfo, members: Vec<joney_bridge::models::GroupMember>) -> GroupInfo {
    GroupInfo {
        jid: g.jid,
        name: g.name,
        topic: (!g.topic.is_empty()).then_some(g.topic),
        participant_count: g.participant_count,
        admin_count: g.admin_count,
        is_locked: g.is_locked,
        is_announce: g.is_announce,
        is_ephemeral: g.is_ephemeral,
        disappearing_secs: g.disappearing_timer,
        is_join_approval_required: g.is_join_approval_required,
        member_add_mode: (!g.member_add_mode.is_empty()).then_some(g.member_add_mode),
        is_parent: g.is_parent,
        linked_parent_jid: (!g.linked_parent_jid.is_empty()).then_some(g.linked_parent_jid),
        participants: members.into_iter().map(participant).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutes_are_one_of_three_lengths() {
        assert_eq!(mute_length(28_799), 28_800);
        assert_eq!(mute_length(28_801), 28_800);
        assert_eq!(mute_length(7 * 86_400 - 1), 604_800);
        assert_eq!(mute_length(10 * 365 * 86_400), 0);
    }

    #[test]
    fn a_roster_is_a_table_and_not_a_program() {
        let member = joney_bridge::models::GroupMember {
            jid: "1@s.whatsapp.net".into(),
            display_name: "=1+1 \"x\"".into(),
            is_admin: true,
            ..Default::default()
        };
        let table = roster(&[member]);
        assert_eq!(table.lines().nth(1), Some(r#""'=1+1 ""x""","",admin,"1@s.whatsapp.net""#));
    }

    #[test]
    fn file_names_cannot_escape_their_directory() {
        assert_eq!(sanitise("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(sanitise("a@b.com"), "a_b.com");
        assert_eq!(sanitise("report.pdf"), "report.pdf");
    }
}

#[cfg(test)]
mod schedule_failure_tests {
    use super::failed_schedule_text;

    #[test]
    fn a_failed_schedule_line_says_so_and_carries_the_reason() {
        assert_eq!(
            failed_schedule_text(""),
            "a scheduled message failed to send",
            "a failure with no reason still has to say what happened"
        );
        assert_eq!(
            failed_schedule_text("the bridge said 429"),
            "a scheduled message failed to send: the bridge said 429",
            "and the reason, when there is one, is the part a person needs"
        );
    }
}

#[cfg(test)]
mod target_tests {
    use super::target_for;

    /// A blank chat is not an address: it used to become `@s.whatsapp.net`, which is shaped like
    /// one and belongs to nobody.
    #[test]
    fn a_blank_chat_has_no_target() {
        assert!(target_for("").is_err());
        assert!(target_for("   ").is_err());
        assert!(target_for("@s.whatsapp.net").is_err());
    }

    /// A guard rather than a proof: this passes with or without the refusal above, because
    /// `as_send_target` does the same thing to a real address either way. What it protects is the
    /// other failure - a check that refuses too much - which no other test would catch.
    #[test]
    fn a_real_chat_keeps_its_shape() {
        assert_eq!(target_for("919812345678").expect("a number"), "919812345678@s.whatsapp.net");
        assert_eq!(
            target_for(" 120363012345678901@g.us ").expect("a group"),
            "120363012345678901@g.us"
        );
        assert_eq!(
            target_for("910000000001@s.whatsapp.net\n").expect("a trailing newline"),
            "910000000001@s.whatsapp.net"
        );
    }
}
