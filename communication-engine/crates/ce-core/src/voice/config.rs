//! Voice settings (Phase 8): typed, validated, bounded, fingerprinted.
//!
//! Defaults are conservative and privacy-first: in-process adapters only,
//! no persistence, short result lifetimes.

use serde::{Deserialize, Serialize};

use crate::error::CeError;

use super::common::{VoiceLocality, codes, fingerprint};

/// Where voice adapters may run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceLocalityPolicy {
    /// Allow adapters in another local process. Default false.
    pub allow_local_service: bool,
    /// Allow remote adapters (voice data leaves the device). Default false;
    /// no remote adapter is approved in Phase 8.
    pub allow_remote: bool,
}

impl VoiceLocalityPolicy {
    /// Whether an adapter of this locality may run.
    pub fn permits(&self, l: VoiceLocality) -> bool {
        match l {
            VoiceLocality::InProcess => true,
            VoiceLocality::LocalService => self.allow_local_service,
            VoiceLocality::Remote => self.allow_remote,
        }
    }
}

/// Audio accepted for voice analysis and enrollment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceInputLimits {
    /// Lowest sample rate, Hz. Default 8000.
    pub min_sample_rate: u32,
    /// Highest sample rate, Hz. Default 48 000.
    pub max_sample_rate: u32,
    /// Most channels. Default 2 (mixed down for analysis).
    pub max_channels: u16,
    /// Longest clip, ms. Default 30 000.
    pub max_clip_ms: u32,
    /// Least detected speech for analysis to be eligible, ms. Default 1000.
    pub min_speech_ms: u32,
}

impl Default for VoiceInputLimits {
    fn default() -> Self {
        Self {
            min_sample_rate: 8_000,
            max_sample_rate: 48_000,
            max_channels: 2,
            max_clip_ms: 30_000,
            min_speech_ms: 1_000,
        }
    }
}

/// Resource bounds of the voice job service.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceResourceLimits {
    /// Jobs running at once (1..=16). Default 2.
    pub max_concurrent_jobs: u32,
    /// Jobs waiting (1..=1024). Default 16. Beyond it requests are refused.
    pub job_queue: u32,
    /// Per-job deadline, ms (100..=600 000). Default 5000.
    pub job_deadline_ms: u64,
    /// No progress for this long → stalled and abandoned (100..=600 000).
    /// Default 10 000.
    pub stall_timeout_ms: u64,
    /// Analysis and comparison results kept for the caller, ms
    /// (1000..=3 600 000). Default 60 000.
    pub result_ttl_ms: u64,
    /// Results kept at once (1..=1024). Default 64.
    pub max_results: u32,
    /// Enrollments open at once (1..=256). Default 8.
    pub max_enrollments: u32,
    /// Samples per enrollment (1..=64). Default 8.
    pub max_samples_per_enrollment: u32,
    /// An enrollment awaiting input expires after this, ms. Default 600 000.
    pub enrollment_ttl_ms: u64,
    /// Profiles held at once (1..=4096). Default 64.
    pub max_profiles: u32,
    /// Grants held at once (1..=4096). Default 256.
    pub max_grants: u32,
    /// Largest representation, in values (1..=65 536). Default 1024.
    pub max_representation_dims: u32,
    /// Representations per profile (1..=32). Default 4.
    pub max_representations_per_profile: u32,
}

impl Default for VoiceResourceLimits {
    fn default() -> Self {
        Self {
            max_concurrent_jobs: 2,
            job_queue: 16,
            job_deadline_ms: 5_000,
            stall_timeout_ms: 10_000,
            result_ttl_ms: 60_000,
            max_results: 64,
            max_enrollments: 8,
            max_samples_per_enrollment: 8,
            enrollment_ttl_ms: 600_000,
            max_profiles: 64,
            max_grants: 256,
            max_representation_dims: 1_024,
            max_representations_per_profile: 4,
        }
    }
}

/// Engine-wide voice settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceSettings {
    /// Accepted input.
    pub input: VoiceInputLimits,
    /// Resource bounds.
    pub resources: VoiceResourceLimits,
    /// Adapter locality.
    pub policy: VoiceLocalityPolicy,
}

fn bad(field: &'static str, allowed: &'static str) -> CeError {
    CeError::invalid_config(
        codes::CONFIG_INVALID,
        "voice configuration value is invalid",
    )
    .with_context("field", field)
    .with_context("allowed", allowed)
}

impl VoiceSettings {
    /// Validate ranges and relationships.
    pub fn validate(&self) -> Result<(), CeError> {
        let i = &self.input;
        if !(8_000..=192_000).contains(&i.min_sample_rate)
            || !(8_000..=192_000).contains(&i.max_sample_rate)
            || i.min_sample_rate > i.max_sample_rate
        {
            return Err(bad("input.sample_rate", "8000..=192000, min <= max"));
        }
        if !(1..=8).contains(&i.max_channels) {
            return Err(bad("input.max_channels", "1..=8"));
        }
        if !(100..=300_000).contains(&i.max_clip_ms) {
            return Err(bad("input.max_clip_ms", "100..=300000"));
        }
        if i.min_speech_ms > i.max_clip_ms {
            return Err(bad("input.min_speech_ms", "<= max_clip_ms"));
        }
        let r = &self.resources;
        let checks: [(bool, &'static str, &'static str); 13] = [
            (
                (1..=16).contains(&r.max_concurrent_jobs),
                "resources.max_concurrent_jobs",
                "1..=16",
            ),
            (
                (1..=1_024).contains(&r.job_queue),
                "resources.job_queue",
                "1..=1024",
            ),
            (
                (100..=600_000).contains(&r.job_deadline_ms),
                "resources.job_deadline_ms",
                "100..=600000",
            ),
            (
                (100..=600_000).contains(&r.stall_timeout_ms),
                "resources.stall_timeout_ms",
                "100..=600000",
            ),
            (
                (1_000..=3_600_000).contains(&r.result_ttl_ms),
                "resources.result_ttl_ms",
                "1000..=3600000",
            ),
            (
                (1..=1_024).contains(&r.max_results),
                "resources.max_results",
                "1..=1024",
            ),
            (
                (1..=256).contains(&r.max_enrollments),
                "resources.max_enrollments",
                "1..=256",
            ),
            (
                (1..=64).contains(&r.max_samples_per_enrollment),
                "resources.max_samples_per_enrollment",
                "1..=64",
            ),
            (
                (1_000..=86_400_000).contains(&r.enrollment_ttl_ms),
                "resources.enrollment_ttl_ms",
                "1000..=86400000",
            ),
            (
                (1..=4_096).contains(&r.max_profiles),
                "resources.max_profiles",
                "1..=4096",
            ),
            (
                (1..=4_096).contains(&r.max_grants),
                "resources.max_grants",
                "1..=4096",
            ),
            (
                (1..=65_536).contains(&r.max_representation_dims),
                "resources.max_representation_dims",
                "1..=65536",
            ),
            (
                (1..=32).contains(&r.max_representations_per_profile),
                "resources.max_representations_per_profile",
                "1..=32",
            ),
        ];
        for (ok, field, allowed) in checks {
            if !ok {
                return Err(bad(field, allowed));
            }
        }
        if r.stall_timeout_ms < r.job_deadline_ms {
            return Err(bad(
                "resources.stall_timeout_ms",
                ">= job_deadline_ms (a job may run up to its deadline)",
            ));
        }
        Ok(())
    }

    /// Non-cryptographic fingerprint of the settings (16 hex digits).
    pub fn fingerprint(&self) -> String {
        fingerprint(&format!("voice.v1|{self:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_validate_round_trip_and_are_private() {
        let s = VoiceSettings::default();
        s.validate().unwrap();
        assert!(!s.policy.allow_remote && !s.policy.allow_local_service);
        assert!(s.policy.permits(VoiceLocality::InProcess));
        assert!(!s.policy.permits(VoiceLocality::Remote));
        let back: VoiceSettings =
            serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.fingerprint(), s.fingerprint());
        assert_eq!(s.fingerprint().len(), 16);
        assert!(serde_json::from_str::<VoiceSettings>(r#"{"persist":true}"#).is_err());
    }

    #[test]
    fn every_bound_is_enforced_with_one_code() {
        type M = Box<dyn Fn(&mut VoiceSettings)>;
        let cases: Vec<M> = vec![
            Box::new(|s| s.input.min_sample_rate = 100),
            Box::new(|s| s.input.max_sample_rate = 500_000),
            Box::new(|s| {
                s.input.min_sample_rate = 48_000;
                s.input.max_sample_rate = 16_000;
            }),
            Box::new(|s| s.input.max_channels = 0),
            Box::new(|s| s.input.max_clip_ms = 10),
            Box::new(|s| s.input.min_speech_ms = 400_000),
            Box::new(|s| s.resources.max_concurrent_jobs = 0),
            Box::new(|s| s.resources.max_concurrent_jobs = 17),
            Box::new(|s| s.resources.job_queue = 0),
            Box::new(|s| s.resources.job_deadline_ms = 1),
            Box::new(|s| s.resources.stall_timeout_ms = 1),
            Box::new(|s| s.resources.result_ttl_ms = 1),
            Box::new(|s| s.resources.max_results = 0),
            Box::new(|s| s.resources.max_enrollments = 0),
            Box::new(|s| s.resources.max_samples_per_enrollment = 100),
            Box::new(|s| s.resources.enrollment_ttl_ms = 1),
            Box::new(|s| s.resources.max_profiles = 0),
            Box::new(|s| s.resources.max_grants = 0),
            Box::new(|s| s.resources.max_representation_dims = 0),
            Box::new(|s| s.resources.max_representations_per_profile = 0),
            Box::new(|s| {
                s.resources.job_deadline_ms = 20_000;
                s.resources.stall_timeout_ms = 10_000;
            }),
        ];
        for (i, m) in cases.iter().enumerate() {
            let mut s = VoiceSettings::default();
            m(&mut s);
            let e = s.validate().expect_err(&format!("case {i}"));
            assert_eq!(e.code(), codes::CONFIG_INVALID, "case {i}");
        }
    }

    #[test]
    fn fingerprint_tracks_changes() {
        let a = VoiceSettings::default();
        let mut b = a.clone();
        b.resources.job_queue = 8;
        assert_ne!(a.fingerprint(), b.fingerprint());
    }
}
