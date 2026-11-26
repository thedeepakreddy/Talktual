//! Phase 8.4 lifecycle measurements (synthetic, in-memory, single
//! process): wall time per operation, erasure cost by size, and stored
//! size per profile. Audio is `ce_voice::synth` (not speech).
//!
//! `cargo run --release -p ce-voice --example lifecycle_bench`

#![allow(clippy::print_stdout)]

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use ce_core::CeError;
use ce_core::audio::{AudioBlock, AudioFrameMeta, ChannelLayout, SampleFormat};
use ce_core::ids::*;
use ce_core::privacy::ConsentState;
use ce_core::time::{Clock, MonotonicTime, WallTime};
use ce_core::voice::*;
use ce_voice::lifecycle::policy::ConsentSource;
use ce_voice::synth::{SynthVoice, voice};
use ce_voice::*;
use uuid::Uuid;

const RATE: u32 = 16_000;

#[derive(Debug)]
struct Fixed(AtomicU64);
impl Clock for Fixed {
    fn wall(&self) -> WallTime {
        WallTime::from_unix_nanos(self.0.load(Ordering::SeqCst))
    }
    fn monotonic(&self) -> MonotonicTime {
        MonotonicTime::from_nanos(0)
    }
}

#[derive(Debug, Default)]
struct Seq(AtomicU64);
impl IdGenerator for Seq {
    fn generate(&self) -> Uuid {
        Uuid::from_u128(u128::from(self.0.fetch_add(1, Ordering::SeqCst) + 1))
    }
}

#[derive(Debug)]
struct Always;
impl ConsentSource for Always {
    fn voice_profile_consent(&self, _: SessionId) -> Result<ConsentState, CeError> {
        Ok(ConsentState::Granted {
            at: WallTime::from_unix_nanos(1),
        })
    }
}

fn lifecycle(max_profiles: u32) -> VoiceLifecycle {
    let mut settings = VoiceSettings::default();
    settings.resources.max_profiles = max_profiles;
    settings.resources.max_grants = 4_096;
    let pipeline = AnalysisPipeline::new(
        settings.clone(),
        Box::new(DspAnalyzer),
        vec![Box::new(StatsRepresenter)],
    )
    .unwrap();
    let deps = LifecycleDeps::in_memory(
        &settings,
        Arc::new(Fixed(AtomicU64::new(1_700_000_000_000_000_000))),
        Arc::new(Seq::default()),
        Arc::new(Always),
        Arc::new(CosineComparator),
    );
    let limits = LifecycleLimits {
        max_profiles_per_subject: 64,
        ..Default::default()
    };
    VoiceLifecycle::new(settings, limits, pipeline, deps).unwrap()
}

fn grant(lc: &VoiceLifecycle, who: &str, session: SessionId) -> VoiceGrant {
    lc.issue_grant(&GrantRequest {
        subject: SubjectRef::parse(who).unwrap(),
        session,
        scopes: [
            VoiceScope::Enroll,
            VoiceScope::ReadProfile,
            VoiceScope::ExtractRepresentation,
            VoiceScope::ModifyProfile,
            VoiceScope::Delete,
        ]
        .into_iter()
        .collect::<BTreeSet<_>>(),
        purpose: PurposeRef::parse("bench.lifecycle").unwrap(),
        granted_by: SubjectRef::parse("bench-consent").unwrap(),
        ttl_ms: 3_600_000,
        max_uses: None,
    })
    .unwrap()
}

fn ctx(g: &VoiceGrant) -> RequestContext {
    RequestContext {
        subject: g.subject.clone(),
        session: g.session,
        grant: g.id,
        purpose: g.purpose.clone(),
        correlation: CorrelationId::from_uuid(Uuid::from_u128(1)),
    }
}

fn sample(g: &VoiceGrant, secs: f32) -> AnalysisRequest {
    let x = voice(&SynthVoice::default(), RATE, secs);
    let per = (RATE / 50) as usize;
    let audio = x
        .chunks(per)
        .enumerate()
        .map(|(i, c)| AudioBlock {
            meta: AudioFrameMeta {
                stream_id: AudioStreamId::from_uuid(Uuid::from_u128(1)),
                session_id: g.session,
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
        .collect();
    AnalysisRequest {
        subject: g.subject.clone(),
        grant: g.id,
        provenance: InputProvenance {
            source: InputSource::HostClip,
            session: g.session,
        },
        audio,
        options: AnalysisOptions {
            representations: vec![RepresentationKind::AcousticStatistics],
            ..Default::default()
        },
    }
}

fn enroll(lc: &VoiceLifecycle, g: &VoiceGrant, s: &AnalysisRequest) -> VoiceProfileId {
    let c = ctx(g);
    let e = lc
        .begin_enrollment(
            &c,
            &EnrollmentRequest {
                subject: g.subject.clone(),
                session: g.session,
                grant: g.id,
                profile_kind: ProfileKind::Session,
                requirements: EnrollmentRequirements {
                    min_total_speech_ms: 1_000,
                    min_samples: 1,
                    representations: vec![RepresentationKind::AcousticStatistics],
                },
            },
        )
        .unwrap();
    lc.add_sample(&c, e.id, s, &Budget::unbounded()).unwrap();
    lc.finish_enrollment(&c, e.id).unwrap().profile.unwrap()
}

fn time<T>(n: u32, mut f: impl FnMut(u32) -> T) -> f64 {
    let t = Instant::now();
    for i in 0..n {
        std::hint::black_box(f(i));
    }
    t.elapsed().as_secs_f64() * 1e6 / f64::from(n)
}

fn main() {
    println!("Phase 8.4 lifecycle measurements (synthetic, in memory, release build)\n");
    let lc = lifecycle(4_096);
    let s1 = SessionId::from_uuid(Uuid::from_u128(1));
    let g = grant(&lc, "bench-subject", s1);
    let c = ctx(&g);
    let clip = sample(&g, 2.0);

    let issue = time(200, |i| grant(&lc, &format!("issue-{i}"), s1));
    let enroll_us = time(20, |_| enroll(&lc, &g, &clip));
    let id = enroll(&lc, &g, &clip);
    let read = time(2_000, |_| lc.profile(&c, id).unwrap());
    let read_values = time(2_000, |_| lc.profile_representations(&c, id).unwrap());
    let list = time(500, |_| lc.list_profiles(&c, 64).unwrap());
    let mut v = lc.profile(&c, id).unwrap().version;
    let update = time(20, |_| {
        let p = lc
            .update_profile(&c, id, v, &clip, &Budget::unbounded())
            .unwrap();
        v = p.version;
    });
    let suspend = time(500, |_| {
        lc.suspend_profile(&c, id, v).unwrap();
        lc.reactivate_profile(&c, id, v + 1).unwrap();
        v += 2;
    }) / 2.0;
    println!("| operation | µs / op |");
    println!("|---|---|");
    println!("| issue grant | {issue:.1} |");
    println!("| enroll (begin + 2 s sample + finish) | {enroll_us:.0} |");
    println!("| read profile metadata | {read:.1} |");
    println!("| read representation values | {read_values:.1} |");
    println!("| list subject profiles (21 held) | {list:.1} |");
    println!("| update from a 2 s sample | {update:.0} |");
    println!("| suspend or reactivate | {suspend:.1} |");

    // Erasure cost by size (one subject holding n profiles).
    println!("\n| erasure | profiles | µs | state |");
    println!("|---|---|---|---|");
    for n in [1u32, 16, 64] {
        let lc = lifecycle(4_096);
        let g = grant(&lc, "erase-subject", s1);
        let clip = sample(&g, 2.0);
        for _ in 0..n {
            enroll(&lc, &g, &clip);
        }
        let t = Instant::now();
        let r = lc
            .erase(
                &ctx(&g),
                &VoiceErasureTarget::Subject {
                    subject: g.subject.clone(),
                },
            )
            .unwrap();
        println!(
            "| subject | {n} | {:.0} | {:?} |",
            t.elapsed().as_secs_f64() * 1e6,
            r.state
        );
        let g2 = grant(&lc, "revoke-subject", s1);
        let clip = sample(&g2, 2.0);
        for _ in 0..n {
            enroll(&lc, &g2, &clip);
        }
        let t = Instant::now();
        let r = lc.revoke_grant(g2.id).unwrap();
        println!(
            "| grant revocation | {n} | {:.0} | {:?} |",
            t.elapsed().as_secs_f64() * 1e6,
            r.erasure.state
        );
    }

    // Stored size per profile (serialized proxy for memory).
    let p = lc.profile(&c, id).unwrap();
    let vals = lc.profile_representations(&c, id).unwrap();
    let meta = serde_json::to_vec(&p).unwrap().len();
    let values: usize = vals.iter().map(|r| r.values.len() * 4).sum();
    println!(
        "\nper profile: metadata ≈ {meta} B serialized; representation values {values} B ({} f32)",
        values / 4
    );
    let st = lc.status().unwrap();
    println!(
        "audit ring: {} records held, {} dropped (capacity {})",
        st.audit_records,
        st.audit_dropped,
        lc.limits().audit_capacity
    );
}
