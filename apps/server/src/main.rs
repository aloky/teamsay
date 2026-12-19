//! Team Say server. P0 skeleton: the QUIC relay lands with the transport spike.

fn main() {
    println!(
        "teamsay-server {} (protocol {})",
        env!("CARGO_PKG_VERSION"),
        String::from_utf8_lossy(teamsay_protocol::ALPN)
    );
}
