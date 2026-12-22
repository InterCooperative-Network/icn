//! Suspension standing: the one rule every governance write surface applies.
//!
//! A member under an accepted `FreezeMember` holds `Suspended` standing in
//! that cooperative. Suspended members may not submit, open, vote on or
//! delegate in proposals of that domain, and their weight may not flow
//! through a delegation when a proposal there closes. A standing that cannot
//! be read is `Unavailable`, which is never "not suspended": it refuses.
//!
//! The governance HTTP routes and the JSON-RPC methods both decide through
//! this module, so the two surfaces cannot drift into different rules. Each
//! surface keeps its own transport mapping (HTTP 403/503, RPC
//! `PERMISSION_DENIED`/`SERVICE_UNAVAILABLE`) and supplies the standing read
//! (a closure over the cooperative store, wired outside this crate).

use std::collections::HashSet;
use std::future::Future;

use icn_identity::Did;

use crate::{GovernanceDomain, MembershipResolver, MembershipSource};

/// Suspension standing of a principal in a governance domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuspensionStanding {
    /// Standing was established and the principal is not suspended.
    NotSuspended,
    /// Standing was established and the principal is suspended.
    Suspended,
    /// Standing could not be established (store error, undecodable record,
    /// actor gone). Never treated as `NotSuspended`.
    Unavailable,
}

/// Why the member set of a domain could not be established at close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MembersUnavailable {
    /// The domain's members are not in its record (`TrustThreshold`) and no
    /// membership resolver is wired.
    NoResolver,
    /// The membership resolver failed.
    ResolutionFailed(String),
}

/// A governance write refused on suspension grounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StandingRefusal {
    /// `did` is suspended in `domain_id`.
    Suspended { did: Did, domain_id: String },
    /// The standing of `did` in `domain_id` could not be established.
    StandingUnavailable { did: Did, domain_id: String },
    /// The members of `domain_id`, and so who among them is suspended, could
    /// not be established.
    MembersUnavailable {
        domain_id: String,
        cause: MembersUnavailable,
    },
}

impl StandingRefusal {
    /// `true` for a refusal because the standing is known and suspended;
    /// `false` when standing (or the member set) could not be established.
    pub fn is_suspended(&self) -> bool {
        matches!(self, Self::Suspended { .. })
    }
}

impl std::fmt::Display for StandingRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Suspended { did, domain_id } => {
                write!(f, "{did} is suspended in domain {domain_id}")
            }
            Self::StandingUnavailable { did, domain_id } => write!(
                f,
                "suspension standing of {did} in domain {domain_id} could not be established"
            ),
            Self::MembersUnavailable { domain_id, cause } => match cause {
                MembersUnavailable::NoResolver => write!(
                    f,
                    "suspension standing of the members of domain {domain_id} could not be \
                     established (no membership resolver is wired for its trust-derived members)"
                ),
                MembersUnavailable::ResolutionFailed(_) => write!(
                    f,
                    "suspension standing of the members of domain {domain_id} could not be \
                     established (domain members could not be resolved)"
                ),
            },
        }
    }
}

/// May `actor`, whose standing in `domain_id` is `answer`, carry out a
/// governance write there (submit, open, vote, delegate)?
pub fn actor_may_write(
    answer: SuspensionStanding,
    actor: &Did,
    domain_id: &str,
) -> Result<(), StandingRefusal> {
    match answer {
        SuspensionStanding::NotSuspended => Ok(()),
        SuspensionStanding::Suspended => Err(StandingRefusal::Suspended {
            did: actor.clone(),
            domain_id: domain_id.to_string(),
        }),
        SuspensionStanding::Unavailable => Err(StandingRefusal::StandingUnavailable {
            did: actor.clone(),
            domain_id: domain_id.to_string(),
        }),
    }
}

/// The members of `domain` whose weight must not flow through a delegation
/// when one of its proposals closes: every member whose standing is
/// `Suspended`. `Ok(None)` when nobody is excluded.
///
/// The close is not an act on the closer's behalf, so a suspended member is
/// an exclusion, not a refusal. The close is refused when the exclusions
/// cannot be known: any member's standing is `Unavailable`, or the member set
/// of a `TrustThreshold` domain cannot be resolved (resolver failure, or no
/// resolver wired). Tallying without exclusions there would let a suspended
/// member's weight through.
///
/// `standing` reads one member's standing in a domain (by domain id).
pub async fn close_delegation_exclusions<F, Fut>(
    domain: &GovernanceDomain,
    resolver: Option<&dyn MembershipResolver>,
    standing: F,
) -> Result<Option<HashSet<Did>>, StandingRefusal>
where
    F: Fn(Did, String) -> Fut,
    Fut: Future<Output = SuspensionStanding>,
{
    let domain_id = domain.id.0.clone();
    let members = match &domain.config.membership.source {
        MembershipSource::StaticList(members) => members.clone(),
        MembershipSource::TrustThreshold(_) => match resolver {
            Some(resolver) => resolver.resolve_members(domain).map_err(|e| {
                StandingRefusal::MembersUnavailable {
                    domain_id: domain_id.clone(),
                    cause: MembersUnavailable::ResolutionFailed(e.to_string()),
                }
            })?,
            None => {
                return Err(StandingRefusal::MembersUnavailable {
                    domain_id,
                    cause: MembersUnavailable::NoResolver,
                })
            }
        },
    };

    let mut excluded = HashSet::new();
    for member in members {
        match standing(member.clone(), domain_id.clone()).await {
            SuspensionStanding::NotSuspended => {}
            SuspensionStanding::Suspended => {
                excluded.insert(member);
            }
            SuspensionStanding::Unavailable => {
                return Err(StandingRefusal::StandingUnavailable {
                    did: member,
                    domain_id,
                });
            }
        }
    }
    Ok(if excluded.is_empty() {
        None
    } else {
        Some(excluded)
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::{GovernanceConfig, GovernanceDomainId, MembershipConfig};
    use icn_identity::KeyPair;

    const COOP: &str = "standing-coop";

    fn new_did() -> Did {
        KeyPair::generate().unwrap().did().clone()
    }

    fn domain(source: MembershipSource) -> GovernanceDomain {
        let mut config = GovernanceConfig::cooperative_default();
        config.membership = MembershipConfig { source };
        GovernanceDomain::with_id(GovernanceDomainId::new(COOP), COOP.to_string(), config)
    }

    struct Fixed(anyhow::Result<Vec<Did>>);
    impl MembershipResolver for Fixed {
        fn resolve_members(&self, _domain: &GovernanceDomain) -> anyhow::Result<Vec<Did>> {
            match &self.0 {
                Ok(m) => Ok(m.clone()),
                Err(e) => Err(anyhow::anyhow!("{e}")),
            }
        }
    }

    /// `target` reads `answer`, everyone else `NotSuspended`.
    fn one(
        target: &Did,
        answer: SuspensionStanding,
    ) -> impl Fn(Did, String) -> std::future::Ready<SuspensionStanding> {
        let target = target.clone();
        move |did, domain_id| {
            assert_eq!(domain_id, COOP, "standing is read in the closing domain");
            std::future::ready(if did == target {
                answer
            } else {
                SuspensionStanding::NotSuspended
            })
        }
    }

    #[test]
    fn actor_gate_maps_each_standing() {
        let did = new_did();
        assert_eq!(
            actor_may_write(SuspensionStanding::NotSuspended, &did, COOP),
            Ok(())
        );
        let suspended = actor_may_write(SuspensionStanding::Suspended, &did, COOP).unwrap_err();
        assert!(suspended.is_suspended(), "{suspended:?}");
        let unknown = actor_may_write(SuspensionStanding::Unavailable, &did, COOP).unwrap_err();
        assert!(
            matches!(unknown, StandingRefusal::StandingUnavailable { .. }),
            "{unknown:?}"
        );
    }

    #[tokio::test]
    async fn static_close_excludes_suspended_and_refuses_unknown() {
        let (a, b) = (new_did(), new_did());
        let d = domain(MembershipSource::StaticList(vec![a.clone(), b.clone()]));
        let got =
            close_delegation_exclusions(&d, None, one(&b, SuspensionStanding::Suspended)).await;
        assert_eq!(got, Ok(Some(HashSet::from([b.clone()]))));
        let got =
            close_delegation_exclusions(&d, None, one(&b, SuspensionStanding::NotSuspended)).await;
        assert_eq!(got, Ok(None));
        let got =
            close_delegation_exclusions(&d, None, one(&b, SuspensionStanding::Unavailable)).await;
        assert!(
            matches!(got, Err(StandingRefusal::StandingUnavailable { ref did, .. }) if *did == b),
            "{got:?}"
        );
    }

    #[tokio::test]
    async fn trust_threshold_close_needs_a_resolvable_member_set() {
        let b = new_did();
        let d = domain(MembershipSource::TrustThreshold(0.3));
        let none =
            close_delegation_exclusions(&d, None, one(&b, SuspensionStanding::Suspended)).await;
        assert!(
            matches!(
                none,
                Err(StandingRefusal::MembersUnavailable {
                    cause: MembersUnavailable::NoResolver,
                    ..
                })
            ),
            "{none:?}"
        );
        let failing = Fixed(Err(anyhow::anyhow!("trust graph unavailable")));
        let got =
            close_delegation_exclusions(&d, Some(&failing), one(&b, SuspensionStanding::Suspended))
                .await;
        assert!(
            matches!(
                got,
                Err(StandingRefusal::MembersUnavailable {
                    cause: MembersUnavailable::ResolutionFailed(_),
                    ..
                })
            ),
            "{got:?}"
        );
        let resolved = Fixed(Ok(vec![new_did(), b.clone()]));
        let got = close_delegation_exclusions(
            &d,
            Some(&resolved),
            one(&b, SuspensionStanding::Suspended),
        )
        .await;
        assert_eq!(got, Ok(Some(HashSet::from([b]))));
    }
}
