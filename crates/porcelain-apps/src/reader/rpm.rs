//! .rpm: a lead, a signature, a head with everything about the package, and a packed cpio archive.

use std::io::{BufRead, Read, copy, sink};

use anyhow::{Context as _, bail, ensure};

use super::{About, Finds, Kind, unpacked};

/// How much follows after the signature. Its numbers are others than the head's.
const SIZE: u32 = 1000;
const LONG_SIZE: u32 = 270;

const NAME: u32 = 1000;
const VERSION: u32 = 1001;
const RELEASE: u32 = 1002;
const MACHINE: u32 = 1022;
const NEEDS: u32 = 1049;
const FILE_NAMES: u32 = 1117;
const PACKED: u32 = 1125;

/// Heads with very many files are a few megabytes.
const LARGEST_HEAD: usize = 64 << 20;
/// What a path or the target of a link can take.
const LONGEST_NAME: u64 = 4096;

fn four(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0, |all, &byte| all << 8 | u32::from(byte))
}

/// One of the two blocks of facts: numbers, and where in the data each stands.
struct Head {
    /// What it is, its type, where it starts, and how many there are.
    index: Vec<[u32; 4]>,
    data: Vec<u8>,
}

impl Head {
    fn read(file: &mut impl Read) -> anyhow::Result<Self> {
        let mut start = [0; 16];
        file.read_exact(&mut start)?;
        ensure!(start[..3] == [0x8e, 0xad, 0xe8], "a broken head");
        let (count, size) = (four(&start[8..12]) as usize, four(&start[12..]) as usize);
        ensure!(
            count <= LARGEST_HEAD / 16 && size <= LARGEST_HEAD,
            "too much"
        );
        let mut index = Vec::new();
        for _ in 0..count {
            let mut entry = [0; 16];
            file.read_exact(&mut entry)?;
            index.push([0, 4, 8, 12].map(|at| four(&entry[at..at + 4])));
        }
        let mut data = vec![0; size];
        file.read_exact(&mut data)?;
        Ok(Self { index, data })
    }

    fn size(&self) -> usize {
        self.index.len() * 16 + self.data.len()
    }

    /// A number of so many bytes.
    fn number(&self, tag: u32, bytes: usize) -> Option<u64> {
        let entry = self.index.iter().find(|entry| entry[0] == tag)?;
        let data = self.data.get(entry[2] as usize..)?.get(..bytes)?;
        Some(data.iter().fold(0, |all, &byte| all << 8 | u64::from(byte)))
    }

    /// Text, one or more. Types 6, 8 and 9 are text.
    fn texts(&self, tag: u32) -> impl Iterator<Item = &str> {
        let mut index = self.index.iter();
        let found = index.find(|entry| entry[0] == tag && matches!(entry[1], 6 | 8 | 9));
        let (at, count) = found.map_or((0, 0), |entry| (entry[2] as usize, entry[3] as usize));
        let data = self.data.get(at..).unwrap_or_default();
        let all = data.split(|&byte| byte == 0).take(count);
        all.map(|bytes| std::str::from_utf8(bytes).unwrap_or_default())
    }

    fn text(&self, tag: u32) -> Option<&str> {
        self.texts(tag).next().filter(|text| !text.is_empty())
    }
}

pub fn look(mut file: impl BufRead, length: u64, finds: &mut Finds) -> anyhow::Result<()> {
    file.read_exact(&mut [0; 96])?;
    let signature = Head::read(&mut file)?;
    // The next one starts at a multiple of eight.
    let odd = (8 - signature.size() % 8) % 8;
    file.read_exact(&mut [0; 8][..odd])?;
    // A download that stopped halfway should be noticed at once.
    let rest = signature.number(LONG_SIZE, 8).or(signature.number(SIZE, 4));
    let start = (96 + 16 + signature.size() + odd) as u64;
    let is_whole = rest.is_none_or(|rest| start.saturating_add(rest) <= length);
    ensure!(is_whole, "a part of it is missing");
    let head = Head::read(&mut file)?;
    let is_driver = |name: &str| name.ends_with(".ko") || name.ends_with(".ko.xz");
    finds.about(About {
        kind: Kind::Fedora,
        package: head.text(NAME).context("no name")?.to_owned(),
        version: [head.text(VERSION), head.text(RELEASE)]
            .map(Option::unwrap_or_default)
            .join("-"),
        machine: head.text(MACHINE).unwrap_or("noarch").to_owned(),
        driver: head.texts(FILE_NAMES).any(is_driver)
            || head
                .texts(NEEDS)
                .any(|need| matches!(need, "dkms" | "akmods")),
    })?;
    let how = head.text(PACKED).unwrap_or("gzip").to_owned();
    drop(head);
    files(unpacked(file, &how)?, finds)
}

fn files(mut archive: impl Read, finds: &mut Finds) -> anyhow::Result<()> {
    loop {
        let mut head = [0; 110];
        archive.read_exact(&mut head)?;
        match &head[..6] {
            b"070701" | b"070702" => {}
            // Packages with files above 4 GB have another head, without sizes: no picture then.
            b"07070X" => return Ok(()),
            _ => bail!("a broken archive"),
        }
        let number = |i: usize| -> anyhow::Result<u64> {
            let text = std::str::from_utf8(&head[6 + 8 * i..14 + 8 * i])?;
            Ok(u64::from_str_radix(text, 16)?)
        };
        let (mode, size, length) = (number(1)?, number(6)?, number(11)?);
        ensure!(length <= LONGEST_NAME, "a name that is too long");
        let mut name = vec![0; length as usize];
        archive.read_exact(&mut name)?;
        skip(&mut archive, 110 + length)?;
        let name = String::from_utf8_lossy(&name);
        let name = name.trim_end_matches('\0');
        if name == "TRAILER!!!" {
            return Ok(());
        }
        let mut content = (&mut archive).take(size);
        match mode & 0o170_000 {
            0o100_000 => finds.file(name, size, &mut content)?,
            0o120_000 if size <= LONGEST_NAME => {
                let mut target = Vec::new();
                content.read_to_end(&mut target)?;
                finds.link(name, &String::from_utf8_lossy(&target));
            }
            _ => {}
        }
        if finds.done {
            return Ok(());
        }
        copy(&mut content, &mut sink())?;
        skip(&mut archive, size)?;
    }
}

/// Everything starts at a multiple of four.
fn skip(archive: &mut impl Read, size: u64) -> anyhow::Result<()> {
    let odd = (size % 4) as usize;
    if odd > 0 {
        archive.read_exact(&mut [0; 4][..4 - odd])?;
    }
    Ok(())
}
