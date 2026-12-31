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
    Account, AccountState, ChatList, Command, Contact, DaemonStatus, ErrorCode, Event, GroupInfo,
    GroupParticipant, MediaState, MediaWant, Message, MessagePage, Pairing, Reply, Timestamp,
};

use joney_bridge::models::GroupAction;

use crate::link;
use crate::state::{Daemon, now_ms};

/// What calls would actually cost. Kept as one string so every place that
/// declares them says the same thing, and so the claim is reviewable in one spot.
const CALLS_NOT_BUILT: &str = "calls are declared and not built. A real call needs WhatsApp's call signalling and an SRTP/DTLS media path, neither of which any library in this stack implements; whatsmeow parses incoming call events and can reject, and that is all. Weeks to months for 1:1 audio, with real risk to the account.";

/// One group as a sidecar session sees it, in the shape the card draws. Member
/// names come from the address book the sync brought in, because the group does
/// not carry them.
/// A label's colour as WhatsApp numbers it, 0 to 19. Nothing said is 0, the
/// first colour; anything that is not one of those numbers is refused rather
/// than guessed at, because a wrong colour is a label that looks wrong to
/// everyone who sees it.
/// Keep this account's own answer on a poll, and say so. WhatsApp sends a vote
/// back encrypted, so the only votes this client can state are the ones it just
/// cast: the row is written from the answer that went out, not from a guess
/// about anyone else's.
fn record_own_votes(
    daemon: &Arc<Daemon>,
    chat_jid: &str,
    message_id: &str,
    my_votes: Vec<String>,
) {
    if let Ok(Some(mut message)) = daemon.store.message(message_id)
        && message.chat_jid == chat_jid
    {
        if let Some(poll) = &mut message.poll {
            poll.my_votes = my_votes.clone();
        }
        let _ = daemon.store.upsert_message(&message);
    }
    daemon.emit(Event::PollVotesChanged {
        chat_jid: chat_jid.to_string(),
        message_id: message_id.to_string(),
        my_votes,
    });
}
/// An id names a message only inside its own chat. A command that carries both
/// and acts on the id alone would reach a different conversation than the one it
/// was given, so the arms that do check the pair first. An id the store has
/// never seen passes: it may still be a message the host knows and this device
/// does not.
fn in_another_chat(daemon: &Daemon, chat_jid: &str, message_id: &str) -> bool {
    matches!(
        daemon.store.message(message_id),
        Ok(Some(message)) if message.chat_jid != chat_jid
    )
}


fn label_color(color: Option<&str>) -> Option<i32> {
    match color {
        None => Some(0),
        Some(text) => text
            .trim()
            .parse::<i32>()
            .ok()
            .filter(|number| (0..=19).contains(number)),
    }
}

async fn sidecar_group_info(daemon: &Daemon, jid: &str) -> Result<GroupInfo, String> {
    let group = match daemon.session.group_info(jid).await {
        Ok(group) => group,
        Err(e) => return Err(e.to_string()),
    };
    let participants: Vec<GroupParticipant> = group
        .participants
        .iter()
        .map(|p| GroupParticipant {
            jid: p.jid.clone(),
            name: daemon
                .store
                .contact_name(&p.jid)
                .ok()
                .flatten()
                .unwrap_or_default(),
            is_admin: p.admin,
            is_super_admin: false,
        })
        .collect();
    let admins = participants.iter().filter(|p| p.is_admin).count();
    Ok(GroupInfo {
        jid: group.jid,
        name: group.subject,
        topic: Some(group.topic.clone()).filter(|topic| !topic.trim().is_empty()),
        participant_count: participants.len() as u32,
        admin_count: admins as u32,
        is_locked: group.locked,
        is_announce: group.announce,
        is_join_approval_required: group.join_approval,
        member_add_mode: Some(group.member_add_mode.clone())
            .filter(|mode| !mode.is_empty()),
        is_ephemeral: group.disappearing_secs > 0,
        disappearing_secs: i64::from(group.disappearing_secs),
        is_parent: false,
        linked_parent_jid: None,
        participants,
    })
}

/// Add, remove, promote or demote people in a group through the session, and
/// answer the group as the server reports it afterwards. One helper for the four
/// arms: they differ only in the word the sidecar takes.
async fn group_members(
    id: String,
    daemon: Arc<Daemon>,
    jid: String,
    action: &'static str,
    participants: Vec<String>,
) -> Reply {
    match daemon.session.group_members(&jid, action, &participants).await {
        // The change landed, so the answer is the group as the server now reports
        // it rather than the member list the change asked for: the card already
        // draws a GroupInfo, and one reply path means no second branch in the UI
        // that patches a member list in place. One extra round trip.
        Ok(_) => match sidecar_group_info(&daemon, &jid).await {
            Ok(group) => Reply::ok(id, group),
            // The change happened even though the group could not be read back,
            // so the sentence says that rather than failing as if nothing had.
            Err(e) => Reply::err(
                id,
                ErrorCode::BridgeError,
                format!("the change went through, but the group could not be read back · {e}"),
            ),
        },
        Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
    }
}

/// Answer one command.
pub async fn handle(daemon: Arc<Daemon>, id: String, command: Command) -> Reply {
    match command {
        Command::Subscribe => Reply::ok_empty(id),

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
                        let _ = link::refresh_chats(&d).await;
                    });
                }
                Reply::ok(id, ChatList { chats })
            }
            Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
        },

        Command::ChatGet { chat_jid } => match daemon.store.chat(&chat_jid) {
            Ok(Some(chat)) => Reply::ok(id, chat),
            Ok(None) => Reply::err(id, ErrorCode::NotFound, "no such chat"),
            Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
        },

        Command::LoadMessages {
            chat_jid,
            before,
            limit,
        } => {
            let limit = limit.clamp(1, 500);
            let (messages, has_more) = match daemon.store.messages(&chat_jid, before.as_deref(), limit)
            {
                Ok(v) => v,
                Err(e) => return Reply::err(id, ErrorCode::Store, e.to_string()),
            };
            let from_store = !messages.is_empty();

            // A single message is how the list asks for one row's preview, and
            // it must never touch the network on its own: that would be a fetch
            // for a row the user may never look at.
            if limit == 1 && !messages.is_empty() {
                return Reply::ok(
                    id,
                    MessagePage {
                        messages,
                        has_more,
                        from_store: true,
                    },
                );
            }

            // A channel's two numbers are a separate call: the chat endpoint does
            // not carry them. Only the bridge session has the newsletter routes,
            // so the sidecar says nothing rather than failing.
            if chat_jid.ends_with("@newsletter") && daemon.session.name() != "sidecar" {
                let d = daemon.clone();
                let jid = chat_jid.clone();
                tokio::spawn(async move {
                    if let Err(err) = fetch_channel_counters(&d, &jid).await {
                        tracing::debug!(error = %err, chat = %jid, "could not read a channel's counters");
                    }
                });
            }

            // Empty window: fill it from the bridge in the background and tell
            // the UI when it lands. The reply stays instant.
            if messages.is_empty() && before.is_none() {
                let d = daemon.clone();
                let jid = chat_jid.clone();
                tokio::spawn(async move {
                    if let Err(err) = fetch_window(&d, &jid, limit).await {
                        tracing::warn!(error = %err, chat = %jid, "could not fetch messages");
                        d.emit(Event::Notice {
                            level: joney_protocol::NoticeLevel::Error,
                            text: format!("couldn't load messages · {err}"),
                        });
                    }
                });
            }

            Reply::ok(
                id,
                MessagePage {
                    messages,
                    has_more,
                    from_store,
                },
            )
        }

        // Asking the phone for older messages is a bridge call and nothing
        // else: the sidecar keeps what the history sync gave it, and a linked
        // device that was not sent a conversation has no way to ask for it.
        Command::LoadOlder { .. } if daemon.session.name() == "sidecar" => Reply::err(
            id,
            ErrorCode::Unsupported,
            "asking the phone for older messages needs a bridge session: the sidecar has no frame for it and keeps only what the history sync sent",
        ),

        Command::LoadOlder { chat_jid, count } => {
            let client = daemon.bridge_client();
            match client.request_history(&chat_jid, count.clamp(1, 500)).await {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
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
            // A reply quotes a message in the conversation it answers. An id
            // names a message only inside its own chat, so a quote from another
            // one would draw that message's sender and words above this message
            // in a conversation they never belonged to. Refused before anything
            // is stored, so no optimistic row is left waiting for a send that
            // never happened.
            if let Some(quoted_id) = reply_to.as_deref()
                && let Ok(Some(quoted)) = daemon.store.message(quoted_id)
                && quoted.chat_jid != chat_jid
            {
                return Reply::err(id, ErrorCode::NotFound, "that message is not in that chat");
            }
            let ts = now_ms();
            let mut optimistic = Message::new(client_id.clone(), chat_jid.clone(), ts);
            optimistic.from_me = true;
            optimistic.text = Some(text.clone());
            optimistic.reply_to = reply_to.clone();
            optimistic.ack = joney_protocol::Ack::Pending;
            let _ = daemon.store.upsert_message(&optimistic);
            daemon.emit(Event::SendQueued {
                client_id: client_id.clone(),
                chat_jid: chat_jid.clone(),
            });

            // A plain text and a reply both go through whichever host holds the
            // session. Mentions are the one thing left on the bridge's call,
            // because the sidecar's send_text has no field for them.
            // A reply quotes the message it answers, so the quoted message's
            // sender and body go with it: WhatsApp draws them above the message,
            // and no host keeps a copy of the quoted body.
            let result = if let Some(quoted_id) = reply_to.clone() {
                let quoted = daemon.store.message(&quoted_id).ok().flatten();
                let sender = quoted
                    .as_ref()
                    .map(|m| m.sender_jid.clone())
                    .unwrap_or_default();
                let body = quoted
                    .as_ref()
                    .and_then(|m| m.text.clone())
                    .unwrap_or_default();
                daemon
                    .session
                    .send_reply(&chat_jid, &text, &quoted_id, &sender, &body, &client_id)
                    .await
                    .map(|sent| SentId { id: sent.id })
                    .map_err(|e| e.to_string())
            } else if mentions.is_empty() {
                daemon
                    .session
                    .send_text(&chat_jid, &text, &client_id)
                    .await
                    .map(|sent| SentId { id: sent.id })
                    .map_err(|e| e.to_string())
            } else {
                let client = daemon.bridge_client();
                let target = joney_bridge::as_send_target(&chat_jid);
                from_bridge(
                    client
                        .send_text(&target, &text, reply_to.as_deref(), mentions, None)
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
            // A sidecar session sends the file itself. A reply or a view-once
            // message still needs the bridge's richer call, so those fall through
            // to the path below.
            if daemon.session.name() == "sidecar" && reply_to.is_none() && !view_once {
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
            let (endpoint, field) = match kind {
                joney_protocol::MediaKind::Image => ("/send/image", "image"),
                joney_protocol::MediaKind::Video | joney_protocol::MediaKind::Gif => {
                    ("/send/video", "video")
                }
                joney_protocol::MediaKind::Audio | joney_protocol::MediaKind::Voice => {
                    ("/send/audio", "audio")
                }
                joney_protocol::MediaKind::Sticker => ("/send/sticker", "sticker"),
                joney_protocol::MediaKind::Document => ("/send/file", "file"),
            };
            daemon.emit(Event::SendQueued {
                client_id: client_id.clone(),
                chat_jid: chat_jid.clone(),
            });
            let client = daemon.bridge_client();
            let target = joney_bridge::as_send_target(&chat_jid);
            let result = client
                .send_media(
                    endpoint,
                    field,
                    &target,
                    bytes,
                    &filename,
                    caption.as_deref(),
                    reply_to.as_deref(),
                    view_once,
                    voice_note,
                )
                .await;
            let cap = caption.clone();
            let fname = filename.clone();
            let row_jid = chat_jid.clone();
            finish_send(&daemon, &client_id, &chat_jid, from_bridge(result), move |sent, ts| {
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
            if in_another_chat(&daemon, &chat_jid, &message_id) {
                return Reply::err(id, ErrorCode::NotFound, "that message is not in that chat");
            }
            // A reaction goes through whichever host holds the session: the
            // sidecar builds it with whatsmeow, the bridge has its own call.
            let result = if daemon.session.name() == "sidecar" {
                daemon
                    .session
                    .react_message(&chat_jid, &message_id, &emoji)
                    .await
                    .map_err(|e| e.to_string())
            } else {
                let client = daemon.bridge_client();
                let target = joney_bridge::as_send_target(&chat_jid);
                client
                    .message_react(&message_id, &target, &emoji)
                    .await
                    .map_err(|e| e.to_string())
            };
            match result {
                Ok(()) => {
                    // Reflect it locally at once; the host's own event will
                    // arrive later and overwrite the same row.
                    let me = daemon
                        .accounts()
                        .first()
                        .map(|a| a.jid.clone())
                        .unwrap_or_default();
                    let _ = daemon
                        .store
                        .set_reaction(&message_id, &me, "you", &emoji, now_ms());
                    if let Ok(reactions) = daemon.store.reactions(&message_id) {
                        daemon.emit(Event::ReactionChanged {
                            message_id,
                            chat_jid,
                            reactions,
                        });
                    }
                    Reply::ok_empty(id)
                }
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e),
            }
        }

        Command::Unreact {
            chat_jid,
            message_id,
        } => {
            if in_another_chat(&daemon, &chat_jid, &message_id) {
                return Reply::err(id, ErrorCode::NotFound, "that message is not in that chat");
            }
            // Taking a reaction off is the same call with no emoji.
            let result = if daemon.session.name() == "sidecar" {
                daemon
                    .session
                    .react_message(&chat_jid, &message_id, "")
                    .await
                    .map_err(|e| e.to_string())
            } else {
                let client = daemon.bridge_client();
                let target = joney_bridge::as_send_target(&chat_jid);
                client
                    .message_react(&message_id, &target, "")
                    .await
                    .map_err(|e| e.to_string())
            };
            match result {
                Ok(()) => {
                    let me = daemon
                        .accounts()
                        .first()
                        .map(|a| a.jid.clone())
                        .unwrap_or_default();
                    let _ = daemon
                        .store
                        .set_reaction(&message_id, &me, "you", "", now_ms());
                    if let Ok(reactions) = daemon.store.reactions(&message_id) {
                        daemon.emit(Event::ReactionChanged {
                            message_id,
                            chat_jid,
                            reactions,
                        });
                    }
                    Reply::ok_empty(id)
                }
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::Edit {
            chat_jid,
            message_id,
            text,
        } => {
            // An edit goes through whichever host holds the session: the
            // sidecar builds it with whatsmeow, the bridge has its own call.
            // This arm called the bridge client directly once, which meant an
            // edit on the host this client actually runs never left the machine.
            let trimmed = text.trim_end().to_string();
            if trimmed.trim().is_empty() {
                return Reply::err(id, ErrorCode::BadRequest, "an edit needs some text");
            }
            if in_another_chat(&daemon, &chat_jid, &message_id) {
                return Reply::err(id, ErrorCode::NotFound, "that message is not in that chat");
            }
            let result = if daemon.session.name() == "sidecar" {
                daemon
                    .session
                    .edit_message(&chat_jid, &message_id, &trimmed)
                    .await
                    .map_err(|e| e.to_string())
            } else {
                let client = daemon.bridge_client();
                let target = joney_bridge::as_send_target(&chat_jid);
                client
                    .message_edit(&message_id, &target, &trimmed)
                    .await
                    .map_err(|e| e.to_string())
            };
            match result {
                Ok(()) => {
                    let at = now_ms();
                    let _ = daemon.store.edit_text(&message_id, &trimmed, at);
                    crate::session_link::refresh_preview(&daemon, &chat_jid);
                    daemon.emit(Event::MessageEdit {
                        id: message_id,
                        chat_jid,
                        text: trimmed,
                        edited_at: at,
                    });
                    Reply::ok_empty(id)
                }
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e),
            }
        }

        Command::Revoke {
            chat_jid,
            message_id,
        } => {
            if in_another_chat(&daemon, &chat_jid, &message_id) {
                return Reply::err(id, ErrorCode::NotFound, "that message is not in that chat");
            }
            // Taking a message back from everyone goes through whichever host
            // holds the session: the sidecar builds the revoke with whatsmeow,
            // the bridge has its own call.
            let result = if daemon.session.name() == "sidecar" {
                daemon
                    .session
                    .revoke_message(&chat_jid, &message_id)
                    .await
                    .map_err(|e| e.to_string())
            } else {
                let client = daemon.bridge_client();
                let target = joney_bridge::as_send_target(&chat_jid);
                client
                    .message_revoke(&message_id, &target)
                    .await
                    .map_err(|e| e.to_string())
            };
            match result {
                Ok(()) => {
                    let _ = daemon.store.mark_revoked(&message_id);
                    crate::session_link::refresh_preview(&daemon, &chat_jid);
                    daemon.emit(Event::MessageRevoked {
                        id: message_id,
                        chat_jid,
                    });
                    Reply::ok_empty(id)
                }
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e),
            }
        }

        Command::DeleteLocal {
            chat_jid,
            message_id,
        } => {
            if in_another_chat(&daemon, &chat_jid, &message_id) {
                return Reply::err(id, ErrorCode::NotFound, "that message is not in that chat");
            }
            // "Delete for me" is local by definition, but the bridge keeps the
            // row too; telling it keeps a later refetch from bringing it back.
            // A sidecar daemon has no bridge to tell, and the tombstone in this
            // store is what keeps the row out of view.
            if daemon.session.name() == "sidecar" {
                return match daemon.store.mark_message_deleted(&message_id) {
                    Ok(true) => {
                        crate::session_link::refresh_preview(&daemon, &chat_jid);
                        daemon.emit(Event::MessageDeleted {
                            id: message_id,
                            chat_jid,
                        });
                        Reply::ok_empty(id)
                    }
                    Ok(false) => Reply::err(
                        id,
                        ErrorCode::NotFound,
                        "that message is not on this device",
                    ),
                    Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
                };
            }
            let client = daemon.bridge_client();
            let target = joney_bridge::as_send_target(&chat_jid);
            // The message goes from this device whether or not the account is
            // told, so a refusal is not something to fail the press over - but
            // it is why a message can come back, so the log keeps it.
            if let Err(err) = client.message_delete(&message_id, &target).await {
                tracing::warn!(
                    error = %err,
                    chat = %chat_jid,
                    message = %message_id,
                    "the account was not told the message was deleted"
                );
            }
            match daemon.store.delete_message(&message_id) {
                Ok(()) => {
                    crate::session_link::refresh_preview(&daemon, &chat_jid);
                    daemon.emit(Event::MessageDeleted {
                        id: message_id,
                        chat_jid,
                    });
                    Reply::ok_empty(id)
                }
                Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
            }
        }

        Command::Star {
            chat_jid,
            message_id,
            on,
        } => {
            if in_another_chat(&daemon, &chat_jid, &message_id) {
                return Reply::err(id, ErrorCode::NotFound, "that message is not in that chat");
            }
            // Starred is joney's own set: the bridge accepts a star but never
            // lists one, so a bridge round trip would only add latency.
            match daemon.store.set_star(&message_id, on) {
                // The answer names the message it changed and where the star
                // ended up, so a list that asked can tell this answer from every
                // other one and drop the row only when the store agrees.
                Ok(()) => Reply::ok(
                    id,
                    serde_json::json!({ "message_id": message_id, "starred": on }),
                ),
                Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
            }
        }

        Command::Forward {
            chat_jid,
            message_id,
            to_jid,
        } => {
            if in_another_chat(&daemon, &chat_jid, &message_id) {
                return Reply::err(id, ErrorCode::NotFound, "that message is not in that chat");
            }
            let message = match daemon.store.message(&message_id) {
                Ok(Some(m)) => m,
                Ok(None) => return Reply::err(id, ErrorCode::NotFound, "no such message"),
                Err(e) => return Reply::err(id, ErrorCode::Store, e.to_string()),
            };
            // A sidecar session forwards text: the sidecar's send carries the
            // forwarded mark, so the message arrives saying where it came from.
            // A photo or a file would have to be re-uploaded, and nothing here
            // does that yet, so it is refused rather than sent unmarked.
            if daemon.session.name() == "sidecar" {
                // A file is forwarded by sending it again, which is what
                // WhatsApp does: the sidecar uploads it and marks it forwarded.
                // The bytes have to be on this device, or there is nothing to
                // send.
                let file = message.media.as_ref().and_then(|media| {
                    media
                        .local_path
                        .clone()
                        .map(|path| (path, media.kind, media.filename.clone()))
                });
                let text = message.text.clone().unwrap_or_default();
                if file.is_none() && text.trim().is_empty() {
                    return Reply::err(
                        id,
                        ErrorCode::BadRequest,
                        "that message has nothing to forward: it has no text, and its file is not on this device",
                    );
                }
                let mut failures = Vec::new();
                for target in &to_jid {
                    let client_id = format!("forward-{message_id}-{target}");
                    let sent = match &file {
                        Some((path, kind, filename)) => {
                            let kind_str = serde_json::to_value(kind)
                                .ok()
                                .and_then(|v| v.as_str().map(str::to_string))
                                .unwrap_or_else(|| "document".into());
                            // The caption travels with the file; a photo's
                            // filename is not a caption.
                            let _ = filename;
                            daemon
                                .session
                                .forward_media(target, path, &kind_str, &text, &client_id)
                                .await
                                .map(|_| ())
                        }
                        None => daemon
                            .session
                            .forward_text(target, &text, &client_id)
                            .await
                            .map(|_| ()),
                    };
                    if let Err(e) = sent {
                        failures.push(format!("{target}: {e}"));
                    }
                }
                return if failures.is_empty() {
                    Reply::ok_empty(id)
                } else {
                    Reply::err(id, ErrorCode::BridgeError, failures.join("; "))
                };
            }

            let client = daemon.bridge_client();
            let mut failures = Vec::new();
            for target in to_jid {
                let to = joney_bridge::as_send_target(&target);
                let result = match &message.media {
                    Some(media) if media.state == MediaState::Ready => {
                        match media.local_path.as_ref() {
                            Some(path) => match tokio::fs::read(path).await {
                                Ok(bytes) => {
                                    let filename = media
                                        .filename
                                        .clone()
                                        .unwrap_or_else(|| "file".to_string());
                                    let (endpoint, field) = media_endpoint(media.kind);
                                    client
                                        .send_media(
                                            endpoint,
                                            field,
                                            &to,
                                            bytes,
                                            &filename,
                                            message.text.as_deref(),
                                            None,
                                            false,
                                            false,
                                        )
                                        .await
                                        .map(|_| ())
                                }
                                Err(e) => Err(joney_bridge::BridgeError::Unreachable(
                                    e.to_string(),
                                )),
                            },
                            None => Err(joney_bridge::BridgeError::Unreachable(
                                "media is not on disk yet".into(),
                            )),
                        }
                    }
                    _ => client
                        .send_text(&to, message.text.as_deref().unwrap_or(""), None, vec![], None)
                        .await
                        .map(|_| ()),
                };
                if let Err(e) = result {
                    failures.push(format!("{target}: {e}"));
                }
            }
            let _ = chat_jid;
            if failures.is_empty() {
                Reply::ok_empty(id)
            } else {
                Reply::err(id, ErrorCode::BridgeError, failures.join("; "))
            }
        }

        // -- receipts ---------------------------------------------------
        Command::MarkRead {
            chat_jid,
            up_to_message_id,
        } => {
            let at = now_ms();
            let _ = daemon.store.set_chat_flags(
                &chat_jid,
                None,
                None,
                None,
                Some(false),
                Some(Some(0)),
                Some(at),
            );
            // A read receipt names the messages it covers, so the sidecar needs
            // the message that was read up to and who sent it. Without one there
            // is nothing to receipt: the chat is cleared here and no claim is
            // made to the server.
            if daemon.session.name() == "sidecar" {
                if let Some(up_to) = up_to_message_id.clone() {
                    // A receipt names the messages it covers, and WhatsApp keeps
                    // one per sender. Sending only the newest id, which is what
                    // this did, leaves every message before it unread on the
                    // other person's phone.
                    let page = daemon
                        .store
                        .messages(&chat_jid, None, 200)
                        .map(|(messages, _)| messages)
                        .unwrap_or_default();
                    let newest_ts = page
                        .iter()
                        .find(|message| message.id == up_to)
                        .map(|message| message.ts);
                    let mut by_sender: std::collections::BTreeMap<
                        String,
                        (Vec<String>, i64),
                    > = std::collections::BTreeMap::new();
                    for message in &page {
                        if message.from_me {
                            continue;
                        }
                        if let Some(newest_ts) = newest_ts
                            && message.ts > newest_ts
                        {
                            continue;
                        }
                        let entry = by_sender
                            .entry(message.sender_jid.clone())
                            .or_insert_with(|| (Vec::new(), message.ts));
                        entry.0.push(message.id.clone());
                        if message.ts > entry.1 {
                            entry.1 = message.ts;
                        }
                    }
                    if by_sender.is_empty() {
                        // The page does not hold anything unread: the one id is
                        // still the honest thing to send.
                        let (sender, ts) = match daemon.store.message(&up_to) {
                            Ok(Some(message)) => (message.sender_jid, message.ts),
                            _ => (String::new(), at),
                        };
                        if let Err(err) =
                            daemon.session.mark_read(&chat_jid, &[up_to], &sender, ts).await
                        {
                            tracing::warn!(
                                error = %err,
                                chat = %chat_jid,
                                "the read receipt did not go"
                            );
                        }
                    } else {
                        for (sender, (mut ids, ts)) in by_sender {
                            // The page comes newest first; a receipt reads better
                            // oldest first, which is the order they were sent in.
                            ids.reverse();
                            if let Err(err) =
                                daemon.session.mark_read(&chat_jid, &ids, &sender, ts).await
                            {
                                tracing::warn!(
                                    error = %err,
                                    chat = %chat_jid,
                                    "a read receipt did not go"
                                );
                            }
                        }
                    }
                }
            } else {
                let client = daemon.bridge_client();
                let target = joney_bridge::as_send_target(&chat_jid);
                if let Err(err) = client.chat_read(&target, true).await {
                    tracing::warn!(
                        error = %err,
                        chat = %chat_jid,
                        "the read receipt did not go"
                    );
                }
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
            // Keeping a chat unread is a chat flag on a linked device, so it goes
            // through whichever host holds the session. The bridge has its own
            // call; the sidecar sends the same app-state patch the phone uses.
            if daemon.session.name() == "sidecar" {
                if let Err(e) = daemon
                    .session
                    .set_chat_flag(&chat_jid, "unread", true, None)
                    .await
                {
                    // The row is not set when the phone refused: a list that says
                    // unread here and read there is worse than saying no.
                    return Reply::err(id, ErrorCode::BridgeError, e.to_string());
                }
            } else {
                let client = daemon.bridge_client();
                let target = joney_bridge::as_send_target(&chat_jid);
                // The row is not set when the bridge refused, for the same reason
                // as above: a row that says unread here and read there is worse
                // than saying no.
                if let Err(e) = client.chat_read(&target, false).await {
                    return Reply::err(id, ErrorCode::BridgeError, e.to_string());
                }
            }
            let _ = daemon.store.set_chat_flags(
                &chat_jid,
                None,
                None,
                None,
                Some(true),
                None,
                None,
            );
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
            if in_another_chat(&daemon, &chat_jid, &message_id) {
                return Reply::err(id, ErrorCode::NotFound, "that message is not in that chat");
            }
            // A played receipt names one voice note, its sender and its time,
            // and the id has to name a message in the chat the receipt is for:
            // a command whose two halves disagree would put somebody else's
            // sender on a receipt for a conversation it never came from. Both
            // routes below take the same answer, so the check is here.
            let (sender, ts) = match daemon.store.message(&message_id) {
                Ok(Some(message)) if message.chat_jid == chat_jid => {
                    (message.sender_jid, message.ts)
                }
                Ok(Some(_)) => {
                    return Reply::err(
                        id,
                        ErrorCode::Store,
                        String::from("that message is not in that chat"),
                    );
                }
                _ => (String::new(), now_ms()),
            };
            if daemon.session.name() == "sidecar" {
                return match daemon
                    .session
                    .mark_played(&chat_jid, &message_id, &sender, ts)
                    .await
                {
                    Ok(()) => Reply::ok_empty(id),
                    Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
                };
            }
            let client = daemon.bridge_client();
            let target = joney_bridge::as_send_target(&chat_jid);
            match client.message_played(&message_id, &target).await {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::Typing { chat_jid, state } => {
            if daemon.session.name() == "sidecar" {
                let state = match state {
                    joney_protocol::TypingState::Start => "start",
                    joney_protocol::TypingState::Stop => "stop",
                };
                return match daemon.session.typing(&chat_jid, state).await {
                    Ok(()) => Reply::ok_empty(id),
                    Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
                };
            }
            let client = daemon.bridge_client();
            let target = joney_bridge::as_send_target(&chat_jid);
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
            // A pin lives on the account, so it goes to the host that has the
            // session and the local row follows the answer rather than leading it.
            if let Err(e) = daemon.session.set_chat_flag(&chat_jid, "pin", on, None).await {
                return Reply::err(id, ErrorCode::BridgeError, e.to_string());
            }
            let _ = daemon
                .store
                .set_chat_flags(&chat_jid, None, Some(on), None, None, None, None);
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
            let muted = until.is_some();
            if let Err(e) = daemon
                .session
                .set_chat_flag(&chat_jid, "mute", muted, until)
                .await
            {
                return Reply::err(id, ErrorCode::BridgeError, e.to_string());
            }
            let _ = daemon.store.set_chat_flags(
                &chat_jid,
                None,
                None,
                Some(until),
                None,
                None,
                None,
            );
            daemon.emit(Event::ChatFlagChanged {
                jid: chat_jid,
                archived: None,
                pinned: None,
                muted_until: Some(until),
                unread: None,
                unread_count: None,
            });
            Reply::ok_empty(id)
        }

        Command::Archive { chat_jid, on } => {
            match daemon.session.set_chat_flag(&chat_jid, "archive", on, None).await {
                Ok(()) => {
                    let _ = daemon.store.set_chat_flags(
                        &chat_jid,
                        Some(on),
                        None,
                        None,
                        None,
                        None,
                        None,
                    );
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
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::Disappearing { chat_jid, secs } => {
            // The timer lives on the chat, so it goes to the host that holds the
            // session: the sidecar sets it with whatsmeow, the bridge has its
            // own call. This arm only ever called the bridge, which meant the
            // timer did nothing on the host this client actually runs.
            // The answer names the chat and the timer it was given, so the
            // screen can say the timer is set only once the account has said so
            // and only about the chat it asked for.
            let answer = serde_json::json!({ "chat_jid": chat_jid, "secs": secs });
            if daemon.session.name() == "sidecar" {
                return match daemon.session.disappearing(&chat_jid, secs).await {
                    Ok(()) => Reply::ok(id, answer),
                    Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
                };
            }
            let client = daemon.bridge_client();
            let target = joney_bridge::as_send_target(&chat_jid);
            match client.chat_disappearing(&target, secs).await {
                Ok(()) => Reply::ok(id, answer),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        // Putting a chat into a label is the bridge's one label route. The
        // sidecar has label edits and no association frame, so it says what is
        // missing rather than reaching a bridge that is not running.
        Command::LabelAdd { .. } if daemon.session.name() == "sidecar" => Reply::err(
            id,
            ErrorCode::Unsupported,
            "putting a chat into a label needs a sidecar frame that does not exist yet: the sidecar can edit the labels themselves, and the bridge has the route that puts a chat into one",
        ),

        Command::LabelAdd { chat_jid, label_id } => {
            let client = daemon.bridge_client();
            let target = joney_bridge::as_send_target(&chat_jid);
            match client.chat_label(&target, &label_id).await {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        // Taking a chat out of a label is not a route either host has. This arm
        // used to share the one above, so "remove" sent the add: the chat went
        // into the label it was asked to leave. A refusal is the honest answer
        // until a host grows the route.
        Command::LabelRemove { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "taking a chat out of a label needs a route neither host has: the bridge can put a chat into a label and nothing more, and the sidecar can only edit the labels themselves",
        ),

        Command::LabelsList => match daemon.store.labels() {
            Ok(labels) => Reply::ok(id, labels),
            Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
        },

        // -- media ------------------------------------------------------
        Command::DownloadMedia {
            chat_jid,
            message_id,
            want,
        } => {
            if in_another_chat(&daemon, &chat_jid, &message_id) {
                return Reply::err(id, ErrorCode::NotFound, "that message is not in that chat");
            }
            let d = daemon.clone();
            let jid = chat_jid.clone();
            let mid = message_id.clone();
            tokio::spawn(async move {
                if let Err(err) = download_media(&d, &jid, &mid, want).await {
                    d.emit(Event::Notice {
                        level: joney_protocol::NoticeLevel::Error,
                        text: format!("couldn't download that file · {err}"),
                    });
                }
            });
            Reply::ok_empty(id)
        }

        Command::MediaTile { path, cols, rows } => {
            let d = daemon.clone();
            tokio::spawn(async move {
                match d.session.media_tile(&path, cols, rows).await {
                    Ok(tile) => d.emit(Event::TileReady {
                        path,
                        width: tile.width,
                        height: tile.height,
                        rgb: tile.rgb,
                    }),
                    // A host that cannot decode says why, and the UI shows that
                    // sentence where the picture would have been.
                    Err(e) => d.emit(Event::Notice {
                        level: joney_protocol::NoticeLevel::Error,
                        text: format!("couldn't draw that image · {e}"),
                    }),
                }
            });
            Reply::ok_empty(id)
        }

        // -- contacts and groups ----------------------------------------
        Command::ContactList => {
            // A sidecar session never calls the bridge, so its contact list comes
            // from the address book the sync brought in.
            if daemon.session.name() == "sidecar" {
                let known = daemon.store.contacts().unwrap_or_default();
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
                            jid: c.jid,
                            name: c.name,
                            phone: c.phone,
                        })
                        .collect();
                    Reply::ok(id, contacts)
                }
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::ContactInfo { jid } => {
            // With a sidecar there is no bridge to ask, and the address book is
            // the only thing that knows a name. Everything else stays unknown
            // rather than being filled with a guess.
            if daemon.session.name() == "sidecar" {
                let name = daemon.store.contact_name(&jid).ok().flatten();
                return match name {
                    Some(name) => Reply::ok(
                        id,
                        serde_json::json!({
                            "jid": jid,
                            "name": name,
                            "phone": joney_bridge::phone_of(&jid),
                        }),
                    ),
                    None => Reply::err(
                        id,
                        ErrorCode::NotFound,
                        "that person is not in the address book this session has",
                    ),
                };
            }
            let client = daemon.bridge_client();
            let phone = joney_bridge::phone_of(&jid);
            let phone = if phone.is_empty() { &jid } else { phone };
            match client.user_info(phone).await {
                Ok(info) => Reply::ok(
                    id,
                    serde_json::json!({
                        "jid": jid,
                        "name": info.name,
                        "phone": info.phone,
                        "about": info.status,
                        "is_business": info.is_business,
                    }),
                ),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::Avatar { jid } => {
            let client = daemon.bridge_client();
            let phone = joney_bridge::phone_of(&jid);
            let phone = if phone.is_empty() { &jid } else { phone };
            match client.user_avatar(phone).await {
                Ok(bytes) => {
                    let dir = daemon_media_dir(&daemon).join("avatars");
                    let _ = tokio::fs::create_dir_all(&dir).await;
                    let path = dir.join(format!("{}.img", sanitise(&jid)));
                    match tokio::fs::write(&path, &bytes).await {
                        Ok(()) => Reply::ok(
                            id,
                            // the chat comes back with the path: the UI asks for
                            // several pictures at once, and an answer that named
                            // only a file could be given to the wrong chat
                            serde_json::json!({ "path": path.to_string_lossy(), "jid": jid }),
                        ),
                        Err(e) => Reply::err(id, ErrorCode::Io, e.to_string()),
                    }
                }
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::GroupInfo { jid } => {
            // A sidecar session asks the server itself. Member names come from
            // the address book the sync brought in, because the group does not
            // carry them.
            if daemon.session.name() == "sidecar" {
                return match sidecar_group_info(&daemon, &jid).await {
                    Ok(group) => Reply::ok(id, group),
                    Err(e) => Reply::err(id, ErrorCode::BridgeError, e),
                };
            }
            let client = daemon.bridge_client();
            match client.group_info(&jid).await {
                Ok(g) => Reply::ok(id, group_info(g)),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        // A sidecar session has no route for any of these: it is asked for the
        // group, for its members, and for nothing else about it. Saying so is
        // better than sending a sidecar session to a bridge that is not running,
        // which fails with a connection error that reads like a broken install
        // rather than like a missing feature.
        Command::GroupInvite { jid } if daemon.session.name() == "sidecar" => {
            match daemon.session.group_invite(&jid, false).await {
                Ok(link) => Reply::ok(id, serde_json::json!({ "link": link })),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }
        // Revoking is the same call with reset set: WhatsApp replaces the link
        // rather than deleting it, so the old one stops working and the answer
        // is the new one.
        Command::GroupRevokeInvite { jid } if daemon.session.name() == "sidecar" => {
            match daemon.session.group_invite(&jid, true).await {
                Ok(link) => Reply::ok(id, serde_json::json!({ "link": link })),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        // A sidecar session changes a group's name, its lock and who may post
        // through whatsmeow. The other fields are not routed yet: a photo is a
        // file and a topic needs the id of the topic it replaces, so neither is a
        // value a key can carry.
        Command::GroupSet { jid, field, value } if daemon.session.name() == "sidecar" => {
            let word = match field {
                joney_protocol::GroupField::Name => "name",
                joney_protocol::GroupField::Locked => "locked",
                joney_protocol::GroupField::Announce => "announce",
                joney_protocol::GroupField::Topic => "topic",
                joney_protocol::GroupField::Photo => "photo",
                joney_protocol::GroupField::JoinApproval => "join_approval",
                joney_protocol::GroupField::MemberAddMode => "member_add_mode",
                _ => {
                    return Reply::err(
                        id,
                        ErrorCode::Unsupported,
                        "this host changes a group's name, its topic, its photo and its rules, and nothing else about it yet",
                    );
                }
            };
            match daemon.session.group_set(&jid, word, &value).await {
                // The answer is the group as the server now reports it, so the
                // card shows the rule the server took rather than the one that
                // was asked for.
                Ok(()) => match sidecar_group_info(&daemon, &jid).await {
                    Ok(group) => Reply::ok(id, group),
                    Err(e) => Reply::err(
                        id,
                        ErrorCode::BridgeError,
                        format!("the change went through, but the group could not be read back · {e}"),
                    ),
                },
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::GroupRequests { jid } if daemon.session.name() == "sidecar" => {
            match daemon.session.group_requests(&jid).await {
                Ok(people) => {
                    let parts: Vec<GroupParticipant> = people
                        .into_iter()
                        .map(|p| {
                            // The name is looked up before the jid is moved: the
                            // address book is keyed by the jid.
                            let name = daemon
                                .store
                                .contact_name(&p.jid)
                                .ok()
                                .flatten()
                                .unwrap_or_default();
                            GroupParticipant {
                                jid: p.jid,
                                name,
                                is_admin: p.admin,
                                is_super_admin: false,
                            }
                        })
                        .collect();
                    Reply::ok(id, parts)
                }
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::GroupRequest {
            jid,
            participant,
            approve,
        } if daemon.session.name() == "sidecar" => {
            match daemon
                .session
                .group_request(&jid, &participant, approve)
                .await
            {
                // The answer is the group as the server now reports it, so the
                // card shows who is in it rather than the row that was pressed.
                Ok(()) => match sidecar_group_info(&daemon, &jid).await {
                    Ok(group) => Reply::ok(id, group),
                    Err(e) => Reply::err(
                        id,
                        ErrorCode::BridgeError,
                        format!("the change went through, but the group could not be read back · {e}"),
                    ),
                },
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::GroupInvitePeople { jid, participants } => {
            // WhatsApp's add is one request with no "invite instead" flag, and
            // whatsmeow cannot ask for one. The invite WhatsApp Web sends is the
            // group's own link in a message, which is two calls this daemon can
            // already make, so that is what this does.
            if participants.is_empty() {
                return Reply::err(id, ErrorCode::BadRequest, "nobody was named");
            }
            let link = match daemon.session.group_invite(&jid, false).await {
                Ok(link) => link,
                Err(e) => return Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            };
            let mut sent = 0u32;
            let mut failed: Vec<String> = Vec::new();
            for person in &participants {
                let text = format!("Join this group on WhatsApp: {link}");
                match daemon
                    .session
                    .send_text(person, &text, &format!("group-invite-{person}"))
                    .await
                {
                    Ok(_) => sent += 1,
                    Err(_) => failed.push(person.clone()),
                }
            }
            Reply::ok(
                id,
                serde_json::json!({"sent": sent, "link": link, "failed": failed}),
            )
        }

        Command::GroupJoin { .. } if daemon.session.name() == "sidecar" => {
            Reply::err(
                id,
                ErrorCode::Unsupported,
                "this host cannot do that: the sidecar can read a group, make one, leave one, change who is in it and ask for its invite link, and nothing else about a group yet",
            )
        }

        Command::GroupInvite { jid } => {
            let client = daemon.bridge_client();
            match client.group_invite(&jid).await {
                Ok(link) => Reply::ok(id, serde_json::json!({ "link": link })),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        // The bridge path, for a bridge session. A sidecar session has its own
        // arm below, and an arm above that one would swallow it: leaving a group
        // would go to the bridge client on a sidecar host and fail there.
        Command::GroupLeave { jid } if daemon.session.name() != "sidecar" => {
            let client = daemon.bridge_client();
            match client.group_leave(&jid).await {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::GroupAdd { jid, participants, send_invite: _ } if daemon.session.name() != "sidecar" => {
            group_change(&daemon, id, &jid, &participants, GroupAction::Add).await
        }
        Command::GroupRemove { jid, participants } if daemon.session.name() != "sidecar" => {
            group_change(&daemon, id, &jid, &participants, GroupAction::Remove).await
        }
        Command::GroupPromote { jid, participants } if daemon.session.name() != "sidecar" => {
            group_change(&daemon, id, &jid, &participants, GroupAction::Promote).await
        }
        Command::GroupDemote { jid, participants } if daemon.session.name() != "sidecar" => {
            group_change(&daemon, id, &jid, &participants, GroupAction::Demote).await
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
                joney_protocol::GroupField::Photo => {
                    return Reply::err(
                        id,
                        ErrorCode::BadRequest,
                        "setting a group photo needs a sidecar session: this client has no bridge route that sends one",
                    );
                }
            };
            match result {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::GroupRevokeInvite { jid } => {
            let client = daemon.bridge_client();
            match client.group_invite_link(&jid, true).await {
                Ok(link) => Reply::ok(id, serde_json::json!({ "link": link })),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::GroupJoin { link } => {
            let client = daemon.bridge_client();
            match client.group_join(link).await {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::GroupRequests { jid } => {
            let client = daemon.bridge_client();
            match client.group_requests(&jid).await {
                Ok(list) => Reply::ok(id, list),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::GroupRequest { jid, participant, approve } => {
            let client = daemon.bridge_client();
            match client.group_request(&jid, &participant, approve).await {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::SendPoll { chat_jid, question, options, max_answers, client_id } => {
            if options.len() < 2 {
                return Reply::err(id, ErrorCode::BadRequest, "a poll needs at least two options");
            }
            // The question is put in the thread before it is sent, the way a
            // text message is: a poll that never goes out is still something the
            // person wrote, and without this row it would vanish from the thread
            // and leave only a status line behind.
            let ts = now_ms();
            let mut optimistic = Message::new(client_id.clone(), chat_jid.clone(), ts);
            optimistic.from_me = true;
            optimistic.kind = joney_protocol::MessageKind::Poll;
            optimistic.text = Some(question.clone());
            optimistic.poll = Some(joney_protocol::Poll {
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
            optimistic.ack = joney_protocol::Ack::Pending;
            let _ = daemon.store.upsert_message(&optimistic);
            daemon.emit(Event::SendQueued {
                client_id: client_id.clone(),
                chat_jid: chat_jid.clone(),
            });
            // A poll goes through whichever host holds the session. The bridge
            // has a call of its own; a sidecar session answers in words when it
            // has no way to make one, instead of reaching for a bridge that is
            // not there and reporting that as a transport failure.
            let result = if daemon.session.name() == "bridge" {
                let client = daemon.bridge_client();
                let target = joney_bridge::as_send_target(&chat_jid);
                from_bridge(
                    client
                        .send_poll(&target, &question, options.clone(), max_answers)
                        .await,
                )
            } else {
                daemon
                    .session
                    .send_poll(
                        &chat_jid,
                        &question,
                        options.clone(),
                        max_answers,
                        &client_id,
                    )
                    .await
                    .map(|sent| SentId { id: sent.id })
                    .map_err(|e| e.to_string())
            };
            let row_jid = chat_jid.clone();
            finish_send(&daemon, &client_id, &chat_jid, result, move |sent, ts| {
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
            if in_another_chat(&daemon, &chat_jid, &message_id) {
                return Reply::err(id, ErrorCode::NotFound, "that message is not in that chat");
            }
            // A poll is identified by the message it arrived as, so the
            // sidecar needs that message's sender and time as well as its id.
            if daemon.session.name() == "sidecar" {
                let poll = match daemon.store.message(&message_id) {
                    Ok(Some(message)) if message.chat_jid == chat_jid => message,
                    // The vote is cast on a poll by naming the message it
                    // arrived as, and the sender and time go with it: a poll
                    // from another chat would vote on the wrong one.
                    Ok(Some(_)) => {
                        return Reply::err(
                            id,
                            ErrorCode::NotFound,
                            "that poll is not in that chat",
                        );
                    }
                    Ok(None) => {
                        return Reply::err(
                            id,
                            ErrorCode::NotFound,
                            "that poll is not on this device",
                        );
                    }
                    Err(e) => return Reply::err(id, ErrorCode::Store, e.to_string()),
                };
                return match daemon
                    .session
                    .poll_vote(
                        &chat_jid,
                        &message_id,
                        &poll.sender_jid,
                        poll.ts,
                        poll.from_me,
                        &options,
                    )
                    .await
                {
                    Ok(()) => {
                        record_own_votes(&daemon, &chat_jid, &message_id, options);
                        Reply::ok_empty(id)
                    }
                    Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
                };
            }
            let client = daemon.bridge_client();
            let target = joney_bridge::as_send_target(&chat_jid);
            let cast = options.clone();
            match client.poll_vote(&message_id, &target, options).await {
                Ok(()) => {
                    record_own_votes(&daemon, &chat_jid, &message_id, cast);
                    Reply::ok_empty(id)
                }
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::PresenceSubscribe { jid } => {
            if daemon.session.name() == "sidecar" {
                return match daemon.session.presence_subscribe(&jid).await {
                    Ok(()) => Reply::ok_empty(id),
                    Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
                };
            }
            let client = daemon.bridge_client();
            let phone = joney_bridge::phone_of(&jid);
            let phone = if phone.is_empty() { &jid } else { phone };
            let _ = client.presence_subscribe(phone).await;
            Reply::ok_empty(id)
        }

        // -- channels ---------------------------------------------------
        // Only renaming is left here. An arm behind a catch-all is dead: the
        // compiler's unreachable-pattern warning is the only sign, and it left
        // the daemon answering unsupported for channel_info even after the route
        // was built. whatsmeow has no route to rename a channel at all, so this
        // is not "not built yet", it is "not available to a linked device".
        Command::ChannelUpdate { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "whatsmeow has no route to rename a channel or change its description, so a linked device cannot do it",
        ),

        Command::ChannelCreate { name, description } if daemon.session.name() == "sidecar" => {
            match daemon
                .session
                .channel_create(&name, description.as_deref())
                .await
            {
                Ok(channel) => Reply::ok(
                    id,
                    joney_protocol::ChannelInfo {
                        id: channel.id,
                        name: channel.name,
                        description: channel.description,
                        subscribers: channel.subscribers,
                        verified: channel.verified,
                        invite: channel.invite,
                        muted: channel.muted,
                    },
                ),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::ChannelCreate { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "a bridge session cannot create a channel; the sidecar can",
        ),

        // A channel write answers with what the server took, not with what the
        // key asked for, so a screen can show the state that is true now.
        Command::ChannelFollow { id: channel, on } if daemon.session.name() == "sidecar" => {
            match daemon.session.channel_follow(&channel, on).await {
                Ok(()) => Reply::ok(id, serde_json::json!({ "following": on })),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::ChannelMute { id: channel, on } if daemon.session.name() == "sidecar" => {
            match daemon.session.channel_mute(&channel, on).await {
                Ok(()) => Reply::ok(id, serde_json::json!({ "muted": on })),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::ChannelFollow { .. } | Command::ChannelMute { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "a bridge session cannot change a channel; the sidecar can",
        ),

        // A channel's posts are a batch the session answers with, not a stream:
        // each one is stored and announced like any other message, so the thread
        // draws them without knowing channels exist.
        Command::ChannelMessages { id: channel, before, count }
            if daemon.session.name() == "sidecar" =>
        {
            let count = count.unwrap_or(30).clamp(1, 100);
            match daemon
                .session
                .channel_messages(&channel, before.as_deref(), count)
                .await
            {
                Ok(posts) => {
                    let mut stored = 0usize;
                    for post in posts {
                        let mut message = crate::session_link::message_from_session(&post);
                        if message.sender_name.is_empty()
                            && let Ok(Some(name)) = daemon.store.contact_name(&message.sender_jid)
                        {
                            message.sender_name = name;
                        }
                        if daemon.store.upsert_message(&message).is_ok() {
                            daemon.emit(Event::MessageNew { message });
                            stored += 1;
                        }
                    }
                    Reply::ok(id, serde_json::json!({ "stored": stored }))
                }
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::ChannelMessages { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "a bridge session cannot load a channel's posts; the sidecar can",
        ),

        // The directory is the subscribed list for now. Searching all of
        // WhatsApp's channels is a different question with a cursor, and it is
        // answered as unbuilt rather than answered with the followed ones.
        Command::ChannelDirectory { view, .. } if daemon.session.name() == "sidecar" => {
            let view = view.as_deref().unwrap_or("subscribed");
            if view == "subscribed" {
                match daemon.session.channels().await {
                    Ok(list) => Reply::ok(
                        id,
                        joney_protocol::ChannelList {
                            channels: list
                                .into_iter()
                                .map(|channel| joney_protocol::ChannelInfo {
                                    id: channel.id,
                                    name: channel.name,
                                    description: channel.description,
                                    subscribers: channel.subscribers,
                                    verified: channel.verified,
                                    invite: channel.invite,
                                    muted: channel.muted,
                                })
                                .collect(),
                        },
                    ),
                    Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
                }
            } else {
                Reply::err(
                    id,
                    ErrorCode::Unsupported,
                    "only the channels this account follows can be listed; searching all channels needs the directory cursor and is not built",
                )
            }
        }

        Command::ChannelDirectory { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "a bridge session cannot list channels; the sidecar can",
        ),

        // A sidecar session asks the server what a channel says about itself.
        // The bridge has no such route, and says so below rather than guessing.
        Command::ChannelInfo { id: channel } if daemon.session.name() == "sidecar" => {
            match daemon.session.channel_info(&channel).await {
                Ok(info) => Reply::ok(
                    id,
                    joney_protocol::ChannelInfo {
                        id: info.id,
                        name: info.name,
                        description: info.description,
                        subscribers: info.subscribers,
                        verified: info.verified,
                        invite: info.invite,
                        muted: info.muted,
                    },
                ),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::ChannelInfo { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "a bridge session cannot ask a channel what it says about itself; the sidecar can",
        ),

        // A text status goes out through whichever host holds the session. A
        // photo or video status is refused here with the sidecar's own sentence
        // rather than sent as an empty post.
        Command::SendStatus {
            kind,
            text,
            path,
            background,
            font,
            client_id,
        } if daemon.session.name() == "sidecar" => {
            let kind_word = match kind {
                joney_protocol::StatusKind::Text => "text",
                joney_protocol::StatusKind::Image => "image",
                joney_protocol::StatusKind::Video => "video",
            };
            if matches!(kind, joney_protocol::StatusKind::Text) && path.is_some() {
                Reply::err(
                    id,
                    ErrorCode::BadRequest,
                    "a text status has no file; send the text or a photo, not both",
                )
            } else if !matches!(kind, joney_protocol::StatusKind::Text) && path.is_none() {
                Reply::err(
                    id,
                    ErrorCode::BadRequest,
                    "a photo or video status needs a file to send",
                )
            } else {
                let text = text.unwrap_or_default();
                match daemon
                    .session
                    .send_status(
                        kind_word,
                        &text,
                        path.as_deref(),
                        background.as_deref(),
                        font.as_deref(),
                        &client_id,
                    )
                    .await
                {
                    Ok(sent) => Reply::ok(
                        id,
                        serde_json::json!({ "id": sent.id, "ts": sent.ts }),
                    ),
                    Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
                }
            }
        }

        Command::SendStatus { .. } | Command::DeleteStatus { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "posting a status needs a sidecar session: the bridge has no route that sends one",
        ),
        // A sidecar session can answer who its statuses go to; the list of other
        // people's statuses is still declared and not built.
        Command::StatusPrivacy if daemon.session.name() == "sidecar" => {
            match daemon.session.status_privacy().await {
                Ok(audience) => Reply::ok(
                    id,
                    joney_protocol::StatusAudience {
                        rule: audience.rule,
                        listed: audience.listed,
                        is_default: audience.is_default,
                    },
                ),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::StatusList | Command::StatusPrivacy => Reply::err(
            id,
            ErrorCode::Unsupported,
            "a linked device is not given other people's statuses, so this can never be built (spec 3.2)",
        ),
        // A label lives on the account, and only the sidecar has a route for it:
        // the bridge can list labels and put a chat into one, and nothing more.
        Command::LabelCreate { name, color } => {
            if daemon.session.name() != "sidecar" {
                return Reply::err(
                    id,
                    ErrorCode::Unsupported,
                    "creating a label needs a sidecar session; the bridge can list labels and put a chat into one, not make one",
                );
            }
            let Some(color) = label_color(color.as_deref()) else {
                return Reply::err(
                    id,
                    ErrorCode::BridgeError,
                    "a label's colour is a number from 0 to 19",
                );
            };
            // An empty id is how a new label goes out: WhatsApp is what assigns
            // the id, and the list is asked for again once it has.
            match daemon.session.label_edit("", &name, color, false).await {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }
        Command::LabelRename {
            id: label,
            name,
            color,
        } => {
            if daemon.session.name() != "sidecar" {
                return Reply::err(
                    id,
                    ErrorCode::Unsupported,
                    "renaming a label needs a sidecar session; the bridge can list labels and put a chat into one, not rename one",
                );
            }
            let Some(color) = label_color(color.as_deref()) else {
                return Reply::err(
                    id,
                    ErrorCode::BridgeError,
                    "a label's colour is a number from 0 to 19",
                );
            };
            match daemon.session.label_edit(&label, &name, color, false).await {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }
        Command::LabelDelete { id: label } => {
            if daemon.session.name() != "sidecar" {
                return Reply::err(
                    id,
                    ErrorCode::Unsupported,
                    "deleting a label needs a sidecar session; the bridge can list labels and put a chat into one, not delete one",
                );
            }
            if label.is_empty() {
                return Reply::err(
                    id,
                    ErrorCode::BridgeError,
                    "there is no label to delete without an id",
                );
            }
            match daemon.session.label_edit(&label, "", 0, true).await {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }
        // Exporting the members is a local file: the list is already in the
        // answer the card draws, so there is no wire for it. A photo goes the
        // other way, as a GroupSet carrying the path that was picked.
        Command::GroupExportParticipants { jid } => {
            let members: Vec<GroupParticipant> = if daemon.session.name() == "sidecar" {
                match sidecar_group_info(&daemon, &jid).await {
                    Ok(group) => group.participants,
                    Err(e) => return Reply::err(id, ErrorCode::BridgeError, e),
                }
            } else {
                let client = daemon.bridge_client();
                match client.group_participants(&jid).await {
                    Ok(list) => list
                        .into_iter()
                        .map(|p| GroupParticipant {
                            jid: p.jid,
                            name: p.name,
                            is_admin: p.is_admin,
                            is_super_admin: p.is_super_admin,
                        })
                        .collect(),
                    Err(e) => return Reply::err(id, ErrorCode::BridgeError, e.to_string()),
                }
            };
            match write_members_file(&daemon, &jid, &members).await {
                Ok(path) => Reply::ok(
                    id,
                    serde_json::json!({ "path": path, "count": members.len() }),
                ),
                Err(e) => Reply::err(id, ErrorCode::Io, e),
            }
        }

        // Making and leaving a group go through whichever host holds the
        // session; the sidecar asks whatsmeow and answers the group it made.
        Command::GroupCreate { name, participants } if daemon.session.name() == "sidecar" => {
            match daemon.session.group_create(&name, &participants).await {
                Ok(group) => Reply::ok(
                    id,
                    serde_json::json!({ "jid": group.jid, "name": group.subject }),
                ),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::GroupLeave { jid } if daemon.session.name() == "sidecar" => {
            match daemon.session.group_leave(&jid).await {
                Ok(()) => Reply::ok(id, serde_json::json!({ "left": jid })),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        // The four member changes, for a sidecar session. They answer with the
        // members the server returned, so a card redraws from the group rather
        // than from the change that was asked for.
        Command::GroupAdd { jid, participants, .. } if daemon.session.name() == "sidecar" => {
            group_members(id, daemon.clone(), jid, "add", participants).await
        }
        Command::GroupRemove { jid, participants } if daemon.session.name() == "sidecar" => {
            group_members(id, daemon.clone(), jid, "remove", participants).await
        }
        Command::GroupPromote { jid, participants } if daemon.session.name() == "sidecar" => {
            group_members(id, daemon.clone(), jid, "promote", participants).await
        }
        Command::GroupDemote { jid, participants } if daemon.session.name() == "sidecar" => {
            group_members(id, daemon.clone(), jid, "demote", participants).await
        }

        // The compiler needs one arm that covers the four when neither guard
        // matched. In practice the bridge arms above take every non-sidecar
        // session, so this is the sentence nobody reaches.
        Command::GroupAdd { .. }
        | Command::GroupRemove { .. }
        | Command::GroupPromote { .. }
        | Command::GroupDemote { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "that change to a group's members is not available from this session",
        ),

        Command::GroupCreate { .. } | Command::GroupLeave { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "a bridge session makes and leaves groups through the daemon's own client, which is not wired here",
        ),
        Command::BusinessProfile { jid } => {
            let client = daemon.bridge_client();
            let phone = joney_bridge::phone_of(&jid);
            let phone = if phone.is_empty() { &jid } else { phone };
            match client.user_info(phone).await {
                Ok(info) => Reply::ok(
                    id,
                    serde_json::json!({
                        "jid": jid,
                        "name": info.name,
                        "is_business": info.is_business,
                        "about": info.status,
                    }),
                ),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::ProfileGet if daemon.session.name() == "sidecar" => {
            match daemon.session.profile().await {
                Ok(profile) => Reply::ok(
                    id,
                    joney_protocol::AccountProfile {
                        jid: profile.jid,
                        push_name: profile.push_name,
                        about: profile.about,
                        devices: profile.devices,
                    },
                ),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::ProfileGet => Reply::err(
            id,
            ErrorCode::Unsupported,
            "reading the account profile needs a sidecar session; the bridge has no route for it",
        ),
        // A sidecar session reads privacy from the server itself and writes it
        // back through the same route; the bridge can only read it.
        Command::PrivacyGet if daemon.session.name() == "sidecar" => {
            match daemon.session.privacy().await {
                Ok(privacy) => Reply::ok(
                    id,
                    joney_protocol::PrivacySettings {
                        last_seen: privacy.last_seen,
                        profile_photo: privacy.profile_photo,
                        about: String::new(),
                        status: privacy.status,
                        read_receipts: privacy.read_receipts,
                        group_add: privacy.group_add,
                        // The sidecar has the write route too (`privacy_set`
                        // on the host), so the card may offer the change; this
                        // said read-only while that route existed, which left
                        // the screen unable to change a rule on the one session
                        // type that can.
                        writable: true,
                    },
                ),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        // A sidecar session changes a privacy setting and answers every setting
        // the server returned, so the card shows what is true now.
        Command::PrivacySet { field, value } if daemon.session.name() == "sidecar" => {
            match daemon.session.privacy_set(&field, &value).await {
                Ok(privacy) => Reply::ok(
                    id,
                    joney_protocol::PrivacySettings {
                        last_seen: privacy.last_seen,
                        profile_photo: privacy.profile_photo,
                        about: String::new(),
                        status: privacy.status,
                        read_receipts: privacy.read_receipts,
                        group_add: privacy.group_add,
                        writable: true,
                    },
                ),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::PrivacyGet | Command::PrivacySet { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "changing a privacy setting needs a sidecar session: the bridge can only read it",
        ),
        // The blocklist and blocking go through whichever host holds the
        // session. The answer is the list the server returned, so the reply says
        // whether the number is blocked now rather than what the key asked for.
        Command::BlocklistList if daemon.session.name() == "sidecar" => {
            match daemon.session.blocklist().await {
                Ok(ids) => Reply::ok(id, serde_json::json!({ "blocked": ids })),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::Block { jid, on } if daemon.session.name() == "sidecar" => {
            match daemon.session.block(&jid, on).await {
                Ok(ids) => {
                    let blocked = ids.iter().any(|id| id == &jid);
                    Reply::ok(
                        id,
                        serde_json::json!({ "blocked_now": blocked, "count": ids.len() }),
                    )
                }
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        // Only the read is left here: blocking a number is built for a bridge
        // session further down, and a catch-all in front of it would answer
        // unsupported for a command that works.
        Command::BlocklistList => Reply::err(
            id,
            ErrorCode::Unsupported,
            "a bridge session reads the blocklist through the daemon's own client, which is not wired here",
        ),
        Command::CommunityInfo { .. }
        | Command::CommunityLink { .. }
        | Command::CommunityUnlink { .. } => Reply::err(
            id,
            ErrorCode::Unsupported,
            "communities are declared and read-only by nature (spec 3.2); reading them is not built",
        ),
        Command::CallState => Reply::err(id, ErrorCode::Unsupported, CALLS_NOT_BUILT),
        // Jump to date is a store question, so it needs no session: the window
        // ends at the time asked for and is drawn like any other page.
        Command::LoadAround {
            chat_jid,
            ts,
            limit,
        } => match daemon.store.messages_around(&chat_jid, ts, limit) {
            Ok((messages, has_more)) => Reply::ok(
                id,
                MessagePage {
                    messages,
                    has_more,
                    from_store: true,
                },
            ),
            Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
        },
        // Clearing the cache is a file operation on this device alone: what was
        // downloaded goes, the message store stays.
        Command::ClearCache => {
            // The media folder is read from the config rather than from the
            // helper's fallback: a daemon that cannot read its own config does
            // not know where the cache is, and the fallback is the working
            // directory, which is not a cache and must not be emptied.
            let Ok(media) = daemon.config.read().map(|c| c.media_dir()) else {
                return Reply::err(
                    id,
                    ErrorCode::Store,
                    "this daemon cannot read its own config, so it does not know where the cache is and will not delete anything",
                );
            };
            let db_path = daemon
                .config
                .read()
                .map(|c| c.db_path())
                .unwrap_or_default();
            match clear_media_cache(&media, std::path::Path::new(&db_path)) {
                Ok(cleared) => Reply::ok(id, cleared),
                Err(why) => Reply::err(id, ErrorCode::Io, why),
            }
        }

        // -- built now -----------------------------------------------------
        Command::ChatDelete { chat_jid } => {
            let client = daemon.bridge_client();
            let target = joney_bridge::as_send_target(&chat_jid);
            // The chat is removed here either way, so a refusal does not fail
            // the press - but it is why a deleted chat can come back at the next
            // sync, so the log keeps it.
            if let Err(err) = client.chat_delete(&target).await {
                tracing::warn!(
                    error = %err,
                    chat = %chat_jid,
                    "the account was not told the chat was deleted"
                );
            }
            match daemon.store.remove_chat(&chat_jid) {
                Ok(()) => {
                    daemon.emit(Event::ChatRemoved { jid: chat_jid });
                    Reply::ok_empty(id)
                }
                Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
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
                Reply::ok(id, serde_json::json!({ "cleared": n }))
            }
            Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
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
                Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
            }
        }

        Command::Block { jid, on } => {
            let client = daemon.bridge_client();
            let phone = joney_bridge::phone_of(&jid);
            let phone = if phone.is_empty() { &jid } else { phone };
            let result = if on {
                client.block(phone).await
            } else {
                client.unblock(phone).await
            };
            match result {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::ContactCheck { phone } => {
            let client = daemon.bridge_client();
            match client.user_check(&phone).await {
                Ok(v) => Reply::ok(id, v),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::MessageInfo { chat_jid, message_id } => {
            // The chat is part of the question, not something to drop: an id
            // names a message only inside its own conversation, so an answer
            // that ignored the chat could describe a different message in a
            // different conversation and look right.
            match daemon.store.message(&message_id) {
                Ok(Some(message)) if message.chat_jid == chat_jid => {
                    let edits = daemon
                        .store
                        .edit_history(&message_id)
                        .unwrap_or_default()
                        .into_iter()
                        .map(|(old_text, at)| joney_protocol::EditEntry { old_text, at })
                        .collect();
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
                Ok(Some(_)) => {
                    Reply::err(id, ErrorCode::NotFound, "that message is not in that chat")
                }
                Ok(None) => Reply::err(id, ErrorCode::NotFound, "no such message"),
                Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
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
            Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
        },

        // Search is over what this device holds, so the store answers it. The
        // bridge's own search only exists for a bridge session that has never
        // synced anything, and even there the store is the honest answer.
        Command::SearchAll { query, chats } => match daemon.store.search(None, &query, chats) {
            Ok(rows) => {
                let hits: Vec<joney_protocol::SearchHit> = rows
                    .into_iter()
                    .map(|(chat, message)| joney_protocol::SearchHit {
                        chat_jid: chat.jid.clone(),
                        chat_name: chat.name.clone(),
                        message,
                    })
                    .collect();
                match daemon.store.message_count() {
                    Ok(searched) => Reply::ok(
                        id,
                        joney_protocol::SearchResults {
                            hits,
                            searched,
                        },
                    ),
                    Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
                }
            }
            Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
        },

        Command::SearchInChat { chat_jid, query, limit } => {
            match daemon.store.search(Some(&chat_jid), &query, limit) {
                Ok(rows) => {
                    let messages: Vec<joney_protocol::Message> = rows
                        .into_iter()
                        .map(|(_, message)| message)
                        .collect();
                    Reply::ok(id, messages)
                }
                Err(e) => Reply::err(id, ErrorCode::Store, e.to_string()),
            }
        }

        Command::StorageInfo => {
            // A failed count is an error, not two zeros: zeros look like an
            // empty store and would be a lie about the user's own history.
            let (messages, chats) = match daemon.store.counts() {
                Ok(counts) => counts,
                Err(e) => return Reply::err(id, ErrorCode::Store, e.to_string()),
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
            "calls are beta in the bridge and off by default in joney (roadmap tier 3)",
        ),

        // -- account ----------------------------------------------------
        Command::AccountList => {
            // A sidecar holds exactly one session and has no device slots, so
            // the bridge's account table is always empty there. Reporting that
            // empty list would tell the UI "nothing is paired" on a working
            // install and send it off to fetch a QR it cannot use, so the
            // session's own state is what answers instead.
            if daemon.session.name() == "sidecar" {
                let accounts = match daemon.session.state().await {
                    Ok(state) if state.paired => {
                        let jid = state.me.clone();
                        let phone = joney_bridge::phone_of(&jid).to_string();
                        let display_name = if phone.is_empty() {
                            jid.clone()
                        } else {
                            phone.clone()
                        };
                        vec![Account {
                            device_id: String::from("sidecar"),
                            jid,
                            phone,
                            display_name,
                            state: AccountState::LoggedIn,
                            is_business: false,
                        }]
                    }
                    _ => Vec::new(),
                };
                return Reply::ok(id, accounts);
            }
            let accounts = daemon.accounts();
            if accounts.is_empty() {
                let d = daemon.clone();
                tokio::spawn(async move {
                    let _ = link::refresh_accounts(&d).await;
                });
            }
            Reply::ok(id, accounts)
        }

        Command::AccountLoginQr { device_id: _ } => {
            // Pairing goes through whichever host holds the session. A device
            // slot is the bridge's idea; a sidecar has exactly one session, so
            // the slot is not passed on.
            match daemon.session.pair_start().await {
                Ok(joney_session::Pairing::Code { code, expires_in }) => {
                    Reply::ok(id, Pairing::QrCode { code, expires_in })
                }
                Ok(joney_session::Pairing::Png {
                    png,
                    expires_in,
                    source,
                }) => Reply::ok(id, Pairing::Qr { png, expires_in, source }),
                Ok(joney_session::Pairing::Paired { me }) => {
                    Reply::ok(id, Pairing::Paired { me })
                }
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::AccountLoginCode { device_id, phone } => {
            if daemon.session.name() == "sidecar" {
                // whatsmeow has no phone-code flow, and on this host the bridge
                // client is not even the thing holding the session. Saying so is
                // better than a connection error against a service that is not
                // running.
                Reply::err(
                    id,
                    ErrorCode::Unsupported,
                    "this session pairs by QR only: whatsmeow has no phone-code flow, so scan the code on the screen",
                )
            } else {
                let client = daemon.bridge_client();
                match client.login_code(&device_id, &phone).await {
                    Ok(code) => Reply::ok(
                        id,
                        Pairing::Code {
                            code: code.pair_code,
                            phone,
                        },
                    ),
                    Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
                }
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
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::AccountReconnect { device_id } => {
            let client = daemon.bridge_client();
            match client.device_reconnect(&device_id).await {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        Command::ProfileSet { field, value } => {
            if daemon.session.name() == "sidecar" {
                // A linked device can set the about text and nothing else: the
                // push name and the account photo are the phone's to change.
                return match field {
                    joney_protocol::ProfileField::About => {
                        match daemon.session.profile_set("about", &value).await {
                            Ok(()) => Reply::ok_empty(id),
                            Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
                        }
                    }
                    _ => Reply::err(
                        id,
                        ErrorCode::Unsupported,
                        "a linked device cannot change the push name or the account photo",
                    ),
                };
            }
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
            match result {
                Ok(()) => Reply::ok_empty(id),
                Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
            }
        }

        // -- daemon -----------------------------------------------------
        Command::DaemonStatus => {
            let (messages, chats) = daemon.store.counts().unwrap_or((0, 0));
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
pub(crate) struct SentId {
    pub(crate) id: String,
}

/// The bridge's own answer, in the one shape `finish_send` takes.
fn from_bridge(
    result: Result<joney_bridge::models::SendResult, joney_bridge::BridgeError>,
) -> Result<SentId, String> {
    result
        .map(|sent| SentId {
            id: sent.message_id,
        })
        .map_err(|e| e.to_string())
}

pub(crate) fn finish_send<F>(
    daemon: &Arc<Daemon>,
    client_id: &str,
    chat_jid: &str,
    result: Result<SentId, String>,
    build: F,
) where
    F: FnOnce(&SentId, Timestamp) -> Message,
{
    match result {
        Ok(mut sent) => {
            // A send confirmed with no id did go out: the bridge said WhatsApp
            // accepted it. So the row is kept and shown as sent rather than
            // called a failure, which would invite a second try at a message
            // that already landed. It cannot be named to WhatsApp again, though,
            // so the reason is written to the log once, where somebody asking
            // why that row has no edit will find it.
            if sent.id.trim().is_empty() {
                // The store keys rows by id, so two sends with no id would merge
                // into one and the second would replace the first: a message the
                // person wrote would vanish. A local id keeps them apart and says
                // on its face that it names nothing on WhatsApp.
                sent.id = format!("local:{client_id}");
                daemon.emit(Event::Notice {
                    level: joney_protocol::NoticeLevel::Warn,
                    text: String::from(
                        "the bridge confirmed a send with no message id: it was sent, and it cannot be edited or taken back",
                    ),
                });
            }
            // The bridge does not echo what we send through it, so this row is
            // the only record until someone refetches.
            let message = build(&sent, now_ms());
            let _ = daemon.store.upsert_message(&message);
            let _ = daemon.store.delete_message(client_id);
            daemon.emit(Event::MessageNew {
                message: message.clone(),
            });
            daemon.emit(Event::SendResult {
                client_id: client_id.to_string(),
                ok: true,
                message_id: Some(message.id),
                error: None,
            });
        }
        Err(err) => {
            // The row stays, marked failed, instead of being deleted: a message
            // that never went out is still something the person wrote, and a gap
            // in the thread looks as if they had never typed it.
            if let Ok(Some(mut row)) = daemon.store.message(client_id) {
                row.ack = joney_protocol::Ack::Failed;
                if daemon.store.upsert_message(&row).is_ok() {
                    daemon.emit(Event::MessageNew { message: row });
                }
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

/// A channel's posts carry two numbers the chat endpoint does not: how many
/// views and how many forwards each one has. They are asked for separately and
/// pushed as they arrive, one event per post, so the row under a post can say
/// what is true rather than nothing.
pub(crate) async fn fetch_channel_counters(
    daemon: &Arc<Daemon>,
    chat_jid: &str,
) -> anyhow::Result<()> {
    let client = daemon.bridge_client();
    let page = client.newsletter_messages(chat_jid, 50).await?;
    for post in &page.data {
        let views = post.views_count.and_then(|v| u32::try_from(v).ok());
        let forwards = post.forwards_count.and_then(|v| u32::try_from(v).ok());
        // Nothing reported is not the same as zero views: WhatsApp gives the view
        // count only to a channel's admins, and 0 to everyone else. A post with
        // neither number is left alone rather than drawn as a row of zeros.
        if views.unwrap_or(0) == 0 && forwards.unwrap_or(0) == 0 {
            continue;
        }
        daemon.emit(Event::NewsletterUpdate {
            jid: chat_jid.to_string(),
            message_id: Some(post.message_id.clone()),
            reactions: None,
            views,
            forwards,
        });
    }
    Ok(())
}

/// Fetch one window from the bridge, store it, and tell the UI it landed.
async fn fetch_window(daemon: &Arc<Daemon>, chat_jid: &str, limit: u32) -> anyhow::Result<()> {
    let client = daemon.bridge_client();
    let page = client.messages(chat_jid, limit, 0, None).await?;
    let mut count = 0u32;
    for wire in &page.data {
        let message = wire_to_message(wire);
        if daemon.store.upsert_message(&message).is_ok() {
            count += 1;
        }
    }
    if count > 0 {
        daemon.emit(Event::Backlog {
            chat_jid: chat_jid.to_string(),
            count,
        });
    }
    Ok(())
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
    // Both directions are `Sent`: the REST view carries no ack state at all, so a
    // message fetched here says it left the account until the socket says
    // otherwise. The branch that used to sit here had the same answer in both
    // arms, which read as if the two cases differed.
    m.ack = joney_protocol::Ack::Sent;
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
    // No percentage: the bridge fetches the bytes in one call and reports nothing
    // along the way, so a number here would be invented. The screen says the file
    // is being fetched and stops guessing.
    daemon.emit(Event::MediaProgress {
        message_id: message_id.to_string(),
        chat_jid: chat_jid.to_string(),
        percent: None,
    });
    let info = client.download_media(message_id, &target).await?;
    let bytes = client.fetch_bytes(&info.file_url).await?;
    let dir = daemon_media_dir(daemon).join(sanitise(chat_jid));
    tokio::fs::create_dir_all(&dir).await?;
    // The message id leads the name: two people sending "photo.jpg" must not
    // overwrite each other, and a file's identity is the message it came with.
    let filename = if info.filename.is_empty() {
        format!("{message_id}.bin")
    } else {
        format!("{message_id}-{}", sanitise(&info.filename))
    };
    let path = dir.join(filename);
    tokio::fs::write(&path, &bytes).await?;

    let mut media = daemon
        .store
        .message(message_id)?
        .and_then(|m| m.media)
        .unwrap_or_default();
    media.state = MediaState::Ready;
    media.bytes = bytes.len() as u64;
    media.local_path = Some(path.to_string_lossy().to_string());
    if media.mime.is_empty() {
        media.mime = info.media_type.clone();
    }
    let _ = want;
    daemon.store.set_media(message_id, &media)?;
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
) -> Reply {
    if participants.is_empty() {
        return Reply::err(id, ErrorCode::BadRequest, "no participants named");
    }
    let client = daemon.bridge_client();
    match client.group_update_participants(jid, participants, action).await {
        Ok(()) => Reply::ok_empty(id),
        Err(e) => Reply::err(id, ErrorCode::BridgeError, e.to_string()),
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

fn media_endpoint(kind: joney_protocol::MediaKind) -> (&'static str, &'static str) {
    match kind {
        joney_protocol::MediaKind::Image => ("/send/image", "image"),
        joney_protocol::MediaKind::Video | joney_protocol::MediaKind::Gif => {
            ("/send/video", "video")
        }
        joney_protocol::MediaKind::Audio | joney_protocol::MediaKind::Voice => {
            ("/send/audio", "audio")
        }
        joney_protocol::MediaKind::Sticker => ("/send/sticker", "sticker"),
        joney_protocol::MediaKind::Document => ("/send/file", "file"),
    }
}

/// Write a group's members to a file beside the media, and answer where it
/// went. The first line names the columns, because a bare list of numbers is a
/// puzzle, and the admin column is a word rather than a flag for the same reason.
async fn write_members_file(
    daemon: &Arc<Daemon>,
    jid: &str,
    members: &[GroupParticipant],
) -> Result<String, String> {
    let dir = daemon_media_dir(daemon);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}-members.csv", sanitise(jid)));
    let text = members_csv(members);
    tokio::fs::write(&path, text)
        .await
        .map_err(|e| e.to_string())?;
    Ok(path.to_string_lossy().into_owned())
}

/// The csv a member list becomes: a header, then one row per person, with the
/// phone as digits rather than a jid, because the file is for a person reading
/// it or a spreadsheet opening it.
fn members_csv(members: &[GroupParticipant]) -> String {
    let mut text = String::from("name,phone,admin\n");
    for person in members {
        text.push_str(&format!(
            "{},{},{}\n",
            quote_csv(&person.name),
            quote_csv(joney_bridge::phone_of(&person.jid)),
            if person.is_admin || person.is_super_admin {
                "yes"
            } else {
                "no"
            },
        ));
    }
    text
}

/// A csv field, quoted only when it has to be: a name can carry a comma, and a
/// quoted field doubles its own quotes.
fn quote_csv(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// Remove what this device downloaded, and say what it cost.
///
/// The message store is the one thing this must never touch, so a media folder
/// that holds the store - or is the store's own folder - is refused rather than
/// cleared: a config that pointed the cache at the store would otherwise delete
/// the store with it. Nothing else is refused, because nothing else here is the
/// store.
fn clear_media_cache(
    media: &std::path::Path,
    db_path: &std::path::Path,
) -> Result<joney_protocol::CacheCleared, String> {
    let mut cleared = joney_protocol::CacheCleared { files: 0, bytes: 0 };
    // A folder that is not there is nothing to clear, not a failure.
    let Ok(media) = std::fs::canonicalize(media) else {
        return Ok(cleared);
    };
    // A cache that is the working directory or a filesystem root is a config
    // that lost its way, and emptying it would take the whole machine with it.
    let here = std::env::current_dir()
        .ok()
        .and_then(|dir| std::fs::canonicalize(dir).ok());
    if media.parent().is_none() || here.as_ref() == Some(&media) {
        return Err(String::from(
            "the media folder is the working directory or a root, which is not a cache; nothing was deleted",
        ));
    }
    if let Ok(store) = std::fs::canonicalize(db_path)
        && store.starts_with(&media)
    {
        return Err(format!(
            "the media folder is {} the message store, so clearing it would delete the store; nothing was deleted",
            if store == media { "the same path as" } else { "around" }
        ));
    }
    for entry in std::fs::read_dir(&media).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        if meta.is_dir() {
            let (bytes, files) = dir_size(&path);
            cleared.bytes += bytes;
            cleared.files += files;
            std::fs::remove_dir_all(&path).map_err(|e| e.to_string())?;
        } else {
            cleared.files += 1;
            cleared.bytes += meta.len();
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
    }
    Ok(cleared)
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

fn group_info(g: joney_bridge::models::GroupInfo) -> GroupInfo {
    GroupInfo {
        jid: g.group_id,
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
        participants: g
            .participants
            .into_iter()
            .map(|p| GroupParticipant {
                jid: p.jid,
                name: p.name,
                is_admin: p.is_admin,
                is_super_admin: p.is_super_admin,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(jid: &str, name: &str, admin: bool) -> GroupParticipant {
        GroupParticipant {
            jid: jid.into(),
            name: name.into(),
            is_admin: admin,
            is_super_admin: false,
        }
    }

    /// Every arm that is not built refuses with a sentence that says why. The
    /// source is read at compile time and each refusal is checked for a real
    /// sentence after it: "not supported" leaves a person with nothing to do, and
    /// the whole point of these arms is that they explain themselves.
    #[test]
    fn every_refusal_says_why() {
        let source = include_str!("commands.rs");
        let marker = "ErrorCode::Unsupported";
        let mut checked = 0;
        for (at, _) in source.match_indices(marker) {
            // The module doc comment names the code without refusing anything.
            let line_start = source[..at].rfind('\n').map(|i| i + 1).unwrap_or(0);
            if source[line_start..at].trim_start().starts_with("//") {
                continue;
            }
            let after = &source[at + marker.len()..];
            let window = &after[..after.len().min(600)];
            let sentence = window
                .split('"')
                .skip(1)
                .step_by(2)
                .find(|text| text.len() >= 40);
            assert!(
                sentence.is_some() || window.contains("CALLS_NOT_BUILT"),
                "a refusal at byte {at} says nothing useful: {:?}",
                &window[..window.len().min(160)]
            );
            checked += 1;
        }
        assert!(
            checked >= 20,
            "the scan should have found the refusals, found {checked}"
        );
    }

    #[test]
    fn a_member_list_is_a_csv_a_person_can_read() {
        let text = members_csv(&[
            member("919812345678@s.whatsapp.net", "Aarav", true),
            member("919800000000@s.whatsapp.net", "", false),
        ]);
        assert_eq!(
            text,
            "name,phone,admin\nAarav,919812345678,yes\n,919800000000,no\n",
            "a name is not guessed and a number loses its server"
        );
    }

    #[test]
    fn a_name_with_a_comma_or_a_quote_is_quoted() {
        assert_eq!(quote_csv("Aarav"), "Aarav");
        assert_eq!(quote_csv(""), "");
        assert_eq!(quote_csv("Singh, Aarav"), "\"Singh, Aarav\"");
        assert_eq!(quote_csv("the \"boss\""), "\"the \"\"boss\"\"\"");
    }

    #[test]
    fn file_names_cannot_escape_their_directory() {
        assert_eq!(sanitise("../../etc/passwd"), ".._.._etc_passwd");
        assert_eq!(sanitise("a@b.com"), "a_b.com");
        assert_eq!(sanitise("report.pdf"), "report.pdf");
    }
}
