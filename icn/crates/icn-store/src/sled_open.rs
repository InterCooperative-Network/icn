//! Opening a sled database that this process, or one that just ended, closed a moment ago.
//!
//! sled 0.34 locks its database file (`flock`, exclusive) for as long as any handle to that file is open. Dropping the
//! last `Db` joins the flusher thread, but not the jobs sled handed to its own `sled-io-*` threads (writing a log
//! buffer, truncating the file). Such a job owns a reference to the file and lets go of it only after it has reported
//! that it is done, so the lock can outlive `drop` by a few milliseconds. An open in that moment fails with
//! "could not acquire lock" although nobody uses the database any more.
//!
//! The daemon does exactly this at every start: the startup gate opens, audits and closes each store before the
//! services open them. [`open`] waits that moment out and nothing else.

use std::path::Path;
use std::time::Duration;

/// Sleeps before each retry: 10, 20, 40 ... ms, cut so that they never add up to more than this.
const MAX_TOTAL_BACKOFF: Duration = Duration::from_millis(500);
const INITIAL_BACKOFF: Duration = Duration::from_millis(10);

/// `sled::open`, retried for at most half a second while the database file is locked.
///
/// The lock itself is untouched: only one holder at a time ever gets a `Db`. If the database is still locked after the
/// last try, sled's own error is returned, unchanged. Every other error is returned at once, and an open that succeeds
/// the first time does not wait. Like `sled::open`, this blocks the calling thread.
pub fn open(path: impl AsRef<Path>) -> sled::Result<sled::Db> {
    open_with(path.as_ref(), std::thread::sleep)
}

fn open_with(path: &Path, mut sleep: impl FnMut(Duration)) -> sled::Result<sled::Db> {
    let mut waited = Duration::ZERO;
    let mut backoff = INITIAL_BACKOFF;
    loop {
        match sled::open(path) {
            Err(e) if is_lock_contention(&e) && waited < MAX_TOTAL_BACKOFF => {
                let pause = backoff.min(MAX_TOTAL_BACKOFF - waited);
                tracing::debug!(path = %path.display(), ?pause, "database is locked; trying again");
                sleep(pause);
                waited += pause;
                backoff *= 2;
            }
            result => return result,
        }
    }
}

/// Does this error say that the database file is locked, by whoever?
///
/// sled 0.34.7 wraps the refused `flock` as `ErrorKind::Other` with the text "could not acquire lock on ..."
/// (`Config::try_lock`). A plain `WouldBlock` is accepted too, in case a later sled passes it through. No other I/O
/// error and no other sled error matches, so a retry can never hide one.
fn is_lock_contention(e: &sled::Error) -> bool {
    match e {
        sled::Error::Io(io) => match io.kind() {
            std::io::ErrorKind::WouldBlock => true,
            std::io::ErrorKind::Other => io.to_string().contains("could not acquire lock"),
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// The pauses are where the test acts, so nothing here depends on how fast the machine is.
    #[test]
    fn an_open_succeeds_once_the_lock_is_released_between_two_tries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let holder = sled::open(&path).unwrap();
        holder.insert(b"k", b"v").unwrap();
        let mut holder = Some(holder);
        let mut pauses = 0;
        let db = open_with(&path, |_| {
            pauses += 1;
            if pauses == 3 {
                drop(holder.take());
                // `drop` alone does not promise that the lock is gone. Asked for on the file itself, because opening
                // the database to find out would leave the same doubt behind.
                let file = std::fs::File::open(path.join("db")).unwrap();
                while file.try_lock().is_err() {
                    std::thread::yield_now();
                }
            }
        });
        assert_eq!(db.unwrap().get(b"k").unwrap().unwrap(), b"v");
        assert_eq!(pauses, 3, "one try per pause, and none after the release");
    }

    #[test]
    fn a_database_that_stays_locked_is_refused_with_sleds_own_error_after_a_fixed_wait() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let holder = sled::open(&path).unwrap();
        let direct = sled::open(&path).unwrap_err();
        let mut pauses = Vec::new();
        let refused = open_with(&path, |d| pauses.push(d))
            .expect_err("two holders at once must never be possible");
        assert_eq!(refused.to_string(), direct.to_string());
        assert_eq!(pauses.iter().sum::<Duration>(), MAX_TOTAL_BACKOFF);
        assert_eq!(pauses.len(), 6);
        // The refused attempts did not disturb the holder.
        holder.insert(b"k", b"v").unwrap();
        holder.flush().unwrap();
    }

    #[test]
    fn any_other_error_is_returned_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-directory");
        std::fs::write(&file, b"x").unwrap();
        let e = open_with(&file.join("db"), |_| panic!("must not wait")).unwrap_err();
        assert!(!is_lock_contention(&e));
    }

    #[test]
    fn only_a_refused_lock_counts_as_contention() {
        let io = |kind, text: &str| sled::Error::Io(std::io::Error::new(kind, text.to_string()));
        use std::io::ErrorKind::{NotFound, Other, PermissionDenied, WouldBlock};
        assert!(is_lock_contention(&io(WouldBlock, "EAGAIN")));
        assert!(is_lock_contention(&io(
            Other,
            "could not acquire lock on \"/tmp/db\": Os { code: 11, kind: WouldBlock }"
        )));
        assert!(!is_lock_contention(&io(Other, "some unrelated failure")));
        assert!(!is_lock_contention(&io(
            PermissionDenied,
            "could not acquire lock"
        )));
        assert!(!is_lock_contention(&io(NotFound, "ENOENT")));
        assert!(!is_lock_contention(&sled::Error::Unsupported("x".into())));
    }
}
