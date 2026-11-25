//! Narrow storage interfaces and bounded in-memory reference stores
//! (Phase 8.4).
//!
//! The traits are the seam for future persistence. They choose no
//! database, cloud storage, key management, backup or encryption-at-rest
//! design.
//!
//! **The reference stores are not durable and not production storage.**
//! They keep records in process memory, bounded by capacity, and lose
//! everything when the process ends. No voice data is ever written to disk.
//!
//! **Contract for implementations.**
//! * Every call either takes full effect or none, and says so honestly. An
//!   `Err` means "not done" (or "not known to be done": the caller verifies
//!   and fails closed).
//! * `insert` refuses an existing id and a full store
//!   (`voice.capacity_exhausted`).
//! * `replace` is compare-and-swap on the profile version. It fails with
//!   `voice.version_conflict` when the stored version differs, and with
//!   `voice.profile_unavailable` when the record is gone, so an erased
//!   profile is never written back.
//! * `remove` returns whether a record existed.
//!
//! The lifecycle serializes all store calls under its commit lock, so the
//! stores themselves need no internal locking.

use std::collections::BTreeMap;

use ce_core::CeError;
use ce_core::ids::{SessionId, VoiceGrantId, VoiceProfileId};
use ce_core::voice::common::codes;
use ce_core::voice::{VoiceGrant, VoiceProfile, VoiceRepresentation};

/// One stored profile: metadata, the biometric values, and its
/// authorization linkage.
#[derive(Clone, PartialEq)]
pub struct ProfileRecord {
    /// Metadata, summaries, characterization, provenance, integrity.
    pub profile: VoiceProfile,
    /// Representation values (biometric). Ids and order match
    /// `profile.representations`.
    pub values: Vec<VoiceRepresentation>,
    /// Session whose end erases a session profile.
    pub session: SessionId,
    /// Grant the profile is anchored to. Its revocation erases the profile;
    /// its expiry or exhaustion suspends it.
    pub anchor: VoiceGrantId,
}

impl std::fmt::Debug for ProfileRecord {
    /// Redacted: never prints values or characteristics.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileRecord")
            .field("id", &self.profile.id)
            .field("version", &self.profile.version)
            .field("status", &self.profile.status)
            .field("representations", &self.values.len())
            .finish_non_exhaustive()
    }
}

/// Grant storage.
pub trait GrantStore: Send {
    /// Insert a new grant.
    fn insert(&mut self, grant: VoiceGrant) -> Result<(), CeError>;
    /// Read one grant.
    fn get(&self, id: VoiceGrantId) -> Result<Option<VoiceGrant>, CeError>;
    /// Replace an existing grant (revocation, use counting).
    fn put(&mut self, grant: VoiceGrant) -> Result<(), CeError>;
    /// Remove; whether it existed.
    fn remove(&mut self, id: VoiceGrantId) -> Result<bool, CeError>;
    /// Every id (bounded by capacity).
    fn ids(&self) -> Result<Vec<VoiceGrantId>, CeError>;
    /// Records held.
    fn len(&self) -> usize;
    /// Whether empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Profile storage.
pub trait ProfileStore: Send {
    /// Insert a new profile.
    fn insert(&mut self, record: ProfileRecord) -> Result<(), CeError>;
    /// Read one profile.
    fn get(&self, id: VoiceProfileId) -> Result<Option<ProfileRecord>, CeError>;
    /// Compare-and-swap on `expected_version`.
    fn replace(&mut self, record: ProfileRecord, expected_version: u32) -> Result<(), CeError>;
    /// Remove; whether it existed.
    fn remove(&mut self, id: VoiceProfileId) -> Result<bool, CeError>;
    /// Every id (bounded by capacity).
    fn ids(&self) -> Result<Vec<VoiceProfileId>, CeError>;
    /// Records held.
    fn len(&self) -> usize;
    /// Whether empty.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn full(what: &'static str) -> CeError {
    CeError::new(
        ce_core::ErrorCategory::QueueSaturated,
        codes::CAPACITY_EXHAUSTED,
        "the store is full",
    )
    .with_context("limit", what)
}

/// Bounded in-memory grant store (not durable).
#[derive(Debug)]
pub struct InMemoryGrantStore {
    capacity: usize,
    grants: BTreeMap<VoiceGrantId, VoiceGrant>,
}

impl InMemoryGrantStore {
    /// A store holding at most `capacity` grants.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            grants: BTreeMap::new(),
        }
    }
}

impl GrantStore for InMemoryGrantStore {
    fn insert(&mut self, grant: VoiceGrant) -> Result<(), CeError> {
        if self.grants.contains_key(&grant.id) {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "grant id already exists",
            ));
        }
        if self.grants.len() >= self.capacity {
            return Err(full("max_grants"));
        }
        self.grants.insert(grant.id, grant);
        Ok(())
    }

    fn get(&self, id: VoiceGrantId) -> Result<Option<VoiceGrant>, CeError> {
        Ok(self.grants.get(&id).cloned())
    }

    fn put(&mut self, grant: VoiceGrant) -> Result<(), CeError> {
        match self.grants.get_mut(&grant.id) {
            Some(g) => {
                *g = grant;
                Ok(())
            }
            None => Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "unknown grant",
            )),
        }
    }

    fn remove(&mut self, id: VoiceGrantId) -> Result<bool, CeError> {
        Ok(self.grants.remove(&id).is_some())
    }

    fn ids(&self) -> Result<Vec<VoiceGrantId>, CeError> {
        Ok(self.grants.keys().copied().collect())
    }

    fn len(&self) -> usize {
        self.grants.len()
    }
}

/// Bounded in-memory profile store (not durable).
#[derive(Debug)]
pub struct InMemoryProfileStore {
    capacity: usize,
    profiles: BTreeMap<VoiceProfileId, ProfileRecord>,
}

impl InMemoryProfileStore {
    /// A store holding at most `capacity` profiles.
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            profiles: BTreeMap::new(),
        }
    }
}

impl ProfileStore for InMemoryProfileStore {
    fn insert(&mut self, record: ProfileRecord) -> Result<(), CeError> {
        let id = record.profile.id;
        if self.profiles.contains_key(&id) {
            return Err(CeError::invalid_input(
                codes::INPUT_INVALID,
                "profile id already exists",
            ));
        }
        if self.profiles.len() >= self.capacity {
            return Err(full("max_profiles"));
        }
        self.profiles.insert(id, record);
        Ok(())
    }

    fn get(&self, id: VoiceProfileId) -> Result<Option<ProfileRecord>, CeError> {
        Ok(self.profiles.get(&id).cloned())
    }

    fn replace(&mut self, record: ProfileRecord, expected_version: u32) -> Result<(), CeError> {
        match self.profiles.get_mut(&record.profile.id) {
            None => Err(CeError::invalid_input(
                codes::PROFILE_UNAVAILABLE,
                "the profile is unavailable",
            )),
            Some(cur) if cur.profile.version != expected_version => Err(CeError::invalid_input(
                codes::VERSION_CONFLICT,
                "the profile changed since it was read",
            )),
            Some(cur) => {
                *cur = record;
                Ok(())
            }
        }
    }

    fn remove(&mut self, id: VoiceProfileId) -> Result<bool, CeError> {
        Ok(self.profiles.remove(&id).is_some())
    }

    fn ids(&self) -> Result<Vec<VoiceProfileId>, CeError> {
        Ok(self.profiles.keys().copied().collect())
    }

    fn len(&self) -> usize {
        self.profiles.len()
    }
}
