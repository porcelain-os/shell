//! How sizes, days and kinds of files read.

use std::ffi::OsStr;
use std::path::Path;

use chrono::{Local, TimeZone as _};
use porcelain_files_engine::Kind;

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

/// "18 Dec 2026"
pub fn day(seconds: i64) -> String {
    let time = Local.timestamp_opt(seconds, 0).single();
    time.map_or_else(String::new, |time| time.format("%-d %b %Y").to_string())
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
    let ending = Path::new(name).extension().unwrap_or_default();
    let ending = ending.to_string_lossy().to_lowercase();
    let (icon, what) = match ending.as_str() {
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
        "" => ("file", "File"),
        long if long.len() > 5 => ("file", "File"),
        other => return ("file", format!("{} file", other.to_uppercase())),
    };
    (icon, what.into())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn days() {
        let day = camera_day("2026:12:08 08:41:07");
        assert_eq!(day.as_deref(), Some("8 Dec 2026"));
        // What cameras without a clock write.
        assert_eq!(camera_day("0000:00:00 00:00:00"), None);
        assert_eq!(camera_day("é"), None);
    }

    #[test]
    fn kinds() {
        let what = |name: &str| kind(name.as_ref(), Kind::File);
        assert_eq!(what("a.JPG"), ("image", "JPEG picture".into()));
        assert_eq!(what("a.xyz"), ("file", "XYZ file".into()));
        assert_eq!(what("Makefile"), ("file", "File".into()));
        assert_eq!(what("notes.something"), ("file", "File".into()));
        // A folder may have a dot in its name.
        assert_eq!(kind("a.jpg".as_ref(), Kind::Folder).0, "folder");
    }
}
