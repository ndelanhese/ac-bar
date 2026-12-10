//! AC state and commands; serde shapes are the IPC wire format.
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Cool,
    Heat,
    Dry,
    Fan,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FanSpeed {
    Auto,
    Low,
    Mid,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Live,
    LastSent { at_unix: i64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AcState {
    pub power: bool,
    pub temp_c: u8,
    pub mode: Mode,
    pub fan: FanSpeed,
    pub source: Source,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    SetPower(bool),
    SetTemp(u8),
    SetMode(Mode),
    SetFan(FanSpeed),
}

pub const MIN_TEMP_C: u8 = 16;
pub const MAX_TEMP_C: u8 = 30;

impl AcState {
    pub fn default_off() -> Self {
        Self {
            power: false,
            temp_c: 24,
            mode: Mode::Cool,
            fan: FanSpeed::Auto,
            source: Source::LastSent { at_unix: 0 },
        }
    }

    pub fn apply(&self, cmd: &Command) -> Self {
        let mut s = self.clone();
        match *cmd {
            Command::SetPower(p) => s.power = p,
            Command::SetTemp(t) => s.temp_c = t.clamp(MIN_TEMP_C, MAX_TEMP_C),
            Command::SetMode(m) => s.mode = m,
            Command::SetFan(f) => s.fan = f,
        }
        s
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Unreachable,
    Auth,
    Remote,
    SetupNeeded,
    Io,
    /// Input rejected by validation (setup form); `detail` names the problem.
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ErrorInfo {
    pub code: ErrorCode,
    pub detail: Option<String>,
}

impl fmt::Display for ErrorInfo {
    // Machine-readable only (no prose): "code" or "code: detail".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = match self.code {
            ErrorCode::Unreachable => "unreachable",
            ErrorCode::Auth => "auth",
            ErrorCode::Remote => "remote",
            ErrorCode::SetupNeeded => "setup_needed",
            ErrorCode::Io => "io",
            ErrorCode::Invalid => "invalid",
        };
        match &self.detail {
            Some(d) => write!(f, "{code}: {d}"),
            None => f.write_str(code),
        }
    }
}

impl std::error::Error for ErrorInfo {}
