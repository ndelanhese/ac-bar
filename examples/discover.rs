//! Manual Midea discovery check on the real LAN (never run in CI). Broadcasts the discovery
//! datagram only: no TCP connection, no cloud, no secret.
//! Usage: `cargo run --example discover` (redacted output) or `... -- --show` (prints IPs and ids;
//! never paste that output into an issue or commit).
fn main() {
    let show = std::env::args().any(|a| a == "--show");
    let targets = ac_bar::discovery::targets(&ac_bar::net::list_interfaces());
    println!("interfaces: {}", targets.len());
    match ac_bar::discovery::scan_lan(ac_bar::discovery::WINDOW) {
        Ok(found) => {
            println!("found: {}", found.len());
            for d in found {
                if show {
                    println!(
                        "  v{} host={} port={} id={} type={:?}",
                        d.version, d.host, d.port, d.device_id, d.device_type
                    );
                } else {
                    println!("  v{} port={} type={:?}", d.version, d.port, d.device_type);
                }
            }
        }
        Err(e) => println!("error: {e}"),
    }
}
