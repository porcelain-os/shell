//! How sizes, days and kinds of files read.

use std::ffi::OsStr;
use std::path::Path;

use chrono::{Local, TimeZone as _};
use porcelain_disks::{Format, Volume};
use porcelain_files_engine::{Count, Kind};

/// "3.8 MB", in the thousands that disks are sold in.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["KB", "MB", "GB", "TB", "PB", "EB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut left = bytes as f64;
    let mut unit = "";
    for next in UNITS {
        left /= 1000.;
        unit = next;
        // What would be rounded to 1000 is one of the next.
        if left < 999.5 {
            break;
        }
    }
    if left < 9.95 {
        format!("{left:.1} {unit}")
    } else {
        format!("{left:.0} {unit}")
    }
}

/// "3.84 MB (3,840,112 bytes)"
pub fn full_size(bytes: u64) -> String {
    let all = thousands(bytes);
    match bytes {
        1 => "1 byte".into(),
        ..1000 => format!("{all} bytes"),
        _ => format!("{} ({all} bytes)", three(bytes)),
    }
}

/// With three digits: "3.84 MB", "48.2 MB", "310 GB".
fn three(bytes: u64) -> String {
    let mut left = bytes as f64;
    let mut units = ["B", "KB", "MB", "GB", "TB", "PB", "EB"].into_iter();
    let mut unit = units.next().unwrap_or_default();
    while left >= 999.5
        && let Some(next) = units.next()
    {
        left /= 1000.;
        unit = next;
    }
    let digits = match left {
        ..9.995 => 2,
        ..99.95 => 1,
        _ => 0,
    };
    format!("{left:.digits$} {unit}")
}

/// "3,840,112"
pub fn thousands(number: u64) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// What a disk gives out at once. These are powers of two: "4 KiB".
pub fn block(bytes: u64) -> String {
    match bytes {
        ..1024 => format!("{bytes} bytes"),
        1024..1_048_576 => format!("{} KiB", bytes / 1024),
        _ => format!("{} MiB", bytes / 1_048_576),
    }
}

/// "21.97 GB", to be typed and changed.
pub fn exact(bytes: u64) -> String {
    let (one, unit) = match bytes {
        0..1_000_000_000 => (1e6, "MB"),
        1_000_000_000..1_000_000_000_000 => (1e9, "GB"),
        _ => (1e12, "TB"),
    };
    let number = format!("{:.2}", bytes as f64 / one);
    let number = number.trim_end_matches('0').trim_end_matches('.');
    format!("{number} {unit}")
}

/// What someone typed: "22", "21.97 GB", "500 MB", "4GiB". Without a unit it is GB.
pub fn bytes(text: &str) -> Option<u64> {
    let text = text.trim();
    let end = text.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','));
    let (number, unit) = text.split_at(end.unwrap_or(text.len()));
    let number: f64 = number.replace(',', ".").parse().ok()?;
    let one = match unit.trim().to_lowercase().as_str() {
        "b" => 1.,
        "k" | "kb" => 1e3,
        "m" | "mb" => 1e6,
        "" | "g" | "gb" => 1e9,
        "t" | "tb" => 1e12,
        "kib" => 1024.,
        "mib" => 1024_f64.powi(2),
        "gib" => 1024_f64.powi(3),
        "tib" => 1024_f64.powi(4),
        _ => return None,
    };
    Some((number * one).round() as u64)
}

pub fn formats(format: Format) -> &'static str {
    match format {
        Format::ExFat => "exFAT",
        Format::Fat32 => "FAT32",
        Format::Ntfs => "NTFS",
        Format::Ext4 => "ext4",
        Format::Btrfs => "Btrfs",
        Format::Xfs => "XFS",
    }
}

/// What a partition is formatted as.
pub fn format(volume: &Volume) -> String {
    if let Some(ours) = Format::of(&volume.kind).filter(|ours| *ours != Format::Fat32) {
        return formats(ours).into();
    }
    match volume.kind.as_str() {
        // FAT12, FAT16 or FAT32.
        "vfat" if volume.version.starts_with("FAT") => return volume.version.clone(),
        "vfat" => "FAT",
        "f2fs" => "F2FS",
        "hfsplus" => "HFS+",
        "apfs" => "APFS",
        "iso9660" => "ISO 9660",
        "udf" => "UDF",
        "crypto_LUKS" if volume.version == "2" => "LUKS2",
        "crypto_LUKS" => "LUKS",
        "LVM2_member" => "LVM",
        "linux_raid_member" => "Linux RAID",
        "" => "Unknown format",
        other => other,
    }
    .into()
}

/// "18 Dec 2026"
pub fn day(seconds: i64) -> String {
    let time = Local.timestamp_opt(seconds, 0).single();
    time.map_or_else(String::new, |time| time.format("%-d %b %Y").to_string())
}

/// "14 Jul 2026, 21:15:32", or "Today, 17:02:10"
pub fn moment(seconds: i64) -> String {
    let Some(time) = Local.timestamp_opt(seconds, 0).single() else {
        return String::new();
    };
    let today = time.date_naive() == Local::now().date_naive();
    let form = if today {
        "Today, %H:%M:%S"
    } else {
        "%-d %b %Y, %H:%M:%S"
    };
    time.format(form).to_string()
}

fn several(count: u64, one: &str) -> String {
    let more = if count == 1 { "" } else { "s" };
    format!("{} {one}{more}", thousands(count))
}

/// "248 files, 12 folders"
pub fn inside(count: &Count) -> String {
    let all = [(count.files, "file"), (count.folders, "folder")];
    let all = all.into_iter().filter(|(count, _)| *count > 0);
    let all: Vec<_> = all.map(|(count, one)| several(count, one)).collect();
    let mut text = all.join(", ");
    if text.is_empty() {
        text = "Nothing".into();
    }
    if count.closed > 0 {
        text += &format!(" ({} can't be read)", several(count.closed, "folder"));
    }
    text
}

/// "2 pictures, 1 folder"
pub fn kinds<'a>(all: impl Iterator<Item = (&'a OsStr, Kind)>) -> String {
    let mut groups: Vec<(&str, u64)> = Vec::new();
    for (name, one) in all {
        let group = match kind(name, one).0 {
            _ if matches!(one, Kind::FolderLink | Kind::FileLink | Kind::BrokenLink) => "link",
            "folder" => "folder",
            "image" => "picture",
            "film" => "video",
            "music" => "music file",
            "package" => "archive",
            "file-text" => "document",
            _ => "other",
        };
        match groups.iter_mut().find(|(known, _)| *known == group) {
            Some((_, count)) => *count += 1,
            None => groups.push((group, 1)),
        }
    }
    groups.sort_by_key(|&(group, count)| (group == "other", std::cmp::Reverse(count)));
    let alone = groups.len() == 1;
    let words = groups.into_iter().map(|(group, count)| match group {
        "other" if alone => several(count, "file"),
        "other" => several(count, "other file"),
        group => several(count, group),
    });
    words.collect::<Vec<_>>().join(", ")
}

pub fn items(count: u64) -> String {
    match count {
        1 => "1 item".into(),
        _ => format!("{count} items"),
    }
}

/// "18 Dec 2026", from how a camera writes it.
pub fn camera_day(text: &str) -> Option<String> {
    let day = chrono::NaiveDate::parse_from_str(text.get(..10)?, "%Y:%m:%d").ok()?;
    Some(day.format("%-d %b %Y").to_string())
}

/// "about 2 minutes left"
pub fn left(seconds: f64) -> String {
    match seconds {
        s if s < 10. => "a few seconds left".into(),
        s if s < 55. => format!("about {:.0} seconds left", (s / 10.).round() * 10.),
        s if s < 90. => "about a minute left".into(),
        s if s < 3300. => format!("about {:.0} minutes left", s / 60.),
        s if s < 5400. => "about an hour left".into(),
        s => format!("about {:.0} hours left", s / 3600.),
    }
}

/// The icon for something, and what it is.
pub fn kind(name: &OsStr, kind: Kind) -> (&'static str, String) {
    match kind {
        Kind::Folder | Kind::FolderLink => return ("folder", "Folder".into()),
        Kind::BrokenLink => return ("link", "Broken link".into()),
        Kind::Other => return ("file", "Special file".into()),
        Kind::File | Kind::FileLink => {}
    }
    let ending = ending(name);
    if let Some((icon, what)) = known(&ending) {
        return (icon, what.into());
    }
    match ending.len() {
        1..=5 => ("file", format!("{} file", ending.to_uppercase())),
        _ => ("file", "File".into()),
    }
}

fn ending(name: &OsStr) -> String {
    let ending = Path::new(name).extension().unwrap_or_default();
    ending.to_string_lossy().to_lowercase()
}

/// A name without its ending, if that only says again what the icon does. Something that isn't what
/// its name still says keeps it, like `photo.jpg.sh`.
pub fn without_ending(name: &OsStr, kind: Kind) -> &OsStr {
    let stem = |name| Path::new(name).file_stem().unwrap_or(name);
    if !matches!(kind, Kind::File | Kind::FileLink) || known(&ending(name)).is_none() {
        return name;
    }
    let left = stem(name);
    match ending(left).as_str() {
        "tar" => stem(left),
        inner if known(inner).is_some() => name,
        _ => left,
    }
}

/// The endings with an icon or words of their own.
fn known(ending: &str) -> Option<(&'static str, &'static str)> {
    Some(match ending {
        "jpg" | "jpeg" => ("image", "JPEG picture"),
        "png" => ("image", "PNG picture"),
        "gif" => ("image", "GIF picture"),
        "svg" => ("image", "SVG picture"),
        "webp" => ("image", "WebP picture"),
        "heic" | "heif" => ("image", "HEIC picture"),
        "avif" => ("image", "AVIF picture"),
        "bmp" | "tif" | "tiff" | "raw" | "dng" | "cr2" | "nef" | "arw" => ("image", "Picture"),
        "mp4" | "m4v" => ("film", "MP4 video"),
        "mkv" => ("film", "MKV video"),
        "mov" | "webm" | "avi" | "mpg" | "mpeg" | "wmv" => ("film", "Video"),
        "mp3" => ("music", "MP3 music"),
        "flac" => ("music", "FLAC music"),
        "ogg" | "opus" | "wav" | "m4a" | "aac" | "aiff" | "wma" => ("music", "Music"),
        "zip" => ("package", "Zip archive"),
        "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "txz" | "bz2" | "zst" | "cab" | "lha" => {
            ("package", "Archive")
        }
        "iso" | "img" => ("package", "Disk image"),
        "rpm" | "deb" | "flatpak" | "flatpakref" => ("package", "Package"),
        "pdf" => ("file-text", "PDF document"),
        "txt" | "log" => ("file-text", "Text"),
        "md" => ("file-text", "Markdown text"),
        "doc" | "docx" | "odt" | "rtf" | "pages" => ("file-text", "Document"),
        "xls" | "xlsx" | "ods" | "csv" | "numbers" => ("file-text", "Spreadsheet"),
        "ppt" | "pptx" | "odp" | "key" => ("file-text", "Presentation"),
        "epub" => ("file-text", "Book"),
        "htm" | "html" => ("globe", "Web page"),
        "sh" => ("terminal", "Script"),
        "ttf" | "otf" | "woff" | "woff2" => ("type", "Font"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_without_endings() {
        let all = [
            ("cabin.jpg", "cabin"),
            ("Cabin.JPG", "Cabin"),
            ("photos.tar.gz", "photos"),
            // Not an ending, or one nobody knows.
            ("notes v1.2 draft", "notes v1.2 draft"),
            ("porcelain.toml", "porcelain.toml"),
            (".txt", ".txt"),
            ("no ending", "no ending"),
            // It would look like a picture.
            ("photo.jpg.sh", "photo.jpg.sh"),
            ("a.b.txt", "a.b"),
        ];
        for (name, shown) in all {
            assert_eq!(without_ending(name.as_ref(), Kind::File), shown);
        }
        let folder = "summer.jpg".as_ref();
        assert_eq!(without_ending(folder, Kind::Folder), folder);
    }

    #[test]
    fn sizes() {
        let all = [
            (0, "0 B"),
            (999, "999 B"),
            (1000, "1.0 KB"),
            (3_840_000, "3.8 MB"),
            (9_960_000, "10 MB"),
            (860_400, "860 KB"),
            (999_600, "1.0 MB"),
            (214_000_000_000, "214 GB"),
            (u64::MAX, "18 EB"),
        ];
        for (bytes, text) in all {
            assert_eq!(size(bytes), text);
        }
    }

    #[test]
    fn full_sizes() {
        let all = [
            (0, "0 bytes"),
            (1, "1 byte"),
            (999, "999 bytes"),
            (1000, "1.00 KB (1,000 bytes)"),
            (3_840_112, "3.84 MB (3,840,112 bytes)"),
            (9_996_000, "10.0 MB (9,996,000 bytes)"),
            (48_206_331, "48.2 MB (48,206,331 bytes)"),
            (999_600, "1.00 MB (999,600 bytes)"),
        ];
        for (bytes, text) in all {
            assert_eq!(full_size(bytes), text);
        }
        assert_eq!(block(131_072), "128 KiB");
    }

    #[test]
    fn what_is_inside() {
        let count = |files, folders, closed| Count {
            files,
            folders,
            closed,
            ..Count::default()
        };
        assert_eq!(inside(&count(1248, 1, 0)), "1,248 files, 1 folder");
        assert_eq!(inside(&count(0, 0, 0)), "Nothing");
        assert_eq!(
            inside(&count(1, 2, 1)),
            "1 file, 2 folders (1 folder can't be read)"
        );
        let all = [
            ("Norway", Kind::Folder),
            ("a.jpg", Kind::File),
            ("b.png", Kind::File),
            ("Makefile", Kind::File),
        ];
        let all = all.iter().map(|(name, kind)| (OsStr::new(name), *kind));
        assert_eq!(kinds(all), "2 pictures, 1 folder, 1 other file");
    }

    #[test]
    fn typed_sizes() {
        let all = [
            ("22", 22_000_000_000),
            (" 21,97 gb", 21_970_000_000),
            ("500MB", 500_000_000),
            ("4 GiB", 4 << 30),
        ];
        for (text, size) in all {
            assert_eq!(bytes(text), Some(size), "{text}");
        }
        for text in ["", "GB", "1.2.3", "5 apples", "-5"] {
            assert_eq!(bytes(text), None, "{text}");
        }
        assert_eq!(exact(20_000_000_000), "20 GB");
        assert_eq!(exact(21_973_000_000), "21.97 GB");
        assert_eq!(exact(8 << 20), "8.39 MB");
    }

    #[test]
    fn days() {
        let day = camera_day("2026:12:08 08:41:07");
        assert_eq!(day.as_deref(), Some("8 Dec 2026"));
        // What cameras without a clock write.
        assert_eq!(camera_day("0000:00:00 00:00:00"), None);
        assert_eq!(camera_day("é"), None);
    }

    #[test]
    fn each_kind() {
        let what = |name: &str| kind(name.as_ref(), Kind::File);
        assert_eq!(what("a.JPG"), ("image", "JPEG picture".into()));
        assert_eq!(what("a.xyz"), ("file", "XYZ file".into()));
        assert_eq!(what("Makefile"), ("file", "File".into()));
        assert_eq!(what("notes.something"), ("file", "File".into()));
        // A folder may have a dot in its name.
        assert_eq!(kind("a.jpg".as_ref(), Kind::Folder).0, "folder");
    }
}
