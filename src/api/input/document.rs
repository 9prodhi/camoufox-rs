//! Push-based document invalidation, avoiding an evaluate fence between moves.
use crate::api::main_frame::SubscriptionGuard;
use crate::protocol::{
    client::{Connection, Session},
    errors::{ProtocolError, ProtocolErrorKind},
    types::EventMessage,
};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

pub(crate) const BINDING: &str = "__camoufoxHumanizeDocumentUnloading";

/// An action-scoped subscription to its isolated document's lifecycle.
/// Dropping it removes every Rust event subscription; the page binding is shared.
pub struct DocumentWatch {
    stopped: Arc<AtomicBool>,
    _guards: Vec<SubscriptionGuard>,
}
impl DocumentWatch {
    pub(crate) fn subscribe(
        connection: &Arc<Connection>,
        session: &Session,
        frame: String,
        context: String,
        token: Value,
    ) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let mut guards = Vec::new();
        for method in [
            "Page.bindingCalled",
            "Page.navigationStarted",
            "Page.navigationCommitted",
            "Page.frameDetached",
            "Runtime.executionContextDestroyed",
            "Runtime.executionContextsCleared",
        ] {
            let (stopped, frame, context, token) = (
                stopped.clone(),
                frame.clone(),
                context.clone(),
                token.clone(),
            );
            let id = connection.on_event(
                session.key(),
                method,
                Arc::new(move |event| {
                    if invalidates(event, &frame, &context, &token) {
                        stopped.store(true, Ordering::Release);
                    }
                }),
            );
            guards.push(SubscriptionGuard::session(
                connection.clone(),
                session.key(),
                method,
                id,
            ));
        }
        Self {
            stopped,
            _guards: guards,
        }
    }
    pub(crate) fn check(&self) -> Result<(), ProtocolError> {
        if self.stopped.load(Ordering::Acquire) {
            Err(ProtocolError::new(
                ProtocolErrorKind::FrameDetached,
                Some("humanize".into()),
                "navigation interrupted humanized input",
            ))
        } else {
            Ok(())
        }
    }
}
fn invalidates(event: &EventMessage, frame: &str, context: &str, token: &Value) -> bool {
    let p = &event.params;
    match event.method.as_str() {
        "Page.bindingCalled" => {
            p["name"] == BINDING && p["executionContextId"] == context && &p["payload"] == token
        }
        "Page.navigationStarted" | "Page.navigationCommitted" | "Page.frameDetached" => {
            p["frameId"] == frame
        }
        "Runtime.executionContextDestroyed" => p["executionContextId"] == context,
        "Runtime.executionContextsCleared" => true,
        _ => false,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn document_watch_filters_other_frames_contexts_and_tokens() {
        let event = |method: &str, params| EventMessage {
            method: method.into(),
            params,
            session_id: Some("s".into()),
        };
        for method in [
            "Page.navigationStarted",
            "Page.navigationCommitted",
            "Page.frameDetached",
        ] {
            assert!(invalidates(
                &event(method, json!({"frameId":"f"})),
                "f",
                "c",
                &json!("token")
            ));
            assert!(!invalidates(
                &event(method, json!({"frameId":"other"})),
                "f",
                "c",
                &json!("token")
            ));
        }
        assert!(invalidates(
            &event(
                "Page.bindingCalled",
                json!({"name":BINDING,"executionContextId":"c","payload":"token"})
            ),
            "f",
            "c",
            &json!("token")
        ));
        for params in [
            json!({"name":"other","executionContextId":"c","payload":"token"}),
            json!({"name":BINDING,"executionContextId":"other","payload":"token"}),
            json!({"name":BINDING,"executionContextId":"c","payload":"other"}),
        ] {
            assert!(!invalidates(
                &event("Page.bindingCalled", params),
                "f",
                "c",
                &json!("token")
            ));
        }
        assert!(invalidates(
            &event(
                "Runtime.executionContextDestroyed",
                json!({"executionContextId":"c"})
            ),
            "f",
            "c",
            &json!("token")
        ));
        assert!(!invalidates(
            &event(
                "Runtime.executionContextDestroyed",
                json!({"executionContextId":"other"})
            ),
            "f",
            "c",
            &json!("token")
        ));
    }
}
