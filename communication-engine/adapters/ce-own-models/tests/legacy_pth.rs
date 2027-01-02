//! The legacy checkpoint reader on a tiny fixture in the same layout as
//! OPUS-MT's `pytorch_model.bin` (made by `data/make_legacy_tiny.py`).

use std::path::Path;

use candle_core::Device;
use ce_own_models::legacy_pth;

fn fixture() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/legacy_tiny.bin"
    ))
}

#[test]
fn reads_tensors_and_shared_storage() {
    assert!(!legacy_pth::is_zip(fixture()).unwrap());
    let t = legacy_pth::read(fixture(), &Device::Cpu).unwrap();
    assert_eq!(t.len(), 3);
    let a = t["a.weight"].to_vec2::<f32>().unwrap();
    assert_eq!(a, [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]);
    assert_eq!(t["tied"].to_vec2::<f32>().unwrap(), a);
    assert_eq!(t["b.bias"].to_vec1::<f32>().unwrap(), [0.5, -0.25]);
}

#[test]
fn refuses_damaged_files() {
    let dir = std::env::temp_dir().join(format!("ce-own-legacy-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let good = std::fs::read(fixture()).unwrap();
    // Wrong magic number.
    let mut bad_magic = good.clone();
    bad_magic[5] ^= 0xff;
    // Storage data cut short.
    let cut = good[..good.len() - 3].to_vec();
    for (name, bytes) in [("magic", bad_magic), ("cut", cut), ("empty", Vec::new())] {
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        assert!(legacy_pth::read(&p, &Device::Cpu).is_err(), "{name}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
