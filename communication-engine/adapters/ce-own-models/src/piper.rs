//! Piper voice files (`rhasspy/piper-voices`) for sherpa-onnx.
//!
//! An upstream voice is `<id>.onnx` plus `<id>.onnx.json`. sherpa-onnx
//! reads a voice's settings from metadata inside the ONNX file and its
//! symbols from a tokens file; upstream files have neither. [`prepare`]
//! writes both once, next to the originals: `<id>.sherpa.onnx` (the same
//! model with the metadata appended) and `<id>.tokens.txt`.
//!
//! At run time [`PiperConfig::codepoints`] turns espeak-ng phonemes into
//! what the voice was trained on: NFD-decomposed codepoints (German `ç`
//! is `c` + U+0327) for voices whose symbols include combining marks
//! (Piper 1.0 and later decompose), the phonemes as espeak-ng writes them
//! for older voices without such marks (Piper 0.2: their `ç` is one
//! symbol, and decomposing would leave a bare `c`), with the voice's vowel
//! clusters (diphthongs such as `aɪ`, Piper 1.5 voices) merged into one
//! symbol each. sherpa-onnx maps
//! one codepoint to one id, so each cluster is given a private-use
//! codepoint (from U+E000, in id order) in the tokens file.
//!
//! The inference settings (`noise_scale`, `noise_w`, `length_scale`) are
//! the voice's own.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use ce_core::{CeError, ErrorCategory};
use serde::Deserialize;

use crate::catalog::{Catalog, Voice};

/// First private-use codepoint given to a vowel cluster.
const CLUSTER_BASE: u32 = 0xE000;
/// Private-use range (no voice symbol may be in it).
const PRIVATE_USE: std::ops::RangeInclusive<u32> = 0xE000..=0xF8FF;
/// Combining Diacritical Marks, the block espeak-ng's IPA marks come from.
const COMBINING_MARKS: std::ops::RangeInclusive<u32> = 0x0300..=0x036F;
/// Most speakers accepted in one model.
const MAX_SPEAKERS: u32 = 10_000;
/// Largest id accepted in a phoneme map.
const MAX_ID: i64 = 100_000;
/// Largest voice config read, bytes.
const MAX_CONFIG_BYTES: u64 = 1 << 20;
/// Top-level ONNX `ModelProto` fields used here.
const FIELD_GRAPH: u64 = 7;
const FIELD_METADATA: u64 = 14;

#[derive(Deserialize)]
struct RawConfig {
    audio: RawAudio,
    espeak: RawEspeak,
    #[serde(default)]
    phoneme_type: Option<String>,
    num_speakers: u32,
    #[serde(default)]
    inference: RawInference,
    phoneme_id_map: BTreeMap<String, Vec<i64>>,
    #[serde(default)]
    vowel_clusters: Vec<Vec<String>>,
    #[serde(default)]
    language: Option<RawLanguage>,
}

#[derive(Deserialize)]
struct RawAudio {
    sample_rate: u32,
}

#[derive(Deserialize)]
struct RawEspeak {
    voice: String,
}

#[derive(Deserialize)]
#[serde(default)]
struct RawInference {
    noise_scale: f32,
    length_scale: f32,
    noise_w: f32,
}

impl Default for RawInference {
    // Piper's defaults.
    fn default() -> Self {
        Self {
            noise_scale: 0.667,
            length_scale: 1.0,
            noise_w: 0.8,
        }
    }
}

#[derive(Deserialize)]
struct RawLanguage {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    name_english: Option<String>,
}

/// A Piper voice's settings (from `<id>.onnx.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct PiperConfig {
    /// Native sample rate.
    pub sample_rate: u32,
    /// espeak-ng voice the model was trained with.
    pub espeak_voice: String,
    /// Speakers in the model.
    pub num_speakers: u32,
    /// Language name for the metadata (English name, else the code).
    pub language: String,
    /// Inference noise.
    pub noise_scale: f32,
    /// Inference duration noise.
    pub noise_w: f32,
    /// Inference length scale (1 = as trained).
    pub length_scale: f32,
    /// Whether phonemes are NFD-decomposed first (the voice has combining
    /// marks among its symbols).
    decompose: bool,
    /// Symbol → id; a cluster's symbol is its private-use codepoint.
    tokens: BTreeMap<char, i64>,
    /// Cluster (as codepoints) → its private-use codepoint, longest first.
    clusters: Vec<(Vec<char>, char)>,
}

fn config_error(message: &'static str) -> CeError {
    CeError::new(ErrorCategory::InvalidConfig, "own.voice_config", message)
}

impl PiperConfig {
    /// Parse a voice config.
    ///
    /// # Errors
    /// `own.voice_config` if it is not an espeak-ng Piper voice sherpa-onnx
    /// can run: other phonemes, a symbol with several ids, a missing
    /// `_ ^ $`, a cluster without its symbol, a symbol in the private-use
    /// range, or settings out of range.
    pub fn parse(text: &str) -> Result<Self, CeError> {
        let raw: RawConfig = serde_json::from_str(text)
            .map_err(|_| config_error("the voice config is not valid JSON of a Piper voice"))?;
        if raw.phoneme_type.as_deref().is_some_and(|t| t != "espeak") {
            return Err(config_error("the voice does not use espeak-ng phonemes"));
        }
        if !(8_000..=48_000).contains(&raw.audio.sample_rate) {
            return Err(config_error("the voice's sample rate is out of range"));
        }
        let voice_ok = !raw.espeak.voice.is_empty()
            && raw.espeak.voice.len() <= 32
            && raw
                .espeak
                .voice
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !voice_ok {
            return Err(config_error("the voice's espeak-ng voice name is invalid"));
        }
        if !(1..=MAX_SPEAKERS).contains(&raw.num_speakers) {
            return Err(config_error(
                "the voice's number of speakers is out of range",
            ));
        }
        let inference = &raw.inference;
        let scales_ok = [inference.noise_scale, inference.noise_w]
            .iter()
            .all(|v| v.is_finite() && (0.0..=2.0).contains(v))
            && inference.length_scale.is_finite()
            && (0.25..=4.0).contains(&inference.length_scale);
        if !scales_ok {
            return Err(config_error(
                "the voice's inference settings are out of range",
            ));
        }

        // Single-codepoint symbols as they are; the rest get private-use
        // codepoints in id order.
        let mut by_id: Vec<(&str, i64)> = Vec::with_capacity(raw.phoneme_id_map.len());
        for (symbol, ids) in &raw.phoneme_id_map {
            let [id] = ids.as_slice() else {
                return Err(config_error("a voice symbol has more than one id"));
            };
            if !(0..=MAX_ID).contains(id) {
                return Err(config_error("a voice symbol's id is out of range"));
            }
            by_id.push((symbol, *id));
        }
        by_id.sort_by_key(|&(s, id)| (id, s.to_owned()));
        let mut tokens = BTreeMap::new();
        let mut multi_letter = Vec::new();
        for (symbol, id) in by_id {
            let mut chars = symbol.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                if symbol.is_empty() {
                    return Err(config_error("a voice symbol is empty"));
                }
                multi_letter.push((symbol, id));
                continue;
            };
            if PRIVATE_USE.contains(&u32::from(c)) {
                return Err(config_error("a voice symbol is in the private-use range"));
            }
            if (c.is_whitespace() && c != ' ') || c.is_control() {
                return Err(config_error(
                    "a voice symbol is a control or line character",
                ));
            }
            tokens.insert(c, id);
        }
        let mut multi: HashMap<&str, char> = HashMap::new();
        for (cp, (symbol, id)) in (CLUSTER_BASE..=*PRIVATE_USE.end()).zip(&multi_letter) {
            let c = char::from_u32(cp)
                .ok_or_else(|| config_error("the voice has too many multi-letter symbols"))?;
            multi.insert(symbol, c);
            tokens.insert(c, *id);
        }
        if multi.len() < multi_letter.len() {
            return Err(config_error("the voice has too many multi-letter symbols"));
        }
        for marker in ['_', '^', '$'] {
            if !tokens.contains_key(&marker) {
                return Err(config_error("the voice lacks the _ ^ $ symbols"));
            }
        }
        let mut clusters = Vec::with_capacity(raw.vowel_clusters.len());
        for cluster in &raw.vowel_clusters {
            let joined: String = cluster.concat();
            let parts: Vec<char> = joined.chars().collect();
            if cluster.len() < 2 || parts.len() < 2 {
                return Err(config_error("a vowel cluster has fewer than two parts"));
            }
            let c = *multi
                .get(joined.as_str())
                .ok_or_else(|| config_error("a vowel cluster has no symbol of its own"))?;
            clusters.push((parts, c));
        }
        clusters.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        let language = raw
            .language
            .as_ref()
            .and_then(|l| l.name_english.clone().or_else(|| l.code.clone()))
            .filter(|l| !l.is_empty() && l.len() <= 64 && !l.chars().any(char::is_control))
            .unwrap_or_else(|| raw.espeak.voice.clone());
        Ok(Self {
            sample_rate: raw.audio.sample_rate,
            espeak_voice: raw.espeak.voice,
            num_speakers: raw.num_speakers,
            language,
            decompose: tokens
                .keys()
                .any(|c| COMBINING_MARKS.contains(&u32::from(*c))),
            noise_scale: raw.inference.noise_scale,
            noise_w: raw.inference.noise_w,
            length_scale: raw.inference.length_scale,
            tokens,
            clusters,
        })
    }

    /// Read `<model>.json`.
    ///
    /// # Errors
    /// `own.voice_config` if it is missing, too large or invalid.
    pub fn read(path: &Path) -> Result<Self, CeError> {
        let mut file =
            File::open(path).map_err(|_| config_error("the voice config cannot be read"))?;
        let mut text = String::new();
        Read::by_ref(&mut file)
            .take(MAX_CONFIG_BYTES + 1)
            .read_to_string(&mut text)
            .map_err(|_| config_error("the voice config cannot be read"))?;
        if text.len() as u64 > MAX_CONFIG_BYTES {
            return Err(config_error("the voice config is too large"));
        }
        Self::parse(&text)
    }

    /// The tokens file sherpa-onnx reads (`symbol id` per line; the space
    /// symbol is a line with only its id).
    pub fn tokens_text(&self) -> String {
        let mut lines: Vec<(i64, char)> = self.tokens.iter().map(|(&c, &id)| (id, c)).collect();
        lines.sort_unstable();
        let mut out = String::new();
        for (id, c) in lines {
            if c == ' ' {
                out.push_str(&format!(" {id}\n"));
            } else {
                out.push_str(&format!("{c} {id}\n"));
            }
        }
        out
    }

    /// The voice's codepoints for espeak-ng phonemes: NFD-decomposed,
    /// clusters merged, symbols the voice does not have dropped.
    pub fn codepoints(&self, phonemes: &str) -> Vec<i32> {
        let chars: Vec<char> = if self.decompose {
            icu_normalizer::DecomposingNormalizerBorrowed::new_nfd()
                .normalize(phonemes)
                .chars()
                .collect()
        } else {
            phonemes.chars().collect()
        };
        let mut out = Vec::with_capacity(chars.len());
        let mut i = 0;
        while i < chars.len() {
            let rest = &chars[i..];
            if let Some((parts, c)) = self.clusters.iter().find(|(p, _)| rest.starts_with(p)) {
                out.push(*c as i32);
                i += parts.len();
                continue;
            }
            if self.tokens.contains_key(&chars[i]) {
                out.push(chars[i] as i32);
            }
            i += 1;
        }
        out
    }

    /// The metadata sherpa-onnx needs, as a sherpa-onnx voice package has it.
    fn metadata(&self) -> Vec<(&'static str, String)> {
        vec![
            ("model_type", "vits".to_owned()),
            ("comment", "piper".to_owned()),
            ("language", self.language.clone()),
            ("voice", self.espeak_voice.clone()),
            ("has_espeak", "1".to_owned()),
            ("n_speakers", self.num_speakers.to_string()),
            ("sample_rate", self.sample_rate.to_string()),
        ]
    }
}

/// Where a voice's files are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoicePaths {
    /// Upstream model (`<id>.onnx`).
    pub model: PathBuf,
    /// Upstream config (`<id>.onnx.json`).
    pub config: PathBuf,
    /// Prepared model (`<id>.sherpa.onnx`).
    pub sherpa_model: PathBuf,
    /// Prepared tokens (`<id>.tokens.txt`).
    pub tokens: PathBuf,
}

impl VoicePaths {
    /// The paths of `voice` in `catalog`.
    pub fn of(catalog: &Catalog, voice: &Voice) -> Self {
        let dir = catalog.resolve(&voice.path);
        let stem = voice.model.strip_suffix(".onnx").unwrap_or(&voice.model);
        Self {
            model: dir.join(&voice.model),
            config: dir.join(format!("{}.json", voice.model)),
            sherpa_model: dir.join(format!("{stem}.sherpa.onnx")),
            tokens: dir.join(format!("{stem}.tokens.txt")),
        }
    }
}

fn prepare_error(message: &'static str) -> CeError {
    CeError::new(ErrorCategory::InvalidConfig, "own.voice_prepare", message)
}

fn varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn read_varint(r: &mut impl Read) -> Result<Option<u64>, CeError> {
    let mut v = 0u64;
    for i in 0..10 {
        let mut b = [0u8; 1];
        match r.read(&mut b) {
            Ok(0) if i == 0 => return Ok(None),
            Ok(0) => return Err(prepare_error("the model file is truncated")),
            Ok(_) => {}
            Err(_) => return Err(prepare_error("the model file cannot be read")),
        }
        v |= u64::from(b[0] & 0x7f) << (7 * i);
        if b[0] < 0x80 {
            return Ok(Some(v));
        }
    }
    Err(prepare_error("the model file is not an ONNX model"))
}

/// The keys of the metadata entries already in an ONNX model, after
/// checking that its top level is a well-formed `ModelProto` with a graph.
/// Reads only field headers (payloads are skipped).
fn onnx_metadata_keys(path: &Path) -> Result<HashSet<String>, CeError> {
    let mut file = File::open(path).map_err(|_| prepare_error("the voice model cannot be read"))?;
    let len = file
        .metadata()
        .map_err(|_| prepare_error("the voice model cannot be read"))?
        .len();
    let mut keys = HashSet::new();
    let mut graph = false;
    let mut reader = std::io::BufReader::new(&mut file);
    loop {
        let Some(key) = read_varint(&mut reader)? else {
            break;
        };
        let (field, wire) = (key >> 3, key & 7);
        if field == 0 {
            return Err(prepare_error("the model file is not an ONNX model"));
        }
        match wire {
            0 => {
                read_varint(&mut reader)?
                    .ok_or_else(|| prepare_error("the model file is truncated"))?;
            }
            2 => {
                let n = read_varint(&mut reader)?
                    .ok_or_else(|| prepare_error("the model file is truncated"))?;
                let at = reader
                    .stream_position()
                    .map_err(|_| prepare_error("the voice model cannot be read"))?;
                if n > len.saturating_sub(at) {
                    return Err(prepare_error("the model file is truncated"));
                }
                if field == FIELD_GRAPH {
                    graph = true;
                }
                if field == FIELD_METADATA && n <= 4096 {
                    let mut entry = vec![0u8; n as usize];
                    reader
                        .read_exact(&mut entry)
                        .map_err(|_| prepare_error("the model file is truncated"))?;
                    if let Some(k) = entry_key(&entry) {
                        keys.insert(k);
                    }
                } else {
                    reader
                        .seek(SeekFrom::Current(n as i64))
                        .map_err(|_| prepare_error("the voice model cannot be read"))?;
                }
            }
            1 | 5 => {
                let skip = if wire == 1 { 8 } else { 4 };
                reader
                    .seek(SeekFrom::Current(skip))
                    .map_err(|_| prepare_error("the voice model cannot be read"))?;
            }
            _ => return Err(prepare_error("the model file is not an ONNX model")),
        }
    }
    if !graph {
        return Err(prepare_error("the model file has no graph"));
    }
    Ok(keys)
}

/// The key of a `StringStringEntryProto` (field 1).
fn entry_key(entry: &[u8]) -> Option<String> {
    let mut r = entry;
    while !r.is_empty() {
        let key = read_varint(&mut r).ok()??;
        let (field, wire) = (key >> 3, key & 7);
        if wire != 2 {
            return None;
        }
        let n = usize::try_from(read_varint(&mut r).ok()??).ok()?;
        if n > r.len() {
            return None;
        }
        let (value, rest) = r.split_at(n);
        if field == 1 {
            return String::from_utf8(value.to_vec()).ok();
        }
        r = rest;
    }
    None
}

/// Metadata entries as top-level `ModelProto` fields. A protobuf message
/// followed by more fields is the same message with those fields added,
/// so appending these to the model file adds the metadata.
fn metadata_bytes(entries: &[(&str, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (k, v) in entries {
        let mut entry = Vec::new();
        entry.push(0x0a); // field 1 (key), length-delimited
        varint(k.len() as u64, &mut entry);
        entry.extend_from_slice(k.as_bytes());
        entry.push(0x12); // field 2 (value), length-delimited
        varint(v.len() as u64, &mut entry);
        entry.extend_from_slice(v.as_bytes());
        varint((FIELD_METADATA << 3) | 2, &mut out);
        varint(entry.len() as u64, &mut out);
        out.extend_from_slice(&entry);
    }
    out
}

fn write_atomically(
    path: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> Result<(), CeError> {
    let tmp = path.with_extension("partial");
    let result = File::create(&tmp)
        .and_then(|mut f| {
            write(&mut f)?;
            f.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
        return Err(prepare_error("the prepared voice files cannot be written"));
    }
    Ok(())
}

/// Write `<id>.sherpa.onnx` and `<id>.tokens.txt` for `voice` (replacing
/// earlier ones). Metadata the model already has is kept, not repeated.
///
/// # Errors
/// `own.voice_config` for an unusable config (see [`PiperConfig::parse`]),
/// `own.voice_prepare` if the model is not an ONNX model, the config's
/// espeak-ng voice differs from the catalogue's, or a file cannot be
/// read or written.
pub fn prepare(catalog: &Catalog, voice: &Voice) -> Result<VoicePaths, CeError> {
    let paths = VoicePaths::of(catalog, voice);
    let config = PiperConfig::read(&paths.config)?;
    if config.espeak_voice != voice.espeak {
        return Err(prepare_error(
            "the voice config's espeak-ng voice differs from the catalogue's",
        ));
    }
    let existing = onnx_metadata_keys(&paths.model)?;
    let entries: Vec<(&str, String)> = config
        .metadata()
        .into_iter()
        .filter(|(k, _)| !existing.contains(*k))
        .collect();
    let extra = metadata_bytes(&entries);
    write_atomically(&paths.sherpa_model, |out| {
        let mut input = File::open(&paths.model)?;
        std::io::copy(&mut input, out)?;
        out.write_all(&extra)
    })?;
    let tokens = config.tokens_text();
    write_atomically(&paths.tokens, |out| out.write_all(tokens.as_bytes()))?;
    Ok(paths)
}

/// [`prepare`] every voice of the catalogue; returns the voice ids.
///
/// # Errors
/// The first voice that fails (see [`prepare`]), with its id.
pub fn prepare_all(catalog: &Catalog) -> Result<Vec<String>, CeError> {
    let mut done = Vec::with_capacity(catalog.voices.len());
    for voice in &catalog.voices {
        prepare(catalog, voice).map_err(|e| e.with_context("voice", voice.id.clone()))?;
        done.push(voice.id.clone());
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(extra: &str) -> String {
        format!(
            r#"{{"audio":{{"sample_rate":22050}},"espeak":{{"voice":"de"}},"num_speakers":1,
            "phoneme_type":"espeak","inference":{{"noise_scale":0.5,"length_scale":1.0,"noise_w":0.333}},
            "language":{{"code":"de_DE","name_english":"German"}},
            "phoneme_id_map":{{" ":[3],"_":[0],"^":[1],"$":[2],"a":[14],"c":[16],"ç":[40],"ɪ":[74],
              "\u0327":[140],"ˈ":[120],"aɪ":[161],"eɪ":[164],"e":[18]}}{extra}}}"#
        )
    }

    fn with_clusters() -> PiperConfig {
        PiperConfig::parse(&config(r#","vowel_clusters":[["a","ɪ"],["e","ɪ"]]"#)).unwrap()
    }

    #[test]
    fn nfd_and_clusters_become_the_voices_symbols() {
        let c = with_clusters();
        // ç → c + U+0327 (the voice never saw U+00E7 in training).
        assert_eq!(c.codepoints("ç"), vec!['c' as i32, 0x327]);
        // aɪ and eɪ are one symbol each; a lone a or ɪ stays.
        assert_eq!(
            c.codepoints("ˈaɪ eɪa ɪ"),
            vec![
                'ˈ' as i32,
                0xE000,
                ' ' as i32,
                0xE001,
                'a' as i32,
                ' ' as i32,
                'ɪ' as i32
            ]
        );
        // A symbol the voice lacks is dropped.
        assert_eq!(c.codepoints("aX"), vec!['a' as i32]);
    }

    /// Piper 0.2 voices: no combining marks among the symbols, `ç` one
    /// symbol (decomposing would leave a bare `c`).
    fn old_voice() -> PiperConfig {
        PiperConfig::parse(&config("").replace(r#""\u0327":[140],"#, "")).unwrap()
    }

    #[test]
    fn older_voices_without_combining_marks_keep_the_phonemes_as_written() {
        let c = old_voice();
        assert_eq!(c.codepoints("ɪç"), vec!['ɪ' as i32, 'ç' as i32]);
        // An already decomposed ç from espeak-ng: the mark is unknown to
        // the voice and dropped, as Piper 0.2 did.
        assert_eq!(c.codepoints("c\u{327}"), vec!['c' as i32]);
        // Voices with marks decompose (both spellings give the same ids).
        let new = PiperConfig::parse(&config("")).unwrap();
        assert_eq!(new.codepoints("ɪç"), new.codepoints("ɪc\u{327}"));
        assert_eq!(new.codepoints("ɪç"), vec!['ɪ' as i32, 'c' as i32, 0x327]);
        // Empty and unknown-only input.
        assert!(c.codepoints("").is_empty());
        assert!(new.codepoints("XYZ").is_empty());
    }

    #[test]
    fn multi_speaker_voices_parse() {
        let c =
            PiperConfig::parse(&config("").replace(r#""num_speakers":1"#, r#""num_speakers":40"#))
                .unwrap();
        assert_eq!(c.num_speakers, 40);
        assert!(
            c.metadata()
                .iter()
                .any(|(k, v)| *k == "n_speakers" && v == "40")
        );
    }

    #[test]
    fn without_clusters_the_letters_stay_apart() {
        let c = PiperConfig::parse(&config("")).unwrap();
        assert_eq!(c.codepoints("aɪ"), vec!['a' as i32, 'ɪ' as i32]);
    }

    #[test]
    fn tokens_file_is_in_id_order_with_the_space_line() {
        let t = with_clusters().tokens_text();
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(&lines[..4], &["_ 0", "^ 1", "$ 2", " 3"]);
        assert!(lines.contains(&"\u{e000} 161"));
        assert!(lines.contains(&"\u{e001} 164"));
        assert!(lines.contains(&"\u{327} 140"));
    }

    #[test]
    fn settings_come_from_the_voice() {
        let c = with_clusters();
        assert_eq!(
            (c.noise_scale, c.noise_w, c.length_scale),
            (0.5, 0.333, 1.0)
        );
        assert_eq!(
            (c.sample_rate, c.language.as_str(), c.espeak_voice.as_str()),
            (22050, "German", "de")
        );
    }

    #[test]
    fn unusable_configs_are_refused() {
        let bad = [
            config(r#","vowel_clusters":[["o","ʊ"]]"#), // cluster without a symbol
            config("").replace(r#""phoneme_type":"espeak""#, r#""phoneme_type":"text""#),
            config("").replace(r#""a":[14]"#, r#""a":[14,15]"#),
            config("").replace(r#""$":[2],"#, ""),
            config("").replace(r#""num_speakers":1"#, r#""num_speakers":0"#),
            config("").replace(r#""num_speakers":1"#, r#""num_speakers":10001"#),
            config("").replace(r#""num_speakers":1"#, r#""num_speakers":-1"#),
            config("").replace(r#""voice":"de""#, r#""voice":"de;rm""#),
            config("").replace(r#""a":[14]"#, "\"\u{e005}\":[14]"),
            config("").replace("0.333", "9"),
            "{}".to_owned(),
        ];
        for text in bad {
            let e = PiperConfig::parse(&text).unwrap_err();
            assert_eq!(e.code(), "own.voice_config", "{text}");
        }
    }

    /// A minimal ModelProto: ir_version 8, producer, a tiny graph.
    fn fake_model(metadata: &[(&str, String)]) -> Vec<u8> {
        let mut b = vec![0x08, 0x08, 0x12, 0x07];
        b.extend_from_slice(b"pytorch");
        b.extend_from_slice(&[0x3a, 0x03, 0x0a, 0x01, b'g']); // field 7, 3 bytes
        b.extend_from_slice(&metadata_bytes(metadata));
        b
    }

    #[test]
    fn metadata_is_appended_once() {
        let dir = std::env::temp_dir().join(format!("ce-own-piper-{}", std::process::id()));
        fs::create_dir_all(dir.join("v")).unwrap();
        fs::write(
            dir.join("v/x.onnx"),
            fake_model(&[("comment", "piper".into())]),
        )
        .unwrap();
        fs::write(dir.join("v/x.onnx.json"), with_clusters_json()).unwrap();
        let catalog = Catalog::parse(
            r#"{"version":1,"voices":[{"lang":"de","id":"x","path":"v","model":"x.onnx","espeak":"de","licence":"t","credit":"t"}]}"#,
            &dir,
        )
        .unwrap();
        let paths = prepare(&catalog, &catalog.voices[0]).unwrap();
        let keys = onnx_metadata_keys(&paths.sherpa_model).unwrap();
        for k in [
            "model_type",
            "comment",
            "language",
            "voice",
            "has_espeak",
            "n_speakers",
            "sample_rate",
        ] {
            assert!(keys.contains(k), "{k}");
        }
        // "comment" was already there: not repeated.
        let bytes = fs::read(&paths.sherpa_model).unwrap();
        assert_eq!(bytes.windows(7).filter(|w| w == b"comment").count(), 1);
        assert!(bytes.starts_with(&fake_model(&[("comment", "piper".into())])));
        assert_eq!(
            fs::read_to_string(&paths.tokens).unwrap(),
            with_clusters().tokens_text()
        );
        // Again: the same result (prepare replaces its own files).
        let again = prepare(&catalog, &catalog.voices[0]).unwrap();
        assert_eq!(fs::read(&again.sherpa_model).unwrap(), bytes);

        // Not an ONNX model, or the espeak-ng voice disagrees: refused.
        fs::write(dir.join("v/x.onnx"), b"\x08").unwrap();
        assert_eq!(
            prepare(&catalog, &catalog.voices[0]).unwrap_err().code(),
            "own.voice_prepare"
        );
        fs::write(dir.join("v/x.onnx"), [0x08, 0x08]).unwrap();
        assert_eq!(
            prepare(&catalog, &catalog.voices[0]).unwrap_err().code(),
            "own.voice_prepare"
        );
        fs::write(dir.join("v/x.onnx"), fake_model(&[])).unwrap();
        fs::write(
            dir.join("v/x.onnx.json"),
            with_clusters_json().replace(r#""voice":"de""#, r#""voice":"en""#),
        )
        .unwrap();
        assert_eq!(
            prepare(&catalog, &catalog.voices[0]).unwrap_err().code(),
            "own.voice_prepare"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn with_clusters_json() -> String {
        config(r#","vowel_clusters":[["a","ɪ"],["e","ɪ"]]"#)
    }
}
