import sys, pathlib
root = pathlib.Path(sys.argv[1]); m = sys.argv[2]
def sub(rel, old, new):
    p = root / rel; t = p.read_text()
    assert t.count(old) == 1, (rel, old, t.count(old)); p.write_text(t.replace(old, new))
V = "crates/ce-voice/"
if m == "MUT1":  # DSP/representation constant
    sub(V+"src/representation.rs", "pub const STATS_BAND_HI_HZ: f64 = 7_600.0;", "pub const STATS_BAND_HI_HZ: f64 = 7_500.0;")
elif m == "MUT2":  # quality threshold
    sub(V+"src/quality.rs", "pub const NOISY_SNR_DB: f32 = 15.0;", "pub const NOISY_SNR_DB: f32 = 12.0;")
elif m == "MUT3":  # snapshot one digit
    sub(V+"tests/data/evaluation.snapshot.md", "Lowest within-generator score 0.9972;", "Lowest within-generator score 0.9971;")
elif m == "MUT4":  # policy: drop session-consent check
    p = root/(V+"src/lifecycle/policy.rs"); t = p.read_text()
    old = "return deny(DenyReason::SessionConsentMissing);"
    assert t.count(old) == 1
    p.write_text(t.replace(old, "/* mutated */ let _ = DenyReason::SessionConsentMissing;"))
elif m == "MUT5":  # serde: assert exact equality where rt_wire! is used for the analysis
    sub(V+"tests/serde_roundtrip.rs", "    rt_wire!(&a.analysis);", "    rt!(&a.analysis);")
elif m == "MUT6":  # 8.7 M4: release the lock between grant put and erasure
    sub(V+"src/lifecycle/mod.rs", "            st.grants.put(g).map_err(|e| store_failed(&e))?;\n        }\n        let erasure = self.run_erasure(",
        "            st.grants.put(g).map_err(|e| store_failed(&e))?;\n        }\n        drop(st);\n        let mut st = self.lock()?;\n        let erasure = self.run_erasure(")
elif m == "MUT7":  # comparator claims calibration
    sub(V+"src/similarity.rs", "                calibrated: false,", "                calibrated: true,")
else:
    raise SystemExit("unknown")
print("applied", m)
