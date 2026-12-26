//! Turning a photo for good. Cameras store photos lying down with a note which side is up; turning
//! one changes only this note, so nothing is lost and every other program shows it right, too.

use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;

/// How a JPEG has to change.
#[derive(Debug, PartialEq, Eq)]
enum Change {
    /// The note is there: these two bytes are the new one.
    Note(usize, [u8; 2]),
    /// The part of the file from here, so long, becomes this one.
    Part(usize, usize, Vec<u8>),
}

/// Turns it so many quarters to the right. False if this kind of file can't, or it isn't allowed:
/// then it's only turned while it is open.
pub fn turn(path: &Path, quarters: u32) -> bool {
    let Ok(path) = fs::canonicalize(path) else {
        return false;
    };
    if !is_jpeg(&path) {
        return false;
    }
    let Some(change) = fs::read(&path).ok().and_then(|bytes| {
        let change = change(&bytes, quarters)?;
        Some(match change {
            Change::Part(at, length, part) => {
                Err([&bytes[..at], &part, &bytes[at + length..]].concat())
            }
            Change::Note(at, note) => Ok((at, note)),
        })
    }) else {
        return false;
    };
    let turned = match change {
        // Two bytes next to each other: nothing can go wrong in between.
        Ok((at, note)) => OpenOptions::new()
            .write(true)
            .open(&path)
            .and_then(|mut file| {
                file.seek(SeekFrom::Start(at as u64))?;
                file.write_all(&note)?;
                file.sync_all()
            }),
        Err(bytes) => porcelain_text::file::replace(&path, &bytes)
            .map(|_| ())
            .map_err(|_| std::io::ErrorKind::Other.into()),
    };
    if let Err(err) = &turned {
        log::info!("{} stays as it was: {err}", path.display());
    }
    turned.is_ok()
}

fn is_jpeg(path: &Path) -> bool {
    let mut start = [0; 3];
    let read = File::open(path).and_then(|mut file| file.read_exact(&mut start));
    read.is_ok() && start == [0xff, 0xd8, 0xff]
}

/// Which note comes after this one, a quarter further to the right. From 1 to 8, as cameras count:
/// the first four of these turn, the others are mirrored as well.
fn further(note: u16) -> u16 {
    match note {
        6 => 3,
        3 => 8,
        8 => 1,
        2 => 7,
        7 => 4,
        4 => 5,
        5 => 2,
        _ => 6,
    }
}

fn after(note: u16, quarters: u32) -> u16 {
    (0..quarters % 4).fold(note, |note, _| further(note))
}

const NAME: &[u8] = b"Exif\0\0";
const ORIENTATION: u16 = 0x0112;

fn change(jpeg: &[u8], quarters: u32) -> Option<Change> {
    let mut at = 2;
    // After the first part of these it's usually the camera's.
    let mut room = 2;
    loop {
        let (&[0xff, kind], rest) = jpeg.get(at..)?.split_first_chunk()? else {
            return None;
        };
        // 0xff may be repeated.
        if kind == 0xff {
            at += 1;
            continue;
        }
        let length = usize::from(u16::from_be_bytes(*rest.first_chunk()?));
        let inside = rest.get(2..length)?;
        match kind {
            0xe1 if inside.starts_with(NAME) => {
                return noted(inside.get(NAME.len()..)?, at + 4 + NAME.len(), quarters);
            }
            // The one that says it's a JPEG has to stay the first.
            0xe0 => room = at + 2 + length,
            // The picture begins.
            0xda | 0xd9 => {
                let mut tiff = b"MM\0\x2a\0\0\0\x08\0\x01".to_vec();
                tiff.extend(entry(false, after(1, quarters)));
                tiff.extend([0; 4]);
                return Some(Change::Part(room, 0, part(&tiff)?));
            }
            _ => {}
        }
        at += 2 + length;
    }
}

/// The list of a camera's notes, with this one in it. `from` is where it is in the file.
fn noted(tiff: &[u8], from: usize, quarters: u32) -> Option<Change> {
    let little = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let short = |at: usize| {
        let bytes = *tiff.get(at..)?.first_chunk()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let long = |at: usize| {
        let bytes = *tiff.get(at..)?.first_chunk()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    let list = long(4)? as usize;
    let count = usize::from(short(list)?);
    let first = list.checked_add(2)?;
    for i in 0..count {
        let at = first + i * 12;
        // One number of two bytes, as it should be. Everything else would be a broken file.
        if short(at)? == ORIENTATION {
            if (short(at + 2)?, long(at + 4)?) != (3, 1) {
                return None;
            }
            let note = after(short(at + 8)?, quarters);
            let bytes = if little {
                note.to_le_bytes()
            } else {
                note.to_be_bytes()
            };
            return Some(Change::Note(from + at + 8, bytes));
        }
    }
    // A list with one more, at the end. What the others point to stays where it is.
    let end = first + count * 12;
    let old = tiff.get(first..end)?;
    let next = tiff.get(end..end + 4)?;
    let before = (0..count)
        .take_while(|i| short(first + i * 12).is_some_and(|tag| tag < ORIENTATION))
        .count();
    let mut new = tiff.to_vec();
    new.resize(new.len().next_multiple_of(2), 0);
    let place = u32::try_from(new.len()).ok()?;
    let more = u16::try_from(count + 1).ok()?;
    new[4..8].copy_from_slice(&if little {
        place.to_le_bytes()
    } else {
        place.to_be_bytes()
    });
    new.extend(if little {
        more.to_le_bytes()
    } else {
        more.to_be_bytes()
    });
    new.extend(&old[..before * 12]);
    new.extend(entry(little, after(1, quarters)));
    new.extend(&old[before * 12..]);
    new.extend(next);
    let start = from - NAME.len() - 4;
    Some(Change::Part(
        start,
        4 + NAME.len() + tiff.len(),
        part(&new)?,
    ))
}

/// The note as it stands in the list.
fn entry(little: bool, note: u16) -> [u8; 12] {
    let mut entry = [0; 12];
    let mut put = |at: usize, value: u16| {
        let bytes = if little {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        };
        entry[at..at + 2].copy_from_slice(&bytes);
    };
    put(0, ORIENTATION);
    put(2, 3);
    put(if little { 4 } else { 6 }, 1);
    put(8, note);
    entry
}

/// With its name and length around it. None if it is too long for one.
fn part(tiff: &[u8]) -> Option<Vec<u8>> {
    let length = u16::try_from(2 + NAME.len() + tiff.len()).ok()?;
    Some([&[0xff, 0xe1], &length.to_be_bytes()[..], NAME, tiff].concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageEncoder as _;

    /// A photo, with these notes of the camera.
    fn jpeg(exif: Option<Vec<u8>>) -> Vec<u8> {
        let picture = image::RgbImage::from_fn(40, 20, |x, _| image::Rgb([x as u8 * 6, 90, 20]));
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        if let Some(exif) = exif {
            encoder.set_exif_metadata(exif).unwrap();
        }
        picture.write_with_encoder(encoder).unwrap();
        bytes
    }

    fn notes(little: bool, note: Option<u16>) -> Vec<u8> {
        use exif::{Field, In, Tag, Value};
        let mut fields = vec![
            (Tag::Make, Value::Ascii(vec![b"Porcelain".to_vec()])),
            (Tag::XResolution, Value::Rational(vec![(72, 1).into()])),
            (
                Tag::DateTimeOriginal,
                Value::Ascii(vec![b"2026:12:18 08:41:07".to_vec()]),
            ),
        ];
        if let Some(note) = note {
            fields.push((Tag::Orientation, Value::Short(vec![note])));
        }
        let fields: Vec<_> = fields
            .into_iter()
            .map(|(tag, value)| Field {
                tag,
                ifd_num: In::PRIMARY,
                value,
            })
            .collect();
        let mut writer = exif::experimental::Writer::new();
        fields.iter().for_each(|field| writer.push_field(field));
        let mut out = std::io::Cursor::new(Vec::new());
        writer.write(&mut out, little).unwrap();
        out.into_inner()
    }

    fn turned(bytes: &[u8], quarters: u32) -> Vec<u8> {
        match change(bytes, quarters).expect("it can be turned") {
            Change::Note(at, note) => [&bytes[..at], &note, &bytes[at + 2..]].concat(),
            Change::Part(at, length, part) => [&bytes[..at], &part, &bytes[at + length..]].concat(),
        }
    }

    fn read(bytes: &[u8]) -> exif::Exif {
        let mut from = std::io::Cursor::new(bytes);
        exif::Reader::new().read_from_container(&mut from).unwrap()
    }

    fn note(bytes: &[u8]) -> u32 {
        let exif = read(bytes);
        let field = exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY);
        field.unwrap().value.get_uint(0).unwrap()
    }

    #[test]
    fn only_the_note_changes() {
        for little in [true, false] {
            for (was, is) in [
                (1, 6),
                (6, 3),
                (3, 8),
                (8, 1),
                (2, 7),
                (7, 4),
                (4, 5),
                (5, 2),
            ] {
                let bytes = jpeg(Some(notes(little, Some(was))));
                let new = turned(&bytes, 1);
                assert_eq!(note(&new), is);
                assert_eq!(new.len(), bytes.len());
                let off = new.iter().zip(&bytes).filter(|(a, b)| a != b).count();
                assert_eq!(off, 1, "{was}");
                assert_eq!(note(&turned(&new, 3)), u32::from(was), "back again");
            }
        }
    }

    #[test]
    fn one_without_the_note_gets_it_and_keeps_the_others() {
        for exif in [None, Some(notes(true, None)), Some(notes(false, None))] {
            let had = exif.is_some();
            let bytes = jpeg(exif);
            let new = turned(&bytes, 1);
            assert_eq!(note(&new), 6);
            let exif = read(&new);
            for (tag, words) in [
                (exif::Tag::Make, "\"Porcelain\""),
                (exif::Tag::XResolution, "72"),
                (exif::Tag::DateTimeOriginal, "2026-12-18 08:41:07"),
            ] {
                let field = exif.get_field(tag, exif::In::PRIMARY);
                let field = field.map(|field| field.display_value().to_string());
                assert_eq!(field.as_deref(), had.then_some(words));
            }
            // The picture itself is the same, byte for byte.
            let picture = |bytes: &[u8]| {
                let start = bytes
                    .windows(2)
                    .position(|two| two == [0xff, 0xdb])
                    .unwrap();
                bytes[start..].to_vec()
            };
            assert_eq!(picture(&new), picture(&bytes));
            assert_eq!(note(&turned(&new, 1)), 3, "and from then on it is there");
            assert!(image::load_from_memory(&new).is_ok());
        }
    }

    #[test]
    fn broken_ones_are_left_alone() {
        let bytes = jpeg(Some(notes(true, Some(1))));
        for end in 0..200 {
            let _ = change(&bytes[..end], 1);
        }
        for at in 0..200 {
            for value in [0, 0x7f, 0xff] {
                let mut broken = bytes.clone();
                broken[at] = value;
                let _ = change(&broken, 1);
            }
        }
        assert_eq!(change(&bytes[..30], 1), None);
        assert_eq!(change(b"\xff\xd8\xff", 1), None);
    }
}
