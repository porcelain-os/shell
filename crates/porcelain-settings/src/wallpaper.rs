//! The user's own wallpaper. The picture they choose is copied, as a PNG that isn't larger than a
//! screen needs, so that it stays when the original goes and the shell has little to do with it.

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Context as _;
use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder as _, ImageReader};

/// What can be chosen.
pub const TYPES: [&str; 5] = [
    "image/jpeg",
    "image/png",
    "image/webp",
    "image/bmp",
    "image/gif",
];

/// More than this no screen of ours shows. It takes four bytes a pixel of the graphics memory.
const LARGEST: (u32, u32) = (2560, 1440);
/// A photo of 130 million pixels.
const MOST_MEMORY: u64 = 512 << 20;

fn folder() -> anyhow::Result<PathBuf> {
    let own = std::env::var_os("XDG_DATA_HOME").filter(|path| !path.is_empty());
    let home = || Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share"));
    let data = own.map(PathBuf::from).or_else(home);
    Ok(data.context("no home folder")?.join("porcelain"))
}

/// Copies this picture. Every copy has a new name, so that everyone sees that it changed.
pub fn copy(picture: &Path) -> anyhow::Result<PathBuf> {
    copy_to(picture, &folder()?)
}

fn copy_to(picture: &Path, folder: &Path) -> anyhow::Result<PathBuf> {
    let small = read(picture)?;
    fs::create_dir_all(folder)?;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    let path = folder.join(format!("wallpaper-{}.png", now.as_millis()));
    let mut file = BufWriter::new(File::create(&path)?);
    small
        .to_rgb8()
        .write_with_encoder(PngEncoder::new(&mut file))?;
    file.flush()?;
    Ok(path)
}

fn read(picture: &Path) -> anyhow::Result<DynamicImage> {
    let reader = ImageReader::new(BufReader::new(File::open(picture)?)).with_guessed_format()?;
    let mut decoder = reader.into_decoder()?;
    // Not every kind keeps to the limit by itself.
    anyhow::ensure!(decoder.total_bytes() <= MOST_MEMORY, "it is too large");
    let turned = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(turned);
    let (wide, high) = (image.width(), image.height());
    anyhow::ensure!(wide > 0 && high > 0, "an empty picture");
    // It still fills a screen of that size.
    let fit = |most: u32, is: u32| f64::from(most) / f64::from(is);
    let fit = fit(LARGEST.0, wide).max(fit(LARGEST.1, high));
    if fit >= 1. {
        return Ok(image);
    }
    let size = |is: u32| ((f64::from(is) * fit).round() as u32).max(1);
    Ok(image.resize_exact(size(wide), size(high), FilterType::Triangle))
}

/// Deletes a copy that nobody shows anymore. A picture that someone wrote into the settings by hand
/// isn't ours and stays.
pub fn forget(copy: &Path) {
    let name = copy.file_name().unwrap_or_default().to_string_lossy();
    let ours = folder().is_ok_and(|folder| copy.parent() == Some(&folder))
        && name.starts_with("wallpaper-")
        && name.ends_with(".png");
    if ours && let Err(err) = fs::remove_file(copy) {
        log::warn!("can't delete the old wallpaper: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_picture_gets_smaller_and_still_fills() {
        let folder = std::env::temp_dir().join(format!("wallpaper-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let photo = folder.join("photo.jpg");
        DynamicImage::new_rgb8(3000, 4000).save(&photo).unwrap();
        let copied = copy_to(&photo, &folder).unwrap();
        let size = image::image_dimensions(&copied).unwrap();
        assert_eq!(size, (2560, 3413));
        // What the shell reads it with.
        let png = cairo::ImageSurface::create_from_png(&mut File::open(&copied).unwrap());
        assert_eq!(png.unwrap().format(), cairo::Format::Rgb24);
        // A small one stays as it is, also one with see-through parts.
        let small = folder.join("small.png");
        DynamicImage::new_rgba8(40, 20).save(&small).unwrap();
        let copied = copy_to(&small, &folder).unwrap();
        assert_eq!(image::image_dimensions(&copied).unwrap(), (40, 20));
        fs::write(&photo, "not a picture").unwrap();
        assert!(copy_to(&photo, &folder).is_err());
        // Not in the place of our copies.
        forget(&small);
        assert!(small.exists());
        fs::remove_dir_all(&folder).unwrap();
    }
}
