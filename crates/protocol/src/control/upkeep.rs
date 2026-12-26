//! Questions beside the control stream. The owner asks which version the server is and lets
//! it update itself (ADR-0024); everybody may change their nickname (ADR-0025).
//!
//! Every question has a bidirectional stream of its own beside the control stream: one
//! frame there, one back. A server from before 0.6.0 leaves the stream alone, so this needs
//! no other protocol version. A server that does not know a question does not answer it. Whatever follows the known fields is ignored, for later ones.

use super::{ControlError, Reader, Writer, frame};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    About,
    /// Get the latest release and start again. The answer is what [`Ask::About`] gets.
    Update,
    /// Be called this from now on. Since 0.7.1; the answer is [`Renamed`].
    Rename(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renamed {
    Done,
    /// Somebody who is online has it.
    Taken,
    /// Not a nickname, too often, or the server could not save it.
    Refused,
}

/// Only for the owner; others get no answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct About {
    /// Three numbers with dots.
    pub version: String,
    /// It can update itself. Otherwise somebody has to do it on the computer.
    pub can_update: bool,
    /// An update is under way.
    pub busy: bool,
    /// Why the last update failed, in English; empty if it did not.
    pub problem: String,
}

impl Ask {
    pub fn encode_frame(&self, out: &mut Vec<u8>) {
        frame(out, |w: &mut Writer<'_>| match self {
            Self::About => w.u8(1),
            Self::Update => w.u8(2),
            Self::Rename(to) => {
                w.u8(3);
                w.str(to);
            }
        });
    }

    pub fn decode(body: &[u8]) -> Result<Self, ControlError> {
        let mut r = Reader(body);
        match r.u8()? {
            1 => Ok(Self::About),
            2 => Ok(Self::Update),
            3 => Ok(Self::Rename(r.str()?)),
            t => Err(ControlError::UnknownTag(t)),
        }
    }
}

impl Renamed {
    pub fn encode_frame(self, out: &mut Vec<u8>) {
        frame(out, |w: &mut Writer<'_>| {
            w.u8(match self {
                Self::Done => 0,
                Self::Taken => 1,
                Self::Refused => 2,
            });
        });
    }

    pub fn decode(body: &[u8]) -> Result<Self, ControlError> {
        Ok(match Reader(body).u8()? {
            0 => Self::Done,
            1 => Self::Taken,
            // Also what later versions may add.
            _ => Self::Refused,
        })
    }
}

impl About {
    pub fn encode_frame(&self, out: &mut Vec<u8>) {
        frame(out, |w: &mut Writer<'_>| {
            w.str(&self.version);
            w.bool(self.can_update);
            w.bool(self.busy);
            w.str(&self.problem);
        });
    }

    pub fn decode(body: &[u8]) -> Result<Self, ControlError> {
        let mut r = Reader(body);
        Ok(Self {
            version: r.str()?,
            can_update: r.bool()?,
            busy: r.bool()?,
            problem: r.str()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_leaves_room_for_more() {
        for ask in [Ask::About, Ask::Update, Ask::Rename("Ёж".into())] {
            let mut out = Vec::new();
            ask.encode_frame(&mut out);
            assert_eq!(Ask::decode(&out[4..]), Ok(ask));
        }
        assert!(Ask::decode(&[9]).is_err() && Ask::decode(&[]).is_err());

        for answer in [Renamed::Done, Renamed::Taken, Renamed::Refused] {
            let mut out = Vec::new();
            answer.encode_frame(&mut out);
            assert_eq!(Renamed::decode(&out[4..]), Ok(answer));
        }

        let about = About {
            version: "0.6.0".into(),
            can_update: true,
            busy: false,
            problem: "no space".into(),
        };
        let mut out = Vec::new();
        about.encode_frame(&mut out);
        out.extend([1, 2, 3]);
        assert_eq!(About::decode(&out[4..]), Ok(about));
        assert!(About::decode(&out[4..12]).is_err());
    }
}
