//! The `conf` file sled 0.34 writes when it creates a database, and what a broken one means.
//!
//! sled creates a database in this order: the folder with an empty `blobs` folder in it, `conf`, then the data file
//! `db`. It writes `conf` in two calls, 58 bytes of settings and their 4-byte checksum. A process that ends between the
//! two leaves 58 bytes and no `db`. sled refuses to open that folder ever after, although it never held a row: `db` is
//! opened only once `conf` has been read back or written completely.
//!
//! Nothing here writes. `icn_core::interrupted_store_creation` completes such a file, under the data-directory lock and
//! only with proof that the store is new.

use std::io::ErrorKind;
use std::path::Path;

/// Every byte of the `conf` that the linked sled writes for a new database with default settings, checksum included.
///
/// A test compares it with a database made by the linked sled, so an upgrade that changes it fails that test instead of
/// making this module misjudge a file.
pub const COMPLETE: &[u8; 62] =
    b"segment_size: 524288\nuse_compression: false\nversion: 0.34\n\x76\x19\x51\xc1";

/// Length of the settings text; the checksum follows.
const SETTINGS: usize = 58;

/// The longest unfinished `conf` that sled refuses. At 61 bytes it reads the settings and only warns about the checksum.
const LONGEST_REFUSED: usize = 60;

/// If the folder holds exactly what sled leaves when it is stopped while writing the checksum, the length of `conf`.
///
/// Exactly means: `conf` is a regular file holding the whole settings text and at most two bytes of the right checksum;
/// there is no `db`; and nothing else is there except `blobs`, a real and empty folder. Anything else, and anything
/// that cannot be read, is `None`.
pub fn interrupted_creation(root: &Path) -> Option<usize> {
    let mut conf = false;
    for entry in std::fs::read_dir(root).ok()? {
        let entry = entry.ok()?;
        let kind = entry.file_type().ok()?;
        match entry.file_name().to_str()? {
            "conf" if kind.is_file() => conf = true,
            "blobs" if kind.is_dir() => {
                if std::fs::read_dir(entry.path()).ok()?.next().is_some() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if !conf {
        return None;
    }
    let bytes = std::fs::read(root.join("conf")).ok()?;
    is_unfinished(&bytes).then_some(bytes.len())
}

/// Whether these bytes are the settings text followed by an incomplete, but so far right, checksum.
pub fn is_unfinished(conf: &[u8]) -> bool {
    (SETTINGS..=LONGEST_REFUSED).contains(&conf.len()) && COMPLETE.starts_with(conf)
}

/// Whether this `conf` is no reason for sled to refuse the store. sled replaces one of up to 8 bytes, and of a longer one
/// it takes the last 4 bytes for the checksum, which it only warns about, so the text without its line end is enough.
fn sled_gets_past(conf: &[u8]) -> bool {
    let text = &COMPLETE[..SETTINGS - 1];
    conf.len() <= 8
        || (conf.len() > LONGEST_REFUSED && conf.len() <= COMPLETE.len() && conf.starts_with(text))
}

/// For an operator whose store did not open: what is wrong with `conf`, if anything, and what not to do about it.
///
/// `None` if sled accepts this `conf`, or writes a new one. Then the reason lies elsewhere and sled's own error has to
/// do.
///
/// This looks at the folder only. It never says that a store was empty: one that lost its files can look like one whose
/// creation was interrupted, and only the startup receipt can tell them apart.
pub fn explain(root: &Path) -> Option<String> {
    let conf = match std::fs::read(root.join("conf")) {
        Ok(bytes) if sled_gets_past(&bytes) => return None,
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return None,
        Err(e) => return Some(format!("its settings file `conf` cannot be read: {e}")),
    };
    if interrupted_creation(root).is_some() {
        return Some(format!(
            "its settings file `conf` holds {} of {} bytes and there is no `db`. A process that is stopped while it \
             creates a store leaves this, but a store that lost its files can look the same. `icnd` completes a store \
             by itself when it starts, if its last startup receipt proves that the store is new; if `icnd` refuses \
             too, its log says why. Do not delete the store and do not complete it by hand: if it was ever in use, its \
             rows are missing, and the data directory has to be restored from a backup",
            conf.len(),
            COMPLETE.len()
        ));
    }
    let data = match std::fs::symlink_metadata(root.join("db")) {
        Ok(meta) => format!("`db` exists ({} bytes) and may hold rows", meta.len()),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            "there is no `db`, and this is not recognisable as a creation that was interrupted"
                .to_string()
        }
        Err(e) => format!("`db` cannot be examined: {e}"),
    };
    Some(format!(
        "its settings file `conf` ({} bytes) is not the one this version writes ({} bytes), and {data}. Nothing was \
         repaired. Do not delete anything: copy the whole folder before any manual step, then restore the data \
         directory from a backup or repair the copy",
        conf.len(),
        COMPLETE.len()
    ))
}
