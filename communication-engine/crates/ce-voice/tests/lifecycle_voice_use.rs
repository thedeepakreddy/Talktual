//! Phase 9: the voice lifecycle as the speech-delivery voice-use policy.
//! Speaking with a profile voice is the `create` scope, which Phase 8 does
//! not serve: every decision is `restricted`, audited, whatever the grant
//! holds. Nothing here can allow a profile voice.

mod common;

use ce_core::delivery::{VoiceUse, VoiceUseAuthorizer};
use ce_core::voice::*;
use common::*;

#[test]
fn profile_voice_use_is_denied_as_restricted_and_audited() {
    let h = harness();
    let g = h.grant(
        "subj-a",
        session(1),
        &[VoiceScope::Enroll, VoiceScope::ReadProfile],
    );
    let profile = enroll(&h, &g);
    let c = ctx(&g);
    let authorizer: &dyn VoiceUseAuthorizer = h.lc.as_ref();
    for profile in [Some(profile), None] {
        let use_ = VoiceUse {
            context: &c,
            profile,
            mode: CreationMode::ProfileBased,
        };
        for d in [
            authorizer.authorize_voice_use(&use_),
            authorizer.recheck_voice_use(&use_),
        ] {
            assert_eq!(
                d,
                PolicyDecision::Deny {
                    reason: DenyReason::Restricted
                }
            );
        }
        assert_eq!(last_denial(&h), Some(DenyReason::Restricted));
    }
    // An unknown grant is still `restricted`: the scope check comes first,
    // so the answer does not reveal whether a grant exists.
    let mut other = c.clone();
    other.grant = ce_core::ids::VoiceGrantId::from_uuid(uuid::Uuid::from_u128(999));
    let d = h.lc.authorize_voice_use(&VoiceUse {
        context: &other,
        profile: None,
        mode: CreationMode::ProfileBased,
    });
    assert!(!d.allowed());
    // The denial counted no use of the grant.
    let st = h.lc.grant_status(g.id).unwrap();
    assert_eq!(st, Some(GrantStatus::Active));
}
