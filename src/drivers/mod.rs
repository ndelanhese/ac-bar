//! Driver dispatch. Task 4 adds the `Midea` variant.
pub mod tuya_ir;

use crate::model::{AcState, Command, ErrorInfo};
use tuya_ir::TuyaIrDriver;

pub enum Driver {
    TuyaIr(TuyaIrDriver),
}

impl Driver {
    pub async fn get(&self) -> Result<AcState, ErrorInfo> {
        match self {
            Driver::TuyaIr(d) => d.get().await,
        }
    }

    pub async fn send(&self, cmd: Command) -> Result<AcState, ErrorInfo> {
        match self {
            Driver::TuyaIr(d) => d.send(cmd).await,
        }
    }
}
