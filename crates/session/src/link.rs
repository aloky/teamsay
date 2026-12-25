//! The network side of a client session: QUIC connection, control stream and
//! voice datagrams, driven by one task on the caller's Tokio runtime.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use bytes::Bytes;
use teamsay_protocol::control::{ChatTarget, ErrorCode, Request, ServerMsg, Snapshot, StateEvent};
use teamsay_protocol::voice::{ClientVoice, SERVER_HEADER_LEN, ServerVoice};
use teamsay_transport::auth::ClientKey;
use teamsay_transport::control::{Welcome, read_frame, write_frames};
use teamsay_transport::quinn::{Connection, RecvStream, SendStream};
use teamsay_transport::{Fingerprint, Trust};

use crate::control::{ControlState, PING_INTERVAL};
use crate::pipeline::{Incoming, Outgoing, Stats};

/// From the network task to the UI.
#[derive(Debug)]
pub enum Event {
    /// A change to the channels and users known so far.
    State(StateEvent),
    /// Replaces all channels and users: an event was missed.
    Snapshot(Snapshot),
    Chat {
        from: u32,
        target: ChatTarget,
        text: String,
    },
    /// The server did not carry out a request.
    RequestFailed { request: Request, code: ErrorCode },
    /// The connection ended; no more events follow.
    Closed(String),
}

/// Called after each event is queued, e.g. to repaint the window.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// A connected, welcomed session.
pub struct Link {
    pub welcome: Welcome,
    pub conn: Connection,
    /// The server certificate's fingerprint, to remember on first use.
    pub fingerprint: Fingerprint,
    commands: tokio::sync::mpsc::UnboundedSender<Request>,
    /// Microseconds; 0 before the first answered ping.
    control_rtt: Arc<AtomicU64>,
    /// For the audio encoder.
    pub outgoing: tokio::sync::mpsc::Sender<Outgoing>,
    /// For the audio playout; taken by the first [`crate::audio::Audio`].
    pub incoming: Option<Receiver<Incoming>>,
    pub events: Receiver<Event>,
    task: tokio::task::JoinHandle<()>,
}

impl Link {
    /// Resolves `address` (`host:port`, port 7443 if omitted), connects trusting the
    /// server certificate as `trust` says, introduces the user and proves its
    /// identity with `key`. Runs on a Tokio runtime.
    pub async fn connect(
        address: &str,
        trust: Trust,
        nickname: &str,
        key: &ClientKey,
        stats: Arc<Stats>,
        wake: Wake,
    ) -> anyhow::Result<Self> {
        let addr = resolve(address).await?;
        let bind: SocketAddr = if addr.is_ipv6() {
            "[::]:0".parse()?
        } else {
            "0.0.0.0:0".parse()?
        };
        let endpoint = teamsay_transport::client_endpoint(bind)?;
        let host = address.rsplit_once(':').map_or(address, |(h, _)| h);
        let (conn, fingerprint) =
            teamsay_transport::connect_trusting(&endpoint, addr, host, trust).await?;
        let (send, recv, welcome) = teamsay_transport::control::hello(&conn, nickname, key).await?;

        let (commands, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (outgoing, out_rx) = tokio::sync::mpsc::channel(64);
        let (in_tx, in_rx) = std::sync::mpsc::sync_channel(256);
        let (ev_tx, events) = std::sync::mpsc::channel();
        let control_rtt = Arc::new(AtomicU64::new(0));
        let task = tokio::spawn(run(
            conn.clone(),
            send,
            recv,
            ControlState::new(welcome.revision),
            Arc::clone(&control_rtt),
            cmd_rx,
            out_rx,
            in_tx,
            ev_tx,
            stats,
            wake,
        ));
        Ok(Self {
            welcome,
            conn,
            fingerprint,
            commands,
            control_rtt,
            outgoing,
            incoming: Some(in_rx),
            events,
            task,
        })
    }

    pub fn send(&self, request: Request) {
        let _ = self.commands.send(request);
    }

    /// Round trip of the last ping on the control stream, server handling included
    /// (`conn.rtt()` is the network alone).
    pub fn control_rtt(&self) -> Option<Duration> {
        match self.control_rtt.load(Ordering::Relaxed) {
            0 => None,
            us => Some(Duration::from_micros(us)),
        }
    }

    pub fn disconnect(self) {
        self.conn.close(0u32.into(), b"bye");
        self.task.abort();
    }
}

/// `address` with the default port added if it has none, host in lower case: the key
/// under which a server's certificate fingerprint is remembered.
pub fn server_key(address: &str) -> String {
    let address = address.trim();
    let with_port = if address.parse::<SocketAddr>().is_ok() || has_port(address) {
        address.to_owned()
    } else if address.contains(':') && !address.starts_with('[') {
        // Bare IPv6 address.
        format!("[{address}]:{}", teamsay_transport::DEFAULT_PORT)
    } else {
        format!("{address}:{}", teamsay_transport::DEFAULT_PORT)
    };
    with_port.to_lowercase()
}

async fn resolve(address: &str) -> anyhow::Result<SocketAddr> {
    let with_port = server_key(address);
    tokio::net::lookup_host(&with_port)
        .await?
        .next()
        .ok_or_else(|| anyhow::anyhow!("address {} not found", address.trim()))
}

/// `host:port` with a numeric port (a bare IPv6 address has colons but no port).
fn has_port(s: &str) -> bool {
    s.rsplit_once(':')
        .is_some_and(|(h, p)| !h.contains(':') && p.parse::<u16>().is_ok())
}

#[allow(clippy::too_many_arguments)]
async fn run(
    conn: Connection,
    mut send: SendStream,
    recv: RecvStream,
    mut control: ControlState,
    control_rtt: Arc<AtomicU64>,
    mut commands: tokio::sync::mpsc::UnboundedReceiver<Request>,
    mut outgoing: tokio::sync::mpsc::Receiver<Outgoing>,
    incoming: std::sync::mpsc::SyncSender<Incoming>,
    events: std::sync::mpsc::Sender<Event>,
    stats: Arc<Stats>,
    wake: Wake,
) {
    // Frame reads are not cancel-safe: a separate task owns the receive half.
    let (ctl_tx, mut ctl_rx) = tokio::sync::mpsc::channel::<Result<ServerMsg, String>>(64);
    let reader = tokio::spawn(read_control(recv, ctl_tx));
    let emit = |e: Event| {
        let _ = events.send(e);
        wake();
    };

    let mut buf = Vec::with_capacity(teamsay_protocol::MAX_DATAGRAM_SIZE);
    let mut frame = Vec::new();
    let mut ticker = tokio::time::interval(PING_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let reason = loop {
        // Control messages to send after this turn.
        frame.clear();
        tokio::select! {
            f = outgoing.recv() => {
                let Some(f) = f else { continue };
                ClientVoice {
                    stream_epoch: f.epoch,
                    sequence: f.sequence,
                    timestamp: f.timestamp,
                    payload: &f.payload,
                }
                .encode(&mut buf);
                // Unreliable: a full send buffer drops the frame like a lost packet.
                let _ = conn.send_datagram(Bytes::copy_from_slice(&buf));
            }
            d = conn.read_datagram() => {
                let d = match d {
                    Ok(d) => d,
                    Err(e) => break e.to_string(),
                };
                let Ok(v) = ServerVoice::decode(&d) else { continue };
                let frame = Incoming {
                    sender: v.sender_id,
                    epoch: v.stream_epoch,
                    sequence: v.sequence,
                    payload: d.slice(SERVER_HEADER_LEN..),
                };
                // Playout behind or not running: drop, the jitter buffer conceals it.
                if incoming.try_send(frame).is_err() {
                    stats.incoming_dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
            m = ctl_rx.recv() => match m {
                Some(Ok(m)) => match control.receive(m, Instant::now()) {
                    Ok(o) => {
                        if let Some(rtt) = control.rtt() {
                            let us = u64::try_from(rtt.as_micros()).unwrap_or(u64::MAX);
                            control_rtt.store(us.max(1), Ordering::Relaxed);
                        }
                        if let Some(e) = o.event {
                            emit(e);
                        }
                        if let Some(m) = o.send {
                            m.encode_frame(&mut frame);
                        }
                    }
                    Err(e) => break e,
                },
                Some(Err(e)) => break e,
                None => break "control stream closed".into(),
            },
            c = commands.recv() => {
                let Some(c) = c else { break "closed".into() };
                control.request(c).encode_frame(&mut frame);
            }
            _ = ticker.tick() => match control.tick(Instant::now()) {
                Ok(due) => due.iter().for_each(|m| m.encode_frame(&mut frame)),
                Err(e) => break e,
            },
        }
        if !frame.is_empty()
            && let Err(e) = write_frames(&mut send, &frame).await
        {
            break e.to_string();
        }
    };
    reader.abort();
    conn.close(0u32.into(), b"bye");
    emit(Event::Closed(reason));
}

async fn read_control(
    mut recv: RecvStream,
    out: tokio::sync::mpsc::Sender<Result<ServerMsg, String>>,
) {
    let mut body = Vec::new();
    loop {
        let r = match read_frame(&mut recv, &mut body).await {
            Ok(true) => ServerMsg::decode(&body).map_err(|e| e.to_string()),
            Ok(false) => Err("server closed the control stream".into()),
            Err(e) => Err(e.to_string()),
        };
        let stop = r.is_err();
        if out.send(r).await.is_err() || stop {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{has_port, server_key};

    #[test]
    fn server_keys_are_normalised() {
        assert_eq!(server_key(" Example.ORG "), "example.org:7443");
        assert_eq!(server_key("example.org:7443"), "example.org:7443");
        assert_eq!(server_key("10.0.0.1:9000"), "10.0.0.1:9000");
        assert_eq!(server_key("::1"), "[::1]:7443");
        assert_eq!(server_key("[::1]:7443"), "[::1]:7443");
    }

    #[test]
    fn detects_ports() {
        assert!(has_port("example.org:7443"));
        assert!(has_port("10.0.0.1:1"));
        assert!(!has_port("example.org"));
        assert!(!has_port("::1"));
        assert!(!has_port("host:abc"));
    }
}
