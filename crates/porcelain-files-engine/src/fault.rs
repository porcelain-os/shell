//! Why something couldn't be done.

use std::{fmt, io};

use rustix::io::Errno;

#[derive(Debug)]
pub enum Fault {
    /// The user stopped it.
    Stopped,
    /// It would fill the disk. How much it needs, and how much there is for it.
    NoSpace {
        needed: u64,
        free: u64,
    },
    /// The disk doesn't answer: pulled out, or broken.
    DiskGone,
    /// The disk fails where this is.
    Unreadable,
    ReadOnly,
    NotAllowed,
    /// It isn't there anymore.
    Gone,
    /// Someone changed it meanwhile.
    Changed,
    /// Another program has it open, and may still write to it.
    InUse,
    /// A folder can't go into itself.
    IntoItself,
    NameTaken,
    /// A name that can't be, or that this disk can't hold.
    BadName,
    /// This disk can't hold a file of this size.
    TooBig,
    /// This disk can't hold this kind of thing, like a link on most USB sticks.
    NotOnThisDisk,
    /// Folders in folders, hundreds of times. Nobody makes that by hand.
    TooDeep,
    /// Not a file, a folder or a link.
    NotAFile,
    /// Another disk is open in this folder, or is this folder. What is on it isn't ours to remove.
    DiskInside,
    /// There is no trash where it is.
    NoTrash,
    Other(io::Error),
}

impl Fault {
    /// Whether going on with the next file makes no sense.
    pub fn ends_all(&self) -> bool {
        matches!(
            self,
            Fault::Stopped | Fault::NoSpace { .. } | Fault::DiskGone | Fault::ReadOnly
        )
    }
}

impl From<io::Error> for Fault {
    fn from(error: io::Error) -> Self {
        // One of ours that had to go through as the system's.
        let error = match error.downcast::<Self>() {
            Ok(fault) => return fault,
            Err(error) => error,
        };
        match Errno::from_io_error(&error) {
            Some(Errno::NOSPC | Errno::DQUOT) => Fault::NoSpace { needed: 0, free: 0 },
            Some(Errno::IO | Errno::NODEV | Errno::NXIO | Errno::NOTCONN | Errno::STALE) => {
                Fault::DiskGone
            }
            Some(Errno::ROFS) => Fault::ReadOnly,
            Some(Errno::ACCESS | Errno::PERM) => Fault::NotAllowed,
            Some(Errno::NOENT) => Fault::Gone,
            Some(Errno::EXIST | Errno::NOTEMPTY) => Fault::NameTaken,
            Some(Errno::NAMETOOLONG) => Fault::BadName,
            Some(Errno::FBIG) => Fault::TooBig,
            // xfs says this about a broken block.
            Some(Errno::UCLEAN) => Fault::DiskGone,
            _ => Fault::Other(error),
        }
    }
}

impl From<Errno> for Fault {
    fn from(error: Errno) -> Self {
        io::Error::from(error).into()
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let text = match self {
            Fault::Stopped => "Stopped",
            Fault::NoSpace { .. } => "The disk is full",
            Fault::DiskGone => "The disk doesn't answer",
            Fault::Unreadable => "It can't be read",
            Fault::ReadOnly => "The disk can only be read",
            Fault::NotAllowed => "Not allowed",
            Fault::Gone => "It isn't there anymore",
            Fault::Changed => "It changed meanwhile",
            Fault::InUse => "Another app still has it open",
            Fault::IntoItself => "A folder can't go into itself",
            Fault::NameTaken => "The name is taken",
            Fault::BadName => "The name can't be used here",
            Fault::TooBig => "Too big for this disk",
            Fault::NotOnThisDisk => "This disk can't hold it",
            Fault::TooDeep => "Too many folders in each other",
            Fault::NotAFile => "It isn't a file",
            Fault::DiskInside => "A disk is open in it",
            Fault::NoTrash => "This disk has no trash",
            Fault::Other(error) => return error.fmt(f),
        };
        f.write_str(text)
    }
}

impl std::error::Error for Fault {}
