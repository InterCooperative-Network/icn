//! Both closure paths must agree on the same votes and thresholds.
//! This exercises standalone closure and the actor's evaluator, not transport.
use anyhow::{bail, Context, Result};
use icn_governance::{
    DecisionMode, DecisionOutcome, GovernanceDomainId, GovernanceParams, GovernanceProfile,
    MembershipConfig, MembershipSource, ProposalId, ProposalPayload, ProposalScope, ProposalState,
    ProposalThresholds, VoteChoice, VoteTally,
};
use icn_governance_actor::GovernanceManager;
use icn_identity::{Did, KeyPair};

async fn compare(
    members: &[Did; 4],
    quorum: u8,
    approval: u8,
    votes: &[VoteChoice],
    decision_mode: DecisionMode,
    max_objections: Option<u8>,
) -> Result<(DecisionOutcome, DecisionOutcome)> {
    let manager = GovernanceManager::new();
    let domain = GovernanceDomainId::new("alpha-close");
    manager
        .create_domain(
            domain.clone(),
            "Example assembly".into(),
            "default".into(),
            GovernanceParams {
                quorum_percentage: quorum,
                approval_threshold_percentage: approval,
                voting_period_seconds: 86400,
                require_deliberation: false,
                decision_mode,
                max_objections,
                ..GovernanceParams::default()
            },
            MembershipConfig {
                source: MembershipSource::StaticList(members.to_vec()),
            },
        )
        .await?;
    let id = manager
        .create_proposal(
            ProposalId("example-motion".into()),
            domain,
            members[0].clone(),
            "Example motion".into(),
            "Review only".into(),
            ProposalPayload::Text {
                body: "Example statement".into(),
            },
            ProposalScope::Local,
        )
        .await?;
    manager.open_proposal(id.clone(), 86400).await?;
    for (member, vote) in members.iter().zip(votes) {
        manager
            .cast_vote(id.clone(), member.clone(), *vote, None)
            .await?;
    }
    let tally = manager.get_vote_tally(&id).await?;
    let count = |choice| votes.iter().filter(|&&v| v == choice).count();
    assert_eq!(
        tally,
        VoteTally::new(
            count(VoteChoice::For),
            count(VoteChoice::Against),
            count(VoteChoice::Abstain)
        )
    );
    let mut thresholds = ProposalThresholds::new(quorum, approval);
    thresholds.max_objections = max_objections;
    let profile = GovernanceProfile::cooperative_default().evaluate_with_mode(
        &tally,
        thresholds,
        members.len(),
        decision_mode,
    )?;
    manager.close_proposal(id.clone()).await?;
    let closed = manager
        .get_proposal(&id)
        .await?
        .context("missing closed proposal")?;
    let standalone = match closed.state {
        ProposalState::NoQuorum { .. } => DecisionOutcome::NoQuorum,
        ProposalState::Rejected { .. } => DecisionOutcome::Rejected,
        ProposalState::Accepted { .. } => DecisionOutcome::Accepted,
        _ => bail!("unexpected closure state"),
    };
    Ok((standalone, profile))
}

#[tokio::test]
async fn same_principals_and_tally_expose_majority_boundaries() -> Result<()> {
    use DecisionOutcome::{Accepted, NoQuorum, Rejected};
    use VoteChoice::{Abstain, Against, For};
    let member = || -> Result<Did> { Ok(KeyPair::generate()?.did().clone()) };
    let members = [member()?, member()?, member()?, member()?];
    // quorum %, approval %, ballots, common outcome.
    for (quorum, approval, votes, expected) in [
        (75, 50, &[For, For][..], NoQuorum),
        (50, 50, &[For, For], Accepted),
        (75, 50, &[For, For, Abstain], Accepted),
        (50, 50, &[For, Against], Rejected),
        (50, 51, &[For, Against], Rejected),
        // Abstentions count for quorum but cannot turn one yes into a no.
        (75, 50, &[For, Against, Abstain], Rejected),
        (76, 50, &[For, For, Abstain], NoQuorum),
        (75, 66, &[For, For, Against], Accepted),
        (75, 67, &[For, For, Against], Rejected),
        (100, 75, &[For, For, For, Against], Rejected),
        (75, 51, &[For, Abstain, Abstain], Accepted),
        (75, 51, &[For, Against, Against], Rejected),
        (75, 50, &[Abstain, Abstain, Abstain], Rejected),
        (75, 50, &[Abstain, Abstain], NoQuorum),
        (50, 50, &[], NoQuorum),
        (75, 0, &[Abstain, Abstain, Abstain], Rejected),
        (100, 100, &[For, For, For, For], Rejected),
    ] {
        assert_eq!(
            compare(
                &members,
                quorum,
                approval,
                votes,
                DecisionMode::Majority,
                None
            )
            .await?,
            (expected.clone(), expected),
            "{votes:?} at {quorum}% quorum and {approval}% approval"
        );
    }
    Ok(())
}

#[tokio::test]
async fn consent_uses_objection_limit_after_quorum() -> Result<()> {
    use DecisionOutcome::{Accepted, NoQuorum, Rejected};
    use VoteChoice::{Abstain, Against, For};
    let member = || -> Result<Did> { Ok(KeyPair::generate()?.did().clone()) };
    let members = [member()?, member()?, member()?, member()?];
    for (limit, votes, expected) in [
        (None, &[For, For, Against][..], Rejected),
        (Some(1), &[For, Against, Abstain], Accepted),
        (Some(1), &[For, Against], NoQuorum),
        (Some(1), &[For, Against, Against], Rejected),
    ] {
        assert_eq!(
            compare(&members, 75, 50, votes, DecisionMode::Consent, limit).await?,
            (expected.clone(), expected),
        );
    }
    Ok(())
}
