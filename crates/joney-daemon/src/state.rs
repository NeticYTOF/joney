//! The daemon's shared state: one object every task holds.
//!
//! Everything mutable is behind a lock that is only ever held for a memory
//! write, never across an `.await` that talks to the network. That is the rule
//! that keeps a slow bridge from freezing the UI's socket: a command that needs
//! the network clones what it needs out of here first.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use joney_bridge::Client;
use joney_protocol::{Account, Event, Timestamp};

use crate::config::Config;
use crate::store::Store;

/// How the daemon sees the bridge right now.
#[derive(Debug, Clone, Default)]
pub struct BridgeStatus {
    pub reachable: bool,
    pub version: String,
    pub ws_connected: bool,
    pub reconnects: u64,
    pub last_frame_at: Option<Timestamp>,
    pub last_error: Option<String>,
}

/// Everything the daemon shares between tasks.
pub struct Daemon {
    pub config: RwLock<Config>,
    pub store: Store,
    /// The bridge client, rebuilt when the device slot changes.
    pub client: RwLock<Client>,
    /// Whoever holds the session: the bridge or the sidecar. Everything
    /// session-level goes through this handle, and the daemon does not know
    /// which implementation is behind it.
    pub session: std::sync::Arc<dyn joney_session::SessionHost>,
    /// Every push to the UI goes through here. A broadcast channel means one
    /// slow or dead UI connection cannot hold up another, and a daemon with no
    /// UI attached is not an error.
    pub events: tokio::sync::broadcast::Sender<Event>,
    pub bridge: RwLock<BridgeStatus>,
    pub accounts: RwLock<Vec<Account>>,
    pub started: Instant,
    pub events_since_start: AtomicU64,
    /// Duplicate suppression. The bridge can deliver the same event twice, and
    /// a duplicated message in a chat is worse than a dropped one, because it
    /// looks like the person said it twice.
    dedup: Mutex<Dedup>,
    /// What is known about each chat's history since the line last came up.
    history: Mutex<History>,
}

#[derive(Default)]
struct History {
    /// Chats whose newest page has been checked against the bridge.
    opened: HashSet<String>,
    /// Chats whose local copy is behind the phone, because a write to it failed. The reconciling
    /// pass re-reads these; without it a failed write was a notice and nothing more.
    needs_refetch: HashSet<String>,
    /// Chats the bridge has nothing older for.
    exhausted: HashSet<String>,
}

impl Daemon {
    pub fn new(config: Config) -> anyhow::Result<Arc<Daemon>> {
        let session = Daemon::session_host(&config)?;
        Daemon::with_session(config, session)
    }

    /// Build a daemon over a session host you supply.
    ///
    /// The product builds its host from the config. This door exists so the
    /// session stream can be tested without a phone or a bridge.
    pub fn with_session(
        config: Config,
        session: std::sync::Arc<dyn joney_session::SessionHost>,
    ) -> anyhow::Result<Arc<Daemon>> {
        let store = Store::open(config.db_path()).map_err(|err| {
            // A store that will not open used to stop the daemon with a sqlite
            // sentence and no way forward. Everything in it came from the phone, so
            // it is a cache: starting over costs a re-download, not the history.
            // The file to move and the fact that moving it is the fix belong in the
            // sentence that stops the client.
            let path = config.db_path();
            anyhow::anyhow!(
                "the local store at {path:?} could not be opened: {err}. It is a cache - every \
                 message in it is still on the phone - so nothing is lost by starting it over: \
                 move {path:?} somewhere else and start joney again, and it will build a fresh \
                 one and fetch what it needs."
            )
        })?;
        // Before anything can send: a pending row whose message was confirmed but never had its
        // pending twin removed renders twice on this start, one of them pending forever.
        // `adopt_message` stops new ones; this clears what is already there.
        match store.sweep_pending() {
            Ok(swept) if swept.duplicates_removed > 0 || swept.unconfirmed > 0 => {
                tracing::warn!(
                    duplicates_removed = swept.duplicates_removed,
                    unconfirmed = swept.unconfirmed,
                    "pending rows swept at startup"
                );
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(error = %err, "the pending rows could not be swept at startup");
            }
        }
        let client = Client::new(config.bridge_config())?;
        let (events, _) = tokio::sync::broadcast::channel(512);
        // An account list that could not be read is not a daemon with no slots: the interface
        // would show "no phone linked" to somebody whose phone is linked.
        let accounts = match store.accounts() {
            Ok(accounts) => accounts,
            Err(err) => {
                tracing::warn!(error = %err, "the account slots could not be read at startup");
                Vec::new()
            }
        };
        let daemon = Arc::new(Daemon {
            config: RwLock::new(config),
            store,
            client: RwLock::new(client),
            session,
            events,
            bridge: RwLock::new(BridgeStatus::default()),
            accounts: RwLock::new(accounts),
            started: Instant::now(),
            events_since_start: AtomicU64::new(0),
            dedup: Mutex::new(Dedup::default()),
            history: Mutex::new(History::default()),
        });
        // A cache a previous run left over its cap shrinks now rather than waiting for the next
        // download: a cap that only applies to files downloaded after the setting was added is not a
        // cap on the disk a person is looking at. `try_current` because a daemon is also built in
        // tests and in a bare context with no runtime, where there is nothing to spawn onto and the
        // sweep will simply happen after the first download.
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let weak = Arc::downgrade(&daemon);
            handle.spawn(async move {
                if let Some(daemon) = weak.upgrade() {
                    crate::cache::prune(&daemon).await;
                }
            });
        }
        Ok(daemon)
    }

    /// Send one event to every attached UI. No receiver is fine.
    pub fn emit(&self, event: Event) {
        self.events_since_start.fetch_add(1, Ordering::Relaxed);
        if matches!(event, Event::MessageNew { .. } | Event::Receipt { .. }) {
            self.bridge
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .last_frame_at = Some(now_ms());
        }
        let _ = self.events.send(event);
    }

    /// Build the session host the config asks for. Called once, at start.
    ///
    /// An unknown host name is an error: falling back to the bridge would leave
    /// someone pairing into the wrong place with no way to tell.
    pub fn session_host(
        config: &Config,
    ) -> anyhow::Result<std::sync::Arc<dyn joney_session::SessionHost>> {
        let section = &config.session;
        match section.host.trim() {
            "bridge" | "" => Ok(std::sync::Arc::new(joney_bridge::host::BridgeHost::new(
                Client::new(config.bridge_config())?,
                // Empty means "the slot the daemon is speaking for": the host asks the bridge for
                // its list when it pairs, because which slot exists is not known until the link has
                // made one (`host.rs`, `pair_start`).
                config.bridge.device_id.clone(),
            ))),
            "sidecar" => {
                let exe = if section.sidecar_exe.trim().is_empty() {
                    std::path::PathBuf::from("joney-sidecar")
                } else {
                    std::path::PathBuf::from(section.sidecar_exe.trim())
                };
                let data = if section.sidecar_data.trim().is_empty() {
                    config
                        .db_path()
                        .parent()
                        .map(|dir| dir.join("session"))
                        .unwrap_or_else(|| std::path::PathBuf::from("session"))
                } else {
                    std::path::PathBuf::from(section.sidecar_data.trim())
                };
                Ok(std::sync::Arc::new(joney_sidecar::host::SidecarHost::new(
                    exe, data,
                )))
            }
            other => anyhow::bail!(
                "unknown session host {other:?}: the config's [session] host must be \"bridge\" or \"sidecar\""
            ),
        }
    }

    pub fn bridge_client(&self) -> Client {
        self.client
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Point the client at another slot. Called when the account changes.
    pub fn set_device(&self, device_id: Option<String>) {
        let mut cfg = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .bridge_config();
        cfg.device_id = device_id.clone();
        match Client::new(cfg) {
            Ok(client) => *self.client.write().unwrap_or_else(|e| e.into_inner()) = client,
            Err(err) => {
                // Keeping the old client is not a neutral fallback: every request
                // from here on goes to the previous slot, which is another account's
                // chats. That is the one thing a client must never quietly do, so it
                // is said rather than dropped.
                tracing::error!(error = %err, device = ?device_id, "the bridge client could not be pointed at this slot and still points at the previous one");
                self.emit(Event::Notice {
                    level: joney_protocol::NoticeLevel::Error,
                    text: format!("could not switch to this device's connection · {err} · joney is still on the previous one"),
                });
            }
        }
    }

    pub fn bridge_status(&self) -> BridgeStatus {
        self.bridge
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_bridge_status(&self, f: impl FnOnce(&mut BridgeStatus)) {
        f(&mut self.bridge.write().unwrap_or_else(|e| e.into_inner()));
    }

    pub fn accounts(&self) -> Vec<Account> {
        self.accounts
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_accounts(&self, accounts: Vec<Account>) {
        for a in &accounts {
            if let Err(err) = self.store.upsert_account(a) {
                // The memory copy is what everything reads, so the daemon keeps
                // working; the disk copy is what the next start reads, so being
                // behind it is worth a line in the log rather than silence.
                tracing::warn!(error = %err, device = %a.device_id, "an account row could not be stored; the next start will not see it");
            }
        }
        *self.accounts.write().unwrap_or_else(|e| e.into_inner()) = accounts;
    }

    pub fn update_account(&self, account: Account) {
        let mut guard = self.accounts.write().unwrap_or_else(|e| e.into_inner());
        match guard.iter_mut().find(|a| a.device_id == account.device_id) {
            Some(slot) => *slot = account.clone(),
            None => guard.push(account.clone()),
        }
        drop(guard);
        if let Err(err) = self.store.upsert_account(&account) {
            tracing::warn!(error = %err, device = %account.device_id, "an account row could not be stored; the next start will not see it");
        }
    }

    /// The slot to speak for: the configured one, else the first logged-in
    /// slot, else the first slot at all.
    pub fn active_device(&self) -> Option<String> {
        let configured = self
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .bridge
            .device_id
            .clone();
        if !configured.is_empty() {
            return Some(configured);
        }
        let accounts = self.accounts();
        accounts
            .iter()
            .find(|a| matches!(a.state, joney_protocol::AccountState::LoggedIn))
            .or_else(|| accounts.first())
            .map(|a| a.device_id.clone())
    }

    /// True the first time this key is seen, false for a duplicate.
    pub fn first_sight(&self, key: String) -> bool {
        self.dedup
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .first_sight(key)
    }

    fn history(&self) -> std::sync::MutexGuard<'_, History> {
        self.history.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True the first time a chat is opened since the line came up.
    pub fn first_open(&self, jid: &str) -> bool {
        self.history().opened.insert(jid.to_string())
    }

    pub fn not_opened(&self, jid: &str) {
        self.history().opened.remove(jid);
    }

    pub fn exhausted(&self, jid: &str) -> bool {
        self.history().exhausted.contains(jid)
    }

    pub fn mark_exhausted(&self, jid: &str, on: bool) {
        let mut history = self.history();
        if on {
            history.exhausted.insert(jid.to_string());
        } else {
            history.exhausted.remove(jid);
        }
    }

    /// A write to this chat's copy failed, so the copy is behind the phone.
    ///
    /// Nothing else would fix it: the row stays wrong until somebody opens the chat, and for a
    /// chat nobody opens that is forever. The reconciling pass in `history` takes this set.
    pub fn mark_refetch(&self, jid: &str) {
        self.history().needs_refetch.insert(jid.to_string());
    }

    /// The chats waiting to be reconciled, which stop waiting now.
    pub fn take_refetch(&self) -> Vec<String> {
        let mut history = self.history();
        history.needs_refetch.drain().collect()
    }

    /// The line was down, so nothing learnt about the bridge's store still holds.
    pub fn forget_history(&self) {
        *self.history() = History::default();
    }

    /// The account the daemon speaks for.
    ///
    /// A configured slot that is not in the list is not an account, and this used to answer
    /// with another one - the first row - which told the interface it was logged in as
    /// somebody else. Every reaction, every "me" on a message and every profile lookup would
    /// then carry the wrong jid, and nothing anywhere said so. `None` says the daemon does not
    /// know, which the interface can show.
    ///
    /// With no slot configured the bridge speaks for the first logged-in one, so the first
    /// row is the right answer there - that is the single-account setup, and it is the common
    /// one.
    pub fn me(&self) -> Option<Account> {
        let device = self.bridge_client().config().device_id.clone();
        let accounts = self.accounts();
        match device {
            None => accounts.first().cloned(),
            Some(wanted) => accounts.iter().find(|a| a.device_id == wanted).cloned(),
        }
    }

    pub fn preview_chars(&self) -> usize {
        self.config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .client
            .preview_chars
    }
}

/// A small LRU of event keys, enough to cover a burst of redelivery without
/// growing without bound.
#[derive(Default)]
struct Dedup {
    order: VecDeque<String>,
    seen: HashSet<String>,
}

impl Dedup {
    const CAP: usize = 1024;

    fn first_sight(&mut self, key: String) -> bool {
        if self.seen.contains(&key) {
            return false;
        }
        self.seen.insert(key.clone());
        self.order.push_back(key);
        while self.order.len() > Self::CAP {
            if let Some(old) = self.order.pop_front() {
                self.seen.remove(&old);
            }
        }
        true
    }
}

/// Unix milliseconds, the wire's only time unit.
pub fn now_ms() -> Timestamp {
    chrono::Utc::now().timestamp_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_session_host_is_the_bridge() {
        let host = Daemon::session_host(&Config::default()).expect("the default builds");
        assert_eq!(host.name(), "bridge");
    }

    #[test]
    fn a_sidecar_config_builds_a_sidecar_host_without_starting_it() {
        let mut config = Config::default();
        config.session.host = "sidecar".into();
        config.session.sidecar_exe = "C:\\nowhere\\joney-sidecar.exe".into();
        let host = Daemon::session_host(&config).expect("the sidecar host builds");
        assert_eq!(host.name(), "sidecar");
        // Nothing is spawned here: a host that started a WhatsApp session just
        // to answer a config question would be a surprise at startup.
    }

    #[test]
    fn an_unknown_session_host_is_an_error_not_a_silent_bridge() {
        let mut config = Config::default();
        config.session.host = "nonsense".into();
        let err = match Daemon::session_host(&config) {
            Ok(_) => panic!("an unknown host must not fall back to the bridge"),
            Err(e) => e,
        };
        assert!(err.to_string().contains("nonsense"), "{err}");
    }

    #[test]
    fn dedup_keeps_recent_keys_and_forgets_old_ones() {
        let mut d = Dedup::default();
        assert!(d.first_sight("a".into()));
        assert!(!d.first_sight("a".into()));
        for i in 0..Dedup::CAP + 10 {
            d.first_sight(format!("k{i}"));
        }
        // the very first key has fallen out of the window by now
        assert!(d.first_sight("a".into()));
    }
}
