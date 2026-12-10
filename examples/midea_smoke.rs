//! Manual smoke test against the real Midea unit on the LAN (never run in CI).
//!
//! Token (64 bytes) and key (32 bytes) are hex, as printed by `msmart-ng discover --auto`.
//! Usage:
//!   MIDEA_HOST=192.168.1.50 MIDEA_DEVICE_ID=123456789012345 MIDEA_TOKEN=<hex> MIDEA_KEY=<hex> \
//!     cargo run --example midea_smoke -- get
//!   ... cargo run --example midea_smoke -- set power on|off
//!   ... cargo run --example midea_smoke -- set temp 24
//!   ... cargo run --example midea_smoke -- set mode cool|heat|dry|fan|auto
//!   ... cargo run --example midea_smoke -- set fan auto|low|mid|high
//! Expect `Err(ErrorInfo { code: Unreachable, .. })` (not a hang or panic) while the phone app holds the
//! unit's single local connection.
use ac_bar::drivers::midea::MideaDriver;
use ac_bar::model::Command;

fn env(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("missing env {k}"))
}

fn hex_arr<const N: usize>(k: &str) -> [u8; N] {
    hex::decode(env(k))
        .ok()
        .and_then(|v| v.try_into().ok())
        .unwrap_or_else(|| panic!("{k} must be {N} bytes of hex"))
}

fn parse<T: serde::de::DeserializeOwned>(v: &str) -> T {
    serde_json::from_value(serde_json::Value::String(v.into())).expect("unknown value")
}

#[tokio::main]
async fn main() {
    let d = MideaDriver::new(
        env("MIDEA_HOST").parse().expect("MIDEA_HOST ip"),
        env("MIDEA_DEVICE_ID")
            .parse()
            .expect("MIDEA_DEVICE_ID number"),
        hex_arr("MIDEA_TOKEN"),
        hex_arr("MIDEA_KEY"),
    );
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["get"] => println!("{:#?}", d.get().await),
        ["set", what, v] => {
            let cmd = match what {
                "power" => Command::SetPower(v == "on"),
                "temp" => Command::SetTemp(v.parse().expect("temp number")),
                "mode" => Command::SetMode(parse(v)),
                "fan" => Command::SetFan(parse(v)),
                _ => panic!("supported: power, temp, mode, fan"),
            };
            println!("{:#?}", d.send(cmd).await);
        }
        _ => eprintln!("usage: midea_smoke get | set <power|temp|mode|fan> <value>"),
    }
}
