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

pub struct Fixture {
    pub frame: MainFrame,
    browser: Option<Browser>,
    child: std::process::Child,
    profile: std::path::PathBuf,
    stop: Arc<AtomicBool>,
    server: Option<std::thread::JoinHandle<()>>,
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
        let mut launched = camoufox::process::unix::spawn(&config).unwrap();
        camoufox::process::readiness::wait_for_ready(&mut launched.child, config.timeout).unwrap();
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
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let server = std::thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                if let Some(request) = server.recv_timeout(Duration::from_millis(100)).unwrap() {
                    let _ = request.respond(
                        tiny_http::Response::from_string(include_str!("../fixtures/recorder.html"))
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    "Content-Type",
                                    "text/html; charset=utf-8",
                                )
                                .unwrap(),
                            ),
                    );
                }
            }
        });
        let fixture = Self {
            frame,
            browser: Some(browser),
            child: launched.child,
            profile,
            stop,
            server: Some(server),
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
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stop.store(true, Ordering::Relaxed);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

pub fn deadline() -> Instant {
    Instant::now() + BUDGET
}
