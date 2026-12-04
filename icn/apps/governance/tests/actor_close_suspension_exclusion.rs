//! The governance actor honours close-time delegation exclusions.
//!
//! Both governance write surfaces close through the actor's `GovernanceOps`
//! handle: HTTP via `GovernanceManager::close_proposal_with_suspension`, RPC
//! directly. Each computes the set of suspended members whose weight must not
//! flow through a delegation and passes it to the handle. These tests drive
//! the production `GovernanceActor` (real sled store) and pin that the set
//! reaches the tally: a suspended member's delegated weight is not counted.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashSet;
use std::sync::Arc;

use icn_gossip::{AccessControl, GossipActor, Topic};
use icn_governance::{
    Delegation, DelegationScope, GovernanceDomainId, GovernanceOps, GovernanceParams,
    MembershipConfig, ProposalId, ProposalPayload, ProposalScope, ProposalState,
    StaticMembershipResolver, VoteChoice,
};
use icn_governance_actor::{actor::GovernanceActor, manager::GovernanceManager};
use icn_identity::{Did, IdentityBundle};
use icn_store::SledStore;

struct Node {
    _dir: tempfile::TempDir,
    handle: icn_governance_actor::actor::GovernanceHandle,
    manager: GovernanceManager,
    did: Did,
}

async fn node() -> Node {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(SledStore::open(dir.path().join("governance")).unwrap());
    let did = IdentityBundle::generate().unwrap().did().clone();
    let gossip = GossipActor::spawn(did.clone(), None);
    gossip.write().await.create_topic(Topic::new(
        "governance:proposal".to_string(),
        AccessControl::Public,
    ));
    let handle = GovernanceActor::spawn(
        did.clone(),
        store,
        gossip,
        Arc::new(StaticMembershipResolver::new()),
        None,
        None,
    )
    .await
    .unwrap();
    handle.declare_evidence_not_provisioned();
    let manager = GovernanceManager::with_handle(
        Arc::new(handle.clone()) as Arc<dyn GovernanceOps + Send + Sync>
    );
    Node {
        _dir: dir,
        handle,
        manager,
        did,
    }
}

fn new_did() -> Did {
    IdentityBundle::generate().unwrap().did().clone()
}

/// Four members: the node (votes for), `delegator` (delegates to the node,
/// does not vote), `against` (votes against), and an abstaining non-voter.
/// Approval threshold 60%: with the delegated weight the proposal passes
/// (2 for, 1 against); without it, it fails (1 for, 1 against).
async fn delegated_majority() -> (Node, ProposalId, Did) {
    let n = node().await;
    let delegator = new_did();
    let against = new_did();
    let domain = GovernanceDomainId("exclusion-coop".to_string());
    n.manager
        .create_domain(
            domain.clone(),
            "exclusion-coop".to_string(),
            "cooperative_default".to_string(),
            GovernanceParams::new(25, 60, 3600),
            MembershipConfig::static_list(vec![
                n.did.clone(),
                delegator.clone(),
                against.clone(),
                new_did(),
            ]),
        )
        .await
        .unwrap();
    n.manager
        .create_delegation(Delegation::new(
            delegator.clone(),
            n.did.clone(),
            DelegationScope::Domain(domain.clone()),
        ))
        .await
        .unwrap();
    let id = n
        .manager
        .create_proposal(
            ProposalId("_ignored".to_string()),
            domain,
            n.did.clone(),
            "A fictional proposal".to_string(),
            "exclusion test".to_string(),
            ProposalPayload::Text {
                body: "We adopt this fictional statement.".to_string(),
            },
            ProposalScope::Local,
        )
        .await
        .unwrap();
    n.manager.open_proposal(id.clone(), 3600).await.unwrap();
    n.manager
        .cast_vote(id.clone(), n.did.clone(), VoteChoice::For, None)
        .await
        .unwrap();
    n.manager
        .cast_vote(id.clone(), against, VoteChoice::Against, None)
        .await
        .unwrap();
    (n, id, delegator)
}

async fn state(n: &Node, id: &ProposalId) -> ProposalState {
    n.handle.get_proposal(id).await.unwrap().unwrap().state
}

/// Control: with no exclusions the delegated weight counts and decides.
#[tokio::test]
async fn delegated_weight_decides_the_close_when_nobody_is_excluded() {
    let (n, id, _) = delegated_majority().await;
    n.handle
        .close_proposal_with_suspension(id.clone(), None, None, None)
        .await
        .unwrap();
    let state = state(&n, &id).await;
    assert!(matches!(state, ProposalState::Accepted { .. }), "{state:?}");
}

/// An excluded (suspended) delegator's weight must not reach the tally.
#[tokio::test]
async fn an_excluded_delegator_weight_does_not_reach_the_tally() {
    let (n, id, delegator) = delegated_majority().await;
    n.handle
        .close_proposal_with_suspension(id.clone(), None, Some(HashSet::from([delegator])), None)
        .await
        .unwrap();
    let state = state(&n, &id).await;
    assert!(matches!(state, ProposalState::Rejected { .. }), "{state:?}");
}

/// The HTTP surface closes through the manager, which forwards to the same
/// handle: the exclusion must reach the tally on that path too.
#[tokio::test]
async fn an_excluded_delegator_is_excluded_through_the_manager() {
    let (n, id, delegator) = delegated_majority().await;
    n.manager
        .close_proposal_with_suspension(id.clone(), None, Some(HashSet::from([delegator])), None)
        .await
        .unwrap();
    let state = state(&n, &id).await;
    assert!(matches!(state, ProposalState::Rejected { .. }), "{state:?}");
}
