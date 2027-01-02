//! Receipt API endpoints for economic chain artifacts.
//!
//! Provides REST endpoints for querying AllocationReceipt and SettlementIntent
//! by canonical hash.

use actix_web::{get, web, HttpRequest, HttpResponse, ResponseError};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::coop::CoopManager;
use crate::ledger_mgr::LedgerManager;
use crate::middleware::{get_claims, require_scope};
use crate::receipt_store::ReceiptStore;
use icn_kernel_api::economics::SettlementIntent;
use icn_kernel_api::execution::{ExecutionRecord, ExecutionStatus};
use icn_kernel_api::receipts::{AllocationReceipt, CanonicalReceipt, Hash};
use icn_ledger::types::ProvenanceRef;
use icn_store::Store;

/// Query parameters for listing by decision hash.
///
/// `decision_hash` is optional — when absent, all receipts of that type are returned.
#[derive(Debug, Deserialize)]
pub struct ByDecisionQuery {
    /// Hex-encoded decision hash (optional — omit to list all)
    pub decision_hash: Option<String>,
}

/// Query parameters for `GET /v1/receipts/chain/{decision_hash}`.
#[derive(Debug, Deserialize, Default)]
pub struct ChainQuery {
    /// Optional cooperative/domain ID for forced-accept chains where no governance
    /// receipt is stored in the backend.
    ///
    /// For voted decisions, use the authenticated cooperative's ledger
    /// after verifying the stored governance receipt. The hint is ignored.
    ///
    /// For forced-accept decisions (no stored receipt), providing this parameter
    /// enables journal cross-reference. Without it, `journal_entries` is empty.
    ///
    /// The caller always knows the domain_id (it is part of the proposal record).
    /// This parameter does not imply that a governance receipt exists.
    pub domain_id: Option<String>,
}

/// Response for allocation receipt
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AllocationReceiptResponse {
    /// Hex-encoded canonical hash
    pub canonical_hash: String,
    /// Hex-encoded decision hash
    pub decision_hash: String,
    /// Scope level
    pub scope: String,
    /// Creation timestamp
    pub created_at: u64,
    /// Number of intents
    pub intent_count: usize,
    /// Hex-encoded intent hashes
    pub intent_hashes: Vec<String>,
}

impl From<&AllocationReceipt> for AllocationReceiptResponse {
    fn from(r: &AllocationReceipt) -> Self {
        Self {
            canonical_hash: hex::encode(r.canonical_hash()),
            decision_hash: hex::encode(r.decision_hash),
            scope: format!("{:?}", r.scope),
            created_at: r.created_at,
            intent_count: r.intents.len(),
            intent_hashes: r.intent_hashes().iter().map(hex::encode).collect(),
        }
    }
}

/// Response for settlement intent
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettlementIntentResponse {
    /// Hex-encoded canonical hash
    pub canonical_hash: String,
    /// Decision receipt ID
    pub decision_receipt_id: String,
    /// Hex-encoded decision hash
    pub decision_hash: String,
    /// Asset type
    pub asset_type: String,
    /// Source account
    pub from: String,
    /// Destination account
    pub to: String,
    /// Amount
    pub amount: u64,
    /// Unit/currency
    pub unit: String,
    /// Scope level
    pub scope: String,
    /// Optional memo
    pub memo: Option<String>,
    /// Creation timestamp
    pub created_at: u64,
}

impl From<&SettlementIntent> for SettlementIntentResponse {
    fn from(i: &SettlementIntent) -> Self {
        Self {
            canonical_hash: hex::encode(i.canonical_hash()),
            decision_receipt_id: i.decision_receipt_id.clone(),
            decision_hash: hex::encode(i.decision_hash),
            asset_type: format!("{:?}", i.asset),
            from: i.from.clone(),
            to: i.to.clone(),
            amount: i.amount,
            unit: i.unit.clone(),
            scope: format!("{:?}", i.scope),
            memo: i.memo.clone(),
            created_at: i.created_at,
        }
    }
}

/// Response for economic chain query
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EconomicChainResponse {
    /// Hex-encoded decision hash
    pub decision_hash: String,
    /// Allocation receipts
    pub allocations: Vec<AllocationReceiptResponse>,
    /// Settlement intents
    pub intents: Vec<SettlementIntentResponse>,
}

/// Response for governance decision receipt
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GovernanceReceiptResponse {
    /// Hex-encoded decision hash (canonical)
    pub decision_hash: String,
    /// Proposal ID
    pub proposal_id: String,
    /// Governance domain ID
    pub domain_id: String,
    /// Final outcome
    pub outcome: String,
    /// Vote tally summary
    pub vote_tally: GovernanceVoteTallyResponse,
    /// Hex-encoded vote hash (Merkle root of sorted votes)
    pub vote_hash: String,
}

/// Serializable vote tally summary
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GovernanceVoteTallyResponse {
    /// Number of votes in favor
    pub for_votes: usize,
    /// Number of votes against
    pub against_votes: usize,
    /// Number of abstentions
    pub abstain_votes: usize,
}

/// Minimal journal entry provenance reference for audit cross-check.
///
/// Carries only the fields needed to verify that a ledger journal entry
/// was authorized by the originating governance decision: the receipt_id
/// and the decision_hash stored in `ProvenanceRef::Governance`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntryProvenanceResponse {
    /// Ledger-assigned entry ID (blake3 hex or empty if not yet assigned)
    pub entry_id: String,
    /// Governance receipt ID stored in the journal entry's provenance
    pub decision_receipt_id: String,
    /// Decision hash stored in the journal entry's provenance
    pub decision_hash: String,
    /// Number of account deltas in this entry
    pub account_count: usize,
    /// Entry timestamp (Unix seconds)
    pub timestamp: u64,
}

/// Response for the full receipt chain (governance + economic artifacts).
///
/// Returned by `GET /v1/receipts/chain/{decision_hash}`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptChainResponse {
    /// Hex-encoded decision hash
    pub decision_hash: String,
    /// Governance decision receipt (null if not yet stored)
    pub governance: Option<GovernanceReceiptResponse>,
    /// Allocation receipts for this decision
    pub allocations: Vec<AllocationReceiptResponse>,
    /// Settlement intents for this decision
    pub intents: Vec<SettlementIntentResponse>,
    /// Journal entries whose ProvenanceRef::Governance.decision_hash matches.
    /// Sourced from the shared kernel-ledger service (where governed treasury
    /// entries are written), falling back to the per-domain LedgerManager when
    /// the kernel service is not wired and the cooperative ledger is available.
    pub journal_entries: Vec<JournalEntryProvenanceResponse>,
    /// Structural chain completeness (receipt-link integrity only).
    pub structural_complete: bool,
    /// Execution completeness for milestone scope.
    pub execution_complete: bool,
    /// Overall completeness: structural + execution truth.
    pub chain_complete: bool,
    /// Canonical execution-truth counters for the decision.
    pub execution: DecisionExecutionTruthResponse,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionExecutionTruthResponse {
    pub execution_record_present: bool,
    pub status: Option<ExecutionStatus>,
    pub total_effects: usize,
    pub executed_effects: usize,
    pub not_executed_effects: usize,
    pub hard_failed_effects: usize,
    pub execution_complete: bool,
}

/// Parse hex hash or return error response.
///
/// The error response is boxed because `HttpResponse` exceeds clippy's
/// `result_large_err` threshold since actix-web 4.15 grew `actix_web::Error`.
fn parse_hash(hex_str: &str) -> Result<Hash, Box<HttpResponse>> {
    let bytes = hex::decode(hex_str).map_err(|_| {
        Box::new(HttpResponse::BadRequest().json(serde_json::json!({
            "error": "Invalid hex hash"
        })))
    })?;
    if bytes.len() != 32 {
        return Err(Box::new(HttpResponse::BadRequest().json(
            serde_json::json!({
                "error": "Hash must be 32 bytes"
            }),
        )));
    }
    let mut hash = [0u8; 32];
    hash.copy_from_slice(&bytes);
    Ok(hash)
}

struct ReceiptTenant {
    coop_id: String,
    governance_domain: Option<String>,
}

impl ReceiptTenant {
    fn owns<'a>(&self, mut domains: impl Iterator<Item = &'a str>) -> bool {
        // Require at least one parent and reject conflicting ownership.
        let owns = |d: &str| d == self.coop_id || self.governance_domain.as_deref() == Some(d);
        domains.next().is_some_and(owns) && domains.all(owns)
    }
}

/// Check capability first, then fetch at most one binding per request, even
/// for a list. Only prefixed domains need a configured actor.
async fn authorize_receipt_read(req: &HttpRequest) -> Result<ReceiptTenant, Box<HttpResponse>> {
    require_scope(req, "settlements:read").map_err(|error| Box::new(error.error_response()))?;
    let claims = get_claims(req).ok_or_else(|| {
        Box::new(
            crate::error::GatewayError::AuthenticationFailed("No claims found".to_string())
                .error_response(),
        )
    })?;
    let coop_id = claims.coop_id;
    if crate::validation::validate_coop_id(&coop_id).is_err() {
        return Err(Box::new(receipt_not_found()));
    }
    Ok(receipt_tenant(req, coop_id).await)
}

async fn receipt_tenant(req: &HttpRequest, coop_id: String) -> ReceiptTenant {
    let governance_domain = match req.app_data::<web::Data<Arc<CoopManager>>>() {
        Some(manager) => manager.receipt_governance_domain(&coop_id).await,
        None => None,
    };
    ReceiptTenant {
        coop_id,
        governance_domain,
    }
}

/// Whether a cooperative the caller is already authorized for owns a decision.
/// Without a receipt store or a governance receipt, ownership is unproven.
pub(crate) async fn coop_owns_decision(
    req: &HttpRequest,
    coop_id: &str,
    decision_hash: &Hash,
) -> Result<bool, String> {
    if crate::validation::validate_coop_id(coop_id).is_err() {
        return Ok(false);
    }
    let Some(receipt_store) = req.app_data::<web::Data<Arc<ReceiptStore>>>() else {
        return Ok(false);
    };
    let tenant = receipt_tenant(req, coop_id.to_string()).await;
    decision_belongs_to_coop(receipt_store, decision_hash, &tenant)
}

/// Resolve a decision's cooperative from its authoritative governance receipt.
///
/// Missing governance provenance fails closed: an economic artifact without a
/// tenant-bearing parent cannot be safely exposed through a tenant-scoped API.
fn decision_belongs_to_coop(
    receipt_store: &ReceiptStore,
    decision_hash: &Hash,
    tenant: &ReceiptTenant,
) -> Result<bool, String> {
    let receipts = receipt_store.list_governance_by_decision(decision_hash)?;
    Ok(tenant.owns(receipts.iter().map(|r| r.domain_id.as_str())))
}

fn receipt_not_found() -> HttpResponse {
    HttpResponse::NotFound().json(serde_json::json!({
        "error": "Receipt not found"
    }))
}

fn key_for_decision_hash(decision_hash: &str) -> Vec<u8> {
    let mut key = b"exec:".to_vec();
    key.extend_from_slice(decision_hash.as_bytes());
    key
}

fn load_execution_truth(
    execution_store: &dyn Store,
    decision_hash: &str,
) -> Result<DecisionExecutionTruthResponse, String> {
    let value = execution_store
        .get(&key_for_decision_hash(decision_hash))
        .map_err(|e| format!("failed to read execution record: {e}"))?;

    let Some(value) = value else {
        return Ok(DecisionExecutionTruthResponse {
            execution_record_present: false,
            status: None,
            total_effects: 0,
            executed_effects: 0,
            not_executed_effects: 0,
            hard_failed_effects: 0,
            execution_complete: false,
        });
    };

    let record: ExecutionRecord = serde_json::from_slice(&value)
        .map_err(|e| format!("failed to decode execution record: {e}"))?;
    let summary = record.truth_summary_or_fallback();
    Ok(DecisionExecutionTruthResponse {
        execution_record_present: true,
        status: Some(record.status),
        total_effects: summary.total_effects,
        executed_effects: summary.executed_effects,
        not_executed_effects: summary.not_executed_effects,
        hard_failed_effects: summary.hard_failed_effects,
        execution_complete: summary.execution_complete,
    })
}

/// GET /v1/receipts/allocations/{hash}
#[get("/allocations/{hash}")]
pub async fn get_allocation(
    http_req: HttpRequest,
    receipt_store: web::Data<Arc<ReceiptStore>>,
    path: web::Path<String>,
) -> HttpResponse {
    let tenant = match authorize_receipt_read(&http_req).await {
        Ok(tenant) => tenant,
        Err(response) => return *response,
    };
    let hash_hex = path.into_inner();
    let hash = match parse_hash(&hash_hex) {
        Ok(h) => h,
        Err(resp) => return *resp,
    };

    match receipt_store.get_allocation(&hash) {
        Ok(Some(receipt)) => match decision_belongs_to_coop(
            receipt_store.get_ref().as_ref(),
            &receipt.decision_hash,
            &tenant,
        ) {
            Ok(true) => HttpResponse::Ok().json(AllocationReceiptResponse::from(&receipt)),
            Ok(false) => receipt_not_found(),
            Err(e) => HttpResponse::InternalServerError().json(serde_json::json!({ "error": e })),
        },
        Ok(None) => receipt_not_found(),
        Err(e) => HttpResponse::InternalServerError().json(serde_json::json!({
            "error": e
        })),
    }
}

/// GET /v1/receipts/intents/{hash}
#[get("/intents/{hash}")]
pub async fn get_intent(
    http_req: HttpRequest,
    receipt_store: web::Data<Arc<ReceiptStore>>,
    path: web::Path<String>,
) -> HttpResponse {
    let tenant = match authorize_receipt_read(&http_req).await {
        Ok(tenant) => tenant,
        Err(response) => return *response,
    };
    let hash_hex = path.into_inner();
    let hash = match parse_hash(&hash_hex) {
        Ok(h) => h,
        Err(resp) => return *resp,
    };

    match receipt_store.get_intent(&hash) {
        Ok(Some(intent)) => match decision_belongs_to_coop(
            receipt_store.get_ref().as_ref(),
            &intent.decision_hash,
            &tenant,
        ) {
            Ok(true) => HttpResponse::Ok().json(SettlementIntentResponse::from(&intent)),
            Ok(false) => receipt_not_found(),
            Err(e) => HttpResponse::InternalServerError().json(serde_json::json!({ "error": e })),
        },
        Ok(None) => receipt_not_found(),
        Err(e) => HttpResponse::InternalServerError().json(serde_json::json!({
            "error": e
        })),
    }
}

/// GET /v1/receipts/chain?decision_hash=<hex>
///
/// `decision_hash` is required for this endpoint — it returns the economic
/// chain (allocations + intents) for a specific governance decision.
#[get("/chain")]
pub async fn get_chain(
    http_req: HttpRequest,
    receipt_store: web::Data<Arc<ReceiptStore>>,
    query: web::Query<ByDecisionQuery>,
) -> HttpResponse {
    let tenant = match authorize_receipt_read(&http_req).await {
        Ok(tenant) => tenant,
        Err(response) => return *response,
    };
    let hex = match &query.decision_hash {
        Some(h) => h,
        None => {
            return HttpResponse::BadRequest().json(serde_json::json!({
                "error": "decision_hash is required for /receipts/chain"
            }))
        }
    };

    let hash = match parse_hash(hex) {
        Ok(h) => h,
        Err(resp) => return *resp,
    };

    match decision_belongs_to_coop(receipt_store.get_ref().as_ref(), &hash, &tenant) {
        Ok(true) => {}
        Ok(false) => return receipt_not_found(),
        Err(e) => {
            return HttpResponse::InternalServerError().json(serde_json::json!({ "error": e }))
        }
    }

    match receipt_store.get_chain_by_decision(&hash) {
        Ok((allocations, intents)) => {
            let response = EconomicChainResponse {
                decision_hash: hex.clone(),
                allocations: allocations
                    .iter()
                    .map(AllocationReceiptResponse::from)
                    .collect(),
                intents: intents.iter().map(SettlementIntentResponse::from).collect(),
            };
            HttpResponse::Ok().json(response)
        }
        Err(e) => HttpResponse::InternalServerError().json(serde_json::json!({ "error": e })),
    }
}

/// GET /v1/receipts/chain/{decision_hash}[?domain_id=<coop-id>]
///
/// Returns the full receipt chain for a decision: governance receipt,
/// allocation receipts, settlement intents, and journal entry provenance refs.
///
/// Journal entries come from the shared kernel-ledger service when it is wired
/// (the authoritative store for governed treasury entries), needing no domain_id.
/// When that service is absent, the endpoint falls back to the per-domain
/// `LedgerManager`. Voted decisions use the authenticated cooperative's ledger
/// after verifying the governance domain. For forced-accept decisions
/// the caller may supply `?domain_id=<id>` as a hint, and without it (and without
/// the kernel service) `journal_entries` remains empty.
///
/// Providing `domain_id` never implies a governance receipt is present — the
/// `governance` field reflects actual receipt-store state.
#[get("/chain/{decision_hash}")]
pub async fn get_full_chain(
    http_req: HttpRequest,
    receipt_store: web::Data<Arc<ReceiptStore>>,
    execution_store: web::Data<Arc<dyn Store>>,
    ledger_mgr: Option<web::Data<Arc<LedgerManager>>>,
    ledger_service: Option<web::Data<Option<Arc<icn_api::LedgerService>>>>,
    path: web::Path<String>,
    query: web::Query<ChainQuery>,
) -> HttpResponse {
    let tenant = match authorize_receipt_read(&http_req).await {
        Ok(tenant) => tenant,
        Err(response) => return *response,
    };
    let hash_hex = path.into_inner();
    let hash = match parse_hash(&hash_hex) {
        Ok(h) => h,
        Err(resp) => return *resp,
    };

    // Fetch governance receipt
    let governance = match receipt_store.list_governance_by_decision(&hash) {
        // Only an absent parent can use the forced-accept journal path.
        Ok(receipts) if receipts.is_empty() => None,
        Ok(receipts) if tenant.owns(receipts.iter().map(|r| r.domain_id.as_str())) => {
            receipts.into_iter().next()
        }
        Ok(_) => return receipt_not_found(),
        Err(e) => {
            return HttpResponse::InternalServerError().json(serde_json::json!({
                "error": e
            }))
        }
    };

    // Fetch economic chain
    let (allocations, intents) = match receipt_store.get_chain_by_decision(&hash) {
        Ok(chain) => chain,
        Err(e) => {
            return HttpResponse::InternalServerError().json(serde_json::json!({
                "error": e
            }))
        }
    };

    let normalized_decision_hash = hex::encode(hash);
    let execution = match load_execution_truth(
        execution_store.get_ref().as_ref(),
        &normalized_decision_hash,
    ) {
        Ok(execution) => execution,
        Err(e) => {
            return HttpResponse::InternalServerError().json(serde_json::json!({
                "error": e
            }))
        }
    };

    // Query journal entries whose ProvenanceRef::Governance.decision_hash matches.
    //
    // Primary source: the shared kernel-ledger service. The decision executor
    // writes governed treasury entries into the kernel ledger (the same handle
    // this service wraps), so it is authoritative for the
    // governance -> treasury -> journal chain and needs no domain_id hint.
    //
    // Fallback: the per-domain LedgerManager, used for forced-accept and test
    // contexts where the kernel ledger service is not wired. Never pass the
    // signed governance domain or an arbitrary hint as a ledger namespace.
    let mut journal_entries = if governance.is_some() {
        query_journal_entries_via_decision_service(&ledger_service, &normalized_decision_hash).await
    } else {
        Vec::new()
    };
    if journal_entries.is_empty() {
        let coop_id = tenant.coop_id.as_str();
        let ledger_id = (governance.is_some() || query.domain_id.as_deref() == Some(coop_id))
            .then_some(coop_id);
        journal_entries =
            query_journal_entries_for_decision(&ledger_mgr, ledger_id, &normalized_decision_hash)
                .await;
    }

    // Forced-accept decisions have no governance receipt. In that case, only a
    // matching entry in the caller's own domain-scoped ledger can establish
    // ownership; a caller-controlled domain_id alone is never authorization.
    if governance.is_none() && journal_entries.is_empty() {
        return receipt_not_found();
    }

    let structural_complete =
        governance.is_some() && allocations.iter().all(|a| !a.intents.is_empty());
    let execution_complete = execution.execution_complete;
    let chain_complete = structural_complete && execution_complete;

    let response = ReceiptChainResponse {
        decision_hash: hash_hex,
        governance: governance.as_ref().map(|r| GovernanceReceiptResponse {
            decision_hash: hex::encode(r.decision_hash),
            proposal_id: r.proposal_id.clone(),
            domain_id: r.domain_id.clone(),
            outcome: format!("{:?}", r.outcome),
            vote_tally: GovernanceVoteTallyResponse {
                for_votes: r.vote_tally.for_votes,
                against_votes: r.vote_tally.against_votes,
                abstain_votes: r.vote_tally.abstain_votes,
            },
            vote_hash: hex::encode(r.vote_hash),
        }),
        allocations: allocations
            .iter()
            .map(AllocationReceiptResponse::from)
            .collect(),
        intents: intents.iter().map(SettlementIntentResponse::from).collect(),
        journal_entries,
        structural_complete,
        execution_complete,
        chain_complete,
        execution,
    };
    HttpResponse::Ok().json(response)
}

/// Query ledger journal entries whose `ProvenanceRef::Governance.decision_hash` matches
/// the supplied hex-encoded decision hash.
///
/// `domain_id` is the authenticated cooperative's ledger key, resolved by the caller.
/// Returns an empty vec when no domain_id is available or LedgerManager is unavailable.
async fn query_journal_entries_for_decision(
    ledger_mgr: &Option<web::Data<Arc<LedgerManager>>>,
    domain_id: Option<&str>,
    decision_hash_hex: &str,
) -> Vec<JournalEntryProvenanceResponse> {
    let domain_id = domain_id.map(str::to_owned);

    let (mgr, domain_id) = match (ledger_mgr, domain_id) {
        (Some(m), Some(d)) => (m, d),
        _ => return Vec::new(),
    };

    // Query the decision-hash index rather than a single chronological ledger
    // page. The index resolves and re-verifies live journal entries, so a match
    // remains discoverable regardless of where it falls in ledger history while
    // preserving the endpoint's existing 100-entry response bound.
    let ledger = match mgr.get_ledger(&domain_id).await {
        Ok(ledger) => ledger,
        Err(_) => return Vec::new(),
    };
    let entries = match ledger
        .read()
        .await
        .get_entries_by_decision_hash(decision_hash_hex, 0, 100)
    {
        Ok((entries, _total)) => entries,
        Err(_) => return Vec::new(),
    };

    entries
        .into_iter()
        .filter_map(|entry| match &entry.provenance {
            ProvenanceRef::Governance {
                receipt_id,
                decision_hash: dh,
            } if dh.as_str() == decision_hash_hex => Some(JournalEntryProvenanceResponse {
                entry_id: entry.id.map(|h| h.to_hex()).unwrap_or_default(),
                decision_receipt_id: receipt_id.clone(),
                decision_hash: dh.clone(),
                account_count: entry.accounts.len(),
                timestamp: entry.timestamp,
            }),
            _ => None,
        })
        .collect()
}

/// Query journal entries authorized by `decision_hash_hex` via the shared
/// kernel-ledger service.
///
/// This is the authoritative source for governed economic chains: the decision
/// executor submits treasury entries into the kernel ledger that this service
/// wraps. Matching is by `ProvenanceRef::Governance.decision_hash` (performed
/// inside the service), so no domain_id hint is required.
///
/// Returns an empty vec when the service is not wired (e.g. unit tests without a
/// daemon ledger) or when the lookup fails, letting the caller fall back to the
/// per-domain LedgerManager.
async fn query_journal_entries_via_decision_service(
    ledger_service: &Option<web::Data<Option<Arc<icn_api::LedgerService>>>>,
    decision_hash_hex: &str,
) -> Vec<JournalEntryProvenanceResponse> {
    let svc = match ledger_service.as_ref().and_then(|d| d.get_ref().as_ref()) {
        Some(svc) => svc,
        None => return Vec::new(),
    };

    // Bounded read; the chain audit only needs the entries for this decision.
    let page = match svc.get_entries_by_decision(decision_hash_hex, 100).await {
        Ok(page) => page,
        Err(_) => return Vec::new(),
    };

    page.entries
        .into_iter()
        .map(|view| JournalEntryProvenanceResponse {
            entry_id: view.id,
            decision_receipt_id: view.decision_receipt_id.unwrap_or_default(),
            decision_hash: view.decision_hash.unwrap_or_default(),
            account_count: view.accounts.len(),
            timestamp: view.timestamp,
        })
        .collect()
}

/// GET /v1/receipts/allocations[?decision_hash=<hex>]
///
/// Without `decision_hash`: returns all allocation receipts.
/// With `decision_hash`: returns only receipts linked to that decision.
#[get("/allocations")]
pub async fn list_allocations(
    http_req: HttpRequest,
    receipt_store: web::Data<Arc<ReceiptStore>>,
    query: web::Query<ByDecisionQuery>,
) -> HttpResponse {
    let tenant = match authorize_receipt_read(&http_req).await {
        Ok(tenant) => tenant,
        Err(response) => return *response,
    };
    let result = match &query.decision_hash {
        None => receipt_store.list_all_allocations(),
        Some(hex) => match parse_hash(hex) {
            Ok(hash) => receipt_store.list_allocations_by_decision(&hash),
            Err(resp) => return *resp,
        },
    };

    match result {
        Ok(allocations) => {
            let visible = allocations
                .into_iter()
                .filter_map(|allocation| {
                    match decision_belongs_to_coop(
                        receipt_store.get_ref().as_ref(),
                        &allocation.decision_hash,
                        &tenant,
                    ) {
                        Ok(true) => Some(Ok(allocation)),
                        Ok(false) => None,
                        Err(error) => Some(Err(error)),
                    }
                })
                .collect::<Result<Vec<_>, _>>();
            let visible = match visible {
                Ok(visible) => visible,
                Err(e) => {
                    return HttpResponse::InternalServerError()
                        .json(serde_json::json!({ "error": e }))
                }
            };
            let responses: Vec<_> = visible
                .iter()
                .map(AllocationReceiptResponse::from)
                .collect();
            HttpResponse::Ok().json(responses)
        }
        Err(e) => HttpResponse::InternalServerError().json(serde_json::json!({ "error": e })),
    }
}

/// GET /v1/receipts/intents[?decision_hash=<hex>]
///
/// Without `decision_hash`: returns all settlement intents.
/// With `decision_hash`: returns only intents linked to that decision.
#[get("/intents")]
pub async fn list_intents(
    http_req: HttpRequest,
    receipt_store: web::Data<Arc<ReceiptStore>>,
    query: web::Query<ByDecisionQuery>,
) -> HttpResponse {
    let tenant = match authorize_receipt_read(&http_req).await {
        Ok(tenant) => tenant,
        Err(response) => return *response,
    };
    let result = match &query.decision_hash {
        None => receipt_store.list_all_intents(),
        Some(hex) => match parse_hash(hex) {
            Ok(hash) => receipt_store.list_intents_by_decision(&hash),
            Err(resp) => return *resp,
        },
    };

    match result {
        Ok(intents) => {
            let visible = intents
                .into_iter()
                .filter_map(|intent| {
                    match decision_belongs_to_coop(
                        receipt_store.get_ref().as_ref(),
                        &intent.decision_hash,
                        &tenant,
                    ) {
                        Ok(true) => Some(Ok(intent)),
                        Ok(false) => None,
                        Err(error) => Some(Err(error)),
                    }
                })
                .collect::<Result<Vec<_>, _>>();
            let visible = match visible {
                Ok(visible) => visible,
                Err(e) => {
                    return HttpResponse::InternalServerError()
                        .json(serde_json::json!({ "error": e }))
                }
            };
            let responses: Vec<_> = visible.iter().map(SettlementIntentResponse::from).collect();
            HttpResponse::Ok().json(responses)
        }
        Err(e) => HttpResponse::InternalServerError().json(serde_json::json!({ "error": e })),
    }
}

/// Configure receipt routes
pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(get_allocation)
        .service(get_intent)
        .service(get_full_chain)
        .service(get_chain)
        .service(list_allocations)
        .service(list_intents);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::TokenClaims;
    use actix_web::{test, App, HttpMessage};
    use icn_kernel_api::execution::{ExecutionRecord, ExecutionTruthSummary};
    use icn_kernel_api::receipts::AllocationReceipt;
    use icn_kernel_api::ScopeLevel;
    use icn_store::{SledStore, Store};

    fn receipt_claims(coop_id: &str, scopes: &[&str]) -> TokenClaims {
        TokenClaims {
            sub: "did:icn:receipt-reader".to_string(),
            iat: 1,
            exp: u64::MAX,
            coop_id: coop_id.to_string(),
            scopes: scopes.iter().map(|scope| (*scope).to_string()).collect(),
            entity_id: None,
            entity_type: None,
            jti: None,
        }
    }

    fn put_governance_receipt(store: &ReceiptStore, proposal_id: &str, domain_id: &str) -> Hash {
        store
            .put_test_governance_receipt_for_domain(proposal_id, domain_id)
            .expect("governance receipt")
    }

    // Simulate inconsistent replies that the real store cannot produce by key.
    fn domain_manager(id: &str, domain: Option<&str>) -> Arc<CoopManager> {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let mut record = icn_coop::Cooperative::new_with_id(
            id.to_owned(),
            "Food cooperative".into(),
            icn_coop::CoopType::Worker,
        );
        record.governance_domain = domain.map(str::to_owned);
        actix_web::rt::spawn(async move {
            while let Some(icn_coop::CoopMessage::GetCooperative { reply, .. }) = rx.recv().await {
                let _ = reply.send(Ok(record.clone()));
            }
        });
        Arc::new(CoopManager::with_handle(icn_coop::CoopHandle::new(tx)))
    }

    #[actix_web::test]
    async fn prefixed_domain_requires_a_matching_persisted_cooperative() {
        for (id, domain) in [
            ("food", None),
            ("other", Some("coop:food")),
            ("food", Some("coop:other")),
            ("food", Some("coop:coop:food")),
            ("food", Some("community:food")),
            ("food", Some("other")),
        ] {
            let manager = domain_manager(id, domain);
            assert_eq!(manager.receipt_governance_domain("food").await, None);
        }
        let manager = CoopManager::new();
        assert_eq!(manager.receipt_governance_domain("food").await, None);
    }

    #[actix_web::test]
    async fn prefixed_governance_reads_are_scoped_on_all_receipt_routes() {
        use actix_web::http::StatusCode;
        use icn_coop::{CoopActor, CoopHandle, CoopStore, CoopType, Cooperative};
        use icn_identity::KeyPair;
        use icn_ledger::entry::JournalEntryBuilder;

        let db = sled::Config::new().temporary(true).open().expect("db");
        let store = Arc::new(ReceiptStore::new(db));
        let exec: Arc<dyn Store> = Arc::new(SledStore::temporary().expect("exec"));
        let hash = put_governance_receipt(&store, "vote", "coop:food");
        let tenant = ReceiptTenant {
            coop_id: "food".to_owned(),
            governance_domain: Some("coop:food".to_owned()),
        };
        let mut parents = store.list_governance_by_decision(&hash).expect("parents");
        parents.extend(store.list_governance_by_decision(&hash).expect("replay"));
        assert!(tenant.owns(parents.iter().map(|r| r.domain_id.as_str())));
        parents[1].domain_id = "coop:other".to_owned();
        assert!(!tenant.owns(parents.iter().map(|r| r.domain_id.as_str())));

        let intent = SettlementIntent::new("r", hash, "treasury", "member", 10, "HOURS");
        let intent_hex = hex::encode(intent.canonical_hash());
        let allocation = AllocationReceipt::new(hash, ScopeLevel::Org).add_intent(intent);
        let allocation_hex = hex::encode(
            store
                .put_allocation_with_intents(&allocation)
                .expect("allocation"),
        );
        let decision = hex::encode(hash);

        // Voted chains must look in the authenticated ledger, even if a
        // different hint is supplied. Preserve the original receipt domain.
        let manager = Arc::new(LedgerManager::new());
        let author = KeyPair::generate().expect("keypair").did().clone();
        let entry = JournalEntryBuilder::new(author.clone())
            .debit(author, "credits".to_owned(), 5)
            .credit(
                KeyPair::generate().expect("keypair").did().clone(),
                "credits".to_owned(),
                5,
            )
            .with_governance_provenance("gov:coop:food:vote:receipt", &decision)
            .build()
            .expect("entry");
        manager
            .get_ledger(&"food".to_owned())
            .await
            .expect("ledger")
            .write()
            .await
            .append_entry(entry)
            .await
            .expect("append");

        // Exercise the real actor and stored records. A plain cooperative
        // with the same ID but no governance binding must remain invisible.
        let bound_food = Cooperative::new_with_domain(
            "food".into(),
            "Food cooperative".into(),
            CoopType::Worker,
            "district".into(),
            3,
        );
        let plain_food = Cooperative::new_with_id("food".into(), "Food".into(), CoopType::Worker);
        for (bound, record) in [(true, bound_food), (false, plain_food)] {
            let db = sled::Config::new().temporary(true).open().expect("coop db");
            let coops = CoopStore::new(Arc::new(db));
            coops.save_cooperative(&record).expect("save cooperative");
            let handle = CoopHandle::new(CoopActor::spawn(coops, None));
            let coop = Arc::new(CoopManager::with_handle(handle));
            let app = test::init_service(
                App::new()
                    .app_data(web::Data::new(coop))
                    .app_data(web::Data::new(store.clone()))
                    .app_data(web::Data::new(exec.clone()))
                    .app_data(web::Data::new(manager.clone()))
                    .service(web::scope("/v1/receipts").configure(configure)),
            )
            .await;
            for caller in ["food", "other"] {
                let visible = bound && caller == "food";
                for path in [
                    format!("allocations/{allocation_hex}"),
                    format!("intents/{intent_hex}"),
                    format!("chain?decision_hash={decision}"),
                    format!("chain/{decision}?domain_id={caller}"),
                ] {
                    let req = test::TestRequest::get()
                        .uri(&format!("/v1/receipts/{path}"))
                        .to_request();
                    req.extensions_mut()
                        .insert(receipt_claims(caller, &["settlements:read"]));
                    let resp = test::call_service(&app, req).await;
                    if visible {
                        assert_eq!(resp.status(), StatusCode::OK, "{path}");
                        let body: serde_json::Value = test::read_body_json(resp).await;
                        assert_eq!(body["decisionHash"], decision);
                    } else {
                        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "{path}");
                    }
                }
                for path in ["allocations", "intents"] {
                    for query in [String::new(), format!("?decision_hash={decision}")] {
                        let req = test::TestRequest::get()
                            .uri(&format!("/v1/receipts/{path}{query}"))
                            .to_request();
                        req.extensions_mut()
                            .insert(receipt_claims(caller, &["settlements:read"]));
                        let resp = test::call_service(&app, req).await;
                        assert_eq!(resp.status(), StatusCode::OK);
                        let rows: Vec<serde_json::Value> = test::read_body_json(resp).await;
                        assert_eq!(rows.len(), if visible { 1 } else { 0 });
                        if visible {
                            assert_eq!(rows[0]["decisionHash"], decision);
                        }
                    }
                }
            }
            if bound {
                let req = test::TestRequest::get()
                    .uri(&format!("/v1/receipts/chain/{decision}?domain_id=other"))
                    .to_request();
                req.extensions_mut()
                    .insert(receipt_claims("food", &["settlements:read"]));
                let chain: ReceiptChainResponse = test::call_and_read_body_json(&app, req).await;
                assert_eq!(chain.governance.expect("parent").domain_id, "coop:food");
                assert_eq!(chain.journal_entries.len(), 1);
                assert_eq!(chain.journal_entries[0].decision_hash, decision);

                let req = test::TestRequest::get()
                    .uri(&format!("/v1/receipts/chain/{decision}"))
                    .to_request();
                req.extensions_mut()
                    .insert(receipt_claims("food", &["ledger:read"]));
                let resp = test::call_service(&app, req).await;
                assert_eq!(resp.status(), StatusCode::FORBIDDEN);
            }
        }
    }

    #[actix_web::test]
    async fn list_intents_requires_settlements_read_scope() {
        let db = sled::Config::new().temporary(true).open().expect("temp db");
        let receipt_store = Arc::new(ReceiptStore::new(db));
        let decision_hash = put_governance_receipt(&receipt_store, "proposal-a", "coop-a");
        receipt_store
            .put_intent(&SettlementIntent::new(
                "receipt-a",
                decision_hash,
                "treasury-a",
                "member-a",
                10,
                "HOURS",
            ))
            .expect("intent");

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(receipt_store))
                .service(web::scope("/v1/receipts").service(list_intents)),
        )
        .await;

        let req = test::TestRequest::get()
            .uri("/v1/receipts/intents")
            .to_request();
        req.extensions_mut()
            .insert(receipt_claims("coop-a", &["profile:read"]));

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::FORBIDDEN);
    }

    #[actix_web::test]
    async fn list_intents_returns_only_callers_cooperative() {
        let db = sled::Config::new().temporary(true).open().expect("temp db");
        let receipt_store = Arc::new(ReceiptStore::new(db));

        let coop_a_hash = put_governance_receipt(&receipt_store, "proposal-a", "coop-a");
        receipt_store
            .put_intent(&SettlementIntent::new(
                "receipt-a",
                coop_a_hash,
                "treasury-a",
                "member-a",
                10,
                "HOURS",
            ))
            .expect("coop-a intent");

        let coop_b_hash = put_governance_receipt(&receipt_store, "proposal-b", "coop-b");
        receipt_store
            .put_intent(&SettlementIntent::new(
                "receipt-b",
                coop_b_hash,
                "treasury-b",
                "member-b",
                20,
                "HOURS",
            ))
            .expect("coop-b intent");

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(receipt_store))
                .service(web::scope("/v1/receipts").service(list_intents)),
        )
        .await;

        let req = test::TestRequest::get()
            .uri("/v1/receipts/intents")
            .to_request();
        req.extensions_mut()
            .insert(receipt_claims("coop-a", &["settlements:read"]));

        let resp: Vec<SettlementIntentResponse> = test::call_and_read_body_json(&app, req).await;
        assert_eq!(resp.len(), 1);
        assert_eq!(resp[0].from, "treasury-a");
        assert_eq!(resp[0].to, "member-a");
        assert_eq!(resp[0].amount, 10);
    }

    #[actix_web::test]
    async fn get_intent_hides_foreign_receipt_like_a_missing_hash() {
        let db = sled::Config::new().temporary(true).open().expect("temp db");
        let receipt_store = Arc::new(ReceiptStore::new(db));
        let decision_hash = put_governance_receipt(&receipt_store, "proposal-b", "coop-b");
        let intent_hash = receipt_store
            .put_intent(&SettlementIntent::new(
                "receipt-b",
                decision_hash,
                "treasury-b",
                "member-b",
                20,
                "HOURS",
            ))
            .expect("coop-b intent");

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(receipt_store))
                .service(web::scope("/v1/receipts").service(get_intent)),
        )
        .await;

        let foreign_req = test::TestRequest::get()
            .uri(&format!(
                "/v1/receipts/intents/{}",
                hex::encode(intent_hash)
            ))
            .to_request();
        foreign_req
            .extensions_mut()
            .insert(receipt_claims("coop-a", &["settlements:read"]));
        let foreign_resp = test::call_service(&app, foreign_req).await;
        let foreign_status = foreign_resp.status();
        let foreign_body = test::read_body(foreign_resp).await;

        let missing_req = test::TestRequest::get()
            .uri(&format!("/v1/receipts/intents/{}", "00".repeat(32)))
            .to_request();
        missing_req
            .extensions_mut()
            .insert(receipt_claims("coop-a", &["settlements:read"]));
        let missing_resp = test::call_service(&app, missing_req).await;
        let missing_status = missing_resp.status();
        let missing_body = test::read_body(missing_resp).await;

        assert_eq!(foreign_status, actix_web::http::StatusCode::NOT_FOUND);
        assert_eq!(foreign_status, missing_status);
        assert_eq!(foreign_body, missing_body);
    }

    #[actix_web::test]
    async fn partial_execution_chain_is_not_complete() {
        let db = sled::Config::new()
            .temporary(true)
            .open()
            .expect("temp receipt db");
        let receipt_store = Arc::new(ReceiptStore::new(db));
        let execution_store: Arc<dyn Store> =
            Arc::new(SledStore::temporary().expect("temp exec db"));

        let decision_hash = receipt_store
            .put_test_governance_receipt("prop-partial")
            .expect("governance");

        let intent = SettlementIntent::new("r1", decision_hash, "a", "b", 10, "HOURS");
        let allocation = AllocationReceipt::new(decision_hash, ScopeLevel::Org).add_intent(intent);
        receipt_store
            .put_allocation_with_intents(&allocation)
            .expect("allocation");

        let mut record =
            ExecutionRecord::new_pending(hex::encode(decision_hash), "prop-partial", "r1", vec![]);
        record.mark_confirmed(vec!["ledger-1".to_string()], vec![]);
        record.truth_summary = Some(ExecutionTruthSummary {
            total_effects: 1,
            executed_effects: 0,
            not_executed_effects: 1,
            hard_failed_effects: 0,
            execution_complete: false,
        });
        execution_store
            .put(
                format!("exec:{}", hex::encode(decision_hash)).as_bytes(),
                &serde_json::to_vec(&record).expect("serialize record"),
            )
            .expect("put execution");

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(receipt_store.clone()))
                .app_data(web::Data::new(execution_store.clone()))
                .service(web::scope("/v1/receipts").service(get_full_chain)),
        )
        .await;

        let uri = format!("/v1/receipts/chain/{}", hex::encode(decision_hash));
        let req = test::TestRequest::get().uri(&uri).to_request();
        req.extensions_mut()
            .insert(receipt_claims("test-domain", &["settlements:read"]));
        let resp: ReceiptChainResponse = test::call_and_read_body_json(&app, req).await;

        assert!(resp.structural_complete);
        assert!(!resp.execution_complete);
        assert!(!resp.chain_complete);
        assert_eq!(resp.execution.not_executed_effects, 1);
    }

    #[actix_web::test]
    async fn full_execution_chain_is_complete() {
        let db = sled::Config::new()
            .temporary(true)
            .open()
            .expect("temp receipt db");
        let receipt_store = Arc::new(ReceiptStore::new(db));
        let execution_store: Arc<dyn Store> =
            Arc::new(SledStore::temporary().expect("temp exec db"));

        let decision_hash = receipt_store
            .put_test_governance_receipt("prop-full")
            .expect("governance");

        let intent = SettlementIntent::new("r2", decision_hash, "a", "b", 10, "HOURS");
        let allocation = AllocationReceipt::new(decision_hash, ScopeLevel::Org).add_intent(intent);
        receipt_store
            .put_allocation_with_intents(&allocation)
            .expect("allocation");

        let mut record =
            ExecutionRecord::new_pending(hex::encode(decision_hash), "prop-full", "r2", vec![]);
        record.mark_confirmed(vec!["ledger-1".to_string()], vec![]);
        record.truth_summary = Some(ExecutionTruthSummary {
            total_effects: 1,
            executed_effects: 1,
            not_executed_effects: 0,
            hard_failed_effects: 0,
            execution_complete: true,
        });
        execution_store
            .put(
                format!("exec:{}", hex::encode(decision_hash)).as_bytes(),
                &serde_json::to_vec(&record).expect("serialize record"),
            )
            .expect("put execution");

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(receipt_store.clone()))
                .app_data(web::Data::new(execution_store.clone()))
                .service(web::scope("/v1/receipts").service(get_full_chain)),
        )
        .await;

        let uri = format!("/v1/receipts/chain/{}", hex::encode(decision_hash));
        let req = test::TestRequest::get().uri(&uri).to_request();
        req.extensions_mut()
            .insert(receipt_claims("test-domain", &["settlements:read"]));
        let resp: ReceiptChainResponse = test::call_and_read_body_json(&app, req).await;

        assert!(resp.structural_complete);
        assert!(resp.execution_complete);
        assert!(resp.chain_complete);
        assert_eq!(resp.execution.executed_effects, 1);
    }

    // --- domain_id query param tests (forced-accept read path) ---

    /// Helper: build a minimal actix App with the given stores and optional LedgerManager.
    async fn build_chain_app(
        receipt_store: Arc<ReceiptStore>,
        execution_store: Arc<dyn Store>,
        ledger_mgr: Option<Arc<LedgerManager>>,
    ) -> impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    > {
        let mut app = App::new()
            .app_data(web::Data::new(receipt_store))
            .app_data(web::Data::new(execution_store))
            .service(web::scope("/v1/receipts").service(get_full_chain));

        if let Some(mgr) = ledger_mgr {
            app = app.app_data(web::Data::new(mgr));
        }

        test::init_service(app).await
    }

    /// Forced-accept chain without domain evidence fails closed.
    /// governance is None (no stored receipt), no domain_id query param.
    #[actix_web::test]
    async fn forced_accept_without_domain_id_hint_is_hidden() {
        let db = sled::Config::new().temporary(true).open().expect("temp db");
        let receipt_store = Arc::new(ReceiptStore::new(db));
        let execution_store: Arc<dyn Store> =
            Arc::new(SledStore::temporary().expect("temp exec db"));

        // Use a well-formed 32-byte hash for a forced-accept with no stored receipt.
        let decision_hash_hex = "a1".repeat(32);
        let decision_hash_bytes = hex::decode(&decision_hash_hex).expect("valid hex");
        let mut hash_arr = [0u8; 32];
        hash_arr.copy_from_slice(&decision_hash_bytes);

        // Register a LedgerManager with an entry in "test-domain" carrying this hash.
        let mgr = Arc::new(LedgerManager::new());
        {
            use icn_identity::KeyPair;
            use icn_ledger::entry::JournalEntryBuilder;
            let ledger_arc = mgr
                .get_ledger(&"test-domain".to_string())
                .await
                .expect("get ledger");
            let author = KeyPair::generate().expect("keypair").did().clone();
            let entry = JournalEntryBuilder::new(author.clone())
                .debit(author.clone(), "credits".to_string(), 10)
                .credit(
                    KeyPair::generate().expect("keypair").did().clone(),
                    "credits".to_string(),
                    10,
                )
                .with_governance_provenance(
                    "gov:test-domain:forced-001:receipt",
                    &decision_hash_hex,
                )
                .build()
                .expect("entry");
            ledger_arc
                .write()
                .await
                .append_entry(entry)
                .await
                .expect("append");
        }

        // No ?domain_id= query param supplied.
        let app = build_chain_app(receipt_store, execution_store, Some(mgr)).await;
        let uri = format!("/v1/receipts/chain/{decision_hash_hex}");
        let req = test::TestRequest::get().uri(&uri).to_request();
        req.extensions_mut()
            .insert(receipt_claims("test-domain", &["settlements:read"]));
        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::NOT_FOUND);
    }

    /// Forced-accept chain with correct domain_id hint: journal_entries populated.
    /// governance is None, but ?domain_id=test-domain resolves the ledger.
    #[actix_web::test]
    async fn forced_accept_with_domain_id_hint_finds_journal_entries() {
        let db = sled::Config::new().temporary(true).open().expect("temp db");
        let receipt_store = Arc::new(ReceiptStore::new(db));
        let execution_store: Arc<dyn Store> =
            Arc::new(SledStore::temporary().expect("temp exec db"));

        let decision_hash_hex = "b2".repeat(32);
        let mgr = Arc::new(LedgerManager::new());
        {
            use icn_identity::KeyPair;
            use icn_ledger::entry::JournalEntryBuilder;
            let ledger_arc = mgr
                .get_ledger(&"test-domain".to_string())
                .await
                .expect("get ledger");
            let author = KeyPair::generate().expect("keypair").did().clone();
            let entry = JournalEntryBuilder::new(author.clone())
                .debit(author.clone(), "credits".to_string(), 5)
                .credit(
                    KeyPair::generate().expect("keypair").did().clone(),
                    "credits".to_string(),
                    5,
                )
                .with_governance_provenance(
                    "gov:test-domain:forced-002:receipt",
                    &decision_hash_hex,
                )
                .build()
                .expect("entry");
            ledger_arc
                .write()
                .await
                .append_entry(entry)
                .await
                .expect("append");
        }

        let app = build_chain_app(receipt_store, execution_store, Some(mgr)).await;
        // Provide the correct domain_id hint.
        let uri = format!("/v1/receipts/chain/{decision_hash_hex}?domain_id=test-domain");
        let req = test::TestRequest::get().uri(&uri).to_request();
        req.extensions_mut()
            .insert(receipt_claims("test-domain", &["settlements:read"]));
        let resp: ReceiptChainResponse = test::call_and_read_body_json(&app, req).await;

        assert!(
            resp.governance.is_none(),
            "domain_id hint must not invent a governance receipt"
        );
        assert_eq!(
            resp.journal_entries.len(),
            1,
            "correct domain_id hint must surface the journal entry"
        );
        assert_eq!(resp.journal_entries[0].decision_hash, decision_hash_hex);
    }

    /// Forced-accept ownership evidence remains visible after the first ledger page.
    #[actix_web::test]
    async fn forced_accept_with_matching_entry_after_first_page_is_visible() {
        let db = sled::Config::new().temporary(true).open().expect("temp db");
        let receipt_store = Arc::new(ReceiptStore::new(db));
        let execution_store: Arc<dyn Store> =
            Arc::new(SledStore::temporary().expect("temp exec db"));

        let decision_hash_hex = "d4".repeat(32);
        let unrelated_hash_hex = "ef".repeat(32);
        let mgr = Arc::new(LedgerManager::new());
        {
            use icn_identity::KeyPair;
            use icn_ledger::entry::JournalEntryBuilder;
            let ledger_arc = mgr
                .get_ledger(&"test-domain".to_string())
                .await
                .expect("get ledger");
            let author = KeyPair::generate().expect("keypair").did().clone();
            let counterparty = KeyPair::generate().expect("keypair").did().clone();
            let mut ledger = ledger_arc.write().await;

            for index in 0..100 {
                let mut entry = JournalEntryBuilder::new(author.clone())
                    .debit(author.clone(), "credits".to_string(), 1)
                    .credit(counterparty.clone(), "credits".to_string(), 1)
                    .with_governance_provenance(
                        format!("gov:test-domain:filler-{index:03}:receipt"),
                        &unrelated_hash_hex,
                    )
                    .build()
                    .expect("filler entry");
                entry.timestamp = index;
                entry.compute_hash().expect("rehash filler entry");
                ledger.append_entry(entry).await.expect("append filler");
            }

            let mut matching_entry = JournalEntryBuilder::new(author.clone())
                .debit(author, "credits".to_string(), 5)
                .credit(counterparty, "credits".to_string(), 5)
                .with_governance_provenance(
                    "gov:test-domain:forced-page-two:receipt",
                    &decision_hash_hex,
                )
                .build()
                .expect("matching entry");
            matching_entry.timestamp = 100;
            matching_entry
                .compute_hash()
                .expect("rehash matching entry");
            ledger
                .append_entry(matching_entry)
                .await
                .expect("append matching entry");
        }

        let app = build_chain_app(receipt_store, execution_store, Some(mgr)).await;
        let uri = format!("/v1/receipts/chain/{decision_hash_hex}?domain_id=test-domain");
        let req = test::TestRequest::get().uri(&uri).to_request();
        req.extensions_mut()
            .insert(receipt_claims("test-domain", &["settlements:read"]));
        let resp = test::call_service(&app, req).await;

        assert_eq!(resp.status(), actix_web::http::StatusCode::OK);
        let body: ReceiptChainResponse = test::read_body_json(resp).await;
        assert_eq!(body.journal_entries.len(), 1);
        assert_eq!(body.journal_entries[0].decision_hash, decision_hash_hex);
    }

    /// Forced-accept chain with a wrong domain_id hint fails closed.
    /// No match should be returned for an unrelated domain.
    #[actix_web::test]
    async fn wrong_domain_id_hint_is_hidden() {
        let db = sled::Config::new().temporary(true).open().expect("temp db");
        let receipt_store = Arc::new(ReceiptStore::new(db));
        let execution_store: Arc<dyn Store> =
            Arc::new(SledStore::temporary().expect("temp exec db"));

        let decision_hash_hex = "c3".repeat(32);
        let mgr = Arc::new(LedgerManager::new());
        {
            use icn_identity::KeyPair;
            use icn_ledger::entry::JournalEntryBuilder;
            let ledger_arc = mgr
                .get_ledger(&"correct-domain".to_string())
                .await
                .expect("get ledger");
            let author = KeyPair::generate().expect("keypair").did().clone();
            let entry = JournalEntryBuilder::new(author.clone())
                .debit(author.clone(), "credits".to_string(), 3)
                .credit(
                    KeyPair::generate().expect("keypair").did().clone(),
                    "credits".to_string(),
                    3,
                )
                .with_governance_provenance(
                    "gov:correct-domain:forced-003:receipt",
                    &decision_hash_hex,
                )
                .build()
                .expect("entry");
            ledger_arc
                .write()
                .await
                .append_entry(entry)
                .await
                .expect("append");
        }

        // Provide the WRONG domain_id hint — entry lives in "correct-domain".
        let app = build_chain_app(receipt_store, execution_store, Some(mgr)).await;
        let uri = format!("/v1/receipts/chain/{decision_hash_hex}?domain_id=wrong-domain");
        let req = test::TestRequest::get().uri(&uri).to_request();
        req.extensions_mut()
            .insert(receipt_claims("wrong-domain", &["settlements:read"]));
        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::NOT_FOUND);
    }
}
