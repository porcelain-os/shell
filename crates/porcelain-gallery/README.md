# The gallery

Every element of [the design kit](../porcelain-kit) in one window, in light and dark, to look at
and try. It is not part of Porcelain OS's image.

- **On Linux:** `cargo run -p porcelain-gallery`
- **On a Mac:** `mac-app.sh` makes "Porcelain Gallery.app", to open with a double click.
- **Tests:** `cargo test -p porcelain-gallery` clicks through everything without a screen, and
  fails if anything is drawn while nothing changes.
- **The real window:** `porcelain-gallery --try <folder>` goes through every section by itself,
  leaves pictures, says how long each one took to draw and (on Linux) how much memory it used, and
  closes. Run it after changing how something is drawn: sharp screens and other renderers show
  mistakes the tests can't.
- **On another computer:** every pull request's RPM run leaves a ready-made program,
  `porcelain-gallery-x86_64`. It runs from anywhere, without installing it.
- **With the desktop's own glass:** add `--real-glass` at the end, on Porcelain. niri needs a window
  rule with `background-effect` for the app ID `porcelain-gallery`; without `--real-glass` the
  gallery draws a desktop of its own.
- **Against the design page:** `kit/check.sh` in the design repo draws every section and compares
  it with the page's pictures.
