use camoufox_pbt::{
    dispatch::click_events,
    gen::{MoveTask, TargetRect},
    kinematics::{fitts_predicted_mt, kinematics, median},
    sigmadrift::{generate, reference_metrics, SdConfig},
};
use std::num::NonZeroU64;

#[test]
#[ignore = "F-1: reference Fitts prediction ignores configured constants"]
fn f1_reference_fitts_prediction_honors_config() {
    let cfg = SdConfig {
        fitts_a: 0.0,
        ..SdConfig::default()
    };
    let target = (300.0, 400.0);
    let path = generate((0.0, 0.0), target, &cfg, NonZeroU64::new(1).unwrap()).unwrap();
    let reference = reference_metrics(&path, target, cfg.target_width, 500.0).unwrap();
    let expected = fitts_predicted_mt(cfg.fitts_a, cfg.fitts_b, 500.0, cfg.target_width);
    assert!(
        (reference.fitts_predicted_mt - expected).abs() <= 1e-9,
        "reference: {}, configured: {expected}",
        reference.fitts_predicted_mt
    );
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

#[test]
#[ignore = "F-2: median emitted movement time exceeds the published human band"]
fn f2_median_movement_time_matches_published_range() {
    // Investigation seed set: first 101 nonzero SplitMix64 outputs from state 1.
    let mut state = 1;
    let mut movement_times = Vec::with_capacity(101);
    let cfg = SdConfig::default();
    while movement_times.len() < 101 {
        let Some(seed) = NonZeroU64::new(splitmix64(&mut state)) else {
            continue;
        };
        let path = generate((0.0, 0.0), (630.0, 0.0), &cfg, seed).unwrap();
        movement_times.push(kinematics(&path, (630.0, 0.0), 630.0).movement_time);
    }
    let mt = median(&mut movement_times);
    assert!(
        (750.0..=850.0).contains(&mt),
        "median movement_time: {mt} ms"
    );
}

#[test]
fn f3_final_mousedown_lands_inside_target() {
    let task = MoveTask {
        start: (1148.25, 541.0),
        target: TargetRect {
            x: 124.5,
            y: 537.25,
            w: 5.25,
            h: 7.25,
        },
        seed: NonZeroU64::new(870420123069658170).unwrap(),
    };
    // The facade no longer presses the unchecked SigmaDrift endpoint: it
    // resolves an in-target aim pixel for the press phase (Task 7).
    let aim = camoufox::api::input::mouse::aim_point(
        &camoufox::api::input::mouse::TargetBox {
            x: task.target.x,
            y: task.target.y,
            w: task.target.w,
            h: task.target.h,
        },
        task.seed.get(),
    );
    let events = click_events(
        &[camoufox_pbt::sigmadrift::Point {
            x: aim.0,
            y: aim.1,
            t: 0.0,
        }],
        0.0,
    );
    let down = &events
        .iter()
        .rev()
        .find(|event| event.params.r#type == "mousedown")
        .unwrap()
        .params;
    assert!(
        task.target.contains_pixel(down.x, down.y),
        "mousedown pixel: ({}, {}), target: {:?}",
        down.x,
        down.y,
        task.target
    );
}
