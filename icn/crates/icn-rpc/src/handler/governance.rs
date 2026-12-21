//! Governance-related RPC handlers
//!
//! # Coop Isolation
//!
//! TODO(#769): Add `ctx.require_coop()` enforcement when multi-coop governance is implemented.
//! Currently domains are global. When per-coop governance domains exist, handlers should:
//! 1. Require `ctx` to be `Some` for write operations (already done for vote.cast)
//! 2. Call `ctx.require_coop(domain_coop_id)` to validate access
//! 3. Route requests to the appropriate coop-scoped governance instance

use std::sync::Arc;

use icn_governance::{
    Delegation, DelegationId, DelegationScope, GovernanceError, MembershipSource, ProposalPayload,
    ProposalState, VoteChoice,
};

use crate::context::RpcContext;
use crate::error_codes::{
    AUTHENTICATION_REQUIRED, INVALID_PARAMS, NOT_FOUND, PERMISSION_DENIED, RESOURCE_NOT_AVAILABLE,
    SERVICE_UNAVAILABLE,
};
use crate::server::{RpcServer, SuspensionStanding};
use crate::types::{
    CastVoteRequest, CloseProposalRequest, CreateDelegationRequest, CreateDomainRequest,
    CreateProposalRequest, CreateProposalResponse, GovernanceDomainInfo, GovernanceParamsInfo,
    MembershipConfigInfo, OpenProposalRequest, ProposalInfo, ProposalPayloadInfo,
    RevokeDelegationRequest, RpcResponse,
};

/// Handle governance.domain.list RPC call - list all governance domains
/// Handle governance.domain.list RPC call - list all governance domains
pub async fn handle_governance_domain_list(
    id: u64,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    if let Some(ctx) = ctx {
        tracing::debug!(
            caller = %ctx.caller_did,
            coop_id = ?ctx.coop_id,
            "governance.domain.list called"
        );
    }

    let governance_service = match state.governance_service() {
        Some(service) => service,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    match governance_service.list_domains().await {
        Ok(domains) => {
            let domain_infos: Vec<GovernanceDomainInfo> = domains
                .into_iter()
                .map(|d| GovernanceDomainInfo {
                    id: d.id.0,
                    name: d.name,
                    created_at: d.created_at,
                    profile: d.config.profile.0,
                    membership_type: match &d.config.membership.source {
                        MembershipSource::StaticList(_) => "static_list".to_string(),
                        MembershipSource::TrustThreshold(_) => "trust_threshold".to_string(),
                    },
                    params: GovernanceParamsInfo {
                        quorum_percentage: d.config.params.quorum_percentage,
                        approval_threshold_percentage: d
                            .config
                            .params
                            .approval_threshold_percentage,
                        voting_period_seconds: d.config.params.voting_period_seconds,
                    },
                })
                .collect();

            match serde_json::to_value(&domain_infos) {
                Ok(value) => RpcResponse::success(id, value),
                Err(e) => RpcResponse::internal_error(id, e),
            }
        }
        Err(e) => RpcResponse::error(id, e.to_rpc_code(), e.to_string()),
    }
}
/// Handle governance.domain.get RPC call - get a specific domain
pub async fn handle_governance_domain_get(
    id: u64,
    params: &serde_json::Value,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    if let Some(ctx) = ctx {
        tracing::debug!(
            caller = %ctx.caller_did,
            coop_id = ?ctx.coop_id,
            "governance.domain.get called"
        );
    }

    let governance_handle = match state.governance_handle() {
        Some(handle) => handle,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    #[derive(serde::Deserialize)]
    struct DomainGetParams {
        domain_id: String,
    }

    let domain_params: DomainGetParams = match serde_json::from_value(params.clone()) {
        Ok(p) => p,
        Err(e) => {
            return RpcResponse::error(id, -32602, format!("Invalid params: {e}"));
        }
    };

    let domain_id = icn_governance::GovernanceDomainId(domain_params.domain_id);

    match governance_handle.get_domain(&domain_id).await {
        Ok(Some(d)) => {
            let domain_info = GovernanceDomainInfo {
                id: d.id.0,
                name: d.name,
                created_at: d.created_at,
                profile: d.config.profile.0,
                membership_type: match &d.config.membership.source {
                    MembershipSource::StaticList(_) => "static_list".to_string(),
                    MembershipSource::TrustThreshold(_) => "trust_threshold".to_string(),
                },
                params: GovernanceParamsInfo {
                    quorum_percentage: d.config.params.quorum_percentage,
                    approval_threshold_percentage: d.config.params.approval_threshold_percentage,
                    voting_period_seconds: d.config.params.voting_period_seconds,
                },
            };

            match serde_json::to_value(&domain_info) {
                Ok(value) => RpcResponse::success(id, value),
                Err(e) => RpcResponse::internal_error(id, e),
            }
        }
        Ok(None) => RpcResponse::error(id, NOT_FOUND, "Domain not found".to_string()),
        Err(e) => RpcResponse::internal_error(id, e),
    }
}

/// Handle governance.proposal.list RPC call - list all proposals
pub async fn handle_governance_proposal_list(
    id: u64,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    if let Some(ctx) = ctx {
        tracing::debug!(
            caller = %ctx.caller_did,
            coop_id = ?ctx.coop_id,
            "governance.proposal.list called"
        );
    }

    let governance_handle = match state.governance_handle() {
        Some(handle) => handle,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    match governance_handle.list_proposals().await {
        Ok(proposals) => {
            let proposal_infos: Vec<ProposalInfo> = proposals
                .into_iter()
                .map(|p| {
                    let (state_str, opened_at, closes_at, closed_at) = match &p.state {
                        ProposalState::Draft => ("draft".to_string(), None, None, None),
                        ProposalState::Deliberation {
                            started_at,
                            ends_at,
                        } => (
                            "deliberation".to_string(),
                            Some(*started_at),
                            Some(*ends_at),
                            None,
                        ),
                        ProposalState::Open {
                            opened_at,
                            closes_at,
                        } => ("open".to_string(), Some(*opened_at), Some(*closes_at), None),
                        ProposalState::Accepted { closed_at } => {
                            ("accepted".to_string(), None, None, Some(*closed_at))
                        }
                        ProposalState::Rejected { closed_at } => {
                            ("rejected".to_string(), None, None, Some(*closed_at))
                        }
                        ProposalState::NoQuorum { closed_at } => {
                            ("no_quorum".to_string(), None, None, Some(*closed_at))
                        }
                        ProposalState::Cancelled { cancelled_at } => {
                            ("cancelled".to_string(), None, None, Some(*cancelled_at))
                        }
                        ProposalState::Vetoed { vetoed_at, .. } => {
                            ("vetoed".to_string(), None, None, Some(*vetoed_at))
                        }
                        ProposalState::ForceClosed { closed_at, .. } => {
                            ("force_closed".to_string(), None, None, Some(*closed_at))
                        }
                    };

                    ProposalInfo {
                        id: p.id.0,
                        domain_id: p.domain_id.0,
                        proposer: p.proposer.to_string(),
                        title: p.title,
                        description: p.description,
                        state: state_str,
                        created_at: p.created_at,
                        updated_at: p.updated_at,
                        opened_at,
                        closes_at,
                        closed_at,
                    }
                })
                .collect();

            match serde_json::to_value(&proposal_infos) {
                Ok(value) => RpcResponse::success(id, value),
                Err(e) => RpcResponse::internal_error(id, e),
            }
        }
        Err(e) => RpcResponse::internal_error(id, e),
    }
}

/// Handle governance.proposal.get RPC call - get a specific proposal
pub async fn handle_governance_proposal_get(
    id: u64,
    params: &serde_json::Value,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    if let Some(ctx) = ctx {
        tracing::debug!(
            caller = %ctx.caller_did,
            coop_id = ?ctx.coop_id,
            "governance.proposal.get called"
        );
    }

    let governance_handle = match state.governance_handle() {
        Some(handle) => handle,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    #[derive(serde::Deserialize)]
    struct ProposalGetParams {
        proposal_id: String,
    }

    let proposal_params: ProposalGetParams = match serde_json::from_value(params.clone()) {
        Ok(p) => p,
        Err(e) => {
            return RpcResponse::error(id, -32602, format!("Invalid params: {e}"));
        }
    };

    let proposal_id = icn_governance::ProposalId(proposal_params.proposal_id);

    match governance_handle.get_proposal(&proposal_id).await {
        Ok(Some(p)) => {
            let (state_str, opened_at, closes_at, closed_at) = match &p.state {
                ProposalState::Draft => ("draft".to_string(), None, None, None),
                ProposalState::Deliberation {
                    started_at,
                    ends_at,
                } => (
                    "deliberation".to_string(),
                    Some(*started_at),
                    Some(*ends_at),
                    None,
                ),
                ProposalState::Open {
                    opened_at,
                    closes_at,
                } => ("open".to_string(), Some(*opened_at), Some(*closes_at), None),
                ProposalState::Accepted { closed_at } => {
                    ("accepted".to_string(), None, None, Some(*closed_at))
                }
                ProposalState::Rejected { closed_at } => {
                    ("rejected".to_string(), None, None, Some(*closed_at))
                }
                ProposalState::NoQuorum { closed_at } => {
                    ("no_quorum".to_string(), None, None, Some(*closed_at))
                }
                ProposalState::Cancelled { cancelled_at } => {
                    ("cancelled".to_string(), None, None, Some(*cancelled_at))
                }
                ProposalState::Vetoed { vetoed_at, .. } => {
                    ("vetoed".to_string(), None, None, Some(*vetoed_at))
                }
                ProposalState::ForceClosed { closed_at, .. } => {
                    ("force_closed".to_string(), None, None, Some(*closed_at))
                }
            };

            let proposal_info = ProposalInfo {
                id: p.id.0,
                domain_id: p.domain_id.0,
                proposer: p.proposer.to_string(),
                title: p.title,
                description: p.description,
                state: state_str,
                created_at: p.created_at,
                updated_at: p.updated_at,
                opened_at,
                closes_at,
                closed_at,
            };

            match serde_json::to_value(&proposal_info) {
                Ok(value) => RpcResponse::success(id, value),
                Err(e) => RpcResponse::internal_error(id, e),
            }
        }
        Ok(None) => RpcResponse::error(id, NOT_FOUND, "Proposal not found".to_string()),
        Err(e) => RpcResponse::internal_error(id, e),
    }
}

/// Handle governance.domain.create RPC call - create a new domain
pub async fn handle_governance_domain_create(
    id: u64,
    params: &serde_json::Value,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    if let Some(ctx) = ctx {
        tracing::debug!(
            caller = %ctx.caller_did,
            coop_id = ?ctx.coop_id,
            "governance.domain.create called"
        );
    }

    let governance_handle = match state.governance_handle() {
        Some(handle) => handle,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    let request: CreateDomainRequest = match serde_json::from_value(params.clone()) {
        Ok(r) => r,
        Err(e) => {
            return RpcResponse::error(id, -32602, format!("Invalid params: {e}"));
        }
    };

    // Build membership config from enum
    let membership = icn_governance::MembershipConfig {
        source: match &request.membership {
            MembershipConfigInfo::StaticList { members } => {
                let mut dids = Vec::new();
                for m in members {
                    match icn_identity::Did::from_str(m) {
                        Ok(d) => dids.push(d),
                        Err(e) => {
                            return RpcResponse::error(
                                id,
                                -32602,
                                format!("Invalid member DID '{m}': {e}"),
                            );
                        }
                    }
                }
                MembershipSource::StaticList(dids)
            }
            MembershipConfigInfo::TrustThreshold { threshold } => {
                MembershipSource::TrustThreshold(*threshold)
            }
        },
    };

    let params_config = icn_governance::GovernanceParams::new(
        request.params.quorum_percentage,
        request.params.approval_threshold_percentage,
        request.params.voting_period_seconds,
    );

    let domain_id = icn_governance::GovernanceDomainId(request.domain_id);

    match governance_handle
        .create_domain(
            domain_id,
            request.name,
            request.profile,
            params_config,
            membership,
        )
        .await
    {
        Ok(()) => {
            let result = serde_json::json!({ "success": true });
            RpcResponse::success(id, result)
        }
        Err(e) => RpcResponse::internal_error(id, e),
    }
}

/// Handle governance.proposal.create RPC call - create a new proposal
pub async fn handle_governance_proposal_create(
    id: u64,
    params: &serde_json::Value,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    if let Some(ctx) = ctx {
        tracing::debug!(
            caller = %ctx.caller_did,
            coop_id = ?ctx.coop_id,
            "governance.proposal.create called"
        );
    }

    let governance_handle = match state.governance_handle() {
        Some(handle) => handle,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    let request: CreateProposalRequest = match serde_json::from_value(params.clone()) {
        Ok(r) => r,
        Err(e) => {
            return RpcResponse::error(id, -32602, format!("Invalid params: {e}"));
        }
    };

    if let Some(refused) = actor_standing_refusal(
        id,
        state,
        governance_handle,
        ctx,
        Jurisdiction::Domain(&request.domain_id),
        "submit proposals",
    )
    .await
    {
        return refused;
    }

    let domain_id = icn_governance::GovernanceDomainId(request.domain_id);

    // Build payload from request enum
    let payload = match &request.payload {
        ProposalPayloadInfo::Text { body } => ProposalPayload::Text { body: body.clone() },
        ProposalPayloadInfo::Budget {
            amount,
            currency,
            recipient,
            purpose,
        } => {
            let recipient_did = match icn_identity::Did::from_str(recipient) {
                Ok(d) => d,
                Err(e) => {
                    return RpcResponse::error(id, -32602, format!("Invalid recipient DID: {e}"));
                }
            };
            ProposalPayload::Budget {
                amount: *amount,
                currency: currency.clone(),
                recipient: recipient_did,
                purpose: purpose.clone(),
            }
        }
        ProposalPayloadInfo::ConfigChange { new_config } => ProposalPayload::ConfigChange {
            new_config: new_config.clone(),
        },
        ProposalPayloadInfo::Membership { action, member } => {
            let membership_action = match action.as_str() {
                "add" => icn_governance::MembershipAction::Add,
                "remove" => icn_governance::MembershipAction::Remove,
                _ => {
                    return RpcResponse::error(
                        id,
                        -32602,
                        format!("Invalid membership action: {action}"),
                    );
                }
            };
            let member_did = match icn_identity::Did::from_str(member) {
                Ok(d) => d,
                Err(e) => {
                    return RpcResponse::error(id, -32602, format!("Invalid member DID: {e}"));
                }
            };
            ProposalPayload::Membership {
                action: membership_action,
                member: member_did,
            }
        }
        ProposalPayloadInfo::Allocation {
            pool_amount,
            unit,
            options,
            purpose,
        } => {
            let mut parsed_options = Vec::with_capacity(options.len());
            for opt in options {
                let recipient_did = match icn_identity::Did::from_str(&opt.recipient) {
                    Ok(d) => d,
                    Err(e) => {
                        return RpcResponse::error(
                            id,
                            -32602,
                            format!("Invalid option recipient DID: {e}"),
                        );
                    }
                };
                parsed_options.push(icn_governance::AllocationOption {
                    label: opt.label.clone(),
                    description: opt.description.clone(),
                    recipient: recipient_did,
                    requested_amount: opt.requested_amount,
                });
            }
            ProposalPayload::Allocation {
                pool_amount: *pool_amount,
                unit: unit.clone(),
                options: parsed_options,
                purpose: purpose.clone(),
            }
        }
    };

    match governance_handle
        .create_proposal(
            domain_id,
            request.title,
            request.description,
            payload,
            icn_governance::ProposalScope::Local,
        )
        .await
    {
        Ok(proposal_id) => {
            let response = CreateProposalResponse {
                proposal_id: proposal_id.0,
            };
            match serde_json::to_value(&response) {
                Ok(value) => RpcResponse::success(id, value),
                Err(e) => RpcResponse::internal_error(id, e),
            }
        }
        Err(e) => RpcResponse::internal_error(id, e),
    }
}

/// Handle governance.proposal.open RPC call - open a proposal for voting
pub async fn handle_governance_proposal_open(
    id: u64,
    params: &serde_json::Value,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    if let Some(ctx) = ctx {
        tracing::debug!(
            caller = %ctx.caller_did,
            coop_id = ?ctx.coop_id,
            "governance.proposal.open called"
        );
    }

    let governance_handle = match state.governance_handle() {
        Some(handle) => handle,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    let request: OpenProposalRequest = match serde_json::from_value(params.clone()) {
        Ok(r) => r,
        Err(e) => {
            return RpcResponse::error(id, -32602, format!("Invalid params: {e}"));
        }
    };

    let proposal_id = icn_governance::ProposalId(request.proposal_id);

    if let Some(refused) = actor_standing_refusal(
        id,
        state,
        governance_handle,
        ctx,
        Jurisdiction::Proposal(&proposal_id),
        "open proposals",
    )
    .await
    {
        return refused;
    }

    match governance_handle
        .open_proposal(proposal_id, request.voting_period_seconds)
        .await
    {
        Ok(()) => {
            let result = serde_json::json!({ "success": true });
            RpcResponse::success(id, result)
        }
        Err(e) => open_refusal_response(id, e),
    }
}

/// Map a `governance.proposal.open` failure: a period beyond what governance
/// state can represent is a client error (refused before any transition);
/// anything else stays an opaque internal error.
fn open_refusal_response(id: u64, e: anyhow::Error) -> RpcResponse {
    match e.downcast_ref::<GovernanceError>() {
        Some(GovernanceError::UnrepresentableDeadline(_)) => RpcResponse::error(
            id,
            INVALID_PARAMS,
            "voting period is not representable".to_string(),
        ),
        _ => RpcResponse::internal_error(id, e),
    }
}

/// Handle governance.vote.cast RPC call - cast a vote on a proposal
///
/// Scope authorization is enforced centrally by the JSON-RPC dispatcher
/// (`required_scopes_for_method` → `[governance:proposal:write,
/// governance:write]`), the same accepted-also gate the other proposal-family
/// methods use (#1868). This handler only requires an authenticated context so
/// the caller DID can be recorded as the voter; it does not re-check scopes.
pub async fn handle_governance_vote_cast(
    id: u64,
    params: &serde_json::Value,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    // The caller DID is the voter identity, so an authenticated context is
    // required. Scope authorization already happened at central dispatch.
    let ctx = match ctx {
        Some(c) => c,
        None => {
            return RpcResponse::error(
                id,
                crate::error_codes::AUTHENTICATION_REQUIRED,
                "Authentication required to cast votes".to_string(),
            );
        }
    };

    tracing::debug!(
        caller = %ctx.caller_did,
        coop_id = ?ctx.coop_id,
        "governance.vote.cast called"
    );

    let governance_handle = match state.governance_handle() {
        Some(handle) => handle,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    let request: CastVoteRequest = match serde_json::from_value(params.clone()) {
        Ok(r) => r,
        Err(e) => {
            return RpcResponse::error(id, -32602, format!("Invalid params: {e}"));
        }
    };

    let proposal_id = icn_governance::ProposalId(request.proposal_id);

    // Convert choice value
    let choice = match request.choice.as_str() {
        "for" => VoteChoice::For,
        "against" => VoteChoice::Against,
        "abstain" => VoteChoice::Abstain,
        _ => {
            return RpcResponse::error(
                id,
                -32602,
                format!(
                    "Invalid vote choice: {}. Must be 'for', 'against', or 'abstain'",
                    request.choice
                ),
            );
        }
    };

    if let Some(refused) = actor_standing_refusal(
        id,
        state,
        governance_handle,
        Some(ctx),
        Jurisdiction::Proposal(&proposal_id),
        "cast votes",
    )
    .await
    {
        return refused;
    }

    match governance_handle
        .cast_vote(proposal_id, ctx.caller_did.clone(), choice, request.comment)
        .await
    {
        Ok(()) => {
            let result = serde_json::json!({ "success": true });
            RpcResponse::success(id, result)
        }
        Err(e) => vote_refusal_response(id, e),
    }
}

/// The RPC response for a refused `governance.vote.cast`.
///
/// The governance actor's typed admission refusals get specific codes with a
/// fixed message; anything else stays an opaque internal error.
fn vote_refusal_response(id: u64, e: anyhow::Error) -> RpcResponse {
    // Aliased from the module-level import: the meaning-firewall ratchet caps
    // this crate's governance-crate import lines (see icn-core meaning_firewall).
    use self::GovernanceError as G;
    match e.downcast_ref::<G>() {
        Some(G::ProposalNotFound(_)) => {
            RpcResponse::error(id, NOT_FOUND, "Proposal not found".to_string())
        }
        Some(G::ProposalNotOpen(_)) => RpcResponse::error(
            id,
            crate::error_codes::CONFLICT,
            "Proposal is not open for voting".to_string(),
        ),
        Some(G::VotingPeriodEnded(_)) => RpcResponse::error(
            id,
            crate::error_codes::CONFLICT,
            "Voting period has ended".to_string(),
        ),
        Some(G::NotAMember(_)) => RpcResponse::error(
            id,
            PERMISSION_DENIED,
            "Caller is not an eligible voter in this proposal's domain".to_string(),
        ),
        _ => RpcResponse::internal_error(id, e),
    }
}

/// Handle governance.proposal.close RPC call - close a proposal
pub async fn handle_governance_proposal_close(
    id: u64,
    params: &serde_json::Value,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    if let Some(ctx) = ctx {
        tracing::debug!(
            caller = %ctx.caller_did,
            coop_id = ?ctx.coop_id,
            "governance.proposal.close called"
        );
    }

    let governance_handle = match state.governance_handle() {
        Some(handle) => handle,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    let request: CloseProposalRequest = match serde_json::from_value(params.clone()) {
        Ok(r) => r,
        Err(e) => {
            return RpcResponse::error(id, -32602, format!("Invalid params: {e}"));
        }
    };

    let proposal_id = icn_governance::ProposalId(request.proposal_id);

    // No suspension checker: no suspension authority, so there are no
    // exclusions to compute and the close is the plain close.
    let closed = match state.suspension_checker() {
        None => governance_handle.close_proposal(proposal_id).await,
        Some(checker) => {
            let excluded =
                match close_exclusions(id, state, governance_handle, checker, &proposal_id).await {
                    Ok(excluded) => excluded,
                    Err(refused) => return refused,
                };
            governance_handle
                .close_proposal_with_suspension(proposal_id, None, excluded, None)
                .await
        }
    };
    match closed {
        Ok(()) => {
            let result = serde_json::json!({ "success": true });
            RpcResponse::success(id, result)
        }
        Err(e) => close_refusal_response(id, e),
    }
}

/// The members of the closing proposal's domain whose weight must not flow
/// through a delegation (the shared rule in `icn_governance::suspension`).
///
/// Every read the rule depends on is refused as `SERVICE_UNAVAILABLE` when it
/// fails: the proposal, its domain, a member's standing, or the member set of
/// a `TrustThreshold` domain (including when no membership resolver is wired).
/// Nothing is closed on refusal.
async fn close_exclusions(
    id: u64,
    state: &RpcServer,
    governance_handle: &dyn icn_governance::GovernanceOps,
    checker: &crate::server::SuspensionChecker,
    proposal_id: &icn_governance::ProposalId,
) -> Result<Option<std::collections::HashSet<icn_identity::Did>>, RpcResponse> {
    let unreadable = |what: String| {
        RpcResponse::error(
            id,
            SERVICE_UNAVAILABLE,
            format!(
                "Suspension standing of the members could not be established ({what}); \
                 the proposal was not closed"
            ),
        )
    };
    let proposal = match governance_handle.get_proposal(proposal_id).await {
        Ok(Some(found)) => found,
        Ok(None) => {
            return Err(RpcResponse::error(
                id,
                NOT_FOUND,
                "Proposal not found".to_string(),
            ))
        }
        Err(e) => {
            tracing::warn!(error = %e, %proposal_id, "close refused: proposal could not be read");
            return Err(unreadable(format!(
                "proposal {proposal_id} could not be read"
            )));
        }
    };
    let domain = match governance_handle.get_domain(&proposal.domain_id).await {
        Ok(Some(found)) => found,
        Ok(None) => {
            return Err(RpcResponse::internal_error(
                id,
                format!("Domain not found: {}", proposal.domain_id),
            ))
        }
        Err(e) => {
            tracing::warn!(error = %e, %proposal_id, "close refused: domain could not be read");
            return Err(unreadable(format!(
                "domain {} could not be read",
                proposal.domain_id
            )));
        }
    };
    icn_governance::suspension::close_delegation_exclusions(
        &domain,
        state.membership_resolver(),
        |did, domain_id| checker(did, domain_id),
    )
    .await
    .map_err(|refusal| {
        tracing::warn!(%refusal, %proposal_id, "close refused: suspension exclusions unknown");
        standing_refusal_response(id, &refusal, "close proposals")
    })
}

/// Where a governance write lands: the domain whose institutional
/// restrictions bind the actor.
enum Jurisdiction<'a> {
    /// The write names its domain (proposal create).
    Domain(&'a str),
    /// The write acts on a proposal; its domain is the proposal's.
    Proposal(&'a icn_governance::ProposalId),
}

/// The RPC response for a write refused by the shared suspension rule:
/// `PERMISSION_DENIED` when the actor is suspended, `SERVICE_UNAVAILABLE`
/// when standing (or a member set) could not be established.
fn standing_refusal_response(
    id: u64,
    refusal: &icn_governance::StandingRefusal,
    action: &str,
) -> RpcResponse {
    if refusal.is_suspended() {
        RpcResponse::error(
            id,
            PERMISSION_DENIED,
            format!("{refusal}; suspended members may not {action}"),
        )
    } else {
        RpcResponse::error(
            id,
            SERVICE_UNAVAILABLE,
            format!("{refusal}; the request was not carried out"),
        )
    }
}

/// The suspension gate of a governance write (create, open, vote), applied
/// before anything is written. `Some(response)` refuses.
///
/// The same rule as the governance HTTP routes
/// (`icn_governance::suspension::actor_may_write`): the authenticated actor's
/// standing in the write's jurisdiction is read; `Suspended` is
/// `PERMISSION_DENIED`, a standing that cannot be read, or a jurisdiction that
/// cannot be resolved because the proposal cannot be read, is
/// `SERVICE_UNAVAILABLE`. A token scope and an authenticated DID are
/// necessary, not standing: where a suspension authority exists an
/// unauthenticated write has no actor whose standing could be read and is
/// `AUTHENTICATION_REQUIRED`.
///
/// A server with no suspension checker has no suspension authority by design
/// (standalone): no gate. `RpcServer::run` refuses a governance wiring that
/// omits the checker, so this cannot be reached by omission in a served node.
async fn actor_standing_refusal(
    id: u64,
    state: &RpcServer,
    governance_handle: &dyn icn_governance::GovernanceOps,
    ctx: Option<&RpcContext>,
    jurisdiction: Jurisdiction<'_>,
    action: &str,
) -> Option<RpcResponse> {
    let checker = state.suspension_checker()?;
    let Some(ctx) = ctx else {
        return Some(RpcResponse::error(
            id,
            AUTHENTICATION_REQUIRED,
            format!("Authentication required to {action}"),
        ));
    };
    let domain_id = match jurisdiction {
        Jurisdiction::Domain(domain_id) => domain_id.to_string(),
        Jurisdiction::Proposal(proposal_id) => {
            match governance_handle.get_proposal(proposal_id).await {
                Ok(Some(found)) => found.domain_id.0,
                Ok(None) => {
                    return Some(RpcResponse::error(
                        id,
                        NOT_FOUND,
                        "Proposal not found".to_string(),
                    ))
                }
                Err(e) => {
                    tracing::warn!(
                        error = %e,
                        caller = %ctx.caller_did,
                        %proposal_id,
                        "governance write refused: proposal could not be read"
                    );
                    return Some(RpcResponse::error(
                        id,
                        SERVICE_UNAVAILABLE,
                        format!(
                            "Suspension standing of {} could not be established \
                             (proposal {proposal_id} could not be read); \
                             the request was not carried out",
                            ctx.caller_did
                        ),
                    ));
                }
            }
        }
    };
    let answer = checker(ctx.caller_did.clone(), domain_id.clone()).await;
    icn_governance::suspension::actor_may_write(answer, &ctx.caller_did, &domain_id)
        .err()
        .map(|refusal| standing_refusal_response(id, &refusal, action))
}

/// The RPC response for a refused `governance.proposal.close`.
///
/// A close refused because this node's governance evidence path is unavailable
/// is `SERVICE_UNAVAILABLE` with a fixed message (the internal cause is not
/// client-facing); anything else stays an opaque internal error.
fn close_refusal_response(id: u64, e: anyhow::Error) -> RpcResponse {
    // Aliased from the module-level import (see `vote_refusal_response`).
    use self::GovernanceError as G;
    match e.downcast_ref::<G>() {
        Some(G::EvidenceUnavailable { reason, .. }) => RpcResponse::error_with_data(
            id,
            crate::error_codes::SERVICE_UNAVAILABLE,
            "Governance decision evidence is unavailable on this node; the proposal was not closed"
                .to_string(),
            serde_json::json!({ "reason": reason.as_str() }),
        ),
        _ => RpcResponse::internal_error(id, e),
    }
}

// ============================================================================
// Vote delegation (issue #2113)
//
// These three handlers wire icnctl's `gov vote delegate/delegations/revoke`
// commands to the existing `GovernanceOps` delegation methods. The load-bearing
// part is the authorization gate, not the storage: a governance write-path must
// never let a caller act on another member's behalf.
//
//   create -> delegator is ALWAYS ctx.caller_did (never a params field)
//   list   -> only the caller's own outgoing/incoming delegations
//   revoke -> load first, revoke only if delegation.delegator == ctx.caller_did
//
// All three fail closed when the request is unauthenticated.
// ============================================================================

/// Parse a delegation scope string (`blanket` / `domain:<id>` / `proposal:<id>`).
fn parse_delegation_scope(scope: &str) -> Result<DelegationScope, String> {
    let scope = scope.trim();
    if scope.eq_ignore_ascii_case("blanket") {
        return Ok(DelegationScope::Blanket);
    }
    if let Some(domain) = scope.strip_prefix("domain:") {
        let domain = domain.trim();
        if domain.is_empty() {
            return Err("domain scope requires an id: 'domain:<id>'".to_string());
        }
        return Ok(DelegationScope::Domain(
            icn_governance::GovernanceDomainId::new(domain),
        ));
    }
    if let Some(proposal) = scope.strip_prefix("proposal:") {
        let proposal = proposal.trim();
        if proposal.is_empty() {
            return Err("proposal scope requires an id: 'proposal:<id>'".to_string());
        }
        return Ok(DelegationScope::Proposal(icn_governance::ProposalId::new(
            proposal,
        )));
    }
    Err(format!(
        "invalid delegation scope '{scope}'. Expected 'blanket', 'domain:<id>', or 'proposal:<id>'"
    ))
}

/// Render a [`DelegationScope`] back to its wire string form.
fn delegation_scope_to_string(scope: &DelegationScope) -> String {
    match scope {
        DelegationScope::Blanket => "blanket".to_string(),
        DelegationScope::Domain(d) => format!("domain:{d}"),
        DelegationScope::Proposal(p) => format!("proposal:{p}"),
    }
}

/// Outcome of the delegation suspension gate for one scope.
#[derive(Debug, PartialEq, Eq)]
enum ScopeStanding {
    /// No suspension found (or no checker / no domain to check).
    Clear,
    /// The delegator is suspended in this domain.
    Suspended(String),
    /// Standing could not be established; the string says what was unreadable.
    Unavailable(String),
}

/// Map one checker answer for `domain_id` onto the scope outcome, through
/// the shared rule (`icn_governance::suspension::actor_may_write`).
fn scope_standing(
    answer: SuspensionStanding,
    delegator: &icn_identity::Did,
    domain_id: String,
) -> ScopeStanding {
    match icn_governance::suspension::actor_may_write(answer, delegator, &domain_id) {
        Ok(()) => ScopeStanding::Clear,
        Err(refusal) if refusal.is_suspended() => ScopeStanding::Suspended(domain_id),
        Err(_) => {
            ScopeStanding::Unavailable(format!("standing in domain {domain_id} could not be read"))
        }
    }
}

/// The suspension standing of `delegator` for this delegation scope.
///
/// This mirrors the governance HTTP gate: domain scopes are checked directly,
/// proposal scopes resolve their domain, and blanket scopes enumerate static-list
/// domains the delegator belongs to. A failed read (checker answer, domain
/// enumeration, proposal lookup) is `Unavailable`, never `Clear`. A proposal the
/// governance store does not hold has no domain to check and stays `Clear`; with
/// no checker installed the gate is not configured and stays `Clear`.
async fn delegator_standing_for_scope(
    state: &RpcServer,
    governance_handle: &dyn icn_governance::GovernanceOps,
    delegator: &icn_identity::Did,
    scope: &DelegationScope,
) -> ScopeStanding {
    let Some(checker) = state.suspension_checker() else {
        return ScopeStanding::Clear;
    };

    match scope {
        DelegationScope::Blanket => {
            let domains = match governance_handle.list_domains().await {
                Ok(domains) => domains,
                Err(e) => {
                    tracing::warn!(error = %e, %delegator, "governance domains could not be enumerated");
                    return ScopeStanding::Unavailable(
                        "governance domains could not be enumerated".to_string(),
                    );
                }
            };
            for domain in domains {
                if domain.config.membership.source.contains_static(delegator) {
                    let domain_id = domain.id.to_string();
                    let answer = checker(delegator.clone(), domain_id.clone()).await;
                    let standing = scope_standing(answer, delegator, domain_id);
                    if standing != ScopeStanding::Clear {
                        return standing;
                    }
                }
            }
            ScopeStanding::Clear
        }
        DelegationScope::Domain(domain) => {
            let domain_id = domain.to_string();
            let answer = checker(delegator.clone(), domain_id.clone()).await;
            scope_standing(answer, delegator, domain_id)
        }
        DelegationScope::Proposal(proposal) => match governance_handle.get_proposal(proposal).await
        {
            Ok(Some(found)) => {
                let domain_id = found.domain_id.to_string();
                let answer = checker(delegator.clone(), domain_id.clone()).await;
                scope_standing(answer, delegator, domain_id)
            }
            Ok(None) => ScopeStanding::Clear,
            Err(e) => {
                tracing::warn!(error = %e, %delegator, "delegation proposal could not be read");
                ScopeStanding::Unavailable(format!("proposal {proposal} could not be read"))
            }
        },
    }
}

/// Serialize a delegation into the JSON shape the icnctl client renders.
fn delegation_to_json(d: &Delegation, now: u64) -> serde_json::Value {
    serde_json::json!({
        "id": d.id.to_string(),
        "delegator": d.delegator.to_string(),
        "delegate": d.delegate.to_string(),
        "scope": delegation_scope_to_string(&d.scope),
        "is_active": d.is_active(now),
        "expires_at": d.expires_at,
    })
}

/// Handle `governance.delegation.create` — create a vote delegation.
///
/// The delegator is the authenticated caller (`ctx.caller_did`), never a params
/// field, so a caller can only ever delegate their own vote. Fail-closed when
/// unauthenticated.
pub async fn handle_governance_delegation_create(
    id: u64,
    params: &serde_json::Value,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    let ctx = match ctx {
        Some(c) => c,
        None => {
            return RpcResponse::error(
                id,
                AUTHENTICATION_REQUIRED,
                "Authentication required to create a delegation".to_string(),
            );
        }
    };

    tracing::debug!(caller = %ctx.caller_did, "governance.delegation.create called");

    let governance_handle = match state.governance_handle() {
        Some(handle) => handle,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    let request: CreateDelegationRequest = match serde_json::from_value(params.clone()) {
        Ok(r) => r,
        Err(e) => return RpcResponse::error(id, INVALID_PARAMS, format!("Invalid params: {e}")),
    };

    let delegate = match icn_identity::Did::from_str(&request.delegate) {
        Ok(d) => d,
        Err(e) => {
            return RpcResponse::error(id, INVALID_PARAMS, format!("Invalid delegate DID: {e}"));
        }
    };

    let scope = match parse_delegation_scope(&request.scope) {
        Ok(s) => s,
        Err(e) => return RpcResponse::error(id, INVALID_PARAMS, e),
    };

    match delegator_standing_for_scope(state, governance_handle, &ctx.caller_did, &scope).await {
        ScopeStanding::Clear => {}
        ScopeStanding::Suspended(domain_id) => {
            return RpcResponse::error(
                id,
                PERMISSION_DENIED,
                format!(
                    "Delegator {} is suspended in domain {domain_id}; suspended members may not create delegations",
                    ctx.caller_did
                ),
            );
        }
        ScopeStanding::Unavailable(what) => {
            return RpcResponse::error(
                id,
                SERVICE_UNAVAILABLE,
                format!(
                    "Suspension standing of {} could not be established ({what}); \
                     the delegation was not created",
                    ctx.caller_did
                ),
            );
        }
    }

    // SECURITY: delegator is the authenticated caller, never read from params.
    let mut delegation = Delegation::new(ctx.caller_did.clone(), delegate, scope);
    if let Some(expires_at) = request.expires_at {
        if expires_at <= delegation.created_at {
            return RpcResponse::error(
                id,
                INVALID_PARAMS,
                "expires_at must be later than the delegation creation time".to_string(),
            );
        }
        delegation = delegation.with_expiry(expires_at);
    }
    let delegation_id = delegation.id.to_string();

    match governance_handle.create_delegation(delegation).await {
        Ok(()) => RpcResponse::success(id, serde_json::json!({ "id": delegation_id })),
        Err(e) => RpcResponse::internal_error(id, e),
    }
}

/// Handle `governance.delegation.list` — list the caller's own delegations.
///
/// Returns only the authenticated caller's outgoing (`given`) and incoming
/// (`received`) delegations. No arbitrary-DID listing is accepted.
pub async fn handle_governance_delegation_list(
    id: u64,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    let ctx = match ctx {
        Some(c) => c,
        None => {
            return RpcResponse::error(
                id,
                AUTHENTICATION_REQUIRED,
                "Authentication required to list delegations".to_string(),
            );
        }
    };

    tracing::debug!(caller = %ctx.caller_did, "governance.delegation.list called");

    let governance_handle = match state.governance_handle() {
        Some(handle) => handle,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    let caller = &ctx.caller_did;
    let given = match governance_handle.get_delegations_from(caller).await {
        Ok(v) => v,
        Err(e) => return RpcResponse::internal_error(id, e),
    };
    let received = match governance_handle.get_delegations_to(caller).await {
        Ok(v) => v,
        Err(e) => return RpcResponse::internal_error(id, e),
    };

    let now = icn_time::current_timestamp_secs();
    let given: Vec<_> = given.iter().map(|d| delegation_to_json(d, now)).collect();
    let received: Vec<_> = received
        .iter()
        .map(|d| delegation_to_json(d, now))
        .collect();

    RpcResponse::success(
        id,
        serde_json::json!({ "given": given, "received": received }),
    )
}

/// Handle `governance.delegation.revoke` — revoke one of the caller's delegations.
///
/// The delegation is loaded first and revoked ONLY if the caller is its delegator.
/// A delegation that does not exist OR is not owned by the caller returns the same
/// `NOT_FOUND` response, so the endpoint never reveals another member's delegation.
pub async fn handle_governance_delegation_revoke(
    id: u64,
    params: &serde_json::Value,
    state: &Arc<RpcServer>,
    ctx: Option<&RpcContext>,
) -> RpcResponse {
    let ctx = match ctx {
        Some(c) => c,
        None => {
            return RpcResponse::error(
                id,
                AUTHENTICATION_REQUIRED,
                "Authentication required to revoke a delegation".to_string(),
            );
        }
    };

    tracing::debug!(caller = %ctx.caller_did, "governance.delegation.revoke called");

    let governance_handle = match state.governance_handle() {
        Some(handle) => handle,
        None => {
            return RpcResponse::error(
                id,
                RESOURCE_NOT_AVAILABLE,
                "Governance not available".to_string(),
            );
        }
    };

    let request: RevokeDelegationRequest = match serde_json::from_value(params.clone()) {
        Ok(r) => r,
        Err(e) => return RpcResponse::error(id, INVALID_PARAMS, format!("Invalid params: {e}")),
    };

    let delegation_id = DelegationId::new(request.delegation_id);

    // Load first, then authorize: only the delegator may revoke. "Not found" and
    // "not owned by caller" return the SAME response so existence is never leaked.
    let existing = match governance_handle.get_delegation(&delegation_id).await {
        Ok(d) => d,
        Err(e) => return RpcResponse::internal_error(id, e),
    };
    match existing {
        Some(d) if d.delegator == ctx.caller_did => {}
        _ => return RpcResponse::error(id, NOT_FOUND, "Delegation not found".to_string()),
    }

    let now = icn_time::current_timestamp_secs();
    match governance_handle
        .revoke_delegation(&delegation_id, now)
        .await
    {
        Ok(()) => RpcResponse::success(id, serde_json::json!({ "success": true })),
        Err(e) => RpcResponse::internal_error(id, e),
    }
}

#[cfg(test)]
#[path = "governance_write_standing_tests.rs"]
mod write_standing_tests;

#[cfg(test)]
mod delegation_auth_tests {
    use super::*;
    use icn_identity::KeyPair;
    use std::net::SocketAddr;
    use std::sync::Mutex;

    /// In-memory `GovernanceOps` test double. Only the delegation methods are
    /// functional (backed by a shared Vec the test can inspect); every other method
    /// is unused by these tests and panics if reached.
    #[derive(Clone, Default)]
    struct RecordingGovernance {
        delegations: Arc<Mutex<Vec<Delegation>>>,
        /// Scripted outcome of the next `cast_vote`: `Some(e)` refuses with `e`.
        vote_refusal: Arc<Mutex<Option<anyhow::Error>>>,
        /// Scripted outcome of the next `close_proposal`: `Some(e)` refuses with `e`.
        close_refusal: Arc<Mutex<Option<anyhow::Error>>>,
    }

    #[async_trait::async_trait]
    impl icn_governance::GovernanceOps for RecordingGovernance {
        // ---- functional delegation methods ----
        async fn create_delegation(&self, delegation: Delegation) -> anyhow::Result<()> {
            self.delegations.lock().unwrap().push(delegation);
            Ok(())
        }
        async fn get_delegation(&self, id: &DelegationId) -> anyhow::Result<Option<Delegation>> {
            Ok(self
                .delegations
                .lock()
                .unwrap()
                .iter()
                .find(|d| &d.id == id)
                .cloned())
        }
        async fn get_delegations_from(
            &self,
            delegator: &icn_identity::Did,
        ) -> anyhow::Result<Vec<Delegation>> {
            Ok(self
                .delegations
                .lock()
                .unwrap()
                .iter()
                .filter(|d| &d.delegator == delegator)
                .cloned()
                .collect())
        }
        async fn get_delegations_to(
            &self,
            delegate: &icn_identity::Did,
        ) -> anyhow::Result<Vec<Delegation>> {
            Ok(self
                .delegations
                .lock()
                .unwrap()
                .iter()
                .filter(|d| &d.delegate == delegate)
                .cloned()
                .collect())
        }
        async fn revoke_delegation(
            &self,
            id: &DelegationId,
            revoked_at: icn_governance::Timestamp,
        ) -> anyhow::Result<()> {
            let mut g = self.delegations.lock().unwrap();
            if let Some(d) = g.iter_mut().find(|d| &d.id == id) {
                d.revoked_at = Some(revoked_at);
            }
            Ok(())
        }

        // ---- unused methods (never reached by delegation handlers) ----
        /// Domain enumeration is unreadable in this mock (an injected read
        /// failure), so the blanket-delegation gate's failure path is testable.
        async fn list_domains(&self) -> anyhow::Result<Vec<icn_governance::GovernanceDomain>> {
            anyhow::bail!("injected governance domain read failure")
        }
        async fn list_domains_paginated(
            &self,
            _cursor: Option<&str>,
            _limit: usize,
        ) -> anyhow::Result<icn_governance::PaginatedResult<icn_governance::GovernanceDomain>>
        {
            unimplemented!()
        }
        async fn get_domain(
            &self,
            _id: &icn_governance::GovernanceDomainId,
        ) -> anyhow::Result<Option<icn_governance::GovernanceDomain>> {
            unimplemented!()
        }
        async fn list_proposals(&self) -> anyhow::Result<Vec<icn_governance::Proposal>> {
            unimplemented!()
        }
        /// Proposal reads fail in this mock (an injected read failure), so the
        /// proposal-scoped delegation gate's failure path is testable.
        async fn get_proposal(
            &self,
            _id: &icn_governance::ProposalId,
        ) -> anyhow::Result<Option<icn_governance::Proposal>> {
            anyhow::bail!("injected governance proposal read failure")
        }
        async fn create_domain(
            &self,
            _domain_id: icn_governance::GovernanceDomainId,
            _name: String,
            _profile: String,
            _params: icn_governance::GovernanceParams,
            _membership: icn_governance::MembershipConfig,
        ) -> anyhow::Result<()> {
            unimplemented!()
        }
        async fn create_proposal(
            &self,
            _domain_id: icn_governance::GovernanceDomainId,
            _title: String,
            _description: String,
            _payload: icn_governance::ProposalPayload,
            _scope: icn_governance::ProposalScope,
        ) -> anyhow::Result<icn_governance::ProposalId> {
            unimplemented!()
        }
        async fn start_deliberation(
            &self,
            _proposal_id: icn_governance::ProposalId,
            _deliberation_period_seconds: u64,
        ) -> anyhow::Result<()> {
            unimplemented!()
        }
        async fn end_deliberation_and_open(
            &self,
            _proposal_id: icn_governance::ProposalId,
            _voting_period_seconds: u64,
        ) -> anyhow::Result<()> {
            unimplemented!()
        }
        async fn open_proposal(
            &self,
            _proposal_id: icn_governance::ProposalId,
            _voting_period_seconds: u64,
        ) -> anyhow::Result<()> {
            unimplemented!()
        }
        async fn cast_vote(
            &self,
            _proposal_id: icn_governance::ProposalId,
            _voter: icn_identity::Did,
            _choice: icn_governance::VoteChoice,
            _comment: Option<String>,
        ) -> anyhow::Result<()> {
            match self.vote_refusal.lock().unwrap().take() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }
        async fn close_proposal(
            &self,
            _proposal_id: icn_governance::ProposalId,
        ) -> anyhow::Result<()> {
            match self.close_refusal.lock().unwrap().take() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }
        async fn update_domain_membership(
            &self,
            _domain_id: icn_governance::GovernanceDomainId,
            _member: icn_identity::Did,
            _action: icn_governance::MembershipAction,
        ) -> anyhow::Result<()> {
            unimplemented!()
        }
        async fn get_vote_tally(
            &self,
            _proposal_id: &icn_governance::ProposalId,
        ) -> anyhow::Result<icn_governance::VoteTally> {
            unimplemented!()
        }
        async fn get_voter_dids(
            &self,
            _proposal_id: &icn_governance::ProposalId,
        ) -> anyhow::Result<Vec<icn_identity::Did>> {
            unimplemented!()
        }
        async fn get_proof(
            &self,
            _proposal_id: &icn_governance::ProposalId,
        ) -> anyhow::Result<Option<icn_governance::GovernanceProofV2>> {
            unimplemented!()
        }
        async fn list_protocol_parameters(
            &self,
        ) -> anyhow::Result<Vec<icn_governance::ProtocolParameter>> {
            unimplemented!()
        }
        async fn get_protocol_parameter(
            &self,
            _id: &str,
        ) -> anyhow::Result<Option<icn_governance::ProtocolParameter>> {
            unimplemented!()
        }
        async fn get_effective_protocol_parameter(
            &self,
            _id: &str,
            _coop_id: Option<&str>,
            _fed_id: Option<&str>,
        ) -> anyhow::Result<Option<icn_governance::ProtocolParameter>> {
            unimplemented!()
        }
        async fn get_protocol_parameter_history(
            &self,
            _id: &str,
        ) -> anyhow::Result<Vec<icn_governance::ParameterChange>> {
            unimplemented!()
        }
    }

    fn test_state(gov: RecordingGovernance) -> Arc<RpcServer> {
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut server = RpcServer::new(
            addr,
            std::sync::Arc::new(icn_identity::KeyPair::generate().unwrap()),
        );
        server.set_governance_handle(gov);
        Arc::new(server)
    }

    fn new_did() -> icn_identity::Did {
        KeyPair::generate().unwrap().did().clone()
    }

    #[test]
    fn open_maps_an_unrepresentable_period_to_invalid_params() {
        let r = open_refusal_response(
            7,
            GovernanceError::UnrepresentableDeadline("p".into()).into(),
        );
        assert_eq!(r.error.as_ref().map(|e| e.code), Some(INVALID_PARAMS));
        let other = open_refusal_response(7, anyhow::anyhow!("boom"));
        assert_ne!(other.error.as_ref().map(|e| e.code), Some(INVALID_PARAMS));
    }

    /// Typed vote refusals from the governance actor surface as specific RPC
    /// error codes; anything else stays an opaque internal error.
    #[tokio::test]
    async fn vote_cast_maps_typed_refusals_to_specific_codes() {
        use super::GovernanceError as G;
        let ctx = RpcContext::new(new_did(), None, vec![]);
        let params = serde_json::json!({ "proposal_id": "p", "choice": "for" });
        let cases: Vec<(anyhow::Error, i32)> = vec![
            (G::ProposalNotFound("p".into()).into(), NOT_FOUND),
            (
                G::ProposalNotOpen("p".into()).into(),
                crate::error_codes::CONFLICT,
            ),
            (
                G::VotingPeriodEnded("p".into()).into(),
                crate::error_codes::CONFLICT,
            ),
            (G::NotAMember("d".into()).into(), PERMISSION_DENIED),
            (
                G::AlreadyVoted("x".into()).into(),
                crate::error_codes::INTERNAL_ERROR,
            ),
            (
                anyhow::anyhow!("store failure"),
                crate::error_codes::INTERNAL_ERROR,
            ),
        ];
        for (refusal, want) in cases {
            let gov = RecordingGovernance::default();
            *gov.vote_refusal.lock().unwrap() = Some(refusal);
            let state = test_state(gov);
            let resp = handle_governance_vote_cast(1, &params, &state, Some(&ctx)).await;
            let err = resp
                .error
                .as_ref()
                .expect("refusal must be an error response");
            assert_eq!(err.code, want, "message: {}", err.message);
        }
        // Control: an accepted vote is a success.
        let state = test_state(RecordingGovernance::default());
        let resp = handle_governance_vote_cast(1, &params, &state, Some(&ctx)).await;
        assert!(resp.error.is_none(), "{:?}", resp.error);
    }

    #[tokio::test]
    async fn close_maps_evidence_unavailable_to_service_unavailable_only() {
        use super::GovernanceError as G;
        let ctx = RpcContext::new(new_did(), None, vec![]);
        let params = serde_json::json!({ "proposal_id": "p" });
        let cases: Vec<(anyhow::Error, i32, Option<&str>)> = vec![
            (
                anyhow::Error::from(G::EvidenceUnavailable {
                    reason: icn_governance::error::EvidenceUnavailableReason::Pending,
                    detail: "gateway_store flock".into(),
                })
                .context("close"),
                crate::error_codes::SERVICE_UNAVAILABLE,
                Some("pending"),
            ),
            (
                anyhow::Error::from(G::EvidenceUnavailable {
                    reason: icn_governance::error::EvidenceUnavailableReason::Failed,
                    detail: "gateway_store flock".into(),
                })
                .context("close"),
                crate::error_codes::SERVICE_UNAVAILABLE,
                Some("failed"),
            ),
            (
                G::ProposalNotFound("p".into()).into(),
                crate::error_codes::INTERNAL_ERROR,
                None,
            ),
            (
                anyhow::anyhow!("store failure"),
                crate::error_codes::INTERNAL_ERROR,
                None,
            ),
        ];
        for (refusal, want, wire_reason) in cases {
            let gov = RecordingGovernance::default();
            *gov.close_refusal.lock().unwrap() = Some(refusal);
            let state = test_state(gov);
            let resp = handle_governance_proposal_close(1, &params, &state, Some(&ctx)).await;
            let err = resp
                .error
                .as_ref()
                .expect("refusal must be an error response");
            assert_eq!(err.code, want, "message: {}", err.message);
            assert!(
                !err.message.contains("flock"),
                "internal cause leaked: {}",
                err.message
            );
            let encoded = serde_json::to_value(&resp).unwrap();
            if let Some(wire_reason) = wire_reason {
                assert_eq!(encoded["error"]["data"]["reason"], wire_reason);
            } else {
                assert!(encoded["error"].get("data").is_none(), "{encoded}");
            }
        }
        // Control: an accepted close is a success.
        let state = test_state(RecordingGovernance::default());
        let resp = handle_governance_proposal_close(1, &params, &state, Some(&ctx)).await;
        assert!(resp.error.is_none(), "{:?}", resp.error);
    }

    #[tokio::test]
    async fn create_binds_delegator_to_caller_ignoring_params() {
        let gov = RecordingGovernance::default();
        let state = test_state(gov.clone());
        let alice = new_did();
        let bob = new_did();
        let mallory = new_did();
        let ctx = RpcContext::new(alice.clone(), None, vec![]);
        // A spurious "delegator" field must be ignored — the delegator is the caller.
        let params = serde_json::json!({
            "delegate": bob.to_string(),
            "scope": "blanket",
            "delegator": mallory.to_string(),
        });
        let resp = handle_governance_delegation_create(1, &params, &state, Some(&ctx)).await;
        assert!(
            resp.error.is_none(),
            "expected success, got {:?}",
            resp.error
        );
        let stored = gov.delegations.lock().unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(
            stored[0].delegator, alice,
            "delegator must be the authenticated caller, not a params value"
        );
        assert_eq!(stored[0].delegate, bob);
    }

    #[tokio::test]
    async fn create_requires_authentication() {
        let gov = RecordingGovernance::default();
        let state = test_state(gov.clone());
        let bob = new_did();
        let params = serde_json::json!({ "delegate": bob.to_string(), "scope": "blanket" });
        let resp = handle_governance_delegation_create(1, &params, &state, None).await;
        assert_eq!(resp.error.unwrap().code, AUTHENTICATION_REQUIRED);
        assert!(gov.delegations.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn create_rejects_suspended_caller() {
        let gov = RecordingGovernance::default();
        let alice = new_did();
        let bob = new_did();
        let suspended_alice = alice.clone();
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut server = RpcServer::new(
            addr,
            std::sync::Arc::new(icn_identity::KeyPair::generate().unwrap()),
        );
        server.set_governance_handle(gov.clone());
        server.set_suspension_checker(Arc::new(move |did, domain_id| {
            let suspended_alice = suspended_alice.clone();
            Box::pin(async move {
                if did == suspended_alice && domain_id == "workers" {
                    SuspensionStanding::Suspended
                } else {
                    SuspensionStanding::NotSuspended
                }
            })
        }));
        let state = Arc::new(server);
        let ctx = RpcContext::new(alice, None, vec![]);
        let params = serde_json::json!({
            "delegate": bob.to_string(),
            "scope": "domain:workers",
        });

        let resp = handle_governance_delegation_create(1, &params, &state, Some(&ctx)).await;

        let err = resp.error.expect("suspended caller must be rejected");
        assert_eq!(err.code, PERMISSION_DENIED);
        assert!(gov.delegations.lock().unwrap().is_empty());
    }

    /// A server whose suspension checker never reports a suspension.
    fn state_with_never_suspended_checker(gov: RecordingGovernance) -> Arc<RpcServer> {
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut server = RpcServer::new(
            addr,
            std::sync::Arc::new(icn_identity::KeyPair::generate().unwrap()),
        );
        server.set_governance_handle(gov);
        server.set_suspension_checker(Arc::new(|_did, _domain_id| {
            Box::pin(async { SuspensionStanding::NotSuspended })
        }));
        Arc::new(server)
    }

    /// Create a delegation with `scope` against a governance handle whose
    /// domain and proposal reads fail.
    async fn create_with_unreadable_governance(scope: &str) -> (Option<i32>, usize) {
        let gov = RecordingGovernance::default();
        let state = state_with_never_suspended_checker(gov.clone());
        let ctx = RpcContext::new(new_did(), None, vec![]);
        let params = serde_json::json!({ "delegate": new_did().to_string(), "scope": scope });
        let resp = handle_governance_delegation_create(1, &params, &state, Some(&ctx)).await;
        let stored = gov.delegations.lock().unwrap().len();
        (resp.error.map(|e| e.code), stored)
    }

    /// Blanket scope: the domains the delegator belongs to cannot be
    /// enumerated, so their standing is unknown. Refused as unavailable,
    /// nothing stored.
    #[tokio::test]
    async fn create_blanket_refused_as_unavailable_when_domains_unreadable() {
        assert_eq!(
            create_with_unreadable_governance("blanket").await,
            (Some(SERVICE_UNAVAILABLE), 0)
        );
    }

    /// Proposal scope: the proposal's domain cannot be read, so the
    /// delegator's standing is unknown. Refused as unavailable, nothing stored.
    #[tokio::test]
    async fn create_proposal_scope_refused_as_unavailable_when_proposal_unreadable() {
        assert_eq!(
            create_with_unreadable_governance("proposal:p-1").await,
            (Some(SERVICE_UNAVAILABLE), 0)
        );
    }

    /// A checker that cannot establish standing refuses the create as
    /// unavailable (not as a suspension, and never admits it).
    #[tokio::test]
    async fn create_refused_as_unavailable_when_checker_cannot_read_standing() {
        let gov = RecordingGovernance::default();
        let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut server = RpcServer::new(
            addr,
            std::sync::Arc::new(icn_identity::KeyPair::generate().unwrap()),
        );
        server.set_governance_handle(gov.clone());
        server.set_suspension_checker(Arc::new(|_did, _domain_id| {
            Box::pin(async { SuspensionStanding::Unavailable })
        }));
        let state = Arc::new(server);
        let ctx = RpcContext::new(new_did(), None, vec![]);
        let params = serde_json::json!({
            "delegate": new_did().to_string(),
            "scope": "domain:workers",
        });
        let resp = handle_governance_delegation_create(1, &params, &state, Some(&ctx)).await;
        assert_eq!(resp.error.map(|e| e.code), Some(SERVICE_UNAVAILABLE));
        assert!(gov.delegations.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn create_rejects_expired_timestamp_instead_of_persisting_unbounded() {
        let gov = RecordingGovernance::default();
        let state = test_state(gov.clone());
        let alice = new_did();
        let bob = new_did();
        let ctx = RpcContext::new(alice, None, vec![]);
        let params = serde_json::json!({
            "delegate": bob.to_string(),
            "scope": "blanket",
            "expires_at": 0,
        });

        let resp = handle_governance_delegation_create(1, &params, &state, Some(&ctx)).await;

        let err = resp.error.expect("expired timestamp must be rejected");
        assert_eq!(err.code, INVALID_PARAMS);
        assert!(gov.delegations.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn list_returns_only_callers_own_delegations() {
        let gov = RecordingGovernance::default();
        let state = test_state(gov.clone());
        let alice = new_did();
        let bob = new_did();
        let carol = new_did();
        let dave = new_did();

        let mk = |caller: &icn_identity::Did, delegate: &icn_identity::Did| {
            (
                RpcContext::new(caller.clone(), None, vec![]),
                serde_json::json!({ "delegate": delegate.to_string(), "scope": "blanket" }),
            )
        };
        let (ca, pa) = mk(&alice, &carol); // alice -> carol (given by alice)
        handle_governance_delegation_create(1, &pa, &state, Some(&ca)).await;
        let (cb, pb) = mk(&bob, &dave); // bob -> dave (unrelated to alice)
        handle_governance_delegation_create(2, &pb, &state, Some(&cb)).await;
        let (cd, pd) = mk(&dave, &alice); // dave -> alice (received by alice)
        handle_governance_delegation_create(3, &pd, &state, Some(&cd)).await;

        let ctx_alice = RpcContext::new(alice.clone(), None, vec![]);
        let resp = handle_governance_delegation_list(9, &state, Some(&ctx_alice)).await;
        let result = resp.result.expect("list result");
        let given = result["given"].as_array().unwrap();
        let received = result["received"].as_array().unwrap();

        assert_eq!(given.len(), 1, "alice gave exactly one delegation");
        assert_eq!(given[0]["delegator"], alice.to_string());
        assert_eq!(given[0]["delegate"], carol.to_string());
        assert_eq!(received.len(), 1, "alice received exactly one delegation");
        assert_eq!(received[0]["delegate"], alice.to_string());
        // Bob's unrelated delegation must not leak into alice's view at all.
        assert!(
            !result.to_string().contains(&bob.to_string()),
            "another member's delegation leaked into the caller's list"
        );
    }

    #[tokio::test]
    async fn list_requires_authentication() {
        let gov = RecordingGovernance::default();
        let state = test_state(gov);
        let resp = handle_governance_delegation_list(1, &state, None).await;
        assert_eq!(resp.error.unwrap().code, AUTHENTICATION_REQUIRED);
    }

    #[tokio::test]
    async fn revoke_by_owner_succeeds() {
        let gov = RecordingGovernance::default();
        let state = test_state(gov.clone());
        let alice = new_did();
        let bob = new_did();
        let ctx_alice = RpcContext::new(alice.clone(), None, vec![]);
        let create = serde_json::json!({ "delegate": bob.to_string(), "scope": "blanket" });
        let cresp = handle_governance_delegation_create(1, &create, &state, Some(&ctx_alice)).await;
        let dele_id = cresp.result.unwrap()["id"].as_str().unwrap().to_string();

        let revoke = serde_json::json!({ "delegation_id": dele_id });
        let rresp = handle_governance_delegation_revoke(2, &revoke, &state, Some(&ctx_alice)).await;
        assert!(
            rresp.error.is_none(),
            "owner revoke should succeed: {:?}",
            rresp.error
        );
        assert!(
            gov.delegations.lock().unwrap()[0].revoked_at.is_some(),
            "delegation should be revoked"
        );
    }

    #[tokio::test]
    async fn revoke_by_non_owner_is_rejected_and_not_leaking() {
        let gov = RecordingGovernance::default();
        let state = test_state(gov.clone());
        let alice = new_did();
        let bob = new_did();
        let ctx_alice = RpcContext::new(alice.clone(), None, vec![]);
        let ctx_bob = RpcContext::new(bob.clone(), None, vec![]);
        let create = serde_json::json!({ "delegate": bob.to_string(), "scope": "blanket" });
        let cresp = handle_governance_delegation_create(1, &create, &state, Some(&ctx_alice)).await;
        let dele_id = cresp.result.unwrap()["id"].as_str().unwrap().to_string();

        // Bob is the delegate, NOT the delegator — he must not be able to revoke.
        let revoke = serde_json::json!({ "delegation_id": dele_id });
        let rresp = handle_governance_delegation_revoke(2, &revoke, &state, Some(&ctx_bob)).await;
        let err = rresp.error.expect("non-owner revoke must be rejected");
        assert_eq!(
            err.code, NOT_FOUND,
            "non-owner gets the same not-found as a missing id"
        );
        assert!(
            gov.delegations.lock().unwrap()[0].revoked_at.is_none(),
            "a non-owner must NOT be able to revoke another member's delegation"
        );
    }

    #[tokio::test]
    async fn revoke_requires_authentication() {
        let gov = RecordingGovernance::default();
        let state = test_state(gov);
        let params = serde_json::json!({ "delegation_id": "anything" });
        let resp = handle_governance_delegation_revoke(1, &params, &state, None).await;
        assert_eq!(resp.error.unwrap().code, AUTHENTICATION_REQUIRED);
    }

    #[tokio::test]
    async fn revoke_unknown_id_returns_not_found() {
        let gov = RecordingGovernance::default();
        let state = test_state(gov);
        let alice = new_did();
        let ctx = RpcContext::new(alice, None, vec![]);
        let params = serde_json::json!({ "delegation_id": "no-such-delegation" });
        let resp = handle_governance_delegation_revoke(1, &params, &state, Some(&ctx)).await;
        assert_eq!(resp.error.unwrap().code, NOT_FOUND);
    }

    #[test]
    fn scope_parsing_accepts_known_forms_and_rejects_others() {
        assert!(matches!(
            parse_delegation_scope("blanket"),
            Ok(DelegationScope::Blanket)
        ));
        assert!(matches!(
            parse_delegation_scope("BLANKET"),
            Ok(DelegationScope::Blanket)
        ));
        assert!(matches!(
            parse_delegation_scope("domain:econ"),
            Ok(DelegationScope::Domain(_))
        ));
        assert!(matches!(
            parse_delegation_scope("proposal:p-1"),
            Ok(DelegationScope::Proposal(_))
        ));
        assert!(parse_delegation_scope("domain:").is_err());
        assert!(parse_delegation_scope("proposal:").is_err());
        assert!(parse_delegation_scope("nonsense").is_err());
    }
}
