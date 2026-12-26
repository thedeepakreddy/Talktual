//! Phase 12 end to end through the public facade: route policies, circuits,
//! fallback and budgets over fake audio, scripted recognizers and scripted
//! translators. Every adapter here is scripted and every circuit, retry and
//! budget value is a synthetic test value. Deterministic: races are ordered
//! with channels, time is the manual clock; no network, no model.

mod common;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use ce_testkit::fake_audio::FakeDriver;
use common::*;
use communication_engine::contracts::config::EngineConfig;
use communication_engine::contracts::observability::{ObservabilitySink, Observation};
use communication_engine::contracts::route::{
    Backoff, Budget, CircuitPolicy, CircuitState, DataSensitivity, ExecutionOutcome,
    ExecutionResult, FailureClass, LocalityPolicy, PartialReason, ReasonCode, RetryPolicy,
    RouteDecision, SaturationLimit,
};
use communication_engine::contracts::semantic::Locality;
use communication_engine::contracts::speech::{
    AsrCapabilities, LanguageHint, LanguageSupport, LanguageTag, RecognitionEndReason,
    SegmentationMode,
};
use communication_engine::contracts::translation::{
    PartialPolicy, SourceLanguagePolicy, TranslationCapabilities, TranslationEndReason,
};
use communication_engine::prelude::*;
use communication_engine::speech::fake::{ScriptedFactory as ScriptedAsr, UtteranceScript};
use communication_engine::speech::{AdapterHypothesis, AsrAdapter, AsrFactory, LoadOutcome};
use communication_engine::translation::{
    AdapterOutcome, TranslationAdapter, TranslationFactory, TranslationRequest,
    scripted_capabilities,
};

// ---------------------------------------------------------------- adapters

type Step = Arc<dyn Fn() -> Result<(), CeError> + Send + Sync>;

fn scripted_error(code: &'static str) -> CeError {
    CeError::new(ErrorCategory::Provider, code, "scripted failure")
}

fn ok() -> Step {
    Arc::new(|| Ok(()))
}

fn fails(code: &'static str) -> Step {
    Arc::new(move || Err(scripted_error(code)))
}

/// A scripted recognizer with steps at `create` and `load`.
#[derive(Clone)]
struct Asr {
    inner: ScriptedAsr,
    create: Step,
    load: Step,
}

impl Asr {
    fn new(id: &str) -> Self {
        let id = id.to_owned();
        Self {
            inner: ScriptedAsr::new(vec![
                UtteranceScript::progressive("the total is forty dollars", 80).endpoint_at(500),
                UtteranceScript::progressive("can you split it", 80).endpoint_at(400),
            ])
            .with_capabilities(|c| c.adapter = id),
            create: ok(),
            load: ok(),
        }
    }
    fn caps(mut self, f: impl FnOnce(&mut AsrCapabilities)) -> Self {
        self.inner = self.inner.with_capabilities(f);
        self
    }
    fn on_create(mut self, s: Step) -> Self {
        self.create = s;
        self
    }
    fn on_load(mut self, s: Step) -> Self {
        self.load = s;
        self
    }
}

struct SteppedAsr(Box<dyn AsrAdapter>, Step);

impl AsrFactory for Asr {
    fn capabilities(&self) -> AsrCapabilities {
        self.inner.capabilities()
    }
    fn create(&self) -> Result<Box<dyn AsrAdapter>, CeError> {
        (self.create)()?;
        Ok(Box::new(SteppedAsr(
            self.inner.create()?,
            self.load.clone(),
        )))
    }
}

impl AsrAdapter for SteppedAsr {
    fn load(&mut self) -> Result<LoadOutcome, CeError> {
        (self.1)()?;
        self.0.load()
    }
    fn begin(&mut self, utterance: u64, language: &LanguageHint) -> Result<(), CeError> {
        self.0.begin(utterance, language)
    }
    fn accept(&mut self, samples: &[f32]) -> Result<Option<AdapterHypothesis>, CeError> {
        self.0.accept(samples)
    }
    fn finalize(&mut self) -> Result<AdapterHypothesis, CeError> {
        self.0.finalize()
    }
    fn reset(&mut self) {
        self.0.reset();
    }
}

type Answer = Arc<dyn Fn(&TranslationRequest<'_>) -> Result<AdapterOutcome, CeError> + Send + Sync>;

/// A scripted translator with steps at `create`, `load` and each request.
#[derive(Clone)]
struct Mt {
    caps: TranslationCapabilities,
    create: Step,
    load: Step,
    answer: Answer,
    calls: Arc<AtomicU32>,
}

impl Mt {
    fn new(id: &str) -> Self {
        let name = id.to_owned();
        Self {
            caps: scripted_capabilities(id, &[("en", "es")]),
            create: ok(),
            load: ok(),
            answer: Arc::new(move |r| Ok(translated(&format!("[{name}] {}", r.text)))),
            calls: Arc::default(),
        }
    }
    fn at(mut self, locality: Locality) -> Self {
        self.caps.locality = locality;
        self
    }
    fn on_create(mut self, s: Step) -> Self {
        self.create = s;
        self
    }
    fn on_load(mut self, s: Step) -> Self {
        self.load = s;
        self
    }
    fn answering(
        mut self,
        f: impl Fn(&TranslationRequest<'_>) -> Result<AdapterOutcome, CeError> + Send + Sync + 'static,
    ) -> Self {
        self.answer = Arc::new(f);
        self
    }
    fn calls(&self) -> u32 {
        self.calls.load(SeqCst)
    }
}

fn translated(text: &str) -> AdapterOutcome {
    AdapterOutcome::Translated {
        text: text.to_owned(),
        score: None,
        detected_source: None,
    }
}

struct SteppedMt(Mt);

impl TranslationFactory for Mt {
    fn capabilities(&self) -> TranslationCapabilities {
        self.caps.clone()
    }
    fn create(&self, _: &TranslationConfig) -> Result<Box<dyn TranslationAdapter>, CeError> {
        (self.create)()?;
        Ok(Box::new(SteppedMt(self.clone())))
    }
}

impl TranslationAdapter for SteppedMt {
    fn load(&mut self) -> Result<(), CeError> {
        (self.0.load)()
    }
    fn translate(&mut self, r: &TranslationRequest<'_>) -> Result<AdapterOutcome, CeError> {
        self.0.calls.fetch_add(1, SeqCst);
        (self.0.answer)(r)
    }
}

/// A step that reports it was entered, then waits for the test to say how
/// it ends.
struct Gate {
    entered: tokio::sync::mpsc::UnboundedReceiver<()>,
    release: mpsc::Sender<bool>,
}

fn gate(code: &'static str) -> (Step, Gate) {
    let (entered_tx, entered) = tokio::sync::mpsc::unbounded_channel();
    let (release, rx) = mpsc::channel::<bool>();
    let rx = Mutex::new(rx);
    let step: Step = Arc::new(move || {
        let _ = entered_tx.send(());
        match rx.lock().unwrap().recv() {
            Ok(true) => Ok(()),
            _ => Err(scripted_error(code)),
        }
    });
    (step, Gate { entered, release })
}

impl Gate {
    async fn entered(&mut self) {
        tokio::time::timeout(WAIT, self.entered.recv())
            .await
            .expect("step entered in time")
            .expect("step alive");
    }
}

/// Runs a hook each time the core begins a command: the hook runs on the
/// core's own task, before the command does anything.
struct CommandHook {
    command: &'static str,
    hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl std::fmt::Debug for CommandHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CommandHook")
    }
}

impl ObservabilitySink for CommandHook {
    fn record(&self, o: &Observation) {
        let text = format!("{o:?}");
        if text.contains("command.received") && text.contains(self.command) {
            if let Some(hook) = self.hook.lock().unwrap().take() {
                hook();
            }
        }
    }
}

// ----------------------------------------------------------------- harness

fn capture() -> StreamRequest {
    StreamRequest {
        format: FormatPreference {
            sample_rate: Some(16_000),
            channels: Some(1),
            sample_format: None,
            buffer_frames: None,
        },
        ..StreamRequest::capture()
    }
}

fn continuous() -> RecognitionConfig {
    let mut c = RecognitionConfig {
        segmentation: SegmentationMode::Continuous,
        partial_interval_ms: 50,
        ..RecognitionConfig::default()
    };
    c.budget.degrade = false;
    c.budget.queue_blocks = 4_000;
    c
}

fn tag(s: &str) -> LanguageTag {
    LanguageTag::parse(s).unwrap()
}

fn en_es() -> TranslationConfig {
    let mut c = TranslationConfig {
        target: Some(tag("es")),
        source: SourceLanguagePolicy::Explicit {
            language: tag("en"),
        },
        partials: PartialPolicy::Off,
        ..TranslationConfig::default()
    };
    c.privacy.allow_remote = true;
    c
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

fn prefer(v: &[&str]) -> RoutePolicy {
    RoutePolicy {
        prefer: ids(v),
        ..RoutePolicy::default()
    }
}

fn retry(max_attempts: u32, initial_ms: u64) -> Option<RetryPolicy> {
    Some(RetryPolicy {
        max_attempts,
        max_elapsed_ms: 60_000,
        backoff: Backoff {
            initial_ms,
            max_ms: initial_ms,
            multiplier: 1,
        },
    })
}

fn circuit(failure_threshold: u32) -> Option<CircuitPolicy> {
    Some(CircuitPolicy {
        failure_threshold,
        cooldown_ms: 1_000,
        half_open_probes: 1,
    })
}

async fn lab_with(
    config: EngineConfig,
    asr: Vec<Asr>,
    mt: Vec<Mt>,
    customize: impl FnOnce(EngineBuilder) -> EngineBuilder,
) -> AudioHarness {
    let h = audio_harness_custom(config, FakeDriver::Manual, move |mut b| {
        for a in asr {
            b = b.asr_adapter(a);
        }
        for a in mt {
            b = b.translation_adapter(a);
        }
        customize(b)
    })
    .await;
    h.grant_capture().await;
    h
}

async fn lab(asr: Vec<Asr>, mt: Vec<Mt>) -> AudioHarness {
    lab_with(audio_config(), asr, mt, |b| b).await
}

async fn set(h: &AudioHarness, p: RoutePolicy) {
    h.engine
        .set_route_policy(Some(h.session.id), Some(p))
        .await
        .unwrap();
}

async fn consent(h: &AudioHarness, granted: bool) {
    let state = if granted {
        ConsentState::Granted { at: h.now() }
    } else {
        ConsentState::Denied
    };
    h.engine
        .update_consent(h.session.id, ConsentPurpose::RemoteProcessing, state)
        .await
        .unwrap();
}

async fn open(h: &AudioHarness) -> (CaptureReader, AudioStreamId) {
    let reader = h
        .engine
        .open_capture(h.session.id, capture())
        .await
        .unwrap();
    let id = reader.info().id;
    h.engine.start_audio(id).await.unwrap();
    (reader, id)
}

async fn feed(h: &AudioHarness, readers: &mut [&mut CaptureReader], blocks: usize) {
    for _ in 0..blocks {
        h.fake.tick(160);
        for r in readers.iter_mut() {
            let _ = recv_block(r).await;
        }
    }
}

async fn status(h: &AudioHarness) -> RouteStatus {
    h.engine.route_status(h.session.id).await.unwrap()
}

/// Record every event that has been published so far.
async fn drain(h: &mut AudioHarness) {
    loop {
        let n = h.events.events().len();
        h.events.wait_for(Duration::ZERO, |_| false).await;
        if h.events.events().len() == n {
            return;
        }
    }
}

fn payloads(h: &AudioHarness) -> impl Iterator<Item = &EventPayload> {
    h.events.events().iter().map(|e| &e.payload)
}

fn routes(h: &AudioHarness) -> Vec<RouteEvent> {
    payloads(h)
        .filter_map(|p| match p {
            EventPayload::Route(r) => Some(r.clone()),
            _ => None,
        })
        .collect()
}

fn kinds(h: &AudioHarness) -> Vec<&'static str> {
    routes(h).iter().map(RouteEvent::kind).collect()
}

fn decisions(h: &AudioHarness) -> Vec<RouteDecision> {
    routes(h)
        .into_iter()
        .filter_map(|r| match r {
            RouteEvent::Decided(d) => Some(*d),
            _ => None,
        })
        .collect()
}

async fn wait(h: &mut AudioHarness, what: &str, pred: impl Fn(&EventPayload) -> bool) {
    if payloads(h).any(&pred) {
        return;
    }
    let found = h.events.wait_for(WAIT, |e| pred(&e.payload)).await;
    assert!(found.is_some(), "expected {what}; routes: {:?}", kinds(h));
}

async fn wait_outcome(h: &mut AudioHarness) -> ExecutionOutcome {
    wait(h, "an outcome", |p| {
        matches!(p, EventPayload::Route(RouteEvent::Outcome(_)))
    })
    .await;
    routes(h)
        .into_iter()
        .find_map(|r| match r {
            RouteEvent::Outcome(o) => Some(*o),
            _ => None,
        })
        .unwrap()
}

/// `n` translations or explicit failures to translate a final.
async fn wait_answers(h: &mut AudioHarness, n: usize) {
    let is_answer = |p: &EventPayload| {
        matches!(
            p,
            EventPayload::Translation(
                TranslationEvent::Result(_) | TranslationEvent::Unavailable { .. }
            )
        )
    };
    while payloads(h).filter(|p| is_answer(p)).count() < n {
        let e = h.events.wait_for(WAIT, |e| is_answer(&e.payload)).await;
        assert!(e.is_some(), "expected {n} answers");
    }
}

/// Wait until housekeeping has run after everything done so far: it samples
/// telemetry, and only a later sample can carry the advanced time. Needs a
/// policy in force somewhere.
async fn housekeeping(h: &AudioHarness) {
    use communication_engine::contracts::time::Clock;
    for _ in 0..2 {
        h.clock.advance(Duration::from_nanos(1));
        let due = h.clock.monotonic();
        tokio::time::timeout(WAIT, async {
            while status(h).await.governor.is_none_or(|g| g.sampled_at < due) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("housekeeping runs");
    }
}

/// The recognizer that `Started` most recently.
fn started_recognizers(h: &AudioHarness) -> Vec<String> {
    payloads(h)
        .filter_map(|p| match p {
            EventPayload::Speech(SpeechEvent::Started { recognizer, .. }) => {
                Some(recognizer.adapter.clone())
            }
            _ => None,
        })
        .collect()
}

fn translators(h: &AudioHarness) -> Vec<String> {
    payloads(h)
        .filter_map(|p| match p {
            EventPayload::Translation(TranslationEvent::Result(r)) => {
                Some(r.provenance.adapter.clone())
            }
            _ => None,
        })
        .collect()
}

fn reasons(d: &RouteDecision, adapter: &str) -> Vec<ReasonCode> {
    d.candidates
        .iter()
        .find(|c| c.adapter == adapter)
        .unwrap_or_else(|| panic!("no candidate {adapter} in {d:?}"))
        .reasons
        .clone()
}

// ------------------------------------------------------------ compatibility

/// Drop what depends on wall-clock measurement.
fn normalize(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(m) => {
            m.retain(|k, _| {
                !(k.ends_with("_ms")
                    || matches!(k.as_str(), "timing" | "counters" | "queue_depth" | "at"))
            });
            m.values_mut().for_each(normalize);
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(normalize),
        _ => {}
    }
}

/// One scripted session; its events per topic (each topic has one producer,
/// so its order is fixed), without measured times.
async fn compat_session(h: &mut AudioHarness) -> BTreeMap<String, Vec<String>> {
    let (mut reader, id) = open(h).await;
    let mut cfg = en_es();
    cfg.fallback = ids(&["mt.c"]);
    let mt = h.engine.start_translation(id, Some(cfg)).await.unwrap();
    assert_eq!(mt.capabilities.adapter, "mt.a", "first registered");
    assert_eq!(mt.fallback, ids(&["mt.c"]), "only the listed fallback");
    let asr = h
        .engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    assert_eq!(
        asr.capabilities.recognizer.adapter, "asr.a",
        "first registered"
    );
    feed(h, &mut [&mut reader], 100).await;
    wait_answers(h, 2).await;
    h.engine.stop_recognition(id).await.unwrap();
    wait(h, "the translation's end", |p| {
        matches!(
            p,
            EventPayload::Translation(TranslationEvent::Stopped { .. })
        )
    })
    .await;
    let mut topics: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in payloads(h) {
        let mut v = serde_json::to_value(p).unwrap();
        normalize(&mut v);
        topics
            .entry(format!("{:?}", p.topic()))
            .or_default()
            .push(serde_json::to_string(&v).unwrap());
    }
    topics
}

#[tokio::test]
async fn without_a_policy_selection_and_events_are_as_before() {
    let adapters = || {
        (
            vec![Asr::new("asr.a"), Asr::new("asr.b")],
            vec![Mt::new("mt.a"), Mt::new("mt.b"), Mt::new("mt.c")],
        )
    };
    let (asr, mt) = adapters();
    let mut never = lab(asr, mt).await;
    // Ids are numbered; as many commands here as below keep them equal.
    for _ in 0..4 {
        never.engine.capability_descriptors().await.unwrap();
    }
    let untouched = compat_session(&mut never).await;
    if let Ok(path) = std::env::var("ROUTE_COMPAT_OUT") {
        std::fs::write(path, format!("{untouched:#?}")).unwrap();
    }
    let status_never = status(&never).await;
    assert_eq!(status_never.policy, None);
    assert_eq!(status_never.governor, None, "nothing is sampled");
    assert!(status_never.recent_decisions.is_empty());

    // Set and cleared again: the same as never set.
    let (asr, mt) = adapters();
    let mut cleared = lab(asr, mt).await;
    set(&cleared, prefer(&["asr.b", "mt.b"])).await;
    cleared
        .engine
        .set_route_policy(None, Some(prefer(&["mt.c"])))
        .await
        .unwrap();
    for session in [Some(cleared.session.id), None] {
        cleared
            .engine
            .set_route_policy(session, None)
            .await
            .unwrap();
    }
    let again = compat_session(&mut cleared).await;
    assert_eq!(status(&cleared).await.governor, None, "sampling stopped");
    assert!(!untouched.contains_key("Route"));
    assert_eq!(untouched, again);
}

// ----------------------------------------------------------- policy and route

#[tokio::test]
async fn preference_decides_and_every_candidate_says_why() {
    let mut h = lab(
        vec![Asr::new("asr.a"), Asr::new("asr.b")],
        vec![Mt::new("mt.a"), Mt::new("mt.b"), Mt::new("mt.c")],
    )
    .await;
    set(&h, prefer(&["mt.c", "asr.b", "mt.b"])).await;
    let (mut reader, id) = open(&h).await;
    let mt = h.engine.start_translation(id, Some(en_es())).await.unwrap();
    assert_eq!(mt.capabilities.adapter, "mt.c");
    assert_eq!(mt.fallback, ids(&["mt.b", "mt.a"]));
    let asr = h
        .engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    assert_eq!(asr.capabilities.recognizer.adapter, "asr.b");
    feed(&h, &mut [&mut reader], 60).await;
    wait_answers(&mut h, 1).await;
    assert_eq!(translators(&h)[0], "mt.c");

    let d = decisions(&h);
    assert_eq!(d.len(), 2);
    assert_eq!(d[0].domain, RouteDomain::Translation);
    assert_eq!(d[0].fallback_chain, ids(&["mt.b", "mt.a"]));
    assert_eq!(reasons(&d[0], "mt.c"), [ReasonCode::Preferred]);
    assert_eq!(reasons(&d[0], "mt.a"), [ReasonCode::RegistrationOrder]);
    assert_eq!((d[1].domain, d[1].stream), (RouteDomain::Recognition, id));
    assert_eq!(d[1].selected.as_deref(), Some("asr.b"));
    assert_ne!(d[0].id, d[1].id);
    for e in h.events.events() {
        if matches!(e.payload, EventPayload::Route(_)) {
            assert_eq!(e.privacy, DataClass::Operational);
            assert_eq!(e.session_id, Some(h.session.id));
        }
    }
    let s = status(&h).await;
    assert_eq!(s.recent_decisions, d);
    assert_eq!(s.counters.decided, 2);
    assert_eq!(
        s.policy_fingerprint.as_deref(),
        Some(d[0].policy_fingerprint.as_str())
    );
}

#[tokio::test]
async fn privacy_outranks_preference_and_an_explicit_choice() {
    let remote = Mt::new("mt.remote").at(Locality::Remote);
    let h = lab(vec![], vec![remote.clone(), Mt::new("mt.local")]).await;
    consent(&h, true).await;
    for (locality, sensitivity, reason) in [
        (
            LocalityPolicy::NoRemote,
            DataSensitivity::Ordinary,
            ReasonCode::Locality,
        ),
        (
            LocalityPolicy::Any,
            DataSensitivity::Sensitive,
            ReasonCode::Sensitivity,
        ),
    ] {
        set(
            &h,
            RoutePolicy {
                locality,
                sensitivity,
                ..prefer(&["mt.remote"])
            },
        )
        .await;
        let (_reader, id) = open(&h).await;
        let mt = h.engine.start_translation(id, Some(en_es())).await.unwrap();
        assert_eq!(mt.capabilities.adapter, "mt.local");
        assert!(mt.fallback.is_empty(), "nor is it a fallback");
        let d = status(&h).await.recent_decisions.pop().unwrap();
        assert_eq!(reasons(&d, "mt.remote"), [reason]);

        let (_reader, id) = open(&h).await;
        let mut explicit = en_es();
        explicit.adapter = Some("mt.remote".into());
        let e = h
            .engine
            .start_translation(id, Some(explicit))
            .await
            .unwrap_err();
        assert_eq!(e.code(), "route.no_eligible_route");
        assert_eq!(e.category(), ErrorCategory::CapabilityResolution);
        assert!(format!("{e:?}").contains(reason.as_str()), "{e:?}");
        assert_eq!(
            h.engine.translation_status(id).await.unwrap_err().code(),
            "translation.not_found",
            "nothing was started"
        );
    }
    assert_eq!(remote.calls(), 0);
}

#[tokio::test]
async fn an_allowed_explicit_choice_wins_over_preference() {
    let h = lab(
        vec![Asr::new("asr.a"), Asr::new("asr.b")],
        vec![Mt::new("mt.a"), Mt::new("mt.b"), Mt::new("mt.c")],
    )
    .await;
    set(&h, prefer(&["mt.a", "asr.a"])).await;
    let (_reader, id) = open(&h).await;
    let mut mt = en_es();
    mt.adapter = Some("mt.c".into());
    let st = h.engine.start_translation(id, Some(mt)).await.unwrap();
    assert_eq!(st.capabilities.adapter, "mt.c");
    assert!(st.fallback.is_empty(), "no fallback was named");
    let mut asr = continuous();
    asr.adapter = Some("asr.b".into());
    let st = h.engine.start_recognition(id, Some(asr)).await.unwrap();
    assert_eq!(st.capabilities.recognizer.adapter, "asr.b");
    let d = status(&h).await.recent_decisions;
    assert_eq!(reasons(&d[0], "mt.c"), [ReasonCode::Explicit]);
    assert_eq!(d[1].candidates.len(), 1);
    // An id that is not registered keeps its own error.
    let (_reader, id) = open(&h).await;
    let mut asr = continuous();
    asr.adapter = Some("asr.unknown".into());
    let e = h.engine.start_recognition(id, Some(asr)).await.unwrap_err();
    assert_eq!(e.code(), "speech.no_recognizer");
    let mut mt = en_es();
    mt.fallback = ids(&["mt.unknown"]);
    let e = h.engine.start_translation(id, Some(mt)).await.unwrap_err();
    assert_eq!(e.code(), "translation.no_adapter");
}

#[tokio::test]
async fn a_remote_adapter_needs_consent_at_each_decision() {
    let h = lab(
        vec![],
        vec![
            Mt::new("mt.remote").at(Locality::Remote),
            Mt::new("mt.local"),
        ],
    )
    .await;
    set(&h, prefer(&["mt.remote"])).await;
    let mut chosen = Vec::new();
    for granted in [None, Some(true), Some(false)] {
        if let Some(g) = granted {
            consent(&h, g).await;
        }
        let (_reader, id) = open(&h).await;
        let st = h.engine.start_translation(id, Some(en_es())).await.unwrap();
        chosen.push(st.capabilities.adapter);
        h.engine.stop_translation(id).await.unwrap();
    }
    assert_eq!(chosen, ids(&["mt.local", "mt.remote", "mt.local"]));
    let d = status(&h).await.recent_decisions;
    assert_eq!(reasons(&d[0], "mt.remote"), [ReasonCode::NoConsent]);
    assert_eq!(reasons(&d[2], "mt.remote"), [ReasonCode::NoConsent]);
}

#[tokio::test]
async fn a_recognizer_without_a_declared_locality_fails_closed() {
    let mut h = lab(vec![Asr::new("asr.a")], vec![]).await;
    set(
        &h,
        RoutePolicy {
            locality: LocalityPolicy::NoRemote,
            ..RoutePolicy::default()
        },
    )
    .await;
    let (_reader, id) = open(&h).await;
    let e = h
        .engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap_err();
    assert_eq!(e.code(), "route.no_eligible_route");
    drain(&mut h).await;
    assert_eq!(kinds(&h), ["decided", "rejected"]);
    assert!(matches!(
        &routes(&h)[1],
        RouteEvent::Rejected { domain: RouteDomain::Recognition, stream, reasons }
            if *stream == id && reasons == &[ReasonCode::Locality]
    ));
    assert_eq!(decisions(&h)[0].selected, None);
    assert_eq!(status(&h).await.counters.rejected, 1);
}

#[tokio::test]
async fn a_session_policy_tightens_the_host_default_and_ends_with_the_session() {
    let h = lab(
        vec![],
        vec![Mt::new("mt.a"), Mt::new("mt.b"), Mt::new("mt.c")],
    )
    .await;
    let host = RoutePolicy {
        denied: ids(&["mt.a"]),
        ..RoutePolicy::default()
    };
    let in_force = h.engine.set_route_policy(None, Some(host.clone())).await;
    assert_eq!(in_force.unwrap(), Some(host.clone()));
    let session = RoutePolicy {
        permitted: Some(ids(&["mt.a", "mt.c"])),
        ..RoutePolicy::default()
    };
    let merged = h
        .engine
        .set_route_policy(Some(h.session.id), Some(session))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(merged.denied, ids(&["mt.a"]));
    let (_reader, id) = open(&h).await;
    let st = h.engine.start_translation(id, Some(en_es())).await.unwrap();
    assert_eq!(st.capabilities.adapter, "mt.c");

    // Another session only has the default.
    let other = h
        .engine
        .create_session(SessionConfig::default())
        .await
        .unwrap();
    let s = h.engine.route_status(other.id).await.unwrap();
    assert_eq!(s.policy, Some(host));
    assert!(s.recent_decisions.is_empty());

    h.engine.close_session(h.session.id).await.unwrap();
    for e in [
        h.engine.route_status(h.session.id).await.map(|_| ()),
        h.engine
            .set_route_policy(Some(h.session.id), None)
            .await
            .map(|_| ()),
    ] {
        assert_eq!(e.unwrap_err().code(), "session.not_found");
    }
}

#[tokio::test]
async fn an_invalid_policy_changes_nothing() {
    let h = lab(vec![], vec![Mt::new("mt.a")]).await;
    set(&h, prefer(&["mt.a"])).await;
    let e = h
        .engine
        .set_route_policy(
            Some(h.session.id),
            Some(RoutePolicy {
                budget: Budget {
                    max_attempts: Some(0),
                    ..Budget::default()
                },
                ..RoutePolicy::default()
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code(), "route.invalid_policy");
    assert_eq!(status(&h).await.policy, Some(prefer(&["mt.a"])));
}

#[tokio::test]
async fn descriptors_come_from_the_registered_adapters() {
    let h = lab(
        vec![
            Asr::new("asr.a"),
            Asr::new("asr.b").caps(|c| {
                c.languages = LanguageSupport::Fixed(vec![tag("en")]);
                c.max_concurrent_streams = Some(1);
            }),
        ],
        vec![Mt::new("mt.a").at(Locality::LocalService)],
    )
    .await;
    let d = h.engine.capability_descriptors().await.unwrap();
    let find = |id: &str| d.iter().find(|d| d.adapter == id).unwrap();
    assert_eq!(find("asr.a").registration_index, 0);
    let b = find("asr.b");
    assert_eq!((b.registration_index, b.locality), (1, None));
    assert_eq!(b.limits.max_concurrent_streams, Some(1));
    assert_eq!(find("mt.a").locality, Some(Locality::LocalService));
    assert!(
        d.iter().any(|d| d.domain == RouteDomain::Semantic),
        "the built-in semantic adapter is listed"
    );
    assert_eq!(status(&h).await.descriptors, d);
}

#[tokio::test]
async fn capability_mismatches_are_not_failures() {
    let h = lab(
        vec![
            Asr::new("asr.fr").caps(|c| c.languages = LanguageSupport::Fixed(vec![tag("fr")])),
            Asr::new("asr.en").caps(|c| c.languages = LanguageSupport::Fixed(vec![tag("en")])),
        ],
        vec![],
    )
    .await;
    set(
        &h,
        RoutePolicy {
            circuit: circuit(1),
            ..RoutePolicy::default()
        },
    )
    .await;
    let (_reader, id) = open(&h).await;
    let cfg = RecognitionConfig {
        language: LanguageHint::Fixed(tag("en")),
        ..continuous()
    };
    let st = h.engine.start_recognition(id, Some(cfg)).await.unwrap();
    assert_eq!(st.capabilities.recognizer.adapter, "asr.en");
    let s = status(&h).await;
    assert_eq!(
        reasons(&s.recent_decisions[0], "asr.fr"),
        [ReasonCode::CapabilityMismatch]
    );
    assert!(s.circuits.is_empty());
}

// ------------------------------------------------------------------ circuits

/// A translator that is too slow while `slow` is set.
fn sometimes_slow(id: &str, slow: &Arc<AtomicBool>) -> Mt {
    let slow = slow.clone();
    Mt::new(id).answering(move |r| {
        if slow.load(SeqCst) {
            // Longer than the request deadline below.
            std::thread::sleep(Duration::from_millis(60));
        }
        Ok(translated(r.text))
    })
}

fn quick_deadline() -> TranslationConfig {
    let mut c = en_es();
    c.budget.deadline_ms = 30;
    c
}

#[tokio::test]
async fn timeouts_open_a_circuit_and_a_probe_closes_it_again() {
    let slow = Arc::new(AtomicBool::new(true));
    let mut h = lab(
        vec![Asr::new("asr.a")],
        vec![sometimes_slow("mt.slow", &slow), Mt::new("mt.b")],
    )
    .await;
    let policy = RoutePolicy {
        prefer: ids(&["mt.slow"]),
        circuit: circuit(2),
        ..RoutePolicy::default()
    };
    set(&h, policy).await;
    let (mut reader, id) = open(&h).await;
    let start = || h.engine.start_translation(id, Some(quick_deadline()));
    assert_eq!(start().await.unwrap().capabilities.adapter, "mt.slow");
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    feed(&h, &mut [&mut reader], 60).await;
    wait_answers(&mut h, 1).await;
    let c = status(&h).await.circuits;
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].circuit, CircuitState::Closed { failures: 1 });
    feed(&h, &mut [&mut reader], 40).await;
    wait(&mut h, "an open circuit", |p| {
        matches!(p, EventPayload::Route(RouteEvent::CircuitChanged(t))
            if t.adapter == "mt.slow"
                && matches!(t.to, CircuitState::Open { class: FailureClass::Timeout, .. }))
    })
    .await;

    // New decisions leave it out; the running worker was not touched.
    assert!(h.engine.translation_status(id).await.unwrap().running);
    h.engine.stop_translation(id).await.unwrap();
    let start =
        async |h: &AudioHarness| h.engine.start_translation(id, Some(quick_deadline())).await;
    let st = start(&h).await.unwrap();
    assert_eq!(st.capabilities.adapter, "mt.b");
    assert!(st.fallback.is_empty());
    let d = status(&h).await.recent_decisions.pop().unwrap();
    assert_eq!(reasons(&d, "mt.slow"), [ReasonCode::CircuitOpen]);
    h.engine.stop_translation(id).await.unwrap();

    // After the cooldown one probe may run; it still fails: open again.
    h.clock.advance(Duration::from_millis(1_000));
    assert_eq!(start(&h).await.unwrap().capabilities.adapter, "mt.slow");
    assert_eq!(
        status(&h).await.circuits[0].circuit,
        CircuitState::HalfOpen { probes_left: 0 }
    );
    let before = payloads(&h).count();
    feed(&h, &mut [&mut reader], 100).await;
    let reopened = |p: &EventPayload| {
        matches!(p, EventPayload::Route(RouteEvent::CircuitChanged(t))
            if matches!(t.from, CircuitState::HalfOpen { .. })
                && matches!(t.to, CircuitState::Open { .. }))
    };
    wait(&mut h, "a circuit open again", reopened).await;
    assert!(payloads(&h).skip(before).any(reopened));
    h.engine.stop_translation(id).await.unwrap();

    // It recovers.
    slow.store(false, SeqCst);
    h.clock.advance(Duration::from_millis(1_000));
    assert_eq!(start(&h).await.unwrap().capabilities.adapter, "mt.slow");
    feed(&h, &mut [&mut reader], 100).await;
    wait(&mut h, "a recovery", |p| {
        matches!(p, EventPayload::Route(RouteEvent::Recovered { adapter, domain })
            if adapter == "mt.slow" && *domain == RouteDomain::Translation)
    })
    .await;
    let s = status(&h).await;
    assert_eq!(s.circuits[0].circuit, CircuitState::Closed { failures: 0 });
    assert_eq!((s.counters.circuits_opened, s.counters.recovered), (2, 1));
}

#[tokio::test]
async fn a_half_open_circuit_serves_one_probe_at_a_time_and_circuits_are_shared() {
    let healthy = Arc::new(AtomicBool::new(false));
    let flag = healthy.clone();
    let flaky = Asr::new("asr.flaky").on_load(Arc::new(move || {
        if flag.load(SeqCst) {
            Ok(())
        } else {
            Err(scripted_error("speech.scripted_load"))
        }
    }));
    let mut h = lab(vec![flaky, Asr::new("asr.b")], vec![]).await;
    // The host default reaches every session.
    h.engine
        .set_route_policy(
            None,
            Some(RoutePolicy {
                circuit: circuit(1),
                ..RoutePolicy::default()
            }),
        )
        .await
        .unwrap();
    let (_r1, first) = open(&h).await;
    h.engine
        .start_recognition(first, Some(continuous()))
        .await
        .unwrap();
    let o = wait_outcome(&mut h).await;
    assert_eq!(
        o.outcome,
        ExecutionResult::Failure {
            class: FailureClass::Unavailable
        }
    );
    // Another session sees the open circuit too.
    let other = h
        .engine
        .create_session(SessionConfig::default())
        .await
        .unwrap();
    h.engine
        .update_consent(
            other.id,
            ConsentPurpose::Capture,
            ConsentState::Granted { at: h.now() },
        )
        .await
        .unwrap();
    let r2 = h.engine.open_capture(other.id, capture()).await.unwrap();
    let second = r2.info().id;
    let start = |id| h.engine.start_recognition(id, Some(continuous()));
    assert_eq!(
        start(second).await.unwrap().capabilities.recognizer.adapter,
        "asr.b",
        "engine-wide"
    );
    h.engine.stop_recognition(second).await.unwrap();

    healthy.store(true, SeqCst);
    h.clock.advance(Duration::from_millis(1_000));
    assert_eq!(
        start(first).await.unwrap().capabilities.recognizer.adapter,
        "asr.flaky"
    );
    assert_eq!(
        start(second).await.unwrap().capabilities.recognizer.adapter,
        "asr.b",
        "the only probe is in use"
    );
    // A probe that ends without a verdict gives its place back.
    h.engine.stop_recognition(first).await.unwrap();
    assert_eq!(
        start(first).await.unwrap().capabilities.recognizer.adapter,
        "asr.flaky"
    );
}

// ------------------------------------------------------------------ fallback

fn failed_then_used(from: &str, to: &str, class: FailureClass) -> impl Fn(&RouteEvent) -> bool {
    move |r| {
        matches!(r, RouteEvent::FallbackUsed { from: f, to: t, reason, .. }
            if f == from && t == to && *reason == class)
    }
}

#[tokio::test]
async fn a_recognizer_that_does_not_load_is_replaced_before_anything_was_published() {
    let mut h = lab(
        vec![
            Asr::new("asr.broken").on_load(fails("speech.scripted_load")),
            Asr::new("asr.b"),
        ],
        vec![Mt::new("mt.a")],
    )
    .await;
    set(
        &h,
        RoutePolicy {
            retry: retry(3, 0),
            ..RoutePolicy::default()
        },
    )
    .await;
    let (mut reader, id) = open(&h).await;
    h.engine.start_translation(id, Some(en_es())).await.unwrap();
    let st = h
        .engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    assert_eq!(st.capabilities.recognizer.adapter, "asr.broken");
    wait(&mut h, "the fallback", |p| {
        matches!(p, EventPayload::Route(r)
            if failed_then_used("asr.broken", "asr.b", FailureClass::Unavailable)(r))
    })
    .await;
    feed(&h, &mut [&mut reader], 60).await;
    // The translation worker was not told that its source ended.
    wait_answers(&mut h, 1).await;
    assert_eq!(translators(&h), ids(&["mt.a"]));
    // The failure stayed visible.
    assert!(payloads(&h).any(|p| matches!(
        p,
        EventPayload::Speech(SpeechEvent::Stopped {
            reason: RecognitionEndReason::LoadFailed,
            ..
        })
    )));
    assert_eq!(started_recognizers(&h), ids(&["asr.broken", "asr.b"]));

    h.engine.stop_recognition(id).await.unwrap();
    wait(&mut h, "the translation's end", |p| {
        matches!(
            p,
            EventPayload::Translation(TranslationEvent::Stopped {
                reason: TranslationEndReason::SourceEnded,
                ..
            })
        )
    })
    .await;
    drain(&mut h).await;
    let d: Vec<RouteDecision> = decisions(&h)
        .into_iter()
        .filter(|d| d.domain == RouteDomain::Recognition)
        .collect();
    assert_eq!(d.len(), 2);
    assert_eq!((d[0].id, d[0].revision), (d[1].id, 0));
    assert_eq!(d[1].revision, 1);
    assert_eq!(d[1].candidates.len(), 1, "each route is tried once");
    let o = routes(&h)
        .into_iter()
        .find_map(|r| match r {
            RouteEvent::Outcome(o) if o.domain == RouteDomain::Recognition => Some(*o),
            _ => None,
        })
        .unwrap();
    assert_eq!(o.outcome, ExecutionResult::Success);
    assert_eq!((o.id, o.attempts), (d[0].id, 2));
    assert_eq!(o.route_history, ids(&["asr.broken", "asr.b"]));
    assert!(o.first_output_ms.is_some());
    let c = status(&h).await.counters;
    assert_eq!((c.fallbacks, c.succeeded, c.failed), (1, 2, 0));
}

#[tokio::test]
async fn without_a_retry_policy_a_failure_is_final() {
    let mut h = lab(
        vec![
            Asr::new("asr.broken").on_load(fails("speech.scripted_load")),
            Asr::new("asr.b"),
        ],
        vec![Mt::new("mt.a")],
    )
    .await;
    set(&h, prefer(&["asr.broken"])).await;
    let (_reader, id) = open(&h).await;
    h.engine.start_translation(id, Some(en_es())).await.unwrap();
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    // As before: the end of the source ends the translation.
    wait(&mut h, "the translation's end", |p| {
        matches!(
            p,
            EventPayload::Translation(TranslationEvent::Stopped {
                reason: TranslationEndReason::SourceEnded,
                ..
            })
        )
    })
    .await;
    housekeeping(&h).await;
    drain(&mut h).await;
    assert_eq!(started_recognizers(&h), ids(&["asr.broken"]));
    let s = status(&h).await;
    assert_eq!((s.counters.failed, s.counters.fallbacks), (1, 0));
}

#[tokio::test]
async fn a_recognizer_that_cannot_be_created_is_skipped_within_the_start() {
    let mut h = lab(
        vec![
            Asr::new("asr.x").on_create(fails("speech.scripted_create")),
            Asr::new("asr.y").on_create(fails("speech.scripted_create")),
            Asr::new("asr.z"),
        ],
        vec![],
    )
    .await;
    let policy = |max_attempts, initial_ms| RoutePolicy {
        retry: retry(max_attempts, initial_ms),
        ..RoutePolicy::default()
    };
    set(&h, policy(3, 0)).await;
    let (_reader, id) = open(&h).await;
    let start = || h.engine.start_recognition(id, Some(continuous()));
    assert_eq!(
        start().await.unwrap().capabilities.recognizer.adapter,
        "asr.z"
    );
    h.engine.stop_recognition(id).await.unwrap();
    // The provider's own error is returned when no attempt is left, or when
    // the next one would have to wait.
    for p in [policy(2, 0), policy(3, 5)] {
        set(&h, p).await;
        assert_eq!(start().await.unwrap_err().code(), "speech.scripted_create");
    }
    drain(&mut h).await;
    let outcomes: Vec<(u32, ExecutionResult)> = routes(&h)
        .into_iter()
        .filter_map(|r| match r {
            RouteEvent::Outcome(o) => Some((o.attempts, o.outcome)),
            _ => None,
        })
        .collect();
    let failure = ExecutionResult::Failure {
        class: FailureClass::Unavailable,
    };
    assert_eq!(
        outcomes,
        [(3, ExecutionResult::Cancelled), (2, failure), (1, failure)]
    );
}

#[tokio::test]
async fn a_translator_that_does_not_load_is_replaced() {
    let broken = Mt::new("mt.broken").on_load(fails("translation.scripted_load"));
    let mut h = lab(vec![Asr::new("asr.a")], vec![broken, Mt::new("mt.b")]).await;
    set(
        &h,
        RoutePolicy {
            retry: retry(2, 0),
            circuit: circuit(1),
            ..RoutePolicy::default()
        },
    )
    .await;
    let (mut reader, id) = open(&h).await;
    h.engine.start_translation(id, Some(en_es())).await.unwrap();
    wait(&mut h, "the fallback", |p| {
        matches!(p, EventPayload::Route(r)
            if failed_then_used("mt.broken", "mt.b", FailureClass::Unavailable)(r))
    })
    .await;
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    feed(&h, &mut [&mut reader], 60).await;
    wait_answers(&mut h, 1).await;
    assert_eq!(translators(&h), ids(&["mt.b"]));
    let circuits = status(&h).await.circuits;
    assert!(circuits.iter().any(|c| c.adapter == "mt.broken"
        && matches!(
            c.circuit,
            CircuitState::Open {
                class: FailureClass::Unavailable,
                ..
            }
        )));
}

#[tokio::test]
async fn a_broken_fallback_never_takes_the_selected_translator_down() {
    let mut h = lab(
        vec![Asr::new("asr.a")],
        vec![
            Mt::new("mt.a"),
            Mt::new("mt.unloadable").on_load(fails("translation.scripted_load")),
            Mt::new("mt.uncreatable").on_create(fails("translation.scripted_create")),
        ],
    )
    .await;
    set(
        &h,
        RoutePolicy {
            circuit: circuit(1),
            ..RoutePolicy::default()
        },
    )
    .await;
    let (mut reader, id) = open(&h).await;
    h.engine.start_translation(id, Some(en_es())).await.unwrap();
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    feed(&h, &mut [&mut reader], 60).await;
    wait_answers(&mut h, 1).await;
    assert_eq!(translators(&h), ids(&["mt.a"]));
    // Their failures count, against them alone.
    let mut open: Vec<String> = status(&h)
        .await
        .circuits
        .into_iter()
        .filter(|c| matches!(c.circuit, CircuitState::Open { .. }))
        .map(|c| c.adapter)
        .collect();
    open.sort();
    assert_eq!(open, ids(&["mt.uncreatable", "mt.unloadable"]));
}

#[tokio::test]
async fn nothing_is_replaced_after_it_published() {
    let mut h = lab(
        vec![Asr::new("asr.a")],
        vec![
            Mt::new("mt.a").answering(|r| {
                assert!(!r.text.contains("split"), "scripted panic");
                Ok(translated(r.text))
            }),
            Mt::new("mt.b"),
        ],
    )
    .await;
    set(
        &h,
        RoutePolicy {
            retry: retry(5, 0),
            ..RoutePolicy::default()
        },
    )
    .await;
    let (mut reader, id) = open(&h).await;
    h.engine.start_translation(id, Some(en_es())).await.unwrap();
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    feed(&h, &mut [&mut reader], 100).await;
    let o = wait_outcome(&mut h).await;
    assert_eq!(o.domain, RouteDomain::Translation);
    assert_eq!(
        o.outcome,
        ExecutionResult::Partial {
            reason: PartialReason::FailedAfterOutput,
            class: Some(FailureClass::AdapterError)
        }
    );
    housekeeping(&h).await;
    drain(&mut h).await;
    assert!(!kinds(&h).contains(&"fallback_used"));
    assert_eq!(o.route_history, ids(&["mt.a"]));
}

#[tokio::test]
async fn a_load_that_takes_too_long_is_replaced() {
    let (step, gate) = gate("speech.scripted_load");
    let mut h = lab(
        vec![Asr::new("asr.hangs").on_load(step), Asr::new("asr.b")],
        vec![],
    )
    .await;
    set(
        &h,
        RoutePolicy {
            retry: retry(2, 0),
            ..RoutePolicy::default()
        },
    )
    .await;
    let (_reader, id) = open(&h).await;
    let mut cfg = continuous();
    cfg.budget.load_timeout_ms = 100;
    h.engine.start_recognition(id, Some(cfg)).await.unwrap();
    wait(&mut h, "the fallback", |p| {
        matches!(p, EventPayload::Route(r)
            if failed_then_used("asr.hangs", "asr.b", FailureClass::LoadTimeout)(r))
    })
    .await;
    let st = h.engine.recognition_status(id).await.unwrap();
    assert_eq!(
        (st.capabilities.recognizer.adapter.as_str(), st.running),
        ("asr.b", true)
    );
    drop(gate);
}

// ------------------------------------------------- cancellation and deadline

fn policy_waiting(ms: u64) -> RoutePolicy {
    RoutePolicy {
        retry: retry(5, ms),
        ..RoutePolicy::default()
    }
}

/// The host stops the recognition while the model loads; the load then
/// fails. The failure reaches the core only after the stop, because it is
/// released from inside the stop command.
#[tokio::test]
async fn a_failure_after_a_stop_never_falls_back() {
    let (step, mut gate) = gate("speech.scripted_load");
    let release = gate.release.clone();
    let sink = Arc::new(CommandHook {
        command: "stop_recognition",
        hook: Mutex::new(Some(Box::new(move || release.send(false).unwrap()))),
    });
    let mut h = lab_with(
        audio_config(),
        vec![Asr::new("asr.gated").on_load(step), Asr::new("asr.b")],
        vec![],
        |b| b.observability(sink),
    )
    .await;
    set(&h, policy_waiting(0)).await;
    let (_reader, id) = open(&h).await;
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    gate.entered().await;
    let st = h.engine.stop_recognition(id).await.unwrap();
    assert!(!st.running);
    housekeeping(&h).await;
    drain(&mut h).await;
    assert_eq!(started_recognizers(&h), ids(&["asr.gated"]));
    let o = wait_outcome(&mut h).await;
    assert_eq!((o.outcome, o.attempts), (ExecutionResult::Cancelled, 1));
    assert_eq!(kinds(&h), ["decided", "outcome"]);
}

/// Every way to end the work while a fallback waits for its backoff.
#[tokio::test]
async fn a_waiting_fallback_never_outlives_what_it_was_for() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum End {
        StopRecognition,
        StopAudio,
        CloseAudio,
        CloseSession,
        ClearPolicy,
        DenyTheRest,
        FewerAttempts,
        NewStart,
    }
    for end in [
        End::StopRecognition,
        End::StopAudio,
        End::CloseAudio,
        End::CloseSession,
        End::ClearPolicy,
        End::DenyTheRest,
        End::FewerAttempts,
        End::NewStart,
    ] {
        let b = Asr::new("asr.b");
        let created = b.inner.stats();
        let mut h = lab(
            vec![
                Asr::new("asr.broken").on_load(fails("speech.scripted_load")),
                b,
            ],
            vec![Mt::new("mt.a")],
        )
        .await;
        // A second session keeps housekeeping observable.
        let watch = h
            .engine
            .create_session(SessionConfig::default())
            .await
            .unwrap();
        h.engine
            .set_route_policy(Some(watch.id), Some(RoutePolicy::default()))
            .await
            .unwrap();
        set(&h, policy_waiting(100)).await;
        let (_reader, id) = open(&h).await;
        h.engine.start_translation(id, Some(en_es())).await.unwrap();
        h.engine
            .start_recognition(id, Some(continuous()))
            .await
            .unwrap();
        wait(&mut h, "the failure", |p| {
            matches!(p, EventPayload::Speech(SpeechEvent::Stopped { .. }))
        })
        .await;
        match end {
            End::StopRecognition => {
                h.engine.stop_recognition(id).await.unwrap();
            }
            End::StopAudio => {
                h.engine.stop_audio(id).await.unwrap();
            }
            End::CloseAudio => {
                h.engine.close_audio(id).await.unwrap();
            }
            End::CloseSession => {
                h.engine.close_session(h.session.id).await.unwrap();
            }
            End::ClearPolicy => {
                h.engine
                    .set_route_policy(Some(h.session.id), None)
                    .await
                    .unwrap();
            }
            End::DenyTheRest => {
                set(
                    &h,
                    RoutePolicy {
                        denied: ids(&["asr.b"]),
                        ..policy_waiting(100)
                    },
                )
                .await;
            }
            End::FewerAttempts => {
                set(
                    &h,
                    RoutePolicy {
                        retry: retry(1, 100),
                        ..RoutePolicy::default()
                    },
                )
                .await;
            }
            End::NewStart => {
                let mut cfg = continuous();
                cfg.adapter = Some("asr.broken".into());
                h.engine.start_recognition(id, Some(cfg)).await.unwrap();
            }
        }
        h.clock.advance(Duration::from_millis(100));
        let session = std::mem::replace(&mut h.session, watch);
        housekeeping(&h).await;
        h.clock.advance(Duration::from_millis(100));
        housekeeping(&h).await;
        h.session = session;
        drain(&mut h).await;
        assert_eq!(created.created.load(SeqCst), 0, "{end:?}");
        let o = wait_outcome(&mut h).await;
        let expected = if matches!(end, End::DenyTheRest | End::FewerAttempts) {
            ExecutionResult::Failure {
                class: FailureClass::Unavailable,
            }
        } else {
            ExecutionResult::Cancelled
        };
        assert_eq!(o.outcome, expected, "{end:?}");
        // The translation learns that its source is gone.
        wait(&mut h, "the translation's end", |p| {
            matches!(
                p,
                EventPayload::Translation(TranslationEvent::Stopped { .. })
            )
        })
        .await;
    }
}

#[tokio::test]
async fn a_waiting_fallback_starts_when_its_backoff_has_passed() {
    let mut h = lab(
        vec![
            Asr::new("asr.broken").on_load(fails("speech.scripted_load")),
            Asr::new("asr.b"),
        ],
        vec![],
    )
    .await;
    set(&h, policy_waiting(100)).await;
    let (_reader, id) = open(&h).await;
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    wait(&mut h, "the failure", |p| {
        matches!(p, EventPayload::Speech(SpeechEvent::Stopped { .. }))
    })
    .await;
    housekeeping(&h).await;
    drain(&mut h).await;
    assert_eq!(started_recognizers(&h), ids(&["asr.broken"]), "too early");
    h.clock.advance(Duration::from_millis(100));
    wait(&mut h, "the fallback", |p| {
        matches!(p, EventPayload::Route(RouteEvent::FallbackUsed { .. }))
    })
    .await;
}

/// The worker does not react to the stop in time and is left behind.
#[tokio::test]
async fn a_stop_that_times_out_still_ends_the_execution() {
    let (step, mut gate) = gate("speech.scripted_load");
    let mut config = audio_config();
    config.audio.operation_timeout_ms = 100;
    let mut h = lab_with(
        config,
        vec![Asr::new("asr.gated").on_load(step), Asr::new("asr.b")],
        vec![],
        |b| b,
    )
    .await;
    set(&h, policy_waiting(0)).await;
    let (_reader, id) = open(&h).await;
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    gate.entered().await;
    h.engine.stop_recognition(id).await.unwrap();
    let o = wait_outcome(&mut h).await;
    assert_eq!(o.outcome, ExecutionResult::Cancelled);
    // What the abandoned worker still reports changes nothing.
    gate.release.send(false).unwrap();
    housekeeping(&h).await;
    drain(&mut h).await;
    assert_eq!(started_recognizers(&h), ids(&["asr.gated"]));
    assert_eq!(kinds(&h), ["decided", "outcome"]);
}

#[tokio::test]
async fn a_waiting_translator_ends_with_its_source() {
    let spare = Mt::new("mt.b");
    let mut h = lab(
        vec![Asr::new("asr.a")],
        vec![
            Mt::new("mt.broken").on_load(fails("translation.scripted_load")),
            spare,
        ],
    )
    .await;
    set(&h, policy_waiting(100)).await;
    let (_reader, id) = open(&h).await;
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    h.engine.start_translation(id, Some(en_es())).await.unwrap();
    wait(&mut h, "the failure", |p| {
        matches!(
            p,
            EventPayload::Translation(TranslationEvent::Stopped { .. })
        )
    })
    .await;
    h.engine.stop_recognition(id).await.unwrap();
    h.clock.advance(Duration::from_millis(100));
    housekeeping(&h).await;
    drain(&mut h).await;
    assert!(!kinds(&h).contains(&"fallback_used"));
    assert!(!h.engine.translation_status(id).await.unwrap().running);
    let c = status(&h).await.counters;
    assert_eq!(c.cancelled, 2, "neither published anything");
}

/// The source is taken away in the middle; one of two finals was not
/// translated.
#[tokio::test]
async fn outcomes_say_what_is_missing() {
    let mut h = lab(
        vec![Asr::new("asr.a")],
        vec![Mt::new("mt.a").answering(|r| {
            if r.text.contains("split") {
                return Err(scripted_error("translation.scripted"));
            }
            Ok(translated(r.text))
        })],
    )
    .await;
    set(&h, RoutePolicy::default()).await;
    let (mut reader, id) = open(&h).await;
    h.engine.start_translation(id, Some(en_es())).await.unwrap();
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    feed(&h, &mut [&mut reader], 95).await;
    wait_answers(&mut h, 2).await;
    h.engine
        .update_consent(h.session.id, ConsentPurpose::Capture, ConsentState::Denied)
        .await
        .unwrap();
    wait(&mut h, "the translation's end", |p| {
        matches!(
            p,
            EventPayload::Translation(TranslationEvent::Stopped { .. })
        )
    })
    .await;
    housekeeping(&h).await;
    drain(&mut h).await;
    let outcomes: Vec<(RouteDomain, ExecutionResult)> = routes(&h)
        .into_iter()
        .filter_map(|r| match r {
            RouteEvent::Outcome(o) => Some((o.domain, o.outcome)),
            _ => None,
        })
        .collect();
    let partial = |reason, class| ExecutionResult::Partial { reason, class };
    assert_eq!(
        outcomes,
        [
            (
                RouteDomain::Recognition,
                partial(PartialReason::SourceInterrupted, None)
            ),
            (
                RouteDomain::Translation,
                partial(
                    PartialReason::ResultsUnavailable,
                    Some(FailureClass::AdapterError)
                )
            ),
        ]
    );
    assert_eq!(status(&h).await.counters.partial, 2);
}

#[tokio::test]
async fn no_attempt_begins_after_the_deadline() {
    let (step, mut gate) = gate("speech.scripted_load");
    let mut h = lab(
        vec![Asr::new("asr.gated").on_load(step), Asr::new("asr.b")],
        vec![],
    )
    .await;
    set(
        &h,
        RoutePolicy {
            budget: Budget {
                deadline_ms: Some(100),
                ..Budget::default()
            },
            ..policy_waiting(0)
        },
    )
    .await;
    let (_reader, id) = open(&h).await;
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    gate.entered().await;
    h.clock.advance(Duration::from_millis(100));
    gate.release.send(false).unwrap();
    let o = wait_outcome(&mut h).await;
    assert_eq!(
        o.outcome,
        ExecutionResult::DeadlineExceeded {
            class: FailureClass::Unavailable
        }
    );
    housekeeping(&h).await;
    drain(&mut h).await;
    assert_eq!(started_recognizers(&h), ids(&["asr.gated"]));
    assert_eq!(status(&h).await.counters.deadline_exceeded, 1);
}

// ---------------------------------------------------- budgets and telemetry

#[tokio::test]
async fn the_existing_admission_still_refuses_and_says_so() {
    let mut config = audio_config();
    config.speech.max_concurrent_recognitions = 1;
    let mut h = lab_with(config, vec![Asr::new("asr.a")], vec![], |b| b).await;
    set(&h, RoutePolicy::default()).await;
    let (_r1, first) = open(&h).await;
    let (_r2, second) = open(&h).await;
    let start = |id| h.engine.start_recognition(id, Some(continuous()));
    start(first).await.unwrap();
    let e = start(second).await.unwrap_err();
    assert_eq!(e.code(), "speech.capacity_exhausted", "unchanged");
    assert_eq!(
        start(first).await.unwrap_err().code(),
        "speech.already_running"
    );
    drain(&mut h).await;
    let saturated: Vec<RouteEvent> = routes(&h)
        .into_iter()
        .filter(|r| r.kind() == "saturated")
        .collect();
    assert_eq!(
        saturated,
        [RouteEvent::Saturated {
            domain: RouteDomain::Recognition,
            limit: SaturationLimit::EngineWorkers,
            max: 1
        }]
    );
    assert_eq!(status(&h).await.counters.saturated, 1);
    assert_eq!(kinds(&h), ["decided", "saturated"], "no route was taken");
}

#[tokio::test]
async fn a_session_budget_limits_its_workers() {
    let mut h = lab(vec![Asr::new("asr.a")], vec![]).await;
    set(
        &h,
        RoutePolicy {
            budget: Budget {
                max_concurrent: Some(1),
                ..Budget::default()
            },
            ..RoutePolicy::default()
        },
    )
    .await;
    let (_r1, first) = open(&h).await;
    let (_r2, second) = open(&h).await;
    let start = |id| h.engine.start_recognition(id, Some(continuous()));
    start(first).await.unwrap();
    let e = start(second).await.unwrap_err();
    assert_eq!(e.code(), "route.no_eligible_route");
    drain(&mut h).await;
    assert!(routes(&h).contains(&RouteEvent::Saturated {
        domain: RouteDomain::Recognition,
        limit: SaturationLimit::SessionWorkers,
        max: 1
    }));
    let d = status(&h).await.recent_decisions.pop().unwrap();
    assert_eq!(reasons(&d, "asr.a"), [ReasonCode::BudgetExhausted]);
    h.engine.stop_recognition(first).await.unwrap();
    h.engine
        .start_recognition(second, Some(continuous()))
        .await
        .unwrap();
}

/// Housekeeping is slowed down so that only the sample taken when the
/// policy is set exists; the manual clock then makes it stale.
#[tokio::test]
async fn stale_telemetry_never_widens_admission() {
    let mut config = audio_config();
    config.audio.housekeeping_interval_ms = 10_000;
    let h = lab_with(config, vec![], vec![Mt::new("mt.a")], |b| b).await;
    let policy = |queue| RoutePolicy {
        budget: Budget {
            queue,
            snapshot_max_age_ms: Some(100),
            ..Budget::default()
        },
        ..RoutePolicy::default()
    };
    set(&h, policy(Some(8))).await;
    let (_reader, id) = open(&h).await;
    let start = || h.engine.start_translation(id, Some(en_es()));
    h.clock.advance(Duration::from_millis(100));
    start().await.unwrap();
    let d = status(&h).await.recent_decisions.pop().unwrap();
    assert_eq!((d.snapshot_age_ms, d.telemetry_unknown), (Some(100), false));
    h.engine.stop_translation(id).await.unwrap();

    h.clock.advance(Duration::from_millis(1));
    let e = start().await.unwrap_err();
    assert_eq!(e.code(), "route.no_eligible_route");
    let d = status(&h).await.recent_decisions.pop().unwrap();
    assert!(d.telemetry_unknown);
    assert_eq!(reasons(&d, "mt.a"), [ReasonCode::TelemetryUnknown]);

    // Without a bound that needs it, stale telemetry is only marked.
    set(&h, policy(None)).await;
    h.clock.advance(Duration::from_millis(101));
    start().await.unwrap();
    let d = status(&h).await.recent_decisions.pop().unwrap();
    assert!(d.telemetry_unknown);
    assert_eq!(d.selected.as_deref(), Some("mt.a"));
}

#[tokio::test]
async fn the_snapshot_shows_the_workers() {
    let h = lab(vec![Asr::new("asr.a")], vec![Mt::new("mt.a")]).await;
    set(&h, RoutePolicy::default()).await;
    let (_reader, id) = open(&h).await;
    h.engine.start_translation(id, Some(en_es())).await.unwrap();
    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    housekeeping(&h).await;
    let g = status(&h).await.governor.unwrap();
    let load = |d| *g.domains.iter().find(|l| l.domain == d).unwrap();
    let (r, t) = (
        load(RouteDomain::Recognition),
        load(RouteDomain::Translation),
    );
    assert_eq!((r.workers, r.worker_limit, r.queued), (1, 4, None));
    assert_eq!((t.workers, t.worker_limit, t.queued), (1, 4, Some(0)));
    assert_eq!((g.abandoned_workers, g.starts_refused), (0, 0));
}

#[tokio::test]
async fn the_decision_ring_is_bounded_and_counts_what_it_drops() {
    let h = lab(vec![], vec![Mt::new("mt.a")]).await;
    set(&h, RoutePolicy::default()).await;
    let (_reader, id) = open(&h).await;
    for _ in 0..40 {
        h.engine.start_translation(id, Some(en_es())).await.unwrap();
        h.engine.stop_translation(id).await.unwrap();
    }
    let s = status(&h).await;
    assert_eq!(s.recent_decisions.len(), 32);
    assert_eq!((s.counters.decided, s.counters.decisions_dropped), (40, 8));
}

// ----------------------------------------------------------------- redaction

#[tokio::test]
async fn redaction_hides_provider_names_in_route_events_status_and_errors() {
    let mut h = lab(
        vec![
            Asr::new("vendor-x.asr").on_load(fails("speech.scripted_load")),
            Asr::new("vendor-y.asr"),
        ],
        vec![Mt::new("vendor-x.mt"), Mt::new("vendor-y.mt")],
    )
    .await;
    let policy = RoutePolicy {
        redact_providers: true,
        prefer: ids(&["vendor-x.asr"]),
        denied: ids(&["vendor-y.mt"]),
        circuit: circuit(1),
        ..policy_waiting(0)
    };
    // What was decided before redaction is forgotten when it begins.
    set(&h, RoutePolicy::default()).await;
    let (_reader, id) = open(&h).await;
    h.engine.start_translation(id, Some(en_es())).await.unwrap();
    h.engine.stop_translation(id).await.unwrap();
    drain(&mut h).await;
    let before = h.events.events().len();
    set(&h, policy).await;

    h.engine
        .start_recognition(id, Some(continuous()))
        .await
        .unwrap();
    wait(&mut h, "the fallback", |p| {
        matches!(p, EventPayload::Route(r)
            if failed_then_used("adapter-0", "adapter-1", FailureClass::Unavailable)(r))
    })
    .await;
    h.engine.stop_recognition(id).await.unwrap();
    let mut explicit = en_es();
    explicit.adapter = Some("vendor-y.mt".into());
    let e = h
        .engine
        .start_translation(id, Some(explicit))
        .await
        .unwrap_err();
    assert_eq!(e.code(), "route.no_eligible_route");
    assert!(!format!("{e:?}").contains("vendor"), "{e:?}");
    drain(&mut h).await;
    let events: Vec<String> = h.events.events()[before..]
        .iter()
        .filter(|e| matches!(e.payload, EventPayload::Route(_)))
        .map(|e| serde_json::to_string(e.as_ref()).unwrap())
        .collect();
    for kind in ["decided", "fallback_used", "circuit_changed", "outcome"] {
        assert!(events.iter().any(|e| e.contains(kind)), "{kind}");
    }
    let status = serde_json::to_string(&status(&h).await).unwrap();
    for text in events.iter().chain([&status]) {
        assert!(!text.contains("vendor"), "{text}");
    }
    assert!(status.contains("adapter-1"));
}

// ----------------------------------------------------------------- pipelines

fn pipeline() -> PipelineSpec {
    PipelineSpec::new(vec![
        StageSpec::required(StageKind::Recognition)
            .with_config(StageConfig::Recognition(Box::new(continuous()))),
    ])
}

#[tokio::test]
async fn pipelines_ask_the_router_before_and_when_they_start() {
    let mut h = lab(vec![Asr::new("asr.a"), Asr::new("asr.b")], vec![]).await;
    set(&h, prefer(&["asr.b"])).await;
    let (_reader, id) = open(&h).await;
    h.engine.start_pipeline(id, pipeline()).await.unwrap();
    let st = h.engine.recognition_status(id).await.unwrap();
    assert_eq!(st.capabilities.recognizer.adapter, "asr.b");

    // A refusal is found by the pre-flight check: the running pipeline
    // stays as it is.
    set(
        &h,
        RoutePolicy {
            permitted: Some(vec![]),
            ..RoutePolicy::default()
        },
    )
    .await;
    let e = h.engine.restart_pipeline(id, None).await.unwrap_err();
    assert_eq!(e.code(), "route.no_eligible_route");
    assert!(h.engine.recognition_status(id).await.unwrap().running);
    drain(&mut h).await;
    assert_eq!(started_recognizers(&h), ids(&["asr.b"]));
}

#[tokio::test]
async fn a_failed_pipeline_stage_is_left_to_the_pipelines_own_policy() {
    let mut h = lab(
        vec![
            Asr::new("asr.broken").on_load(fails("speech.scripted_load")),
            Asr::new("asr.b"),
        ],
        vec![],
    )
    .await;
    set(
        &h,
        RoutePolicy {
            circuit: circuit(1),
            ..policy_waiting(0)
        },
    )
    .await;
    let (_reader, id) = open(&h).await;
    h.engine.start_pipeline(id, pipeline()).await.unwrap();
    wait(&mut h, "the pipeline's failure", |p| {
        matches!(
            p,
            EventPayload::Orchestration(OrchestrationEvent::PipelineFailed { .. })
        )
    })
    .await;
    housekeeping(&h).await;
    drain(&mut h).await;
    assert_eq!(started_recognizers(&h), ids(&["asr.broken"]));
    // The failure opened the circuit, so a restart takes the next route.
    h.engine.restart_pipeline(id, None).await.unwrap();
    let st = h.engine.recognition_status(id).await.unwrap();
    assert_eq!(st.capabilities.recognizer.adapter, "asr.b");
}
