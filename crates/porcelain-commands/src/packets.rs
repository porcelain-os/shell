//! `packets`: which app talks to which address, live, for as long as it runs.
//!
//! The kernel hands over the first bytes of every packet, which say from where, to where and how
//! much, never what's inside. The owner of a connection is found the way `ss` and `lsof` do it,
//! in /proc. Names come from the system's own name lookups; an app that looks names up by
//! itself (some browsers can) shows with plain addresses.

mod names;
mod owners;
mod wire;

use std::collections::{HashMap, HashSet};
use std::io::{self, IsTerminal as _, Write as _};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::termios::tcgetwinsize;

use crate::help::Help;
use crate::{system, ui};
use names::Names;
use owners::Owners;
use wire::{Flow, Way, Wire};

pub const HELP: Help = Help {
    name: "packets",
    short: "Shows which app talks to which address",
    usage: "packets",
    more: "Adds new ones as they come, until Ctrl+C. It never sees what they say. Needs the\npassword.",
    options: &[],
    examples: &[
        ("packets", "A table with how much each one moves"),
        (
            "packets > list.txt",
            "A list in a file, each app and address once",
        ),
    ],
};
const REDRAW: Duration = Duration::from_millis(500); // not a design value
/// After this without a packet, a line is dimmed.
const QUIET: Duration = Duration::from_secs(5); // not a design value
/// A connection this quiet is forgotten; what it moved stays counted.
const FORGET: Duration = Duration::from_secs(120); // not a design value
/// How often, and how many times, to look for a connection's owner.
const RETRY: Duration = Duration::from_millis(100); // not a design value
const TRIES: u32 = 20; // not a design value
const WIDTH: usize = 80; // not a design value

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

struct Connection {
    app: Option<String>,
    tried: Instant,
    tries: u32,
    seen: Instant,
    /// Not yet in a row, as long as nobody owns it.
    received: u64,
    sent: u64,
    ours: bool,
}

/// One app and one address, whatever number of connections there are between them.
struct Row {
    app: String,
    peer: std::net::IpAddr,
    port: Option<u16>,
    received: u64,
    sent: u64,
    seen: Instant,
}

/// A line of the table: a site can have several addresses.
struct Shown<'a> {
    app: &'a str,
    address: String,
    received: u64,
    sent: u64,
    seen: Instant,
}

pub fn run(args: &[String]) -> anyhow::Result<ExitCode> {
    if !args.is_empty() {
        return ui::usage(args, &HELP).map_or_else(|| ui::wrong(&HELP), Ok);
    }
    if !system::is_admin() {
        return Err(system::as_admin("packets", args));
    }
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only sets a flag.
        unsafe {
            libc::signal(
                signal,
                stop as extern "C" fn(libc::c_int) as libc::sighandler_t,
            )
        };
    }
    let wire = Wire::open()?;
    let names = Names::watch();
    let mut table = Table::new();
    let live = io::stdout().is_terminal();
    if live {
        // The screen that editors use, so what was there comes back.
        print!("\x1b[?1049h\x1b[?25l");
    }
    let result = follow(&wire, &names, &mut table, live);
    if live {
        print!("\x1b[?25h\x1b[?1049l");
        print!("{}", table.draw(&names, usize::MAX, false));
        let _ = io::stdout().flush();
    }
    result.map(|()| ExitCode::SUCCESS)
}

fn follow(wire: &Wire, names: &Names, table: &mut Table, live: bool) -> anyhow::Result<()> {
    let mut drawn: Option<Instant> = None;
    while !STOP.load(Ordering::Relaxed) {
        while let Some((flow, way, bytes)) = wire.next()? {
            table.count(flow, way, bytes);
            // On a busy line there is always another one.
            if drawn.is_none_or(|at| at.elapsed() >= REDRAW) {
                break;
            }
        }
        if drawn.is_none_or(|at| at.elapsed() >= REDRAW) {
            table.settle();
            if live {
                let rows = tcgetwinsize(io::stdout()).map_or(24, |size| size.ws_row); // not a design value
                print!("\x1b[H{}\x1b[J", table.draw(names, rows.into(), true));
                io::stdout().flush()?;
            } else {
                table.tell(names)?;
            }
            drawn = Some(Instant::now());
        }
        let left = drawn.map_or(Duration::ZERO, |at| REDRAW.saturating_sub(at.elapsed()));
        let mut fds = [PollFd::new(wire, PollFlags::IN)];
        let left = Timespec::try_from(left)?;
        match poll(&mut fds, Some(&left)) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok(())
}

struct Table {
    owners: Owners,
    connections: HashMap<Flow, Connection>,
    rows: Vec<Row>,
    /// For a pipe or a file: the lines written already.
    told: HashSet<String>,
}

impl Table {
    fn new() -> Self {
        Self {
            owners: Owners::new(),
            connections: HashMap::new(),
            rows: Vec::new(),
            told: HashSet::new(),
        }
    }

    fn count(&mut self, flow: Flow, way: Way, bytes: u64) {
        if self.owners.was_over(&flow) {
            return;
        }
        let now = Instant::now();
        let connection = self.connections.entry(flow).or_insert_with(|| Connection {
            app: None,
            tried: now,
            tries: 0,
            seen: now,
            received: 0,
            sent: 0,
            ours: false,
        });
        connection.seen = now;
        match way {
            Way::In => connection.received += bytes,
            Way::Out => connection.sent += bytes,
        }
        connection.ours |= way == Way::Out;
        // At once: some connections are over in a moment.
        let due = connection.tries == 0 || connection.tried.elapsed() >= RETRY;
        if connection.app.is_none() && connection.tries < TRIES && due {
            connection.tries += 1;
            connection.app = self.owners.find(&flow);
            connection.tried = Instant::now();
        }
    }

    /// Moves what was counted into the rows.
    fn settle(&mut self) {
        for (flow, connection) in &mut self.connections {
            if connection.received == 0 && connection.sent == 0 {
                continue;
            }
            let given_up = connection.tries >= TRIES || connection.seen.elapsed() > RETRY * TRIES;
            let app = match &connection.app {
                Some(app) => app.clone(),
                // Something knocks, and nobody opens.
                None if !connection.ours => continue,
                None if given_up => "Unknown".to_owned(),
                None => continue,
            };
            let port = shown_port(flow);
            let row = self
                .rows
                .iter_mut()
                .find(|row| row.peer == flow.peer.ip() && row.port == port && row.app == app);
            let row = match row {
                Some(row) => row,
                None => {
                    // The apps in the order they came, each with its addresses together.
                    let end = self.rows.iter().rposition(|row| row.app == app);
                    let at = end.map_or(self.rows.len(), |end| end + 1);
                    let row = Row {
                        app,
                        peer: flow.peer.ip(),
                        port,
                        received: 0,
                        sent: 0,
                        seen: connection.seen,
                    };
                    self.rows.insert(at, row);
                    &mut self.rows[at]
                }
            };
            row.received += std::mem::take(&mut connection.received);
            row.sent += std::mem::take(&mut connection.sent);
            row.seen = row.seen.max(connection.seen);
        }
        self.connections
            .retain(|_, connection| connection.seen.elapsed() < FORGET);
    }

    fn draw(&self, names: &Names, height: usize, live: bool) -> String {
        // One line for the names of the columns, one so that the last doesn't scroll.
        let space = height.saturating_sub(2);
        let mut shown: Vec<Shown> = Vec::new();
        for row in &self.rows {
            let address = address(row, names);
            let same = |known: &&mut Shown| known.app == row.app && known.address == address;
            match shown.iter_mut().find(same) {
                Some(known) => {
                    known.received += row.received;
                    known.sent += row.sent;
                    known.seen = known.seen.max(row.seen);
                }
                None => shown.push(Shown {
                    app: &row.app,
                    address,
                    received: row.received,
                    sent: row.sent,
                    seen: row.seen,
                }),
            }
        }
        if shown.len() > space {
            let mut newest: Vec<_> = shown.iter().map(|row| row.seen).collect();
            newest.sort_unstable_by(|a, b| b.cmp(a));
            let oldest = newest.get(space.saturating_sub(1)).copied();
            shown.retain(|row| oldest.is_some_and(|oldest| row.seen >= oldest));
        }
        let width = tcgetwinsize(io::stdout()).map_or(WIDTH, |size| size.ws_col.into());
        let app_width = shown.iter().map(|row| row.app.chars().count()).max();
        let app_width = app_width.unwrap_or(0).clamp(8, 24); // not a design value
        // Two numbers of 9, and the gaps.
        let peer_width = width.saturating_sub(app_width + 24).clamp(16, 60); // not a design value
        let mut text = String::new();
        let end = if live { "\x1b[K\n" } else { "\n" };
        if live || !shown.is_empty() {
            let title = format!(
                "{:app_width$}  {:peer_width$}  {:>9}  {:>9}",
                "App", "Address", "In", "Out"
            );
            text += &format!("{}{end}", ui::dim(title));
        }
        let mut last = "";
        for row in shown {
            let app = if row.app == last { "" } else { row.app };
            last = row.app;
            let line = format!(
                "{:app_width$}  {:peer_width$}  {:>9}  {:>9}",
                fit(app, app_width),
                fit(&row.address, peer_width),
                ui::bytes(row.received),
                ui::bytes(row.sent),
            );
            let quiet = live && row.seen.elapsed() > QUIET;
            text += &if quiet { ui::dim(line) } else { line };
            text += end;
        }
        text
    }

    /// One line for everything new.
    fn tell(&mut self, names: &Names) -> io::Result<()> {
        let mut out = io::stdout().lock();
        for row in &self.rows {
            let line = format!("{}\t{}", row.app, address(row, names));
            if !self.told.contains(&line) {
                writeln!(out, "{line}")?;
                self.told.insert(line);
            }
        }
        out.flush()
    }
}

/// The ports of web pages, name lookups and the clock are no news, and those that a computer
/// picks for itself mean nothing.
fn shown_port(flow: &Flow) -> Option<u16> {
    let port = flow.peer.port();
    let picked = port >= 32768; // not a design value
    (!matches!(port, 0 | 53 | 80 | 123 | 443) && !picked).then_some(port)
}

fn address(row: &Row, names: &Names) -> String {
    let name = names.of(row.peer).unwrap_or_else(|| row.peer.to_string());
    match row.port {
        Some(port) => format!("{name} port {port}"),
        None => name,
    }
}

/// Cuts a text that is too long at its end.
fn fit(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let cut: String = text.chars().take(width.saturating_sub(1)).collect();
    format!("{cut}…")
}

/// Names come from outside, and could hold what a Terminal takes for commands.
fn plain(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(port: u16) -> Flow {
        Flow {
            protocol: wire::TCP,
            local: "10.0.0.2:40000".parse().unwrap(),
            peer: format!("93.184.215.14:{port}").parse().unwrap(),
        }
    }

    #[test]
    fn only_telling_ports_show() {
        assert_eq!(shown_port(&flow(443)), None);
        assert_eq!(shown_port(&flow(22)), Some(22));
        assert_eq!(shown_port(&flow(51820)), None);
    }

    #[test]
    fn counts_one_line_for_an_app_and_an_address() {
        let mut table = Table::new();
        let connection = |app: Option<&str>, ours| Connection {
            app: app.map(str::to_owned),
            tried: Instant::now(),
            tries: TRIES,
            seen: Instant::now(),
            received: 1000,
            sent: 10,
            ours,
        };
        let mut second = flow(443);
        second.local.set_port(40001);
        table
            .connections
            .insert(flow(443), connection(Some("Web"), true));
        table
            .connections
            .insert(second, connection(Some("Web"), true));
        table.connections.insert(flow(22), connection(None, true));
        table.connections.insert(flow(25), connection(None, false));
        table.settle();
        table.settle();
        assert_eq!(table.rows.len(), 2, "one that nobody answers doesn't count");
        let web = table.rows.iter().find(|row| row.app == "Web").unwrap();
        assert_eq!((web.received, web.sent), (2000, 20));
        assert!(table.rows.iter().any(|row| row.app == "Unknown"));
        let text = table.draw(&Names::none(), usize::MAX, false);
        assert!(text.contains("93.184.215.14 port 22"), "{text}");
    }

    #[test]
    fn long_and_hostile_names() {
        assert_eq!(fit("abcdef", 4), "abc…");
        assert_eq!(fit("abcd", 4), "abcd");
        assert_eq!(plain("a\x1b[2Jb\n"), "a[2Jb");
    }
}
