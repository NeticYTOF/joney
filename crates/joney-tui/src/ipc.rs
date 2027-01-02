//! The UI's side of the daemon socket.
//!
//! This file deliberately duplicates the platform transport from the daemon
//! crate instead of linking it: linking `joney-daemon` would pull in sqlite,
//! reqwest and a TLS stack, and the UI's whole memory budget is smaller than
//! those. Thirty lines of `#[cfg]` is the cheaper side of that trade.
//!
//! Wire format: one JSON object per line. Requests carry an `id`, replies echo
//! it, and pushes arrive unsolicited as `{"event":…}`.

use joney_protocol::{Command, Push, Reply, Request};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// One line from the daemon, already parsed.
#[derive(Debug, Clone)]
pub enum Incoming {
    Reply(Reply),
    Push(Push),
}

/// A connection to the daemon, from the UI's side.
pub struct Conn {
    inner: Box<dyn AsyncReadWrite>,
}

trait AsyncReadWrite: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> AsyncReadWrite for T {}

impl Conn {
    pub async fn connect(path: &str) -> std::io::Result<Conn> {
        platform::connect(path).await
    }

    /// A connection over anything that can be read and written.
    pub fn over(stream: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static) -> Conn {
        Conn { inner: Box::new(stream) }
    }

    /// A client that owns the connection and hands back parsed lines.
    pub fn into_client(self) -> Client {
        let (tx, rx) = mpsc::channel(256);
        let (write_tx, mut write_rx) = mpsc::channel::<String>(256);
        let Conn { inner } = self;
        let (rd, mut wr) = tokio::io::split(inner);

        let writer = tokio::spawn(async move {
            while let Some(line) = write_rx.recv().await {
                if wr.write_all(line.as_bytes()).await.is_err() || wr.write_all(b"\n").await.is_err()
                {
                    break;
                }
                let _ = wr.flush().await;
            }
        });

        tokio::spawn(async move {
            let mut lines = BufReader::new(rd).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if line.contains("\"event\"") {
                    if let Ok(p) = serde_json::from_str::<Push>(line)
                        && tx.send(Incoming::Push(p)).await.is_err()
                    {
                        break;
                    }
                } else if let Ok(r) = serde_json::from_str::<Reply>(line)
                    && tx.send(Incoming::Reply(r)).await.is_err()
                {
                    break;
                }
            }
        });

        Client {
            tx: write_tx,
            rx,
            next_id: 0,
            writer,
        }
    }
}

/// A request/reply client with a push channel on the side.
pub struct Client {
    tx: mpsc::Sender<String>,
    rx: mpsc::Receiver<Incoming>,
    next_id: u64,
    writer: tokio::task::JoinHandle<()>,
}

impl Client {
    /// Send a command and return the id it was given.
    pub async fn send(&mut self, command: Command) -> Option<String> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        let request = Request {
            id: id.clone(),
            command,
        };
        let line = serde_json::to_string(&request).ok()?;
        if self.tx.send(line).await.is_err() {
            return None;
        }
        Some(id)
    }

    /// The next thing the daemon has said already, or nothing yet. An error means the
    /// connection is gone.
    pub fn waiting(&mut self) -> Result<Option<Incoming>, mpsc::error::TryRecvError> {
        match self.rx.try_recv() {
            Ok(incoming) => Ok(Some(incoming)),
            Err(mpsc::error::TryRecvError::Empty) => Ok(None),
            Err(gone) => Err(gone),
        }
    }

    /// Let what was sent last get out before joney closes, but not for ever.
    pub async fn finish(self) {
        drop(self.tx);
        let _ = tokio::time::timeout(std::time::Duration::from_millis(500), self.writer).await;
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use tokio::net::UnixStream;

    pub async fn connect(path: &str) -> std::io::Result<Conn> {
        let stream = UnixStream::connect(path).await?;
        Ok(Conn {
            inner: Box::new(stream),
        })
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use tokio::net::windows::named_pipe::ClientOptions;

    /// Open the pipe, waiting out a daemon that is between clients.
    ///
    /// The listener keeps exactly one spare instance - it creates the next before it connects the
    /// current one - which covers a single client arriving and not a burst. Windows answers the
    /// third client in that moment with `ERROR_PIPE_BUSY`, and the honest thing to do is what
    /// Windows documents: wait for an instance to come free. Bounded, because a retry with no
    /// ceiling turns a daemon that will never have room into a hang, and the sentence at the end
    /// says who is holding it rather than handing over a raw OS error.
    pub async fn connect(path: &str) -> std::io::Result<Conn> {
        const ERROR_PIPE_BUSY: i32 = 231;
        const PATIENCE: std::time::Duration = std::time::Duration::from_millis(1000);
        let mut waited = std::time::Duration::ZERO;
        let mut wait = std::time::Duration::from_millis(20);
        loop {
            match ClientOptions::new().open(path) {
                Ok(client) => {
                    return Ok(Conn {
                        inner: Box::new(client),
                    })
                }
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    if waited >= PATIENCE {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::WouldBlock,
                            "joney's daemon is busy: every pipe instance it has was taken and none \
                             came free within a second - another client is holding it",
                        ));
                    }
                    tokio::time::sleep(wait).await;
                    waited += wait;
                    wait = (wait * 2).min(std::time::Duration::from_millis(200));
                }
                Err(err) => return Err(err),
            }
        }
    }
}
