//! Measures client → relay → client latency through a running server.
//!
//! Two clients in one process: the sender emits an 80-byte frame (≈ Opus at 32 kbit/s)
//! every 20 ms, the receiver timestamps arrivals with the same clock. This measures
//! the network + relay part of mouth-to-ear latency only; audio capture, encoding,
//! jitter buffer and playback are not included.
//!
//! ```sh
//! cargo run --release --example relay_probe -- 127.0.0.1:7443 <fingerprint> [seconds]
//! ```

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use bytes::Bytes;
use teamsay_protocol::voice::{ClientVoice, ServerVoice};
use teamsay_transport::Fingerprint;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        bail!("usage: relay_probe <addr> <fingerprint> [seconds]");
    }
    let addr: SocketAddr = args[0].parse().context("addr")?;
    let pin: Fingerprint = args[1].parse().context("fingerprint")?;
    let seconds: u64 = args
        .get(2)
        .map_or(Ok(10), |s| s.parse())
        .context("seconds")?;
    let frames = (seconds * 50) as u32;

    let ep = teamsay_transport::client_endpoint("0.0.0.0:0".parse()?)?;
    let tx = teamsay_transport::connect(&ep, addr, "localhost", pin).await?;
    let rx = teamsay_transport::connect(&ep, addr, "localhost", pin).await?;
    // Both join the default channel; keep the control streams open while probing.
    let suffix = std::process::id();
    let _tx_control = teamsay_transport::control::hello(
        &tx,
        &format!("probe-tx-{suffix}"),
        &teamsay_transport::auth::ClientKey::ephemeral()?,
    )
    .await?;
    let _rx_control = teamsay_transport::control::hello(
        &rx,
        &format!("probe-rx-{suffix}"),
        &teamsay_transport::auth::ClientKey::ephemeral()?,
    )
    .await?;

    let start = Instant::now();
    let mut sent_at = vec![None::<Instant>; frames as usize];
    let mut recv_at = vec![None::<Instant>; frames as usize];

    let receiver = tokio::spawn(async move {
        let mut out = Vec::new();
        while let Ok(Ok(dg)) =
            tokio::time::timeout(Duration::from_millis(500), rx.read_datagram()).await
        {
            let now = Instant::now();
            if let Ok(v) = ServerVoice::decode(&dg) {
                out.push((v.sequence, now));
            }
        }
        out
    });

    let mut ticker = tokio::time::interval(Duration::from_millis(20));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Burst);
    let payload = [0x5Au8; 80];
    let mut buf = Vec::new();
    for seq in 0..frames {
        ticker.tick().await;
        ClientVoice {
            stream_epoch: 1,
            sequence: seq,
            timestamp: seq * teamsay_protocol::FRAME_SAMPLES,
            payload: &payload,
        }
        .encode(&mut buf);
        sent_at[seq as usize] = Some(Instant::now());
        tx.send_datagram(Bytes::copy_from_slice(&buf))?;
    }

    for (seq, at) in receiver.await? {
        if let Some(slot) = recv_at.get_mut(seq as usize) {
            slot.get_or_insert(at);
        }
    }

    let mut lat: Vec<f64> = sent_at
        .iter()
        .zip(&recv_at)
        .filter_map(|(s, r)| Some(r.as_ref()?.duration_since(*s.as_ref()?).as_secs_f64() * 1e3))
        .collect();
    let received = lat.len();
    lat.sort_by(f64::total_cmp);
    let pct = |p: f64| lat[((lat.len() - 1) as f64 * p).round() as usize];

    println!("server        {addr}");
    println!(
        "duration      {:.1} s, {frames} frames sent",
        start.elapsed().as_secs_f64()
    );
    println!(
        "received      {received} ({:.2}% loss)",
        100.0 * (frames as usize - received) as f64 / frames as f64
    );
    if received > 0 {
        println!(
            "latency ms    p50 {:.3}  p95 {:.3}  p99 {:.3}  max {:.3}",
            pct(0.50),
            pct(0.95),
            pct(0.99),
            lat[lat.len() - 1]
        );
    }
    tx.close(0u32.into(), b"done");
    ep.wait_idle().await;
    Ok(())
}
