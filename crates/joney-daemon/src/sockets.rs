//! The event stream the daemon listens on.
//!
//! The daemon does not open a socket itself: it asks for one for a device slot
//! and then reads events from it. That is the seam this module exists for, so
//! the connect path - what it does before it listens, what it does with each
//! event, and what it does when the stream ends - can be driven by a test
//! without a phone, a bridge or a socket. The real opener is the only
//! implementation outside tests.

use std::future::Future;
use std::pin::Pin;

use joney_bridge::BridgeEvent;

pub type StreamFuture<'a, T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send + 'a>>;

/// One open stream of bridge events. `None` means it ended, which is the moment
/// the daemon stops listening and goes back to the reconnect loop.
pub trait EventStream: Send {
    fn next_event<'a>(&'a mut self) -> StreamFuture<'a, Option<BridgeEvent>>;
}

/// Something that can open a stream for one device slot.
pub trait SocketOpener: Send + Sync {
    fn open<'a>(&'a self, device: &'a str) -> StreamFuture<'a, Box<dyn EventStream>>;
}

/// The real one: a websocket to the bridge, for the slot the daemon speaks for.
///
/// It holds the bridge's address and token and nothing about the device, because
/// the device is what `open` is asked for. That also means the opener does not
/// have to be rebuilt when the account changes.
pub struct BridgeSockets {
    config: joney_bridge::BridgeConfig,
}

impl BridgeSockets {
    pub fn new(config: joney_bridge::BridgeConfig) -> BridgeSockets {
        BridgeSockets { config }
    }
}

impl SocketOpener for BridgeSockets {
    fn open<'a>(&'a self, device: &'a str) -> StreamFuture<'a, Box<dyn EventStream>> {
        Box::pin(async move {
            let socket = joney_bridge::Socket::connect(&self.config, device).await?;
            Ok(Box::new(BridgeEvents { socket }) as Box<dyn EventStream>)
        })
    }
}

struct BridgeEvents {
    socket: joney_bridge::Socket,
}

impl EventStream for BridgeEvents {
    fn next_event<'a>(&'a mut self) -> StreamFuture<'a, Option<BridgeEvent>> {
        Box::pin(async move { Ok(self.socket.next_event().await) })
    }
}
