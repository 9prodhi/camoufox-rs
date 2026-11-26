#![cfg(all(feature = "humanize", feature = "cli"))]

use camoufox::api::input::mouse::{hit_test_expr, move_to, press_release, PointerState, TargetBox};
use camoufox::api::input::pacing::InputSink;
use camoufox::api::input::profile::HumanProfile;
use camoufox::api::{Browser, BrowserOptions, ContextOptions};
use camoufox::config::LaunchConfig;
use camoufox::process;
use camoufox::protocol::client::Connection;
use camoufox::transport::pipe::PipeTransport;
use std::{
    process::Child,
    sync::Arc,
    time::{Duration, Instant},
};
use tiny_http::{Header, Response, Server};

struct Fixture {
    server: Arc<Server>,
    worker: Option<std::thread::JoinHandle<()>>,
    url: String,
}
impl Fixture {
    fn new() -> Self {
        let server = Arc::new(Server::http("127.0.0.1:0").unwrap());
        let url = format!("http://{}/", server.server_addr().to_ip().unwrap());
        let worker_server = Arc::clone(&server);
        let worker = std::thread::spawn(move || {
            for request in worker_server.incoming_requests() {
                let _ = request.respond(Response::from_string(r#"<!doctype html>
                    <button id="target" style="position:absolute;left:100px;top:100px;padding:0;border:0">
                      <span id="child" style="display:block;width:100px;height:50px">child</span>
                    </button><div id="host"></div>
                    <script>
                      window.clicks = 0; document.querySelector('#target').addEventListener('click', () => ++window.clicks);
                      const root = document.querySelector('#host').attachShadow({mode:'open'});
                      root.innerHTML = '<button id="shadow" style="position:absolute;left:300px;top:100px;padding:0;border:0"><span style="display:block;width:100px;height:50px">shadow child</span></button>';
                    </script>"#).with_header(Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap()));
            }
        });
        Self {
            server,
            worker: Some(worker),
            url,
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
    fn new() -> Self {
        let profile = tempfile::tempdir().unwrap();
        let config = LaunchConfig {
            executable: camoufox::config::default_executable(),
            profile_dir: Some(profile.path().to_owned()),
            headless: true,
            ..LaunchConfig::default()
        };
        let mut launched = process::unix::spawn(&config).unwrap();
        process::readiness::wait_for_ready(&mut launched.child, config.timeout).unwrap();
        let conn = Connection::new(Box::new(PipeTransport::new(
            launched.command_pipe,
            launched.response_pipe,
        )));
        let session = conn.root_session();
        let browser = Browser::connect(conn, session, BrowserOptions::default()).unwrap();
        Self {
            browser: Some(browser),
            child: launched.child,
            _profile: profile,
        }
    }
}
impl Drop for TestBrowser {
    fn drop(&mut self) {
        if let Some(browser) = self.browser.take() {
            let _ = browser.close();
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
#[ignore]
fn hit_test_true_for_descendant() {
    let fixture = Fixture::new();
    let browser = TestBrowser::new();
    let context = browser
        .browser
        .as_ref()
        .unwrap()
        .new_context(ContextOptions::default())
        .unwrap();
    let frame = context.new_main_frame().unwrap();
    frame
        .navigate(&fixture.url, Default::default(), Duration::from_secs(30))
        .unwrap();
    let evaluate = |expr: &str| {
        frame
            .evaluate_main_world(expr, Duration::from_secs(5))
            .unwrap()
    };
    assert_eq!(evaluate("document.elementFromPoint(110,110).id"), "child");
    let hit = |selector: &str, x: i32, y: i32| {
        let raw = InputSink::evaluate(
            &frame,
            &hit_test_expr(selector, x, y),
            Duration::from_secs(5),
        )
        .unwrap();
        raw.pointer("/result/value").unwrap().clone()
    };
    assert_eq!(hit("#target", 110, 110), true);
    assert_eq!(hit("#child", 110, 110), true);
    assert_eq!(hit("#target", 10, 10), false);
    assert_eq!(hit("#missing", 110, 110), false);
    assert_eq!(hit("#host >>> #shadow", 310, 110), true);
    assert_eq!(hit("#host >>> #shadow", 110, 110), false);
    assert_eq!(hit("[id='target >>> other']", 110, 110), false);
    evaluate("document.querySelector('#child').setAttribute('data-quote', '\"quoted\"'); true");
    assert_eq!(hit(r#"[data-quote='"quoted"']"#, 110, 110), true);

    let mut ptr = PointerState { x: 0.0, y: 0.0 };
    let profile = HumanProfile::default();
    let deadline = Instant::now() + Duration::from_secs(5);
    let outcome = move_to(
        &frame,
        &mut ptr,
        (110.0, 110.0),
        &TargetBox {
            x: 100.0,
            y: 100.0,
            w: 100.0,
            h: 50.0,
        },
        &profile,
        8.0,
        deadline,
        0,
    )
    .unwrap();
    assert_eq!(outcome.end, (110, 110));
    assert_eq!(outcome.path_completed, 1.0);
    assert_eq!((ptr.x, ptr.y), (110.0, 110.0));
    press_release(&frame, (110, 110), &profile, deadline, 0).unwrap();
    assert_eq!(evaluate("window.clicks"), 1);

    evaluate("const cover = document.createElement('div'); cover.style = 'position:absolute;left:100px;top:100px;width:100px;height:50px;z-index:100'; document.body.append(cover); true");
    assert_eq!(hit("#target", 110, 110), false);
}
