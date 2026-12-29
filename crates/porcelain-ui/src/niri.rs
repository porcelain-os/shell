//! niri's IPC: workspaces and windows from its event stream, and requests (switching
//! workspaces, focusing windows, starting apps, setting up outputs).

use std::env;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::thread;

use anyhow::{Context, bail};
use serde::Deserialize;
use serde_json::Value;

/// A workspace as niri reports it (the fields the shell uses).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Workspace {
    pub id: u64,
    pub idx: u8,
    pub output: Option<String>,
    pub is_active: bool,
    pub is_focused: bool,
}

/// A window as niri reports it (the fields the shell uses).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Window {
    pub id: u64,
    pub app_id: Option<String>,
    pub workspace_id: Option<u64>,
    pub is_focused: bool,
    /// Porcelain's niri reports maximized windows; others don't, which reads as `false`.
    #[serde(default)]
    pub is_maximized: bool,
    /// The same for windows that fill the whole screen.
    #[serde(default)]
    pub is_fullscreen: bool,
}

/// The keyboard's languages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Layouts {
    pub names: Vec<String>,
    /// The one in use.
    #[serde(rename = "current_idx")]
    pub current: usize,
    /// How often a key switched between them. A change in Settings doesn't count: niri then
    /// reports new layouts instead.
    #[serde(skip)]
    pub switches: u64,
}

/// What the shell knows of niri's layout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    /// Sorted by output, then by index.
    pub workspaces: Vec<Workspace>,
    /// In the order niri reported them.
    pub windows: Vec<Window>,
    pub layouts: Layouts,
    /// All windows are spread out (three fingers up).
    pub overview: bool,
}

impl State {
    /// The output in use, where niri puts new surfaces.
    pub fn focused_output(&self) -> Option<&str> {
        let workspace = self.workspaces.iter().find(|ws| ws.is_focused)?;
        workspace.output.as_deref()
    }

    /// Whether a window fills the whole screen on the workspace in use.
    pub fn full_screen(&self) -> bool {
        self.workspaces.iter().filter(|ws| ws.is_focused).any(|ws| {
            self.windows
                .iter()
                .any(|w| w.is_fullscreen && w.workspace_id == Some(ws.id))
        })
    }

    /// Whether the active workspace on `output` holds a maximized window: then the top bar and
    /// the dock slide out of the way.
    pub fn maximized_on(&self, output: Option<&str>) -> bool {
        self.workspaces
            .iter()
            .filter(|ws| ws.is_active && (output.is_none() || ws.output.as_deref() == output))
            .any(|ws| {
                self.windows
                    .iter()
                    .any(|w| w.is_maximized && w.workspace_id == Some(ws.id))
            })
    }

    /// Applies one event line. Returns whether anything the shell uses changed.
    pub fn apply(&mut self, line: &str) -> bool {
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            log::debug!("can't parse niri event: {line}");
            return false;
        };
        let before = self.clone();
        if let Some(changed) = event.get("WorkspacesChanged") {
            match serde_json::from_value::<Vec<Workspace>>(changed["workspaces"].clone()) {
                Ok(mut new) => {
                    new.sort_by(|a, b| (&a.output, a.idx).cmp(&(&b.output, b.idx)));
                    self.workspaces = new;
                }
                Err(err) => log::debug!("can't parse niri workspaces: {err}"),
            }
        } else if let Some(activated) = event.get("WorkspaceActivated") {
            let (Some(id), focused) = (activated["id"].as_u64(), activated["focused"].as_bool())
            else {
                return false;
            };
            let Some(output) = self
                .workspaces
                .iter()
                .find(|w| w.id == id)
                .map(|w| w.output.clone())
            else {
                return false;
            };
            for ws in self.workspaces.iter_mut() {
                if ws.output == output {
                    ws.is_active = ws.id == id;
                }
                if focused == Some(true) {
                    ws.is_focused = ws.id == id;
                }
            }
        } else if let Some(changed) = event.get("WindowsChanged") {
            match serde_json::from_value::<Vec<Window>>(changed["windows"].clone()) {
                Ok(new) => self.windows = new,
                Err(err) => log::debug!("can't parse niri windows: {err}"),
            }
        } else if let Some(changed) = event.get("WindowOpenedOrChanged") {
            match serde_json::from_value::<Window>(changed["window"].clone()) {
                Ok(window) => {
                    if window.is_focused {
                        for w in &mut self.windows {
                            w.is_focused = false;
                        }
                    }
                    match self.windows.iter_mut().find(|w| w.id == window.id) {
                        Some(old) => *old = window,
                        None => self.windows.push(window),
                    }
                }
                Err(err) => log::debug!("can't parse a niri window: {err}"),
            }
        } else if let Some(closed) = event.get("WindowClosed") {
            if let Some(id) = closed["id"].as_u64() {
                self.windows.retain(|w| w.id != id);
            }
        } else if let Some(focus) = event.get("WindowFocusChanged") {
            let id = focus["id"].as_u64();
            for w in &mut self.windows {
                w.is_focused = Some(w.id) == id;
            }
        } else if let Some(changed) = event.get("KeyboardLayoutsChanged") {
            match serde_json::from_value::<Layouts>(changed["keyboard_layouts"].clone()) {
                Ok(new) => {
                    self.layouts = Layouts {
                        switches: self.layouts.switches,
                        ..new
                    }
                }
                Err(err) => log::debug!("can't parse niri's keyboard layouts: {err}"),
            }
        } else if let Some(switched) = event.get("KeyboardLayoutSwitched") {
            if let Some(index) = switched["idx"].as_u64() {
                self.layouts.current = index as usize;
                self.layouts.switches += 1;
            }
        } else if let Some(overview) = event.get("OverviewOpenedOrClosed") {
            self.overview = overview["is_open"] == true;
        } else {
            return false;
        }
        *self != before
    }
}

/// Follows niri's event stream on a thread. `changed` gets the state after every change that
/// matters; when it returns `false`, following stops.
pub fn spawn(changed: impl Fn(&State) -> bool + Send + 'static) {
    thread::Builder::new()
        .name("niri".into())
        .spawn(move || {
            if let Err(err) = follow(&changed) {
                log::warn!("niri event stream ended: {err:#}");
            }
        })
        .expect("can't start a thread");
}

fn connect() -> anyhow::Result<UnixStream> {
    let path = env::var_os("NIRI_SOCKET").context("NIRI_SOCKET is not set")?;
    UnixStream::connect(&path).with_context(|| format!("can't connect to {path:?}"))
}

fn follow(changed: &impl Fn(&State) -> bool) -> anyhow::Result<()> {
    let mut stream = connect()?;
    stream.write_all(b"\"EventStream\"\n")?;
    let mut lines = BufReader::new(stream).lines();

    let reply = lines.next().context("no reply")??;
    if !reply.contains("\"Ok\"") {
        bail!("niri refused the event stream: {reply}");
    }

    let mut state = State::default();
    for line in lines {
        let line = line?;
        if state.apply(&line) && !changed(&state) {
            break;
        }
    }
    Ok(())
}

/// The keys niri gives to the shell instead of running a command (its `shell-key` binds). While
/// this connection is open niri sends them here; without it, niri runs the command each bind has
/// for that. Read it whenever it's readable.
pub struct Keys {
    stream: UnixStream,
    /// A line that hasn't fully arrived.
    rest: Vec<u8>,
}

impl Keys {
    pub fn listen() -> anyhow::Result<Self> {
        let mut stream = connect()?;
        stream.write_all(b"\"ShellKeys\"\n")?;
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            rest: Vec::new(),
        })
    }

    /// The names of the keys pressed since the last call. An error when niri closed the
    /// connection, or has no such keys.
    pub fn pressed(&mut self) -> anyhow::Result<Vec<String>> {
        let mut buf = [0; 1024];
        let mut open = true;
        loop {
            match self.stream.read(&mut buf) {
                Ok(0) => {
                    open = false;
                    break;
                }
                Ok(n) => self.rest.extend_from_slice(&buf[..n]),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err.into()),
            }
        }
        let keys = take_keys(&mut self.rest)?;
        if !open && keys.is_empty() {
            bail!("niri closed the connection");
        }
        Ok(keys)
    }
}

impl AsFd for Keys {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }
}

/// Takes the whole lines out of `buffer` and returns the keys in them.
fn take_keys(buffer: &mut Vec<u8>) -> anyhow::Result<Vec<String>> {
    let Some(end) = buffer.iter().rposition(|&b| b == b'\n') else {
        return Ok(Vec::new());
    };
    let lines: Vec<u8> = buffer.drain(..=end).collect();
    let mut keys = Vec::new();
    for line in lines.split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
        let value: Value = serde_json::from_slice(line).context("niri's key isn't JSON")?;
        if let Some(err) = value.get("Err") {
            bail!("niri refused: {err}");
        }
        if let Some(name) = value["ShellKey"]["name"].as_str() {
            keys.push(name.to_owned());
        }
    }
    Ok(keys)
}

/// Sends one request and returns niri's `Ok` value.
pub fn request(request: &Value) -> anyhow::Result<Value> {
    let mut stream = connect()?;
    writeln!(stream, "{request}")?;
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply)?;
    let reply: Value = serde_json::from_str(&reply).context("niri's reply isn't JSON")?;
    match reply.get("Ok") {
        Some(ok) => Ok(ok.clone()),
        None => bail!("niri replied {reply}"),
    }
}

/// Runs an action on a thread, logging a failure.
pub fn action(action: Value) {
    thread::spawn(move || {
        if let Err(err) = request(&serde_json::json!({ "Action": action })) {
            log::warn!("niri action failed: {err:#}");
        }
    });
}

/// Asks niri to switch to a workspace.
pub fn focus_workspace(id: u64) {
    action(serde_json::json!({ "FocusWorkspace": { "reference": { "Id": id } } }));
}

/// Asks niri to focus a window (which also restores it if it's minimized).
pub fn focus_window(id: u64) {
    action(serde_json::json!({ "FocusWindow": { "id": id } }));
}

/// Asks a window to close.
pub fn close_window(id: u64) {
    action(serde_json::json!({ "CloseWindow": { "id": id } }));
}

/// Asks niri to start a program, so it doesn't belong to the shell.
pub fn spawn_command(command: Vec<String>) {
    action(serde_json::json!({ "Spawn": { "command": command } }));
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGED: &str = r#"{"WorkspacesChanged":{"workspaces":[
        {"id":2,"idx":2,"name":null,"output":"Virtual-1","is_urgent":false,"is_active":false,"is_focused":false,"active_window_id":null},
        {"id":1,"idx":1,"name":null,"output":"Virtual-1","is_urgent":false,"is_active":true,"is_focused":true,"active_window_id":5},
        {"id":3,"idx":1,"name":null,"output":"HDMI-A-1","is_urgent":false,"is_active":true,"is_focused":false,"active_window_id":null}
    ]}}"#;

    #[test]
    fn reads_workspaces_sorted() {
        let mut state = State::default();
        assert!(state.apply(&CHANGED.replace('\n', "")));
        let ids: Vec<u64> = state.workspaces.iter().map(|w| w.id).collect();
        assert_eq!(ids, [3, 1, 2]);
    }

    #[test]
    fn activation_moves_within_the_output() {
        let mut state = State::default();
        state.apply(&CHANGED.replace('\n', ""));
        assert!(state.apply(r#"{"WorkspaceActivated":{"id":2,"focused":true}}"#));
        let get = |id| {
            state
                .workspaces
                .iter()
                .find(|w| w.id == id)
                .unwrap()
                .clone()
        };
        assert!(get(2).is_active && get(2).is_focused);
        assert!(!get(1).is_active && !get(1).is_focused);
        // The other output keeps its active workspace.
        assert!(get(3).is_active);
    }

    #[test]
    fn ignores_other_events() {
        let mut state = State::default();
        assert!(!state.apply(r#"{"ConfigLoaded":{"failed":false}}"#));
        assert!(!state.apply(r#"{"KeyboardLayoutsChanged":{}}"#));
        assert!(!state.apply("not json"));
    }

    #[test]
    fn knows_when_the_windows_are_spread_out() {
        let mut state = State::default();
        assert!(state.apply(r#"{"OverviewOpenedOrClosed":{"is_open":true}}"#) && state.overview);
        assert!(state.apply(r#"{"OverviewOpenedOrClosed":{"is_open":false}}"#) && !state.overview);
    }

    #[test]
    fn only_a_key_counts_as_switching_the_language() {
        let mut state = State::default();
        let changed = r#"{"KeyboardLayoutsChanged":{"keyboard_layouts":{"names":["English (US)","Czech"],"current_idx":0}}}"#;
        assert!(state.apply(changed));
        assert_eq!(state.layouts.names, ["English (US)", "Czech"]);
        assert!(state.apply(r#"{"KeyboardLayoutSwitched":{"idx":1}}"#));
        assert_eq!((state.layouts.current, state.layouts.switches), (1, 1));
        // Settings puts another language first.
        assert!(state.apply(&changed.replace("Czech", "German")));
        assert_eq!((state.layouts.current, state.layouts.switches), (0, 1));
    }

    #[test]
    fn keys_arrive_in_pieces_and_together() {
        let mut buffer = br#"{"Ok":"Handled"}"#.to_vec();
        assert!(take_keys(&mut buffer).unwrap().is_empty());
        buffer.extend_from_slice(b"\n{\"ShellKey\":{\"name\":\"volume-up\"}}\n{\"Shell");
        assert_eq!(take_keys(&mut buffer).unwrap(), ["volume-up"]);
        buffer.extend_from_slice(b"Key\":{\"name\":\"mute\"}}\n");
        assert_eq!(take_keys(&mut buffer).unwrap(), ["mute"]);
        assert!(buffer.is_empty());
        // A niri without them.
        buffer.extend_from_slice(b"{\"Err\":\"error parsing request\"}\n");
        assert!(take_keys(&mut buffer).is_err());
    }

    #[test]
    fn a_full_screen_window_on_the_workspace_in_use() {
        let mut state = State::default();
        state.apply(&CHANGED.replace('\n', ""));
        assert_eq!(state.focused_output(), Some("Virtual-1"));
        let window = r#"{"WindowOpenedOrChanged":{"window":{"id":5,"app_id":"mpv","workspace_id":1,"is_focused":true,"is_fullscreen":true}}}"#;
        assert!(state.apply(window));
        assert!(state.full_screen() && !state.maximized_on(Some("Virtual-1")));
        assert!(state.apply(&window.replace("\"workspace_id\":1", "\"workspace_id\":3")));
        assert!(!state.full_screen(), "it's on the other screen");
    }

    #[test]
    fn a_maximized_window_on_the_active_workspace() {
        let mut state = State::default();
        state.apply(&CHANGED.replace('\n', ""));
        assert!(!state.maximized_on(Some("Virtual-1")));
        assert!(state.apply(
            r#"{"WindowOpenedOrChanged":{"window":{"id":5,"title":"x","app_id":"foot","pid":1,"workspace_id":1,"is_focused":true,"is_floating":false,"is_urgent":false,"is_maximized":true,"layout":{}}}}"#
        ));
        assert!(state.maximized_on(Some("Virtual-1")));
        assert!(!state.maximized_on(Some("HDMI-A-1")));
        // Switching away from its workspace brings the bar back.
        assert!(state.apply(r#"{"WorkspaceActivated":{"id":2,"focused":true}}"#));
        assert!(!state.maximized_on(Some("Virtual-1")));
        assert!(state.apply(r#"{"WindowClosed":{"id":5}}"#));
        assert!(state.windows.is_empty());
    }

    #[test]
    fn focus_moves_between_windows() {
        let mut state = State::default();
        state.apply(
            r#"{"WindowsChanged":{"windows":[{"id":1,"app_id":"a","workspace_id":1,"is_focused":true},{"id":2,"app_id":"b","workspace_id":1,"is_focused":false}]}}"#,
        );
        assert!(state.apply(r#"{"WindowFocusChanged":{"id":2}}"#));
        assert!(!state.windows[0].is_focused && state.windows[1].is_focused);
    }
}
