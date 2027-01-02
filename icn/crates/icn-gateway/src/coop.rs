//! Cooperative namespace management
//!
//! Each co-op has:
//! - Unique namespace ID
//! - Member list with roles
//! - Settings (governance params, credit policies, etc.)
//! - Isolated ledger and contract storage

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use icn_identity::Did;
use serde::{Deserialize, Serialize};
use tracing::warn;
use utoipa::ToSchema;

use crate::error::{GatewayError, Result};

/// Cooperative namespace ID
pub type CoopId = String;

/// Member role within a cooperative
///
/// Role names reflect cooperative values:
/// - **Steward**: Primary caretaker with full administrative authority
/// - **Facilitator**: Helps coordinate activities, can manage members
/// - **Participant**: Active member of the cooperative
///
/// For backwards compatibility, the legacy names (Owner/Admin/Member) are
/// accepted when parsing from JSON or API requests.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, ToSchema)]
pub enum MemberRole {
    /// Primary caretaker with full administrative authority (formerly "Owner")
    #[serde(alias = "Owner", alias = "owner")]
    Steward,
    /// Coordinator who can manage members (formerly "Admin")
    #[serde(alias = "Admin", alias = "admin")]
    Facilitator,
    /// Active cooperative member (formerly "Member")
    #[serde(alias = "Member", alias = "member")]
    Participant,
}

/// Cooperative member with role
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CoopMember {
    pub did: Did,
    pub role: MemberRole,
    pub joined_at: u64,
}

/// Cooperative settings
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct CoopSettings {
    pub governance_model: String, // e.g., "consensus", "majority"
    pub credit_policy: String,    // e.g., "conservative", "permissive"
    pub currency: String,         // e.g., "hours", "USD"
}

impl Default for CoopSettings {
    fn default() -> Self {
        Self {
            governance_model: "consensus".to_string(),
            credit_policy: "conservative".to_string(),
            currency: "hours".to_string(),
        }
    }
}

/// Cooperative namespace
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Coop {
    pub id: CoopId,
    pub name: String,
    pub members: Vec<CoopMember>,
    pub settings: CoopSettings,
    pub created_at: u64,
}

impl Coop {
    /// Create a new cooperative
    pub fn new(id: CoopId, name: String, steward: Did, created_at: u64) -> Self {
        Self {
            id,
            name,
            members: vec![CoopMember {
                did: steward,
                role: MemberRole::Steward,
                joined_at: created_at,
            }],
            settings: CoopSettings::default(),
            created_at,
        }
    }

    /// Check if a DID is a member
    pub fn is_member(&self, did: &Did) -> bool {
        self.members.iter().any(|m| &m.did == did)
    }

    /// Get a member's role
    pub fn get_role(&self, did: &Did) -> Option<MemberRole> {
        self.members
            .iter()
            .find(|m| &m.did == did)
            .map(|m| m.role.clone())
    }

    /// Check if a DID has a specific role or higher
    pub fn has_role(&self, did: &Did, required_role: MemberRole) -> bool {
        match self.get_role(did) {
            Some(MemberRole::Steward) => true, // Steward can do everything
            Some(MemberRole::Facilitator) => required_role != MemberRole::Steward,
            Some(MemberRole::Participant) => required_role == MemberRole::Participant,
            None => false,
        }
    }

    /// Add a member
    pub fn add_member(&mut self, did: Did, role: MemberRole, timestamp: u64) -> Result<()> {
        // Check member limit BEFORE checking if member exists
        // This prevents TOCTOU race in concurrent add_member calls
        crate::validation::validate_member_count(self.members.len())?;

        if self.is_member(&did) {
            return Err(GatewayError::BadRequest(
                "Member already exists".to_string(),
            ));
        }

        self.members.push(CoopMember {
            did,
            role,
            joined_at: timestamp,
        });

        Ok(())
    }

    /// Remove a member
    pub fn remove_member(&mut self, did: &Did) -> Result<()> {
        let initial_len = self.members.len();
        self.members.retain(|m| &m.did != did);

        if self.members.len() == initial_len {
            return Err(GatewayError::NotFound("Member not found".to_string()));
        }

        // Ensure at least one steward remains
        if !self.members.iter().any(|m| m.role == MemberRole::Steward) {
            return Err(GatewayError::BadRequest(
                "Cannot remove last steward".to_string(),
            ));
        }

        Ok(())
    }

    /// Update member role
    pub fn update_role(&mut self, did: &Did, new_role: MemberRole) -> Result<()> {
        // Find member and get current role
        let current_role = self
            .members
            .iter()
            .find(|m| &m.did == did)
            .map(|m| m.role.clone())
            .ok_or_else(|| GatewayError::NotFound("Member not found".to_string()))?;

        // If demoting a steward, ensure at least one steward remains
        if current_role == MemberRole::Steward && new_role != MemberRole::Steward {
            let steward_count = self
                .members
                .iter()
                .filter(|m| m.role == MemberRole::Steward)
                .count();
            if steward_count <= 1 {
                return Err(GatewayError::BadRequest(
                    "Cannot demote last steward".to_string(),
                ));
            }
        }

        // Update role
        // SAFETY: We already checked that member exists via get_member() above
        #[allow(clippy::unwrap_used)]
        let member = self.members.iter_mut().find(|m| &m.did == did).unwrap();

        member.role = new_role;
        Ok(())
    }
}

/// Cooperative namespace manager
pub struct CoopManager {
    coops: Arc<RwLock<HashMap<CoopId, Coop>>>,
    /// Cooperative handle from daemon (if connected)
    coop_handle: Option<icn_coop::CoopHandle>,
}

impl Default for CoopManager {
    fn default() -> Self {
        Self::new()
    }
}

impl CoopManager {
    /// Create a new coop manager (in-memory only)
    pub fn new() -> Self {
        Self {
            coops: Arc::new(RwLock::new(HashMap::new())),
            coop_handle: None,
        }
    }

    /// Create a coop manager connected to daemon
    pub fn with_handle(handle: icn_coop::CoopHandle) -> Self {
        Self {
            coops: Arc::new(RwLock::new(HashMap::new())),
            coop_handle: Some(handle),
        }
    }

    /// Create a new cooperative
    pub async fn create_coop(
        &self,
        id: CoopId,
        name: String,
        owner: Did,
        timestamp: u64,
    ) -> Result<()> {
        // If we have a daemon handle, use it for persistent storage
        if let Some(ref handle) = self.coop_handle {
            // Use actor for persistence with explicit ID from gateway
            let coop_type = icn_coop::CoopType::Worker; // Default type
            let _cooperative = handle
                .create_cooperative(Some(id.clone()), name.clone(), coop_type, owner.clone())
                .await
                .map_err(|e| match e {
                    icn_coop::CoopError::AlreadyExists(_) => {
                        GatewayError::BadRequest("Coop ID already exists".to_string())
                    }
                    e => GatewayError::InternalError(format!("CoopActor error: {e}")),
                })?;

            // Also store in local cache for fast lookup
            // This allows get_coop to succeed without hitting the actor every time
        }

        // Store in local cache (used when no daemon, or for fast lookup)
        let mut coops = self
            .coops
            .write()
            .map_err(|e| GatewayError::InternalError(format!("Lock poisoned: {e}")))?;

        // Check global cooperative limit atomically (while holding write lock)
        // This prevents TOCTOU race where multiple threads check limit concurrently
        crate::validation::validate_coop_count(coops.len())?;

        // Use entry API for atomic check-and-insert (prevents any potential race)
        use std::collections::hash_map::Entry;
        match coops.entry(id.clone()) {
            Entry::Vacant(e) => {
                let coop = Coop::new(id, name, owner, timestamp);
                e.insert(coop);
                Ok(())
            }
            Entry::Occupied(_) => Err(GatewayError::BadRequest(
                "Coop ID already exists".to_string(),
            )),
        }
    }

    /// Read the persisted cooperative's proposal domain directly. The gateway
    /// cache omits this field and cannot establish a prefixed domain binding.
    pub(crate) async fn receipt_governance_domain(&self, id: &str) -> Option<String> {
        let handle = self.coop_handle.as_ref()?;
        let coop = handle.get_cooperative(id.to_owned()).await.ok()?;
        if coop.id != id {
            return None;
        }
        // Only the cooperative notation used by Cooperative::from_formation_request.
        // An arbitrary domain label or another tenant's flat ID is never an alias.
        coop.governance_domain
            .filter(|domain| domain.strip_prefix("coop:") == Some(id))
    }

    /// Get a cooperative
    pub async fn get_coop(&self, id: &CoopId) -> Result<Coop> {
        // Try daemon first if available
        if let Some(ref handle) = self.coop_handle {
            match handle.get_cooperative(id.clone()).await {
                Ok(actor_coop) => {
                    // Convert and return with member list
                    return self
                        .convert_actor_coop_with_members(handle, actor_coop)
                        .await;
                }
                Err(_) => {
                    // Fall through to local cache
                }
            }
        }

        // Fall back to local cache
        let coops = self
            .coops
            .read()
            .map_err(|e| GatewayError::InternalError(format!("Lock poisoned: {e}")))?;

        coops
            .get(id)
            .cloned()
            .ok_or_else(|| GatewayError::NotFound("Coop not found".to_string()))
    }

    /// Update a cooperative
    pub fn update_coop(&self, id: &CoopId, coop: Coop) -> Result<()> {
        let mut coops = self
            .coops
            .write()
            .map_err(|e| GatewayError::InternalError(format!("Lock poisoned: {e}")))?;

        if !coops.contains_key(id) {
            return Err(GatewayError::NotFound("Coop not found".to_string()));
        }

        coops.insert(id.clone(), coop);
        Ok(())
    }

    /// Delete a cooperative
    pub fn delete_coop(&self, id: &CoopId) -> Result<()> {
        let mut coops = self
            .coops
            .write()
            .map_err(|e| GatewayError::InternalError(format!("Lock poisoned: {e}")))?;

        coops
            .remove(id)
            .ok_or_else(|| GatewayError::NotFound("Coop not found".to_string()))?;

        Ok(())
    }

    /// List all cooperatives (for testing/admin)
    pub async fn list_coops(&self) -> Result<Vec<Coop>> {
        // Try daemon first if available
        if let Some(ref handle) = self.coop_handle {
            match handle.list_cooperatives().await {
                Ok(actor_coops) => {
                    let mut result = Vec::with_capacity(actor_coops.len());
                    for actor_coop in actor_coops {
                        // Fetch members for each cooperative
                        let members = handle
                            .list_members(actor_coop.id.clone())
                            .await
                            .unwrap_or_default();
                        result.push(convert_actor_coop_to_gateway(actor_coop, members));
                    }
                    return Ok(result);
                }
                Err(_) => {
                    // Fall through to local cache
                }
            }
        }

        // Fall back to local cache
        let coops = self
            .coops
            .read()
            .map_err(|e| GatewayError::InternalError(format!("Lock poisoned: {e}")))?;

        Ok(coops.values().cloned().collect())
    }

    /// Reads whether `did` is currently suspended (`MemberStatus::Suspended`)
    /// in cooperative `coop_id`.
    ///
    /// - `Ok(true)`: the member record exists and is `Suspended`.
    /// - `Ok(false)`: the member record exists and is not `Suspended`, or no
    ///   member of `coop_id` is equal to `did` (a non-member is not
    ///   suspended).
    /// - `Err(_)`: standing could not be established (actor gone, store
    ///   error, undecodable record). Callers must not treat this as "not
    ///   suspended".
    ///
    /// Fast path: the single `member:{coop_id}:{did}` record. A hit that is
    /// `Suspended` answers directly, so an undecodable row belonging to
    /// another member cannot unblock a suspended member stored under the
    /// caller's spelling.
    ///
    /// Any other outcome (a hit that is not `Suspended`, or a miss) is NOT
    /// evidence of non-suspension: member rows are keyed by the DID's spelling,
    /// one principal can be spelled more than one way, and adds do no alias
    /// check, so the same principal can hold a `Suspended` row under another
    /// spelling. The whole member list is then read and searched for ANY row
    /// with an equal `Did` that is `Suspended`; if that list cannot be read,
    /// standing is unavailable. The list scan prefix `member:{coop_id}:` also
    /// matches a coop whose id extends `coop_id` with a colon, so rows are
    /// filtered on `coop_id` too.
    ///
    /// Standalone (no-handle) mode returns `Ok(false)`: suspension is never set
    /// without a live `MembershipService`/`CoopActor`, so there is no
    /// suspension state to miss.
    pub async fn is_member_suspended(
        &self,
        coop_id: &str,
        did: &icn_identity::Did,
    ) -> std::result::Result<bool, icn_coop::CoopError> {
        use icn_coop::{CoopError, MemberStatus};
        let Some(ref handle) = self.coop_handle else {
            return Ok(false);
        };
        let is_suspended_row = |m: &icn_coop::Member| {
            m.coop_id == coop_id && &m.did == did && m.status == MemberStatus::Suspended
        };
        match handle.get_member(coop_id.to_string(), did.clone()).await {
            Ok(member) if is_suspended_row(&member) => return Ok(true),
            Ok(_) | Err(CoopError::MemberNotFound(_)) => {}
            Err(e) => return Err(e),
        }
        let members = handle.list_members(coop_id.to_string()).await?;
        Ok(members.iter().any(is_suspended_row))
    }

    /// List all cooperative IDs (for cleanup tasks)
    pub fn list_all_coop_ids(&self) -> Result<Vec<CoopId>> {
        let coops = self
            .coops
            .read()
            .map_err(|e| GatewayError::InternalError(format!("Lock poisoned: {e}")))?;

        Ok(coops.keys().cloned().collect())
    }

    /// Get total number of cooperatives
    pub fn count(&self) -> Result<usize> {
        let coops = self
            .coops
            .read()
            .map_err(|e| GatewayError::InternalError(format!("Lock poisoned: {e}")))?;

        Ok(coops.len())
    }

    /// Add a member to a cooperative with persistence.
    ///
    /// Persists to CoopActor first (if connected), then updates local cache.
    /// If actor write succeeds but cache update fails, the cache entry is
    /// invalidated to force a reload from the actor on next access.
    ///
    /// Note: The `timestamp` parameter is used for the local cache entry. The actor
    /// generates its own timestamp (`Utc::now()`) for the persisted record. This is
    /// acceptable since the actor is the source of truth and cache entries are
    /// invalidated/reloaded as needed.
    pub async fn add_member_atomic(
        &self,
        coop_id: &CoopId,
        did: Did,
        role: MemberRole,
        timestamp: u64,
    ) -> Result<Coop> {
        // If connected to daemon, persist via actor first (source of truth)
        let actor_persisted = if let Some(ref handle) = self.coop_handle {
            let actor_role = convert_gateway_role_to_actor(&role);
            handle
                .add_member(coop_id.clone(), did.clone(), actor_role)
                .await
                .map_err(|e| {
                    GatewayError::InternalError(format!(
                        "Failed to add member {} to coop {}: {}",
                        did, coop_id, e
                    ))
                })?;
            true
        } else {
            false
        };

        // Update local cache (for fast reads and standalone mode)
        let cache_result = self.update_cache_add_member(coop_id, did.clone(), role, timestamp);

        // If actor succeeded but cache failed, invalidate cache to force reload
        if actor_persisted && cache_result.is_err() {
            match self.coops.write() {
                Ok(mut coops) => {
                    coops.remove(coop_id);
                }
                Err(_) => {
                    warn!(
                        coop_id = %coop_id,
                        "Failed to invalidate cache after actor write succeeded but cache update failed"
                    );
                }
            }
        }

        cache_result
    }

    /// Helper to update cache for add_member operation
    fn update_cache_add_member(
        &self,
        coop_id: &CoopId,
        did: Did,
        role: MemberRole,
        timestamp: u64,
    ) -> Result<Coop> {
        let mut coops = self
            .coops
            .write()
            .map_err(|e| GatewayError::InternalError(format!("Lock poisoned: {e}")))?;

        let coop = coops
            .get_mut(coop_id)
            .ok_or_else(|| GatewayError::NotFound(format!("Coop {} not found", coop_id)))?;

        coop.add_member(did, role, timestamp)?;

        Ok(coop.clone())
    }

    /// Remove a member from a cooperative with persistence.
    ///
    /// Persists to CoopActor first (if connected), then updates local cache.
    /// If actor write succeeds but cache update fails, the cache entry is
    /// invalidated to force a reload from the actor on next access.
    pub async fn remove_member_atomic(&self, coop_id: &CoopId, did: &Did) -> Result<Coop> {
        // If connected to daemon, persist via actor first (source of truth)
        let actor_persisted = if let Some(ref handle) = self.coop_handle {
            handle
                .remove_member(coop_id.clone(), did.clone())
                .await
                .map_err(|e| {
                    GatewayError::InternalError(format!(
                        "Failed to remove member {} from coop {}: {}",
                        did, coop_id, e
                    ))
                })?;
            true
        } else {
            false
        };

        // Update local cache
        let cache_result = self.update_cache_remove_member(coop_id, did);

        // If actor succeeded but cache failed, invalidate cache to force reload
        if actor_persisted && cache_result.is_err() {
            match self.coops.write() {
                Ok(mut coops) => {
                    coops.remove(coop_id);
                }
                Err(_) => {
                    warn!(
                        coop_id = %coop_id,
                        "Failed to invalidate cache after actor write succeeded but cache update failed"
                    );
                }
            }
        }

        cache_result
    }

    /// Helper to update cache for remove_member operation
    fn update_cache_remove_member(&self, coop_id: &CoopId, did: &Did) -> Result<Coop> {
        let mut coops = self
            .coops
            .write()
            .map_err(|e| GatewayError::InternalError(format!("Lock poisoned: {e}")))?;

        let coop = coops
            .get_mut(coop_id)
            .ok_or_else(|| GatewayError::NotFound(format!("Coop {} not found", coop_id)))?;

        coop.remove_member(did)?;

        Ok(coop.clone())
    }

    /// Update a member's role with persistence.
    ///
    /// Persists to CoopActor first (if connected), then updates local cache.
    /// If actor write succeeds but cache update fails, the cache entry is
    /// invalidated to force a reload from the actor on next access.
    pub async fn update_role_atomic(
        &self,
        coop_id: &CoopId,
        did: &Did,
        new_role: MemberRole,
    ) -> Result<Coop> {
        // If connected to daemon, persist via actor first (source of truth)
        let actor_persisted = if let Some(ref handle) = self.coop_handle {
            let actor_role = convert_gateway_role_to_actor(&new_role);
            handle
                .update_member_role(coop_id.clone(), did.clone(), actor_role)
                .await
                .map_err(|e| {
                    GatewayError::InternalError(format!(
                        "Failed to update role for member {} in coop {}: {}",
                        did, coop_id, e
                    ))
                })?;
            true
        } else {
            false
        };

        // Update local cache
        let cache_result = self.update_cache_update_role(coop_id, did, new_role);

        // If actor succeeded but cache failed, invalidate cache to force reload
        if actor_persisted && cache_result.is_err() {
            match self.coops.write() {
                Ok(mut coops) => {
                    coops.remove(coop_id);
                }
                Err(_) => {
                    warn!(
                        coop_id = %coop_id,
                        "Failed to invalidate cache after actor write succeeded but cache update failed"
                    );
                }
            }
        }

        cache_result
    }

    /// Helper to update cache for update_role operation
    fn update_cache_update_role(
        &self,
        coop_id: &CoopId,
        did: &Did,
        new_role: MemberRole,
    ) -> Result<Coop> {
        let mut coops = self
            .coops
            .write()
            .map_err(|e| GatewayError::InternalError(format!("Lock poisoned: {e}")))?;

        let coop = coops
            .get_mut(coop_id)
            .ok_or_else(|| GatewayError::NotFound(format!("Coop {} not found", coop_id)))?;

        coop.update_role(did, new_role)?;

        Ok(coop.clone())
    }

    /// Atomically update cooperative settings
    pub fn update_settings_atomic<F>(&self, coop_id: &CoopId, updater: F) -> Result<Coop>
    where
        F: FnOnce(&mut Coop) -> Result<()>,
    {
        let mut coops = self
            .coops
            .write()
            .map_err(|e| GatewayError::InternalError(format!("Lock poisoned: {e}")))?;

        let coop = coops
            .get_mut(coop_id)
            .ok_or_else(|| GatewayError::NotFound("Coop not found".to_string()))?;

        updater(coop)?;

        Ok(coop.clone())
    }

    /// Convert actor Cooperative to gateway Coop with member list populated
    async fn convert_actor_coop_with_members(
        &self,
        handle: &icn_coop::CoopHandle,
        actor_coop: icn_coop::Cooperative,
    ) -> Result<Coop> {
        // Query members from actor
        let actor_members = handle
            .list_members(actor_coop.id.clone())
            .await
            .unwrap_or_else(|_| Vec::new());

        // Convert actor members to gateway members
        let members = actor_members
            .into_iter()
            .map(|m| CoopMember {
                did: m.did,
                role: convert_actor_role_to_gateway(&m.role),
                joined_at: m.joined_at.timestamp() as u64,
            })
            .collect();

        Ok(Coop {
            id: actor_coop.id,
            name: actor_coop.name,
            members,
            settings: CoopSettings::default(),
            created_at: actor_coop.created_at.timestamp() as u64,
        })
    }
}

/// Convert icn_coop::Cooperative to gateway::Coop
///
/// Takes the cooperative and its members list to avoid placeholder data.
fn convert_actor_coop_to_gateway(
    actor_coop: icn_coop::Cooperative,
    members: Vec<icn_coop::Member>,
) -> Coop {
    let gateway_members: Vec<CoopMember> = members
        .into_iter()
        .map(|m| CoopMember {
            did: m.did,
            role: convert_actor_role_to_gateway(&m.role),
            joined_at: m.joined_at.timestamp() as u64,
        })
        .collect();

    Coop {
        id: actor_coop.id,
        name: actor_coop.name,
        members: gateway_members,
        settings: CoopSettings::default(),
        created_at: actor_coop.created_at.timestamp() as u64,
    }
}

/// Convert actor role to gateway role
fn convert_actor_role_to_gateway(role: &icn_coop::MemberRole) -> MemberRole {
    match role {
        icn_coop::MemberRole::Founder => MemberRole::Steward,
        icn_coop::MemberRole::Officer => MemberRole::Facilitator,
        icn_coop::MemberRole::BoardMember => MemberRole::Facilitator,
        icn_coop::MemberRole::Member => MemberRole::Participant,
        icn_coop::MemberRole::Worker => MemberRole::Participant,
        icn_coop::MemberRole::Consumer => MemberRole::Participant,
        icn_coop::MemberRole::Producer => MemberRole::Participant,
    }
}

/// Convert gateway role to actor role
///
/// Used by both CoopManager and CoopActorAdapter for consistent role mapping.
pub(crate) fn convert_gateway_role_to_actor(role: &MemberRole) -> icn_coop::MemberRole {
    match role {
        MemberRole::Steward => icn_coop::MemberRole::Founder,
        MemberRole::Facilitator => icn_coop::MemberRole::Officer,
        MemberRole::Participant => icn_coop::MemberRole::Member,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use icn_identity::IdentityBundle;

    fn timestamp() -> u64 {
        icn_time::current_timestamp_secs()
    }

    #[tokio::test]
    async fn test_create_coop() {
        let manager = CoopManager::new();
        let steward = IdentityBundle::generate().unwrap();

        manager
            .create_coop(
                "test-coop".to_string(),
                "Test Coop".to_string(),
                steward.did().clone(),
                timestamp(),
            )
            .await
            .unwrap();

        let coop = manager.get_coop(&"test-coop".to_string()).await.unwrap();
        assert_eq!(coop.id, "test-coop");
        assert_eq!(coop.name, "Test Coop");
        assert_eq!(coop.members.len(), 1);
        assert_eq!(coop.members[0].role, MemberRole::Steward);
    }

    #[tokio::test]
    async fn create_coop_keeps_a_stored_coop_that_has_the_same_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = icn_coop::CoopStore::new(Arc::new(sled::open(dir.path()).unwrap()));
        let handle = icn_coop::CoopHandle::new(icn_coop::CoopActor::spawn(store, None));
        let first = CoopManager::with_handle(handle.clone());
        // A new manager has an empty cache, as after a gateway restart.
        let restarted = CoopManager::with_handle(handle);
        let id = "food".to_string();
        let steward = IdentityBundle::generate().unwrap();
        first
            .create_coop(
                id.clone(),
                "Food".into(),
                steward.did().clone(),
                timestamp(),
            )
            .await
            .unwrap();

        for manager in [&first, &restarted] {
            let other = IdentityBundle::generate().unwrap();
            let result = manager
                .create_coop(id.clone(), "Mine".into(), other.did().clone(), timestamp())
                .await;

            let coop = restarted.get_coop(&id).await.unwrap();
            assert_eq!(coop.name, "Food");
            assert_eq!(coop.members.len(), 1);
            assert!(coop.is_member(steward.did()));
            assert!(
                matches!(&result, Err(GatewayError::BadRequest(m)) if m.contains("already exists")),
                "{result:?}"
            );
        }
    }

    #[tokio::test]
    async fn test_add_member() {
        let manager = CoopManager::new();
        let steward = IdentityBundle::generate().unwrap();
        let participant = IdentityBundle::generate().unwrap();

        manager
            .create_coop(
                "test-coop".to_string(),
                "Test Coop".to_string(),
                steward.did().clone(),
                timestamp(),
            )
            .await
            .unwrap();

        let mut coop = manager.get_coop(&"test-coop".to_string()).await.unwrap();
        coop.add_member(
            participant.did().clone(),
            MemberRole::Participant,
            timestamp(),
        )
        .unwrap();

        assert_eq!(coop.members.len(), 2);
        assert!(coop.is_member(participant.did()));
    }

    #[tokio::test]
    async fn test_remove_member() {
        let manager = CoopManager::new();
        let steward = IdentityBundle::generate().unwrap();
        let participant = IdentityBundle::generate().unwrap();

        manager
            .create_coop(
                "test-coop".to_string(),
                "Test Coop".to_string(),
                steward.did().clone(),
                timestamp(),
            )
            .await
            .unwrap();

        let mut coop = manager.get_coop(&"test-coop".to_string()).await.unwrap();
        coop.add_member(
            participant.did().clone(),
            MemberRole::Participant,
            timestamp(),
        )
        .unwrap();
        coop.remove_member(participant.did()).unwrap();

        assert_eq!(coop.members.len(), 1);
        assert!(!coop.is_member(participant.did()));
    }

    #[tokio::test]
    async fn test_cannot_remove_last_steward() {
        let manager = CoopManager::new();
        let steward = IdentityBundle::generate().unwrap();

        manager
            .create_coop(
                "test-coop".to_string(),
                "Test Coop".to_string(),
                steward.did().clone(),
                timestamp(),
            )
            .await
            .unwrap();

        let mut coop = manager.get_coop(&"test-coop".to_string()).await.unwrap();
        let result = coop.remove_member(steward.did());

        assert!(matches!(result, Err(GatewayError::BadRequest(_))));
    }

    #[test]
    fn test_role_check() {
        let steward = IdentityBundle::generate().unwrap();
        let facilitator = IdentityBundle::generate().unwrap();
        let participant = IdentityBundle::generate().unwrap();

        let mut coop = Coop::new(
            "test".to_string(),
            "Test".to_string(),
            steward.did().clone(),
            timestamp(),
        );

        coop.add_member(
            facilitator.did().clone(),
            MemberRole::Facilitator,
            timestamp(),
        )
        .unwrap();
        coop.add_member(
            participant.did().clone(),
            MemberRole::Participant,
            timestamp(),
        )
        .unwrap();

        // Steward can do everything
        assert!(coop.has_role(steward.did(), MemberRole::Steward));
        assert!(coop.has_role(steward.did(), MemberRole::Facilitator));
        assert!(coop.has_role(steward.did(), MemberRole::Participant));

        // Facilitator cannot do steward actions
        assert!(!coop.has_role(facilitator.did(), MemberRole::Steward));
        assert!(coop.has_role(facilitator.did(), MemberRole::Facilitator));
        assert!(coop.has_role(facilitator.did(), MemberRole::Participant));

        // Participant can only do participant actions
        assert!(!coop.has_role(participant.did(), MemberRole::Steward));
        assert!(!coop.has_role(participant.did(), MemberRole::Facilitator));
        assert!(coop.has_role(participant.did(), MemberRole::Participant));
    }
}
