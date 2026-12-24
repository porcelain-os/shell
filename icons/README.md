# The icons' originals

Every icon in Porcelain is [Feather's](https://feathericons.com) (4.29.2, MIT), or
[Lucide's](https://lucide.dev) (1.96.0, ISC) where Feather has none. The files here are theirs,
unchanged. We never draw or change an icon ourselves.

What we draw is tested against these files:

- `crates/porcelain-ui/src/paint.rs`: the bar, the menus, the dock (`tests/icons.rs` there).
- `crates/porcelain-kit/icons/icons.txt`: the apps (`tests/icons.rs` there).
- `data/*.svg`: the installed icon files.

`icons/check.sh` compares these files with the published ones. It runs with every pull request.

## A new icon

1. `icons/check.sh feather/heart` (or `lucide/mouse`) gets its original.
2. For apps, add its name, a tab and an `x` to `icons.txt`. `cargo test -p porcelain-kit --test
   icons` prints the right line. For the shell, draw it in `paint.rs` and add it to
   `crates/porcelain-ui/tests/icons.rs`.

Licenses: [LICENSES/feather.txt](../LICENSES/feather.txt), [LICENSES/lucide.txt](../LICENSES/lucide.txt).
