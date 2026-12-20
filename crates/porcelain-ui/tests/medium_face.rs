//! Red Hat Display's Medium face declares a weight near SemiBold, so asking fontconfig for
//! Medium used to give Regular. `data/fontconfig/62-porcelain-redhat-weights.conf` corrects the
//! weights; this checks that, with that rule, Medium text really draws heavier.
//!
//! Its own test binary (so its own process): fontconfig reads `FONTCONFIG_FILE` once, before
//! the first text is drawn.

use std::path::Path;

use porcelain_ui::paint::{TextStyle, text};
use porcelain_ui::theme::Color;

/// A fontconfig setup with only the system fonts and our rule, and a fresh cache, so the rule
/// applies when the fonts are scanned.
fn use_porcelain_fontconfig() {
    let dir = std::env::temp_dir().join(format!("porcelain-fontconfig-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rule = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../data/fontconfig/62-porcelain-redhat-weights.conf")
        .canonicalize()
        .unwrap();
    let conf = dir.join("fonts.conf");
    std::fs::write(
        &conf,
        format!(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
             <fontconfig><dir>/usr/share/fonts</dir><cachedir>{}</cachedir>\
             <include>{}</include></fontconfig>\n",
            dir.join("cache").display(),
            rule.display()
        ),
    )
    .unwrap();
    // SAFETY: this test binary has a single test, which sets it before any thread or font use.
    unsafe { std::env::set_var("FONTCONFIG_FILE", &conf) };
}

/// Total ink (alpha) of "Terminal" with the first `bold` bytes in the Medium face.
fn ink(bold: Option<(usize, usize)>) -> u64 {
    let style = TextStyle {
        bold,
        ..TextStyle::default()
    };
    let mut image = text("Terminal", 14., 2., Color::hex(0), style)
        .unwrap()
        .image;
    let (w, stride) = (image.width() as usize, image.stride() as usize);
    let data = image.data().unwrap();
    data.chunks(stride)
        .flat_map(|row| row[..w * 4].chunks(4).map(|p| u64::from(p[3])))
        .sum()
}

#[test]
fn medium_text_draws_heavier() {
    use_porcelain_fontconfig();
    assert!(ink(Some((0, 2))) > ink(None));
}
