//! Record sealing and verification (non-cryptographic, plan D-06).

use ce_core::memory::{
    INTEGRITY_ALGORITHM, IntegrityFailure, MEMORY_SCHEMA_VERSION, RecordIntegrity, TimelineEvent,
};
use ce_core::voice::common::fingerprint;

/// Canonical JSON of a record (field order is the struct's; maps are
/// ordered).
pub fn canonical(record: &TimelineEvent) -> String {
    serde_json::to_string(record).unwrap_or_default()
}

/// The digest of a record, computed with an empty digest field.
pub fn digest(record: &TimelineEvent) -> String {
    let mut copy = record.clone();
    copy.integrity.digest.clear();
    fingerprint(&canonical(&copy))
}

/// Fill in a record's integrity metadata.
pub fn seal(record: &mut TimelineEvent) {
    record.integrity = RecordIntegrity {
        algorithm: INTEGRITY_ALGORITHM.to_owned(),
        cryptographic: false,
        digest: String::new(),
    };
    record.integrity.digest = digest(record);
}

/// Check a record read back from the store.
///
/// Migration policy: records carry [`MEMORY_SCHEMA_VERSION`]; a record of
/// any other version is refused (`unsupported_schema`), never
/// reinterpreted. This build reads version 1 only.
pub fn verify(record: &TimelineEvent) -> Result<(), IntegrityFailure> {
    if record.schema_version != MEMORY_SCHEMA_VERSION {
        return Err(IntegrityFailure::UnsupportedSchema);
    }
    if record.integrity.algorithm != INTEGRITY_ALGORITHM
        || record.integrity.digest != digest(record)
    {
        return Err(IntegrityFailure::DigestMismatch);
    }
    Ok(())
}
