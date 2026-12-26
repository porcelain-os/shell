//! emoji font.ttf letters out.png [size]: how the emoji in `letters` come out, for a look.
use parley::FontData;
use skrifa::{FontRef, MetadataProvider as _};

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let size: f32 = args.get(4).map_or(64., |size| size.parse().unwrap());
    let font = FontData::new(std::fs::read(&args[1]).unwrap().into(), 0);
    let map = FontRef::new(font.data.as_ref()).unwrap();
    let glyphs: Vec<_> = args[2]
        .chars()
        .filter_map(|c| map.charmap().map(c))
        .collect();
    let cell = (size * 1.5) as u32;
    let across = 12;
    let mut out =
        tiny_skia::Pixmap::new(cell * across, cell * (glyphs.len() as u32).div_ceil(across))
            .unwrap();
    out.fill(tiny_skia::Color::WHITE);
    let start = std::time::Instant::now();
    for (i, glyph) in glyphs.iter().enumerate() {
        let Some(emoji) = porcelain_kit::emoji::picture(&font, glyph.to_u32(), size) else {
            println!("{glyph:?} isn't one");
            continue;
        };
        let pixels = emoji.image.to_rgba8_premultiplied().unwrap();
        let part =
            tiny_skia::PixmapRef::from_bytes(pixels.as_bytes(), pixels.width(), pixels.height())
                .unwrap();
        let (x, y) = (i as u32 % across * cell, i as u32 / across * cell);
        out.draw_pixmap(
            x as i32,
            y as i32,
            part,
            &tiny_skia::PixmapPaint::default(),
            tiny_skia::Transform::identity(),
            None,
        );
    }
    println!("{} in {:?}", glyphs.len(), start.elapsed());
    out.save_png(&args[3]).unwrap();
}
