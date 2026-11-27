#![cfg(feature = "browser")]

use camoufox::api::input::{interval, profile::HumanProfile, Humanizer};
use camoufox::api::{main_frame::MainFrame, Browser, BrowserOptions, ContextOptions};
use camoufox::config::LaunchConfig;
use camoufox::protocol::client::Connection;
use camoufox::transport::pipe::PipeTransport;
use serde_json::Value;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

pub const BUDGET: Duration = Duration::from_secs(30);

struct LaunchGuard {
    child: Option<std::process::Child>,
    profile: Option<std::path::PathBuf>,
    stop: Arc<AtomicBool>,
    server: Option<std::thread::JoinHandle<()>>,
}

impl LaunchGuard {
    fn new(child: std::process::Child, profile: std::path::PathBuf) -> Self {
        Self {
            child: Some(child),
            profile: Some(profile),
            stop: Arc::new(AtomicBool::new(false)),
            server: None,
        }
    }

    fn cleanup(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.stop.store(true, Ordering::Relaxed);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
        if let Some(profile) = self.profile.take() {
            let _ = std::fs::remove_dir_all(profile);
        }
    }
}

impl Drop for LaunchGuard {
    fn drop(&mut self) {
        self.cleanup();
    }
}

pub struct Fixture {
    pub frame: MainFrame,
    browser: Option<Browser>,
    guard: LaunchGuard,
}

impl Fixture {
    pub fn launch() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let profile = std::env::temp_dir().join(format!(
            "camoufox-pbt-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&profile).unwrap();
        let config = LaunchConfig {
            executable: std::env::var_os("CAMOUFOX_BIN")
                .expect("CAMOUFOX_BIN required")
                .into(),
            profile_dir: Some(profile.clone()),
            headless: true,
            ..Default::default()
        };
        let launched = camoufox::process::unix::spawn(&config).unwrap();
        let mut guard = LaunchGuard::new(launched.child, profile);
        camoufox::process::readiness::wait_for_ready(
            guard.child.as_mut().unwrap(),
            config.timeout,
        )
        .unwrap();
        let connection = Connection::new(Box::new(PipeTransport::new(
            launched.command_pipe,
            launched.response_pipe,
        )));
        let session = connection.root_session();
        let browser = Browser::connect(connection, session, BrowserOptions::default()).unwrap();
        let context = browser
            .new_context(ContextOptions {
                viewport: Some(camoufox::api::context::Viewport {
                    width: 1280,
                    height: 720,
                }),
                ..Default::default()
            })
            .unwrap();
        let frame = context.new_main_frame().unwrap();
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", server.server_addr().to_ip().unwrap());
        let stopped = guard.stop.clone();
        guard.server = Some(std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                match server.recv_timeout(Duration::from_millis(100)) {
                    Ok(Some(request)) => {
                        let _ = request.respond(
                            tiny_http::Response::from_string(include_str!(
                                "../fixtures/recorder.html"
                            ))
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    "Content-Type",
                                    "text/html; charset=utf-8",
                                )
                                .unwrap(),
                            ),
                        );
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        }));
        let fixture = Self {
            frame,
            browser: Some(browser),
            guard,
        };
        fixture
            .frame
            .navigate(&url, Default::default(), BUDGET)
            .unwrap();
        let ready_by = deadline();
        while fixture.eval("document.querySelector('#rec')?.dataset.ready === 'true'") != true {
            assert!(
                Instant::now() < ready_by,
                "fixture recorder did not install"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        fixture
    }

    pub fn eval(&self, js: &str) -> Value {
        self.frame.evaluate(js, BUDGET).unwrap()["result"]["value"].clone()
    }

    pub fn events(&self) -> Vec<Value> {
        std::thread::sleep(Duration::from_millis(200));
        serde_json::from_str(
            self.eval("document.querySelector('#rec').textContent")
                .as_str()
                .unwrap(),
        )
        .unwrap()
    }

    pub fn interval(&self) -> f64 {
        interval::declared(self.browser.as_ref().unwrap().move_interval_ms()).ms
    }

    pub fn humanizer(&self, seed: u64) -> Humanizer {
        Humanizer::new(
            HumanProfile::default(),
            interval::declared(Some(self.interval())),
            seed,
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(browser) = self.browser.take() {
            let _ = browser.close();
        }
        self.guard.cleanup();
    }
}

pub fn deadline() -> Instant {
    Instant::now() + BUDGET
}
