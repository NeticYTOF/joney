//! The Rust half of the sidecar link.
//!
//! The sidecar is a Go process that holds the WhatsApp session and nothing
//! else. It speaks newline-delimited JSON: the backend writes a request frame,
//! the sidecar writes event frames. This crate is the only place that knows
//! those frames exist.
//!
//! Two rules hold the shape honest:
//!
//! - Every frame the sidecar sends is typed here, and an unknown frame is a
//!   typed error rather than a shrug. A new sidecar frame cannot slip through
//!   unnoticed.
//! - Nothing here invents a value. A frame that says `unsupported` becomes an
//!   error the backend reports; it never becomes an empty success.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub mod host;

/// Where the sidecar speaks.
///
/// Stdio is what a child process gives for free. A named pipe is what the spec
/// asks for on Windows, and it is better: the frames stay out of the process's
/// own stdout, so a log line can never be mistaken for a frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Transport {
    Stdio,
    #[cfg(windows)]
    Pipe(String),
}

/// A frame the sidecar sends to the backend.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Frame {
    /// First frame, always: where the session store is and whether it is
    /// already paired.
    #[serde(rename = "ready")]
    Ready {
        store: String,
        #[serde(default)]
        paired: bool,
        #[serde(default)]
        me: String,
    },
    /// A QR code to draw. `code` is the raw string the phone scans; the TUI
    /// turns it into a matrix itself.
    #[serde(rename = "qr")]
    Qr {
        code: String,
        #[serde(default)]
        timeout: u32,
    },
    /// Pairing finished.
    #[serde(rename = "pair")]
    Pair {
        jid: String,
        #[serde(default)]
        pushname: String,
    },
    /// The chat list the session has been told about.
    #[serde(rename = "chats")]
    Chats { chats: Vec<Chat> },
    /// Connection state changed, or was asked for.
    #[serde(rename = "state")]
    State {
        #[serde(default)]
        connected: bool,
        #[serde(default)]
        logged_in: bool,
        #[serde(default)]
        me: String,
    },
    /// A message was accepted by WhatsApp. `client_id` is the backend's own
    /// handle on the optimistic row, handed straight back.
    #[serde(rename = "sent")]
    Sent {
        #[serde(default)]
        client_id: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        jid: String,
        #[serde(default)]
        ts: i64,
    },
    /// One message arrived. The sidecar does not store or format it; the
    /// backend decides what it means.
    #[serde(rename = "message")]
    Message {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        from: String,
        #[serde(default)]
        from_me: bool,
        #[serde(default)]
        text: String,
        #[serde(default)]
        ts: i64,
        #[serde(default)]
        push_name: String,
    },
    /// A message arrived that the session could not read. Sent instead of the
    /// message: it is on the phone and will never appear here, and without this
    /// the backend could not tell that from nothing having arrived at all.
    /// `unavailable` says the sender never sent a ciphertext to this device, which
    /// is a different thing from one that would not open.
    #[serde(rename = "undecryptable")]
    Undecryptable {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        from: String,
        #[serde(default)]
        ts: i64,
        #[serde(default)]
        unavailable: bool,
    },
    /// A conversation the history sync mentioned. The backend stores it; the
    /// sidecar keeps only the name it needs to sort by.
    #[serde(rename = "conversation")]
    Conversation {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        unread: u32,
        #[serde(default)]
        ts: i64,
    },
    /// One message out of a history sync, in the order the sync was read.
    #[serde(rename = "history_message")]
    HistoryMessage {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        from: String,
        #[serde(default)]
        from_me: bool,
        #[serde(default)]
        text: String,
        #[serde(default)]
        ts: i64,
    },
    /// A message carries media. Metadata only; the bytes are fetched on request.
    #[serde(rename = "media")]
    Media {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        mime: String,
        #[serde(default)]
        caption: String,
        #[serde(default)]
        size: i64,
        #[serde(default)]
        ts: i64,
    },
    /// A download finished: the bytes are at `path`.
    #[serde(rename = "media_file")]
    MediaFile {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        path: String,
        #[serde(default)]
        size: i64,
    },
    /// A name for a person, from the address book.
    #[serde(rename = "contact")]
    Contact {
        #[serde(default)]
        jid: String,
        #[serde(default)]
        name: String,
    },
    /// WhatsApp told us a message was delivered, read or played.
    #[serde(rename = "receipt")]
    Receipt {
        #[serde(default)]
        chat: String,
        #[serde(default)]
        from: String,
        #[serde(default)]
        ids: Vec<String>,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        ts: i64,
    },
    /// A request the sidecar cannot answer, with the reason. Never an empty
    /// success.
    #[serde(rename = "unsupported")]
    Unsupported { what: String, why: String },
    /// Something failed. `client_id` is present when the failure answers a send.
    #[serde(rename = "error")]
    Error {
        what: String,
        why: String,
        #[serde(default)]
        client_id: String,
    },
    /// The sidecar is exiting.
    #[serde(rename = "bye")]
    Bye,
}

/// One conversation, as the session sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chat {
    pub jid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub unread: u32,
    #[serde(default)]
    pub last_ts: i64,
}

/// A request the backend sends to the sidecar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Request {
    PairStart,
    State,
    ListChats,
    SendText {
        to: String,
        text: String,
        #[serde(default)]
        client_id: String,
    },
    DownloadMedia {
        chat: String,
        id: String,
    },
    SendMedia {
        to: String,
        path: String,
        kind: String,
        #[serde(default)]
        caption: String,
        #[serde(default)]
        client_id: String,
    },
    Logout,
    Shutdown,
}

impl Request {
    pub fn to_line(&self) -> String {
        let mut line = serde_json::to_string(self).expect("request frames always serialize");
        line.push('\n');
        line
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SidecarError {
    #[error("the sidecar binary could not be started: {0}")]
    Spawn(String),
    #[error("the sidecar closed its output")]
    Closed,
    #[error("the sidecar answered {what} with: {why}")]
    Refused { what: String, why: String },
    #[error("the sidecar reported {what}: {why}")]
    Failed { what: String, why: String },
    #[error("the sidecar sent a frame this build does not understand: {0}")]
    Unknown(String),
    #[error("no {0} frame arrived within {1:?}")]
    Timeout(String, Duration),
    #[error("the sidecar could not be written to: {0}")]
    Write(String),
}

/// A running sidecar process and the frames coming out of it.
pub struct Sidecar {
    child: Child,
    writer: Box<dyn Write + Send>,
    frames: Receiver<Result<Frame, String>>,
    path: PathBuf,
}

impl Sidecar {
    /// Spawn the sidecar at `exe` over stdio, storing its session under `data`.
    pub fn spawn(exe: &Path, data: &Path) -> Result<Sidecar, SidecarError> {
        Sidecar::spawn_with(exe, data, &[])
    }

    /// The same, with extra arguments. The tests use this to point the fake
    /// sidecar at a mode; the product passes nothing beyond the data directory.
    pub fn spawn_with(
        exe: &Path,
        data: &Path,
        extra: &[&str],
    ) -> Result<Sidecar, SidecarError> {
        Sidecar::spawn_transport(exe, data, extra, Transport::Stdio)
    }

    /// The same, over the transport you choose.
    pub fn spawn_transport(
        exe: &Path,
        data: &Path,
        extra: &[&str],
        transport: Transport,
    ) -> Result<Sidecar, SidecarError> {
        let mut command = Command::new(exe);
        command.arg("-data").arg(data).args(extra);
        match &transport {
            Transport::Stdio => {
                command.stdout(Stdio::piped());
            }
            #[cfg(windows)]
            Transport::Pipe(name) => {
                command.arg("-socket").arg(name);
                // Frames go down the pipe; anything on stdout is a bug, and
                // leaving it piped and unread could block the child.
                command.stdout(Stdio::null());
            }
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| SidecarError::Spawn(format!("{}: {e}", exe.display())))?;

        // The sidecar's log is its stderr, and there was nowhere for it to go: the daemon
        // the UI starts has a null device there, so the two lines the sidecar writes and
        // anything whatsmeow is told to say were thrown away. Piped and forwarded instead,
        // into the daemon's log with a `sidecar` field.
        if let Some(stderr) = child.stderr.take() {
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines() {
                    match line {
                        Ok(line) if !line.trim().is_empty() => {
                            tracing::info!(sidecar = %line, "sidecar");
                        }
                        Ok(_) => {}
                        Err(err) => {
                            // The pipe is gone, which means the child is. Nothing to say
                            // about it: the frame reader reports the exit.
                            tracing::debug!(error = %err, "the sidecar's stderr ended");
                            break;
                        }
                    }
                }
            });
        }

        let (writer, reader): (Box<dyn Write + Send>, Box<dyn BufRead + Send>) = match transport {
            Transport::Stdio => {
                let stdin = child.stdin.take().ok_or(SidecarError::Closed)?;
                let stdout = child.stdout.take().ok_or(SidecarError::Closed)?;
                (Box::new(stdin), Box::new(BufReader::new(stdout)))
            }
            #[cfg(windows)]
            Transport::Pipe(name) => {
                let file = open_pipe(&name)?;
                let reader = file
                    .try_clone()
                    .map_err(|e| SidecarError::Spawn(format!("clone the pipe: {e}")))?;
                (Box::new(file), Box::new(BufReader::new(reader)))
            }
        };

        let (tx, frames) = mpsc::channel();
        std::thread::Builder::new()
            .name("sidecar-frames".into())
            .spawn(move || {
                let mut reader = reader;
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => return,
                        Ok(_) => {}
                        Err(e) => {
                            let _ = tx.send(Err(format!("read failed: {e}")));
                            return;
                        }
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let parsed =
                        serde_json::from_str::<Frame>(trimmed).map_err(|e| format!("{e}: {trimmed}"));
                    if tx.send(parsed).is_err() {
                        return;
                    }
                }
            })
            .map_err(|e| SidecarError::Spawn(e.to_string()))?;

        Ok(Sidecar {
            child,
            writer,
            frames,
            path: exe.to_path_buf(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Send a request frame.
    pub fn send(&mut self, request: &Request) -> Result<(), SidecarError> {
        self.writer
            .write_all(request.to_line().as_bytes())
            .and_then(|()| self.writer.flush())
            .map_err(|e| SidecarError::Write(e.to_string()))
    }

    /// Write a raw frame. Tests use it for requests the typed enum does not
    /// cover; nothing in the product calls it.
    pub fn send_raw(&mut self, line: &str) -> Result<(), SidecarError> {
        self.writer
            .write_all(line.as_bytes())
            .and_then(|()| self.writer.flush())
            .map_err(|e| SidecarError::Write(e.to_string()))
    }

    /// The next frame, waiting at most `timeout`.
    pub fn next_frame(&self, timeout: Duration) -> Result<Frame, SidecarError> {
        match self.frames.recv_timeout(timeout) {
            Ok(Ok(frame)) => Ok(frame),
            Ok(Err(why)) => Err(SidecarError::Unknown(why)),
            Err(RecvTimeoutError::Timeout) => Err(SidecarError::Timeout("frame".into(), timeout)),
            Err(RecvTimeoutError::Disconnected) => Err(SidecarError::Closed),
        }
    }

    /// Wait for the `ready` frame every session starts with.
    pub fn ready(&self, timeout: Duration) -> Result<Frame, SidecarError> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("ready".into(), timeout));
            }
            match self.next_frame(left)? {
                frame @ Frame::Ready { .. } => return Ok(frame),
                // A sidecar that fails before it is ready says why.
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                other => return Err(SidecarError::Unknown(format!("{other:?} before ready"))),
            }
        }
    }

    /// Wait for the first QR code, which is the point at which the session is
    /// talking to WhatsApp and needs a phone.
    pub fn first_qr(&self, timeout: Duration) -> Result<(String, u32), SidecarError> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("qr".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Qr { code, timeout } => return Ok((code, timeout)),
                Frame::Error { what, why, .. } | Frame::Unsupported { what, why } => {
                    return Err(SidecarError::Failed { what, why });
                }
                Frame::Bye => return Err(SidecarError::Closed),
                // State and ready frames are expected on the way; keep going.
                _ => continue,
            }
        }
    }

    /// Ask for the chat list, turning a refusal into an error with its reason.
    pub fn list_chats(&mut self, timeout: Duration) -> Result<Vec<Chat>, SidecarError> {
        self.send(&Request::ListChats)?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("chats".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Chats { chats } => return Ok(chats),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Send one text message, and wait for WhatsApp to accept it.
    ///
    /// The `client_id` is the backend's handle on the optimistic row and comes
    /// back on both `sent` and on a failure, so a send is never ambiguous.
    pub fn send_text(
        &mut self,
        to: &str,
        text: &str,
        client_id: &str,
        timeout: Duration,
    ) -> Result<Sent, SidecarError> {
        self.send(&Request::SendText {
            to: to.to_string(),
            text: text.to_string(),
            client_id: client_id.to_string(),
        })?;
        self.wait_sent("send_text", client_id, timeout)
    }

    /// Send one file. The sidecar uploads it and sends the message that points
    /// at it, so nothing but the path crosses the pipe.
    pub fn send_media(
        &mut self,
        to: &str,
        path: &str,
        kind: &str,
        caption: &str,
        client_id: &str,
        timeout: Duration,
    ) -> Result<Sent, SidecarError> {
        self.send(&Request::SendMedia {
            to: to.to_string(),
            path: path.to_string(),
            kind: kind.to_string(),
            caption: caption.to_string(),
            client_id: client_id.to_string(),
        })?;
        self.wait_sent("send_media", client_id, timeout)
    }

    /// Wait for the `sent` frame that answers this send.
    fn wait_sent(
        &self,
        what: &'static str,
        client_id: &str,
        timeout: Duration,
    ) -> Result<Sent, SidecarError> {
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout(what.into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::Sent {
                    client_id: id,
                    id: message_id,
                    jid,
                    ts,
                } => {
                    if !client_id.is_empty() && id != client_id {
                        continue;
                    }
                    return Ok(Sent {
                        id: message_id,
                        jid,
                        ts,
                    });
                }
                Frame::Error {
                    what,
                    why,
                    client_id: id,
                } => {
                    if !client_id.is_empty() && !id.is_empty() && id != client_id {
                        continue;
                    }
                    return Err(SidecarError::Failed { what, why });
                }
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Ask for one message's media bytes. The sidecar writes them to a file and
    /// answers with the path; the bytes never cross the pipe.
    pub fn download_media(
        &mut self,
        chat: &str,
        id: &str,
        timeout: Duration,
    ) -> Result<(String, i64), SidecarError> {
        self.send(&Request::DownloadMedia {
            chat: chat.to_string(),
            id: id.to_string(),
        })?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(SidecarError::Timeout("media_file".into(), timeout));
            }
            match self.next_frame(left)? {
                Frame::MediaFile {
                    id: file_id,
                    path,
                    size,
                    ..
                } => {
                    if file_id != id {
                        continue;
                    }
                    return Ok((path, size));
                }
                // A download failure names the message on the wire; the frame
                // type keeps that field optional, and the answer to one download
                // is the next failure, so it is taken as ours.
                Frame::Error { what, why, .. } => return Err(SidecarError::Failed { what, why }),
                Frame::Unsupported { what, why } => return Err(SidecarError::Refused { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Ask the sidecar to exit, then make sure it has.
    pub fn shutdown(mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        let _ = self.send(&Request::Shutdown);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(status)) => return Ok(Some(status)),
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => return Err(e),
            }
        }
        let _ = self.child.kill();
        self.child.wait().map(Some)
    }
}

/// What WhatsApp said about a message that was accepted.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub id: String,
    pub jid: String,
    pub ts: i64,
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        // A sidecar outliving its backend would hold the session against a
        // second start.
        let _ = self.send(&Request::Shutdown);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
fn open_pipe(name: &str) -> Result<std::fs::File, SidecarError> {
    let path = format!(r"\\.\pipe\{name}");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(&path) {
            Ok(file) => return Ok(file),
            Err(e) => {
                if Instant::now() >= deadline {
                    return Err(SidecarError::Spawn(format!("{path}: {e}")));
                }
                // The sidecar has to be listening before the pipe exists.
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_serialize_to_the_frames_the_sidecar_reads() {
        assert_eq!(Request::PairStart.to_line(), "{\"t\":\"pair_start\"}\n");
        assert_eq!(Request::State.to_line(), "{\"t\":\"state\"}\n");
        assert_eq!(Request::ListChats.to_line(), "{\"t\":\"list_chats\"}\n");
        assert_eq!(Request::Logout.to_line(), "{\"t\":\"logout\"}\n");
        assert_eq!(Request::Shutdown.to_line(), "{\"t\":\"shutdown\"}\n");
        assert_eq!(
            Request::SendMedia {
                to: "9199@s.whatsapp.net".into(),
                path: "a.jpg".into(),
                kind: "image".into(),
                caption: "hi".into(),
                client_id: "c1".into(),
            }
            .to_line(),
            "{\"t\":\"send_media\",\"to\":\"9199@s.whatsapp.net\",\"path\":\"a.jpg\",\"kind\":\"image\",\"caption\":\"hi\",\"client_id\":\"c1\"}\n"
        );
        assert_eq!(
            Request::SendText {
                to: "9199@s.whatsapp.net".into(),
                text: "hi".into(),
                client_id: "c1".into(),
            }
            .to_line(),
            "{\"t\":\"send_text\",\"to\":\"9199@s.whatsapp.net\",\"text\":\"hi\",\"client_id\":\"c1\"}\n"
        );
    }

    #[test]
    fn every_sidecar_frame_parses_into_its_own_variant() {
        let cases = [
            (r#"{"t":"ready","store":"C:\\j\\session.db","paired":false}"#, "ready"),
            (r#"{"t":"qr","code":"2@abc,def,ghi","timeout":60}"#, "qr"),
            (r#"{"t":"pair","jid":"9199@s.whatsapp.net"}"#, "pair"),
            (r#"{"t":"chats","chats":[{"jid":"9199@s.whatsapp.net","name":"A","unread":2,"last_ts":17}]}"#, "chats"),
            (r#"{"t":"state","connected":true,"logged_in":true}"#, "state"),
            (r#"{"t":"sent","client_id":"c1","id":"3EB0","jid":"9199@s.whatsapp.net","ts":17}"#, "sent"),
            (r#"{"t":"media","chat":"9199@s.whatsapp.net","id":"3EB3","kind":"image","mime":"image/jpeg","caption":"look","size":1234,"ts":22}"#, "media"),
            (r#"{"t":"media_file","chat":"9199@s.whatsapp.net","id":"3EB3","path":"a.jpg","size":1234}"#, "media_file"),
            (r#"{"t":"contact","jid":"9199@s.whatsapp.net","name":"Aarav"}"#, "contact"),
            (r#"{"t":"conversation","chat":"9199@s.whatsapp.net","name":"Aarav","unread":2,"ts":20}"#, "conversation"),
            (r#"{"t":"history_message","chat":"9199@s.whatsapp.net","id":"3EB2","from":"9199@s.whatsapp.net","from_me":false,"text":"old","ts":21}"#, "history_message"),
            (r#"{"t":"receipt","chat":"9199@s.whatsapp.net","from":"9199@s.whatsapp.net","ids":["3EB1"],"kind":"read","ts":19}"#, "receipt"),
            (r#"{"t":"message","chat":"9199@s.whatsapp.net","id":"3EB1","from":"9199@s.whatsapp.net","from_me":false,"text":"hello","ts":18,"push_name":"Aarav"}"#, "message"),
            (r#"{"t":"unsupported","what":"list_chats","why":"not paired"}"#, "unsupported"),
            (r#"{"t":"error","what":"send_text","why":"no route","client_id":"c1"}"#, "error"),
            (r#"{"t":"bye"}"#, "bye"),
        ];
        for (json, tag) in cases {
            let frame: Frame = serde_json::from_str(json).unwrap_or_else(|e| panic!("{tag}: {e}"));
            let matched = match (&frame, tag) {
                (Frame::Ready { .. }, "ready")
                | (Frame::Qr { .. }, "qr")
                | (Frame::Pair { .. }, "pair")
                | (Frame::Chats { .. }, "chats")
                | (Frame::State { .. }, "state")
                | (Frame::Sent { .. }, "sent")
                | (Frame::Message { .. }, "message")
                | (Frame::Receipt { .. }, "receipt")
                | (Frame::Conversation { .. }, "conversation")
                | (Frame::Contact { .. }, "contact")
                | (Frame::Media { .. }, "media")
                | (Frame::MediaFile { .. }, "media_file")
                | (Frame::HistoryMessage { .. }, "history_message")
                | (Frame::Unsupported { .. }, "unsupported")
                | (Frame::Error { .. }, "error")
                | (Frame::Bye, "bye") => true,
                _ => false,
            };
            assert!(matched, "{tag} parsed as {frame:?}");
        }
    }

    #[test]
    fn a_qr_frame_keeps_its_code_verbatim() {
        let frame: Frame =
            serde_json::from_str(r#"{"t":"qr","code":"2@AbC+/=,x,y","timeout":20}"#).unwrap();
        match frame {
            Frame::Qr { code, timeout } => {
                assert_eq!(code, "2@AbC+/=,x,y");
                assert_eq!(timeout, 20);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_unknown_frame_is_an_error_not_a_shrug() {
        let err = serde_json::from_str::<Frame>(r#"{"t":"something_new"}"#).unwrap_err();
        assert!(err.to_string().contains("something_new"));
    }

    #[test]
    fn a_refusal_carries_its_reason() {
        let err = SidecarError::Refused {
            what: "list_chats".into(),
            why: "this store is not paired".into(),
        };
        assert_eq!(
            err.to_string(),
            "the sidecar answered list_chats with: this store is not paired"
        );
    }

    /// The test above proves each frame becomes its own variant. This one proves the fields inside
    /// it arrive, because every field on every frame is `#[serde(default)]`: a sidecar that renamed
    /// one - `last_ts` to `lastTs` - would parse, answer zero, and leave the tag test green. That
    /// is the exact shape of the bug that put a whole history sync in 1970, and nothing here could
    /// have seen it. When a frame gains a field, this is the test that has to learn about it.
    #[test]
    fn every_field_a_frame_carries_lands_where_it_is_expected() {
        match serde_json::from_str::<Frame>(
            r#"{"t":"chats","chats":[{"jid":"9@s.whatsapp.net","name":"A","unread":2,"last_ts":17}]}"#,
        )
        .unwrap()
        {
            Frame::Chats { chats } => {
                assert_eq!(chats[0].jid, "9@s.whatsapp.net");
                assert_eq!(chats[0].name, "A");
                assert_eq!(chats[0].unread, 2);
                assert_eq!(chats[0].last_ts, 17, "the sort key");
            }
            other => panic!("{other:?}"),
        }
        match serde_json::from_str::<Frame>(
            r#"{"t":"message","chat":"1@s","id":"A","from":"2@s","from_me":true,"text":"hi","ts":18,"push_name":"Aarav"}"#,
        )
        .unwrap()
        {
            Frame::Message { chat, id, from, from_me, text, ts, push_name } => {
                assert_eq!((chat.as_str(), id.as_str(), from.as_str()), ("1@s", "A", "2@s"));
                assert!(from_me);
                assert_eq!((text.as_str(), ts, push_name.as_str()), ("hi", 18, "Aarav"));
            }
            other => panic!("{other:?}"),
        }
        match serde_json::from_str::<Frame>(
            r#"{"t":"history_message","chat":"1@s","id":"B","from":"2@s","from_me":true,"text":"old","ts":21}"#,
        )
        .unwrap()
        {
            Frame::HistoryMessage { chat, id, from, from_me, text, ts } => {
                assert_eq!((chat.as_str(), id.as_str(), from.as_str()), ("1@s", "B", "2@s"));
                assert!(from_me);
                assert_eq!((text.as_str(), ts), ("old", 21), "the timestamp a sync is dated by");
            }
            other => panic!("{other:?}"),
        }
        match serde_json::from_str::<Frame>(
            r#"{"t":"conversation","chat":"1@s","name":"A","unread":3,"ts":20}"#,
        )
        .unwrap()
        {
            Frame::Conversation { chat, name, unread, ts } => {
                assert_eq!((chat.as_str(), name.as_str(), unread, ts), ("1@s", "A", 3, 20));
            }
            other => panic!("{other:?}"),
        }
        match serde_json::from_str::<Frame>(
            r#"{"t":"sent","client_id":"c1","id":"3EB0","jid":"9@s","ts":19}"#,
        )
        .unwrap()
        {
            Frame::Sent { client_id, id, jid, ts } => {
                assert_eq!((client_id.as_str(), id.as_str(), jid.as_str(), ts), ("c1", "3EB0", "9@s", 19));
            }
            other => panic!("{other:?}"),
        }
        match serde_json::from_str::<Frame>(
            r#"{"t":"media","chat":"1@s","id":"C","kind":"image","mime":"image/jpeg","caption":"look","size":1234,"ts":22}"#,
        )
        .unwrap()
        {
            Frame::Media { chat, id, kind, mime, caption, size, ts } => {
                assert_eq!((chat.as_str(), id.as_str(), kind.as_str()), ("1@s", "C", "image"));
                assert_eq!((mime.as_str(), caption.as_str(), size, ts), ("image/jpeg", "look", 1234, 22));
            }
            other => panic!("{other:?}"),
        }
        match serde_json::from_str::<Frame>(
            r#"{"t":"media_file","chat":"1@s","id":"C","path":"a.jpg","size":1234}"#,
        )
        .unwrap()
        {
            Frame::MediaFile { chat, id, path, size } => {
                assert_eq!((chat.as_str(), id.as_str(), path.as_str(), size), ("1@s", "C", "a.jpg", 1234));
            }
            other => panic!("{other:?}"),
        }
        match serde_json::from_str::<Frame>(
            r#"{"t":"receipt","chat":"1@s","from":"2@s","ids":["A","B"],"kind":"read","ts":23}"#,
        )
        .unwrap()
        {
            Frame::Receipt { chat, from, ids, kind, ts } => {
                assert_eq!((chat.as_str(), from.as_str(), kind.as_str(), ts), ("1@s", "2@s", "read", 23));
                assert_eq!(ids, ["A", "B"], "every message the receipt names");
            }
            other => panic!("{other:?}"),
        }
        match serde_json::from_str::<Frame>(
            r#"{"t":"state","connected":true,"logged_in":false,"me":"9@s"}"#,
        )
        .unwrap()
        {
            Frame::State { connected, logged_in, me } => {
                assert!(connected);
                assert!(!logged_in, "paired and offline is a state of its own");
                assert_eq!(me, "9@s");
            }
            other => panic!("{other:?}"),
        }
        match serde_json::from_str::<Frame>(r#"{"t":"ready","store":"s.db","paired":true,"me":"9@s"}"#)
            .unwrap()
        {
            Frame::Ready { store, paired, me } => {
                assert_eq!((store.as_str(), paired, me.as_str()), ("s.db", true, "9@s"));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[cfg(test)]
mod undecryptable_frame {
    use super::*;

    #[test]
    fn an_undecryptable_frame_parses_and_says_which_kind() {
        let frame: Frame = serde_json::from_str(
            r#"{"t":"undecryptable","chat":"1@s.whatsapp.net","id":"A","from":"2@s.whatsapp.net","ts":7,"unavailable":true}"#,
        )
        .expect("an undecryptable frame");
        match frame {
            Frame::Undecryptable {
                chat,
                id,
                unavailable,
                ..
            } => {
                assert_eq!(chat, "1@s.whatsapp.net");
                assert_eq!(id, "A");
                assert!(unavailable, "the frame says the sender never sent it here");
            }
            other => panic!("parsed as {other:?}"),
        }
    }

    #[test]
    fn an_undecryptable_frame_without_the_flag_is_still_readable() {
        let frame: Frame =
            serde_json::from_str(r#"{"t":"undecryptable","chat":"1@s.whatsapp.net","id":"A"}"#)
                .expect("the flag is optional");
        assert!(matches!(
            frame,
            Frame::Undecryptable {
                unavailable: false,
                ..
            }
        ));
    }
}

