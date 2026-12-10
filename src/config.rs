//! Config loader. File: `~/.config/ac-bar/config.toml`. Never holds secrets.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DEFAULT_TUYA_BASE_URL: &str = "https://openapi.tuyaus.com";

/// Official Tuya OpenAPI data centers (id, endpoint), from Tuya's "Request structure"
/// docs: https://developer.tuya.com/en/docs/iot/api-request?id=Ka4a8uuo1j4t4
/// The id is the locale key suffix `setup.region.<id>`.
pub const TUYA_REGIONS: &[(&str, &str)] = &[
    ("us_west", "https://openapi.tuyaus.com"),
    ("us_east", "https://openapi-ueaz.tuyaus.com"),
    ("eu_central", "https://openapi.tuyaeu.com"),
    ("eu_west", "https://openapi-weaz.tuyaeu.com"),
    ("china", "https://openapi.tuyacn.com"),
    ("india", "https://openapi.tuyain.com"),
    ("singapore", "https://openapi-sg.iotbing.com"),
];

#[derive(Debug, Clone, PartialEq, Default, Deserialize, Serialize)]
pub struct Config {
    #[serde(default)]
    pub tuya: TuyaSettings,
    #[serde(rename = "ac", default)]
    pub acs: Vec<AcConfig>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct TuyaSettings {
    /// Data center endpoint; must match the region of the linked Smart Life account.
    #[serde(default = "default_base_url")]
    pub base_url: String,
}

fn default_base_url() -> String {
    DEFAULT_TUYA_BASE_URL.into()
}

impl Default for TuyaSettings {
    fn default() -> Self {
        Self {
            base_url: default_base_url(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct AcConfig {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    Midea { host: String, device_id: u64 },
    TuyaIr { hub_id: String, remote_id: String },
}

/// `Display` is a machine-readable code only. Paths are kept for diagnostics (they hold no
/// secrets); the toml error is not shown to the UI.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config_io")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("config_parse")]
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
    #[error("config_duplicate_id")]
    DuplicateId(String),
    #[error("config_empty_id")]
    EmptyId,
    #[error("config_no_home")]
    NoHome,
    #[error("config_invalid_tuya_id")]
    InvalidTuyaId,
    #[error("config_insecure_base_url")]
    InsecureBaseUrl,
}

impl ConfigError {
    pub fn is_not_found(&self) -> bool {
        matches!(self, ConfigError::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound)
    }
}

/// Tuya ids go into URL paths: 1 to 64 ASCII alphanumerics, `_` or `-` (setup uses it too).
pub fn is_valid_tuya_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let io = |source| ConfigError::Io {
            path: path.into(),
            source,
        };
        let text = std::fs::read_to_string(path).map_err(io)?;
        let cfg: Config = toml::from_str(&text).map_err(|source| ConfigError::Parse {
            path: path.into(),
            source,
        })?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Also checks what a hand edit could break: Tuya ids and an `https://` data center.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let url = &self.tuya.base_url;
        if !url.starts_with("https://") || url.len() <= "https://".len() {
            return Err(ConfigError::InsecureBaseUrl);
        }
        let mut seen = HashSet::new();
        for ac in &self.acs {
            if ac.id.trim().is_empty() {
                return Err(ConfigError::EmptyId);
            }
            if !seen.insert(ac.id.as_str()) {
                return Err(ConfigError::DuplicateId(ac.id.clone()));
            }
            if let Kind::TuyaIr { hub_id, remote_id } = &ac.kind {
                if !is_valid_tuya_id(hub_id) || !is_valid_tuya_id(remote_id) {
                    return Err(ConfigError::InvalidTuyaId);
                }
            }
        }
        Ok(())
    }

    /// Atomic write: temp file in the same dir (0600), fsync, rename over the target.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let io = |source| ConfigError::Io {
            path: path.into(),
            source,
        };
        self.validate()?;
        let text = toml::to_string(self)
            .map_err(|e| io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(io)?;
        let tmp = path.with_extension("toml.tmp");
        let write = || -> std::io::Result<()> {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
            std::fs::rename(&tmp, path)
        };
        write().map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            io(e)
        })
    }

    /// `~/.config/ac-bar/config.toml`; an error (never a relative path) without a home dir.
    pub fn default_path() -> Result<PathBuf, ConfigError> {
        Self::path_in(dirs::home_dir().as_deref())
    }

    pub fn path_in(home: Option<&Path>) -> Result<PathBuf, ConfigError> {
        // ponytail: fixed ~/.config path (not dirs::config_dir, which is ~/Library/... on macOS)
        home.map(|h| h.join(".config/ac-bar/config.toml"))
            .ok_or(ConfigError::NoHome)
    }
}
