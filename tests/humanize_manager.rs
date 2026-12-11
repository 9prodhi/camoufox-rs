#![cfg(all(feature = "cli", feature = "humanize"))]

use camoufox::cli::instance::InstanceManager;
use serde_json::Value;
use std::{process::Command, sync::Arc, time::Duration};
use tiny_http::{Header, Response, Server};

struct Fixture {
    server: Arc<Server>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Fixture {
    fn new() -> Self {
        let server = Arc::new(Server::http("127.0.0.1:0").unwrap());
        let serving = server.clone();
        let worker = std::thread::spawn(move || {
            for request in serving.incoming_requests() {
                let _=request.respond(Response::from_string(r#"<!doctype html><button id=b style="position:absolute;left:600px;top:300px;width:100px;height:60px">target</button><input id=i><button id=h style="position:absolute;left:100px;top:100px;width:100px;height:60px">hover</button><div style="position:absolute;top:3000px">bottom</div><script>window.moves=0;window.before=0;window.clicks=0;window.keys=[];window.wheels=0;document.addEventListener('keydown',e=>keys.push(e.code));document.addEventListener('wheel',()=>wheels++);document.addEventListener('pointermove',()=>moves++);document.addEventListener('mousedown',()=>before=moves);b.onclick=()=>clicks++;</script>"#).with_header(Header::from_bytes("Content-Type","text/html; charset=utf-8").unwrap()));
            }
        });
        Self {
            server,
            worker: Some(worker),
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.unblock();
        let _ = self.worker.take().unwrap().join();
    }
}
struct Managed {
    manager: InstanceManager,
    id: String,
}
impl Drop for Managed {
    fn drop(&mut self) {
        let _ = self.manager.stop(&self.id);
    }
}

#[test]
#[ignore]
fn manager_click_selector_respects_default_and_env_zero() {
    if std::env::var_os("TASK11_R30_CHILD").is_none() {
        for on in [true, false] {
            let mut child = Command::new(std::env::current_exe().unwrap());
            child
                .args([
                    "--exact",
                    "manager_click_selector_respects_default_and_env_zero",
                    "--ignored",
                    "--test-threads=1",
                ])
                .env("TASK11_R30_CHILD", "1");
            if on {
                child.env_remove("CAMOUFOX_HUMANIZE");
            } else {
                child.env("CAMOUFOX_HUMANIZE", "0");
            }
            let output = child.output().unwrap();
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                "filtered manager subprocess ran no test: {}",
                String::from_utf8_lossy(&output.stdout)
            );
            assert!(
                output.status.success(),
                "humanize={on}: {}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
        return;
    }
    let fixture = Fixture::new();
    let mut manager = InstanceManager::new();
    let (id, _, _) = manager.launch(None, None).unwrap();
    let managed = Managed { manager, id };
    let page = managed.manager.new_page(&managed.id).unwrap();
    managed
        .manager
        .navigate(
            &managed.id,
            &page,
            &format!("http://{}/", fixture.server.server_addr()),
            Duration::from_secs(10),
            Some("load"),
        )
        .unwrap();
    let (_, _, outcome) = managed
        .manager
        .click_selector(&managed.id, &page, "#b", &[], Duration::from_secs(10))
        .unwrap();
    let read = |expr: &str| -> Value {
        managed
            .manager
            .evaluate_main_world(&managed.id, &page, expr, Duration::from_secs(5))
            .unwrap()
    };
    let before = read("window.before").as_u64().unwrap();
    if std::env::var("CAMOUFOX_HUMANIZE").ok().as_deref() == Some("0") {
        assert_eq!(before, 1);
    } else {
        assert!(
            before >= 10,
            "manager dispatched only {before} pointermove(s)"
        );
    }
    assert_eq!(read("window.clicks"), 1);
    let on = std::env::var("CAMOUFOX_HUMANIZE").ok().as_deref() != Some("0");
    assert_eq!(!outcome.report.warnings.is_empty(), on);
    assert_eq!(
        managed
            .manager
            .fill(
                &managed.id,
                &page,
                "#i",
                "a🙂",
                &[],
                Duration::from_secs(10)
            )
            .unwrap(),
        "input"
    );
    managed
        .manager
        .insert_text_with_timeout(&managed.id, &page, "b", &[], Duration::from_secs(10))
        .unwrap();
    managed
        .manager
        .insert_text(&managed.id, &page, "c", &[])
        .unwrap();
    managed
        .manager
        .press(&managed.id, &page, "Enter", &[])
        .unwrap();
    assert_eq!(read("document.querySelector('#i').value"), "a🙂bc");
    let keys = read("window.keys");
    for code in ["KeyA", "KeyB", "KeyC"] {
        assert_eq!(
            keys.as_array().unwrap().iter().any(|key| key == code),
            on,
            "{keys}"
        );
    }
    managed
        .manager
        .evaluate_main_world(&managed.id, &page, "window.moves=0", Duration::from_secs(5))
        .unwrap();
    managed
        .manager
        .hover(&managed.id, &page, "#h", &[], Duration::from_secs(10))
        .unwrap();
    let moves = read("window.moves").as_u64().unwrap();
    if on {
        assert!(moves >= 10, "hover moves={moves}");
    } else {
        assert_eq!(moves, 1);
    }
    managed
        .manager
        .evaluate_main_world(&managed.id, &page, "window.moves=0", Duration::from_secs(5))
        .unwrap();
    managed.manager.click(&managed.id, &page, 650, 330).unwrap();
    let before = read("window.before").as_u64().unwrap();
    if on {
        assert!(before >= 10, "coordinate click moves={before}");
    } else {
        assert_eq!(before, 1);
    }
    let filled = managed
        .manager
        .fill_with_outcome(&managed.id, &page, "#i", "🙂", &[], Duration::from_secs(10))
        .unwrap();
    assert_eq!(
        filled.outcome.report.pasted,
        if on { vec!["🙂"] } else { vec![] }
    );
    assert!(filled.outcome.report.warnings.is_empty());
    managed
        .manager
        .scroll(&managed.id, &page, None, Duration::from_secs(5))
        .unwrap();
    assert!(read("window.scrollY").as_f64().unwrap() > 0.0);
    assert_eq!(read("window.wheels").as_u64().unwrap() > 0, on);
}

#[test]
#[ignore]
fn incomplete_fill_and_frame_detachment_preserve_structured_rust_results() {
    use camoufox::cli::error_kind::ErrorKind;
    let fixture = Fixture::new();
    let mut manager = InstanceManager::new();
    let (id, _, _) = manager.launch(None, None).unwrap();
    let managed = Managed { manager, id };
    let page = managed.manager.new_page(&managed.id).unwrap();
    let budget = Duration::from_secs(10);
    managed
        .manager
        .navigate(
            &managed.id,
            &page,
            &format!("http://{}/", fixture.server.server_addr()),
            budget,
            Some("load"),
        )
        .unwrap();
    let eval = |expr: &str| {
        managed
            .manager
            .evaluate_main_world(&managed.id, &page, expr, budget)
            .unwrap()
    };
    eval("i.value='old';i.addEventListener('input',()=>alert('clear stopped'),{once:true})");
    let result = managed
        .manager
        .fill_with_outcome(&managed.id, &page, "#i", "new", &[], budget)
        .unwrap();
    assert_eq!(result.data["filled"], false);
    assert!(result.data.get("value").is_none());
    assert_eq!(result.outcome.dialog.unwrap().message, "clear stopped");
    managed
        .manager
        .dialog(&managed.id, &page, true, None)
        .unwrap();
    eval("i.addEventListener('input',()=>alert('clear stopped'),{once:true})");
    let error = managed
        .manager
        .fill(&managed.id, &page, "#i", "new", &[], budget)
        .unwrap_err();
    assert!(error.contains("clear stopped"));
    managed
        .manager
        .dialog(&managed.id, &page, true, None)
        .unwrap();
    eval("document.body.innerHTML='<iframe id=f></iframe>';f.contentDocument.body.innerHTML='<input id=t>';f.contentDocument.querySelector('#t').addEventListener('keydown',()=>f.remove())");
    let error = managed
        .manager
        .fill_with_outcome(&managed.id, &page, "#t", "abc", &["#f".into()], budget)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::FrameDetached, "{error:?}");
    assert!(error.message.contains("--frame #f"), "{error:?}");
    assert_eq!(error.progress.unwrap()["scroll_fallback"], true);
}
