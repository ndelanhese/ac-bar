//! Driver dispatch.
pub mod midea;
pub mod tuya_ir;

use crate::model::{AcState, Command, ErrorInfo};
use midea::MideaDriver;
use tuya_ir::TuyaIrDriver;

pub enum Driver {
    Midea(MideaDriver),
    TuyaIr(TuyaIrDriver),
}

impl Driver {
    pub async fn get(&self) -> Result<AcState, ErrorInfo> {
        match self {
            Driver::Midea(d) => d.get().await,
            Driver::TuyaIr(d) => d.get().await,
        }
    }

    pub async fn send(&self, cmd: Command) -> Result<AcState, ErrorInfo> {
        match self {
            Driver::Midea(d) => d.send(cmd).await,
            Driver::TuyaIr(d) => d.send(cmd).await,
        }
    }
}
