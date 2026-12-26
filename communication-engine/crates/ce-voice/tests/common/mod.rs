//! Shared harness for the Phase 8.4 lifecycle tests.
//!
//! Everything here is deterministic test support:
//! * a manual clock and sequential ids;
//! * a host consent source the test controls (including failure);
//! * fault-injecting wrappers around the in-memory reference stores;
//! * a gate that holds the **real** DSP analyzer mid-analysis, so races
//!   with revocation, erasure and competing updates are forced rather than
//!   hoped for. The gate only delays; the analysis is the real one.
//!
//! Audio is synthetic (`ce_voice::synth`): not speech and not anyone's
//! voice. It is supplied as a host clip because enrollment refuses
//! `InputSource::Synthetic` by design. These tests validate lifecycle
//! behaviour, not biometric accuracy.

#![allow(dead_code, unreachable_pub)]

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use ce_core::CeError;
use ce_core::audio::{AudioBlock, AudioFrameMeta, ChannelLayout, SampleFormat};
use ce_core::ids::*;
use ce_core::privacy::ConsentState;
use ce_core::time::{Clock, MonotonicTime, WallTime};
use ce_core::voice::*;
use ce_voice::analyzer::{AnalysisInputs, AnalyzerError, DspAnalyzer, VoiceAnalyzer};
use ce_voice::lifecycle::policy::ConsentSource;
use ce_voice::lifecycle::store::{
    GrantStore, InMemoryGrantStore, InMemoryProfileStore, ProfileRecord, ProfileStore,
};
use ce_voice::representation::{Representer, StatsRepresenter};
use ce_voice::synth::{SynthVoice, voice};
use ce_voice::*;
use uuid::Uuid;

pub const RATE: u32 = 16_000;
pub const T0: u64 = 1_700_000_000_000_000_000;

#[derive(Debug)]
pub struct ManualClock(AtomicU64);
impl ManualClock {
    pub fn advance_ms(&self, ms: u64) {
        self.0.fetch_add(ms * 1_000_000, Ordering::SeqCst);
    }
}
impl Clock for ManualClock {
    fn wall(&self) -> WallTime {
        WallTime::from_unix_nanos(self.0.load(Ordering::SeqCst))
    }
    fn monotonic(&self) -> MonotonicTime {
        MonotonicTime::from_nanos(self.0.load(Ordering::SeqCst) - T0)
    }
}

#[derive(Debug, Default)]
pub struct Seq(AtomicU64);
impl IdGenerator for Seq {
    fn generate(&self) -> Uuid {
        Uuid::from_u128(u128::from(self.0.fetch_add(1, Ordering::SeqCst) + 1_000))
    }
}

/// Host consent: per session, plus a failure switch.
#[derive(Debug, Default)]
pub struct Consent {
    pub states: Mutex<HashMap<SessionId, ConsentState>>,
    pub fail: AtomicBool,
}
impl Consent {
    pub fn set(&self, s: SessionId, c: ConsentState) {
        self.states.lock().unwrap().insert(s, c);
    }
}
impl ConsentSource for Consent {
    fn voice_profile_consent(&self, session: SessionId) -> Result<ConsentState, CeError> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(CeError::internal(
                "test.consent_down",
                "consent source unavailable",
            ));
        }
        Ok(self
            .states
            .lock()
            .unwrap()
            .get(&session)
            .copied()
            .unwrap_or_default())
    }
}

/// Fault switches. Counters mean "fail the next N calls".
#[derive(Debug, Default)]
pub struct Faults {
    pub insert: AtomicU32,
    pub remove: AtomicU32,
    pub replace: AtomicU32,
    pub get: AtomicU32,
    pub ids: AtomicU32,
    pub corrupt: AtomicBool,
    /// Silent metadata corruption: the first stored representation's
    /// source rate changes; its values do not (Phase 8.7).
    pub corrupt_meta: AtomicBool,
    pub grant_get: AtomicU32,
    pub grant_put: AtomicU32,
    /// Successful `replace` writes into the profile store (F-1 evidence).
    pub writes: AtomicU32,
    /// The last record written by `replace` (F-1 evidence).
    pub last_written: Mutex<Option<ProfileRecord>>,
    /// Holds a `replace` (under the lifecycle's commit lock) when armed
    /// (F-2 race schedules).
    pub replace_gate: Gate,
    /// Holds a grant-store `put` (under the commit lock) when armed (F-2).
    pub grant_put_gate: Gate,
    /// Insert stores the record but still reports failure.
    pub insert_then_fail: AtomicBool,
}

fn take(c: &AtomicU32) -> bool {
    c.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
        .is_ok()
}

fn boom() -> CeError {
    CeError::internal("test.store_down", "injected store failure")
}

pub struct FaultyProfiles {
    pub inner: InMemoryProfileStore,
    pub faults: Arc<Faults>,
}
impl ProfileStore for FaultyProfiles {
    fn insert(&mut self, r: ProfileRecord) -> Result<(), CeError> {
        if take(&self.faults.insert) {
            return Err(boom());
        }
        if self.faults.insert_then_fail.load(Ordering::SeqCst) {
            self.inner.insert(r)?;
            return Err(boom());
        }
        self.inner.insert(r)
    }
    fn get(&self, id: VoiceProfileId) -> Result<Option<ProfileRecord>, CeError> {
        if take(&self.faults.get) {
            return Err(boom());
        }
        let mut r = self.inner.get(id)?;
        if self.faults.corrupt.load(Ordering::SeqCst) {
            if let Some(rec) = &mut r {
                // Silent corruption: a value flips, nothing else changes.
                if let Some(v) = rec.values.first_mut().and_then(|v| v.values.first_mut()) {
                    *v += 0.25;
                }
            }
        }
        if self.faults.corrupt_meta.load(Ordering::SeqCst) {
            if let Some(src) = r
                .as_mut()
                .and_then(|rec| rec.values.first_mut())
                .and_then(|v| v.meta.source.as_mut())
            {
                src.sample_rate_hz = 44_100;
            }
        }
        Ok(r)
    }
    fn replace(&mut self, r: ProfileRecord, v: u32) -> Result<(), CeError> {
        self.faults.replace_gate.pass();
        if take(&self.faults.replace) {
            return Err(boom());
        }
        let written = r.clone();
        self.inner.replace(r, v)?;
        self.faults.writes.fetch_add(1, Ordering::SeqCst);
        *self.faults.last_written.lock().unwrap() = Some(written);
        Ok(())
    }
    fn remove(&mut self, id: VoiceProfileId) -> Result<bool, CeError> {
        if take(&self.faults.remove) {
            return Err(boom());
        }
        self.inner.remove(id)
    }
    fn ids(&self) -> Result<Vec<VoiceProfileId>, CeError> {
        if take(&self.faults.ids) {
            return Err(boom());
        }
        self.inner.ids()
    }
    fn len(&self) -> usize {
        self.inner.len()
    }
}

pub struct FaultyGrants {
    pub inner: InMemoryGrantStore,
    pub faults: Arc<Faults>,
}
impl GrantStore for FaultyGrants {
    fn insert(&mut self, g: VoiceGrant) -> Result<(), CeError> {
        self.inner.insert(g)
    }
    fn get(&self, id: VoiceGrantId) -> Result<Option<VoiceGrant>, CeError> {
        if take(&self.faults.grant_get) {
            return Err(boom());
        }
        self.inner.get(id)
    }
    fn put(&mut self, g: VoiceGrant) -> Result<(), CeError> {
        self.faults.grant_put_gate.pass();
        if take(&self.faults.grant_put) {
            return Err(boom());
        }
        self.inner.put(g)
    }
    fn remove(&mut self, id: VoiceGrantId) -> Result<bool, CeError> {
        self.inner.remove(id)
    }
    fn ids(&self) -> Result<Vec<VoiceGrantId>, CeError> {
        self.inner.ids()
    }
    fn len(&self) -> usize {
        self.inner.len()
    }
}

/// Holds an analysis inside the analyzer until released.
#[derive(Debug, Default)]
pub struct Gate {
    m: Mutex<(bool, bool, bool)>, // (armed, entered, released)
    cv: Condvar,
}
impl Gate {
    pub fn arm(&self) {
        *self.m.lock().unwrap() = (true, false, false);
    }
    pub fn wait_entered(&self) {
        let mut g = self.m.lock().unwrap();
        while !g.1 {
            g = self.cv.wait(g).unwrap();
        }
    }
    pub fn release(&self) {
        let mut g = self.m.lock().unwrap();
        g.2 = true;
        self.cv.notify_all();
    }
    pub fn pass(&self) {
        let mut g = self.m.lock().unwrap();
        if !g.0 {
            return;
        }
        g.1 = true;
        self.cv.notify_all();
        while !g.2 {
            g = self.cv.wait(g).unwrap();
        }
        g.0 = false;
    }
}

/// The real DSP analyzer behind a gate (delay only).
pub struct GatedDsp(pub Arc<Gate>);
impl VoiceAnalyzer for GatedDsp {
    fn capabilities(&self) -> VoiceCapabilities {
        DspAnalyzer.capabilities()
    }
    fn analyze(
        &mut self,
        inputs: &AnalysisInputs<'_>,
        budget: &Budget,
    ) -> Result<VoiceCharacterization, AnalyzerError> {
        self.0.pass();
        DspAnalyzer.analyze(inputs, budget)
    }
}

pub struct Harness {
    pub lc: Arc<VoiceLifecycle>,
    pub clock: Arc<ManualClock>,
    pub consent: Arc<Consent>,
    pub faults: Arc<Faults>,
    pub gate: Arc<Gate>,
}

pub fn settings() -> VoiceSettings {
    VoiceSettings::default()
}

pub fn harness() -> Harness {
    harness_with(settings(), LifecycleLimits::default(), None)
}

/// An analyzer and its representers.
pub type Adapters = (Box<dyn VoiceAnalyzer>, Vec<Box<dyn Representer>>);

pub fn harness_with(
    settings: VoiceSettings,
    limits: LifecycleLimits,
    pipeline: Option<Adapters>,
) -> Harness {
    harness_full(settings, limits, pipeline, Arc::new(CosineComparator))
}

/// Like [`harness_with`], with an injected comparator (Phase 8.7).
pub fn harness_full(
    settings: VoiceSettings,
    limits: LifecycleLimits,
    pipeline: Option<Adapters>,
    comparator: Arc<dyn Comparator>,
) -> Harness {
    let gate = Arc::new(Gate::default());
    let (analyzer, reps) = pipeline.unwrap_or_else(|| {
        (
            Box::new(GatedDsp(gate.clone())) as Box<dyn VoiceAnalyzer>,
            vec![Box::new(StatsRepresenter) as Box<dyn Representer>],
        )
    });
    let pipeline = AnalysisPipeline::new(settings.clone(), analyzer, reps).unwrap();
    let clock = Arc::new(ManualClock(AtomicU64::new(T0)));
    let consent = Arc::new(Consent::default());
    let faults = Arc::new(Faults::default());
    let deps = LifecycleDeps {
        clock: clock.clone(),
        ids: Arc::new(Seq::default()),
        consent: consent.clone(),
        grants: Box::new(FaultyGrants {
            inner: InMemoryGrantStore::new(settings.resources.max_grants as usize),
            faults: faults.clone(),
        }),
        profiles: Box::new(FaultyProfiles {
            inner: InMemoryProfileStore::new(settings.resources.max_profiles as usize),
            faults: faults.clone(),
        }),
        comparator,
    };
    let lc = Arc::new(VoiceLifecycle::new(settings, limits, pipeline, deps).unwrap());
    Harness {
        lc,
        clock,
        consent,
        faults,
        gate,
    }
}

pub fn session(n: u128) -> SessionId {
    SessionId::from_uuid(Uuid::from_u128(n))
}

pub fn subject(s: &str) -> SubjectRef {
    SubjectRef::parse(s).unwrap()
}

pub fn purpose() -> PurposeRef {
    PurposeRef::parse("accessibility.voice-notes").unwrap()
}

impl Harness {
    /// Grant consent for the session and issue a grant.
    pub fn grant(&self, who: &str, sess: SessionId, scopes: &[VoiceScope]) -> VoiceGrant {
        self.grant_with(who, sess, scopes, 3_600_000, None)
    }

    pub fn grant_with(
        &self,
        who: &str,
        sess: SessionId,
        scopes: &[VoiceScope],
        ttl_ms: u64,
        max_uses: Option<u32>,
    ) -> VoiceGrant {
        self.consent.set(
            sess,
            ConsentState::Granted {
                at: WallTime::from_unix_nanos(T0),
            },
        );
        self.lc
            .issue_grant(&GrantRequest {
                subject: subject(who),
                session: sess,
                scopes: scopes.iter().copied().collect::<BTreeSet<_>>(),
                purpose: purpose(),
                granted_by: subject("consent-record-1"),
                ttl_ms,
                max_uses,
            })
            .unwrap()
    }

    pub fn status(&self) -> ce_voice::lifecycle::LifecycleStatus {
        self.lc.status().unwrap()
    }
}

pub fn ctx(g: &VoiceGrant) -> RequestContext {
    RequestContext {
        subject: g.subject.clone(),
        session: g.session,
        grant: g.id,
        purpose: g.purpose.clone(),
        correlation: CorrelationId::from_uuid(Uuid::from_u128(77)),
    }
}

pub const ALL_LIFECYCLE: [VoiceScope; 5] = [
    VoiceScope::Enroll,
    VoiceScope::ReadProfile,
    VoiceScope::ExtractRepresentation,
    VoiceScope::ModifyProfile,
    VoiceScope::Delete,
];

pub fn blocks(samples: &[f32], sess: SessionId) -> Vec<AudioBlock> {
    let per = (RATE / 50) as usize;
    samples
        .chunks(per)
        .enumerate()
        .map(|(i, c)| AudioBlock {
            meta: AudioFrameMeta {
                stream_id: AudioStreamId::from_uuid(Uuid::from_u128(1)),
                session_id: sess,
                correlation_id: CorrelationId::from_uuid(Uuid::from_u128(3)),
                sequence: i as u64,
                frame_index: (i * per) as u64,
                frames: c.len() as u32,
                sample_rate: RATE,
                channels: 1,
                layout: ChannelLayout::Mono,
                sample_format: SampleFormat::F32,
                timestamp: MonotonicTime::from_nanos(0),
                host_time: MonotonicTime::from_nanos(0),
                device_time: None,
                discontinuity: None,
            },
            samples: c.to_vec(),
        })
        .collect()
}

pub fn sample_of(g: &VoiceGrant, samples: &[f32]) -> AnalysisRequest {
    AnalysisRequest {
        subject: g.subject.clone(),
        grant: g.id,
        provenance: InputProvenance {
            source: InputSource::HostClip,
            session: g.session,
        },
        audio: blocks(samples, g.session),
        options: AnalysisOptions {
            representations: vec![RepresentationKind::AcousticStatistics],
            ..Default::default()
        },
    }
}

pub fn voice_clip(f0: f32, secs: f32) -> Vec<f32> {
    voice(
        &SynthVoice {
            f0,
            ..Default::default()
        },
        RATE,
        secs,
    )
}

pub fn sample(g: &VoiceGrant) -> AnalysisRequest {
    sample_of(g, &voice_clip(140.0, 2.0))
}

pub fn request(g: &VoiceGrant) -> EnrollmentRequest {
    EnrollmentRequest {
        subject: g.subject.clone(),
        session: g.session,
        grant: g.id,
        profile_kind: ProfileKind::Session,
        requirements: EnrollmentRequirements {
            min_total_speech_ms: 1_000,
            min_samples: 1,
            representations: vec![RepresentationKind::AcousticStatistics],
        },
    }
}

/// Enroll one profile end to end; returns its id.
pub fn enroll(h: &Harness, g: &VoiceGrant) -> VoiceProfileId {
    let c = ctx(g);
    let e = h.lc.begin_enrollment(&c, &request(g)).unwrap();
    let st =
        h.lc.add_sample(&c, e.id, &sample(g), &Budget::unbounded())
            .unwrap();
    assert_eq!(st.samples_accepted, 1, "{st:?}");
    let done = h.lc.finish_enrollment(&c, e.id).unwrap();
    assert_eq!(done.state, EnrollmentState::Completed, "{done:?}");
    done.profile.unwrap()
}

pub fn code(e: &CeError) -> &str {
    e.code()
}

/// The denial reason recorded by the last authorization audit record.
pub fn last_denial(h: &Harness) -> Option<DenyReason> {
    h.lc.audit_records()
        .unwrap()
        .iter()
        .rev()
        .find_map(|r| match &r.event {
            VoiceEvent::Authorization { denied, .. } => Some(*denied),
            _ => None,
        })
        .flatten()
}
