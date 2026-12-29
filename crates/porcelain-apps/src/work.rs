//! Installing, uninstalling and updating, from start to end.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context as _, ensure};

use crate::export;
use crate::list::{self, Known};
use crate::look::{Heard, look};
use crate::reader::{About, Kind};
use crate::run;
use crate::step::{Teller, Why};
use crate::store::{Id, Installed, Person, State, Store};
use crate::system::{Change, Systems, fits, stop};

/// No package is larger, and no address may fill the disk.
const LARGEST: &str = "4000000000";

/// What the package says about itself. That's at its start, so it takes no time.
fn about(file: &Path) -> anyhow::Result<About> {
    let mut about = None;
    let looked = look(file, "", |heard| {
        if let Heard::About(found) = heard {
            about = Some(found);
        }
        about.is_none()
    });
    match about {
        Some(about) => Ok(about),
        None => Err(looked.err().unwrap_or_else(|| Why::Broken.into())).context(Why::Broken),
    }
}

pub fn install(file: &Path, teller: &mut Teller) -> anyhow::Result<Id> {
    let (store, person) = (Store::new()?, Person::me()?);
    let file = fs::canonicalize(file)?;
    let about = about(&file)?;
    fits(about.kind, &about.machine)?;
    ensure!(!about.driver, Why::Unfit);
    let known = list::find(about.kind, &about.package);
    let id = Id {
        kind: about.kind,
        package: about.package,
    };
    let _held = store.hold()?;
    let mut state = store.load()?;
    let systems = Systems::new(&store, &person)?;
    let is_first = store.system(id.kind).is_none();
    let change = systems.change(id.kind, teller)?;
    teller.part(if is_first { 0.6 } else { 0.02 }, 0.97);
    change.install(&file, known.as_ref(), teller)?;
    settle(&store, &mut state, change, &[(id.clone(), known, None)])?;
    teller.part(1., 1.);
    Ok(id)
}

/// Makes a change the one that counts, and shows these apps as they are in it.
fn settle(
    store: &Store,
    state: &mut State,
    change: Change,
    apps: &[(Id, Option<Known>, Option<String>)],
) -> anyhow::Result<()> {
    let mut ready = Vec::new();
    for (id, known, newest) in apps {
        let (version, bytes, entries) = change.facts(&id.package)?;
        let picture = known.as_ref().map_or("", |known| &known.picture);
        let export = export::prepare(store, id, &change.folder, &entries, picture)?;
        let old = state.find(id);
        let name = known.as_ref().map(|known| known.name.clone());
        let name = name
            .filter(|name| !name.is_empty())
            .or_else(|| export.name.clone());
        let app = Installed {
            id: id.clone(),
            name: name.unwrap_or_else(|| id.package.clone()),
            version,
            bytes,
            files: Vec::new(),
            opens: export.opens.clone(),
            newest: newest
                .clone()
                .or_else(|| Some(old?.newest.clone()))
                .unwrap_or_default(),
        };
        ready.push((app, export));
    }
    // The last moment to cancel.
    stop::check()?;
    change.keep()?;
    for (mut app, export) in ready {
        let at = state.apps.iter().position(|old| old.id == app.id);
        let before = at.map(|at| state.apps.remove(at).files).unwrap_or_default();
        app.files = export.write(&before)?;
        state.apps.push(app);
        store.save(state)?;
    }
    Ok(())
}

/// It goes with everything it kept for itself. The person's files stay: they are elsewhere.
pub fn uninstall(id: &Id, teller: &mut Teller) -> anyhow::Result<()> {
    let (store, person) = (Store::new()?, Person::me()?);
    let _held = store.hold()?;
    let mut state = store.load()?;
    let app = state.find(id).context("it isn't installed")?.clone();
    if let Err(err) = run::quit(id) {
        log::warn!("{id} may still run: {err:#}");
    }
    let systems = Systems::new(&store, &person)?;
    let is_last = !state
        .apps
        .iter()
        .any(|other| other.id.kind == id.kind && other.id != *id);
    if is_last {
        teller.part(0., 1.);
    } else {
        let change = systems.change(id.kind, teller)?;
        teller.part(0.1, 0.95);
        change.uninstall(&id.package, teller)?;
        change.keep()?;
    }
    export::remove(app.files.iter());
    export::refresh();
    state.apps.retain(|other| other.id != *id);
    store.save(&state)?;
    systems.remove(&store.home(id));
    let _ = fs::remove_dir_all(run::passing(id));
    if is_last {
        // Nobody needs its system now.
        systems.remove(&store.kind(id.kind));
    }
    Ok(())
}

/// Everything there is something newer of. Apps that run go on in the old one until they're closed.
pub fn update(teller: &mut Teller) -> anyhow::Result<()> {
    let (store, person) = (Store::new()?, Person::me()?);
    let mut worst = Ok(());
    for kind in [Kind::Debian, Kind::Fedora] {
        // Not over both: somebody may want to install something meanwhile.
        let _held = store.hold()?;
        let mut state = store.load()?;
        if state.apps.iter().any(|app| app.id.kind == kind)
            && let Err(err) = update_kind(&store, &person, &mut state, kind, teller)
        {
            log::error!("no updates for {}: {err:#}", kind.name());
            worst = Err(err);
        }
    }
    worst
}

struct News {
    id: Id,
    file: PathBuf,
    newest: String,
}

fn update_kind(
    store: &Store,
    person: &Person,
    state: &mut State,
    kind: Kind,
    teller: &mut Teller,
) -> anyhow::Result<()> {
    let systems = Systems::new(store, person)?;
    systems.tidy();
    let mine: Vec<Installed> = state
        .apps
        .iter()
        .filter(|app| app.id.kind == kind)
        .cloned()
        .collect();
    let folder = store.kind(kind).join("cache/news");
    fs::create_dir_all(store.kind(kind).join("cache"))?;
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir(&folder)?;
    let mut news = Vec::new();
    for app in &mine {
        let known = list::find(kind, &app.id.package);
        let address = known.as_ref().map_or("", |known| known.update(kind));
        if address.is_empty() {
            continue;
        }
        match newer(app, address, &folder) {
            Ok(Some(found)) => news.push(found),
            Ok(None) => {}
            Err(err) => log::warn!("{}: {err:#}", app.id),
        }
    }
    let has_more = systems.has_news(kind)?;
    if news.is_empty() && !has_more {
        let _ = fs::remove_dir_all(&folder);
        return Ok(());
    }
    let change = systems.change(kind, teller)?;
    if has_more {
        change.update(teller)?;
    }
    let mut newest = std::collections::HashMap::new();
    for app in news {
        let known = list::find(kind, &app.id.package);
        change.install(&app.file, known.as_ref(), teller)?;
        newest.insert(app.id.package, app.newest);
    }
    let apps: Vec<_> = mine
        .into_iter()
        .map(|app| {
            let known = list::find(kind, &app.id.package);
            let newest = newest.remove(&app.id.package);
            (app.id, known, newest)
        })
        .collect();
    let _ = fs::remove_dir_all(&folder);
    settle(store, state, change, &apps)
}

/// Asks the maker's server whether its newest file is another one, and gets it then.
fn newer(app: &Installed, address: &str, folder: &Path) -> anyhow::Result<Option<News>> {
    ensure!(address.starts_with("https://"), "no safe address");
    let ask = |more: &[&str]| -> anyhow::Result<String> {
        let out = Command::new("/usr/bin/curl")
            .args([
                "--silent",
                "--show-error",
                "--fail",
                "--location",
                "--proto",
                "=https",
            ])
            .args([
                "--connect-timeout",
                "20",
                "--speed-time",
                "45",
                "--speed-limit",
                "1",
            ])
            .args(["--max-filesize", LARGEST])
            .args(more)
            .args(["--", address])
            .stdin(Stdio::null())
            .output()
            .context("no curl")?;
        let said = String::from_utf8_lossy(&out.stderr);
        ensure!(out.status.success(), "{}", said.trim());
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let looks = "%{url_effective} %header{etag} %header{last-modified} %header{content-length}";
    let newest = ask(&["--head", "--output", "/dev/null", "--write-out", looks])?;
    if newest == app.newest {
        return Ok(None);
    }
    let file = folder.join(&app.id.package);
    ask(&["--output", &file.to_string_lossy()])?;
    let about = about(&file)?;
    ensure!(
        about.kind == app.id.kind && about.package == app.id.package,
        "{} is another app",
        about.package
    );
    fits(about.kind, &about.machine)?;
    Ok(Some(News {
        id: app.id.clone(),
        file,
        newest,
    }))
}
