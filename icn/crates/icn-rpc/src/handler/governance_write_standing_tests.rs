//! Suspension standing on the RPC governance writes.
//!
//! `governance.proposal.create`, `.open`, `.close` and `governance.vote.cast`
//! must apply the same institutional restriction as the equivalent HTTP
//! routes: the actor's standing in the jurisdiction (the governance domain the
//! write lands in) is resolved before anything is written. `Suspended` is
//! `PERMISSION_DENIED`, a standing that cannot be established is
//! `SERVICE_UNAVAILABLE`. At close, a suspended member is excluded from
//! delegation expansion and an unknown standing (or an unknown member set)
//! refuses the close. A server with no suspension checker has no suspension
//! authority and keeps its standalone behaviour.
//!
//! Every refusal test checks the double recorded no mutation; every refusal
//! has a not-suspended control showing the same request does mutate.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

use icn_identity::{Did, KeyPair};

use super::*;
use crate::server::SuspensionChecker;

const COOP: &str = "standing-coop";

fn new_did() -> Did {
    KeyPair::generate().unwrap().did().clone()
}

/// The same principal under another spelling (base16 multibase).
fn base16_alias(did: &Did) -> Did {
    let bytes = did.identifier_bytes().unwrap();
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let alias: Did = format!("did:icn:f{hex}").parse().unwrap();
    assert_ne!(alias.as_str(), did.as_str(), "CONTROL: different spelling");
    assert_eq!(&alias, did, "CONTROL: same principal");
    alias
}

/// `GovernanceOps` double: holds domains and proposals, records every write.
#[derive(Clone, Default)]
struct StandingGov {
    domains: Arc<Mutex<Vec<icn_governance::GovernanceDomain>>>,
    proposals: Arc<Mutex<Vec<icn_governance::Proposal>>>,
    fail_get_proposal: Arc<AtomicBool>,
    fail_get_domain: Arc<AtomicBool>,
    created: Arc<Mutex<Vec<String>>>,
    opened: Arc<Mutex<Vec<String>>>,
    votes: Arc<Mutex<Vec<Did>>>,
    /// One entry per close: the delegation exclusions it carried.
    closes: Arc<Mutex<Vec<Option<HashSet<Did>>>>>,
    delegations: Arc<Mutex<Vec<Delegation>>>,
}

impl StandingGov {
    fn add_domain(&self, id: &str, source: icn_governance::MembershipSource) {
        let mut config = icn_governance::GovernanceConfig::cooperative_default();
        config.membership = icn_governance::MembershipConfig { source };
        self.domains
            .lock()
            .unwrap()
            .push(icn_governance::GovernanceDomain::with_id(
                icn_governance::GovernanceDomainId::new(id),
                id.to_string(),
                config,
            ));
    }

    fn add_proposal(&self, domain_id: &str, proposer: &Did) -> String {
        let proposal = icn_governance::Proposal::new(
            icn_governance::GovernanceDomainId::new(domain_id),
            proposer.clone(),
            "A fictional proposal".to_string(),
            "standing test".to_string(),
            ProposalPayload::Text {
                body: "We adopt this fictional statement.".to_string(),
            },
        );
        let id = proposal.id.0.clone();
        self.proposals.lock().unwrap().push(proposal);
        id
    }

    fn writes(&self) -> usize {
        self.created.lock().unwrap().len()
            + self.opened.lock().unwrap().len()
            + self.votes.lock().unwrap().len()
            + self.closes.lock().unwrap().len()
            + self.delegations.lock().unwrap().len()
    }
}

#[async_trait::async_trait]
impl icn_governance::GovernanceOps for StandingGov {
    async fn list_domains(&self) -> anyhow::Result<Vec<icn_governance::GovernanceDomain>> {
        Ok(self.domains.lock().unwrap().clone())
    }
    async fn list_domains_paginated(
        &self,
        _cursor: Option<&str>,
        _limit: usize,
    ) -> anyhow::Result<icn_governance::PaginatedResult<icn_governance::GovernanceDomain>> {
        unimplemented!()
    }
    async fn get_domain(
        &self,
        id: &icn_governance::GovernanceDomainId,
    ) -> anyhow::Result<Option<icn_governance::GovernanceDomain>> {
        if self.fail_get_domain.load(Ordering::SeqCst) {
            anyhow::bail!("injected governance domain read failure");
        }
        Ok(self
            .domains
            .lock()
            .unwrap()
            .iter()
            .find(|d| &d.id == id)
            .cloned())
    }
    async fn list_proposals(&self) -> anyhow::Result<Vec<icn_governance::Proposal>> {
        Ok(self.proposals.lock().unwrap().clone())
    }
    async fn get_proposal(
        &self,
        id: &icn_governance::ProposalId,
    ) -> anyhow::Result<Option<icn_governance::Proposal>> {
        if self.fail_get_proposal.load(Ordering::SeqCst) {
            anyhow::bail!("injected governance proposal read failure");
        }
        Ok(self
            .proposals
            .lock()
            .unwrap()
            .iter()
            .find(|p| &p.id == id)
            .cloned())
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
        domain_id: icn_governance::GovernanceDomainId,
        _title: String,
        _description: String,
        _payload: icn_governance::ProposalPayload,
        _scope: icn_governance::ProposalScope,
    ) -> anyhow::Result<icn_governance::ProposalId> {
        self.created.lock().unwrap().push(domain_id.0);
        Ok(icn_governance::ProposalId::new("created"))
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
        proposal_id: icn_governance::ProposalId,
        _voting_period_seconds: u64,
    ) -> anyhow::Result<()> {
        self.opened.lock().unwrap().push(proposal_id.0);
        Ok(())
    }
    async fn cast_vote(
        &self,
        _proposal_id: icn_governance::ProposalId,
        voter: Did,
        _choice: icn_governance::VoteChoice,
        _comment: Option<String>,
    ) -> anyhow::Result<()> {
        self.votes.lock().unwrap().push(voter);
        Ok(())
    }
    async fn close_proposal(&self, _proposal_id: icn_governance::ProposalId) -> anyhow::Result<()> {
        self.closes.lock().unwrap().push(None);
        Ok(())
    }
    async fn close_proposal_with_suspension(
        &self,
        _proposal_id: icn_governance::ProposalId,
        _eligible_voters: Option<HashSet<Did>>,
        excluded_delegators: Option<HashSet<Did>>,
        _capability_scope: Option<String>,
    ) -> anyhow::Result<()> {
        self.closes.lock().unwrap().push(excluded_delegators);
        Ok(())
    }
    async fn update_domain_membership(
        &self,
        _domain_id: icn_governance::GovernanceDomainId,
        _member: Did,
        _action: icn_governance::MembershipAction,
    ) -> anyhow::Result<()> {
        unimplemented!()
    }
    async fn create_delegation(&self, delegation: Delegation) -> anyhow::Result<()> {
        self.delegations.lock().unwrap().push(delegation);
        Ok(())
    }
    async fn get_delegation(&self, _id: &DelegationId) -> anyhow::Result<Option<Delegation>> {
        unimplemented!()
    }
    async fn get_delegations_from(&self, _delegator: &Did) -> anyhow::Result<Vec<Delegation>> {
        unimplemented!()
    }
    async fn get_delegations_to(&self, _delegate: &Did) -> anyhow::Result<Vec<Delegation>> {
        unimplemented!()
    }
    async fn revoke_delegation(
        &self,
        _id: &DelegationId,
        _revoked_at: icn_governance::Timestamp,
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
    ) -> anyhow::Result<Vec<Did>> {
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

/// Suspension facts keyed by principal and exact domain id; any other
/// (principal, domain) is `NotSuspended`. Counts every consultation.
fn checker(
    facts: Vec<(Did, &'static str, SuspensionStanding)>,
    calls: Arc<AtomicUsize>,
) -> SuspensionChecker {
    Arc::new(move |did, domain_id| {
        calls.fetch_add(1, Ordering::SeqCst);
        let answer = facts
            .iter()
            .find(|(d, dom, _)| *d == did && *dom == domain_id)
            .map(|(_, _, a)| *a)
            .unwrap_or(SuspensionStanding::NotSuspended);
        Box::pin(async move { answer })
    })
}

fn bare_server(gov: &StandingGov, checker: Option<SuspensionChecker>) -> RpcServer {
    let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let mut server = RpcServer::new(addr, Arc::new(KeyPair::generate().unwrap()));
    server.set_governance_handle(gov.clone());
    if let Some(checker) = checker {
        server.set_suspension_checker(checker);
    }
    server
}

fn server(gov: &StandingGov, checker: Option<SuspensionChecker>) -> Arc<RpcServer> {
    Arc::new(bare_server(gov, checker))
}

fn ctx(did: &Did) -> RpcContext {
    RpcContext::new(
        did.clone(),
        None,
        vec!["governance:proposal:write".to_string()],
    )
}

fn code(resp: &RpcResponse) -> Option<i32> {
    resp.error.as_ref().map(|e| e.code)
}

/// A static-list domain `COOP` holding `alice` and `bob`, and one proposal in it.
fn static_fixture() -> (StandingGov, Did, Did, String) {
    let alice = new_did();
    let bob = new_did();
    let gov = StandingGov::default();
    gov.add_domain(
        COOP,
        icn_governance::MembershipSource::StaticList(vec![alice.clone(), bob.clone()]),
    );
    let proposal = gov.add_proposal(COOP, &alice);
    (gov, alice, bob, proposal)
}

// --------------------------------------------------------------- the methods

#[derive(Clone, Copy, Debug)]
enum Write {
    Create,
    Open,
    Vote,
}

async fn write_as(
    which: Write,
    state: &Arc<RpcServer>,
    caller: Option<&Did>,
    domain_id: &str,
    proposal_id: &str,
) -> RpcResponse {
    let ctx = caller.map(ctx);
    match which {
        Write::Create => {
            let params = serde_json::json!({
                "domain_id": domain_id,
                "title": "t",
                "description": "d",
                "payload": { "type": "text", "body": "b" },
            });
            handle_governance_proposal_create(1, &params, state, ctx.as_ref()).await
        }
        Write::Open => {
            let params = serde_json::json!({
                "proposal_id": proposal_id,
                "voting_period_seconds": 3600,
            });
            handle_governance_proposal_open(1, &params, state, ctx.as_ref()).await
        }
        Write::Vote => {
            let params = serde_json::json!({ "proposal_id": proposal_id, "choice": "for" });
            handle_governance_vote_cast(1, &params, state, ctx.as_ref()).await
        }
    }
}

/// `which` by `alice` whose standing in `COOP` is `answer`: (code, writes, checker calls).
async fn actor_write(which: Write, answer: SuspensionStanding) -> (Option<i32>, usize, usize) {
    let (gov, alice, _bob, proposal) = static_fixture();
    let calls = Arc::new(AtomicUsize::new(0));
    let state = server(
        &gov,
        Some(checker(vec![(alice.clone(), COOP, answer)], calls.clone())),
    );
    let resp = write_as(which, &state, Some(&alice), COOP, &proposal).await;
    (code(&resp), gov.writes(), calls.load(Ordering::SeqCst))
}

macro_rules! standing_cases {
    ($($name:ident: $which:expr;)*) => {$(
        mod $name {
            use super::*;

            #[tokio::test]
            async fn suspended_actor_is_permission_denied_and_nothing_is_written() {
                let (code, writes, calls) =
                    actor_write($which, SuspensionStanding::Suspended).await;
                assert_eq!((code, writes), (Some(PERMISSION_DENIED), 0));
                assert!(calls > 0, "the checker must have been consulted");
            }

            #[tokio::test]
            async fn unavailable_standing_is_service_unavailable_and_nothing_is_written() {
                let (code, writes, calls) =
                    actor_write($which, SuspensionStanding::Unavailable).await;
                assert_eq!((code, writes), (Some(SERVICE_UNAVAILABLE), 0));
                assert!(calls > 0, "the checker must have been consulted");
            }

            /// Control: the same request writes when the actor is not suspended.
            #[tokio::test]
            async fn not_suspended_actor_writes() {
                let (code, writes, calls) =
                    actor_write($which, SuspensionStanding::NotSuspended).await;
                assert_eq!((code, writes), (None, 1));
                assert!(calls > 0, "the checker must have been consulted");
            }

            /// A suspension recorded under one spelling of the actor holds
            /// under every spelling the actor authenticates with.
            #[tokio::test]
            async fn suspension_holds_under_an_alias_spelling() {
                let (gov, alice, _bob, proposal) = static_fixture();
                let state = server(
                    &gov,
                    Some(checker(
                        vec![(alice.clone(), COOP, SuspensionStanding::Suspended)],
                        Arc::default(),
                    )),
                );
                let alias = base16_alias(&alice);
                let resp = write_as($which, &state, Some(&alias), COOP, &proposal).await;
                assert_eq!((code(&resp), gov.writes()), (Some(PERMISSION_DENIED), 0));
            }

            /// The jurisdiction is the exact domain of the write: a suspension
            /// in a coop whose id extends it with a colon is another coop.
            #[tokio::test]
            async fn suspension_in_a_colon_extended_coop_is_another_jurisdiction() {
                const SUB: &str = "standing-coop:sub";
                let (gov, alice, bob, _) = static_fixture();
                gov.add_domain(
                    SUB,
                    icn_governance::MembershipSource::StaticList(vec![alice.clone(), bob]),
                );
                let in_coop = gov.add_proposal(COOP, &alice);
                let in_sub = gov.add_proposal(SUB, &alice);
                let state = server(
                    &gov,
                    Some(checker(
                        vec![(alice.clone(), SUB, SuspensionStanding::Suspended)],
                        Arc::default(),
                    )),
                );
                let resp = write_as($which, &state, Some(&alice), COOP, &in_coop).await;
                assert_eq!((code(&resp), gov.writes()), (None, 1), "COOP write proceeds");
                // Non-vacuity: the same actor is refused in the suspending coop.
                let resp = write_as($which, &state, Some(&alice), SUB, &in_sub).await;
                assert_eq!((code(&resp), gov.writes()), (Some(PERMISSION_DENIED), 1));
            }

            /// No suspension checker: no suspension authority exists, so the
            /// write keeps its standalone behaviour.
            #[tokio::test]
            async fn standalone_server_without_a_checker_writes() {
                let (gov, alice, _bob, proposal) = static_fixture();
                let state = server(&gov, None);
                let resp = write_as($which, &state, Some(&alice), COOP, &proposal).await;
                assert_eq!((code(&resp), gov.writes()), (None, 1));
            }
        }
    )*};
}

standing_cases! {
    proposal_create: Write::Create;
    proposal_open: Write::Open;
    vote_cast: Write::Vote;
}

/// An authenticated DID is a necessary credential where a suspension
/// authority exists: without one the actor's standing cannot be resolved.
#[tokio::test]
async fn create_and_open_without_an_authenticated_actor_are_refused_where_suspension_applies() {
    for which in [Write::Create, Write::Open] {
        let (gov, _alice, _bob, proposal) = static_fixture();
        let state = server(&gov, Some(checker(vec![], Arc::default())));
        let resp = write_as(which, &state, None, COOP, &proposal).await;
        assert_eq!(
            (code(&resp), gov.writes()),
            (Some(AUTHENTICATION_REQUIRED), 0),
            "{which:?}"
        );
        // Standalone control: without a suspension authority the
        // unauthenticated write keeps its previous behaviour.
        let (gov, _alice, _bob, proposal) = static_fixture();
        let state = server(&gov, None);
        let resp = write_as(which, &state, None, COOP, &proposal).await;
        assert_eq!((code(&resp), gov.writes()), (None, 1), "{which:?}");
    }
}

/// Open and vote resolve their jurisdiction from the proposal. A proposal
/// that cannot be read leaves the jurisdiction, and so the actor's standing,
/// unknown.
#[tokio::test]
async fn open_and_vote_refused_as_unavailable_when_the_proposal_cannot_be_read() {
    for which in [Write::Open, Write::Vote] {
        let (gov, alice, _bob, proposal) = static_fixture();
        gov.fail_get_proposal.store(true, Ordering::SeqCst);
        let state = server(&gov, Some(checker(vec![], Arc::default())));
        let resp = write_as(which, &state, Some(&alice), COOP, &proposal).await;
        assert_eq!(
            (code(&resp), gov.writes()),
            (Some(SERVICE_UNAVAILABLE), 0),
            "{which:?}"
        );
    }
}

#[tokio::test]
async fn open_and_vote_on_a_proposal_this_node_does_not_hold_are_not_found() {
    for which in [Write::Open, Write::Vote] {
        let (gov, alice, _bob, _) = static_fixture();
        let state = server(&gov, Some(checker(vec![], Arc::default())));
        let resp = write_as(which, &state, Some(&alice), COOP, "no-such-proposal").await;
        assert_eq!(
            (code(&resp), gov.writes()),
            (Some(NOT_FOUND), 0),
            "{which:?}"
        );
    }
}

// --------------------------------------------------------------------- close

async fn close(state: &Arc<RpcServer>, caller: &Did, proposal_id: &str) -> RpcResponse {
    let params = serde_json::json!({ "proposal_id": proposal_id });
    handle_governance_proposal_close(1, &params, state, Some(&ctx(caller))).await
}

/// Close a static-list proposal where `bob`'s standing is `answer`.
async fn close_static(answer: SuspensionStanding) -> (Option<i32>, Vec<Option<HashSet<Did>>>, Did) {
    let (gov, alice, bob, proposal) = static_fixture();
    let state = server(
        &gov,
        Some(checker(vec![(bob.clone(), COOP, answer)], Arc::default())),
    );
    let resp = close(&state, &alice, &proposal).await;
    let closes = gov.closes.lock().unwrap().clone();
    (code(&resp), closes, bob)
}

/// A suspended member's weight must not flow through a delegation at close.
/// The closer's own standing is not the gate: close is not an act on the
/// actor's behalf, so it proceeds with the member excluded.
#[tokio::test]
async fn close_excludes_a_suspended_member() {
    let (code, closes, bob) = close_static(SuspensionStanding::Suspended).await;
    assert_eq!(code, None);
    assert_eq!(closes, vec![Some(HashSet::from([bob]))]);
}

#[tokio::test]
async fn close_refused_as_unavailable_when_a_member_standing_is_unknown() {
    let (code, closes, _) = close_static(SuspensionStanding::Unavailable).await;
    assert_eq!((code, closes.len()), (Some(SERVICE_UNAVAILABLE), 0));
}

/// Control: nobody suspended, the close proceeds with no exclusions.
#[tokio::test]
async fn close_with_no_member_suspended_proceeds_without_exclusions() {
    let (code, closes, _) = close_static(SuspensionStanding::NotSuspended).await;
    assert_eq!((code, closes), (None, vec![None]));
}

/// A member suspended under another spelling is excluded at close.
#[tokio::test]
async fn close_excludes_a_member_suspended_under_an_alias_spelling() {
    let alice = new_did();
    let bob = new_did();
    let gov = StandingGov::default();
    gov.add_domain(
        COOP,
        icn_governance::MembershipSource::StaticList(vec![alice.clone(), base16_alias(&bob)]),
    );
    let proposal = gov.add_proposal(COOP, &alice);
    let state = server(
        &gov,
        Some(checker(
            vec![(bob.clone(), COOP, SuspensionStanding::Suspended)],
            Arc::default(),
        )),
    );
    assert_eq!(code(&close(&state, &alice, &proposal).await), None);
    let closes = gov.closes.lock().unwrap().clone();
    assert_eq!(closes, vec![Some(HashSet::from([bob]))]);
}

/// A suspension in a colon-extended coop is not a suspension in this one.
#[tokio::test]
async fn close_ignores_a_suspension_in_a_colon_extended_coop() {
    let (gov, alice, bob, proposal) = static_fixture();
    let state = server(
        &gov,
        Some(checker(
            vec![(bob, "standing-coop:sub", SuspensionStanding::Suspended)],
            Arc::default(),
        )),
    );
    assert_eq!(code(&close(&state, &alice, &proposal).await), None);
    assert_eq!(gov.closes.lock().unwrap().clone(), vec![None]);
}

#[tokio::test]
async fn close_refused_as_unavailable_when_the_proposal_or_domain_cannot_be_read() {
    let (gov, alice, _bob, proposal) = static_fixture();
    gov.fail_get_proposal.store(true, Ordering::SeqCst);
    let state = server(&gov, Some(checker(vec![], Arc::default())));
    let resp = close(&state, &alice, &proposal).await;
    assert_eq!((code(&resp), gov.writes()), (Some(SERVICE_UNAVAILABLE), 0));

    let (gov, alice, _bob, proposal) = static_fixture();
    gov.fail_get_domain.store(true, Ordering::SeqCst);
    let state = server(&gov, Some(checker(vec![], Arc::default())));
    let resp = close(&state, &alice, &proposal).await;
    assert_eq!((code(&resp), gov.writes()), (Some(SERVICE_UNAVAILABLE), 0));
}

/// A TrustThreshold domain's members are not in the domain record. With no
/// membership resolver wired nobody can say who is suspended, so the close
/// cannot apply exclusions: it is refused, not tallied without them.
#[tokio::test]
async fn trust_threshold_close_without_a_membership_resolver_is_unavailable() {
    let alice = new_did();
    let gov = StandingGov::default();
    gov.add_domain(COOP, icn_governance::MembershipSource::TrustThreshold(0.3));
    let proposal = gov.add_proposal(COOP, &alice);
    let state = server(&gov, Some(checker(vec![], Arc::default())));
    let resp = close(&state, &alice, &proposal).await;
    assert_eq!((code(&resp), gov.writes()), (Some(SERVICE_UNAVAILABLE), 0));
}

/// Standalone: no suspension authority, the close is the plain close.
#[tokio::test]
async fn standalone_close_without_a_checker_is_the_plain_close() {
    let alice = new_did();
    let gov = StandingGov::default();
    gov.add_domain(COOP, icn_governance::MembershipSource::TrustThreshold(0.3));
    let proposal = gov.add_proposal(COOP, &alice);
    let state = server(&gov, None);
    assert_eq!(code(&close(&state, &alice, &proposal).await), None);
    assert_eq!(gov.closes.lock().unwrap().clone(), vec![None]);
}

// ---------------------------------------------------------------- delegation

async fn delegate(state: &Arc<RpcServer>, caller: &Did, scope: &str) -> RpcResponse {
    let params = serde_json::json!({ "delegate": new_did().to_string(), "scope": scope });
    handle_governance_delegation_create(1, &params, state, Some(&ctx(caller))).await
}

/// A proposal the store does not hold has no domain to gate against; the
/// proposal-scoped delegation keeps its established meaning and is created.
#[tokio::test]
async fn proposal_scoped_delegation_for_an_unknown_proposal_is_created() {
    let (gov, alice, _bob, _) = static_fixture();
    let calls = Arc::new(AtomicUsize::new(0));
    let state = server(&gov, Some(checker(vec![], calls.clone())));
    let resp = delegate(&state, &alice, "proposal:no-such-proposal").await;
    assert_eq!((code(&resp), gov.writes()), (None, 1));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "no domain, so no standing read"
    );
}

/// Blanket scope: an unknown standing in any static domain the delegator
/// belongs to refuses the delegation.
#[tokio::test]
async fn blanket_delegation_refused_as_unavailable_when_a_domain_standing_is_unknown() {
    let (gov, alice, _bob, _) = static_fixture();
    let state = server(
        &gov,
        Some(checker(
            vec![(alice.clone(), COOP, SuspensionStanding::Unavailable)],
            Arc::default(),
        )),
    );
    let resp = delegate(&state, &alice, "blanket").await;
    assert_eq!((code(&resp), gov.writes()), (Some(SERVICE_UNAVAILABLE), 0));
    // Control: known standing, the blanket delegation is created.
    let state = server(&gov, Some(checker(vec![], Arc::default())));
    let resp = delegate(&state, &alice, "blanket").await;
    assert_eq!((code(&resp), gov.writes()), (None, 1));
}

// -------------------------------------------------------------------- wiring

/// A governance handle served without a suspension checker would let every
/// governance write through unchecked. That wiring does not serve.
#[tokio::test]
async fn a_server_with_governance_but_no_suspension_checker_refuses_to_run() {
    let gov = StandingGov::default();
    let served = bare_server(&gov, None);
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), served.run()).await;
    assert!(
        matches!(outcome, Ok(Err(_))),
        "run() must refuse a governance wiring without a suspension checker"
    );

    // Control: with a checker installed the same server serves (run() does
    // not return).
    let served = bare_server(&gov, Some(checker(vec![], Arc::default())));
    let outcome = tokio::time::timeout(std::time::Duration::from_millis(300), served.run()).await;
    assert!(outcome.is_err(), "a complete wiring keeps serving");
}

// ------------------------------------------------- TrustThreshold resolution

struct FixedMembers(Result<Vec<Did>, String>);

impl icn_governance::MembershipResolver for FixedMembers {
    fn resolve_members(
        &self,
        _domain: &icn_governance::GovernanceDomain,
    ) -> anyhow::Result<Vec<Did>> {
        self.0.clone().map_err(anyhow::Error::msg)
    }
}

fn trust_threshold_server(
    resolved: Result<Vec<Did>, String>,
    facts: Vec<(Did, &'static str, SuspensionStanding)>,
) -> (StandingGov, Arc<RpcServer>, Did, String) {
    let alice = new_did();
    let gov = StandingGov::default();
    gov.add_domain(COOP, icn_governance::MembershipSource::TrustThreshold(0.3));
    let proposal = gov.add_proposal(COOP, &alice);
    let mut server = bare_server(&gov, Some(checker(facts, Arc::default())));
    server.set_membership_resolver(Arc::new(FixedMembers(resolved)));
    (gov, Arc::new(server), alice, proposal)
}

#[tokio::test]
async fn trust_threshold_close_excludes_a_resolved_suspended_member() {
    let bob = new_did();
    let (gov, state, alice, proposal) = trust_threshold_server(
        Ok(vec![new_did(), bob.clone()]),
        vec![(bob.clone(), COOP, SuspensionStanding::Suspended)],
    );
    assert_eq!(code(&close(&state, &alice, &proposal).await), None);
    assert_eq!(
        gov.closes.lock().unwrap().clone(),
        vec![Some(HashSet::from([bob]))]
    );
}

#[tokio::test]
async fn trust_threshold_close_refused_as_unavailable_when_members_cannot_be_resolved() {
    let (gov, state, alice, proposal) =
        trust_threshold_server(Err("trust graph unavailable".to_string()), vec![]);
    let resp = close(&state, &alice, &proposal).await;
    assert_eq!((code(&resp), gov.writes()), (Some(SERVICE_UNAVAILABLE), 0));
}
