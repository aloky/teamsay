//! Voice path latency with virtual audio devices.
//!
//! A virtual microphone feeds a pulse train into the real encoder thread in 10 ms
//! blocks at real-time pace, like a sound card callback. One connection sends, a
//! second user in the same channel receives; its real playout thread (jitter buffer,
//! Opus decode/FEC/PLC, mixer) feeds a virtual speaker that drains 10 ms blocks at
//! real-time pace and detects the pulses. Both ends share one clock, so each pulse
//! gives one mouth-to-ear time.
//!
//! Measured: 10 ms input block + encoder (frame, Opus) + network + server + jitter
//! buffer + playout queue. Not measured: what real devices add inside the driver,
//! the device buffers beyond one block, DAC/ADC and air (see the acoustic `latency`
//! command for those).

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::Context;
use teamsay_audio::{FRAME, SAMPLE_RATE};
use teamsay_session::net;
use teamsay_session::pipeline::{self, Activity, EncoderConfig, Gate, PlayoutControl, Sink, Stats};
use teamsay_transport::Fingerprint;

use crate::impair::{self, Impairment};
use crate::latency;

const RATE: u64 = SAMPLE_RATE as u64;
/// One device callback: 10 ms.
const BLOCK: usize = 480;
/// One pulse every 500 ms; latencies above this would be matched to the wrong pulse.
const PERIOD: u64 = RATE / 2;
/// Pulses in the first seconds are skipped while the jitter buffer settles.
const WARMUP: Duration = Duration::from_secs(2);
/// No second detection within this time after one.
const REFRACTORY: u64 = RATE / 10;
const THRESHOLD: f32 = 0.25;

pub struct BenchArgs {
    pub seconds: u64,
    pub jitter_frames: usize,
    pub bitrate: i32,
    pub impairment: Impairment,
}

/// 5 ms, 2 kHz tone burst with a Hann envelope.
fn pulse() -> Vec<f32> {
    let n = 240;
    (0..n)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            let env = 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (n - 1) as f32).cos();
            0.8 * env * (2.0 * std::f32::consts::PI * 2000.0 * t).sin()
        })
        .collect()
}

/// Sample index inside the pulse where the detector fires on the clean signal, so
/// the envelope rise is not counted as latency.
fn onset(pulse: &[f32]) -> u64 {
    pulse.iter().position(|s| s.abs() > THRESHOLD).unwrap_or(0) as u64
}

pub async fn run(server: SocketAddr, pin: Fingerprint, args: BenchArgs) -> anyhow::Result<()> {
    let target = if args.impairment.is_none() {
        server
    } else {
        let seed = u64::from(std::process::id()) ^ 0x9E37_79B9_7F4A_7C15;
        impair::start(server, args.impairment, seed)?
    };
    let nick = format!("bench-{}", std::process::id());
    let connect = |nick: String| async move {
        // One endpoint (UDP socket) each, as two separate machines would have.
        let ep = teamsay_transport::client_endpoint("0.0.0.0:0".parse()?)?;
        let conn = teamsay_transport::connect(&ep, target, "teamsay", pin)
            .await
            .with_context(|| format!("cannot connect to {target}"))?;
        let key = teamsay_transport::auth::ClientKey::ephemeral()?;
        let (send, recv, welcome) = teamsay_transport::control::hello(&conn, &nick, &key)
            .await
            .with_context(|| format!("server refused {nick:?}"))?;
        anyhow::Ok((ep, conn, (send, recv), welcome))
    };
    let (_ep_tx, tx, _ctl_tx, welcome) = connect(nick.clone()).await?;
    let (_ep_rx, rx, _ctl_rx, _) = connect(format!("{nick}-ear")).await?;
    let imp = args.impairment;
    println!(
        "bench on {} ({server}){}: {} s, jitter buffer {} frames, {} bit/s",
        welcome.server_name,
        if imp.is_none() {
            String::new()
        } else {
            format!(
                " via proxy: +{} ms (+0..{} ms) per hop, loss {:.1} %",
                imp.delay.as_millis(),
                imp.jitter.as_millis(),
                imp.loss * 100.0
            )
        },
        args.seconds,
        args.jitter_frames,
        args.bitrate
    );

    let stop = Arc::new(AtomicBool::new(false));
    let stats = Arc::new(Stats::default());
    let gate = Arc::new(Gate::default());
    gate.open.store(true, Ordering::Relaxed);

    let (mic_tx, mic_rx) = rtrb::RingBuffer::<f32>::new(FRAME * 8);
    let (spk_tx, spk_rx) = rtrb::RingBuffer::<f32>::new(FRAME * 4);
    let (in_tx, in_rx) = std::sync::mpsc::sync_channel(256);
    let (out_tx, out_rx) = tokio::sync::mpsc::channel(64);

    let playout = pipeline::spawn_playout(
        pipeline::Output {
            samples: spk_tx,
            device_rate: SAMPLE_RATE,
            device: Arc::default(),
            copy: None,
        },
        in_rx,
        args.jitter_frames,
        Arc::clone(&stats),
        Arc::clone(&stop),
        Arc::new(PlayoutControl::default()),
        Arc::new(Activity::default()),
    );
    let encoder = pipeline::spawn_encoder(
        mic_rx,
        EncoderConfig {
            device_rate: SAMPLE_RATE,
            bitrate: args.bitrate,
            played: None,
        },
        gate,
        Sink::Net(out_tx),
        Arc::clone(&stats),
        Arc::clone(&stop),
        None,
    )?;
    let net_task = tokio::spawn(net::run(
        tx.clone(),
        rx.clone(),
        out_rx,
        in_tx,
        Arc::clone(&stats),
    ));

    let t0 = Instant::now() + Duration::from_millis(50);
    let underruns = Arc::new(AtomicU64::new(0));
    let (ear_tx, ear_rx) = mpsc::channel::<Instant>();
    let mic = virtual_mic(mic_tx, t0, Arc::clone(&stop));
    let spk = virtual_speaker(spk_rx, ear_tx, Arc::clone(&underruns), Arc::clone(&stop));

    let total = WARMUP + Duration::from_secs(args.seconds);
    tokio::select! {
        _ = tokio::time::sleep_until((t0 + total).into()) => {}
        r = tokio::signal::ctrl_c() => r?,
    }
    let ended = Instant::now();
    stop.store(true, Ordering::Relaxed);
    let _ = mic.join();
    let _ = spk.join();
    let _ = encoder.join();
    let _ = playout.join();
    net_task.abort();
    let rtt = (tx.rtt(), rx.rtt());
    tx.close(0u32.into(), b"bye");
    rx.close(0u32.into(), b"bye");

    // Match each detection to the pulse before it.
    let on = onset(&pulse());
    let mut latencies = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let warm = RATE * WARMUP.as_millis() as u64 / 1000;
    for ear in ear_rx.try_iter() {
        let Some(at) = ear.checked_duration_since(t0) else {
            continue;
        };
        let ear_s = at.as_nanos() as u64 * RATE / 1_000_000_000;
        let Some(rel) = ear_s.checked_sub(on) else {
            continue;
        };
        let p = rel / PERIOD;
        if p * PERIOD < warm || !seen.insert(p) {
            continue;
        }
        latencies.push((rel - p * PERIOD) as f64 * 1000.0 / RATE as f64);
    }
    // Pulses that had time to arrive: sent after warm-up, at least one period before the end.
    let end_s = ended.saturating_duration_since(t0).as_millis() as u64 * RATE / 1000;
    let expected = (warm.div_ceil(PERIOD)..)
        .take_while(|p| (p + 1) * PERIOD <= end_s)
        .count();

    let r = |a: &AtomicU64| a.load(Ordering::Relaxed);
    match latencies.as_slice() {
        [] => println!("no pulse arrived"),
        v => {
            let (min, p50, p95, max) = latency::summary(v).expect("non-empty");
            println!(
                "latency over {} of {expected} pulses: min {min:.1}  p50 {p50:.1}  p95 {p95:.1}  max {max:.1} ms",
                v.len()
            );
        }
    }
    println!(
        "frames sent {} received {} | fec {} plc {} late {} dropped {} | speaker underruns {} | QUIC RTT {:.1} / {:.1} ms",
        r(&stats.sent),
        r(&stats.received),
        r(&stats.fec),
        r(&stats.plc),
        r(&stats.late),
        r(&stats.incoming_dropped),
        r(&underruns),
        rtt.0.as_secs_f64() * 1000.0,
        rtt.1.as_secs_f64() * 1000.0,
    );
    Ok(())
}

/// Writes 10 ms blocks at real-time pace; sample `n` is "spoken" at `t0 + n / 48 kHz`
/// and becomes available when its block is complete, like a capture callback.
fn virtual_mic(
    mut ring: rtrb::Producer<f32>,
    t0: Instant,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let pulse = pulse();
        let mut block = [0.0f32; BLOCK];
        let mut k: u64 = 0;
        while !stop.load(Ordering::Relaxed) {
            let due = t0 + Duration::from_micros((k + 1) * 10_000);
            sleep_until(due);
            for (i, s) in block.iter_mut().enumerate() {
                let n = k * BLOCK as u64 + i as u64;
                *s = pulse.get((n % PERIOD) as usize).copied().unwrap_or(0.0);
            }
            if let Ok(mut chunk) = ring.write_chunk(BLOCK) {
                let (a, b) = chunk.as_mut_slices();
                a.copy_from_slice(&block[..a.len()]);
                b.copy_from_slice(&block[a.len()..]);
                chunk.commit_all();
            }
            k += 1;
        }
    })
}

/// Reads 10 ms blocks at real-time pace; sample `j` of a block read at `t` is "heard"
/// at `t + j / 48 kHz`. Reports the time of each detected pulse.
fn virtual_speaker(
    mut ring: rtrb::Consumer<f32>,
    ears: mpsc::Sender<Instant>,
    underruns: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let start = Instant::now();
        let mut k: u64 = 0;
        let mut quiet_until: Option<Instant> = None;
        while !stop.load(Ordering::Relaxed) {
            let due = start + Duration::from_micros(k * 10_000);
            sleep_until(due);
            k += 1;
            let n = ring.slots().min(BLOCK);
            if n < BLOCK {
                underruns.fetch_add(1, Ordering::Relaxed);
            }
            let Ok(chunk) = ring.read_chunk(n) else {
                continue;
            };
            let (a, b) = chunk.as_slices();
            for (j, s) in a.iter().chain(b).enumerate() {
                let at = due + Duration::from_nanos(j as u64 * 1_000_000_000 / RATE);
                if s.abs() > THRESHOLD && quiet_until.is_none_or(|q| at >= q) {
                    let _ = ears.send(at);
                    quiet_until =
                        Some(at + Duration::from_nanos(REFRACTORY * 1_000_000_000 / RATE));
                }
            }
            chunk.commit_all();
        }
    })
}

/// Sleeps coarsely, then spins the last stretch: Windows timers are ~1–15 ms coarse.
fn sleep_until(due: Instant) {
    loop {
        let now = Instant::now();
        if now >= due {
            return;
        }
        let left = due - now;
        if left > Duration::from_millis(2) {
            std::thread::sleep(left - Duration::from_millis(2));
        } else {
            std::thread::yield_now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulse_onset_is_inside_the_rise() {
        let p = pulse();
        let on = onset(&p);
        assert!(on > 0 && on < 120, "{on}");
        assert!(p.iter().take(on as usize).all(|s| s.abs() <= THRESHOLD));
    }
}
