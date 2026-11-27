//! Shared manager entry points for raw and humanized input.
use super::*;
use crate::cli::{
    error_kind::ErrorKind,
    ipc::{DaemonRequest, DaemonResponse},
};
use serde_json::{Map, Value};

/// Additional acknowledged information from a humanized action.
#[derive(Debug, Default, serde::Serialize)]
pub struct InteractionReport {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pasted: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub scroll_fallback: bool,
    #[serde(
        rename = "humanize_compressed",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub compressed: bool,
    /// Interrupted typing/path progress, flattened into the daemon result.
    #[serde(flatten)]
    pub progress: Map<String, Value>,
}

/// Full interaction result for callers that need the report as well as the value.
#[derive(Debug)]
pub struct InteractionResult {
    /// Operation fields (for example x/y, tag, or scroll geometry).
    pub data: Value,
    pub outcome: InteractionOutcome,
}
impl InteractionResult {
    fn from_response(response: DaemonResponse) -> Result<Self, InteractionError> {
        if !response.ok {
            let message = response.error.unwrap_or_default();
            let kind = response
                .kind
                .and_then(|k| serde_json::from_value(json!(k)).ok())
                .unwrap_or_else(|| ErrorKind::classify(&message));
            return Err(InteractionError {
                message,
                kind,
                progress: response.data,
            });
        }
        let mut data = response.data.unwrap_or_else(|| json!({}));
        let fields = data.as_object_mut().ok_or_else(|| InteractionError {
            message: "invalid interaction response: expected an object".into(),
            kind: ErrorKind::Other,
            progress: None,
        })?;
        let dialog = fields
            .remove("dialog")
            .and_then(|v| serde_json::from_value(v).ok());
        let mut report = InteractionReport {
            warnings: fields
                .remove("warnings")
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default(),
            pasted: fields
                .remove("pasted")
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default(),
            scroll_fallback: fields
                .remove("scroll_fallback")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            compressed: fields
                .remove("humanize_compressed")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            ..Default::default()
        };
        for key in ["path_completed", "last_point", "sent"] {
            if let Some(value) = fields.remove(key) {
                report.progress.insert(key.into(), value);
            }
        }
        if fields.get("typed").is_some_and(Value::is_number) {
            report
                .progress
                .insert("typed".into(), fields.remove("typed").unwrap());
        }
        Ok(Self {
            data,
            outcome: InteractionOutcome { dialog, report },
        })
    }
    /// Render the existing flat daemon result without losing partial progress.
    pub fn into_value(self) -> Value {
        crate::cli::daemon::with_dialog(self.data, self.outcome)
    }
    pub(super) fn into_click_selector(
        self,
        frames: &[String],
    ) -> Result<(i32, i32, InteractionOutcome), InteractionError> {
        // A real acknowledged position can accompany a dialog. Keep its outcome,
        // as the raw selector-click API does, but never synthesize coordinates.
        let (x, y) = self
            .position()
            .map_err(|_| self.legacy_error("click (move)", frames))?;
        Ok((x, y, self.outcome))
    }
    pub(super) fn into_hover(self, frames: &[String]) -> Result<(i32, i32), InteractionError> {
        self.require_complete("hover", frames)?;
        self.position()
            .map_err(|_| self.legacy_error("hover", frames))
    }
    pub(super) fn into_fill(self, frames: &[String]) -> Result<String, InteractionError> {
        // A clear/focus evaluate can open a dialog before typing starts. Raw
        // fill returns that evaluate error directly; typing adds its prefix.
        let operation = if self.outcome.report.progress.contains_key("typed") {
            "type"
        } else {
            ""
        };
        self.require_complete(operation, frames)?;
        self.data["tag"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| self.legacy_error("type", frames))
    }
    pub(super) fn into_type(self, frames: &[String]) -> Result<(), InteractionError> {
        self.require_complete("type", frames)
    }
    fn require_complete(&self, operation: &str, frames: &[String]) -> Result<(), InteractionError> {
        if self.outcome.dialog.is_some() || !self.outcome.report.progress.is_empty() {
            Err(self.legacy_error(operation, frames))
        } else {
            Ok(())
        }
    }
    fn legacy_error(&self, operation: &str, frames: &[String]) -> InteractionError {
        let error = self.outcome.dialog.as_ref().map_or_else(
            || {
                ProtocolError::response_msg(
                    "humanize",
                    "humanized input interrupted before completion",
                )
            },
            |dialog| ProtocolError::dialog_opened(None, dialog),
        );
        let mut result = InteractionError::from(if operation.is_empty() {
            scoped_error(frames, error)
        } else {
            operation_error(frames, operation, error)
        });
        let mut progress = serde_json::to_value(&self.outcome.report).expect("interaction report");
        if let Some(dialog) = &self.outcome.dialog {
            progress["dialog"] = json!(dialog);
        }
        if self.data["filled"] == false {
            progress["filled"] = json!(false);
        }
        if progress.as_object().is_some_and(|o| !o.is_empty()) {
            result.progress = Some(progress);
        }
        result
    }
    pub(crate) fn position(&self) -> Result<(i32, i32), InteractionError> {
        let coordinate = |key: &str| self.data[key].as_i64().and_then(|n| i32::try_from(n).ok());
        coordinate("x")
            .zip(coordinate("y"))
            .ok_or_else(|| self.legacy_error("click (move)", &[]))
    }
}

/// Structured error for report-preserving interaction entry points.
#[derive(Debug)]
pub struct InteractionError {
    pub message: String,
    pub kind: ErrorKind,
    pub progress: Option<Value>,
}
impl From<String> for InteractionError {
    fn from(message: String) -> Self {
        let kind = ErrorKind::classify(&message);
        Self {
            message,
            kind,
            progress: None,
        }
    }
}
impl std::fmt::Display for InteractionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for InteractionError {}
impl InteractionError {
    pub(crate) fn into_response(self) -> DaemonResponse {
        let mut response = DaemonResponse::err(self.message);
        response.kind = Some(self.kind.as_str().into());
        response.data = self.progress;
        response
    }
}

impl InstanceManager {
    // The sole decision about input mode. Both legacy public methods and the
    // daemon delegate to the report-preserving manager methods below.
    fn perform_interaction(
        &self,
        request: DaemonRequest,
        cap: Duration,
    ) -> Result<InteractionResult, InteractionError> {
        let id = match &request {
            DaemonRequest::Click { instance_id, .. }
            | DaemonRequest::ClickSelector { instance_id, .. }
            | DaemonRequest::Hover { instance_id, .. }
            | DaemonRequest::Fill { instance_id, .. }
            | DaemonRequest::Type { instance_id, .. }
            | DaemonRequest::Press { instance_id, .. }
            | DaemonRequest::Scroll { instance_id, .. } => instance_id,
            _ => unreachable!("input request"),
        };
        let response = self
            .with_instance(id, |inst, _| {
                #[cfg(feature = "humanize")]
                if let Some(profile) = inst.human_profile.clone() {
                    return super::humanized::execute(inst, profile, &request, cap);
                }
                raw_interaction(inst, &request, cap).map(DaemonResponse::ok)
            })
            .map_err(InteractionError::from)?;
        InteractionResult::from_response(response)
    }
    /// Coordinate click with the full humanized report and a request budget.
    pub fn click_with_outcome(
        &self,
        instance_id: &str,
        page_id: &str,
        x: i32,
        y: i32,
        timeout: Duration,
    ) -> Result<InteractionResult, InteractionError> {
        self.perform_interaction(
            DaemonRequest::Click {
                instance_id: instance_id.into(),
                page_id: page_id.into(),
                x,
                y,
                timeout_secs: timeout.as_secs(),
            },
            timeout,
        )
    }
    /// Selector click, preserving reports and structured interruption progress.
    pub fn click_selector_with_outcome(
        &self,
        instance_id: &str,
        page_id: &str,
        selector: &str,
        frames: &[String],
        timeout: Duration,
    ) -> Result<InteractionResult, InteractionError> {
        self.perform_interaction(
            DaemonRequest::ClickSelector {
                instance_id: instance_id.into(),
                page_id: page_id.into(),
                selector: selector.into(),
                frames: frames.to_vec(),
                timeout_secs: timeout.as_secs(),
            },
            timeout,
        )
    }
    /// Hover with the full report. `hover` retains its coordinate tuple.
    pub fn hover_with_outcome(
        &self,
        instance_id: &str,
        page_id: &str,
        selector: &str,
        frames: &[String],
        timeout: Duration,
    ) -> Result<InteractionResult, InteractionError> {
        self.perform_interaction(
            DaemonRequest::Hover {
                instance_id: instance_id.into(),
                page_id: page_id.into(),
                selector: selector.into(),
                frames: frames.to_vec(),
                timeout_secs: timeout.as_secs(),
            },
            timeout,
        )
    }
    /// Fill with the full report. `fill` retains its tag-name result.
    pub fn fill_with_outcome(
        &self,
        instance_id: &str,
        page_id: &str,
        selector: &str,
        value: &str,
        frames: &[String],
        timeout: Duration,
    ) -> Result<InteractionResult, InteractionError> {
        self.perform_interaction(
            DaemonRequest::Fill {
                instance_id: instance_id.into(),
                page_id: page_id.into(),
                selector: selector.into(),
                value: value.into(),
                frames: frames.to_vec(),
                timeout_secs: timeout.as_secs(),
            },
            timeout,
        )
    }
    /// Type into the focused element, retaining paste and partial-typing data.
    pub fn insert_text_with_outcome(
        &self,
        instance_id: &str,
        page_id: &str,
        text: &str,
        frames: &[String],
        timeout: Duration,
    ) -> Result<InteractionResult, InteractionError> {
        self.perform_interaction(
            DaemonRequest::Type {
                instance_id: instance_id.into(),
                page_id: page_id.into(),
                text: text.into(),
                frames: frames.to_vec(),
                timeout_secs: timeout.as_secs(),
            },
            timeout,
        )
    }
    /// Named key press with the full report.
    pub fn press_with_outcome(
        &self,
        instance_id: &str,
        page_id: &str,
        key: &str,
        frames: &[String],
        timeout: Duration,
    ) -> Result<InteractionResult, InteractionError> {
        self.perform_interaction(
            DaemonRequest::Press {
                instance_id: instance_id.into(),
                page_id: page_id.into(),
                key: key.into(),
                frames: frames.to_vec(),
                timeout_secs: timeout.as_secs(),
            },
            timeout,
        )
    }
    /// Scroll with the full report.
    pub fn scroll_with_outcome(
        &self,
        instance_id: &str,
        page_id: &str,
        selector: Option<&str>,
        timeout: Duration,
    ) -> Result<InteractionResult, InteractionError> {
        self.perform_interaction(
            DaemonRequest::Scroll {
                instance_id: instance_id.into(),
                page_id: page_id.into(),
                selector: selector.map(str::to_owned),
                timeout_secs: timeout.as_secs(),
            },
            timeout,
        )
    }
}
fn raw_interaction(
    inst: &Instance,
    request: &DaemonRequest,
    cap: Duration,
) -> Result<Value, String> {
    use DaemonRequest::*;
    let budget = deadline::remaining(cap);
    match request {
        Click { page_id, x, y, .. } => {
            if budget.is_zero() {
                return Err("timeout: coordinate click budget exhausted".into());
            }
            inst.click_with_timeout(page_id, *x, *y, budget)
                .map(|outcome| {
                    crate::cli::daemon::with_dialog(json!({"clicked":true,"x":x,"y":y}), outcome)
                })
        }
        ClickSelector {
            page_id,
            selector,
            frames,
            ..
        } => inst
            .click_selector(page_id, selector, frames, budget)
            .map(|(x, y, outcome)| {
                crate::cli::daemon::with_dialog(
                    json!({"clicked":true,"selector":selector,"x":x,"y":y}),
                    outcome,
                )
            }),
        Hover {
            page_id,
            selector,
            frames,
            ..
        } => inst
            .hover(page_id, selector, frames, budget)
            .map(|(x, y)| json!({"hovered":true,"selector":selector,"x":x,"y":y})),
        Fill {
            page_id,
            selector,
            value,
            frames,
            ..
        } => inst
            .fill(page_id, selector, value, frames, budget)
            .map(|tag| json!({"filled":true,"selector":selector,"tag":tag,"value":value})),
        Type {
            page_id,
            text,
            frames,
            ..
        } => inst
            .insert_text(page_id, text, frames, budget)
            .map(|()| json!({"typed":text})),
        Press {
            page_id,
            key,
            frames,
            ..
        } => inst
            .press(page_id, key, frames, budget)
            .map(|outcome| crate::cli::daemon::with_dialog(json!({"pressed":key}), outcome)),
        Scroll {
            page_id, selector, ..
        } => inst.scroll(page_id, selector.as_deref(), budget),
        _ => unreachable!("input request"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_coordinate_click_uses_execution_budget() {
        use super::super::phase_tests::{Harness, Phase};
        let harness = Harness::new(Phase::ClickMove);
        let request = DaemonRequest::Click {
            instance_id: "i".into(),
            page_id: "p".into(),
            x: 10,
            y: 20,
            timeout_secs: 1,
        };
        let started = std::time::Instant::now();
        let result = raw_interaction(&harness.instance, &request, Duration::from_millis(25));
        assert!(result.is_err(), "{result:?}");
        assert!(
            started.elapsed() < Duration::from_millis(150),
            "{:?}",
            started.elapsed()
        );
        assert!(harness.stalled.load(Ordering::SeqCst));
    }
    #[test]
    fn raw_coordinate_click_rejects_exhausted_budget_before_input() {
        use super::super::phase_tests::{Harness, Phase};
        let harness = Harness::new(Phase::ClickMove);
        let request = DaemonRequest::Click {
            instance_id: "i".into(),
            page_id: "p".into(),
            x: 10,
            y: 20,
            timeout_secs: 0,
        };
        let result = raw_interaction(&harness.instance, &request, Duration::ZERO);
        assert!(result.is_err(), "{result:?}");
        assert!(!harness.stalled.load(Ordering::SeqCst));
    }
    #[test]
    fn malformed_interaction_success_returns_error() {
        let result = InteractionResult::from_response(DaemonResponse::ok(json!([])));
        assert!(result.is_err());
    }
    fn interrupted(data: Value) -> InteractionResult {
        InteractionResult::from_response(DaemonResponse::ok(data)).unwrap()
    }
    fn assert_dialog_error<T: std::fmt::Debug>(result: Result<T, InteractionError>, message: &str) {
        let error = result.unwrap_err();
        assert_eq!(error.message, message);
        assert_eq!(error.kind, ErrorKind::DialogOpen);
        assert_eq!(ErrorKind::classify(&error.message), ErrorKind::DialogOpen);
    }
    #[test]
    fn legacy_fill_rejects_dialog_instead_of_empty_tag() {
        assert_dialog_error(interrupted(json!({"filled":true,"typed":0,"dialog":{"id":"d","kind":"alert","message":"stop","default_value":null}})).into_fill(&[]), "type failed: open alert dialog: \"stop\"");
        assert_dialog_error(interrupted(json!({"tag":"input","typed":1,"dialog":{"id":"d","kind":"alert","message":"stop","default_value":null}})).into_fill(&["#f".into()]), "--frame #f: type failed: open alert dialog: \"stop\"");
    }
    #[test]
    fn legacy_fill_dialog_while_clearing_keeps_raw_evaluation_error() {
        assert_dialog_error(interrupted(json!({"filled":true,"dialog":{"id":"d","kind":"alert","message":"stop","default_value":null}})).into_fill(&[]), "open alert dialog: \"stop\"");
    }
    #[test]
    fn legacy_type_rejects_partial_typing_dialog() {
        assert_dialog_error(interrupted(json!({"typed":1,"dialog":{"id":"d","kind":"alert","message":"stop","default_value":null}})).into_type(&[]), "type failed: open alert dialog: \"stop\"");
        assert!(interrupted(json!({"typed":1})).into_type(&[]).is_err());
    }
    #[test]
    fn legacy_hover_rejects_dialog_even_with_position() {
        assert_dialog_error(interrupted(json!({"x":20,"y":30,"path_completed":0.5,"dialog":{"id":"d","kind":"alert","message":"stop","default_value":null}})).into_hover(&[]), "hover failed: open alert dialog: \"stop\"");
    }
    #[test]
    fn legacy_click_selector_never_invents_dialog_coordinates() {
        assert_dialog_error(interrupted(json!({"clicked":true,"dialog":{"id":"d","kind":"alert","message":"stop","default_value":null}})).into_click_selector(&[]), "click (move) failed: open alert dialog: \"stop\"");
        assert!(interrupted(json!({"clicked":true}))
            .into_click_selector(&[])
            .is_err());
        let (x,y,outcome) = interrupted(json!({"x":20,"y":30,"dialog":{"id":"d","kind":"alert","message":"stop","default_value":null}})).into_click_selector(&[]).unwrap();
        assert_eq!((x, y), (20, 30));
        assert_eq!(outcome.dialog.unwrap().message, "stop");
    }
    #[test]
    fn incomplete_fill_rust_error_keeps_dialog_and_accumulated_report() {
        let data = json!({"filled":false,"selector":"#i","typed":0,"warnings":["cadence"],"scroll_fallback":true,"humanize_compressed":true,"dialog":{"id":"d","kind":"alert","message":"stop","default_value":null}});
        let result = InteractionResult::from_response(DaemonResponse::ok(data)).unwrap();
        assert_eq!(result.data["filled"], false);
        let error = result.into_fill(&["#f".into()]).unwrap_err();
        assert_eq!(error.kind, ErrorKind::DialogOpen);
        assert!(error.message.contains("--frame #f"));
        let progress = error.progress.unwrap();
        for key in ["scroll_fallback", "humanize_compressed"] {
            assert_eq!(progress[key], true);
        }
        assert_eq!(progress["filled"], false);
        assert_eq!(progress["typed"], 0);
        assert_eq!(progress["dialog"]["message"], "stop");
        assert_eq!(progress["warnings"], json!(["cadence"]));
    }
    #[test]
    fn reports_survive_the_manager_and_daemon_boundary() {
        let data = json!({"filled":true,"selector":"#i","tag":"input","value":"🙂","warnings":["cadence warning"],"pasted":["🙂"],"scroll_fallback":true,"humanize_compressed":true});
        let result = InteractionResult::from_response(DaemonResponse::ok(data.clone())).unwrap();
        assert_eq!(result.outcome.report.warnings, ["cadence warning"]);
        assert_eq!(result.outcome.report.pasted, ["🙂"]);
        assert!(result.outcome.report.scroll_fallback && result.outcome.report.compressed);
        assert_eq!(result.into_value(), data);
        let dialog = json!({"pressed":"Enter","typed":1,"pasted":["🙂"],"path_completed":0.5,"last_point":null,"dialog":{"id":"d","kind":"alert","message":"stop","default_value":null}});
        let result = InteractionResult::from_response(DaemonResponse::ok(dialog.clone())).unwrap();
        assert_eq!(result.outcome.report.progress["typed"], 1);
        assert_eq!(result.outcome.dialog.as_ref().unwrap().message, "stop");
        assert_eq!(result.into_value(), dialog);
    }
    #[test]
    fn interruption_errors_preserve_wire_kind_and_progress() {
        let mut response = DaemonResponse::err("timeout: partial typing");
        response.kind = Some("timeout".into());
        response.data = Some(json!({"typed":1,"pasted":["🙂"]}));
        let expected = serde_json::to_value(&response).unwrap();
        let error = InteractionResult::from_response(response).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Timeout);
        assert_eq!(error.progress.as_ref().unwrap()["typed"], 1);
        assert_eq!(
            serde_json::to_value(error.into_response()).unwrap(),
            expected
        );
    }
}
