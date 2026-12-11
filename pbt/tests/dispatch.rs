use camoufox_pbt as pbt;
use pbt::{
    dispatch::{click_events, to_pixel, TimedMouseEvent},
    gen::{cfg_for, MoveTask},
    sigmadrift::{generate, Point, SdConfig},
};
use std::num::NonZeroU64;

fn assert_event(
    event: &TimedMouseEvent,
    at_ms: f64,
    kind: &str,
    pixel: (i32, i32),
    buttons: u32,
    click_count: Option<u32>,
) {
    assert_eq!(event.at_ms, at_ms);
    assert_eq!(event.params.r#type, kind);
    assert_eq!((event.params.x, event.params.y), pixel);
    assert_eq!(event.params.button, 0);
    assert_eq!(event.params.buttons, buttons);
    assert_eq!(event.params.modifiers, 0);
    assert_eq!(event.params.click_count, click_count);
}

#[test]
fn to_pixel_floors_negative_fractions() {
    assert_eq!(
        (to_pixel(-0.5), to_pixel(2.999), to_pixel(-3.0)),
        (-1, 2, -3)
    );
    assert_eq!((to_pixel(1e12), to_pixel(-1e12)), (i32::MAX, i32::MIN));
    assert_eq!(to_pixel(f64::INFINITY), i32::MAX);
    assert_eq!(to_pixel(f64::NEG_INFINITY), i32::MIN);
    assert_eq!(to_pixel(f64::from(i32::MAX)), i32::MAX);
    assert_eq!(to_pixel(f64::from(i32::MIN)), i32::MIN);
    assert!(std::panic::catch_unwind(|| to_pixel(f64::NAN)).is_err());
}

#[test]
fn three_point_path_shape() {
    let path = [
        Point {
            x: -0.5,
            y: 2.999,
            t: 0.0,
        },
        Point {
            x: 4.25,
            y: -3.0,
            t: 12.5,
        },
        Point {
            x: 9.75,
            y: -8.25,
            t: 30.0,
        },
    ];
    let events = click_events(&path, 80.0);
    assert_eq!(events.len(), 5);
    assert_event(&events[0], 0.0, "mousemove", (-1, 2), 0, None);
    assert_event(&events[1], 12.5, "mousemove", (4, -3), 0, None);
    assert_event(&events[2], 30.0, "mousemove", (9, -9), 0, None);
    assert_event(&events[3], 30.0, "mousedown", (9, -9), 1, Some(1));
    assert_event(&events[4], 110.0, "mouseup", (9, -9), 0, Some(1));
    for hold in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(std::panic::catch_unwind(|| click_events(&path, hold)).is_err());
    }
}

#[test]
fn sub_pixel_path_still_clicks() {
    let path = generate(
        (10.0, 10.0),
        (10.5, 10.0),
        &SdConfig::default(),
        NonZeroU64::new(7).unwrap(),
    )
    .unwrap();
    assert_eq!(path.len(), 2);
    let events = click_events(&path, 80.0);
    assert_eq!(events.len(), 4);
    assert_event(&events[0], 0.0, "mousemove", (10, 10), 0, None);
    assert_event(&events[1], 50.0, "mousemove", (10, 10), 0, None);
    assert_event(&events[2], 50.0, "mousedown", (10, 10), 1, Some(1));
    assert_event(&events[3], 130.0, "mouseup", (10, 10), 0, Some(1));
}

#[test]
fn zero_hold_keeps_order() {
    let path = [Point {
        x: 1.5,
        y: -0.5,
        t: 7.0,
    }];
    let events = click_events(&path, 0.0);
    assert_eq!(events.len(), 3);
    assert_event(&events[0], 7.0, "mousemove", (1, -1), 0, None);
    assert_event(&events[1], 7.0, "mousedown", (1, -1), 1, Some(1));
    assert_event(&events[2], 7.0, "mouseup", (1, -1), 0, Some(1));
}

#[test]
fn empty_path_has_no_events() {
    assert!(click_events(&[], 80.0).is_empty());
    assert!(click_events(&[], 0.0).is_empty());
    for hold in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(std::panic::catch_unwind(|| click_events(&[], hold)).is_err());
    }
}

#[ephyra::test(gen = pbt::gen::move_task(), tests = 2_000)]
fn click_events_well_formed(t: MoveTask) {
    let cfg = cfg_for(&t);
    assert_eq!(
        cfg,
        SdConfig {
            target_width: t.target_width(),
            ..SdConfig::default()
        }
    );
    let path = generate(t.start, t.target.center(), &cfg, t.seed).unwrap();
    let ev = click_events(&path, 80.0);
    assert_eq!(ev.len(), path.len() + 2);
    assert!(ev.windows(2).all(|w| w[0].at_ms <= w[1].at_ms));
    for (event, point) in ev.iter().zip(&path) {
        assert_event(
            event,
            point.t,
            "mousemove",
            (to_pixel(point.x), to_pixel(point.y)),
            0,
            None,
        );
    }
    let last = path.last().unwrap();
    let pixel = (to_pixel(last.x), to_pixel(last.y));
    assert_event(&ev[path.len()], last.t, "mousedown", pixel, 1, Some(1));
    assert_event(
        &ev[path.len() + 1],
        last.t + 80.0,
        "mouseup",
        pixel,
        0,
        Some(1),
    );
    assert_eq!(
        ev.iter().filter(|e| e.params.r#type == "mousedown").count(),
        1
    );
    assert_eq!(
        ev.iter().filter(|e| e.params.r#type == "mouseup").count(),
        1
    );
}
