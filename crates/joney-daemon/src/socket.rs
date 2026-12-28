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
//!
//! The commands that can take seconds - a send or a download of a large file,
//! and the decode of a picture - are answered in their own tasks, so one of them
//! does not stop the reader taking the next line: a keystroke behind a 2 GB
//! upload is still answered. Everything else is answered in order, because a
//! store read or a quick route has nothing to wait for and a client that asked
//! two things in a row is entitled to the answers in that order.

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

    let answers = daemon.clone();
    read_and_answer(
        rd,
        tx.clone(),
        &subscribed,
        move |id: String, command: Command| {
            let daemon = answers.clone();
            async move {
                let name = command.name().to_string();
                let mut reply = commands::handle(daemon, id, command).await;
                reply.cmd = Some(name);
                reply
            }
        },
        // The ones that can take a while are the ones that touch files: a send
        // of 2 GB is the case this exists for, and walking or emptying a media
        // folder with thousands of files in it is the same kind of wait.
        |command: &Command| {
            matches!(
                command,
                Command::SendMedia { .. }
                    | Command::DownloadMedia { .. }
                    | Command::MediaTile { .. }
                    | Command::ClearCache
                    | Command::StorageInfo
            )
        },
        MAX_IN_FLIGHT,
    )
    .await;

    drop(tx);
    pusher.abort();
    let _ = writer.await;
}

/// How many commands one connection may have in flight at once. A long send
/// holds one slot; the rest keep being answered. A client that floods the
/// daemon queues here instead of growing a task for every line it sends.
const MAX_IN_FLIGHT: usize = 4;

/// Take requests off a connection and answer them.
///
/// A command `slow` says yes to is answered in its own task, so the reader never
/// waits for it: before this, a command that took a while held the loop, so
/// nothing behind it was read and a keystroke during a large upload was not
/// answered until the upload ended. At most `in_flight` of those run at once. A
/// command it says no to is answered in line, so quick commands keep their order
/// and a reply to one cannot be overtaken by a reply to the next.
async fn read_and_answer<R, A, F, S>(
    reader: R,
    tx: mpsc::Sender<String>,
    subscribed: &tokio::sync::Notify,
    answer: A,
    slow: S,
    in_flight: usize,
) where
    R: AsyncRead + Unpin,
    A: Fn(String, Command) -> F + Send + Sync + 'static,
    F: std::future::Future<Output = Reply> + Send + 'static,
    S: Fn(&Command) -> bool,
{
    let room = Arc::new(tokio::sync::Semaphore::new(in_flight.max(1)));
    let mut lines = BufReader::new(reader).lines();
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
        if matches!(command, Command::Subscribe) {
            subscribed.notify_one();
        }
        if slow(&command) {
            let Ok(permit) = room.clone().acquire_owned().await else {
                break;
            };
            let tx = tx.clone();
            let reply = answer(id, command);
            tokio::spawn(async move {
                let _permit = permit;
                let reply = reply.await;
                if let Ok(text) = serde_json::to_string(&reply) {
                    let _ = tx.send(text).await;
                }
            });
        } else {
            // In line, so two quick commands keep the order they were asked in.
            let reply = answer(id, command).await;
            if let Ok(text) = serde_json::to_string(&reply)
                && tx.send(text).await.is_err()
            {
                break;
            }
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;

    fn line(id: &str, command: Command) -> String {
        serde_json::to_string(&Request {
            id: id.to_string(),
            command,
        })
        .expect("a request")
            + "\n"
    }

    /// A command that takes a while must not hold up the one behind it. This is
    /// the shape of a 2 GB upload with a keystroke after it: the key has to be
    /// answered while the send is still going.
    #[tokio::test]
    async fn a_slow_command_does_not_hold_up_the_one_behind_it() {
        let (mut client, server) = tokio::io::duplex(8192);
        let (tx, mut rx) = mpsc::channel::<String>(8);
        let subscribed = tokio::sync::Notify::new();

        let answering = tokio::spawn(async move {
            read_and_answer(
                server,
                tx,
                &subscribed,
                |id: String, command: Command| async move {
                    if id == "slow" {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                    Reply::ok(id, command.name())
                },
                // The command this test calls slow is the one the daemon would
                // answer in its own task.
                |command: &Command| matches!(command, Command::StorageInfo),
                4,
            )
            .await;
        });

        client
            .write_all(line("slow", Command::StorageInfo).as_bytes())
            .await
            .expect("the slow one");
        client
            .write_all(line("fast", Command::DaemonStatus).as_bytes())
            .await
            .expect("the quick one");

        let first: Reply = serde_json::from_str(&rx.recv().await.expect("an answer")).expect("reply");
        assert_eq!(
            first.id, "fast",
            "the command behind the slow one is answered first"
        );
        let second: Reply = serde_json::from_str(&rx.recv().await.expect("an answer")).expect("reply");
        assert_eq!(second.id, "slow", "and the slow one answers when it is done");

        drop(client);
        let _ = answering.await;
    }

    /// A line that is not a request is refused, and the connection keeps going.
    #[tokio::test]
    async fn a_line_that_is_not_a_request_is_refused_and_the_rest_still_runs() {
        let (mut client, server) = tokio::io::duplex(8192);
        let (tx, mut rx) = mpsc::channel::<String>(8);
        let subscribed = tokio::sync::Notify::new();

        let answering = tokio::spawn(async move {
            read_and_answer(
                server,
                tx,
                &subscribed,
                |id: String, command: Command| async move { Reply::ok(id, command.name()) },
                |_command: &Command| false,
                4,
            )
            .await;
        });

        client.write_all(b"not a request\n").await.expect("rubbish");
        client
            .write_all(line("after", Command::DaemonStatus).as_bytes())
            .await
            .expect("a real one");

        let first: Reply = serde_json::from_str(&rx.recv().await.expect("an answer")).expect("reply");
        assert!(!first.ok, "the rubbish is refused");
        assert!(
            first
                .error
                .map(|e| e.message)
                .unwrap_or_default()
                .contains("could not read"),
            "and says so"
        );
        let second: Reply = serde_json::from_str(&rx.recv().await.expect("an answer")).expect("reply");
        assert_eq!(second.id, "after", "the next line is still answered");

        drop(client);
        let _ = answering.await;
    }

    /// Two commands the daemon answers in line keep the order they were asked
    /// in, even when the first is the slower of the two: a client that asks two
    /// things in a row is entitled to the answers in that order.
    #[tokio::test]
    async fn quick_commands_are_answered_in_the_order_they_were_asked() {
        let (mut client, server) = tokio::io::duplex(8192);
        let (tx, mut rx) = mpsc::channel::<String>(8);
        let subscribed = tokio::sync::Notify::new();

        let answering = tokio::spawn(async move {
            read_and_answer(
                server,
                tx,
                &subscribed,
                |id: String, command: Command| async move {
                    if id == "first" {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                    }
                    Reply::ok(id, command.name())
                },
                |_command: &Command| false,
                4,
            )
            .await;
        });

        client
            .write_all(line("first", Command::StorageInfo).as_bytes())
            .await
            .expect("the first one");
        client
            .write_all(line("second", Command::DaemonStatus).as_bytes())
            .await
            .expect("the second one");

        let first: Reply =
            serde_json::from_str(&rx.recv().await.expect("an answer")).expect("reply");
        assert_eq!(first.id, "first", "the first question is answered first");
        let second: Reply =
            serde_json::from_str(&rx.recv().await.expect("an answer")).expect("reply");
        assert_eq!(second.id, "second", "and then the second");

        drop(client);
        let _ = answering.await;
    }
}
