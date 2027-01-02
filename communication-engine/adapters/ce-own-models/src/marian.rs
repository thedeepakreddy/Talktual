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
            let tensors = candle_core::safetensors::load(dir.join("model.safetensors"), &device)
                .map_err(|e| {
                    load_error("model.safetensors is not readable")
                        .with_context("detail", e.to_string())
                })?;
            VarBuilder::from_tensors(tensors, DType::F32, &device)
        } else {
            let bin = dir.join("pytorch_model.bin");
            let unreadable = |e: &dyn std::fmt::Display| {
                load_error("pytorch_model.bin is not readable").with_context("detail", e.to_string())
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
        let ids = self.encode(text)?;
        let max_out = (2 * ids.len() + 16).min(MAX_OUTPUT_TOKENS);
        self.model.reset_kv_cache();
        let input = Tensor::new(ids.as_slice(), &self.device)
            .and_then(|t| t.unsqueeze(0))
            .map_err(run_error)?;
        let encoded = self
            .model
            .encoder()
            .forward(&input, 0)
            .map_err(run_error)?;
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
