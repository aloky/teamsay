//! A UDP proxy that adds delay, jitter and loss, so the voice path can be measured
//! under PRD §15 network conditions on one machine.
//!
//! Each client address gets its own upstream socket to the server. Every datagram,
//! both directions, is dropped with probability `loss` or held for
//! `delay + uniform(0, jitter)`. Independent per-packet delays reorder packets
//! whenever the jitter exceeds the gap between them, as on a real path.
//!
//! Plain threads, not Tokio: Tokio's timer on Windows fires with the ~15 ms system
//! tick, which would add its own delay to every packet. The delay line sleeps
//! coarsely and spins the last 2 ms instead.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Impairment {
    /// Fixed one-way delay per hop.
    pub delay: Duration,
    /// Extra random delay, uniform in `0..=jitter`.
    pub jitter: Duration,
    /// Drop probability, 0..1.
    pub loss: f64,
}

impl Impairment {
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }
}

/// xorshift64*: deterministic for a given seed, good enough for drop/delay decisions.
#[derive(Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    /// Uniform in [0, 1).
    pub fn next_f64(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let v = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D);
        (v >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// What to do with one datagram: `None` drops it.
pub fn decide(imp: &Impairment, rng: &mut Rng) -> Option<Duration> {
    if rng.next_f64() < imp.loss {
        return None;
    }
    Some(imp.delay + imp.jitter.mul_f64(rng.next_f64()))
}

enum Target {
    /// To the server, through this client's upstream socket.
    Up(Arc<UdpSocket>),
    /// Back to a client, through the front socket.
    Down(SocketAddr),
}

struct Held {
    due: Instant,
    order: u64,
    packet: Vec<u8>,
    target: Target,
}

impl PartialEq for Held {
    fn eq(&self, o: &Self) -> bool {
        (self.due, self.order) == (o.due, o.order)
    }
}
impl Eq for Held {}
impl PartialOrd for Held {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Held {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        (self.due, self.order).cmp(&(o.due, o.order))
    }
}

struct Line {
    imp: Impairment,
    state: Mutex<(BinaryHeap<Reverse<Held>>, Rng, u64)>,
    wake: Condvar,
}

impl Line {
    fn hold(&self, packet: Vec<u8>, target: Target) {
        let Ok(mut s) = self.state.lock() else {
            return;
        };
        let (heap, rng, order) = &mut *s;
        let Some(delay) = decide(&self.imp, rng) else {
            return;
        };
        *order += 1;
        heap.push(Reverse(Held {
            due: Instant::now() + delay,
            order: *order,
            packet,
            target,
        }));
        self.wake.notify_one();
    }

    /// Sends held packets when due; never returns.
    fn run(&self, front: &UdpSocket) {
        let Ok(mut s) = self.state.lock() else {
            return;
        };
        loop {
            let Some(due) = s.0.peek().map(|r| r.0.due) else {
                s = match self.wake.wait(s) {
                    Ok(s) => s,
                    Err(_) => return,
                };
                continue;
            };
            let now = Instant::now();
            // Condvar timeouts follow the coarse system tick on Windows: use them
            // only far from the deadline, then 1 ms sleeps (high-resolution timer),
            // then spin.
            if due > now + Duration::from_millis(20) {
                s = match self
                    .wake
                    .wait_timeout(s, due - now - Duration::from_millis(20))
                {
                    Ok((s, _)) => s,
                    Err(_) => return,
                };
                continue;
            }
            if due > now {
                drop(s);
                if due > now + Duration::from_millis(2) {
                    std::thread::sleep(Duration::from_millis(1));
                } else {
                    while Instant::now() < due {
                        std::hint::spin_loop();
                    }
                }
                s = match self.state.lock() {
                    Ok(s) => s,
                    Err(_) => return,
                };
                continue;
            }
            let Some(Reverse(h)) = s.0.pop() else {
                continue;
            };
            drop(s);
            let _ = match &h.target {
                Target::Up(up) => up.send(&h.packet),
                Target::Down(client) => front.send_to(&h.packet, client),
            };
            s = match self.state.lock() {
                Ok(s) => s,
                Err(_) => return,
            };
        }
    }
}

/// Starts the proxy on `127.0.0.1:0`; returns the address clients connect to. The
/// proxy threads live until the process exits.
pub fn start(upstream: SocketAddr, imp: Impairment, seed: u64) -> anyhow::Result<SocketAddr> {
    let front = Arc::new(UdpSocket::bind("127.0.0.1:0")?);
    let addr = front.local_addr()?;
    let line = Arc::new(Line {
        imp,
        state: Mutex::new((BinaryHeap::new(), Rng::new(seed), 0)),
        wake: Condvar::new(),
    });
    {
        let line = Arc::clone(&line);
        let front = Arc::clone(&front);
        std::thread::Builder::new()
            .name("impair-line".into())
            .spawn(move || line.run(&front))?;
    }
    std::thread::Builder::new()
        .name("impair-front".into())
        .spawn(move || {
            let mut peers: HashMap<SocketAddr, Arc<UdpSocket>> = HashMap::new();
            let mut buf = vec![0u8; 65_536];
            while let Ok((n, client)) = front.recv_from(&mut buf) {
                let up = match peers.get(&client) {
                    Some(s) => Arc::clone(s),
                    None => match upstream_socket(upstream, client, &line) {
                        Ok(s) => {
                            peers.insert(client, Arc::clone(&s));
                            s
                        }
                        Err(_) => continue,
                    },
                };
                line.hold(buf[..n].to_vec(), Target::Up(up));
            }
        })?;
    Ok(addr)
}

/// A socket towards the server for one client, with a thread carrying the replies.
fn upstream_socket(
    upstream: SocketAddr,
    client: SocketAddr,
    line: &Arc<Line>,
) -> std::io::Result<Arc<UdpSocket>> {
    let s = UdpSocket::bind(if upstream.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    })?;
    s.connect(upstream)?;
    let s = Arc::new(s);
    let (r, line) = (Arc::clone(&s), Arc::clone(line));
    std::thread::Builder::new()
        .name("impair-down".into())
        .spawn(move || {
            let mut buf = vec![0u8; 65_536];
            while let Ok(n) = r.recv(&mut buf) {
                line.hold(buf[..n].to_vec(), Target::Down(client));
            }
        })?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loss_and_delay_follow_the_settings() {
        let imp = Impairment {
            delay: Duration::from_millis(20),
            jitter: Duration::from_millis(10),
            loss: 0.05,
        };
        let mut rng = Rng::new(7);
        let n = 100_000;
        let mut dropped = 0;
        for _ in 0..n {
            match decide(&imp, &mut rng) {
                None => dropped += 1,
                Some(d) => {
                    assert!(d >= Duration::from_millis(20) && d <= Duration::from_millis(30));
                }
            }
        }
        let rate = f64::from(dropped) / f64::from(n);
        assert!((rate - 0.05).abs() < 0.005, "{rate}");
        assert_eq!(
            decide(&Impairment::default(), &mut rng),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn proxy_delays_datagrams_precisely() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let imp = Impairment {
            delay: Duration::from_millis(20),
            ..Impairment::default()
        };
        let proxy = start(server.local_addr().unwrap(), imp, 1).unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut buf = [0u8; 16];
        let mut trips = Vec::new();
        for i in 0..10u8 {
            let sent = Instant::now();
            client.send_to(&[i], proxy).unwrap();
            let (n, from) = server.recv_from(&mut buf).unwrap();
            assert_eq!(&buf[..n], &[i]);
            server.send_to(&[i], from).unwrap();
            let n = client.recv(&mut buf).unwrap();
            assert_eq!(&buf[..n], &[i]);
            trips.push(sent.elapsed());
        }
        // Two hops of 20 ms; Tokio's timer would make this ~31–47 ms on Windows.
        // A busy computer may hold up single datagrams, so only the best one has a limit.
        let best = trips.iter().min().unwrap();
        assert!(*best >= Duration::from_millis(40), "{trips:?}");
        assert!(*best < Duration::from_millis(45), "{trips:?}");
    }
}
