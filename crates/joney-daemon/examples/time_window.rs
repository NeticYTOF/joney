//! Time a window read out of a big chat.
//!
//! A dev tool for the speed number in `docs/roadmap.md`: it opens the store it is
//! given, warms one read, then times five reads of the newest window, which is
//! what the UI asks for when a thread is opened. Read-only.
//!
//! Usage: `time_window <store-path> <chat-jid> [limit]`

use std::time::Instant;

use joney_daemon::store::Store;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("give a store path")?;
    let jid = args.next().ok_or("give a chat jid")?;
    let limit: u32 = match args.next() {
        Some(n) => n.parse()?,
        None => 50,
    };

    let store = Store::open(&path)?;
    let (warm, more) = store.messages(&jid, None, limit)?;
    println!("warm rows={} more={more}", warm.len());

    let mut times = Vec::new();
    for _ in 0..5 {
        let started = Instant::now();
        let (rows, _) = store.messages(&jid, None, limit)?;
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        std::hint::black_box(rows.len());
        times.push(ms);
    }
    let list: Vec<String> = times.iter().map(|t| format!("{t:.2}")).collect();
    println!("limit={limit} ms=[{}]", list.join(", "));
    Ok(())
}
