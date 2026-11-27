//! Stateful integration of the input planners for one page.
use super::{
    interval::{self, MoveInterval},
    keyboard, keys,
    mouse::{self, MouseError, PointerState, TargetBox},
    pacing::{self, InputSink, SystemClock, Timed, TimedEvent},
    profile::HumanProfile,
    rng::SeededRng,
    wheel::{self, ScrollGoal},
};
use crate::{
    api::{KeyEventParams, MouseEventParams, WheelEventParams},
    protocol::errors::{ProtocolError, ProtocolErrorKind},
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub const OFFICIAL_WARNING: &str = "running at 125 Hz (official Camoufox move interval 8 ms)";
const DOCUMENT_READ: &str = "(() => { const state = window[Symbol.for('camoufox.humanize.document')]; return state && !state.unloading ? state.token : null; })()";

/// Structured stop cause, preserved by planners without inspecting error text.
#[derive(Debug)]
pub enum Interruption {
    Deadline,
    Protocol(Box<ProtocolError>),
}
impl Interruption {
    pub(crate) fn safe_cleanup(&self) -> bool {
        match self {
            Self::Deadline => true,
            Self::Protocol(e) => !keyboard::navigation_like(e),
        }
    }
}
impl std::fmt::Display for Interruption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Deadline => f.write_str("timeout: humanized input deadline exceeded"),
            Self::Protocol(e) => e.fmt(f),
        }
    }
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct ActionReport {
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
}
impl ActionReport {
    pub fn merge(&mut self, other: Self) {
        for warning in other.warnings {
            if !self.warnings.contains(&warning) {
                self.warnings.push(warning);
            }
        }
        self.pasted.extend(other.pasted);
        self.scroll_fallback |= other.scroll_fallback;
        self.compressed |= other.compressed;
    }
}

#[derive(Debug)]
pub enum HumanizeError {
    Dialog(ProtocolError),
    Stopped { reason: String, progress: Value },
    Covered(String),
    Timeout,
    Protocol(ProtocolError),
}
impl From<ProtocolError> for HumanizeError {
    fn from(error: ProtocolError) -> Self {
        match error.kind {
            ProtocolErrorKind::DialogOpened
            | ProtocolErrorKind::Timeout
            | ProtocolErrorKind::FrameDetached
            | ProtocolErrorKind::NavigationInterrupted
            | ProtocolErrorKind::Closed
            | ProtocolErrorKind::Crashed
            | ProtocolErrorKind::NavigationBecameDownload => {
                Self::interrupted(Interruption::Protocol(Box::new(error)), json!({}))
            }
            _ => Self::Protocol(error),
        }
    }
}
impl HumanizeError {
    /// Retain every acknowledged fallback and timing decision on failure.
    pub(crate) fn with_report(self, report: &ActionReport) -> Self {
        let mut error = match self {
            Self::Covered(reason) => Self::Stopped {
                reason,
                progress: json!({"kind":"selector_not_found"}),
            },
            Self::Timeout => Self::Stopped {
                reason: "timeout: humanized input deadline exceeded".into(),
                progress: json!({"kind":"timeout"}),
            },
            Self::Protocol(mut error) => {
                let progress = error
                    .data
                    .take()
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                    .filter(Value::is_object)
                    .unwrap_or_else(|| json!({}));
                Self::interrupted(Interruption::Protocol(Box::new(error)), progress)
            }
            other => other,
        };
        let merge = |progress: &mut Value| {
            let Some(fields) = progress.as_object_mut() else {
                return;
            };
            let Value::Object(extra) = serde_json::to_value(report).expect("action report") else {
                return;
            };
            for (key, value) in extra {
                match fields.get_mut(&key) {
                    Some(Value::Array(values)) => {
                        if let Value::Array(incoming) = value {
                            for item in incoming {
                                if key != "warnings" || !values.contains(&item) {
                                    values.push(item);
                                }
                            }
                        }
                    }
                    Some(Value::Bool(current)) => *current |= value.as_bool().unwrap_or(false),
                    _ => {
                        fields.insert(key, value);
                    }
                }
            }
        };
        match &mut error {
            Self::Stopped { progress, .. } => merge(progress),
            Self::Dialog(error) => {
                let mut metadata = error
                    .data
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or_else(|| json!({}));
                if !metadata["progress"].is_object() {
                    metadata["progress"] = json!({});
                }
                merge(&mut metadata["progress"]);
                error.data = Some(metadata.to_string());
            }
            _ => {}
        }
        error
    }
    fn interrupted(kind: Interruption, mut progress: Value) -> Self {
        if let Interruption::Protocol(error) = &kind {
            if error.kind != ProtocolErrorKind::DialogOpened {
                if let Some(Value::Object(metadata)) = error
                    .data
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                {
                    for (key, value) in metadata {
                        progress
                            .as_object_mut()
                            .expect("progress object")
                            .entry(key)
                            .or_insert(value);
                    }
                }
            }
        }
        let reason = match &kind {
            Interruption::Protocol(error) => error.message.clone(),
            Interruption::Deadline => kind.to_string(),
        };
        match kind {
            Interruption::Protocol(mut error) if error.kind == ProtocolErrorKind::DialogOpened => {
                let metadata = error
                    .data
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or(Value::Null);
                let dialog = if let Some(dialog) = metadata.get("dialog") {
                    if let Some(fields) = metadata.as_object() {
                        for (key, value) in fields {
                            if key != "dialog" {
                                progress[key] = value.clone();
                            }
                        }
                    }
                    dialog.clone()
                } else {
                    metadata
                };
                error.data = Some(json!({"dialog":dialog,"progress":progress}).to_string());
                Self::Dialog(*error)
            }
            other => {
                progress["kind"] = json!(match other {
                    Interruption::Deadline => "timeout",
                    Interruption::Protocol(e) => match e.kind {
                        ProtocolErrorKind::Timeout => "timeout",
                        ProtocolErrorKind::Closed | ProtocolErrorKind::Crashed => "page_closed",
                        ProtocolErrorKind::FrameDetached => "frame_detached",
                        ProtocolErrorKind::NavigationInterrupted
                        | ProtocolErrorKind::NavigationBecameDownload => "navigation",
                        _ => "other",
                    },
                });
                Self::Stopped { reason, progress }
            }
        }
    }
}
impl From<MouseError> for HumanizeError {
    fn from(error: MouseError) -> Self {
        match error {
            MouseError::Stopped {
                kind,
                progress,
                last,
                compressed,
                ..
            } => Self::interrupted(kind, json!({"path_completed":progress,"last_point":last}))
                .with_report(&ActionReport {
                    compressed,
                    ..Default::default()
                }),
            MouseError::Covered(s) => Self::Covered(s),
            MouseError::Protocol(e) => e.into(),
            MouseError::Invalid(s) => Self::Protocol(ProtocolError::response_msg("humanize", s)),
        }
    }
}

pub struct Humanizer {
    profile: HumanProfile,
    pointer: PointerState,
    interval: MoveInterval,
    verified: bool,
    seed: u64,
    document: Option<Value>,
    first_action: bool,
    warning_pending: bool,
}
impl Humanizer {
    pub fn new(profile: HumanProfile, interval: MoveInterval, seed: u64) -> Self {
        Self {
            profile,
            pointer: PointerState { x: 0., y: 0. },
            interval: if interval.ms.is_finite() && interval.ms > 0.0 {
                interval
            } else {
                interval::declared(None)
            },
            verified: false,
            seed,
            document: None,
            first_action: true,
            warning_pending: false,
        }
    }
    pub fn position(&self) -> (i32, i32) {
        (self.pointer.x.floor() as i32, self.pointer.y.floor() as i32)
    }
    fn next_seed(&mut self) -> u64 {
        self.seed = SeededRng::new(self.seed).next_u64();
        self.seed
    }
    fn begin<'a, S: InputSink>(
        &mut self,
        sink: &'a S,
        deadline: Instant,
    ) -> Result<GuardedSink<'a, S>, HumanizeError> {
        self.profile.validate().map_err(|e| {
            HumanizeError::Protocol(ProtocolError::response_msg("humanize", e.to_string()))
        })?;
        self.warning_pending = self.first_action && self.interval.ms == 8.0;
        self.first_action = false;
        let sink = match sink.bind_action()? {
            Some(bound) => ActionSink::Bound(bound),
            None => ActionSink::Borrowed(sink),
        };
        let token = super::document::random_hex()?;
        let binding = sink.document_binding(budget(deadline)?)?;
        let expr = format!(
            "(() => {{
                const key = Symbol.for('camoufox.humanize.document');
                let state = window[key];
                if (!state) {{
                    state = {{ token: {}, unloading: false }};
                    window[key] = state;
                    const unloading = event => {{
                        if (event.isTrusted) {{
                            state.unloading = true;
                            globalThis[{}]?.(state.token);
                        }}
                    }};
                    window.addEventListener('beforeunload', unloading, true);
                    window.addEventListener('pagehide', unloading, true);
                    window.addEventListener('pageshow', event => {{ if (event.isTrusted) state.unloading = false; }}, true);
                }}
                state.unloading = false;
                return state.token;
            }})()",
            json!(token), json!(binding.unwrap_or_default())
        );
        let document = value(sink.evaluate(&expr, budget(deadline)?)?)?;
        if document.is_null() {
            return Err(ProtocolError::new(
                ProtocolErrorKind::NavigationInterrupted,
                Some("humanize".into()),
                "navigation interrupted humanized input",
            )
            .into());
        }
        if self.document.as_ref() != Some(&document) {
            self.verified = false;
            self.document = Some(document.clone());
        }
        let watch = sink.watch_document(document.clone(), budget(deadline)?)?;
        let guarded = GuardedSink {
            sink,
            document,
            watch,
            viewport: std::cell::OnceCell::new(),
        };
        // Re-read after subscribing/installing the binding to close setup races.
        guarded.check(budget(deadline)?)?;
        Ok(guarded)
    }
    fn report(&mut self) -> ActionReport {
        let mut report = ActionReport::default();
        if std::mem::take(&mut self.warning_pending) {
            report.warnings.push(OFFICIAL_WARNING.into());
        }
        report
    }
    fn approach<S: InputSink>(
        &mut self,
        sink: &S,
        to: (f64, f64),
        target: &TargetBox,
        deadline: Instant,
        report: &mut ActionReport,
    ) -> Result<(), HumanizeError> {
        let verify = !self.verified;
        if verify {
            value(sink.evaluate(interval::RECORDER_INSTALL_JS, budget(deadline)?)?)?;
        }
        let seed = self.next_seed();
        let outcome = mouse::move_to(
            sink,
            &mut self.pointer,
            to,
            target,
            &self.profile,
            self.interval.ms,
            deadline,
            seed,
        )?;
        report.compressed |= outcome.compressed;
        if verify {
            let raw = (|| {
                value(sink.evaluate(interval::RECORDER_READ_JS, budget(deadline)?)?)
                    .map_err(HumanizeError::from)
            })()
            .map_err(|e| pointer_progress(e, 1.0, self.position(), false))?;
            let gaps: Vec<f64> = raw
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_f64)
                .collect();
            let check = interval::reconcile(self.interval, interval::measured_from_gaps(&gaps));
            self.interval = check.interval;
            if let Some(warning) = check.warning {
                report.warnings.push(warning);
            }
            self.verified = true;
        }
        Ok(())
    }
    fn scroll_with_sink<S: InputSink>(
        &mut self,
        sink: &S,
        goal: &ScrollGoal,
        deadline: Instant,
        report: &mut ActionReport,
    ) -> Result<(), HumanizeError> {
        if let Some(region) = wheel::scroll_region(sink, goal, deadline)? {
            let aim = (region.x + region.w / 2.0, region.y + region.h / 2.0);
            self.approach(sink, aim, &region, deadline, report)?;
        }
        let seed = self.next_seed();
        report.scroll_fallback |=
            wheel::scroll(sink, self.position(), goal, &self.profile, deadline, seed)?.fallback;
        Ok(())
    }
    pub fn hover<S: InputSink>(
        &mut self,
        sink: &S,
        selector: &str,
        target: TargetBox,
        deadline: Instant,
    ) -> Result<ActionReport, HumanizeError> {
        self.pointer_action(sink, Some(selector), target, deadline, false, true)
    }
    pub fn click<S: InputSink>(
        &mut self,
        sink: &S,
        selector: Option<&str>,
        target: TargetBox,
        deadline: Instant,
    ) -> Result<ActionReport, HumanizeError> {
        self.pointer_action(sink, selector, target, deadline, true, true)
    }
    /// Frame targets have already been brought into view by the CLI's frame resolver.
    pub fn frame_pointer<S: InputSink>(
        &mut self,
        sink: &S,
        selector: &str,
        target: TargetBox,
        deadline: Instant,
        click: bool,
    ) -> Result<ActionReport, HumanizeError> {
        let mut report = self
            .pointer_action(sink, Some(selector), target, deadline, click, false)
            .map_err(|e| {
                e.with_report(&ActionReport {
                    scroll_fallback: true,
                    ..Default::default()
                })
            })?;
        report.scroll_fallback = true;
        Ok(report)
    }
    fn pointer_action<S: InputSink>(
        &mut self,
        sink: &S,
        selector: Option<&str>,
        mut target: TargetBox,
        deadline: Instant,
        click: bool,
        wheel: bool,
    ) -> Result<ActionReport, HumanizeError> {
        let mut completed = 0.0;
        let mut report = ActionReport::default();
        let result: Result<_, HumanizeError> = (|| {
            let guarded = self.begin(sink, deadline)?;
            report.merge(self.report());
            if let Some(sel) = selector {
                if wheel {
                    self.scroll_with_sink(
                        &guarded,
                        &ScrollGoal::IntoView {
                            selector: sel.into(),
                        },
                        deadline,
                        &mut report,
                    )?;
                }
                target = rect(&guarded, sel, deadline)?;
            }
            if selector.is_none() {
                if let Some(viewport) = guarded.viewport(budget(deadline)?)? {
                    if target.x < 0.0
                        || target.y < 0.0
                        || target.x >= viewport.width
                        || target.y >= viewport.height
                    {
                        return Err(HumanizeError::Protocol(ProtocolError::response_msg(
                            "humanize",
                            "invalid argument: coordinate outside the viewport",
                        )));
                    }
                }
            }
            let aim = selector.map_or((target.x, target.y), |_| {
                mouse::aim_point(&target, self.next_seed())
            });
            self.approach(&guarded, aim, &target, deadline, &mut report)?;
            completed = 1.0;
            if !click {
                return Ok(());
            }
            let mut rng = SeededRng::new(self.next_seed());
            let settle = self
                .profile
                .settle_before_press
                .sample(&mut || rng.normal());
            let mut pause = [TimedEvent {
                at_ms: settle,
                ev: Timed::Pause,
            }];
            report.compressed |=
                pacing::compress(&mut pause, budget(deadline)?.as_secs_f64() * 1000.);
            pacing::run_paced(&guarded, &SystemClock, &pause, deadline).map_err(stop_error)?;
            if let Some(sel) = selector {
                // Always re-resolve before testing; on a miss, re-aim once only.
                for attempt in 0..2 {
                    target = rect(&guarded, sel, deadline)?;
                    let (x, y) = self.position();
                    if guarded.hit_test(sel, x, y, budget(deadline)?)? {
                        break;
                    }
                    if attempt == 1 {
                        return Err(HumanizeError::Covered(format!(
                            "target moved or is covered: {sel}"
                        )));
                    }
                    let aim = mouse::aim_point(&target, self.next_seed());
                    self.approach(&guarded, aim, &target, deadline, &mut report)?;
                }
            }
            let seed = self.next_seed();
            // Account for compression in the hold too (the primitive returns only ()).
            let mut rng = SeededRng::new(seed);
            report.compressed |= self.profile.click_hold.sample(&mut || rng.normal())
                > 0.8 * budget(deadline)?.as_secs_f64() * 1000.;
            // Re-check after hit testing, immediately before the press phase.
            // GuardedSink::mouse retains its per-event check at mousedown too.
            guarded.check(budget(deadline)?)?;
            mouse::press_release(&guarded, self.position(), &self.profile, deadline, seed)
                .map_err(|error| {
                    pointer_progress(HumanizeError::from(error), 1.0, self.position(), true)
                })?;
            Ok(())
        })();
        report.merge(self.report());
        match result {
            Ok(()) => Ok(report),
            Err(error) => Err(pointer_progress(
                error.with_report(&report),
                completed,
                self.position(),
                false,
            )),
        }
    }

    /// Focus and clear a field before typing, under one document guard.
    /// Frame bring-into-view is performed by the CLI and explicitly reported.
    pub fn fill<S: InputSink>(
        &mut self,
        sink: &S,
        selector: &str,
        text: &str,
        deadline: Instant,
        frame_fallback: bool,
    ) -> Result<(String, ActionReport), HumanizeError> {
        let mut report = ActionReport {
            scroll_fallback: frame_fallback,
            ..Default::default()
        };
        let result: Result<_, HumanizeError> = (|| {
            let guarded = self.begin(sink, deadline)?;
            report.merge(self.report());
            if !frame_fallback {
                self.scroll_with_sink(
                    &guarded,
                    &ScrollGoal::IntoView {
                        selector: selector.into(),
                    },
                    deadline,
                    &mut report,
                )?;
            }
            let q = crate::api::selectors::js_query(selector);
            let expr=format!("(() => {{const el={q};if(!el)return null;el.focus();if('value' in el){{el.value='';el.dispatchEvent(new Event('input',{{bubbles:true}}));}}else if(el.isContentEditable){{el.textContent='';}}return el.tagName.toLowerCase();}})()");
            let tag = value(guarded.evaluate(&expr, budget(deadline)?)?)?
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| {
                    HumanizeError::Covered(format!("target moved or is covered: {selector}"))
                })?;
            report.merge(self.type_with_sink(&guarded, text, deadline, true)?);
            Ok(tag)
        })();
        report.merge(self.report());
        match result {
            Ok(tag) => Ok((tag, report)),
            Err(error) => Err(error.with_report(&report)),
        }
    }
    pub fn type_text<S: InputSink>(
        &mut self,
        sink: &S,
        text: &str,
        deadline: Instant,
    ) -> Result<ActionReport, HumanizeError> {
        let result: Result<_, HumanizeError> = (|| {
            let guarded = self.begin(sink, deadline)?;
            self.type_with_sink(&guarded, text, deadline, false)
        })();
        result.map_err(|e| e.with_report(&self.report()))
    }
    fn type_with_sink<S: InputSink>(
        &mut self,
        sink: &S,
        text: &str,
        deadline: Instant,
        literal_tabs: bool,
    ) -> Result<ActionReport, HumanizeError> {
        let seed = self.next_seed();
        match keyboard::type_text_mode(sink, text, &self.profile, deadline, seed, literal_tabs) {
            Ok(outcome) => Ok(ActionReport {
                pasted: outcome.pasted,
                compressed: outcome.compressed,
                ..self.report()
            }),
            Err(keyboard::TypeError::Stopped {
                kind,
                typed,
                pasted,
                compressed,
                ..
            }) => {
                let mut progress = json!({"typed":typed});
                if !pasted.is_empty() {
                    progress["pasted"] = json!(pasted);
                }
                Err(
                    HumanizeError::interrupted(kind, progress).with_report(&ActionReport {
                        compressed,
                        ..self.report()
                    }),
                )
            }
            Err(keyboard::TypeError::Protocol(e)) => Err(e.into()),
        }
    }
    pub fn press<S: InputSink>(
        &mut self,
        sink: &S,
        key: &str,
        deadline: Instant,
    ) -> Result<ActionReport, HumanizeError> {
        let mut report = ActionReport::default();
        let result: Result<_, HumanizeError> = (|| {
            let guarded = self.begin(sink, deadline)?;
            report.merge(self.report());
            let descriptor = keys::key_descriptor(key)
                .map_err(|s| HumanizeError::Protocol(ProtocolError::response_msg("press", s)))?;
            // A named press never wraps the key in Shift and remains one down/up.
            let mut plain = descriptor.clone();
            plain.shift = false;
            let seed = self.next_seed();
            let mut events =
                keyboard::plan_typing(&[keyboard::Run::Keys(vec![plain])], &self.profile, seed);
            report.compressed |=
                pacing::compress(&mut events, budget(deadline)?.as_secs_f64() * 1000.);
            pacing::run_paced(&guarded, &SystemClock, &events, deadline).map_err(stop_error)?;
            Ok(())
        })();
        report.merge(self.report());
        match result {
            Ok(()) => Ok(report),
            Err(error) => Err(error.with_report(&report)),
        }
    }
    pub fn scroll<S: InputSink>(
        &mut self,
        sink: &S,
        goal: &ScrollGoal,
        deadline: Instant,
    ) -> Result<ActionReport, HumanizeError> {
        let mut report = ActionReport::default();
        let result: Result<_, HumanizeError> = (|| {
            let guarded = self.begin(sink, deadline)?;
            report.merge(self.report());
            self.scroll_with_sink(&guarded, goal, deadline, &mut report)
        })();
        report.merge(self.report());
        match result {
            Ok(()) => Ok(report),
            Err(error) => Err(error.with_report(&report)),
        }
    }
}
fn pointer_progress(
    mut error: HumanizeError,
    completed: f64,
    last: (i32, i32),
    overwrite: bool,
) -> HumanizeError {
    let attach = |progress: &mut Value| {
        let fields = progress.as_object_mut().expect("progress object");
        if overwrite {
            fields.insert("path_completed".into(), json!(completed));
        } else {
            fields.entry("path_completed").or_insert(json!(completed));
        }
        let point = fields.entry("last_point").or_insert(Value::Null);
        if point.is_null() {
            *point = json!(last);
        }
    };
    match &mut error {
        HumanizeError::Stopped { progress, .. } => attach(progress),
        HumanizeError::Dialog(e) => {
            if let Some(mut metadata) = e
                .data
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
            {
                attach(&mut metadata["progress"]);
                e.data = Some(metadata.to_string());
            }
        }
        HumanizeError::Timeout => {
            return HumanizeError::Stopped {
                reason: "timeout: humanized input deadline exceeded".into(),
                progress: json!({"kind":"timeout","path_completed":completed,"last_point":last}),
            }
        }
        _ => {}
    }
    error
}
fn stop_error(stop: pacing::Stop) -> HumanizeError {
    let (kind, progress) = match stop {
        pacing::Stop::Dialog(e, p) | pacing::Stop::Error(e, p) => {
            (Interruption::Protocol(Box::new(e)), p)
        }
        pacing::Stop::Deadline(p) => (Interruption::Deadline, p),
    };
    HumanizeError::interrupted(
        kind,
        json!({"sent":progress.sent,"last_point":progress.last_point}),
    )
}
fn budget(deadline: Instant) -> Result<Duration, HumanizeError> {
    let d = deadline.saturating_duration_since(Instant::now());
    if d.is_zero() {
        Err(HumanizeError::Timeout)
    } else {
        Ok(d)
    }
}
pub(crate) fn value(raw: Value) -> Result<Value, ProtocolError> {
    if let Some(e) = raw.get("exceptionDetails") {
        return Err(crate::api::selectors::selector_exception(e));
    }
    Ok(raw
        .pointer("/result/value")
        .or_else(|| raw.get("value"))
        .cloned()
        .unwrap_or(Value::Null))
}
fn rect<S: InputSink>(
    sink: &S,
    selector: &str,
    deadline: Instant,
) -> Result<TargetBox, HumanizeError> {
    sink.target_box(selector, budget(deadline)?)
        .map_err(HumanizeError::from)
}
/// Per-event guard: a new document can keep acknowledging dispatches successfully.
enum ActionSink<'a, S> {
    Borrowed(&'a S),
    Bound(Box<dyn InputSink + 'a>),
}
impl<'a, S: InputSink + 'a> std::ops::Deref for ActionSink<'a, S> {
    type Target = dyn InputSink + 'a;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(s) => *s,
            Self::Bound(s) => s.as_ref(),
        }
    }
}
struct GuardedSink<'a, S> {
    sink: ActionSink<'a, S>,
    document: Value,
    watch: Option<super::document::DocumentWatch>,
    viewport: std::cell::OnceCell<Option<mouse::Viewport>>,
}
impl<S: InputSink> GuardedSink<'_, S> {
    fn check(&self, budget: Duration) -> Result<Duration, ProtocolError> {
        self.check_budget(budget, false)
    }
    fn check_budget(&self, budget: Duration, cleanup: bool) -> Result<Duration, ProtocolError> {
        if let Some(watch) = &self.watch {
            watch.check()?;
        }
        let start = Instant::now();
        if budget.is_zero() {
            return Err(ProtocolError::timeout_msg(
                "humanize",
                "token check deadline exceeded",
            ));
        }
        let raw = if cleanup {
            self.sink.cleanup_evaluate(DOCUMENT_READ, budget)?
        } else {
            self.sink.evaluate(DOCUMENT_READ, budget)?
        };
        if value(raw)? != self.document {
            return Err(ProtocolError::new(
                ProtocolErrorKind::NavigationInterrupted,
                Some("humanize".into()),
                "navigation interrupted humanized input",
            ));
        }
        let remaining = budget.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err(ProtocolError::timeout_msg(
                "humanize",
                "token check deadline exceeded",
            ));
        }
        Ok(remaining)
    }
}
impl<S: InputSink> InputSink for GuardedSink<'_, S> {
    fn viewport(&self, b: Duration) -> Result<Option<mouse::Viewport>, ProtocolError> {
        if let Some(viewport) = self.viewport.get() {
            return Ok(*viewport);
        }
        let viewport = self.sink.viewport(self.check(b)?)?;
        let _ = self.viewport.set(viewport);
        Ok(viewport)
    }
    fn cleanup_mouse(&self, p: MouseEventParams, b: Duration) -> Result<(), ProtocolError> {
        let b = self.check_budget(b, true)?;
        self.sink.cleanup_mouse(p, b)
    }
    fn cleanup_key(&self, p: KeyEventParams, b: Duration) -> Result<(), ProtocolError> {
        let b = self.check_budget(b, true)?;
        self.sink.cleanup_key(p, b)
    }
    fn target_box(&self, s: &str, b: Duration) -> Result<TargetBox, ProtocolError> {
        let b = self.check(b)?;
        self.sink.target_box(s, b)
    }
    fn hit_test(&self, s: &str, x: i32, y: i32, b: Duration) -> Result<bool, ProtocolError> {
        let b = self.check(b)?;
        self.sink.hit_test(s, x, y, b)
    }
    fn mouse(&self, p: MouseEventParams, b: Duration) -> Result<(), ProtocolError> {
        // v159 fences queued move delivery before every evaluate. Lifecycle
        // notifications keep this per-event check local, preserving coalescing.
        // Press/release retain the synchronous document-token barrier.
        let b = if p.r#type == "mousemove" {
            if let Some(watch) = &self.watch {
                watch.check()?;
                b
            } else {
                self.check(b)?
            }
        } else {
            self.check(b)?
        };
        self.sink.mouse(p, b)
    }
    fn key(&self, p: KeyEventParams, b: Duration) -> Result<(), ProtocolError> {
        let b = self.check(b)?;
        self.sink.key(p, b)
    }
    fn wheel(&self, p: WheelEventParams, b: Duration) -> Result<(), ProtocolError> {
        let b = self.check(b)?;
        self.sink.wheel(p, b)
    }
    fn insert_text(&self, t: &str, b: Duration) -> Result<(), ProtocolError> {
        let b = self.check(b)?;
        self.sink.insert_text(t, b)
    }
    fn evaluate(&self, e: &str, b: Duration) -> Result<Value, ProtocolError> {
        let b = self.check(b)?;
        self.sink.evaluate(e, b)
    }
}
