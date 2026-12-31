//! Phase 10 assembler behaviour (CE-P10-R001..R012).

use std::collections::BTreeMap;

use ce_conversation::eval::{ReferenceSpeech, evaluate};
use ce_conversation::{Conversation, UtteranceUpdate};
use ce_core::conversation::{
    AssertionSource, Attribution, ConversationConfig, ConversationCorrection,
    ConversationEndReason, ConversationEvent, CorrectionKind, CorrectionTarget, EvidenceSource,
    LimitKind, OverlapStatus, ProviderEvidence, SegmentStatus, SpeakerAssertion, SpeakerId,
    SpeakerLabel, SpeakerSegment, SpeakerSelector, StreamBinding, TurnKind, TurnStatus,
    UnknownReason,
};
use ce_core::ids::AudioStreamId;
use ce_core::privacy::DataClass;
use ce_core::speech::RevisionStatus;
use ce_core::time::MonotonicTime;

fn stream(n: u128) -> AudioStreamId {
    AudioStreamId::from_uuid(uuid::Uuid::from_u128(n))
}

fn ms(v: u64) -> MonotonicTime {
    MonotonicTime::from_nanos(v * 1_000_000)
}

fn label(s: &str) -> SpeakerLabel {
    SpeakerLabel::parse(s).unwrap()
}

fn upd(
    s: AudioStreamId,
    utt: u64,
    rev: u32,
    status: RevisionStatus,
    a: u64,
    b: u64,
) -> UtteranceUpdate {
    UtteranceUpdate {
        stream: s,
        utterance: utt,
        revision: rev,
        status,
        frame_range: (a * 16, b * 16),
        time_range: (ms(a), ms(b)),
    }
}

fn fin(s: AudioStreamId, utt: u64, a: u64, b: u64) -> UtteranceUpdate {
    upd(s, utt, 0, RevisionStatus::Final, a, b)
}

fn bound(pairs: &[(AudioStreamId, &str)]) -> ConversationConfig {
    ConversationConfig {
        bindings: pairs
            .iter()
            .map(|(s, l)| StreamBinding {
                stream: *s,
                label: label(l),
            })
            .collect(),
        ..ConversationConfig::default()
    }
}

fn who(c: &Conversation) -> Vec<Option<SpeakerId>> {
    c.segments()
        .iter()
        .map(|s| s.attribution.speaker())
        .collect()
}

fn speaker_by_label(c: &Conversation, l: &str) -> SpeakerId {
    c.status()
        .speakers
        .iter()
        .find(|s| s.label.as_ref().map(SpeakerLabel::as_str) == Some(l))
        .map(|s| s.id)
        .unwrap()
}

fn evidence(s: AudioStreamId, id: &str, rev: u32, a: u64, b: u64, l: &str) -> ProviderEvidence {
    ProviderEvidence {
        provider: "example.labels".into(),
        evidence_id: id.into(),
        revision: rev,
        stream: s,
        time_range: (ms(a), ms(b)),
        label: l.into(),
        score: Some(0.5),
        boundary_uncertainty_ms: Some(30),
    }
}

/// Every item's revisions are gap-free and each names the one it replaces.
fn assert_revision_chains(events: &[ConversationEvent]) {
    let mut last: BTreeMap<String, u32> = BTreeMap::new();
    for e in events {
        let (key, rev, sup) = match e {
            ConversationEvent::Segment(s) => (format!("seg{}", s.id.0), s.revision, s.supersedes),
            ConversationEvent::Turn(t) => (format!("turn{}", t.id.0), t.revision, t.supersedes),
            ConversationEvent::Overlap(o) => (format!("ovl{}", o.id.0), o.revision, o.supersedes),
            _ => continue,
        };
        match last.get(&key) {
            None => assert_eq!((rev, sup), (0, None), "{key} starts at revision 0"),
            Some(p) => assert_eq!(
                (rev, sup),
                (p + 1, Some(*p)),
                "{key} revisions are gap-free"
            ),
        }
        last.insert(key, rev);
    }
}

#[test]
fn r001_bound_streams_attribute_segments_and_build_turns() {
    let (a, b) = (stream(1), stream(2));
    let mut c = Conversation::start(bound(&[(a, "Asha"), (b, "Ben")])).unwrap();
    let start = c.drain_events();
    assert!(matches!(
        start[0],
        ConversationEvent::Started { generation: 0, .. }
    ));
    assert_eq!(
        start
            .iter()
            .filter(|e| matches!(e, ConversationEvent::Speaker { .. }))
            .count(),
        2
    );
    c.apply(fin(a, 0, 0, 2000));
    c.apply(fin(b, 0, 2500, 4000));
    c.apply(fin(a, 1, 4200, 5000));
    let (sa, sb) = (speaker_by_label(&c, "Asha"), speaker_by_label(&c, "Ben"));
    assert_eq!(who(&c), vec![Some(sa), Some(sb), Some(sa)]);
    let turns = c.turns();
    assert_eq!(turns.len(), 3);
    assert!(turns.iter().all(|t| t.kind == TurnKind::Regular));
    assert_eq!(turns[0].status, TurnStatus::Ended);
    assert_eq!(
        turns[2].status,
        TurnStatus::Paused,
        "the floor holder may continue"
    );
    assert!(c.overlaps().is_empty());
    let segs = c.segments();
    assert!(segs.iter().all(|s| matches!(
        s.attribution,
        Attribution::Speaker {
            source: EvidenceSource::StreamBinding,
            ..
        }
    )));
    assert_revision_chains(&c.drain_events());
}

#[test]
fn r002_without_evidence_attribution_is_unknown_and_never_joined() {
    let a = stream(1);
    let mut c = Conversation::start(ConversationConfig::default()).unwrap();
    c.apply(fin(a, 0, 0, 1000));
    c.apply(fin(a, 1, 1200, 2000));
    assert_eq!(who(&c), vec![None, None]);
    assert!(c.segments().iter().all(|s| s.attribution
        == Attribution::Unknown {
            reason: UnknownReason::NoEvidence
        }));
    assert_eq!(c.turns().len(), 2, "two unknown segments may be two people");
    assert_eq!(c.counters().unknown_segments, 2);
}

#[test]
fn r003_concurrent_speech_gives_overlaps_interruptions_and_backchannels() {
    let (a, b) = (stream(1), stream(2));
    let mut c = Conversation::start(bound(&[(a, "Asha"), (b, "Ben")])).unwrap();
    c.apply(fin(a, 0, 0, 10_000));
    c.apply(fin(b, 0, 3000, 3500)); // "mm-hm" inside Asha's turn
    c.apply(fin(b, 1, 9000, 14_000)); // Ben starts before Asha ends
    let turns = c.turns();
    assert_eq!(turns.len(), 3);
    assert_eq!(
        turns[1].kind,
        TurnKind::Backchannel {
            during: turns[0].id
        }
    );
    assert_eq!(turns[2].kind, TurnKind::Interruption { of: turns[0].id });
    let o = c.overlaps();
    assert_eq!(o.len(), 2);
    assert!(o.iter().all(|x| x.status == OverlapStatus::Closed));
    assert_eq!((o[1].start, o[1].end), (ms(9000), Some(ms(10_000))));
    assert_eq!(o[1].participants.len(), 2);
}

#[test]
fn r003_open_segments_keep_overlaps_open_until_the_first_ending_one_closes() {
    let (a, b) = (stream(1), stream(2));
    let mut c = Conversation::start(bound(&[(a, "Asha"), (b, "Ben")])).unwrap();
    c.apply(upd(a, 0, 0, RevisionStatus::Partial, 0, 2000));
    c.apply(upd(b, 0, 0, RevisionStatus::Partial, 1000, 1800));
    assert_eq!(c.overlaps()[0].status, OverlapStatus::Open);
    assert_eq!(c.overlaps()[0].end, None);
    c.apply(upd(b, 0, 1, RevisionStatus::Final, 1000, 1900));
    let o = &c.overlaps()[0];
    assert_eq!((o.status, o.end), (OverlapStatus::Closed, Some(ms(1900))));
    assert_eq!(o.revision, 1);
    assert_eq!(c.turns()[0].status, TurnStatus::Open);
}

#[test]
fn r004_an_assertion_splits_an_utterance_where_the_speaker_changes() {
    let a = stream(1);
    let mut c = Conversation::start(ConversationConfig::default()).unwrap();
    let now = ms(0);
    let assert_at = |l: &str, t: u64| SpeakerAssertion {
        stream: None,
        speaker: SpeakerSelector::Label(label(l)),
        source: AssertionSource::User,
        from: Some(ms(t)),
    };
    c.assert_speaker(&assert_at("Asha", 0), now).unwrap();
    c.assert_speaker(&assert_at("Ben", 3000), now).unwrap();
    c.apply(fin(a, 0, 1000, 5000));
    let segs = c.segments();
    assert_eq!(segs.len(), 2);
    assert_eq!(
        (segs[0].time_range, segs[1].time_range),
        ((ms(1000), ms(3000)), (ms(3000), ms(5000)))
    );
    assert_eq!(
        segs[0].frame_range,
        (16_000, 48_000),
        "frames follow the split"
    );
    assert!(matches!(
        segs[1].attribution,
        Attribution::Speaker {
            source: EvidenceSource::UserAssertion,
            ..
        }
    ));
    assert_eq!(c.turns().len(), 2);
}

#[test]
fn r005_assertions_override_bindings_and_clear_restores_them() {
    let a = stream(1);
    let mut c = Conversation::start(bound(&[(a, "Room mic")])).unwrap();
    let room = speaker_by_label(&c, "Room mic");
    c.assert_speaker(
        &SpeakerAssertion {
            stream: Some(a),
            speaker: SpeakerSelector::Label(label("Asha")),
            source: AssertionSource::Host,
            from: Some(ms(1000)),
        },
        ms(0),
    )
    .unwrap();
    c.assert_speaker(
        &SpeakerAssertion {
            stream: Some(a),
            speaker: SpeakerSelector::Clear,
            source: AssertionSource::Host,
            from: Some(ms(2000)),
        },
        ms(0),
    )
    .unwrap();
    c.apply(fin(a, 0, 0, 3000));
    let asha = speaker_by_label(&c, "Asha");
    assert_eq!(who(&c), vec![Some(room), Some(asha), Some(room)]);
}

#[test]
fn r006_late_provider_evidence_corrects_published_segments_explicitly() {
    let a = stream(1);
    let mut c = Conversation::start(ConversationConfig::default()).unwrap();
    c.apply(fin(a, 0, 0, 2000));
    c.drain_events();
    c.submit_evidence(&evidence(a, "e1", 0, 0, 2000, "SPEAKER_00"), ms(2500))
        .unwrap();
    let ev = c.drain_events();
    let seg = ev
        .iter()
        .find_map(|e| match e {
            ConversationEvent::Segment(s) => Some(s.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!((seg.revision, seg.supersedes), (1, Some(0)));
    assert_eq!(seg.boundary_uncertainty_ms, Some(30));
    assert!(matches!(
        seg.attribution,
        Attribution::Speaker {
            source: EvidenceSource::Provider { .. },
            ..
        }
    ));
    assert!(ev.iter().any(|e| matches!(
        e,
        ConversationEvent::Corrected(x) if x.kind == CorrectionKind::LateEvidence
            && x.target == CorrectionTarget::Segment(seg.id)
            && (x.superseded_revision, x.revision) == (0, 1)
    )));
    let created = ev.iter().find_map(|e| match e {
        ConversationEvent::Speaker { speaker, .. } => Some(speaker.clone()),
        _ => None,
    });
    let created = created.unwrap();
    assert_eq!(created.label, None, "provider labels are not display names");
    assert_eq!(
        created.provenance.provider_label.as_deref(),
        Some("SPEAKER_00")
    );

    // Stale and duplicate revisions are ignored; a newer one replaces.
    c.submit_evidence(&evidence(a, "e1", 0, 0, 2000, "SPEAKER_01"), ms(0))
        .unwrap();
    assert_eq!(c.counters().evidence_stale, 1);
    c.submit_evidence(&evidence(a, "e1", 1, 0, 2000, "SPEAKER_01"), ms(0))
        .unwrap();
    assert_eq!(c.status().speakers.len(), 2);
    assert_eq!(c.segments()[0].revision, 2);
}

#[test]
fn r006_conflicting_provider_labels_are_unknown_not_guessed() {
    let a = stream(1);
    let mut c = Conversation::start(ConversationConfig::default()).unwrap();
    c.submit_evidence(&evidence(a, "e1", 0, 0, 2000, "SPEAKER_00"), ms(0))
        .unwrap();
    let mut other = evidence(a, "x1", 0, 0, 2000, "A");
    other.provider = "example.other".into();
    c.submit_evidence(&other, ms(0)).unwrap();
    c.apply(fin(a, 0, 0, 2000));
    assert_eq!(
        c.segments()[0].attribution,
        Attribution::Unknown {
            reason: UnknownReason::ConflictingEvidence
        }
    );
}

#[test]
fn r007_corrections_reassign_merge_split_retire_and_relabel() {
    let (a, b) = (stream(1), stream(2));
    let mut c = Conversation::start(bound(&[(a, "Asha"), (b, "Ben")])).unwrap();
    c.apply(fin(a, 0, 0, 1000));
    c.apply(fin(b, 0, 1500, 2500));
    c.apply(fin(a, 1, 3000, 4000));
    let (sa, sb) = (speaker_by_label(&c, "Asha"), speaker_by_label(&c, "Ben"));
    c.drain_events();

    // Reassign Ben's segment to Asha: the three turns become one.
    let ben_seg = c.segments()[1].id;
    c.correct(
        &ConversationCorrection::Reassign {
            segment: ben_seg,
            speaker: SpeakerSelector::Existing(sa),
        },
        ms(5000),
    )
    .unwrap();
    assert_eq!(who(&c), vec![Some(sa); 3]);
    assert_eq!(c.turns().len(), 1);
    let ev = c.drain_events();
    assert!(
        ev.iter()
            .any(|e| matches!(e, ConversationEvent::Corrected(x)
        if x.kind == CorrectionKind::Reassigned && x.target == CorrectionTarget::Segment(ben_seg)))
    );
    assert!(
        ev.iter()
            .any(|e| matches!(e, ConversationEvent::Corrected(x)
        if x.kind == CorrectionKind::Retracted)),
        "the absorbed turns are retracted explicitly"
    );

    // Split it back out to a new hypothesis.
    c.correct(
        &ConversationCorrection::Split {
            speaker: sa,
            segments: vec![ben_seg],
            label: Some(label("Guest")),
        },
        ms(5000),
    )
    .unwrap();
    let guest = speaker_by_label(&c, "Guest");
    assert_eq!(who(&c), vec![Some(sa), Some(guest), Some(sa)]);

    // Merge the guest into Ben.
    c.correct(
        &ConversationCorrection::Merge {
            from: guest,
            into: sb,
        },
        ms(5000),
    )
    .unwrap();
    assert_eq!(who(&c), vec![Some(sa), Some(sb), Some(sa)]);
    assert!(
        c.drain_events().iter().any(
            |e| matches!(e, ConversationEvent::Corrected(x) if x.kind == CorrectionKind::Merged)
        )
    );

    // Relabel, with labels unique among active speakers.
    assert!(
        c.correct(
            &ConversationCorrection::Relabel {
                speaker: sb,
                label: label("Asha")
            },
            ms(0)
        )
        .is_err()
    );
    c.correct(
        &ConversationCorrection::Relabel {
            speaker: sb,
            label: label("Benjamin"),
        },
        ms(0),
    )
    .unwrap();
    assert_eq!(speaker_by_label(&c, "Benjamin"), sb);

    // Retire Ben: later speech on his stream is unknown, history stays.
    c.correct(&ConversationCorrection::Retire { speaker: sb }, ms(6000))
        .unwrap();
    c.apply(fin(b, 1, 7000, 8000));
    assert_eq!(who(&c), vec![Some(sa), Some(sb), Some(sa), None]);

    // Invalid corrections are refused without changing anything.
    let before = c.segments();
    assert!(
        c.correct(&ConversationCorrection::Merge { from: sa, into: sa }, ms(0))
            .is_err()
    );
    assert!(
        c.correct(
            &ConversationCorrection::Merge {
                from: guest,
                into: sa
            },
            ms(0)
        )
        .is_err()
    );
    assert!(
        c.correct(
            &ConversationCorrection::Reassign {
                segment: ben_seg,
                speaker: SpeakerSelector::Clear
            },
            ms(0)
        )
        .is_err()
    );
    assert!(
        c.correct(
            &ConversationCorrection::Reassign {
                segment: ce_core::conversation::SegmentId(999),
                speaker: SpeakerSelector::Unknown
            },
            ms(0)
        )
        .is_err()
    );
    assert_eq!(c.segments(), before);
}

#[test]
fn r008_stale_duplicate_and_post_final_revisions_are_ignored() {
    let a = stream(1);
    let mut c = Conversation::start(ConversationConfig::default()).unwrap();
    c.apply(upd(a, 0, 0, RevisionStatus::Partial, 0, 500));
    c.apply(upd(a, 0, 1, RevisionStatus::Partial, 0, 900));
    c.apply(upd(a, 0, 1, RevisionStatus::Partial, 0, 950));
    c.apply(upd(a, 0, 0, RevisionStatus::Partial, 0, 100));
    c.apply(upd(a, 0, 2, RevisionStatus::Final, 0, 1000));
    c.apply(upd(a, 0, 3, RevisionStatus::Partial, 0, 2000));
    assert_eq!(c.counters().revisions_stale, 3);
    let s = &c.segments()[0];
    assert_eq!(
        (s.status, s.time_range.1, s.source_revision),
        (SegmentStatus::Closed, ms(1000), 2)
    );
    assert_revision_chains(&c.drain_events());
}

#[test]
fn r008_cancelled_utterances_cancel_their_turns() {
    let a = stream(1);
    let mut c = Conversation::start(bound(&[(a, "Asha")])).unwrap();
    c.apply(upd(a, 0, 0, RevisionStatus::Partial, 0, 500));
    c.apply(upd(a, 0, 1, RevisionStatus::Cancelled, 0, 600));
    assert!(c.turns().is_empty());
    assert_eq!(c.segments()[0].status, SegmentStatus::Cancelled);
    let ev = c.drain_events();
    assert!(
        ev.iter()
            .any(|e| matches!(e, ConversationEvent::Turn(t) if t.status == TurnStatus::Cancelled))
    );
}

/// A tiny deterministic generator (no new dependency).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

enum Input {
    Update(UtteranceUpdate),
    Evidence(ProviderEvidence),
}

/// The structure of the result, without ids (which follow arrival order).
fn shape(c: &Conversation) -> Vec<String> {
    let names: BTreeMap<SpeakerId, String> = c
        .status()
        .speakers
        .iter()
        .map(|s| {
            (
                s.id,
                s.provenance
                    .provider_label
                    .clone()
                    .or(s.label.as_ref().map(|l| l.as_str().to_owned()))
                    .unwrap_or_default(),
            )
        })
        .collect();
    let name = |a: &Attribution| match a.speaker() {
        Some(id) => names[&id].clone(),
        None => format!("{a:?}"),
    };
    let segs = c.segments();
    let seg_index: BTreeMap<_, _> = segs.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
    let mut out: Vec<String> = segs
        .iter()
        .map(|s| {
            format!(
                "seg {:?} {:?} {}",
                s.time_range,
                s.status,
                name(&s.attribution)
            )
        })
        .collect();
    let mut derived = Vec::new();
    for t in c.turns() {
        let first = seg_index[&t.segments[0]];
        derived.push(format!(
            "turn @{first:03} n={} {:?} {:?} {:?}",
            t.segments.len(),
            t.status,
            t.end,
            std::mem::discriminant(&t.kind)
        ));
    }
    for o in c.overlaps() {
        derived.push(format!(
            "ovl {:03} {:03} {:?} {:?}",
            seg_index[&o.segments.0], seg_index[&o.segments.1], o.end, o.status
        ));
    }
    // Ids follow arrival order, so items are compared in segment order.
    derived.sort();
    out.extend(derived);
    out
}

#[test]
fn r009_the_result_does_not_depend_on_evidence_arrival_order() {
    for seed in 1..=40u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let streams = [stream(1), stream(2), stream(3)];
        let mut inputs = Vec::new();
        let mut t = [0u64; 3];
        for (si, s) in streams.iter().enumerate() {
            for u in 0..4u64 {
                let a = t[si] + rng.below(800);
                let b = a + 200 + rng.below(3000);
                t[si] = b;
                inputs.push(Input::Update(fin(*s, u, a, b)));
            }
        }
        for i in 0..6u64 {
            let s = streams[usize::try_from(rng.below(3)).unwrap()];
            let a = rng.below(12_000);
            let b = a + 500 + rng.below(4000);
            inputs.push(Input::Evidence(evidence(
                s,
                &format!("e{i}"),
                0,
                a,
                b,
                ["SPK_A", "SPK_B", "SPK_C"][usize::try_from(rng.below(3)).unwrap()],
            )));
        }
        let run = |order: &[usize]| {
            let mut c = Conversation::start(ConversationConfig::default()).unwrap();
            for &i in order {
                match &inputs[i] {
                    Input::Update(u) => c.apply(*u),
                    Input::Evidence(e) => c.submit_evidence(e, ms(0)).unwrap(),
                }
            }
            assert_revision_chains(&c.drain_events());
            shape(&c)
        };
        let forward: Vec<usize> = (0..inputs.len()).collect();
        let mut shuffled = forward.clone();
        for i in (1..shuffled.len()).rev() {
            let j = usize::try_from(rng.below(i as u64 + 1)).unwrap();
            shuffled.swap(i, j);
        }
        // Utterances of one stream arrive in order (Phase 4 guarantees it).
        let mut per_stream: BTreeMap<AudioStreamId, Vec<usize>> = BTreeMap::new();
        for &i in &shuffled {
            if let Input::Update(u) = &inputs[i] {
                per_stream.entry(u.stream).or_default().push(i);
            }
        }
        for v in per_stream.values_mut() {
            v.sort_unstable();
        }
        let mut cursor: BTreeMap<AudioStreamId, usize> = BTreeMap::new();
        let shuffled: Vec<usize> = shuffled
            .iter()
            .map(|&i| match &inputs[i] {
                Input::Update(u) => {
                    let k = cursor.entry(u.stream).or_default();
                    let v = per_stream[&u.stream][*k];
                    *k += 1;
                    v
                }
                Input::Evidence(_) => i,
            })
            .collect();
        assert_eq!(run(&forward), run(&shuffled), "seed {seed}");
    }
}

#[test]
fn r010_old_history_is_released_without_changing_retained_turns() {
    let (a, b) = (stream(1), stream(2));
    let mut config = bound(&[(a, "Asha"), (b, "Ben")]);
    config.limits.max_retained_utterances = 4;
    let mut c = Conversation::start(config).unwrap();
    let mut t = 0;
    for u in 0..10u64 {
        let s = if u % 2 == 0 { a } else { b };
        c.apply(fin(s, u / 2, t, t + 900));
        t += 1000;
        assert!(c.retained_utterances() <= 4);
    }
    let ev = c.drain_events();
    assert_revision_chains(&ev);
    // Released items were final: no released turn was ever revised.
    let revised_after_first = ev.iter().filter(|e| matches!(e, ConversationEvent::Turn(t) if t.revision > 0 && t.status == TurnStatus::Retracted)).count();
    assert_eq!(revised_after_first, 0);
    let status = c.status();
    assert_eq!(status.recent_turns.len(), 9);
    assert_eq!(status.open_turns.len(), 1, "the floor holder may continue");
    // A revision for released history is ignored and counted.
    c.apply(fin(a, 0, 0, 900));
    assert_eq!(c.counters().revisions_stale, 1);
    // Evidence for released time is too late.
    c.submit_evidence(&evidence(a, "old", 0, 0, 500, "X"), ms(0))
        .unwrap();
    assert_eq!(c.counters().evidence_too_late, 1);
}

#[test]
fn r010_a_long_monologue_is_released_through_its_seeded_turn() {
    let a = stream(1);
    let mut config = bound(&[(a, "Asha")]);
    config.limits.max_retained_utterances = 3;
    let mut c = Conversation::start(config).unwrap();
    for u in 0..12u64 {
        c.apply(fin(a, u, u * 1000, u * 1000 + 800));
    }
    let turns = c.turns();
    assert_eq!(turns.len(), 1, "one turn throughout");
    assert_eq!(turns[0].segments.len(), 12);
    let ev = c.drain_events();
    let turn_events: Vec<_> = ev
        .iter()
        .filter_map(|e| match e {
            ConversationEvent::Turn(t) => Some(t.id),
            _ => None,
        })
        .collect();
    assert!(turn_events.iter().all(|id| *id == turns[0].id));
}

#[test]
fn r010_capacity_is_reported_when_nothing_can_be_released() {
    let a = stream(1);
    let mut config = ConversationConfig::default();
    config.limits.max_retained_utterances = 2;
    let mut c = Conversation::start(config).unwrap();
    c.apply(upd(a, 0, 0, RevisionStatus::Partial, 0, 100));
    c.apply(upd(stream(2), 0, 0, RevisionStatus::Partial, 50, 100));
    c.apply(upd(stream(3), 0, 0, RevisionStatus::Partial, 60, 100));
    c.apply(upd(stream(4), 0, 0, RevisionStatus::Partial, 70, 100));
    assert_eq!(c.counters().revisions_over_capacity, 2);
    let limits: Vec<_> = c
        .drain_events()
        .into_iter()
        .filter_map(|e| match e {
            ConversationEvent::LimitReached { kind, capacity } => Some((kind, capacity)),
            _ => None,
        })
        .collect();
    assert_eq!(
        limits,
        vec![(LimitKind::RetainedUtterances, 2)],
        "once per episode"
    );
}

#[test]
fn r010_speaker_evidence_and_fragment_limits_hold() {
    let a = stream(1);
    let mut config = ConversationConfig::default();
    config.limits.max_speakers = 1;
    config.limits.max_evidence = 3;
    config.limits.max_segments_per_utterance = 2;
    let mut c = Conversation::start(config).unwrap();
    c.submit_evidence(&evidence(a, "e1", 0, 0, 1000, "S0"), ms(0))
        .unwrap();
    c.submit_evidence(&evidence(a, "e2", 0, 1000, 2000, "S1"), ms(0))
        .unwrap();
    c.submit_evidence(&evidence(a, "e3", 0, 2000, 3000, "S0"), ms(0))
        .unwrap();
    assert!(
        c.submit_evidence(&evidence(a, "e4", 0, 3000, 4000, "S0"), ms(0))
            .is_err()
    );
    c.apply(fin(a, 0, 0, 3000));
    let segs = c.segments();
    assert_eq!(segs.len(), 2);
    assert_eq!(
        segs[1].attribution,
        Attribution::Unknown {
            reason: UnknownReason::Fragmented
        }
    );
    let kinds: Vec<_> = c
        .drain_events()
        .into_iter()
        .filter_map(|e| match e {
            ConversationEvent::LimitReached { kind, .. } => Some(kind),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            LimitKind::Speakers,
            LimitKind::Evidence,
            LimitKind::SegmentsPerUtterance
        ]
    );
}

#[test]
fn r011_stop_cancels_open_speech_ends_the_floor_and_is_final() {
    let a = stream(1);
    let mut c = Conversation::start(bound(&[(a, "Asha")])).unwrap();
    c.apply(fin(a, 0, 0, 1000));
    c.apply(upd(a, 1, 0, RevisionStatus::Partial, 1500, 1800));
    c.stop(ConversationEndReason::SessionClosed);
    let ev = c.drain_events();
    assert!(matches!(
        ev.last(),
        Some(ConversationEvent::Stopped {
            reason: ConversationEndReason::SessionClosed,
            ..
        })
    ));
    let s = c.status();
    assert!(!s.running);
    assert!(s.open_turns.is_empty() && s.open_segments.is_empty());
    assert!(c.turns().iter().all(|t| t.status == TurnStatus::Ended));
    c.apply(fin(a, 2, 2000, 3000));
    assert!(c.drain_events().is_empty(), "nothing follows Stopped");
    assert!(
        c.correct(
            &ConversationCorrection::Retire {
                speaker: SpeakerId(1)
            },
            ms(0)
        )
        .is_err()
    );
}

#[test]
fn r011_reset_clears_state_and_ids_keep_increasing() {
    let a = stream(1);
    let mut c = Conversation::start(bound(&[(a, "Asha")])).unwrap();
    c.apply(fin(a, 0, 0, 1000));
    let first = c.segments()[0].id;
    let first_speaker = speaker_by_label(&c, "Asha");
    c.reset(ms(2000));
    assert!(c.segments().is_empty() && c.turns().is_empty());
    let ev = c.drain_events();
    assert!(
        ev.iter()
            .any(|e| matches!(e, ConversationEvent::Reset { generation: 1, .. }))
    );
    c.apply(fin(a, 1, 2000, 3000));
    assert!(c.segments()[0].id > first);
    let s = c.status();
    assert_eq!(s.generation, 1);
    assert!(
        s.speakers[0].id > first_speaker,
        "speaker ids are never reused"
    );
    assert_eq!(s.speakers[0].generation, 1);
}

#[test]
fn r012_no_text_reaches_conversation_events_and_classes_are_set() {
    use ce_core::speech::{
        HintSource, RecognitionMode, SpeechMeta, TranscriptDelta, TranscriptRevision,
        TranscriptText,
    };
    let a = stream(1);
    let secret = "my account number is 1234";
    let rev = TranscriptRevision {
        meta: SpeechMeta {
            stream: a,
            utterance: 0,
            sequence_range: (0, 1),
            frame_range: (0, 16_000),
            time_range: (ms(0), ms(1000)),
            input_end_frame: 16_000,
            discontinuity: None,
            mode: RecognitionMode::Full,
            hints: HintSource::Activity,
        },
        revision: 0,
        status: RevisionStatus::Final,
        text: TranscriptText {
            committed: secret.into(),
            provisional: String::new(),
        },
        delta: TranscriptDelta::default(),
        commit_amended: false,
        words: None,
        score: None,
        language: None,
        final_reason: None,
    };
    let mut c = Conversation::start(bound(&[(a, "Asha")])).unwrap();
    c.apply(UtteranceUpdate::from(&rev));
    let ev = c.drain_events();
    let json = serde_json::to_string(&ev).unwrap();
    assert!(!json.contains("account number"));
    for e in &ev {
        let expected = match e {
            ConversationEvent::Started { .. } => DataClass::Operational,
            _ => DataClass::Personal,
        };
        assert_eq!(e.data_class(), expected, "{}", e.kind());
    }
    assert!(!format!("{c:?}").contains("Asha"));
}

#[test]
fn r013_evaluation_maps_speakers_and_decomposes_errors() {
    let (a, b) = (stream(1), stream(2));
    let mut c = Conversation::start(bound(&[(a, "x"), (b, "y")])).unwrap();
    c.apply(fin(a, 0, 0, 1000));
    c.apply(fin(b, 0, 1000, 2000));
    let hyp: Vec<SpeakerSegment> = c.segments();
    let reference = vec![
        ReferenceSpeech {
            label: "ref-1".into(),
            range: (ms(0), ms(1000)),
        },
        ReferenceSpeech {
            label: "ref-2".into(),
            range: (ms(1000), ms(2000)),
        },
    ];
    let r = evaluate(&reference, &hyp);
    assert_eq!(r.error_permille, Some(0));
    assert_eq!(r.correct_ms, 2000);
    assert_eq!(r.mapping.len(), 2);

    // Unknown for the second half, plus a missed second of reference.
    let mut c = Conversation::start(bound(&[(a, "x")])).unwrap();
    c.apply(fin(a, 0, 0, 1000));
    c.apply(fin(b, 0, 1000, 2000));
    let mut reference = reference;
    reference.push(ReferenceSpeech {
        label: "ref-1".into(),
        range: (ms(2000), ms(3000)),
    });
    let r = evaluate(&reference, &c.segments());
    assert_eq!(
        (
            r.reference_ms,
            r.correct_ms,
            r.confusion_ms,
            r.unknown_ms,
            r.missed_ms
        ),
        (3000, 1000, 1000, 1000, 1000)
    );
    assert_eq!(r.error_permille, Some(666));
    assert_eq!(evaluate(&[], &[]).error_permille, None);
}
