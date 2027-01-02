//! The dock's menus: the logo's, and the one of an app (a right click). They look and work like the
//! bar's (`bar::menu`).

use std::time::Instant;

use porcelain_ui::niri;
use porcelain_ui::paint::Icon;
use porcelain_ui::render::{Rect, Target};
use porcelain_ui::theme::MENU_GAP;
use smithay_client_toolkit::compositor::FrameCallbackData;
use smithay_client_toolkit::seat::pointer::{BTN_LEFT, CursorIcon, PointerEvent, PointerEventKind};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::KeyboardInteractivity;
use smithay_client_toolkit::shell::xdg::XdgPositioner;
use smithay_client_toolkit::shell::xdg::popup::{Popup, PopupConfigure};
use wayland_client::protocol::{wl_output, wl_surface};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::xdg::shell::client::xdg_positioner;

use super::{DockTarget, Panel};
use crate::bar::menu::{Action, Choice, Key, MenuView};
use crate::bar::popup::PopupView;
use crate::bar::view::Model as BarModel;
use crate::dock::tray::{Click, Tray};
use crate::dock::view::{Tile, tile_id};
use crate::shell::Ignore;

/// What choosing a row does.
#[derive(Debug, Clone, PartialEq)]
enum Do {
    Run(Vec<String>),
    /// The pinned apps from now on.
    Pin(Vec<String>),
    CloseWindows(Vec<u64>),
    /// Something that the app offers itself.
    Tray(Click),
    Nothing,
}

type Rows = Vec<Option<(Choice, Do)>>;

pub(super) struct OpenMenu {
    output: wl_output::WlOutput,
    /// What it belongs to.
    pub(super) of: DockTarget,
    popup: Popup,
    viewport: Option<WpViewport>,
    target: Option<Target>,
    view: MenuView,
    does: Vec<Do>,
    size: (u32, u32),
    scale120: u32,
    configured: bool,
    frame_pending: bool,
    dirty: bool,
}

impl OpenMenu {
    pub(super) fn is(&self, surface: &wl_surface::WlSurface) -> bool {
        self.popup.wl_surface() == surface
    }
}

fn row(icon: Icon, label: &str, does: Do) -> Option<(Choice, Do)> {
    let choice = Choice {
        icon: Some(icon),
        label: label.into(),
        check: false,
        off: does == Do::Nothing,
    };
    Some((choice, does))
}

fn logo_rows() -> Rows {
    let run = |command: &[&str]| Do::Run(command.iter().map(|&part| part.into()).collect());
    vec![
        // Our own app for this comes later.
        row(Icon::Activity, "Usage", Do::Nothing),
        row(Icon::Terminal, "Terminal", run(&["foot"])),
        None,
        row(Icon::Moon, "Sleep", run(&["systemctl", "suspend"])),
        row(Icon::RefreshCw, "Restart", run(&["systemctl", "reboot"])),
        row(Icon::Power, "Shut down", run(&["systemctl", "poweroff"])),
    ]
}

/// The program that quits apps, and the window that uninstalls them.
const QUITS: [&str; 2] = ["/usr/libexec/porcelain-apps", "quit"];
const UNINSTALLS: [&str; 2] = ["porcelain-files", "--uninstall"];

/// What the app offers itself, as rows.
fn offered(tray: &Tray, tile: &Tile) -> Rows {
    let all = tile.installed.as_deref().map(|app| tray.of(app));
    let rows = all.into_iter().flatten().map(|row| {
        let (entry, click) = row?;
        let choice = Choice {
            icon: entry.icon,
            label: entry.label,
            check: entry.check,
            off: entry.off,
        };
        Some((choice, Do::Tray(click)))
    });
    rows.collect()
}

fn app_rows(tile: &Tile, pinned: &[String], offered: Rows) -> Rows {
    let mut rows = Vec::new();
    let open = !tile.windows.is_empty();
    let does = |program: [&str; 2], app: &String| {
        Do::Run(
            program
                .map(str::to_owned)
                .into_iter()
                .chain([app.clone()])
                .collect(),
        )
    };
    if !tile.exec.is_empty() {
        let (icon, label) = if open {
            (Icon::Plus, "New window")
        } else {
            (Icon::ExternalLink, "Open")
        };
        rows.push(row(icon, label, Do::Run(tile.exec.clone())));
    }
    if let Some(id) = &tile.id {
        let mut pinned = pinned.to_vec();
        let was = pinned.len();
        pinned.retain(|pin| pin != id);
        rows.push(if pinned.len() < was {
            row(Icon::PinOff, "Remove from dock", Do::Pin(pinned))
        } else {
            pinned.push(id.clone());
            row(Icon::Pin, "Keep in dock", Do::Pin(pinned))
        });
    }
    // In the background the app's own come right after opening it, as the reason to be here.
    let in_background = tile.in_background && !rows.is_empty();
    if !offered.is_empty() {
        let at = if in_background { 1 } else { rows.len() };
        let line = (at > 0).then_some(None);
        rows.splice(at..at, line.into_iter().chain(offered));
    }
    if open {
        if !rows.is_empty() {
            rows.push(None);
        }
        let label = match tile.windows.len() {
            1 => "Close",
            _ => "Close all windows",
        };
        rows.push(row(Icon::X, label, Do::CloseWindows(tile.windows.clone())));
    }
    match &tile.installed {
        Some(app) if tile.in_background => {
            rows.insert(rows.len() - 1, None);
            rows.push(row(Icon::Power, "Quit", does(QUITS, app)));
        }
        Some(app) => {
            rows.push(None);
            rows.push(row(Icon::Trash2, "Uninstall", does(UNINSTALLS, app)));
        }
        None => {}
    }
    rows
}

impl Panel {
    fn rows_of(&self, tile: &Tile) -> Rows {
        if let Some(app) = &tile.installed {
            self.tray.shown(app);
        }
        app_rows(tile, &self.pinned, offered(&self.tray, tile))
    }

    pub(super) fn open_menu(&mut self, index: usize, of: DockTarget, serial: u32) {
        let rows = match of {
            DockTarget::Launcher => logo_rows(),
            DockTarget::Search => return,
            DockTarget::Tile(id) => {
                let mut tiles = self.model.tiles.iter();
                match tiles.find(|tile| tile_id(&tile.key) == id) {
                    Some(tile) => self.rows_of(tile),
                    None => return,
                }
            }
        };
        if let Some(rect) = self.docks[index].view.place_of(of) {
            self.open_rows(index, of, rows, Place::Over(rect), serial);
        }
    }

    /// The menu of an app in search, where the mouse is on the panel. The panel goes: only one of
    /// them can be open.
    pub(super) fn open_found_menu(&mut self, index: usize, app: &str, at: (i32, i32), serial: u32) {
        let Some(app) = self.apps.get(app) else {
            return;
        };
        let mut tiles = self.model.tiles.iter();
        let tile = tiles.find(|tile| tile.id.as_ref() == Some(&app.id));
        let rows = match tile {
            Some(tile) => self.rows_of(tile),
            None => self.rows_of(&Tile::closed(app)),
        };
        self.open_rows(index, DockTarget::Search, rows, Place::At(at), serial);
    }

    fn open_rows(&mut self, index: usize, of: DockTarget, rows: Rows, place: Place, serial: u32) {
        self.close_menu();
        self.close_search();
        self.hide_label();
        let Some(seat) = self.seat.clone().filter(|_| !rows.is_empty()) else {
            return;
        };
        let does = rows.iter().map(|row| match row {
            Some((_, does)) => does.clone(),
            None => Do::Nothing,
        });
        let does = does.collect();
        let choices = rows.into_iter().map(|row| row.map(|(choice, _)| choice));
        let view = MenuView::choices(choices.collect());
        let size = view.size(&BarModel::default());

        let dock = &mut self.docks[index];
        let positioner = match positioner(&self.xdg_shell, size, place, dock.scale(), of) {
            Ok(positioner) => positioner,
            Err(err) => {
                log::error!("can't open the menu: {err:#}");
                return;
            }
        };
        // Esc closes it.
        dock.layer
            .set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
        dock.layer.commit();
        let surface = self.compositor.create_surface(&self.qh);
        let popup = match Popup::from_surface(None, &positioner, &self.qh, surface, &self.xdg_shell)
        {
            Ok(popup) => popup,
            Err(err) => {
                log::error!("can't open the menu: {err}");
                return;
            }
        };
        dock.layer.get_popup(popup.xdg_popup());
        popup.xdg_popup().grab(&seat, serial);
        let viewport = self
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(popup.wl_surface(), &self.qh, Ignore));
        popup.wl_surface().commit();
        self.menu = Some(OpenMenu {
            output: dock.output.clone(),
            of,
            popup,
            viewport,
            target: None,
            view,
            does,
            size,
            scale120: dock.scale120,
            configured: false,
            frame_pending: false,
            dirty: true,
        });
    }

    pub fn close_menu(&mut self) {
        let Some(mut menu) = self.menu.take() else {
            return;
        };
        menu.view.release_textures(&self.gpu);
        if let Some(target) = menu.target.take() {
            self.gpu.destroy_target(target);
        }
        if let Some(viewport) = menu.viewport.take() {
            viewport.destroy();
        }
        if let Some(i) = self.docks.iter().position(|d| d.output == menu.output) {
            let dock = &mut self.docks[i];
            dock.layer
                .set_keyboard_interactivity(KeyboardInteractivity::None);
            dock.layer.commit();
        }
    }

    pub(super) fn draw_menu(&mut self) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        if !menu.configured || menu.frame_pending || !menu.dirty {
            return;
        }
        let scale = f64::from(menu.scale120) / 120.;
        let physical = |v: u32| (f64::from(v) * scale).round() as i32;
        let (width, height) = (physical(menu.size.0), physical(menu.size.1));
        let surface = menu.popup.wl_surface().clone();
        match &mut menu.target {
            Some(target) => self.gpu.resize(target, width, height),
            None => match self.gpu.create_target(&surface, width, height) {
                Ok(target) => menu.target = Some(target),
                Err(err) => {
                    log::error!("can't draw the menu: {err:#}");
                    return;
                }
            },
        }
        menu.dirty = false;
        let now = Instant::now();
        let look_moving = self.look.animating(now);
        let model = BarModel {
            look: self.look.look(now),
            appearance: self.appearance,
            ..BarModel::default()
        };
        let logical = (menu.size.0 as i32, menu.size.1 as i32);
        let viewport = menu.viewport.clone();
        let xdg_surface = menu.popup.xdg_surface().clone();
        let qh = &self.qh;
        let mut wants_frame = false;
        let target = menu.target.as_ref().expect("created above");
        let result = menu
            .view
            .render(&self.gpu, target, &model, scale, &mut |animating| {
                match &viewport {
                    Some(viewport) => viewport.set_destination(logical.0, logical.1),
                    None => surface.set_buffer_scale((scale.round() as i32).max(1)),
                }
                xdg_surface.set_window_geometry(0, 0, logical.0, logical.1);
                if animating || look_moving {
                    surface.frame(qh, FrameCallbackData(surface.clone()));
                    wants_frame = true;
                }
            });
        menu.frame_pending = wants_frame;
        if let Err(err) = result {
            log::error!("can't draw the menu: {err:#}");
        }
    }

    /// The menu's next frame.
    pub(super) fn menu_frame(&mut self) {
        if let Some(menu) = &mut self.menu {
            menu.frame_pending = false;
            menu.dirty = true;
            self.draw_menu();
        }
    }

    pub(super) fn menu_configure(&mut self, popup: &Popup, config: &PopupConfigure) -> bool {
        let Some(menu) = self.menu.as_mut().filter(|menu| &menu.popup == popup) else {
            return false;
        };
        if config.width > 0 && config.height > 0 {
            menu.size = (config.width as u32, config.height as u32);
        }
        menu.configured = true;
        self.menu_frame();
        true
    }

    /// A click elsewhere closes it.
    pub(super) fn menu_done(&mut self, popup: &Popup) -> bool {
        let ours = self.menu.as_ref().is_some_and(|menu| &menu.popup == popup);
        if ours {
            self.close_menu();
        }
        ours
    }

    pub(super) fn menu_key(&mut self, key: Key) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        let (redraw, action) = menu.view.key(key);
        self.menu_answer(redraw, action);
    }

    pub(super) fn menu_pointer(&mut self, event: &PointerEvent) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        let scale = f64::from(menu.scale120) / 120.;
        let (x, y) = (event.position.0 * scale, event.position.1 * scale);
        let (redraw, action) = match event.kind {
            PointerEventKind::Enter { .. } => {
                if let Some(pointer) = &self.pointer {
                    let _ = pointer.set_cursor(&self.conn, CursorIcon::Default);
                }
                menu.view.pointer_at(x, y)
            }
            PointerEventKind::Motion { .. } => menu.view.pointer_at(x, y),
            PointerEventKind::Leave { .. } => (menu.view.pointer_left(), None),
            PointerEventKind::Press {
                button: BTN_LEFT, ..
            } => menu.view.press(x, y),
            PointerEventKind::Release {
                button: BTN_LEFT, ..
            } => menu.view.release(),
            _ => return,
        };
        self.menu_answer(redraw, action);
    }

    fn menu_answer(&mut self, redraw: bool, action: Option<Action>) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        if redraw {
            menu.dirty = true;
        }
        let does = match action {
            Some(Action::Choose(i)) => menu.does.get(i).cloned(),
            Some(_) => Some(Do::Nothing),
            None => None,
        };
        let Some(does) = does else {
            return self.draw_menu();
        };
        self.close_menu();
        match does {
            Do::Run(command) => niri::spawn_command(command),
            Do::Pin(pinned) => self.pin(pinned),
            Do::CloseWindows(windows) => windows.into_iter().for_each(niri::close_window),
            Do::Tray(click) => self.tray.click(&click),
            Do::Nothing => {}
        }
    }
}

#[derive(Clone, Copy)]
enum Place {
    /// Over this part of the dock, in its pixels.
    Over(Rect),
    /// Here, from the dock's upper left corner.
    At((i32, i32)),
}

/// Above what it belongs to, `MENU_GAP` above the dock: an app's in the middle over it, the logo's
/// from its left edge.
fn positioner(
    xdg_shell: &crate::shell::WmBase,
    size: (u32, u32),
    place: Place,
    scale: f64,
    target: DockTarget,
) -> anyhow::Result<XdgPositioner> {
    use xdg_positioner::{Anchor, ConstraintAdjustment, Gravity};

    let logical = |v: i32| (f64::from(v) / scale).round() as i32;
    let positioner = XdgPositioner::new(xdg_shell)?;
    positioner.set_size(size.0 as i32, size.1 as i32);
    let mut offset = (0, -(MENU_GAP as i32));
    match place {
        Place::Over(of) if target != DockTarget::Launcher => {
            positioner.set_anchor_rect(logical(of.x), 0, logical(of.w).max(1), 1);
            positioner.set_anchor(Anchor::Top);
            positioner.set_gravity(Gravity::Top);
        }
        place => {
            positioner.set_anchor_rect(0, 0, 1, 1);
            positioner.set_anchor(Anchor::TopLeft);
            positioner.set_gravity(Gravity::TopRight);
            if let Place::At(at) = place {
                offset = at;
            }
        }
    }
    positioner.set_offset(offset.0, offset.1);
    positioner
        .set_constraint_adjustment(ConstraintAdjustment::SlideX | ConstraintAdjustment::SlideY);
    Ok(positioner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dock::apps;

    fn tile(id: &str, windows: &[u64]) -> Tile {
        Tile {
            key: id.into(),
            name: id.into(),
            picture: apps::picture(None),
            windows: windows.to_vec(),
            exec: vec![id.into()],
            id: Some(id.into()),
            installed: None,
            in_background: false,
        }
    }

    fn labels(rows: &Rows) -> Vec<&str> {
        let label = |row: &Option<(Choice, Do)>| row.as_ref().map(|(choice, _)| choice.label.len());
        assert!(rows.iter().all(|row| label(row) != Some(0)));
        rows.iter()
            .map(|row| {
                row.as_ref()
                    .map_or("-", |(choice, _)| choice.label.as_str())
            })
            .collect()
    }

    #[test]
    fn an_apps_menu_fits_what_it_does_now() {
        let pinned = ["files".to_owned(), "foot".to_owned()];
        let rows = app_rows(&tile("foot", &[]), &pinned, Rows::new());
        assert_eq!(labels(&rows), ["Open", "Remove from dock"]);
        assert_eq!(rows[1].as_ref().unwrap().1, Do::Pin(vec!["files".into()]));

        let rows = app_rows(&tile("mpv", &[4, 7]), &pinned, Rows::new());
        let expected = ["New window", "Keep in dock", "-", "Close all windows"];
        assert_eq!(labels(&rows), expected);
        let all = ["files", "foot", "mpv"].map(str::to_owned).to_vec();
        assert_eq!(rows[1].as_ref().unwrap().1, Do::Pin(all));
        assert_eq!(rows[3].as_ref().unwrap().1, Do::CloseWindows(vec![4, 7]));

        // Only a window that nobody knows: there is nothing to start or keep.
        let unknown = Tile {
            exec: Vec::new(),
            id: None,
            ..tile("window:x", &[1])
        };
        assert_eq!(labels(&app_rows(&unknown, &pinned, Rows::new())), ["Close"]);
    }

    #[test]
    fn what_people_installed_can_go_again() {
        let mut discord = Tile {
            installed: Some("debian/discord".into()),
            ..tile("discord", &[])
        };
        let pinned = ["discord".to_owned()];
        let rows = app_rows(&discord, &pinned, Rows::new());
        let expected = ["Open", "Remove from dock", "-", "Uninstall"];
        assert_eq!(labels(&rows), expected);
        let words = ["porcelain-files", "--uninstall", "debian/discord"].map(str::to_owned);
        assert_eq!(rows[3].as_ref().unwrap().1, Do::Run(words.to_vec()));
        // Without a window it can only be quit here.
        discord.in_background = true;
        let rows = app_rows(&discord, &pinned, Rows::new());
        assert_eq!(labels(&rows), ["Open", "-", "Remove from dock", "Quit"]);
        let offers = || ["Mute", "Deafen"].map(|label| row(Icon::MicOff, label, Do::Nothing));
        let rows = app_rows(&discord, &pinned, offers().to_vec());
        let expected = [
            "Open",
            "-",
            "Mute",
            "Deafen",
            "-",
            "Remove from dock",
            "Quit",
        ];
        assert_eq!(labels(&rows), expected);
        // With a window they come before what ends it.
        (discord.in_background, discord.windows) = (false, vec![3]);
        let rows = app_rows(&discord, &pinned, offers().to_vec());
        let expected = [
            "New window",
            "Remove from dock",
            "-",
            "Mute",
            "Deafen",
            "-",
            "Close",
            "-",
            "Uninstall",
        ];
        assert_eq!(labels(&rows), expected);
    }

    #[test]
    fn what_comes_later_cant_be_chosen() {
        let rows = logo_rows();
        let off: Vec<_> = rows
            .iter()
            .flatten()
            .filter(|(choice, _)| choice.off)
            .collect();
        assert_eq!(off.len(), 1);
        assert_eq!(off[0].0.label, "Usage");
    }
}
