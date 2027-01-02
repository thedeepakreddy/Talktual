//! One OPUS-MT translation direction on candle (CPU, fp32, greedy).
//!
//! Files of a model directory, as published on Hugging Face:
//! `config.json`, `pytorch_model.bin` (or `model.safetensors`),
//! `source.spm` and `vocab.json` (one vocabulary for both sides; decoding
//! joins target pieces, so `target.spm` is not read). Tokenization follows the reference Marian tokenizer: source
//! pieces mapped through `vocab.json` (unknown → `<unk>`), `</s>`
//! appended, a multi-target model's `>>xxx<<` token first. Decoding starts
//! from the pad token, never emits it, and stops at `</s>`.
//!
//! Models with separate source and target vocabularies are refused: the
//! candle Marian implementation ties both sides to one embedding.

use std::collections::HashMap;
use std::path::Path;

use candle_core::{DType, Device, Tensor};
use candle_nn::{Activation, VarBuilder};
use candle_transformers::models::marian;
use ce_core::{CeError, ErrorCategory};
use serde::Deserialize;

use crate::spm::Spm;

/// Longest source accepted per sentence, pieces (the rest is refused,
/// never cut silently).
pub const MAX_SOURCE_TOKENS: usize = 256;
/// Longest output per sentence, tokens (also bounded by 2 × source + 16).
pub const MAX_OUTPUT_TOKENS: usize = 384;

fn load_error(message: &'static str) -> CeError {
    CeError::new(ErrorCategory::InvalidConfig, "own.mt_load", message)
}

fn run_error(e: candle_core::Error) -> CeError {
    CeError::new(
        ErrorCategory::Internal,
        "own.mt_inference",
        "the translation model failed",
    )
    .with_context("detail", e.to_string())
}

/// `config.json`, with the defaults of older model files.
#[derive(Debug, Deserialize)]
struct HfConfig {
    vocab_size: usize,
    #[serde(default)]
    decoder_vocab_size: Option<usize>,
    max_position_embeddings: usize,
    encoder_layers: usize,
    encoder_ffn_dim: usize,
    encoder_attention_heads: usize,
    decoder_layers: usize,
    decoder_ffn_dim: usize,
    decoder_attention_heads: usize,
    activation_function: String,
    d_model: usize,
    decoder_start_token_id: u32,
    #[serde(default = "yes")]
    scale_embedding: bool,
    pad_token_id: u32,
    eos_token_id: u32,
    #[serde(default)]
    forced_eos_token_id: Option<u32>,
    #[serde(default = "yes")]
    share_encoder_decoder_embeddings: bool,
    #[serde(default)]
    normalize_before: bool,
}

fn yes() -> bool {
    true
}

fn activation(name: &str) -> Option<Activation> {
    Some(match name {
        "swish" | "silu" => Activation::Silu,
        "relu" => Activation::Relu,
        "gelu" => Activation::Gelu,
        _ => return None,
    })
}

/// A loaded direction.
#[derive(Debug)]
pub struct MarianModel {
    model: marian::MTModel,
    device: Device,
    source: Spm,
    vocab: HashMap<String, u32>,
    pieces: Vec<Option<String>>,
    unk: u32,
    eos: u32,
    pad: u32,
    start: u32,
    target_token: Option<u32>,
}

impl MarianModel {
    /// Load the model in `dir`; `target_token` for multi-target models.
    pub fn load(dir: &Path, target_token: Option<&str>) -> Result<Self, CeError> {
        let read = |name: &str| {
            std::fs::read(dir.join(name)).map_err(|e| {
                load_error("a model file is missing or unreadable")
                    .with_context("file", name.to_owned())
                    .with_source(e)
            })
        };
        let cfg: HfConfig = serde_json::from_slice(&read("config.json")?).map_err(|e| {
            load_error("config.json is not a Marian configuration")
                .with_context("detail", e.to_string())
        })?;
        if !cfg.share_encoder_decoder_embeddings
            || cfg.decoder_vocab_size.is_some_and(|v| v != cfg.vocab_size)
            || dir.join("target_vocab.json").exists()
        {
            return Err(load_error(
                "models with separate source and target vocabularies are not supported",
            ));
        }
        if cfg.normalize_before {
            return Err(load_error("pre-norm Marian models are not supported"));
        }
        let act = activation(&cfg.activation_function)
            .ok_or_else(|| load_error("unknown activation function"))?;
        let eos = cfg.eos_token_id;
        let mcfg = marian::Config {
            vocab_size: cfg.vocab_size,
            decoder_vocab_size: Some(cfg.vocab_size),
            max_position_embeddings: cfg.max_position_embeddings,
            encoder_layers: cfg.encoder_layers,
            encoder_ffn_dim: cfg.encoder_ffn_dim,
            encoder_attention_heads: cfg.encoder_attention_heads,
            decoder_layers: cfg.decoder_layers,
            decoder_ffn_dim: cfg.decoder_ffn_dim,
            decoder_attention_heads: cfg.decoder_attention_heads,
            use_cache: true,
            is_encoder_decoder: true,
            activation_function: act,
            d_model: cfg.d_model,
            decoder_start_token_id: cfg.decoder_start_token_id,
            scale_embedding: cfg.scale_embedding,
            pad_token_id: cfg.pad_token_id,
            eos_token_id: eos,
            forced_eos_token_id: cfg.forced_eos_token_id.unwrap_or(eos),
            share_encoder_decoder_embeddings: true,
        };
        let vocab: HashMap<String, u32> = serde_json::from_slice(&read("vocab.json")?)
            .map_err(|_| load_error("vocab.json is not a piece → id map"))?;
        if vocab.len() != cfg.vocab_size {
            return Err(load_error("vocab.json does not match the model size"));
        }
        let mut pieces = vec![None; cfg.vocab_size];
        for (p, &id) in &vocab {
            let slot = pieces
                .get_mut(id as usize)
                .ok_or_else(|| load_error("vocab.json has an id out of range"))?;
            *slot = Some(p.clone());
        }
        let unk = *vocab
            .get("<unk>")
            .ok_or_else(|| load_error("vocab.json has no <unk>"))?;
        let target_token = match target_token {
            None => None,
            Some(t) => Some(
                *vocab
                    .get(t)
                    .ok_or_else(|| load_error("the target token is not in the vocabulary"))?,
            ),
        };
        let spm = |name: &str| {
            Spm::from_bytes(&read(name)?).map_err(|e| {
                load_error("a SentencePiece model is not usable")
                    .with_context("file", name.to_owned())
                    .with_context("detail", e.to_string())
            })
        };
        let source = spm("source.spm")?;
        let device = Device::Cpu;
        let vb = if dir.join("model.safetensors").exists() {
            let file = dir.join("model.safetensors");
            let unreadable = |e: &dyn std::fmt::Display| {
                load_error("model.safetensors is not readable")
                    .with_context("detail", e.to_string())
            };
            let mut tensors =
                candle_core::safetensors::load(&file, &device).map_err(|e| unreadable(&e))?;
            add_tied_aliases(&file, &mut tensors).map_err(|e| unreadable(&e))?;
            VarBuilder::from_tensors(tensors, DType::F32, &device)
        } else {
            let bin = dir.join("pytorch_model.bin");
            let unreadable = |e: &dyn std::fmt::Display| {
                load_error("pytorch_model.bin is not readable")
                    .with_context("detail", e.to_string())
            };
            if crate::legacy_pth::is_zip(&bin).map_err(|e| unreadable(&e))? {
                VarBuilder::from_pth(&bin, DType::F32, &device).map_err(|e| unreadable(&e))?
            } else {
                let tensors = crate::legacy_pth::read(&bin, &device).map_err(|e| unreadable(&e))?;
                VarBuilder::from_tensors(tensors, DType::F32, &device)
            }
        };
        let model = marian::MTModel::new(&mcfg, vb).map_err(|e| {
            load_error("the weights do not match the configuration")
                .with_context("detail", e.to_string())
        })?;
        Ok(Self {
            model,
            device,
            source,
            vocab,
            pieces,
            unk,
            eos,
            pad: cfg.pad_token_id,
            start: cfg.decoder_start_token_id,
            target_token,
        })
    }

    fn encode(&self, text: &str) -> Result<Vec<u32>, CeError> {
        let pieces = self.source.encode(text).ok_or_else(too_long)?;
        let mut ids = Vec::with_capacity(pieces.len() + 2);
        ids.extend(self.target_token);
        ids.extend(
            pieces
                .iter()
                .map(|p| self.vocab.get(p).copied().unwrap_or(self.unk)),
        );
        ids.push(self.eos);
        if ids.len() > MAX_SOURCE_TOKENS {
            return Err(too_long());
        }
        Ok(ids)
    }

    fn decode(&self, ids: &[u32]) -> String {
        let pieces: Vec<String> = ids
            .iter()
            .filter(|&&id| id != self.eos && id != self.pad && id != self.unk)
            .filter_map(|&id| self.pieces.get(id as usize).cloned().flatten())
            .collect();
        Spm::decode(&pieces)
    }

    /// Translate one sentence (greedy decoding).
    pub fn translate_sentence(&mut self, text: &str) -> Result<String, CeError> {
        let ids = self.encode(&normalize_punctuation(text))?;
        let max_out = (2 * ids.len() + 16).min(MAX_OUTPUT_TOKENS);
        self.model.reset_kv_cache();
        let input = Tensor::new(ids.as_slice(), &self.device)
            .and_then(|t| t.unsqueeze(0))
            .map_err(run_error)?;
        let encoded = self.model.encoder().forward(&input, 0).map_err(run_error)?;
        let mut out = vec![self.start];
        for step in 0..max_out {
            let from = if step == 0 { 0 } else { out.len() - 1 };
            let next = Tensor::new(&out[from..], &self.device)
                .and_then(|t| t.unsqueeze(0))
                .and_then(|t| self.model.decode(&t, &encoded, from))
                .and_then(|l| l.squeeze(0))
                .and_then(|l| l.get(l.dim(0)? - 1))
                .and_then(|l| l.to_vec1::<f32>())
                .map_err(run_error)?;
            let token = next
                .iter()
                .enumerate()
                .filter(|&(i, v)| i as u32 != self.pad && v.is_finite())
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|(i, _)| i as u32)
                .ok_or_else(|| {
                    CeError::new(
                        ErrorCategory::Internal,
                        "own.mt_inference",
                        "the translation model produced no usable score",
                    )
                })?;
            if token == self.eos {
                break;
            }
            out.push(token);
        }
        Ok(self.decode(&out[1..]))
    }
}

fn too_long() -> CeError {
    CeError::new(
        ErrorCategory::InvalidInput,
        "own.mt_too_long",
        "a sentence is too long for the translation model",
    )
}

/// Punctuation as the OPUS-MT models saw it in training (their data went
/// through Moses' punctuation normalization before SentencePiece):
/// typographic quotes become `"` and `'`, dashes `-`, the ellipsis `...`,
/// and no-break and thin spaces plain spaces; the spaces French puts
/// inside « » go. Without this a sentence that starts with „ or ‘ came
/// back empty (pl, L2) or with invented words (nl).
pub fn normalize_punctuation(text: &str) -> std::borrow::Cow<'_, str> {
    fn mapped(c: char) -> bool {
        matches!(
            c,
            '„' | '“'
                | '”'
                | '‟'
                | '«'
                | '»'
                | '‘'
                | '’'
                | '‚'
                | '‛'
                | '´'
                | '`'
                | '–'
                | '—'
                | '…'
                | '\u{a0}'
                | '\u{2007}'
                | '\u{2009}'
                | '\u{202f}'
        )
    }
    if !text.chars().any(mapped) {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut after_open = false;
    for c in text.chars() {
        let c = match c {
            '\u{a0}' | '\u{2007}' | '\u{2009}' | '\u{202f}' => ' ',
            other => other,
        };
        if after_open && c == ' ' {
            continue;
        }
        after_open = false;
        match c {
            '«' => {
                out.push('"');
                after_open = true;
            }
            '»' => {
                out.truncate(out.trim_end_matches(' ').len());
                out.push('"');
            }
            '„' | '“' | '”' | '‟' => out.push('"'),
            '‘' | '’' | '‚' | '‛' | '´' | '`' => out.push('\''),
            '–' => out.push('-'),
            '—' => out.push_str(" - "),
            '…' => out.push_str("..."),
            other => out.push(other),
        }
    }
    // One space at a time (a dash may have added one beside another).
    let mut collapsed = String::with_capacity(out.len());
    for c in out.chars() {
        if c == ' ' && collapsed.ends_with(' ') {
            continue;
        }
        collapsed.push(c);
    }
    std::borrow::Cow::Owned(collapsed.trim().to_owned())
}

/// Largest safetensors header read for its aliases (real ones: ~30 KB).
const MAX_HEADER: u64 = 16 << 20;
/// Most aliases taken from one header.
const MAX_ALIASES: usize = 64;

/// Tied weights stored once. The current Hugging Face export keeps one of
/// the tied tensors and names the others in the header's metadata, e.g.
/// `"model.shared.weight": "model.decoder.embed_tokens.weight"`. Each
/// alias that names a tensor of the file, and is not one itself, becomes
/// that tensor (other metadata, such as `"format": "pt"`, is ignored).
pub(crate) fn add_tied_aliases(
    file: &Path,
    tensors: &mut HashMap<String, Tensor>,
) -> Result<(), String> {
    use std::io::Read;
    let mut f = std::fs::File::open(file).map_err(|e| e.to_string())?;
    let mut len = [0u8; 8];
    f.read_exact(&mut len).map_err(|e| e.to_string())?;
    let n = u64::from_le_bytes(len);
    if n > MAX_HEADER {
        return Err(format!("header of {n} bytes"));
    }
    let mut header = vec![0u8; n as usize];
    f.read_exact(&mut header).map_err(|e| e.to_string())?;
    let header: serde_json::Value = serde_json::from_slice(&header).map_err(|e| e.to_string())?;
    let Some(meta) = header.get("__metadata__").and_then(|m| m.as_object()) else {
        return Ok(());
    };
    let aliases: Vec<(String, Tensor)> = meta
        .iter()
        .filter(|(alias, _)| !tensors.contains_key(alias.as_str()))
        .filter_map(|(alias, target)| {
            let t = tensors.get(target.as_str()?)?;
            Some((alias.clone(), t.clone()))
        })
        .take(MAX_ALIASES)
        .collect();
    tensors.extend(aliases);
    Ok(())
}

#[cfg(test)]
mod tied_alias_tests {
    use super::*;

    /// A safetensors file: two 2-float tensors and `meta` as metadata.
    fn file(meta: serde_json::Value, name: &str) -> std::path::PathBuf {
        let header = serde_json::json!({
            "model.decoder.embed_tokens.weight": {"dtype": "F32", "shape": [2], "data_offsets": [0, 8]},
            "final_logits_bias": {"dtype": "F32", "shape": [2], "data_offsets": [8, 16]},
            "__metadata__": meta,
        })
        .to_string();
        let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(header.as_bytes());
        for v in [1.0f32, 2.0, 3.0, 4.0] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        let p = std::env::temp_dir().join(format!(
            "ce-own-tied-{}-{name}.safetensors",
            std::process::id()
        ));
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn load(p: &Path) -> HashMap<String, Tensor> {
        let mut t = candle_core::safetensors::load(p, &Device::Cpu).unwrap();
        add_tied_aliases(p, &mut t).unwrap();
        std::fs::remove_file(p).unwrap();
        t
    }

    #[test]
    fn tied_weights_named_in_the_metadata_are_found() {
        let t = load(&file(
            serde_json::json!({
                "model.shared.weight": "model.decoder.embed_tokens.weight",
                "model.encoder.embed_tokens.weight": "model.decoder.embed_tokens.weight",
                "format": "pt",
            }),
            "ok",
        ));
        let shared = t["model.shared.weight"].to_vec1::<f32>().unwrap();
        assert_eq!(shared, [1.0, 2.0]);
        assert!(t.contains_key("model.encoder.embed_tokens.weight"));
        assert!(!t.contains_key("format"), "other metadata is not a tensor");
        assert_eq!(t.len(), 4);
    }

    #[test]
    fn aliases_never_replace_a_tensor_or_point_nowhere() {
        let t = load(&file(
            serde_json::json!({
                // A tensor of the file keeps its own values.
                "final_logits_bias": "model.decoder.embed_tokens.weight",
                // A target that is not in the file adds nothing.
                "model.shared.weight": "missing.weight",
            }),
            "bad",
        ));
        assert_eq!(t["final_logits_bias"].to_vec1::<f32>().unwrap(), [3.0, 4.0]);
        assert!(!t.contains_key("model.shared.weight"));
        assert_eq!(t.len(), 2);
    }

    #[test]
    fn a_file_without_metadata_is_unchanged_and_an_absurd_header_is_refused() {
        let p = std::env::temp_dir().join(format!(
            "ce-own-tied-{}-none.safetensors",
            std::process::id()
        ));
        let header = serde_json::json!({
            "a": {"dtype": "F32", "shape": [1], "data_offsets": [0, 4]},
        })
        .to_string();
        let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
        bytes.extend_from_slice(header.as_bytes());
        bytes.extend_from_slice(&1.0f32.to_le_bytes());
        std::fs::write(&p, &bytes).unwrap();
        assert_eq!(load(&p).len(), 1);
        let huge = std::env::temp_dir().join(format!(
            "ce-own-tied-{}-huge.safetensors",
            std::process::id()
        ));
        let mut bytes = (MAX_HEADER + 1).to_le_bytes().to_vec();
        bytes.extend_from_slice(b"{}");
        std::fs::write(&huge, &bytes).unwrap();
        let mut t = HashMap::new();
        assert!(add_tied_aliases(&huge, &mut t).is_err());
        std::fs::remove_file(&huge).unwrap();
    }
}

#[cfg(test)]
mod punctuation_tests {
    use super::normalize_punctuation as n;

    #[test]
    fn typographic_punctuation_becomes_what_the_models_saw() {
        assert_eq!(
            n("„Dzień dobry”, powiedział."),
            "\"Dzień dobry\", powiedział."
        );
        assert_eq!(n("‘Goedemorgen’, zei hij."), "'Goedemorgen', zei hij.");
        assert_eq!(n("“Hi” – he said…"), "\"Hi\" - he said...");
        assert_eq!(n("Oui — non"), "Oui - non");
        assert_eq!(n("Il a dit : « Bonjour »."), "Il a dit : \"Bonjour\".");
        assert_eq!(n("«\u{202f}Bonjour\u{202f}»"), "\"Bonjour\"");
        assert_eq!(n("10\u{a0}000 Ft"), "10 000 Ft");
        assert_eq!(n("it’s"), "it's");
    }

    #[test]
    fn other_text_is_untouched_and_not_copied() {
        for t in [
            "Hello, world.",
            "Hol van a patika?",
            "東京「駅」",
            "",
            "a - b",
            "\"quoted\"",
        ] {
            assert!(matches!(n(t), std::borrow::Cow::Borrowed(_)), "{t}");
            assert_eq!(n(t), t);
        }
    }
}
