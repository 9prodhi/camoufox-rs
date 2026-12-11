//! Push-based document invalidation, avoiding an evaluate fence between moves.
use crate::api::main_frame::SubscriptionGuard;
use crate::protocol::{
    client::{Connection, Session},
    errors::{ProtocolError, ProtocolErrorKind},
    types::EventMessage,
};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};

// Camoufox v159 FrameTree._createIsolatedContext('', true) provisions this
// unnamed default world as a sandbox. It is not upstream Juggler's main world.
pub(crate) const WORLD_NAME: &str = "";

pub(crate) fn random_hex() -> Result<String, ProtocolError> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|e| ProtocolError::response_msg("humanize", format!("OS randomness: {e}")))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// An action-scoped subscription to its isolated document's lifecycle.
/// Dropping it removes every Rust event subscription; the page binding is shared.
pub struct DocumentWatch {
    stopped: Arc<AtomicU8>,
    _guards: Vec<SubscriptionGuard>,
}
impl DocumentWatch {
    pub(crate) fn subscribe(
        connection: &Arc<Connection>,
        session: &Session,
        frame: String,
        context: String,
        token: Value,
        binding: String,
    ) -> Self {
        let stopped = Arc::new(AtomicU8::new(0));
        let mut guards = Vec::new();
        for method in [
            "Page.bindingCalled",
            "Page.navigationStarted",
            "Page.navigationCommitted",
            "Page.frameDetached",
            "Runtime.executionContextDestroyed",
            "Runtime.executionContextsCleared",
        ] {
            let (stopped, frame, context, token, binding) = (
                stopped.clone(),
                frame.clone(),
                context.clone(),
                token.clone(),
                binding.clone(),
            );
            let id = connection.on_event(
                session.key(),
                method,
                Arc::new(move |event| {
                    if invalidates(event, &frame, &context, &token, &binding) {
                        stopped.fetch_max(
                            if event.method == "Page.frameDetached" {
                                2
                            } else {
                                1
                            },
                            Ordering::AcqRel,
                        );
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
        let cause = self.stopped.load(Ordering::Acquire);
        if cause != 0 {
            Err(ProtocolError::new(
                if cause == 2 {
                    ProtocolErrorKind::FrameDetached
                } else {
                    ProtocolErrorKind::NavigationInterrupted
                },
                Some("humanize".into()),
                if cause == 2 {
                    "frame was detached"
                } else {
                    "navigation interrupted humanized input"
                },
            ))
        } else {
            Ok(())
        }
    }
}
fn invalidates(
    event: &EventMessage,
    frame: &str,
    context: &str,
    token: &Value,
    binding: &str,
) -> bool {
    let p = &event.params;
    match event.method.as_str() {
        "Page.bindingCalled" => {
            p["name"] == binding && p["executionContextId"] == context && &p["payload"] == token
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
    const BINDING: &str = "testBinding";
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
                &json!("token"),
                BINDING
            ));
            assert!(!invalidates(
                &event(method, json!({"frameId":"other"})),
                "f",
                "c",
                &json!("token"),
                BINDING
            ));
        }
        assert!(invalidates(
            &event(
                "Page.bindingCalled",
                json!({"name":BINDING,"executionContextId":"c","payload":"token"})
            ),
            "f",
            "c",
            &json!("token"),
            BINDING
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
                &json!("token"),
                BINDING
            ));
        }
        assert!(invalidates(
            &event(
                "Runtime.executionContextDestroyed",
                json!({"executionContextId":"c"})
            ),
            "f",
            "c",
            &json!("token"),
            BINDING
        ));
        assert!(!invalidates(
            &event(
                "Runtime.executionContextDestroyed",
                json!({"executionContextId":"other"})
            ),
            "f",
            "c",
            &json!("token"),
            BINDING
        ));
    }
}
