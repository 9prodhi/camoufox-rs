use camoufox_pbt::kinematics::{fitts_predicted_mt, kinematics, median, Kinematics};
use camoufox_pbt::sigmadrift::Point;

fn line() -> Vec<Point> {
    (0..=10)
        .map(|i| Point {
            x: f64::from(i) * 10.0,
            y: 0.0,
            t: f64::from(i) * 10.0,
        })
        .collect()
}

#[test]
fn straight_constant_speed() {
    let k = kinematics(&line(), (100.0, 0.0), 100.0);
    assert_eq!(
        (k.path_efficiency, k.num_submovements, k.endpoint_error),
        (1.0, 1, 0.0)
    );
    assert_eq!((k.peak_speed, k.movement_time), (1.0, 100.0));
    assert_eq!((k.path_length, k.straight_distance), (100.0, 100.0));
    assert_eq!(k.time_to_peak, 10.0);
}

#[test]
fn two_bump_speed_profile_counts_two_submovements() {
    let mut path = vec![Point {
        x: 0.0,
        y: 0.0,
        t: 0.0,
    }];
    for speed in [0.0, 2.0, 6.0, 2.0, 1.0, 5.0, 1.0, 0.0] {
        let previous = path.last().unwrap();
        path.push(Point {
            x: previous.x + speed,
            y: 0.0,
            t: previous.t + 1.0,
        });
    }
    assert_eq!(kinematics(&path, (17.0, 0.0), 17.0).num_submovements, 2);
}

#[test]
fn fitts_prediction_for_published_condition() {
    assert!((fitts_predicted_mt(50.0, 150.0, 630.0, 20.0) - 803.3552).abs() < 1e-3);
}

#[test]
fn short_paths_are_default() {
    assert_eq!(kinematics(&[], (100.0, 0.0), 100.0), Kinematics::default());
    assert_eq!(
        kinematics(&line()[..1], (100.0, 0.0), 100.0),
        Kinematics::default()
    );
}

#[test]
fn median_odd_and_even() {
    assert_eq!(median(&mut [3.0, 1.0, 2.0]), 2.0);
    assert_eq!(median(&mut [4.0, 1.0, 3.0, 2.0]), 2.5);
    assert_eq!(median(&mut [-7.0]), -7.0);
}

#[test]
#[should_panic(expected = "median requires nonempty input")]
fn median_empty_panics() {
    median(&mut []);
}

#[test]
fn bent_path_uses_euclidean_lengths_and_supplied_straight_distance() {
    let path = [
        Point {
            x: 0.0,
            y: 0.0,
            t: 100.0,
        },
        Point {
            x: 3.0,
            y: 4.0,
            t: 105.0,
        },
        Point {
            x: 6.0,
            y: 0.0,
            t: 110.0,
        },
    ];
    assert_eq!(
        kinematics(&path, (9.0, 4.0), 7.0),
        Kinematics {
            movement_time: 10.0,
            path_length: 10.0,
            straight_distance: 7.0,
            path_efficiency: 0.7,
            peak_speed: 1.0,
            time_to_peak: 105.0,
            num_submovements: 1,
            endpoint_error: 5.0,
        }
    );
}

#[test]
fn nonpositive_time_segments_have_zero_speed_but_contribute_length() {
    let path = [
        Point {
            x: 0.0,
            y: 0.0,
            t: 10.0,
        },
        Point {
            x: 3.0,
            y: 0.0,
            t: 10.0,
        },
        Point {
            x: 7.0,
            y: 0.0,
            t: 8.0,
        },
    ];
    let k = kinematics(&path, (7.0, 0.0), 7.0);
    assert_eq!((k.path_length, k.movement_time), (7.0, -2.0));
    assert_eq!((k.peak_speed, k.time_to_peak), (0.0, 0.0));
    assert_eq!(k.num_submovements, 1);
}

#[test]
fn stationary_two_point_path_has_unit_efficiency() {
    let point = Point {
        x: 2.0,
        y: 3.0,
        t: 20.0,
    };
    let k = kinematics(&[point, Point { t: 30.0, ..point }], (2.0, 3.0), 0.0);
    assert_eq!((k.path_length, k.path_efficiency), (0.0, 1.0));
    assert_eq!((k.peak_speed, k.time_to_peak), (0.0, 0.0));
    assert_eq!((k.movement_time, k.num_submovements), (10.0, 1));
}

fn speed_profile(speeds: &[f64]) -> Vec<Point> {
    let mut path = vec![Point {
        x: 0.0,
        y: 0.0,
        t: 100.0,
    }];
    for speed in speeds {
        let previous = path.last().unwrap();
        path.push(Point {
            x: previous.x + speed,
            y: 0.0,
            t: previous.t + 1.0,
        });
    }
    path
}

#[test]
fn peaks_exclude_boundary_segments_and_exact_threshold() {
    let path = speed_profile(&[10.0, 0.0, 1.5, 0.0, 2.0, 0.0, 3.0, 0.0, 10.0]);
    let k = kinematics(&path, (0.0, 0.0), 0.0);
    assert_eq!(k.num_submovements, 2);
    assert_eq!((k.peak_speed, k.time_to_peak), (10.0, 101.0));
}

#[test]
fn flat_topped_peaks_are_not_submovements() {
    let path = speed_profile(&[0.0, 5.0, 5.0, 0.0, 3.0, 0.0, 4.0, 0.0]);
    assert_eq!(kinematics(&path, (0.0, 0.0), 0.0).num_submovements, 2);
}
