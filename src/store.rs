//! Persisted last-sent state of IR ACs. File: `~/.config/ac-bar/state.json` (a map key -> AcState).
use crate::model::{AcState, ErrorCode, ErrorInfo};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct StateStore {
    path: PathBuf,
    map: Mutex<HashMap<String, AcState>>,
}

fn io_err(e: impl std::fmt::Display) -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::Io,
        detail: Some(e.to_string()),
    }
}

impl StateStore {
    pub fn default_path() -> PathBuf {
        // ponytail: fixed ~/.config path, same as config.toml
        dirs::home_dir()
            .unwrap_or_default()
            .join(".config/ac-bar/state.json")
    }

    /// Missing file = empty store; unreadable or corrupt file = `Io` error.
    pub fn load(path: &Path) -> Result<Self, ErrorInfo> {
        let map = match std::fs::read_to_string(path) {
            Ok(s) => serde_json::from_str(&s).map_err(io_err)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HashMap::new(),
            Err(e) => return Err(io_err(e)),
        };
        Ok(Self {
            path: path.to_path_buf(),
            map: Mutex::new(map),
        })
    }

    pub fn get(&self, key: &str) -> Option<AcState> {
        self.map.lock().unwrap().get(key).cloned()
    }

    pub fn put(&self, key: &str, state: &AcState) -> Result<(), ErrorInfo> {
        let mut map = self.map.lock().unwrap();
        map.insert(key.to_string(), state.clone());
        Self::write(&self.path, &map)
    }

    pub fn save(&self) -> Result<(), ErrorInfo> {
        Self::write(&self.path, &self.map.lock().unwrap())
    }

    fn write(path: &Path, map: &HashMap<String, AcState>) -> Result<(), ErrorInfo> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io_err)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(map).map_err(io_err)?).map_err(io_err)?;
        std::fs::rename(&tmp, path).map_err(io_err)
    }
}
