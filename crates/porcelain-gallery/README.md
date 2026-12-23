# The gallery

Every element of [the design kit](../porcelain-kit) in one window, in light and dark, to look at
and try. It is not part of Porcelain OS's image.

- **On Linux:** `cargo run -p porcelain-gallery`
- **On a Mac:** `mac-app.sh` makes "Porcelain Gallery.app", to open with a double click.
- **Tests:** `cargo test -p porcelain-gallery` clicks through everything without a screen, and
  fails if anything is drawn while nothing changes.
- **The real window:** `porcelain-gallery --try <folder>` goes through every section by itself,
  leaves pictures, says how long each one took to draw, and closes. Run it after changing how
  something is drawn: sharp screens and other renderers show mistakes the tests can't.
- **Against the design page:** `kit/check.sh` in the design repo draws every section and compares
  it with the page's pictures.
