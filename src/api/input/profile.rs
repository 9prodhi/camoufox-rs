//! Validated timing profiles for human-like input.

use super::sigmadrift::{SdConfig, MIN_TARGET_WIDTH};
use std::{fmt, path::Path};

/// A log-normal duration in milliseconds, sampled with a standard normal draw.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LogNormalMs {
    pub median: f64,
    pub sigma: f64,
}

impl LogNormalMs {
    pub fn sample(&self, rng: &mut impl FnMut() -> f64) -> f64 {
        self.median * (self.sigma * rng()).exp()
    }
}

/// Movement and timing parameters. Omitted JSON fields retain their defaults.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HumanProfile {
    pub fitts_a_ms: f64,
    pub fitts_b_ms: f64,
    pub target_width_px: f64,
    pub click_hold: LogNormalMs,
    pub key_hold: LogNormalMs,
    pub key_gap: LogNormalMs,
    pub shift_lead: LogNormalMs,
    pub wheel_gap: LogNormalMs,
    pub settle_before_press: LogNormalMs,
}

impl Default for HumanProfile {
    fn default() -> Self {
        Self {
            fitts_a_ms: 100.0,
            fitts_b_ms: 187.0,
            target_width_px: 20.0,
            click_hold: LogNormalMs {
                median: 95.0,
                sigma: 0.30,
            },
            key_hold: LogNormalMs {
                median: 90.0,
                sigma: 0.25,
            },
            key_gap: LogNormalMs {
                median: 170.0,
                sigma: 0.45,
            },
            shift_lead: LogNormalMs {
                median: 40.0,
                sigma: 0.30,
            },
            wheel_gap: LogNormalMs {
                median: 45.0,
                sigma: 0.35,
            },
            settle_before_press: LogNormalMs {
                median: 60.0,
                sigma: 0.40,
            },
        }
    }
}

/// Reading, decoding or validating a humanized input profile failed.
#[derive(Debug)]
pub enum ProfileError {
    Io(String),
    Parse(String),
    Invalid(String),
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, detail) = match self {
            Self::Io(detail) => ("io", detail),
            Self::Parse(detail) => ("parse", detail),
            Self::Invalid(detail) => ("invalid", detail),
        };
        write!(f, "humanize profile {kind}: {detail}")
    }
}

impl std::error::Error for ProfileError {}

impl HumanProfile {
    /// Read a JSON profile, apply defaults and validate all parameters.
    pub fn load(path: &Path) -> Result<Self, ProfileError> {
        let json = std::fs::read_to_string(path).map_err(|e| ProfileError::Io(e.to_string()))?;
        let profile: Self =
            serde_json::from_str(&json).map_err(|e| ProfileError::Parse(e.to_string()))?;
        profile.validate()?;
        Ok(profile)
    }

    pub fn validate(&self) -> Result<(), ProfileError> {
        for (name, value, min) in [
            ("fitts_a_ms", self.fitts_a_ms, 0.0),
            ("fitts_b_ms", self.fitts_b_ms, 0.0),
            ("target_width_px", self.target_width_px, MIN_TARGET_WIDTH),
        ] {
            if !value.is_finite() || !(min..=10_000.0).contains(&value) {
                return Err(ProfileError::Invalid(format!(
                    "{name} must be finite and in [{min}, 10000]"
                )));
            }
        }
        for (name, timing) in [
            ("click_hold", self.click_hold),
            ("key_hold", self.key_hold),
            ("key_gap", self.key_gap),
            ("shift_lead", self.shift_lead),
            ("wheel_gap", self.wheel_gap),
            ("settle_before_press", self.settle_before_press),
        ] {
            if !timing.median.is_finite() || timing.median <= 0.0 || timing.median > 5000.0 {
                return Err(ProfileError::Invalid(format!(
                    "{name}.median must be finite and in (0, 5000]"
                )));
            }
            if !timing.sigma.is_finite() || !(0.0..=2.0).contains(&timing.sigma) {
                return Err(ProfileError::Invalid(format!(
                    "{name}.sigma must be finite and in [0, 2]"
                )));
            }
        }
        Ok(())
    }

    /// Use this profile's Fitts parameters and the supplied effective target width.
    ///
    /// # Panics
    /// Panics if the resulting configuration fails `SdConfig::validate`.
    pub fn sd_config(&self, target_width_px: f64) -> SdConfig {
        let config = SdConfig {
            fitts_a: self.fitts_a_ms,
            fitts_b: self.fitts_b_ms,
            target_width: target_width_px,
            ..SdConfig::default()
        };
        config
            .validate()
            .expect("invalid humanize SigmaDrift configuration");
        config
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    type ScalarField = fn(&mut HumanProfile) -> &mut f64;
    type TimingField = fn(&mut HumanProfile) -> &mut LogNormalMs;

    fn load_json(json: &str) -> Result<HumanProfile, ProfileError> {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(json.as_bytes()).unwrap();
        HumanProfile::load(file.path())
    }

    #[test]
    fn default_profile_is_valid() {
        let profile = HumanProfile::default();
        assert!(profile.validate().is_ok());
        assert_eq!(
            serde_json::to_value(&profile).unwrap(),
            serde_json::json!({
                "fitts_a_ms": 100.0,
                "fitts_b_ms": 187.0,
                "target_width_px": 20.0,
                "click_hold": {"median": 95.0, "sigma": 0.30},
                "key_hold": {"median": 90.0, "sigma": 0.25},
                "key_gap": {"median": 170.0, "sigma": 0.45},
                "shift_lead": {"median": 40.0, "sigma": 0.30},
                "wheel_gap": {"median": 45.0, "sigma": 0.35},
                "settle_before_press": {"median": 60.0, "sigma": 0.40}
            })
        );
    }

    #[test]
    fn default_mt_at_630_20_is_about_1_2s() {
        let profile = HumanProfile::default();
        let observed_ms = (profile.fitts_a_ms
            + profile.fitts_b_ms * (630.0 / profile.target_width_px + 1.0).log2())
            * 1.15;
        assert!((1100.0..=1300.0).contains(&observed_ms), "{observed_ms}");
    }

    #[test]
    fn rejects_nan_and_negative() {
        let mut profile = HumanProfile {
            fitts_b_ms: -1.0,
            ..HumanProfile::default()
        };
        assert!(matches!(profile.validate(), Err(ProfileError::Invalid(_))));

        profile = HumanProfile::default();
        profile.key_gap.median = f64::NAN;
        assert!(matches!(profile.validate(), Err(ProfileError::Invalid(_))));

        profile = HumanProfile::default();
        profile.key_gap.sigma = 2.01;
        assert!(matches!(profile.validate(), Err(ProfileError::Invalid(_))));
    }

    #[test]
    fn unknown_field_is_parse_error() {
        assert!(matches!(
            load_json(r#"{"fitts_c_ms": 50}"#),
            Err(ProfileError::Parse(_))
        ));
    }

    #[test]
    fn missing_file_is_io_error() {
        let directory = tempfile::tempdir().unwrap();
        assert!(matches!(
            HumanProfile::load(&directory.path().join("missing.json")),
            Err(ProfileError::Io(_))
        ));
    }

    #[test]
    fn partial_json_uses_defaults() {
        assert_eq!(
            load_json(r#"{"fitts_a_ms": 50}"#).unwrap(),
            HumanProfile {
                fitts_a_ms: 50.0,
                ..HumanProfile::default()
            }
        );
    }

    #[test]
    fn load_distinguishes_parse_errors_from_invalid_profiles() {
        assert!(matches!(load_json("{"), Err(ProfileError::Parse(_))));
        assert!(matches!(
            load_json(r#"{"fitts_b_ms": -1}"#),
            Err(ProfileError::Invalid(_))
        ));
        assert!(matches!(
            load_json(r#"{"key_hold": {"median": 0, "sigma": 0.25}}"#),
            Err(ProfileError::Invalid(_))
        ));
    }

    #[test]
    fn validates_all_scalar_bounds_and_finiteness() {
        let cases: [(&str, ScalarField, f64); 3] = [
            ("fitts_a_ms", |p| &mut p.fitts_a_ms, 0.0),
            ("fitts_b_ms", |p| &mut p.fitts_b_ms, 0.0),
            (
                "target_width_px",
                |p| &mut p.target_width_px,
                MIN_TARGET_WIDTH,
            ),
        ];
        for (name, field, min) in cases {
            for valid in [min, 10_000.0] {
                let mut profile = HumanProfile::default();
                *field(&mut profile) = valid;
                assert!(profile.validate().is_ok(), "{name} = {valid}");
            }
            for invalid in [
                min - 0.01,
                10_000.01,
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ] {
                let mut profile = HumanProfile::default();
                *field(&mut profile) = invalid;
                assert!(
                    matches!(profile.validate(), Err(ProfileError::Invalid(_))),
                    "{name} = {invalid}"
                );
            }
        }
    }

    #[test]
    fn validates_every_timing_distribution() {
        let cases: [(&str, TimingField); 6] = [
            ("click_hold", |p| &mut p.click_hold),
            ("key_hold", |p| &mut p.key_hold),
            ("key_gap", |p| &mut p.key_gap),
            ("shift_lead", |p| &mut p.shift_lead),
            ("wheel_gap", |p| &mut p.wheel_gap),
            ("settle_before_press", |p| &mut p.settle_before_press),
        ];
        for (name, field) in cases {
            for (median, sigma) in [(0.001, 0.0), (5000.0, 2.0)] {
                let mut profile = HumanProfile::default();
                *field(&mut profile) = LogNormalMs { median, sigma };
                assert!(profile.validate().is_ok(), "{name} = {median}, {sigma}");
            }
            for median in [
                0.0,
                -1.0,
                5000.01,
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ] {
                let mut profile = HumanProfile::default();
                field(&mut profile).median = median;
                assert!(
                    matches!(profile.validate(), Err(ProfileError::Invalid(_))),
                    "{name}.median = {median}"
                );
            }
            for sigma in [-0.01, 2.01, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                let mut profile = HumanProfile::default();
                field(&mut profile).sigma = sigma;
                assert!(
                    matches!(profile.validate(), Err(ProfileError::Invalid(_))),
                    "{name}.sigma = {sigma}"
                );
            }
        }
    }

    #[test]
    fn sample_uses_the_supplied_standard_normal_draw() {
        let distribution = LogNormalMs {
            median: 100.0,
            sigma: 0.5,
        };
        let mut draws = [-2.0, 0.0, 2.0].into_iter();
        let mut rng = || draws.next().unwrap();
        for expected in [36.787944117144235, 100.0, 271.8281828459045] {
            assert!((distribution.sample(&mut rng) - expected).abs() < 1e-10);
        }
        assert_eq!(draws.next(), None);
        assert_eq!(
            LogNormalMs {
                median: 95.0,
                sigma: 0.0
            }
            .sample(&mut || -3.0),
            95.0
        );
    }

    #[test]
    fn sd_config_overrides_only_fitts_parameters_and_target_width() {
        let profile = HumanProfile {
            fitts_a_ms: 50.0,
            fitts_b_ms: 250.0,
            target_width_px: 40.0,
            ..HumanProfile::default()
        };
        let config = profile.sd_config(8.0);
        assert_eq!(
            config,
            SdConfig {
                fitts_a: 50.0,
                fitts_b: 250.0,
                target_width: 8.0,
                ..SdConfig::default()
            }
        );
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn profile_json_round_trip_preserves_custom_parameters() {
        let profile = HumanProfile {
            fitts_a_ms: 75.0,
            key_gap: LogNormalMs {
                median: 125.0,
                sigma: 0.8,
            },
            ..HumanProfile::default()
        };
        let json = serde_json::to_string(&profile).unwrap();
        assert_eq!(load_json(&json).unwrap(), profile);
    }

    #[test]
    fn error_display_includes_kind_and_detail() {
        for (error, expected) in [
            (
                ProfileError::Io("missing file".into()),
                "humanize profile io: missing file",
            ),
            (
                ProfileError::Parse("unknown field".into()),
                "humanize profile parse: unknown field",
            ),
            (
                ProfileError::Invalid("bad median".into()),
                "humanize profile invalid: bad median",
            ),
        ] {
            assert_eq!(error.to_string(), expected);
        }
    }
}
