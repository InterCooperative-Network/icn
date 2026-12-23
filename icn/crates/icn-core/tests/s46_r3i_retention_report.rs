#![allow(clippy::unwrap_used, clippy::expect_used)]
//! S46 R3-i: the report-only ADR-0094 step 7 and its guards.
//!
//! The suspended step reports what the former policy would have pruned
//! (counts and one age, never record contents). These tests pin the report,
//! show non-terminal rows are outside it, guard the source against a deletion
//! path or a switch that restores one, and carry an ignored growth benchmark.

use std::path::Path;
use std::sync::Arc;

use icn_core::supervisor::decision_executor::{
    CleanupReport, DecisionExecutor, MAX_CONFIRMED_AGE_SECS, MAX_CONFIRMED_COUNT,
};
use icn_core::supervisor::effect_dispatcher::EffectDispatcher;
use icn_core::supervisor::execution_store::SledExecutionStore;
use icn_core::supervisor::governance_executor::KernelGovernanceExecutor;
use icn_kernel_api::effects::{EffectResult, KernelEffect, TreasuryEffect};
use icn_kernel_api::execution::{
    ExecutionRecord, ExecutionStatus, ExecutionStore, EXECUTION_RECORD_KEY_PREFIX,
};
use icn_kernel_api::protocol_params::StubParamStore;
use icn_store::{SledStore, Store};
use tempfile::TempDir;

const AGED_BY: u64 = MAX_CONFIRMED_AGE_SECS + 86_400;

fn open(
    data_dir: &Path,
) -> (
    Arc<DecisionExecutor>,
    Arc<SledExecutionStore<SledStore>>,
    Arc<SledStore>,
) {
    let sled = Arc::new(SledStore::open(data_dir.join("execution")).unwrap());
    let exec_store = Arc::new(SledExecutionStore::new(sled.clone()));
    let kernel_executor = KernelGovernanceExecutor::new(Arc::new(StubParamStore));
    let dispatcher = Arc::new(EffectDispatcher::new(Arc::new(kernel_executor)));
    let executor = Arc::new(DecisionExecutor::new(dispatcher, exec_store.clone()));
    (executor, exec_store, sled)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn seed(store: &SledExecutionStore<SledStore>, hash: &str, status: ExecutionStatus, at: u64) {
    let mut r = ExecutionRecord::new_pending(hash, "p-r3i", "r-r3i", vec![]);
    r.status = status;
    r.started_at = at;
    r.finished_at = Some(at);
    store.put(&r).unwrap();
}

/// The report states exactly what the former policy would have pruned: the
/// age pass over every terminal status, then the count cap over the rest.
#[tokio::test]
async fn r3i_report_counts_what_would_have_been_pruned() {
    let tmp = TempDir::new().unwrap();
    let (executor, store, sled) = open(tmp.path());
    let now = now_secs();
    let aged = now.saturating_sub(AGED_BY);

    seed(&store, "aged-c", ExecutionStatus::Confirmed, aged);
    seed(&store, "aged-nx", ExecutionStatus::NotExecuted, aged);
    seed(&store, "aged-pf", ExecutionStatus::PermanentlyFailed, aged);
    for i in 0..(MAX_CONFIRMED_COUNT + 5) {
        let status = match i % 3 {
            0 => ExecutionStatus::Confirmed,
            1 => ExecutionStatus::NotExecuted,
            _ => ExecutionStatus::PermanentlyFailed,
        };
        seed(
            &store,
            &format!("recent-{i:06}"),
            status,
            now.saturating_sub(60),
        );
    }
    let keys_before = sled
        .scan_keys(EXECUTION_RECORD_KEY_PREFIX.as_bytes())
        .unwrap();

    let report = executor.cleanup_old_records().unwrap();

    let recent = MAX_CONFIRMED_COUNT + 5;
    // i % 3 over 0..recent: ceil, then the rest.
    let recent_c = recent.div_ceil(3);
    let recent_nx = (recent + 1) / 3;
    let recent_pf = recent - recent_c - recent_nx;
    assert_eq!(
        report,
        CleanupReport {
            terminal_total: recent + 3,
            terminal_confirmed: recent_c + 1,
            terminal_not_executed: recent_nx + 1,
            terminal_permanently_failed: recent_pf + 1,
            would_prune_by_age: 3,
            would_prune_by_count_cap: 5,
            oldest_terminal_age_secs: report.oldest_terminal_age_secs,
        }
    );
    let oldest = report.oldest_terminal_age_secs.unwrap();
    assert!(
        (AGED_BY..AGED_BY + 600).contains(&oldest),
        "oldest age must be the aged rows' age, got {oldest}"
    );
    assert_eq!(
        sled.scan_keys(EXECUTION_RECORD_KEY_PREFIX.as_bytes())
            .unwrap(),
        keys_before,
        "the report pass must not delete"
    );
}

/// Control: rows that were never retention-eligible (non-terminal) stay
/// outside the report and untouched; an empty store reports zeros.
#[tokio::test]
async fn r3i_report_excludes_non_terminal_and_handles_empty_store() {
    let tmp = TempDir::new().unwrap();
    let (executor, store, sled) = open(tmp.path());

    assert_eq!(
        executor.cleanup_old_records().unwrap(),
        CleanupReport::default()
    );

    let aged = now_secs().saturating_sub(AGED_BY);
    for (hash, status) in [
        ("nt-pending", ExecutionStatus::Pending),
        ("nt-executing", ExecutionStatus::Executing),
        ("nt-failed", ExecutionStatus::Failed),
    ] {
        seed(&store, hash, status, aged);
    }
    let rows_before = sled.scan(EXECUTION_RECORD_KEY_PREFIX.as_bytes()).unwrap();
    assert_eq!(
        executor.cleanup_old_records().unwrap(),
        CleanupReport::default()
    );
    assert!(sled.scan(EXECUTION_RECORD_KEY_PREFIX.as_bytes()).unwrap() == rows_before);
}

/// Production source of a file whose only top-level test module is `mod tests`:
/// everything before it.
fn production_source(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    let src = std::fs::read_to_string(&path).unwrap();
    let marker = "\n#[cfg(test)]\nmod tests {";
    assert_eq!(
        src.matches(marker).count(),
        1,
        "{rel}: expected exactly one top-level test module"
    );
    src.split(marker).next().unwrap().to_string()
}

fn fn_body<'a>(src: &'a str, signature: &str) -> &'a str {
    assert_eq!(
        src.matches(signature).count(),
        1,
        "signature not unique: {signature}"
    );
    let start = src.find(signature).unwrap();
    // Up to the first line that closes an item at the signature's indentation.
    let indent: String = src[..start]
        .rsplit('\n')
        .next()
        .unwrap()
        .chars()
        .take_while(|c| *c == ' ')
        .collect();
    let close = format!("\n{indent}}}\n");
    let end = src[start..].find(&close).unwrap() + start + close.len();
    &src[start..end]
}

/// Source guard: no deletion path for execution records exists in the
/// executor's production code, and neither step 7 nor its caller reads any
/// switch (environment, config, argument) that could restore one.
#[test]
fn r3i_source_guard_no_execution_record_deletion_and_no_switch() {
    let de = production_source("src/supervisor/decision_executor.rs");
    assert!(
        !de.contains(".delete("),
        "decision_executor.rs production code calls a delete; execution-record \
         deletion is suspended (ADR-0094 amendment, S46 R3-i)"
    );
    assert!(
        !de.contains("env::var"),
        "no environment switch in the executor"
    );

    let step7 = fn_body(
        &de,
        "pub fn cleanup_old_records(&self) -> Result<CleanupReport> {",
    );
    for needle in [
        "env::",
        "config",
        "Config",
        "cfg!",
        "cfg(feature",
        "ICN_",
        "allow_delete",
    ] {
        assert!(
            !step7.contains(needle),
            "step 7 mentions `{needle}`: no switch may restore deletion"
        );
    }

    // lifecycle.rs has several named test modules; the caller sits at the top
    // of the file, so its body is taken from the whole source.
    let lifecycle = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/supervisor/lifecycle.rs"),
    )
    .unwrap();
    let caller = fn_body(
        &lifecycle,
        "fn run_execution_record_cleanup(executor: &super::decision_executor::DecisionExecutor) {",
    );
    assert!(!caller.contains(".delete("));
    assert!(!caller.contains("config"));
}

/// Growth/perf characterization (ignored; heavy). Seeds `ROWS` terminal rows
/// of a 1-effect spend shape, half older than the age threshold, then times the
/// report pass and in-flight recovery (which scans the whole prefix four
/// times) and sizes the sled directory. Prints a summary line; asserts only
/// exact counts and that nothing was deleted.
///
/// Run: `cargo test -p icn-core --test s46_r3i_retention_report -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "heavy: seeds 50k execution records (~100 MB logical) in a temp sled store"]
async fn r3i_growth_benchmark_report_and_recovery_scan_cost() {
    const ROWS: usize = 50_000;
    let tmp = TempDir::new().unwrap();
    let (executor, store, sled) = open(tmp.path());
    let now = now_secs();

    let t_seed = std::time::Instant::now();
    for i in 0..ROWS {
        let hash = format!("{:064x}", i);
        let receipt = format!("receipt-{i:010}");
        let mut r = ExecutionRecord::new_pending(
            hash.clone(),
            format!("proposal-{i:010}"),
            receipt.clone(),
            vec![KernelEffect::Treasury(TreasuryEffect::Spend {
                treasury_did: "did:icn:zAKnL4NNf3DGWZJS6cPknBuEGnVsV4A4m5tgebLHaRSZ9".to_string(),
                recipient_did: "did:icn:zGyGKxMyg1p9SsHfm15MkNUu1u9TN2JtTspcdmrtGUdse".to_string(),
                amount: 500,
                currency: "HOURS".to_string(),
                memo: "x".repeat(60),
                budget_id: None,
                expected_nonce: 0,
                decision_receipt_id: receipt,
                decision_hash: hash,
            })],
        );
        r.results = vec![EffectResult {
            effect_id: format!("effect-{i:010}-0"),
            success: true,
            message: "m".repeat(120),
            state_change_hash: Some("0".repeat(64)),
            ledger_entry_id: Some("1".repeat(64)),
            not_executed: false,
            receipt_ref: Some("r".repeat(90)),
            outcome: None,
        }];
        r.status = ExecutionStatus::Confirmed;
        let at = if i % 2 == 0 {
            now.saturating_sub(AGED_BY)
        } else {
            now.saturating_sub(60)
        };
        r.started_at = at;
        r.finished_at = Some(at);
        store.put(&r).unwrap();
    }
    sled.flush().unwrap();
    let seed_ms = t_seed.elapsed().as_millis();

    let t_report = std::time::Instant::now();
    let report = executor.cleanup_old_records().unwrap();
    let report_ms = t_report.elapsed().as_millis();

    let t_recovery = std::time::Instant::now();
    let recovery = executor.recover_in_flight().await.unwrap();
    let recovery_ms = t_recovery.elapsed().as_millis();

    sled.flush().unwrap();
    let logical: usize = sled
        .scan(EXECUTION_RECORD_KEY_PREFIX.as_bytes())
        .unwrap()
        .iter()
        .map(|(k, v)| k.len() + v.len())
        .sum();
    let on_disk = dir_size(&tmp.path().join("execution"));

    println!(
        "R3I-BENCH rows={ROWS} logical_bytes={logical} on_disk_bytes={on_disk} \
         seed_ms={seed_ms} report_ms={report_ms} recovery_ms={recovery_ms} \
         would_prune_by_age={} would_prune_by_count_cap={}",
        report.would_prune_by_age, report.would_prune_by_count_cap
    );
    assert_eq!(report.terminal_total, ROWS);
    assert_eq!(report.would_prune_by_age, ROWS / 2);
    assert_eq!(
        report.would_prune_by_count_cap,
        (ROWS - ROWS / 2).saturating_sub(MAX_CONFIRMED_COUNT)
    );
    assert_eq!(recovery.total(), 0);
    assert_eq!(
        sled.scan_keys(EXECUTION_RECORD_KEY_PREFIX.as_bytes())
            .unwrap()
            .len(),
        ROWS
    );
}

fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    for entry in std::fs::read_dir(path).unwrap() {
        let entry = entry.unwrap();
        let meta = entry.metadata().unwrap();
        total += if meta.is_dir() {
            dir_size(&entry.path())
        } else {
            meta.len()
        };
    }
    total
}
