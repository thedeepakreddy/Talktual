//! Talktual's own models (lean launch, step L1) and the name
//! `talktual.default`, which the app asks for instead of a fixed adapter.
//!
//! * **Translation.** `talktual.default` is the own translator
//!   (`talktual.own`) when own directions are installed. The Talktual
//!   server's translation (`talktual.services`) follows it as an
//!   **explicit fallback**, tried only for a pair the own models do not
//!   cover, and only when the bridge runs with `--services` and the session
//!   allows remote processing. Without own directions it is
//!   `talktual.services`; with neither, `start` is refused.
//! * **Voice.** `talktual.default` is the own voice when own voices are
//!   installed, else `talktual.services`; with neither, `speech-open` is
//!   refused. A language the chosen voice does not speak is refused with
//!   `bridge.voice_language`: the app then speaks it with the device's
//!   voice (decision D-28).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ce_core::delivery::SpeechOutputConfig;
use ce_core::translation::TranslationConfig;
use ce_core::{CeError, ErrorCategory};
use ce_own_models::phonemize::EspeakProcess;
use ce_own_models::translate::DEFAULT_MAX_LOADED;
use ce_own_models::voice::DEFAULT_MAX_VOICES;
use ce_own_models::{Catalog, OWN_ID, OwnSynthesizer, OwnTranslator};

use crate::services::SERVICES_ID;

/// The name the app asks for.
pub const DEFAULT_ID: &str = "talktual.default";
/// espeak-ng runs at a time (each is short-lived).
pub const ESPEAK_RUNNING: usize = 4;
/// Longest one espeak-ng run may take.
pub const ESPEAK_TIMEOUT: Duration = Duration::from_secs(5);

/// The own adapters this bridge runs (none by default).
#[derive(Debug, Default)]
pub struct Own {
    /// The own translator, if directions are installed.
    pub translator: Option<OwnTranslator>,
    /// The own voice, if voices are installed.
    pub synthesizer: Option<OwnSynthesizer>,
}

impl Own {
    /// The installed models of `dir` (its `own-models.json`), phonemes
    /// from the `espeak` program.
    pub fn load(dir: &Path, espeak: &Path) -> Result<Self, CeError> {
        let catalog = Catalog::open(dir)?;
        let translator = (!catalog.translation.is_empty())
            .then(|| OwnTranslator::marian(catalog.clone(), DEFAULT_MAX_LOADED));
        let synthesizer = (!catalog.voices.is_empty()).then(|| {
            let phonemizer = Arc::new(EspeakProcess::new(espeak, ESPEAK_RUNNING, ESPEAK_TIMEOUT));
            OwnSynthesizer::piper(catalog, phonemizer, DEFAULT_MAX_VOICES)
        });
        Ok(Self {
            translator,
            synthesizer,
        })
    }

    /// One line for the start-up log.
    pub fn describe(&self) -> String {
        let pairs = self.translator.as_ref().map_or(0, |t| t.pairs().len());
        let voices: Vec<String> = self
            .synthesizer
            .as_ref()
            .map(|s| {
                s.languages()
                    .iter()
                    .map(|l| l.primary().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        format!("own models: {pairs} translation pairs, voices for {voices:?}")
    }
}

/// What `talktual.default` resolves to on this bridge.
#[derive(Debug, Clone, Default)]
pub(crate) struct Routes {
    pub(crate) own_translation: bool,
    /// Languages of the own voice, when installed.
    pub(crate) own_voice: Option<Vec<String>>,
    pub(crate) services: bool,
}

fn refused(code: &'static str, message: &'static str) -> CeError {
    CeError::new(ErrorCategory::CapabilityResolution, code, message)
}

impl Routes {
    pub(crate) fn new(own: &Own, services: bool) -> Self {
        Self {
            own_translation: own.translator.is_some(),
            own_voice: own.synthesizer.as_ref().map(|s| {
                s.languages()
                    .iter()
                    .map(|l| l.primary().to_owned())
                    .collect()
            }),
            services,
        }
    }

    /// Resolve `talktual.default` in a session's translation settings.
    pub(crate) fn translation(
        &self,
        mut cfg: Box<TranslationConfig>,
    ) -> Result<Box<TranslationConfig>, CeError> {
        cfg.fallback.retain(|a| a != DEFAULT_ID);
        if cfg.adapter.as_deref() != Some(DEFAULT_ID) {
            return Ok(cfg);
        }
        if self.own_translation {
            cfg.adapter = Some(OWN_ID.into());
            if self.services
                && cfg.privacy.allow_remote
                && !cfg.fallback.iter().any(|a| a == SERVICES_ID)
            {
                cfg.fallback.insert(0, SERVICES_ID.into());
            }
        } else if self.services {
            cfg.adapter = Some(SERVICES_ID.into());
        } else {
            return Err(refused(
                "bridge.no_translator",
                "no translation is installed on this server",
            ));
        }
        Ok(cfg)
    }

    /// Resolve `talktual.default` as a speech output's synthesizer.
    pub(crate) fn synthesizer(
        &self,
        mut cfg: SpeechOutputConfig,
    ) -> Result<SpeechOutputConfig, CeError> {
        if cfg.synthesizer.as_deref() != Some(DEFAULT_ID) {
            return Ok(cfg);
        }
        cfg.synthesizer = Some(if self.own_voice.is_some() {
            OWN_ID.into()
        } else if self.services {
            SERVICES_ID.into()
        } else {
            return Err(refused(
                "bridge.no_voice",
                "no voice is installed on this server",
            ));
        });
        Ok(cfg)
    }

    /// Languages the synthesizer `id` speaks, when the bridge knows them.
    pub(crate) fn voice_languages(&self, id: &str) -> Option<Vec<String>> {
        if id == OWN_ID {
            self.own_voice.clone()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translation(adapter: &str, allow_remote: bool) -> Box<TranslationConfig> {
        let mut c = TranslationConfig {
            adapter: Some(adapter.into()),
            ..TranslationConfig::default()
        };
        c.privacy.allow_remote = allow_remote;
        Box::new(c)
    }

    #[test]
    fn default_translation_prefers_own_with_explicit_fallback() {
        let both = Routes {
            own_translation: true,
            own_voice: None,
            services: true,
        };
        let c = both.translation(translation(DEFAULT_ID, true)).unwrap();
        assert_eq!(c.adapter.as_deref(), Some(OWN_ID));
        assert_eq!(c.fallback, [SERVICES_ID]);
        // No remote fallback without remote consent.
        let c = both.translation(translation(DEFAULT_ID, false)).unwrap();
        assert!(c.fallback.is_empty());
        let own_only = Routes {
            services: false,
            ..both.clone()
        };
        assert!(
            own_only
                .translation(translation(DEFAULT_ID, true))
                .unwrap()
                .fallback
                .is_empty()
        );
        let services_only = Routes {
            own_translation: false,
            ..both.clone()
        };
        let c = services_only
            .translation(translation(DEFAULT_ID, true))
            .unwrap();
        assert_eq!(c.adapter.as_deref(), Some(SERVICES_ID));
        let none = Routes::default();
        assert_eq!(
            none.translation(translation(DEFAULT_ID, true))
                .unwrap_err()
                .code(),
            "bridge.no_translator"
        );
        // Other names pass through untouched.
        let c = none
            .translation(translation("ce.translate.memory", false))
            .unwrap();
        assert_eq!(c.adapter.as_deref(), Some("ce.translate.memory"));
    }

    #[test]
    fn default_voice_prefers_own() {
        let cfg = || SpeechOutputConfig {
            synthesizer: Some(DEFAULT_ID.into()),
            ..SpeechOutputConfig::default()
        };
        let own = Routes {
            own_translation: false,
            own_voice: Some(vec!["hu".into()]),
            services: true,
        };
        assert_eq!(
            own.synthesizer(cfg()).unwrap().synthesizer.as_deref(),
            Some(OWN_ID)
        );
        assert_eq!(own.voice_languages(OWN_ID), Some(vec!["hu".into()]));
        let services = Routes {
            own_voice: None,
            ..own.clone()
        };
        assert_eq!(
            services.synthesizer(cfg()).unwrap().synthesizer.as_deref(),
            Some(SERVICES_ID)
        );
        assert_eq!(
            Routes::default().synthesizer(cfg()).unwrap_err().code(),
            "bridge.no_voice"
        );
    }
}
