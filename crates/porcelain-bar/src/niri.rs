//! Workspaces from niri's IPC event stream, and switching workspaces.

use std::env;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::thread;

use anyhow::{Context, bail};
use serde::Deserialize;
use serde_json::Value;

use crate::Message;

/// A workspace as niri reports it (the fields the bar uses).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Workspace {
    pub id: u64,
    pub idx: u8,
    pub output: Option<String>,
    pub is_active: bool,
    pub is_focused: bool,
}

/// Follows niri's event stream on a thread and sends the workspaces after every change.
pub fn spawn(sender: calloop::channel::Sender<Message>) {
    thread::Builder::new()
        .name("niri".into())
        .spawn(move || {
            if let Err(err) = follow(&sender) {
                log::warn!("niri event stream ended: {err:#}");
            }
        })
        .expect("can't start a thread");
}

fn connect() -> anyhow::Result<UnixStream> {
    let path = env::var_os("NIRI_SOCKET").context("NIRI_SOCKET is not set")?;
    UnixStream::connect(&path).with_context(|| format!("can't connect to {path:?}"))
}

fn follow(sender: &calloop::channel::Sender<Message>) -> anyhow::Result<()> {
    let mut stream = connect()?;
    stream.write_all(b"\"EventStream\"\n")?;
    let mut lines = BufReader::new(stream).lines();

    let reply = lines.next().context("no reply")??;
    if !reply.contains("\"Ok\"") {
        bail!("niri refused the event stream: {reply}");
    }

    let mut workspaces = Vec::new();
    for line in lines {
        let line = line?;
        if apply_event(&mut workspaces, &line)
            && sender
                .send(Message::Workspaces(workspaces.clone()))
                .is_err()
        {
            break;
        }
    }
    Ok(())
}

/// Applies one event line to `workspaces`. Returns whether they changed.
fn apply_event(workspaces: &mut Vec<Workspace>, line: &str) -> bool {
    let Ok(event) = serde_json::from_str::<Value>(line) else {
        log::debug!("can't parse niri event: {line}");
        return false;
    };

    if let Some(changed) = event.get("WorkspacesChanged") {
        match serde_json::from_value::<Vec<Workspace>>(changed["workspaces"].clone()) {
            Ok(mut new) => {
                new.sort_by(|a, b| (&a.output, a.idx).cmp(&(&b.output, b.idx)));
                let changed = *workspaces != new;
                *workspaces = new;
                changed
            }
            Err(err) => {
                log::debug!("can't parse niri workspaces: {err}");
                false
            }
        }
    } else if let Some(activated) = event.get("WorkspaceActivated") {
        let (Some(id), focused) = (activated["id"].as_u64(), activated["focused"].as_bool()) else {
            return false;
        };
        let Some(output) = workspaces
            .iter()
            .find(|w| w.id == id)
            .map(|w| w.output.clone())
        else {
            return false;
        };
        for ws in workspaces.iter_mut() {
            if ws.output == output {
                ws.is_active = ws.id == id;
            }
            if focused == Some(true) {
                ws.is_focused = ws.id == id;
            }
        }
        true
    } else {
        false
    }
}

/// Asks niri to switch to a workspace.
pub fn focus_workspace(id: u64) {
    thread::spawn(move || {
        let result = (|| -> anyhow::Result<()> {
            let mut stream = connect()?;
            let request = serde_json::json!({
                "Action": { "FocusWorkspace": { "reference": { "Id": id } } }
            });
            writeln!(stream, "{request}")?;
            let mut reply = String::new();
            BufReader::new(stream).read_line(&mut reply)?;
            if !reply.contains("\"Ok\"") {
                bail!("niri replied {}", reply.trim());
            }
            Ok(())
        })();
        if let Err(err) = result {
            log::warn!("can't switch to workspace {id}: {err:#}");
        }
    });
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
        let mut ws = Vec::new();
        assert!(apply_event(&mut ws, &CHANGED.replace('\n', "")));
        let ids: Vec<u64> = ws.iter().map(|w| w.id).collect();
        assert_eq!(ids, [3, 1, 2]);
    }

    #[test]
    fn activation_moves_within_the_output() {
        let mut ws = Vec::new();
        apply_event(&mut ws, &CHANGED.replace('\n', ""));
        assert!(apply_event(
            &mut ws,
            r#"{"WorkspaceActivated":{"id":2,"focused":true}}"#
        ));
        let get = |id| ws.iter().find(|w| w.id == id).unwrap().clone();
        assert!(get(2).is_active && get(2).is_focused);
        assert!(!get(1).is_active && !get(1).is_focused);
        // The other output keeps its active workspace.
        assert!(get(3).is_active);
    }

    #[test]
    fn ignores_other_events() {
        let mut ws = Vec::new();
        assert!(!apply_event(
            &mut ws,
            r#"{"WindowFocusChanged":{"id":null}}"#
        ));
        assert!(!apply_event(&mut ws, "not json"));
    }
}
