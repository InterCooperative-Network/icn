//! The real `icnd` starts again on its own data directory after it has booked a decision, and its
//! records are the ones it stopped with.
//!
//! The N2-A startup gate refuses a data directory that holds principal-bearing rows nobody has
//! classified. Ordinary use wrote two such rows: `membership:since:<did>` with the first ledger
//! entry that touches an account, and `idx_notif_recipient:<did>:…` with the first notification.
//! A node therefore ran until it was restarted, and then never again. Tests of the gate and tests
//! of the ledger both passed; only a daemon that books something and is then restarted shows it.
//!
//! # What this covers, and what it does not
//!
//! | | scenario |
//! |---|---|
//! | A | first start, member admitted and budget accepted by vote, settlement, SIGTERM, start: same records; then a further budget and settlement, SIGKILL, start: same records |
//! | B | the gate still refuses two join dates for one principal, and a row nobody classified; it accepts one join date |
//!
//! * One node, loopback, and development switches: they give the founder standing and the node the
//!   trust without which its ledger refuses the node's own entries. This is not evidence about a
//!   production enrolment or about several nodes.
//! * SIGKILL comes after the bookings were visible over HTTP, not in the middle of a write.
//! * The gateway mounts no route that lists notifications, so that index is read from disk.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use icn_identity::KeyPair;
use icn_store::{SledStore, Store};
use serde_json::{json, Value};

const PASSPHRASE: &str = "test-only-not-a-real-credential";
const DEADLINE: Duration = Duration::from_secs(120);
const COOP: &str = "restart-coop";
const UNIT: &str = "compute-hours";
const SCOPES: [&str; 6] = [
    "governance:read",
    "governance:write",
    "ledger:read",
    "ledger:write",
    "coop:read",
    "coop:write",
];

const MEMBER_SINCE: &[u8] = b"membership:since:";
const NOTIFICATION_INDEX: &[u8] = b"idx_notif_recipient:";

type Rows = Vec<(Vec<u8>, Vec<u8>)>;

// ── A: the restart ──────────────────────────────────────────────────────────────────────────────

#[test]
fn a_node_that_booked_a_decision_starts_again_with_the_same_records() {
    let node = Node::init("restart-after-decision");
    let (founder, member) = (Person::new(), Person::new());

    // An ordinary first start, and an institution at work.
    let mut daemon = node.start();
    let founder_token = node.login(&founder);
    let member_token = node.login(&member);
    node.found_cooperative(&founder, &founder_token);
    let admission = node.decide(
        &founder_token,
        json!({"type": "membership", "action": "add", "did": member.did()}),
    );
    let budget = node.decide(
        &founder_token,
        json!({"type": "budget", "amount": 100, "recipient": member.did(), "currency": UNIT, "purpose": "upkeep"}),
    );
    node.settle(&member_token, &member, &founder, 30);
    let expected = node.observe(&founder_token, &[&founder, &member], &[&admission, &budget]);
    assert_eq!(settled(&expected), 30, "fixture: the settlement is booked");
    assert!(
        expected["members"]
            .as_array()
            .unwrap()
            .contains(&json!(member.did())),
        "fixture: the vote admitted the member: {expected}"
    );

    let status = daemon.sigterm();
    assert!(
        status.success(),
        "clean shutdown: {status}\n{}",
        daemon.log()
    );

    // The rows that used to make the next start impossible are there. Without them the restart
    // below would prove nothing.
    let since = node.rows("store/ledger", MEMBER_SINCE);
    let journal = node.rows("store/ledger", b"ledger:journal:");
    let index = node.rows("gateway_store", NOTIFICATION_INDEX);
    assert!(
        since.len() >= 2,
        "join dates of the two accounts the budget touched: {}",
        since.len()
    );
    assert!(!journal.is_empty(), "journal entries");
    assert!(!index.is_empty(), "a notification was stored");

    // The restart, on the same directory.
    let mut daemon = node.start();
    let founder_token = node.login(&founder);
    let member_token = node.login(&member);
    assert_eq!(
        node.observe(&founder_token, &[&founder, &member], &[&admission, &budget]),
        expected,
        "membership, decisions and positions are the ones the node stopped with"
    );

    // It goes on working: another decision, another settlement on top of the old balance.
    let later = node.decide(
        &founder_token,
        json!({"type": "budget", "amount": 50, "recipient": founder.did(), "currency": UNIT, "purpose": "after the restart"}),
    );
    node.settle(&member_token, &member, &founder, 12);
    let decisions = [&admission, &budget, &later];
    let expected = node.observe(&founder_token, &[&founder, &member], &decisions);
    assert_eq!(settled(&expected), 42, "added to the old balance");

    daemon.sigkill();
    let mut daemon = node.start();
    let founder_token = node.login(&founder);
    assert_eq!(
        node.observe(&founder_token, &[&founder, &member], &decisions),
        expected,
        "and the same after a kill"
    );
    assert!(daemon.sigterm().success());

    // Nothing was merged, rewritten or dropped on the way: every row is byte for byte what it was.
    let kept = |store: &str, prefix: &[u8], before: &Rows| {
        let now = node.rows(store, prefix);
        assert!(before.iter().all(|row| now.contains(row)), "{store}");
        now.len()
    };
    kept("store/ledger", MEMBER_SINCE, &since);
    kept("gateway_store", NOTIFICATION_INDEX, &index);
    let entries = kept("store/ledger", b"ledger:journal:", &journal);
    assert!(entries > journal.len(), "the later budget was booked too");
}

// ── B: the gate is as strict as before ──────────────────────────────────────────────────────────

#[test]
fn the_daemon_still_refuses_two_join_dates_for_one_principal_and_unclassified_rows() {
    // The same key in the two multibase spellings a `did:icn:` may use: base58btc, as every DID is
    // written, and base16.
    let person = Person::new();
    let one = person.did();
    let two = format!(
        "did:icn:f{}",
        hex::encode(person.0.verifying_key().to_bytes())
    );
    assert_eq!(
        one.parse::<icn_identity::Did>().unwrap(),
        two.parse::<icn_identity::Did>().unwrap(),
        "fixture: one principal"
    );
    let since = |did: &str| [MEMBER_SINCE, did.as_bytes()].concat();

    let node = Node::init("restart-gate");
    node.put("store/ledger", &since(&one), b"1700000000");
    assert!(node.start().sigterm().success(), "one join date is clear");

    node.put("store/ledger", &since(&two), b"1797993803");
    let before = node.rows("store/ledger", MEMBER_SINCE);
    node.assert_refuses("keyspace icn-ledger/member_since (FAIL-CLOSED");
    assert_eq!(
        node.rows("store/ledger", MEMBER_SINCE),
        before,
        "none was chosen"
    );

    let node = Node::init("restart-gate-unclassified");
    node.put(
        "store/ledger",
        format!("membership:until:{one}").as_bytes(),
        b"1",
    );
    node.assert_refuses("UNCOVERED: 1 principal-bearing row(s)");
}

/// What the two people have settled with each other: their positions are equal and opposite.
fn settled(observed: &Value) -> i64 {
    let position = |i: usize| observed["positions"][i][UNIT].as_i64().unwrap_or(0);
    assert_eq!(position(0) + position(1), 0, "{observed}");
    position(0).abs()
}

// ── people ──────────────────────────────────────────────────────────────────────────────────────

struct Person(KeyPair);

impl Person {
    fn new() -> Self {
        Person(KeyPair::generate().unwrap())
    }
    fn did(&self) -> String {
        self.0.did().to_string()
    }
}

// ── a disposable node ───────────────────────────────────────────────────────────────────────────

struct Node {
    root: tempfile::TempDir,
    config: PathBuf,
    gateway_port: u16,
}

impl Node {
    /// `icnd --init` into a fresh directory, rebound to loopback.
    fn init(name: &str) -> Self {
        let root = tempfile::TempDir::new().unwrap();
        let gateway_port = free_tcp_port();
        let init = std::process::Command::new(env!("CARGO_BIN_EXE_icnd"))
            .args(["--init", "--node-name", name])
            .arg("--data-dir")
            .arg(root.path())
            .args(["--init-gateway-port", &gateway_port.to_string()])
            .args(["--init-gossip-port", &free_udp_port().to_string()])
            .env("ICN_KEYSTORE_PASSPHRASE", PASSPHRASE)
            .output()
            .unwrap();
        assert!(
            init.status.success(),
            "fixture: --init must succeed:\n{}{}",
            String::from_utf8_lossy(&init.stdout),
            String::from_utf8_lossy(&init.stderr)
        );
        let config = icn_core::config::config_file_path(root.path());
        let generated = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, generated.replace("0.0.0.0:", "127.0.0.1:")).unwrap();
        Node {
            root,
            config,
            gateway_port,
        }
    }

    fn start(&self) -> Daemon {
        let mut daemon = Daemon::spawn(&self.config, self.root.path());
        daemon.wait_until(|| {
            self.request("GET", "/v1/healthz", None, None)
                .is_some_and(|(code, _)| code == 200)
        });
        daemon
    }

    fn assert_refuses(&self, expected: &str) {
        let mut daemon = Daemon::spawn(&self.config, self.root.path());
        let status = daemon
            .wait_for_exit()
            .expect("the daemon must refuse, not run");
        let log = daemon.log();
        assert!(!status.success(), "{log}");
        assert!(log.contains("N2-A startup gate REFUSED"), "{log}");
        assert!(log.contains(expected), "must say {expected:?}:\n{log}");
    }

    /// Rows of one store under a prefix, read while the daemon is stopped.
    fn rows(&self, store: &str, prefix: &[u8]) -> Rows {
        let store = SledStore::open(self.root.path().join(store)).unwrap();
        let mut rows = store.scan(prefix).unwrap();
        rows.sort();
        rows
    }

    fn put(&self, store: &str, key: &[u8], value: &[u8]) {
        let store = SledStore::open(self.root.path().join(store)).unwrap();
        store.put(key, value).unwrap();
        store.flush().unwrap();
    }

    // ── over HTTP ──

    /// One request on its own connection. `None` when nothing answers.
    fn request(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> Option<(u16, Value)> {
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", self.gateway_port)).ok()?;
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .ok()?;
        let body = body.map(Value::to_string).unwrap_or_default();
        let auth = token.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
        write!(
            stream,
            "{method} {path} HTTP/1.0\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\n{auth}Connection: close\r\n\r\n{body}",
            body.len()
        )
        .ok()?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer).ok()?;
        let (head, text) = answer.split_once("\r\n\r\n")?;
        let code = head.split(' ').nth(1)?.parse().ok()?;
        let value = serde_json::from_str(text).unwrap_or_else(|_| json!(text));
        Some((code, value))
    }

    fn ok(&self, method: &str, path: &str, token: Option<&str>, body: Option<Value>) -> Value {
        let (code, value) = self
            .request(method, path, token, body.as_ref())
            .unwrap_or_else(|| panic!("{method} {path}: no answer"));
        assert!(
            (200..300).contains(&code),
            "{method} {path}: {code} {value}"
        );
        value
    }

    fn login(&self, person: &Person) -> String {
        let did = person.did();
        let challenge = self.ok(
            "POST",
            "/v1/auth/challenge",
            None,
            Some(json!({ "did": did })),
        );
        let nonce = hex::decode(challenge["nonce"].as_str().unwrap()).unwrap();
        let signature = hex::encode(person.0.sign(&nonce).to_bytes());
        let answer = self.ok(
            "POST",
            "/v1/auth/verify",
            None,
            Some(json!({"did": did, "signature": signature, "coop_id": COOP, "scopes": SCOPES})),
        );
        answer["token"].as_str().unwrap().to_string()
    }

    fn found_cooperative(&self, founder: &Person, token: &str) {
        let post = |path: &str, body: Value| self.ok("POST", path, Some(token), Some(body));
        post(
            "/v1/coops",
            json!({"id": COOP, "name": "Restart Cooperative"}),
        );
        post(
            "/v1/gov/domains",
            json!({"id": COOP, "name": "Restart Cooperative", "profile": "cooperative_default",
                   "quorum_percent": 1, "approval_percent": 51, "voting_period_days": 1,
                   "members": [founder.did()]}),
        );
        // Development route: a founder cannot get standing in any other way on a fresh node.
        post(
            "/v1/commons/dev/bootstrap-standing",
            json!({ "jurisdiction_id": COOP }),
        );
    }

    /// Propose, open, vote and close. Returns the proposal's id.
    fn decide(&self, token: &str, payload: Value) -> String {
        let post = |path: &str, body: Value| self.ok("POST", path, Some(token), Some(body));
        let proposal = post(
            "/v1/gov/proposals",
            json!({"domain_id": COOP, "title": "t", "description": "d", "payload": payload}),
        );
        let id = proposal["id"].as_str().unwrap().to_string();
        let path = format!("/v1/gov/proposals/{id}");
        post(
            &format!("{path}/open"),
            json!({"voting_period_seconds": 3600}),
        );
        post(&format!("{path}/vote"), json!({"choice": "for"}));
        let closed = post(&format!("{path}/close"), json!({}));
        assert!(closed["state"].get("Accepted").is_some(), "{closed}");
        id
    }

    fn settle(&self, token: &str, from: &Person, to: &Person, amount: i64) {
        self.ok(
            "POST",
            &format!("/v1/ledger/{COOP}/settle"),
            Some(token),
            Some(json!({"from": from.did(), "to": to.did(), "amount": amount, "unit": UNIT, "memo": "m"})),
        );
    }

    /// What the running node says about members, decisions and positions.
    fn observe(&self, token: &str, people: &[&Person], decisions: &[&String]) -> Value {
        let get = |path: String| self.ok("GET", &path, Some(token), None);
        let read = || {
            let coop = get(format!("/v1/coops/{COOP}"));
            let mut members: Vec<Value> = coop["members"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["did"].clone())
                .collect();
            members.sort_by_key(Value::to_string);
            json!({
                "members": members,
                "states": decisions.iter().map(|id| get(format!("/v1/gov/proposals/{id}"))["state"].clone()).collect::<Vec<_>>(),
                "proofs": decisions.iter().map(|id| get(format!("/v1/gov/proposals/{id}/proof"))).collect::<Vec<_>>(),
                "positions": people.iter().map(|p| get(format!("/v1/ledger/{COOP}/position/{}", p.did()))["positions"].clone()).collect::<Vec<_>>(),
            })
        };
        // Effects of a decision are applied after the vote is closed: wait until two readings a
        // second apart agree, so that what is compared is a state the node came to rest in.
        let deadline = Instant::now() + DEADLINE;
        let mut last = read();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let next = read();
            if next == last {
                return next;
            }
            assert!(Instant::now() < deadline, "the node never came to rest");
            last = next;
        }
    }
}

fn free_tcp_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn free_udp_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A daemon that is killed however the test leaves, so a failed assertion never strands a process
/// holding a lock.
struct Daemon {
    child: std::process::Child,
    log_path: PathBuf,
    _log_dir: tempfile::TempDir,
}

impl Daemon {
    fn spawn(config: &Path, data_dir: &Path) -> Self {
        let log_dir = tempfile::TempDir::new().unwrap();
        let log_path = log_dir.path().join("icnd.log");
        let log = std::fs::File::create(&log_path).unwrap();
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_icnd"))
            .arg("--config")
            .arg(config)
            .arg("--data-dir")
            .arg(data_dir)
            .env("ICN_KEYSTORE_PASSPHRASE", PASSPHRASE)
            .env(
                "ICN_GATEWAY_JWT_SECRET",
                "test-only-secret-of-a-loopback-node-0001",
            )
            // Lets the two people sign in for a cooperative that does not exist yet.
            .env("ICN_DEV_MODE", "1")
            // Together they mount the development route for a founder's standing, on loopback only.
            .env("ICN_ENABLE_ADMIN_ENDPOINTS", "true")
            .env("ICN_GOVERNANCE_BUILD_MODE", "test")
            // The ledger accepts an entry only from a trusted author, here the node itself.
            .env("ICN_DEV_SELF_TRUST", "1")
            .stdin(std::process::Stdio::null())
            .stderr(log.try_clone().unwrap())
            .stdout(log)
            .spawn()
            .expect("the icnd binary must be runnable");
        Self {
            child,
            log_path,
            _log_dir: log_dir,
        }
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log_path).unwrap_or_default()
    }

    fn wait_until(&mut self, ready: impl Fn() -> bool) {
        let deadline = Instant::now() + DEADLINE;
        while Instant::now() < deadline {
            if ready() {
                return;
            }
            assert!(
                matches!(self.child.try_wait(), Ok(None)),
                "the daemon exited instead of serving:\n{}",
                self.log()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the daemon never served:\n{}", self.log());
    }

    fn wait_for_exit(&mut self) -> Option<ExitStatus> {
        let deadline = Instant::now() + DEADLINE;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    }

    /// SIGKILL: no destructor, no flush, no chance to close a store.
    fn sigkill(&mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }

    fn sigterm(&mut self) -> ExitStatus {
        let pid = libc::pid_t::try_from(self.child.id()).unwrap();
        // SAFETY: `kill(2)` with a pid this test spawned and has not yet reaped.
        assert_eq!(unsafe { libc::kill(pid, libc::SIGTERM) }, 0);
        self.wait_for_exit()
            .unwrap_or_else(|| panic!("the daemon ignored SIGTERM:\n{}", self.log()))
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
