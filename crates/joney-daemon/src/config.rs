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
    /// How much of the media cache to keep, in MiB. Oldest files go first, and a file the store still
    /// points at is never removed. Zero means the default rather than "keep nothing": a setting that
    /// silently deleted every download would be a worse surprise than a cache emptied by hand.
    pub media_cache_mb: u64,
}

/// 512 MiB: a few hundred photos or a handful of videos, which is a cache rather than an archive.
pub const DEFAULT_MEDIA_CACHE_MB: u64 = 512;

impl Default for DaemonSection {
    fn default() -> Self {
        DaemonSection {
            socket: String::new(),
            media_dir: String::new(),
            db: String::new(),
            media_cache_mb: DEFAULT_MEDIA_CACHE_MB,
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
        // A url that will not parse used to become loopback in `bridge_config`, which reads
        // as "the bridge is down" and sends someone looking at the wrong end of the problem.
        // It is refused here instead, naming what the file says and where the file is.
        match url::Url::parse(&cfg.bridge.url) {
            Ok(u) if matches!(u.scheme(), "http" | "https") => {}
            // The value as the file wrote it, not `u.scheme()`: `localhost:3000` parses, with
            // `localhost` as the scheme, so the scheme says `localhost` about a file that says
            // `localhost:3000` - a message that names something the file never said.
            Ok(_) => anyhow::bail!(
                "{}: bridge.url is {:?} - joney speaks http or https to the bridge",
                path.display(),
                cfg.bridge.url
            ),
            Err(e) => anyhow::bail!(
                "{}: bridge.url = {:?} is not a URL ({e}) - it wants something like \
                 http://127.0.0.1:3000",
                path.display(),
                cfg.bridge.url
            ),
        }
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
        // The file holds the bridge's basic-auth pair, so it is asked for 0600 as it is
        // created rather than written and then tightened: the second way leaves a moment
        // when the password is in a file anybody can read, and the old code ignored the
        // error from the tightening as well, so a password file could keep whatever
        // permissions it had and say nothing.
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        std::io::Write::write_all(&mut file, body.as_bytes())?;
        // `mode` only applies to a file that did not exist. One that did keeps its
        // permissions, so they are set again - and this time a failure is returned, because
        // a password file that will not lock down is worth refusing rather than leaving open.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| anyhow::anyhow!("cannot set 0600 on {}: {e}", path.display()))?;
        }
        Ok(())
    }

    /// The bridge client config this file describes.
    pub fn bridge_config(&self) -> BridgeConfig {
        // A config that came through `load_or_create` cannot reach the fallback: it refuses
        // a url that will not parse. A `Config` built by hand - in a test - can, and loopback
        // is the least surprising thing to hand it.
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
    fn a_bridge_url_that_will_not_parse_is_refused_rather_than_becoming_loopback() {
        let path = std::env::temp_dir().join(format!("joney-bad-url-{}.toml", std::process::id()));
        std::fs::write(&path, "[bridge]\nurl = \"localhost:3000\"\n").expect("a config to break");
        let err = Config::load_or_create(&path).expect_err("a url without a scheme is not a url");
        let said = err.to_string();
        assert!(
            said.contains("localhost:3000"),
            "the message names what the file says: {said}"
        );
        assert!(
            said.contains("joney-bad-url"),
            "and where the file is: {said}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_url_with_the_wrong_scheme_is_refused() {
        let path = std::env::temp_dir().join(format!("joney-scheme-{}.toml", std::process::id()));
        std::fs::write(&path, "[bridge]\nurl = \"ftp://127.0.0.1:3000\"\n").expect("a config");
        let err = Config::load_or_create(&path).expect_err("ftp is not how joney talks");
        assert!(err.to_string().contains("ftp"), "{err}");
        let _ = std::fs::remove_file(&path);
    }

    #[cfg(unix)]
    #[test]
    fn the_config_file_is_locked_down_when_it_is_written() {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("joney-perms-{}.toml", std::process::id()));
        Config::default().write(&path).expect("a config file");
        let mode = std::fs::metadata(&path).expect("the file").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the file can hold the bridge password, so it is 0600");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_sections_fall_back() {
        let c: Config = toml::from_str("[bridge]\nurl = \"http://x:1\"\n").unwrap();
        assert_eq!(c.bridge.url, "http://x:1");
        assert_eq!(c.client.preview_chars, 120);
        assert_eq!(c.daemon.db, "");
    }
}
