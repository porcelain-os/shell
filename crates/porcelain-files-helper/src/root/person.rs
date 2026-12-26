//! Who asks, whether they are an administrator right now, and whether they gave their password once.

use std::ffi::{CStr, CString, OsStr};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

/// Only root can look into it or change it.
const KEEPS: &str = "/var/lib/porcelain-files";
/// Whoever is in it is an administrator here.
const ADMINISTRATORS: &CStr = c"wheel";

pub struct Person {
    pub user: u32,
    pub group: u32,
    pub name: String,
    pub home: PathBuf,
    pub administrator: bool,
}

impl fmt::Display for Person {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} ({})", self.name, self.user)
    }
}

impl Person {
    pub fn find(user: u32) -> io::Result<Self> {
        if user == 0 {
            return Err(io::Error::other("root doesn't need this"));
        }
        // SAFETY: there is only one thread yet, so nobody else changes what these return. It is
        // copied before the next one is called.
        unsafe {
            let found = libc::getpwuid(user);
            if found.is_null() {
                return Err(io::Error::other("nobody has this number"));
            }
            let name = CStr::from_ptr((*found).pw_name).to_owned();
            let home = CStr::from_ptr((*found).pw_dir).to_bytes();
            let home = PathBuf::from(OsStr::from_bytes(home));
            let group = (*found).pw_gid;
            let administrators = libc::getgrnam(ADMINISTRATORS.as_ptr());
            let administrator = !administrators.is_null()
                && groups(&name, group)?.contains(&(*administrators).gr_gid);
            Ok(Self {
                user,
                group,
                name: name.to_string_lossy().into_owned(),
                // /home is a link here.
                home: fs::canonicalize(&home).unwrap_or(home),
                administrator,
            })
        }
    }

    fn note(&self) -> PathBuf {
        Path::new(KEEPS).join("allowed").join(self.user.to_string())
    }

    /// A number can go to someone new, so the name has to be the same as well.
    pub fn is_allowed(&self) -> bool {
        let ours = |path: &Path| {
            fs::symlink_metadata(path)
                .is_ok_and(|meta| meta.uid() == 0 && meta.mode() & 0o022 == 0 && !meta.is_symlink())
        };
        let note = self.note();
        note.ancestors().take(3).all(ours)
            && fs::read(&note).is_ok_and(|name| name == self.name.as_bytes())
    }

    pub fn allow(&self) -> io::Result<()> {
        let note = self.note();
        let folder = note.parent().ok_or(io::ErrorKind::NotFound)?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
        // Whole or not at all, also when the power goes.
        let new = note.with_extension(std::process::id().to_string());
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)?;
        let written = file
            .write_all(self.name.as_bytes())
            .and_then(|()| file.sync_all());
        if let Err(error) = written.and_then(|()| fs::rename(&new, &note)) {
            let _ = fs::remove_file(&new);
            return Err(error);
        }
        fs::File::open(folder)?.sync_all()
    }

    pub fn take_back(&self) -> io::Result<()> {
        match fs::remove_file(self.note()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    /// The engine works with this person's trash, and notes down in our own place what isn't whole.
    pub fn prepare(&self) {
        // SAFETY: there is only one thread yet.
        unsafe {
            std::env::set_var("HOME", &self.home);
            std::env::remove_var("XDG_DATA_HOME");
            std::env::set_var("XDG_STATE_HOME", KEEPS);
        }
        crate::labels::load();
        crate::places::load();
        porcelain_files_engine::works_for(porcelain_files_engine::Person {
            user: self.user,
            group: self.group,
            placed: crate::labels::give,
        });
    }
}

/// All groups that someone is in, asked anew.
///
/// # Safety
/// Only while there is one thread.
unsafe fn groups(name: &CString, own: u32) -> io::Result<Vec<u32>> {
    let mut count: libc::c_int = 64;
    loop {
        let mut all = vec![0; count as usize];
        let room = count;
        // SAFETY: there is room for as many as `count` says.
        let done = unsafe { libc::getgrouplist(name.as_ptr(), own, all.as_mut_ptr(), &mut count) };
        if done >= 0 {
            all.truncate(count as usize);
            return Ok(all);
        }
        if count <= room {
            return Err(io::Error::other("the groups can't be read"));
        }
    }
}
