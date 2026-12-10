//! Manual smoke test against the real Tuya cloud (never run in CI).
//!
//! Usage:
//!   TUYA_ACCESS_ID=... TUYA_ACCESS_SECRET=... [TUYA_BASE_URL=https://openapi.tuyaus.com] \
//!     cargo run --example tuya_smoke -- <hub_id> list
//!   ... cargo run --example tuya_smoke -- <hub_id> <remote_id> power on|off
//!   ... cargo run --example tuya_smoke -- <hub_id> <remote_id> temp 24
//! State is written to a throwaway file in the OS temp dir, not ~/.config/ac-bar/state.json.
use ac_bar::drivers::tuya_ir::{list_remotes, TuyaCreds, TuyaIrDriver};
use ac_bar::model::Command;
use ac_bar::store::StateStore;
use std::sync::Arc;

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("missing env {k}"));
    let creds = TuyaCreds {
        access_id: env("TUYA_ACCESS_ID"),
        access_secret: env("TUYA_ACCESS_SECRET"),
        base_url: std::env::var("TUYA_BASE_URL")
            .unwrap_or_else(|_| "https://openapi.tuyaus.com".into()),
    };
    match a.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [hub, "list"] => println!("{:#?}", list_remotes(&creds, hub).await),
        [hub, remote, what, val] => {
            let cmd = match (what, val) {
                ("power", v) => Command::SetPower(v == "on"),
                ("temp", v) => Command::SetTemp(v.parse().expect("temp number")),
                _ => panic!("supported: power on|off, temp N"),
            };
            let store = Arc::new(
                StateStore::load(&std::env::temp_dir().join("ac-bar-smoke-state.json")).unwrap(),
            );
            let d = TuyaIrDriver::new(creds, hub.into(), remote.into(), store);
            println!("{:#?}", d.send(cmd).await);
        }
        _ => eprintln!(
            "usage: tuya_smoke <hub_id> list | <hub_id> <remote_id> power on|off | temp N"
        ),
    }
}
