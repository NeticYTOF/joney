//! Where joney keeps its files, and what it reads on start.
//!
//! One TOML file, written with comments the first time the daemon runs, so a
//! person can find the bridge address without reading source. Secrets are the
//! bridge's own basic-auth pair; they live here because the bridge is usually on
//! loopback and the file is created `0600` on Unix.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use joney_bridge::BridgeConfig;

/// The whole config file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub bridge: BridgeSection,
    pub daemon: DaemonSection,
    pub client: ClientSection,
    pub session: SessionSection,
}

/// Who holds the WhatsApp session.
///
/// `bridge` is the GOWA HTTP bridge; `sidecar` is the Go process over whatsmeow.
/// Anything else is an error at start rather than a silent fall back to the
/// bridge, because a client quietly talking to the wrong host is worse than one
/// that will not start.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionSection {
    pub host: String,
    /// The sidecar executable. Empty means `joney-sidecar` on PATH.
    pub sidecar_exe: String,
    /// Where the sidecar keeps its session store. Empty means `<data dir>/session`.
    pub sidecar_data: String,
}

impl Default for SessionSection {
    fn default() -> Self {
        SessionSection {
            host: "bridge".into(),
            sidecar_exe: String::new(),
            sidecar_data: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BridgeSection {
    /// Where GOWA listens. `http://127.0.0.1:3000` is its default.
    pub url: String,
    /// Basic auth, when the bridge was started with `APP_BASIC_AUTH`.
    pub username: String,
    pub password: String,
    /// Which device slot to speak for. Empty means "the first logged-in slot",
    /// which is what a single-account setup wants and never has to think about.
    pub device_id: String,
    pub timeout_secs: u64,
}

impl Default for BridgeSection {
    fn default() -> Self {
        BridgeSection {
            url: "http://127.0.0.1:3000".into(),
            username: String::new(),
            password: String::new(),
            device_id: String::new(),
            timeout_secs: 20,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonSection {
    /// Empty means the per-OS default: a named pipe on Windows, a Unix socket
    /// under `$XDG_RUNTIME_DIR` or the config dir elsewhere.
    pub socket: String,
    /// Where downloaded media lands. Empty means `<data dir>/media`.
    pub media_dir: String,
    /// The sqlite file. Empty means `<data dir>/joney.sqlite3`.
    pub db: String,
}

impl Default for DaemonSection {
    fn default() -> Self {
        DaemonSection {
            socket: String::new(),
            media_dir: String::new(),
            db: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ClientSection {
    /// Mark the account online. Off by default: an available device stops the
    /// phone receiving push notifications, which is a surprising thing to do to
    /// someone's phone without asking.
    pub presence: bool,
    /// How many characters of a preview the daemon keeps.
    pub preview_chars: usize,
    /// How many chats one `GET /chats` page asks for.
    pub chats_page: u32,
}

impl Default for ClientSection {
    fn default() -> Self {
        ClientSection {
            presence: false,
            preview_chars: 120,
            chats_page: 200,
        }
    }
}

impl Config {
    /// Read the config, writing a commented default the first time.
    ///
    /// A malformed file is an error rather than a silent fallback: running with
    /// defaults because a `url` line was mistyped would look like "the bridge is
    /// down", and that is the wrong thing to tell someone.
    pub fn load_or_create(path: &Path) -> anyhow::Result<Config> {
        if !path.exists() {
            let cfg = Config::default();
            cfg.write(path)?;
            return Ok(cfg);
        }
        let raw = std::fs::read_to_string(path)?;
        let cfg: Config = toml::from_str(&raw)?;
        Ok(cfg)
    }

    /// Write the config, creating its directory and locking the file down.
    pub fn write(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let body = format!(
            "# joney's config. The bridge is go-whatsapp-web-multidevice.\n\
             # Run `joney doctor` to check that the address below answers.\n\n\
             {}\n",
            toml::to_string_pretty(self)?
        );
        std::fs::write(path, body)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// The bridge client config this file describes.
    pub fn bridge_config(&self) -> BridgeConfig {
        let url = url::Url::parse(&self.bridge.url)
            .unwrap_or_else(|_| url::Url::parse("http://127.0.0.1:3000").expect("static"));
        BridgeConfig {
            base_url: url,
            username: (!self.bridge.username.is_empty()).then(|| self.bridge.username.clone()),
            password: (!self.bridge.password.is_empty()).then(|| self.bridge.password.clone()),
            device_id: (!self.bridge.device_id.is_empty()).then(|| self.bridge.device_id.clone()),
            timeout: Duration::from_secs(self.bridge.timeout_secs.max(1)),
        }
    }

    /// The sqlite file, honouring `JONEY_HOME` for tests and checkouts.
    pub fn db_path(&self) -> PathBuf {
        if !self.daemon.db.is_empty() {
            return PathBuf::from(&self.daemon.db);
        }
        home().join("joney.sqlite3")
    }

    /// Where media lands.
    pub fn media_dir(&self) -> PathBuf {
        if !self.daemon.media_dir.is_empty() {
            return PathBuf::from(&self.daemon.media_dir);
        }
        home().join("media")
    }

    /// The socket the UI connects to.
    pub fn socket_path(&self) -> String {
        if !self.daemon.socket.is_empty() {
            return self.daemon.socket.clone();
        }
        default_socket()
    }
}

/// The directory everything lives in: `JONEY_HOME` if set, else the platform's
/// data dir for joney.
pub fn home() -> PathBuf {
    if let Ok(dir) = std::env::var("JONEY_HOME")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir.trim());
    }
    data_dir().join("joney")
}

/// The log file: beside the config, the store and the media.
///
/// The daemon the UI starts has no terminal to write to, so this file is the only place
/// it can say anything at all. `joney doctor` prints its last lines.
pub fn log_path() -> PathBuf {
    home().join("joney.log")
}

fn data_dir() -> PathBuf {
    dirs::data_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Where the config file lives.
pub fn config_path() -> PathBuf {
    if let Ok(dir) = std::env::var("JONEY_HOME")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir.trim()).join("config.toml");
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("joney")
        .join("config.toml")
}

/// The platform's default socket.
///
/// Windows has no Unix sockets in the usual sense, so the daemon listens on a
/// named pipe; everywhere else it is a file under the runtime dir. Both are
/// per-user, which is the point: another user on the machine must not be able to
/// talk to your WhatsApp account through joney.
pub fn default_socket() -> String {
    #[cfg(windows)]
    {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "default".into());
        format!(r"\\.\pipe\joney-{user}")
    }
    #[cfg(not(windows))]
    {
        if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR")
            && !runtime.is_empty()
        {
            return format!("{runtime}/joney.sock");
        }
        home().join("joney.sock").to_string_lossy().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_usable() {
        let c = Config::default();
        assert_eq!(c.bridge.url, "http://127.0.0.1:3000");
        assert!(!c.client.presence, "presence must be off unless asked for");
        let b = c.bridge_config();
        assert!(b.username.is_none());
        assert!(b.device_id.is_none());
    }

    #[test]
    fn round_trips_through_toml() {
        let mut c = Config::default();
        c.bridge.url = "http://10.0.0.2:3001".into();
        c.bridge.password = "hunter2".into();
        let s = toml::to_string(&c).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(back.bridge.url, "http://10.0.0.2:3001");
        assert_eq!(back.bridge_config().password.as_deref(), Some("hunter2"));
    }

    #[test]
    fn missing_sections_fall_back() {
        let c: Config = toml::from_str("[bridge]\nurl = \"http://x:1\"\n").unwrap();
        assert_eq!(c.bridge.url, "http://x:1");
        assert_eq!(c.client.preview_chars, 120);
        assert_eq!(c.daemon.db, "");
    }
}
