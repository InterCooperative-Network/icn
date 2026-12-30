//! Cross-check two existing evaluators on one frozen four-person fixture.
//! The CCL bridge emits a count and an approval ratio. GovernanceProfile
//! consumes percentages. This test does not change the actor's threshold source.
use anyhow::{bail, ensure, Result};
use icn_ccl::schema::bridge::{charter_to_constraints, CharterContext};
use icn_ccl::schema::CclDocument;
use icn_governance::{
    DecisionMode, DecisionOutcome, GovernanceProfile, ProposalThresholds, VoteTally,
};
use icn_kernel_api::authz::ConstraintValue;

const ELIGIBLE: usize = 4;

// Only the two exact, integral fixture quorums are in scope. No general rule
// about fractional head counts, delegated votes or rounding is implied.
fn fixture_thresholds(quorum_clause: &str) -> Result<ProposalThresholds> {
    let yaml = format!(
        r#"schema_version: v0
governance:
  bodies:
    - name: assembly
      composition: all_members
  decisions:
    - name: ordinary
      authority: assembly
      threshold: simple_majority
      {quorum_clause}
"#
    );
    let charter = CclDocument::from_yaml(&yaml)?;
    charter.validate()?;
    let context = CharterContext::new().with_members(ELIGIBLE as u64);
    let fields = charter_to_constraints(&charter, &context)?.custom;
    ensure!(
        fields.get("min_votes_ordinary") == Some(&ConstraintValue::from(0.5_f64)),
        "expected simple majority"
    );
    let count = fields.get("min_quorum_ordinary");
    let percent = if count == Some(&ConstraintValue::from(3.0_f64)) {
        75
    } else if count == Some(&ConstraintValue::from(2.0_f64)) {
        50
    } else {
        bail!("missing or unsupported quorum for four eligible members");
    };
    Ok(ProposalThresholds::new(percent, 50))
}

#[test]
fn changing_only_quorum_changes_the_same_ballots_outcome() -> Result<()> {
    let profile = GovernanceProfile::cooperative_default();
    let strict = fixture_thresholds(r#"quorum: "0.75 * members""#)?;
    let lower = fixture_thresholds(r#"quorum: "0.50 * members""#)?;
    let evaluate = |tally: VoteTally, thresholds| {
        profile.evaluate_with_mode(&tally, thresholds, ELIGIBLE, DecisionMode::Majority)
    };

    let two_yes = VoteTally::new(2, 0, 0);
    assert_eq!(
        evaluate(two_yes.clone(), strict)?,
        DecisionOutcome::NoQuorum
    );
    assert_eq!(evaluate(two_yes, lower)?, DecisionOutcome::Accepted);
    assert_eq!(
        evaluate(VoteTally::new(2, 1, 0), strict)?,
        DecisionOutcome::Accepted
    );
    // Quorum alone cannot pass a tie.
    assert_eq!(
        evaluate(VoteTally::new(1, 1, 0), lower)?,
        DecisionOutcome::Rejected
    );
    Ok(())
}

#[test]
fn unsupported_quorum_does_not_select_a_fallback_in_the_fixture() {
    assert!(fixture_thresholds("").is_err());
    assert!(fixture_thresholds(r#"quorum: "0.625 * members""#).is_err());
}
