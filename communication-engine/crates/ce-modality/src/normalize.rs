//! Normalization of OCR adapter output into [`OcrResult`] hypotheses.
//!
//! An adapter reports text, pixel bounds and, when it has them, a
//! confidence on its own scale and a language. Normalization checks each
//! against the frame it read and the session's bounds and converts them
//! to the canonical form: bounds relative to the frame, confidence on
//! [0, 1] with the adapter's declared semantics, canonical language tags.
//! Nothing is guessed: a missing confidence or language stays missing.

use ce_core::error::CeError;
use ce_core::intel::ScoreSemantics;
use ce_core::modality::{
    ConfidenceScale, ModalityLimits, NormalizedRect, OcrRegion, OcrResult, PixelRect, RawOcr, codes,
};
use ce_core::speech::{LanguageTag, Score};

fn invalid(field: &str) -> CeError {
    CeError::invalid_input(codes::INVALID_INPUT, "invalid OCR result")
        .with_context("field", field.to_owned())
}

fn capacity(field: &str) -> CeError {
    CeError::invalid_input(codes::CAPACITY, "an OCR result exceeds a bound")
        .with_context("field", field.to_owned())
}

/// A confidence on `scale` as a [`Score`] on [0, 1].
pub fn confidence(
    value: f32,
    scale: ConfidenceScale,
    semantics: ScoreSemantics,
) -> Result<Score, CeError> {
    if !value.is_finite() {
        return Err(invalid("confidence"));
    }
    let unit = match scale {
        ConfidenceScale::Unit => value,
        ConfidenceScale::Percent => value / 100.0,
    };
    if !(0.0..=1.0).contains(&unit) {
        return Err(invalid("confidence"));
    }
    if semantics == ScoreSemantics::Binary && unit != 0.0 && unit != 1.0 {
        return Err(invalid("confidence"));
    }
    Ok(Score {
        value: unit,
        semantics,
    })
}

/// `bounds` relative to a `width` × `height` frame, or an error when they
/// are empty or leave it.
pub fn normalize_rect(
    bounds: PixelRect,
    width: u32,
    height: u32,
) -> Result<NormalizedRect, CeError> {
    let fits = |o: u32, l: u32, max: u32| l > 0 && u64::from(o) + u64::from(l) <= u64::from(max);
    if width == 0
        || height == 0
        || !fits(bounds.x, bounds.width, width)
        || !fits(bounds.y, bounds.height, height)
    {
        return Err(invalid("bounds"));
    }
    // Frame sides are at most 65 535 pixels: exact in f32 after division.
    #[allow(clippy::cast_precision_loss)]
    let r = |v: u32, of: u32| v as f32 / of as f32;
    Ok(NormalizedRect {
        x: r(bounds.x, width),
        y: r(bounds.y, height),
        width: r(bounds.width, width),
        height: r(bounds.height, height),
    })
}

fn language(tag: Option<&str>) -> Result<Option<LanguageTag>, CeError> {
    tag.map(|t| LanguageTag::parse(t).map_err(|_| invalid("language")))
        .transpose()
}

/// Normalize `raw`, read from a `width` × `height` frame, within `limits`.
/// `latency_ns` is left to the caller.
pub fn normalize(
    raw: &RawOcr,
    width: u32,
    height: u32,
    limits: &ModalityLimits,
) -> Result<OcrResult, CeError> {
    if raw.regions.len() > limits.max_regions as usize {
        return Err(capacity("regions"));
    }
    let mut regions = Vec::with_capacity(raw.regions.len());
    for r in &raw.regions {
        if r.text.trim().is_empty() {
            return Err(invalid("regions.text"));
        }
        if r.text.len() > limits.max_region_bytes as usize {
            return Err(capacity("regions.text"));
        }
        regions.push(OcrRegion {
            text: r.text.clone(),
            bounds: normalize_rect(r.bounds, width, height)?,
            pixels: r.bounds,
            confidence: r
                .confidence
                .map(|c| confidence(c, raw.scale, raw.semantics))
                .transpose()?,
            language: language(r.language.as_deref())?,
        });
    }
    Ok(OcrResult {
        frame: raw.frame,
        regions,
        confidence: raw
            .confidence
            .map(|c| confidence(c, raw.scale, raw.semantics))
            .transpose()?,
        language: language(raw.language.as_deref())?,
        latency_ns: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ce_core::modality::{FrameKey, RawRegion, SourceId};

    fn raw(regions: Vec<RawRegion>) -> RawOcr {
        RawOcr {
            frame: FrameKey {
                source: SourceId(1),
                item: 3,
            },
            regions,
            scale: ConfidenceScale::Percent,
            semantics: ScoreSemantics::HeuristicConfidence,
            confidence: Some(80.0),
            language: Some("EN-us".to_owned()),
        }
    }

    fn region(text: &str, x: u32, w: u32) -> RawRegion {
        RawRegion {
            text: text.to_owned(),
            bounds: PixelRect {
                x,
                y: 10,
                width: w,
                height: 20,
            },
            confidence: Some(50.0),
            language: None,
        }
    }

    fn code(e: CeError) -> (String, String) {
        let f = e
            .context()
            .iter()
            .find(|c| c.key == "field")
            .map(|c| c.value.clone())
            .unwrap_or_default();
        (e.code().to_owned(), f)
    }

    #[test]
    fn bounds_scale_and_language_are_made_canonical() {
        let l = ModalityLimits::default();
        let r = normalize(&raw(vec![region("EXIT", 100, 50)]), 200, 100, &l).unwrap();
        let g = &r.regions[0];
        assert_eq!(
            g.bounds,
            NormalizedRect {
                x: 0.5,
                y: 0.1,
                width: 0.25,
                height: 0.2
            }
        );
        assert_eq!(g.confidence.unwrap().value, 0.5);
        assert_eq!(g.language, None);
        assert_eq!(r.confidence.unwrap().value, 0.8);
        assert_eq!(r.language.unwrap().as_str(), "en-US");
        // Nothing found is a result too.
        assert!(
            normalize(&raw(vec![]), 200, 100, &l)
                .unwrap()
                .regions
                .is_empty()
        );
    }

    #[test]
    fn what_does_not_fit_the_frame_or_the_bounds_is_refused() {
        let l = ModalityLimits {
            max_regions: 1,
            max_region_bytes: 8,
            ..ModalityLimits::default()
        };
        let inv = codes::INVALID_INPUT.to_owned();
        let cap = codes::CAPACITY.to_owned();
        let bad = |rs, w| code(normalize(&raw(rs), w, 100, &l).unwrap_err());
        assert_eq!(
            bad(vec![region("A", 190, 20)], 200),
            (inv.clone(), "bounds".into())
        );
        assert_eq!(
            bad(vec![region("A", 0, 0)], 200),
            (inv.clone(), "bounds".into())
        );
        assert_eq!(
            bad(vec![region(" ", 0, 5)], 200),
            (inv.clone(), "regions.text".into())
        );
        assert_eq!(
            bad(vec![region("123456789", 0, 5)], 200),
            (cap.clone(), "regions.text".into())
        );
        assert_eq!(
            bad(vec![region("A", 0, 5), region("B", 0, 5)], 200),
            (cap, "regions".into())
        );
        let mut r = raw(vec![]);
        r.language = Some("not a tag".into());
        assert_eq!(
            code(normalize(&r, 200, 100, &l).unwrap_err()),
            (inv.clone(), "language".into())
        );
        for (v, scale, sem) in [
            (
                f32::NAN,
                ConfidenceScale::Unit,
                ScoreSemantics::HeuristicConfidence,
            ),
            (
                1.5,
                ConfidenceScale::Unit,
                ScoreSemantics::HeuristicConfidence,
            ),
            (
                101.0,
                ConfidenceScale::Percent,
                ScoreSemantics::HeuristicConfidence,
            ),
            (
                -1.0,
                ConfidenceScale::Percent,
                ScoreSemantics::HeuristicConfidence,
            ),
            (0.5, ConfidenceScale::Unit, ScoreSemantics::Binary),
        ] {
            assert_eq!(
                code(confidence(v, scale, sem).unwrap_err()),
                (inv.clone(), "confidence".into())
            );
        }
        assert_eq!(
            confidence(100.0, ConfidenceScale::Percent, ScoreSemantics::Binary)
                .unwrap()
                .value,
            1.0
        );
    }
}
