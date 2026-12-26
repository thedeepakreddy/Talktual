//! One session's modalities.

use std::collections::{BTreeMap, BTreeSet};

use ce_core::audio::{
    AudioDeviceId, AudioStreamState, ChannelMode, DeviceCatalog, FormatPreference, IdStability,
    ResolvedFormat, negotiate,
};
use ce_core::conversation::SpeakerSegment;
use ce_core::error::{CeError, ErrorCategory};
use ce_core::modality::{
    DegradedReason, DeviceCapabilities, DeviceDescriptor, DeviceLifecycle, EffectivePermission,
    FrameIntegrity, FrameKey, FrameRetention, InputPayload, MAX_DIGEST_CHARS, ModalityAccess,
    ModalityEvent, ModalityHealth, ModalityInput, ModalityKind, ModalityObservation,
    ModalityOutcome, ModalityPolicy, ModalityStatus, ModalityStopReason, ModalityView,
    ObservationOrigin, ObservationPayload, PermissionReport, PermissionScope, PermissionState,
    ScopedDeviceId, SourceClock, SourceId, SourceSpec, SourceState, SourceStatus, VisualFrameRef,
    codes,
};
use ce_core::privacy::DataClass;
use ce_core::speech::TranscriptRevision;
use ce_core::time::MonotonicTime;

use crate::captions::{Captions, Publish};
use crate::normalize::normalize;
use crate::permission::{Derived, Reported};
use crate::source::{HeldFrame, Order, PendingBreak, Source, invalid, stale};

/// Most devices in a session's view (audio input devices and visual
/// sources). Beyond it the oldest disconnected audio device is released; a
/// new device that still does not fit is left out of the view.
pub const MAX_DEVICES: usize = 64;

/// What the runtime knows about the session's audio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioInput {
    /// The derived permission ([`crate::permission::audio_permission`]).
    pub permission: EffectivePermission,
    /// States of the session's capture streams.
    pub capture: Vec<AudioStreamState>,
}

/// The data class of a modality event: OCR text and captions are
/// `Content`; everything else, frame references included, `Operational`.
pub fn data_class(e: &ModalityEvent) -> DataClass {
    match e {
        ModalityEvent::Observation(o) => match o.payload {
            ObservationPayload::Ocr(_) | ObservationPayload::Caption(_) => DataClass::Content,
            ObservationPayload::Frame(_) => DataClass::Operational,
        },
        _ => DataClass::Operational,
    }
}

fn not_enabled(kind: ModalityKind) -> CeError {
    CeError::invalid_input(
        codes::NOT_ENABLED,
        "the modality is not enabled for this session",
    )
    .with_context("modality", kind.as_str())
}

fn unsupported(operation: &'static str) -> CeError {
    CeError::invalid_input(
        codes::UNSUPPORTED,
        "the operation does not apply to this modality",
    )
    .with_context("operation", operation)
}

fn unknown_source(id: SourceId) -> CeError {
    CeError::invalid_input(codes::UNKNOWN_SOURCE, "no such source in this session")
        .with_context("source", id.to_string())
}

fn capacity(field: &'static str, message: &'static str) -> CeError {
    CeError::new(ErrorCategory::QueueSaturated, codes::CAPACITY, message)
        .with_context("field", field)
}

fn unavailable(what: &'static str, id: String, message: &'static str) -> CeError {
    CeError::new(ErrorCategory::Device, codes::SOURCE_UNAVAILABLE, message).with_context(what, id)
}

fn integrity_ok(i: &FrameIntegrity) -> bool {
    let ok = |s: &str| {
        !s.is_empty()
            && s.chars().count() <= MAX_DIGEST_CHARS
            && s.chars().all(|c| c.is_ascii_graphic())
    };
    match i {
        FrameIntegrity::NotProvided => true,
        FrameIntegrity::HostAsserted { algorithm, value } => ok(algorithm) && ok(value),
    }
}

/// One session's modalities: policy, permissions, devices, sources,
/// captions and health. Pure: the runtime feeds it and publishes
/// [`Modalities::take_events`].
#[derive(Debug)]
pub struct Modalities {
    generation: u64,
    policy: ModalityPolicy,
    audio: AudioInput,
    audio_perm: Derived,
    visual_perm: Reported,
    devices: BTreeMap<ScopedDeviceId, DeviceDescriptor>,
    audio_ids: BTreeMap<AudioDeviceId, ScopedDeviceId>,
    source_devices: BTreeMap<SourceId, ScopedDeviceId>,
    next_device: u32,
    sources: BTreeMap<SourceId, Source>,
    next_source: u32,
    captions: Option<Captions>,
    health: BTreeMap<ModalityKind, ModalityHealth>,
    capturing: Vec<ModalityKind>,
    events: Vec<ModalityEvent>,
}

impl Modalities {
    /// Start a session's modalities. Leaves `started`, the health of every
    /// enabled modality and the capture indicator in the events; the
    /// devices of `catalog` are in the view without events.
    pub fn start(
        generation: u64,
        policy: ModalityPolicy,
        audio: AudioInput,
        catalog: Option<&DeviceCatalog>,
        now: MonotonicTime,
    ) -> Result<Self, CeError> {
        policy.validate()?;
        let captions = policy
            .captions
            .map(|p| Captions::new(p, policy.limits.max_caption_utterances));
        let mut m = Self {
            generation,
            audio_perm: Derived::new(audio.permission, now),
            audio,
            visual_perm: Reported::default(),
            devices: BTreeMap::new(),
            audio_ids: BTreeMap::new(),
            source_devices: BTreeMap::new(),
            next_device: 1,
            sources: BTreeMap::new(),
            next_source: 1,
            captions,
            health: BTreeMap::new(),
            capturing: Vec::new(),
            events: vec![ModalityEvent::Started {
                generation,
                enabled: policy.enabled.clone(),
            }],
            policy,
        };
        if let Some(c) = catalog {
            m.sync_catalog(c, false);
        }
        m.refresh(true);
        Ok(m)
    }

    /// Generation.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The policy in force.
    pub fn policy(&self) -> &ModalityPolicy {
        &self.policy
    }

    /// Events left since the last call, in order.
    pub fn take_events(&mut self) -> Vec<ModalityEvent> {
        std::mem::take(&mut self.events)
    }

    /// Stop. Releases every held frame and leaves `stopped` in the events.
    pub fn stop(&mut self, reason: ModalityStopReason) {
        for s in self.sources.values_mut() {
            s.release_frames();
        }
        self.events.push(ModalityEvent::Stopped {
            generation: self.generation,
            reason,
        });
    }

    fn enabled(&self, kind: ModalityKind) -> bool {
        self.policy.enables(kind)
    }

    // ------------------------------------------------------------ audio

    /// The session's audio changed (consent, platform permission, capture
    /// stream states).
    pub fn set_audio(&mut self, audio: AudioInput, now: MonotonicTime) {
        let changed = self.audio_perm.update(audio.permission, now);
        if self.enabled(ModalityKind::Audio) {
            self.events.extend(
                changed
                    .into_iter()
                    .map(|state| ModalityEvent::PermissionChanged { state }),
            );
        }
        self.audio = audio;
        self.refresh(false);
    }

    /// The audio device catalog changed. Leaves a `device_changed` for
    /// every device that appeared, changed or went away.
    pub fn set_catalog(&mut self, catalog: &DeviceCatalog) {
        self.sync_catalog(catalog, true);
    }

    fn alloc_device(&mut self) -> Option<ScopedDeviceId> {
        if self.devices.len() >= MAX_DEVICES {
            let gone = self
                .devices
                .iter()
                .find(|(_, d)| {
                    d.modality == ModalityKind::Audio && d.lifecycle != DeviceLifecycle::Connected
                })
                .map(|(id, _)| *id)?;
            self.devices.remove(&gone);
            self.audio_ids.retain(|_, s| *s != gone);
        }
        let id = ScopedDeviceId(self.next_device);
        self.next_device = self.next_device.saturating_add(1);
        Some(id)
    }

    fn put_device(&mut self, d: DeviceDescriptor, emit: bool) {
        if self.devices.get(&d.id) != Some(&d) {
            self.devices.insert(d.id, d.clone());
            if emit {
                self.events.push(ModalityEvent::DeviceChanged { device: d });
            }
        }
    }

    fn sync_catalog(&mut self, catalog: &DeviceCatalog, emit: bool) {
        let mut present = BTreeSet::new();
        for d in catalog.devices.iter().filter(|d| d.supports_input) {
            present.insert(d.id);
            let id = match self.audio_ids.get(&d.id) {
                Some(id) => *id,
                None => {
                    let Some(id) = self.alloc_device() else {
                        continue;
                    };
                    self.audio_ids.insert(d.id, id);
                    id
                }
            };
            self.put_device(
                DeviceDescriptor {
                    id,
                    modality: ModalityKind::Audio,
                    capabilities: DeviceCapabilities::Audio {
                        capture: d.supports_input,
                        playback: d.supports_output,
                        default_input: d.is_default_input,
                        formats: d.input_formats.clone(),
                        preferred: d.default_input_format,
                    },
                    lifecycle: DeviceLifecycle::Connected,
                    key_stability: d.key_stability,
                    platform: Some(catalog.backend.name.clone()),
                },
                emit,
            );
        }
        let gone: Vec<ScopedDeviceId> = self
            .audio_ids
            .iter()
            .filter(|(a, _)| !present.contains(*a))
            .map(|(_, s)| *s)
            .collect();
        for id in gone {
            if let Some(mut d) = self.devices.get(&id).cloned() {
                d.lifecycle = DeviceLifecycle::Disconnected;
                self.put_device(d, emit);
            }
        }
    }

    /// Negotiate a capture format for an audio device of the view, as the
    /// Phase 2 rules would for that device.
    pub fn negotiate(
        &self,
        device: ScopedDeviceId,
        preference: &FormatPreference,
        mode: ChannelMode,
    ) -> Result<ResolvedFormat, CeError> {
        if !self.enabled(ModalityKind::Audio) {
            return Err(not_enabled(ModalityKind::Audio));
        }
        let d = self.devices.get(&device).ok_or_else(|| {
            CeError::invalid_input(
                codes::UNKNOWN_DEVICE,
                "no such device in this session's view",
            )
            .with_context("device", device.to_string())
        })?;
        match &d.capabilities {
            DeviceCapabilities::Audio {
                capture: true,
                formats,
                preferred,
                ..
            } => {
                if d.lifecycle != DeviceLifecycle::Connected {
                    return Err(unavailable(
                        "device",
                        device.to_string(),
                        "the device is not present",
                    ));
                }
                negotiate(preference, mode, formats, preferred.as_ref())
            }
            _ => Err(unsupported("negotiate")),
        }
    }

    // ------------------------------------------------------------ sources

    /// Register a source.
    pub fn register_source(&mut self, spec: SourceSpec) -> Result<SourceStatus, CeError> {
        match spec.modality {
            ModalityKind::VisualFrame => {
                let caps = spec
                    .capabilities
                    .as_ref()
                    .ok_or_else(|| invalid("capabilities"))?;
                caps.validate()?;
                match spec.clock {
                    None => return Err(invalid("clock")),
                    Some(SourceClock::Ticks { hz: 0 }) => return Err(invalid("clock.hz")),
                    Some(_) => {}
                }
            }
            ModalityKind::Ocr => {
                if spec.clock.is_some() {
                    return Err(invalid("clock"));
                }
                if spec.capabilities.is_some() {
                    return Err(invalid("capabilities"));
                }
            }
            _ => return Err(unsupported("register_source")),
        }
        if !self.enabled(spec.modality) {
            return Err(not_enabled(spec.modality));
        }
        if self.sources.len() >= self.policy.limits.max_sources as usize {
            return Err(capacity(
                "max_sources",
                "the session has as many sources as its policy allows",
            ));
        }
        let device = if spec.modality == ModalityKind::VisualFrame {
            Some(
                self.alloc_device()
                    .ok_or_else(|| capacity("devices", "the session's device view is full"))?,
            )
        } else {
            None
        };
        let id = SourceId(self.next_source);
        self.next_source = self.next_source.saturating_add(1);
        self.sources.insert(id, Source::new(id, spec));
        if let Some(d) = device {
            self.source_devices.insert(id, d);
            self.put_source_device(id);
        }
        self.events.push(ModalityEvent::SourceChanged {
            source: id,
            state: SourceState::Connected,
        });
        self.refresh(false);
        Ok(self.source_status(id).expect("just registered"))
    }

    fn put_source_device(&mut self, id: SourceId) {
        let (Some(s), Some(&dev)) = (self.sources.get(&id), self.source_devices.get(&id)) else {
            return;
        };
        let Some(caps) = s.capabilities.clone() else {
            return;
        };
        let d = DeviceDescriptor {
            id: dev,
            modality: ModalityKind::VisualFrame,
            capabilities: DeviceCapabilities::Visual(caps),
            lifecycle: match s.state {
                SourceState::Connected => DeviceLifecycle::Connected,
                SourceState::Disconnected => DeviceLifecycle::Disconnected,
                SourceState::Failed { .. } => DeviceLifecycle::Failed,
            },
            key_stability: IdStability::Session,
            platform: None,
        };
        self.put_device(d, true);
    }

    /// A source's lifecycle as its host reports it.
    pub fn set_source_state(
        &mut self,
        id: SourceId,
        state: SourceState,
    ) -> Result<SourceStatus, CeError> {
        state.validate()?;
        let s = self
            .sources
            .get_mut(&id)
            .ok_or_else(|| unknown_source(id))?;
        if s.set_state(state.clone()) {
            if !s.connected() {
                // Nothing read from a source that is gone stays held.
                s.release_frames();
            }
            self.events
                .push(ModalityEvent::SourceChanged { source: id, state });
            self.put_source_device(id);
            self.refresh(false);
        }
        Ok(self.source_status(id).expect("known source"))
    }

    // ------------------------------------------------------------ permissions

    /// A host's report of a visual permission.
    pub fn report_permission(
        &mut self,
        report: PermissionReport,
        now: MonotonicTime,
    ) -> Result<(), CeError> {
        match report.modality {
            ModalityKind::Audio => {
                return Err(CeError::invalid_input(
                    codes::DERIVED_PERMISSION,
                    "the audio permission follows Capture consent and the platform permission",
                ));
            }
            ModalityKind::VisualFrame => {}
            _ => return Err(unsupported("report_permission")),
        }
        if !self.enabled(report.modality) {
            return Err(not_enabled(report.modality));
        }
        if let PermissionScope::Source { source } = report.scope {
            match self.sources.get(&source) {
                Some(s) if s.modality == ModalityKind::VisualFrame => {}
                _ => return Err(unknown_source(source)),
            }
        }
        let state = PermissionState {
            modality: report.modality,
            status: report.status,
            source: report.source,
            scope: report.scope,
            at: now,
        };
        if self.visual_perm.record(state) {
            self.events.push(ModalityEvent::PermissionChanged { state });
            // Losing permission releases what was held under it at once.
            let lost: Vec<SourceId> = self
                .sources
                .values()
                .filter(|s| s.modality == ModalityKind::VisualFrame)
                .map(|s| s.id)
                .filter(|id| !self.visual_perm.effective(Some(*id)).allows_capture())
                .collect();
            for id in lost {
                if let Some(s) = self.sources.get_mut(&id) {
                    s.release_frames();
                }
            }
            self.refresh(false);
        }
        Ok(())
    }

    // ------------------------------------------------------------ inputs

    /// Submit an input from a registered source. A refused input changes
    /// nothing but the source's `rejected` counter: its sequence is not
    /// consumed.
    pub fn submit(
        &mut self,
        input: ModalityInput,
        now: MonotonicTime,
    ) -> Result<ModalityOutcome, CeError> {
        let id = input.source;
        if !self.sources.contains_key(&id) {
            return Err(unknown_source(id));
        }
        let r = self.submit_checked(input, now);
        if r.is_err() {
            if let Some(s) = self.sources.get_mut(&id) {
                s.counters.rejected += 1;
            }
        }
        r
    }

    fn submit_checked(
        &mut self,
        input: ModalityInput,
        now: MonotonicTime,
    ) -> Result<ModalityOutcome, CeError> {
        let id = input.source;
        let s = self.sources.get(&id).ok_or_else(|| unknown_source(id))?;
        let modality = s.modality;
        if !self.enabled(modality) {
            return Err(not_enabled(modality));
        }
        match (&input.payload, modality) {
            (InputPayload::Frame(_), ModalityKind::VisualFrame)
            | (InputPayload::Ocr(_), ModalityKind::Ocr) => {}
            _ => return Err(invalid("payload")),
        }
        let order = s.seq.classify(input.sequence)?;
        if order == Order::Duplicate {
            let s = self.sources.get_mut(&id).expect("known source");
            s.counters.duplicates += 1;
            return Ok(ModalityOutcome::Duplicate {
                source: id,
                sequence: input.sequence,
            });
        }
        if !s.connected() {
            return Err(unavailable(
                "source",
                id.to_string(),
                "the source is disconnected or failed",
            ));
        }
        let observation = match &input.payload {
            InputPayload::Frame(f) => {
                if !self.visual_perm.effective(Some(id)).allows_capture() {
                    return Err(CeError::new(
                        ErrorCategory::Unauthorized,
                        codes::PERMISSION_NOT_GRANTED,
                        "capture of this source is not permitted",
                    )
                    .with_context("source", id.to_string()));
                }
                if input.revision != 0 {
                    return Err(invalid("revision"));
                }
                if s.frame_is_old(input.item) {
                    return Err(stale("item"));
                }
                let caps = s
                    .capabilities
                    .as_ref()
                    .expect("visual sources declare capabilities");
                if f.width == 0
                    || f.height == 0
                    || f.width > caps.max_width
                    || f.height > caps.max_height
                    || !caps.formats.contains(&f.format)
                {
                    return Err(CeError::invalid_input(
                        codes::FORMAT_MISMATCH,
                        "the frame is outside the source's declared capabilities",
                    )
                    .with_context("source", id.to_string()));
                }
                if !integrity_ok(&f.integrity) {
                    return Err(invalid("integrity"));
                }
                s.check_interval(&f.interval)?;
                // Checked: from here on the input is applied.
                let max_frames = self.policy.limits.max_frames;
                let s = self.sources.get_mut(&id).expect("known source");
                let brk = input.discontinuity.map(|d| PendingBreak {
                    kind: "source_discontinuity",
                    lost: d.lost,
                });
                let interval = s.align(&f.interval, brk, now);
                s.hold(
                    input.item,
                    HeldFrame {
                        interval,
                        width: f.width,
                        height: f.height,
                    },
                    max_frames,
                );
                ModalityObservation {
                    modality,
                    origin: ObservationOrigin::Source { source: id },
                    item: input.item,
                    revision: 0,
                    supersedes: None,
                    interval,
                    reordered: order == Order::Reordered,
                    payload: ObservationPayload::Frame(VisualFrameRef {
                        frame: FrameKey {
                            source: id,
                            item: input.item,
                        },
                        interval,
                        width: f.width,
                        height: f.height,
                        format: f.format,
                        integrity: f.integrity.clone(),
                        retention: FrameRetention::ReferenceOnly,
                    }),
                    access: ModalityAccess::SESSION_ONLY,
                }
            }
            InputPayload::Ocr(raw) => {
                if input.discontinuity.is_some() {
                    return Err(invalid("discontinuity"));
                }
                let frame = self
                    .sources
                    .get(&raw.frame.source)
                    .filter(|v| v.modality == ModalityKind::VisualFrame)
                    .and_then(|v| v.frames.get(&raw.frame.item))
                    .copied()
                    .ok_or_else(|| {
                        CeError::invalid_input(
                            codes::UNKNOWN_FRAME,
                            "the result names a frame this session does not hold",
                        )
                        .with_context("source", raw.frame.source.to_string())
                        .with_context("item", raw.frame.item.to_string())
                    })?;
                let previous = s.ocr_revisions.get(&input.item).copied();
                if previous.is_some_and(|p| input.revision <= p)
                    || (previous.is_none() && s.ocr_floor.is_some_and(|f| input.item <= f))
                {
                    return Err(stale("revision"));
                }
                let mut result = normalize(raw, frame.width, frame.height, &self.policy.limits)?;
                result.latency_ns = frame
                    .interval
                    .1
                    .time
                    .and_then(|end| now.as_nanos().checked_sub(end.as_nanos()));
                let max = self.policy.limits.max_frames as usize;
                let s = self.sources.get_mut(&id).expect("known source");
                s.ocr_revisions.insert(input.item, input.revision);
                while s.ocr_revisions.len() > max {
                    if let Some((old, _)) = s.ocr_revisions.pop_first() {
                        s.ocr_floor = Some(s.ocr_floor.map_or(old, |f| f.max(old)));
                    }
                }
                ModalityObservation {
                    modality,
                    origin: ObservationOrigin::Source { source: id },
                    item: input.item,
                    revision: input.revision,
                    supersedes: previous,
                    interval: frame.interval,
                    reordered: order == Order::Reordered,
                    payload: ObservationPayload::Ocr(result),
                    access: ModalityAccess::SESSION_ONLY,
                }
            }
        };
        let s = self.sources.get_mut(&id).expect("known source");
        let newly = s.seq.commit(input.sequence, order);
        s.counters.accepted += 1;
        s.counters.missing = s.counters.missing.saturating_add(newly);
        if order == Order::Reordered {
            s.counters.reordered += 1;
            s.counters.missing = s.counters.missing.saturating_sub(1);
        }
        if observation.interval.0.time.is_none() || observation.interval.1.time.is_none() {
            s.counters.unaligned += 1;
        }
        if let Order::Next {
            gap: Some((from_sequence, to_sequence)),
        } = order
        {
            self.events.push(ModalityEvent::Gap {
                source: id,
                from_sequence,
                to_sequence,
            });
        }
        self.events
            .push(ModalityEvent::Observation(Box::new(observation.clone())));
        Ok(ModalityOutcome::Accepted(Box::new(observation)))
    }

    // ------------------------------------------------------------ captions

    fn caption(&mut self, p: Option<Publish>) {
        let Some(p) = p else {
            return;
        };
        let o = ModalityObservation {
            modality: ModalityKind::Captions,
            origin: ObservationOrigin::Stream {
                stream: p.caption.stream,
            },
            item: p.caption.utterance,
            revision: p.revision,
            supersedes: p.supersedes,
            interval: p.interval,
            reordered: false,
            payload: ObservationPayload::Caption(p.caption),
            access: ModalityAccess::SESSION_ONLY,
        };
        self.events.push(ModalityEvent::Observation(Box::new(o)));
        self.refresh(false);
    }

    /// A transcript revision of the session.
    pub fn transcript(&mut self, r: &TranscriptRevision) {
        let p = self.captions.as_mut().and_then(|c| c.transcript(r));
        self.caption(p);
    }

    /// A speaker segment of the session.
    pub fn segment(&mut self, s: &SpeakerSegment) {
        let p = self.captions.as_mut().and_then(|c| c.segment(s));
        self.caption(p);
    }

    // ------------------------------------------------------------ health

    fn visual_health(&self) -> ModalityHealth {
        let vis: Vec<&Source> = self
            .sources
            .values()
            .filter(|s| s.modality == ModalityKind::VisualFrame)
            .collect();
        let connected: Vec<&Source> = vis.iter().copied().filter(|s| s.connected()).collect();
        if connected
            .iter()
            .any(|s| self.visual_perm.effective(Some(s.id)).allows_capture())
        {
            return ModalityHealth::Active;
        }
        if let Some(s) = connected.first() {
            return ModalityHealth::Blocked {
                permission: self.visual_perm.effective(Some(s.id)),
            };
        }
        lifecycle_health(&vis)
    }

    fn health_of(&self, kind: ModalityKind) -> ModalityHealth {
        match kind {
            ModalityKind::Audio => {
                let p = self.audio_perm.effective();
                let has = |st: AudioStreamState| self.audio.capture.contains(&st);
                if !p.allows_capture() {
                    ModalityHealth::Blocked { permission: p }
                } else if has(AudioStreamState::Running) {
                    ModalityHealth::Active
                } else if has(AudioStreamState::Invalidated) {
                    ModalityHealth::Degraded {
                        reason: DegradedReason::DeviceLost,
                    }
                } else if has(AudioStreamState::Failed) {
                    ModalityHealth::Degraded {
                        reason: DegradedReason::StreamFailed,
                    }
                } else {
                    ModalityHealth::Idle
                }
            }
            ModalityKind::VisualFrame => self.visual_health(),
            ModalityKind::Ocr => {
                let ocr: Vec<&Source> = self
                    .sources
                    .values()
                    .filter(|s| s.modality == ModalityKind::Ocr)
                    .collect();
                if ocr.iter().any(|s| s.connected()) {
                    ModalityHealth::Active
                } else {
                    lifecycle_health(&ocr)
                }
            }
            ModalityKind::Captions => {
                if self.captions.as_ref().is_some_and(|c| c.published > 0) {
                    ModalityHealth::Active
                } else {
                    ModalityHealth::Idle
                }
            }
        }
    }

    fn capturing_now(&self) -> Vec<ModalityKind> {
        let mut out = Vec::new();
        // Truthful whatever the policy: the microphone is in use.
        if self.audio.capture.contains(&AudioStreamState::Running) {
            out.push(ModalityKind::Audio);
        }
        if self.sources.values().any(|s| {
            s.modality == ModalityKind::VisualFrame
                && s.connected()
                && self.visual_perm.effective(Some(s.id)).allows_capture()
        }) {
            out.push(ModalityKind::VisualFrame);
        }
        out
    }

    /// Recompute health and the capture indicator; leave changes in the
    /// events (everything when `all`).
    fn refresh(&mut self, all: bool) {
        for kind in self.policy.enabled.clone() {
            let h = self.health_of(kind);
            if all || self.health.get(&kind) != Some(&h) {
                self.health.insert(kind, h.clone());
                self.events.push(ModalityEvent::Health {
                    modality: kind,
                    health: h,
                });
            }
        }
        let c = self.capturing_now();
        if all || c != self.capturing {
            self.capturing = c.clone();
            self.events.push(ModalityEvent::Capturing { modalities: c });
        }
    }

    // ------------------------------------------------------------ status

    fn source_status(&self, id: SourceId) -> Option<SourceStatus> {
        let s = self.sources.get(&id)?;
        Some(SourceStatus {
            id,
            modality: s.modality,
            device: self.source_devices.get(&id).copied(),
            state: s.state.clone(),
            permission: (s.modality == ModalityKind::VisualFrame)
                .then(|| self.visual_perm.effective(Some(id))),
            alignment: s.alignment(),
            frames_held: s.frames.len() as u32,
            counters: s.counters,
        })
    }

    /// The session's modalities now.
    pub fn status(&self) -> ModalityStatus {
        let mut permissions = Vec::new();
        if self.enabled(ModalityKind::Audio) {
            permissions.push(self.audio_perm.user);
            permissions.push(self.audio_perm.platform);
        }
        permissions.extend(self.visual_perm.states().copied());
        ModalityStatus {
            generation: self.generation,
            modalities: self
                .policy
                .enabled
                .iter()
                .map(|&kind| ModalityView {
                    kind,
                    health: self
                        .health
                        .get(&kind)
                        .cloned()
                        .unwrap_or(ModalityHealth::Idle),
                    permission: match kind {
                        ModalityKind::Audio => Some(self.audio_perm.effective()),
                        ModalityKind::VisualFrame => Some(self.visual_perm.effective(None)),
                        _ => None,
                    },
                })
                .collect(),
            capturing: self.capturing.clone(),
            devices: self.devices.values().cloned().collect(),
            sources: self
                .sources
                .keys()
                .filter_map(|id| self.source_status(*id))
                .collect(),
            permissions,
            captions: self.captions.as_ref().map(Captions::status),
            limits: self.policy.limits,
        }
    }
}

/// Health of sources none of which is working.
fn lifecycle_health(sources: &[&Source]) -> ModalityHealth {
    if let Some(code) = sources.iter().find_map(|s| match &s.state {
        SourceState::Failed { code } => Some(code.clone()),
        _ => None,
    }) {
        return ModalityHealth::Degraded {
            reason: DegradedReason::SourceFailed { code },
        };
    }
    if sources.is_empty() {
        ModalityHealth::Idle
    } else {
        ModalityHealth::Degraded {
            reason: DegradedReason::SourceDisconnected,
        }
    }
}
