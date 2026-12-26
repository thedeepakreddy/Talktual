import sys, re
root = sys.argv[1]; m = sys.argv[2]
P = root + "/crates/ce-voice/src/lifecycle/profiles.rs"
MOD = root + "/crates/ce-voice/src/lifecycle/mod.rs"
def sub(path, old, new, count=1, region=None):
    s = open(path).read()
    if region:
        a = s.index(region[0]); b = s.index(region[1], a)
        seg = s[a:b]
        assert seg.count(old) >= 1, (m, "region miss")
        seg = seg.replace(old, new, count)
        s = s[:a] + seg + s[b:]
    else:
        assert s.count(old) == 1, (m, s.count(old))
        s = s.replace(old, new)
    open(path, "w").write(s)
if m == "M1":  # remove F-1 verification in refresh
    sub(P, """            let verified = match self.verify(rec) {
                Ok(v) => v,
                Err(e) => return Err(self.block_integrity(st, corr, id, &e)),
            };
            let rec = verified.into_inner();
""", "            let _ = id;\n")
elif m == "M7":  # refresh verifies metadata only
    sub(P, "let verified = match self.verify(rec) {", "let verified = match self.check_metadata(&rec).map(|_| Verified(rec)) {")
elif m == "M2":  # release commit lock before comparator
    sub(P, """        let outcome = self.comparator.compare(stored, probe, max)?;
        // 9. Audit (no score, no reasons, no values).
        audit_compared(&mut st);""", """        drop(st);
        let outcome = self.comparator.compare(stored, probe, max)?;
        let mut st = self.lock()?;
        audit_compared(&mut st);""")
elif m == "M4":  # revoke drops lock between grant put and erasure
    sub(MOD, """            st.grants.put(g).map_err(|e| store_failed(&e))?;
        }
        let erasure = self.run_erasure(""", """            st.grants.put(g).map_err(|e| store_failed(&e))?;
        }
        drop(st);
        let mut st = self.lock()?;
        let erasure = self.run_erasure(""")
elif m == "M5":  # skip stored-value integrity before compare
    sub(P, """        if let Err(e) = self.check_values(&rec) {
            return Err(self.integrity_failed(&mut st, ctx, id, &e));
        }
        // 8. Delegate.""", "        // 8. Delegate.")
elif m == "M6":  # drop the extract_representation requirement in compare
    sub(P, "VoiceScope::ExtractRepresentation,", "VoiceScope::Compare,", region=("pub fn compare_with_profile", "// 2–3."))
elif m == "M10":  # update holds the commit lock during analysis
    sub(P, "        // Phase B: analyse (no commit lock held).\n", "        let hold = self.lock()?;\n")
    sub(P, "        // Phase C: validate, recheck, compare-and-swap.\n", "        drop(hold);\n")
elif m == "M14":  # suppress legitimate suspension (never suspend)
    sub(P, "if rec.profile.status == ProfileStatus::Active && anchor_status != Some(GrantStatus::Active)", "if false && rec.profile.status == ProfileStatus::Active && anchor_status != Some(GrantStatus::Active)")
elif m == "M15":  # swallow verification failure: no block, no write, no error
    sub(P, "Err(e) => return Err(self.block_integrity(st, corr, id, &e)),", "Err(_) => { let _ = id; return Ok(None); }")
elif m == "M16":  # sweep aborts on an integrity failure
    sub(P, "Err(e) if e.code() == codes::INTEGRITY_MISMATCH => continue,\n", "")
elif m == "M11":  # compare: full value check skipped AND refresh writes unverified (pre-remediation 9cb78e5 refresh)
    pass
else:
    raise SystemExit("unknown " + m)
print("applied", m)
