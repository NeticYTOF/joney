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
//! Nor can it delay the next command. What goes out to people is done strictly in
//! order, and so is everything else that changes something, but the two do not
//! wait for each other, and a question waits for nobody: a video on its way up
//! must not keep a chat from opening.

use std::sync::Arc;
use std::time::Duration;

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

/// How long to wait before accepting again, or `None` when the listener is gone
/// and the daemon should stop rather than spin.
///
/// A busy pipe is an ordinary moment: Windows answers `ERROR_PIPE_BUSY` whenever
/// every instance of the name is in use, which is exactly what a second client
/// arriving looks like, so it gets a short flat wait. Everything else gets a
/// growing one, and an error nobody has explained still gets retried, because a
/// daemon that exits on an accept error is worse than one that waits out a fault
/// it does not understand.
fn accept_retry(err: &std::io::Error, consecutive: u32) -> Option<Duration> {
    /// A listener that has failed this many times in a row is not coming back.
    const GIVE_UP_AFTER: u32 = 100;
    if consecutive >= GIVE_UP_AFTER {
        return None;
    }
    #[cfg(windows)]
    if err.raw_os_error() == Some(231) {
        return Some(Duration::from_millis(50));
    }
    let step = 50u64.saturating_mul(1u64 << consecutive.min(6));
    Some(Duration::from_millis(step.min(2_000)))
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
    // A client that has stopped reading will not start again because this waits,
    // and while it waits its lanes and its asks queue up behind the write. After
    // this long the connection is dropped, which closes the channel: the lanes
    // then fail their sends, the answers end, and nothing more is held for a
    // window that is not there.
    //
    // Thirty rather than ten: a slow network that is still reading must not have its connection
    // killed under it, and a call that kills a working connection is worse than one that takes
    // half a minute to kill a dead one. Do not lower this to make a test's deadline shorter.
    const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
    // The writer giving up ends the connection, and the reader has to hear it: it holds the other
    // half of the same handle, so a read that waits for a line the client will never send keeps the
    // pipe open and leaves the client waiting for an end that never comes. `notify_one` leaves a
    // permit, so a wake that lands between two reads is not lost.
    let closed = Arc::new(tokio::sync::Notify::new());
    let closed_writer = closed.clone();
    let writer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            let mut bytes = line.into_bytes();
            bytes.push(b'\n');
            match tokio::time::timeout(WRITE_TIMEOUT, wr.write_all(&bytes)).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => break,
                Err(_) => {
                    tracing::warn!("a client stopped reading; closing its connection");
                    break;
                }
            }
            let _ = wr.flush().await;
        }
        let _ = wr.shutdown().await;
        closed_writer.notify_one();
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

    let sending = lane(&daemon, &tx);
    let changing = lane(&daemon, &tx);

    // How many asks one window may have in flight. Each ask is a task of its own,
    // so without a cap a client that asks and does not read accumulates tasks and
    // the requests they hold. Past the cap this waits, which stops the client
    // queueing work the daemon has no room for.
    let asks = Arc::new(tokio::sync::Semaphore::new(64));

    let mut lines = BufReader::new(rd);
    loop {
        // A writer that gave up is the end of the connection, not a pause in it.
        let mut buf = String::new();
        let next = tokio::select! {
            biased;
            _ = closed.notified() => break,
            next = lines.read_line(&mut buf) => next,
        };
        // End of file and a read that failed are not the same thing. The first is the client going
        // away, which is ordinary and silent - unless the line it ended on is unfinished: a request
        // that stops in the middle and then ends is a connection that broke mid-request, and a
        // client waiting for an answer to it will wait forever. The second is the connection
        // breaking under it. Neither is visible to the client, so both go in the log and on screen.
        let line = match next {
            Ok(0) => break,
            Ok(_) if buf.ends_with('\n') => buf,
            Ok(_) => {
                tracing::warn!(
                    bytes = buf.len(),
                    "a client's connection ended in the middle of a request; closing it"
                );
                daemon.emit(joney_protocol::Event::Notice {
                    level: joney_protocol::NoticeLevel::Warn,
                    text: "the connection to joney ended in the middle of a request; it is being closed".into(),
                });
                break;
            }
            Err(err) => {
                // The client cannot tell a broken connection from a daemon that has stopped
                // answering, so the log line is not enough: the window says what happened.
                tracing::warn!(error = %err, "a client's connection broke while reading; closing it");
                daemon.emit(joney_protocol::Event::Notice {
                    level: joney_protocol::NoticeLevel::Warn,
                    text: "the connection to joney broke while it was reading; it is being closed".into(),
                });
                break;
            }
        };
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
        if matches!(request.command, Command::Subscribe) {
            subscribed.notify_one();
        }
        let gone = match kind_of(&request.command) {
            // `.await` on a full lane is the backpressure: the read loop stops taking work until
            // the lane has room, so a client that writes faster than the daemon answers slows down
            // instead of growing a queue.
            Kind::Send => sending.send(request).await.is_err(),
            Kind::Change => changing.send(request).await.is_err(),
            Kind::Ask => {
                let Ok(permit) = asks.clone().acquire_owned().await else {
                    break;
                };
                let (daemon, tx) = (daemon.clone(), tx.clone());
                tokio::spawn(async move {
                    // Held for as long as the answer takes, so the cap is on work
                    // in flight rather than on tasks that have finished.
                    let _permit = permit;
                    answer(daemon, &tx, request).await
                });
                false
            }
        };
        if gone {
            break;
        }
    }

    // what was asked for is still done after the window closes
    drop((sending, changing));
    drop(tx);
    pusher.abort();
    let _ = writer.await;
}

/// How many requests one lane will hold before the reader waits.
///
/// The lane was unbounded, which meant a client that wrote faster than the daemon answered grew a
/// queue with no ceiling - a retry loop in a UI is exactly that. Sixty-four is far more than a person
/// can produce and far less than a leak; when it is full the read loop waits, which is the right
/// answer: the connection stops accepting work instead of the process holding it.
const LANE_DEPTH: usize = 64;

/// Requests that are carried out one after the other.
fn lane(daemon: &Arc<Daemon>, tx: &mpsc::Sender<String>) -> mpsc::Sender<Request> {
    let (lane, mut waiting) = mpsc::channel::<Request>(LANE_DEPTH);
    let (daemon, tx) = (daemon.clone(), tx.clone());
    tokio::spawn(async move {
        while let Some(request) = waiting.recv().await {
            answer(daemon.clone(), &tx, request).await;
        }
    });
    lane
}

async fn answer(daemon: Arc<Daemon>, tx: &mpsc::Sender<String>, request: Request) {
    let name = request.command.name();
    let mut reply = commands::handle(daemon, request.id, request.command).await;
    reply.cmd = Some(name.to_string());
    if let Ok(text) = serde_json::to_string(&reply) {
        // nobody left to tell is not a reason to stop doing what was asked
        let _ = tx.send(text).await;
    }
}

enum Kind {
    /// Goes out to people, who read it in the order it was written.
    Send,
    /// Changes something.
    Change,
    /// Only wants to know.
    Ask,
}

fn kind_of(command: &Command) -> Kind {
    use Command as C;
    match command {
        C::SendText { .. }
        | C::SendMedia { .. }
        | C::SendPoll { .. }
        | C::SendStatus { .. }
        | C::DeleteStatus { .. }
        | C::Forward { .. }
        | C::Edit { .. }
        | C::Revoke { .. }
        | C::React { .. }
        | C::Unreact { .. }
        | C::PollVote { .. } => Kind::Send,
        C::Hello { .. }
        | C::Subscribe
        | C::ChatsList { .. }
        | C::ChatGet { .. }
        | C::LoadMessages { .. }
        | C::LoadOlder { .. }
        | C::LoadAround { .. }
        | C::DownloadMedia { .. }
        | C::ContactList
        | C::ContactInfo { .. }
        | C::ContactCheck { .. }
        | C::BusinessProfile { .. }
        | C::Avatar { .. }
        | C::PresenceSubscribe { .. }
        | C::GroupInfo { .. }
        | C::GroupParticipants { .. }
        | C::GroupExportParticipants { .. }
        | C::GroupRequests { .. }
        | C::GroupInvite { .. }
        | C::CommunityInfo { .. }
        | C::LabelsList
        | C::ChannelInfo { .. }
        | C::ChannelMessages { .. }
        | C::ChannelDirectory { .. }
        | C::ProfileGet
        | C::PrivacyGet
        | C::BlocklistList
        | C::StatusList
        | C::StatusPrivacy
        | C::CallState
        | C::MessageInfo { .. }
        | C::StarredList { .. }
        | C::SearchInChat { .. }
        | C::SearchAll { .. }
        | C::StorageInfo
        | C::AccountList
        | C::DaemonStatus => Kind::Ask,
        _ => Kind::Change,
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use tokio::net::{UnixListener, UnixStream};

    pub async fn serve(daemon: Arc<Daemon>, path: &str) -> std::io::Result<()> {
        // A socket file left behind by a crashed daemon would otherwise make
        // every start fail with "address in use" until someone deleted it by
        // hand. A socket somebody is still answering on is a different thing: it
        // is a running daemon, and deleting its file would leave that daemon
        // alive, working and unreachable while this one takes its place. So the
        // file is only removed when nothing answers on it.
        match UnixStream::connect(path).await {
            Ok(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    format!("{path} is served by another joney daemon already; not taking it over"),
                ));
            }
            Err(_) => {
                let _ = std::fs::remove_file(path);
            }
        }
        if let Some(dir) = std::path::Path::new(path).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let listener = UnixListener::bind(path)?;
        // The socket is the whole of this daemon's authority: whoever can open it
        // can read the account behind it. 0o600 is what keeps it to this user, so
        // a failure to set it is said out loud rather than swallowed - but it does
        // not stop the daemon, because then there would be nothing to connect to.
        {
            use std::os::unix::fs::PermissionsExt;
            if let Err(err) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
                tracing::warn!(
                    socket = path,
                    error = %err,
                    "the socket could not be made private to this user; other users on this machine may be able to connect to it"
                );
            }
        }
        tracing::info!(socket = path, "daemon listening");
        let mut consecutive = 0u32;
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    consecutive = 0;
                    let daemon = daemon.clone();
                    tokio::spawn(async move { handle_connection(daemon, stream).await });
                }
                Err(err) => match accept_retry(&err, consecutive) {
                    Some(wait) => {
                        consecutive += 1;
                        tracing::warn!(error = %err, wait_ms = wait.as_millis(), "accept failed; trying again");
                        tokio::time::sleep(wait).await;
                    }
                    // Nothing left to accept on: say so and let the daemon stop.
                    None => return Err(err),
                },
            }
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
        let mut consecutive = 0u32;
        loop {
            // The next instance is created *before* this one waits for a client.
            // Creating it after a connection arrives leaves a window in which
            // every instance is busy, and a second client arriving in that window
            // is refused with ERROR_PIPE_BUSY - which is the moment this was
            // supposed to protect. The create can itself be answered with a busy
            // pipe, so it is retried rather than propagated.
            let mut tries = 0u32;
            let next: NamedPipeServer = loop {
                match ServerOptions::new().create(path) {
                    Ok(next) => break next,
                    Err(err) => match accept_retry(&err, tries) {
                        Some(wait) => {
                            tries += 1;
                            tracing::warn!(error = %err, wait_ms = wait.as_millis(), "pipe create failed; trying again");
                            tokio::time::sleep(wait).await;
                        }
                        None => return Err(err),
                    },
                }
            };
            match server.connect().await {
                Ok(()) => {
                    consecutive = 0;
                    let daemon = daemon.clone();
                    tokio::spawn(async move { handle_connection(daemon, server).await });
                    server = next;
                }
                Err(err) => match accept_retry(&err, consecutive) {
                    Some(wait) => {
                        consecutive += 1;
                        tracing::warn!(error = %err, wait_ms = wait.as_millis(), "pipe connect failed; trying again");
                        tokio::time::sleep(wait).await;
                        // An instance that failed to connect is not trusted again.
                        server = next;
                    }
                    None => return Err(err),
                },
            }
        }
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    /// A busy pipe is a moment, not a fault: it must not grow into a long wait,
    /// because the thing that produces it is a second client arriving.
    #[cfg(windows)]
    #[test]
    fn a_busy_pipe_is_a_short_wait_and_not_a_fault() {
        let err = std::io::Error::from_raw_os_error(231);
        assert_eq!(accept_retry(&err, 0), Some(Duration::from_millis(50)));
        assert_eq!(
            accept_retry(&err, 7),
            Some(Duration::from_millis(50)),
            "a busy pipe does not grow into a long wait, however often it happens"
        );
    }

    /// Everything else backs off, and a listener that has failed a hundred times
    /// running is gone: stopping the daemon loudly beats spinning quietly.
    #[test]
    fn an_unexplained_accept_error_waits_longer_each_time_and_then_gives_up() {
        let err = std::io::Error::from_raw_os_error(100);
        let first = accept_retry(&err, 0).expect("a first failure is retried");
        let later = accept_retry(&err, 3).expect("so is a fourth");
        assert!(later > first, "the wait grows: {first:?} then {later:?}");
        assert_eq!(accept_retry(&err, 99), Some(Duration::from_millis(2_000)));
        assert_eq!(
            accept_retry(&err, 100),
            None,
            "a listener that has failed a hundred times running stops the daemon instead of spinning"
        );
    }
}
