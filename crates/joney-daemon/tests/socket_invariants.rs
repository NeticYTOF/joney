//! Six invariants of the daemon's socket and link, one per finding in
//! `target/agent/socket-review.md`.
//!
//! **These are written against today's tree and they are expected to fail.**
//! Each one asserts the behaviour the fix is supposed to produce, so each is the
//! specification for its fix rather than a description of what the code does now.
//! None of them was compiled or run when it was written: the first build is the
//! 04:20 gate, and the first run is after that.
//!
//! T4 carries a decision made after the review: a connection that dies
//! mid-request is told to the interface as one `Notice`, once per connection, and
//! it must not read as if the session ended - the session is fine, one client
//! went away. The test asserts the `Notice`, never its wording.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use joney_daemon::{Daemon, config::Config, link, socket};
use joney_protocol::*;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("joney-inv-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config_for(dir: &std::path::Path) -> Config {
    let mut config = Config::default();
    config.daemon.db = dir.join("db").to_string_lossy().into();
    config.daemon.media_dir = dir.join("media").to_string_lossy().into();
    config
}

// ---------------------------------------------------------------- T1's bridge

/// A bridge that is up, has a device slot, and will not keep a session: it
/// answers the HTTP routes the daemon asks for on the way in, and closes the
/// websocket the instant it opens, without ever sending an event.
struct DeadBridge {
    url: String,
    handshakes: Arc<AtomicUsize>,
}

impl DeadBridge {
    async fn start() -> Arc<DeadBridge> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bridge = Arc::new(DeadBridge {
            url: format!("http://{}", listener.local_addr().unwrap()),
            handshakes: Arc::new(AtomicUsize::new(0)),
        });
        let server = bridge.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(server.clone().serve(stream));
            }
        });
        bridge
    }

    async fn serve(self: Arc<Self>, mut stream: tokio::net::TcpStream) {
        let mut head = [0u8; 8];
        while stream.peek(&mut head).await.is_ok_and(|n| n > 0 && n < 7) {}
        if head.starts_with(b"GET /ws") {
            self.handshakes.fetch_add(1, Ordering::SeqCst);
            // The handshake succeeds and then the line goes dead: exactly what a
            // session that will never work again looks like from here.
            let socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            drop(socket);
            return;
        }
        let mut buf = Vec::new();
        let end = loop {
            if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
            if tokio::io::AsyncReadExt::read_buf(&mut stream, &mut buf).await.unwrap_or(0) == 0 {
                return;
            }
        };
        let line = String::from_utf8_lossy(&buf[..end]).to_string();
        let target = line.split_whitespace().nth(1).unwrap_or("/").to_string();
        let results = match target.split('?').next().unwrap_or("") {
            "/app/info" => json!({"version": "v10.9.0"}),
            // A slot that exists and is not linked: the phone is gone.
            "/devices" => json!({"data": [{"id": "one", "display_name": "Me", "phone_number": "10",
                                           "jid": "", "state": "disconnected"}]}),
            "/chats" => json!({"data": []}),
            "/labels" => json!({"data": []}),
            _ => json!({}),
        };
        let body = json!({"code": "SUCCESS", "message": "done", "results": results}).to_string();
        let head = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all((head + &body).as_bytes()).await;
    }
}

/// A dead session ends in a sign-in, and it does not spin while it waits.
///
/// Two assertions, because either alone is satisfiable by the wrong fix: the
/// interface must be told `LoggedOut`, and the loop must stop asking once a
/// second - the count of handshakes is what a loop that never gives up fails.
#[tokio::test]
async fn a_dead_session_ends_in_a_sign_in_and_not_in_a_loop() {
    let dir = scratch("dead-session");
    let bridge = DeadBridge::start().await;
    let mut config = config_for(&dir);
    config.bridge.url = bridge.url.clone();
    let daemon = Daemon::new(config).unwrap();
    let mut events = daemon.events.subscribe();
    tokio::spawn(link::run(daemon));

    let mut told = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Ok(event)) = tokio::time::timeout(Duration::from_millis(500), events.recv()).await
            && matches!(event, Event::BridgeState { state: BridgeConnState::LoggedOut, .. })
        {
            told = true;
            break;
        }
    }
    let tries = bridge.handshakes.load(Ordering::SeqCst);
    assert!(told, "the interface was never told the session is dead; it only ever saw reconnecting");
    assert!(
        tries <= 4,
        "the link asked {tries} times in eight seconds - a dead session is being retried like a flapping network"
    );
}

// ------------------------------------------------------------------- T2 pipe

/// Two clients at once must not take the daemon with them.
///
/// Today the pipe loop propagates an accept error, and on Windows a busy pipe is
/// an ordinary moment rather than a fault. The assertion is on the daemon still
/// serving, not on any particular error.
#[cfg(windows)]
#[tokio::test]
async fn two_clients_at_once_do_not_kill_the_daemon() {
    let dir = scratch("two-clients");
    let pipe = format!(r"\\.\pipe\joney-inv-{}", std::process::id());
    let daemon = Daemon::new(config_for(&dir)).unwrap();
    let serving_pipe = pipe.clone();
    let serving = tokio::spawn(async move { socket::serve(daemon, &serving_pipe).await });
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut first = BufReader::new(socket::Conn::connect(&pipe).await.expect("first client"));
    let mut second = BufReader::new(socket::Conn::connect(&pipe).await.expect("second client"));
    for (n, client) in [(1, &mut first), (2, &mut second)] {
        let line = serde_json::to_string(&Request { id: n.to_string(), command: Command::DaemonStatus }).unwrap();
        client.get_mut().write_all(format!("{line}\n").as_bytes()).await.expect("a client can write");
        let mut answer = String::new();
        tokio::time::timeout(Duration::from_secs(5), client.read_line(&mut answer))
            .await
            .expect("the daemon answered")
            .expect("a line came back");
        assert!(!answer.trim().is_empty(), "client {n} got an answer");
    }
    assert!(!serving.is_finished(), "the daemon stopped serving after two clients");
}

// ------------------------------------------------------- T3 a client that stops

/// A client that stops reading stalls its own lanes, never anyone else's, and is
/// not allowed to grow the daemon without bound.
///
/// The test fills the store so every reply is large, stops reading, and then asks
/// for far more than the writer can hold. The invariant: the daemon gives up on that client
/// within its write timeout rather than queueing for it forever. That timeout is thirty seconds,
/// not the ten this test used to wait for, because a slow network that is still reading must not
/// have its connection killed under it - see the comment on `WRITE_TIMEOUT` in `socket.rs`. The
/// wait below is the timeout plus a margin.
#[tokio::test]
async fn a_client_that_stops_reading_does_not_stall_its_own_lanes() {
    let dir = scratch("stops-reading");
    let daemon = Daemon::new(config_for(&dir)).unwrap();
    for n in 0..2_000 {
        let jid = format!("{n}@s.whatsapp.net");
        let chat = Chat {
            jid: jid.clone(),
            kind: ChatKind::of_jid(&jid),
            name: format!("chat {n}"),
            ..Default::default()
        };
        daemon.store.upsert_chat(&chat).unwrap();
    }
    // A Windows pipe name is `\\.\pipe\...` and tokio's `create` refuses anything else with
    // OS 123, while a Unix socket wants a filesystem path. The daemon's own config builds a pipe
    // name on Windows (`config::default_socket`); this is the same shape, unique per test run.
    let path = if cfg!(windows) {
        format!(r"\\.\pipe\joney-test-{}-stops-reading", std::process::id())
    } else {
        dir.join("sock").to_string_lossy().into_owned()
    };
    let serving_path = path.clone();
    let serving = tokio::spawn(async move { socket::serve(daemon, &serving_path).await });

    // The pipe exists a moment after `serve` is spawned, so one attempt a hundred milliseconds
    // later is a race, not an invariant: on a loaded machine it fails with NotFound and the test
    // reports a missing client as if the daemon had never listened. Retry, and if it never appears
    // say whether the server gave up, which is the difference between a slow start and a broken one.
    let mut client = {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match socket::Conn::connect(&path).await {
                Ok(client) => break client,
                Err(e) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let _ = e;
                }
                Err(e) => {
                    let why = match serving.await {
                        Ok(Ok(())) => String::from("returned with no error"),
                        Ok(Err(err)) => format!("failed: {err}"),
                        Err(err) => format!("panicked: {err}"),
                    };
                    panic!("a client: {e} - the server {why}");
                }
            }
        }
    };
    // Ask for the whole chat list again and again and never read one answer.
    for n in 0..40 {
        let line = serde_json::to_string(&Request {
            id: n.to_string(),
            command: Command::ChatsList { archived: false },
        })
        .unwrap();
        let _ = client.write_all(format!("{line}\n").as_bytes()).await;
    }

    // The daemon must decide the client is gone within its write timeout, which is thirty seconds.
    // Reading once is not that: the pipe holds the answers that did fit before the writer blocked,
    // so the first read returns data and says nothing about whether the daemon gave up. Wait the
    // timeout out without reading anything, then drain - the buffered answers come first and the
    // end comes after them. A daemon that never gave up would keep the connection open and this
    // would sit until its own deadline.
    tokio::time::sleep(Duration::from_secs(35)).await;
    let closed = tokio::time::timeout(Duration::from_secs(10), async {
        let mut buf = [0u8; 64 * 1024];
        loop {
            match tokio::io::AsyncReadExt::read(&mut client, &mut buf).await {
                Ok(0) | Err(_) => return true,
                Ok(_) => continue,
            }
        }
    })
    .await;
    assert_eq!(
        closed.ok(),
        Some(true),
        "the daemon kept queueing for a client that stopped reading, so its lanes grow without bound"
    );
}

// ------------------------------------------------------------- T4 read error

/// A read error on a connection is not silent.
///
/// The daemon tells the interface, not only the log: a warn `Notice` goes out before the connection
/// closes (`socket.rs`). Run since 2 January; it was the last test in the repo marked
/// written-not-run.
#[tokio::test]
async fn a_read_error_is_not_silent() {
    let dir = scratch("read-error");
    let daemon = Daemon::new(config_for(&dir)).unwrap();
    let mut events = daemon.events.subscribe();
    // A Windows pipe name is `\\.\pipe\...`; a filesystem path is what a Unix socket wants.
    let path = if cfg!(windows) {
        format!(r"\\.\pipe\joney-test-{}-read-error", std::process::id())
    } else {
        dir.join("sock").to_string_lossy().into_owned()
    };
    let serving_path = path.clone();
    let serving = tokio::spawn(async move { socket::serve(daemon, &serving_path).await });

    let mut client = {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match socket::Conn::connect(&path).await {
                Ok(client) => break client,
                Err(e) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    let _ = e;
                }
                Err(e) => {
                    let why = match serving.await {
                        Ok(Ok(())) => String::from("returned with no error"),
                        Ok(Err(err)) => format!("failed: {err}"),
                        Err(err) => format!("panicked: {err}"),
                    };
                    panic!("a client: {e} - the server {why}");
                }
            }
        }
    };
    client.write_all(b"{\"id\":\"1\",\"cmd\":\"daemon_status\"").await.expect("a half line");
    // A moment, so the daemon has the half line in hand before the client vanishes. Without it the
    // write and the disconnect race, and on Windows the pipe can take the connection down with the
    // bytes still in it - which is a client that connected and left, not one that died mid-request.
    tokio::time::sleep(Duration::from_millis(200)).await;
    client.shutdown().await.expect("and then the client goes away");
    // Dropped, not only shut down: the handle is what keeps the pipe open, and a read that waits on
    // a handle somebody still holds is a client that has not gone anywhere.
    drop(client);

    let mut said = false;
    let mut seen: Vec<String> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(300), events.recv()).await {
            Ok(Ok(event)) => {
                let notice = matches!(event, Event::Notice { .. });
                seen.push(format!("{event:?}"));
                if notice {
                    said = true;
                    break;
                }
            }
            Ok(Err(e)) => seen.push(format!("recv error: {e}")),
            Err(_) => seen.push(String::from("(nothing in 300ms)")),
        }
    }
    assert!(
        said,
        "a connection died mid-request and nothing was said about it; events seen: {seen:?}"
    );
}

// --------------------------------------------------------- T5 socket stealing

/// A socket file that belongs to someone else is never deleted out from under it.
///
/// `serve` connects to the path before taking it: a socket something answers on belongs to a
/// running daemon, and deleting its file would leave that daemon alive and unreachable while this
/// one took its name. Only a file nothing answers on is removed.
#[cfg(unix)]
#[tokio::test]
async fn a_socket_file_belonging_to_another_daemon_is_not_deleted() {
    let dir = scratch("steal");
    let path = dir.join("sock").to_string_lossy().into_owned();
    let _held = tokio::net::UnixListener::bind(&path).expect("a socket that is in use");

    let daemon = Daemon::new(config_for(&dir)).unwrap();
    let served = tokio::time::timeout(Duration::from_millis(500), socket::serve(daemon, &path)).await;
    assert!(
        matches!(served, Ok(Err(_))),
        "serve took a socket that was already in use instead of refusing it"
    );
    assert!(std::path::Path::new(&path).exists(), "and it did not delete it");
}

// ------------------------------------------------------------ T6 permissions

/// The socket is private to the user, and stays that way.
///
/// This one passes today on the happy path; it exists so that a fix for T5 does
/// not lose the `0o600` on the way.
#[cfg(unix)]
#[tokio::test]
async fn the_socket_is_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("permissions");
    let path = dir.join("sock").to_string_lossy().into_owned();
    let daemon = Daemon::new(config_for(&dir)).unwrap();
    let serving_path = path.clone();
    tokio::spawn(async move { socket::serve(daemon, &serving_path).await });
    tokio::time::sleep(Duration::from_millis(200)).await;

    let mode = std::fs::metadata(&path).expect("the socket exists").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "the socket is readable by someone other than its user: {mode:o}");
}
