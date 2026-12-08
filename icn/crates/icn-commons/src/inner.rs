//! CommonsInner — substrate-type operations extracted from CommonsManager
//!
//! Contains all data-layer methods for:
//! - PersonhoodAnchor management (Layer 0)
//! - CommonsHolderRecord management (Layer 1)
//! - Charter management (Layer 2)
//! - Affiliation/membership management
//! - Steward operations
//! - Revocation operations
//! - Amendment operations
//! - Appeal operations
//!
//! Enrollment session handling and gateway-local DTO methods
//! (e.g. `build_governance_dashboard`) are intentionally kept in the gateway layer,
//! not in CommonsInner.

use anyhow::{bail, Result};
use icn_governance::{
    Amendment, AmendmentChange, AmendmentId, AmendmentStatus, Appeal, AppealEvidence, AppealId,
    AppealOutcome, AppealResponse, Charter, CharterStatus, OrgType, Ratification, StewardRecord,
};
use icn_identity::{
    Affiliation, Anchor, AnchorStatus, CommonsHolderRecord, CommonsRevocationReason, Did,
    EnrollmentPathway, HolderStatus, JurisdictionId, MembershipCapability, MembershipStatus,
    POPAttestation, POPLevel, POPMethod, PersonhoodAnchor, RevocationRecord, RevocationRegistry,
    RevocationScope, RevocationType,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tracing::{info, warn};

use crate::store::{
    AnchorEnrollmentClassification, CommonsListingError, CommonsStore, CommonsStoreBackend,
    HolderMintClassification, StewardPrincipalClassification,
};

/// CommonsInner holds all substrate-type operations for the commons layer.
///
/// Uses CommonsStore for persistent/in-memory storage of:
/// - PersonhoodAnchors (Layer 0)
/// - CommonsHolderRecords (Layer 1)
/// - Charters (Layer 2)
/// - StewardRecords, Amendments, Appeals
///
/// RevocationRegistry is kept separate from the main store.
pub struct CommonsInner {
    /// Storage backend
    store: CommonsStore<Arc<dyn CommonsStoreBackend>>,

    /// Revocation registry (kept separate from main store)
    revocations: RevocationRegistry,
}

impl CommonsInner {
    /// Create a new CommonsInner with the given backend
    pub fn new(backend: Arc<dyn CommonsStoreBackend>) -> Self {
        CommonsInner {
            store: CommonsStore::new(backend),
            revocations: RevocationRegistry::new(),
        }
    }

    /// Get a reference to the underlying store
    pub fn store(&self) -> &CommonsStore<Arc<dyn CommonsStoreBackend>> {
        &self.store
    }

    /// Flush pending writes to durable storage.
    pub fn flush(&self) -> Result<()> {
        self.store.backend().flush()
    }

    // ========== PersonhoodAnchor Operations (Layer 0) ==========

    /// Create a new PersonhoodAnchor from enrollment completion
    ///
    /// This creates a full PersonhoodAnchor with an underlying SDIS Anchor
    /// and an initial POP attestation.
    pub async fn create_anchor_from_enrollment(
        &self,
        did: &Did,
        steward_did: Option<&Did>,
    ) -> Result<PersonhoodAnchor> {
        // Classify before deriving anything. Every value below this point is a
        // durable identity artifact or a function of one — the pseudo-VUI and
        // the placeholder key are derived from the textual spelling, and the
        // anchor id from a fresh random `genesis` — so an existence question
        // asked after them cannot be answered without first minting the thing
        // it is asking about. Refusing here also avoids the orphan the obvious
        // alternative produces: creating the anchor, discovering the principal
        // at the holder step, and leaving a `PersonhoodAnchor` plus two
        // `commons/anchors/by_did/` rows behind with no holder to reach them.
        //
        // Refusal is the whole of the remedy. No spelling is preferred, no
        // anchor is adopted, re-keyed or merged, and no row is rewritten or
        // removed: this stops a *new* duplicate from being created and leaves
        // the disposition of any already-derived duplicate to the migration
        // that owns it.
        match self.store.classify_anchor_enrollment(did)? {
            AnchorEnrollmentClassification::ProvenAbsent => {}
            AnchorEnrollmentClassification::Held { .. } => {
                warn!(
                    target: "commons_audit",
                    action = "anchor_enrollment_refused",
                    reason = "anchor_principal_already_enrolled",
                    "Refusing to enrol a principal that already holds a personhood \
                     anchor under this spelling"
                );
                bail!("anchor_principal_already_enrolled");
            }
            AnchorEnrollmentClassification::SamePrincipalOtherSpelling => {
                warn!(
                    target: "commons_audit",
                    action = "anchor_enrollment_refused",
                    reason = "anchor_principal_already_enrolled",
                    "Refusing to enrol a principal already anchored here under another \
                     textual spelling"
                );
                bail!("anchor_principal_already_enrolled");
            }
            AnchorEnrollmentClassification::Unreadable(defect) => {
                warn!(
                    target: "commons_audit",
                    action = "anchor_enrollment_refused",
                    reason = defect.reason_class(),
                    "Refusing to enrol: the anchor-by-DID namespace cannot be read as \
                     proof that this principal is absent"
                );
                bail!("{}", defect.reason_class());
            }
        }

        // Generate pseudo-VUI from DID (in real SDIS, this comes from ceremony)
        let mut hasher = Sha256::new();
        hasher.update(b"gateway-enrollment-vui:");
        hasher.update(did.as_str().as_bytes());
        let vui_result = hasher.finalize();
        let mut vui = [0u8; 32];
        vui.copy_from_slice(&vui_result);

        // Generate genesis random
        let mut genesis = [0u8; 32];
        use rand::RngCore;
        rand::rng().fill_bytes(&mut genesis);

        // Create the underlying SDIS Anchor
        let pathway = if let Some(did) = steward_did {
            EnrollmentPathway::WebOfTrust {
                vouchers: vec![did.clone()],
                vouched_at: icn_time::current_timestamp_secs(),
            }
        } else {
            EnrollmentPathway::Genesis {
                reason: "Gateway enrollment".to_string(),
            }
        };

        let sdis_anchor = Anchor::from_vui(&vui, pathway, &genesis);
        let anchor_id_bytes = sdis_anchor.id;

        // Create POP attestation
        let (pop_method, pop_level, issuer) = if let Some(steward) = steward_did {
            (
                POPMethod::Sponsored {
                    sponsor_did: steward.clone(),
                },
                POPLevel::Strong,
                steward.clone(),
            )
        } else {
            (
                POPMethod::Genesis {
                    reason: "Gateway enrollment".to_string(),
                },
                POPLevel::Weak,
                did.clone(),
            )
        };

        // SECURITY NOTE: Gateway cannot sign attestations (no private key access).
        // This creates an UNSIGNED attestation suitable for development/testing only.
        // Production requires client-side signing before submission.
        // See: https://github.com/InterCooperative-Network/icn/issues/133
        let attestation = POPAttestation::new(
            &anchor_id_bytes,
            issuer,
            pop_method,
            pop_level,
            Vec::new(), // UNSIGNED - gateway lacks signing capability
            None,       // No expiry
        );
        warn!(
            "Created UNSIGNED attestation for anchor {} - requires client-side signing for production",
            hex::encode(anchor_id_bytes)
        );

        // DEVELOPMENT ONLY: Derive a placeholder key from the DID.
        // Production anchors must provide their actual Ed25519 public key.
        // See: https://github.com/InterCooperative-Network/icn/issues/133
        let mut key_hasher = Sha256::new();
        key_hasher.update(b"gateway-dev-placeholder-key:");
        key_hasher.update(did.as_str().as_bytes());
        let key_result = key_hasher.finalize();
        let mut current_key = [0u8; 32];
        current_key.copy_from_slice(&key_result);
        warn!(
            "Using PLACEHOLDER key for anchor {} - production requires real public key",
            hex::encode(anchor_id_bytes)
        );

        // Create PersonhoodAnchor
        let anchor = PersonhoodAnchor::new(sdis_anchor, attestation, current_key);

        // Check if anchor already exists
        let anchor_id = hex::encode(anchor.id());
        if self.store.get_anchor(&anchor_id)?.is_some() {
            bail!("Anchor already exists: {anchor_id}");
        }

        // Store anchor
        self.store.put_anchor(&anchor)?;

        // Also index by the enrollment DID (which may differ from anchor's internal DID)
        let did_str = did.to_string();
        self.store.put_anchor_did_index(&did_str, &anchor_id)?;

        // Record metrics
        icn_obs::metrics::commons::anchor_created_inc();

        // Audit log
        info!(
            target: "commons_audit",
            action = "anchor_created",
            anchor_id = %anchor_id,
            did = %did_str,
            steward_vouched = steward_did.is_some(),
            "PersonhoodAnchor created"
        );

        Ok(anchor)
    }

    /// Get a PersonhoodAnchor by ID
    pub async fn get_anchor(&self, anchor_id: &str) -> Result<Option<PersonhoodAnchor>> {
        self.store.get_anchor(anchor_id)
    }

    /// Get a PersonhoodAnchor by DID
    pub async fn get_anchor_by_did(&self, did: &Did) -> Result<Option<PersonhoodAnchor>> {
        let did_str = did.to_string();
        self.store.get_anchor_by_did(&did_str)
    }

    /// Update anchor status
    pub async fn update_anchor_status(&self, anchor_id: &str, status: AnchorStatus) -> Result<()> {
        let mut anchor = self
            .store
            .get_anchor(anchor_id)?
            .ok_or_else(|| anyhow::anyhow!("Anchor not found: {anchor_id}"))?;

        anchor.status = status.clone();
        anchor.updated_at = icn_time::current_timestamp_secs();

        self.store.put_anchor(&anchor)?;

        // Record status change metrics
        match &status {
            AnchorStatus::Suspended { .. } => {
                icn_obs::metrics::commons::anchor_suspended_inc("status_update");
            }
            AnchorStatus::Revoked { .. } => {
                icn_obs::metrics::commons::anchor_revoked_inc("status_update");
            }
            _ => {}
        }

        // Audit log
        info!(
            target: "commons_audit",
            action = "anchor_status_updated",
            anchor_id = %anchor_id,
            new_status = ?status,
            "PersonhoodAnchor status updated"
        );

        Ok(())
    }

    /// Add an attestation to an anchor
    pub async fn add_attestation(
        &self,
        anchor_id: &str,
        attestation: POPAttestation,
    ) -> Result<()> {
        let mut anchor = self
            .store
            .get_anchor(anchor_id)?
            .ok_or_else(|| anyhow::anyhow!("Anchor not found: {anchor_id}"))?;

        let method_name = format!("{:?}", attestation.method);
        anchor.add_attestation(attestation);
        self.store.put_anchor(&anchor)?;

        // Record verification metric
        icn_obs::metrics::commons::anchor_verified_inc(&method_name);

        // Audit log
        info!(
            target: "commons_audit",
            action = "attestation_added",
            anchor_id = %anchor_id,
            method = %method_name,
            "POP attestation added to anchor"
        );

        Ok(())
    }

    // ========== CommonsHolderRecord Operations (Layer 1) ==========

    /// Create a CommonsHolderRecord from an anchor
    pub async fn create_holder_from_anchor(
        &self,
        anchor_id: &str,
        did: &Did,
    ) -> Result<CommonsHolderRecord> {
        self.create_holder_from_anchor_with_name(anchor_id, did, None)
            .await
    }

    /// Create a CommonsHolderRecord from an anchor with an optional display name
    pub async fn create_holder_from_anchor_with_name(
        &self,
        anchor_id: &str,
        did: &Did,
        display_name: Option<String>,
    ) -> Result<CommonsHolderRecord> {
        // Verify anchor exists and get its POP level
        let anchor = self
            .get_anchor(anchor_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Anchor not found: {anchor_id}"))?;

        // Convert anchor_id hex string to bytes
        let anchor_bytes: [u8; 32] = hex::decode(anchor_id)?
            .try_into()
            .map_err(|_| anyhow::anyhow!("Invalid anchor_id length"))?;

        // Get the POP level from the anchor (default to Weak if no attestations)
        let pop_level = anchor.pop_level().unwrap_or(POPLevel::Weak);

        // Create holder with baseline Commons Rights
        let mut holder = CommonsHolderRecord::new(anchor_bytes, did.clone(), pop_level);

        // Set display name if provided
        if let Some(name) = display_name {
            holder.display_name = Some(name);
        }

        // Check if holder already exists
        let holder_id = hex::encode(holder.id());
        if self.store.get_holder(&holder_id)?.is_some() {
            bail!("Holder already exists: {holder_id}");
        }

        // Store holder (this also updates DID and anchor indexes)
        self.store.put_holder(&holder)?;

        // Record metrics
        icn_obs::metrics::commons::holder_created_inc();

        // Audit log
        let did_str = did.to_string();
        info!(
            target: "commons_audit",
            action = "holder_created",
            holder_id = %holder_id,
            anchor_id = %anchor_id,
            did = %did_str,
            pop_level = ?pop_level,
            "CommonsHolderRecord created"
        );

        Ok(holder)
    }

    /// Get a CommonsHolderRecord by ID
    pub async fn get_holder(&self, holder_id: &str) -> Result<Option<CommonsHolderRecord>> {
        self.store.get_holder(holder_id)
    }

    /// Get a CommonsHolderRecord by DID
    pub async fn get_holder_by_did(&self, did: &Did) -> Result<Option<CommonsHolderRecord>> {
        let did_str = did.to_string();
        self.store.get_holder_by_did(&did_str)
    }

    /// Update the display name for a holder identified by DID.
    /// If no holder record exists yet, creates a minimal holder record directly.
    ///
    /// The creation half classifies before it mints (#2627 M3). A weak holder's
    /// durable id is derived from the *textual* spelling it is created from,
    /// while the gates that authorize a profile update compare principals
    /// (I7) — so an alternate spelling of an enrolled member arrives here
    /// legitimately, and answering "does this holder exist?" with one exact key
    /// would mint a second durable holder for one member. Absence is therefore
    /// proven against the whole holder-by-DID namespace, and anything short of
    /// a proof refuses.
    ///
    /// Refusal is the whole of the remedy. No spelling is preferred, no holder
    /// is adopted, re-keyed or merged, and no row is rewritten or removed: this
    /// stops a *new* duplicate from being created and leaves the disposition of
    /// any already-derived duplicate to the migration that owns it.
    pub async fn update_display_name(&self, did: &Did, display_name: String) -> Result<()> {
        // A backend read failure while classifying is an error, never absence:
        // it is audited like a refusal, and the error itself is returned
        // unchanged. The audit line carries only the reason class, never the
        // error text, which may quote stored row content. Nothing has been
        // written at this point.
        let classification = self.store.classify_holder_mint(did).inspect_err(|_| {
            warn!(
                target: "commons_audit",
                action = "holder_weak_mint_refused",
                reason = "holder_namespace_read_failed",
                "Refusing to mint a weak holder: the holder namespace could not be \
                 read, so absence of this principal is not proven"
            );
        })?;
        match classification {
            HolderMintClassification::Held(mut holder) => {
                holder.set_display_name(display_name);
                self.store.put_holder(&holder)?;
            }
            HolderMintClassification::ProvenAbsent => {
                // Create a minimal holder record directly (no anchor required).
                // This is used for demo seeding where members don't go through
                // full SDIS enrollment but still need display names.
                //
                // The derivation below is unchanged by M3: altering it would
                // re-key every weak holder already persisted, which is a
                // migration and not a guard.
                let anchor_bytes = crate::store::weak_holder_anchor_id(did);
                let mut holder =
                    CommonsHolderRecord::new(anchor_bytes, did.clone(), POPLevel::Weak);
                holder.set_display_name(display_name);
                self.store.put_holder(&holder)?;
            }
            HolderMintClassification::SamePrincipalOtherSpelling => {
                warn!(
                    target: "commons_audit",
                    action = "holder_weak_mint_refused",
                    reason = "holder_principal_already_indexed",
                    "Refusing to mint a second weak holder for a principal already \
                     named in the holder-by-DID namespace"
                );
                bail!("holder_principal_already_indexed");
            }
            HolderMintClassification::Unreadable(defect) => {
                // Availability cost (S46 CO-1 S1): one unreadable row anywhere
                // under the holder namespace lands every first-time weak mint
                // on this node here (fail-closed), until an operator
                // intervenes. S1 repairs, re-indexes and removes nothing;
                // recovery is a later CO-1 slice or operator procedure. See
                // `classify_holder_mint`.
                warn!(
                    target: "commons_audit",
                    action = "holder_weak_mint_refused",
                    reason = defect.reason_class(),
                    "Refusing to mint a weak holder: the holder-by-DID namespace \
                     cannot be read as proof that this principal is absent"
                );
                bail!("{}", defect.reason_class());
            }
        }
        Ok(())
    }

    /// Get or create a CommonsHolderRecord (idempotent)
    ///
    /// This method provides create-or-get semantics for holders:
    /// - If a holder already exists for this anchor, returns it
    /// - If no holder exists, creates a new one
    ///
    /// This is critical for enrollment idempotency: calling this method
    /// multiple times with the same anchor_id returns the same holder.
    ///
    /// # Arguments
    /// * `anchor_id` - Hex-encoded anchor ID
    /// * `did` - The DID for the holder
    /// * `display_name` - Optional display name (only used if creating new)
    ///
    /// # Returns
    /// The existing or newly created CommonsHolderRecord
    pub async fn get_or_create_holder(
        &self,
        anchor_id: &str,
        did: &Did,
        display_name: Option<String>,
    ) -> Result<CommonsHolderRecord> {
        // First, try to find existing holder by anchor ID
        if let Some(holder) = self.store.get_holder_by_anchor(anchor_id)? {
            info!(
                target: "commons_audit",
                action = "holder_get_or_create_existing",
                holder_id = %hex::encode(holder.id()),
                anchor_id = %anchor_id,
                "Returning existing holder for anchor"
            );
            return Ok(holder);
        }

        // No existing holder, create new one
        // This delegates to create_holder_from_anchor_with_name which handles
        // anchor validation, metrics, and audit logging
        self.create_holder_from_anchor_with_name(anchor_id, did, display_name)
            .await
    }

    /// Update holder status
    pub async fn update_holder_status(&self, holder_id: &str, status: HolderStatus) -> Result<()> {
        let mut holder = self
            .store
            .get_holder(holder_id)?
            .ok_or_else(|| anyhow::anyhow!("Holder not found: {holder_id}"))?;

        holder.status = status.clone();
        holder.updated_at = icn_time::current_timestamp_secs();

        self.store.put_holder(&holder)?;

        // Record status change metric
        icn_obs::metrics::commons::holder_status_changed_inc(&format!("{status:?}"));

        // Audit log
        info!(
            target: "commons_audit",
            action = "holder_status_updated",
            holder_id = %holder_id,
            new_status = ?status,
            "CommonsHolderRecord status updated"
        );

        Ok(())
    }

    // ========== Affiliation Operations ==========

    /// Add an affiliation (join jurisdiction).
    ///
    /// Sybil resistance: requires at least `POPLevel::Strong` to join.
    ///
    /// `initial_capabilities` may only contain baseline member capabilities
    /// (`Vote`, `Propose`, `Transact`). Elevated capabilities (`HoldOffice`,
    /// `AccessPrivate`, `Sponsor`) must be granted via
    /// [`Self::grant_capability`] after membership is established. Attempting
    /// to seed an elevated capability returns an error. This invariant ensures
    /// that authority always flows from jurisdictional delegation, not from
    /// the enrollment path.
    pub async fn join_jurisdiction(
        &self,
        holder_id: &str,
        jurisdiction: JurisdictionId,
        initial_capabilities: Vec<MembershipCapability>,
    ) -> Result<Affiliation> {
        let mut holder = self
            .store
            .get_holder(holder_id)?
            .ok_or_else(|| anyhow::anyhow!("Holder not found: {holder_id}"))?;

        // Sybil gate: require at least Strong POP level
        if holder.personhood_level < POPLevel::Strong {
            bail!(
                "Joining a jurisdiction requires at least Strong POP level (current: Weak). \
                 Obtain additional attestations to upgrade."
            );
        }

        // Check if already affiliated
        if holder
            .affiliations
            .iter()
            .any(|a| a.jurisdiction_id == jurisdiction)
        {
            bail!(
                "Already affiliated with jurisdiction: {}",
                jurisdiction.as_str()
            );
        }

        // Guard: only baseline capabilities may be seeded at join time.
        // Elevated capabilities (HoldOffice, AccessPrivate, Sponsor) must be
        // granted via grant_capability after membership is established.
        for cap in &initial_capabilities {
            match cap {
                MembershipCapability::Vote
                | MembershipCapability::Propose
                | MembershipCapability::Transact => {}
                _ => bail!(
                    "Elevated capability `{cap}` cannot be seeded at join time; \
                     grant it via `grant_capability` after membership is established"
                ),
            }
        }

        // Create affiliation (starts as Candidate by default)
        let now = icn_time::current_timestamp_secs();

        let affiliation = Affiliation {
            jurisdiction_id: jurisdiction.clone(),
            membership_status: MembershipStatus::Candidate,
            capabilities: initial_capabilities,
            roles: Vec::new(),
            joined_at: now,
            expires_at: None,
        };

        holder.affiliations.push(affiliation.clone());
        holder.updated_at = now;

        self.store.put_holder(&holder)?;

        // Record membership join metric
        icn_obs::metrics::commons::membership_joined_inc(jurisdiction.as_str());

        // Audit log
        info!(
            target: "commons_audit",
            action = "membership_joined",
            holder_id = %holder_id,
            jurisdiction = %jurisdiction.as_str(),
            capabilities_count = affiliation.capabilities.len(),
            "Holder joined jurisdiction"
        );

        Ok(affiliation)
    }

    /// Leave a jurisdiction
    pub async fn leave_jurisdiction(
        &self,
        holder_id: &str,
        jurisdiction: &JurisdictionId,
    ) -> Result<()> {
        let mut holder = self
            .store
            .get_holder(holder_id)?
            .ok_or_else(|| anyhow::anyhow!("Holder not found: {holder_id}"))?;

        // Find and update affiliation status to Exited
        if let Some(affiliation) = holder
            .affiliations
            .iter_mut()
            .find(|a| &a.jurisdiction_id == jurisdiction)
        {
            affiliation.membership_status = MembershipStatus::Exited;
            holder.updated_at = icn_time::current_timestamp_secs();
            self.store.put_holder(&holder)?;

            // Record exit metric
            icn_obs::metrics::commons::membership_exited_inc(jurisdiction.as_str());

            // Audit log
            info!(
                target: "commons_audit",
                action = "membership_exited",
                holder_id = %holder_id,
                jurisdiction = %jurisdiction.as_str(),
                "Holder left jurisdiction"
            );

            Ok(())
        } else {
            bail!(
                "Not affiliated with jurisdiction: {}",
                jurisdiction.as_str()
            )
        }
    }

    /// Update affiliation status (e.g., Candidate -> Member)
    pub async fn update_affiliation_status(
        &self,
        holder_id: &str,
        jurisdiction: &JurisdictionId,
        status: MembershipStatus,
    ) -> Result<()> {
        let mut holder = self
            .store
            .get_holder(holder_id)?
            .ok_or_else(|| anyhow::anyhow!("Holder not found: {holder_id}"))?;

        if let Some(affiliation) = holder
            .affiliations
            .iter_mut()
            .find(|a| &a.jurisdiction_id == jurisdiction)
        {
            affiliation.membership_status = status;
            holder.updated_at = icn_time::current_timestamp_secs();
            self.store.put_holder(&holder)?;

            // Record status-specific metrics
            let jurisdiction_str = jurisdiction.as_str();
            match status {
                MembershipStatus::Suspended => {
                    icn_obs::metrics::commons::membership_suspended_inc(jurisdiction_str);
                }
                MembershipStatus::Banned => {
                    icn_obs::metrics::commons::membership_banned_inc(jurisdiction_str);
                }
                _ => {}
            }

            // Audit log
            info!(
                target: "commons_audit",
                action = "membership_status_updated",
                holder_id = %holder_id,
                jurisdiction = %jurisdiction_str,
                new_status = ?status,
                "Membership status updated"
            );

            Ok(())
        } else {
            bail!(
                "Not affiliated with jurisdiction: {}",
                jurisdiction.as_str()
            )
        }
    }

    /// List affiliations for a holder
    pub async fn list_affiliations(&self, holder_id: &str) -> Result<Vec<Affiliation>> {
        let holder = self
            .store
            .get_holder(holder_id)?
            .ok_or_else(|| anyhow::anyhow!("Holder not found: {holder_id}"))?;

        Ok(holder.affiliations.clone())
    }

    // ========== Charter Operations (Layer 2) ==========

    /// Store a charter.
    ///
    /// # Invariants enforced
    ///
    /// - **Charter ID uniqueness**: a charter with the same `charter_id` may not be stored twice.
    /// - **Domain uniqueness**: each `domain_id` may have at most one charter. Storing a second
    ///   charter for the same domain would make domain-scoped queries ambiguous.
    pub async fn store_charter(&self, charter: Charter) -> Result<()> {
        let charter_id = charter.charter_id.to_hex();
        let org_type = format!("{:?}", charter.org_type);

        // Check if charter already exists by ID
        if self.store.get_charter(&charter_id)?.is_some() {
            bail!("Charter already exists: {charter_id}");
        }

        // Enforce domain uniqueness: one charter per domain_id.
        // Without this check two charters could share a domain_id, making
        // get_charter_by_domain and all domain-scoped queries undefined.
        if self
            .store
            .get_charter_by_domain(&charter.domain_id)?
            .is_some()
        {
            bail!(
                "A charter already exists for domain '{}'. \
                 Each domain may have at most one charter.",
                charter.domain_id
            );
        }

        // Store charter (this also updates the domain index)
        self.store.put_charter(&charter)?;

        // Record charter creation metric
        icn_obs::metrics::commons::charter_created_inc(&org_type);

        // Audit log
        info!(
            target: "commons_audit",
            action = "charter_created",
            charter_id = %charter_id,
            org_type = %org_type,
            domain_id = %charter.domain_id,
            founders_count = charter.founders.len(),
            "Charter created"
        );

        Ok(())
    }

    /// Get a charter by ID
    pub async fn get_charter(&self, charter_id: &str) -> Result<Option<Charter>> {
        self.store.get_charter(charter_id)
    }

    /// Get a charter by domain ID
    pub async fn get_charter_by_domain(&self, domain_id: &str) -> Result<Option<Charter>> {
        self.store.get_charter_by_domain(domain_id)
    }

    /// List all charters with optional filters
    pub async fn list_charters(
        &self,
        org_type: Option<OrgType>,
        status: Option<CharterStatus>,
    ) -> Result<Vec<Charter>> {
        let all_charters = self.store.list_charters()?;

        let mut results: Vec<Charter> = all_charters
            .into_iter()
            .filter(|c| {
                let type_match = org_type.as_ref().is_none_or(|t| c.org_type == *t);
                let status_match = status.as_ref().is_none_or(|s| c.status == *s);
                type_match && status_match
            })
            .collect();

        // Sort by creation time, newest first
        results.sort_by_key(|b| std::cmp::Reverse(b.created_at));

        Ok(results)
    }

    /// Add a founder signature to a charter
    ///
    /// Requirements:
    /// - Charter must be in Draft status
    /// - Signer must not have already signed
    ///
    /// Returns the updated charter with the new signature count
    pub async fn add_charter_signature(
        &self,
        charter_id: &str,
        signature: icn_governance::FounderSignature,
    ) -> Result<Charter> {
        let mut charter = self
            .store
            .get_charter(charter_id)?
            .ok_or_else(|| anyhow::anyhow!("Charter not found: {charter_id}"))?;

        // Validate charter is in Draft status
        if !matches!(charter.status, CharterStatus::Draft) {
            bail!(
                "Cannot sign charter in status {:?}, must be Draft",
                charter.status
            );
        }

        // Check if already signed by this DID
        if charter.founders.iter().any(|f| f.did == signature.did) {
            bail!("Signer has already signed this charter");
        }

        // Add the signature
        let signer_did = signature.did.to_string();
        charter.add_founder(signature);

        // Persist updated charter
        self.store.put_charter(&charter)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "charter_signed",
            charter_id = %charter_id,
            signer = %signer_did,
            total_founders = charter.founders.len(),
            "Charter signed by founder"
        );

        Ok(charter)
    }

    /// Update charter status
    pub async fn update_charter_status(
        &self,
        charter_id: &str,
        status: CharterStatus,
    ) -> Result<()> {
        let mut charter = self
            .store
            .get_charter(charter_id)?
            .ok_or_else(|| anyhow::anyhow!("Charter not found: {charter_id}"))?;

        charter.status = status.clone();
        // Note: Charter doesn't have an updated_at field
        // Status changes are tracked via amendments in production
        self.store.put_charter(&charter)?;

        // Record status-specific metrics
        match &status {
            CharterStatus::Active => {
                icn_obs::metrics::commons::charter_activated_inc();
            }
            CharterStatus::Suspended { .. } => {
                icn_obs::metrics::commons::charter_suspended_inc();
            }
            CharterStatus::Dissolved { .. } => {
                icn_obs::metrics::commons::charter_dissolved_inc();
            }
            _ => {}
        }

        // Audit log
        info!(
            target: "commons_audit",
            action = "charter_status_updated",
            charter_id = %charter_id,
            new_status = ?status,
            "Charter status updated"
        );

        Ok(())
    }

    // ========== Steward Operations ==========

    /// Register a new steward from a Commons Holder
    ///
    /// Requirements:
    /// - Must be an active Commons Holder
    /// - Must have at least Strong POP level
    /// - The caller must be the governed AppointSteward dispatch
    ///   (`SdisServiceImpl::appoint_steward`). `governance_approval` is recorded
    ///   as provenance text; it is NOT verified here.
    pub async fn register_steward(
        &self,
        holder_did: &Did,
        steward_did: &Did,
        term_duration_days: u64,
        bond_amount: u64,
        governance_approval: String,
        jurisdiction: Option<String>,
        specializations: Vec<String>,
    ) -> Result<StewardRecord> {
        // Verify holder exists and is active
        let holder = self
            .get_holder_by_did(holder_did)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found for DID: {holder_did}"))?;

        if !holder.is_active() {
            bail!("Holder is not active");
        }

        // Require at least Strong POP level to become a steward
        if holder.personhood_level < POPLevel::Strong {
            bail!("Steward requires at least Strong POP level");
        }

        // Check not already a steward — asked of the index this registration
        // will write, which is keyed by the *holder*, and answered for the
        // holder *principal* (`Did` equality), not one spelling. The former
        // check read `by_did/<steward_did>`, so a holder registering a second
        // steward under another steward DID re-pointed its row and orphaned the
        // first record, and an alias spelling was caught only by the N2-A gate
        // at the next start. A steward DID already filed as a steward is still
        // refused by `store_steward`'s primary-existence check, and
        // `put_steward` re-checks all of this at write time.
        match self.store.classify_steward_principal(holder_did)? {
            StewardPrincipalClassification::ProvenAbsent => {}
            StewardPrincipalClassification::Held(_) => {
                bail!("Already registered as steward");
            }
            StewardPrincipalClassification::SamePrincipalOtherSpelling => {
                warn!(
                    target: "commons_audit",
                    action = "steward_registration_refused",
                    reason = "steward_principal_already_indexed",
                    "Refusing to register a second steward for a holder principal \
                     already named in the steward-by-DID namespace"
                );
                bail!("steward_principal_already_indexed");
            }
            StewardPrincipalClassification::Unreadable(defect) => {
                warn!(
                    target: "commons_audit",
                    action = "steward_registration_refused",
                    reason = defect.reason_class(),
                    "Refusing to register a steward: the steward-by-DID namespace \
                     cannot be read as proof that this holder is not a steward"
                );
                bail!(defect.reason_class());
            }
        }

        // Calculate term
        let now = icn_time::current_timestamp_secs();
        let term_end = now + (term_duration_days * 24 * 60 * 60);

        // Create steward record
        let mut steward = StewardRecord::new(
            steward_did.clone(),
            holder_did.clone(),
            now,
            term_end,
            bond_amount,
            governance_approval,
        );

        // Set optional fields.
        // If a jurisdiction is specified, validate it corresponds to an existing charter domain
        // so stewards cannot be bound to phantom jurisdictions.
        if let Some(ref j) = jurisdiction {
            if self.store.get_charter_by_domain(j)?.is_none() {
                bail!(
                    "Steward jurisdiction '{}' does not correspond to any known charter domain. \
                     Create the charter for this domain before assigning stewards to it.",
                    j
                );
            }
            steward.jurisdiction = Some(j.clone());
        }
        for spec in specializations {
            steward.add_specialization(spec);
        }

        // Store
        self.store_steward(steward.clone()).await?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "steward_registered",
            steward_id = %steward.steward_id.to_hex(),
            steward_did = %steward_did.to_string(),
            holder_did = %holder_did.to_string(),
            jurisdiction = ?jurisdiction,
            bond_amount = bond_amount,
            "Steward registered"
        );

        Ok(steward)
    }

    /// Store a steward record
    pub async fn store_steward(&self, steward: StewardRecord) -> Result<()> {
        let steward_id = steward.steward_id.to_hex();

        // Check if steward already exists
        if self.store.get_steward(&steward_id)?.is_some() {
            bail!("Steward already exists: {steward_id}");
        }

        // Store steward (this also updates the DID index)
        self.store.put_steward(&steward)?;
        Ok(())
    }

    /// Get a steward by ID
    pub async fn get_steward(&self, steward_id: &str) -> Result<Option<StewardRecord>> {
        self.store.get_steward(steward_id)
    }

    /// Get a steward by DID
    pub async fn get_steward_by_did(&self, did: &Did) -> Result<Option<StewardRecord>> {
        let did_str = did.to_string();
        self.store.get_steward_by_did(&did_str)
    }

    /// List all stewards with optional filters
    pub async fn list_stewards(
        &self,
        active_only: bool,
        jurisdiction: Option<&str>,
    ) -> Result<Vec<StewardRecord>> {
        let all_stewards = self.store.read_stewards()?;

        let mut results: Vec<StewardRecord> = all_stewards
            .into_iter()
            .filter(|s| {
                let active_match = !active_only || s.is_active();
                let jurisdiction_match =
                    jurisdiction.is_none() || s.jurisdiction.as_deref() == jurisdiction;
                active_match && jurisdiction_match
            })
            .collect();

        // Sort by reputation score, highest first
        results.sort_by(|a, b| {
            b.reputation_score
                .partial_cmp(&a.reputation_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        Ok(results)
    }

    /// List stewards who can issue attestations
    pub async fn list_attesters(&self) -> Result<Vec<StewardRecord>> {
        let all_stewards = self.store.read_stewards()?;
        let attesters: Vec<StewardRecord> = all_stewards
            .into_iter()
            .filter(|s| s.can_attest())
            .collect();
        Ok(attesters)
    }

    /// Check if a DID belongs to an active steward
    pub async fn is_active_steward(&self, did: &Did) -> Result<bool> {
        if let Some(steward) = self.get_steward_by_did(did).await? {
            Ok(steward.is_active() && steward.can_attest())
        } else {
            Ok(false)
        }
    }

    /// Suspend a steward
    pub async fn suspend_steward(&self, steward_id: &str, reason: String) -> Result<()> {
        let mut steward = self
            .store
            .get_steward(steward_id)?
            .ok_or_else(|| anyhow::anyhow!("Steward not found: {steward_id}"))?;

        steward.suspend(reason.clone());
        self.store.put_steward(&steward)?;

        // Audit log
        warn!(
            target: "commons_audit",
            action = "steward_suspended",
            steward_id = %steward_id,
            reason = %reason,
            "Steward suspended"
        );

        Ok(())
    }

    /// Reinstate a suspended steward
    pub async fn reinstate_steward(&self, steward_id: &str) -> Result<bool> {
        let mut steward = self
            .store
            .get_steward(steward_id)?
            .ok_or_else(|| anyhow::anyhow!("Steward not found: {steward_id}"))?;

        let result = steward.reinstate();
        self.store.put_steward(&steward)?;

        // Audit log
        if result {
            info!(
                target: "commons_audit",
                action = "steward_reinstated",
                steward_id = %steward_id,
                "Steward reinstated"
            );
        }

        Ok(result)
    }

    /// Retire a steward
    pub async fn retire_steward(&self, steward_id: &str) -> Result<()> {
        let mut steward = self
            .store
            .get_steward(steward_id)?
            .ok_or_else(|| anyhow::anyhow!("Steward not found: {steward_id}"))?;

        steward.retire();
        self.store.put_steward(&steward)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "steward_retired",
            steward_id = %steward_id,
            "Steward retired"
        );

        Ok(())
    }

    /// Revoke a steward for cause
    pub async fn revoke_steward(
        &self,
        steward_id: &str,
        reason: String,
        evidence: Vec<[u8; 32]>,
    ) -> Result<()> {
        let mut steward = self
            .store
            .get_steward(steward_id)?
            .ok_or_else(|| anyhow::anyhow!("Steward not found: {steward_id}"))?;

        steward.revoke(reason.clone(), evidence.clone());
        self.store.put_steward(&steward)?;

        // Audit log
        warn!(
            target: "commons_audit",
            action = "steward_revoked",
            steward_id = %steward_id,
            reason = %reason,
            evidence_count = evidence.len(),
            "Steward revoked for cause"
        );

        Ok(())
    }

    /// Record an attestation issued by a steward
    pub async fn record_steward_attestation(&self, steward_id: &str) -> Result<()> {
        let mut steward = self
            .store
            .get_steward(steward_id)?
            .ok_or_else(|| anyhow::anyhow!("Steward not found: {steward_id}"))?;

        steward.record_attestation();
        self.store.put_steward(&steward)?;
        Ok(())
    }

    /// Record a dispute against a steward's attestation
    pub async fn record_steward_dispute(&self, steward_id: &str) -> Result<()> {
        let mut steward = self
            .store
            .get_steward(steward_id)?
            .ok_or_else(|| anyhow::anyhow!("Steward not found: {steward_id}"))?;

        steward.record_dispute();
        self.store.put_steward(&steward)?;
        Ok(())
    }

    /// Record a dispute won by a steward
    pub async fn record_steward_dispute_won(&self, steward_id: &str) -> Result<()> {
        let mut steward = self
            .store
            .get_steward(steward_id)?
            .ok_or_else(|| anyhow::anyhow!("Steward not found: {steward_id}"))?;

        steward.record_dispute_won();
        self.store.put_steward(&steward)?;
        Ok(())
    }

    /// Extend a steward's term
    pub async fn extend_steward_term(&self, steward_id: &str, new_term_end: u64) -> Result<()> {
        let mut steward = self
            .store
            .get_steward(steward_id)?
            .ok_or_else(|| anyhow::anyhow!("Steward not found: {steward_id}"))?;

        steward.extend_term(new_term_end);
        self.store.put_steward(&steward)?;
        Ok(())
    }

    /// Add to a steward's bond
    pub async fn add_steward_bond(&self, steward_id: &str, amount: u64) -> Result<()> {
        let mut steward = self
            .store
            .get_steward(steward_id)?
            .ok_or_else(|| anyhow::anyhow!("Steward not found: {steward_id}"))?;

        steward.add_bond(amount);
        self.store.put_steward(&steward)?;
        Ok(())
    }

    /// Slash a steward's bond
    pub async fn slash_steward_bond(&self, steward_id: &str, amount: u64) -> Result<u64> {
        let mut steward = self
            .store
            .get_steward(steward_id)?
            .ok_or_else(|| anyhow::anyhow!("Steward not found: {steward_id}"))?;

        let result = steward.slash_bond(amount);
        self.store.put_steward(&steward)?;
        Ok(result)
    }

    /// Slash a steward's bond idempotently for a governance decision.
    ///
    /// `decision_key` dedupes by governance decision so a crash-recovery
    /// re-dispatch of the same `SanctionSteward` cannot double-slash. Returns
    /// the steward's remaining bond after the operation (accurate on both the
    /// first application and an idempotent replay).
    pub async fn slash_steward_bond_for_decision(
        &self,
        steward_id: &str,
        amount: u64,
        decision_key: &str,
    ) -> Result<u64> {
        let mut steward = self
            .store
            .get_steward(steward_id)?
            .ok_or_else(|| anyhow::anyhow!("Steward not found: {steward_id}"))?;

        // On an idempotent replay the decision is already recorded and nothing
        // changes — skip the redundant durable write and just report the bond.
        if steward.applied_sanctions.contains(decision_key) {
            return Ok(steward.bond_amount);
        }

        let result = steward.slash_bond_for_decision(amount, decision_key);
        self.store.put_steward(&steward)?;
        Ok(result)
    }

    // ========== Revocation Operations ==========

    /// Add a revocation record
    pub async fn add_revocation(&self, record: RevocationRecord) -> Result<()> {
        self.revocations
            .add(record)
            .map_err(|e| anyhow::anyhow!("Failed to add revocation: {e}"))
    }

    /// Check if a target is revoked
    pub async fn check_revocation(&self, target_id: &str) -> icn_identity::RevocationCheck {
        self.revocations.check(target_id)
    }

    /// Check if a target is revoked at a specific scope
    pub async fn check_revocation_at_scope(
        &self,
        target_id: &str,
        scope: &RevocationScope,
    ) -> icn_identity::RevocationCheck {
        self.revocations.check_at_scope(target_id, scope)
    }

    /// Get a revocation record by ID
    pub async fn get_revocation(&self, revocation_id: &str) -> Option<RevocationRecord> {
        self.revocations.get(revocation_id)
    }

    /// List all revocations for a target
    pub async fn list_revocations_for_target(&self, target_id: &str) -> Vec<RevocationRecord> {
        self.revocations.list_for_target(target_id)
    }

    /// List all revocations by type
    pub async fn list_revocations_by_type(
        &self,
        target_type: RevocationType,
    ) -> Vec<RevocationRecord> {
        self.revocations.list_by_type(target_type)
    }

    /// List all pending appeals
    pub async fn list_pending_appeals(&self) -> Vec<RevocationRecord> {
        self.revocations.list_pending_appeals()
    }

    /// File an appeal for a revocation
    pub async fn file_appeal(&self, revocation_id: &str, reason: String) -> Result<()> {
        let mut record = self
            .revocations
            .get(revocation_id)
            .ok_or_else(|| anyhow::anyhow!("Revocation not found"))?;

        if !record.file_appeal(reason) {
            bail!("Cannot file appeal - appeal window closed or already appealed");
        }

        self.revocations
            .update(record)
            .map_err(|e| anyhow::anyhow!("Failed to update revocation: {e}"))
    }

    /// Resolve an appeal
    pub async fn resolve_appeal(
        &self,
        revocation_id: &str,
        upheld: bool,
        resolution_notes: String,
    ) -> Result<()> {
        let mut record = self
            .revocations
            .get(revocation_id)
            .ok_or_else(|| anyhow::anyhow!("Revocation not found"))?;

        record.resolve_appeal(upheld, resolution_notes);

        self.revocations
            .update(record)
            .map_err(|e| anyhow::anyhow!("Failed to update revocation: {e}"))
    }

    /// Revoke a membership with proper due process
    pub async fn revoke_membership(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
        authority: Did,
        reason: CommonsRevocationReason,
        appeal_window_days: u64,
    ) -> Result<RevocationRecord> {
        // Verify holder exists
        let mut holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        // Verify has affiliation with jurisdiction
        let affiliation = holder.get_affiliation_mut(jurisdiction_id).ok_or_else(|| {
            anyhow::anyhow!("Holder not affiliated with jurisdiction: {jurisdiction_id}")
        })?;

        // Create revocation record
        let target_id = format!("{holder_id}:{jurisdiction_id}");
        let record = RevocationRecord::new(
            RevocationType::Membership,
            target_id,
            RevocationScope::Jurisdiction {
                jurisdiction_id: jurisdiction_id.clone(),
            },
            authority,
            reason,
            appeal_window_days,
        );

        // Add to registry
        self.add_revocation(record.clone()).await?;

        // Update affiliation status (but allow appeal)
        affiliation.suspend();

        // Update holder via store
        self.store.put_holder(&holder)?;

        Ok(record)
    }

    /// Ban a member immediately (severe violations)
    pub async fn ban_member(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
        authority: Did,
        reason: CommonsRevocationReason,
    ) -> Result<RevocationRecord> {
        // Verify holder exists
        let mut holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        // Verify has affiliation
        let affiliation = holder.get_affiliation_mut(jurisdiction_id).ok_or_else(|| {
            anyhow::anyhow!("Holder not affiliated with jurisdiction: {jurisdiction_id}")
        })?;

        // Create immediate revocation
        let target_id = format!("{holder_id}:{jurisdiction_id}");
        let record = RevocationRecord::immediate(
            RevocationType::Membership,
            target_id,
            RevocationScope::Jurisdiction {
                jurisdiction_id: jurisdiction_id.clone(),
            },
            authority,
            reason,
        );

        // Add to registry
        self.add_revocation(record.clone()).await?;

        // Ban the member
        affiliation.ban();

        // Update holder via store
        self.store.put_holder(&holder)?;

        Ok(record)
    }

    /// Check if a member is revoked in a jurisdiction
    pub async fn is_member_revoked(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
    ) -> bool {
        let target_id = format!("{holder_id}:{jurisdiction_id}");
        self.revocations
            .is_revoked_in_jurisdiction(&target_id, jurisdiction_id)
    }

    // ========== Membership Management Operations ==========

    /// Apply for membership in a jurisdiction.
    ///
    /// Sybil resistance: requires at least `POPLevel::Strong` to apply.
    /// This prevents an attacker from creating many `Weak`-level identities
    /// to flood jurisdiction membership rolls.
    /// Submit a membership application for a jurisdiction.
    ///
    /// Creates a `Candidate` affiliation with no capabilities.  Capabilities are
    /// jurisdiction-granted — they are never accepted from the applicant.  Baseline
    /// member capabilities (`Vote`, `Propose`, `Transact`) are granted automatically
    /// when the jurisdiction promotes the candidate to full `Member` via
    /// `promote_member`.  Elevated capabilities (e.g., `HoldOffice`) must be
    /// explicitly delegated through the `grant_capability` path after membership
    /// is established.
    pub async fn apply_for_membership(
        &self,
        holder_id: &str,
        jurisdiction_id: JurisdictionId,
    ) -> Result<Affiliation> {
        // Verify holder exists and is active
        let mut holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        if !holder.is_active() {
            bail!("Holder is not active");
        }

        // Sybil gate: require at least Strong POP level for membership
        if holder.personhood_level < POPLevel::Strong {
            bail!(
                "Membership requires at least Strong POP level (current: Weak). \
                 Obtain additional attestations to upgrade."
            );
        }

        // Check not already affiliated
        if holder.is_affiliated(&jurisdiction_id) {
            bail!("Already affiliated with jurisdiction: {jurisdiction_id}");
        }

        // Check not revoked from this jurisdiction
        if self.is_member_revoked(holder_id, &jurisdiction_id).await {
            bail!("Previously banned from jurisdiction: {jurisdiction_id}");
        }

        // Create affiliation as candidate — no capabilities granted at application time.
        let affiliation = Affiliation::new(jurisdiction_id.clone());

        // Add to holder
        holder.add_affiliation(affiliation.clone());

        // Update storage via store
        self.store.put_holder(&holder)?;

        Ok(affiliation)
    }

    /// Approve a membership application (moves from Candidate to Provisional)
    pub async fn approve_membership(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
    ) -> Result<()> {
        let mut holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        let affiliation = holder.get_affiliation_mut(jurisdiction_id).ok_or_else(|| {
            anyhow::anyhow!("Holder not affiliated with jurisdiction: {jurisdiction_id}")
        })?;

        if affiliation.membership_status != MembershipStatus::Candidate {
            bail!(
                "Can only approve candidates, current status: {}",
                affiliation.membership_status
            );
        }

        affiliation.approve();

        self.store.put_holder(&holder)?;

        // Record approval metric
        icn_obs::metrics::commons::membership_approved_inc(jurisdiction_id.as_str());

        // Audit log
        info!(
            target: "commons_audit",
            action = "membership_approved",
            holder_id = %holder_id,
            jurisdiction = %jurisdiction_id.as_str(),
            "Membership application approved"
        );

        Ok(())
    }

    /// Promote a member from Provisional to full Member
    pub async fn promote_member(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
    ) -> Result<()> {
        let mut holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        let affiliation = holder.get_affiliation_mut(jurisdiction_id).ok_or_else(|| {
            anyhow::anyhow!("Holder not affiliated with jurisdiction: {jurisdiction_id}")
        })?;

        if affiliation.membership_status != MembershipStatus::Provisional {
            bail!(
                "Can only promote provisional members, current status: {}",
                affiliation.membership_status
            );
        }

        affiliation.promote();

        self.store.put_holder(&holder)?;

        // Record promotion metric
        icn_obs::metrics::commons::membership_promoted_inc(jurisdiction_id.as_str());

        // Audit log
        info!(
            target: "commons_audit",
            action = "membership_promoted",
            holder_id = %holder_id,
            jurisdiction = %jurisdiction_id.as_str(),
            "Member promoted to full membership"
        );

        Ok(())
    }

    /// Suspend a member
    pub async fn suspend_member(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
    ) -> Result<()> {
        let mut holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        let affiliation = holder.get_affiliation_mut(jurisdiction_id).ok_or_else(|| {
            anyhow::anyhow!("Holder not affiliated with jurisdiction: {jurisdiction_id}")
        })?;

        affiliation.suspend();

        self.store.put_holder(&holder)?;

        // Audit log
        warn!(
            target: "commons_audit",
            action = "member_suspended",
            holder_id = %holder_id,
            jurisdiction = %jurisdiction_id.as_str(),
            "Member suspended"
        );

        Ok(())
    }

    /// Reinstate a suspended member
    pub async fn reinstate_member(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
    ) -> Result<()> {
        let mut holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        let affiliation = holder.get_affiliation_mut(jurisdiction_id).ok_or_else(|| {
            anyhow::anyhow!("Holder not affiliated with jurisdiction: {jurisdiction_id}")
        })?;

        if affiliation.membership_status != MembershipStatus::Suspended {
            bail!("Member is not suspended");
        }

        // Reinstate to Member status
        affiliation.membership_status = MembershipStatus::Member;

        self.store.put_holder(&holder)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "member_reinstated",
            holder_id = %holder_id,
            jurisdiction = %jurisdiction_id.as_str(),
            "Member reinstated"
        );

        Ok(())
    }

    /// Grant a capability to a member
    pub async fn grant_capability(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
        capability: MembershipCapability,
    ) -> Result<()> {
        let mut holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        let affiliation = holder.get_affiliation_mut(jurisdiction_id).ok_or_else(|| {
            anyhow::anyhow!("Holder not affiliated with jurisdiction: {jurisdiction_id}")
        })?;

        if !affiliation.is_active() {
            bail!("Member is not active");
        }

        affiliation.add_capability(capability);

        self.store.put_holder(&holder)?;

        Ok(())
    }

    /// Revoke a capability from a member
    pub async fn revoke_capability(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
        capability: MembershipCapability,
    ) -> Result<()> {
        let mut holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        let affiliation = holder.get_affiliation_mut(jurisdiction_id).ok_or_else(|| {
            anyhow::anyhow!("Holder not affiliated with jurisdiction: {jurisdiction_id}")
        })?;

        affiliation.remove_capability(capability);

        self.store.put_holder(&holder)?;

        Ok(())
    }

    /// Add a role to a member
    pub async fn add_member_role(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
        role: String,
    ) -> Result<()> {
        let mut holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        let affiliation = holder.get_affiliation_mut(jurisdiction_id).ok_or_else(|| {
            anyhow::anyhow!("Holder not affiliated with jurisdiction: {jurisdiction_id}")
        })?;

        if !affiliation.roles.contains(&role) {
            affiliation.roles.push(role);
        }

        self.store.put_holder(&holder)?;

        Ok(())
    }

    /// Remove a role from a member
    pub async fn remove_member_role(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
        role: &str,
    ) -> Result<()> {
        let mut holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        let affiliation = holder.get_affiliation_mut(jurisdiction_id).ok_or_else(|| {
            anyhow::anyhow!("Holder not affiliated with jurisdiction: {jurisdiction_id}")
        })?;

        affiliation.roles.retain(|r| r != role);

        self.store.put_holder(&holder)?;

        Ok(())
    }

    /// Check if a member has a specific capability
    pub async fn member_has_capability(
        &self,
        holder_id: &str,
        jurisdiction_id: &JurisdictionId,
        capability: MembershipCapability,
    ) -> Result<bool> {
        let holder = self
            .get_holder(holder_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Holder not found"))?;

        let affiliation = holder.get_affiliation(jurisdiction_id).ok_or_else(|| {
            anyhow::anyhow!("Holder not affiliated with jurisdiction: {jurisdiction_id}")
        })?;

        Ok(affiliation.is_active() && affiliation.has_capability(capability))
    }

    /// List members of a jurisdiction by status.
    ///
    /// `Ok(vec![])` only when the holder keyspace was read completely and nobody matches. An
    /// unreadable keyspace is an error, never "no members" (S46 A2).
    pub async fn list_members_by_status(
        &self,
        jurisdiction_id: &JurisdictionId,
        status: Option<MembershipStatus>,
    ) -> Result<Vec<(String, Affiliation)>, CommonsListingError> {
        let holders = self.store.read_holders()?;

        let mut results = Vec::new();
        for holder in holders {
            let holder_id = hex::encode(holder.id());
            if let Some(affiliation) = holder.get_affiliation(jurisdiction_id) {
                if status.is_none() || Some(affiliation.membership_status) == status {
                    results.push((holder_id, affiliation.clone()));
                }
            }
        }

        Ok(results)
    }

    // ========== Amendment Operations (v0.6.0 Constitutional Governance) ==========

    /// Store an amendment.
    ///
    /// # Invariants enforced
    ///
    /// - **Jurisdiction scope references an existing domain**: if the amendment's scope is
    ///   `Jurisdiction { domain_id }`, a charter with that `domain_id` must already exist.
    ///   This prevents phantom-domain amendments that can never be queried correctly.
    ///
    /// - **charter_id/scope coherence**: if a `charter_id` is also provided, the charter it
    ///   identifies must have a `domain_id` that matches the amendment's `scope.domain_id`.
    ///   Cross-domain scope (amendment claiming to belong to charter A but scoped to domain B)
    ///   is rejected.
    pub async fn store_amendment(&self, amendment: Amendment) -> Result<()> {
        let amendment_id = amendment.id.to_hex();
        let proposer = amendment.proposer.to_string();

        // Enforce scope coherence for jurisdiction-scoped amendments.
        if let icn_governance::AmendmentScope::Jurisdiction { domain_id } = &amendment.scope {
            // The domain must correspond to an existing charter.
            if self.store.get_charter_by_domain(domain_id)?.is_none() {
                bail!(
                    "Amendment scope references unknown domain '{}'. \
                     Create a charter for this domain first.",
                    domain_id
                );
            }

            // If a charter_id is supplied, its domain must match the scope's domain.
            if let Some(cid_bytes) = amendment.charter_id {
                let cid_hex = hex::encode(cid_bytes);
                match self.store.get_charter(&cid_hex)? {
                    Some(charter) if charter.domain_id == *domain_id => {
                        // Consistent — domain matches scope.
                    }
                    Some(charter) => {
                        bail!(
                            "Amendment charter_id '{}' belongs to domain '{}' but amendment scope \
                             specifies domain '{}'. Cross-domain scope is forbidden.",
                            cid_hex,
                            charter.domain_id,
                            domain_id
                        );
                    }
                    None => {
                        bail!(
                            "Amendment references charter '{}' which does not exist.",
                            cid_hex
                        );
                    }
                }
            }
        }

        self.store.put_amendment(&amendment)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "amendment_created",
            amendment_id = %amendment_id,
            proposer = %proposer,
            scope = %format!("{}", amendment.scope),
            amendment_type = %format!("{}", amendment.amendment_type),
            "Amendment created"
        );

        Ok(())
    }

    /// Add a change to a draft amendment
    ///
    /// Requirements:
    /// - Amendment must exist
    /// - Amendment must be in Draft status
    /// - Caller should be the proposer (validation done at API layer)
    pub async fn add_amendment_change(
        &self,
        amendment_id: &str,
        change: AmendmentChange,
    ) -> Result<Amendment> {
        let mut amendment = self
            .store
            .get_amendment(amendment_id)?
            .ok_or_else(|| anyhow::anyhow!("Amendment not found: {amendment_id}"))?;

        // Validate amendment is in Draft status
        if !matches!(amendment.status, AmendmentStatus::Draft) {
            bail!(
                "Cannot add changes to amendment in status {:?}, must be Draft",
                amendment.status
            );
        }

        // Add the change
        let change_desc = change.description.clone();
        amendment.add_change(change);

        // Persist updated amendment
        self.store.put_amendment(&amendment)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "amendment_change_added",
            amendment_id = %amendment_id,
            change = %change_desc,
            total_changes = amendment.changes.len(),
            "Change added to amendment"
        );

        Ok(amendment)
    }

    /// Get an amendment by ID
    pub async fn get_amendment(&self, id: &AmendmentId) -> Result<Option<Amendment>> {
        let id_hex = id.to_hex();
        self.store.get_amendment(&id_hex)
    }

    /// List amendments with optional filters
    pub async fn list_amendments(
        &self,
        status: Option<&str>,
        scope: Option<&str>,
        amendment_type: Option<&str>,
    ) -> Result<Vec<Amendment>> {
        let mut results = self.store.list_amendments()?;

        // Filter by status
        if let Some(s) = status {
            let s_lower = s.to_lowercase();
            results.retain(|a| format!("{:?}", a.status).to_lowercase().contains(&s_lower));
        }

        // Filter by scope
        if let Some(s) = scope {
            let s_lower = s.to_lowercase();
            results.retain(|a| format!("{}", a.scope).to_lowercase().contains(&s_lower));
        }

        // Filter by type
        if let Some(t) = amendment_type {
            let t_lower = t.to_lowercase();
            results.retain(|a| {
                format!("{}", a.amendment_type)
                    .to_lowercase()
                    .contains(&t_lower)
            });
        }

        // Sort by created_at descending
        results.sort_by_key(|b| std::cmp::Reverse(b.created_at));

        Ok(results)
    }

    /// List amendments scoped to a specific domain (exact match on `AmendmentScope::Jurisdiction`).
    ///
    /// Only returns amendments whose scope is `Jurisdiction { domain_id }` with an
    /// exact-string match on `domain_id`. Network- and Federation-scoped amendments are
    /// excluded. This prevents the cross-contamination where a domain-ID prefix match
    /// ("coop:alpha") would also return records for "coop:alpha-test".
    pub async fn list_amendments_by_domain(&self, domain_id: &str) -> Result<Vec<Amendment>> {
        let mut results = self.store.list_amendments()?;
        results.retain(|a| {
            matches!(&a.scope, icn_governance::AmendmentScope::Jurisdiction { domain_id: d } if d == domain_id)
        });
        results.sort_by_key(|b| std::cmp::Reverse(b.created_at));
        Ok(results)
    }

    /// List appeals scoped to a specific domain (exact match on `AppealScope::Jurisdiction`).
    ///
    /// Mirrors `list_amendments_by_domain` — only `Jurisdiction { domain_id }` variants
    /// with exact-string match are returned.
    pub async fn list_appeals_by_domain(&self, domain_id: &str) -> Result<Vec<Appeal>> {
        let mut results = self.store.list_appeals()?;
        results.retain(|a| {
            matches!(&a.scope, icn_governance::AppealScope::Jurisdiction { domain_id: d } if d == domain_id)
        });
        results.sort_by_key(|b| std::cmp::Reverse(b.created_at));
        Ok(results)
    }

    /// Submit an amendment for review
    pub async fn submit_amendment(&self, id: &AmendmentId, caller: &Did) -> Result<Amendment> {
        let id_hex = id.to_hex();
        let mut amendment = self
            .store
            .get_amendment(&id_hex)?
            .ok_or_else(|| anyhow::anyhow!("Amendment not found"))?;

        // Only proposer can submit
        if amendment.proposer != *caller {
            bail!("Only proposer can submit amendment");
        }

        amendment.submit().map_err(|e| anyhow::anyhow!(e))?;
        self.store.put_amendment(&amendment)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "amendment_submitted",
            amendment_id = %id_hex,
            caller = %caller.to_string(),
            "Amendment submitted for review"
        );

        Ok(amendment)
    }

    /// Open voting on an amendment (skipping review for simple cases)
    pub async fn open_amendment_voting(
        &self,
        id: &AmendmentId,
        _caller: &Did,
    ) -> Result<Amendment> {
        let id_hex = id.to_hex();
        let mut amendment = self
            .store
            .get_amendment(&id_hex)?
            .ok_or_else(|| anyhow::anyhow!("Amendment not found"))?;

        // If still in submitted state, begin review first (auto-skip if review_period is 0)
        if matches!(amendment.status, AmendmentStatus::Submitted { .. }) {
            amendment.begin_review().map_err(|e| anyhow::anyhow!(e))?;
        }

        amendment.open_voting().map_err(|e| anyhow::anyhow!(e))?;
        self.store.put_amendment(&amendment)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "amendment_voting_opened",
            amendment_id = %id_hex,
            "Amendment voting period opened"
        );

        Ok(amendment)
    }

    /// Add a ratification to an amendment
    pub async fn add_amendment_ratification(
        &self,
        id: &AmendmentId,
        ratification: Ratification,
    ) -> Result<Amendment> {
        let id_hex = id.to_hex();
        let mut amendment = self
            .store
            .get_amendment(&id_hex)?
            .ok_or_else(|| anyhow::anyhow!("Amendment not found"))?;

        let ratifier = ratification.authority_did.to_string();
        amendment
            .add_ratification(ratification)
            .map_err(|e| anyhow::anyhow!(e))?;

        // Check if ratification requirements are now met
        let result = amendment.check_ratification();
        let was_ratified = matches!(result, icn_governance::RatificationResult::Approved { .. });
        if was_ratified {
            let _ = amendment.ratify();
        }

        self.store.put_amendment(&amendment)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "amendment_ratification_added",
            amendment_id = %id_hex,
            ratifier = %ratifier,
            total_ratifications = amendment.ratifications.len(),
            amendment_ratified = was_ratified,
            "Amendment ratification added"
        );

        Ok(amendment)
    }

    /// Withdraw an amendment
    pub async fn withdraw_amendment(
        &self,
        id: &AmendmentId,
        caller: &Did,
        reason: String,
    ) -> Result<Amendment> {
        let id_hex = id.to_hex();
        let mut amendment = self
            .store
            .get_amendment(&id_hex)?
            .ok_or_else(|| anyhow::anyhow!("Amendment not found"))?;

        // Only proposer can withdraw
        if amendment.proposer != *caller {
            bail!("Only proposer can withdraw amendment");
        }

        amendment
            .withdraw(reason.clone())
            .map_err(|e| anyhow::anyhow!(e))?;
        self.store.put_amendment(&amendment)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "amendment_withdrawn",
            amendment_id = %id_hex,
            caller = %caller.to_string(),
            reason = %reason,
            "Amendment withdrawn"
        );

        Ok(amendment)
    }

    // ========== Appeal Operations (v0.6.0 Constitutional Governance) ==========

    /// Store an appeal
    /// Store an appeal.
    ///
    /// # Invariants enforced
    ///
    /// - **Jurisdiction scope references an existing domain**: if the appeal's scope is
    ///   `Jurisdiction { domain_id }`, a charter with that `domain_id` must already exist.
    ///   This mirrors the same invariant on amendments and ensures appeals can only be filed
    ///   against real governance domains.
    pub async fn store_appeal(&self, appeal: Appeal) -> Result<()> {
        let appeal_id = appeal.id.to_hex();
        let appellant = appeal.appellant.to_string();

        // Enforce scope coherence for jurisdiction-scoped appeals.
        if let icn_governance::AppealScope::Jurisdiction { domain_id } = &appeal.scope {
            if self.store.get_charter_by_domain(domain_id)?.is_none() {
                bail!(
                    "Appeal scope references unknown domain '{}'. \
                     Create a charter for this domain first.",
                    domain_id
                );
            }
        }

        self.store.put_appeal(&appeal)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "appeal_created",
            appeal_id = %appeal_id,
            appellant = %appellant,
            scope = %format!("{}", appeal.scope),
            "Appeal created"
        );

        Ok(())
    }

    /// Get an appeal by ID
    pub async fn get_appeal(&self, id: &AppealId) -> Result<Option<Appeal>> {
        let id_hex = id.to_hex();
        self.store.get_appeal(&id_hex)
    }

    /// List appeals with optional filters
    pub async fn list_appeals(
        &self,
        status: Option<&str>,
        scope: Option<&str>,
        appellant: Option<&str>,
    ) -> Result<Vec<Appeal>> {
        let mut results = self.store.list_appeals()?;

        // Filter by status
        if let Some(s) = status {
            let s_lower = s.to_lowercase();
            results.retain(|a| format!("{:?}", a.status).to_lowercase().contains(&s_lower));
        }

        // Filter by scope
        if let Some(s) = scope {
            let s_lower = s.to_lowercase();
            results.retain(|a| format!("{}", a.scope).to_lowercase().contains(&s_lower));
        }

        // Filter by appellant
        if let Some(a) = appellant {
            results.retain(|appeal| appeal.appellant.to_string() == a);
        }

        // Sort by created_at descending
        results.sort_by_key(|b| std::cmp::Reverse(b.created_at));

        Ok(results)
    }

    /// Add evidence to an appeal
    pub async fn add_appeal_evidence(
        &self,
        id: &AppealId,
        evidence: AppealEvidence,
    ) -> Result<Appeal> {
        let id_hex = id.to_hex();
        let mut appeal = self
            .store
            .get_appeal(&id_hex)?
            .ok_or_else(|| anyhow::anyhow!("Appeal not found"))?;

        appeal
            .add_evidence(evidence)
            .map_err(|e| anyhow::anyhow!(e))?;
        self.store.put_appeal(&appeal)?;
        Ok(appeal)
    }

    /// Add response to an appeal
    pub async fn add_appeal_response(
        &self,
        id: &AppealId,
        response: AppealResponse,
    ) -> Result<Appeal> {
        let id_hex = id.to_hex();
        let mut appeal = self
            .store
            .get_appeal(&id_hex)?
            .ok_or_else(|| anyhow::anyhow!("Appeal not found"))?;

        appeal
            .add_response(response)
            .map_err(|e| anyhow::anyhow!(e))?;
        self.store.put_appeal(&appeal)?;
        Ok(appeal)
    }

    /// Begin review of an appeal
    pub async fn begin_appeal_review(&self, id: &AppealId) -> Result<Appeal> {
        let id_hex = id.to_hex();
        let mut appeal = self
            .store
            .get_appeal(&id_hex)?
            .ok_or_else(|| anyhow::anyhow!("Appeal not found"))?;

        appeal.begin_review().map_err(|e| anyhow::anyhow!(e))?;
        self.store.put_appeal(&appeal)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "appeal_review_started",
            appeal_id = %id_hex,
            "Appeal review started"
        );

        Ok(appeal)
    }

    /// Resolve a constitutional appeal with outcome
    pub async fn resolve_constitutional_appeal(
        &self,
        id: &AppealId,
        outcome: AppealOutcome,
    ) -> Result<Appeal> {
        let id_hex = id.to_hex();
        let mut appeal = self
            .store
            .get_appeal(&id_hex)?
            .ok_or_else(|| anyhow::anyhow!("Appeal not found"))?;

        let outcome_str = format!("{outcome:?}");
        appeal.resolve(outcome).map_err(|e| anyhow::anyhow!(e))?;
        self.store.put_appeal(&appeal)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "appeal_resolved",
            appeal_id = %id_hex,
            outcome = %outcome_str,
            "Constitutional appeal resolved"
        );

        Ok(appeal)
    }

    /// Withdraw an appeal
    pub async fn withdraw_appeal(
        &self,
        id: &AppealId,
        caller: &Did,
        reason: Option<String>,
    ) -> Result<Appeal> {
        let id_hex = id.to_hex();
        let mut appeal = self
            .store
            .get_appeal(&id_hex)?
            .ok_or_else(|| anyhow::anyhow!("Appeal not found"))?;

        // Only appellant can withdraw
        if appeal.appellant != *caller {
            bail!("Only appellant can withdraw appeal");
        }

        appeal
            .withdraw(reason.clone())
            .map_err(|e| anyhow::anyhow!(e))?;
        self.store.put_appeal(&appeal)?;

        // Audit log
        info!(
            target: "commons_audit",
            action = "appeal_withdrawn",
            appeal_id = %id_hex,
            caller = %caller.to_string(),
            reason = ?reason,
            "Appeal withdrawn"
        );

        Ok(appeal)
    }
}
