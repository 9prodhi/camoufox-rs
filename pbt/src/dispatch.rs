//! Convert trajectory samples to timed camoufox mouse events.

use crate::sigmadrift::Point;
use camoufox::api::MouseEventParams;

#[derive(Clone, Debug)]
pub struct TimedMouseEvent {
    pub at_ms: f64,
    pub params: MouseEventParams,
}

/// Floor a CSS coordinate to an integer pixel, saturating at the i32 bounds.
///
/// # Panics
/// Panics if `v` is NaN.
pub fn to_pixel(v: f64) -> i32 {
    assert!(!v.is_nan(), "pixel coordinate must not be NaN");
    v.floor() as i32
}

/// Emit each move, then a left-button press and release at the final sample.
/// An empty path emits no events. Sample timestamps are preserved verbatim.
///
/// # Panics
/// Panics unless `hold_ms` is finite and nonnegative, or if a coordinate is NaN.
pub fn click_events(path: &[Point], hold_ms: f64) -> Vec<TimedMouseEvent> {
    assert!(
        hold_ms.is_finite() && hold_ms >= 0.0,
        "hold_ms must be finite and nonnegative"
    );
    let mut events = Vec::new();
    for point in path {
        events.push(TimedMouseEvent {
            at_ms: point.t,
            params: MouseEventParams {
                r#type: "mousemove".into(),
                button: 0,
                buttons: 0,
                x: to_pixel(point.x),
                y: to_pixel(point.y),
                modifiers: 0,
                click_count: None,
            },
        });
    }
    if let Some(last) = path.last() {
        for (kind, at_ms, buttons) in [("mousedown", last.t, 1), ("mouseup", last.t + hold_ms, 0)] {
            events.push(TimedMouseEvent {
                at_ms,
                params: MouseEventParams {
                    r#type: kind.into(),
                    button: 0,
                    buttons,
                    x: to_pixel(last.x),
                    y: to_pixel(last.y),
                    modifiers: 0,
                    click_count: Some(1),
                },
            });
        }
    }
    events
}
