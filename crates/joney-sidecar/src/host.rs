//! The sidecar as a session host.
//!
//! The sidecar is a blocking child process: it writes frames and waits on a
//! pipe. Every call therefore runs on the blocking pool, behind one lock, so a
//! QR that takes ten seconds to arrive cannot hold the runtime still and cannot
//! race a second request down the same pipe.
//!
//! What this host can do today is exactly what the sidecar can do: pair, say
//! whether it is paired, list the conversations it has been told about, and
//! unlink. Everything else it refuses with a sentence rather than pretending.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use joney_session::{
    Pairing, SentText, SessionChat, SessionError, SessionEvent, SessionFuture, SessionHost,
    SessionChatPresence, SessionContact, SessionEdited, SessionMedia, SessionMediaFile,
    SessionMessage, SessionPresence, SessionReaction, SessionReceipt, SessionRevoked,
    SessionState,
};
use tokio::sync::Mutex;

use crate::{Frame, Request, Sidecar, Transport};

/// How long a QR may take to arrive before the sidecar is called stuck.
const QR_TIMEOUT: Duration = Duration::from_secs(45);
/// How long an ordinary request may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(20);

pub struct SidecarHost {
    exe: PathBuf,
    data: PathBuf,
    /// Arguments beyond the data directory. The product passes none; the tests
    /// use them to point the fake sidecar at a mode.
    extra: Vec<String>,
    /// Stdio, or the named pipe the spec asks for on Windows.
    transport: Transport,
    /// Spawned on first use, kept for the life of the host. `None` means the
    /// process has not been started yet or has exited.
    inner: Arc<Mutex<Option<Sidecar>>>,
    /// Whether the QR flow has been started. The sidecar refuses a second
    /// start, and every later call wants the next code, not a new flow.
    pairing_started: std::sync::atomic::AtomicBool,
}

impl SidecarHost {
    pub fn new(exe: impl Into<PathBuf>, data: impl Into<PathBuf>) -> SidecarHost {
        SidecarHost::with_args(exe, data, Vec::new())
    }

    pub fn with_args(
        exe: impl Into<PathBuf>,
        data: impl Into<PathBuf>,
        extra: Vec<String>,
    ) -> SidecarHost {
        SidecarHost {
            exe: exe.into(),
            data: data.into(),
            extra,
            transport: Transport::Stdio,
            inner: Arc::new(Mutex::new(None)),
            pairing_started: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The same host, speaking over a named pipe instead of stdio.
    #[cfg(windows)]
    pub fn over_pipe(
        exe: impl Into<PathBuf>,
        data: impl Into<PathBuf>,
        pipe: impl Into<String>,
    ) -> SidecarHost {
        SidecarHost {
            exe: exe.into(),
            data: data.into(),
            extra: Vec::new(),
            transport: Transport::Pipe(pipe.into()),
            inner: Arc::new(Mutex::new(None)),
            pairing_started: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Which transport this host uses, for diagnostics.
    pub fn transport(&self) -> &Transport {
        &self.transport
    }

    pub fn exe(&self) -> &Path {
        &self.exe
    }

    /// Run `f` against the live sidecar on the blocking pool, spawning it first
    /// if it is not running.
    async fn with<T, F>(&self, what: &'static str, f: F) -> Result<T, SessionError>
    where
        F: FnOnce(&mut Sidecar) -> Result<T, SessionError> + Send + 'static,
        T: Send + 'static,
    {
        let inner = self.inner.clone();
        let exe = self.exe.clone();
        let data = self.data.clone();
        let extra: Vec<String> = self.extra.clone();
        let transport = self.transport.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = inner.blocking_lock();
            if guard.is_none() {
                let args: Vec<&str> = extra.iter().map(String::as_str).collect();
                let spawned = Sidecar::spawn_transport(&exe, &data, &args, transport)
                    .map_err(|e| SessionError::Transport(e.to_string()))?;
                *guard = Some(spawned);
            }
            let sidecar = guard
                .as_mut()
                .ok_or_else(|| SessionError::Transport("the sidecar did not start".into()))?;
            let result = f(sidecar);
            if result.is_err() {
                // A transport failure leaves the pipe in an unknown state, so
                // the next call starts a fresh process instead of reading
                // someone else's leftovers.
                if matches!(result, Err(SessionError::Transport(_))) {
                    *guard = None;
                }
            }
            result
        })
        .await
        .map_err(|e| SessionError::Transport(format!("the {what} task failed: {e}")))?
    }
}

impl SidecarHost {
    /// Send one text message as a forward: WhatsApp marks it, so the person
    /// receiving it knows where it came from.
    pub async fn send_forwarded(
        &self,
        to: &str,
        text: &str,
        client_id: &str,
    ) -> Result<crate::Sent, SessionError> {
        let to = to.to_string();
        let text = text.to_string();
        let client_id = client_id.to_string();
        self.with("send_forwarded", move |sidecar| {
            sidecar
                .send_forwarded(&to, &text, &client_id, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Send one text message through the session, and wait for WhatsApp to
    /// accept it.
    ///
    /// This is not on the trait yet: the trait is the session-level surface, and
    /// the daemon's send path still goes through the bridge client. When it
    /// moves, this becomes the trait's method.
    pub async fn send_text(
        &self,
        to: &str,
        text: &str,
        client_id: &str,
    ) -> Result<crate::Sent, SessionError> {
        let to = to.to_string();
        let text = text.to_string();
        let client_id = client_id.to_string();
        self.with("send_text", move |sidecar| {
            sidecar
                .send_text(&to, &text, &client_id, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Create a poll through the session: a question, at least two answers, and
    /// how many of them one person may pick.
    pub async fn send_poll(
        &self,
        to: &str,
        question: &str,
        options: Vec<String>,
        max_answers: u32,
        client_id: &str,
    ) -> Result<crate::Sent, SessionError> {
        let to = to.to_string();
        let question = question.to_string();
        let client_id = client_id.to_string();
        self.with("send_poll", move |sidecar| {
            sidecar
                .send_poll(&to, &question, options, max_answers, &client_id, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Read who the account's statuses go to.
    pub async fn status_privacy(&self) -> Result<crate::StatusAudience, SessionError> {
        self.with("status_privacy", |sidecar| {
            sidecar.status_privacy(CALL_TIMEOUT).map_err(|e| match e {
                crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                other => SessionError::Transport(other.to_string()),
            })
        })
        .await
    }

    /// Change one privacy setting.
    pub async fn privacy_set(
        &self,
        field: &str,
        value: &str,
    ) -> Result<crate::PrivacyFrame, SessionError> {
        let field = field.to_string();
        let value = value.to_string();
        self.with("privacy_set", move |sidecar| {
            sidecar
                .privacy_set(&field, &value, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Send one file as a forward.
    pub async fn send_media_forwarded(
        &self,
        to: &str,
        path: &str,
        kind: &str,
        caption: &str,
        client_id: &str,
    ) -> Result<crate::Sent, SessionError> {
        let to = to.to_string();
        let path = path.to_string();
        let kind = kind.to_string();
        let caption = caption.to_string();
        let client_id = client_id.to_string();
        self.with("send_media_forwarded", move |sidecar| {
            sidecar
                .send_media_forwarded(&to, &path, &kind, &caption, &client_id, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Read the account's privacy settings.
    pub async fn privacy(&self) -> Result<crate::PrivacyFrame, SessionError> {
        self.with("privacy_get", |sidecar| {
            sidecar.privacy(CALL_TIMEOUT).map_err(|e| match e {
                crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                other => SessionError::Transport(other.to_string()),
            })
        })
        .await
    }

    /// Ask the server what a group says about itself.
    pub async fn group_info(
        &self,
        jid: &str,
    ) -> Result<crate::GroupFacts, SessionError> {
        let jid = jid.to_string();
        self.with("group_info", move |sidecar| {
            sidecar.group_info(&jid, CALL_TIMEOUT).map_err(|e| match e {
                crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                other => SessionError::Transport(other.to_string()),
            })
        })
        .await
    }

    /// Ask the server what a channel says about itself.
    pub async fn channel_info(&self, id: &str) -> Result<crate::ChannelFrame, SessionError> {
        let id = id.to_string();
        self.with("channel_info", move |sidecar| {
            sidecar.channel_info(&id, CALL_TIMEOUT).map_err(|e| match e {
                crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                other => SessionError::Transport(other.to_string()),
            })
        })
        .await
    }

    /// The numbers this account has blocked.
    pub async fn blocklist(&self) -> Result<Vec<String>, SessionError> {
        self.with("blocklist", |sidecar| {
            sidecar.blocklist(CALL_TIMEOUT).map_err(|e| match e {
                crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                other => SessionError::Transport(other.to_string()),
            })
        })
        .await
    }

    /// Block or unblock one number.
    pub async fn block(&self, jid: &str, on: bool) -> Result<Vec<String>, SessionError> {
        let jid = jid.to_string();
        self.with("block", move |sidecar| {
            sidecar.block(&jid, on, CALL_TIMEOUT).map_err(|e| match e {
                crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                other => SessionError::Transport(other.to_string()),
            })
        })
        .await
    }

    /// Make a group.
    pub async fn group_create(
        &self,
        name: &str,
        participants: &[String],
    ) -> Result<(String, String), SessionError> {
        let name = name.to_string();
        let participants = participants.to_vec();
        self.with("group_create", move |sidecar| {
            sidecar
                .group_create(&name, &participants, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Add, remove, promote or demote people in a group.
    pub async fn group_members(
        &self,
        jid: &str,
        action: &str,
        participants: &[String],
    ) -> Result<Vec<crate::GroupParticipant>, SessionError> {
        let jid = jid.to_string();
        let action = action.to_string();
        let participants = participants.to_vec();
        self.with("group_members", move |sidecar| {
            sidecar
                .group_members(&jid, &action, &participants, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Leave a group.
    pub async fn group_leave(&self, jid: &str) -> Result<(), SessionError> {
        let jid = jid.to_string();
        self.with("group_leave", move |sidecar| {
            sidecar.group_leave(&jid, CALL_TIMEOUT).map_err(|e| match e {
                crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                other => SessionError::Transport(other.to_string()),
            })
        })
        .await
    }

    /// Ask for a group's invite link, or for a new one.
    pub async fn group_invite(&self, jid: &str, reset: bool) -> Result<String, SessionError> {
        let jid = jid.to_string();
        self.with("group_invite", move |sidecar| {
            sidecar.group_invite(&jid, reset, CALL_TIMEOUT).map_err(|e| match e {
                crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                other => SessionError::Transport(other.to_string()),
            })
        })
        .await
    }

    /// List the people waiting to be let into a group.
    pub async fn group_requests(
        &self,
        jid: &str,
    ) -> Result<Vec<crate::GroupParticipant>, SessionError> {
        let jid = jid.to_string();
        self.with("group_requests", move |sidecar| {
            sidecar.group_requests(&jid, CALL_TIMEOUT).map_err(|e| match e {
                crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                other => SessionError::Transport(other.to_string()),
            })
        })
        .await
    }

    /// Let one person waiting into a group, or turn them away.
    pub async fn group_request(
        &self,
        jid: &str,
        participant: &str,
        approve: bool,
    ) -> Result<(), SessionError> {
        let jid = jid.to_string();
        let participant = participant.to_string();
        self.with("group_request", move |sidecar| {
            sidecar
                .group_request(&jid, &participant, approve, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Take a message back from everyone.
    pub async fn revoke_message(&self, jid: &str, id: &str) -> Result<(), SessionError> {
        let jid = jid.to_string();
        let id = id.to_string();
        self.with("revoke_message", move |sidecar| {
            sidecar
                .revoke_message(&jid, &id, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Ask for one person's presence and typing.
    pub async fn presence_subscribe(&self, jid: &str) -> Result<(), SessionError> {
        let jid = jid.to_string();
        self.with("presence_subscribe", move |sidecar| {
            sidecar
                .presence_subscribe(&jid, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Mark messages read. The sender and time are the last message's own.
    pub async fn mark_read(
        &self,
        jid: &str,
        ids: &[String],
        sender: &str,
        ts: i64,
    ) -> Result<(), SessionError> {
        let jid = jid.to_string();
        let ids = ids.to_vec();
        let sender = sender.to_string();
        self.with("mark_read", move |sidecar| {
            sidecar
                .mark_read(&jid, &ids, &sender, ts, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Say that a voice note was played. The sender and time are the voice
    /// note's own.
    pub async fn mark_played(
        &self,
        jid: &str,
        id: &str,
        sender: &str,
        ts: i64,
    ) -> Result<(), SessionError> {
        let jid = jid.to_string();
        let id = id.to_string();
        let sender = sender.to_string();
        self.with("mark_played", move |sidecar| {
            sidecar
                .mark_played(&jid, &id, &sender, ts, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Set a chat's disappearing-message timer.
    pub async fn disappearing(&self, jid: &str, secs: i64) -> Result<(), SessionError> {
        let jid = jid.to_string();
        self.with("disappearing", move |sidecar| {
            sidecar
                .disappearing(&jid, secs, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Change what this account says about itself.
    pub async fn profile_set(&self, field: &str, value: &str) -> Result<(), SessionError> {
        let field = field.to_string();
        let value = value.to_string();
        self.with("profile_set", move |sidecar| {
            sidecar
                .profile_set(&field, &value, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Create, rename or delete a label.
    pub async fn label_edit(
        &self,
        id: &str,
        name: &str,
        color: i32,
        deleted: bool,
    ) -> Result<(), SessionError> {
        let id = id.to_string();
        let name = name.to_string();
        self.with("label_edit", move |sidecar| {
            sidecar
                .label_edit(&id, &name, color, deleted, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// What this account says about itself.
    pub async fn profile(&self) -> Result<joney_session::SessionProfile, SessionError> {
        self.with("profile_get", |sidecar| {
            sidecar.profile(CALL_TIMEOUT).map_err(|e| match e {
                crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                other => SessionError::Transport(other.to_string()),
            })
        })
        .await
        .map(|answer| joney_session::SessionProfile {
            jid: answer.jid,
            push_name: answer.push_name,
            about: answer.about,
            devices: answer.devices,
        })
    }

    /// Say whether this account is typing in a chat.
    pub async fn typing(&self, jid: &str, state: &str) -> Result<(), SessionError> {
        let jid = jid.to_string();
        let state = state.to_string();
        self.with("typing", move |sidecar| {
            sidecar
                .typing(&jid, &state, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Vote on a poll. The sender and time are the poll message's own.
    pub async fn poll_vote(
        &self,
        jid: &str,
        id: &str,
        sender: &str,
        ts: i64,
        from_me: bool,
        options: &[String],
    ) -> Result<(), SessionError> {
        let jid = jid.to_string();
        let id = id.to_string();
        let sender = sender.to_string();
        let options = options.to_vec();
        self.with("poll_vote", move |sidecar| {
            sidecar
                .poll_vote(&jid, &id, &sender, ts, from_me, &options, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Put an emoji on a message, or take this account's own off with an empty
    /// one.
    pub async fn react_message(&self, jid: &str, id: &str, emoji: &str) -> Result<(), SessionError> {
        let jid = jid.to_string();
        let id = id.to_string();
        let emoji = emoji.to_string();
        self.with("react_message", move |sidecar| {
            sidecar
                .react_message(&jid, &id, &emoji, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Change the text of a message this account sent.
    pub async fn edit_message(&self, jid: &str, id: &str, text: &str) -> Result<(), SessionError> {
        let jid = jid.to_string();
        let id = id.to_string();
        let text = text.to_string();
        self.with("edit_message", move |sidecar| {
            sidecar
                .edit_message(&jid, &id, &text, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Pin, archive or mute a chat.
    pub async fn set_chat_flag(
        &self,
        jid: &str,
        what: &str,
        on: bool,
        until: Option<i64>,
    ) -> Result<(), SessionError> {
        let jid = jid.to_string();
        let what = what.to_string();
        self.with("chat_flag", move |sidecar| {
            sidecar
                .set_chat_flag(&jid, &what, on, until, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Change one thing about a group.
    pub async fn group_set(&self, jid: &str, field: &str, value: &str) -> Result<(), SessionError> {
        let jid = jid.to_string();
        let field = field.to_string();
        let value = value.to_string();
        self.with("group_set", move |sidecar| {
            sidecar
                .group_set(&jid, &field, &value, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Create a channel.
    pub async fn channel_create(
        &self,
        name: &str,
        description: Option<&str>,
    ) -> Result<crate::ChannelFrame, SessionError> {
        let name = name.to_string();
        let description = description.map(str::to_string);
        self.with("channel_create", move |sidecar| {
            sidecar
                .channel_create(&name, description.as_deref(), CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// The channels this account follows.
    pub async fn channels(&self) -> Result<Vec<crate::ChannelFrame>, SessionError> {
        self.with("channels", |sidecar| {
            sidecar.channels(CALL_TIMEOUT).map_err(|e| match e {
                crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                other => SessionError::Transport(other.to_string()),
            })
        })
        .await
    }

    /// A channel's last few posts.
    pub async fn channel_messages(
        &self,
        id: &str,
        before: Option<&str>,
        count: u32,
    ) -> Result<Vec<crate::ChannelPostFrame>, SessionError> {
        let id = id.to_string();
        let before = before.map(str::to_string);
        self.with("channel_messages", move |sidecar| {
            sidecar
                .channel_messages(&id, before.as_deref(), count, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Follow or unfollow a channel.
    pub async fn channel_follow(&self, id: &str, on: bool) -> Result<(), SessionError> {
        let id = id.to_string();
        self.with("channel_follow", move |sidecar| {
            sidecar
                .channel_follow(&id, on, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Mute or unmute a channel.
    pub async fn channel_mute(&self, id: &str, on: bool) -> Result<(), SessionError> {
        let id = id.to_string();
        self.with("channel_mute", move |sidecar| {
            sidecar
                .channel_mute(&id, on, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Post a text status.
    pub async fn send_status(
        &self,
        kind: &str,
        text: &str,
        path: Option<&str>,
        background: Option<&str>,
        font: Option<&str>,
        client_id: &str,
    ) -> Result<crate::Sent, SessionError> {
        let kind = kind.to_string();
        let path = path.map(str::to_string);
        let text = text.to_string();
        let background = background.map(str::to_string);
        let font = font.map(str::to_string);
        let client_id = client_id.to_string();
        self.with("send_status", move |sidecar| {
            sidecar
                .send_status(
                    &kind,
                    &text,
                    path.as_deref(),
                    background.as_deref(),
                    font.as_deref(),
                    &client_id,
                    CALL_TIMEOUT,
                )
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }

    /// Decode a media file the sidecar wrote into a small RGB grid.
    ///
    /// Also not on the trait yet, for the same reason as `send_text`: the draw
    /// path that needs it is the TUI's, and the trait is the daemon's surface.
    pub async fn media_tile(
        &self,
        path: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(u16, u16, Vec<u8>), SessionError> {
        let path = path.to_string();
        self.with("media_tile", move |sidecar| {
            sidecar
                .media_tile(&path, cols, rows, CALL_TIMEOUT)
                .map_err(|e| match e {
                    crate::SidecarError::Refused { what, why } => SessionError::Refused { what, why },
                    crate::SidecarError::Failed { what, why } => SessionError::Refused { what, why },
                    other => SessionError::Transport(other.to_string()),
                })
        })
        .await
    }
}

/// One frame, as an event the backend can act on. Frames that answer a request
/// rather than announce something are `None`.
fn as_event(frame: Frame) -> Option<SessionEvent> {
    match frame {
        Frame::Message {
            chat,
            id,
            from,
            from_me,
            text,
            ts,
            push_name,
        } => Some(SessionEvent::Message(SessionMessage {
            chat,
            id,
            from,
            from_me,
            text,
            ts,
            push_name,
        })),
        Frame::State {
            connected,
            logged_in,
            me,
        } => Some(SessionEvent::State(SessionState {
            paired: logged_in,
            connected,
            me,
        })),
        Frame::Receipt {
            chat,
            from,
            ids,
            kind,
            ts,
        } => Some(SessionEvent::Receipt(SessionReceipt {
            chat,
            from,
            ids,
            kind,
            ts,
        })),
        Frame::Reaction {
            chat,
            id,
            from,
            emoji,
            ts,
        } => Some(SessionEvent::Reaction(SessionReaction {
            chat,
            id,
            from,
            emoji,
            ts,
        })),
        Frame::MessageRevoked { chat, id } => {
            Some(SessionEvent::Revoked(SessionRevoked { chat, id }))
        }
        Frame::MessageEdited {
            chat,
            id,
            text,
            ts,
        } => Some(SessionEvent::Edited(SessionEdited {
            chat,
            id,
            text,
            ts,
        })),
        Frame::Presence { from, state, ts } => {
            Some(SessionEvent::Presence(SessionPresence { from, state, ts }))
        }
        Frame::ChatPresence { chat, from, state } => {
            Some(SessionEvent::ChatPresence(SessionChatPresence { chat, from, state }))
        }
        Frame::Conversation {
            chat,
            name,
            unread,
            ts,
        } => Some(SessionEvent::Conversation(SessionChat {
            jid: chat,
            name,
            unread: Some(unread),
            last_ts: Some(ts),
        })),
        Frame::ChatArchive { chat, archived } => {
            Some(SessionEvent::Archived { jid: chat, archived })
        }
        Frame::ChatRead { chat, read } => Some(SessionEvent::ChatRead { jid: chat, read }),
        Frame::ChatClear { chat, ts } => Some(SessionEvent::ChatCleared {
            jid: chat,
            before_ts: ts,
        }),
        Frame::ChatDelete { chat } => Some(SessionEvent::ChatDeleted { jid: chat }),
        Frame::HistoryMessage {
            chat,
            id,
            from,
            from_me,
            text,
            ts,
        } => Some(SessionEvent::Message(SessionMessage {
            chat,
            id,
            from,
            from_me,
            text,
            ts,
            // A history sync carries no push name; the contacts it does carry
            // are the backend's to store, not something to invent here.
            push_name: String::new(),
        })),
        Frame::Contact { jid, name } => Some(SessionEvent::Contact(SessionContact { jid, name })),
        Frame::Media {
            chat,
            id,
            kind,
            mime,
            caption,
            size,
            ts,
        } => Some(SessionEvent::Media(SessionMedia {
            chat,
            id,
            kind,
            mime,
            caption,
            size,
            ts,
        })),
        Frame::MediaFile {
            chat,
            id,
            path,
            size,
        } => Some(SessionEvent::MediaFile(SessionMediaFile {
            chat,
            id,
            path,
            size,
        })),
        Frame::Pair { jid, .. } => Some(SessionEvent::Paired { jid }),
        Frame::Qr { code, timeout } => Some(SessionEvent::Qr {
            code,
            expires_in: timeout,
        }),
        // These answer a request somebody else is waiting on.
        Frame::Ready { .. }
        | Frame::Chats { .. }
        | Frame::Sent { .. }
        | Frame::Unsupported { .. }
        | Frame::Tile { .. }
        | Frame::Group { .. }
        | Frame::Privacy { .. }
        | Frame::StatusPrivacy { .. }
        | Frame::Channel { .. }
        | Frame::Channels { .. }
        | Frame::ChannelMessages { .. }
        | Frame::StatusPosted { .. }
        | Frame::GroupLeft { .. }
        | Frame::Blocklist { .. }
        | Frame::ChannelFollow { .. }
        | Frame::ChannelMute { .. }
        | Frame::Error { .. }
        | Frame::Bye => None,
        // An invite link and a group change answer commands, not events.
        | Frame::GroupInvite { .. } => None,
        | Frame::GroupSet { .. } => None,
        // A label edit is account state the client keeps for itself.
        Frame::Label {
            id,
            name,
            color,
            deleted,
        } => Some(joney_session::SessionEvent::Label(
            joney_session::SessionLabel {
                id,
                name,
                color: Some(color.to_string()),
                deleted,
            },
        )),
        | Frame::GroupRequests { .. }
        | Frame::ChatFlag { .. }
        | Frame::Edited { .. }
        | Frame::Revoked { .. }
        | Frame::Reacted { .. }
        | Frame::PollVoted { .. }
        | Frame::ReadMarked { .. }
        | Frame::PlayedMarked { .. }
        | Frame::Profile { .. }
        | Frame::DisappearingSet { .. }
        | Frame::ProfileSet { .. }
        | Frame::LabelEdit { .. }
        | Frame::TypingSet { .. }
        | Frame::PresenceSubscribed { .. } => None,
    }
}

impl SessionHost for SidecarHost {
    fn send_media(
        &self,
        to: &str,
        path: &str,
        kind: &str,
        caption: &str,
        client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        let to = to.to_string();
        let path = path.to_string();
        let kind = kind.to_string();
        let caption = caption.to_string();
        let client_id = client_id.to_string();
        Box::pin(async move {
            let sent = self
                .with("send_media", move |sidecar| {
                    sidecar
                        .send_media(&to, &path, &kind, &caption, &client_id, CALL_TIMEOUT)
                        .map_err(|e| match e {
                            crate::SidecarError::Refused { what, why } => {
                                SessionError::Refused { what, why }
                            }
                            crate::SidecarError::Failed { what, why } => {
                                SessionError::Refused { what, why }
                            }
                            other => SessionError::Transport(other.to_string()),
                        })
                })
                .await?;
            Ok(SentText {
                id: sent.id,
                jid: sent.jid,
                ts: if sent.ts > 0 { Some(sent.ts) } else { None },
            })
        })
    }

    fn download_media(&self, chat: &str, id: &str) -> SessionFuture<'_, SessionMediaFile> {
        let chat = chat.to_string();
        let id = id.to_string();
        Box::pin(async move {
            self.with("download_media", move |sidecar| {
                let (path, size) = sidecar
                    .download_media(&chat, &id, CALL_TIMEOUT)
                    .map_err(|e| match e {
                        crate::SidecarError::Refused { what, why } => {
                            SessionError::Refused { what, why }
                        }
                        crate::SidecarError::Failed { what, why } => {
                            SessionError::Refused { what, why }
                        }
                        other => SessionError::Transport(other.to_string()),
                    })?;
                Ok(SessionMediaFile {
                    chat,
                    id,
                    path,
                    size,
                })
            })
            .await
        })
    }

    fn media_tile(
        &self,
        path: &str,
        cols: u16,
        rows: u16,
    ) -> SessionFuture<'_, joney_session::SessionTile> {
        let path = path.to_string();
        Box::pin(async move {
            // The inherent method on this type is the one that talks to the
            // sidecar; the fully qualified call says so and cannot recurse.
            let (width, height, rgb) = SidecarHost::media_tile(self, &path, cols, rows).await?;
            Ok(joney_session::SessionTile {
                width,
                height,
                rgb,
            })
        })
    }

    fn status_privacy(&self) -> SessionFuture<'_, joney_session::SessionStatusAudience> {
        Box::pin(async move {
            let audience = SidecarHost::status_privacy(self).await?;
            Ok(joney_session::SessionStatusAudience {
                rule: audience.rule,
                listed: audience.listed,
                is_default: audience.is_default,
            })
        })
    }

    fn privacy(&self) -> SessionFuture<'_, joney_session::SessionPrivacy> {
        Box::pin(async move {
            let frame = SidecarHost::privacy(self).await?;
            Ok(joney_session::SessionPrivacy {
                last_seen: frame.last_seen,
                profile_photo: frame.profile_photo,
                status: frame.status,
                read_receipts: frame.read_receipts,
                group_add: frame.group_add,
            })
        })
    }

    fn channel_info(&self, id: &str) -> SessionFuture<'_, joney_session::SessionChannel> {
        let id = id.to_string();
        Box::pin(async move {
            let frame = SidecarHost::channel_info(self, &id).await?;
            Ok(joney_session::SessionChannel {
                id: frame.id,
                name: frame.name,
                description: frame.description,
                subscribers: frame.subscribers,
                verified: frame.verified,
                invite: frame.invite,
                muted: frame.muted,
            })
        })
    }

    fn blocklist(&self) -> SessionFuture<'_, Vec<String>> {
        Box::pin(async move { SidecarHost::blocklist(self).await })
    }

    fn block(&self, jid: &str, on: bool) -> SessionFuture<'_, Vec<String>> {
        let jid = jid.to_string();
        Box::pin(async move { SidecarHost::block(self, &jid, on).await })
    }

    fn group_create(
        &self,
        name: &str,
        participants: &[String],
    ) -> SessionFuture<'_, joney_session::SessionGroup> {
        let name = name.to_string();
        let participants = participants.to_vec();
        Box::pin(async move {
            let (jid, subject) = SidecarHost::group_create(self, &name, &participants).await?;
            Ok(joney_session::SessionGroup {
                jid,
                subject,
                participants: Vec::new(),
                // A group that was just made has no rules set on it, and the card
                // asks for the group itself straight after this, so nothing is
                // decided from these five.
                topic: String::new(),
                locked: false,
                announce: false,
                join_approval: false,
                member_add_mode: String::new(),
                disappearing_secs: 0,
            })
        })
    }

    fn group_members(
        &self,
        jid: &str,
        action: &str,
        participants: &[String],
    ) -> SessionFuture<'_, Vec<joney_session::SessionParticipant>> {
        let jid = jid.to_string();
        let action = action.to_string();
        let participants = participants.to_vec();
        Box::pin(async move {
            let people = SidecarHost::group_members(self, &jid, &action, &participants).await?;
            Ok(people
                .into_iter()
                .map(|person| joney_session::SessionParticipant {
                    jid: person.jid,
                    admin: person.admin,
                })
                .collect())
        })
    }

    fn group_leave(&self, jid: &str) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        Box::pin(async move { SidecarHost::group_leave(self, &jid).await })
    }

    fn group_invite(&self, jid: &str, reset: bool) -> SessionFuture<'_, String> {
        let jid = jid.to_string();
        Box::pin(async move { SidecarHost::group_invite(self, &jid, reset).await })
    }

    fn group_requests(
        &self,
        jid: &str,
    ) -> SessionFuture<'_, Vec<joney_session::SessionParticipant>> {
        let jid = jid.to_string();
        Box::pin(async move {
            let people = SidecarHost::group_requests(self, &jid).await?;
            Ok(people
                .into_iter()
                .map(|p| joney_session::SessionParticipant {
                    jid: p.jid,
                    admin: p.admin,
                })
                .collect())
        })
    }

    fn group_request(
        &self,
        jid: &str,
        participant: &str,
        approve: bool,
    ) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        let participant = participant.to_string();
        Box::pin(async move {
            SidecarHost::group_request(self, &jid, &participant, approve).await
        })
    }

    fn revoke_message(&self, jid: &str, id: &str) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        let id = id.to_string();
        Box::pin(async move { SidecarHost::revoke_message(self, &jid, &id).await })
    }

    fn presence_subscribe(&self, jid: &str) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        Box::pin(async move { SidecarHost::presence_subscribe(self, &jid).await })
    }

    fn mark_read(
        &self,
        jid: &str,
        ids: &[String],
        sender: &str,
        ts: i64,
    ) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        let ids = ids.to_vec();
        let sender = sender.to_string();
        Box::pin(async move { SidecarHost::mark_read(self, &jid, &ids, &sender, ts).await })
    }

    fn disappearing(&self, jid: &str, secs: i64) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        Box::pin(async move { SidecarHost::disappearing(self, &jid, secs).await })
    }

    fn profile_set(&self, field: &str, value: &str) -> SessionFuture<'_, ()> {
        let field = field.to_string();
        let value = value.to_string();
        Box::pin(async move { SidecarHost::profile_set(self, &field, &value).await })
    }

    fn profile(&self) -> SessionFuture<'_, joney_session::SessionProfile> {
        Box::pin(async move { SidecarHost::profile(self).await })
    }

    fn label_edit(&self, id: &str, name: &str, color: i32, deleted: bool) -> SessionFuture<'_, ()> {
        let id = id.to_string();
        let name = name.to_string();
        Box::pin(async move { SidecarHost::label_edit(self, &id, &name, color, deleted).await })
    }

    fn mark_played(&self, jid: &str, id: &str, sender: &str, ts: i64) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        let id = id.to_string();
        let sender = sender.to_string();
        Box::pin(async move { SidecarHost::mark_played(self, &jid, &id, &sender, ts).await })
    }

    fn typing(&self, jid: &str, state: &str) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        let state = state.to_string();
        Box::pin(async move { SidecarHost::typing(self, &jid, &state).await })
    }

    fn poll_vote(
        &self,
        jid: &str,
        id: &str,
        sender: &str,
        ts: i64,
        from_me: bool,
        options: &[String],
    ) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        let id = id.to_string();
        let sender = sender.to_string();
        let options = options.to_vec();
        Box::pin(async move {
            SidecarHost::poll_vote(self, &jid, &id, &sender, ts, from_me, &options).await
        })
    }

    fn react_message(&self, jid: &str, id: &str, emoji: &str) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        let id = id.to_string();
        let emoji = emoji.to_string();
        Box::pin(async move { SidecarHost::react_message(self, &jid, &id, &emoji).await })
    }

    fn edit_message(&self, jid: &str, id: &str, text: &str) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        let id = id.to_string();
        let text = text.to_string();
        Box::pin(async move { SidecarHost::edit_message(self, &jid, &id, &text).await })
    }

    fn set_chat_flag(
        &self,
        jid: &str,
        what: &str,
        on: bool,
        until: Option<i64>,
    ) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        let what = what.to_string();
        Box::pin(async move { SidecarHost::set_chat_flag(self, &jid, &what, on, until).await })
    }

    fn group_set(&self, jid: &str, field: &str, value: &str) -> SessionFuture<'_, ()> {
        let jid = jid.to_string();
        let field = field.to_string();
        let value = value.to_string();
        Box::pin(async move { SidecarHost::group_set(self, &jid, &field, &value).await })
    }

    fn channel_create(
        &self,
        name: &str,
        description: Option<&str>,
    ) -> SessionFuture<'_, joney_session::SessionChannel> {
        let name = name.to_string();
        let description = description.map(str::to_string);
        Box::pin(async move {
            let frame = SidecarHost::channel_create(self, &name, description.as_deref()).await?;
            Ok(joney_session::SessionChannel {
                id: frame.id,
                name: frame.name,
                description: frame.description,
                subscribers: frame.subscribers,
                verified: frame.verified,
                invite: frame.invite,
                muted: frame.muted,
            })
        })
    }

    fn channels(&self) -> SessionFuture<'_, Vec<joney_session::SessionChannel>> {
        Box::pin(async move {
            let frames = SidecarHost::channels(self).await?;
            Ok(frames
                .into_iter()
                .map(|frame| joney_session::SessionChannel {
                    id: frame.id,
                    name: frame.name,
                    description: frame.description,
                    subscribers: frame.subscribers,
                    verified: frame.verified,
                    invite: frame.invite,
                    muted: frame.muted,
                })
                .collect())
        })
    }

    fn channel_messages(
        &self,
        id: &str,
        before: Option<&str>,
        count: u32,
    ) -> SessionFuture<'_, Vec<joney_session::SessionMessage>> {
        let id = id.to_string();
        let before = before.map(str::to_string);
        Box::pin(async move {
            let posts = SidecarHost::channel_messages(self, &id, before.as_deref(), count).await?;
            Ok(posts
                .into_iter()
                .map(|post| joney_session::SessionMessage {
                    chat: id.clone(),
                    id: post.id,
                    // A post is written by the channel itself.
                    from: id.clone(),
                    from_me: false,
                    text: post.text,
                    ts: post.ts,
                    push_name: String::new(),
                })
                .collect())
        })
    }

    fn send_status(
        &self,
        kind: &str,
        text: &str,
        path: Option<&str>,
        background: Option<&str>,
        font: Option<&str>,
        client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        let kind = kind.to_string();
        let path = path.map(str::to_string);
        let text = text.to_string();
        let background = background.map(str::to_string);
        let font = font.map(str::to_string);
        let client_id = client_id.to_string();
        Box::pin(async move {
            let sent = SidecarHost::send_status(
                self,
                &kind,
                &text,
                path.as_deref(),
                background.as_deref(),
                font.as_deref(),
                &client_id,
            )
            .await?;
            Ok(SentText {
                id: sent.id,
                // A status has no chat of its own beyond the broadcast list.
                jid: sent.jid,
                ts: if sent.ts > 0 { Some(sent.ts) } else { None },
            })
        })
    }

    fn channel_follow(&self, id: &str, on: bool) -> SessionFuture<'_, ()> {
        let id = id.to_string();
        Box::pin(async move { SidecarHost::channel_follow(self, &id, on).await })
    }

    fn channel_mute(&self, id: &str, on: bool) -> SessionFuture<'_, ()> {
        let id = id.to_string();
        Box::pin(async move { SidecarHost::channel_mute(self, &id, on).await })
    }

    fn privacy_set(
        &self,
        field: &str,
        value: &str,
    ) -> SessionFuture<'_, joney_session::SessionPrivacy> {
        let field = field.to_string();
        let value = value.to_string();
        Box::pin(async move {
            let frame = SidecarHost::privacy_set(self, &field, &value).await?;
            Ok(joney_session::SessionPrivacy {
                last_seen: frame.last_seen,
                profile_photo: frame.profile_photo,
                status: frame.status,
                read_receipts: frame.read_receipts,
                group_add: frame.group_add,
            })
        })
    }

    fn group_info(&self, jid: &str) -> SessionFuture<'_, joney_session::SessionGroup> {
        let jid = jid.to_string();
        Box::pin(async move {
            let facts = SidecarHost::group_info(self, &jid).await?;
            Ok(joney_session::SessionGroup {
                jid,
                subject: facts.subject,
                topic: facts.topic,
                locked: facts.rules.locked,
                announce: facts.rules.announce,
                join_approval: facts.rules.join_approval,
                member_add_mode: facts.rules.member_add_mode,
                disappearing_secs: facts.disappearing_secs,
                participants: facts
                    .participants
                    .into_iter()
                    .map(|p| joney_session::SessionParticipant {
                        jid: p.jid,
                        admin: p.admin,
                    })
                    .collect(),
            })
        })
    }

    fn next_event(
        &self,
        timeout: Duration,
    ) -> SessionFuture<'_, Option<SessionEvent>> {
        Box::pin(async move {
            self.with("next_event", move |sidecar| {
                let deadline = std::time::Instant::now() + timeout;
                loop {
                    let left = deadline.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        return Ok(None);
                    }
                    match sidecar.next_frame(left) {
                        Ok(frame) => {
                            if let Some(event) = as_event(frame) {
                                return Ok(Some(event));
                            }
                            // Not an announcement; keep waiting for one.
                            continue;
                        }
                        Err(crate::SidecarError::Timeout(..)) => return Ok(None),
                        Err(e) => return Err(SessionError::Transport(e.to_string())),
                    }
                }
            })
            .await
        })
    }

    fn send_reply(
        &self,
        to: &str,
        text: &str,
        reply_to: &str,
        reply_sender: &str,
        reply_text: &str,
        client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        let to = to.to_string();
        let text = text.to_string();
        let reply_to = reply_to.to_string();
        let reply_sender = reply_sender.to_string();
        let reply_text = reply_text.to_string();
        let client_id = client_id.to_string();
        // The closure below moves the strings; the answer still needs the
        // conversation, so it keeps its own copy.
        let answered_in = to.clone();
        Box::pin(async move {
            let sent = self
                .with("send_reply", move |sidecar| {
                    sidecar
                        .send_reply(
                            &to,
                            &text,
                            &reply_to,
                            &reply_sender,
                            &reply_text,
                            &client_id,
                            CALL_TIMEOUT,
                        )
                        .map_err(|e| match e {
                            crate::SidecarError::Refused { what, why } => {
                                SessionError::Refused { what, why }
                            }
                            crate::SidecarError::Failed { what, why } => {
                                SessionError::Refused { what, why }
                            }
                            other => SessionError::Transport(other.to_string()),
                        })
                })
                .await?;
            Ok(SentText {
                id: sent.id,
                jid: answered_in,
                ts: Some(sent.ts),
            })
        })
    }

    fn forward_media(
        &self,
        to: &str,
        path: &str,
        kind: &str,
        caption: &str,
        client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        let to = to.to_string();
        let path = path.to_string();
        let kind = kind.to_string();
        let caption = caption.to_string();
        let client_id = client_id.to_string();
        let answered_in = to.clone();
        Box::pin(async move {
            let sent = SidecarHost::send_media_forwarded(
                self,
                &to,
                &path,
                &kind,
                &caption,
                &client_id,
            )
            .await?;
            Ok(SentText {
                id: sent.id,
                jid: answered_in,
                ts: Some(sent.ts),
            })
        })
    }

    fn forward_text(
        &self,
        to: &str,
        text: &str,
        client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        let to = to.to_string();
        let text = text.to_string();
        let client_id = client_id.to_string();
        Box::pin(async move {
            let sent = SidecarHost::send_forwarded(self, &to, &text, &client_id).await?;
            Ok(SentText {
                id: sent.id,
                jid: to,
                ts: Some(sent.ts),
            })
        })
    }

    fn send_text(&self, to: &str, text: &str, client_id: &str) -> SessionFuture<'_, SentText> {
        let to = to.to_string();
        let text = text.to_string();
        let client_id = client_id.to_string();
        Box::pin(async move {
            let sent = SidecarHost::send_text(self, &to, &text, &client_id).await?;
            Ok(SentText {
                id: sent.id,
                jid: sent.jid,
                ts: if sent.ts > 0 { Some(sent.ts) } else { None },
            })
        })
    }

    fn send_poll(
        &self,
        to: &str,
        question: &str,
        options: Vec<String>,
        max_answers: u32,
        client_id: &str,
    ) -> SessionFuture<'_, SentText> {
        let to = to.to_string();
        let question = question.to_string();
        let client_id = client_id.to_string();
        Box::pin(async move {
            let sent =
                SidecarHost::send_poll(self, &to, &question, options, max_answers, &client_id)
                    .await?;
            Ok(SentText {
                id: sent.id,
                jid: sent.jid,
                ts: if sent.ts > 0 { Some(sent.ts) } else { None },
            })
        })
    }

    fn name(&self) -> &'static str {
        "sidecar"
    }

    fn pair_start(&self) -> SessionFuture<'_, Pairing> {
        // Only the first call starts the flow. whatsmeow emits a fresh code
        // every timeout on the channel that first call opened, so asking again
        // means "give me the next one", and asking the sidecar to start a
        // second flow is an error it would refuse.
        let first = !self
            .pairing_started
            .swap(true, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async move {
            self.with("pair_start", move |sidecar| {
                if first {
                    sidecar
                        .send(&Request::PairStart)
                        .map_err(|e| SessionError::Transport(e.to_string()))?;
                }
                let step = sidecar
                    .next_pairing(QR_TIMEOUT)
                    .map_err(|e| match e {
                        crate::SidecarError::Refused { what, why } => {
                            SessionError::Refused { what, why }
                        }
                        other => SessionError::Transport(other.to_string()),
                    })?;
                // A scan during the wait is an answer, not a timeout: the phone
                // paired while the screen was still showing a code.
                Ok(match step {
                    crate::QrStep::Code { code, expires_in } => Pairing::Code { code, expires_in },
                    crate::QrStep::Paired { jid } => Pairing::Paired { me: jid },
                })
            })
            .await
        })
    }

    fn state(&self) -> SessionFuture<'_, SessionState> {
        Box::pin(async move {
            self.with("state", |sidecar| {
                sidecar
                    .send(&Request::State)
                    .map_err(|e| SessionError::Transport(e.to_string()))?;
                let deadline = std::time::Instant::now() + CALL_TIMEOUT;
                loop {
                    let left = deadline.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        return Err(SessionError::Transport(
                            "the sidecar did not answer with its state".into(),
                        ));
                    }
                    match sidecar
                        .next_frame(left)
                        .map_err(|e| SessionError::Transport(e.to_string()))?
                    {
                        Frame::State {
                            connected,
                            logged_in,
                            me,
                        } => {
                            return Ok(SessionState {
                                paired: logged_in,
                                connected,
                                // An unpaired session has no account to name. A jid
                                // that survived an unlink would otherwise show up
                                // as the account this terminal is logged into.
                                me: if logged_in { me } else { String::new() },
                            });
                        }
                        Frame::Error { what, why, .. } => {
                            return Err(SessionError::Refused { what, why });
                        }
                        Frame::Bye => {
                            return Err(SessionError::Transport("the sidecar exited".into()));
                        }
                        // Ready and other frames are not the answer; keep going.
                        _ => continue,
                    }
                }
            })
            .await
        })
    }

    fn list_chats(&self) -> SessionFuture<'_, Vec<SessionChat>> {
        Box::pin(async move {
            self.with("list_chats", |sidecar| {
                sidecar
                    .send(&Request::ListChats)
                    .map_err(|e| SessionError::Transport(e.to_string()))?;
                let deadline = std::time::Instant::now() + CALL_TIMEOUT;
                loop {
                    let left = deadline.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        return Err(SessionError::Transport(
                            "the sidecar did not answer with a chat list".into(),
                        ));
                    }
                    match sidecar
                        .next_frame(left)
                        .map_err(|e| SessionError::Transport(e.to_string()))?
                    {
                        Frame::Chats { chats } => {
                            return Ok(chats
                                .into_iter()
                                .map(|c| SessionChat {
                                    jid: c.jid,
                                    name: c.name,
                                    unread: Some(c.unread),
                                    last_ts: Some(c.last_ts),
                                })
                                .collect());
                        }
                        Frame::Unsupported { what, why } => {
                            return Err(SessionError::Refused { what, why });
                        }
                        Frame::Error { what, why, .. } => {
                            return Err(SessionError::Refused { what, why });
                        }
                        Frame::Bye => {
                            return Err(SessionError::Transport("the sidecar exited".into()));
                        }
                        _ => continue,
                    }
                }
            })
            .await
        })
    }

    fn logout(&self) -> SessionFuture<'_, ()> {
        Box::pin(async move {
            let result = self.with("logout", |sidecar| {
                sidecar
                    .send(&Request::Logout)
                    .map_err(|e| SessionError::Transport(e.to_string()))?;
                let deadline = std::time::Instant::now() + CALL_TIMEOUT;
                loop {
                    let left = deadline.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        return Err(SessionError::Transport(
                            "the sidecar did not answer the logout".into(),
                        ));
                    }
                    match sidecar
                        .next_frame(left)
                        .map_err(|e| SessionError::Transport(e.to_string()))?
                    {
                        Frame::State { logged_in, .. } => {
                            if logged_in {
                                return Err(SessionError::refused(
                                    "logout",
                                    "the sidecar still reports a paired session",
                                ));
                            }
                            return Ok(());
                        }
                        Frame::Unsupported { what, why } => {
                            return Err(SessionError::Refused { what, why });
                        }
                        Frame::Error { what, why, .. } => {
                            return Err(SessionError::Refused { what, why });
                        }
                        Frame::Bye => {
                            return Err(SessionError::Transport("the sidecar exited".into()));
                        }
                        _ => continue,
                    }
                }
            })
            .await;
            // The pairing flow is over once the session is gone, so a later
            // attempt to pair must be allowed to start a new one rather than
            // wait on a channel that will never speak again.
            if result.is_ok() {
                self.pairing_started
                    .store(false, std::sync::atomic::Ordering::SeqCst);
            }
            result
        })
    }
}
