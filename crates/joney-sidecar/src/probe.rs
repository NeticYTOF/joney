//! Prove the sidecar link end to end, without a phone.
//!
//! This binary spawns the real Go sidecar, waits for its `ready` frame, asks it
//! to pair, and draws the QR code it hands back. If a QR appears, then the
//! whole path is real: Go process up, whatsmeow store open, websocket to
//! WhatsApp established, QR frame through the pipe, parsed and drawn by Rust.
//!
//! It stops where a phone is required. Scanning the code is the one step this
//! cannot do, so it says so instead of pretending to be paired.
//!
//! Run it as: cargo run -p joney-sidecar --bin joney-sidecar-probe -- <path to joney-sidecar.exe>

use std::env;
use std::path::PathBuf;
use std::time::Duration;

use joney_sidecar::{Frame, Request, Sidecar, Transport};

/// Print a line and flush it. A probe that hangs must still show how far it got,
/// and a piped stdout would otherwise hold every line until exit.
fn say(args: std::fmt::Arguments) {
    use std::io::Write;
    println!("{args}");
    let _ = std::io::stdout().flush();
}

macro_rules! say {
    () => {
        say(format_args!(""))
    };
    ($($arg:tt)*) => {
        say(format_args!($($arg)*))
    };
}

fn draw(code: &str) {
    let Ok(qr) = qrcode::QrCode::new(code.as_bytes()) else {
        say!("  (the code could not be drawn as a QR)");
        return;
    };
    let matrix = qr.to_colors();
    let width = qr.width();
    say!();
    for y in (0..width).step_by(2) {
        let mut line = String::with_capacity(width + 4);
        line.push_str("  ");
        for x in 0..width {
            let top = matrix[y * width + x] == qrcode::Color::Dark;
            let bottom = y + 1 < width && matrix[(y + 1) * width + x] == qrcode::Color::Dark;
            line.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        say!("{line}");
    }
    say!();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let exe = env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from("sidecar/joney-sidecar.exe")
    });
    let data = env::args()
        .nth(2)
        .map(PathBuf::from)
        .unwrap_or_else(|| env::temp_dir().join("joney-sidecar-probe"));

    // `--pipe <name>` proves the named-pipe transport; the default is stdio.
    let args: Vec<String> = env::args().collect();
    let transport = match args.iter().position(|a| a == "--pipe") {
        #[cfg(windows)]
        Some(i) => Transport::Pipe(
            args.get(i + 1)
                .cloned()
                .unwrap_or_else(|| "joney-sidecar-probe".into()),
        ),
        #[cfg(not(windows))]
        Some(_) => {
            say!("the named-pipe transport is Windows-only; using stdio");
            Transport::Stdio
        }
        None => Transport::Stdio,
    };

    say!("spawning {} over {transport:?}", exe.display());
    let mut sidecar = Sidecar::spawn_transport(&exe, &data, &[], transport)?;

    match sidecar.ready(Duration::from_secs(20))? {
        Frame::Ready { store, paired, me } => {
            say!("ready: store={store} paired={paired} me={me}");
            if paired {
                say!("this store is already paired, so there is no QR to fetch");
                let chats = sidecar.list_chats(Duration::from_secs(10));
                match chats {
                    Ok(chats) => say!("chat list: {} chats", chats.len()),
                    Err(e) => say!("chat list: {e}"),
                }
                sidecar.shutdown()?;
                return Ok(());
            }
        }
        other => say!("unexpected first frame: {other:?}"),
    }

    sidecar.send(&Request::PairStart)?;
    say!("asked to pair; waiting for a QR from WhatsApp");

    match sidecar.next_pairing(Duration::from_secs(60)) {
        Ok(joney_sidecar::QrStep::Code {
            code,
            expires_in: timeout,
        }) => {
            say!("QR received ({} chars, {timeout}s lifetime):", code.len());
            draw(&code);
            say!("PAIRED_WITH_PHONE=no  This is where a phone is needed: scan the code above");
            say!("PROVEN: sidecar process, whatsmeow store, WhatsApp websocket, QR frame, Rust parse");
        }
        Ok(joney_sidecar::QrStep::Paired { jid }) => {
            say!("paired as {jid} without a scan");
        }
        Err(e) => {
            say!("no QR: {e}");
            say!("PROVEN: sidecar process, whatsmeow store, frame pipe, Rust parse");
            say!("NOT PROVEN: the QR step itself");
        }
    }

    sidecar.shutdown()?;
    Ok(())
}
