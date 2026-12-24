//! The real `icnd` on a data directory in which one store was only half created, or is damaged in a similar way.
//!
//! sled 0.34 writes a new store's `conf` in two calls, 58 bytes of settings and a 4-byte checksum, and creates `db` only
//! after that. A daemon killed between the two leaves 58 bytes and no `db`; that store never held a row.
//!
//! | | state of one store | expected |
//! |---|---|---|
//! | 1 | `conf` of 58 bytes, no `db` | starts. **Fails today**: every start is refused. Ignored until a repair is approved |
//! | 2 | `conf` of 58 bytes beside a `db` | refused, nothing in the store changed. Holds today, and must still hold after a repair |
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(120);
const PASSPHRASE: &str = "test-only-not-a-real-credential";
const RUNNING: &str = "Network actor running";
/// Length of the settings text in `conf`; the checksum follows.
const TEXT: usize = 58;

struct Node {
    root: tempfile::TempDir,
    config: PathBuf,
}

struct Daemon {
    child: Child,
    log: PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Daemon {
    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    /// `None` once the daemon is serving, its exit status if it ended first.
    fn running_or_exit(&mut self) -> Option<ExitStatus> {
        let deadline = Instant::now() + DEADLINE;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Some(status);
            }
            if self.log().contains(RUNNING) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!(
            "neither running nor ended after {DEADLINE:?}:\n{}",
            self.log()
        );
    }

    fn stop(mut self) {
        let pid = libc::pid_t::try_from(self.child.id()).unwrap();
        // SAFETY: `kill(2)` with a pid this test spawned and has not yet reaped.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
        let deadline = Instant::now() + DEADLINE;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "a graceful stop exits 0:\n{}", self.log());
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the daemon ignored SIGTERM:\n{}", self.log());
    }
}

fn icnd() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_icnd"));
    command.env("ICN_KEYSTORE_PASSPHRASE", PASSPHRASE);
    command
}

impl Node {
    /// A node that has run once and was stopped cleanly, so that all its stores exist and are complete.
    fn after_a_clean_run(name: &str) -> Self {
        let root = tempfile::TempDir::new().unwrap();
        let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let (gateway, gossip) = (
            tcp.local_addr().unwrap().port().to_string(),
            udp.local_addr().unwrap().port().to_string(),
        );
        drop((tcp, udp));
        let init = icnd()
            .args(["--init", "--node-name", name, "--data-dir"])
            .arg(root.path())
            .args([
                "--init-gateway-port",
                &gateway,
                "--init-gossip-port",
                &gossip,
            ])
            .output()
            .unwrap();
        assert!(
            init.status.success(),
            "fixture: --init must succeed:\n{}",
            String::from_utf8_lossy(&init.stderr)
        );
        let config = icn_core::config::config_file_path(root.path());
        let loopback = std::fs::read_to_string(&config)
            .unwrap()
            .replace("0.0.0.0:", "127.0.0.1:");
        std::fs::write(&config, loopback).unwrap();
        let node = Node { root, config };
        let mut daemon = node.spawn();
        let ended = daemon.running_or_exit();
        assert!(ended.is_none(), "fixture: first start:\n{}", daemon.log());
        daemon.stop();
        assert_eq!(node.files()[OsStr::new("conf")].len(), TEXT + 4);
        assert!(node.files().contains_key(OsStr::new("db")));
        node
    }

    fn spawn(&self) -> Daemon {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("icnd.log");
        let log = std::fs::File::create(&path).unwrap();
        let child = icnd()
            .arg("--config")
            .arg(&self.config)
            .arg("--data-dir")
            .arg(self.root.path())
            .stdin(Stdio::null())
            .stderr(log.try_clone().unwrap())
            .stdout(log)
            .spawn()
            .unwrap();
        Daemon {
            child,
            log: path,
            _dir: dir,
        }
    }

    /// The store these tests interrupt. Any would do: every store's `conf` has the same bytes.
    fn store(&self) -> PathBuf {
        self.root.path().join("store/dead_letter")
    }

    /// The files of that store. Its folders are empty or belong to sled's snapshots and blobs.
    fn files(&self) -> BTreeMap<OsString, Vec<u8>> {
        std::fs::read_dir(self.store())
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_type().unwrap().is_file())
            .map(|entry| (entry.file_name(), std::fs::read(entry.path()).unwrap()))
            .collect()
    }

    fn cut_conf(&self) {
        let conf = self.store().join("conf");
        let bytes = std::fs::read(&conf).unwrap();
        std::fs::write(&conf, &bytes[..TEXT]).unwrap();
    }
}

#[test]
#[ignore = "fails today: the recovery of a half-created store is a proposal, not approved"]
fn a_node_with_a_half_created_store_starts() {
    let node = Node::after_a_clean_run("half-created");
    let complete = node.files()[OsStr::new("conf")].clone();
    let aside = tempfile::TempDir::new().unwrap();
    std::fs::rename(node.store(), aside.path().join("dead_letter")).unwrap();
    std::fs::create_dir(node.store()).unwrap();
    std::fs::write(node.store().join("conf"), &complete[..TEXT]).unwrap();

    let mut daemon = node.spawn();
    let ended = daemon.running_or_exit();
    assert!(
        ended.is_none(),
        "a store that was never finished holds no data and must not keep the node down: {ended:?}\n{}",
        daemon.log()
    );
    daemon.stop();
    assert_eq!(
        node.files()[OsStr::new("conf")],
        complete,
        "completed, not replaced by something else"
    );
}

#[test]
fn a_cut_conf_beside_a_db_is_refused_and_left_as_it_is() {
    let node = Node::after_a_clean_run("cut-conf");
    node.cut_conf();
    let before = node.files();

    for attempt in 1..=2 {
        let mut daemon = node.spawn();
        let ended = daemon.running_or_exit();
        let log = daemon.log();
        assert!(
            ended.is_some_and(|status| !status.success() && status.code().is_some()),
            "start {attempt} must be refused with an exit code, got {ended:?}:\n{log}"
        );
        assert!(
            log.contains("dead_letter"),
            "the refusal names the store:\n{log}"
        );
        assert!(node.files() == before, "start {attempt} changed the store");
    }
}
