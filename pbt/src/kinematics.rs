//! Independent trajectory metrics, using milliseconds for time and distance/ms for speed.

use crate::sigmadrift::Point;

/// Kinematic summary of a sampled trajectory.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Kinematics {
    pub movement_time: f64,
    pub path_length: f64,
    pub straight_distance: f64,
    pub path_efficiency: f64,
    pub peak_speed: f64,
    pub time_to_peak: f64,
    pub num_submovements: u32,
    pub endpoint_error: f64,
}

/// Summarize a path independently of SigmaDrift's C++ implementation.
///
/// Paths with fewer than two points return the default summary. Segment speed
/// is zero for nonpositive elapsed time. Tied peaks keep the first peak's
/// absolute timestamp; submovements are strict interior speed maxima above
/// 15% of peak speed, excluding the first segment, with a minimum count of one.
pub fn kinematics(path: &[Point], target: (f64, f64), straight_dist: f64) -> Kinematics {
    if path.len() < 2 {
        return Kinematics::default();
    }

    let first = path[0];
    let last = path[path.len() - 1];
    let mut result = Kinematics {
        movement_time: last.t - first.t,
        straight_distance: straight_dist,
        endpoint_error: (last.x - target.0).hypot(last.y - target.1),
        ..Kinematics::default()
    };
    let mut speeds = Vec::with_capacity(path.len());
    speeds.push(0.0);
    for segment in path.windows(2) {
        let distance = (segment[1].x - segment[0].x).hypot(segment[1].y - segment[0].y);
        let dt = segment[1].t - segment[0].t;
        let speed = if dt > 0.0 { distance / dt } else { 0.0 };
        result.path_length += distance;
        speeds.push(speed);
        if speed > result.peak_speed {
            result.peak_speed = speed;
            result.time_to_peak = segment[1].t;
        }
    }
    result.path_efficiency = if result.path_length > 0.0 {
        straight_dist / result.path_length
    } else {
        1.0
    };

    let threshold = 0.15 * result.peak_speed;
    for i in 2..speeds.len() - 1 {
        if speeds[i] > threshold && speeds[i] > speeds[i - 1] && speeds[i] > speeds[i + 1] {
            result.num_submovements += 1;
        }
    }
    result.num_submovements = result.num_submovements.max(1);
    result
}

/// Predict movement time using Fitts' law: `a + b * log2(distance / width + 1)`.
pub fn fitts_predicted_mt(a: f64, b: f64, distance: f64, width: f64) -> f64 {
    a + b * (distance / width + 1.0).log2()
}

/// Sort values in place using floating-point total order and return their median.
///
/// # Panics
///
/// Panics if `values` is empty.
pub fn median(values: &mut [f64]) -> f64 {
    assert!(!values.is_empty(), "median requires nonempty input");
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    }
}
