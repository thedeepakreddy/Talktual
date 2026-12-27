//! Phase 13 (ADR-0039): one session's modalities, without a runtime.
//!
//! Policy, permissions, devices, source order and alignment, OCR linkage,
//! captions, health isolation, bounds and serde. Every input is synthetic.

use ce_core::audio::{
    AudioDeviceDescriptor, AudioDeviceId, AudioStreamState, BackendInfo, ChannelMode,
    DeviceCatalog, FormatPreference, IdStability,
};
use ce_core::conversation::{
    Attribution, ClockDomain, Confidence, EvidenceSource, SegmentId, SegmentStatus, SpeakerId,
    SpeakerSegment, UnknownReason,
};
use ce_core::error::CeError;
use ce_core::ids::AudioStreamId;
use ce_core::intel::ScoreSemantics;
use ce_core::modality::{
    AlignmentBasis, CaptionPreferences, CaptionStatus, ConfidenceScale, DegradedReason,
    DeviceCapabilities, DeviceLifecycle, EffectivePermission, FrameInput, FrameIntegrity, FrameKey,
    FrameRetention, InputPayload, ModalityEvent, ModalityHealth, ModalityInput, ModalityKind,
    ModalityLimits, ModalityObservation, ModalityOutcome, ModalityPolicy, ModalityStatus,
    ModalityStopReason, ObservationOrigin, ObservationPayload, PermissionReport, PermissionScope,
    PermissionSource, PermissionStatus, PixelFormat, PixelRect, RawOcr, RawRegion, ScopedDeviceId,
    SourceClock, SourceDiscontinuity, SourceId, SourceSpec, SourceState, SourceTime,
    VisualCapabilities, codes,
};
use ce_core::privacy::DataClass;
use ce_core::speech::{
    HintSource, RecognitionMode, RevisionStatus, SpeechMeta, TranscriptDelta, TranscriptRevision,
    TranscriptText,
};
use ce_core::time::MonotonicTime;
use ce_modality::{AudioInput, MAX_DEVICES, Modalities, SEQUENCE_WINDOW, data_class};

// ---------------------------------------------------------------- helpers

const GRANTED: PermissionStatus = PermissionStatus::Granted;

fn ms(v: u64) -> MonotonicTime {
    MonotonicTime::from_nanos(v * 1_000_000)
}

fn perm(user: PermissionStatus, platform: PermissionStatus) -> EffectivePermission {
    EffectivePermission { user, platform }
}

fn audio(user: PermissionStatus, platform: PermissionStatus) -> AudioInput {
    AudioInput {
        permission: perm(user, platform),
        capture: Vec::new(),
    }
}

fn granted_audio(capture: Vec<AudioStreamState>) -> AudioInput {
    AudioInput {
        permission: perm(GRANTED, GRANTED),
        capture,
    }
}

fn policy(enabled: &[ModalityKind]) -> ModalityPolicy {
    ModalityPolicy {
        enabled: enabled.to_vec(),
        captions: enabled
            .contains(&ModalityKind::Captions)
            .then_some(CaptionPreferences {
                partials: true,
                speakers: false,
            }),
        limits: ModalityLimits::default(),
    }
}

fn start(p: ModalityPolicy) -> Modalities {
    let mut m = Modalities::start(1, p, audio(GRANTED, GRANTED), None, ms(0)).unwrap();
    m.take_events();
    m
}

fn visual() -> Modalities {
    start(policy(&[ModalityKind::VisualFrame, ModalityKind::Ocr]))
}

fn code(r: Result<impl std::fmt::Debug, CeError>) -> String {
    r.unwrap_err().code().to_owned()
}

fn field(e: &CeError) -> Option<String> {
    e.context()
        .iter()
        .find(|c| c.key == "field")
        .map(|c| c.value.clone())
}

fn caps() -> VisualCapabilities {
    VisualCapabilities {
        formats: vec![PixelFormat::Rgba8, PixelFormat::Jpeg],
        max_width: 1920,
        max_height: 1080,
    }
}

fn camera(clock: SourceClock) -> SourceSpec {
    SourceSpec {
        modality: ModalityKind::VisualFrame,
        clock: Some(clock),
        capabilities: Some(caps()),
    }
}

fn ocr_source() -> SourceSpec {
    SourceSpec {
        modality: ModalityKind::Ocr,
        clock: None,
        capabilities: None,
    }
}

fn report(
    status: PermissionStatus,
    side: PermissionSource,
    scope: PermissionScope,
) -> PermissionReport {
    PermissionReport {
        modality: ModalityKind::VisualFrame,
        status,
        source: side,
        scope,
    }
}

/// Grant both sides of the visual permission for the session.
fn grant_visual(m: &mut Modalities) {
    for side in [PermissionSource::User, PermissionSource::Platform] {
        m.report_permission(report(GRANTED, side, PermissionScope::Session), ms(1))
            .unwrap();
    }
}

fn at(v: u64) -> SourceTime {
    SourceTime {
        ticks: None,
        at: Some(ms(v)),
    }
}

fn ticks(t: u64, stamp: Option<u64>) -> SourceTime {
    SourceTime {
        ticks: Some(t),
        at: stamp.map(ms),
    }
}

fn frame(
    source: SourceId,
    sequence: u64,
    item: u64,
    iv: (SourceTime, SourceTime),
) -> ModalityInput {
    ModalityInput {
        source,
        sequence,
        item,
        revision: 0,
        discontinuity: None,
        payload: InputPayload::Frame(FrameInput {
            interval: iv,
            width: 640,
            height: 480,
            format: PixelFormat::Rgba8,
            integrity: FrameIntegrity::NotProvided,
        }),
    }
}

fn mono_frame(source: SourceId, sequence: u64, item: u64) -> ModalityInput {
    let t = item * 40;
    frame(source, sequence, item, (at(t), at(t + 40)))
}

fn ocr(source: SourceId, sequence: u64, revision: u32, of: FrameKey, text: &str) -> ModalityInput {
    ModalityInput {
        source,
        sequence,
        item: of.item,
        revision,
        discontinuity: None,
        payload: InputPayload::Ocr(RawOcr {
            frame: of,
            regions: vec![RawRegion {
                text: text.to_owned(),
                bounds: PixelRect {
                    x: 320,
                    y: 240,
                    width: 160,
                    height: 48,
                },
                confidence: Some(90.0),
                language: Some("en".to_owned()),
            }],
            scale: ConfidenceScale::Percent,
            semantics: ScoreSemantics::HeuristicConfidence,
            confidence: None,
            language: None,
        }),
    }
}

fn accepted(r: Result<ModalityOutcome, CeError>) -> ModalityObservation {
    match r.unwrap() {
        ModalityOutcome::Accepted(o) => *o,
        other => panic!("expected an accepted input, got {other:?}"),
    }
}

fn observations(events: &[ModalityEvent]) -> Vec<&ModalityObservation> {
    events
        .iter()
        .filter_map(|e| match e {
            ModalityEvent::Observation(o) => Some(o.as_ref()),
            _ => None,
        })
        .collect()
}

fn health(s: &ModalityStatus, kind: ModalityKind) -> ModalityHealth {
    s.modalities
        .iter()
        .find(|v| v.kind == kind)
        .map(|v| v.health.clone())
        .expect("modality in status")
}

fn stream() -> AudioStreamId {
    AudioStreamId::from_uuid(uuid::Uuid::from_bytes([7; 16]))
}

fn transcript(utt: u64, revision: u32, status: RevisionStatus, text: &str) -> TranscriptRevision {
    TranscriptRevision {
        meta: SpeechMeta {
            stream: stream(),
            utterance: utt,
            sequence_range: (0, 1),
            frame_range: (utt * 16_000, utt * 16_000 + 8_000),
            time_range: (ms(utt * 1_000), ms(utt * 1_000 + 500)),
            input_end_frame: utt * 16_000 + 8_000,
            discontinuity: None,
            mode: RecognitionMode::Full,
            hints: HintSource::Activity,
        },
        revision,
        status,
        text: TranscriptText {
            committed: text.into(),
            provisional: String::new(),
        },
        delta: TranscriptDelta::default(),
        commit_amended: false,
        words: None,
        score: None,
        language: None,
        final_reason: None,
    }
}

fn segment(utt: u64, id: u64, revision: u32, speaker: Option<u32>) -> SpeakerSegment {
    SpeakerSegment {
        id: SegmentId(id),
        revision,
        supersedes: revision.checked_sub(1),
        stream: stream(),
        utterance: utt,
        part: 0,
        frame_range: (utt * 16_000, utt * 16_000 + 8_000),
        time_range: (ms(utt * 1_000), ms(utt * 1_000 + 500)),
        clock: ClockDomain::Monotonic,
        boundary_uncertainty_ms: None,
        attribution: match speaker {
            Some(s) => Attribution::Speaker {
                speaker: SpeakerId(s),
                confidence: Confidence::Declared,
                source: EvidenceSource::StreamBinding,
            },
            None => Attribution::Unknown {
                reason: UnknownReason::NoEvidence,
            },
        },
        status: SegmentStatus::Closed,
        source_revision: 0,
    }
}

fn device(id: u32, input: bool) -> AudioDeviceDescriptor {
    AudioDeviceDescriptor {
        id: AudioDeviceId(id),
        name: format!("private name {id}"),
        key_stability: IdStability::Stable,
        supports_input: input,
        supports_output: !input,
        is_default_input: input && id == 1,
        is_default_output: false,
        input_formats: Vec::new(),
        output_formats: Vec::new(),
        default_input_format: None,
        default_output_format: None,
        skipped_formats: 0,
    }
}

fn catalog(devices: Vec<AudioDeviceDescriptor>) -> DeviceCatalog {
    DeviceCatalog {
        backend: BackendInfo {
            name: "fake".to_owned(),
            version: "1".to_owned(),
            hotplug_notifications: true,
            permission_query: true,
        },
        default_input: Some(AudioDeviceId(1)),
        default_output: None,
        devices,
        problems: Vec::new(),
    }
}

// ---------------------------------------------------------------- policy

#[test]
fn the_policy_names_exactly_what_runs() {
    let bad = |p: ModalityPolicy| {
        let e = Modalities::start(1, p, audio(GRANTED, GRANTED), None, ms(0)).unwrap_err();
        (e.code().to_owned(), field(&e).unwrap_or_default())
    };
    let inv = codes::INVALID_POLICY.to_owned();
    assert_eq!(bad(policy(&[])), (inv.clone(), "enabled".into()));
    assert_eq!(
        bad(policy(&[ModalityKind::Audio, ModalityKind::Audio])),
        (inv.clone(), "enabled".into())
    );
    // OCR reads frames: it cannot run without visual frames.
    assert_eq!(
        bad(policy(&[ModalityKind::Ocr])),
        (inv.clone(), "enabled.ocr".into())
    );
    // Captions need their preferences, and preferences need captions.
    let mut p = policy(&[ModalityKind::Captions]);
    p.captions = None;
    assert_eq!(bad(p), (inv.clone(), "captions".into()));
    let mut p = policy(&[ModalityKind::Audio]);
    p.captions = Some(CaptionPreferences {
        partials: false,
        speakers: false,
    });
    assert_eq!(bad(p), (inv.clone(), "captions".into()));
    // Bounds are positive and capped.
    let mut p = policy(&[ModalityKind::VisualFrame]);
    p.limits.max_frames = 0;
    assert_eq!(bad(p), (inv.clone(), "max_frames".into()));
    let mut p = policy(&[ModalityKind::VisualFrame]);
    p.limits.max_sources = 17;
    assert_eq!(bad(p), (inv, "max_sources".into()));

    // What the policy leaves out is refused, typed.
    let mut m = start(policy(&[ModalityKind::Audio]));
    assert_eq!(
        code(m.register_source(camera(SourceClock::Monotonic))),
        codes::NOT_ENABLED
    );
    assert_eq!(
        code(m.report_permission(
            report(GRANTED, PermissionSource::User, PermissionScope::Session),
            ms(1)
        )),
        codes::NOT_ENABLED
    );
    let v = visual();
    assert_eq!(
        code(v.negotiate(
            ScopedDeviceId(1),
            &FormatPreference::default(),
            ChannelMode::Native
        )),
        codes::NOT_ENABLED
    );
    // Captions cannot be registered as a source.
    let mut c = start(policy(&[ModalityKind::Captions]));
    let spec = SourceSpec {
        modality: ModalityKind::Captions,
        clock: None,
        capabilities: None,
    };
    assert_eq!(code(c.register_source(spec)), codes::UNSUPPORTED);
}

#[test]
fn starting_reports_the_generation_health_and_capture_indicator() {
    let mut m = Modalities::start(
        7,
        policy(&[ModalityKind::Audio, ModalityKind::Captions]),
        granted_audio(vec![AudioStreamState::Running]),
        None,
        ms(0),
    )
    .unwrap();
    let events = m.take_events();
    assert_eq!(
        events[0],
        ModalityEvent::Started {
            generation: 7,
            enabled: vec![ModalityKind::Audio, ModalityKind::Captions],
        }
    );
    assert!(events.contains(&ModalityEvent::Health {
        modality: ModalityKind::Audio,
        health: ModalityHealth::Active,
    }));
    assert!(events.contains(&ModalityEvent::Health {
        modality: ModalityKind::Captions,
        health: ModalityHealth::Idle,
    }));
    assert_eq!(
        events.last(),
        Some(&ModalityEvent::Capturing {
            modalities: vec![ModalityKind::Audio],
        })
    );
    m.stop(ModalityStopReason::Requested);
    assert_eq!(
        m.take_events(),
        vec![ModalityEvent::Stopped {
            generation: 7,
            reason: ModalityStopReason::Requested,
        }]
    );
}

// ---------------------------------------------------------------- audio

#[test]
fn audio_permission_is_derived_and_cannot_be_set() {
    let mut m = Modalities::start(
        1,
        policy(&[ModalityKind::Audio]),
        audio(PermissionStatus::Unknown, GRANTED),
        None,
        ms(0),
    )
    .unwrap();
    m.take_events();
    let s = m.status();
    assert_eq!(
        health(&s, ModalityKind::Audio),
        ModalityHealth::Blocked {
            permission: perm(PermissionStatus::Unknown, GRANTED),
        }
    );
    let r = PermissionReport {
        modality: ModalityKind::Audio,
        ..report(GRANTED, PermissionSource::User, PermissionScope::Session)
    };
    assert_eq!(
        code(m.report_permission(r, ms(1))),
        codes::DERIVED_PERMISSION
    );

    // Consent granted: one change, the user side.
    m.set_audio(granted_audio(vec![AudioStreamState::Running]), ms(5));
    let events = m.take_events();
    let changed: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            ModalityEvent::PermissionChanged { state } => Some(*state),
            _ => None,
        })
        .collect();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].source, PermissionSource::User);
    assert_eq!(changed[0].status, GRANTED);
    assert_eq!(changed[0].at, ms(5));
    assert!(events.contains(&ModalityEvent::Health {
        modality: ModalityKind::Audio,
        health: ModalityHealth::Active,
    }));
    assert!(events.contains(&ModalityEvent::Capturing {
        modalities: vec![ModalityKind::Audio],
    }));

    // Revoked on the platform: blocked; the capture gate stops the stream,
    // and the indicator follows the stream, not the permission.
    m.set_audio(
        AudioInput {
            permission: perm(GRANTED, PermissionStatus::Denied),
            capture: vec![AudioStreamState::Stopped],
        },
        ms(9),
    );
    let s = m.status();
    assert!(matches!(
        health(&s, ModalityKind::Audio),
        ModalityHealth::Blocked { .. }
    ));
    assert!(s.capturing.is_empty());
    // Both sides are listed, each with when it last changed.
    assert_eq!(s.permissions.len(), 2);
    assert!(
        s.permissions
            .iter()
            .all(|p| p.modality == ModalityKind::Audio)
    );
}

#[test]
fn audio_health_distinguishes_lost_devices_and_failed_streams() {
    let mut m = start(policy(&[ModalityKind::Audio]));
    for (capture, expected) in [
        (vec![], ModalityHealth::Idle),
        (
            vec![AudioStreamState::Invalidated],
            ModalityHealth::Degraded {
                reason: DegradedReason::DeviceLost,
            },
        ),
        (
            vec![AudioStreamState::Failed],
            ModalityHealth::Degraded {
                reason: DegradedReason::StreamFailed,
            },
        ),
        // One running stream is enough.
        (
            vec![AudioStreamState::Failed, AudioStreamState::Running],
            ModalityHealth::Active,
        ),
    ] {
        m.set_audio(granted_audio(capture), ms(1));
        assert_eq!(health(&m.status(), ModalityKind::Audio), expected);
    }
}

#[test]
fn the_device_view_has_scoped_ids_no_names_and_follows_the_catalog() {
    let c = catalog(vec![device(1, true), device(2, true), device(9, false)]);
    let mut m = Modalities::start(
        1,
        policy(&[ModalityKind::Audio]),
        audio(GRANTED, GRANTED),
        Some(&c),
        ms(0),
    )
    .unwrap();
    // Output-only devices are not capture devices.
    let s = m.status();
    assert_eq!(s.devices.len(), 2);
    assert_eq!(s.devices[0].id, ScopedDeviceId(1));
    assert_eq!(s.devices[1].id, ScopedDeviceId(2));
    let json = serde_json::to_string(&s).unwrap();
    assert!(!json.contains("private name"), "device names never leave");
    assert!(!json.contains("dev_"), "platform device ids never leave");
    // The starting view comes without device events.
    assert!(
        !m.take_events()
            .iter()
            .any(|e| matches!(e, ModalityEvent::DeviceChanged { .. }))
    );

    // Device 2 unplugged: same scoped id, disconnected.
    m.set_catalog(&catalog(vec![device(1, true)]));
    let events = m.take_events();
    assert_eq!(events.len(), 1);
    let ModalityEvent::DeviceChanged { device: d } = &events[0] else {
        panic!("expected a device change, got {events:?}");
    };
    assert_eq!(d.id, ScopedDeviceId(2));
    assert_eq!(d.lifecycle, DeviceLifecycle::Disconnected);
    assert_eq!(
        code(m.negotiate(
            ScopedDeviceId(2),
            &FormatPreference::default(),
            ChannelMode::Native
        )),
        codes::SOURCE_UNAVAILABLE
    );
    assert_eq!(
        code(m.negotiate(
            ScopedDeviceId(77),
            &FormatPreference::default(),
            ChannelMode::Native
        )),
        codes::UNKNOWN_DEVICE
    );
    // Back again: the same scoped id, connected.
    m.set_catalog(&catalog(vec![device(1, true), device(2, true)]));
    let events = m.take_events();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        &events[0],
        ModalityEvent::DeviceChanged { device } if device.id == ScopedDeviceId(2)
            && device.lifecycle == DeviceLifecycle::Connected
    ));
    // The same catalog again changes nothing.
    m.set_catalog(&catalog(vec![device(1, true), device(2, true)]));
    assert!(m.take_events().is_empty());
}

#[test]
fn the_device_view_is_bounded() {
    let many: Vec<_> = (1..=(MAX_DEVICES as u32 + 10))
        .map(|i| device(i, true))
        .collect();
    let m = Modalities::start(
        1,
        policy(&[ModalityKind::Audio]),
        audio(GRANTED, GRANTED),
        Some(&catalog(many)),
        ms(0),
    )
    .unwrap();
    assert_eq!(m.status().devices.len(), MAX_DEVICES);
}

// ---------------------------------------------------------------- visual

#[test]
fn no_frame_is_accepted_before_both_sides_grant_it() {
    let mut m = visual();
    let cam = m.register_source(camera(SourceClock::Monotonic)).unwrap();
    assert_eq!(cam.id, SourceId(1));
    assert_eq!(
        cam.permission,
        Some(perm(PermissionStatus::Unknown, PermissionStatus::Unknown))
    );
    assert!(matches!(
        health(&m.status(), ModalityKind::VisualFrame),
        ModalityHealth::Blocked { .. }
    ));
    assert_eq!(
        code(m.submit(mono_frame(cam.id, 0, 0), ms(1))),
        codes::PERMISSION_NOT_GRANTED
    );
    // The user alone is not enough.
    m.report_permission(
        report(GRANTED, PermissionSource::User, PermissionScope::Session),
        ms(1),
    )
    .unwrap();
    assert_eq!(
        code(m.submit(mono_frame(cam.id, 0, 0), ms(1))),
        codes::PERMISSION_NOT_GRANTED
    );
    assert!(m.status().capturing.is_empty());
    m.report_permission(
        report(
            GRANTED,
            PermissionSource::Platform,
            PermissionScope::Session,
        ),
        ms(2),
    )
    .unwrap();
    let o = accepted(m.submit(mono_frame(cam.id, 0, 0), ms(3)));
    assert_eq!(o.origin, ObservationOrigin::Source { source: cam.id });
    let s = m.status();
    assert_eq!(s.capturing, vec![ModalityKind::VisualFrame]);
    assert_eq!(
        health(&s, ModalityKind::VisualFrame),
        ModalityHealth::Active
    );
    // Refusals were counted and consumed no sequence.
    let src = &s.sources[0];
    assert_eq!(src.counters.rejected, 2);
    assert_eq!(src.counters.accepted, 1);
    assert_eq!(src.counters.missing, 0);
}

#[test]
fn a_frame_is_a_reference_with_metadata_only() {
    let mut m = visual();
    grant_visual(&mut m);
    let cam = m.register_source(camera(SourceClock::Monotonic)).unwrap();
    let mut input = mono_frame(cam.id, 0, 0);
    if let InputPayload::Frame(f) = &mut input.payload {
        f.integrity = FrameIntegrity::HostAsserted {
            algorithm: "sha256".into(),
            value: "ab12".into(),
        };
    }
    let o = accepted(m.submit(input, ms(1)));
    let ObservationPayload::Frame(r) = &o.payload else {
        panic!("expected a frame reference");
    };
    assert_eq!(r.retention, FrameRetention::ReferenceOnly);
    assert_eq!((r.width, r.height), (640, 480));
    assert_eq!(
        r.frame,
        FrameKey {
            source: cam.id,
            item: 0
        }
    );
    assert_eq!(
        r.integrity,
        FrameIntegrity::HostAsserted {
            algorithm: "sha256".into(),
            value: "ab12".into(),
        }
    );
    assert!(!o.access.exportable && !o.access.persisted);
    assert_eq!(
        data_class(&ModalityEvent::Observation(Box::new(o))),
        DataClass::Operational
    );
}

#[test]
fn frames_outside_the_declared_capabilities_are_refused() {
    let mut m = visual();
    grant_visual(&mut m);
    let cam = m.register_source(camera(SourceClock::Monotonic)).unwrap();
    let with = |seq: u64, f: &dyn Fn(&mut FrameInput)| {
        let mut i = mono_frame(cam.id, seq, seq);
        if let InputPayload::Frame(fr) = &mut i.payload {
            f(fr);
        }
        i
    };
    assert_eq!(
        code(m.submit(with(0, &|f| f.width = 4000), ms(1))),
        codes::FORMAT_MISMATCH
    );
    assert_eq!(
        code(m.submit(with(0, &|f| f.height = 0), ms(1))),
        codes::FORMAT_MISMATCH
    );
    assert_eq!(
        code(m.submit(with(0, &|f| f.format = PixelFormat::Nv12), ms(1))),
        codes::FORMAT_MISMATCH
    );
    assert_eq!(
        code(m.submit(
            with(0, &|f| f.integrity = FrameIntegrity::HostAsserted {
                algorithm: String::new(),
                value: "x".into()
            }),
            ms(1)
        )),
        codes::INVALID_INPUT
    );
    assert_eq!(
        code(m.submit(
            with(0, &|f| f.integrity = FrameIntegrity::HostAsserted {
                algorithm: "sha256".into(),
                value: "x".repeat(129)
            }),
            ms(1)
        )),
        codes::INVALID_INPUT
    );
    // Monotonic sources stamp both ends and only on the monotonic clock.
    assert_eq!(
        code(m.submit(with(0, &|f| f.interval = (at(10), at(5))), ms(1))),
        codes::INVALID_INPUT
    );
    assert_eq!(
        code(m.submit(
            with(0, &|f| f.interval = (ticks(1, Some(1)), ticks(2, Some(2)))),
            ms(1)
        )),
        codes::INVALID_INPUT
    );
    // A frame keeps revision 0; OCR goes to an OCR source.
    let mut i = mono_frame(cam.id, 0, 0);
    i.revision = 1;
    assert_eq!(code(m.submit(i, ms(1))), codes::INVALID_INPUT);
    let o = ocr(
        cam.id,
        0,
        0,
        FrameKey {
            source: cam.id,
            item: 0,
        },
        "x",
    );
    assert_eq!(code(m.submit(o, ms(1))), codes::INVALID_INPUT);
    // Nothing was applied: sequence 0 is still free.
    accepted(m.submit(mono_frame(cam.id, 0, 0), ms(2)));
}

#[test]
fn sources_are_validated_and_bounded() {
    let mut m = visual();
    let mut bad = camera(SourceClock::Monotonic);
    bad.capabilities = None;
    assert_eq!(code(m.register_source(bad)), codes::INVALID_INPUT);
    let mut bad = camera(SourceClock::Monotonic);
    bad.clock = None;
    assert_eq!(code(m.register_source(bad)), codes::INVALID_INPUT);
    assert_eq!(
        code(m.register_source(camera(SourceClock::Ticks { hz: 0 }))),
        codes::INVALID_INPUT
    );
    let mut bad = camera(SourceClock::Monotonic);
    bad.capabilities = Some(VisualCapabilities {
        formats: vec![],
        ..caps()
    });
    assert_eq!(code(m.register_source(bad)), codes::INVALID_INPUT);
    let mut bad = ocr_source();
    bad.clock = Some(SourceClock::Monotonic);
    assert_eq!(code(m.register_source(bad)), codes::INVALID_INPUT);
    // Up to the policy's bound, then nothing changes.
    let max = ModalityLimits::default().max_sources;
    for _ in 0..max {
        m.register_source(ocr_source()).unwrap();
    }
    assert_eq!(code(m.register_source(ocr_source())), codes::CAPACITY);
    assert_eq!(m.status().sources.len(), max as usize);
    assert_eq!(
        code(m.set_source_state(SourceId(99), SourceState::Disconnected)),
        codes::UNKNOWN_SOURCE
    );
    assert_eq!(
        code(m.set_source_state(
            SourceId(1),
            SourceState::Failed {
                code: "bad code!".into()
            }
        )),
        codes::INVALID_INPUT
    );
}

#[test]
fn gaps_duplicates_and_late_inputs_are_reported_not_synthesized() {
    let mut m = visual();
    grant_visual(&mut m);
    let cam = m.register_source(camera(SourceClock::Monotonic)).unwrap();
    m.take_events();
    accepted(m.submit(mono_frame(cam.id, 10, 1), ms(1)));
    // 11 and 12 are missing.
    accepted(m.submit(mono_frame(cam.id, 13, 4), ms(2)));
    let events = m.take_events();
    assert!(events.contains(&ModalityEvent::Gap {
        source: cam.id,
        from_sequence: 11,
        to_sequence: 12,
    }));
    // Nothing is made up for the gap: one observation per input.
    assert_eq!(observations(&events).len(), 2);
    // A late input inside the window is accepted and marked.
    let late = accepted(m.submit(mono_frame(cam.id, 11, 2), ms(3)));
    assert!(late.reordered);
    // Again: a duplicate, published nowhere.
    assert_eq!(
        m.submit(mono_frame(cam.id, 11, 2), ms(4)).unwrap(),
        ModalityOutcome::Duplicate {
            source: cam.id,
            sequence: 11,
        }
    );
    assert_eq!(
        m.submit(mono_frame(cam.id, 13, 4), ms(4)).unwrap(),
        ModalityOutcome::Duplicate {
            source: cam.id,
            sequence: 13,
        }
    );
    let c = m.status().sources[0].counters;
    assert_eq!(c.accepted, 3);
    assert_eq!(c.duplicates, 2);
    assert_eq!(c.reordered, 1);
    assert_eq!(c.missing, 1);
    assert_eq!(observations(&m.take_events()).len(), 1);
    // Beyond the window a late input is stale.
    accepted(m.submit(mono_frame(cam.id, 13 + SEQUENCE_WINDOW + 5, 5), ms(5)));
    assert_eq!(
        code(m.submit(mono_frame(cam.id, 12, 3), ms(6))),
        codes::STALE
    );
    // An item at or below one already held is stale too.
    assert_eq!(
        code(m.submit(mono_frame(cam.id, 13 + SEQUENCE_WINDOW + 6, 5), ms(7))),
        codes::STALE
    );
}

#[test]
fn monotonic_stamps_are_kept_and_tick_clocks_are_mapped_with_uncertainty() {
    let mut m = visual();
    grant_visual(&mut m);
    let mono = m.register_source(camera(SourceClock::Monotonic)).unwrap();
    let o = accepted(m.submit(frame(mono.id, 0, 0, (at(100), at(140))), ms(150)));
    assert_eq!(o.interval.0.time, Some(ms(100)));
    assert_eq!(o.interval.0.basis, AlignmentBasis::Stamped);
    assert_eq!(o.interval.1.time, Some(ms(140)));

    // 90 kHz ticks: a frame without a host stamp cannot be placed yet.
    let cam = m
        .register_source(camera(SourceClock::Ticks { hz: 90_000 }))
        .unwrap();
    let o = accepted(m.submit(
        frame(cam.id, 0, 0, (ticks(0, None), ticks(3_600, None))),
        ms(1),
    ));
    assert_eq!(o.interval.0.basis, AlignmentBasis::Unaligned);
    assert_eq!(o.interval.0.time, None, "never guessed");
    // Stamped frames calibrate the map.
    accepted(m.submit(
        frame(
            cam.id,
            1,
            1,
            (ticks(90_000, Some(1_000)), ticks(93_600, Some(1_040))),
        ),
        ms(1_050),
    ));
    let o = accepted(m.submit(
        frame(
            cam.id,
            2,
            2,
            (ticks(180_000, Some(2_000)), ticks(183_600, None)),
        ),
        ms(2_050),
    ));
    // The stamped start is mapped; the end lies past the last calibration
    // point, and the map is never extrapolated (Phase 11 rule).
    assert!(matches!(o.interval.0.basis, AlignmentBasis::Mapped { .. }));
    assert_eq!(o.interval.0.time, Some(ms(2_000)));
    assert_eq!(o.interval.1.basis, AlignmentBasis::Unaligned);
    assert_eq!(o.interval.1.time, None);
    // Inside the calibrated segment an unstamped frame is placed, with the
    // segment's measured residual as its uncertainty.
    let o = accepted(m.submit(
        frame(cam.id, 3, 3, (ticks(135_000, None), ticks(138_600, None))),
        ms(2_100),
    ));
    assert!(matches!(o.interval.0.basis, AlignmentBasis::Mapped { .. }));
    assert_eq!(o.interval.0.time, Some(ms(1_500)));
    assert_eq!(o.interval.1.time, Some(ms(1_540)));
    assert!(o.interval.1.uncertainty_ns.is_some());
    let s = m.status();
    let src = s.sources.iter().find(|x| x.id == cam.id).unwrap();
    assert_eq!(src.counters.unaligned, 2);
    let a = src.alignment.as_ref().unwrap();
    assert_eq!(a.clock, SourceClock::Ticks { hz: 90_000 });
    assert!(!a.segments.is_empty());
}

#[test]
fn a_restarted_source_clock_starts_a_new_map() {
    let mut m = visual();
    grant_visual(&mut m);
    let cam = m
        .register_source(camera(SourceClock::Ticks { hz: 1_000 }))
        .unwrap();
    for (seq, t, stamp) in [(0, 0, 10_000), (1, 1_000, 11_000)] {
        accepted(m.submit(
            frame(
                cam.id,
                seq,
                seq,
                (ticks(t, Some(stamp)), ticks(t + 40, Some(stamp + 40))),
            ),
            ms(stamp + 50),
        ));
    }
    // The host reports a break; ticks start again at 0.
    let mut input = frame(
        cam.id,
        2,
        2,
        (ticks(0, Some(20_000)), ticks(40, Some(20_040))),
    );
    input.discontinuity = Some(SourceDiscontinuity { lost: Some(3) });
    let o = accepted(m.submit(input, ms(20_050)));
    assert_eq!(o.interval.0.time, Some(ms(20_000)), "placed on the new map");
    let s = m.status();
    let a = s.sources[0].alignment.as_ref().unwrap();
    assert!(a.released_segments >= 1, "the old map was released");
    // Reconnecting is a break too.
    m.set_source_state(cam.id, SourceState::Disconnected)
        .unwrap();
    m.set_source_state(cam.id, SourceState::Connected).unwrap();
    accepted(m.submit(
        frame(
            cam.id,
            3,
            3,
            (ticks(0, Some(30_000)), ticks(40, Some(30_040))),
        ),
        ms(30_050),
    ));
    let s = m.status();
    assert!(s.sources[0].alignment.as_ref().unwrap().released_segments >= 2);
}

// ---------------------------------------------------------------- OCR

#[test]
fn ocr_results_are_normalized_hypotheses_about_a_held_frame() {
    let mut m = visual();
    grant_visual(&mut m);
    let cam = m.register_source(camera(SourceClock::Monotonic)).unwrap();
    let reader = m.register_source(ocr_source()).unwrap();
    assert_eq!(reader.device, None, "an OCR adapter is not a device");
    accepted(m.submit(frame(cam.id, 0, 0, (at(100), at(140))), ms(150)));
    let key = FrameKey {
        source: cam.id,
        item: 0,
    };
    let o = accepted(m.submit(ocr(reader.id, 0, 0, key, "EXIT"), ms(400)));
    assert_eq!(o.modality, ModalityKind::Ocr);
    assert_eq!(o.supersedes, None);
    assert_eq!(o.interval.0.time, Some(ms(100)), "the frame's time");
    let ObservationPayload::Ocr(r) = &o.payload else {
        panic!("expected an OCR result");
    };
    assert_eq!(r.frame, key);
    assert_eq!(r.regions[0].text, "EXIT");
    assert_eq!(r.regions[0].bounds.x, 0.5);
    assert_eq!(r.regions[0].confidence.unwrap().value, 0.9);
    assert_eq!(r.latency_ns, Some(260_000_000));
    assert_eq!(r.confidence, None, "missing stays missing");
    assert_eq!(
        data_class(&ModalityEvent::Observation(Box::new(o))),
        DataClass::Content
    );

    // A revision supersedes the last one; older or equal ones are stale.
    let o = accepted(m.submit(ocr(reader.id, 1, 2, key, "EXIT 2"), ms(500)));
    assert_eq!((o.revision, o.supersedes), (2, Some(0)));
    assert_eq!(
        code(m.submit(ocr(reader.id, 2, 1, key, "old"), ms(600))),
        codes::STALE
    );
    // Unknown frames are refused.
    let missing = FrameKey {
        source: cam.id,
        item: 9,
    };
    assert_eq!(
        code(m.submit(ocr(reader.id, 2, 0, missing, "x"), ms(600))),
        codes::UNKNOWN_FRAME
    );
    // Bounds outside the frame, empty text and bad languages are refused.
    let mut bad = ocr(reader.id, 2, 3, key, "x");
    if let InputPayload::Ocr(r) = &mut bad.payload {
        r.regions[0].bounds.x = 600;
    }
    assert_eq!(code(m.submit(bad, ms(600))), codes::INVALID_INPUT);
    assert_eq!(
        code(m.submit(ocr(reader.id, 2, 3, key, "  "), ms(600))),
        codes::INVALID_INPUT
    );
    let mut bad = ocr(reader.id, 2, 3, key, "x");
    if let InputPayload::Ocr(r) = &mut bad.payload {
        r.regions[0].language = Some("not a language tag".into());
    }
    assert_eq!(code(m.submit(bad, ms(600))), codes::INVALID_INPUT);
}

#[test]
fn losing_permission_or_the_source_releases_held_frames_at_once() {
    let mut m = visual();
    grant_visual(&mut m);
    let cam = m.register_source(camera(SourceClock::Monotonic)).unwrap();
    let reader = m.register_source(ocr_source()).unwrap();
    for i in 0..3 {
        accepted(m.submit(mono_frame(cam.id, i, i), ms(1)));
    }
    assert_eq!(m.status().sources[0].frames_held, 3);
    // Revoked by the user for this source only.
    m.report_permission(
        report(
            PermissionStatus::Revoked,
            PermissionSource::User,
            PermissionScope::Source { source: cam.id },
        ),
        ms(2),
    )
    .unwrap();
    let s = m.status();
    assert_eq!(s.sources[0].frames_held, 0);
    assert!(s.capturing.is_empty());
    let key = FrameKey {
        source: cam.id,
        item: 1,
    };
    assert_eq!(
        code(m.submit(ocr(reader.id, 0, 0, key, "x"), ms(3))),
        codes::UNKNOWN_FRAME
    );
    assert_eq!(
        code(m.submit(mono_frame(cam.id, 3, 3), ms(3))),
        codes::PERMISSION_NOT_GRANTED
    );
    // The source-scoped grant overrides the session again.
    m.report_permission(
        report(
            GRANTED,
            PermissionSource::User,
            PermissionScope::Source { source: cam.id },
        ),
        ms(4),
    )
    .unwrap();
    // Released items never come back.
    assert_eq!(
        code(m.submit(mono_frame(cam.id, 3, 2), ms(5))),
        codes::STALE
    );
    accepted(m.submit(mono_frame(cam.id, 3, 3), ms(5)));
    assert_eq!(m.status().sources[0].frames_held, 1);
    // A disconnected source releases its frames and accepts nothing.
    m.set_source_state(cam.id, SourceState::Disconnected)
        .unwrap();
    assert_eq!(m.status().sources[0].frames_held, 0);
    assert_eq!(
        code(m.submit(mono_frame(cam.id, 4, 4), ms(6))),
        codes::SOURCE_UNAVAILABLE
    );
    // Stopping releases everything.
    m.set_source_state(cam.id, SourceState::Connected).unwrap();
    accepted(m.submit(mono_frame(cam.id, 4, 4), ms(7)));
    m.stop(ModalityStopReason::Requested);
    assert_eq!(m.status().sources[0].frames_held, 0);
}

#[test]
fn held_frames_are_bounded_by_the_policy() {
    let mut p = policy(&[ModalityKind::VisualFrame, ModalityKind::Ocr]);
    p.limits.max_frames = 2;
    let mut m = start(p);
    grant_visual(&mut m);
    let cam = m.register_source(camera(SourceClock::Monotonic)).unwrap();
    let reader = m.register_source(ocr_source()).unwrap();
    for i in 0..5 {
        accepted(m.submit(mono_frame(cam.id, i, i), ms(1)));
    }
    assert_eq!(m.status().sources[0].frames_held, 2);
    let old = FrameKey {
        source: cam.id,
        item: 1,
    };
    assert_eq!(
        code(m.submit(ocr(reader.id, 0, 0, old, "x"), ms(2))),
        codes::UNKNOWN_FRAME
    );
    let newest = FrameKey {
        source: cam.id,
        item: 4,
    };
    accepted(m.submit(ocr(reader.id, 0, 0, newest, "x"), ms(2)));
}

// ---------------------------------------------------------------- health

#[test]
fn one_failing_modality_never_stops_another() {
    let mut m = start(policy(&[
        ModalityKind::Audio,
        ModalityKind::VisualFrame,
        ModalityKind::Ocr,
        ModalityKind::Captions,
    ]));
    m.set_audio(granted_audio(vec![AudioStreamState::Running]), ms(1));
    grant_visual(&mut m);
    let cam = m.register_source(camera(SourceClock::Monotonic)).unwrap();
    let reader = m.register_source(ocr_source()).unwrap();
    m.take_events();
    m.set_source_state(
        cam.id,
        SourceState::Failed {
            code: "camera.unplugged".into(),
        },
    )
    .unwrap();
    m.set_source_state(reader.id, SourceState::Disconnected)
        .unwrap();
    let events = m.take_events();
    assert!(events.contains(&ModalityEvent::Health {
        modality: ModalityKind::VisualFrame,
        health: ModalityHealth::Degraded {
            reason: DegradedReason::SourceFailed {
                code: "camera.unplugged".into(),
            },
        },
    }));
    assert!(events.contains(&ModalityEvent::Health {
        modality: ModalityKind::Ocr,
        health: ModalityHealth::Degraded {
            reason: DegradedReason::SourceDisconnected,
        },
    }));
    // The device view follows the source.
    let s = m.status();
    let dev = s
        .devices
        .iter()
        .find(|d| d.modality == ModalityKind::VisualFrame)
        .unwrap();
    assert_eq!(dev.lifecycle, DeviceLifecycle::Failed);
    assert!(matches!(dev.capabilities, DeviceCapabilities::Visual(_)));
    assert_eq!(health(&s, ModalityKind::Audio), ModalityHealth::Active);
    assert_eq!(s.capturing, vec![ModalityKind::Audio]);
    // Captions still work.
    m.transcript(&transcript(1, 0, RevisionStatus::Final, "still here"));
    assert_eq!(observations(&m.take_events()).len(), 1);
    assert_eq!(
        health(&m.status(), ModalityKind::Captions),
        ModalityHealth::Active
    );
}

// ---------------------------------------------------------------- captions

fn captions(partials: bool, speakers: bool) -> Modalities {
    let mut p = policy(&[ModalityKind::Captions]);
    p.captions = Some(CaptionPreferences { partials, speakers });
    start(p)
}

fn caption_of(o: &ModalityObservation) -> &ce_core::modality::Caption {
    match &o.payload {
        ObservationPayload::Caption(c) => c,
        other => panic!("expected a caption, got {other:?}"),
    }
}

#[test]
fn captions_follow_transcript_revisions() {
    let mut m = captions(true, false);
    m.transcript(&transcript(1, 0, RevisionStatus::Partial, "hel"));
    m.transcript(&transcript(1, 1, RevisionStatus::Partial, "hello"));
    // Old revisions and repeated text publish nothing.
    m.transcript(&transcript(1, 1, RevisionStatus::Partial, "hello"));
    m.transcript(&transcript(1, 0, RevisionStatus::Partial, "he"));
    m.transcript(&transcript(1, 2, RevisionStatus::Final, "hello there"));
    // After the final, the utterance is closed.
    m.transcript(&transcript(1, 3, RevisionStatus::Partial, "late"));
    let events = m.take_events();
    let obs = observations(&events);
    assert_eq!(obs.len(), 3);
    let texts: Vec<_> = obs.iter().map(|o| caption_of(o).text.as_str()).collect();
    assert_eq!(texts, ["hel", "hello", "hello there"]);
    assert_eq!(caption_of(obs[2]).status, CaptionStatus::Final);
    assert_eq!(
        obs.iter()
            .map(|o| (o.revision, o.supersedes))
            .collect::<Vec<_>>(),
        [(0, None), (1, Some(0)), (2, Some(1))]
    );
    assert_eq!(
        obs[0].origin,
        ObservationOrigin::Stream { stream: stream() }
    );
    assert_eq!(obs[0].item, 1);
    assert_eq!(obs[0].interval.0.time, Some(ms(1_000)));
    assert_eq!(
        data_class(
            &events
                .iter()
                .find(|e| matches!(e, ModalityEvent::Observation(_)))
                .unwrap()
                .clone()
        ),
        DataClass::Content
    );
    let s = m.status();
    assert_eq!(s.captions.unwrap().published, 3);
}

#[test]
fn captions_without_partials_show_finals_and_withdraw_cancelled_utterances() {
    let mut m = captions(false, false);
    m.transcript(&transcript(1, 0, RevisionStatus::Partial, "hel"));
    m.transcript(&transcript(1, 1, RevisionStatus::Final, "hello"));
    // Cancelled with nothing shown: nothing to withdraw.
    m.transcript(&transcript(2, 0, RevisionStatus::Cancelled, ""));
    // Empty finals with nothing shown publish nothing.
    m.transcript(&transcript(3, 0, RevisionStatus::Final, "  "));
    let obs: Vec<_> = observations(&m.take_events())
        .into_iter()
        .cloned()
        .collect();
    assert_eq!(obs.len(), 1);
    assert_eq!(caption_of(&obs[0]).text, "hello");

    let mut m = captions(true, false);
    m.transcript(&transcript(4, 0, RevisionStatus::Partial, "uh"));
    m.transcript(&transcript(4, 1, RevisionStatus::Cancelled, ""));
    let obs: Vec<_> = observations(&m.take_events())
        .into_iter()
        .cloned()
        .collect();
    assert_eq!(obs.len(), 2);
    assert_eq!(caption_of(&obs[1]).status, CaptionStatus::Abandoned);
    assert_eq!(obs[1].supersedes, Some(0));
}

#[test]
fn captions_name_a_speaker_only_when_asked_and_agreed() {
    // Not asked: segments change nothing.
    let mut m = captions(true, false);
    m.transcript(&transcript(1, 0, RevisionStatus::Final, "hi"));
    m.segment(&segment(1, 1, 0, Some(5)));
    let obs: Vec<_> = observations(&m.take_events())
        .into_iter()
        .cloned()
        .collect();
    assert_eq!(obs.len(), 1);
    assert_eq!(caption_of(&obs[0]).speaker, None);

    let mut m = captions(true, true);
    m.transcript(&transcript(1, 0, RevisionStatus::Final, "hi"));
    // The speaker arrives later: the caption is republished.
    m.segment(&segment(1, 1, 0, Some(5)));
    // A second part by someone else: no agreed speaker.
    m.segment(&segment(1, 2, 0, Some(6)));
    // Corrected: both parts are speaker 5 again.
    m.segment(&segment(1, 2, 1, Some(5)));
    // An old revision of a segment is ignored.
    m.segment(&segment(1, 2, 0, Some(6)));
    // Unknown attribution never names anyone.
    m.transcript(&transcript(2, 0, RevisionStatus::Final, "who"));
    m.segment(&segment(2, 3, 0, None));
    let obs: Vec<_> = observations(&m.take_events())
        .into_iter()
        .cloned()
        .collect();
    let speakers: Vec<_> = obs.iter().map(|o| caption_of(o).speaker).collect();
    assert_eq!(
        speakers,
        [None, Some(SpeakerId(5)), None, Some(SpeakerId(5)), None]
    );
    // A segment before any transcript is kept for it.
    m.segment(&segment(3, 4, 0, Some(8)));
    assert!(m.take_events().is_empty());
    m.transcript(&transcript(3, 0, RevisionStatus::Final, "later"));
    let obs: Vec<_> = observations(&m.take_events())
        .into_iter()
        .cloned()
        .collect();
    assert_eq!(caption_of(&obs[0]).speaker, Some(SpeakerId(8)));
}

#[test]
fn captions_keep_a_bounded_number_of_utterances() {
    let mut p = policy(&[ModalityKind::Captions]);
    p.limits.max_caption_utterances = 2;
    let mut m = start(p);
    for u in 1..=4 {
        m.transcript(&transcript(u, 0, RevisionStatus::Partial, "x"));
    }
    let s = m.status().captions.unwrap();
    assert_eq!(s.utterances, 2);
    assert_eq!(s.released, 2);
    // A released utterance is not reopened.
    m.take_events();
    m.transcript(&transcript(1, 1, RevisionStatus::Final, "late"));
    assert!(observations(&m.take_events()).is_empty());
}

#[test]
fn captions_without_timing_are_unaligned_not_guessed() {
    let mut m = captions(true, false);
    let mut r = transcript(1, 0, RevisionStatus::Final, "x");
    r.meta.time_range = (MonotonicTime::from_nanos(0), MonotonicTime::from_nanos(0));
    m.transcript(&r);
    let events = m.take_events();
    let o = observations(&events)[0];
    assert_eq!(o.interval.0.basis, AlignmentBasis::Unaligned);
    assert_eq!(o.interval.0.time, None);
}

// ---------------------------------------------------------------- serde

#[test]
fn status_events_and_inputs_round_trip() {
    let mut m = start(policy(&[
        ModalityKind::Audio,
        ModalityKind::VisualFrame,
        ModalityKind::Ocr,
        ModalityKind::Captions,
    ]));
    grant_visual(&mut m);
    let cam = m
        .register_source(camera(SourceClock::Ticks { hz: 90_000 }))
        .unwrap();
    let reader = m.register_source(ocr_source()).unwrap();
    let f = frame(cam.id, 0, 0, (ticks(0, Some(10)), ticks(3_600, Some(50))));
    let back: ModalityInput = serde_json::from_str(&serde_json::to_string(&f).unwrap()).unwrap();
    assert_eq!(back, f);
    accepted(m.submit(f, ms(60)));
    let o = ocr(
        reader.id,
        0,
        0,
        FrameKey {
            source: cam.id,
            item: 0,
        },
        "EXIT",
    );
    let back: ModalityInput = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
    assert_eq!(back, o);
    accepted(m.submit(o, ms(70)));
    m.transcript(&transcript(1, 0, RevisionStatus::Final, "hi"));
    for e in m.take_events() {
        let json = serde_json::to_string(&e).unwrap();
        let back: ModalityEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(back, e, "{json}");
    }
    let s = m.status();
    let back: ModalityStatus = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
    assert_eq!(back, s);
    // A policy names its modalities in snake case.
    let p: ModalityPolicy = serde_json::from_str(r#"{"enabled":["visual_frame","ocr"]}"#).unwrap();
    assert_eq!(p, policy(&[ModalityKind::VisualFrame, ModalityKind::Ocr]));
    assert!(serde_json::from_str::<ModalityPolicy>(r#"{"enabled":["sensor"]}"#).is_err());
    // A misspelt field is refused, not silently defaulted.
    for bad in [
        r#"{"enabled":["audio"],"limit":{}}"#,
        r#"{"enabled":["audio"],"limits":{"max_frame":8}}"#,
        r#"{"enabled":["captions"],"captions":{"partials":true,"speakers":false,"partial":true}}"#,
    ] {
        assert!(
            serde_json::from_str::<ModalityPolicy>(bad).is_err(),
            "{bad}"
        );
    }
    let p: ModalityPolicy =
        serde_json::from_str(r#"{"enabled":["audio"],"limits":{"max_frames":8}}"#).unwrap();
    assert_eq!(p.limits.max_frames, 8);
    assert_eq!(p.limits.max_sources, ModalityLimits::default().max_sources);
}
