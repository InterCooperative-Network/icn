//! `icnd --init` must never replace, overwrite or write through anything that already exists in the data root.
//!
//! Previously `--init` checked only that `identity.age` "exists" (a check that follows symlinks), then
//! minted an identity, overwrote `icn.toml` and overwrote `genesis.json` with no check at all. Over an established root
//! that destroys a configuration and creates an unrelated identity, with exit code 0.
//!
//! Every test drives the REAL `icnd` binary as a child process with a cleared environment: `HOME` and `XDG_*` point
//! into a temp tree, the working directory is inside it, the passphrase is a synthetic constant, and nothing outside the
//! temp tree is named. The `HOME`-unset cases are deliberately not run: they fall back to the passwd home.
//!
//! Each refusal test checks THREE things, because any one alone passes vacuously:
//!   1. the child exited non-zero;
//!   2. the refusal is THIS refusal (its text names the offending path), not some unrelated failure;
//!   3. the data root is logically byte-identical before and after (`.icn-data-dir.lock` is the lock file every ICN
//!      process creates; it is coordination, not state, and is excluded).
#![allow(clippy::unwrap_used, clippy::expect_used)]
#![cfg(unix)]

use std::collections::BTreeMap;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const PASSPHRASE: &str = "r13-synthetic-passphrase-not-a-secret";
const REFUSAL: &str = "Refusing to initialize";

fn icnd_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_icnd"))
}

struct Fx {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
}

fn fx() -> Fx {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let home = root.join("home");
    let data = root.join("data");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    Fx {
        _tmp: tmp,
        root,
        home,
        data,
    }
}

fn base_command(fx: &Fx, program: &Path) -> Command {
    let mut c = Command::new(program);
    c.env_clear()
        .env("HOME", &fx.home)
        .env("XDG_DATA_HOME", fx.root.join("xdg-data"))
        .env("XDG_CONFIG_HOME", fx.root.join("xdg-config"))
        .env("ICN_KEYSTORE_PASSPHRASE", PASSPHRASE)
        .current_dir(&fx.root)
        .stdin(Stdio::null());
    c
}

fn init_command(fx: &Fx, program: &Path) -> Command {
    let mut c = base_command(fx, program);
    c.arg("--init").arg("--data-dir").arg(&fx.data);
    c
}

fn run_init(fx: &Fx) -> Output {
    init_command(fx, &icnd_bin()).output().unwrap()
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[derive(Debug, PartialEq, Eq, Clone)]
enum Entry {
    File(Vec<u8>),
    Dir,
    Link(PathBuf),
}

/// Logical content of a tree: every entry, with file bytes and link targets, never following links.
fn snapshot(root: &Path) -> BTreeMap<String, Entry> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Entry>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let p = e.path();
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().to_string();
            if rel == ".icn-data-dir.lock" {
                continue;
            }
            let md = std::fs::symlink_metadata(&p).unwrap();
            if md.file_type().is_symlink() {
                out.insert(rel, Entry::Link(std::fs::read_link(&p).unwrap()));
            } else if md.is_dir() {
                out.insert(rel.clone(), Entry::Dir);
                walk(root, &p, out);
            } else {
                out.insert(rel, Entry::File(std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// The refusal contract: non-zero, THIS refusal, names the offender, root unchanged, no secret in the output.
fn assert_refused(fx: &Fx, before: &BTreeMap<String, Entry>, out: &Output, offender: &Path) {
    let t = text(out);
    assert!(!out.status.success(), "init must refuse; output:\n{t}");
    assert!(
        t.contains(REFUSAL),
        "the failure must be the init refusal, not something else:\n{t}"
    );
    assert!(
        t.contains(&offender.display().to_string()),
        "the refusal must name the offending path {}:\n{t}",
        offender.display()
    );
    assert!(
        !t.contains(PASSPHRASE),
        "the passphrase must never appear in output"
    );
    assert_eq!(
        &snapshot(&fx.data),
        before,
        "a refused init must leave the data root logically unchanged"
    );
}

const CONFIG_SENTINEL: &[u8] = b"# SENTINEL-CONFIG\n[cooperative]\nname = \"existing\"\n";
const GENESIS_SENTINEL: &[u8] = b"{\"sentinel\":\"SENTINEL-GENESIS\"}";
const IDENTITY_SENTINEL: &[u8] = b"SENTINEL-IDENTITY-BYTES-NOT-A-KEY";

// ---- the accept path still works, once ----------------------------------------------------------------------------

#[test]
fn init_over_an_empty_root_still_succeeds_once_and_a_second_init_refuses() {
    let fx = fx();
    let out = run_init(&fx);
    assert!(
        out.status.success(),
        "fresh init must succeed:\n{}",
        text(&out)
    );
    for f in ["identity.age", "icn.toml", "genesis.json"] {
        assert!(fx.data.join(f).is_file(), "{f} must exist after init");
    }
    assert!(
        !text(&out).contains(PASSPHRASE),
        "the passphrase must never appear in output"
    );
    let before = snapshot(&fx.data);
    let second = run_init(&fx);
    assert_refused(&fx, &before, &second, &fx.data.join("identity.age"));
}

// ---- every file --init writes is protected, alone -----------------------------------------------------------------

#[test]
fn init_refuses_over_an_existing_config_alone_and_does_not_mint_an_identity() {
    let fx = fx();
    std::fs::write(fx.data.join("icn.toml"), CONFIG_SENTINEL).unwrap();
    let before = snapshot(&fx.data);
    let out = run_init(&fx);
    assert_refused(&fx, &before, &out, &fx.data.join("icn.toml"));
    assert!(!fx.data.join("identity.age").exists());
    assert_eq!(
        std::fs::read(fx.data.join("icn.toml")).unwrap(),
        CONFIG_SENTINEL
    );
}

#[test]
fn init_refuses_over_an_existing_genesis_alone() {
    let fx = fx();
    std::fs::write(fx.data.join("genesis.json"), GENESIS_SENTINEL).unwrap();
    let before = snapshot(&fx.data);
    let out = run_init(&fx);
    assert_refused(&fx, &before, &out, &fx.data.join("genesis.json"));
    assert!(!fx.data.join("identity.age").exists());
    assert!(!fx.data.join("icn.toml").exists());
}

#[test]
fn init_refuses_over_an_existing_identity_whatever_its_contents() {
    for (label, bytes) in [
        ("zero-byte", &b""[..]),
        ("garbage", IDENTITY_SENTINEL),
        ("truncated-age-header", &b"age-encryption.org/v1\n"[..]),
    ] {
        let fx = fx();
        std::fs::write(fx.data.join("identity.age"), bytes).unwrap();
        let before = snapshot(&fx.data);
        let out = run_init(&fx);
        assert_refused(&fx, &before, &out, &fx.data.join("identity.age"));
        assert!(
            !text(&out).contains(&String::from_utf8_lossy(IDENTITY_SENTINEL).to_string()),
            "{label}: the refusal must not echo the file's contents"
        );
        assert!(!fx.data.join("icn.toml").exists(), "{label}");
    }
}

#[test]
fn init_refuses_over_an_established_root_with_no_identity() {
    let fx = fx();
    std::fs::create_dir_all(fx.data.join("store/authority")).unwrap();
    std::fs::write(fx.data.join("store/authority/marker"), b"institutional").unwrap();
    std::fs::write(fx.data.join("n1-authority-initialized.json"), b"{}").unwrap();
    std::fs::write(fx.data.join("icn.toml"), CONFIG_SENTINEL).unwrap();
    let before = snapshot(&fx.data);
    let out = run_init(&fx);
    assert_refused(&fx, &before, &out, &fx.data.join("icn.toml"));
    assert!(!fx.data.join("identity.age").exists());
}

// ---- present means present: links and non-regular files are refused, never written through -------------------------

#[test]
fn init_refuses_over_a_dangling_symlink_at_each_protected_path_and_never_writes_through_it() {
    for name in ["identity.age", "icn.toml", "genesis.json"] {
        let fx = fx();
        let target = fx.root.join(format!("elsewhere-{name}"));
        symlink(&target, fx.data.join(name)).unwrap();
        let before = snapshot(&fx.data);
        let out = run_init(&fx);
        assert_refused(&fx, &before, &out, &fx.data.join(name));
        assert!(
            std::fs::symlink_metadata(&target).is_err(),
            "{name}: init wrote THROUGH the dangling link and created {}",
            target.display()
        );
    }
}

#[test]
fn init_refuses_over_a_symlink_to_an_existing_file_and_leaves_the_target_untouched() {
    for name in ["identity.age", "icn.toml", "genesis.json"] {
        let fx = fx();
        let target = fx.root.join(format!("real-{name}"));
        std::fs::write(&target, b"TARGET-SENTINEL").unwrap();
        symlink(&target, fx.data.join(name)).unwrap();
        let before = snapshot(&fx.data);
        let out = run_init(&fx);
        assert_refused(&fx, &before, &out, &fx.data.join(name));
        assert_eq!(std::fs::read(&target).unwrap(), b"TARGET-SENTINEL");
    }
}

#[test]
fn init_refuses_when_a_protected_path_is_a_directory() {
    for name in ["identity.age", "icn.toml", "genesis.json"] {
        let fx = fx();
        std::fs::create_dir(fx.data.join(name)).unwrap();
        let before = snapshot(&fx.data);
        let out = run_init(&fx);
        assert_refused(&fx, &before, &out, &fx.data.join(name));
    }
}

#[test]
fn a_refusal_lists_every_offender_not_just_the_first() {
    let fx = fx();
    std::fs::write(fx.data.join("icn.toml"), CONFIG_SENTINEL).unwrap();
    std::fs::write(fx.data.join("genesis.json"), GENESIS_SENTINEL).unwrap();
    let before = snapshot(&fx.data);
    let out = run_init(&fx);
    assert_refused(&fx, &before, &out, &fx.data.join("icn.toml"));
    assert!(text(&out).contains(&fx.data.join("genesis.json").display().to_string()));
}

// ---- exclusion: a held root and racing inits ----------------------------------------------------------------------

#[test]
fn init_refuses_while_another_process_holds_the_data_root_and_writes_nothing() {
    let fx = fx();
    let _held = icn_core::DataDirLock::acquire(&fx.data, "a test holder").unwrap();
    let before = snapshot(&fx.data);
    let out = run_init(&fx);
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(
        t.contains("another ICN process already holds"),
        "must be the exclusion refusal:\n{t}"
    );
    assert_eq!(snapshot(&fx.data), before);
    assert!(!fx.data.join("identity.age").exists());
}

#[test]
fn racing_inits_in_one_root_have_exactly_one_winner_and_a_consistent_result() {
    let fx = fx();
    let children: Vec<_> = (0..6)
        .map(|_| {
            init_command(&fx, &icnd_bin())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    let outs: Vec<Output> = children
        .into_iter()
        .map(|c| c.wait_with_output().unwrap())
        .collect();
    let winners: Vec<&Output> = outs.iter().filter(|o| o.status.success()).collect();
    assert_eq!(
        winners.len(),
        1,
        "exactly one init may win; outputs:\n{}",
        outs.iter().map(text).collect::<Vec<_>>().join("\n----\n")
    );
    for loser in outs.iter().filter(|o| !o.status.success()) {
        let t = text(loser);
        assert!(
            t.contains(REFUSAL) || t.contains("another ICN process already holds"),
            "a loser must fail by refusal, not by crash or partial write:\n{t}"
        );
    }
    // The winner's identity is the one in genesis.json: no loser overwrote it.
    let winner_text = text(winners[0]);
    let did = winner_text
        .lines()
        .find_map(|l| l.trim().strip_prefix("Identity: "))
        .expect("winner prints its identity")
        .to_string();
    let genesis = std::fs::read_to_string(fx.data.join("genesis.json")).unwrap();
    assert!(
        genesis.contains(&did),
        "genesis.json must belong to the winning identity {did}"
    );
}

// ---- a half-restored root is not a fresh one (the check now lives inside `DataDirLock::acquire`) -----------------------

#[test]
fn init_refuses_a_root_with_an_incomplete_restore_marker_and_writes_nothing() {
    let fx = fx();
    std::fs::write(
        fx.data
            .join(icn_core::restore_marker::RESTORE_INCOMPLETE_FILE_NAME),
        b"not a parseable record: an unreadable marker must refuse too",
    )
    .unwrap();
    let before = snapshot(&fx.data);
    let out = run_init(&fx);
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(
        t.to_lowercase().contains("restore"),
        "the refusal must be the restore refusal:\n{t}"
    );
    assert!(!t.contains("Initializing ICN node"), "{t}");
    assert_eq!(snapshot(&fx.data), before);
    assert!(!fx.data.join("identity.age").exists());
}

// ---- what the keystore writer does by itself (public-API behaviour; the rollback guard relies on it) ---------------

/// The rollback guard removes only files this run created, and a file is recorded only after `AgeKeyStore::init`
/// succeeded. That is safe against a writer outside the data-root lock only if `init` itself refuses to replace or
/// write through. This pins the behaviour from the public API, without reading the implementation.
#[test]
fn the_keystore_writer_itself_refuses_an_existing_file_and_a_dangling_symlink() {
    use icn_identity::AgeKeyStore;
    let fx = fx();
    let existing = fx.root.join("existing.age");
    std::fs::write(&existing, IDENTITY_SENTINEL).unwrap();
    let result = AgeKeyStore::init(&existing, PASSPHRASE.as_bytes());
    assert!(result.is_err(), "init replaced an existing file");
    assert_eq!(std::fs::read(&existing).unwrap(), IDENTITY_SENTINEL);

    let target = fx.root.join("through-target.age");
    let link = fx.root.join("link.age");
    symlink(&target, &link).unwrap();
    let result = AgeKeyStore::init(&link, PASSPHRASE.as_bytes());
    assert!(result.is_err(), "init wrote through a dangling symlink");
    assert!(
        std::fs::symlink_metadata(&target).is_err(),
        "init created the symlink's target"
    );
}

// ---- CHARACTERIZATION: minting an identity beside other institutional state is NOT closed here -----------------------

/// `--init` now refuses over an existing identity, `icn.toml` or `genesis.json`. It does NOT refuse over other
/// institutional state: a root holding the N1 authority store and its initialization record but none of those three
/// files still gets an identity minted. Whether `--init` should refuse there too is
/// an open maintainer decision and out of scope here. This test pins TODAY'S behaviour so that changing it must be
/// deliberate. It asserts an undesirable behaviour on purpose; do not "fix" it without that decision.
#[test]
fn characterization_init_over_n1_state_without_the_three_files_still_mints_an_identity() {
    let fx = fx();
    std::fs::create_dir_all(fx.data.join("store/authority")).unwrap();
    std::fs::write(fx.data.join("store/authority/marker"), b"institutional").unwrap();
    std::fs::write(fx.data.join("n1-authority-initialized.json"), b"{}").unwrap();
    let out = run_init(&fx);
    assert!(
        out.status.success(),
        "if this fails, --init now refuses over other institutional state: update this test deliberately:\n{}",
        text(&out)
    );
    assert!(fx.data.join("identity.age").is_file());
}

// ---- a failure part-way leaves nothing behind -----------------------------------------------------------------------

/// A real mid-init failure, with no hook in production code: the child runs under a 4096-byte file-size limit with
/// `SIGXFSZ` ignored, so a write past the limit returns EFBIG instead of killing the process. Measured sizes of a
/// normal init are identity ~3.3 KB, `icn.toml` ~5.3 KB, `genesis.json` ~0.3 KB, so the identity is created, the
/// configuration write then fails, and init must take its own identity back out.
#[test]
fn a_failure_after_the_identity_was_created_removes_what_this_run_created() {
    let fx = fx();
    let before = snapshot(&fx.data);
    let mut cmd = base_command(&fx, Path::new("/bin/sh"));
    cmd.arg("-c")
        .arg("trap '' XFSZ; ulimit -f 8; exec \"$0\" \"$@\"")
        .arg(icnd_bin())
        .arg("--init")
        .arg("--data-dir")
        .arg(&fx.data);
    let out = cmd.output().unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "init was expected to fail:\n{t}");
    // Non-vacuous: the identity WAS created (it is printed after creation) and it was the config write that failed.
    assert!(
        t.contains("Identity: did:"),
        "identity creation must have happened first:\n{t}"
    );
    assert!(
        t.contains("Failed to write config"),
        "the failure must be the configuration write:\n{t}"
    );
    assert_eq!(
        snapshot(&fx.data),
        before,
        "a failed init must remove the identity and partial config it created"
    );
}

/// The second failure point: identity AND configuration are created, then the genesis write fails. A 9000-byte
/// `--node-name` makes `genesis.json` (~9.3 KB) larger than the 6144-byte limit while identity (~3.3 KB) and
/// `icn.toml` (~5.3 KB) fit under it. All three paths must be taken back out, including the configuration that had
/// been created successfully.
#[test]
fn a_failure_after_identity_and_config_were_created_removes_both() {
    let fx = fx();
    let before = snapshot(&fx.data);
    let mut cmd = base_command(&fx, Path::new("/bin/sh"));
    cmd.arg("-c")
        .arg("trap '' XFSZ; ulimit -f 12; exec \"$0\" \"$@\"")
        .arg(icnd_bin())
        .arg("--init")
        .arg("--node-name")
        .arg("n".repeat(9000))
        .arg("--data-dir")
        .arg(&fx.data);
    let out = cmd.output().unwrap();
    let t = text(&out);
    assert!(!out.status.success(), "init was expected to fail:\n{t}");
    assert!(
        t.contains("Config:   "),
        "the configuration must have been created before the failure:\n{t}"
    );
    assert!(
        t.contains("Failed to write genesis bundle"),
        "the failure must be the genesis write:\n{t}"
    );
    assert_eq!(
        snapshot(&fx.data),
        before,
        "a failed init must remove the identity and the configuration it created"
    );
}

// ---- process confinement: HOME is the fixture, nothing outside it is opened (needs strace; run with --ignored) -----

/// Backs the "never opened anything outside the fixture" claim with a syscall trace rather than an assertion about
/// intent. `#[ignore]`d because `strace` is not on every runner; the evidence run invokes it explicitly with
/// `--ignored`, and it FAILS (rather than skipping) if `strace` is missing so it can never pass vacuously.
#[test]
#[ignore = "requires /usr/bin/strace; run explicitly with --ignored"]
fn init_never_touches_the_real_home_on_refusal_or_success() {
    let strace = Path::new("/usr/bin/strace");
    assert!(strace.exists(), "strace is required for this test");
    let real_home = std::env::var("HOME").expect("test process has a HOME to avoid");
    assert!(!real_home.is_empty() && real_home != "/");

    for refuse in [false, true] {
        let fx = fx();
        if refuse {
            std::fs::write(fx.data.join("icn.toml"), CONFIG_SENTINEL).unwrap();
        }
        let log = fx.root.join("trace.log");
        let status = base_command(&fx, strace)
            // `-s 4096`: strace truncates strings to 32 bytes by default, which would cut every long path and make
            // a prefix comparison meaningless.
            .args(["-f", "-qq", "-s", "4096", "-e", "trace=file", "-o"])
            .arg(&log)
            .arg(icnd_bin())
            .arg("--init")
            .arg("--data-dir")
            .arg(&fx.data)
            .output()
            .unwrap();
        assert_eq!(status.status.success(), !refuse, "{}", text(&status));
        let trace = std::fs::read_to_string(&log).unwrap();
        assert!(
            trace.contains("openat") && trace.contains("identity.age"),
            "the trace must show the fixture was actually exercised (not vacuous)"
        );
        let bin = icnd_bin().display().to_string();
        let mut touched_home = Vec::new();
        for line in trace.lines() {
            // pull every double-quoted absolute path out of the syscall line
            let mut rest = line;
            while let Some(i) = rest.find('"') {
                let after = &rest[i + 1..];
                let Some(j) = after.find('"') else { break };
                let p = &after[..j];
                rest = &after[j + 1..];
                if p.starts_with(&real_home) && !p.starts_with(&fx.root.display().to_string()) {
                    // the binary itself lives in the worktree; it is exec'd, not data
                    if p != bin {
                        touched_home.push(p.to_string());
                    }
                }
            }
        }
        assert!(
            touched_home.is_empty(),
            "refuse={refuse}: touched paths under the real home outside the fixture: {touched_home:#?}"
        );
    }
}

// ---- keystore mid-write failure, interrupted init, recovery hint, hostile lock path ----------

/// The fixed, private name the keystore is written under before it is published as `identity.age`.
const STAGING: &str = ".identity.age.init-unfinished";

/// `sh -c` wrapper: cap file size, optionally ignore SIGXFSZ (so an over-limit write returns EFBIG instead of killing
/// the process), then exec icnd. `ulimit -f N` counts 512-byte blocks.
fn limited_init(fx: &Fx, blocks: u32, ignore_xfsz: bool) -> Output {
    let script = if ignore_xfsz {
        format!("trap '' XFSZ; ulimit -f {blocks}; exec \"$0\" \"$@\"")
    } else {
        format!("ulimit -f {blocks}; exec \"$0\" \"$@\"")
    };
    let mut cmd = base_command(fx, Path::new("/bin/sh"));
    cmd.arg("-c")
        .arg(script)
        .arg(icnd_bin())
        .arg("--init")
        .arg("--data-dir")
        .arg(&fx.data);
    cmd.output().unwrap()
}

/// The keystore write itself fails (EFBIG) after it started. Before this fix a partial `identity.age` stayed behind and
/// every retry refused. Now the canonical path is never partial and the failed run takes back what it started.
#[test]
fn a_keystore_write_failure_leaves_nothing_behind_and_a_retry_succeeds() {
    let fx = fx();
    let before = snapshot(&fx.data);
    let out = limited_init(&fx, 2, true);
    let t = text(&out);
    assert!(!out.status.success(), "init was expected to fail:\n{t}");
    assert!(
        t.contains("Failed to initialize keystore"),
        "the failure must be the keystore write (not a later step):\n{t}"
    );
    assert_eq!(
        snapshot(&fx.data),
        before,
        "a keystore write that failed part-way must leave no identity.age and no staging file"
    );
    let retry = run_init(&fx);
    assert!(
        retry.status.success(),
        "a retry after a failed keystore write must succeed:\n{}",
        text(&retry)
    );
    assert!(
        !fx.data.join(STAGING).exists(),
        "staging must not outlive a successful init"
    );
}

/// The process dies mid-keystore-write (SIGXFSZ with the default disposition: no destructor runs, so the on-disk
/// state is what a `kill -9` at that point would leave; a power cut can additionally lose unsynced data, which this
/// test does NOT cover). The canonical `identity.age` must never be partial; the unfinished
/// keystore is identifiable by name; a retry refuses with a recovery diagnostic that names it and deletes nothing.
/// A umask can take away the owner's own access to what `--init` creates.
#[test]
fn a_umask_that_denies_the_owner_leaves_nothing_behind_and_a_retry_succeeds() {
    use std::os::unix::fs::MetadataExt as _;
    for umask in ["0777", "0700", "0400", "0300", "0200", "0100"] {
        let fx = fx();
        if std::fs::metadata(&fx.data).unwrap().uid() == 0 {
            eprintln!("skipped: permissions do not bind root");
            return;
        }
        let mut c = base_command(&fx, Path::new("/bin/sh"));
        c.arg("-c")
            .arg(format!("umask {umask}; exec \"$@\""))
            .arg("sh")
            .arg(icnd_bin())
            .arg("--init")
            .arg("--data-dir")
            .arg(&fx.data);
        let out = c.output().unwrap();
        assert!(!out.status.success(), "umask {umask}: {}", text(&out));
        let left: Vec<_> = std::fs::read_dir(&fx.data)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n != ".icn-data-dir.lock")
            .collect();
        assert!(
            left.is_empty(),
            "umask {umask} left {left:?}: {}",
            text(&out)
        );
        let again = run_init(&fx);
        assert!(again.status.success(), "umask {umask}: {}", text(&again));
    }
}

#[test]
fn an_interrupted_init_never_leaves_a_partial_identity_and_the_retry_explains_itself() {
    use std::os::unix::process::ExitStatusExt;
    let fx = fx();
    let out = limited_init(&fx, 2, false);
    assert_eq!(
        out.status.signal(),
        Some(25),
        "the child must have been killed by SIGXFSZ mid-write:\n{}",
        text(&out)
    );
    assert!(
        std::fs::symlink_metadata(fx.data.join("identity.age")).is_err(),
        "an interrupted init must never leave a (partial) identity.age"
    );
    for f in ["icn.toml", "genesis.json"] {
        assert!(
            !fx.data.join(f).exists(),
            "{f} must not exist after a killed init"
        );
    }
    let staging = fx.data.join(STAGING);
    assert!(
        staging.is_dir(),
        "the unfinished keystore's private directory must be identifiable by name"
    );
    // SIGXFSZ interrupts the atomic writer before it publishes even the staged identity.
    use std::os::unix::fs::MetadataExt as _;
    let mut entries = std::fs::read_dir(&staging).unwrap();
    let partial = entries.next().expect("missing interrupted write").unwrap();
    assert!(entries.next().is_none(), "unexpected extra staging entries");
    assert_ne!(partial.file_name(), "identity.age");
    let md = std::fs::symlink_metadata(partial.path()).unwrap();
    assert!(md.is_file());
    assert_eq!(md.nlink(), 1);
    assert_eq!(md.mode() & 0o7777, 0o600);
    assert_eq!(md.len(), 2 * 512, "must reach the imposed file size limit");
    let before = snapshot(&fx.data);
    let retry = run_init(&fx);
    let t = text(&retry);
    assert!(
        !retry.status.success(),
        "retry over the remains must refuse:\n{t}"
    );
    assert!(t.contains(REFUSAL), "must be the init refusal:\n{t}");
    assert!(
        t.contains(&staging.display().to_string()),
        "must name the unfinished keystore:\n{t}"
    );
    assert!(
        t.contains("interrupted"),
        "must say this looks like an interrupted init:\n{t}"
    );
    assert!(
        t.contains("never deletes"),
        "must say nothing is deleted automatically:\n{t}"
    );
    assert!(
        t.contains("may be an unfinished keystore"),
        "must say the leftover may be an unfinished keystore:\n{t}"
    );
    assert!(
        t.contains("second name"),
        "must also say it may be a second name for a PUBLISHED keystore (killed after the link):\n{t}"
    );
    assert!(
        !t.contains("never published"),
        "that claim is false after a kill past the link:\n{t}"
    );
    assert_eq!(
        snapshot(&fx.data),
        before,
        "the retry must delete and write nothing"
    );
}

/// Every refusal over existing state carries the recovery guidance and does not claim "nothing was written" (the data
/// directory and `.icn-data-dir.lock` may have been created by this very run).
#[test]
fn a_refusal_over_an_existing_identity_carries_recovery_guidance_and_an_accurate_claim() {
    let fx = fx();
    std::fs::write(fx.data.join("identity.age"), IDENTITY_SENTINEL).unwrap();
    let before = snapshot(&fx.data);
    let out = run_init(&fx);
    assert_refused(&fx, &before, &out, &fx.data.join("identity.age"));
    let t = text(&out);
    assert!(t.contains("interrupted"), "recovery guidance missing:\n{t}");
    assert!(
        t.contains("never deletes"),
        "recovery guidance must say icnd deletes nothing:\n{t}"
    );
    assert!(
        !t.contains("Nothing was written"),
        "that claim is not accurate (lock file, directory):\n{t}"
    );
    assert!(
        t.contains("No identity, configuration or genesis file was created, changed or removed"),
        "the accurate claim is missing:\n{t}"
    );
}

/// `.icn-data-dir.lock` is attacker-reachable in a shared directory. Whatever sits there (dangling symlink, symlink to
/// an existing file, directory, FIFO) init must refuse, never hang, never write through it, and create nothing.
/// (Pins behaviour observed by running the binary; not a RED test.)
#[test]
fn a_hostile_object_at_the_lock_path_is_refused_without_hanging_or_writing_through() {
    use std::os::unix::process::ExitStatusExt;
    for kind in ["dangling-symlink", "symlink-to-file", "directory", "fifo"] {
        let fx = fx();
        let lock = fx.data.join(".icn-data-dir.lock");
        let victim = fx.root.join("victim");
        match kind {
            "dangling-symlink" => symlink(&victim, &lock).unwrap(),
            "symlink-to-file" => {
                std::fs::write(&victim, b"VICTIM-SENTINEL").unwrap();
                symlink(&victim, &lock).unwrap();
            }
            "directory" => std::fs::create_dir(&lock).unwrap(),
            "fifo" => {
                let st = Command::new("/usr/bin/mkfifo").arg(&lock).status().unwrap();
                assert!(st.success(), "mkfifo failed");
            }
            _ => unreachable!(),
        }
        let victim_mtime = std::fs::metadata(&victim)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        let out_path = fx.root.join("out.txt");
        let outf = std::fs::File::create(&out_path).unwrap();
        let mut child = init_command(&fx, &icnd_bin())
            .stdout(outf.try_clone().unwrap())
            .stderr(outf)
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().unwrap() {
                break s;
            }
            if start.elapsed() > std::time::Duration::from_secs(30) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("{kind}: init hung on the lock path (killed after 30 s)");
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        let t = std::fs::read_to_string(&out_path).unwrap_or_default();
        assert!(
            !status.success() && status.signal().is_none(),
            "{kind}: must refuse cleanly:\n{t}"
        );
        assert!(
            t.contains(".icn-data-dir.lock"),
            "{kind}: the failure must be about the lock path, not an unrelated error:\n{t}"
        );
        assert!(
            !t.contains("Node initialized successfully"),
            "{kind}: must not have initialized:\n{t}"
        );
        for f in ["identity.age", "icn.toml", "genesis.json", STAGING] {
            assert!(
                std::fs::symlink_metadata(fx.data.join(f)).is_err(),
                "{kind}: {f} must not have been created"
            );
        }
        match kind {
            "dangling-symlink" => assert!(
                std::fs::symlink_metadata(&victim).is_err(),
                "{kind}: wrote through the symlink"
            ),
            "symlink-to-file" => {
                assert_eq!(
                    std::fs::read(&victim).unwrap(),
                    b"VICTIM-SENTINEL",
                    "{kind}: victim changed"
                );
                let md = std::fs::metadata(&victim).unwrap();
                assert_eq!(
                    md.len(),
                    "VICTIM-SENTINEL".len() as u64,
                    "{kind}: victim length changed"
                );
                assert_eq!(
                    md.modified().unwrap(),
                    victim_mtime,
                    "{kind}: victim mtime changed"
                );
            }
            _ => {}
        }
    }
}

/// Black-box characterization of the keystore writer (its source is not consulted here): it creates exactly one
/// file (so a staging+publish scheme has no sidecar to lose) and the published `identity.age` has the SAME mode as a
/// directly-created keystore and a single link, i.e. publishing does not loosen the file's read restrictions.
#[test]
fn the_keystore_writer_creates_one_file_and_init_publishes_it_with_the_same_mode_and_one_link() {
    use icn_identity::AgeKeyStore;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let fx = fx();
    let direct_dir = fx.root.join("direct");
    std::fs::create_dir_all(&direct_dir).unwrap();
    let direct = direct_dir.join("k.age");
    AgeKeyStore::init(&direct, PASSPHRASE.as_bytes()).unwrap();
    let names: Vec<_> = std::fs::read_dir(&direct_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        names,
        vec!["k.age".to_string()],
        "the keystore writer must create exactly one file"
    );
    let direct_mode = std::fs::metadata(&direct).unwrap().permissions().mode() & 0o7777;

    let out = run_init(&fx);
    assert!(out.status.success(), "{}", text(&out));
    let md = std::fs::metadata(fx.data.join("identity.age")).unwrap();
    assert_eq!(
        md.permissions().mode() & 0o7777,
        direct_mode,
        "published keystore mode differs from a direct one"
    );
    assert_eq!(
        direct_mode & 0o077,
        0,
        "the keystore writer must not create a group/world-accessible file (mode {direct_mode:o})"
    );
    assert_eq!(
        md.nlink(),
        1,
        "the staging link must be gone after a successful init"
    );
    assert!(!fx.data.join(STAGING).exists());
}

/// Whatever sits at the private staging name (file, directory, dangling symlink) is foreign or leftover state: init
/// refuses, names it, and leaves it exactly as it was. (A foreign object appearing at that name AFTER this check is
/// covered by the unit tests of `begin_keystore_staging`, which pin that nothing foreign is ever registered for removal.)
#[test]
fn any_object_at_the_staging_name_is_refused_named_and_left_untouched() {
    for kind in ["file", "directory", "dangling-symlink"] {
        let fx = fx();
        let staging = fx.data.join(STAGING);
        match kind {
            "file" => std::fs::write(&staging, IDENTITY_SENTINEL).unwrap(),
            "directory" => {
                std::fs::create_dir(&staging).unwrap();
                std::fs::write(staging.join("identity.age"), IDENTITY_SENTINEL).unwrap();
            }
            _ => symlink(fx.root.join("nowhere"), &staging).unwrap(),
        }
        let before = snapshot(&fx.data);
        let out = run_init(&fx);
        assert_refused(&fx, &before, &out, &staging);
    }
}

/// The process dies AFTER the keystore was published (the configuration write is what hits the limit,
/// and SIGXFSZ has its default disposition, so no destructor runs). This is the "second name" state: `identity.age`
/// is complete and the staging directory still holds a hard link to the same inode. A retry must refuse, name both,
/// and change nothing.
#[test]
fn a_kill_after_publishing_leaves_a_complete_identity_and_a_second_name_and_the_retry_changes_nothing(
) {
    use std::os::unix::fs::MetadataExt as _;
    use std::os::unix::process::ExitStatusExt;
    let fx = fx();
    // identity ~3.3 KB fits under 8 blocks (4096 bytes); icn.toml ~5.3 KB does not.
    let out = limited_init(&fx, 8, false);
    assert_eq!(
        out.status.signal(),
        Some(25),
        "the child must have been killed by SIGXFSZ during the configuration write:\n{}",
        text(&out)
    );
    let published = fx.data.join("identity.age");
    let staged = fx.data.join(STAGING).join("identity.age");
    let (p, s) = (
        std::fs::symlink_metadata(&published).expect("identity.age must have been published"),
        std::fs::symlink_metadata(&staged).expect("the second name must remain"),
    );
    assert!(
        p.is_file() && p.len() > 1000,
        "identity.age must be complete: {} bytes",
        p.len()
    );
    assert_eq!(
        (p.dev(), p.ino()),
        (s.dev(), s.ino()),
        "both names are one inode"
    );
    assert_eq!(p.nlink(), 2);
    let before = snapshot(&fx.data);
    let retry = run_init(&fx);
    let t = text(&retry);
    assert!(!retry.status.success(), "retry must refuse:\n{t}");
    assert!(t.contains(STAGING) && t.contains("identity.age"), "{t}");
    assert!(t.contains("second name"), "{t}");
    assert_eq!(snapshot(&fx.data), before, "the retry must change nothing");
}

/// Killed right after the staging directory was created, before the keystore file exists. The leftover
/// is an EMPTY directory; the refusal must describe it truthfully (not as holding a keystore) and change nothing.
#[test]
fn an_empty_staging_directory_is_refused_with_a_truthful_note_and_left_alone() {
    let fx = fx();
    std::fs::create_dir(fx.data.join(STAGING)).unwrap();
    let before = snapshot(&fx.data);
    let out = run_init(&fx);
    let t = text(&out);
    assert!(!out.status.success(), "{t}");
    assert!(t.contains(STAGING), "{t}");
    assert!(t.contains("It may be empty"), "{t}");
    assert_eq!(snapshot(&fx.data), before);
    assert!(fx.data.join(STAGING).is_dir());
}
