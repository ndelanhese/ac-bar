//! Small app preferences, `~/.config/ac-bar/prefs.json` (next to `state.json`). Not settings
//! (`config.toml`) and never secrets. Written `0600`, atomically; a corrupt file is moved aside
//! to `prefs.json.corrupt` and defaults are used, like the state store.
use crate::model::{ErrorCode, ErrorInfo};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// The welcome screens were finished or skipped once.
    pub onboarding_done: bool,
}

fn io_err(e: impl std::fmt::Display) -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::Io,
        detail: Some(e.to_string()),
    }
}

impl Prefs {
    pub fn default_path() -> PathBuf {
        crate::store::StateStore::default_path().with_file_name("prefs.json")
    }

    /// Missing file = defaults; unreadable = `Io`; corrupt = quarantined + defaults.
    pub fn load(path: &Path) -> Result<Self, ErrorInfo> {
        match std::fs::read_to_string(path) {
            Ok(s) => Ok(
                serde_json::from_str(&s).unwrap_or_else(|e: serde_json::Error| {
                    // Category only, never the content.
                    eprintln!("ac-bar: prefs_corrupt code={:?}", e.classify());
                    let _ = std::fs::rename(path, path.with_extension("json.corrupt"));
                    Prefs::default()
                }),
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Prefs::default()),
            Err(e) => Err(io_err(e)),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), ErrorInfo> {
        let bytes = serde_json::to_vec_pretty(self).map_err(io_err)?;
        crate::store::write_private(path, &bytes).map_err(io_err)
    }
}
