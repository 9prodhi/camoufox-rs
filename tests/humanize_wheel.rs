//! Real-browser checks for native wheel notches and reported scroll fallback.
#![cfg(all(unix, feature = "humanize"))]

use camoufox::api::input::profile::HumanProfile;
use camoufox::api::input::wheel::{scroll, ScrollGoal};
use camoufox::api::{Browser, BrowserOptions, ContextOptions, MainFrame, NavigateOptions};
use camoufox::config::LaunchConfig;
use camoufox::process;
use camoufox::protocol::client::Connection;
use camoufox::transport::pipe::PipeTransport;
use serde_json::Value;
use std::process::Child;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tiny_http::{Header, Response, Server};

const TIMEOUT: Duration = Duration::from_secs(10);
const HTML: &str = r#"<!doctype html><meta charset="utf-8"><link rel="icon" href="data:,">
<style>
body { margin: 0; height: 3500px; scroll-behavior: auto; }
#target { position: absolute; left: 20px; width: 80px; height: 30px; }
#container { position: absolute; top: 20px; right: 20px; width: 150px; height: 150px; overflow: hidden; }
#unreachable { margin-top: 1800px; height: 30px; }
</style>
<div id="target">target</div>
<div id="container"><div id="unreachable" data-label="a'&quot;b\c">nested target</div></div>
<script>
document.querySelector('#target').style.top = (innerHeight + 350) + 'px';
const events = [];
const record = event => {
  events.push({type: event.type, deltaMode: event.deltaMode ?? null, trusted: event.isTrusted});
  document.documentElement.dataset.events = JSON.stringify(events);
};
addEventListener('wheel', record, {capture: true, passive: true});
addEventListener('scroll', record, true);
document.documentElement.dataset.events = '[]';
</script>"#;

struct Fixture {
    url: String,
    server: Arc<Server>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Fixture {
    fn start() -> Self {
        let server = Arc::new(Server::http("127.0.0.1:0").unwrap());
        let url = format!("http://{}/", server.server_addr().to_ip().unwrap());
        let worker_server = Arc::clone(&server);
        let worker = std::thread::spawn(move || {
            for request in worker_server.incoming_requests() {
                let _ = request.respond(Response::from_string(HTML).with_header(
                    Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap(),
                ));
            }
        });
        Self {
            url,
            server,
            worker: Some(worker),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.unblock();
        self.worker.take().unwrap().join().unwrap();
    }
}

struct TestBrowser {
    browser: Option<Browser>,
    child: Child,
    _profile: tempfile::TempDir,
}

impl TestBrowser {
    fn start() -> Self {
        let _ = env_logger::try_init();
        let profile = tempfile::tempdir().unwrap();
        let config = LaunchConfig {
            executable: camoufox::config::default_executable(),
            profile_dir: Some(profile.path().to_owned()),
            headless: true,
            ..Default::default()
        };
        let mut launched = process::unix::spawn(&config).unwrap();
        process::readiness::wait_for_ready(&mut launched.child, config.timeout).unwrap();
        let transport = PipeTransport::new(launched.command_pipe, launched.response_pipe);
        let connection = Connection::new(Box::new(transport));
        let session = connection.root_session();
        let browser = Browser::connect(connection, session, BrowserOptions::default()).unwrap();
        Self {
            browser: Some(browser),
            child: launched.child,
            _profile: profile,
        }
    }

    fn page(&self, url: &str) -> MainFrame {
        let context = self
            .browser
            .as_ref()
            .unwrap()
            .new_context(ContextOptions::default())
            .unwrap();
        let frame = context.new_main_frame().unwrap();
        // Wait for the fixture's layout and recording listeners before sending input.
        frame
            .navigate(
                url,
                NavigateOptions {
                    wait_until: Some("load".into()),
                    ..Default::default()
                },
                TIMEOUT,
            )
            .unwrap();
        frame
    }
}

impl Drop for TestBrowser {
    fn drop(&mut self) {
        let _ = self.browser.take().unwrap().close();
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn evaluate(frame: &MainFrame, expression: &str) -> Value {
    let reply = frame.evaluate(expression, TIMEOUT).unwrap();
    assert!(reply.get("exceptionDetails").is_none(), "{reply}");
    reply
        .pointer("/result/value")
        .or_else(|| reply.get("value"))
        .unwrap()
        .clone()
}

#[test]
#[ignore = "requires the official v159 Camoufox browser"]
fn wheel_events_precede_scroll() {
    let fixture = Fixture::start();
    let browser = TestBrowser::start();
    let frame = browser.page(&fixture.url);
    let outcome = scroll(
        &frame,
        (100, 100),
        &ScrollGoal::IntoView {
            selector: "#target".into(),
        },
        &HumanProfile::default(),
        Instant::now() + TIMEOUT,
        42,
    )
    .unwrap();
    assert!(outcome.notches > 0);
    assert!(!outcome.fallback, "{outcome:?}");
    // R43 defines in-view as viewport intersection on both axes.
    assert_eq!(evaluate(&frame, "(() => { const r = document.querySelector('#target').getBoundingClientRect(); return r.right > 0 && r.left < innerWidth && r.bottom > 0 && r.top < innerHeight; })()"), true);
    let events = evaluate(
        &frame,
        "JSON.parse(document.documentElement.dataset.events)",
    );
    let events = events.as_array().unwrap();
    let first_wheel = events
        .iter()
        .position(|event| event["type"] == "wheel")
        .unwrap();
    let first_scroll = events
        .iter()
        .position(|event| event["type"] == "scroll")
        .unwrap();
    assert!(first_wheel < first_scroll, "{events:?}");
    let wheels: Vec<_> = events
        .iter()
        .filter(|event| event["type"] == "wheel")
        .collect();
    assert_eq!(wheels.len(), outcome.notches as usize);
    for event in wheels {
        assert_eq!(event["deltaMode"], 1);
        assert_eq!(event["trusted"], true);
    }
}

#[test]
#[ignore = "requires the official v159 Camoufox browser"]
fn unreachable_container_reports_fallback() {
    let fixture = Fixture::start();
    let browser = TestBrowser::start();
    let frame = browser.page(&fixture.url);
    evaluate(&frame, "(() => { document.documentElement.style.overflow = 'hidden'; document.body.style.height = '100vh'; return true; })()");
    assert_eq!(
        evaluate(
            &frame,
            "getComputedStyle(document.documentElement).overflow"
        ),
        "hidden"
    );
    // This CSS selector exercises quotes and backslashes in both geometry and fallback JS.
    let selector = r#"[data-label="a'\"b\\c"]"#;
    let outcome = scroll(
        &frame,
        (100, 100),
        &ScrollGoal::IntoView {
            selector: selector.into(),
        },
        &HumanProfile::default(),
        Instant::now() + TIMEOUT,
        42,
    )
    .unwrap();
    assert!(outcome.fallback, "{outcome:?}");
    // Geometry identifies a non-wheel scrollport, so fallback is immediate.
    assert_eq!(outcome.notches, 0);
    assert!(
        evaluate(&frame, "document.querySelector('#container').scrollTop")
            .as_f64()
            .unwrap()
            > 0.0
    );
    assert_eq!(evaluate(&frame, "(() => { const r = document.querySelector('#unreachable').getBoundingClientRect(); return r.top >= 0 && r.bottom <= innerHeight; })()"), true);
    let events = evaluate(
        &frame,
        "JSON.parse(document.documentElement.dataset.events)",
    );
    assert_eq!(
        events
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["type"] == "wheel")
            .count(),
        0
    );
}
