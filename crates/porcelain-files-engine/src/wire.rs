//! How the engine's words are written down to go to another program and back. Names can be any
//! bytes, so they are written as in web addresses.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Fault;
use crate::trash::{decode, encode};

fn read<E: serde::de::Error>(text: &str) -> Result<OsString, E> {
    if text.is_empty() {
        return Ok(OsString::new());
    }
    decode(text.as_bytes()).ok_or_else(|| E::custom("not a name"))
}

pub mod path {
    use super::*;

    pub fn serialize<S: Serializer>(path: &Path, to: S) -> Result<S::Ok, S::Error> {
        encode(path.as_os_str().as_bytes()).serialize(to)
    }

    pub fn deserialize<'a, D: Deserializer<'a>>(from: D) -> Result<PathBuf, D::Error> {
        Ok(read::<D::Error>(&String::deserialize(from)?)?.into())
    }
}

pub mod paths {
    use super::*;

    pub fn serialize<S: Serializer>(paths: &[PathBuf], to: S) -> Result<S::Ok, S::Error> {
        to.collect_seq(paths.iter().map(|path| encode(path.as_os_str().as_bytes())))
    }

    pub fn deserialize<'a, D: Deserializer<'a>>(from: D) -> Result<Vec<PathBuf>, D::Error> {
        let all = Vec::<String>::deserialize(from)?;
        all.iter()
            .map(|text| Ok(read::<D::Error>(text)?.into()))
            .collect()
    }
}

pub mod maybe_path {
    use super::*;

    pub fn serialize<S: Serializer>(path: &Option<PathBuf>, to: S) -> Result<S::Ok, S::Error> {
        let text = path
            .as_ref()
            .map(|path| encode(path.as_os_str().as_bytes()));
        text.serialize(to)
    }

    pub fn deserialize<'a, D: Deserializer<'a>>(from: D) -> Result<Option<PathBuf>, D::Error> {
        let text = Option::<String>::deserialize(from)?;
        text.map(|text| Ok(read::<D::Error>(&text)?.into()))
            .transpose()
    }
}

pub mod name {
    use super::*;

    pub fn serialize<S: Serializer>(name: &OsStr, to: S) -> Result<S::Ok, S::Error> {
        encode(name.as_bytes()).serialize(to)
    }

    pub fn deserialize<'a, D: Deserializer<'a>>(from: D) -> Result<Box<OsStr>, D::Error> {
        Ok(read::<D::Error>(&String::deserialize(from)?)?.into())
    }
}

/// The last part is the number the system gave an error, for one we have no word for.
#[derive(Serialize, Deserialize)]
struct Words(String, u64, u64, Option<i32>);

type Plain = (&'static str, fn() -> Fault);

const PLAIN: [Plain; 17] = [
    ("stopped", || Fault::Stopped),
    ("disk gone", || Fault::DiskGone),
    ("unreadable", || Fault::Unreadable),
    ("read-only", || Fault::ReadOnly),
    ("not allowed", || Fault::NotAllowed),
    ("gone", || Fault::Gone),
    ("changed", || Fault::Changed),
    ("in use", || Fault::InUse),
    ("into itself", || Fault::IntoItself),
    ("name taken", || Fault::NameTaken),
    ("bad name", || Fault::BadName),
    ("too big", || Fault::TooBig),
    ("not on this disk", || Fault::NotOnThisDisk),
    ("too deep", || Fault::TooDeep),
    ("not a file", || Fault::NotAFile),
    ("disk inside", || Fault::DiskInside),
    ("no trash", || Fault::NoTrash),
];

impl Serialize for Fault {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let same = |other: &Fault| std::mem::discriminant(self) == std::mem::discriminant(other);
        let plain = PLAIN.iter().find(|(_, fault)| same(&fault()));
        match (self, plain) {
            (Fault::NoSpace { needed, free }, _) => {
                Words("no space".into(), *needed, *free, None).serialize(to)
            }
            (Fault::Other(error), _) => {
                Words(error.to_string(), 0, 0, error.raw_os_error()).serialize(to)
            }
            (_, Some((word, _))) => Words((*word).into(), 0, 0, None).serialize(to),
            (fault, None) => Words(fault.to_string(), 0, 0, None).serialize(to),
        }
    }
}

impl<'a> Deserialize<'a> for Fault {
    fn deserialize<D: Deserializer<'a>>(from: D) -> Result<Self, D::Error> {
        let Words(word, needed, free, number) = Words::deserialize(from)?;
        if let Some(number) = number {
            return Ok(Fault::Other(io::Error::from_raw_os_error(number)));
        }
        if word == "no space" {
            return Ok(Fault::NoSpace { needed, free });
        }
        let plain = PLAIN.iter().find(|(known, _)| *known == word);
        Ok(match plain {
            Some((_, fault)) => fault(),
            None => Fault::Other(io::Error::other(word)),
        })
    }
}

/// When something was thrown away, as the trash itself writes it.
pub mod when {
    use super::*;
    use chrono::NaiveDateTime;

    pub fn serialize<S: Serializer>(
        when: &Option<NaiveDateTime>,
        to: S,
    ) -> Result<S::Ok, S::Error> {
        let text = when.map(|when| when.format(crate::trash::TIME).to_string());
        text.serialize(to)
    }

    pub fn deserialize<'a, D: Deserializer<'a>>(
        from: D,
    ) -> Result<Option<NaiveDateTime>, D::Error> {
        let text = Option::<String>::deserialize(from)?;
        text.map(|text| NaiveDateTime::parse_from_str(&text, crate::trash::TIME))
            .transpose()
            .map_err(D::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt as _;

    #[derive(Serialize, Deserialize)]
    struct Two(#[serde(with = "path")] PathBuf, Fault);

    #[test]
    fn there_and_back() {
        let odd = PathBuf::from(OsString::from_vec(b"/a \"b\"/\xff\n%".to_vec()));
        for (_, fault) in PLAIN {
            let text = serde_json::to_string(&Two(odd.clone(), fault())).unwrap();
            assert!(!text.contains('\n'));
            let back: Two = serde_json::from_str(&text).unwrap();
            assert_eq!(back.0, odd);
            assert_eq!(back.1.to_string(), fault().to_string());
        }
        let full = Fault::NoSpace { needed: 7, free: 3 };
        let back: Fault = serde_json::from_str(&serde_json::to_string(&full).unwrap()).unwrap();
        assert!(matches!(back, Fault::NoSpace { needed: 7, free: 3 }));
        let odd = Fault::Other(io::Error::from_raw_os_error(40));
        let back: Fault = serde_json::from_str(&serde_json::to_string(&odd).unwrap()).unwrap();
        assert_eq!(back.to_string(), odd.to_string());
    }
}
