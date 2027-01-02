//! Finishing a store whose creation was interrupted: what is completed, and everything that must be left alone.
//!
//! Real sled stores and real files in temporary folders, no daemon. The same against the real `icnd` is in
//! `bins/icnd/tests/interrupted_store_creation_restart.rs`; the facts about sled that this rests on are in
//! `crates/icn-store/tests/interrupted_store_creation.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use icn_core::authority_registry::{AuthorityRegistry, RegistryError};
use icn_core::config::authority_fact_store_path;
use icn_core::interrupted_store_creation::{complete, Finding, RECORD_FILE_NAME};
use icn_core::{restore_marker_path, DataDirLock};
use icn_store::n2a_startup_gate::{enforce, receipt_path, GateRefusal};
use icn_store::sled_conf::COMPLETE;

/// Length of the settings text in `conf`.
const TEXT: usize = 58;

/// Every file and folder under `dir`; files with their content.
fn tree(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                out.insert(entry.path(), None);
                walk(&entry.path(), out);
            } else {
                out.insert(entry.path(), std::fs::read(entry.path()).ok());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, &mut out);
    out
}

fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// A node that was started once with one store in it, and stopped while it created `store/new`.
struct Node {
    dir: tempfile::TempDir,
    lock: DataDirLock,
}

impl Node {
    /// One healthy store with a row, and no receipt yet.
    fn never_audited() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let old = sled::open(dir.path().join("store/old")).unwrap();
        old.insert(b"k", b"v").unwrap();
        old.flush().unwrap();
        drop(old);
        let lock = DataDirLock::acquire(dir.path(), "the test").unwrap();
        Self { dir, lock }
    }

    fn stopped_while_creating(conf: &[u8]) -> Self {
        let node = Self::never_audited();
        node.audit().unwrap();
        node.leave_unfinished("store/new", conf);
        node
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn new_store(&self) -> PathBuf {
        self.path().join("store/new")
    }

    /// What sled leaves behind: `blobs`, `conf`, no `db`.
    fn leave_unfinished(&self, store: &str, conf: &[u8]) {
        let store = self.path().join(store);
        std::fs::create_dir_all(store.join("blobs")).unwrap();
        std::fs::write(store.join("conf"), conf).unwrap();
    }

    fn audit(&self) -> Result<(), GateRefusal> {
        enforce(self.path(), now()).map(drop)
    }

    fn complete(&self) -> Vec<Finding> {
        complete(self.path(), &self.lock, now()).unwrap()
    }

    fn record(&self) -> Vec<serde_json::Value> {
        std::fs::read_to_string(self.path().join(RECORD_FILE_NAME))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    /// Nothing may be written, and the gate must refuse afterwards as it did before.
    #[track_caller]
    fn assert_left_alone(&self, case: &str) -> Vec<Finding> {
        let before = tree(self.path());
        let findings = self.complete();
        assert_eq!(tree(self.path()), before, "{case}: something was written");
        assert!(
            findings.iter().all(|f| f.outcome.is_err()),
            "{case}: {findings:?}"
        );
        findings
    }

    #[track_caller]
    fn assert_left_alone_because(&self, reason: &str) {
        let findings = self.assert_left_alone(reason);
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].store, self.new_store());
        let said = format!("{:#}", findings[0].outcome.as_ref().unwrap_err());
        assert!(said.contains(reason), "expected `{reason}` in `{said}`");
        assert!(self.audit().is_err(), "the gate still refuses");
    }
}

#[test]
fn a_new_store_stopped_at_its_checksum_is_completed_once_and_opens_empty() {
    for len in [58, 59, 60] {
        let node = Node::stopped_while_creating(&COMPLETE[..len]);
        assert!(
            matches!(node.audit(), Err(GateRefusal::StoreUnverifiable { .. })),
            "fixture: this is the state that kept the node down"
        );
        let mut expected = tree(node.path());

        let findings = node.complete();

        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].store, node.new_store());
        assert_eq!(*findings[0].outcome.as_ref().unwrap(), (len, 62));
        assert_eq!(
            node.record(),
            [serde_json::json!({
                "schema": "icn/interrupted-store-creation/v1",
                "atUnix": 1_800_000_000,
                "store": "store/new",
                "confBytesBefore": len,
                "appendingHex": hex::encode(&COMPLETE[len..]),
                "newSinceAuditAtUnix": 1_800_000_000,
            })]
        );
        // Apart from the record, that one file is all that changed.
        let mut after = tree(node.path());
        after.remove(&node.path().join(RECORD_FILE_NAME)).unwrap();
        expected.insert(node.new_store().join("conf"), Some(COMPLETE.to_vec()));
        assert_eq!(after, expected);

        // Again: nothing left to do, and no second record.
        assert!(node.complete().is_empty());
        assert_eq!(node.record().len(), 1);

        node.audit().expect("the gate passes the completed store");
        assert!(sled::open(node.new_store()).unwrap().is_empty());
        let old = sled::open(node.path().join("store/old")).unwrap();
        assert_eq!(old.get(b"k").unwrap().unwrap(), b"v");
    }
}

#[test]
fn a_store_the_last_receipt_names_is_a_loss_and_is_left_alone() {
    let node = Node::never_audited();
    let db = sled::open(node.new_store()).unwrap();
    db.insert(b"member", b"row").unwrap();
    db.flush().unwrap();
    drop(db);
    node.audit().unwrap();
    std::fs::remove_dir_all(node.new_store()).unwrap();
    node.leave_unfinished("store/new", &COMPLETE[..TEXT]);

    node.assert_left_alone_because("names this store");
}

/// A data directory keeps its receipt when it is moved, and the paths in it are the old ones.
#[test]
fn a_store_named_before_the_data_directory_was_moved_is_still_recognised() {
    let node = Node::never_audited();
    drop(sled::open(node.new_store()).unwrap());
    node.audit().unwrap();
    std::fs::remove_dir_all(node.new_store()).unwrap();
    node.leave_unfinished("store/new", &COMPLETE[..TEXT]);
    let Node { dir, lock } = node;
    drop(lock);
    let elsewhere = tempfile::tempdir().unwrap();
    let moved = elsewhere.path().join("data");
    std::fs::rename(dir.path(), &moved).unwrap();

    let lock = DataDirLock::acquire(&moved, "the test").unwrap();
    let before = tree(&moved);
    let findings = complete(&moved, &lock, now()).unwrap();

    assert_eq!(tree(&moved), before);
    let said = format!("{:#}", findings[0].outcome.as_ref().unwrap_err());
    assert!(said.contains("names this store"), "{said}");
}

#[test]
fn without_a_receipt_that_proves_it_new_a_store_is_left_alone() {
    let node = Node::never_audited();
    node.leave_unfinished("store/new", &COMPLETE[..TEXT]);
    node.assert_left_alone_because("no startup receipt");

    let node = Node::stopped_while_creating(&COMPLETE[..TEXT]);
    let receipt = receipt_path(node.path());
    let clear = std::fs::read_to_string(&receipt).unwrap();
    for (text, reason) in [
        (String::new(), "unusable"),
        (clear[..clear.len() / 2].to_string(), "unusable"),
        (
            clear.replace("\"generation\": 1", "\"generation\": 2"),
            "unusable",
        ),
        // Readable as a prior receipt, but without the list of stores the proof needs.
        (
            r#"{"schema":"icn/n2a-startup-gate/v1","generation":1}"#.to_string(),
            "unusable",
        ),
        (
            clear.replacen("\"verdict\": \"clear\"", "\"verdict\": \"refused\"", 1),
            "is a refusal",
        ),
        (
            clear
                .replace("/store/old\"", "/../elsewhere/store/old\"")
                .replacen(
                    &format!("\"dataDir\": \"{}\"", node.path().display()),
                    "\"dataDir\": \"/somewhere/else\"",
                    1,
                ),
            "outside its own data directory",
        ),
    ] {
        assert_ne!(text, clear, "fixture: `{reason}` must change the receipt");
        std::fs::write(&receipt, text).unwrap();
        node.assert_left_alone_because(reason);
    }

    // The same folder with the receipt as it was: only the receipt made the difference.
    std::fs::write(&receipt, clear).unwrap();
    assert!(node.complete()[0].outcome.is_ok());
}

/// The state itself must be exact. None of these is reported as an interrupted creation at all.
#[test]
fn anything_but_the_exact_state_is_left_alone() {
    let untouched = |node: &Node, case: &str| {
        assert!(node.assert_left_alone(case).is_empty(), "{case}");
    };

    for len in (0..=62).filter(|len| !(58..=60).contains(len)) {
        let node = Node::stopped_while_creating(&COMPLETE[..len]);
        untouched(&node, &format!("conf of {len} bytes"));
    }
    for at in 0..60 {
        let mut conf = COMPLETE[..60].to_vec();
        conf[at] ^= 0x01;
        let node = Node::stopped_while_creating(&conf);
        untouched(&node, &format!("byte {at} differs"));
    }

    type Change = fn(&Path);
    let changes: [(&str, Change); 7] = [
        ("an empty db", |s| {
            std::fs::write(s.join("db"), b"").unwrap()
        }),
        ("a db with content", |s| {
            std::fs::write(s.join("db"), vec![7; 4096]).unwrap()
        }),
        ("a folder named db", |s| {
            std::fs::create_dir(s.join("db")).unwrap()
        }),
        ("a snapshot", |s| {
            std::fs::write(s.join("snap.0000000000000001"), b"x").unwrap()
        }),
        ("a blob", |s| {
            std::fs::write(s.join("blobs/1"), b"x").unwrap()
        }),
        ("an unknown file", |s| {
            std::fs::write(s.join("notes"), b"x").unwrap()
        }),
        ("blobs is a file", |s| {
            std::fs::remove_dir(s.join("blobs")).unwrap();
            std::fs::write(s.join("blobs"), b"").unwrap();
        }),
    ];
    for (case, change) in changes {
        let node = Node::stopped_while_creating(&COMPLETE[..TEXT]);
        change(&node.new_store());
        untouched(&node, case);
    }
}

/// Rows beside a cut `conf`: refused before and after, and all there once a person has put the file right.
#[test]
fn rows_beside_a_cut_conf_survive_untouched() {
    let node = Node::never_audited();
    node.audit().unwrap();
    let db = sled::open(node.new_store()).unwrap();
    db.insert(b"member", b"row").unwrap();
    db.flush().unwrap();
    drop(db);
    std::fs::write(node.new_store().join("conf"), &COMPLETE[..TEXT]).unwrap();

    assert!(node.assert_left_alone("rows").is_empty());
    let refusal = node.audit().unwrap_err().to_string();
    assert!(refusal.contains("may hold rows"), "{refusal}");
    assert!(refusal.contains("Do not delete anything"), "{refusal}");

    std::fs::write(node.new_store().join("conf"), COMPLETE).unwrap();
    let db = sled::open(node.new_store()).unwrap();
    assert_eq!(db.get(b"member").unwrap().unwrap(), b"row");
}

#[cfg(unix)]
#[test]
fn a_symlink_is_never_followed() {
    use std::os::unix::fs::symlink;
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("conf");
    std::fs::write(&target, &COMPLETE[..TEXT]).unwrap();

    // The sweep refuses any link, so nothing is looked at.
    let node = Node::stopped_while_creating(&COMPLETE[..TEXT]);
    std::fs::remove_file(node.new_store().join("conf")).unwrap();
    symlink(&target, node.new_store().join("conf")).unwrap();
    assert!(complete(node.path(), &node.lock, now()).is_err());
    assert!(!node.path().join(RECORD_FILE_NAME).exists());
    assert_eq!(std::fs::read(&target).unwrap(), &COMPLETE[..TEXT]);

    // The same for a link anywhere else in the data directory, here in the place of the record.
    let node = Node::stopped_while_creating(&COMPLETE[..TEXT]);
    symlink(&target, node.path().join(RECORD_FILE_NAME)).unwrap();
    assert!(complete(node.path(), &node.lock, now()).is_err());
    assert_eq!(std::fs::read(&target).unwrap(), &COMPLETE[..TEXT]);
}

/// While a restore is unfinished, the receipt may belong to other stores than the ones that are there.
#[test]
fn during_an_incomplete_restore_nothing_is_looked_at() {
    let node = Node::stopped_while_creating(&COMPLETE[..TEXT]);
    std::fs::write(restore_marker_path(node.path()), b"").unwrap();
    let before = tree(node.path());
    assert!(complete(node.path(), &node.lock, now()).is_err());
    assert_eq!(tree(node.path()), before);
}

/// Somebody replaced the lock file, so another process may hold the new one.
#[test]
fn with_a_lock_that_no_longer_guards_the_directory_nothing_is_completed() {
    let node = Node::stopped_while_creating(&COMPLETE[..TEXT]);
    let lock = DataDirLock::lock_path(node.path());
    std::fs::rename(&lock, node.path().join("moved-lock")).unwrap();
    std::fs::write(&lock, b"").unwrap();
    let findings = node.assert_left_alone("replaced lock");
    assert_eq!(findings.len(), 1, "{findings:?}");
}

#[test]
fn without_a_record_nothing_is_completed() {
    let node = Node::stopped_while_creating(&COMPLETE[..TEXT]);
    std::fs::create_dir(node.path().join(RECORD_FILE_NAME)).unwrap();
    node.assert_left_alone_because("could not write the record");
}

/// Stopped after the record and before the append, or in the middle of the record: the next start carries on.
#[test]
fn an_interrupted_repair_is_carried_on() {
    let node = Node::stopped_while_creating(&COMPLETE[..TEXT]);
    let record = node.path().join(RECORD_FILE_NAME);
    node.complete();
    let whole = std::fs::read(&record).unwrap();

    for already_written in [whole.clone(), whole[..whole.len() / 2].to_vec()] {
        std::fs::write(&record, &already_written).unwrap();
        std::fs::write(node.new_store().join("conf"), &COMPLETE[..TEXT]).unwrap();

        assert!(node.complete()[0].outcome.is_ok());

        let now = std::fs::read(&record).unwrap();
        assert!(now.starts_with(&already_written), "only appended to");
        assert_eq!(
            node.record().last().unwrap(),
            &serde_json::from_slice::<serde_json::Value>(&whole).unwrap(),
            "the new line is readable whatever came before it"
        );
        assert_eq!(
            std::fs::read(node.new_store().join("conf")).unwrap(),
            COMPLETE
        );
    }
}

#[test]
fn the_lock_of_another_directory_is_not_enough() {
    let node = Node::stopped_while_creating(&COMPLETE[..TEXT]);
    let other = Node::never_audited();
    let before = tree(node.path());
    assert!(complete(node.path(), &other.lock, now()).is_err());
    assert_eq!(tree(node.path()), before);
}

/// Completing a store does not say that it may be empty. The authority registry decides that for its own store.
#[test]
fn an_authority_store_that_was_initialized_once_is_still_refused_when_empty() {
    let node = Node::never_audited();
    node.audit().unwrap();
    drop(AuthorityRegistry::open(node.path(), &node.lock).unwrap());
    // Lost after that one run, so no receipt names it: the one case the receipt cannot tell from an interruption.
    let store = authority_fact_store_path(node.path());
    std::fs::remove_dir_all(&store).unwrap();
    let below = store.strip_prefix(node.path()).unwrap().to_str().unwrap();
    node.leave_unfinished(below, &COMPLETE[..TEXT]);

    assert!(node.complete()[0].outcome.is_ok());

    node.audit().unwrap();
    let refusal = AuthorityRegistry::open(node.path(), &node.lock)
        .expect_err("an empty authority store must not replace the one that was initialized");
    assert!(!matches!(refusal, RegistryError::Lock { .. }), "{refusal}");
}
