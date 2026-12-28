//! TeamSay P0 console voice client.
//!
//! ```text
//! teamsay-spike devices
//! teamsay-spike local   [--open | --ptt KEY]          # mic → Opus → jitter → speakers
//! teamsay-spike connect ADDR FINGERPRINT [--open | --ptt KEY]
//! teamsay-spike latency [ADDR FINGERPRINT]            # mouth-to-ear by acoustic loop
//! teamsay-spike bench ADDR FINGERPRINT [--delay-ms N --jitter-ms N --loss-pct P]
//!                                                     # voice path with virtual devices
//! ```

mod bench;
mod impair;
mod latency;

use std::io::Write;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Context;
use clap::{Args, Parser, Subcommand};
use teamsay_audio::{FRAME, SAMPLE_RATE, capture, codec, devices, playback};
use teamsay_protocol::channel::Password;
use teamsay_session::link::{Event as LinkEvent, Link, Who};
use teamsay_transport::{Fingerprint, Trust};

use teamsay_session::net;
use teamsay_session::pipeline::{
    self, Activity, EncoderConfig, FrameTap, Gate, PlayoutControl, Sink, Stats,
};
use teamsay_session::ptt::{self, PttKey};

use crate::latency::{Detector, Event};

#[derive(Parser)]
#[command(name = "teamsay-spike", version, about = "TeamSay P0 voice client")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List audio devices.
    Devices,
    /// Hear yourself through the full codec and jitter path, without a server.
    Local(TalkArgs),
    /// Talk through a TeamSay server.
    Connect {
        /// Server address, e.g. 203.0.113.5:7443.
        addr: SocketAddr,
        /// Certificate fingerprint from `teamsay-server fingerprint`.
        fingerprint: Fingerprint,
        /// Nickname shown to others.
        #[arg(long, default_value = "spike")]
        nick: String,
        #[command(flatten)]
        talk: TalkArgs,
    },
    /// Measure mouth-to-ear latency with an acoustic loop: the microphone must hear
    /// the speaker. Without a server the network is skipped.
    Latency {
        /// Server address; omit to measure without network.
        #[arg(requires = "fingerprint")]
        addr: Option<SocketAddr>,
        fingerprint: Option<Fingerprint>,
        /// Number of measurements.
        #[arg(long, default_value_t = 10)]
        trials: usize,
        /// Detection level (0..1); derived from the noise floor if omitted.
        #[arg(long)]
        threshold: Option<f32>,
        #[command(flatten)]
        device: DeviceArgs,
    },
    /// Measure the voice path (encoder, network, server, jitter buffer, decoder) with
    /// virtual audio devices; no sound card involved. Optional network impairment.
    Bench {
        addr: SocketAddr,
        fingerprint: Fingerprint,
        /// Measurement time after 2 s of warm-up.
        #[arg(long, default_value_t = 30)]
        seconds: u64,
        /// Fixed delay per hop (client ↔ server). Each client's RTT is twice this.
        #[arg(long, default_value_t = 0)]
        delay_ms: u64,
        /// Extra random delay per hop, uniform 0..N ms (reorders packets).
        #[arg(long, default_value_t = 0)]
        jitter_ms: u64,
        /// Packet loss per hop, percent.
        #[arg(long, default_value_t = 0.0)]
        loss_pct: f64,
        /// Jitter buffer depth in 20 ms frames.
        #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=10))]
        jitter_frames: u8,
        /// Opus bitrate in bit/s.
        #[arg(long, default_value_t = codec::DEFAULT_BITRATE)]
        bitrate: i32,
    },
}

#[derive(Args)]
struct TalkArgs {
    /// Push-to-talk key: CapsLock, LAlt, LControl, Grave, F13, V, Mouse4, Mouse5, ...
    #[arg(long, default_value = "CapsLock", conflicts_with = "open")]
    ptt: PttKey,
    /// Transmit continuously instead of push-to-talk.
    #[arg(long)]
    open: bool,
    #[command(flatten)]
    device: DeviceArgs,
}

#[derive(Args)]
struct DeviceArgs {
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

enum Mode {
    Ptt(PttKey),
    Open,
    Latency {
        trials: usize,
        threshold: Option<f32>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Devices => {
            print_devices();
            Ok(())
        }
        Command::Local(talk) => run(talk_mode(&talk), &talk.device, None).await,
        Command::Connect {
            addr,
            fingerprint,
            nick,
            talk,
        } => {
            run(
                talk_mode(&talk),
                &talk.device,
                Some((addr, fingerprint, nick)),
            )
            .await
        }
        Command::Latency {
            addr,
            fingerprint,
            trials,
            threshold,
            device,
        } => {
            let server = addr
                .zip(fingerprint)
                .map(|(a, f)| (a, f, format!("latency-{}", std::process::id())));
            run(Mode::Latency { trials, threshold }, &device, server).await
        }
        Command::Bench {
            addr,
            fingerprint,
            seconds,
            delay_ms,
            jitter_ms,
            loss_pct,
            jitter_frames,
            bitrate,
        } => {
            anyhow::ensure!(
                (0.0..100.0).contains(&loss_pct),
                "--loss-pct must be 0..100"
            );
            let args = bench::BenchArgs {
                seconds,
                jitter_frames: usize::from(jitter_frames),
                bitrate,
                impairment: impair::Impairment {
                    delay: Duration::from_millis(delay_ms),
                    jitter: Duration::from_millis(jitter_ms),
                    loss: loss_pct / 100.0,
                },
            };
            bench::run(addr, fingerprint, args).await
        }
    }
}

fn talk_mode(talk: &TalkArgs) -> Mode {
    if talk.open {
        Mode::Open
    } else {
        Mode::Ptt(talk.ptt)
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

async fn run(
    mode: Mode,
    dev: &DeviceArgs,
    server: Option<(SocketAddr, Fingerprint, String)>,
) -> anyhow::Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let stats = Arc::new(Stats::default());
    let control = Arc::new(PlayoutControl::default());
    let gate = Arc::new(Gate::default());
    gate.open
        .store(matches!(mode, Mode::Open), Ordering::Relaxed);
    let measuring = matches!(mode, Mode::Latency { .. });

    // Connect first: no point opening devices if the server is unreachable.
    // The latency test needs a second connection to hear its own voice back.
    let mut link = None;
    let conns = match server {
        // With other people: encrypted, as in the desktop client.
        Some((addr, pin, nickname)) if !measuring => {
            let l = Link::connect(
                &addr.to_string(),
                Trust::Pinned(pin),
                Who {
                    nickname,
                    // A new identity per run: the spike is a test tool.
                    key: Arc::new(teamsay_transport::auth::ClientKey::ephemeral()?),
                    password: Password::default(),
                },
                Arc::clone(&stats),
                || None,
                Arc::new(|| {}),
            )
            .await
            .with_context(|| format!("cannot connect to {addr}"))?;
            println!("connected to {} ({addr})", l.welcome.server_name);
            link = Some(l);
            None
        }
        Some((addr, pin, nick)) => {
            let ep = teamsay_transport::client_endpoint("0.0.0.0:0".parse()?)?;
            let connect = |nick: String| {
                let ep = ep.clone();
                async move {
                    let conn = teamsay_transport::connect(&ep, addr, "teamsay", pin)
                        .await
                        .with_context(|| format!("cannot connect to {addr}"))?;
                    let key = teamsay_transport::auth::ClientKey::ephemeral()?;
                    let (send, recv, welcome) =
                        teamsay_transport::control::hello(&conn, &nick, &key)
                            .await
                            .with_context(|| format!("server refused {nick:?}"))?;
                    anyhow::Ok((conn, (send, recv), welcome))
                }
            };
            let (send, send_ctl, welcome) = connect(nick.clone()).await?;
            // The relay never returns a sender's own voice: the latency test
            // listens on a second user in the same channel.
            let (recv, recv_ctl, _) = connect(format!("{nick}-ear")).await?;
            let channel = welcome
                .channels
                .first()
                .map_or("?", |c| c.settings.name.as_str())
                .to_owned();
            println!(
                "connected to {} ({addr}) as {nick}, channel {channel}",
                welcome.server_name
            );
            Some((send, recv, (send_ctl, recv_ctl)))
        }
        None => None,
    };

    let mic =
        capture::start(&devices::input(dev.input.as_deref())?).context("cannot open microphone")?;
    let spk = playback::start(&devices::output(dev.output.as_deref())?)
        .context("cannot open speakers")?;
    println!("input : {} ({} Hz)", mic.device_name, mic.device_rate);
    println!("output: {} ({} Hz)", spk.device_name, spk.device_rate);
    match &mode {
        Mode::Open => println!("mode  : open microphone"),
        Mode::Ptt(key) => println!("mode  : push-to-talk, hold {key}"),
        Mode::Latency { trials, .. } => {
            println!(
                "mode  : latency test, {trials} trials, {}",
                if conns.is_some() {
                    "through the server"
                } else {
                    "no network"
                }
            );
            println!(
                "        The microphone must hear the speaker. Keep the room quiet;\n        \
                 the first second measures background noise."
            );
        }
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
        device_rate: spk_rate,
        stats: spk_stats,
        ..
    } = spk;

    let (in_tx, own_rx) = std::sync::mpsc::sync_channel(256);
    let in_rx = link.as_mut().and_then(|l| l.incoming.take());
    let in_rx = in_rx.unwrap_or(own_rx);
    let playout = pipeline::spawn_playout(
        pipeline::Output {
            samples: spk_samples,
            device_rate: spk_rate,
            device: Arc::clone(&spk_stats),
            copy: None,
        },
        in_rx,
        dev.jitter_frames as usize,
        Arc::clone(&stats),
        Arc::clone(&stop),
        Arc::clone(&control),
        Arc::new(Activity::default()),
    );

    // Control streams stay open for the session; the spike ignores their events.
    let mut _control = None;
    let (sink, net_task) = match conns {
        Some((send, recv, ctl)) => {
            _control = Some(ctl);
            let (out_tx, out_rx) = tokio::sync::mpsc::channel(64);
            let task = tokio::spawn(net::run(send, recv, out_rx, in_tx, Arc::clone(&stats)));
            (Sink::Net(out_tx), Some(task))
        }
        None => match &link {
            Some(l) => (Sink::Net(l.outgoing.clone()), None),
            None => (Sink::Local(in_tx), None),
        },
    };

    let (events_tx, events) = std::sync::mpsc::channel::<Event>();
    let tap: Option<FrameTap> = match &mode {
        Mode::Latency { threshold, .. } => {
            let mut detector = Detector::new(*threshold);
            let gate = Arc::clone(&gate);
            let control = Arc::clone(&control);
            Some(Box::new(move |frame, position| {
                detector.feed(frame, position, &mut |e| {
                    match e {
                        Event::StartTrial => {
                            gate.open.store(true, Ordering::Relaxed);
                            control.play(pipeline::Sound::Click);
                        }
                        Event::DirectHeard { gain } => control.set_gain(gain),
                        Event::Measured { .. } | Event::NoDirect | Event::NoEcho => {
                            gate.open.store(false, Ordering::Relaxed);
                        }
                        Event::Calibrated { .. } => {}
                    }
                    let _ = events_tx.send(e);
                });
            }))
        }
        _ => None,
    };

    let encoder = pipeline::spawn_encoder(
        mic_samples,
        EncoderConfig {
            device_rate,
            bitrate: dev.bitrate,
            // It listens for its own echo.
            played: None,
        },
        Arc::clone(&gate),
        sink,
        Arc::clone(&stats),
        Arc::clone(&stop),
        tap,
    )?;
    let ptt = match mode {
        Mode::Ptt(key) => Some(ptt::spawn(key, Arc::clone(&gate), Arc::clone(&stop))),
        _ => None,
    };

    let mut net_task = net_task;
    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    let mut printed_budget = false;
    let mut results = Vec::new();
    let mut finished_trials = 0;
    let started = std::time::Instant::now();
    let outcome = loop {
        tokio::select! {
            _ = ticker.tick() => {
                let news = link.iter().flat_map(|l| l.events.try_iter());
                let closed = |e| match e {
                    LinkEvent::Closed(e) => Some(e),
                    _ => None,
                };
                if let Some(e) = news.filter_map(closed).next() {
                    break Err(e.context("connection lost"));
                }
                if !printed_budget && started.elapsed() > Duration::from_secs(1) {
                    printed_budget = true;
                    print_latency_budget(
                        mic_stats.callback_frames.load(Ordering::Relaxed),
                        device_rate,
                        spk_stats.callback_frames.load(Ordering::Relaxed),
                        dev.jitter_frames,
                    );
                }
                if let Mode::Latency { trials, .. } = mode {
                    while let Ok(e) = events.try_recv() {
                        if report(e, &mut results) {
                            finished_trials += 1;
                        }
                    }
                    if finished_trials >= trials {
                        break Ok(());
                    }
                } else {
                    print_status(&stats, &mic_stats, &spk_stats);
                }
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
    if measuring {
        print_latency_summary(&results, finished_trials);
    }
    outcome
}

/// Prints one latency-test event; returns `true` when it ends a trial.
fn report(e: Event, results: &mut Vec<f64>) -> bool {
    match e {
        Event::Calibrated {
            noise_peak,
            threshold,
        } => {
            println!(
                "noise peak {:.1} dBFS, detection threshold {:.1} dBFS",
                20.0 * noise_peak.max(1e-5).log10(),
                20.0 * threshold.log10()
            );
            false
        }
        Event::StartTrial | Event::DirectHeard { .. } => false,
        Event::Measured { ms } => {
            results.push(ms);
            println!("trial {:>2}: {ms:7.1} ms", results.len());
            true
        }
        Event::NoDirect => {
            println!(
                "trial   : click not heard by the microphone (raise speaker volume or move closer)"
            );
            true
        }
        Event::NoEcho => {
            println!("trial   : click heard, echo through the voice path not heard");
            true
        }
    }
}

fn print_latency_summary(results: &[f64], trials: usize) {
    match latency::summary(results) {
        Some((min, p50, p95, max)) => println!(
            "mouth-to-ear over {} of {trials} trials: min {min:.1}  p50 {p50:.1}  p95 {p95:.1}  max {max:.1} ms",
            results.len()
        ),
        None => println!("no successful measurement"),
    }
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
