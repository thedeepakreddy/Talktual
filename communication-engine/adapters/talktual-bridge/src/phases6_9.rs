//! Phase 6 (translation), Phase 7 (pipelines) and Phase 9 (speech output)
//! over the bridge. Phase 8 (voice) has no path through the engine facade
//! and none here.
//!
//! **Nothing here is real translation or real speech.** The engine ships no
//! translation or speech model, so what the bridge registers is test
//! equipment, for the Engine Lab only: a phrasebook that knows a few fixed
//! sentences, an echo that upper-cases and tags the text, and a synthesizer
//! that plays tones. No client gets any of it without asking.

use communication_engine::EngineBuilder;
use communication_engine::contracts::orchestration::PipelineEndReason;
use communication_engine::contracts::speech::SegmentationMode;
use communication_engine::contracts::translation::TerminologyProfile;
use communication_engine::contracts::voice::{
    CreationMode, CreationResult, ExtensionValue, ImplementationKind, VoiceCreationConfig,
    VoiceLocality, VoiceProvenance,
};
use communication_engine::delivery::{SCRIPTED_ADAPTER, ScriptedSynthesizer};
use communication_engine::prelude::*;
use communication_engine::translation::memory::Segment;
use communication_engine::translation::{
    MemoryFactory, ScriptedFactory, TranslationMemory, scripted_capabilities,
};

use ce_core::speech::LanguageTag;
use ce_core::time::{Clock, SystemClock};
use tokio::sync::mpsc;

use crate::protocol::{
    AUDIO_VERSION, ClientMsg, PipelineStart, Segmentation, ServerMsg, SpeechShape,
};
use crate::{Bridge, Session, ce_event, error, speaker, to_json};

/// Adapter id of the echo translator.
pub const ECHO_ID: &str = "talktual.scripted-echo";

/// The engine's phrasebook (30 authored sentence pairs).
const PHRASEBOOK: &str = include_str!("../../../fixtures/translation/memory.json");

/// The engine's authored English–Spanish glossary, `hospitality-en-es`.
const GLOSSARY: &str =
    include_str!("../../../fixtures/translation/terminology-hospitality-en-es.json");

fn unreadable(e: serde_json::Error) -> CeError {
    CeError::new(
        ErrorCategory::Internal,
        "bridge.bad_test_data",
        "the phrasebook or the glossary cannot be read",
    )
    .with_source(e)
}

/// The phrasebook's sentence pairs.
pub(crate) fn phrases() -> Result<Vec<Segment>, CeError> {
    let mut file: serde_json::Value = serde_json::from_str(PHRASEBOOK).map_err(unreadable)?;
    serde_json::from_value(file["segments"].take()).map_err(unreadable)
}

/// Register the test adapters. The phrasebook is the default translator.
pub(crate) fn register(builder: EngineBuilder) -> Result<EngineBuilder, CeError> {
    let memory = TranslationMemory::new(&phrases()?)?;
    let glossary: TerminologyProfile = serde_json::from_str(GLOSSARY).map_err(unreadable)?;
    let echo = scripted_capabilities(ECHO_ID, &[("en", "es"), ("en", "fr"), ("en", "de")]);
    Ok(builder
        .translation_adapter(MemoryFactory::new(memory))
        .translation_adapter(ScriptedFactory::echo(echo))
        .terminology_profile(glossary)
        .synthesis_adapter(ScriptedSynthesizer::new()))
}

/// What a session runs besides the stages of `lib.rs`.
#[derive(Debug, Default)]
pub(crate) struct Stages {
    /// Phase 6, if `start` asked for it.
    pub(crate) translation: Option<Box<TranslationConfig>>,
    translation_ended: bool,
    /// Phase 7, if `start` asked for it.
    pub(crate) pipeline: Option<PipelineStart>,
    /// It stopped, and not to start again.
    pub(crate) pipeline_ended: bool,
}

impl Stages {
    /// Forget the progress of the session that ended.
    pub(crate) fn settle(&mut self) {
        self.translation_ended = false;
        self.pipeline_ended = false;
    }

    /// Nothing here holds `end` back any more.
    pub(crate) fn finished(&self) -> bool {
        self.translation.is_none() || self.translation_ended || self.pipeline_ended
    }

    /// Note an event of the session's stream; true when a stage ended.
    pub(crate) fn note(&mut self, stream: AudioStreamId, payload: &EventPayload) -> bool {
        match payload {
            EventPayload::Translation(TranslationEvent::Stopped { stream: st, .. })
                if *st == stream =>
            {
                self.translation_ended = true;
                true
            }
            EventPayload::Orchestration(OrchestrationEvent::PipelineStopped {
                stream: st,
                reason,
                ..
            }) if *st == stream && *reason != PipelineEndReason::Restart => {
                self.pipeline_ended = true;
                true
            }
            _ => false,
        }
    }
}

/// The connection's speech output (Phase 9): a CE session of its own, so
/// it neither needs the microphone nor ends with it.
#[derive(Debug, Default)]
pub(crate) struct SpeechPort {
    open: Option<OpenPort>,
}

#[derive(Debug)]
struct OpenPort {
    session: SessionId,
    stream: AudioStreamId,
    /// The synthesizer's adapter id.
    synthesizer: String,
    /// Languages it speaks, when the bridge knows them.
    languages: Option<Vec<String>>,
    audio: mpsc::Receiver<Vec<u8>>,
}

impl SpeechPort {
    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// The event belongs to this output.
    pub(crate) fn owns(&self, env: &EventEnvelope) -> bool {
        self.open
            .as_ref()
            .is_some_and(|p| env.session_id == Some(p.session))
    }

    /// The next audio frame for the client; waits while there is none.
    pub(crate) async fn frame(&mut self) -> Vec<u8> {
        let next = match &mut self.open {
            Some(p) => p.audio.recv().await,
            None => None,
        };
        match next {
            Some(frame) => frame,
            None => std::future::pending().await,
        }
    }
}

/// The voice of every request: the synthesizer's preset (the scripted
/// synthesizer's, the own voice's, or the Talktual server's configured
/// voice), shaped by `shape`. It belongs to nobody and refers to no
/// profile.
fn preset_voice(synthesizer: &str, shape: Option<SpeechShape>) -> CreationResult {
    let (preset, adapter, implementation, locality) = match synthesizer {
        crate::services::SERVICES_ID => (
            "server",
            synthesizer,
            ImplementationKind::Provider,
            VoiceLocality::Remote,
        ),
        ce_own_models::OWN_ID => (
            "server",
            synthesizer,
            ImplementationKind::Model,
            VoiceLocality::InProcess,
        ),
        _ => (
            "neutral",
            SCRIPTED_ADAPTER,
            ImplementationKind::Scripted,
            VoiceLocality::InProcess,
        ),
    };
    let mut config = VoiceCreationConfig {
        preset: Some(preset.into()),
        ..VoiceCreationConfig::default()
    };
    if let Some(s) = shape {
        let p = &mut config.prosody;
        p.rate = s.rate.unwrap_or(p.rate);
        p.pitch_shift_st = s.pitch_shift_st.unwrap_or(p.pitch_shift_st);
        p.energy = s.energy.unwrap_or(p.energy);
        if let Some(f) = s.target_f0_hz {
            config.extensions.insert(
                ce_own_models::voice::TARGET_F0_KEY.into(),
                ExtensionValue::Number(f64::from(f)),
            );
        }
    }
    CreationResult {
        mode: CreationMode::Preset,
        config,
        artifact: None,
        quality: None,
        provenance: VoiceProvenance {
            adapter: adapter.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            implementation,
            locality,
            config_fingerprint: "0000000000000000".into(),
        },
        profile: None,
    }
}

impl Bridge {
    /// Phase 9: a session with one playback stream, played to this client.
    async fn open_speech(
        &self,
        session: SessionId,
        config: SpeechOutputConfig,
    ) -> Result<(OpenPort, SpeechOutputStatus), CeError> {
        let (writer, slot) = {
            let _g = self.open_lock.lock().await;
            let writer = self
                .engine
                .open_playback(session, StreamRequest::playback())
                .await?;
            (writer, self.backend.take_last_speaker())
        };
        let stream = writer.info().id;
        self.engine.start_audio(stream).await?;
        if config.allow_remote {
            // The client asked for a remote synthesizer: the user allowed
            // Talktual's cloud voice before the output was opened.
            self.engine
                .update_consent(
                    session,
                    ConsentPurpose::RemoteProcessing,
                    ConsentState::Granted {
                        at: SystemClock::new().wall(),
                    },
                )
                .await?;
        }
        let status = self
            .engine
            .start_speech_output(writer, Some(config))
            .await
            .map_err(|e| e.error)?;
        let (tx, audio) = mpsc::channel(speaker::QUEUE_BLOCKS);
        if let Some(slot) = slot {
            // Ends with the stream.
            tokio::spawn(speaker::play(move |block| slot.pull(block), tx));
        }
        let port = OpenPort {
            session,
            stream,
            languages: self.routes.voice_languages(&status.synthesizer),
            synthesizer: status.synthesizer.clone(),
            audio,
        };
        Ok((port, status))
    }

    /// A Phase 9 message.
    pub(crate) async fn speech(&self, port: &mut SpeechPort, msg: ClientMsg) -> Vec<ServerMsg> {
        let refuse = |e: CeError| vec![error(e.code(), &e.to_string(), false)];
        if let ClientMsg::SpeechOpen { audio, config } = msg {
            if audio != AUDIO_VERSION {
                return vec![error(
                    "bridge.audio_version",
                    "this bridge sends audio version 1",
                    false,
                )];
            }
            if port.is_open() {
                return vec![error(
                    "bridge.speech_already_open",
                    "a speech output is already open",
                    false,
                )];
            }
            // `talktual.default` becomes this bridge's voice.
            let config = match self.routes.synthesizer(config) {
                Ok(c) => c,
                Err(e) => return refuse(e),
            };
            let session = match self.engine.create_session(SessionConfig::default()).await {
                Ok(s) => s.id,
                Err(e) => return refuse(e),
            };
            return match self.open_speech(session, config).await {
                Ok((open, status)) => {
                    port.open = Some(open);
                    vec![ServerMsg::SpeechReady {
                        audio_version: AUDIO_VERSION,
                        sample_rate: status.format.sample_rate,
                        channels: status.format.channels,
                        status: to_json(&status),
                    }]
                }
                Err(e) => {
                    let _ = self.engine.close_session(session).await;
                    refuse(e)
                }
            };
        }
        let Some((id, synthesizer, languages)) = port
            .open
            .as_ref()
            .map(|p| (p.stream, p.synthesizer.clone(), p.languages.clone()))
        else {
            return vec![error(
                "bridge.no_speech_output",
                "no speech output is open",
                false,
            )];
        };
        let e = &self.engine;
        let (op, result) = match msg {
            ClientMsg::SpeechSay(say) => {
                let language = match say.lang.as_deref().map(LanguageTag::parse).transpose() {
                    Ok(l) => l,
                    Err(e) => return refuse(e),
                };
                if let (Some(l), Some(known)) = (&language, &languages)
                    && !known.iter().any(|k| k == l.primary())
                {
                    // The app speaks it with the device's voice (D-28).
                    return vec![error(
                        "bridge.voice_language",
                        "this voice does not speak the language",
                        false,
                    )];
                }
                if say.shape.is_some_and(|s| !s.valid()) {
                    return vec![error(
                        "bridge.bad_shape",
                        "a voice shape value is out of range",
                        false,
                    )];
                }
                let request = SpeechDeliveryRequest {
                    text: say.text,
                    language,
                    voice: preset_voice(&synthesizer, say.shape),
                    authorization: None,
                    utterance: say.utterance,
                    replaces: None,
                    mode: if say.interrupt {
                        DeliveryMode::Interrupt
                    } else {
                        DeliveryMode::Enqueue
                    },
                    deadline_ms: say.deadline_ms,
                };
                let receipt = e.deliver_speech(id, request).await;
                ("say", receipt.map(|v| to_json(&v)))
            }
            ClientMsg::SpeechControl { control } => {
                let status = e.control_delivery(id, control).await;
                ("control", status.map(|v| to_json(&v)))
            }
            ClientMsg::SpeechClose => {
                // Its last events, up to `output_ended`, still follow.
                ("close", e.stop_speech_output(id).await.map(|v| to_json(&v)))
            }
            _ => (
                "status",
                e.speech_output_status(id).await.map(|v| to_json(&v)),
            ),
        };
        match result {
            Ok(result) => vec![ServerMsg::Speech {
                op: op.into(),
                result,
            }],
            Err(e) => refuse(e),
        }
    }

    /// Forward a delivery event of the speech output; its end closes the
    /// session. The session's other events stay here: a client would take
    /// them for its microphone's.
    pub(crate) async fn speech_event(
        &self,
        port: &mut SpeechPort,
        env: &EventEnvelope,
    ) -> Vec<ServerMsg> {
        let EventPayload::Delivery(event) = &env.payload else {
            return Vec::new();
        };
        if !port.owns(env) {
            return Vec::new();
        }
        if matches!(event, DeliveryEvent::OutputEnded { .. }) {
            self.end_speech(port).await;
        }
        vec![ce_event(env)]
    }

    /// Close the speech output's session, if one is open.
    pub(crate) async fn end_speech(&self, port: &mut SpeechPort) {
        if let Some(p) = port.open.take() {
            let _ = self.engine.close_session(p.session).await;
        }
    }

    /// Phase 7: start the stages `start` asked for as one pipeline. Only
    /// recognition, and analysis when it delimits utterances, are required:
    /// another stage that cannot run degrades the pipeline.
    pub(crate) async fn open_pipeline(
        &self,
        s: &Session,
        id: AudioStreamId,
        seg: Segmentation,
        mut recognition: RecognitionConfig,
    ) -> Result<(), CeError> {
        let mut stages = Vec::new();
        if seg == Segmentation::Activity || s.analysis {
            let mut cfg = AnalysisConfig::default();
            cfg.budget.degrade = false;
            let stage = match seg {
                Segmentation::Activity => StageSpec::required(StageKind::Analysis),
                Segmentation::Continuous => StageSpec::optional(StageKind::Analysis),
            };
            stages.push(stage.with_config(StageConfig::Analysis(Box::new(cfg))));
        }
        recognition.segmentation = match seg {
            Segmentation::Activity => SegmentationMode::ActivityHints,
            Segmentation::Continuous => SegmentationMode::Continuous,
        };
        stages.push(
            StageSpec::required(StageKind::Recognition)
                .with_config(StageConfig::Recognition(Box::new(recognition))),
        );
        if s.semantics {
            stages.push(StageSpec::optional(StageKind::Semantics));
        }
        if let Some(cfg) = &s.stages.translation {
            stages.push(
                StageSpec::optional(StageKind::Translation)
                    .with_config(StageConfig::Translation(cfg.clone())),
            );
        }
        let settings = s.stages.pipeline.unwrap_or_default();
        let mut spec = PipelineSpec::new(stages);
        spec.stop = settings.stop;
        spec.deadlines = settings.deadlines;
        self.engine.start_pipeline(id, spec).await?;
        Ok(())
    }

    /// A Phase 6 or 7 message.
    pub(crate) async fn phases6_9(&self, s: &mut Session, msg: ClientMsg) -> Vec<ServerMsg> {
        let done = match msg {
            ClientMsg::TranslationReset | ClientMsg::TranslationStop => {
                let (Some(id), Some(_)) = (s.stream, &s.stages.translation) else {
                    return vec![error(
                        "bridge.no_translation",
                        "translation is not running",
                        false,
                    )];
                };
                if msg == ClientMsg::TranslationReset {
                    self.engine.reset_translation(id).await.map(|_| ())
                } else {
                    self.engine.stop_translation(id).await.map(|_| ())
                }
            }
            ClientMsg::PipelineReset | ClientMsg::PipelineRestart | ClientMsg::PipelineStop => {
                let Some(id) = s.pipeline() else {
                    return vec![error("bridge.no_pipeline", "no pipeline is running", false)];
                };
                match msg {
                    ClientMsg::PipelineReset => self.engine.reset_pipeline(id).await,
                    ClientMsg::PipelineRestart => {
                        let restarted = self.engine.restart_pipeline(id, None).await;
                        // The new run counts utterances from 0 again; the
                        // conversation would take them for the old ones.
                        if let (Ok(_), Some(sid), true) = (&restarted, s.session, s.conversation) {
                            let _ = self.engine.reset_conversation(sid).await;
                        }
                        restarted
                    }
                    _ => {
                        if s.stages.pipeline.is_some_and(|p| p.stop == StopMode::Drain) {
                            self.drain(s).await;
                        }
                        let stopped = self.engine.stop_pipeline(id).await;
                        let _ = self.engine.close_audio(id).await;
                        stopped
                    }
                }
                .map(|_| ())
            }
            _ => Ok(()),
        };
        match done {
            Ok(()) => Vec::new(),
            Err(e) => vec![error(e.code(), &e.to_string(), false)],
        }
    }
}
