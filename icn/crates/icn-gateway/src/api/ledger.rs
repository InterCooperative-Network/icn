//! Ledger API endpoints

use actix_web::{get, post, web, HttpRequest, HttpResponse};
use std::sync::Arc;
use tracing::info;

use crate::api::budgets::BudgetStore;
use crate::api::receipts::coop_owns_decision;
use crate::error::{GatewayError, Result};
use crate::ledger_mgr::LedgerManager;
use crate::middleware::{get_claims, require_coop_access, require_scope};
use crate::models::{
    AccountDeltaResponse, AccountStateResponse, CreateCrossTransferRequest,
    CrossTransferQuoteRequest, PaginationInfo, RecordTransferRequest, TransactionHistoryEntry,
};
use crate::rate_limit::VelocityLimiter;
use crate::trust_mgr::TrustManager;
use crate::validation;
use icn_ledger::types::ProvenanceRef;
use icn_obs::metrics::gateway;

/// GET /ledger/:coop_id/position/:did - Get account position
#[get("/{coop_id}/position/{did}")]
pub async fn get_position(
    req: HttpRequest,
    ledger_mgr: web::Data<Arc<LedgerManager>>,
    path: web::Path<(String, String)>,
) -> Result<HttpResponse> {
    // Check authorization
    require_scope(&req, "ledger:read")?;

    let (coop_id, did_str) = path.into_inner();
    require_coop_access(&req, &coop_id)?; // CRITICAL: Prevent cross-coop privacy leaks

    let did = did_str
        .parse()
        .map_err(|e| crate::error::GatewayError::BadRequest(format!("Invalid DID: {e}")))?;

    let balances = ledger_mgr.get_all_positions(&coop_id, &did).await?;

    // Track balance query
    gateway::balance_queries_inc();

    // TODO: Retrieve actual obligation ceilings from CreditPolicy when available
    // For now, return None to maintain backward compatibility
    let response = AccountStateResponse {
        did: did_str,
        positions: balances,
        credit_limits: None,
    };

    Ok(HttpResponse::Ok().json(response))
}

/// POST /ledger/:coop_id/settle - Record a settlement (transfer of obligations)
#[post("/{coop_id}/settle")]
pub async fn create_settlement(
    http_req: HttpRequest,
    ledger_mgr: web::Data<Arc<LedgerManager>>,
    budget_store: web::Data<BudgetStore>,
    velocity_limiter: web::Data<VelocityLimiter>,
    trust_mgr: web::Data<Arc<TrustManager>>,
    notification_service: web::Data<Arc<crate::notifications::NotificationService>>,
    event_broadcaster: web::Data<Arc<crate::events::EventBroadcaster>>,
    coop_id: web::Path<String>,
    req: web::Json<RecordTransferRequest>,
) -> Result<HttpResponse> {
    // Check authorization
    require_scope(&http_req, "ledger:write")?;
    require_coop_access(&http_req, &coop_id)?; // CRITICAL: Prevent cross-coop payment creation

    // CRITICAL: Verify authenticated DID matches payment sender
    // Prevents users from creating payments from other accounts
    let claims = get_claims(&http_req).ok_or_else(|| {
        crate::error::GatewayError::AuthenticationFailed("No claims found".to_string())
    })?;

    if claims.sub != req.from {
        return Err(crate::error::GatewayError::AuthorizationFailed(
            format!("Cannot create payments from other accounts (authenticated as {}, attempted to send from {})",
                claims.sub, req.from)
        ));
    }

    let from = req
        .from
        .parse()
        .map_err(|e| crate::error::GatewayError::BadRequest(format!("Invalid from DID: {e}")))?;

    let to = req
        .to
        .parse()
        .map_err(|e| crate::error::GatewayError::BadRequest(format!("Invalid to DID: {e}")))?;

    // Prevent self-payments (spam/bloat prevention)
    if from == to {
        return Err(crate::error::GatewayError::BadRequest(
            "Self-payments not allowed (sender and recipient cannot be the same)".to_string(),
        ));
    }

    // Validate input fields
    validation::validate_payment_amount(req.amount)?;
    validation::validate_unit(&req.unit)?;
    validation::validate_memo(&req.memo)?;

    // Check budget limits before creating payment
    let can_spend = budget_store
        .check_spending(&req.from, req.amount)
        .map_err(|e| GatewayError::InternalError(e.to_string()))?;
    if !can_spend {
        return Err(crate::error::GatewayError::BadRequest(
            "Payment exceeds budget limit".to_string(),
        ));
    }

    // Check transaction velocity limit (Issue #164)
    // Look up trust score from trust graph for rate limiting
    let trust_score = trust_mgr.compute_trust_score_for_velocity(&from).await;
    velocity_limiter.check_and_record(&req.from, trust_score)?;

    // INV-1: Extract the JWT signature segment from the Authorization header.
    // The third JWT segment is HMAC-SHA256("{header}.{payload}", jwt_secret) —
    // a node-verifiable fingerprint that ties this journal entry to the specific
    // auth token that authorized the action.
    //
    // We always pass Some(...) from the HTTP path so that create_settlement can
    // distinguish "HTTP request with usable proof" from "true system-executed path".
    // When the header is absent or unparseable, we store "http-auth-missing" rather
    // than "system-executed", preserving the semantic distinction for auditors.
    let auth_proof = http_req
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .and_then(|token| token.splitn(3, '.').nth(2))
        .map(|sig| format!("jwt-sig:{sig}"))
        .unwrap_or_else(|| "http-auth-missing".to_string());

    let hash = ledger_mgr
        .create_settlement(
            &coop_id,
            &from,
            &to,
            req.amount,
            req.unit.clone(),
            Some(auth_proof),
        )
        .await?;

    // Record spending in budget tracker
    let notified_budgets = budget_store
        .record_spending(&req.from, req.amount)
        .map_err(|e| GatewayError::InternalError(e.to_string()))?;
    if !notified_budgets.is_empty() {
        info!(
            budgets = ?notified_budgets,
            "Budget threshold notifications triggered"
        );
    }

    // Track settlement creation metrics
    gateway::payments_created_inc();
    gateway::payment_amount_record(&req.unit, req.amount);

    // Broadcast TransactionCompleted event to both sender and recipient
    let from_did_str = req.from.clone();
    let to_did_str = req.to.clone();
    let amount_val = req.amount;
    let currency_val = req.unit.clone();
    let hash_val = hash.clone();
    let coop_id_val = coop_id.to_string();
    let broadcaster = event_broadcaster.into_inner();

    tokio::spawn(async move {
        use crate::events::GatewayEvent;

        let event = GatewayEvent::TransactionCompleted {
            coop_id: coop_id_val.clone(),
            hash: hash_val,
            from: from_did_str.clone(),
            to: to_did_str.clone(),
            amount: amount_val,
            currency: currency_val,
        };

        // Send to cooperative channel (all members can see)
        broadcaster.broadcast(&coop_id_val, event.clone()).await;

        // Also send to personal channels for sender and recipient
        broadcaster.broadcast(&from_did_str, event.clone()).await;
        broadcaster.broadcast(&to_did_str, event).await;
    });

    // Send push notifications (async, don't block response)
    let notif_service = notification_service.into_inner();
    let from_str = req.from.clone();
    let to_str = req.to.clone();
    let amount = req.amount;
    let hash_str = hash.clone();
    let coop_str = coop_id.to_string();
    tokio::spawn(async move {
        use crate::events::GatewayEvent;
        use crate::notification_listener::handle_event_for_notifications;

        let event = GatewayEvent::SettlementCreated {
            coop_id: coop_str,
            hash: hash_str,
            from: from_str,
            to: to_str,
            amount,
            unit: "hours".to_string(),
        };

        handle_event_for_notifications(&event, &notif_service).await;
    });

    Ok(HttpResponse::Created().json(serde_json::json!({
        "hash": hash,
        "from": req.from,
        "to": req.to,
        "amount": req.amount,
        "unit": req.unit,
    })))
}

/// GET /ledger/:coop_id/history?did=...&cursor=...&limit=100 - Get transaction history
///
/// Supports both cursor-based and offset-based pagination:
/// - Cursor-based (preferred): Use `cursor` parameter for efficient large dataset navigation
/// - Offset-based (legacy): Use `offset` parameter for backward compatibility
///
/// Query parameters:
/// - `did`: Filter transactions involving this DID
/// - `cursor`: Cursor for next page (from previous response)
/// - `limit`: Maximum number of transactions to return (default: 20, max: 100)
/// - `offset`: Offset for legacy pagination (ignored if cursor provided)
#[get("/{coop_id}/history")]
pub async fn get_history(
    req: HttpRequest,
    ledger_mgr: web::Data<Arc<LedgerManager>>,
    coop_id: web::Path<String>,
    query: web::Query<std::collections::HashMap<String, String>>,
) -> Result<HttpResponse> {
    use crate::models::{PaginationInfo, TransactionHistoryResponse};
    use crate::pagination::{Cursor, DEFAULT_PAGE_SIZE, MAX_PAGE_SIZE};

    // Check authorization
    require_scope(&req, "ledger:read")?;
    require_coop_access(&req, &coop_id)?; // CRITICAL: Prevent cross-coop privacy leaks

    let filter_did = if let Some(did_str) = query.get("did") {
        Some(
            did_str
                .parse()
                .map_err(|e| crate::error::GatewayError::BadRequest(format!("Invalid DID: {e}")))?,
        )
    } else {
        None
    };

    // Parse pagination parameters
    let cursor = query.get("cursor").cloned();
    let limit: usize = query
        .get("limit")
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_PAGE_SIZE)
        .clamp(1, MAX_PAGE_SIZE);

    // Decode cursor to get timestamp and hash for continuation
    let decoded_cursor = cursor.as_ref().and_then(|c| Cursor::decode(c));
    // Convert Cursor to the format expected by ledger: (timestamp, optional_hash)
    let cursor_tuple = decoded_cursor.as_ref().map(|c| {
        // Cursor stores timestamp in milliseconds, convert to seconds
        let ts = c.ts / 1000;
        let hash = if c.id.is_empty() {
            None
        } else {
            Some(c.id.clone())
        };
        (ts, hash)
    });

    // For legacy offset-based pagination, we still need to support it
    let offset: usize = query
        .get("offset")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    // Validate pagination parameters
    let validated_limit = validation::validate_history_limit(limit)?;

    // Track history query
    gateway::history_queries_inc();

    // Track whether we're using cursor-based pagination (for offset field)
    let using_cursor = cursor_tuple.is_some();

    // Use memory-efficient paginated query
    // This streams entries and stops after collecting enough, never loading all into memory
    let (entries, next_cursor_tuple) = if cursor_tuple.is_some() || filter_did.is_some() {
        // Use the new streaming pagination for cursor-based or filtered queries
        ledger_mgr
            .get_history_paginated(&coop_id, filter_did.as_ref(), cursor_tuple, validated_limit)
            .await?
    } else {
        // For simple offset-based queries without filters, use the offset method
        let offset = validation::validate_history_offset(offset)?;
        let entries = ledger_mgr
            .get_history(&coop_id, filter_did.as_ref(), offset, validated_limit + 1)
            .await?;
        let has_more = entries.len() > validated_limit;
        let entries: Vec<_> = entries.into_iter().take(validated_limit).collect();
        let next = if has_more {
            entries.last().map(|e| {
                let hash = e.id.as_ref().map(|h| h.to_hex()).unwrap_or_default();
                (e.timestamp, hash)
            })
        } else {
            None
        };
        (entries, next)
    };

    // Convert to response format
    let history: Vec<TransactionHistoryEntry> = entries
        .into_iter()
        .map(|entry| {
            let accounts: Vec<AccountDeltaResponse> = entry
                .accounts
                .iter()
                .map(|delta| AccountDeltaResponse {
                    account_id: delta.account_id.to_string(),
                    unit: delta.currency.clone(),
                    debit: delta.debit,
                    credit: delta.credit,
                })
                .collect();

            let (decision_receipt_id, decision_hash) = match &entry.provenance {
                ProvenanceRef::Governance {
                    receipt_id,
                    decision_hash: dh,
                } => (Some(receipt_id.clone()), Some(dh.clone())),
                _ => (None, None),
            };

            TransactionHistoryEntry {
                id: entry.id.map(|h| h.to_hex()).unwrap_or_default(),
                timestamp: entry.timestamp,
                author: entry.author.to_string(),
                accounts,
                decision_receipt_id,
                decision_hash,
            }
        })
        .collect();

    // Build pagination info
    let has_more = next_cursor_tuple.is_some();
    let next_cursor = next_cursor_tuple.map(|(ts, hash)| Cursor::from_seconds(ts, &hash).encode());

    let count = history.len();
    let pagination = PaginationInfo {
        total: None, // Total not efficiently available for filtered queries
        next_cursor,
        prev_cursor: None, // Prev cursor requires storing state, not supported
        count,
        has_more,
        offset: if using_cursor { None } else { Some(offset) },
        limit: validated_limit,
    };

    let response = TransactionHistoryResponse {
        transactions: history,
        pagination,
    };

    Ok(HttpResponse::Ok().json(response))
}

/// GET /ledger/:coop_id/entries/by-decision - Get ledger entries by decision hash
///
/// Queries ledger entries that were authorized by a specific governance decision.
/// This enables tracing the economic effects of governance decisions.
///
/// The shared kernel ledger holds every cooperative's governed entries, so it is
/// read only when the decision's governance receipt belongs to `coop_id`.
/// Otherwise only the cooperative's own ledger is searched, and a decision owned
/// by someone else gives the same answer as one that does not exist.
///
/// Query parameters:
/// - `decision_hash`: The canonical decision hash (hex-encoded)
/// - `limit`: Maximum number of entries to return (default: 20, max: 100)
#[get("/{coop_id}/entries/by-decision")]
pub async fn get_entries_by_decision(
    req: HttpRequest,
    ledger_mgr: web::Data<Arc<LedgerManager>>,
    ledger_service: Option<web::Data<Option<Arc<icn_api::LedgerService>>>>,
    coop_id: web::Path<String>,
    query: web::Query<std::collections::HashMap<String, String>>,
) -> Result<HttpResponse> {
    use crate::models::TransactionHistoryResponse;
    use crate::pagination::{DEFAULT_PAGE_SIZE, MAX_PAGE_SIZE};

    // Check authorization
    require_scope(&req, "ledger:read")?;
    require_coop_access(&req, &coop_id)?;

    // Get decision hash from query
    let decision_hash = query.get("decision_hash").ok_or_else(|| {
        GatewayError::BadRequest("decision_hash query parameter required".to_string())
    })?;

    // Validate hex format
    if decision_hash.len() != 64 {
        return Err(GatewayError::BadRequest(
            "decision_hash must be 64 hex characters (32 bytes)".to_string(),
        ));
    }
    let mut hash = [0u8; 32];
    hex::decode_to_slice(decision_hash, &mut hash)
        .map_err(|_| GatewayError::BadRequest("decision_hash must be valid hex".to_string()))?;
    // Entries are indexed by lowercase hex.
    let decision_hash = &hex::encode(hash);

    let limit: usize = query
        .get("limit")
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_PAGE_SIZE)
        .clamp(1, MAX_PAGE_SIZE);

    let shared_ledger = ledger_service
        .as_ref()
        .and_then(|service| service.get_ref().clone());
    let owned = coop_owns_decision(&req, &coop_id, &hash)
        .await
        .map_err(GatewayError::InternalError)?;
    if let Some(service) = shared_ledger.filter(|_| owned) {
        let page = service
            .get_entries_by_decision(decision_hash, limit)
            .await
            .map_err(|e| GatewayError::InternalError(e.to_string()))?;
        let filtered = page
            .entries
            .into_iter()
            .map(|entry| TransactionHistoryEntry {
                id: entry.id,
                timestamp: entry.timestamp,
                author: entry.author,
                accounts: entry
                    .accounts
                    .into_iter()
                    .map(|delta| AccountDeltaResponse {
                        account_id: delta.account_id,
                        unit: delta.unit,
                        debit: delta.debit,
                        credit: delta.credit,
                    })
                    .collect(),
                decision_receipt_id: entry.decision_receipt_id,
                decision_hash: entry.decision_hash,
            })
            .collect::<Vec<_>>();

        let count = filtered.len();
        let pagination = PaginationInfo {
            total: Some(count),
            next_cursor: None,
            prev_cursor: None,
            count,
            has_more: page.has_more,
            offset: None,
            limit,
        };

        let response = TransactionHistoryResponse {
            transactions: filtered,
            pagination,
        };

        return Ok(HttpResponse::Ok().json(response));
    }

    // Get all history entries (bounded scan for pilot)
    // TODO: Add index for decision_hash in ledger for efficient queries
    let entries = ledger_mgr.get_history(&coop_id, None, 0, 1000).await?;

    // Filter entries by decision_hash
    let matching_entries: Vec<_> = entries
        .into_iter()
        .filter(|entry| {
            matches!(
                &entry.provenance,
                ProvenanceRef::Governance { decision_hash: dh, .. } if dh == decision_hash
            )
        })
        .collect();
    let has_more = matching_entries.len() > limit;

    let filtered: Vec<TransactionHistoryEntry> = matching_entries
        .into_iter()
        .take(limit)
        .map(|entry| {
            let accounts: Vec<AccountDeltaResponse> = entry
                .accounts
                .iter()
                .map(|delta| AccountDeltaResponse {
                    account_id: delta.account_id.to_string(),
                    unit: delta.currency.clone(),
                    debit: delta.debit,
                    credit: delta.credit,
                })
                .collect();

            let (decision_receipt_id, decision_hash) = match &entry.provenance {
                ProvenanceRef::Governance {
                    receipt_id,
                    decision_hash: dh,
                } => (Some(receipt_id.clone()), Some(dh.clone())),
                _ => (None, None),
            };

            TransactionHistoryEntry {
                id: entry.id.map(|h| h.to_hex()).unwrap_or_default(),
                timestamp: entry.timestamp,
                author: entry.author.to_string(),
                accounts,
                decision_receipt_id,
                decision_hash,
            }
        })
        .collect();

    let count = filtered.len();
    let pagination = PaginationInfo {
        total: Some(count),
        next_cursor: None,
        prev_cursor: None,
        count,
        has_more,
        offset: None,
        limit,
    };

    let response = TransactionHistoryResponse {
        transactions: filtered,
        pagination,
    };

    Ok(HttpResponse::Ok().json(response))
}

/// POST /ledger/:coop_id/settle/convert - Record a cross-unit transfer
///
/// Records a transfer where the sender provides one unit and the recipient
/// receives another. Uses the exchange rate oracle for conversion.
#[post("/{coop_id}/settle/convert")]
pub async fn create_cross_settlement(
    http_req: HttpRequest,
    ledger_mgr: web::Data<Arc<LedgerManager>>,
    budget_store: web::Data<BudgetStore>,
    velocity_limiter: web::Data<VelocityLimiter>,
    trust_mgr: web::Data<Arc<TrustManager>>,
    coop_id: web::Path<String>,
    req: web::Json<CreateCrossTransferRequest>,
) -> Result<HttpResponse> {
    // Check authorization
    require_scope(&http_req, "ledger:write")?;
    require_coop_access(&http_req, &coop_id)?;

    // Verify authenticated DID matches payment sender
    let claims = get_claims(&http_req)
        .ok_or_else(|| GatewayError::AuthenticationFailed("No claims found".to_string()))?;

    if claims.sub != req.from {
        return Err(GatewayError::AuthorizationFailed(format!(
            "Cannot create payments from other accounts (authenticated as {}, attempted to send from {})",
            claims.sub, req.from
        )));
    }

    let from = req
        .from
        .parse()
        .map_err(|e| GatewayError::BadRequest(format!("Invalid from DID: {e}")))?;

    let to = req
        .to
        .parse()
        .map_err(|e| GatewayError::BadRequest(format!("Invalid to DID: {e}")))?;

    // Prevent self-payments
    if from == to {
        return Err(GatewayError::BadRequest(
            "Self-payments not allowed (sender and recipient cannot be the same)".to_string(),
        ));
    }

    // Validate cross-unit specific: units must differ
    if req.from_unit == req.to_unit {
        return Err(GatewayError::BadRequest(
            "For same-unit transfers, use /settle endpoint instead".to_string(),
        ));
    }

    // Validate input fields
    validation::validate_payment_amount(req.amount)?;
    validation::validate_unit(&req.from_unit)?;
    validation::validate_unit(&req.to_unit)?;
    validation::validate_memo(&req.memo)?;

    // Check budget limits
    let can_spend = budget_store
        .check_spending(&req.from, req.amount)
        .map_err(|e| GatewayError::InternalError(e.to_string()))?;
    if !can_spend {
        return Err(GatewayError::BadRequest(
            "Transfer exceeds budget limit".to_string(),
        ));
    }

    // Check transaction velocity limit
    let trust_score = trust_mgr.compute_trust_score_for_velocity(&from).await;
    velocity_limiter.check_and_record(&req.from, trust_score)?;

    // Execute the cross-unit transfer
    let response = ledger_mgr
        .create_cross_payment(
            &coop_id,
            &from,
            &to,
            req.amount,
            &req.from_unit,
            &req.to_unit,
            req.max_target_amount,
            req.memo.clone(),
        )
        .await?;

    // Record spending in budget tracker
    let notified_budgets = budget_store
        .record_spending(&req.from, req.amount)
        .map_err(|e| GatewayError::InternalError(e.to_string()))?;
    if !notified_budgets.is_empty() {
        info!(
            budgets = ?notified_budgets,
            "Budget threshold notifications triggered"
        );
    }

    // Track metrics
    gateway::payments_created_inc();
    gateway::payment_amount_record(&req.from_unit, req.amount);

    // Track FX-specific metrics
    gateway::fx_payments_total_inc(&req.from_unit, &req.to_unit);
    gateway::fx_payment_source_amount_record(&req.from_unit, req.amount);
    gateway::fx_payment_target_amount_record(&req.to_unit, response.net_target_amount);
    gateway::fx_payment_fee_amount_record(&req.to_unit, response.fee_amount);

    Ok(HttpResponse::Created().json(response))
}

/// POST /ledger/:coop_id/settle/convert/quote - Get a cross-unit transfer quote
///
/// Returns a preview of what a cross-unit transfer would look like without
/// actually executing it. Useful for showing users the expected conversion.
#[post("/{coop_id}/settle/convert/quote")]
pub async fn get_cross_settlement_quote(
    http_req: HttpRequest,
    ledger_mgr: web::Data<Arc<LedgerManager>>,
    coop_id: web::Path<String>,
    req: web::Json<CrossTransferQuoteRequest>,
) -> Result<HttpResponse> {
    // Check authorization
    require_scope(&http_req, "ledger:read")?;
    require_coop_access(&http_req, &coop_id)?;

    // Validate units must differ
    if req.from_unit == req.to_unit {
        return Err(GatewayError::BadRequest(
            "Quote requires different units".to_string(),
        ));
    }

    // Validate input fields
    validation::validate_payment_amount(req.amount)?;
    validation::validate_unit(&req.from_unit)?;
    validation::validate_unit(&req.to_unit)?;

    // Get the quote
    let quote = ledger_mgr
        .get_cross_payment_quote(&coop_id, req.amount, &req.from_unit, &req.to_unit)
        .await?;

    // Track FX quote metrics
    gateway::fx_quote_requests_inc(&req.from_unit, &req.to_unit);

    Ok(HttpResponse::Ok().json(quote))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::TokenClaims;
    use crate::events::EventBroadcaster;
    use crate::trust_mgr::TrustManager;
    use actix_web::{test, App, HttpMessage};
    use icn_identity::IdentityBundle;

    #[actix_web::test]
    async fn test_create_settlement_and_get_position() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        // Use temporary store for tests
        let store = Arc::new(crate::notifications::NotificationStore::new(
            sled::Config::new().temporary(true).open().unwrap(),
        ));
        let notification_service =
            Arc::new(crate::notifications::NotificationService::new(store, None));
        let event_broadcaster = Arc::new(EventBroadcaster::new());
        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .app_data(web::Data::new(notification_service.clone()))
                .app_data(web::Data::new(event_broadcaster.clone()))
                .service(
                    web::scope("/ledger")
                        .service(create_settlement)
                        .service(get_position),
                ),
        )
        .await;

        // Create payment with authorization
        let req_body = RecordTransferRequest {
            from: alice.did().to_string(),
            to: bob.did().to_string(),
            amount: 10,
            unit: "hours".to_string(),
            memo: None,
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:write".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims.clone());

        let resp = test::call_service(&app, req).await;
        assert!(resp.status().is_success());

        // Get Alice's balance with authorization
        let uri = format!("/ledger/test-coop/position/{}", alice.did());
        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:read".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::get().uri(&uri).to_request();
        req.extensions_mut().insert(claims);

        let resp: AccountStateResponse = test::call_and_read_body_json(&app, req).await;
        assert_eq!(resp.positions.get("hours"), Some(&10));
        assert_eq!(resp.credit_limits, None); // No credit limits configured in test
    }

    #[actix_web::test]
    async fn test_get_history() {
        use crate::models::TransactionHistoryResponse;

        let ledger_mgr = Arc::new(LedgerManager::new());
        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();

        // Create settlement directly
        ledger_mgr
            .create_settlement(
                &"test-coop".to_string(),
                alice.did(),
                bob.did(),
                10,
                "hours".to_string(),
                None,
            )
            .await
            .unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .service(web::scope("/ledger").service(get_history)),
        )
        .await;

        // Get history with authorization (uses default pagination)
        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:read".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::get()
            .uri("/ledger/test-coop/history")
            .to_request();
        req.extensions_mut().insert(claims.clone());

        let resp: TransactionHistoryResponse = test::call_and_read_body_json(&app, req).await;
        assert_eq!(resp.transactions.len(), 1);
        assert_eq!(resp.transactions[0].accounts.len(), 2); // Alice and Bob
        assert_eq!(resp.pagination.count, 1);
        assert!(!resp.pagination.has_more);

        // Get history filtered by Alice with authorization
        let uri = format!("/ledger/test-coop/history?did={}", alice.did());
        let req = test::TestRequest::get().uri(&uri).to_request();
        req.extensions_mut().insert(claims.clone());

        let resp: TransactionHistoryResponse = test::call_and_read_body_json(&app, req).await;
        assert_eq!(resp.transactions.len(), 1);

        // Test pagination parameters
        let uri = "/ledger/test-coop/history?offset=0&limit=10";
        let req = test::TestRequest::get().uri(uri).to_request();
        req.extensions_mut().insert(claims.clone());

        let resp: TransactionHistoryResponse = test::call_and_read_body_json(&app, req).await;
        assert_eq!(resp.transactions.len(), 1);
        assert_eq!(resp.pagination.limit, 10);

        // Test offset beyond available entries
        let uri = "/ledger/test-coop/history?offset=100&limit=10";
        let req = test::TestRequest::get().uri(uri).to_request();
        req.extensions_mut().insert(claims.clone());

        let resp: TransactionHistoryResponse = test::call_and_read_body_json(&app, req).await;
        assert_eq!(resp.transactions.len(), 0);

        // Test cursor-based pagination (get next_cursor from first request)
        let req = test::TestRequest::get()
            .uri("/ledger/test-coop/history")
            .to_request();
        req.extensions_mut().insert(claims.clone());

        let resp: TransactionHistoryResponse = test::call_and_read_body_json(&app, req).await;
        // With only 1 item, there should be no next_cursor
        assert!(resp.pagination.next_cursor.is_none());
    }

    #[actix_web::test]
    async fn test_get_entries_by_decision_prefers_shared_service_boundary() {
        use crate::models::TransactionHistoryResponse;
        use icn_ledger::{entry::JournalEntryBuilder, Ledger};

        let ledger_mgr = Arc::new(LedgerManager::new());
        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();
        let receipts = Arc::new(crate::receipt_store::ReceiptStore::new(
            sled::Config::new().temporary(true).open().unwrap(),
        ));
        let decision_hash = hex::encode(
            receipts
                .put_test_governance_receipt_for_domain("p", "test-coop")
                .unwrap(),
        );

        let service_store = Arc::new(icn_store::SledStore::temporary().unwrap());
        let mut service_ledger = Ledger::new(service_store).unwrap();
        let service_entry = JournalEntryBuilder::new(alice.did().clone())
            .debit(alice.did().clone(), "hours".to_string(), 10)
            .credit(bob.did().clone(), "hours".to_string(), 10)
            .with_governance_provenance("receipt-123", decision_hash.as_str())
            .build()
            .unwrap();
        service_ledger.append_entry(service_entry).await.unwrap();

        let ledger_service = Arc::new(icn_api::LedgerService::new(Arc::new(
            tokio::sync::RwLock::new(service_ledger),
        )));

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(Some(ledger_service)))
                .app_data(web::Data::new(receipts))
                .service(web::scope("/ledger").service(get_entries_by_decision)),
        )
        .await;

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:read".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let uri = format!(
            "/ledger/test-coop/entries/by-decision?decision_hash={}",
            decision_hash
        );
        let req = test::TestRequest::get().uri(&uri).to_request();
        req.extensions_mut().insert(claims);

        let resp: TransactionHistoryResponse = test::call_and_read_body_json(&app, req).await;
        assert_eq!(resp.transactions.len(), 1);
        assert_eq!(
            resp.transactions[0].decision_hash.as_deref(),
            Some(decision_hash.as_str())
        );
        assert_eq!(resp.pagination.count, 1);
    }

    /// The shared ledger holds every cooperative's governed entries, so naming
    /// your own cooperative in the path must not open another one's decision.
    #[actix_web::test]
    async fn shared_entries_by_decision_are_visible_only_to_the_owning_cooperative() {
        use crate::coop::CoopManager;
        use crate::receipt_store::ReceiptStore;
        use icn_coop::{CoopActor, CoopHandle, CoopStore, CoopType, Cooperative};
        use icn_ledger::{entry::JournalEntryBuilder, Ledger};

        let temp_db = || sled::Config::new().temporary(true).open().unwrap();
        let receipts = Arc::new(ReceiptStore::new(temp_db()));
        let flat = receipts
            .put_test_governance_receipt_for_domain("p-flat", "food")
            .unwrap();
        let prefixed = receipts
            .put_test_governance_receipt_for_domain("p-prefixed", "coop:food")
            .unwrap();
        let without_receipt = [7u8; 32];

        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();
        let mut ledger = Ledger::new(Arc::new(icn_store::SledStore::temporary().unwrap())).unwrap();
        // Distinct amounts: the entry ID does not cover the decision.
        for (amount, hash) in [(10, flat), (11, prefixed), (12, without_receipt)] {
            let entry = JournalEntryBuilder::new(alice.did().clone())
                .debit(alice.did().clone(), "hours".to_string(), amount)
                .credit(bob.did().clone(), "hours".to_string(), amount)
                .with_governance_provenance("receipt", hex::encode(hash))
                .build()
                .unwrap();
            ledger.append_entry(entry).await.unwrap();
        }
        let service = Arc::new(icn_api::LedgerService::new(Arc::new(
            tokio::sync::RwLock::new(ledger),
        )));

        let coops = CoopStore::new(Arc::new(temp_db()));
        coops
            .save_cooperative(&Cooperative::new_with_domain(
                "food".into(),
                "Food cooperative".into(),
                CoopType::Worker,
                "district".into(),
                3,
            ))
            .unwrap();
        let coops = CoopManager::with_handle(CoopHandle::new(CoopActor::spawn(coops, None)));

        // Food's own ledger holds an entry for a decision with no receipt.
        let own_ledgers = Arc::new(LedgerManager::new());
        let own_entry = JournalEntryBuilder::new(alice.did().clone())
            .debit(alice.did().clone(), "hours".to_string(), 13)
            .credit(bob.did().clone(), "hours".to_string(), 13)
            .with_governance_provenance("receipt", hex::encode(without_receipt))
            .build()
            .unwrap();
        let own = own_ledgers.get_ledger(&"food".to_string()).await.unwrap();
        own.write().await.append_entry(own_entry).await.unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(own_ledgers))
                .app_data(web::Data::new(Some(service)))
                .app_data(web::Data::new(receipts))
                .app_data(web::Data::new(Arc::new(coops)))
                .service(web::scope("/ledger").service(get_entries_by_decision)),
        )
        .await;

        let unknown = [9u8; 32];
        for (caller, hash, amount) in [
            ("other", flat, None),
            ("other", prefixed, None),
            ("other", without_receipt, None),
            ("food", flat, Some(10)),
            ("food", prefixed, Some(11)),
            ("food", without_receipt, Some(13)),
            // Not a valid cooperative ID, though it equals food's domain.
            ("coop:food", prefixed, None),
        ] {
            let mut bodies = Vec::new();
            for hash in [
                hex::encode(hash),
                hex::encode_upper(hash),
                hex::encode(unknown),
            ] {
                let req = test::TestRequest::get()
                    .uri(&format!(
                        "/ledger/{caller}/entries/by-decision?decision_hash={hash}"
                    ))
                    .to_request();
                req.extensions_mut().insert(TokenClaims {
                    entity_id: None,
                    entity_type: None,
                    sub: alice.did().to_string(),
                    iat: 1000000000,
                    coop_id: caller.to_string(),
                    scopes: vec!["ledger:read".to_string()],
                    exp: 9999999999,
                    jti: None,
                });
                let body: serde_json::Value = test::call_and_read_body_json(&app, req).await;
                bodies.push(body);
            }
            let case = format!("{caller} {}", hex::encode(hash));
            assert_eq!(bodies[0], bodies[1], "hash case must not matter: {case}");
            match amount {
                Some(amount) => {
                    let seen = bodies[0]["transactions"].as_array().unwrap();
                    assert_eq!(seen.len(), 1, "{case}");
                    assert!(
                        seen[0]["accounts"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|delta| delta["debit"] == amount),
                        "wrong entry: {case}"
                    );
                }
                None => assert_eq!(bodies[0], bodies[2], "hidden must look unknown: {case}"),
            }
        }
    }

    #[actix_web::test]
    async fn test_authorization_scope_check() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        // Use temporary store for tests
        let store = Arc::new(crate::notifications::NotificationStore::new(
            sled::Config::new().temporary(true).open().unwrap(),
        ));
        let notification_service =
            Arc::new(crate::notifications::NotificationService::new(store, None));
        let event_broadcaster = Arc::new(EventBroadcaster::new());
        let alice = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .app_data(web::Data::new(notification_service.clone()))
                .app_data(web::Data::new(event_broadcaster.clone()))
                .service(
                    web::scope("/ledger")
                        .service(create_settlement)
                        .service(get_position),
                ),
        )
        .await;

        // Try to create payment with only "ledger:read" scope (should fail)
        let req_body = RecordTransferRequest {
            from: alice.did().to_string(),
            to: alice.did().to_string(),
            amount: 10,
            unit: "hours".to_string(),
            memo: None,
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:read".to_string()], // Wrong scope!
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::FORBIDDEN);

        // Try to read balance with "ledger:write" scope (should fail)
        let uri = format!("/ledger/test-coop/position/{}", alice.did());
        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:write".to_string()], // Wrong scope!
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::get().uri(&uri).to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::FORBIDDEN);
    }

    #[actix_web::test]
    async fn test_create_payment_from_other_account_fails() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        // Use temporary store for tests
        let store = Arc::new(crate::notifications::NotificationStore::new(
            sled::Config::new().temporary(true).open().unwrap(),
        ));
        let notification_service =
            Arc::new(crate::notifications::NotificationService::new(store, None));
        let event_broadcaster = Arc::new(EventBroadcaster::new());
        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();
        let charlie = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .app_data(web::Data::new(notification_service.clone()))
                .app_data(web::Data::new(event_broadcaster.clone()))
                .service(web::scope("/ledger").service(create_settlement)),
        )
        .await;

        // Alice tries to create payment from Bob's account (should fail)
        let req_body = RecordTransferRequest {
            from: bob.did().to_string(), // Bob's account
            to: charlie.did().to_string(),
            amount: 10,
            unit: "hours".to_string(),
            memo: None,
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(), // Alice authenticated
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:write".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::FORBIDDEN);
    }

    #[actix_web::test]
    async fn test_cross_cooperative_ledger_privacy() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        // Use temporary store for tests
        let store = Arc::new(crate::notifications::NotificationStore::new(
            sled::Config::new().temporary(true).open().unwrap(),
        ));
        let notification_service =
            Arc::new(crate::notifications::NotificationService::new(store, None));
        let event_broadcaster = Arc::new(EventBroadcaster::new());
        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();

        // Create settlement in coop-food
        let _ = ledger_mgr
            .create_settlement(
                &"coop-food".to_string(),
                alice.did(),
                bob.did(),
                50,
                "hours".to_string(),
                None,
            )
            .await
            .unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .app_data(web::Data::new(notification_service.clone()))
                .app_data(web::Data::new(event_broadcaster.clone()))
                .service(
                    web::scope("/ledger")
                        .service(create_settlement)
                        .service(get_position)
                        .service(get_history),
                ),
        )
        .await;

        // Alice tries to create payment in coop-tech using coop-food token (should fail)
        let payment_req = RecordTransferRequest {
            from: alice.did().to_string(),
            to: bob.did().to_string(),
            amount: 10,
            unit: "hours".to_string(),
            memo: None,
        };

        let claims_write = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "coop-food".to_string(), // Token for coop-food
            scopes: vec!["ledger:write".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/coop-tech/settle") // Trying to access coop-tech!
            .set_json(&payment_req)
            .to_request();
        req.extensions_mut().insert(claims_write);

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::FORBIDDEN);

        // Alice tries to read balance in coop-tech using coop-food token (should fail)
        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "coop-food".to_string(), // Token for coop-food
            scopes: vec!["ledger:read".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let uri = format!("/ledger/coop-tech/position/{}", bob.did()); // Accessing coop-tech
        let req = test::TestRequest::get().uri(&uri).to_request();
        req.extensions_mut().insert(claims.clone());

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::FORBIDDEN);

        // Also test history cross-coop access (should fail)
        let req = test::TestRequest::get()
            .uri("/ledger/coop-tech/history") // Accessing coop-tech
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::FORBIDDEN);
    }

    #[actix_web::test]
    async fn test_self_payment_rejected() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        // Use temporary store for tests
        let store = Arc::new(crate::notifications::NotificationStore::new(
            sled::Config::new().temporary(true).open().unwrap(),
        ));
        let notification_service =
            Arc::new(crate::notifications::NotificationService::new(store, None));
        let event_broadcaster = Arc::new(EventBroadcaster::new());
        let alice = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .app_data(web::Data::new(notification_service.clone()))
                .app_data(web::Data::new(event_broadcaster.clone()))
                .service(web::scope("/ledger").service(create_settlement)),
        )
        .await;

        // Alice tries to pay herself (should fail)
        let req_body = RecordTransferRequest {
            from: alice.did().to_string(),
            to: alice.did().to_string(), // Same as from!
            amount: 10,
            unit: "hours".to_string(),
            memo: None,
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:write".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::BAD_REQUEST);
    }

    #[actix_web::test]
    async fn test_cross_payment_same_currency_rejected() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .service(web::scope("/ledger").service(create_cross_settlement)),
        )
        .await;

        // Try cross-payment with same currency (should fail)
        let req_body = CreateCrossTransferRequest {
            from: alice.did().to_string(),
            to: bob.did().to_string(),
            amount: 10,
            from_unit: "hours".to_string(),
            to_unit: "hours".to_string(), // Same currency!
            max_target_amount: None,
            memo: None,
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:write".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle/convert")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::BAD_REQUEST);
    }

    #[actix_web::test]
    async fn test_cross_payment_self_payment_rejected() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        let alice = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .service(web::scope("/ledger").service(create_cross_settlement)),
        )
        .await;

        // Try cross-payment to self (should fail)
        let req_body = CreateCrossTransferRequest {
            from: alice.did().to_string(),
            to: alice.did().to_string(), // Self-payment!
            amount: 10,
            from_unit: "hours".to_string(),
            to_unit: "USD".to_string(),
            max_target_amount: None,
            memo: None,
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:write".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle/convert")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::BAD_REQUEST);
    }

    #[actix_web::test]
    async fn test_cross_payment_authorization_check() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .service(web::scope("/ledger").service(create_cross_settlement)),
        )
        .await;

        // Try cross-payment with read-only scope (should fail)
        let req_body = CreateCrossTransferRequest {
            from: alice.did().to_string(),
            to: bob.did().to_string(),
            amount: 10,
            from_unit: "hours".to_string(),
            to_unit: "USD".to_string(),
            max_target_amount: None,
            memo: None,
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:read".to_string()], // Wrong scope!
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle/convert")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::FORBIDDEN);
    }

    #[actix_web::test]
    async fn test_cross_payment_quote_same_currency_rejected() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let alice = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .service(web::scope("/ledger").service(get_cross_settlement_quote)),
        )
        .await;

        // Try quote with same currency (should fail)
        let req_body = CrossTransferQuoteRequest {
            amount: 10,
            from_unit: "hours".to_string(),
            to_unit: "hours".to_string(), // Same currency!
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:read".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle/convert/quote")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::BAD_REQUEST);
    }

    #[actix_web::test]
    async fn test_cross_payment_from_other_account_rejected() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();
        let charlie = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .service(web::scope("/ledger").service(create_cross_settlement)),
        )
        .await;

        // Alice tries to create cross-payment from Bob's account (should fail)
        let req_body = CreateCrossTransferRequest {
            from: bob.did().to_string(), // Bob's account
            to: charlie.did().to_string(),
            amount: 10,
            from_unit: "hours".to_string(),
            to_unit: "USD".to_string(),
            max_target_amount: None,
            memo: None,
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(), // Alice authenticated
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:write".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle/convert")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), actix_web::http::StatusCode::FORBIDDEN);
    }

    /// Test that FX errors return structured error response with code field (Issue #374)
    ///
    /// This test verifies that when an FxError is returned from LedgerManager,
    /// the HTTP response includes both 'error' and 'code' fields for programmatic handling.
    #[actix_web::test]
    async fn test_fx_error_response_includes_error_code() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .service(web::scope("/ledger").service(create_cross_settlement)),
        )
        .await;

        // Cross-payment with different currencies - will reach FX code which returns
        // FX_NOT_CONFIGURED since no oracle is configured in test LedgerManager
        let req_body = CreateCrossTransferRequest {
            from: alice.did().to_string(),
            to: bob.did().to_string(),
            amount: 100,
            from_unit: "hours".to_string(),
            to_unit: "USD".to_string(), // Different currencies -> reaches FX code
            max_target_amount: None,
            memo: None,
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:write".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle/convert")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        // FX not configured is a server error (500)
        assert_eq!(
            resp.status(),
            actix_web::http::StatusCode::INTERNAL_SERVER_ERROR
        );

        // Verify the response body has both error and code fields
        let body = test::read_body(resp).await;
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        assert!(
            json.get("error").is_some(),
            "Response should have 'error' field"
        );
        assert!(
            json.get("code").is_some(),
            "Response should have 'code' field"
        );
        assert_eq!(
            json["code"], "FX_NOT_CONFIGURED",
            "Error code should be FX_NOT_CONFIGURED"
        );
    }

    /// Test that quote endpoint also returns structured error codes (Issue #374)
    #[actix_web::test]
    async fn test_fx_quote_error_response_includes_error_code() {
        let ledger_mgr = Arc::new(LedgerManager::new());
        let alice = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .service(web::scope("/ledger").service(get_cross_settlement_quote)),
        )
        .await;

        // Quote with different currencies - will reach FX code which returns
        // FX_NOT_CONFIGURED since no oracle is configured in test LedgerManager
        let req_body = CrossTransferQuoteRequest {
            amount: 100,
            from_unit: "hours".to_string(),
            to_unit: "USD".to_string(), // Different currencies -> reaches FX code
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1000000000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:read".to_string()],
            exp: 9999999999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle/convert/quote")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        // FX not configured is a server error (500)
        assert_eq!(
            resp.status(),
            actix_web::http::StatusCode::INTERNAL_SERVER_ERROR
        );

        // Verify the response body has both error and code fields
        let body = test::read_body(resp).await;
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        assert!(
            json.get("error").is_some(),
            "Response should have 'error' field"
        );
        assert!(
            json.get("code").is_some(),
            "Response should have 'code' field"
        );
        assert_eq!(
            json["code"], "FX_NOT_CONFIGURED",
            "Error code should be FX_NOT_CONFIGURED"
        );
    }

    // INV-1 HTTP-level proof: the actix handler must extract the JWT third segment
    // from the Authorization header and store it as "jwt-sig:<seg>" in the journal
    // entry's DirectMember provenance.
    //
    // This is the proof boundary above the manager-level test in ledger_mgr.rs:
    // it exercises the actual header extraction path in the HTTP handler, not just
    // the manager's storage semantics.
    //
    // Auth bypass: TokenClaims injected directly into request extensions (the
    // middleware reads from extensions, not from the Authorization header). The
    // Authorization header is present only for the INV-1 extraction path.
    #[actix_web::test]
    async fn test_inv1_http_settlement_stores_jwt_sig_in_provenance() {
        use icn_ledger::types::ProvenanceRef;

        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        let store = Arc::new(crate::notifications::NotificationStore::new(
            sled::Config::new().temporary(true).open().unwrap(),
        ));
        let notification_service =
            Arc::new(crate::notifications::NotificationService::new(store, None));
        let event_broadcaster = Arc::new(EventBroadcaster::new());
        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .app_data(web::Data::new(notification_service.clone()))
                .app_data(web::Data::new(event_broadcaster.clone()))
                .service(web::scope("/ledger").service(create_settlement)),
        )
        .await;

        let req_body = RecordTransferRequest {
            from: alice.did().to_string(),
            to: bob.did().to_string(),
            amount: 10,
            unit: "hours".to_string(),
            memo: None,
        };

        // Inject claims for auth bypass; include Authorization header with a synthetic
        // JWT-shaped token so the extraction path fires.
        // The third segment ("fakesig") is what must appear in stored provenance.
        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1_000_000_000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:write".to_string()],
            exp: 9_999_999_999,
            jti: None,
        };

        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle")
            .insert_header(("Authorization", "Bearer hdr.payload.fakesig"))
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert!(
            resp.status().is_success(),
            "settlement must succeed: {:?}",
            resp.status()
        );

        // Storage-truth check: read back via get_history and inspect the provenance field.
        let entries = ledger_mgr
            .get_history(&"test-coop".to_string(), None, 0, 100)
            .await
            .unwrap();

        assert_eq!(entries.len(), 1, "exactly one journal entry must exist");
        match &entries[0].provenance {
            ProvenanceRef::DirectMember { did, auth_proof } => {
                assert_eq!(did, alice.did(), "provenance DID must be the sender");
                assert_eq!(
                    auth_proof, "jwt-sig:fakesig",
                    "INV-1: HTTP handler must carry JWT third segment into stored provenance"
                );
            }
            other => panic!("expected DirectMember provenance, got: {other:?}"),
        }
    }

    // INV-1 boundary: a request without a usable Authorization header must NOT
    // produce a "jwt-sig:*" provenance entry.  The handler must degrade honestly
    // to "http-auth-missing" — distinct from "system-executed" (which is reserved
    // for non-HTTP/system callers that never had an auth context).
    #[actix_web::test]
    async fn test_inv1_missing_bearer_sig_stores_http_auth_missing() {
        use icn_ledger::types::ProvenanceRef;

        let ledger_mgr = Arc::new(LedgerManager::new());
        let db = sled::Config::new().temporary(true).open().unwrap();
        let budget_store = BudgetStore::new(db);
        let velocity_limiter = VelocityLimiter::default();
        let trust_mgr = Arc::new(TrustManager::new());
        let store = Arc::new(crate::notifications::NotificationStore::new(
            sled::Config::new().temporary(true).open().unwrap(),
        ));
        let notification_service =
            Arc::new(crate::notifications::NotificationService::new(store, None));
        let event_broadcaster = Arc::new(EventBroadcaster::new());
        let alice = IdentityBundle::generate().unwrap();
        let bob = IdentityBundle::generate().unwrap();

        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(ledger_mgr.clone()))
                .app_data(web::Data::new(budget_store.clone()))
                .app_data(web::Data::new(velocity_limiter.clone()))
                .app_data(web::Data::new(trust_mgr.clone()))
                .app_data(web::Data::new(notification_service.clone()))
                .app_data(web::Data::new(event_broadcaster.clone()))
                .service(web::scope("/ledger").service(create_settlement)),
        )
        .await;

        let req_body = RecordTransferRequest {
            from: alice.did().to_string(),
            to: bob.did().to_string(),
            amount: 10,
            unit: "hours".to_string(),
            memo: None,
        };

        let claims = TokenClaims {
            entity_id: None,
            entity_type: None,
            sub: alice.did().to_string(),
            iat: 1_000_000_000,
            coop_id: "test-coop".to_string(),
            scopes: vec!["ledger:write".to_string()],
            exp: 9_999_999_999,
            jti: None,
        };

        // No Authorization header — the extraction path must store "http-auth-missing",
        // NOT "system-executed" (which is reserved for true non-HTTP system paths).
        let req = test::TestRequest::post()
            .uri("/ledger/test-coop/settle")
            .set_json(&req_body)
            .to_request();
        req.extensions_mut().insert(claims);

        let resp = test::call_service(&app, req).await;
        assert!(
            resp.status().is_success(),
            "settlement must succeed even without Authorization header"
        );

        let entries = ledger_mgr
            .get_history(&"test-coop".to_string(), None, 0, 100)
            .await
            .unwrap();

        assert_eq!(entries.len(), 1);
        match &entries[0].provenance {
            ProvenanceRef::DirectMember { auth_proof, .. } => {
                assert_eq!(
                    auth_proof, "http-auth-missing",
                    "INV-1: missing Authorization on HTTP path must store http-auth-missing, not system-executed"
                );
                assert!(
                    !auth_proof.starts_with("jwt-sig:"),
                    "INV-1: no Authorization header must never produce jwt-sig:* provenance"
                );
                assert_ne!(
                    auth_proof, "system-executed",
                    "INV-1: http-auth-missing must not collapse into system-executed"
                );
            }
            other => panic!("expected DirectMember provenance, got: {other:?}"),
        }
    }
}
