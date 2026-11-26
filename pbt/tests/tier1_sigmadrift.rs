use camoufox_pbt::{
    dispatch::click_events,
    gen::{cfg_for, fitts_config, move_task, partition, MoveTask, Partition, TargetRect},
    kinematics::{fitts_predicted_mt, kinematics, median},
    sigmadrift::{generate, reference_metrics, SdConfig},
};
use ephyra::{gens, GenExt};
use std::num::NonZeroU64;

fn classify_task(t: &MoveTask) {
    ephyra::classify(partition(t) == Partition::SubPixel, "SubPixel");
    ephyra::classify(partition(t) == Partition::Tiny, "Tiny");
    ephyra::classify(partition(t) == Partition::Normal, "Normal");
    ephyra::classify(partition(t) == Partition::Large, "Large");
    ephyra::classify(partition(t) == Partition::LongTiny, "LongTiny");
}

fn agrees(actual: f64, reference: f64) -> bool {
    (actual - reference).abs() <= 1e-9 * reference.abs().max(1.0)
}

/// Source: SigmaDrift header lines 119-120, 182-187; universal path invariants.
#[ephyra::test(gen = move_task(), tests = 10_000)]
fn sd_path_well_formed(t: MoveTask) {
    classify_task(&t);
    let path = generate(t.start, t.target.center(), &cfg_for(&t), t.seed).unwrap();
    assert!(path.len() >= 2, "point count: {}", path.len());
    assert!(path[0].t == 0.0, "first timestamp: {}", path[0].t);
    for pair in path.windows(2) {
        assert!(pair[1].t > pair[0].t, "timestamps: {pair:?}");
    }
    for point in &path {
        assert!(point.x.is_finite(), "point: {point:?}");
        assert!(point.y.is_finite(), "point: {point:?}");
    }
}

/// Source: SigmaDrift header line 184, `clamp(..., 2.0, 25.0)`.
/// Allow 1e-9 ms tolerance when subtracting accumulated timestamps.
/// Distances below 1 px are excluded by the generator filter.
#[ephyra::test(
    gen = camoufox_pbt::gen::move_task().filter("distance >= 1", |t| t.distance() >= 1.0),
    tests = 10_000
)]
fn sd_sample_intervals_within_clamp(t: MoveTask) {
    // Absorbs floating-point error from subtracting accumulated timestamps.
    const INTERVAL_TOLERANCE: f64 = 1e-9;
    classify_task(&t);
    let path = generate(t.start, t.target.center(), &cfg_for(&t), t.seed).unwrap();
    for pair in path.windows(2) {
        let dt = pair[1].t - pair[0].t;
        assert!(dt >= 2.0 - INTERVAL_TOLERANCE, "sample interval: {dt}");
        assert!(dt <= 25.0 + INTERVAL_TOLERANCE, "sample interval: {dt}");
    }
}

/// Source: no-hang rule for the valid domain.
#[ephyra::test(gen = move_task(), tests = 10_000)]
fn sd_point_count_bounded(t: MoveTask) {
    classify_task(&t);
    let path = generate(t.start, t.target.center(), &cfg_for(&t), t.seed).unwrap();
    assert!(path.len() <= 10_000, "point count: {}", path.len());
    assert!(
        path.last().unwrap().t <= 30_000.0,
        "last: {:?}",
        path.last()
    );
}

/// Source: differential oracle (Task 2 definitions).
#[ephyra::test(gen = move_task(), tests = 5_000)]
fn rust_kinematics_agree_with_reference(t: MoveTask) {
    classify_task(&t);
    let target = t.target.center();
    let path = generate(t.start, target, &cfg_for(&t), t.seed).unwrap();
    let k = kinematics(&path, target, t.distance());
    let r = reference_metrics(&path, target, t.target_width(), t.distance()).unwrap();
    assert!(agrees(k.movement_time, r.movement_time), "{k:?} vs {r:?}");
    assert!(agrees(k.path_length, r.path_length), "{k:?} vs {r:?}");
    assert!(
        agrees(k.straight_distance, r.straight_distance),
        "{k:?} vs {r:?}"
    );
    assert!(
        agrees(k.path_efficiency, r.path_efficiency),
        "{k:?} vs {r:?}"
    );
    assert!(agrees(k.peak_speed, r.peak_speed), "{k:?} vs {r:?}");
    assert!(agrees(k.time_to_peak, r.time_to_peak), "{k:?} vs {r:?}");
    assert!(
        i64::from(k.num_submovements) == i64::from(r.num_submovements),
        "{k:?} vs {r:?}"
    );
    assert!(agrees(k.endpoint_error, r.endpoint_error), "{k:?} vs {r:?}");
}

/// Source: README usage passes config to `generate` and expects `compute_metrics`
/// to describe the same model; header line 278 hard-codes `50 + 150 * id`.
#[ignore = "exposes F-1, see FINDINGS.md"]
#[ephyra::test(gen = (move_task(), fitts_config()), tests = 2_000)]
fn reference_fitts_prediction_matches_config(input: (MoveTask, SdConfig)) {
    let (t, cfg) = input;
    classify_task(&t);
    let cfg = SdConfig {
        target_width: t.target_width(),
        ..cfg
    };
    let target = t.target.center();
    let path = generate(t.start, target, &cfg, t.seed).unwrap();
    let r = reference_metrics(&path, target, cfg.target_width, t.distance()).unwrap();
    let expected = fitts_predicted_mt(cfg.fitts_a, cfg.fitts_b, t.distance(), cfg.target_width);
    assert!(
        (r.fitts_predicted_mt - expected).abs() <= 1e-9,
        "reference: {}, configured: {expected}",
        r.fitts_predicted_mt
    );
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E3779B97F4A7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

/// Source: SigmaDrift README "Results vs WindMouse", "Real Human" column.
#[ignore = "exposes F-2, see FINDINGS.md"]
#[ephyra::test(
    gen = (
        gens::int(0u16..=359),
        (gens::int(0u16..=8_000), gens::int(0u16..=8_000)),
        gens::int(1u64..=u64::MAX),
    ),
    tests = 200
)]
fn sd_matches_published_ranges(input: (u16, (u16, u16), u64)) {
    let (degrees, (x, y), batch_seed) = input;
    let start = (f64::from(x) / 4.0, f64::from(y) / 4.0);
    let angle = f64::from(degrees).to_radians();
    let target = (start.0 + 630.0 * angle.cos(), start.1 + 630.0 * angle.sin());
    let t = MoveTask {
        start,
        target: TargetRect {
            x: target.0 - 10.0,
            y: target.1 - 10.0,
            w: 20.0,
            h: 20.0,
        },
        seed: NonZeroU64::new(batch_seed).unwrap(),
    };
    classify_task(&t);
    let cfg = cfg_for(&t);
    let mut state = batch_seed;
    let mut movement_times = Vec::with_capacity(101);
    let mut efficiencies = Vec::with_capacity(101);
    let mut submovements = Vec::with_capacity(101);
    while movement_times.len() < 101 {
        let Some(seed) = NonZeroU64::new(splitmix64(&mut state)) else {
            continue;
        };
        let path = generate(start, target, &cfg, seed).unwrap();
        let k = kinematics(&path, target, 630.0);
        movement_times.push(k.movement_time);
        efficiencies.push(k.path_efficiency);
        submovements.push(f64::from(k.num_submovements));
    }
    let mt = median(&mut movement_times);
    let efficiency = median(&mut efficiencies);
    let submovements = median(&mut submovements);
    assert!((750.0..=850.0).contains(&mt), "medians: movement_time={mt}, path_efficiency={efficiency}, num_submovements={submovements}");
    assert!(
        (0.95..=0.99).contains(&efficiency),
        "median path_efficiency: {efficiency}"
    );
    assert!(
        (1.0..=3.0).contains(&submovements),
        "median num_submovements: {submovements}"
    );
}

/// Source: camoufox-rs parity contract: the intended target receives the action
/// (`case-studies/camoufox/PLAN.md`).
#[ignore = "exposes F-3, see FINDINGS.md"]
#[ephyra::test(gen = move_task(), tests = 10_000)]
fn click_lands_inside_target(t: MoveTask) {
    classify_task(&t);
    let target = t.target.center();
    let path = generate(t.start, target, &cfg_for(&t), t.seed).unwrap();
    let k = kinematics(&path, target, t.distance());
    ephyra::target(k.endpoint_error / t.target_width());
    let events = click_events(&path, 0.0);
    let down = &events
        .iter()
        .rev()
        .find(|event| event.params.r#type == "mousedown")
        .unwrap()
        .params;
    assert!(
        t.target.contains_pixel(down.x, down.y),
        "mousedown pixel: ({}, {}), target: {:?}",
        down.x,
        down.y,
        t.target
    );
}
