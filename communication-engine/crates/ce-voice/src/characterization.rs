//! Characterization comparison and update (Phase 8.3): deterministic,
//! descriptive and acoustic.
//!
//! **Comparison** ([`compare`]) reports, for each characteristic, how two
//! characterizations differ: values and `b − a` in the shared unit, a
//! unit mismatch, a missing value, or presence on one side only.
//! * Only characterizations from the same analyzer, analyzer version,
//!   implementation kind and schema are compared. Otherwise the
//!   compatibility verdict is returned with no entries.
//! * There is **no aggregate score, threshold or verdict**. A difference
//!   describes how measurements changed, under each side's own measurement
//!   conditions, which it preserves. It is not similarity, verification,
//!   matching or any inference about a person.
//!
//! **Update** ([`update`]) merges a newer characterization into an older
//! compatible one, per characteristic:
//! * a newer numeric value replaces the older one (`replaced`) or adds a
//!   new characteristic (`added`);
//! * a newer unavailable or unsupported value keeps an older numeric value
//!   (`kept_older`);
//! * a characteristic only in the older one is kept (`retained`);
//! * neither side numeric takes the newer status (`no_value`).
//!
//! Each characteristic keeps its own measurement conditions, so a merged
//! characterization can combine values measured on different clips; the
//! conditions show which. Values are never averaged and nothing is
//! invented. The result carries the newer provenance and the newer
//! descriptive labels, is sorted by id, and is validated.

use std::collections::BTreeMap;

use ce_core::CeError;
use ce_core::voice::common::codes;
use ce_core::voice::{
    CHARACTERIZATION_LIMITATIONS, Characteristic, CharacteristicComparison,
    CharacteristicDifference, CharacteristicId, CharacteristicValue, CharacterizationComparison,
    CharacterizationCompatibility, CharacterizationUpdate, UpdateOutcome, VoiceCharacterization,
    characterization_compatibility,
};

fn numeric(v: &CharacteristicValue) -> Option<(f64, ce_core::voice::CharacteristicUnit)> {
    match v {
        CharacteristicValue::Measured { value, unit }
        | CharacteristicValue::Estimated { value, unit, .. } => Some((*value, *unit)),
        CharacteristicValue::Unavailable { .. } | CharacteristicValue::Unsupported => None,
    }
}

fn by_id(c: &VoiceCharacterization) -> BTreeMap<&CharacteristicId, &Characteristic> {
    c.characteristics.iter().map(|ch| (&ch.id, ch)).collect()
}

/// Compare two characterizations (both are validated first).
pub fn compare(
    a: &VoiceCharacterization,
    b: &VoiceCharacterization,
) -> Result<CharacterizationComparison, CeError> {
    a.validate()?;
    b.validate()?;
    let compatibility = characterization_compatibility(a, b);
    let mut entries = Vec::new();
    if compatibility == CharacterizationCompatibility::Compatible {
        let (ma, mb) = (by_id(a), by_id(b));
        let mut ids: Vec<&CharacteristicId> = ma.keys().chain(mb.keys()).copied().collect();
        ids.sort();
        ids.dedup();
        for id in ids {
            let difference = match (ma.get(id), mb.get(id)) {
                (Some(x), Some(y)) => match (numeric(&x.value), numeric(&y.value)) {
                    (Some((va, ua)), Some((vb, ub))) if ua == ub => {
                        CharacteristicDifference::Values {
                            a: va,
                            b: vb,
                            unit: ua,
                            delta: vb - va,
                        }
                    }
                    (Some(_), Some(_)) => CharacteristicDifference::UnitMismatch,
                    (na, nb) => CharacteristicDifference::NotComparable {
                        a_numeric: na.is_some(),
                        b_numeric: nb.is_some(),
                    },
                },
                (Some(_), None) => CharacteristicDifference::OnlyInA,
                (None, Some(_)) => CharacteristicDifference::OnlyInB,
                (None, None) => continue,
            };
            entries.push(CharacteristicComparison {
                id: id.clone(),
                difference,
            });
        }
    }
    let out = CharacterizationComparison {
        compatibility,
        entries,
        limitations: CHARACTERIZATION_LIMITATIONS.to_vec(),
    };
    out.validate()?;
    Ok(out)
}

/// Update `older` with `newer` (see the module rules). Incompatible inputs
/// fail with `voice.incompatible_characterizations`.
pub fn update(
    older: &VoiceCharacterization,
    newer: &VoiceCharacterization,
) -> Result<CharacterizationUpdate, CeError> {
    older.validate()?;
    newer.validate()?;
    if let CharacterizationCompatibility::Incompatible { reasons } =
        characterization_compatibility(older, newer)
    {
        return Err(CeError::invalid_input(
            codes::CHARACTERIZATION_INCOMPATIBLE,
            "characterizations from different analyzers, versions or implementation kinds cannot be merged",
        )
        .with_context("reasons", format!("{reasons:?}")));
    }
    let (mo, mn) = (by_id(older), by_id(newer));
    let mut ids: Vec<&CharacteristicId> = mo.keys().chain(mn.keys()).copied().collect();
    ids.sort();
    ids.dedup();
    let mut characteristics = Vec::with_capacity(ids.len());
    let mut outcomes = Vec::with_capacity(ids.len());
    for id in ids {
        let (kept, outcome) = match (mo.get(id), mn.get(id)) {
            (Some(o), Some(n)) => match (numeric(&o.value), numeric(&n.value)) {
                (_, Some(_)) => ((*n).clone(), UpdateOutcome::Replaced),
                (Some(_), None) => ((*o).clone(), UpdateOutcome::KeptOlder),
                (None, None) => ((*n).clone(), UpdateOutcome::NoValue),
            },
            (None, Some(n)) => ((*n).clone(), UpdateOutcome::Added),
            (Some(o), None) => ((*o).clone(), UpdateOutcome::Retained),
            (None, None) => continue,
        };
        outcomes.push((id.clone(), outcome));
        characteristics.push(kept);
    }
    if characteristics.len() > VoiceCharacterization::MAX_CHARACTERISTICS {
        return Err(CeError::invalid_input(
            codes::CAPACITY_EXHAUSTED,
            "the merged characterization exceeds its bound",
        ));
    }
    let characterization = VoiceCharacterization {
        schema_version: newer.schema_version,
        characteristics,
        labels: newer.labels.clone(),
        provenance: newer.provenance.clone(),
    };
    characterization.validate()?;
    Ok(CharacterizationUpdate {
        characterization,
        outcomes,
    })
}
