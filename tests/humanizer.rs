#![cfg(feature = "humanize")]
use camoufox::api::input::{
    interval::declared, mouse::TargetBox, pacing::InputSink, profile::HumanProfile, HumanizeError,
    Humanizer,
};
use camoufox::api::{KeyEventParams, MouseEventParams, WheelEventParams};
use camoufox::protocol::errors::ProtocolError;
use serde_json::{json, Value};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};
struct NavigatingSink {
    sent: Cell<usize>,
}
impl InputSink for NavigatingSink {
    fn mouse(&self, _: MouseEventParams, _: Duration) -> Result<(), ProtocolError> {
        self.sent.set(self.sent.get() + 1);
        Ok(())
    }
    fn key(&self, _: KeyEventParams, _: Duration) -> Result<(), ProtocolError> {
        self.sent.set(self.sent.get() + 1);
        Ok(())
    }
    fn wheel(&self, _: WheelEventParams, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn insert_text(&self, _: &str, _: Duration) -> Result<(), ProtocolError> {
        self.sent.set(self.sent.get() + 1);
        Ok(())
    }
    fn evaluate(&self, expr: &str, _: Duration) -> Result<Value, ProtocolError> {
        let v = if expr == "[window.innerWidth, window.innerHeight]" {
            json!([1280, 720])
        } else if expr.contains("humanize.document") {
            if self.sent.get() == 0 {
                json!("first")
            } else {
                Value::Null
            }
        } else if expr.contains("stamps.slice") {
            json!([])
        } else {
            json!(true)
        };
        Ok(json!({"result":{"value":v}}))
    }
}
#[test]
fn facade_stops_acknowledging_navigation_during_move() {
    let sink = NavigatingSink { sent: Cell::new(0) };
    let mut h = Humanizer::new(HumanProfile::default(), declared(None), 42);
    let e = h
        .click(
            &sink,
            None,
            TargetBox {
                x: 600.,
                y: 300.,
                w: 0.,
                h: 0.,
            },
            Instant::now() + Duration::from_secs(10),
        )
        .unwrap_err();
    assert!(matches!(e, HumanizeError::Stopped { .. }), "{e:?}");
    assert_eq!(sink.sent.get(), 1);
}
#[test]
fn facade_stops_acknowledging_navigation_during_typing() {
    let sink = NavigatingSink { sent: Cell::new(0) };
    let mut h = Humanizer::new(HumanProfile::default(), declared(None), 42);
    let e = h
        .type_text(&sink, "abc", Instant::now() + Duration::from_secs(10))
        .unwrap_err();
    let HumanizeError::Stopped { progress, .. } = e else {
        panic!("{e:?}")
    };
    assert_eq!(progress["typed"], 0);
    assert!(progress.get("pasted").is_none());
    assert_eq!(sink.sent.get(), 1);
}

#[test]
fn stopped_press_reports_completed_approach_and_last_pixel() {
    let sink = NavigatingSink { sent: Cell::new(0) };
    let mut h = Humanizer::new(HumanProfile::default(), declared(None), 42);
    let e = h
        .click(
            &sink,
            None,
            TargetBox {
                x: 0.,
                y: 0.,
                w: 0.,
                h: 0.,
            },
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap_err();
    let HumanizeError::Stopped { progress, .. } = e else {
        panic!("{e:?}")
    };
    assert_eq!(progress["path_completed"], 1.0);
    assert_eq!(progress["last_point"], json!([0, 0]));
    assert_eq!(sink.sent.get(), 1); // No cleanup input into the new document.
}

struct BudgetSink {
    end: Instant,
}
impl InputSink for BudgetSink {
    fn mouse(&self, _: MouseEventParams, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn key(&self, _: KeyEventParams, b: Duration) -> Result<(), ProtocolError> {
        assert!(
            b <= self.end.saturating_duration_since(Instant::now()) + Duration::from_millis(1),
            "guard time was not subtracted: {b:?}"
        );
        Ok(())
    }
    fn wheel(&self, _: WheelEventParams, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn insert_text(&self, _: &str, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn evaluate(&self, _: &str, _: Duration) -> Result<Value, ProtocolError> {
        std::thread::sleep(Duration::from_millis(10));
        Ok(json!({"result":{"value":"same-document"}}))
    }
}
#[test]
fn token_checks_share_the_event_budget() {
    let end = Instant::now() + Duration::from_millis(200);
    let sink = BudgetSink { end };
    let mut h = Humanizer::new(HumanProfile::default(), declared(None), 42);
    let _ = h.type_text(&sink, "a", end);
}

struct PostMoveNavigation {
    moved: Cell<bool>,
}
impl InputSink for PostMoveNavigation {
    fn mouse(&self, _: MouseEventParams, _: Duration) -> Result<(), ProtocolError> {
        Ok(())
    }
    fn key(&self, _: KeyEventParams, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn wheel(&self, _: WheelEventParams, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn insert_text(&self, _: &str, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn target_box(&self, _: &str, _: Duration) -> Result<TargetBox, ProtocolError> {
        Ok(TargetBox {
            x: 600.,
            y: 300.,
            w: 40.,
            h: 40.,
        })
    }
    fn evaluate(&self, e: &str, _: Duration) -> Result<Value, ProtocolError> {
        let v = if e == "[window.innerWidth, window.innerHeight]" {
            json!([1280, 720])
        } else if e.contains("humanize.document") {
            if self.moved.get() {
                Value::Null
            } else {
                json!("first")
            }
        } else if e.contains("stamps.slice") {
            self.moved.set(true);
            json!([])
        } else if e.contains("scrollY") {
            json!({"distance":0,"scrollY":0})
        } else {
            json!(true)
        };
        Ok(json!({"result":{"value":v}}))
    }
}
#[test]
fn navigation_before_hit_test_keeps_path_progress() {
    let sink = PostMoveNavigation {
        moved: Cell::new(false),
    };
    let mut h = Humanizer::new(HumanProfile::default(), declared(None), 42);
    let e = h
        .click(
            &sink,
            Some("#target"),
            TargetBox {
                x: 600.,
                y: 300.,
                w: 40.,
                h: 40.,
            },
            Instant::now() + Duration::from_secs(3),
        )
        .unwrap_err();
    let HumanizeError::Stopped { progress, .. } = e else {
        panic!("{e:?}")
    };
    assert_eq!(progress["path_completed"], 1.0);
    assert!(progress["last_point"].is_array());
}

struct FillNavigation {
    cleared: Cell<bool>,
    sent: Cell<usize>,
}
impl InputSink for FillNavigation {
    fn mouse(&self, _: MouseEventParams, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn key(&self, _: KeyEventParams, _: Duration) -> Result<(), ProtocolError> {
        self.sent.set(self.sent.get() + 1);
        Ok(())
    }
    fn wheel(&self, _: WheelEventParams, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn insert_text(&self, _: &str, _: Duration) -> Result<(), ProtocolError> {
        self.sent.set(self.sent.get() + 1);
        Ok(())
    }
    fn evaluate(&self, e: &str, _: Duration) -> Result<Value, ProtocolError> {
        let v = if e == "[window.innerWidth, window.innerHeight]" {
            json!([1280, 720])
        } else if e.contains("humanize.document") {
            if self.cleared.get() {
                Value::Null
            } else {
                json!("first")
            }
        } else if e.contains("el.focus()") {
            self.cleared.set(true);
            json!("input")
        } else if e.contains("scrollY") {
            json!({"distance":0,"scrollY":0})
        } else {
            json!(true)
        };
        Ok(json!({"result":{"value":v}}))
    }
}
#[test]
fn fill_keeps_one_document_guard_across_focus_and_type() {
    let sink = FillNavigation {
        cleared: Cell::new(false),
        sent: Cell::new(0),
    };
    let mut h = Humanizer::new(HumanProfile::default(), declared(None), 42);
    let e = h
        .fill(
            &sink,
            "#i",
            "abc",
            Instant::now() + Duration::from_secs(1),
            false,
        )
        .unwrap_err();
    assert!(matches!(e, HumanizeError::Stopped { .. }), "{e:?}");
    assert_eq!(sink.sent.get(), 0);
}

struct FailingFallback {
    fail_setup: bool,
}
impl InputSink for FailingFallback {
    fn mouse(&self, _: MouseEventParams, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn key(&self, _: KeyEventParams, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn wheel(&self, _: WheelEventParams, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn insert_text(&self, _: &str, _: Duration) -> Result<(), ProtocolError> {
        unreachable!()
    }
    fn evaluate(&self, e: &str, _: Duration) -> Result<Value, ProtocolError> {
        if self.fail_setup || e.contains("scrollIntoView") {
            return Err(ProtocolError::timeout_msg(
                "Runtime.evaluate",
                "fallback timed out",
            ));
        }
        let v = if e.contains("scrollY") {
            json!({"distance":1,"needsFallback":true,"scrollY":0})
        } else {
            json!("document")
        };
        Ok(json!({"result":{"value":v}}))
    }
}
#[test]
fn fallback_attempt_report_survives_its_own_timeout_in_rust_error() {
    let mut h = Humanizer::new(HumanProfile::default(), declared(None), 42);
    let error = h
        .scroll(
            &FailingFallback { fail_setup: false },
            &camoufox::api::input::wheel::ScrollGoal::IntoView {
                selector: "#target".into(),
            },
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap_err();
    let HumanizeError::Stopped { progress, .. } = error else {
        panic!("{error:?}")
    };
    assert_eq!(progress["kind"], "timeout");
    assert_eq!(progress["scroll_fallback"], true, "{progress}");
    assert!(progress["warnings"].is_array());
}

#[test]
fn frame_scroll_fallback_survives_action_setup_failure() {
    let mut h = Humanizer::new(HumanProfile::default(), declared(None), 42);
    let error = h
        .fill(
            &FailingFallback { fail_setup: true },
            "#target",
            "text",
            Instant::now() + Duration::from_secs(1),
            true,
        )
        .unwrap_err();
    let HumanizeError::Stopped { progress, .. } = error else {
        panic!("{error:?}")
    };
    assert_eq!(progress["scroll_fallback"], true, "{progress}");
}
