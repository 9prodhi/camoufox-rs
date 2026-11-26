//! Calibration from human pointer trials (CSS pixels and milliseconds).

use crate::{
    kinematics::{kinematics, median},
    sigmadrift::{generate, Point, MIN_TARGET_WIDTH},
};
use camoufox::api::input::profile::HumanProfile;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;

/// One successful target acquisition; samples have monotonically increasing times.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Trial {
    pub distance_px: f64,
    pub width_px: f64,
    pub duration_ms: f64,
    #[serde(with = "samples_json")]
    pub samples: Vec<Point>,
}

// Point belongs to core and does not implement serde; keep its wire adapter here.
mod samples_json {
    use super::*;
    #[derive(Serialize, Deserialize)]
    struct Sample {
        x: f64,
        y: f64,
        t: f64,
    }
    pub fn serialize<S: serde::Serializer>(points: &[Point], s: S) -> Result<S::Ok, S::Error> {
        points
            .iter()
            .map(|p| Sample {
                x: p.x,
                y: p.y,
                t: p.t,
            })
            .collect::<Vec<_>>()
            .serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Point>, D::Error> {
        Ok(Vec::<Sample>::deserialize(d)?
            .into_iter()
            .map(|p| Point {
                x: p.x,
                y: p.y,
                t: p.t,
            })
            .collect())
    }
}

/// Ordinary least squares fit, with observed movement time corrected by 1.15.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fit {
    pub fitts_a_ms: f64,
    pub fitts_b_ms: f64,
    pub report_rate_hz: f64,
    pub r2: f64,
}

fn check_trials(trials: &[Trial]) -> Result<(), String> {
    if trials.is_empty() {
        return Err("no trials".into());
    }
    for t in trials {
        if !t.distance_px.is_finite()
            || t.distance_px <= 0.0
            || !t.width_px.is_finite()
            || t.width_px <= 0.0
            || !t.duration_ms.is_finite()
            || t.duration_ms <= 0.0
            || t.samples.len() < 2
            || t.samples
                .iter()
                .any(|p| !p.x.is_finite() || !p.y.is_finite() || !p.t.is_finite())
            || t.samples.windows(2).any(|w| w[1].t <= w[0].t)
        {
            return Err(
                "trials require positive finite geometry/duration and ordered finite samples"
                    .into(),
            );
        }
    }
    Ok(())
}

pub fn fit(trials: &[Trial]) -> Result<Fit, String> {
    check_trials(trials)?;
    let xy: Vec<_> = trials
        .iter()
        .map(|t| {
            (
                (t.distance_px / t.width_px + 1.0).log2(),
                t.duration_ms / 1.15,
            )
        })
        .collect();
    let n = xy.len() as f64;
    let mx = xy.iter().map(|p| p.0).sum::<f64>() / n;
    let my = xy.iter().map(|p| p.1).sum::<f64>() / n;
    let xx = xy.iter().map(|p| (p.0 - mx).powi(2)).sum::<f64>();
    if !xx.is_finite() || xx <= f64::EPSILON {
        return Err("fit requires distinct finite difficulty indices".into());
    }
    let b = xy.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / xx;
    let a = my - b * mx;
    let residual = xy.iter().map(|p| (p.1 - a - b * p.0).powi(2)).sum::<f64>();
    let total = xy.iter().map(|p| (p.1 - my).powi(2)).sum::<f64>();
    let mut gaps: Vec<_> = trials
        .iter()
        .flat_map(|t| t.samples.windows(2).map(|w| w[1].t - w[0].t))
        .collect();
    let result = Fit {
        fitts_a_ms: a,
        fitts_b_ms: b,
        report_rate_hz: 1000.0 / median(&mut gaps),
        r2: if total <= f64::EPSILON {
            1.0
        } else {
            1.0 - residual / total
        },
    };
    if [
        result.fitts_a_ms,
        result.fitts_b_ms,
        result.report_rate_hz,
        result.r2,
    ]
    .iter()
    .any(|v| !v.is_finite())
    {
        return Err("non-finite fit".into());
    }
    Ok(result)
}

/// Replace only Fitts parameters; report rate is diagnostic, not a profile field.
pub fn to_profile(fit: &Fit, base: &HumanProfile) -> HumanProfile {
    HumanProfile {
        fitts_a_ms: fit.fitts_a_ms,
        fitts_b_ms: fit.fitts_b_ms,
        ..base.clone()
    }
}

/// Compare generated and observed median movement times, without reference_metrics.
pub fn validate_by_generation(
    p: &HumanProfile,
    trials: &[Trial],
    seed: u64,
) -> Result<f64, String> {
    p.validate().map_err(|e| e.to_string())?;
    check_trials(trials)?;
    let mut generated = Vec::with_capacity(trials.len());
    let mut observed: Vec<_> = trials.iter().map(|t| t.duration_ms).collect();
    for (i, trial) in trials.iter().enumerate() {
        if trial.width_px > crate::sigmadrift::COORD_LIMIT {
            return Err("target width exceeds SigmaDrift coordinate limit".into());
        }
        let config = p.sd_config(trial.width_px.max(MIN_TARGET_WIDTH));
        let seed = NonZeroU64::new(seed.wrapping_add(i as u64))
            .ok_or("generation seed must be nonzero")?;
        let target = (trial.distance_px, 0.0);
        let path = generate((0.0, 0.0), target, &config, seed).map_err(|e| format!("{e:?}"))?;
        if path.len() < 2 {
            return Err("generated path has fewer than two samples".into());
        }
        generated.push(kinematics(&path, target, trial.distance_px).movement_time);
    }
    let observed = median(&mut observed);
    Ok((median(&mut generated) - observed).abs() / observed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sigmadrift::Point;
    use camoufox::api::input::profile::HumanProfile;

    fn synthetic(noise: bool) -> Vec<Trial> {
        let mut state = 42_u64;
        let mut uniform = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((state >> 11) as f64 + 0.5) / ((1_u64 << 53) as f64)
        };
        (0..400)
            .map(|i| {
                let distance_px = 40.0 + (i % 20) as f64 * 25.0;
                let width_px = [8.0, 20.0, 48.0, 80.0][i / 100];
                let z = (-2.0 * uniform().ln()).sqrt() * (std::f64::consts::TAU * uniform()).cos();
                Trial {
                    distance_px,
                    width_px,
                    duration_ms: (120.0
                        + 160.0 * (distance_px / width_px + 1.0).log2()
                        + if noise { 20.0 * z } else { 0.0 })
                        * 1.15,
                    samples: (0..10)
                        .map(|n| Point {
                            x: n as f64,
                            y: 0.0,
                            t: n as f64 * 2.0,
                        })
                        .collect(),
                }
            })
            .collect()
    }

    #[test]
    fn validation_rejects_oversized_width_without_panicking() {
        let mut trials = synthetic(false);
        trials[0].width_px = 1e7;
        assert!(validate_by_generation(&HumanProfile::default(), &trials, 42).is_err());
    }

    #[test]
    fn trial_and_fit_json_round_trip() {
        let trials = synthetic(false);
        let decoded: Vec<Trial> =
            serde_json::from_str(&serde_json::to_string(&trials).unwrap()).unwrap();
        assert_eq!(trials[0].samples, decoded[0].samples);
        let f = fit(&decoded).unwrap();
        let decoded: Fit = serde_json::from_str(&serde_json::to_string(&f).unwrap()).unwrap();
        assert_eq!(f.fitts_a_ms, decoded.fitts_a_ms);
        let mut base = HumanProfile::default();
        base.click_hold.median = 123.0;
        let p = to_profile(&f, &base);
        assert_eq!(p.click_hold, base.click_hold);
    }

    #[test]
    fn rejects_invalid_and_degenerate_trials() {
        assert!(fit(&[]).is_err());
        let mut trials = synthetic(false);
        assert!(fit(&trials[..1]).is_err());
        trials[0].samples[1].t = 0.0;
        assert!(fit(&trials).is_err());
        assert!(validate_by_generation(&HumanProfile::default(), &trials, 42).is_err());
        trials = synthetic(false);
        assert!(validate_by_generation(&HumanProfile::default(), &trials, 0).is_err());
    }

    #[test]
    fn fit_recovers_known_constants() {
        let f = fit(&synthetic(true)).unwrap();
        assert!((f.fitts_a_ms - 120.0).abs() < 15.0, "{f:?}");
        assert!((f.fitts_b_ms - 160.0).abs() < 10.0, "{f:?}");
        assert!(f.r2 > 0.98);
    }

    #[test]
    fn report_rate_from_2ms_samples_is_500() {
        assert_eq!(fit(&synthetic(false)).unwrap().report_rate_hz, 500.0);
    }

    #[test]
    fn profile_round_trip_validates() {
        let trials = synthetic(false);
        let profile = to_profile(&fit(&trials).unwrap(), &HumanProfile::default());
        let json = serde_json::to_string(&profile).unwrap();
        let loaded: HumanProfile = serde_json::from_str(&json).unwrap();
        loaded.validate().unwrap();
        assert_eq!(profile, loaded);
        assert!(validate_by_generation(&loaded, &trials, 42).unwrap() < 0.08);
    }

    #[test]
    fn validation_error_small_for_true_profile() {
        let p = HumanProfile {
            fitts_a_ms: 120.0,
            fitts_b_ms: 160.0,
            ..HumanProfile::default()
        };
        assert!(validate_by_generation(&p, &synthetic(false), 42).unwrap() < 0.08);
    }
}
