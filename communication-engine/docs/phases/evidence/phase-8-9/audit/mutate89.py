"""Independent 8.9 audit mutation probes. Usage: python3 -I mutate89.py <lifecycle-dir> <ID>
Applies one exact-string mutation (each anchor must occur exactly once)."""
import sys, pathlib

COMPARE_EXTRACT = """        self.authorize(
            &mut st,
            ctx,
            VoiceScope::ExtractRepresentation,
            ProfileRequirement::None,
            Some(id),
            true,
        )?;
        // 2–3. Metadata-only load, then refresh."""

MUTATIONS = {
    # A1: comparison no longer requires extract_representation (dual scope dropped)
    "A1": ("profiles.rs", COMPARE_EXTRACT, "        // 2–3. Metadata-only load, then refresh."),
    # A2: profile load skips the record-subject check (same-subject binding)
    "A2": ("profiles.rs", "        if rec.profile.subject != ctx.subject {", "        if false {"),
    # A3: policy skips the session consent check
    "A3": ("policy.rs", "    if !consent.is_granted() {", "    if false {"),
    # A4: policy skips the grant-subject check
    "A4": ("policy.rs", "    if grant.subject != input.ctx.subject {", "    if false {"),
    # A5: refresh writes back without full verification (F-1 regression)
    "A5": ("profiles.rs", "            let verified = match self.verify(rec) {",
           "            let verified = match Ok::<Verified, CeError>(Verified(rec)) {"),
    # A6: comparison skips stored-value integrity before scoring
    "A6": ("profiles.rs", "        if let Err(e) = self.check_values(&rec) {", "        if let Err(e) = Ok::<(), CeError>(()) {"),
    # A7: grant revocation no longer erases anchored profiles
    "A7": ("erasure.rs", "        VoiceErasureTarget::Grant { grant } => rec.anchor == *grant,",
           "        VoiceErasureTarget::Grant { grant } => { let _ = grant; false }"),
    # A8: grant uses are never counted
    "A8": ("mod.rs", "        if admit {", "        if false && admit {"),
    # A9: profile erasure skips the ownership (same-subject) check
    "A9": ("erasure.rs", "                    Ok(Some(rec)) => rec.profile.subject == ctx.subject,",
           "                    Ok(Some(_rec)) => true,"),
}

d = pathlib.Path(sys.argv[1]); mid = sys.argv[2]
f, old, new = MUTATIONS[mid]
p = d / f; s = p.read_text()
n = s.count(old)
assert n == 1, f"{mid}: anchor occurs {n} times in {f}"
p.write_text(s.replace(old, new))
print(f"applied {mid} to {f}")
