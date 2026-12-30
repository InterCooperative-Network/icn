//! Characterize the two existing majority evaluators. The discrepancy is a
//! review input, not a policy choice. This does not exercise actor transport.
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
                decision_mode: DecisionMode::Majority,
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
    let profile = GovernanceProfile::cooperative_default().evaluate_with_mode(
        &tally,
        ProposalThresholds::new(quorum, approval),
        members.len(),
        DecisionMode::Majority,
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
    // quorum %, approval %, ballots, standalone manager, majority profile.
    for (quorum, approval, votes, manager, profile) in [
        (75, 50, &[For, For][..], NoQuorum, NoQuorum),
        (50, 50, &[For, For], Accepted, Accepted),
        (75, 50, &[For, For, Abstain], Accepted, Accepted),
        (50, 50, &[For, Against], Accepted, Rejected),
        (50, 51, &[For, Against], Rejected, Rejected),
        // At 51% this is not a tie. Only the approval denominator changes.
        (75, 51, &[For, Abstain, Abstain], Accepted, Rejected),
        (75, 51, &[For, Against, Against], Rejected, Rejected),
        (75, 50, &[Abstain, Abstain, Abstain], Rejected, Rejected),
        (75, 50, &[Abstain, Abstain], NoQuorum, NoQuorum),
        (50, 50, &[], NoQuorum, NoQuorum),
    ] {
        assert_eq!(
            compare(&members, quorum, approval, votes).await?,
            (manager, profile),
            "{votes:?} at {quorum}% quorum and {approval}% approval"
        );
    }
    Ok(())
}
