//! Config loader. File: `~/.config/ac-bar/config.toml`. Never holds secrets.
use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Config {
    #[serde(rename = "ac", default)]
    pub acs: Vec<AcConfig>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AcConfig {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    Midea { host: String, device_id: u64 },
    TuyaIr { hub_id: String, remote_id: String },
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config_io")]
    Io(#[from] std::io::Error),
    #[error("config_parse")]
    Parse(#[from] toml::de::Error),
    #[error("config_duplicate_id")]
    DuplicateId(String),
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let cfg: Config = toml::from_str(&std::fs::read_to_string(path)?)?;
        let mut seen = HashSet::new();
        for ac in &cfg.acs {
            if !seen.insert(ac.id.as_str()) {
                return Err(ConfigError::DuplicateId(ac.id.clone()));
            }
        }
        Ok(cfg)
    }

    pub fn default_path() -> PathBuf {
        // ponytail: fixed ~/.config path (not dirs::config_dir, which is ~/Library/... on macOS)
        dirs::home_dir()
            .unwrap_or_default()
            .join(".config/ac-bar/config.toml")
    }
}
