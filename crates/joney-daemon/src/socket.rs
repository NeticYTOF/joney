//! The local socket: one JSON object per line, both directions.
//!
//! Windows gets a named pipe, everything else a Unix socket. Both are per-user,
//! so another account on the same machine cannot open a channel to your WhatsApp
//! session through joney.
//!
//! The connection is two halves that never block each other: a reader that turns
//! lines into commands, and a writer fed by a queue that carries both replies
//! and pushes. A command that takes a moment therefore cannot delay a message
//! arriving behind it.

use std::sync::Arc;

use joney_protocol::{Command, Push, Reply, Request};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

use crate::commands;
use crate::state::Daemon;

/// A connection to the daemon, from the UI's side.
pub struct Conn {
    inner: Box<dyn AsyncReadWrite>,
}

impl Conn {
    /// Connect to the daemon's socket.
    pub async fn connect(path: &str) -> std::io::Result<Conn> {
        platform::connect(path).await
    }
}

impl AsyncRead for Conn {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for Conn {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// A read+write transport, so the two platform halves share one handler.
trait AsyncReadWrite: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncReadWrite for T {}

/// Serve until the process ends. One task per connection.
pub async fn serve(daemon: Arc<Daemon>, path: &str) -> std::io::Result<()> {
    platform::serve(daemon, path).await
}

/// One connection's life: read commands, answer them, forward events.
async fn handle_connection<S>(daemon: Arc<Daemon>, stream: S)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (rd, mut wr) = tokio::io::split(stream);
    let (tx, mut rx) = mpsc::channel::<String>(512);

    // One writer. Everything that wants to say something queues here, so two
    // lines can never interleave in the middle of a JSON object.
    let writer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if wr.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if wr.write_all(b"\n").await.is_err() {
                break;
            }
            let _ = wr.flush().await;
        }
        let _ = wr.shutdown().await;
    });

    // Pushes. The UI gets events only after it says `subscribe`, so a client
    // that only wants request/reply is not flooded.
    let subscribed = Arc::new(tokio::sync::Notify::new());
    let subscribed_wait = subscribed.clone();
    let push_tx = tx.clone();
    let push_daemon = daemon.clone();
    let pusher = tokio::spawn(async move {
        subscribed_wait.notified().await;
        let mut sub = push_daemon.events.subscribe();
        loop {
            match sub.recv().await {
                Ok(event) => {
                    let line = match serde_json::to_string(&Push::new(event)) {
                        Ok(l) => l,
                        Err(_) => continue,
                    };
                    if push_tx.send(line).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    // The UI fell behind. Say so instead of pretending the gap
                    // did not happen: it will refetch what it missed.
                    let note = Push::new(joney_protocol::Event::Notice {
                        level: joney_protocol::NoticeLevel::Warn,
                        text: format!("missed {skipped} events while the UI was busy; refreshing"),
                    });
                    if let Ok(line) = serde_json::to_string(&note)
                        && push_tx.send(line).await.is_err()
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    let mut lines = BufReader::new(rd).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let request: Request = match serde_json::from_str(line) {
            Ok(r) => r,
            Err(e) => {
                let reply = Reply::err(
                    "",
                    joney_protocol::ErrorCode::BadRequest,
                    format!("could not read that request: {e}"),
                );
                if let Ok(text) = serde_json::to_string(&reply) {
                    let _ = tx.send(text).await;
                }
                continue;
            }
        };
        let id = request.id.clone();
        let command = request.command;
        let name = command.name();
        let wants_pushes = matches!(command, Command::Subscribe);
        if wants_pushes {
            subscribed.notify_one();
        }
        let mut reply = commands::handle(daemon.clone(), id, command).await;
        reply.cmd = Some(name.to_string());
        if let Ok(text) = serde_json::to_string(&reply)
            && tx.send(text).await.is_err()
        {
            break;
        }
    }

    drop(tx);
    pusher.abort();
    let _ = writer.await;
}

#[cfg(unix)]
mod platform {
    use super::*;
    use tokio::net::{UnixListener, UnixStream};

    pub async fn serve(daemon: Arc<Daemon>, path: &str) -> std::io::Result<()> {
        // A stale socket from a crashed daemon would otherwise make every start
        // fail with "address in use" until someone deleted it by hand.
        let _ = std::fs::remove_file(path);
        if let Some(dir) = std::path::Path::new(path).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let listener = UnixListener::bind(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        tracing::info!(socket = path, "daemon listening");
        loop {
            let (stream, _) = listener.accept().await?;
            let daemon = daemon.clone();
            tokio::spawn(async move { handle_connection(daemon, stream).await });
        }
    }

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
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    pub async fn serve(daemon: Arc<Daemon>, path: &str) -> std::io::Result<()> {
        tracing::info!(pipe = path, "daemon listening");
        // A named pipe instance serves exactly one client. The next one is
        // created *before* the connected one is handed off, so there is no
        // window in which a second client finds every instance busy.
        let mut server: NamedPipeServer = ServerOptions::new().create(path)?;
        loop {
            server.connect().await?;
            let next: NamedPipeServer = ServerOptions::new().create(path)?;
            let daemon = daemon.clone();
            tokio::spawn(async move { handle_connection(daemon, server).await });
            server = next;
        }
    }

    pub async fn connect(path: &str) -> std::io::Result<Conn> {
        let client = ClientOptions::new().open(path)?;
        Ok(Conn {
            inner: Box::new(client),
        })
    }
}
