//! Checksums, to compare a file with what its maker says about it.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::sync_channel;
use std::thread;

use md5::Md5;
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::sys::Mark;
use crate::{Control, Fault};

/// Read at once. Two wait for the slowest of the three.
const PIECE: usize = 1 << 20;
const AHEAD: usize = 2;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sums {
    pub sha256: String,
    pub sha1: String,
    pub md5: String,
}

/// Reads the file once and adds up all three at the same time. Tells how much of it is done.
pub fn sums(path: &Path, control: &Control, mut tell: impl FnMut(u64)) -> Result<Sums, Fault> {
    let before = Mark::at(&path.canonicalize()?)?;
    let mut file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Fault::NotAFile);
    }
    let sums = thread::scope(|scope| {
        fn adds<D: Digest>(pieces: impl IntoIterator<Item = Arc<Vec<u8>>>) -> String {
            let mut sum = D::new();
            pieces.into_iter().for_each(|piece| sum.update(&**piece));
            let bytes = sum.finalize();
            bytes.iter().map(|byte| format!("{byte:02x}")).collect()
        }
        let (to_sha256, pieces) = sync_channel(AHEAD);
        let sha256 = scope.spawn(|| adds::<Sha256>(pieces));
        let (to_sha1, pieces) = sync_channel(AHEAD);
        let sha1 = scope.spawn(|| adds::<Sha1>(pieces));
        let (to_md5, pieces) = sync_channel(AHEAD);
        let md5 = scope.spawn(|| adds::<Md5>(pieces));
        let mut done = 0;
        loop {
            control.check()?;
            let mut piece = Vec::with_capacity(PIECE);
            let read = (&mut file).take(PIECE as u64).read_to_end(&mut piece)?;
            if read == 0 {
                break;
            }
            let piece = Arc::new(piece);
            for to in [&to_sha256, &to_sha1, &to_md5] {
                to.send(piece.clone()).expect("it reads to the end");
            }
            done += read as u64;
            tell(done);
        }
        drop((to_sha256, to_sha1, to_md5));
        let sum = |adds: thread::ScopedJoinHandle<_>| adds.join().expect("adding doesn't fail");
        Ok::<_, Fault>(Sums {
            sha256: sum(sha256),
            sha1: sum(sha1),
            md5: sum(md5),
        })
    })?;
    // Written to while it was read: the sums belong to no whole file.
    if Mark::at(&path.canonicalize()?)? != before {
        return Err(Fault::Changed);
    }
    Ok(sums)
}
