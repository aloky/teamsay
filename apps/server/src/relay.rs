//! P0 voice relay (PRD §7.1).
//!
//! Every connection gets a server-assigned `sender_id`. Each valid client voice
//! datagram is re-encoded once with that id and forwarded, without decoding the
//! audio, to every other connection.
//!
//! P0 limits: a single shared room, no authentication, no channels. Those arrive in
//! P1/P2, where voice before authentication and channel join is rejected (PRD §9).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use teamsay_protocol::voice::ClientVoice;
use teamsay_transport::quinn::{Connection, Endpoint, Incoming};

#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// Connections beyond this are refused (PRD §13: 100 for the MVP).
    pub max_peers: usize,
    /// Voice datagrams accepted per peer per second; the rest are dropped.
    /// Nominal rate is 50 (20 ms frames).
    pub max_packets_per_sec: u32,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            max_peers: 100,
            max_packets_per_sec: 100,
        }
    }
}

pub struct Relay {
    cfg: RelayConfig,
    peers: RwLock<HashMap<u32, Connection>>,
    /// Connections accepted or in handshake; bounds work before a peer is registered.
    active: AtomicUsize,
    next_id: AtomicU32,
}

impl Relay {
    pub fn new(cfg: RelayConfig) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            peers: RwLock::new(HashMap::new()),
            active: AtomicUsize::new(0),
            next_id: AtomicU32::new(1),
        })
    }

    /// Registered peers, i.e. connections past the handshake.
    pub fn peer_count(&self) -> usize {
        self.peers.read().expect("peers lock").len()
    }

    /// Accepts connections until the endpoint is closed.
    pub async fn serve(self: Arc<Self>, endpoint: Endpoint) {
        while let Some(incoming) = endpoint.accept().await {
            if self.active.fetch_add(1, Ordering::AcqRel) >= self.cfg.max_peers {
                self.active.fetch_sub(1, Ordering::AcqRel);
                tracing::warn!(remote = %incoming.remote_address(), "server full, refusing");
                incoming.refuse();
                continue;
            }
            let relay = Arc::clone(&self);
            tokio::spawn(async move {
                relay.handle(incoming).await;
                relay.active.fetch_sub(1, Ordering::AcqRel);
            });
        }
    }

    async fn handle(&self, incoming: Incoming) {
        let remote = incoming.remote_address();
        let conn = match teamsay_transport::accept(incoming).await {
            Ok(c) => c,
            Err(e) => {
                tracing::info!(%remote, error = %e, "handshake failed");
                return;
            }
        };
        let id = self.allocate_id();
        self.peers
            .write()
            .expect("peers lock")
            .insert(id, conn.clone());
        tracing::info!(peer = id, %remote, "connected");

        let reason = self.pump(id, &conn).await;

        self.peers.write().expect("peers lock").remove(&id);
        tracing::info!(peer = id, %remote, %reason, "disconnected");
    }

    /// Ids are never 0 and skip ids still in use after a `u32` wrap.
    fn allocate_id(&self) -> u32 {
        loop {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            if id != 0 && !self.peers.read().expect("peers lock").contains_key(&id) {
                return id;
            }
        }
    }

    async fn pump(&self, id: u32, conn: &Connection) -> teamsay_transport::quinn::ConnectionError {
        let mut limiter = RateLimiter::new(self.cfg.max_packets_per_sec);
        let mut out = Vec::with_capacity(teamsay_protocol::MAX_DATAGRAM_SIZE);
        loop {
            let datagram = match conn.read_datagram().await {
                Ok(d) => d,
                Err(e) => return e,
            };
            if !limiter.allow(Instant::now()) {
                tracing::trace!(peer = id, "rate limited, dropping datagram");
                continue;
            }
            let voice = match ClientVoice::decode(&datagram) {
                Ok(v) => v,
                Err(e) => {
                    tracing::debug!(peer = id, error = %e, "dropping malformed datagram");
                    continue;
                }
            };
            voice.relay(id).encode(&mut out);
            self.fan_out(id, Bytes::copy_from_slice(&out));
        }
    }

    fn fan_out(&self, from: u32, packet: Bytes) {
        let peers = self.peers.read().expect("peers lock");
        for (&peer, conn) in peers.iter() {
            if peer == from {
                continue;
            }
            // Unreliable by design: a full send buffer drops the frame, as a lost
            // packet would; the receiver's PLC covers it.
            if let Err(e) = conn.send_datagram(packet.clone()) {
                tracing::trace!(peer, error = %e, "datagram not sent");
            }
        }
    }
}

/// Fixed one-second window per peer.
struct RateLimiter {
    limit: u32,
    window_start: Option<Instant>,
    count: u32,
}

impl RateLimiter {
    fn new(limit: u32) -> Self {
        Self {
            limit,
            window_start: None,
            count: 0,
        }
    }

    fn allow(&mut self, now: Instant) -> bool {
        let fresh = self
            .window_start
            .is_none_or(|start| now.duration_since(start) >= Duration::from_secs(1));
        if fresh {
            self.window_start = Some(now);
            self.count = 0;
        }
        if self.count < self.limit {
            self.count += 1;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_resets_each_second() {
        let t0 = Instant::now();
        let mut rl = RateLimiter::new(3);
        assert!(rl.allow(t0));
        assert!(rl.allow(t0));
        assert!(rl.allow(t0 + Duration::from_millis(500)));
        assert!(!rl.allow(t0 + Duration::from_millis(999)));
        assert!(rl.allow(t0 + Duration::from_secs(1)));
        assert!(rl.allow(t0 + Duration::from_millis(1100)));
    }
}
