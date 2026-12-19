//! Team Say P0 console voice client.
//!
//! ```text
//! teamsay-spike devices
//! teamsay-spike local   [--open | --ptt KEY]          # mic → Opus → jitter → speakers
//! teamsay-spike connect ADDR FINGERPRINT [--open | --ptt KEY]
//! ```

mod net;
mod pipeline;
mod ptt;

use std::io::Write;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Context;
use clap::{Args, Parser, Subcommand};
use teamsay_audio::{FRAME, SAMPLE_RATE, capture, codec, devices, playback};
use teamsay_transport::Fingerprint;

use crate::pipeline::{EncoderConfig, Sink, Stats};
use crate::ptt::PttKey;

#[derive(Parser)]
#[command(name = "teamsay-spike", version, about = "Team Say P0 voice client")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List audio devices.
    Devices,
    /// Hear yourself through the full codec and jitter path, without a server.
    Local(AudioArgs),
    /// Talk through a Team Say server.
    Connect {
        /// Server address, e.g. 203.0.113.5:7443.
        addr: SocketAddr,
        /// Certificate fingerprint from `teamsay-server fingerprint`.
        fingerprint: Fingerprint,
        #[command(flatten)]
        audio: AudioArgs,
    },
}

#[derive(Args)]
struct AudioArgs {
    /// Push-to-talk key: CapsLock, LAlt, LControl, Grave, F13, V, Mouse4, Mouse5, ...
    #[arg(long, default_value = "CapsLock", conflicts_with = "open")]
    ptt: PttKey,
    /// Transmit continuously instead of push-to-talk.
    #[arg(long)]
    open: bool,
    /// Input device (substring of its name); default device if omitted.
    #[arg(long)]
    input: Option<String>,
    /// Output device (substring of its name); default device if omitted.
    #[arg(long)]
    output: Option<String>,
    /// Jitter buffer depth in 20 ms frames.
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=10))]
    jitter_frames: u8,
    /// Opus bitrate in bit/s.
    #[arg(long, default_value_t = codec::DEFAULT_BITRATE)]
    bitrate: i32,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Devices => {
            print_devices();
            Ok(())
        }
        Command::Local(audio) => run(audio, None).await,
        Command::Connect {
            addr,
            fingerprint,
            audio,
        } => run(audio, Some((addr, fingerprint))).await,
    }
}

fn print_devices() {
    let mark = |d: &devices::DeviceInfo| if d.is_default { "*" } else { " " };
    println!("Inputs (* = default):");
    for d in devices::list_inputs() {
        println!(" {} {}  [{}]", mark(&d), d.name, d.format);
    }
    println!("Outputs (* = default):");
    for d in devices::list_outputs() {
        println!(" {} {}  [{}]", mark(&d), d.name, d.format);
    }
}

async fn run(audio: AudioArgs, server: Option<(SocketAddr, Fingerprint)>) -> anyhow::Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let stats = Arc::new(Stats::default());
    let transmit = Arc::new(AtomicBool::new(audio.open));

    // Connect first: no point opening devices if the server is unreachable.
    let conn = match server {
        Some((addr, pin)) => {
            let ep = teamsay_transport::client_endpoint("0.0.0.0:0".parse()?)?;
            let conn = teamsay_transport::connect(&ep, addr, "teamsay", pin)
                .await
                .with_context(|| format!("cannot connect to {addr}"))?;
            println!("connected to {addr}");
            Some(conn)
        }
        None => None,
    };

    let mic = capture::start(&devices::input(audio.input.as_deref())?)
        .context("cannot open microphone")?;
    let spk = playback::start(&devices::output(audio.output.as_deref())?)
        .context("cannot open speakers")?;
    println!("input : {} ({} Hz)", mic.device_name, mic.device_rate);
    println!("output: {} (48000 Hz)", spk.device_name);
    if audio.open {
        println!("mode  : open microphone");
    } else {
        println!("mode  : push-to-talk, hold {}", audio.ptt);
    }
    println!("Ctrl+C to quit\n");

    let capture::Capture {
        stream: _mic_stream,
        samples: mic_samples,
        device_rate,
        stats: mic_stats,
        ..
    } = mic;
    let playback::Playback {
        stream: _spk_stream,
        samples: spk_samples,
        stats: spk_stats,
        ..
    } = spk;

    let (in_tx, in_rx) = std::sync::mpsc::sync_channel(256);
    let playout = pipeline::spawn_playout(
        spk_samples,
        in_rx,
        audio.jitter_frames as usize,
        Arc::clone(&stats),
        Arc::clone(&stop),
    );

    let (sink, net_task) = match conn {
        Some(conn) => {
            let (out_tx, out_rx) = tokio::sync::mpsc::channel(64);
            let task = tokio::spawn(net::run(conn, out_rx, in_tx, Arc::clone(&stats)));
            (Sink::Net(out_tx), Some(task))
        }
        None => (Sink::Local(in_tx), None),
    };
    let encoder = pipeline::spawn_encoder(
        mic_samples,
        EncoderConfig {
            device_rate,
            bitrate: audio.bitrate,
        },
        Arc::clone(&transmit),
        sink,
        Arc::clone(&stats),
        Arc::clone(&stop),
    )?;
    let ptt =
        (!audio.open).then(|| ptt::spawn(audio.ptt, Arc::clone(&transmit), Arc::clone(&stop)));

    let mut net_task = net_task;
    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    let mut printed_latency = false;
    let started = std::time::Instant::now();
    let outcome = loop {
        tokio::select! {
            _ = ticker.tick() => {
                if !printed_latency && started.elapsed() > Duration::from_secs(1) {
                    printed_latency = true;
                    print_latency_budget(
                        mic_stats.callback_frames.load(Ordering::Relaxed),
                        device_rate,
                        spk_stats.callback_frames.load(Ordering::Relaxed),
                        audio.jitter_frames,
                    );
                }
                print_status(&stats, &mic_stats, &spk_stats);
            }
            res = tokio::signal::ctrl_c() => {
                res?;
                break Ok(());
            }
            res = async { net_task.as_mut().expect("guarded").await }, if net_task.is_some() => {
                break match res {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(e)) => Err(e.context("connection lost")),
                    Err(e) => Err(e.into()),
                };
            }
        }
    };

    println!();
    stop.store(true, Ordering::Relaxed);
    let _ = encoder.join();
    let _ = playout.join();
    if let Some(p) = ptt {
        let _ = p.join();
    }
    outcome
}

/// What the pipeline adds on top of the network, from known buffer sizes.
/// Device-internal latency (driver, DAC/ADC) is not visible here.
fn print_latency_budget(in_frames: u32, in_rate: u32, out_frames: u32, jitter: u8) {
    let ms = |frames: u32, rate: u32| frames as f32 * 1000.0 / rate as f32;
    let frame_ms = FRAME as f32 * 1000.0 / SAMPLE_RATE as f32;
    let input = ms(in_frames, in_rate);
    let output = ms(out_frames, SAMPLE_RATE);
    let jitter_ms = jitter as f32 * frame_ms;
    // Frame accumulation + Opus look-ahead (~6.5 ms at 20 ms frames) + playout queue (≤ 1 frame).
    let codec = frame_ms + 6.5;
    let queue = frame_ms;
    println!(
        "\nlatency budget (excluding network and device internals): input buffer {input:.1} ms + \
         frame+codec {codec:.1} ms + jitter {jitter_ms:.0} ms + playout queue ≤{queue:.0} ms + \
         output buffer {output:.1} ms ≈ {:.0} ms\n",
        input + codec + jitter_ms + queue + output
    );
}

fn print_status(stats: &Stats, mic: &capture::CaptureStats, spk: &playback::PlaybackStats) {
    let r = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
    let tx = if stats.transmitting.load(Ordering::Relaxed) {
        "TX ●"
    } else {
        "TX ○"
    };
    print!(
        "\r{tx} | mic {:>5.0} dBFS | sent {} recv {} | speakers {} | fec {} plc {} late {} | \
         underruns {} overruns {} skipped {}   ",
        stats.mic_peak_db(),
        r(&stats.sent),
        r(&stats.received),
        stats.speakers.load(Ordering::Relaxed),
        r(&stats.fec),
        r(&stats.plc),
        r(&stats.late) + r(&stats.incoming_dropped),
        r(&spk.underruns),
        r(&mic.overruns),
        r(&stats.capture_skipped),
    );
    let _ = std::io::stdout().flush();
}
