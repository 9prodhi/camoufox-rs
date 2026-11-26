//! Validated, seeded access to the vendored SigmaDrift reference implementation.

use std::{ffi::c_int, num::NonZeroU64, ptr, slice};

pub const COORD_LIMIT: f64 = 1e6;
/// Maximum absolute coordinate of an emitted trajectory sample, in CSS pixels.
pub const SAMPLE_LIMIT: f64 = 4.0 * COORD_LIMIT;
pub const MIN_TARGET_WIDTH: f64 = 0.5;

/// A trajectory sample, with coordinates in CSS pixels and time in milliseconds.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
    pub t: f64,
}

/// Fields follow `motor_synergy::config` in header order.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SdConfig {
    pub fitts_a: f64,
    pub fitts_b: f64,
    pub target_width: f64,
    pub undershoot_min: f64,
    pub undershoot_max: f64,
    pub peak_time_ratio: f64,
    pub primary_sigma_min: f64,
    pub primary_sigma_max: f64,
    pub overshoot_prob: f64,
    pub overshoot_min: f64,
    pub overshoot_max: f64,
    pub correction_sigma_min: f64,
    pub correction_sigma_max: f64,
    pub second_correction_prob: f64,
    pub curvature_scale: f64,
    pub ou_theta: f64,
    pub ou_sigma: f64,
    pub tremor_freq_min: f64,
    pub tremor_freq_max: f64,
    pub tremor_amp_min: f64,
    pub tremor_amp_max: f64,
    pub sdn_k: f64,
    pub sample_dt_mean: f64,
    pub gamma_shape: f64,
}

impl Default for SdConfig {
    fn default() -> Self {
        // SAFETY: All fields are f64, so zero initialization is valid. The shim
        // writes every field from the header's numeric, non-throwing defaults.
        unsafe {
            let mut config = std::mem::zeroed();
            sd_default_config(&mut config);
            config
        }
    }
}

impl SdConfig {
    /// Check all fields before passing the configuration to C++.
    pub fn validate(&self) -> Result<(), SdError> {
        let fields = [
            self.fitts_a,
            self.fitts_b,
            self.target_width,
            self.undershoot_min,
            self.undershoot_max,
            self.peak_time_ratio,
            self.primary_sigma_min,
            self.primary_sigma_max,
            self.overshoot_prob,
            self.overshoot_min,
            self.overshoot_max,
            self.correction_sigma_min,
            self.correction_sigma_max,
            self.second_correction_prob,
            self.curvature_scale,
            self.ou_theta,
            self.ou_sigma,
            self.tremor_freq_min,
            self.tremor_freq_max,
            self.tremor_amp_min,
            self.tremor_amp_max,
            self.sdn_k,
            self.sample_dt_mean,
            self.gamma_shape,
        ];
        if fields.iter().any(|value| !value.is_finite()) {
            return Err(SdError::InvalidInput("configuration fields must be finite"));
        }
        if !(0.0..=10_000.0).contains(&self.fitts_a) {
            return Err(SdError::InvalidInput("fitts_a must be in [0, 10000]"));
        }
        if !(0.0..=10_000.0).contains(&self.fitts_b) {
            return Err(SdError::InvalidInput("fitts_b must be in [0, 10000]"));
        }
        if self.peak_time_ratio <= 0.03 || self.peak_time_ratio > 1.0 {
            return Err(SdError::InvalidInput(
                "peak_time_ratio must be in (0.03, 1]",
            ));
        }
        validate_width(self.target_width)?;
        if self.gamma_shape <= 0.0 {
            return Err(SdError::InvalidInput("gamma_shape must be positive"));
        }
        if self.sample_dt_mean <= 0.0 {
            return Err(SdError::InvalidInput("sample_dt_mean must be positive"));
        }
        for (min, max) in [
            (self.undershoot_min, self.undershoot_max),
            (self.primary_sigma_min, self.primary_sigma_max),
            (self.overshoot_min, self.overshoot_max),
            (self.correction_sigma_min, self.correction_sigma_max),
            (self.tremor_freq_min, self.tremor_freq_max),
            (self.tremor_amp_min, self.tremor_amp_max),
        ] {
            if min > max {
                return Err(SdError::InvalidInput(
                    "configuration minimum exceeds maximum",
                ));
            }
        }
        if !(0.0..=1.0).contains(&self.overshoot_prob)
            || !(0.0..=1.0).contains(&self.second_correction_prob)
        {
            return Err(SdError::InvalidInput("probabilities must be in [0, 1]"));
        }
        if self.primary_sigma_min <= 0.0 || self.correction_sigma_min <= 0.0 {
            return Err(SdError::InvalidInput("sigma minima must be positive"));
        }
        Ok(())
    }
}

/// Metrics computed by the vendored C++ reference implementation.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RefMetrics {
    pub movement_time: f64,
    pub path_length: f64,
    pub straight_distance: f64,
    pub path_efficiency: f64,
    pub peak_speed: f64,
    pub time_to_peak: f64,
    pub num_submovements: i32,
    pub endpoint_error: f64,
    pub fitts_predicted_mt: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SdError {
    InvalidInput(&'static str),
    Ffi,
}

unsafe extern "C" {
    fn sd_default_config(out: *mut SdConfig);
    fn sd_generate(
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        config: *const SdConfig,
        seed: u64,
        out: *mut *mut Point,
    ) -> usize;
    fn sd_windmouse(x0: f64, y0: f64, x1: f64, y1: f64, seed: u64, out: *mut *mut Point) -> usize;
    fn sd_free(points: *mut Point);
    fn sd_compute_metrics(
        path: *const Point,
        n: usize,
        tx: f64,
        ty: f64,
        width: f64,
        dist: f64,
        out: *mut RefMetrics,
    ) -> c_int;
}

fn validate_coordinates(point: (f64, f64)) -> Result<(), SdError> {
    if [point.0, point.1]
        .iter()
        .any(|v| !v.is_finite() || !(-COORD_LIMIT..=COORD_LIMIT).contains(v))
    {
        return Err(SdError::InvalidInput(
            "coordinates must be finite and in [-1e6, 1e6]",
        ));
    }
    Ok(())
}

fn validate_width(width: f64) -> Result<(), SdError> {
    if !width.is_finite() || !(MIN_TARGET_WIDTH..=COORD_LIMIT).contains(&width) {
        return Err(SdError::InvalidInput(
            "target_width must be finite and in [0.5, 1e6]",
        ));
    }
    Ok(())
}

/// Owns only a pointer allocated by the shim; it must never use Rust's allocator.
struct FfiBuffer(*mut Point);

impl FfiBuffer {
    fn copy(&self, len: usize) -> Result<Vec<Point>, SdError> {
        if self.0.is_null() || len == 0 || len > isize::MAX as usize / size_of::<Point>() {
            return Err(SdError::Ffi);
        }
        // SAFETY: The shim returned len initialized, contiguous Point values.
        // This owner keeps them alive through the copy and frees them on drop.
        Ok(unsafe { slice::from_raw_parts(self.0, len) }.to_vec())
    }
}

impl Drop for FfiBuffer {
    fn drop(&mut self) {
        // SAFETY: The pointer is null or was allocated by the shim's new[].
        // This guard is its sole owner; sd_free accepts null and cannot throw.
        unsafe { sd_free(self.0) };
    }
}

/// Generate a SigmaDrift trajectory with caller-controlled randomness.
/// Exact samples and replays require the same C++ standard library and compiler settings (here libstdc++ / g++ 13.3, ISO C++20, -ffp-contract=off).
pub fn generate(
    start: (f64, f64),
    end: (f64, f64),
    cfg: &SdConfig,
    seed: NonZeroU64,
) -> Result<Vec<Point>, SdError> {
    validate_coordinates(start)?;
    validate_coordinates(end)?;
    cfg.validate()?;
    let mut buffer = FfiBuffer(ptr::null_mut());
    // SAFETY: Inputs are validated, the seed is nonzero, and both pointers
    // refer to live values with matching C layouts. The shim catches exceptions.
    let len = unsafe {
        sd_generate(
            start.0,
            start.1,
            end.0,
            end.1,
            cfg,
            seed.get(),
            &mut buffer.0,
        )
    };
    let path = buffer.copy(len)?;
    if path.iter().any(|p| {
        !p.x.is_finite()
            || !p.y.is_finite()
            || !p.t.is_finite()
            || p.x.abs() > SAMPLE_LIMIT
            || p.y.abs() > SAMPLE_LIMIT
    }) {
        return Err(SdError::InvalidInput(
            "config produced non-finite or out-of-range samples",
        ));
    }
    Ok(path)
}

/// Generate WindMouse using gravity 9, wind 3, max step 15, and target area 8.
/// Exact samples and replays require the same C++ standard library and compiler settings (here libstdc++ / g++ 13.3, ISO C++20, -ffp-contract=off).
pub fn windmouse(
    start: (f64, f64),
    end: (f64, f64),
    seed: NonZeroU64,
) -> Result<Vec<Point>, SdError> {
    validate_coordinates(start)?;
    validate_coordinates(end)?;
    let mut buffer = FfiBuffer(ptr::null_mut());
    // SAFETY: Coordinates are validated, the seed is nonzero, and the output
    // pointer is live. The shim catches exceptions and returns an owned buffer.
    let len = unsafe { sd_windmouse(start.0, start.1, end.0, end.1, seed.get(), &mut buffer.0) };
    let path = buffer.copy(len)?;
    if path.iter().any(|p| {
        !p.x.is_finite()
            || !p.y.is_finite()
            || !p.t.is_finite()
            || p.x.abs() > SAMPLE_LIMIT
            || p.y.abs() > SAMPLE_LIMIT
    }) {
        return Err(SdError::InvalidInput(
            "config produced non-finite or out-of-range samples",
        ));
    }
    Ok(path)
}

/// Compute reference metrics. Paths shorter than two points yield zero metrics.
/// Path samples must be finite; target coordinates also obey `COORD_LIMIT`.
pub fn reference_metrics(
    path: &[Point],
    target: (f64, f64),
    target_width: f64,
    straight_dist: f64,
) -> Result<RefMetrics, SdError> {
    if path
        .iter()
        .any(|p| !p.x.is_finite() || !p.y.is_finite() || !p.t.is_finite())
    {
        return Err(SdError::InvalidInput("path samples must be finite"));
    }
    validate_coordinates(target)?;
    validate_width(target_width)?;
    if !straight_dist.is_finite() || straight_dist < 0.0 {
        return Err(SdError::InvalidInput(
            "straight_dist must be finite and nonnegative",
        ));
    }
    let mut out = std::mem::MaybeUninit::<RefMetrics>::uninit();
    // SAFETY: The validated slice remains live for the call (including when
    // empty), and repr(C) matches sd_point. On success, the shim initializes
    // all output fields. On failure the uninitialized output is never read.
    let status = unsafe {
        sd_compute_metrics(
            path.as_ptr(),
            path.len(),
            target.0,
            target.1,
            target_width,
            straight_dist,
            out.as_mut_ptr(),
        )
    };
    if status != 0 {
        return Err(SdError::Ffi);
    }
    // SAFETY: A zero status guarantees every RefMetrics field was initialized.
    Ok(unsafe { out.assume_init() })
}
