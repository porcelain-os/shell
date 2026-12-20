# Porcelain shell

The desktop shell of [Porcelain OS](https://github.com/porcelain-os/porcelain-os): the top
bar now; the dock, widget column, launcher and notifications later. Each piece is its own
Wayland layer-shell client written in Rust, so it runs on niri (Porcelain's compositor,
[porcelain-os/niri](https://github.com/porcelain-os/niri)) and on other wlroots or Smithay
compositors.

## porcelain-bar

The top bar, 30 px tall, on every output:

- Left: one dot per workspace on that output; the active one is a pill. Click a dot to switch.
- Center: the date and time ("Tue 8 Dec  13:41").
- Right: the network (Wi-Fi, Ethernet, or Wi-Fi off when not connected), sound (muted when
  there is no output), the battery with its percentage, and notifications. Only the battery
  hides, on machines that have none.

Looks follow the Porcelain design deck: Red Hat Display, thin 1 px Feather icons, the glass
material (white 55% light, 8% dark, over niri's blur) and a solid color with Reduce
transparency. Hovering a workspace dot fades in a soft glow (150 ms in, 220 ms out).

It is event-driven and never polls: it wakes for Wayland input, a real-time timer at the start
of each minute, D-Bus signals (NetworkManager, UPower), PipeWire events (through its
PulseAudio interface), niri's IPC event stream, and inotify on the settings. Frames are drawn
with OpenGL ES through EGL, and only the parts that changed are sent to the compositor.

### Settings

Until Porcelain has a settings app, dark mode and Reduce transparency come from the
`porcelain {}` section of niri's config, the same settings niri's own title bars use. The bar
applies a change as soon as the file is saved.

```kdl
porcelain {
    dark-mode
    reduce-transparency
}
```

### niri

The bar's layer-shell namespace is `porcelain-bar`. Porcelain OS's niri config blurs it and
starts it:

```kdl
layer-rule {
    match namespace="^porcelain-bar$"
    background-effect {
        blur true
        xray false
    }
}

spawn-at-startup "porcelain-bar"
```

### Preview

`porcelain-bar --preview bar.png [--dark] [--reduce-transparency] [--scale 2] [--hover]`
draws the bar with sample content into a PNG, without a compositor.

## Building

Needs Rust and the development files for cairo, pango, EGL, Wayland, libpulse and D-Bus
(see `porcelain/porcelain-shell.spec`).

```bash
cargo build --release
cargo test
```

## Releases

CI builds x86_64 and aarch64 RPMs on every push. A tag `v<version>-<release>` (for example
`v0.1.0-1`, where the version matches `Cargo.toml` and the spec) publishes them as a GitHub
Release with a `SHA256SUMS` file; porcelain-os pins the release in its `build_files/build.sh`.

## License

GPL-3.0-or-later. Feather icons (feathericons.com) are MIT licensed; the Ethernet icon is
Lucide's "ethernet-port" (lucide.dev, ISC licensed).
