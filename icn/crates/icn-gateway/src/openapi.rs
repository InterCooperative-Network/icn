//! OpenAPI documentation for ICN Gateway API
//!
//! This module provides comprehensive API documentation using utoipa.

use utoipa::OpenApi;

// Re-export models for schema registration
use crate::models::{
    AccountDeltaResponse, AccountStateResponse, AddMemberRequest, CastVoteRequest,
    ChallengeRequest, ChallengeResponse, ComponentHealth, CreateCoopRequest, CreateDomainRequest,
    CreateInviteRequest, CreateProposalRequest, CreateSessionRequest, CreateSessionResponse,
    DetailedComponentHealth, DetailedHealthResponse, HealthResponse, HealthStatus, InviteInfo,
    InviteListResponse, InviteResponse, JoinRequest, JoinResponse, OpenProposalRequest,
    PaginationInfo, ProposalPayloadRequest, RecordTransferRequest, SessionQrData,
    SessionStatusResponse, TokenResponse, TransactionHistoryEntry, TransactionHistoryResponse,
    UpdateRoleRequest, UpdateSettingsRequest, VerifyRequest, VoteChoiceResponse,
};

// API module types
use crate::api::charter::{
    CharterDetailResponse, CharterSummaryResponse, CreateCharterRequest, FounderDetailResponse,
    FounderResponse, FoundersResponse, SignCharterRequest, TimelineEvent, TimelineResponse,
    UpdateCharterStatusRequest,
};
use crate::api::devices::{
    ApiListDevicesResponse, ApiRegisterDeviceRequest, ApiRegisterDeviceResponse,
    ApiRevokeDeviceRequest,
};
use crate::api::federation::{
    FederationTopologyResponse, ProposeAdoptionRequest, ProposeAdoptionResponse, TopologyEdge,
    TopologyNode,
};
use crate::api::governance_dashboard::{
    ActivityEvent, AmendmentsBreakdown, AppealsBreakdown, GovernanceDashboard,
};
use crate::api::membership::{
    ApplyMembershipRequest, BanMemberRequest, CapabilityRequest, MemberResponse,
    MembershipActionRequest, RevokeMembershipRequest, RoleRequest,
};
use crate::api::notifications::{
    ListNotificationsResponse, MarkReadResponse, NotificationCountResponse,
    RegisterDeviceRequest as NotifRegisterDeviceRequest, RegisterDeviceResponse,
};
use crate::api::steward::{
    BondOperationRequest, ExtendTermRequest, RegisterStewardRequest, StewardDetailResponse,
    StewardSummaryResponse, UpdateStatusRequest,
};
use crate::identity_mgr::DeviceInfo;
use crate::notification_store::{InAppNotification, Platform};

// Member-shell surface (handlers live in the governance app crate, mounted
// by this gateway under /v1/gov — see configure_governance in server.rs).
// Receipt types come via the app crate's re-export, not icn_governance
// directly: the meaning-firewall ratchets pin this crate's direct
// icn_governance references (see icn-core/src/meaning_firewall.rs).
use icn_governance_actor::{ActionItemCompletionReceipt, ActionItemTransition};

use icn_governance_actor::http::models::{
    ActionCard, ActionCardActionKind, ActionCardRiskLevel, ActionCardScope, ActionCardSourceKind,
    ActionCardsResponse, DeliberationDecisionResponse, DeliberationMeetingResponse,
    DispatchEvidenceResponse, EvidenceReadFailedReason, GovernanceEvidenceReadFailedResponse,
    InstitutionalEffectResponse, PendingPublishOrigin, PendingPublishProvenance,
    PendingPublishReceiptCategory, PendingPublishReceiptExpectation, PendingPublishRiskLevel,
    PendingPublishRow, PendingPublishRowKind, PendingPublishRowStatus,
    PendingPublishSummaryResponse, ProposalDeliberationResponse, ProposalEffectsResponse,
    ReconciledEffectResponse, StandingDomainMembership, StandingResponse, StandingRoleAssignment,
};

/// OpenAPI documentation for ICN Gateway
#[derive(OpenApi)]
#[openapi(
    servers((
        url = "/v1",
        description = "Gateway API base path (all routes are mounted under /v1)"
    )),
    paths(
        crate::api::federation::get_topology,
        crate::api::federation::propose_clearing_adoption,
        // Member-shell surface (docs/dev/openapi-member-surface-gaps.md):
        // the routes a member-facing shell needs for the core loop
        // standing → action card → discharge → receipt.
        icn_governance_actor::http::handlers::get_my_standing,
        icn_governance_actor::http::handlers::get_my_action_cards,
        icn_governance_actor::http::handlers::get_my_pending_publish_summary,
        icn_governance_actor::http::handlers::get_action_item_completion_receipt,
        icn_governance_actor::http::handlers::close_proposal,
        // Proposal evidence-read routes (docs/api/GOVERNANCE_EVIDENCE_READ_ROUTES.md).
        icn_governance_actor::http::handlers::list_proposal_effects,
        icn_governance_actor::http::handlers::get_proposal_deliberation,
    ),
    modifiers(&SecurityAddon),
    info(
        title = "ICN Gateway API",
        version = "0.1.0",
        description = "REST and WebSocket API for the Intercooperative Network\n\n\
        ## Overview\n\n\
        The ICN Gateway provides a RESTful API for cooperative applications to interact with \
        the Intercooperative Network. Features include:\n\n\
        - **Identity**: DID-based identity management with multi-device support\n\
        - **Cooperatives**: Create and manage cooperatives with member management\n\
        - **Ledger**: Mutual credit accounting with double-entry bookkeeping\n\
        - **Trust**: Social trust graph with transitive trust computation\n\
        - **Governance**: Democratic proposals and voting\n\
        - **Compute**: Distributed task execution with trust-gated access\n\
        - **Federation**: Cross-federation message routing\n\
        - **Notifications**: Real-time push notifications\n\n\
        ## Authentication\n\n\
        Most endpoints require JWT authentication. Obtain a token via `/v1/auth/challenge` \
        and `/v1/auth/verify` endpoints. Include the token in the `Authorization: Bearer <token>` header.\n\n\
        ## WebSocket\n\n\
        Real-time events are available via WebSocket at `/v1/websocket`. After connecting, \
        send authentication message with your JWT token.",
        contact(
            name = "ICN Project",
            url = "https://github.com/InterCooperative-Network/icn"
        ),
        license(
            name = "MIT OR Apache-2.0",
            url = "https://opensource.org/licenses/MIT"
        )
    ),
    components(
        schemas(
            // Core models
            HealthResponse, ComponentHealth, DetailedHealthResponse, DetailedComponentHealth, HealthStatus,
            // Auth
            ChallengeRequest, ChallengeResponse, VerifyRequest, TokenResponse,
            // Coops
            CreateCoopRequest, AddMemberRequest, UpdateRoleRequest, UpdateSettingsRequest,
            // Ledger
            RecordTransferRequest, AccountStateResponse, AccountDeltaResponse,
            TransactionHistoryEntry, TransactionHistoryResponse, PaginationInfo,
            // Governance
            CreateDomainRequest, CreateProposalRequest, ProposalPayloadRequest,
            OpenProposalRequest, CastVoteRequest, VoteChoiceResponse,
            // Sessions
            CreateSessionRequest, CreateSessionResponse, SessionQrData, SessionStatusResponse,
            // Invites
            CreateInviteRequest, InviteResponse, InviteInfo, InviteListResponse,
            JoinRequest, JoinResponse,
            // Membership
            ApplyMembershipRequest, MembershipActionRequest, CapabilityRequest, RoleRequest,
            BanMemberRequest, RevokeMembershipRequest, MemberResponse,
            // Charter
            CharterSummaryResponse, CharterDetailResponse, FounderResponse, CreateCharterRequest,
            SignCharterRequest, UpdateCharterStatusRequest, FounderDetailResponse, FoundersResponse,
            TimelineEvent, TimelineResponse,
            // Steward
            StewardSummaryResponse, StewardDetailResponse, RegisterStewardRequest, UpdateStatusRequest,
            ExtendTermRequest, BondOperationRequest,
            // Governance Dashboard
            GovernanceDashboard, AmendmentsBreakdown, AppealsBreakdown, ActivityEvent,
            // Devices
            ApiRegisterDeviceRequest, ApiRevokeDeviceRequest, ApiRegisterDeviceResponse, ApiListDevicesResponse,
            // Notifications
            NotifRegisterDeviceRequest, RegisterDeviceResponse,
            ListNotificationsResponse, NotificationCountResponse, MarkReadResponse,
            // Federation
            ProposeAdoptionRequest, ProposeAdoptionResponse,
            FederationTopologyResponse, TopologyNode, TopologyEdge,
            // Member-shell surface (standing, action cards, completion receipt)
            StandingResponse, StandingDomainMembership, StandingRoleAssignment,
            ActionCardsResponse, ActionCard, ActionCardSourceKind, ActionCardActionKind,
            ActionCardScope, ActionCardRiskLevel,
            // Pending-publish preview/review read model (#1728)
            PendingPublishSummaryResponse, PendingPublishRow, PendingPublishOrigin,
            PendingPublishRowKind, PendingPublishRowStatus, PendingPublishRiskLevel,
            PendingPublishProvenance, PendingPublishReceiptExpectation,
            PendingPublishReceiptCategory,
            ActionItemCompletionReceipt, ActionItemTransition,
            // Proposal evidence-read routes (effects, deliberation trail)
            ProposalEffectsResponse, ReconciledEffectResponse, InstitutionalEffectResponse,
            DispatchEvidenceResponse, ProposalDeliberationResponse,
            DeliberationMeetingResponse, DeliberationDecisionResponse,
            GovernanceEvidenceReadFailedResponse, EvidenceReadFailedReason,
            // Shared types
            DeviceInfo, Platform, InAppNotification,
        )
    ),
    tags(
        (name = "health", description = "Health check and readiness endpoints"),
        (name = "auth", description = "Authentication and authorization"),
        (name = "identity", description = "DID-based identity management"),
        (name = "cooperatives", description = "Cooperative creation and membership"),
        (name = "ledger", description = "Mutual credit ledger operations"),
        (name = "trust", description = "Trust graph management"),
        (name = "governance", description = "Democratic governance and voting"),
        (name = "compute", description = "Distributed compute task execution"),
        (name = "federation", description = "Cross-federation routing"),
        (name = "notifications", description = "Push notifications and alerts"),
        (name = "websocket", description = "Real-time event streaming"),
        (name = "membership", description = "Commons membership management"),
        (name = "charter", description = "Charter creation and management"),
        (name = "steward", description = "Steward management and attestations"),
        (name = "devices", description = "Multi-device management"),
    )
)]
pub struct ApiDoc;

/// Registers the `bearer_auth` JWT security scheme that annotated paths
/// reference via `security(("bearer_auth" = []))`. Without this component
/// those references point at an undeclared scheme.
struct SecurityAddon;

impl utoipa::Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "bearer_auth",
            SecurityScheme::Http(
                HttpBuilder::new()
                    .scheme(HttpAuthScheme::Bearer)
                    .bearer_format("JWT")
                    .build(),
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The member-shell surface must stay in the served OpenAPI document
    /// (`/api-docs/openapi.json` is built from this same `ApiDoc` object —
    /// see server.rs). Guards the annotation wiring across the gateway and
    /// the governance app crate.
    #[test]
    fn member_shell_surface_is_documented() {
        let doc = ApiDoc::openapi();
        let paths = &doc.paths.paths;
        for expected in [
            "/gov/me/standing",
            "/gov/me/action-cards",
            "/gov/domains/{domain_id}/action-items/{item_id}/completion-receipt",
        ] {
            assert!(
                paths.contains_key(expected),
                "missing documented path: {expected}"
            );
        }

        let schemas = doc
            .components
            .as_ref()
            .expect("components present")
            .schemas
            .clone();
        for expected in [
            "StandingResponse",
            "ActionCardsResponse",
            "ActionCard",
            "ActionItemCompletionReceipt",
        ] {
            assert!(
                schemas.contains_key(expected),
                "missing registered schema: {expected}"
            );
        }

        let security_schemes = &doc
            .components
            .as_ref()
            .expect("components present")
            .security_schemes;
        assert!(
            security_schemes.contains_key("bearer_auth"),
            "bearer_auth security scheme must be registered"
        );

        // Paths are documented relative to the /v1 mount (Actix scope in
        // server.rs); the server base keeps generated clients on the right
        // URLs.
        let servers = doc.servers.as_ref().expect("servers present");
        assert!(
            servers.iter().any(|s| s.url == "/v1"),
            "server base url /v1 must be declared"
        );
    }

    /// Resolve a local `#/components/schemas/<Name>` reference against the
    /// serialized document; non-reference schemas are returned unchanged.
    fn resolve_schema<'a>(
        doc: &'a serde_json::Value,
        schema: &'a serde_json::Value,
    ) -> &'a serde_json::Value {
        match schema.get("$ref").and_then(|r| r.as_str()) {
            Some(reference) => {
                let name = reference
                    .strip_prefix("#/components/schemas/")
                    .unwrap_or_else(|| panic!("unexpected schema reference: {reference}"));
                &doc["components"]["schemas"][name]
            }
            None => schema,
        }
    }

    fn required_fields(schema: &serde_json::Value) -> Vec<&str> {
        schema["required"]
            .as_array()
            .map(|fields| fields.iter().filter_map(|f| f.as_str()).collect())
            .unwrap_or_default()
    }

    /// The close endpoint answers 503 with two different bodies: the
    /// evidence-initialization refusal (`error` + `reason`) and the
    /// suspension-standing refusal (`error` only, as serialized by
    /// `ApiError::ServiceUnavailable`). The documented contract must admit
    /// both, so generated clients do not require a `reason` that legitimate
    /// standing refusals omit.
    #[test]
    fn close_proposal_503_admits_both_refusal_bodies() {
        let doc = serde_json::to_value(ApiDoc::openapi()).expect("serialize OpenAPI document");
        let schema = &doc["paths"]["/gov/proposals/{proposal_id}/close"]["post"]["responses"]
            ["503"]["content"]["application/json"]["schema"];
        assert!(
            !schema.is_null(),
            "close_proposal 503 must document a JSON body"
        );
        let schema = resolve_schema(&doc, schema);

        // A single (non-union) body is treated as a one-variant union so the
        // assertions below report the contract gap rather than a shape error.
        let variants: Vec<&serde_json::Value> = match schema["oneOf"].as_array() {
            Some(variants) => variants.iter().map(|v| resolve_schema(&doc, v)).collect(),
            None => vec![schema],
        };
        let required: Vec<Vec<&str>> = variants.iter().map(|v| required_fields(v)).collect();

        assert!(
            required
                .iter()
                .any(|r| r.contains(&"error") && !r.contains(&"reason")),
            "close_proposal 503 must admit a standing-refusal body with `error` and no \
             required `reason`; documented variants' required fields: {required:?}"
        );
        assert!(
            required
                .iter()
                .any(|r| r.contains(&"error") && r.contains(&"reason")),
            "close_proposal 503 must still admit the evidence-unavailable body carrying \
             `reason`; documented variants' required fields: {required:?}"
        );

        // `oneOf` requires exactly one match. A `reason`-less variant that
        // admits extra properties would also match the evidence body, so a
        // validating client would reject every evidence refusal.
        if variants.len() > 1 {
            for variant in &variants {
                if !required_fields(variant).contains(&"reason") {
                    assert_eq!(
                        variant["additionalProperties"],
                        serde_json::Value::Bool(false),
                        "the reason-less 503 variant must forbid additional properties, or the \
                         evidence body matches more than one oneOf variant: {variant}"
                    );
                }
            }
        }
    }

    /// The two proposal evidence-read routes are part of the documented
    /// contract (docs/api/GOVERNANCE_EVIDENCE_READ_ROUTES.md): both are
    /// `GET`, bearer-authenticated, answer 200/401/403/404/500/503, and the
    /// 503 body is exactly `{error, reason}` with the single stable reason
    /// `evidence_read_failed`.
    #[test]
    fn evidence_read_routes_document_the_503_contract() {
        let doc = serde_json::to_value(ApiDoc::openapi()).expect("serialize OpenAPI document");
        for (path, ok_schema, message) in [
            (
                "/gov/proposals/{proposal_id}/effects",
                "ProposalEffectsResponse",
                "service unavailable: dispatch evidence could not be read; the request was \
                 not carried out",
            ),
            (
                "/gov/proposals/{proposal_id}/deliberation",
                "ProposalDeliberationResponse",
                "service unavailable: deliberation evidence could not be read; the request \
                 was not carried out",
            ),
        ] {
            let get = &doc["paths"][path]["get"];
            assert!(!get.is_null(), "missing documented GET: {path}");
            assert_eq!(
                get["security"],
                serde_json::json!([{ "bearer_auth": [] }]),
                "{path} must be bearer-authenticated"
            );
            for status in ["200", "401", "403", "404", "500", "503"] {
                assert!(
                    !get["responses"][status].is_null(),
                    "{path} must document {status}"
                );
            }
            // No other status is documented: nothing implied beyond the handlers.
            assert_eq!(
                get["responses"].as_object().map(|r| r.len()),
                Some(6),
                "{path}: unexpected extra documented statuses"
            );

            let ok = &get["responses"]["200"]["content"]["application/json"]["schema"];
            assert_eq!(
                ok["$ref"].as_str(),
                Some(format!("#/components/schemas/{ok_schema}").as_str()),
                "{path}: 200 body"
            );

            let unavailable = &get["responses"]["503"];
            let schema = &unavailable["content"]["application/json"]["schema"];
            assert_eq!(
                schema["$ref"].as_str(),
                Some("#/components/schemas/GovernanceEvidenceReadFailedResponse"),
                "{path}: 503 must be the single evidence-read-failed body, not a union"
            );
            let schema = resolve_schema(&doc, schema);
            let mut required = required_fields(schema);
            required.sort_unstable();
            assert_eq!(required, ["error", "reason"], "{path}: 503 required fields");

            let reason = resolve_schema(&doc, &schema["properties"]["reason"]);
            assert_eq!(
                reason["enum"],
                serde_json::json!(["evidence_read_failed"]),
                "{path}: the reason is exactly the stable value `evidence_read_failed`"
            );

            let description = unavailable["description"].as_str().unwrap_or_default();
            let flattened = description.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(
                flattened.contains(message),
                "{path}: the 503 description must state the fixed message: {flattened}"
            );
        }
    }

    /// The federation topology route is served by the gateway (server.rs wires
    /// `api::federation::get_topology`), so it must also appear in the generated
    /// OpenAPI document along with its response schemas. Otherwise clients using
    /// `/api-docs/openapi.json` or generated SDK types cannot discover or type it.
    #[test]
    fn federation_topology_is_documented() {
        let doc = ApiDoc::openapi();

        assert!(
            doc.paths.paths.contains_key("/federation/topology"),
            "missing documented path: /federation/topology"
        );

        let schemas = doc
            .components
            .as_ref()
            .expect("components present")
            .schemas
            .clone();
        for expected in ["FederationTopologyResponse", "TopologyNode", "TopologyEdge"] {
            assert!(
                schemas.contains_key(expected),
                "missing registered schema: {expected}"
            );
        }
    }
}
