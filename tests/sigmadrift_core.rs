#![cfg(feature = "humanize")]

use camoufox::api::input::sigmadrift::{generate, SdConfig};
use sha2::{Digest, Sha256};
use std::{num::NonZeroU64, path::Path};

#[test]
fn core_generate_matches_endpoints() {
    let cfg = SdConfig::default();
    let path = generate((0.0, 0.0), (630.0, 0.0), &cfg, NonZeroU64::new(7).unwrap()).unwrap();
    assert!(path.len() > 2);
    let last = path.last().unwrap();
    assert!((last.x - 630.0).abs() < 25.0);
}

#[test]
fn vendored_header_sha256_pinned() {
    let vendor = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/sigmadrift");
    let manifest = std::fs::read_to_string(vendor.join("VENDORED.md")).unwrap();
    for (file, expected) in [
        (
            "motor_synergy.h",
            "0e74eb418c41b3d358559455a1c5ffae2b39daa0876fda0fc4ae4b3b3893e29f",
        ),
        (
            "LICENSE",
            "98d078dd4549a7873ccc9eca4055513e44132aef9a54405b3109d24bae5663ce",
        ),
    ] {
        let entry = manifest
            .lines()
            .find(|line| line.split_whitespace().nth(1) == Some(file))
            .unwrap();
        assert_eq!(entry.split_whitespace().last().unwrap(), expected);
        let bytes = std::fs::read(vendor.join(file)).unwrap();
        assert_eq!(format!("{:x}", Sha256::digest(bytes)), expected, "{file}");
    }
}
