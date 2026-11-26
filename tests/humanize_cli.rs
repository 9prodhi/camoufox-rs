#![cfg(all(feature = "cli", feature = "humanize"))]

use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tiny_http::{Header, Response, Server};

struct Harness {
    daemon: Child,
    runtime: tempfile::TempDir,
    server: std::sync::Arc<Server>,
    worker: Option<std::thread::JoinHandle<()>>,
    id: String,
}
impl Harness {
    fn new(off: bool) -> Self {
        Self::with_dialogs(off, "manual")
    }
    fn with_dialogs(off: bool, dialogs: &str) -> Self {
        let runtime = tempfile::tempdir().unwrap();
        let daemon = Command::new(env!("CARGO_BIN_EXE_camoufox"))
            .arg("serve")
            .env_remove("CAMOUFOX_SOCKET")
            .env_remove("CAMOUFOX_HUMANIZE")
            .env("XDG_RUNTIME_DIR", runtime.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let server = std::sync::Arc::new(Server::http("127.0.0.1:0").unwrap());
        let serving = server.clone();
        let worker = std::thread::spawn(move || {
            for r in serving.incoming_requests() {
                // Keep the old document observable after beforeunload so navigation
                // assertions must wait for the replacement document (R28).
                if r.url().contains("?new") {
                    std::thread::sleep(Duration::from_millis(150));
                }
                let _ = r.respond(Response::from_string(r#"<!doctype html><style>body{margin:0}#b{position:absolute;left:600px;top:300px;width:100px;height:60px}#far{position:absolute;top:3000px}</style><button id=b>click</button><input id=i><button id=far>far</button><script>window.moves=0;window.before=0;window.clicks=0;document.addEventListener('pointermove',()=>moves++);document.addEventListener('mousedown',()=>before=moves);b.onclick=()=>clicks++;</script>"#).with_header(Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap()));
            }
        });
        let mut h = Self {
            daemon,
            runtime,
            server,
            worker: Some(worker),
            id: String::new(),
        };
        let end = Instant::now() + Duration::from_secs(5);
        while !h.socket().exists() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(10));
        }
        let launched = h.call("Launch", json!({"no_humanize":off,"dialogs":dialogs}));
        assert_eq!(launched["ok"], true, "{launched}");
        h.id = launched["data"]["instance_id"].as_str().unwrap().into();
        assert_eq!(launched["data"]["humanize"], if off { "off" } else { "on" });
        assert_eq!(launched["data"]["move_interval_ms"], 8.0);
        assert_eq!(
            launched["data"].get("warnings").is_some(),
            !off,
            "{launched}"
        );
        h.call_ok("NewPage", json!({}));
        h.call_ok(
            "Navigate",
            json!({"url":format!("http://{}/", h.server.server_addr()),"wait_until":"load"}),
        );
        h
    }
    fn socket(&self) -> std::path::PathBuf {
        self.runtime.path().join("camoufox/daemon.sock")
    }
    fn call(&self, method: &str, mut params: Value) -> Value {
        if !self.id.is_empty() {
            params["instance_id"] = json!(self.id);
            params["page_id"] = json!("p1");
        }
        let mut s = UnixStream::connect(self.socket()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(40))).unwrap();
        writeln!(s, "{}", json!({"method":method,"params":params})).unwrap();
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
    fn call_ok(&self, method: &str, params: Value) -> Value {
        let v = self.call(method, params);
        assert_eq!(v["ok"], true, "{v}");
        v["data"].clone()
    }
    fn wait_new_document(&self) {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            let result = (|| -> std::io::Result<Value> {
                let mut stream = UnixStream::connect(self.socket())?;
                let budget = end
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_secs(1));
                if budget.is_zero() {
                    return Err(std::io::ErrorKind::TimedOut.into());
                }
                stream.set_write_timeout(Some(budget))?;
                writeln!(
                    stream,
                    "{}",
                    json!({"method":"Evaluate","params":{
                        "instance_id":self.id,"page_id":"p1","expression":"location.search === '?new'",
                        "main_world":true,"timeout_secs":1
                    }})
                )?;
                let budget = end
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_secs(1));
                if budget.is_zero() {
                    return Err(std::io::ErrorKind::TimedOut.into());
                }
                stream.set_read_timeout(Some(budget))?;
                let mut line = String::new();
                BufReader::new(stream).read_line(&mut line)?;
                serde_json::from_str(&line)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
            })();
            if result.is_ok_and(|response| response["data"]["result"] == true) {
                return;
            }
            std::thread::sleep(
                Duration::from_millis(10).min(end.saturating_duration_since(Instant::now())),
            );
        }
        panic!("navigation did not commit ?new within 5 s");
    }
    fn eval(&self, expr: &str) -> Value {
        self.call_ok("Evaluate", json!({"expression":expr,"main_world":true}))["result"].clone()
    }
}
impl Drop for Harness {
    fn drop(&mut self) {
        if let Ok(mut s) = UnixStream::connect(self.socket()) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(15)));
            let _ = writeln!(s, "{}", json!({"method":"Shutdown"}));
            let mut line = String::new();
            let _ = BufReader::new(s).read_line(&mut line);
        }
        let end = Instant::now() + Duration::from_secs(15);
        while matches!(self.daemon.try_wait(), Ok(None)) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        self.server.unblock();
        let _ = self.worker.take().unwrap().join();
    }
}

#[test]
#[ignore]
fn default_on_click_has_approach_path() {
    let h = Harness::new(false);
    h.call_ok("ClickSelector", json!({"selector":"#b"}));
    assert!(h.eval("window.before").as_u64().unwrap() >= 10);
    assert_eq!(h.eval("window.clicks"), 1);
}
#[test]
#[ignore]
fn no_humanize_click_is_raw() {
    let h = Harness::new(true);
    h.call_ok("ClickSelector", json!({"selector":"#b"}));
    assert_eq!(h.eval("window.before"), 1);
}
#[test]
#[ignore]
fn short_timeout_click_completes_or_times_out() {
    let h = Harness::new(false);
    let start = Instant::now();
    let v = h.call("ClickSelector", json!({"selector":"#b","timeout_secs":1}));
    assert!(start.elapsed() < Duration::from_millis(1500));
    assert!(
        v["data"]["humanize_compressed"] == true || v["kind"] == "timeout",
        "{v}"
    );
}
#[test]
#[ignore]
fn covered_target_fails_after_one_reaim() {
    let h = Harness::new(false);
    h.eval("b.onmouseenter=()=>{const o=document.createElement('div');o.style='position:fixed;inset:0;z-index:999';document.body.append(o)};true");
    let v = h.call("ClickSelector", json!({"selector":"#b"}));
    assert_eq!(v["kind"], "selector_not_found", "{v}");
}
#[test]
#[ignore]
fn fill_reports_pasted_emoji() {
    let h = Harness::new(false);
    let v = h.call_ok("Fill", json!({"selector":"#i","value":"Hi 🙂"}));
    assert_eq!(v["pasted"], json!(["🙂"]));
    assert_eq!(h.eval("i.value"), "Hi 🙂");
    h.call_ok("Type", json!({"text":"!"}));
    assert_eq!(h.eval("i.value"), "Hi 🙂!");
}
#[test]
#[ignore]
fn scroll_reports_fallback_on_overflow_hidden() {
    let h = Harness::new(false);
    h.eval("document.documentElement.style.overflow='hidden';document.body.style.overflow='hidden';true");
    let v = h.call_ok("Scroll", json!({"selector":"#far"}));
    assert_eq!(v["scroll_fallback"], true);
}
#[test]
#[ignore]
fn first_action_reports_125hz_warning() {
    let h = Harness::new(false);
    let v = h.call_ok("ClickSelector", json!({"selector":"#b"}));
    assert!(v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "running at 125 Hz (official Camoufox move interval 8 ms)"));
}

#[test]
#[ignore]
fn warning_is_only_on_first_action_per_page() {
    let h = Harness::new(false);
    let first = h.call_ok("Fill", json!({"selector":"#i","value":"a"}));
    assert_eq!(
        first["warnings"],
        json!(["running at 125 Hz (official Camoufox move interval 8 ms)"])
    );
    let second = h.call_ok("Type", json!({"text":"b"}));
    assert!(second.get("warnings").is_none(), "{second}");
    h.call_ok(
        "Navigate",
        json!({"url":format!("http://{}/",h.server.server_addr()),"wait_until":"load"}),
    );
    let later = h.call_ok("Fill", json!({"selector":"#i","value":"c"}));
    assert!(later.get("warnings").is_none(), "{later}");
}

#[test]
#[ignore]
fn frame_fill_focuses_unfocused_field_and_reports_fallback() {
    let h = Harness::new(false);
    h.eval("const f=document.createElement('iframe');f.id='f';f.srcdoc='<input id=inner value=old><button id=target>target</button>';document.body.append(f);true");
    let end = Instant::now() + Duration::from_secs(5);
    while h.eval("!!document.querySelector('#f').contentDocument.querySelector('#inner')") != true {
        assert!(Instant::now() < end);
    }
    let v = h.call_ok(
        "Fill",
        json!({"selector":"#inner","value":"new 🙂","frames":["#f"]}),
    );
    assert_eq!(v["scroll_fallback"], true);
    assert_eq!(
        h.eval("document.querySelector('#f').contentDocument.querySelector('#inner').value"),
        "new 🙂"
    );
    let v = h.call_ok("Hover", json!({"selector":"#target","frames":["#f"]}));
    assert_eq!(v["scroll_fallback"], true);
    let v = h.call_ok(
        "ClickSelector",
        json!({"selector":"#target","frames":["#f"]}),
    );
    assert_eq!(v["scroll_fallback"], true);
}
#[test]
#[ignore]
fn navigation_during_click_stops_before_press() {
    let h = Harness::new(false);
    h.eval("document.addEventListener('pointermove',()=>location.href='?new',{once:true});true");
    let v = h.call("ClickSelector", json!({"selector":"#b"}));
    h.wait_new_document();
    assert_eq!(v["kind"], "navigation", "{v}");
    assert!(v["data"]["path_completed"].as_f64().unwrap() < 1.0, "{v}");
    assert!(v["data"]["last_point"].is_array(), "{v}");
    assert_eq!(h.eval("window.moves"), 0);
    assert_eq!(h.eval("window.clicks"), 0);
}
#[test]
#[ignore]
fn navigation_during_type_stops_and_reports_pasted() {
    let h = Harness::new(false);
    h.eval("i.focus();i.onkeydown=e=>{if(e.code==='KeyA')location.href='?new'};true");
    let v = h.call("Type", json!({"text":"🙂abc"}));
    h.wait_new_document();
    assert_eq!(v["kind"], "navigation", "{v}");
    assert_eq!(v["data"]["pasted"], json!(["🙂"]));
    assert_eq!(h.eval("i.value"), "");
}
#[test]
#[ignore]
fn dialog_during_type_keeps_dialog_outcome_and_progress() {
    let h = Harness::new(false);
    h.eval("i.focus();i.onkeydown=e=>{if(e.code==='KeyA')alert('stop')};true");
    let v = h.call_ok("Type", json!({"text":"🙂abc"}));
    assert_eq!(v["dialog"]["message"], "stop", "{v}");
    assert_eq!(v["pasted"], json!(["🙂"]));
    assert!(v["typed"].is_number());
}

#[test]
#[ignore]
fn fill_navigation_after_clear_sends_no_text_to_new_document() {
    let h = Harness::new(false);
    h.eval("i.value='old';i.oninput=()=>{if(i.value==='')location.href='?new'};true");
    let v = h.call("Fill", json!({"selector":"#i","value":"abc"}));
    h.wait_new_document();
    assert_eq!(v["kind"], "navigation", "{v}");
    assert_eq!(h.eval("i.value"), "");
}

#[test]
#[ignore]
fn missing_target_is_selector_not_found() {
    let h = Harness::new(false);
    for command in ["ClickSelector", "Hover", "Scroll"] {
        let v = h.call(command, json!({"selector":"#missing"}));
        assert_eq!(v["kind"], "selector_not_found", "{command}: {v}");
    }
}
#[test]
#[ignore]
fn zero_size_target_is_selector_not_found() {
    let h = Harness::new(false);
    h.eval("b.style.width='0';b.style.height='0';b.style.padding='0';b.style.border='0';b.textContent='';true");
    let v = h.call("ClickSelector", json!({"selector":"#b"}));
    assert_eq!(v["kind"], "selector_not_found", "{v}");
}

#[test]
#[ignore]
fn click_dialog_reports_completed_approach() {
    let h = Harness::new(false);
    h.eval("b.onmousedown=()=>alert('click stop');true");
    let v = h.call_ok("ClickSelector", json!({"selector":"#b"}));
    assert_eq!(v["dialog"]["message"], "click stop", "{v}");
    assert_eq!(v["clicked"], true, "{v}");
    assert_eq!(v["path_completed"], 1.0, "{v}");
    assert!(v["last_point"].is_array(), "{v}");
}

fn frame_target(h: &Harness) {
    h.eval("window.frameClicks=0;const f=document.createElement('iframe');f.id='f';f.style='position:absolute;left:300px;top:200px;width:250px;height:150px;border:0';f.srcdoc='<button id=target style=\"width:100px;height:60px\" onclick=\"parent.frameClicks++\">target</button>';document.body.append(f);true");
    let end = Instant::now() + Duration::from_secs(5);
    while h.eval("!!document.querySelector('#f').contentDocument.querySelector('#target')") != true
    {
        assert!(Instant::now() < end);
    }
}
#[test]
#[ignore]
fn moving_iframe_is_reaimed_in_top_viewport() {
    let h = Harness::new(false);
    frame_target(&h);
    h.eval("f.onmouseenter=()=>{f.onmouseenter=null;f.style.left='600px'};true");
    h.call_ok(
        "ClickSelector",
        json!({"selector":"#target","frames":["#f"]}),
    );
    assert_eq!(h.eval("window.frameClicks"), 1);
}
#[test]
#[ignore]
fn overlay_covering_iframe_is_rejected() {
    let h = Harness::new(false);
    frame_target(&h);
    h.eval("f.onmouseenter=()=>{f.onmouseenter=null;const cover=document.createElement('div');cover.style='position:fixed;inset:0;z-index:999';document.body.append(cover)};true");
    let v = h.call(
        "ClickSelector",
        json!({"selector":"#target","frames":["#f"]}),
    );
    assert_eq!(v["kind"], "selector_not_found", "{v}");
    assert_eq!(h.eval("window.frameClicks"), 0);
}

#[test]
#[ignore]
fn unloading_document_stops_humanized_input() {
    let h = Harness::new(false);
    h.eval("document.addEventListener('pointermove',()=>location.href='?new',{once:true});true");
    let result = h.call("ClickSelector", json!({"selector":"#b"}));
    h.wait_new_document();
    assert_eq!(result["kind"], "navigation", "{result}");
    assert!(
        result["data"]["path_completed"].as_f64().unwrap() < 1.0,
        "{result}"
    );
    assert!(result["data"]["last_point"].is_array(), "{result}");
}

#[test]
#[ignore]
fn synthetic_lifecycle_events_do_not_block_humanized_input() {
    for event in ["beforeunload", "pagehide"] {
        let h = Harness::new(false);
        h.eval(&format!("document.addEventListener('pointermove',()=>window.dispatchEvent(new Event({})),{{once:true}});true",json!(event)));
        h.call_ok("ClickSelector", json!({"selector":"#b"}));
        h.call_ok("ClickSelector", json!({"selector":"#b"}));
        assert_eq!(h.eval("window.clicks"), 2, "{event}");
    }
}

#[test]
#[ignore]
fn new_action_after_cancelled_beforeunload_proceeds() {
    let h = Harness::with_dialogs(false, "dismiss");
    h.call_ok("ClickSelector", json!({"selector":"#b"}));
    h.eval("window.beforeUnloads=0;window.addEventListener('beforeunload',e=>{if(e.isTrusted){++window.beforeUnloads;e.preventDefault();e.returnValue='stay'}});true");
    let _ = h.call(
        "Evaluate",
        json!({"expression":"location.href='?new';true","main_world":true}),
    );
    let end = Instant::now() + Duration::from_secs(5);
    while h.eval("window.beforeUnloads") != 1 {
        assert!(Instant::now() < end, "trusted beforeunload did not fire");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(h.eval("location.search"), "");
    h.call_ok("ClickSelector", json!({"selector":"#b"}));
    assert_eq!(h.eval("window.clicks"), 2);
}
