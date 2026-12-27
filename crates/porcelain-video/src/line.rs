//! What the two programs say to each other. The Viewer doesn't trust a word of it.

use std::io::{self, Read, Write};

use crate::picture::{Facts, Light, Look, Matrix};
use crate::{Fault, RATE};

/// No more than this comes at once: two seconds of sound.
const LONGEST: u32 = RATE * 2 * 4 * 2;

/// From the Viewer. Each start has its number, so that what is still on its way isn't mixed up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    /// Goes on from this second.
    From { start: u64, at: f64 },
    /// This picture was used, and can be written over.
    Free(u32),
    /// So far it was seen and heard.
    Now { start: u64, at: f64 },
}

/// From the decoder.
#[derive(Clone, Debug, PartialEq)]
pub enum Tell {
    /// The downloaded files fit, and nothing of the video was read yet.
    Ready,
    Open(Facts),
    Picture {
        start: u64,
        slot: u32,
        look: Look,
        at: f64,
    },
    /// The sound from this second on, without gaps.
    Sound {
        start: u64,
        at: f64,
        sound: Vec<f32>,
    },
    /// Everything was sent, and this is where it ends.
    End {
        start: u64,
        at: f64,
    },
    Not(Fault),
}

fn wrong(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn second(bits: u64) -> io::Result<f64> {
    let at = f64::from_bits(bits);
    match at.is_finite() && at.abs() < 1e9 {
        true => Ok(at),
        false => Err(wrong("no time")),
    }
}

impl Ask {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        let (what, a, b) = match *self {
            Self::From { start, at } => (1, start, at.to_bits()),
            Self::Free(slot) => (2, slot.into(), 0),
            Self::Now { start, at } => (3, start, at.to_bits()),
        };
        let mut bytes = [what; 17];
        bytes[1..9].copy_from_slice(&a.to_le_bytes());
        bytes[9..].copy_from_slice(&b.to_le_bytes());
        to.write_all(&bytes)
    }

    /// None once the Viewer is gone.
    pub fn hear(from: &mut impl Read) -> io::Result<Option<Self>> {
        let mut bytes = [0; 17];
        match from.read_exact(&mut bytes) {
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            done => done?,
        }
        let mut both = bytes[1..].as_chunks::<8>().0.iter().copied();
        let mut next = || u64::from_le_bytes(both.next().unwrap_or_default());
        let (a, b) = (next(), next());
        Ok(Some(match bytes[0] {
            1 => Self::From {
                start: a,
                at: second(b)?,
            },
            2 => Self::Free(u32::try_from(a).map_err(|_| wrong("no picture"))?),
            3 => Self::Now {
                start: a,
                at: second(b)?,
            },
            _ => return Err(wrong("nothing is called that")),
        }))
    }
}

/// Puts numbers behind each other.
#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn byte(mut self, v: impl Into<u8>) -> Self {
        self.0.push(v.into());
        self
    }
    fn four(mut self, v: u32) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn eight(mut self, v: u64) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn time(self, v: f64) -> Self {
        self.eight(v.to_bits())
    }
}

/// Takes them apart again.
struct Rest<'a>(&'a [u8]);

impl Rest<'_> {
    fn some<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let (first, rest) = self
            .0
            .split_first_chunk()
            .ok_or_else(|| wrong("too short"))?;
        self.0 = rest;
        Ok(*first)
    }
    fn byte(&mut self) -> io::Result<u8> {
        Ok(self.some::<1>()?[0])
    }
    fn yes(&mut self) -> io::Result<bool> {
        Ok(self.byte()? != 0)
    }
    fn four(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.some()?))
    }
    fn eight(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.some()?))
    }
    fn time(&mut self) -> io::Result<f64> {
        second(self.eight()?)
    }
}

const FAULTS: [Fault; 3] = [Fault::Broken, Fault::TooLarge, Fault::Unknown];

impl Tell {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        let bytes = Bytes::default();
        let (what, bytes) = match self {
            Self::Ready => (1, bytes),
            Self::Open(facts) => (
                2,
                bytes
                    .four(facts.width)
                    .four(facts.height)
                    .byte(facts.deep)
                    .byte(facts.turn)
                    .time(facts.stretch)
                    .time(facts.long)
                    .time(facts.rate)
                    .byte(facts.has_sound),
            ),
            Self::Picture {
                start,
                slot,
                look,
                at,
            } => (
                3,
                bytes
                    .eight(*start)
                    .four(*slot)
                    .byte(look.matrix as u8)
                    .byte(look.light as u8)
                    .byte(look.full)
                    .byte(look.wide)
                    .time(*at),
            ),
            Self::Sound { start, at, sound } => {
                let mut bytes = bytes.eight(*start).time(*at);
                bytes.0.extend(sound.iter().flat_map(|v| v.to_le_bytes()));
                (4, bytes)
            }
            Self::End { start, at } => (5, bytes.eight(*start).time(*at)),
            Self::Not(fault) => {
                let which = FAULTS.iter().position(|one| one == fault).unwrap_or(0);
                (6, bytes.byte(which as u8))
            }
        };
        let mut all = vec![what];
        all.extend((bytes.0.len() as u32).to_le_bytes());
        all.extend(bytes.0);
        to.write_all(&all)
    }

    pub fn hear(from: &mut impl Read) -> io::Result<Self> {
        let mut head = [0; 5];
        from.read_exact(&mut head)?;
        let long = u32::from_le_bytes([head[1], head[2], head[3], head[4]]);
        if long > LONGEST {
            return Err(wrong("too much at once"));
        }
        let mut bytes = vec![0; long as usize];
        from.read_exact(&mut bytes)?;
        let mut rest = Rest(&bytes);
        let told = match head[0] {
            1 => Self::Ready,
            2 => {
                let facts = Facts {
                    width: rest.four()?,
                    height: rest.four()?,
                    deep: rest.yes()?,
                    turn: rest.byte()?,
                    stretch: rest.time()?,
                    long: rest.time()?,
                    rate: rest.time()?,
                    has_sound: rest.yes()?,
                };
                if !facts.is_fair() {
                    return Err(wrong("no such video"));
                }
                Self::Open(facts)
            }
            3 => Self::Picture {
                start: rest.eight()?,
                slot: rest.four()?,
                look: Look {
                    matrix: match rest.byte()? {
                        0 => Matrix::Bt601,
                        2 => Matrix::Bt2020,
                        _ => Matrix::Bt709,
                    },
                    light: match rest.byte()? {
                        1 => Light::Pq,
                        2 => Light::Hlg,
                        _ => Light::Usual,
                    },
                    full: rest.yes()?,
                    wide: rest.yes()?,
                },
                at: rest.time()?,
            },
            4 => {
                let (start, at) = (rest.eight()?, rest.time()?);
                let (all, left) = std::mem::take(&mut rest.0).as_chunks::<4>();
                if !left.is_empty() || all.len() % 2 != 0 {
                    return Err(wrong("half a sound"));
                }
                let sound = all.iter().map(|v| {
                    // Loud is as loud as it gets, whatever the file says.
                    let v = f32::from_le_bytes(*v);
                    if v.is_finite() { v.clamp(-1., 1.) } else { 0. }
                });
                Self::Sound {
                    start,
                    at,
                    sound: sound.collect(),
                }
            }
            5 => Self::End {
                start: rest.eight()?,
                at: rest.time()?,
            },
            6 => {
                let which = FAULTS.get(rest.byte()? as usize);
                Self::Not(*which.unwrap_or(&Fault::Broken))
            }
            _ => return Err(wrong("nothing is called that")),
        };
        match rest.0 {
            [] => Ok(told),
            _ => Err(wrong("too long")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_is_heard() {
        let facts = Facts {
            width: 1920,
            height: 1080,
            deep: true,
            turn: 3,
            stretch: 1.5,
            long: 61.25,
            rate: 29.97,
            has_sound: true,
        };
        let look = Look {
            matrix: Matrix::Bt2020,
            light: Light::Hlg,
            full: false,
            wide: true,
        };
        let all = [
            Tell::Ready,
            Tell::Open(facts),
            Tell::Picture {
                start: 7,
                slot: 2,
                look,
                at: 1.5,
            },
            Tell::Sound {
                start: 7,
                at: 1.25,
                sound: vec![0.5, -0.25],
            },
            Tell::End { start: 7, at: 61. },
            Tell::Not(Fault::TooLarge),
        ];
        let mut bytes = Vec::new();
        all.iter().for_each(|one| one.send(&mut bytes).unwrap());
        let mut from = &bytes[..];
        for one in all {
            assert_eq!(Tell::hear(&mut from).unwrap(), one);
        }
        let asks = [
            Ask::From { start: 9, at: 2.5 },
            Ask::Free(3),
            Ask::Now { start: 9, at: 2.6 },
        ];
        let mut bytes = Vec::new();
        asks.iter().for_each(|one| one.send(&mut bytes).unwrap());
        let mut from = &bytes[..];
        for one in asks {
            assert_eq!(Ask::hear(&mut from).unwrap(), Some(one));
        }
        assert_eq!(Ask::hear(&mut from).unwrap(), None);
    }

    #[test]
    fn nonsense_is_refused() {
        let hear = |what: u8, bytes: &[u8]| {
            let mut all = vec![what];
            all.extend((bytes.len() as u32).to_le_bytes());
            all.extend(bytes);
            Tell::hear(&mut &all[..])
        };
        assert!(hear(1, &[0]).is_err());
        assert!(hear(4, &[0; 20]).is_err());
        assert!(hear(9, &[]).is_err());
        assert!(Tell::hear(&mut &[4, 255, 255, 255, 255][..]).is_err());
        // Far too wide.
        let mut bytes = Bytes::default().four(1 << 30).four(8).byte(0).byte(0);
        for v in [1., 1., 30.] {
            bytes = bytes.time(v);
        }
        assert!(hear(2, &bytes.byte(0).0).is_err());
        assert!(hear(5, &Bytes::default().eight(1).time(f64::NAN).0).is_err());
    }
}
