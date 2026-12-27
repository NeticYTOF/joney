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

pub type ReadFuture<'a, T> = Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send + 'a>>;

/// The three reads, as the daemon asks for them.
pub trait Reads: Send + Sync {
    fn chat_page<'a>(&'a self, page_size: u32, offset: u32) -> ReadFuture<'a, ChatPage>;
    fn label_list<'a>(&'a self) -> ReadFuture<'a, Vec<Label>>;
    fn group_read<'a>(&'a self, jid: &'a str) -> ReadFuture<'a, GroupRead>;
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
