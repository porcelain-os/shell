//! SELinux gives every file a label that fits its place. A file that was moved from the home folder
//! into /etc keeps the old one, and then no service may read it. So everything that gets a new place
//! here also gets the label that is usual there.

use crate::note::note;
use std::ffi::{CString, c_char, c_int, c_void};
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, OnceLock};

/// Folders in folders.
const DEEPEST: usize = 500;

type Lookup = unsafe extern "C" fn(*mut c_void, *mut *mut c_char, *const c_char, c_int) -> c_int;
type Set = unsafe extern "C" fn(*const c_char, *const c_char) -> c_int;
type Free = unsafe extern "C" fn(*mut c_char);

struct Labels {
    known: *mut c_void,
    lookup: Lookup,
    set: Set,
    free: Free,
}
// SAFETY: only used by one thread at a time, see below.
unsafe impl Send for Labels {}

static LABELS: OnceLock<Mutex<Labels>> = OnceLock::new();

/// Reads which label goes where. Without SELinux there is nothing to do.
pub fn load() {
    // SAFETY: these are the functions as libselinux has them since many years.
    unsafe {
        let library = libc::dlopen(c"libselinux.so.1".as_ptr(), libc::RTLD_NOW);
        if library.is_null() {
            return;
        }
        let find = |name: &std::ffi::CStr| {
            let found = libc::dlsym(library, name.as_ptr());
            (!found.is_null()).then_some(found)
        };
        let Some(is_on) = find(c"is_selinux_enabled") else {
            return;
        };
        let is_on: unsafe extern "C" fn() -> c_int = std::mem::transmute(is_on);
        if is_on() != 1 {
            return;
        }
        let (Some(open), Some(lookup), Some(set), Some(free)) = (
            find(c"selabel_open"),
            find(c"selabel_lookup_raw"),
            find(c"lsetfilecon_raw"),
            find(c"freecon"),
        ) else {
            return;
        };
        let open: unsafe extern "C" fn(u32, *const c_void, u32) -> *mut c_void =
            std::mem::transmute(open);
        // 0 is for files.
        let known = open(0, null(), 0);
        if known.is_null() {
            note!(
                4,
                "the labels can't be read: {}",
                std::io::Error::last_os_error()
            );
            return;
        }
        let _ = LABELS.set(Mutex::new(Labels {
            known,
            lookup: std::mem::transmute::<*mut c_void, Lookup>(lookup),
            set: std::mem::transmute::<*mut c_void, Set>(set),
            free: std::mem::transmute::<*mut c_void, Free>(free),
        }));
    }
}

/// To this and all that is in it.
pub fn give(path: &Path) {
    let Some(labels) = LABELS.get() else { return };
    let labels = labels.lock().unwrap();
    if let Ok(meta) = fs::symlink_metadata(path) {
        labels.give(path, meta.dev(), 0);
    }
}

impl Labels {
    fn give(&self, path: &Path, disk: u64, depth: usize) {
        let Ok(meta) = fs::symlink_metadata(path) else {
            return;
        };
        let Ok(name) = CString::new(path.as_os_str().as_bytes()) else {
            return;
        };
        if meta.dev() != disk {
            return;
        }
        let mut label = null_mut();
        // SAFETY: `label` is only used when it was found, and given back once.
        unsafe {
            if (self.lookup)(self.known, &mut label, name.as_ptr(), meta.mode() as c_int) == 0 {
                // Sticks have none.
                (self.set)(name.as_ptr(), label);
                (self.free)(label);
            }
        }
        if meta.is_dir() && depth < DEEPEST {
            for entry in fs::read_dir(path).into_iter().flatten().flatten() {
                self.give(&entry.path(), disk, depth + 1);
            }
        }
    }
}
