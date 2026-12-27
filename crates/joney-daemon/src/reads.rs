//! The reads that keep the store in step with the account.
//!
//! Three of the daemon's reads are not session-level calls: the chat list, the
//! account's labels, and one group's name and timer. They sit behind this trait
//! so a test can answer them without a phone, a bridge or a socket, and so
//! `link::apply` can be driven end to end instead of only through its pure
//! helpers. The bridge client is the only implementation outside tests.

use std::future::Future;
use std::pin::Pin;

use joney_protocol::{Chat, Label};

/// One page of the chat list, already mapped to what the store keeps.
pub struct ChatPage {
    pub chats: Vec<Chat>,
    /// How many chats the account has, so a caller knows when to stop paging.
    pub total: i64,
}

/// What a group read answers: the two fields a chat row shows.
pub struct GroupRead {
    pub name: String,
    /// WhatsApp keeps a flag for whether messages expire at all, so zero seconds
    /// with the flag on is not the same as the timer being off.
    pub is_ephemeral: bool,
    pub disappearing_timer: i64,
}

/// What the bridge says about itself when it answers.
pub struct AppInfoRead {
    pub version: String,
}

/// One device slot as the bridge lists it: enough to show which account this
/// client is linked to, without the daemon knowing the bridge's own shapes.
pub struct DeviceRead {
    pub id: String,
    pub jid: String,
    pub phone: String,
    pub display_name: String,
    pub state: String,
}

/// What a slot's status adds to the listing, and only when it answers.
pub struct DeviceStatusRead {
    pub jid: String,
    pub is_business: bool,
}

pub type ReadFuture<'a, T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send + 'a>>;

/// The three reads, as the daemon asks for them.
pub trait Reads: Send + Sync {
    fn chat_page<'a>(&'a self, page_size: u32, offset: u32) -> ReadFuture<'a, ChatPage>;
    fn label_list<'a>(&'a self) -> ReadFuture<'a, Vec<Label>>;
    fn group_read<'a>(&'a self, jid: &'a str) -> ReadFuture<'a, GroupRead>;

    /// The bridge's own version, which is also how the daemon finds out whether
    /// it answers at all.
    fn app_info<'a>(&'a self) -> ReadFuture<'a, AppInfoRead> {
        Box::pin(async { Err(anyhow::anyhow!("this host cannot say what it is")) })
    }

    /// The device slots the account has. A host that cannot ask says so rather
    /// than answering an empty list, which would read as no account at all.
    fn devices<'a>(&'a self) -> ReadFuture<'a, Vec<DeviceRead>> {
        Box::pin(async { Err(anyhow::anyhow!("this host cannot list device slots")) })
    }

    /// One slot's status. `None` is a slot that did not answer, which is not the
    /// same as a slot with nothing in it.
    fn device_status<'a>(&'a self, _id: &'a str) -> ReadFuture<'a, Option<DeviceStatusRead>> {
        Box::pin(async { Ok(None) })
    }
}

impl Reads for joney_bridge::Client {
    fn chat_page<'a>(&'a self, page_size: u32, offset: u32) -> ReadFuture<'a, ChatPage> {
        Box::pin(async move {
            let page = self.chats(None, None, None, page_size, offset, true).await?;
            Ok(ChatPage {
                chats: page.data.iter().map(crate::link::chat_from_wire).collect(),
                total: page.pagination.total,
            })
        })
    }

    fn label_list<'a>(&'a self) -> ReadFuture<'a, Vec<Label>> {
        Box::pin(async move {
            let labels = self.labels().await?;
            Ok(labels
                .into_iter()
                .map(|l| Label {
                    id: l.id,
                    name: l.name,
                    color: l.color,
                })
                .collect())
        })
    }

    fn app_info<'a>(&'a self) -> ReadFuture<'a, AppInfoRead> {
        Box::pin(async move {
            let info = self.app_info().await?;
            Ok(AppInfoRead {
                version: info.version,
            })
        })
    }

    fn devices<'a>(&'a self) -> ReadFuture<'a, Vec<DeviceRead>> {
        Box::pin(async move {
            let devices = self.devices().await?;
            Ok(devices
                .into_iter()
                .map(|d| DeviceRead {
                    id: d.id,
                    jid: d.jid,
                    phone: d.phone_number,
                    display_name: d.display_name,
                    state: d.state,
                })
                .collect())
        })
    }

    fn device_status<'a>(&'a self, id: &'a str) -> ReadFuture<'a, Option<DeviceStatusRead>> {
        Box::pin(async move {
            match self.device_status(id).await {
                Ok(status) => Ok(Some(DeviceStatusRead {
                    jid: status.jid,
                    is_business: status.is_business,
                })),
                Err(_) => Ok(None),
            }
        })
    }

    fn group_read<'a>(&'a self, jid: &'a str) -> ReadFuture<'a, GroupRead> {
        Box::pin(async move {
            let info = self.group_info(jid).await?;
            Ok(GroupRead {
                name: info.name,
                is_ephemeral: info.is_ephemeral,
                disappearing_timer: info.disappearing_timer,
            })
        })
    }
}
