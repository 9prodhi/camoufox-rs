use camoufox_pbt::sigmadrift::{
    generate, reference_metrics, windmouse, Point, RefMetrics, SdConfig, SdError,
};
use sha2::{Digest, Sha256};
use std::{num::NonZeroU64, path::Path};

fn nz(seed: u64) -> NonZeroU64 {
    NonZeroU64::new(seed).unwrap()
}

fn sha256_hex(path: &str) -> String {
    let bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).unwrap();
    format!("{:x}", Sha256::digest(bytes))
}

#[test]
fn vendored_files_are_unmodified() {
    assert_eq!(
        sha256_hex("vendor/sigmadrift/motor_synergy.h"),
        "0e74eb418c41b3d358559455a1c5ffae2b39daa0876fda0fc4ae4b3b3893e29f"
    );
    assert_eq!(
        sha256_hex("vendor/sigmadrift/LICENSE"),
        "98d078dd4549a7873ccc9eca4055513e44132aef9a54405b3109d24bae5663ce"
    );
}

#[test]
fn default_config_matches_header() {
    let c = SdConfig::default();
    assert_eq!((c.fitts_a, c.fitts_b, c.target_width), (50.0, 150.0, 20.0));
    assert_eq!(
        (c.overshoot_prob, c.sample_dt_mean, c.gamma_shape),
        (0.15, 7.8, 3.5)
    );
    assert_eq!((c.undershoot_min, c.undershoot_max), (0.92, 0.97));
    assert_eq!(c.peak_time_ratio, 0.35);
    assert_eq!((c.primary_sigma_min, c.primary_sigma_max), (0.18, 0.28));
    assert_eq!((c.overshoot_min, c.overshoot_max), (1.02, 1.08));
    assert_eq!(
        (c.correction_sigma_min, c.correction_sigma_max),
        (0.12, 0.20)
    );
    assert_eq!(c.second_correction_prob, 0.25);
    assert_eq!(c.curvature_scale, 0.025);
    assert_eq!((c.ou_theta, c.ou_sigma), (3.5, 1.2));
    assert_eq!((c.tremor_freq_min, c.tremor_freq_max), (8.0, 12.0));
    assert_eq!((c.tremor_amp_min, c.tremor_amp_max), (0.15, 0.55));
    assert_eq!(c.sdn_k, 0.04);
    assert_eq!(c.validate(), Ok(()));
}

#[test]
fn same_nonzero_seed_is_deterministic() {
    let cfg = SdConfig::default();
    let a = generate((0.0, 0.0), (500.0, 300.0), &cfg, nz(7)).unwrap();
    let b = generate((0.0, 0.0), (500.0, 300.0), &cfg, nz(7)).unwrap();
    assert!(a.len() >= 2);
    assert_eq!(a, b);
}

#[test]
fn different_seeds_differ() {
    let cfg = SdConfig::default();
    let a = generate((0.0, 0.0), (500.0, 300.0), &cfg, nz(7)).unwrap();
    let b = generate((0.0, 0.0), (500.0, 300.0), &cfg, nz(8)).unwrap();
    assert_ne!(a, b);
}

#[test]
fn sub_pixel_distance_returns_two_points() {
    let p = generate((10.0, 10.0), (10.5, 10.0), &SdConfig::default(), nz(1)).unwrap();
    assert_eq!(
        p,
        vec![
            Point {
                x: 10.0,
                y: 10.0,
                t: 0.0
            },
            Point {
                x: 10.5,
                y: 10.0,
                t: 50.0
            },
        ]
    );
}

#[test]
fn invalid_inputs_are_rejected_before_ffi() {
    let defaults = SdConfig::default();
    for width in [0.0, -1.0, 0.49, f64::NAN, f64::INFINITY, 1e6 + 1.0] {
        let cfg = SdConfig {
            target_width: width,
            ..defaults
        };
        assert!(matches!(
            generate((0.0, 0.0), (500.0, 300.0), &cfg, nz(1)),
            Err(SdError::InvalidInput(_))
        ));
    }
    for value in [
        1e6 + 1.0,
        -1e6 - 1.0,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        for (start, end) in [
            ((value, 0.0), (500.0, 300.0)),
            ((0.0, value), (500.0, 300.0)),
            ((0.0, 0.0), (value, 300.0)),
            ((0.0, 0.0), (500.0, value)),
        ] {
            assert!(matches!(
                generate(start, end, &defaults, nz(1)),
                Err(SdError::InvalidInput(_))
            ));
            assert!(matches!(
                windmouse(start, end, nz(1)),
                Err(SdError::InvalidInput(_))
            ));
        }
    }

    // Each public field must be checked for finiteness, including fields without bounds.
    let fields: &[fn(&mut SdConfig) -> &mut f64] = &[
        |c| &mut c.fitts_a,
        |c| &mut c.fitts_b,
        |c| &mut c.target_width,
        |c| &mut c.undershoot_min,
        |c| &mut c.undershoot_max,
        |c| &mut c.peak_time_ratio,
        |c| &mut c.primary_sigma_min,
        |c| &mut c.primary_sigma_max,
        |c| &mut c.overshoot_prob,
        |c| &mut c.overshoot_min,
        |c| &mut c.overshoot_max,
        |c| &mut c.correction_sigma_min,
        |c| &mut c.correction_sigma_max,
        |c| &mut c.second_correction_prob,
        |c| &mut c.curvature_scale,
        |c| &mut c.ou_theta,
        |c| &mut c.ou_sigma,
        |c| &mut c.tremor_freq_min,
        |c| &mut c.tremor_freq_max,
        |c| &mut c.tremor_amp_min,
        |c| &mut c.tremor_amp_max,
        |c| &mut c.sdn_k,
        |c| &mut c.sample_dt_mean,
        |c| &mut c.gamma_shape,
    ];
    for field in fields {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut cfg = defaults;
            *field(&mut cfg) = value;
            assert!(matches!(
                generate((0.0, 0.0), (500.0, 300.0), &cfg, nz(1)),
                Err(SdError::InvalidInput(_))
            ));
        }
    }
    for cfg in [
        SdConfig {
            gamma_shape: 0.0,
            ..defaults
        },
        SdConfig {
            gamma_shape: -1.0,
            ..defaults
        },
        SdConfig {
            sample_dt_mean: 0.0,
            ..defaults
        },
        SdConfig {
            sample_dt_mean: -1.0,
            ..defaults
        },
        SdConfig {
            primary_sigma_min: 0.3,
            ..defaults
        },
        SdConfig {
            primary_sigma_min: 0.0,
            ..defaults
        },
        SdConfig {
            primary_sigma_min: -0.1,
            ..defaults
        },
        SdConfig {
            correction_sigma_min: 0.0,
            ..defaults
        },
        SdConfig {
            correction_sigma_min: -0.1,
            ..defaults
        },
        SdConfig {
            correction_sigma_min: 0.3,
            ..defaults
        },
        SdConfig {
            undershoot_min: 1.0,
            ..defaults
        },
        SdConfig {
            overshoot_min: 1.1,
            ..defaults
        },
        SdConfig {
            tremor_freq_min: 13.0,
            ..defaults
        },
        SdConfig {
            tremor_amp_min: 0.6,
            ..defaults
        },
        SdConfig {
            overshoot_prob: -0.1,
            ..defaults
        },
        SdConfig {
            overshoot_prob: 1.1,
            ..defaults
        },
        SdConfig {
            second_correction_prob: -0.1,
            ..defaults
        },
        SdConfig {
            second_correction_prob: 1.1,
            ..defaults
        },
    ] {
        assert!(matches!(
            generate((0.0, 0.0), (500.0, 300.0), &cfg, nz(1)),
            Err(SdError::InvalidInput(_))
        ));
    }
    // Boundary widths and equal range endpoints are valid; keep movement sub-pixel.
    for width in [0.5, 1e6] {
        let cfg = SdConfig {
            target_width: width,
            undershoot_max: defaults.undershoot_min,
            primary_sigma_max: defaults.primary_sigma_min,
            overshoot_max: defaults.overshoot_min,
            correction_sigma_max: defaults.correction_sigma_min,
            tremor_freq_max: defaults.tremor_freq_min,
            tremor_amp_max: defaults.tremor_amp_min,
            overshoot_prob: 0.0,
            second_correction_prob: 1.0,
            ..defaults
        };
        assert!(generate((-1e6, 1e6), (-1e6, 1e6), &cfg, nz(1)).is_ok());
    }
}

#[test]
fn windmouse_reaches_target() {
    let path = windmouse((0.0, 0.0), (400.0, 300.0), nz(3)).unwrap();
    let last = path.last().unwrap();
    assert!((last.x - 400.0).hypot(last.y - 300.0) < 1.0);
    assert_eq!(path, windmouse((0.0, 0.0), (400.0, 300.0), nz(3)).unwrap());
}

#[test]
fn reference_metrics_validates_inputs() {
    let path = [
        Point {
            x: 0.0,
            y: 0.0,
            t: 0.0,
        },
        Point {
            x: 3.0,
            y: 4.0,
            t: 10.0,
        },
    ];
    for width in [0.0, -1.0, 0.49, 1e6 + 1.0, f64::NAN, f64::INFINITY] {
        assert!(matches!(
            reference_metrics(&path, (3.0, 4.0), width, 5.0),
            Err(SdError::InvalidInput(_))
        ));
    }
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for point in [
            Point {
                x: value,
                ..path[0]
            },
            Point {
                y: value,
                ..path[0]
            },
            Point {
                t: value,
                ..path[0]
            },
        ] {
            assert!(matches!(
                reference_metrics(&[point], (3.0, 4.0), 20.0, 5.0),
                Err(SdError::InvalidInput(_))
            ));
        }
    }
    for value in [f64::NAN, f64::INFINITY, 1e6 + 1.0, -1e6 - 1.0] {
        for target in [(value, 0.0), (0.0, value)] {
            assert!(matches!(
                reference_metrics(&path, target, 20.0, 5.0),
                Err(SdError::InvalidInput(_))
            ));
        }
    }
    for dist in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(matches!(
            reference_metrics(&path, (3.0, 4.0), 20.0, dist),
            Err(SdError::InvalidInput(_))
        ));
    }
    let zero = RefMetrics {
        movement_time: 0.0,
        path_length: 0.0,
        straight_distance: 0.0,
        path_efficiency: 0.0,
        peak_speed: 0.0,
        time_to_peak: 0.0,
        num_submovements: 0,
        endpoint_error: 0.0,
        fitts_predicted_mt: 0.0,
    };
    assert_eq!(reference_metrics(&[], (0.0, 0.0), 0.5, 0.0).unwrap(), zero);
    assert_eq!(
        reference_metrics(&path[..1], (-1e6, 1e6), 1e6, 0.0).unwrap(),
        zero
    );
    assert_eq!(
        reference_metrics(&path, (3.0, 4.0), 5.0, 5.0).unwrap(),
        RefMetrics {
            movement_time: 10.0,
            path_length: 5.0,
            straight_distance: 5.0,
            path_efficiency: 1.0,
            peak_speed: 0.5,
            time_to_peak: 10.0,
            num_submovements: 1,
            endpoint_error: 0.0,
            fitts_predicted_mt: 200.0,
        }
    );
}

#[test]
fn generate_rejects_poisoned_output() {
    let defaults = SdConfig::default();
    assert!(generate((0.0, 0.0), (500.0, 300.0), &defaults, nz(1)).is_ok());
    let rejected = [
        SdConfig {
            ou_theta: 1e6,
            ..defaults
        },
        SdConfig {
            ou_sigma: 1e308,
            ..defaults
        },
        SdConfig {
            sdn_k: 1e308,
            ..defaults
        },
        SdConfig {
            ou_theta: -1e3,
            ..defaults
        },
        SdConfig {
            curvature_scale: 1e305,
            ..defaults
        },
    ]
    .map(|cfg| {
        assert_eq!(cfg.validate(), Ok(()));
        matches!(
            generate((0.0, 0.0), (500.0, 300.0), &cfg, nz(1)),
            Err(SdError::InvalidInput(_))
        )
    });
    assert_eq!(rejected, [true; 5]);
}

#[test]
fn validate_rejects_values_that_hang_or_poison_sigmadrift() {
    let defaults = SdConfig::default();
    for cfg in [
        SdConfig {
            fitts_a: 1e15,
            ..defaults
        },
        SdConfig {
            fitts_a: -1.0,
            ..defaults
        },
        SdConfig {
            fitts_b: f64::MAX,
            ..defaults
        },
        SdConfig {
            fitts_b: 10_000.1,
            ..defaults
        },
        SdConfig {
            peak_time_ratio: 0.03,
            ..defaults
        },
        SdConfig {
            peak_time_ratio: 1.01,
            ..defaults
        },
    ] {
        assert!(
            matches!(cfg.validate(), Err(SdError::InvalidInput(_))),
            "configuration should be rejected: {cfg:?}"
        );
    }
    assert_eq!(
        SdConfig {
            fitts_a: 10_000.0,
            fitts_b: 0.0,
            ..defaults
        }
        .validate(),
        Ok(())
    );
    assert_eq!(
        SdConfig {
            peak_time_ratio: 0.031,
            ..defaults
        }
        .validate(),
        Ok(())
    );
}
