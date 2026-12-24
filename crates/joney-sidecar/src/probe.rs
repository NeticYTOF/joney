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

use joney_sidecar::{Frame, Request, Sidecar};

fn draw(code: &str) {
    let Ok(qr) = qrcode::QrCode::new(code.as_bytes()) else {
        println!("  (the code could not be drawn as a QR)");
        return;
    };
    let matrix = qr.to_colors();
    let width = qr.width();
    println!();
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
        println!("{line}");
    }
    println!();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let exe = env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from("sidecar/joney-sidecar.exe")
    });
    let data = env::args()
        .nth(2)
        .map(PathBuf::from)
        .unwrap_or_else(|| env::temp_dir().join("joney-sidecar-probe"));

    println!("spawning {}", exe.display());
    let mut sidecar = Sidecar::spawn(&exe, &data)?;

    match sidecar.ready(Duration::from_secs(20))? {
        Frame::Ready { store, paired, me } => {
            println!("ready: store={store} paired={paired} me={me}");
            if paired {
                println!("this store is already paired, so there is no QR to fetch");
                let chats = sidecar.list_chats(Duration::from_secs(10));
                match chats {
                    Ok(chats) => println!("chat list: {} chats", chats.len()),
                    Err(e) => println!("chat list: {e}"),
                }
                sidecar.shutdown()?;
                return Ok(());
            }
        }
        other => println!("unexpected first frame: {other:?}"),
    }

    sidecar.send(&Request::PairStart)?;
    println!("asked to pair; waiting for a QR from WhatsApp");

    match sidecar.first_qr(Duration::from_secs(60)) {
        Ok((code, timeout)) => {
            println!("QR received ({} chars, {timeout}s lifetime):", code.len());
            draw(&code);
            println!("PAIRED_WITH_PHONE=no  This is where a phone is needed: scan the code above");
            println!("PROVEN: sidecar process, whatsmeow store, WhatsApp websocket, QR frame, Rust parse");
        }
        Err(e) => {
            println!("no QR: {e}");
            println!("PROVEN: sidecar process, whatsmeow store, frame pipe, Rust parse");
            println!("NOT PROVEN: the QR step itself");
        }
    }

    sidecar.shutdown()?;
    Ok(())
}
