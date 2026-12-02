//! Governance-originated Commons reads and writes, routed through
//! [`DomainJurisdiction`].
//!
//! Every site here addresses the Commons jurisdiction of a governance domain.
//! The domain is resolved from the governance store first, and the jurisdiction
//! is then exactly the resolved domain id (see [`DomainJurisdiction`]): no
//! prefix is added, stripped or parsed. A domain id that names no governance
//! domain has no governance-side jurisdiction, so it confers no standing and
//! receives no governance-originated status change.

use std::sync::Arc;

use icn_governance::{DomainJurisdiction, GovernanceDomainId};
use icn_identity::{Did, MembershipStatus};

use crate::commons_mgr::CommonsManager;
use crate::governance_mgr::GovernanceManager;

/// Resolve `domain_id` to the jurisdiction of an existing governance domain.
///
/// `Ok(None)` means no domain has exactly this id. A store error is returned
/// as such and is never mapped to "not a domain".
pub(crate) async fn resolve_domain_jurisdiction(
    governance: &GovernanceManager,
    domain_id: &str,
) -> anyhow::Result<Option<DomainJurisdiction>> {
    let requested = GovernanceDomainId::new(domain_id);
    let found = governance.get_domain(&requested).await?;
    Ok(DomainJurisdiction::resolved(&requested, found.as_ref()))
}

/// Whether `did` holds active `Member` standing in the Commons jurisdiction of
/// governance domain `domain_id`. Fails closed: an unknown domain, a store
/// error or a missing holder record all answer `false`.
pub(crate) async fn has_member_standing(
    commons: &CommonsManager,
    governance: &GovernanceManager,
    did: &Did,
    domain_id: &str,
) -> bool {
    let jurisdiction = match resolve_domain_jurisdiction(governance, domain_id).await {
        Ok(Some(jurisdiction)) => jurisdiction,
        Ok(None) => return false,
        Err(e) => {
            tracing::warn!(
                error = %e,
                domain_id = %domain_id,
                "member standing: governance domain lookup failed; denying"
            );
            return false;
        }
    };
    let Ok(Some(holder)) = commons.get_holder_by_did(did).await else {
        return false;
    };
    let holder_id = hex::encode(holder.id());
    let Ok(affiliations) = commons.list_affiliations(&holder_id).await else {
        return false;
    };
    affiliations.iter().any(|a| {
        jurisdiction.is_jurisdiction(&a.jurisdiction_id)
            && a.membership_status == MembershipStatus::Member
    })
}

/// The member-standing checker wired into the governance HTTP context.
pub(crate) fn member_standing_checker(
    commons: Arc<CommonsManager>,
    governance: Arc<GovernanceManager>,
) -> icn_governance_actor::http::configure::MemberStandingChecker {
    Arc::new(move |did, domain_id| {
        let commons = commons.clone();
        let governance = governance.clone();
        Box::pin(async move { has_member_standing(&commons, &governance, &did, &domain_id).await })
    })
}

/// What a governance-originated Commons status change did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DomainCommonsStatusOutcome {
    /// The affiliation in the domain's jurisdiction now has the requested status.
    Updated,
    /// The member has no Commons holder record; nothing to change.
    NotEnrolled,
    /// No governance domain has exactly this id; nothing was written.
    NotAGovernanceDomain,
    /// A lookup or the write failed; the message says which.
    Failed(String),
}

/// Set `member`'s affiliation status in the Commons jurisdiction of governance
/// domain `domain_id` (the FreezeMember / UnfreezeMember side effect).
pub(crate) async fn set_domain_commons_status(
    commons: &CommonsManager,
    governance: &GovernanceManager,
    domain_id: &str,
    member: &Did,
    status: MembershipStatus,
) -> DomainCommonsStatusOutcome {
    let jurisdiction = match resolve_domain_jurisdiction(governance, domain_id).await {
        Ok(Some(jurisdiction)) => jurisdiction,
        Ok(None) => return DomainCommonsStatusOutcome::NotAGovernanceDomain,
        Err(e) => {
            return DomainCommonsStatusOutcome::Failed(format!(
                "governance domain lookup failed: {e}"
            ))
        }
    };
    match commons.get_holder_by_did(member).await {
        Ok(Some(holder)) => {
            let holder_id = hex::encode(holder.id());
            match commons
                .update_affiliation_status(&holder_id, &jurisdiction.jurisdiction_id(), status)
                .await
            {
                Ok(()) => DomainCommonsStatusOutcome::Updated,
                Err(e) => DomainCommonsStatusOutcome::Failed(format!(
                    "affiliation status update failed: {e}"
                )),
            }
        }
        Ok(None) => DomainCommonsStatusOutcome::NotEnrolled,
        Err(e) => DomainCommonsStatusOutcome::Failed(format!("commons holder lookup failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use icn_governance::{GovernanceParams, MembershipConfig};
    use icn_identity::{JurisdictionId, KeyPair};

    async fn governance_with_domains(ids: &[&str]) -> Arc<GovernanceManager> {
        let governance = Arc::new(GovernanceManager::new());
        for id in ids {
            governance
                .create_domain(
                    GovernanceDomainId::new(*id),
                    format!("domain {id}"),
                    "cooperative".to_string(),
                    GovernanceParams::new(50, 66, 7 * 86400),
                    MembershipConfig::static_list(vec![]),
                )
                .await
                .unwrap();
        }
        governance
    }

    /// A holder affiliated as `Member` in exactly the listed jurisdictions.
    async fn member_in(commons: &CommonsManager, jurisdictions: &[&str]) -> (Did, String) {
        let kp = KeyPair::generate().unwrap();
        let did = kp.did().clone();
        // A voucher makes the anchor Strong, which joining a jurisdiction requires.
        let voucher = KeyPair::generate().unwrap().did().clone();
        let anchor = commons
            .create_anchor_from_enrollment(&did, Some(&voucher))
            .await
            .unwrap();
        let holder = commons
            .create_holder_from_anchor(&hex::encode(anchor.id()), &did)
            .await
            .unwrap();
        let holder_id = hex::encode(holder.id());
        for j in jurisdictions {
            commons
                .join_jurisdiction(&holder_id, JurisdictionId::new(*j), vec![])
                .await
                .unwrap();
            commons
                .update_affiliation_status(
                    &holder_id,
                    &JurisdictionId::new(*j),
                    MembershipStatus::Member,
                )
                .await
                .unwrap();
        }
        (did, holder_id)
    }

    async fn status_in(commons: &CommonsManager, holder_id: &str, j: &str) -> MembershipStatus {
        commons
            .list_affiliations(holder_id)
            .await
            .unwrap()
            .into_iter()
            .find(|a| a.jurisdiction_id.as_str() == j)
            .unwrap()
            .membership_status
    }

    #[tokio::test]
    async fn member_of_prefixed_domain_has_no_standing_in_bare_domain_and_vice_versa() {
        let governance = governance_with_domains(&["x", "coop:x"]).await;
        let commons = Arc::new(CommonsManager::new());
        let (in_prefixed, _) = member_in(&commons, &["coop:x"]).await;
        let (in_bare, _) = member_in(&commons, &["x"]).await;

        let checker = member_standing_checker(commons.clone(), governance.clone());
        assert!(checker(in_prefixed.clone(), "coop:x".into()).await);
        assert!(!checker(in_prefixed, "x".into()).await);
        assert!(checker(in_bare.clone(), "x".into()).await);
        assert!(!checker(in_bare, "coop:x".into()).await);
    }

    #[tokio::test]
    async fn colon_and_non_ascii_domain_ids_match_byte_exactly() {
        let ids = ["coop:a:b", "кооп:日本-ü"];
        let governance = governance_with_domains(&ids).await;
        let commons = Arc::new(CommonsManager::new());
        let (did, _) = member_in(&commons, &ids).await;
        let checker = member_standing_checker(commons.clone(), governance.clone());
        for id in ids {
            assert!(checker(did.clone(), id.into()).await, "{id}");
        }
        // Truncations and prefix-stripped spellings are other jurisdictions.
        for other in ["coop:a", "a:b", "кооп", "日本-ü"] {
            assert!(!checker(did.clone(), other.into()).await, "{other}");
        }
    }

    #[tokio::test]
    async fn no_standing_through_a_jurisdiction_that_names_no_domain() {
        // Affiliated as Member in jurisdiction `x`, but no domain `x` exists:
        // a governance gate never fabricates a jurisdiction for it.
        let governance = governance_with_domains(&["coop:x"]).await;
        let commons = Arc::new(CommonsManager::new());
        let (did, _) = member_in(&commons, &["x"]).await;
        let checker = member_standing_checker(commons.clone(), governance.clone());
        assert!(!checker(did, "x".into()).await);
    }

    #[tokio::test]
    async fn freeze_and_unfreeze_address_only_the_exact_domain_jurisdiction() {
        let governance = governance_with_domains(&["x", "coop:x"]).await;
        let commons = Arc::new(CommonsManager::new());
        let (did, holder_id) = member_in(&commons, &["x", "coop:x"]).await;

        let out = set_domain_commons_status(
            &commons,
            &governance,
            "coop:x",
            &did,
            MembershipStatus::Suspended,
        )
        .await;
        assert_eq!(out, DomainCommonsStatusOutcome::Updated);
        assert_eq!(
            status_in(&commons, &holder_id, "coop:x").await,
            MembershipStatus::Suspended
        );
        assert_eq!(
            status_in(&commons, &holder_id, "x").await,
            MembershipStatus::Member
        );

        let out = set_domain_commons_status(
            &commons,
            &governance,
            "coop:x",
            &did,
            MembershipStatus::Member,
        )
        .await;
        assert_eq!(out, DomainCommonsStatusOutcome::Updated);
        assert_eq!(
            status_in(&commons, &holder_id, "coop:x").await,
            MembershipStatus::Member
        );
    }

    #[tokio::test]
    async fn status_change_for_a_non_domain_writes_nothing() {
        let governance = governance_with_domains(&[]).await;
        let commons = Arc::new(CommonsManager::new());
        let (did, holder_id) = member_in(&commons, &["x"]).await;
        let out = set_domain_commons_status(
            &commons,
            &governance,
            "x",
            &did,
            MembershipStatus::Suspended,
        )
        .await;
        assert_eq!(out, DomainCommonsStatusOutcome::NotAGovernanceDomain);
        assert_eq!(
            status_in(&commons, &holder_id, "x").await,
            MembershipStatus::Member
        );
    }

    #[tokio::test]
    async fn status_change_for_unenrolled_member_is_a_no_op() {
        let governance = governance_with_domains(&["x"]).await;
        let commons = Arc::new(CommonsManager::new());
        let stranger = KeyPair::generate().unwrap().did().clone();
        let out = set_domain_commons_status(
            &commons,
            &governance,
            "x",
            &stranger,
            MembershipStatus::Suspended,
        )
        .await;
        assert_eq!(out, DomainCommonsStatusOutcome::NotEnrolled);
    }
}
