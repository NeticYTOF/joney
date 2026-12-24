//! The Rust half of the sidecar link.
//!
//! The sidecar is a Go process that holds the WhatsApp session and nothing
//! else. It speaks newline-delimited JSON over its own stdin and stdout: the
//! backend writes a request frame, the sidecar writes event frames. This crate
//! is the only place that knows those frames exist.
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
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

pub mod host;

use serde::{Deserialize, Serialize};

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
    Qr { code: String, #[serde(default)] timeout: u32 },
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
    /// Connection state changed.
    #[serde(rename = "state")]
    State {
        #[serde(default)]
        connected: bool,
        #[serde(default)]
        logged_in: bool,
        #[serde(default)]
        me: String,
    },
    /// A request the sidecar cannot answer, with the reason. Never an empty
    /// success.
    #[serde(rename = "unsupported")]
    Unsupported { what: String, why: String },
    /// Something failed.
    #[serde(rename = "error")]
    Error { what: String, why: String },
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
    stdin: ChildStdin,
    frames: Receiver<Result<Frame, String>>,
    path: PathBuf,
}

impl Sidecar {
    /// Spawn the sidecar at `exe`, storing its session under `data`.
    pub fn spawn(exe: &Path, data: &Path) -> Result<Sidecar, SidecarError> {
        Sidecar::spawn_with(exe, data, &[])
    }

    /// The same, with extra arguments. The tests use this to point the fake
    /// sidecar at a different mode; nothing in the product passes anything
    /// beyond the data directory today.
    pub fn spawn_with(
        exe: &Path,
        data: &Path,
        extra: &[&str],
    ) -> Result<Sidecar, SidecarError> {
        let mut command = Command::new(exe);
        command.arg("-data").arg(data).args(extra);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| SidecarError::Spawn(format!("{}: {e}", exe.display())))?;
        let stdin = child.stdin.take().ok_or(SidecarError::Closed)?;
        let stdout = child.stdout.take().ok_or(SidecarError::Closed)?;
        let (tx, frames) = mpsc::channel();
        std::thread::Builder::new()
            .name("sidecar-frames".into())
            .spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    let line = match line {
                        Ok(l) => l,
                        Err(e) => {
                            let _ = tx.send(Err(format!("read failed: {e}")));
                            return;
                        }
                    };
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let parsed = serde_json::from_str::<Frame>(trimmed)
                        .map_err(|e| format!("{e}: {trimmed}"));
                    if tx.send(parsed).is_err() {
                        return;
                    }
                }
            })
            .map_err(|e| SidecarError::Spawn(e.to_string()))?;
        Ok(Sidecar { child, stdin, frames, path: exe.to_path_buf() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Send a request frame.
    pub fn send(&mut self, request: &Request) -> Result<(), SidecarError> {
        self.stdin
            .write_all(request.to_line().as_bytes())
            .and_then(|()| self.stdin.flush())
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
                Frame::Error { what, why } => return Err(SidecarError::Failed { what, why }),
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
                Frame::Error { what, why } | Frame::Unsupported { what, why } => {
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
                Frame::Error { what, why } => return Err(SidecarError::Failed { what, why }),
                Frame::Bye => return Err(SidecarError::Closed),
                _ => continue,
            }
        }
    }

    /// Ask the sidecar to exit, then make sure it has.
    pub fn shutdown(mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        let _ = self.send(&Request::Shutdown);
        // Give it a moment to leave on its own; a sidecar that will not go is
        // killed rather than left behind.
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

impl Drop for Sidecar {
    fn drop(&mut self) {
        // A sidecar outliving its backend would hold the session against a
        // second start. Closing stdin is the sidecar's own exit signal.
        let _ = self.send(&Request::Shutdown);
        let _ = self.child.kill();
        let _ = self.child.wait();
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
    }

    #[test]
    fn every_sidecar_frame_parses_into_its_own_variant() {
        let cases = [
            (r#"{"t":"ready","store":"C:\\j\\session.db","paired":false}"#, "ready"),
            (r#"{"t":"qr","code":"2@abc,def,ghi","timeout":60}"#, "qr"),
            (r#"{"t":"pair","jid":"9199@s.whatsapp.net"}"#, "pair"),
            (r#"{"t":"chats","chats":[{"jid":"9199@s.whatsapp.net","name":"A","unread":2,"last_ts":17}]}"#, "chats"),
            (r#"{"t":"state","connected":true,"logged_in":true}"#, "state"),
            (r#"{"t":"unsupported","what":"list_chats","why":"not paired"}"#, "unsupported"),
            (r#"{"t":"error","what":"connect","why":"no route"}"#, "error"),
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
}
