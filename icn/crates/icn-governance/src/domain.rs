//! Governance domain - the decision space for a community

use crate::actor_model::{
    check_no_legacy_membership, ActorModelError, HumanActorModel, LegacyRailOp,
};
use crate::config::GovernanceConfig;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Unique identifier for a governance domain
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GovernanceDomainId(pub String);

impl GovernanceDomainId {
    /// Create a new domain ID from a string
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// Generate a random domain ID
    pub fn generate() -> Self {
        Self(Uuid::new_v4().to_string())
    }
}

impl std::fmt::Display for GovernanceDomainId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A governance domain represents a decision space for a community
///
/// Examples: a cooperative, a working group, a project team
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "GovernanceDomainWire")]
pub struct GovernanceDomain {
    /// Unique identifier for this domain
    pub id: GovernanceDomainId,

    /// Human-readable name (e.g., "Tech Workers Coop")
    pub name: String,

    /// Optional description
    pub description: Option<String>,

    /// Governance configuration (rules, membership, etc.)
    pub config: GovernanceConfig,

    /// When this domain was created (Unix timestamp)
    pub created_at: u64,

    /// When this domain was last updated
    pub updated_at: u64,

    /// Which kind of human actor this domain recognises.
    ///
    /// Absent in serialized domains that predate the field, which load as
    /// [`HumanActorModel::LegacyPrincipalV0`]. Omitted again on serialization
    /// when legacy, so legacy encodings are unchanged. Set only through
    /// [`GovernanceDomain::with_human_actor_model`]; see [`crate::actor_model`].
    #[serde(default, skip_serializing_if = "HumanActorModel::is_legacy")]
    human_actor_model: HumanActorModel,
}

/// Deserialization shape for [`GovernanceDomain`]. Exists so that the
/// mixed-state invariant is checked on every load path (store, gossip,
/// import) rather than only where a caller remembers to.
#[derive(Deserialize)]
struct GovernanceDomainWire {
    id: GovernanceDomainId,
    name: String,
    description: Option<String>,
    config: GovernanceConfig,
    created_at: u64,
    updated_at: u64,
    #[serde(default)]
    human_actor_model: HumanActorModel,
}

impl TryFrom<GovernanceDomainWire> for GovernanceDomain {
    type Error = ActorModelError;

    fn try_from(w: GovernanceDomainWire) -> Result<Self, Self::Error> {
        let domain = Self {
            id: w.id,
            name: w.name,
            description: w.description,
            config: w.config,
            created_at: w.created_at,
            updated_at: w.updated_at,
            human_actor_model: w.human_actor_model,
        };
        domain.check_actor_model_invariant()?;
        Ok(domain)
    }
}

impl GovernanceDomain {
    /// Create a new governance domain
    pub fn new(name: String, config: GovernanceConfig) -> Self {
        let now = icn_time::current_timestamp_secs();

        Self {
            id: GovernanceDomainId::generate(),
            name,
            description: None,
            config,
            created_at: now,
            updated_at: now,
            human_actor_model: HumanActorModel::default(),
        }
    }

    /// Create a domain with a specific ID (for testing or import)
    pub fn with_id(id: GovernanceDomainId, name: String, config: GovernanceConfig) -> Self {
        let now = icn_time::current_timestamp_secs();

        Self {
            id,
            name,
            description: None,
            config,
            created_at: now,
            updated_at: now,
            human_actor_model: HumanActorModel::default(),
        }
    }

    /// Set the description
    pub fn with_description(mut self, description: String) -> Self {
        self.description = Some(description);
        self
    }

    /// The domain's human actor model.
    pub fn human_actor_model(&self) -> HumanActorModel {
        self.human_actor_model
    }

    /// Select the human actor model at construction time.
    ///
    /// Refuses (returns `Err`, consuming nothing observable) when the domain
    /// already carries a legacy membership source and `model` is
    /// [`HumanActorModel::ContextSubjectV1`]. There is no in-place switch for
    /// an existing domain: membership is never converted or dropped.
    pub fn with_human_actor_model(
        mut self,
        model: HumanActorModel,
    ) -> Result<Self, ActorModelError> {
        // Leaving Subject mode would re-open the legacy rails on a domain that
        // opted out of them; there is no downgrade path in this slice.
        if self.human_actor_model == HumanActorModel::ContextSubjectV1
            && model != HumanActorModel::ContextSubjectV1
        {
            return Err(ActorModelError::ModeChangeRefused {
                domain: self.id.0.clone(),
            });
        }
        self.human_actor_model = model;
        self.check_actor_model_invariant()?;
        Ok(self)
    }

    /// Verify the mixed-state invariant: a Subject-mode domain holds no legacy
    /// membership source.
    pub fn check_actor_model_invariant(&self) -> Result<(), ActorModelError> {
        match self.human_actor_model {
            HumanActorModel::LegacyPrincipalV0 => Ok(()),
            HumanActorModel::ContextSubjectV1 => {
                check_no_legacy_membership(&self.id.0, &self.config.membership.source)
            }
        }
    }

    /// Refuse a legacy Principal-rail operation on a Subject-mode domain.
    ///
    /// Call this **before** any mutation, persistence write, event emission or
    /// authorization decision. Legacy domains always pass.
    pub fn require_legacy_rail(&self, op: LegacyRailOp) -> Result<(), ActorModelError> {
        match self.human_actor_model {
            HumanActorModel::LegacyPrincipalV0 => Ok(()),
            HumanActorModel::ContextSubjectV1 => Err(ActorModelError::LegacyRailRefused {
                domain: self.id.0.clone(),
                op,
            }),
        }
    }

    /// Update the governance configuration.
    ///
    /// On a Subject-mode domain the new configuration must also satisfy the
    /// mixed-state invariant; otherwise nothing is changed.
    pub fn update_config(&mut self, config: GovernanceConfig) -> Result<(), ActorModelError> {
        if self.human_actor_model == HumanActorModel::ContextSubjectV1 {
            check_no_legacy_membership(&self.id.0, &config.membership.source)?;
        }
        self.config = config;
        self.updated_at = icn_time::current_timestamp_secs();
        Ok(())
    }
}

/// The Commons jurisdiction of a governance domain.
///
/// The correspondence is the identity on bytes: the jurisdiction id **is** the
/// governance domain id, copied verbatim. No prefix is added, stripped or
/// parsed in either direction, so domain `x` and domain `coop:x` (both legal
/// domain ids) are two distinct jurisdictions and stay distinct.
///
/// The field is private. A value is obtained only from a [`GovernanceDomain`]
/// row, i.e. from a domain the caller actually resolved; use
/// [`DomainJurisdiction::resolved`] when holding a lookup result, which also
/// refuses a lookup that returned a different domain than the one requested.
/// Reverse resolution (jurisdiction → domain) is an exact-key lookup, see
/// [`DomainJurisdiction::reverse_lookup_key`] and
/// [`DomainJurisdiction::resolve_reverse`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DomainJurisdiction {
    domain: GovernanceDomainId,
}

/// Outcome of resolving a Commons jurisdiction back to a governance domain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JurisdictionDomain {
    /// The jurisdiction id is, byte for byte, the id of an existing domain.
    GovernanceDomain(DomainJurisdiction),
    /// No governance domain has exactly this id. The jurisdiction confers no
    /// governance-domain authority; it is never re-read under another spelling.
    NotAGovernanceDomain,
}

impl DomainJurisdiction {
    /// The jurisdiction of a resolved domain row.
    pub fn of(domain: &GovernanceDomain) -> Self {
        Self {
            domain: domain.id.clone(),
        }
    }

    /// Build from the result of looking up `requested`.
    ///
    /// Returns `None` when the domain does not exist, or when the lookup
    /// returned a row whose id is not exactly `requested`.
    pub fn resolved(
        requested: &GovernanceDomainId,
        found: Option<&GovernanceDomain>,
    ) -> Option<Self> {
        match found {
            Some(domain) if domain.id == *requested => Some(Self::of(domain)),
            _ => None,
        }
    }

    /// The governance domain this jurisdiction belongs to.
    pub fn domain_id(&self) -> &GovernanceDomainId {
        &self.domain
    }

    /// The Commons jurisdiction id: the domain id, byte for byte.
    pub fn jurisdiction_id(&self) -> icn_identity::JurisdictionId {
        icn_identity::JurisdictionId::new(self.domain.0.clone())
    }

    /// Whether `jurisdiction` is exactly this domain's jurisdiction.
    pub fn is_jurisdiction(&self, jurisdiction: &icn_identity::JurisdictionId) -> bool {
        jurisdiction.as_str() == self.domain.0
    }

    /// The domain key to look up when resolving `jurisdiction` back to a
    /// domain: the jurisdiction id itself, unparsed.
    pub fn reverse_lookup_key(jurisdiction: &icn_identity::JurisdictionId) -> GovernanceDomainId {
        GovernanceDomainId(jurisdiction.as_str().to_owned())
    }

    /// Classify `jurisdiction` given the result of looking up
    /// [`Self::reverse_lookup_key`]. A store error is the caller's to report;
    /// it is not representable here and must not be mapped to either variant.
    pub fn resolve_reverse(
        jurisdiction: &icn_identity::JurisdictionId,
        found: Option<&GovernanceDomain>,
    ) -> JurisdictionDomain {
        match Self::resolved(&Self::reverse_lookup_key(jurisdiction), found) {
            Some(dj) => JurisdictionDomain::GovernanceDomain(dj),
            None => JurisdictionDomain::NotAGovernanceDomain,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_domain_creation() {
        let config = GovernanceConfig::cooperative_default();
        let domain = GovernanceDomain::new("Test Coop".to_string(), config);

        assert_eq!(domain.name, "Test Coop");
        assert!(domain.description.is_none());
        assert!(domain.created_at > 0);
        assert_eq!(domain.created_at, domain.updated_at);
    }

    #[test]
    fn test_domain_with_description() {
        let config = GovernanceConfig::cooperative_default();
        let domain = GovernanceDomain::new("Test Coop".to_string(), config)
            .with_description("A test cooperative".to_string());

        assert_eq!(domain.description, Some("A test cooperative".to_string()));
    }

    #[test]
    fn test_domain_id_display() {
        let id = GovernanceDomainId::new("test-domain");
        assert_eq!(format!("{id}"), "test-domain");
    }

    // ---- Domain ↔ Commons jurisdiction correspondence ----

    fn domain_with_id(id: &str) -> GovernanceDomain {
        GovernanceDomain::with_id(
            GovernanceDomainId::new(id),
            format!("domain {id}"),
            GovernanceConfig::cooperative_default(),
        )
    }

    #[test]
    fn jurisdiction_is_the_domain_id_byte_for_byte() {
        for id in [
            "x",
            "coop:x",
            "coop:a:b",
            "a:b:c:",
            "coöp-ünïcode_日本",
            "x ",
        ] {
            let dj = DomainJurisdiction::of(&domain_with_id(id));
            assert_eq!(dj.jurisdiction_id().as_str().as_bytes(), id.as_bytes());
            assert_eq!(dj.domain_id().0.as_bytes(), id.as_bytes());
            assert!(dj.is_jurisdiction(&icn_identity::JurisdictionId::new(id)));
        }
    }

    #[test]
    fn prefixed_and_bare_domain_ids_are_distinct_jurisdictions() {
        let bare = DomainJurisdiction::of(&domain_with_id("x"));
        let prefixed = DomainJurisdiction::of(&domain_with_id("coop:x"));
        assert_ne!(bare, prefixed);
        assert_ne!(bare.jurisdiction_id(), prefixed.jurisdiction_id());
        assert_eq!(prefixed.jurisdiction_id().as_str(), "coop:x");
        assert_eq!(bare.jurisdiction_id().as_str(), "x");
        assert!(!bare.is_jurisdiction(&prefixed.jurisdiction_id()));
        assert!(!prefixed.is_jurisdiction(&bare.jurisdiction_id()));
        // The prefix convention constructor names neither by accident of
        // parsing: `coop("x")` is exactly the domain `coop:x`, never `x`.
        assert!(!bare.is_jurisdiction(&icn_identity::JurisdictionId::coop("x")));
    }

    #[test]
    fn non_ascii_domain_id_round_trips_exactly() {
        let id = "кооп:日本-ünï_ß";
        let dj = DomainJurisdiction::of(&domain_with_id(id));
        let j = dj.jurisdiction_id();
        assert_eq!(j.as_str(), id);
        let back = DomainJurisdiction::reverse_lookup_key(&j);
        assert_eq!(back.0.as_bytes(), id.as_bytes());
    }

    #[test]
    fn resolved_requires_an_existing_domain_with_the_exact_id() {
        let requested = GovernanceDomainId::new("x");
        assert_eq!(DomainJurisdiction::resolved(&requested, None), None);

        let other = domain_with_id("coop:x");
        assert_eq!(DomainJurisdiction::resolved(&requested, Some(&other)), None);

        let found = domain_with_id("x");
        let dj = DomainJurisdiction::resolved(&requested, Some(&found)).unwrap();
        assert_eq!(dj.domain_id(), &requested);
    }

    #[test]
    fn reverse_lookup_key_is_the_unparsed_jurisdiction() {
        for j in ["coop:x", "community:y", "a:b:c", "x", "кооп:日本"] {
            let key = DomainJurisdiction::reverse_lookup_key(&icn_identity::JurisdictionId::new(j));
            assert_eq!(key.0, j);
        }
    }

    #[test]
    fn reverse_resolution_never_strips_a_prefix() {
        // Only domain `x` exists. The jurisdiction `coop:x` is looked up under
        // its own exact key, finds nothing, and is not a governance domain.
        let only_x = domain_with_id("x");
        let lookup = |key: &GovernanceDomainId| (key.0 == "x").then_some(&only_x);

        let j = icn_identity::JurisdictionId::new("coop:x");
        let key = DomainJurisdiction::reverse_lookup_key(&j);
        assert_eq!(
            DomainJurisdiction::resolve_reverse(&j, lookup(&key)),
            JurisdictionDomain::NotAGovernanceDomain
        );

        // A lookup that hands back a different domain than the exact key is
        // refused, too: `coop:x` is never classified as `x`.
        assert_eq!(
            DomainJurisdiction::resolve_reverse(&j, Some(&only_x)),
            JurisdictionDomain::NotAGovernanceDomain
        );

        let bare = icn_identity::JurisdictionId::new("x");
        let key = DomainJurisdiction::reverse_lookup_key(&bare);
        assert_eq!(
            DomainJurisdiction::resolve_reverse(&bare, lookup(&key)),
            JurisdictionDomain::GovernanceDomain(DomainJurisdiction::of(&only_x))
        );
    }
}
