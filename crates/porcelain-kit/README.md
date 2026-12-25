# How to build a screen with the kit

`porcelain-kit` holds every element of Porcelain's interface, ready to use in
[Slint](https://slint.dev). Look up what you need, use it, and don't draw a new one. To see all of
them work, open the gallery: `cargo run -p porcelain-gallery`.

## Start

`Cargo.toml` takes `porcelain-kit` and `slint`, and `porcelain-kit-build` as a build dependency.

```rust
// build.rs
fn main() { porcelain_kit_build::compile("ui/app.slint"); }
```

```slint
// ui/app.slint
import { PorcelainWindow, Art, Theme, Tokens, Button, Field } from "@porcelain";
export { Art, Theme }

export component App inherits PorcelainWindow {
    in-out property <string> name;
    callback save;
    VerticalLayout {
        padding: Tokens.space-huge;
        spacing: Tokens.space-medium;
        Field { hint: "Name"; text <=> root.name; }
        Button { text: "Save"; main: true; clicked => { root.save(); } }
    }
}
```

```rust
// src/main.rs
slint::include_modules!();
fn main() -> Result<(), slint::PlatformError> {
    let app = App::new()?;
    porcelain_kit::connect!(&app);     // once, right after creating the window
    app.global::<Theme>().set_dark(true); // from the user's settings; also solid, reduce-motion
    app.run()
}
```

`PorcelainWindow` fades between light and dark, and draws menus, questions and messages over what
is inside it.

## Which element

No text explains what a control does: its name does. Small text is only for how things are now
("Comes on at 20:00"), why something doesn't work, and errors. Expert things have their real
names, like "exFAT"; what everyone uses has plain words, like "Wait before repeating".

| You need | Use |
|---|---|
| Something happens | `Button`; `main` for the one main action, `red` when it can't be undone |
| It takes a moment | `WorkButton` with `working` |
| A small action with a well-known icon | `IconButton`; several that belong together: `Joined` |
| A word that needs explaining | `Info` next to it |
| More ways to do it | `Split`; a list of actions: `MenuButton`; new things: `Bud` |
| On or off | `Toggle` in a `ListRow`; in the control center `Tile` |
| One of a few / of many | `Segments`, `Radio`, or `Picture` / `Dropdown` |
| Several from a list | `Check`; to narrow down: `Chip` |
| A number | `Stepper`; an amount: `Slider` |
| Words | `Field`; longer `Area`; with help `Suggest`; labels `TagsField`; find and replace `Finder`; a password that must not stay in memory `SealedField` |
| A day, a time | `DateField` or `Calendar`, `TimeField` |
| Rows | `ListRow` in a `Card`, with a `Line` between; a sidebar: `Picks`, with an `action` for a button at a row's end; to put in order: `Sortable`, with `removes` to take them out |
| One of a few rows, with buttons for it under them | `CardPicks` |
| Another app for a list | `AddApp`; an app's picture: `AppIcon` (give `Art.app` the pictures) |
| Hundreds of things or more | `LongList`; several facts each: `Table`; inside each other: `Tree` |
| Files | `Files` as icons, `FileList` with facts under headings, `FileColumns` with folders side by side; give them whole names, they cut the middle out themselves |
| What is known about the chosen files | `Preview`; only names and values: `Facts` |
| Files to drop somewhere | `takes` and `dropped` of the file parts, `Picks`, `PathBar` and `Tabs`; anywhere else a `Landing` over it |
| Something that scrolls | `Scroller`; sideways: `SideScroller` |
| A menu where the mouse is | `Menus.show(...)`; with a slider or switches in it: `Popover` |
| It just happened | `Toasts.say("…", "Undo")` |
| It can't wait | `Dialogs.ask(...)`, only when there is no way back; with more in it than words or one name: `Dialog` |
| It's about this window | `Banner`; nothing to show, or it failed: `State` |
| Waiting | `Dots` next to words, `Loader` alone, `Progress`, `Incoming`; a whole row with a stop button: `Transfer`, with `busy` when nobody knows how far it is; or `Placeholder` before a list |
| Parts of a window | `Toolbar`, `PathBar`, `Tabs`, `Divider`, `StatusBar` |
| A graph | `Meter`, `Graph`, `Bars`, `Parts` |
| Words on the window | `Words`, `Small`, `Large`, `Heading` |

What each one can be told is at its top in `ui/`, with a line about anything that isn't plain.

Elements change their own value when used, so tie it to yours with `<=>`, as `Field` above. With a
plain `:` it stops following yours after the first click.

## Rules

- **No color, size or time of your own.** They are `Colors.*` and `Tokens.*`, made from the design
  repo's `tokens.toml`. Gaps are `Tokens.space-*`: tight 3, small 6, snug 9, medium 12, roomy 15,
  large 18, huge 24. Something missing? Add it there. A test fails on numbers typed into a screen.
- **One main button** on a screen or in a question. Its words say what happens: "Save", not "OK".
- **Everything works with the keyboard.** The elements do; give `name` to those without words, for
  screen readers. A `Scroller` moves to what the keyboard reaches.
  What opens over a window takes the keyboard and gives it back when it closes; don't do it yourself.
- **Leave 12px of room** around what glows when hovered.
- **Nothing runs while nothing changes.** No timers that look for news: let the news come.
- **Never put thousands of rows in a layout.** `LongList` makes only those you can see.
- **Icons by name,** from `icons/icons.txt`: Feather's, or Lucide's where Feather has none, never
  our own. How to add one is in the repo's `icons/README.md`; a test compares each with its original.
- **Never place an `Icon` with `x` and `y`.** It finds the middle of what it is in, on whole pixels.
  In a box, give it the box's width (`width: 100%`); in a row it needs nothing.

Nothing fits? Ask before making something new, then add it to the kit, the gallery and the design
page.

## How it works

Slint draws boxes and words. What it can't draw comes from the Rust code here as small pictures,
made once and kept: icons, glows, the light on an edge, liquid shapes, and the glass behind menus.
The kit needs no graphics chip. `ui/` has the elements, `src/` the drawing.
