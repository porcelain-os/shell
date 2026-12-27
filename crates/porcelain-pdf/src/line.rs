//! What goes between the two programs. Everything the reader says is checked: a harmful file may
//! have taken it over.

use std::io::{self, Read, Write};

use crate::{Fault, Letters, Part, Rect};

/// No page has more letters than this, and no document more pages.
const MOST_LETTERS: usize = 400_000;
const MOST_TEXT: usize = 8 << 20;
pub const MOST_PAGES: usize = 100_000;
const LONGEST_PASSWORD: usize = 1 << 12;
/// No page is larger than this, in points. The rules for PDFs say 14,400.
const LARGEST: f32 = 20_000.; // not a design value
/// A picture isn't larger than this.
const LARGEST_PART: usize = 256 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Open(String),
    Draw(Part),
    Letters(u32),
}

const OK: u8 = 0;
const LOCKED: u8 = 1;
const BROKEN: u8 = 2;

fn number(from: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    from.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn odd() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn count(from: &mut impl Read, most: usize) -> io::Result<usize> {
    let count = number(from)? as usize;
    (count <= most).then_some(count).ok_or_else(odd)
}

fn text(from: &mut impl Read, most: usize) -> io::Result<String> {
    let mut bytes = vec![0; count(from, most)?];
    from.read_exact(&mut bytes)?;
    String::from_utf8(bytes).map_err(|_| odd())
}

fn length(bytes: [u8; 4], most: f32) -> io::Result<f32> {
    let length = f32::from_le_bytes(bytes);
    (length.is_finite() && length.abs() <= most)
        .then_some(length)
        .ok_or_else(odd)
}

fn put_text(to: &mut Vec<u8>, text: &str) {
    to.extend((text.len() as u32).to_le_bytes());
    to.extend(text.as_bytes());
}

impl Ask {
    pub fn send(&self, to: &mut impl Write) -> io::Result<()> {
        let mut out = Vec::new();
        match self {
            Self::Open(password) => {
                out.push(0);
                put_text(&mut out, password);
            }
            Self::Draw(part) => {
                out.push(1);
                let (wide, high) = part.whole;
                for number in [
                    part.page,
                    wide,
                    high,
                    part.x,
                    part.y,
                    part.width,
                    part.height,
                ] {
                    out.extend(number.to_le_bytes());
                }
            }
            Self::Letters(page) => {
                out.push(2);
                out.extend(page.to_le_bytes());
            }
        }
        to.write_all(&out)
    }

    /// None: nobody asks anymore.
    pub fn hear(from: &mut impl Read) -> io::Result<Option<Self>> {
        let mut kind = [0];
        if from.read(&mut kind)? == 0 {
            return Ok(None);
        }
        Ok(Some(match kind[0] {
            0 => Self::Open(text(from, LONGEST_PASSWORD)?),
            1 => {
                let mut next = || number(from);
                let part = Part {
                    page: next()?,
                    whole: (next()?, next()?),
                    x: next()?,
                    y: next()?,
                    width: next()?,
                    height: next()?,
                };
                if part.bytes() > LARGEST_PART {
                    return Err(odd());
                }
                Self::Draw(part)
            }
            2 => Self::Letters(number(from)?),
            _ => return Err(odd()),
        }))
    }
}

pub fn refuse(to: &mut impl Write, fault: Fault) -> io::Result<()> {
    to.write_all(&[if fault == Fault::Locked {
        LOCKED
    } else {
        BROKEN
    }])
}

pub fn send_sizes(to: &mut impl Write, sizes: &[(f32, f32)]) -> io::Result<()> {
    let mut out = vec![OK];
    out.extend((sizes.len() as u32).to_le_bytes());
    for (wide, high) in sizes {
        out.extend(wide.to_le_bytes());
        out.extend(high.to_le_bytes());
    }
    to.write_all(&out)
}

pub fn send_pixels(to: &mut impl Write, pixels: &[u8]) -> io::Result<()> {
    to.write_all(&[OK])?;
    to.write_all(pixels)
}

pub fn send_letters(to: &mut impl Write, letters: &Letters) -> io::Result<()> {
    let mut out = vec![OK];
    put_text(&mut out, &letters.text);
    out.extend((letters.all.len() as u32).to_le_bytes());
    for (end, place) in &letters.all {
        out.extend(end.to_le_bytes());
        for number in [place.x, place.y, place.width, place.height] {
            out.extend(number.to_le_bytes());
        }
    }
    to.write_all(&out)
}

/// What a page's letters may not be more than, for the one who sends them.
pub fn fits(letters: &Letters) -> bool {
    letters.all.len() < MOST_LETTERS && letters.text.len() < MOST_TEXT - 64
}

pub fn may_be(length: f32) -> bool {
    length.is_finite() && length.abs() <= LARGEST
}

fn said_yes(from: &mut impl Read) -> io::Result<Result<(), Fault>> {
    let mut kind = [0];
    from.read_exact(&mut kind)?;
    match kind[0] {
        OK => Ok(Ok(())),
        LOCKED => Ok(Err(Fault::Locked)),
        BROKEN => Ok(Err(Fault::Broken)),
        _ => Err(odd()),
    }
}

pub fn hear_sizes(from: &mut impl Read) -> io::Result<Result<Vec<(f32, f32)>, Fault>> {
    if let Err(fault) = said_yes(from)? {
        return Ok(Err(fault));
    }
    let count = count(from, MOST_PAGES)?;
    let mut bytes = vec![0; count * 8];
    from.read_exact(&mut bytes)?;
    let sizes = bytes.as_chunks::<8>().0.iter().map(|size| {
        let [a, b, c, d, e, f, g, h] = *size;
        let (wide, high) = (
            length([a, b, c, d], LARGEST)?,
            length([e, f, g, h], LARGEST)?,
        );
        (wide >= 1. && high >= 1.)
            .then_some((wide, high))
            .ok_or_else(odd)
    });
    let sizes: Vec<_> = sizes.collect::<io::Result<_>>()?;
    Ok(if sizes.is_empty() {
        Err(Fault::Broken)
    } else {
        Ok(sizes)
    })
}

pub fn hear_pixels(from: &mut impl Read, to: &mut [u8]) -> io::Result<Result<(), Fault>> {
    if let Err(fault) = said_yes(from)? {
        return Ok(Err(fault));
    }
    from.read_exact(to)?;
    Ok(Ok(()))
}

pub fn hear_letters(from: &mut impl Read) -> io::Result<Result<Letters, Fault>> {
    if let Err(fault) = said_yes(from)? {
        return Ok(Err(fault));
    }
    let text = text(from, MOST_TEXT)?;
    let mut bytes = vec![0; count(from, MOST_LETTERS)? * 20];
    from.read_exact(&mut bytes)?;
    let mut before = 0;
    let mut all = Vec::with_capacity(bytes.len() / 20);
    for letter in bytes.as_chunks::<20>().0 {
        let four = |i: usize| [letter[i], letter[i + 1], letter[i + 2], letter[i + 3]];
        let end = u32::from_le_bytes(four(0));
        if end < before || !text.is_char_boundary(end as usize) {
            return Err(odd());
        }
        before = end;
        let place = Rect {
            x: length(four(4), LARGEST)?,
            y: length(four(8), LARGEST)?,
            width: length(four(12), LARGEST)?.max(0.),
            height: length(four(16), LARGEST)?.max(0.),
        };
        all.push((end, place));
    }
    Ok(Ok(Letters { text, all }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_is_heard() {
        let part = Part {
            page: 3,
            whole: (800, 1000),
            x: 20,
            y: 30,
            width: 100,
            height: 200,
        };
        for ask in [
            Ask::Open("heslo ěš".into()),
            Ask::Draw(part),
            Ask::Letters(7),
        ] {
            let mut said = Vec::new();
            ask.send(&mut said).unwrap();
            assert_eq!(Ask::hear(&mut &said[..]).unwrap(), Some(ask));
        }
        assert_eq!(Ask::hear(&mut &[][..]).unwrap(), None);
        let letters = Letters {
            text: "ažb".into(),
            all: [1, 3, 4]
                .map(|end| {
                    let place = Rect {
                        x: end as f32,
                        y: 2.,
                        width: 3.,
                        height: 4.,
                    };
                    (end, place)
                })
                .into(),
        };
        let mut said = Vec::new();
        send_letters(&mut said, &letters).unwrap();
        assert_eq!(hear_letters(&mut &said[..]).unwrap(), Ok(letters));
    }

    #[test]
    fn nonsense_is_refused() {
        // Billions of pages, and hardly a byte of them.
        assert!(hear_sizes(&mut &[OK, 255, 255, 255, 255, 1][..]).is_err());
        let mut said = Vec::new();
        send_sizes(&mut said, &[(f32::NAN, 5.)]).unwrap();
        assert!(hear_sizes(&mut &said[..]).is_err());
        said.clear();
        send_sizes(&mut said, &[(1e9, 5.)]).unwrap();
        assert!(hear_sizes(&mut &said[..]).is_err());
        // Ends in the middle of a letter, or before the one before it.
        for ends in [[2, 3], [3, 1], [3, 9]] {
            let letters = Letters {
                text: "aéé".into(),
                all: ends.map(|end| (end, Rect::default())).into(),
            };
            said.clear();
            send_letters(&mut said, &letters).unwrap();
            assert!(hear_letters(&mut &said[..]).is_err(), "{ends:?}");
        }
        assert!(hear_letters(&mut &[9][..]).is_err());
        let mut part = vec![1];
        for _ in 0..7 {
            part.extend(60_000u32.to_le_bytes());
        }
        assert!(Ask::hear(&mut &part[..]).is_err());
    }
}
