//! `porcelain-shell --preview FILE.png [--dark]` in package builds, which leave the preview
//! renderer out (it's the `preview` cargo feature). The package's CI check runs it on the
//! installed RPM, so instead of the full bar it draws a strip with the bar's pieces: the clock
//! in the interface font, the status icons and the battery percentage in Medium. That proves
//! the installed binary starts and draws, the font is found, and the package's fontconfig
//! rule gives Medium its own face (it fails if Medium would draw as Regular).

use std::fs::File;

use anyhow::{Context as _, bail};
use cairo::{Context, Format, ImageSurface};
use porcelain_ui::paint::{self, Icon, TextStyle};
use porcelain_ui::theme::{Appearance, BAR_HEIGHT, CLOCK_FONT_SIZE, ICON_GAP, Look};

pub fn main(mut args: impl Iterator<Item = String>) -> anyhow::Result<()> {
    let path = args
        .next()
        .context("usage: porcelain-shell --preview FILE.png [--dark]")?;
    let dark_mode = args.any(|a| a == "--dark");
    // The solid Reduce-transparency background: a PNG has no blur behind the glass tint.
    let look = Look::of(Appearance {
        dark_mode,
        reduce_transparency: true,
        ..Appearance::default()
    });
    let palette = look.palette;
    let scale = 2.;

    let ink = |image: &mut ImageSurface| -> anyhow::Result<u64> {
        let (w, stride) = (image.width() as usize, image.stride() as usize);
        let data = image.data()?;
        Ok(data
            .chunks(stride)
            .flat_map(|row| row[..w * 4].chunks(4).map(|p| u64::from(p[3])))
            .sum())
    };
    let text = |medium| {
        let style = TextStyle {
            medium,
            ..TextStyle::default()
        };
        paint::text(
            "Tue 9 Dec  13:41  85%",
            CLOCK_FONT_SIZE,
            scale,
            palette.text,
            style,
        )
    };
    let mut regular = text(false)?.image;
    let mut medium = text(true)?.image;
    if ink(&mut medium)? <= ink(&mut regular)? {
        bail!("Medium text draws like Regular: is the fontconfig weight rule installed?");
    }

    let icons = [Icon::Wifi, Icon::Volume2, Icon::Battery, Icon::Bell]
        .map(|icon| paint::icon(icon, scale, palette.text, None));
    let gap = paint::px(ICON_GAP, scale);
    let height = paint::px(f64::from(BAR_HEIGHT), scale);
    let mut width = regular.width() + medium.width() + 3 * gap;
    for icon in &icons {
        width += icon.as_ref().map_err(|e| anyhow::anyhow!("{e:#}"))?.width() + gap;
    }

    let image = ImageSurface::create(Format::ARgb32, width, height)?;
    let cr = Context::new(&image)?;
    let [r, g, b, a] = look.background.premultiplied();
    cr.set_source_rgba(f64::from(r), f64::from(g), f64::from(b), f64::from(a));
    cr.paint()?;
    let mut x = gap;
    let mut put = |surface: &ImageSurface| -> anyhow::Result<()> {
        let y = (height - surface.height()) / 2;
        cr.set_source_surface(surface, f64::from(x), f64::from(y))?;
        cr.paint()?;
        x += surface.width() + gap;
        Ok(())
    };
    put(&regular)?;
    put(&medium)?;
    for icon in icons.iter().flatten() {
        put(icon)?;
    }
    drop(cr);
    image.write_to_png(&mut File::create(&path).with_context(|| format!("can't write {path}"))?)?;
    Ok(())
}
