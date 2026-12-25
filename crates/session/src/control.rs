//! Client side of the control protocol after `Welcome` (ADR-0011): request ids and
//! replies, event revisions and resynchronisation, ping. No I/O here.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use teamsay_protocol::control::{ClientMsg, Request, ServerMsg};

use crate::link::{Event, RequestError};

/// How often [`ControlState::tick`] should be called; also the time between pings.
pub const PING_INTERVAL: Duration = Duration::from_secs(5);
/// A ping unanswered for this long means the server no longer handles messages.
/// QUIC's own keep-alive finds a dead network; this finds a stuck server.
pub const PONG_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resync {
    /// The state is complete up to `revision`.
    No,
    /// An event was missed and the snapshot request was refused; ask again.
    Needed,
    Requested,
}

#[derive(Debug)]
pub struct ControlState {
    next_request: u32,
    /// Sent and not yet answered.
    pending: HashMap<u32, Request>,
    revision: u64,
    resync: Resync,
    next_token: u32,
    /// The ping in flight.
    ping: Option<(u32, Instant)>,
    rtt: Option<Duration>,
}

/// What to do after a server message.
#[derive(Debug, Default)]
pub struct Outcome {
    /// For the UI.
    pub event: Option<Event>,
    /// For the server.
    pub send: Option<ClientMsg>,
}

impl ControlState {
    /// `revision` is the one from `Welcome`.
    pub fn new(revision: u64) -> Self {
        Self {
            next_request: 1,
            pending: HashMap::new(),
            revision,
            resync: Resync::No,
            next_token: 1,
            ping: None,
            rtt: None,
        }
    }

    /// Round trip of the last answered ping, server handling included.
    pub fn rtt(&self) -> Option<Duration> {
        self.rtt
    }

    /// Gives the request an id and remembers it until the reply.
    pub fn request(&mut self, request: Request) -> ClientMsg {
        let id = self.next_request;
        self.next_request = id.wrapping_add(1);
        self.pending.insert(id, request.clone());
        ClientMsg::Request { id, request }
    }

    /// Whether a `Join` or `Enter` is waiting for its reply.
    pub fn joining(&self) -> bool {
        self.pending
            .values()
            .any(|r| matches!(r, Request::Join { .. } | Request::Enter { .. }))
    }

    /// Requests left without a reply when the connection ended, oldest first.
    pub fn unanswered(self) -> Vec<Request> {
        let mut left: Vec<_> = self.pending.into_iter().collect();
        left.sort_by_key(|(id, _)| *id);
        left.into_iter().map(|(_, r)| r).collect()
    }

    pub fn receive(&mut self, msg: ServerMsg, now: Instant) -> Result<Outcome, String> {
        let mut out = Outcome::default();
        match msg {
            ServerMsg::Event { revision, event } => {
                if self.resync != Resync::No {
                    // The snapshot on its way includes this event.
                } else if Some(revision) == self.revision.checked_add(1) {
                    self.revision = revision;
                    out.event = Some(Event::State(event));
                } else {
                    self.resync = Resync::Requested;
                    out.send = Some(self.request(Request::Snapshot));
                }
            }
            ServerMsg::Snapshot(s) => {
                self.revision = s.revision;
                self.resync = Resync::No;
                out.event = Some(Event::Snapshot(s));
            }
            ServerMsg::Chat { from, target, text } => {
                out.event = Some(Event::Chat { from, target, text });
            }
            ServerMsg::Bans { before, bans } => out.event = Some(Event::Bans { before, bans }),
            ServerMsg::Audit { before, entries } => {
                out.event = Some(Event::Audit { before, entries });
            }
            ServerMsg::Reply { id, result } => {
                let request = self
                    .pending
                    .remove(&id)
                    .ok_or("reply to an unknown request")?;
                match (request, result) {
                    (Request::Snapshot, Err(_)) => self.resync = Resync::Needed,
                    (request, Err(code)) => {
                        out.event = Some(Event::RequestFailed {
                            request,
                            error: RequestError::Refused(code),
                        });
                    }
                    (_, Ok(())) => {}
                }
            }
            ServerMsg::Pong { token } => {
                if let Some((t, sent)) = self.ping
                    && t == token
                {
                    self.rtt = Some(now.duration_since(sent));
                    self.ping = None;
                }
            }
            ServerMsg::Welcome { .. } | ServerMsg::Refused { .. } | ServerMsg::Challenge { .. } => {
                return Err("handshake message after Welcome".into());
            }
        }
        Ok(out)
    }

    /// Messages due now; an error if the server stopped answering.
    pub fn tick(&mut self, now: Instant) -> Result<Vec<ClientMsg>, String> {
        let mut send = Vec::new();
        match self.ping {
            Some((_, sent)) if now.duration_since(sent) >= PONG_TIMEOUT => {
                return Err("server does not answer".into());
            }
            Some(_) => {}
            None => {
                let token = self.next_token;
                self.next_token = token.wrapping_add(1);
                self.ping = Some((token, now));
                send.push(ClientMsg::Ping { token });
            }
        }
        if self.resync == Resync::Needed {
            self.resync = Resync::Requested;
            send.push(self.request(Request::Snapshot));
        }
        Ok(send)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use teamsay_protocol::control::{ErrorCode, LeaveCause, Snapshot, StateEvent};

    fn left(revision: u64) -> ServerMsg {
        ServerMsg::Event {
            revision,
            event: StateEvent::UserLeft {
                user: 1,
                cause: LeaveCause::Left,
            },
        }
    }

    fn snapshot(revision: u64) -> ServerMsg {
        ServerMsg::Snapshot(Snapshot {
            revision,
            locked: false,
            roles: teamsay_protocol::moderation::Roles::default(),
            channels: vec![],
            users: vec![],
        })
    }

    #[test]
    fn a_missed_event_leads_to_a_snapshot() {
        let now = Instant::now();
        let mut s = ControlState::new(10);
        assert!(matches!(
            s.receive(left(11), now).unwrap().event,
            Some(Event::State(_))
        ));
        // 12 is missing.
        let o = s.receive(left(13), now).unwrap();
        assert!(o.event.is_none());
        let Some(ClientMsg::Request {
            id,
            request: Request::Snapshot,
        }) = o.send
        else {
            panic!("expected a snapshot request, got {o:?}");
        };
        // Until it arrives: no events, no second request.
        let o = s.receive(left(14), now).unwrap();
        assert!(o.event.is_none() && o.send.is_none());
        assert!(matches!(
            s.receive(snapshot(14), now).unwrap().event,
            Some(Event::Snapshot(_))
        ));
        s.receive(ServerMsg::Reply { id, result: Ok(()) }, now)
            .unwrap();
        assert!(matches!(
            s.receive(left(15), now).unwrap().event,
            Some(Event::State(_))
        ));
    }

    #[test]
    fn a_refused_snapshot_is_requested_again() {
        let now = Instant::now();
        let mut s = ControlState::new(0);
        let Some(ClientMsg::Request { id, .. }) = s.receive(left(5), now).unwrap().send else {
            panic!("expected a snapshot request");
        };
        let refused = ServerMsg::Reply {
            id,
            result: Err(ErrorCode::RateLimited),
        };
        assert!(s.receive(refused, now).unwrap().event.is_none());
        let is_snapshot = |m: &ClientMsg| {
            matches!(
                m,
                ClientMsg::Request {
                    request: Request::Snapshot,
                    ..
                }
            )
        };
        assert!(s.tick(now).unwrap().iter().any(is_snapshot));
        assert!(!s.tick(now).unwrap().iter().any(is_snapshot));
    }

    #[test]
    fn a_refusal_names_the_request() {
        let now = Instant::now();
        let mut s = ControlState::new(0);
        let first = s.request(Request::Join { channel: 1 });
        let second = s.request(Request::Join { channel: 99 });
        let (ClientMsg::Request { id: a, .. }, ClientMsg::Request { id: b, .. }) = (first, second)
        else {
            unreachable!()
        };
        assert_ne!(a, b);
        let refused = ServerMsg::Reply {
            id: b,
            result: Err(ErrorCode::UnknownChannel),
        };
        assert!(matches!(
            s.receive(refused.clone(), now).unwrap().event,
            Some(Event::RequestFailed {
                request: Request::Join { channel: 99 },
                error: RequestError::Refused(ErrorCode::UnknownChannel),
            })
        ));
        let ok = ServerMsg::Reply {
            id: a,
            result: Ok(()),
        };
        assert!(s.receive(ok, now).unwrap().event.is_none());
        assert!(s.receive(refused, now).is_err(), "answered twice");
    }

    #[test]
    fn pings_measure_the_round_trip_and_detect_a_silent_server() {
        let t0 = Instant::now();
        let mut s = ControlState::new(0);
        assert_eq!(s.tick(t0).unwrap(), [ClientMsg::Ping { token: 1 }]);
        let t1 = t0 + Duration::from_millis(30);
        s.receive(ServerMsg::Pong { token: 99 }, t1).unwrap();
        assert_eq!(s.rtt(), None, "not our ping");
        s.receive(ServerMsg::Pong { token: 1 }, t1).unwrap();
        assert_eq!(s.rtt(), Some(Duration::from_millis(30)));

        let t2 = t0 + PING_INTERVAL;
        assert_eq!(s.tick(t2).unwrap(), [ClientMsg::Ping { token: 2 }]);
        assert_eq!(s.tick(t2 + PING_INTERVAL).unwrap(), [], "one at a time");
        assert!(s.tick(t2 + PONG_TIMEOUT).is_err());
    }
}
