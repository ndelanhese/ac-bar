//! Persisted last-sent state of IR ACs. File: `~/.config/ac-bar/state.json` (a map key -> AcState).
use crate::model::{AcState, ErrorCode, ErrorInfo};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct StateStore {
    path: PathBuf,
    map: Mutex<HashMap<String, AcState>>,
}

/// File error -> a fixed detail token (never the OS message, which is prose and may hold paths).
/// Tokens without an `error.detail.*` locale key fall back to the `error.io` text in the UI.
pub fn io_err(e: impl Into<std::io::Error>) -> ErrorInfo {
    let detail = match e.into().kind() {
        std::io::ErrorKind::PermissionDenied => "io_permission_denied",
        _ => "io_failed",
    };
    ErrorInfo {
        code: ErrorCode::Io,
        detail: Some(detail.into()),
    }
}

impl StateStore {
    pub fn default_path() -> PathBuf {
        // ponytail: fixed ~/.config path, same as config.toml
        dirs::home_dir()
            .unwrap_or_default()
            .join(".config/ac-bar/state.json")
    }

    /// Missing file = empty store; unreadable file = `Io` error. A corrupt (or empty) file is
    /// moved aside to `state.json.corrupt` (replacing an older one) and the store starts empty:
    /// it only holds last-sent IR states, and keeping it would block the app forever.
    pub fn load(path: &Path) -> Result<Self, ErrorInfo> {
        let map = match std::fs::read_to_string(path) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_else(|e: serde_json::Error| {
                // Category only: never the content or serde's message (it quotes input).
                eprintln!("ac-bar: state_corrupt code={:?}", e.classify());
                let _ = std::fs::rename(path, path.with_extension("json.corrupt"));
                HashMap::new()
            }),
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
        let bytes = serde_json::to_vec_pretty(map).map_err(io_err)?;
        write_private(path, &bytes).map_err(io_err)
    }
}

/// Atomic write of a small private file: `<path>.tmp` created `0600`, synced, then renamed over
/// `path` (parent directories are created). A crash never leaves a truncated file.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}
