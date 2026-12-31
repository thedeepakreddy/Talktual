//! Permission rules.

use std::collections::BTreeMap;

use ce_core::audio::{AuthorizationDenial, CaptureAuthorization, PlatformPermission};
use ce_core::modality::{
    EffectivePermission, ModalityKind, PermissionScope, PermissionSource, PermissionState,
    PermissionStatus, SourceId,
};
use ce_core::privacy::ConsentState;
use ce_core::time::MonotonicTime;

/// The platform side of a capture permission.
pub fn platform_status(p: PlatformPermission) -> PermissionStatus {
    match p {
        PlatformPermission::Granted | PlatformPermission::NotRequiredByPlatform => {
            PermissionStatus::Granted
        }
        PlatformPermission::Denied | PlatformPermission::Restricted => PermissionStatus::Denied,
        PlatformPermission::NotDetermined | PlatformPermission::Unknown => {
            PermissionStatus::Unknown
        }
    }
}

/// The audio permission, derived from `Capture` consent, the platform
/// permission and the Phase 2 gate's verdict on them (`gate`). Consent the
/// gate finds stale reads `unknown`: it must be asked again. By
/// construction `allows_capture()` agrees with the gate.
pub fn audio_permission(
    consent: ConsentState,
    platform: PlatformPermission,
    gate: CaptureAuthorization,
) -> EffectivePermission {
    let user = match consent {
        ConsentState::Granted { .. } => {
            if gate == CaptureAuthorization::Denied(AuthorizationDenial::ConsentStale) {
                PermissionStatus::Unknown
            } else {
                PermissionStatus::Granted
            }
        }
        ConsentState::Denied => PermissionStatus::Denied,
        ConsentState::Revoked { .. } => PermissionStatus::Revoked,
        ConsentState::Unknown => PermissionStatus::Unknown,
    };
    EffectivePermission {
        user,
        platform: platform_status(platform),
    }
}

/// Host-reported permissions of one modality that captures.
#[derive(Clone, Debug, Default)]
pub(crate) struct Reported {
    states: BTreeMap<(PermissionSource, PermissionScope), PermissionState>,
}

impl Reported {
    /// Record a state; `true` when it changed what was recorded.
    pub(crate) fn record(&mut self, state: PermissionState) -> bool {
        let key = (state.source, state.scope);
        match self.states.get(&key) {
            Some(s) if s.status == state.status => false,
            _ => {
                self.states.insert(key, state);
                true
            }
        }
    }

    fn side(&self, side: PermissionSource, source: Option<SourceId>) -> PermissionStatus {
        source
            .and_then(|id| {
                self.states
                    .get(&(side, PermissionScope::Source { source: id }))
            })
            .or_else(|| self.states.get(&(side, PermissionScope::Session)))
            .map_or(PermissionStatus::Unknown, |s| s.status)
    }

    /// What applies to `source` (or to the session when `None`): per side,
    /// the source-scoped state, else the session-scoped one, else unknown.
    pub(crate) fn effective(&self, source: Option<SourceId>) -> EffectivePermission {
        EffectivePermission {
            user: self.side(PermissionSource::User, source),
            platform: self.side(PermissionSource::Platform, source),
        }
    }

    pub(crate) fn states(&self) -> impl Iterator<Item = &PermissionState> {
        self.states.values()
    }
}

/// The recorded states of the derived audio permission.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Derived {
    pub(crate) user: PermissionState,
    pub(crate) platform: PermissionState,
}

impl Derived {
    pub(crate) fn new(p: EffectivePermission, at: MonotonicTime) -> Self {
        let state = |source, status| PermissionState {
            modality: ModalityKind::Audio,
            status,
            source,
            scope: PermissionScope::Session,
            at,
        };
        Self {
            user: state(PermissionSource::User, p.user),
            platform: state(PermissionSource::Platform, p.platform),
        }
    }

    pub(crate) fn effective(&self) -> EffectivePermission {
        EffectivePermission {
            user: self.user.status,
            platform: self.platform.status,
        }
    }

    /// Apply a new derivation; the states that changed.
    pub(crate) fn update(
        &mut self,
        p: EffectivePermission,
        at: MonotonicTime,
    ) -> Vec<PermissionState> {
        let mut changed = Vec::new();
        for (slot, status) in [(&mut self.user, p.user), (&mut self.platform, p.platform)] {
            if slot.status != status {
                slot.status = status;
                slot.at = at;
                changed.push(*slot);
            }
        }
        changed
    }
}
