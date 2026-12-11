use camoufox_pbt::{
    gen::{
        fitts_config, fitts_config_valid, gap_move_eligible, move_task, move_task_size,
        move_task_valid, partition, MoveTask, Partition, TargetRect,
    },
    sigmadrift::{SdConfig, COORD_LIMIT},
};
use ephyra::{check, check_generator, check_shrinker, Config, Gen, Source};
use std::{num::NonZeroU64, ops::ControlFlow};

fn task(start: (f64, f64), target: TargetRect) -> MoveTask {
    MoveTask {
        start,
        target,
        seed: NonZeroU64::new(7).unwrap(),
    }
}

fn candidates(t: &MoveTask) -> Vec<MoveTask> {
    let mut out = Vec::new();
    let _ = move_task().shrink(t, &mut |candidate| {
        out.push(candidate);
        ControlFlow::Continue(())
    });
    out
}

#[test]
fn gap_move_filter_rejects_short_tasks() {
    let target = TargetRect {
        x: 299.0,
        y: 299.0,
        w: 2.0,
        h: 2.0,
    };
    // Center is (300, 300): exercise both sides of the inclusive 200 px bar.
    assert!(!gap_move_eligible(&task((100.25, 300.0), target)));
    assert!(gap_move_eligible(&task((100.0, 300.0), target)));
    assert!(gap_move_eligible(&task((99.75, 300.0), target)));
}

#[test]
fn move_task_generator_stays_in_support() {
    check_generator(
        &Config::default().tests(5_000),
        move_task(),
        move_task_valid,
    )
    .assert_passed();
}

#[test]
fn move_task_shrinker_is_strict() {
    check_shrinker(
        &Config::default().tests(2_000),
        move_task(),
        move_task_valid,
        move_task_size,
    )
    .assert_passed();
    check(&Config::default().tests(2_000), move_task(), |t| {
        candidates(&t).iter().all(|c| {
            c.seed == t.seed
                && c.distance() <= t.distance()
                && c.target.center() == t.target.center()
        })
    })
    .assert_passed();
}

#[test]
fn every_partition_is_generated() {
    let report = check(&Config::default().tests(5_000), move_task(), |t| {
        for (p, label) in [
            (Partition::SubPixel, "SubPixel"),
            (Partition::Tiny, "Tiny"),
            (Partition::Normal, "Normal"),
            (Partition::Large, "Large"),
            (Partition::LongTiny, "LongTiny"),
        ] {
            ephyra::cover(partition(&t) == p, label);
        }
        [
            t.start.0, t.start.1, t.target.x, t.target.y, t.target.w, t.target.h,
        ]
        .iter()
        .all(|v| (v * 4.0).fract() == 0.0)
    });
    report.assert_passed();
    assert_eq!(report.tests, 5_000);
    assert_eq!(report.covers.len(), 5);
    // Ephyra's cover emits health warnings rather than failing a property.
    // Make the brief's 5% minimum an enforced test contract.
    for (label, share) in &report.covers {
        assert!(*share >= 0.05, "{label}: share {share:.4}");
    }
    // Wall-clock generation/property ratios depend on host scheduling. Keep
    // structural health warnings fatal, but do not turn CPU load into a flake.
    assert!(
        report
            .health
            .iter()
            .all(|warning| warning.kind == "slow_generation"),
        "{report}"
    );
}

#[test]
fn fitts_config_generator_stays_in_support() {
    check_generator(&Config::default(), fitts_config(), fitts_config_valid).assert_passed();
    check(&Config::default(), fitts_config(), |mut c| {
        let defaults = SdConfig::default();
        c.fitts_a = defaults.fitts_a;
        c.fitts_b = defaults.fitts_b;
        c == defaults
    })
    .assert_passed();
}

#[test]
fn geometry_uses_half_open_pixel_bounds_and_euclidean_distance() {
    let rect = TargetRect {
        x: 10.25,
        y: 20.5,
        w: 3.75,
        h: 5.5,
    };
    assert_eq!(rect.center(), (12.125, 23.25));
    assert!(rect.contains_pixel(11, 21));
    assert!(!rect.contains_pixel(10, 21));
    assert!(!rect.contains_pixel(14, 21));
    assert!(!rect.contains_pixel(11, 26));
    let t = task((9.125, 19.25), rect);
    assert_eq!(t.target_width(), 3.75);
    assert_eq!(t.distance(), 5.0);
    assert_eq!(move_task_size(&t), 20_610);
}

#[test]
fn partition_precedence_and_width_boundaries() {
    for (w, expected) in [
        (0.5, Partition::LongTiny),
        (12.0, Partition::Tiny),
        (12.25, Partition::Normal),
        (120.0, Partition::Normal),
        (120.25, Partition::Large),
    ] {
        let mut t = task(
            (0.0, 0.0),
            TargetRect {
                x: 100.0,
                y: 100.0,
                w,
                h: w,
            },
        );
        assert_eq!(partition(&t), expected);
        t.start = t.target.center();
        assert_eq!(partition(&t), Partition::SubPixel);
        t.start.0 += 1.0;
        assert_eq!(partition(&t), expected);
    }
}

#[test]
fn support_rejects_nonfinite_out_of_bounds_and_undersized_targets() {
    let base = task(
        (0.0, 0.0),
        TargetRect {
            x: 10.0,
            y: 20.0,
            w: 20.0,
            h: 20.0,
        },
    );
    assert!(move_task_valid(&base));
    for bad in [
        f64::NAN,
        f64::INFINITY,
        -f64::INFINITY,
        COORD_LIMIT + 0.25,
        -COORD_LIMIT - 0.25,
    ] {
        let mut t = base;
        t.start.0 = bad;
        assert!(!move_task_valid(&t));
        t = base;
        t.target.y = bad;
        assert!(!move_task_valid(&t));
        t = base;
        t.target.w = bad;
        assert!(!move_task_valid(&t));
    }
    for width in [-1.0, 0.0, 0.25] {
        let mut t = base;
        t.target.h = width;
        assert!(!move_task_valid(&t));
    }
    let mut t = base;
    t.target.x = 1270.0;
    assert!(!move_task_valid(&t));
    t = task(
        (-COORD_LIMIT, 0.0),
        TargetRect {
            x: COORD_LIMIT - 0.5,
            y: 0.0,
            w: 0.5,
            h: 0.5,
        },
    );
    assert!(move_task_valid(&t));
    t.target.x += 0.25;
    assert!(!move_task_valid(&t));
    t.target.x = -0.5;
    t.start = t.target.center();
    assert!(!move_task_valid(&t)); // SubPixel takes precedence over LongTiny.
}

#[test]
fn shrink_candidates_have_priority_and_skip_invalid_or_larger_steps() {
    let t = task(
        (0.25, 0.25),
        TargetRect {
            x: 90.0,
            y: 90.0,
            w: 40.0,
            h: 40.0,
        },
    );
    let shrunk = candidates(&t);
    assert_eq!(shrunk.len(), 4);
    assert_eq!(shrunk[0].start, (110.0, 0.25));
    assert_eq!(shrunk[1].start, (0.25, 110.0));
    assert_eq!(shrunk[2].start, (55.125, 55.125));
    assert_eq!(
        shrunk[3].target,
        TargetRect {
            x: 100.0,
            y: 100.0,
            w: 20.0,
            h: 20.0
        }
    );
    let t = task(
        (10.2, 10.2),
        TargetRect {
            x: 0.0,
            y: 0.0,
            w: 20.5,
            h: 20.5,
        },
    );
    assert!(candidates(&t).iter().all(|c| c.start == t.start));
    let t = task(
        (1.0, 1.0),
        TargetRect {
            x: 0.0,
            y: 0.0,
            w: 4.0,
            h: 4.0,
        },
    );
    assert!(candidates(&t).iter().all(|c| c.target == t.target));
    let mut visited = 0;
    assert!(move_task()
        .shrink(&shrunk[3], &mut |_| {
            visited += 1;
            ControlFlow::Break(())
        })
        .is_break());
    assert_eq!(visited, 1);
}

#[test]
fn fitts_support_requires_integral_constants_in_range_and_valid_config() {
    for (a, b) in [(0.0, 50.0), (200.0, 300.0)] {
        assert!(fitts_config_valid(&SdConfig {
            fitts_a: a,
            fitts_b: b,
            ..SdConfig::default()
        }));
    }
    for (a, b) in [
        (-1.0, 50.0),
        (201.0, 50.0),
        (0.5, 50.0),
        (0.0, 49.0),
        (0.0, 301.0),
        (0.0, 50.5),
    ] {
        assert!(!fitts_config_valid(&SdConfig {
            fitts_a: a,
            fitts_b: b,
            ..SdConfig::default()
        }));
    }
    assert!(!fitts_config_valid(&SdConfig {
        gamma_shape: 0.0,
        ..SdConfig::default()
    }));
    // The generator draws exclusively from Source, so replay is deterministic.
    let mut a = Source::new(42, 100);
    let mut b = Source::new(42, 100);
    for _ in 0..100 {
        assert_eq!(a.draw(&move_task()), b.draw(&move_task()));
        assert_eq!(a.draw(&fitts_config()), b.draw(&fitts_config()));
    }
}
