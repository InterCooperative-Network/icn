#![allow(clippy::unwrap_used, clippy::expect_used)]
//! S46 R3-i: execution-recognition records survive a real supervisor boot.
//!
//! The sibling suites (`s46_r3i_retention_report.rs`,
//! `s46_r3i_retention_replay.rs`) call `DecisionExecutor::cleanup_old_records`
//! directly, so they cannot see what the supervisor's own wiring does around
//! it: `lifecycle.rs` builds the `post_backfill_cleanup` closure over the
//! runtime-owned `DecisionExecutor` and hands it to governance evidence
//! initialization, which runs it as step E8 after the E7 dispatch-evidence
//! backfill succeeds. A deletion added anywhere in that wiring (for example in
//! `run_execution_record_cleanup` before the report) is invisible to them.
//!
//! This test boots through `icn_core::runtime::Runtime::run`, the entry point
//! `icnd` uses, over a temp data dir with a generated identity and
//! daemon-shaped `BootstrapHandles` and trust-service registry (the same
//! constructors `icnd`'s `build_services` calls, minus subsystems that do not
//! touch this path). It
//! seeds the execution store the supervisor opens
//! (`<data_dir>/store/execution`) with terminal rows of every terminal status,
//! most of them back-dated past the former 30-day retention age, boots, waits
//! for E8's own report line, shuts down, reopens the store and requires every
//! seeded row to be present byte-for-byte.
//!
//! Vacuity guard: the test fails unless the supervisor logged both the E7
//! completion line (scanned = every seeded row) and the E8 report line, which
//! is emitted only from `run_execution_record_cleanup`, i.e. only when E8 ran.

use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use icn_core::runtime::Runtime;
use icn_core::supervisor::decision_executor::MAX_CONFIRMED_AGE_SECS;
use icn_core::supervisor::execution_store::SledExecutionStore;
use icn_core::supervisor::init_governance_evidence::{
    GovernanceEvidenceStore, GovernanceStoreInjection,
};
use icn_core::supervisor::BootstrapHandles;
use icn_core::Config;
use icn_governance::ProtocolParameterStore;
use icn_identity::IdentityBundle;
use icn_kernel_api::execution::{
    ExecutionRecord, ExecutionStatus, ExecutionStore, EXECUTION_RECORD_KEY_PREFIX,
};
use icn_kernel_api::services::ServiceRegistry;
use icn_store::{SledStore, Store};
use tokio::sync::RwLock;

/// Printed by `run_execution_record_cleanup` (lifecycle.rs), and only there.
const E8_REPORT: &str = "Execution-record retention deletion is SUSPENDED";
/// Printed by evidence initialization when E7 succeeded.
const E7_COMPLETE: &str = "Dispatch-evidence backfill complete";
const DEADLINE: Duration = Duration::from_secs(90);

/// Back-dated one day past the former retention age.
const AGED_BY: u64 = MAX_CONFIRMED_AGE_SECS + 86_400;
const AGED_PER_STATUS: usize = 6;
const RECENT_PER_STATUS: usize = 3;
const TERMINAL: [ExecutionStatus; 3] = [
    ExecutionStatus::Confirmed,
    ExecutionStatus::NotExecuted,
    ExecutionStatus::PermanentlyFailed,
];

#[derive(Clone, Default)]
struct LogBuf(Arc<Mutex<Vec<u8>>>);

impl LogBuf {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl Write for LogBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn free_udp_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn free_tcp_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Loopback-only, no discovery, no external STUN, gateway disabled (default).
fn loopback_config(data_dir: &Path) -> Config {
    let mut config = Config {
        data_dir: data_dir.to_path_buf(),
        ..Config::default()
    };
    config.network.listen_addr = format!("127.0.0.1:{}", free_udp_port());
    config.network.mdns_enabled = false;
    config.network.stun_servers = vec![];
    config.network.bootstrap_peers = vec![];
    config.network.rpc_port = free_tcp_port();
    config.observability.metrics_port = free_tcp_port();
    config.supervisor.shutdown_timeout_secs = 5;
    assert!(!config.gateway.enabled, "the gateway must stay off here");
    config
}

/// Seed terminal rows into the store the supervisor opens, and return the raw
/// `exec:` keyspace as written.
fn seed_execution_store(config: &Config) -> Vec<(Vec<u8>, Vec<u8>)> {
    let sled = Arc::new(SledStore::open(config.store_path().join("execution")).unwrap());
    let store = SledExecutionStore::new(sled.clone());
    let now = now_secs();
    for status in TERMINAL {
        for (count, age, tag) in [
            (AGED_PER_STATUS, AGED_BY, "aged"),
            (RECENT_PER_STATUS, 60, "recent"),
        ] {
            for i in 0..count {
                let at = now.saturating_sub(age + i as u64);
                let hash = format!("r3i-{tag}-{status:?}-{i:02}");
                let mut r = ExecutionRecord::new_pending(&hash, "p-r3i", "r-r3i", vec![]);
                r.status = status;
                r.started_at = at;
                r.finished_at = Some(at);
                store.put(&r).unwrap();
            }
        }
    }
    sled.flush().unwrap();
    let rows = sled.scan(EXECUTION_RECORD_KEY_PREFIX.as_bytes()).unwrap();
    assert_eq!(
        rows.len(),
        TERMINAL.len() * (AGED_PER_STATUS + RECENT_PER_STATUS)
    );
    rows
}

/// The trust service, built as `icnd`'s `build_services` builds it (no dev
/// self-trust seed). The supervisor's compute actor requires one.
fn trust_registry(config: &Config, bundle: &IdentityBundle) -> ServiceRegistry {
    let trust_store: Arc<dyn Store> = Arc::new(SledStore::open(config.trust_store_path()).unwrap());
    let graph = icn_trust::TrustGraph::new(trust_store.clone(), bundle.did().clone());
    let trust_service = icn_trust_app::create_service_tokio(
        Arc::new(RwLock::new(graph)),
        bundle.keypair().expect("identity keypair"),
        trust_store,
    );
    ServiceRegistry::new().with_trust(trust_service)
}

/// Daemon-shaped handles, built with the constructors `icnd`'s
/// `build_services` uses for the stores and actors on this path.
async fn bootstrap_handles(config: &Config, bundle: &IdentityBundle) -> BootstrapHandles {
    let did = bundle.did().clone();

    let param_db = sled::open(config.protocol_params_path()).unwrap();
    let parameter_store =
        Arc::new(icn_governance::SledParameterStore::new(Arc::new(param_db)).unwrap());
    for param in icn_governance::default_parameters() {
        parameter_store.set(param, None, None).unwrap();
    }

    let ledger_store = Arc::new(SledStore::open(config.ledger_store_path()).unwrap());
    let ledger = icn_ledger::Ledger::new(ledger_store.clone() as Arc<dyn Store>).unwrap();
    let ledger_handle = Arc::new(RwLock::new(ledger));
    let dispute_manager = icn_ledger::DisputeManager::new(ledger_store.clone()).unwrap();
    let treasury_manager = icn_ledger::TreasuryManager::with_store(ledger_store.clone()).unwrap();
    let contract_runtime = Arc::new(RwLock::new(icn_ccl::ContractRuntime::new(
        ledger_handle.clone(),
    )));
    let contract_actor = Arc::new(RwLock::new(icn_ccl::ContractActor::new(
        did,
        contract_runtime.clone(),
        None,
    )));

    // As `icnd`: one deferred sink, seen as the effect-path sink and as the
    // installer evidence initialization arms; one open of `gateway_store`.
    let deferred_sink = Arc::new(icn_governance_actor::DeferredDispatchEvidenceSink::new());
    let shared = icn_gateway::shared_store::SharedGatewayStore::open(&config.data_dir).unwrap();
    let receipts = shared.receipt_store().clone();
    let backfill_receipts = receipts.clone();
    let governance_store = GovernanceStoreInjection {
        evidence: GovernanceEvidenceStore {
            receipt_backend: receipts as Arc<dyn icn_governance_actor::GovernanceReceiptBackend>,
            backfill_by_grantee_index: Arc::new(move || {
                backfill_receipts.backfill_grant_by_grantee_index()
            }),
        },
        gateway: shared,
    };

    BootstrapHandles {
        ledger: ledger_handle,
        ledger_store,
        dispute_manager: Arc::new(RwLock::new(dispute_manager)),
        treasury_manager: Arc::new(RwLock::new(treasury_manager)),
        contract_runtime,
        contract_actor,
        protocol_parameter_store: parameter_store
            as Arc<dyn icn_kernel_api::protocol_params::ProtocolParameterStore>,
        effect_subscription_factory: Some(Box::new(|effect_callback| {
            icn_governance_actor::create_effect_subscription(move |effects, receipt_id| {
                effect_callback(effects, receipt_id);
            })
        })),
        community_factory: None,
        charter_accepted_hook: None,
        balance_callback: None,
        payment_callback: None,
        commons_settlement_callback: None,
        settlement_query_engine: None,
        dispatch_evidence_sink: Some(
            deferred_sink.clone() as Arc<dyn icn_kernel_api::effects::DispatchEvidenceSink>
        ),
        dispatch_evidence_sink_installer: Some(deferred_sink),
        governance_store: Some(Ok(governance_store)),
    }
}

fn wait_for(log: &LogBuf, needle: &str, what: &str) {
    let start = Instant::now();
    let mut backoff = Duration::from_millis(20);
    while !log.text().contains(needle) {
        assert!(
            start.elapsed() < DEADLINE,
            "timed out waiting for {what} ({needle:?}); supervisor log:\n{}",
            log.text()
        );
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_millis(500));
    }
}

/// The supervisor releases its sled handles when its runtime is dropped;
/// retry the reopen briefly in case a flusher is still winding down.
fn reopen(path: &Path) -> SledStore {
    let start = Instant::now();
    loop {
        match SledStore::open(path) {
            Ok(store) => return store,
            Err(e) if start.elapsed() < Duration::from_secs(10) => {
                let _ = e;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => panic!("execution store still held after supervisor shutdown: {e}"),
        }
    }
}

#[test]
fn test_supervisor_boot_retains_every_terminal_execution_record_when_e8_runs() {
    // As icnd's main: the process-level TLS provider the network actor needs.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let log = LogBuf::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::INFO)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::set_global_default(subscriber).expect("one subscriber per test binary");

    let data = tempfile::tempdir().unwrap();
    let config = loopback_config(data.path());
    let seeded = seed_execution_store(&config);
    let bundle = IdentityBundle::generate().unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let registry = trust_registry(&config, &bundle);
    let handles = rt.block_on(bootstrap_handles(&config, &bundle));
    let runtime = Runtime::new(config.clone(), Some(bundle))
        .with_services(registry)
        .with_bootstrap_handles(handles);
    let shutdown_tx = runtime.shutdown_tx();
    let run = rt.spawn(runtime.run());

    // E7 then E8, through the supervisor's own wiring.
    wait_for(&log, E8_REPORT, "the E8 retention report");
    let text = log.text();
    let e7 = text
        .lines()
        .find(|l| l.contains(E7_COMPLETE))
        .unwrap_or_else(|| panic!("E8 ran without a logged E7 completion:\n{text}"));
    assert!(
        e7.contains(&format!("scanned={}", seeded.len())),
        "E7 must have scanned every seeded row: {e7}"
    );
    assert!(
        text.find(E7_COMPLETE) < text.find(E8_REPORT),
        "E8 must follow E7"
    );

    shutdown_tx.send(()).expect("supervisor is listening");
    let outcome = rt
        .block_on(async { tokio::time::timeout(DEADLINE, run).await })
        .expect("supervisor shut down within the deadline")
        .expect("supervisor task did not panic");
    outcome.expect("supervisor run returned Ok");
    rt.shutdown_timeout(Duration::from_secs(10));

    let reopened = reopen(&config.store_path().join("execution"));
    let after = reopened
        .scan(EXECUTION_RECORD_KEY_PREFIX.as_bytes())
        .unwrap();
    let missing: Vec<String> = seeded
        .iter()
        .filter(|row| !after.contains(row))
        .map(|(k, _)| String::from_utf8_lossy(k).into_owned())
        .collect();
    assert!(
        missing.is_empty(),
        "a supervisor boot deleted or rewrote {} of {} execution-recognition records: {missing:?}",
        missing.len(),
        seeded.len()
    );
    assert_eq!(
        after, seeded,
        "the exec: keyspace must be byte-identical across the boot"
    );

    // The report counted every seeded row (nothing removed before it ran).
    let e8 = log
        .text()
        .lines()
        .find(|l| l.contains(E8_REPORT))
        .map(str::to_owned)
        .unwrap();
    assert!(
        e8.contains(&format!("terminal_total={}", seeded.len()))
            && e8.contains(&format!(
                "would_prune_by_age={}",
                TERMINAL.len() * AGED_PER_STATUS
            )),
        "E8 must report every seeded row: {e8}"
    );
}
