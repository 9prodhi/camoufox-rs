//! CLI adapter. The raw action implementations remain the fallback dispatcher.
use super::*;
use crate::api::input::{
    interval, mouse::TargetBox, pacing::InputSink, wheel::ScrollGoal, ActionReport, HumanizeError,
    Humanizer,
};
use crate::cli::error_kind::ErrorKind;
use crate::cli::ipc::{DaemonRequest, DaemonResponse};
use serde_json::Value;
use std::time::Instant;

struct ScopedSink {
    frame: Arc<MainFrame>,
    frame_id: Option<String>,
    ancestors: Vec<(String, String)>,
    contexts: Option<HashMap<String, String>>,
}
impl InputSink for ScopedSink {
    fn bind_action(&self) -> Result<Option<Box<dyn InputSink + '_>>, ProtocolError> {
        let contexts = match &self.contexts {
            Some(contexts) => contexts.clone(),
            None => self.capture_contexts()?,
        };
        for (frame, context) in &contexts {
            self.frame.check_humanize_context(frame, context)?;
        }
        Ok(Some(Box::new(Self {
            frame: self.frame.clone(),
            frame_id: self.frame_id.clone(),
            ancestors: self.ancestors.clone(),
            contexts: Some(contexts),
        })))
    }
    fn document_binding(&self, b: Duration) -> Result<Option<String>, ProtocolError> {
        self.frame
            .humanize_binding_name(deadline::remaining(b))
            .map(Some)
    }
    fn viewport(
        &self,
        b: Duration,
    ) -> Result<Option<crate::api::input::mouse::Viewport>, ProtocolError> {
        // Dispatch coordinates are in the top viewport even for frame targets.
        let raw = checked(self.evaluate_frame(
            &self.frame.frame_id(),
            "[innerWidth,innerHeight]",
            deadline::remaining(b),
        )?)?;
        Ok(Some(crate::api::input::mouse::Viewport {
            width: raw[0].as_f64().ok_or_else(|| {
                ProtocolError::response_msg("humanize", "invalid viewport dimensions")
            })?,
            height: raw[1].as_f64().ok_or_else(|| {
                ProtocolError::response_msg("humanize", "invalid viewport dimensions")
            })?,
        }))
    }
    fn watch_document(
        &self,
        token: Value,
        b: Duration,
    ) -> Result<Option<crate::api::input::document::DocumentWatch>, ProtocolError> {
        self.frame
            .humanize_document_watch(self.frame_id.as_deref(), token, deadline::remaining(b))
            .map(Some)
    }
    // Explicit cleanup grace bypasses the request cap, but retains its own
    // <=250 ms overrun budget and the facade's document-token check.
    fn cleanup_mouse(&self, p: MouseEventParams, b: Duration) -> Result<(), ProtocolError> {
        InputSink::mouse(self.frame.as_ref(), p, b)
    }
    fn cleanup_key(&self, p: KeyEventParams, b: Duration) -> Result<(), ProtocolError> {
        InputSink::key(self.frame.as_ref(), p, b)
    }
    fn cleanup_evaluate(&self, e: &str, b: Duration) -> Result<Value, ProtocolError> {
        self.evaluate_frame(
            &self
                .frame_id
                .clone()
                .unwrap_or_else(|| self.frame.frame_id()),
            e,
            b,
        )
    }
    fn mouse(&self, p: MouseEventParams, b: Duration) -> Result<(), ProtocolError> {
        InputSink::mouse(self.frame.as_ref(), p, deadline::remaining(b))
    }
    fn key(&self, p: KeyEventParams, b: Duration) -> Result<(), ProtocolError> {
        InputSink::key(self.frame.as_ref(), p, deadline::remaining(b))
    }
    fn wheel(&self, p: crate::api::WheelEventParams, b: Duration) -> Result<(), ProtocolError> {
        InputSink::wheel(self.frame.as_ref(), p, deadline::remaining(b))
    }
    fn insert_text(&self, t: &str, b: Duration) -> Result<(), ProtocolError> {
        InputSink::insert_text(self.frame.as_ref(), t, deadline::remaining(b))
    }
    fn evaluate(&self, e: &str, b: Duration) -> Result<Value, ProtocolError> {
        self.evaluate_frame(
            &self
                .frame_id
                .clone()
                .unwrap_or_else(|| self.frame.frame_id()),
            e,
            deadline::remaining(b),
        )
    }
    fn target_box(&self, selector: &str, b: Duration) -> Result<TargetBox, ProtocolError> {
        let end = Instant::now() + deadline::remaining(b);
        let q = js_query(selector);
        let raw=self.evaluate(&format!("(() => {{const el={q};if(!el)return null;const r=el.getBoundingClientRect();return {{x:r.x,y:r.y,w:r.width,h:r.height}};}})()"),end.saturating_duration_since(Instant::now()))?;
        let v = checked(raw)?;
        let n = |k| {
            v.get(k).and_then(Value::as_f64).ok_or_else(|| {
                ProtocolError::response_msg("humanize", format!("selector not found: {selector}"))
            })
        };
        let mut affine = [0., 0., 1., 1.];
        // Parents can move during a humanized approach. Measure every hop again.
        for (parent, selector) in &self.ancestors {
            let [x, y, sx, sy] = self.frame_geometry(parent, selector, end)?;
            affine = [
                affine[0] + x * affine[2],
                affine[1] + y * affine[3],
                affine[2] * sx,
                affine[3] * sy,
            ];
        }
        let [x, y, sx, sy] = affine;
        Ok(TargetBox {
            x: x + n("x")? * sx,
            y: y + n("y")? * sy,
            w: n("w")? * sx,
            h: n("h")? * sy,
        })
    }
    fn hit_test(&self, selector: &str, x: i32, y: i32, b: Duration) -> Result<bool, ProtocolError> {
        let end = Instant::now() + deadline::remaining(b);
        let (mut x, mut y) = (f64::from(x), f64::from(y));
        for (parent, selector) in &self.ancestors {
            let expr = crate::api::input::mouse::hit_test_expr(
                selector,
                x.round() as i32,
                y.round() as i32,
            );
            if checked(self.evaluate_frame(
                parent,
                &expr,
                deadline::remaining(end.saturating_duration_since(Instant::now())),
            )?)? != true
            {
                return Ok(false);
            }
            let [ox, oy, sx, sy] = self.frame_geometry(parent, selector, end)?;
            x = (x - ox) / sx;
            y = (y - oy) / sy;
        }
        let expr =
            crate::api::input::mouse::hit_test_expr(selector, x.round() as i32, y.round() as i32);
        Ok(checked(self.evaluate(&expr, end.saturating_duration_since(Instant::now()))?)? == true)
    }
}
impl ScopedSink {
    fn capture_contexts(&self) -> Result<HashMap<String, String>, ProtocolError> {
        let mut contexts = HashMap::new();
        for fid in self.ancestors.iter().map(|(fid, _)| fid.clone()).chain([
            self.frame.frame_id(),
            self.frame_id
                .clone()
                .unwrap_or_else(|| self.frame.frame_id()),
        ]) {
            contexts.insert(fid.clone(), self.frame.humanize_context(&fid)?);
        }
        Ok(contexts)
    }
    fn evaluate_frame(
        &self,
        frame: &str,
        expression: &str,
        budget: Duration,
    ) -> Result<Value, ProtocolError> {
        if let Some(contexts) = &self.contexts {
            let context = contexts.get(frame).ok_or_else(|| {
                ProtocolError::new(
                    ProtocolErrorKind::NavigationInterrupted,
                    Some("humanize".into()),
                    "navigation interrupted humanized input",
                )
            })?;
            self.frame
                .humanize_evaluate(frame, context, expression, budget)
        } else {
            self.frame
                .evaluate_in_frame_raw(frame, expression, true, budget)
        }
    }

    fn frame_geometry(
        &self,
        parent: &str,
        selector: &str,
        end: Instant,
    ) -> Result<[f64; 4], ProtocolError> {
        let q = js_query(selector);
        let expr=format!("(() => {{const el={q};if(!el)return null;const r=el.getBoundingClientRect();const cs=getComputedStyle(el);const sx=r.width/el.offsetWidth,sy=r.height/el.offsetHeight;return [r.x+((el.clientLeft||0)+(parseFloat(cs.paddingLeft)||0))*sx,r.y+((el.clientTop||0)+(parseFloat(cs.paddingTop)||0))*sy,sx,sy];}})()");
        let v = checked(self.evaluate_frame(
            parent,
            &expr,
            deadline::remaining(end.saturating_duration_since(Instant::now())),
        )?)?;
        let n = |i| {
            v.get(i)
                .and_then(Value::as_f64)
                .filter(|n| n.is_finite())
                .ok_or_else(|| {
                    ProtocolError::response_msg(
                        "humanize",
                        format!("--frame {selector}: iframe is not rendered"),
                    )
                })
        };
        let geometry = [n(0)?, n(1)?, n(2)?, n(3)?];
        if geometry[2] <= 0.0 || geometry[3] <= 0.0 {
            return Err(ProtocolError::response_msg(
                "humanize",
                format!("--frame {selector}: iframe is not rendered"),
            ));
        }
        Ok(geometry)
    }
}

fn checked(raw: Value) -> Result<Value, ProtocolError> {
    if let Some(e) = raw.get("exceptionDetails") {
        return Err(crate::api::selectors::selector_exception(e));
    }
    Ok(raw
        .pointer("/result/value")
        .or_else(|| raw.get("value"))
        .cloned()
        .unwrap_or(Value::Null))
}
fn report_data(mut data: Value, report: ActionReport) -> Value {
    if let Value::Object(fields) = serde_json::to_value(report).expect("report JSON") {
        data.as_object_mut().unwrap().extend(fields);
    }
    data
}
fn humanize_error_kind(error: &HumanizeError) -> ErrorKind {
    match error {
        HumanizeError::Timeout => ErrorKind::Timeout,
        HumanizeError::Covered(_) => ErrorKind::SelectorNotFound,
        HumanizeError::Dialog(_) => ErrorKind::DialogOpen,
        HumanizeError::Protocol(error) => match error.kind {
            ProtocolErrorKind::Closed | ProtocolErrorKind::Crashed => ErrorKind::PageClosed,
            ProtocolErrorKind::Timeout => ErrorKind::Timeout,
            ProtocolErrorKind::DialogOpened => ErrorKind::DialogOpen,
            ProtocolErrorKind::FrameDetached => ErrorKind::FrameDetached,
            ProtocolErrorKind::NavigationInterrupted
            | ProtocolErrorKind::NavigationBecameDownload => ErrorKind::Navigation,
            _ => ErrorKind::classify(&error.message),
        },
        HumanizeError::Stopped { reason, progress } => progress
            .get("kind")
            .and_then(|value| serde_json::from_value::<ErrorKind>(value.clone()).ok())
            .filter(|kind| *kind != ErrorKind::Other)
            .unwrap_or_else(|| ErrorKind::classify(reason)),
    }
}
fn failure(error: HumanizeError, request: &DaemonRequest) -> DaemonResponse {
    let kind = humanize_error_kind(&error);
    let (reason, progress) = match error {
        HumanizeError::Timeout => (
            "timeout: humanized input deadline exceeded".to_owned(),
            json!({}),
        ),
        HumanizeError::Covered(reason) => (reason, json!({})),
        HumanizeError::Stopped {
            reason,
            mut progress,
        } => {
            progress.as_object_mut().unwrap().remove("kind");
            (reason, progress)
        }
        HumanizeError::Protocol(e) => (e.message, json!({})),
        HumanizeError::Dialog(e) => {
            let metadata = e
                .data
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .unwrap_or_default();
            let mut value = match request {
                DaemonRequest::Click { x, y, .. } => json!({"clicked":true,"x":x,"y":y}),
                DaemonRequest::ClickSelector { selector, .. } => {
                    json!({"clicked":true,"selector":selector})
                }
                DaemonRequest::Hover { selector, .. } => {
                    json!({"hovered":true,"selector":selector})
                }
                DaemonRequest::Fill { selector, .. } => json!({"filled":false,"selector":selector}),
                DaemonRequest::Type { text, .. } => json!({"typed":text}),
                DaemonRequest::Press { key, .. } => json!({"pressed":key}),
                _ => json!({}),
            };
            if let Some(Value::Object(progress)) = metadata.get("progress") {
                value.as_object_mut().unwrap().extend(progress.clone());
            }
            if let Some(point) = value
                .get("last_point")
                .and_then(Value::as_array)
                .filter(|p| p.len() == 2)
                .cloned()
            {
                value["x"] = point[0].clone();
                value["y"] = point[1].clone();
            }
            let dialog = metadata
                .get("dialog")
                .cloned()
                .and_then(|d| serde_json::from_value(d).ok());
            let value = crate::cli::daemon::with_dialog(
                value,
                InteractionOutcome {
                    dialog,
                    ..Default::default()
                },
            );
            return DaemonResponse::ok(value);
        }
    };
    let frames = match request {
        DaemonRequest::ClickSelector { frames, .. }
        | DaemonRequest::Hover { frames, .. }
        | DaemonRequest::Fill { frames, .. }
        | DaemonRequest::Type { frames, .. }
        | DaemonRequest::Press { frames, .. } => frames.as_slice(),
        _ => &[],
    };
    let reason = scope_message(frames, reason);
    let mut response = DaemonResponse::err(reason);
    response.kind = Some(kind.as_str().to_owned());
    if progress.as_object().is_some_and(|o| !o.is_empty()) {
        response.data = Some(progress);
    }
    response
}
impl Instance {
    fn human_sink(
        &self,
        page_id: &str,
        frames: &[String],
        cap: Duration,
    ) -> Result<ScopedSink, String> {
        let frame = Arc::clone(&self.page(page_id)?.main_frame);
        let mut fid = frame.frame_id();
        let mut ancestors = Vec::new();
        for selector in frames {
            ancestors.push((fid.clone(), selector.clone()));
            fid = frame
                .resolve_child_frame(&fid, selector, deadline::remaining(cap))
                .map_err(|e| scoped_error(frames, e))?;
        }
        let mut sink = ScopedSink {
            frame,
            frame_id: if frames.is_empty() { None } else { Some(fid) },
            ancestors,
            contexts: None,
        };
        sink.contexts = Some(
            sink.capture_contexts()
                .map_err(|e| scoped_error(frames, e))?,
        );
        Ok(sink)
    }
}
/// Execute a selected humanized action; mode selection belongs to the manager.
pub(super) fn execute(
    inst: &mut Instance,
    profile: crate::api::input::profile::HumanProfile,
    request: &DaemonRequest,
    cap: Duration,
) -> Result<DaemonResponse, String> {
    use DaemonRequest::*;
    let (page_id, frames) = match request {
        Click { page_id, .. } | Scroll { page_id, .. } => (page_id, &[][..]),
        ClickSelector {
            page_id, frames, ..
        }
        | Hover {
            page_id, frames, ..
        }
        | Fill {
            page_id, frames, ..
        }
        | Type {
            page_id, frames, ..
        }
        | Press {
            page_id, frames, ..
        } => (page_id, frames.as_slice()),
        _ => unreachable!("input request"),
    };
    let _selectors = crate::api::selectors::SelectorScope::enter();
    let end = Instant::now() + deadline::remaining(cap);
    // Preserve the established frame bring-into-view path (R5).
    if !frames.is_empty() {
        match request {
            ClickSelector { selector, .. } | Hover { selector, .. } | Fill { selector, .. } => {
                inst.pointer_position(page_id, selector, frames, deadline::remaining(cap))?;
            }
            _ => {}
        }
    }
    let sink = inst.human_sink(page_id, frames, deadline::remaining(cap))?;
    match request {
        Type { .. } | Press { .. } => {
            inst.focus_frame(page_id, frames, deadline::remaining(cap))?
        }
        Fill { .. } if !frames.is_empty() => {
            inst.resolve_frames_with_focus(page_id, frames, deadline::remaining(cap), true)
                .map_err(|e| scoped_error(frames, e))?;
        }
        _ => {}
    }
    let interval = interval::declared(inst.browser.move_interval_ms());
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let humanizer = inst
        .humanizers
        .entry(page_id.clone())
        .or_insert_with(|| Humanizer::new(profile, interval, seed));
    match run(humanizer, &sink, request, end) {
        Ok(mut value) => {
            if let Some(dialog) = sink.frame.pending_dialog() {
                value["dialog"] = json!(dialog);
            }
            Ok(DaemonResponse::ok(value))
        }
        Err(error) => Ok(failure(error, request)),
    }
}

fn run(
    h: &mut Humanizer,
    sink: &ScopedSink,
    request: &DaemonRequest,
    end: Instant,
) -> Result<Value, HumanizeError> {
    use DaemonRequest::*;
    let dummy = TargetBox {
        x: 0.,
        y: 0.,
        w: 0.,
        h: 0.,
    };
    match request {
        Click { x, y, .. } => {
            let report = h.click(
                sink,
                None,
                TargetBox {
                    x: f64::from(*x),
                    y: f64::from(*y),
                    ..dummy
                },
                end,
            )?;
            Ok(report_data(json!({"clicked":true,"x":x,"y":y}), report))
        }
        ClickSelector {
            selector, frames, ..
        }
        | Hover {
            selector, frames, ..
        } => {
            let click = matches!(request, ClickSelector { .. });
            let report = if !frames.is_empty() {
                h.frame_pointer(sink, selector, dummy, end, click)?
            } else if click {
                h.click(sink, Some(selector), dummy, end)?
            } else {
                h.hover(sink, selector, dummy, end)?
            };
            let (x, y) = h.position();
            let mut data = json!({"selector":selector,"x":x,"y":y});
            data[if click { "clicked" } else { "hovered" }] = json!(true);
            Ok(report_data(data, report))
        }
        Fill {
            selector,
            value,
            frames,
            ..
        } => {
            let (tag, report) = h.fill(sink, selector, value, end, !frames.is_empty())?;
            Ok(report_data(
                json!({"filled":true,"selector":selector,"tag":tag,"value":value}),
                report,
            ))
        }
        Type { text, .. } => Ok(report_data(
            json!({"typed":text}),
            h.type_text(sink, text, end)?,
        )),
        Press { key, .. } => Ok(report_data(
            json!({"pressed":key}),
            h.press(sink, key, end)?,
        )),
        Scroll { selector, .. } => {
            let goal = selector
                .as_ref()
                .map_or(ScrollGoal::Bottom, |s| ScrollGoal::IntoView {
                    selector: s.clone(),
                });
            let report = h.scroll(sink, &goal, end)?;
            let data = sink.evaluate("({scrollX:window.scrollX,scrollY:window.scrollY,scrollHeight:document.documentElement.scrollHeight})",end.saturating_duration_since(Instant::now())).and_then(checked).map_err(|e| HumanizeError::from(e).with_report(&report))?;
            Ok(report_data(data, report))
        }
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::input::{mouse::MouseError, Interruption};
    use crate::cli::error_kind::ErrorKind;

    #[test]
    fn every_humanize_error_uses_error_kind_vocabulary() {
        let stopped = |kind, message: &str| {
            HumanizeError::from(MouseError::Stopped {
                kind: Interruption::Protocol(Box::new(ProtocolError::new(kind, None, message))),
                reason: message.into(),
                progress: 0.25,
                compressed: false,
                last: Some((10, 20)),
            })
        };
        let cases = vec![
            (
                stopped(ProtocolErrorKind::Response, "selector not found: #missing"),
                Some(ErrorKind::SelectorNotFound),
            ),
            (
                stopped(ProtocolErrorKind::Closed, "closed fixture"),
                Some(ErrorKind::PageClosed),
            ),
            (
                stopped(ProtocolErrorKind::Crashed, "crashed fixture"),
                Some(ErrorKind::PageClosed),
            ),
            (
                stopped(
                    ProtocolErrorKind::NavigationInterrupted,
                    "navigation interrupted humanized input",
                ),
                Some(ErrorKind::Navigation),
            ),
            (
                stopped(ProtocolErrorKind::Timeout, "budget exhausted"),
                Some(ErrorKind::Timeout),
            ),
            (
                stopped(ProtocolErrorKind::Transport, "transport interrupted"),
                Some(ErrorKind::Other),
            ),
            (
                HumanizeError::Stopped {
                    reason: "unrecognized interruption".into(),
                    progress: json!({"kind":"protocol","typed":1}),
                },
                Some(ErrorKind::Other),
            ),
            (
                HumanizeError::Protocol(ProtocolError::new(
                    ProtocolErrorKind::Response,
                    None,
                    "invalid argument: bad input",
                )),
                Some(ErrorKind::InvalidArgument),
            ),
            (
                HumanizeError::Protocol(ProtocolError::new(
                    ProtocolErrorKind::Closed,
                    None,
                    "closed fixture",
                )),
                Some(ErrorKind::PageClosed),
            ),
            (
                HumanizeError::Protocol(ProtocolError::new(
                    ProtocolErrorKind::Crashed,
                    None,
                    "crashed fixture",
                )),
                Some(ErrorKind::PageClosed),
            ),
            (
                HumanizeError::Covered("target moved or is covered: #b".into()),
                Some(ErrorKind::SelectorNotFound),
            ),
            (HumanizeError::Timeout, Some(ErrorKind::Timeout)),
            (
                HumanizeError::Dialog(ProtocolError::new(
                    ProtocolErrorKind::DialogOpened,
                    None,
                    "dialog",
                )),
                None,
            ),
        ];
        let request = DaemonRequest::Press {
            instance_id: "i".into(),
            page_id: "p1".into(),
            key: "Enter".into(),
            frames: vec![],
            timeout_secs: 30,
        };
        for (error, expected) in cases {
            let label = format!("{error:?}");
            let kind = humanize_error_kind(&error);
            assert_eq!(kind, expected.unwrap_or(ErrorKind::DialogOpen), "{label}");
            let response = failure(error, &request);
            assert_eq!(
                response.kind.as_deref(),
                expected.map(ErrorKind::as_str),
                "{label}: {response:?}"
            );
            if let Some(kind) = response.kind {
                let _: ErrorKind =
                    serde_json::from_value(json!(kind)).expect("stable ErrorKind value");
            } else {
                assert!(
                    response.ok,
                    "dialogs retain the success-with-dialog outcome"
                );
            }
        }
    }
}
