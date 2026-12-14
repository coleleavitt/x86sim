//! Background work for a device's apps, which Apple's simulator never does (x86sim bgtask; x86sim push with
//! content-available; host/simbg, docs/protocols/BGTASK.md): a registered BGAppRefreshTask or BGProcessingTask run
//! now, as Xcode's LLDB command does on a device (_simulateLaunchForTaskWithIdentifier:), or its expiration, and a
//! content-available push handed to application(_:didReceiveRemoteNotification:fetchCompletionHandler:). An app that
//! is not running is launched in the background first, as dasd or a push launches it on a device. libsimbg is in the
//! apps of a device whose feature "bgtask" (off by default) was on when it started; it takes a request file in
//! <data>/x86sim-bg/<bundle id>/, woken by the darwin notification com.x86sim.bg.<bundle id>, and answers in
//! result.<nonce>.
use crate::simctl::{self, Dev};
use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The device feature (features-def.json) that puts libsimbg in apps, from the device's next start
pub const FEATURE: &str = "bgtask";

/// Whether the device's apps have libsimbg in this boot (the feature was on when it started: mksimdevice set
/// X86SIM_BG_DIR)
pub fn active(dev: &Dev) -> bool {
    dev.sim_env("X86SIM_BG_DIR").is_some()
}

fn need_active(dev: &Dev, what: &str) -> Result<()> {
    if !active(dev) {
        bail!("x86sim {what}: this boot of the phone has no background support for apps (its {FEATURE} feature was off when it started): restart it (x86sim restart)");
    }
    Ok(())
}

/// The app's folder: request, result.<nonce>, ready (the pid that finished launching), pending.json (its submitted
/// task requests), events.jsonl (submissions, runs, completions, expirations, pushes)
pub fn dir(dev: &Dev, bundle: &str) -> PathBuf {
    dev.data().join("x86sim-bg").join(bundle)
}

fn read_json(p: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}

fn ready_pid(d: &Path) -> Option<u32> {
    read_json(&d.join("ready"))?["pid"].as_u64().map(|p| p as u32)
}

/// Waits until the process `pid` has finished launching with libsimbg in it
fn wait_ready(d: &Path, pid: u32, secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if ready_pid(d) == Some(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// A background launch (FrontBoard's activate-suspended open, as `x86sim push` makes for content-available): the
/// app's pid. It also gives a suspended app time to run again.
fn launch_in_background(dev: &Dev, bundle: &str) -> Result<u32> {
    let r = simctl::check_bridge(simctl::request_launch(dev, json!({"bundle": bundle, "suspended": true}))?, "launch", Some(bundle))?;
    match r["pid"].as_f64().filter(|p| *p > 0.0) {
        Some(p) => Ok(p as u32),
        None => simctl::pidof(dev, bundle, 20.0)?.with_context(|| format!("x86sim bgtask: {bundle} did not start in the background")),
    }
}

/// The app, running with libsimbg ready: launched in the background first when it is not running (`launch` false:
/// an error then)
fn ensure_running(dev: &Dev, bundle: &str, launch: bool) -> Result<u32> {
    let d = dir(dev, bundle);
    if let Some(pid) = simctl::pidof(dev, bundle, 0.0)? {
        // still launching: its ready comes
        if wait_ready(&d, pid, 30) {
            return Ok(pid);
        }
        bail!("x86sim bgtask: {bundle} (pid {pid}) did not finish launching with x86Sim's background support in 30 s (libsimbg wrote no {})", d.join("ready").display());
    }
    if !launch {
        bail!("x86sim bgtask: {bundle} is not running, so no task of it runs");
    }
    let pid = launch_in_background(dev, bundle)?;
    if !wait_ready(&d, pid, 60) {
        bail!("x86sim bgtask: {bundle} started in the background (pid {pid}) but libsimbg did not say it finished launching in 60 s");
    }
    Ok(pid)
}

/// Wakes libsimbg in the app: the darwin notification com.x86sim.bg.<bundle id>, posted in the device by the runtime's
/// notifyutil (as `xcrun simctl spawn booted notifyutil -p NAME` on a Mac)
fn wake(dev: &Dev, bundle: &str) -> Result<()> {
    let mut said = String::new();
    let mut out = |b: &[u8]| said.push_str(&String::from_utf8_lossy(b));
    let root = dev.sim_env("SIMULATOR_ROOT").unwrap_or_default();
    let prog = simctl::runtime_program(&root, "notifyutil").context("x86sim bgtask: the phone's runtime has no notifyutil")?;
    let st = simctl::run_in_device(dev, &prog, &["-p".into(), format!("com.x86sim.bg.{bundle}")], &Map::new(), 30.0, &mut out, &mut |_| {})?;
    if simctl::spawn_exit(st) != 0 {
        bail!("x86sim bgtask: notifyutil -p com.x86sim.bg.{bundle} in the device failed ({st:?}): {}", said.trim());
    }
    Ok(())
}

/// One request to libsimbg in the running app and its answer
fn send(dev: &Dev, bundle: &str, mut q: Value) -> Result<Value> {
    let d = dir(dev, bundle);
    let nonce = simctl::rand_hex(12);
    q["nonce"] = json!(nonce);
    let tmp = d.join(format!(".request.{nonce}"));
    std::fs::write(&tmp, serde_json::to_vec(&q)?)?;
    std::fs::rename(&tmp, d.join("request"))?;
    let result = d.join(format!("result.{nonce}"));
    wake(dev, bundle)?;
    let wait = |secs: u64| {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if let Some(v) = read_json(&result) {
                let _ = std::fs::remove_file(&result);
                return Some(v);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    };
    if let Some(v) = wait(5) {
        return Ok(v);
    }
    // a suspended app (RunningBoard stopped it in the background) takes the notification once it runs again: a
    // background launch gives it that time, as dasd's launch assertion does on a device
    launch_in_background(dev, bundle)?;
    wait(25).with_context(|| format!("x86sim bgtask: {bundle} did not answer (see {})", d.join("events.jsonl").display()))
}

/// Runs the registered task `identifier` now (expire: calls the running task's expiration handler)
pub fn run(dev: &Dev, bundle: &str, identifier: &str, expire: bool) -> Result<Value> {
    need_active(dev, "bgtask")?;
    ensure_running(dev, bundle, !expire)?;
    let r = send(dev, bundle, json!({"action": if expire { "expire" } else { "launch" }, "identifier": identifier}))?;
    simctl::check(r, "bgtask")
}

/// Whether a push payload asks for a background fetch (aps.content-available 1)
pub fn content_available(payload: &Value) -> bool {
    let c = &payload["aps"]["content-available"];
    c.as_i64() == Some(1) || c.as_bool() == Some(true)
}

/// Whether a push payload shows something (an alert, a sound or a badge)
pub fn visible(payload: &Value) -> bool {
    ["alert", "sound", "badge"].iter().any(|k| !payload["aps"][*k].is_null())
}

/// A content-available push to application(_:didReceiveRemoteNotification:fetchCompletionHandler:), the app launched in
/// the background first when it is not running
pub fn push(dev: &Dev, bundle: &str, payload: &Value) -> Result<Value> {
    need_active(dev, "push")?;
    ensure_running(dev, bundle, true)?;
    simctl::check(send(dev, bundle, json!({"action": "push", "payload": payload}))?, "push")
}

/// The app's pending task requests and its last background events, as text
pub fn status(dev: &Dev, bundle: &str) -> String {
    let d = dir(dev, bundle);
    let mut out = String::new();
    let pending = read_json(&d.join("pending.json")).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    out += &format!("{bundle}: {} pending task request(s)\n", pending.len());
    for p in &pending {
        let when = p["earliestBeginDate"].as_f64().map_or("any time".into(), |t| format!("not before {}", crate::capture::local_time(t)));
        let kind = p["class"].as_str().unwrap_or("?");
        let mut needs = vec![];
        if p["requiresNetworkConnectivity"].as_bool() == Some(true) {
            needs.push("network");
        }
        if p["requiresExternalPower"].as_bool() == Some(true) {
            needs.push("power");
        }
        out += &format!("  {} ({kind}, {when}{})\n", p["identifier"].as_str().unwrap_or("?"), if needs.is_empty() { String::new() } else { format!(", needs {}", needs.join(" and ")) });
    }
    let events = std::fs::read_to_string(d.join("events.jsonl")).unwrap_or_default();
    let last: Vec<&str> = events.lines().rev().take(10).collect();
    if !last.is_empty() {
        out += "last events:\n";
        for l in last.into_iter().rev() {
            let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
            let what = v["identifier"].as_str().or(v["result"].as_str()).unwrap_or(if v["event"] == "push" { "content-available" } else { "" });
            let mut words = vec![crate::capture::local_time(v["t"].as_f64().unwrap_or(0.0))[11..].to_string(), v["event"].as_str().unwrap_or("?").to_string(), what.to_string()];
            if v["success"].is_boolean() {
                words.push(format!("success {}", v["success"]));
            }
            words.retain(|w| !w.is_empty());
            out += &format!("  {} (pid {})\n", words.join(" "), v["pid"]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_kinds() {
        assert!(content_available(&json!({"aps": {"content-available": 1}})) && !visible(&json!({"aps": {"content-available": 1}})));
        assert!(content_available(&json!({"aps": {"content-available": true, "alert": "hi"}})) && visible(&json!({"aps": {"alert": "hi"}})));
        assert!(!content_available(&json!({"aps": {"alert": {"title": "t"}}})) && !content_available(&json!({"aps": {"content-available": 0}})));
    }

    #[test]
    fn status_text() {
        let d = std::env::temp_dir().join(format!("x86sim-bg-test-{}", std::process::id()));
        let dev = Dev::new(&d);
        let a = dir(&dev, "com.example.app");
        std::fs::create_dir_all(&a).unwrap();
        assert!(status(&dev, "com.example.app").starts_with("com.example.app: 0 pending"));
        std::fs::write(a.join("pending.json"), r#"[{"class":"BGProcessingTaskRequest","identifier":"p","requiresExternalPower":true}]"#).unwrap();
        std::fs::write(a.join("events.jsonl"), "{\"event\":\"run\",\"identifier\":\"p\",\"t\":0,\"pid\":7}\n").unwrap();
        let s = status(&dev, "com.example.app");
        assert!(s.contains("  p (BGProcessingTaskRequest, any time, needs power)") && s.contains("run p (pid 7)"), "{s}");
        std::fs::write(a.join("ready"), r#"{"pid": 42}"#).unwrap();
        assert_eq!(ready_pid(&a), Some(42));
        assert!(wait_ready(&a, 42, 1) && !wait_ready(&a, 43, 0));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
