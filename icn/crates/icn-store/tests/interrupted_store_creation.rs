//! What a store looks like when the process died while sled was still creating it, and what the N2-A startup gate does
//! with it.
//!
//! sled 0.34 creates a store in this order: folder, `conf`, `db`. `conf` is written in two calls, 58 bytes of settings
//! and then their 4-byte checksum. A process killed between the two leaves 58 bytes and no `db`. No later open
//! succeeds, so the gate refuses it. The store never held a row: `db` is opened only after `conf` is complete.
//!
//! These tests fix the facts that `icn_core::interrupted_store_creation` rests on when it completes such a store before
//! the gate runs, and the damage that must never be mistaken for this state: a `conf` that is broken next to a `db`.
//! The gate itself repairs nothing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use icn_store::n2a_startup_gate::{enforce, GateRefusal};
use icn_store::sled_conf;

/// Length of the settings text; the checksum follows.
const TEXT: usize = 58;
const COMPLETE: usize = 62;

/// Every file under `dir` with its content.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, &mut out);
    out
}

/// The `conf` the linked sled writes for a new store with default settings.
fn complete_conf() -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    drop(sled::open(dir.path().join("s")).unwrap());
    std::fs::read(dir.path().join("s/conf")).unwrap()
}

/// A data directory with one healthy store holding a row, and `store/victim` whose `conf` is `conf`.
fn data_dir_with(conf: &[u8]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let healthy = sled::open(dir.path().join("store/healthy")).unwrap();
    healthy.insert(b"k", b"v").unwrap();
    healthy.flush().unwrap();
    drop(healthy);
    let victim = dir.path().join("store/victim");
    std::fs::create_dir_all(victim.join("blobs")).unwrap();
    std::fs::write(victim.join("conf"), conf).unwrap();
    dir
}

fn refused_store(dir: &Path) -> Option<PathBuf> {
    match enforce(dir, SystemTime::now()) {
        Ok(_) => None,
        Err(GateRefusal::StoreUnverifiable { store, .. }) => Some(store),
        Err(other) => panic!("unexpected refusal: {other}"),
    }
}

/// A repair may only recognise the exact bytes. If a sled upgrade changes them, this fails before a repair misjudges one.
#[test]
fn a_new_store_has_the_expected_conf() {
    let conf = complete_conf();
    assert_eq!(conf.len(), COMPLETE);
    assert_eq!(
        std::str::from_utf8(&conf[..TEXT]).unwrap(),
        "segment_size: 524288\nuse_compression: false\nversion: 0.34\n"
    );
    assert_eq!(conf, complete_conf(), "the same bytes for every new store");
    assert_eq!(conf, sled_conf::COMPLETE, "the bytes a repair completes to");
}

/// What the refusal tells an operator in each case, and that it never recommends removing something.
#[test]
fn a_refusal_says_what_is_wrong_with_conf_and_what_not_to_do() {
    type Change = fn(&Path);
    let cases: [(&[u8], Change, &str); 6] = [
        (
            &sled_conf::COMPLETE[..TEXT],
            |_| {},
            "`conf` holds 58 of 62 bytes and there is no `db`. A process that is stopped while it creates a store \
             leaves this, but a store that lost its files can look the same.",
        ),
        (
            &sled_conf::COMPLETE[..TEXT],
            |store| std::fs::write(store.join("db"), vec![7; 4096]).unwrap(),
            "`db` exists (4096 bytes) and may hold rows. Nothing was repaired. Do not delete anything",
        ),
        (
            &sled_conf::COMPLETE[..40],
            |_| {},
            "there is no `db`, and this is not recognisable as a creation that was interrupted. Nothing was repaired. \
             Do not delete anything",
        ),
        (
            &[0; COMPLETE],
            |store| std::fs::write(store.join("db"), b"").unwrap(),
            "`db` exists (0 bytes) and may hold rows. Nothing was repaired. Do not delete anything",
        ),
        // The settings are right and `db` is not a database: sled's own words, and nothing about `conf`.
        (
            sled_conf::COMPLETE,
            |store| std::fs::create_dir(store.join("db")).unwrap(),
            "open failed",
        ),
        // Without its last byte sled accepts `conf`, so it is not what is wrong here either.
        (
            &sled_conf::COMPLETE[..61],
            |store| std::fs::create_dir(store.join("db")).unwrap(),
            "open failed",
        ),
    ];
    for (conf, change, expected) in cases {
        let dir = data_dir_with(conf);
        change(&dir.path().join("store/victim"));
        let refusal = enforce(dir.path(), SystemTime::now())
            .unwrap_err()
            .to_string();
        assert!(refusal.contains(expected), "{expected}\n in {refusal}");
        assert_eq!(
            refusal.contains("`conf`"),
            conf.len() != 61 && conf != sled_conf::COMPLETE,
            "{refusal}"
        );
        // Nothing here has looked at a receipt, so nothing may call the store empty or new.
        assert!(!refusal.contains("never held"), "{refusal}");
        assert_eq!(
            refusal.contains("`conf`"),
            refusal.to_lowercase().contains("do not delete"),
            "{refusal}"
        );
    }
}

/// The state of the defect, at every length an interrupted write could leave.
///
/// sled rewrites a `conf` of up to 8 bytes. From 9 on it drops the last 4 bytes as the checksum and parses the rest; a
/// wrong checksum is only logged. Cut to 61 bytes, the rest is the whole text without its line end, so that one opens.
#[test]
fn an_unfinished_conf_without_a_db_is_refused_from_9_to_60_bytes() {
    let conf = complete_conf();
    let mut refused = Vec::new();
    for len in 0..=COMPLETE {
        let dir = data_dir_with(&conf[..len]);
        let victim = dir.path().join("store/victim");
        if let Some(store) = refused_store(dir.path()) {
            refused.push(len);
            assert_eq!(store, victim);
            assert_eq!(
                std::fs::read(victim.join("conf")).unwrap(),
                &conf[..len],
                "a refusal leaves the unfinished file as it was"
            );
            assert!(!victim.join("db").exists(), "and creates no database");
        }
    }
    assert_eq!(refused, (9..=60).collect::<Vec<_>>());
}

/// What a repair would do, done by hand: append the missing bytes. Nothing is removed or rewritten.
#[test]
fn appending_the_missing_checksum_makes_the_store_openable_and_empty() {
    let conf = complete_conf();
    let dir = data_dir_with(&conf[..TEXT]);
    let victim = dir.path().join("store/victim");
    let healthy_before = files(&dir.path().join("store/healthy"));
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(victim.join("conf"))
        .unwrap();
    std::io::Write::write_all(&mut file, &conf[TEXT..]).unwrap();
    drop(file);

    assert_eq!(std::fs::read(victim.join("conf")).unwrap(), conf);
    assert_eq!(
        files(&dir.path().join("store/healthy")),
        healthy_before,
        "no other store is touched"
    );
    assert_eq!(refused_store(dir.path()), None);
    assert!(sled::open(&victim).unwrap().is_empty());
}

/// The invariant any repair must keep: with a `db` present, the same `conf` is damage, not an unfinished creation.
#[test]
fn an_unfinished_conf_next_to_a_db_is_refused_and_nothing_changes() {
    let conf = complete_conf();
    for with_rows in [true, false] {
        let dir = data_dir_with(&conf);
        let victim = dir.path().join("store/victim");
        if with_rows {
            let db = sled::open(&victim).unwrap();
            db.insert(b"member", b"row").unwrap();
            db.flush().unwrap();
        } else {
            std::fs::write(victim.join("db"), b"").unwrap();
        }
        std::fs::write(victim.join("conf"), &conf[..TEXT]).unwrap();
        let before = files(&victim);

        assert_eq!(refused_store(dir.path()), Some(victim.clone()));
        assert_eq!(files(&victim), before, "rows present: {with_rows}");

        // The rows are still there once a person has restored the file.
        std::fs::write(victim.join("conf"), &conf).unwrap();
        let db = sled::open(&victim).unwrap();
        assert_eq!(db.get(b"member").unwrap().is_some(), with_rows);
    }
}

/// Text that is not a prefix of what sled writes is damage too, with or without a `db`.
#[test]
fn a_conf_with_other_content_is_refused_and_kept() {
    let conf = complete_conf();
    let mut flipped = conf[..TEXT].to_vec();
    flipped[TEXT - 2] ^= 0x01;
    for bytes in [flipped, vec![0; TEXT], vec![0; COMPLETE], b"x".repeat(TEXT)] {
        let dir = data_dir_with(&bytes);
        let victim = dir.path().join("store/victim");
        assert_eq!(refused_store(dir.path()), Some(victim.clone()));
        assert_eq!(std::fs::read(victim.join("conf")).unwrap(), bytes);
        assert!(!victim.join("db").exists());
    }
}
