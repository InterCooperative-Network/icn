//! Finishing a store whose creation was interrupted.
//!
//! A process that ends while sled writes the first few bytes of a new store leaves a folder no later open accepts
//! ([`icn_store::sled_conf`]). The N2-A startup gate opens every store first, so the node then refused every start until
//! somebody repaired the file by hand, although nothing had been lost. [`complete`] appends the missing bytes.
//!
//! # When it acts
//!
//! Only if all of this holds. Anything else is left exactly as it is, and the gate refuses it as before.
//!
//! 1. The folder is exactly what the interruption leaves ([`icn_store::sled_conf::interrupted_creation`]): the settings
//!    text whole, the checksum missing or cut, no `db`, nothing else.
//! 2. The store is new. The last startup receipt exists, is readable, says `clear` and does not name the store. The
//!    gate writes a receipt only after it has opened and read every database there is, so a store it does not name did
//!    not exist when the last run started. A store that *is* named was complete once. Its `db` is missing, which is a
//!    loss and not an interrupted creation.
//! 3. The caller holds the data directory's storage lock, and no restore is incomplete.
//! 4. A record of what is about to be done is on disk.
//!
//! What this cannot exclude: a store that was created *and used* since that receipt, and that then lost every data file
//! and had `conf` cut to one of these exact lengths. The receipt proves that the store did not exist when the last run
//! started, not that it stayed empty during that run. Throughout a node's first run that is every store. No interruption
//! does this to a used store: sled writes `conf` again only if it is missing or at most 8 bytes long, and never removes
//! `db`. It takes separate manipulations of the folder. If it happens, the rows are gone before this code runs, but the
//! refusal that would have pointed to the loss does not come; the record and a warning in the log are what is left.
//!
//! # What it does
//!
//! It appends. No byte that was there is changed, nothing is renamed or removed, and the result is the file sled would
//! have written. Interrupted itself, it leaves the same state, which the next start completes, or a file without its last
//! byte, which sled accepts, or a complete one.
//!
//! It never decides whether a node may start. The gate audits the completed store like any other, and whether a store
//! *may* be empty stays with its owner: the authority registry still refuses an empty store on a node that had
//! initialized one (ADR-0088).

use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{bail, Context, Result};
use icn_store::did_collision_scan::find_sled_roots;
use icn_store::n2a_startup_gate::{last_receipt, GateReceipt, Verdict};
use icn_store::sled_conf;

use crate::restore_marker::{refuse_if_restore_incomplete, sync_directory};
use crate::DataDirLock;

/// One JSON object per line and per completion, in the data directory. Only ever appended to.
pub const RECORD_FILE_NAME: &str = "interrupted-store-creations.jsonl";

const WHAT: &str = "completing an interrupted store creation";

/// A store whose creation was interrupted, and what was done about it.
#[derive(Debug)]
pub struct Finding {
    pub store: PathBuf,
    /// The bytes `conf` held before and after, or why nothing was written.
    pub outcome: Result<(usize, usize)>,
}

/// Complete every store under `data_dir` whose creation was provably interrupted.
///
/// Call it before the startup gate, which stays the only judge of whether the node may start. One finding per store in
/// that state; none at all on a healthy node, which is only read. An error means that nothing was looked at.
pub fn complete(data_dir: &Path, lock: &DataDirLock, now: SystemTime) -> Result<Vec<Finding>> {
    if lock.path() != DataDirLock::lock_path(data_dir) {
        bail!(
            "the lock offered is {}, not the storage lock of {}",
            lock.path().display(),
            data_dir.display()
        );
    }
    refuse_if_restore_incomplete(data_dir, WHAT)?;

    let interrupted: Vec<_> = find_sled_roots(data_dir)?
        .into_iter()
        .filter(|root| sled_conf::interrupted_creation(root).is_some())
        .collect();
    Ok(interrupted
        .into_iter()
        .map(|store| Finding {
            outcome: complete_one(data_dir, &store, lock, now),
            store,
        })
        .collect())
}

fn complete_one(
    data_dir: &Path,
    store: &Path,
    lock: &DataDirLock,
    now: SystemTime,
) -> Result<(usize, usize)> {
    let receipt = proof_that_it_is_new(data_dir, store)?;

    // One handle from here on: what is read is what is appended to.
    let path = store.join("conf");
    let mut conf = open_regular(&path)?;
    let mut bytes = Vec::new();
    conf.read_to_end(&mut bytes)
        .with_context(|| format!("cannot read {}", path.display()))?;
    if !sled_conf::is_unfinished(&bytes) || sled_conf::interrupted_creation(store).is_none() {
        bail!("{} changed while it was examined", store.display());
    }
    let missing = &sled_conf::COMPLETE[bytes.len()..];

    lock.assert_still_anchored(WHAT)?;
    append_record(
        data_dir,
        &serde_json::json!({
            "schema": "icn/interrupted-store-creation/v1",
            "atUnix": now.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
            "store": relative(data_dir, store),
            "confBytesBefore": bytes.len(),
            "appendingHex": hex::encode(missing),
            "newSinceAuditAtUnix": receipt.verified_at_unix,
        }),
    )
    .context("could not write the record, so nothing was completed")?;

    conf.write_all(missing)
        .and_then(|()| conf.sync_all())
        .with_context(|| format!("cannot complete {}", path.display()))?;
    sync_directory(store)?;
    Ok((bytes.len(), sled_conf::COMPLETE.len()))
}

/// The last receipt, if it proves that `store` was created after it. See the module documentation, point 2.
fn proof_that_it_is_new(data_dir: &Path, store: &Path) -> Result<GateReceipt> {
    let receipt = last_receipt(data_dir)
        .context("the last startup receipt is unusable, so it cannot prove that this store is new")?
        .context(
            "there is no startup receipt, so nothing proves that this store is new. If this data directory was only \
             being set up and never used, set up a new one and keep this one until that works",
        )?;
    if receipt.verdict != Verdict::Clear {
        bail!("the last startup receipt is a refusal, so it cannot prove that this store is new");
    }
    let name = relative(data_dir, store);
    for known in &receipt.stores {
        // Compared below the data directory, because a directory can be moved or restored elsewhere with its receipt.
        let known = Path::new(&known.path)
            .strip_prefix(&receipt.data_dir)
            .context("the last startup receipt names a store outside its own data directory")?;
        if known.to_string_lossy() == name {
            bail!(
                "the last startup receipt names this store, so it was complete before: its `db` is missing. That is a \
                 loss, not an interrupted creation; restore the data directory from a backup"
            );
        }
    }
    Ok(receipt)
}

fn relative(data_dir: &Path, store: &Path) -> String {
    store
        .strip_prefix(data_dir)
        .unwrap_or(store)
        .to_string_lossy()
        .into_owned()
}

/// Open an existing regular file for reading and appending, never through a symlink.
fn open_regular(path: &Path) -> Result<std::fs::File> {
    let seen = std::fs::symlink_metadata(path)
        .with_context(|| format!("cannot examine {}", path.display()))?;
    if !seen.file_type().is_file() {
        bail!("{} is not a regular file", path.display());
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .append(true)
        .open(path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata()?;
        if (opened.dev(), opened.ino()) != (seen.dev(), seen.ino()) {
            bail!("{} was replaced while it was opened", path.display());
        }
    }
    Ok(file)
}

/// Append one line and bring it to disk, together with the name of the file.
fn append_record(data_dir: &Path, record: &serde_json::Value) -> Result<()> {
    let path = data_dir.join(RECORD_FILE_NAME);
    let created = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path);
    if let Err(e) = created {
        if e.kind() != ErrorKind::AlreadyExists {
            return Err(e).with_context(|| format!("cannot create {}", path.display()));
        }
    }
    let mut file = open_regular(&path)?;
    let mut line = format!("{record}\n");
    // A line cut short by an interruption stays as it is; the new one starts on its own.
    if file.metadata()?.len() > 0 {
        let mut last = [0];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        if last != *b"\n" {
            line.insert(0, '\n');
        }
    }
    file.write_all(line.as_bytes())
        .and_then(|()| file.sync_all())
        .with_context(|| format!("cannot write {}", path.display()))?;
    sync_directory(data_dir)
}

/// What the sweep for links already refuses for the whole directory, for the moment between the sweep and the write.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn neither_conf_nor_the_record_is_opened_through_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("elsewhere");
        std::fs::write(&target, b"kept").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("conf")).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(RECORD_FILE_NAME)).unwrap();

        assert!(open_regular(&dir.path().join("conf")).is_err());
        assert!(append_record(dir.path(), &serde_json::json!({})).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"kept");
    }
}
