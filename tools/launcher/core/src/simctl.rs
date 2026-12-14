//! simctl's developer commands for a device (`x86sim launch|terminate|get_app_container|listapps|push|location|
//! privacy|addmedia|log|io|pidof|spawn|appinfo|install_app_data|icloud_sync`), for x86sim ctl and the MCP server.
//! Requests go to host/openurl in the device (crate::openurl), which does what CoreSimulatorBridge does on a Mac.
//! The commands that answer as Apple's simctl does fail as it does: its message and exit status ([`sim_error`]).
use crate::appstate::linux_path;
use crate::boot::proc::{Proc, ProcId};
use crate::exit::fail;
use crate::instance::Instance;
use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Linux's / as seen inside Darling
pub use crate::rundir::DARLING_VIEW as DVIEW;

/// An error as simctl prints it: "An error was encountered processing the command (domain=D, code=C):", the lines,
/// then "Underlying error (domain=, code=):" and its lines tab-indented. simctl exits with the code (a CoreSimulator
/// SimError's 40x less 256: 405 -> 149).
pub fn sim_error(domain: &str, code: i64, lines: &[&str], underlying: Option<(&str, i64, &[&str])>) -> anyhow::Error {
    let mut out = vec![format!("An error was encountered processing the command (domain={domain}, code={code}):")];
    out.extend(lines.iter().map(|l| l.to_string()));
    if let Some((d, c, ls)) = underlying {
        out.push(format!("Underlying error (domain={d}, code={c}):"));
        out.extend(ls.iter().map(|l| format!("\t{l}")));
    }
    fail((if code > 255 { code - 256 } else { code }) as i32, out.join("\n"))
}

/// A device's folder (var/device-a64[-<name>])
#[derive(Debug, Clone)]
pub struct Dev {
    pub dir: PathBuf,
}

impl Dev {
    pub fn new(dir: impl Into<PathBuf>) -> Dev {
        Dev { dir: dir.into() }
    }

    pub fn of(inst: &Instance) -> Dev {
        Dev::new(&inst.dir)
    }

    /// The configured device (crate::devlife::configured_device)
    pub fn configured() -> Dev {
        Dev::new(crate::devlife::configured_device())
    }

    pub fn data(&self) -> PathBuf {
        self.dir.join("data")
    }

    /// A value of the device's sim.env (KEY=value lines)
    pub fn sim_env(&self, key: &str) -> Option<String> {
        let t = std::fs::read(self.dir.join("sim.env")).ok()?;
        String::from_utf8_lossy(&t).lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=').map(String::from))
    }

    pub fn running(&self) -> bool {
        crate::devlife::running(&self.dir)
    }
}

/// The pid inside Darling's pid namespace of a Linux process (the last NSpid of its status)
pub(crate) fn nspid(pid: u32) -> Option<u32> {
    let st = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    st.lines().find_map(|l| l.strip_prefix("NSpid:"))?.split_whitespace().next_back()?.parse().ok()
}

/// `n` (up to 32) random lowercase hex digits
pub fn rand_hex(n: usize) -> String {
    crate::share::random_token()[..n].to_string()
}

/// One request to the device's host/openurl and its answer (a JSON object, ok or not)
pub fn request(dev: &Dev, cmd: &str, kw: Value, timeout: u64) -> Result<Value> {
    let data = dev.data();
    crate::openurl::request(&data, cmd, &kw, Duration::from_secs(timeout))
        .map_err(|e| anyhow::anyhow!("x86sim {cmd}: {e}"))?
        .with_context(|| format!("x86sim {cmd}: no answer in {timeout} s (is the device booted? see {})", crate::openurl::log(&data).display()))
}

fn ok(r: &Value) -> bool {
    r["ok"].as_bool() == Some(true)
}

/// An answer that is not ok: "x86sim <what>: <its error>"
pub fn check(r: Value, what: &str) -> Result<Value> {
    if !ok(&r) {
        anyhow::bail!("x86sim {what}: {}", r["error"].as_str().map_or_else(|| r.to_string(), String::from));
    }
    Ok(r)
}

/// An answer of Apple's CoreSimulatorBridge (host/openurl bridge.m) or x86Sim's own (own.m): its error as simctl
/// prints it ("Simulator device failed to <verb> <bid>.", the failure reason, the Bridge's error underneath) with
/// simctl's exit status
pub fn check_bridge(r: Value, verb: &str, bid: Option<&str>) -> Result<Value> {
    let Some(e) = r.get("nserror").filter(|e| !ok(&r) && e.is_object()) else { return check(r, verb) };
    let dom = e["error_domain"].as_str().unwrap_or("?");
    let code = e["error_code"].as_i64().or_else(|| e["error_code"].as_str()?.trim().parse().ok()).unwrap_or(1);
    let reason: Vec<&str> = e["userInfo"]["NSLocalizedFailureReason"].as_str().filter(|s| !s.is_empty()).into_iter().collect();
    let first = bid.map_or("Simulator device failed to complete the requested operation.".into(), |b| format!("Simulator device failed to {verb} {b}."));
    let lines: Vec<&str> = [first.as_str()].into_iter().chain(reason.iter().copied()).collect();
    let under: Vec<&str> = [e["description"].as_str().unwrap_or("")].into_iter().chain(reason.iter().copied()).collect();
    Err(sim_error(dom, code, &lines, Some((dom, code, &under))))
}

/// FrontBoard's "The system shell (SpringBoard:<pid>) probably crashed" (FBSOpenApplicationServiceErrorDomain 5,
/// InvalidResponse) in a failed answer, or under its underlying errors: Some(that shell's pid, when it says)
fn shell_crashed(r: &Value) -> Option<Option<u32>> {
    fn find(e: &Value) -> Option<&Value> {
        let code = e["error_code"].as_i64().or_else(|| e["error_code"].as_str()?.trim().parse().ok());
        if e["error_domain"] == "FBSOpenApplicationServiceErrorDomain" && code == Some(5) {
            return Some(e);
        }
        e["userInfo"].as_object()?.values().find_map(find)
    }
    let e = find(r.get("nserror").filter(|_| !ok(r))?)?;
    Some(e["description"].as_str().and_then(|d| d.split_once('(')?.1.split_once(')')?.0.rsplit(':').next()?.parse().ok()))
}

/// How long the host waits for a launch's answer: above the device side's own waits (Apple's Bridge: launch_app's 60 s;
/// x86Sim's own: FrontBoard's open, up to 120 s on arm64), so a slow launch is not reported as no answer while the job
/// is still busy with it
pub const LAUNCH_WAIT: u64 = 130;

/// A launch request (FBSOpenApplicationService through the Bridge). A SpringBoard that took it and exited before it
/// was done (a language change relaunches it, as on Apple's simulator) fails it with FrontBoard's error 5: once the
/// next SpringBoard answers, the request goes once more.
pub fn request_launch(dev: &Dev, kw: Value) -> Result<Value> {
    let r = request(dev, "launch", kw.clone(), LAUNCH_WAIT)?;
    let Some(old) = shell_crashed(&r) else { return Ok(r) };
    let inst = crate::instance::load(&dev.dir);
    crate::liveness::wait_new_shell(&inst, old, Duration::from_secs(120)).context("x86sim launch: SpringBoard exited during the launch and did not come back")?;
    request(dev, "launch", kw, LAUNCH_WAIT)
}

/// The installed app's record (Path, CFBundleExecutable, DataContainer, GroupContainers ...)
pub fn app_info(dev: &Dev, bid: &str) -> Result<Value> {
    let r = check(request(dev, "container", json!({"bundle": bid}), 60)?, "get_app_container")?;
    r.get("app").cloned().with_context(|| format!("x86sim get_app_container: no app in the answer: {r}"))
}

/// Environment for an app whose os_log goes to <data>/var/log/oslog.<executable>.<pid>.log
pub fn oslog_env(dev: &Dev) -> Map<String, Value> {
    crate::openurl::oslog_env(&dev.data())
}

/// simctl: SIMCTL_CHILD_NAME=value in our environment -> NAME=value for the app / program, unless given already
pub fn simctl_child_env(env: &mut Map<String, Value>) {
    for (k, v) in std::env::vars() {
        if let Some(n) = k.strip_prefix("SIMCTL_CHILD_") {
            env.entry(n).or_insert(json!(v));
        }
    }
}

/// A guest pid (and often the executable path) is shared by many simulators.
/// Try the verified launchd's scope first. A miss must still find a process
/// outside it, e.g. during a boot, but never a different guest's process.
struct Guest {
    ns: PathBuf,
    scope: Option<PathBuf>,
}

impl Guest {
    fn of(dev: &Dev) -> Option<Self> {
        let pid = crate::devlife::launchd_pid(&dev.dir)?;
        let ns = std::fs::read_link(format!("/proc/{pid}/ns/pid")).ok()?;
        let scope = crate::boot::proc::Proc(pid).cgroup().and_then(|cg| crate::oom::phone_scope(&cg));
        Some(Self { ns, scope })
    }

    fn find<T>(&self, mut check: impl FnMut(u32) -> Option<T>) -> Option<T> {
        let mut candidate = |pid| {
            let ns = std::fs::read_link(format!("/proc/{pid}/ns/pid")).ok()?;
            (ns == self.ns).then(|| check(pid)).flatten()
        };
        if let Some(list) = self.scope.as_deref().and_then(crate::oom::cgroup_pids) {
            if let Some(found) = list.into_iter().find_map(&mut candidate) {
                return Some(found);
            }
        }
        Proc::all().find_map(|p| candidate(p.0))
    }
}

/// A verified Linux process for a single caller. Re-check the start tick so
/// an exited test runner, a zombie or a reused Linux pid cannot keep a test
/// alive. The next lookup discovers a relaunched app as before.
#[derive(Clone, Copy)]
struct AppProcess {
    host: ProcId,
    guest: u32,
}

impl AppProcess {
    fn new(host: u32) -> Option<Self> {
        Some(Self { host: ProcId::of(host)?, guest: nspid(host)? })
    }

    fn alive(self) -> bool {
        self.host.alive()
    }
}

#[derive(Default)]
pub struct AppWatch(std::cell::Cell<Option<AppProcess>>);

impl AppWatch {
    /// A console follows the exact process it launched.
    pub fn follows(&self, dev: &Dev, pid: i64) -> bool {
        if let Some(p) = self.0.get().filter(|p| p.guest as i64 == pid) {
            return p.alive();
        }
        let p = Guest::of(dev).and_then(|g| g.find(|d| AppProcess::new(d).filter(|p| p.guest as i64 == pid)));
        self.0.set(p);
        p.is_some()
    }

    /// XCTest follows a bundle. Only ask the device for its container again
    /// once the process went away (the bundle may have been relaunched).
    pub(crate) fn running(&self, dev: &Dev, bid: &str) -> Result<bool> {
        if self.0.get().is_some_and(AppProcess::alive) {
            return Ok(true);
        }
        let p = app_process(dev, bid, 0.0)?;
        self.0.set(p);
        Ok(p.is_some())
    }
}

/// "/<ext>.appex/<executable>" of each com.apple.watchkit extension in APP's PlugIns
fn watchkit_extension_exes(app: &Path) -> Vec<String> {
    crate::apps::extensions_at(app, "com.apple.watchkit")
        .into_iter()
        .filter_map(|(name, d)| Some(format!("/{name}/{}", d.get("CFBundleExecutable")?.as_string()?)))
        .collect()
}

/// Darwin pid of the running app, from /proc, or None. The app's process passes through other command lines, all one
/// pid: "xpcproxy_sim UIKitApplication:<bid>[..]", "arm64host <app path>", then the app's own: each counts. An empty
/// scan is tried twice more 0.25 s apart (an exec in progress); `wait`: keep looking that long.
pub fn pidof(dev: &Dev, bid: &str, wait: f64) -> Result<Option<u32>> {
    Ok(app_process(dev, bid, wait)?.map(|p| p.guest))
}

fn app_process(dev: &Dev, bid: &str, wait: f64) -> Result<Option<AppProcess>> {
    let app = app_info(dev, bid)?;
    let path = linux_path(app["Path"].as_str().unwrap_or(""));
    // the app's executable; a WatchKit app (WKWatchKitApp stub) runs as its com.apple.watchkit extension, as on
    // Apple's simulator
    let exes: Vec<String> = std::iter::once(format!("/{}", app["CFBundleExecutable"].as_str().unwrap_or(""))).chain(watchkit_extension_exes(Path::new(&path))).collect();
    let label = format!(":{bid}[");
    let is_app = |a: &[String]| {
        let app_at = |i: usize| a.get(i).is_some_and(|x| x.contains(&path) && exes.iter().any(|e| x.ends_with(e.as_str())));
        app_at(0) || (a[0].ends_with("/arm64host") && app_at(1)) || (a.iter().take(2).any(|x| x.ends_with("xpcproxy_sim")) && a.iter().skip(1).take(2).any(|x| x.contains(&label)))
    };
    let end = Instant::now() + Duration::from_secs_f64(wait.max(0.0));
    for tries in 1.. {
        let found = Guest::of(dev).and_then(|g| g.find(|d| {
            let f = std::fs::File::open(format!("/proc/{d}/cmdline")).ok()?;
            let mut b = vec![];
            let _ = f.take(8192).read_to_end(&mut b);
            let argv: Vec<String> = b.splitn(4, |c| *c == 0).take(3).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
            is_app(&argv).then(|| AppProcess::new(d)).flatten()
        }));
        if found.is_some() {
            return Ok(found);
        }
        if tries >= 3 && Instant::now() >= end {
            break;
        }
        std::thread::sleep(Duration::from_millis(if tries < 3 { 250 } else { 500 }));
    }
    Ok(None)
}

/// simctl launch's request
#[derive(Debug, Clone, Default)]
pub struct Launch {
    pub bundle: String,
    pub args: Vec<String>,
    pub env: Map<String, Value>,
    /// the app's stdout / stderr: a path in the device's data dir, or a device path
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    pub wait_for_debugger: bool,
    pub terminate: bool,
}

/// The app's own DYLD_* variables (simctl launch's environment) as Apple's simulator gives them to the app. launchd_sim
/// forces its Bootstrap.Child environment onto every job, and the device's DYLD_INSERT_LIBRARIES (libsimshim, ...) is
/// in it, so an app's DYLD_INSERT_LIBRARIES never arrived. The app's list joins the device's (the device's first, so
/// x86Sim's interposers load before the user's libraries; none twice) and every DYLD_* also goes as
/// X86SIM_A64_GENV_<NAME>, which launchd_sim passes on and the translator hands to the guest in place of <NAME>.
pub fn dyld_env(env: &mut Map<String, Value>, device_insert: &str) {
    if let Some(user) = env.get("DYLD_INSERT_LIBRARIES").and_then(Value::as_str) {
        let mut ins: Vec<&str> = vec![];
        for p in device_insert.split(':').chain(user.split(':')).filter(|p| !p.is_empty()) {
            if !ins.contains(&p) {
                ins.push(p);
            }
        }
        let ins = ins.join(":");
        env.insert("DYLD_INSERT_LIBRARIES".into(), json!(ins));
    }
    let dyld: Vec<(String, Value)> = env.iter().filter(|(k, _)| k.starts_with("DYLD_")).map(|(k, v)| (format!("X86SIM_A64_GENV_{k}"), v.clone())).collect();
    env.extend(dyld);
}

/// Opens an app (simctl launch) and answers its pid. A launch answered without a process looks for one a little
/// longer; none: an error.
pub fn launch(dev: &Dev, l: &Launch) -> Result<i64> {
    let mut env = l.env.clone();
    dyld_env(&mut env, &dev.sim_env("DYLD_INSERT_LIBRARIES").unwrap_or_default());
    let mut kw = json!({"args": l.args, "env": env, "bundle": l.bundle});
    for (k, v) in [("stdout", &l.stdout), ("stderr", &l.stderr)] {
        if let Some(v) = v {
            kw[k] = json!(v);
        }
    }
    if l.wait_for_debugger {
        kw["waitForDebugger"] = json!(true);
    }
    if l.terminate {
        kw["terminate"] = json!(true);
    }
    let b = &l.bundle;
    let r = match check_bridge(request_launch(dev, kw)?, "launch", Some(b)) {
        // the Bridge gave up waiting on FrontBoard: the app may be up all the same, or it died; say why when its logs do
        // (#444: an app without the scene lifecycle dies of a SIGTRAP on iOS 27)
        Err(e) if e.to_string().contains("did not answer") => {
            if let Some(p) = pidof(dev, b, 5.0)? {
                return Ok(p as i64);
            }
            let why = crate::devctl::last_exit(&dev.dir, b).map(|w| format!(", its last run ended: {w}")).unwrap_or_default();
            anyhow::bail!("{e:#}; {b} is not running{why} (x86sim logs {b})");
        }
        r => r?,
    };
    let mut pid = r["pid"].as_f64().map(|p| p as i64).unwrap_or(-1);
    if r["waiting"].as_bool() == Some(true) {
        pid = pidof(dev, &l.bundle, 20.0)?.map_or(-1, |p| p as i64);
    }
    if pid <= 0 {
        // FrontBoard answered without a process: look for one a little longer, else this launch failed
        pid = pidof(dev, b, 5.0)?.map(|p| p as i64).with_context(|| format!("x86sim launch: {b}: no process started (pid -1); see x86sim app-state {b} / x86sim logs {b}"))?;
    }
    Ok(pid)
}

/// Opens a URL as `simctl openurl` (in the app that claims its scheme; http/https: Safari) and waits for the device's
/// answer: one it cannot open (no app for the scheme, LaunchServices refusing, no CoreSimulatorBridge with x86Sim's own
/// off, ...) is an error, as simctl's "Simulator device failed to open <url>."
pub fn open_url(dev: &Dev, url: &str) -> Result<()> {
    // (x86Sim's own waits up to 120 s for FrontBoard on arm64; the Bridge's open_url up to 120 s)
    let r = request(dev, "openurl", json!({"url": url}), 130)?;
    // a phone booted before this x86Sim runs the older host/openurl, which has no "openurl" request: the URL goes as
    // the line it took then (answered only in its log), as before
    if older_helper(&r) {
        return crate::openurl::enqueue(&dev.data(), url).with_context(|| format!("x86sim openurl {url}"));
    }
    if r["nserror"].is_object() {
        return check_bridge(r, "open", Some(url)).map(|_| ());
    }
    check(r, "openurl").map(|_| ())
}

/// An answer of a host/openurl older than the request (booted before an update): "unknown cmd <cmd>"
fn older_helper(r: &Value) -> bool {
    !ok(r) && r["error"].as_str().is_some_and(|e| e.starts_with("unknown cmd"))
}

/// Stops a running app (simctl terminate)
pub fn terminate(dev: &Dev, bid: &str) -> Result<()> {
    check_bridge(request(dev, "terminate", json!({"bundle": bid}), 60)?, "terminate", Some(bid)).map(|_| ())
}

/// get_app_container's lines: app, data, groups (id <tab> path each) or one group's
pub fn container(dev: &Dev, bid: &str, kind: &str) -> Result<Vec<String>> {
    let info = app_info(dev, bid)?;
    let s = |v: &Value| linux_path(v.as_str().unwrap_or(""));
    let groups = info["GroupContainers"].as_object().cloned().unwrap_or_default();
    Ok(match kind {
        "app" => vec![s(&info["Path"])],
        "data" => vec![s(info.get("DataContainer").with_context(|| format!("x86sim get_app_container: {bid} has no data container"))?)],
        "groups" => groups.iter().map(|(k, p)| format!("{k}\t{}", s(p))).collect(),
        g => vec![s(groups.get(g).with_context(|| format!("x86sim get_app_container: no group container {g} for {bid}"))?)],
    })
}

/// `x86sim listapps --json`: the installed apps
#[derive(Debug, serde::Serialize, Default, schemars::JsonSchema)]
pub struct Apps {
    pub schema: crate::json::Schema<1>,
    pub phone: String,
    /// bundle id -> its record, Apple's keys as simctl listapps gives them (ApplicationType, CFBundleIdentifier,
    /// CFBundleDisplayName, CFBundleName, Path, GroupContainers ...)
    pub apps: Map<String, Value>,
}

/// Installed apps (simctl listapps): bundle id -> its record
pub fn listapps(dev: &Dev) -> Result<Map<String, Value>> {
    let r = check(request(dev, "listapps", json!({}), 60)?, "listapps")?;
    r["apps"].as_object().cloned().with_context(|| format!("x86sim listapps: no apps in the answer: {r}"))
}

/// listapps's table: bundle id, type, display name, by bundle id
pub fn listapps_text(apps: &Map<String, Value>) -> String {
    apps.iter().map(|(b, i)| format!("{b:<50} {:<8} {}\n", i["ApplicationType"].as_str().unwrap_or(""), i["CFBundleDisplayName"].as_str().unwrap_or(""))).collect()
}

/// A simulated remote notification (simctl push) to the bundle id, else the payload's "Simulator Target Bundle"; the
/// payload must have an "aps" dictionary. Answers "Notification sent to '<bid>'".
pub fn push(dev: &Dev, bid: Option<&str>, payload: &Value) -> Result<String> {
    let bid = bid.filter(|b| !b.is_empty()).or(payload["Simulator Target Bundle"].as_str().filter(|b| !b.is_empty()));
    let bid = bid.ok_or_else(|| fail(2, "x86sim push: no bundle id (argument or \"Simulator Target Bundle\" in the payload)"))?;
    if !payload["aps"].is_object() {
        return Err(fail(2, "x86sim push: the payload has no \"aps\" dictionary"));
    }
    // content-available: the runtime's usernotificationsd delivers none (only on a device), and a payload with nothing to
    // show is refused (UNErrorDomain 1401). With the device feature "bgtask", libsimbg in the app hands it to its
    // delegate as a device would (crate::bgtask); without it, as in Apple's simulator
    let fetch = crate::bgtask::content_available(payload) && crate::bgtask::active(dev);
    if crate::bgtask::content_available(payload) && !fetch {
        eprintln!("x86sim push: no content-available push reaches the app, as in Apple's simulator, without the phone's bgtask feature (x86sim bgtask)");
    }
    if fetch && !crate::bgtask::visible(payload) {
        crate::bgtask::push(dev, bid, payload)?;
        return Ok(format!("Notification sent to '{bid}'"));
    }
    // (a content-available payload launches the app in the background first: a launch's wait, then the notification's)
    let shown = check_bridge(request(dev, "push", json!({"bundle": bid, "payload": payload}), LAUNCH_WAIT + 30)?, "push", None);
    if !fetch {
        shown?;
    } else {
        // the background part needs no permission: a device delivers it also when the alert is refused (an app that never
        // asked to notify: UNErrorDomain 2003)
        crate::bgtask::push(dev, bid, payload)?;
        if let Err(e) = shown {
            eprintln!("x86sim push: delivered to the app in the background, but its alert, sound or badge was refused:\n{e:#}");
        }
    }
    Ok(format!("Notification sent to '{bid}'"))
}

/// simctl location
#[derive(Debug, Clone, PartialEq)]
pub enum Location {
    Clear,
    Set(f64, f64),
    /// a built-in scenario by its listed (localized) name
    Scenario(String),
    /// waypoints, interpolated by locationd: speed (m/s), distance (m) or interval (s)
    Route {
        points: Vec<[f64; 2]>,
        opts: Vec<(String, f64)>,
    },
}

pub const LOCATION_USAGE: &str =
    "usage: x86sim location set <lat>,<lon> | clear | list | run <scenario> |\n       location start|run [--speed=<m/s>] [--distance=<m>|--interval=<s>] <lat>,<lon> <lat>,<lon>... ('-': stdin)";

/// The built-in scenarios: (name as simctl location list shows it, id)
pub fn location_scenarios(dev: &Dev) -> Result<Vec<(String, String)>> {
    let r = check(request(dev, "location", json!({"list": true}), 60)?, "location")?;
    let name = |d: &Value, k: &str| d[k].as_str().filter(|s| !s.is_empty()).map(String::from);
    Ok(r["scenarios"].as_array().into_iter().flatten().map(|d| (name(d, "localizedName").or_else(|| name(d, "name")).unwrap_or_default(), name(d, "name").unwrap_or_default())).collect())
}

/// Sets / clears / moves the simulated location
pub fn location(dev: &Dev, l: &Location) -> Result<()> {
    let kw = match l {
        Location::Clear => json!({"clear": true}),
        Location::Set(lat, lon) => json!({"lat": lat, "lon": lon}),
        Location::Scenario(n) => {
            let id = location_scenarios(dev)?.into_iter().find(|s| &s.0 == n).with_context(|| format!("Could not find scenario '{n}'"))?.1;
            json!({"scenario": id})
        }
        Location::Route { points, opts } => {
            let mut kw = json!({"points": points});
            for (k, v) in opts {
                kw[k] = json!(v);
            }
            kw
        }
    };
    check(request(dev, "location", kw, 60)?, "location").map(|_| ())
}

/// A number argument: "x86sim: <what>: not a number: <v>"
pub fn float_arg(v: &str, what: &str) -> Result<f64> {
    v.trim().parse().map_err(|_| anyhow::anyhow!("x86sim: {what}: not a number: {v:?}"))
}

/// A "<lat>,<lon>" pair
pub fn latlon(s: &str) -> Result<[f64; 2]> {
    match s.trim().split(',').map(|x| x.trim().parse::<f64>()).collect::<Vec<_>>()[..] {
        [Ok(a), Ok(b)] => Ok([a, b]),
        _ => Err(fail(2, format!("x86sim location: not a <lat>,<lon> pair: {s:?}"))),
    }
}

/// `x86sim location ARGS` (as simctl location): set / clear / run a scenario / start or run a route ('-': waypoints
/// read from `stdin`), or list's table (Some(text) to print)
pub fn location_cmd(dev: &Dev, a: &[String], stdin: &mut dyn Read) -> Result<Option<String>> {
    let usage = || fail(2, LOCATION_USAGE);
    let (act, rest) = a.split_first().map(|(x, r)| (x.as_str(), r)).unwrap_or(("", &[]));
    match (act, rest) {
        ("clear", []) => location(dev, &Location::Clear)?,
        ("set", [p]) => {
            let [lat, lon] = latlon(p)?;
            location(dev, &Location::Set(lat, lon))?
        }
        ("list", []) => {
            let names: String = location_scenarios(dev)?.into_iter().map(|(n, _)| format!("\n{n:<20} {n}")).collect();
            return Ok(Some(format!("{:<20} Description\n{}{names}", "Name", "=".repeat(56))));
        }
        // as simctl: a scenario by its listed (localized) name
        ("run", [n]) if !n.contains(',') && n != "-" => location(dev, &Location::Scenario(n.clone()))?,
        ("start" | "run", [_, ..]) => {
            let (mut opts, mut points): (Vec<(String, f64)>, Vec<[f64; 2]>) = (vec![], vec![]);
            for x in rest {
                if let Some((k, v)) = x.strip_prefix("--").and_then(|r| r.split_once('=')) {
                    if !matches!(k, "speed" | "distance" | "interval") {
                        return Err(usage());
                    }
                    let v = float_arg(v, &format!("--{k}"))?;
                    opts.retain(|o| o.0 != k);
                    opts.push((k.into(), v));
                } else if x == "-" {
                    let mut s = String::new();
                    stdin.read_to_string(&mut s)?;
                    points.extend(s.lines().filter(|l| !l.trim().is_empty()).map(latlon).collect::<Result<Vec<_>>>()?);
                } else {
                    points.push(latlon(x)?);
                }
            }
            if points.len() < 2 {
                return Err(fail(2, format!("x86sim location {act}: at least two waypoints")));
            }
            location(dev, &Location::Route { points, opts })?
        }
        _ => return Err(usage()),
    }
    Ok(None)
}

/// simctl privacy's services
pub const PRIVACY_SERVICES: &[&str] =
    &["all", "location", "location-always", "calendar", "contacts", "contacts-limited", "photos", "photos-add", "media-library", "microphone", "motion", "reminders", "siri", "camera", "homekit", "alarmkit"];

/// `x86sim privacy grant|revoke|reset SERVICE [BUNDLEID]` (as simctl privacy), its arguments checked
pub fn privacy_cmd(dev: &Dev, a: &[String]) -> Result<()> {
    let ok = matches!(a.len(), 2 | 3) && matches!(a[0].as_str(), "grant" | "revoke" | "reset") && PRIVACY_SERVICES.contains(&a[1].as_str()) && (a[0] == "reset" || a.len() == 3);
    if !ok {
        return Err(fail(2, format!("usage: x86sim privacy grant|revoke|reset <service> [<bundle id>]\n  services: {}", PRIVACY_SERVICES.join(" "))));
    }
    privacy(dev, &a[0], &a[1], a.get(2).map(String::as_str))
}

/// grant / revoke / reset a service for an app (reset: every app without a bundle id)
pub fn privacy(dev: &Dev, action: &str, service: &str, bid: Option<&str>) -> Result<()> {
    let mut q = json!({"action": action, "service": service});
    if let Some(b) = bid {
        q["bundle"] = json!(b);
    }
    check(request(dev, "privacy", q, 60)?, "privacy").map(|_| ())
}

/// Images and videos into the Photos library: copied into the device's tmp, added there. Answers how many.
pub fn addmedia(dev: &Dev, files: &[String]) -> Result<i64> {
    let d = dev.data().join("tmp/x86sim-media");
    let _ = std::fs::create_dir_all(&d);
    let mut rel = vec![];
    for p in files {
        anyhow::ensure!(Path::new(p).is_file(), "x86sim addmedia: {p}: no such file");
        let n = format!("{}-{}", rand_hex(6), Path::new(p).file_name().unwrap_or_default().to_string_lossy());
        std::fs::copy(p, d.join(&n)).with_context(|| format!("x86sim addmedia: {p}"))?;
        rel.push(format!("tmp/x86sim-media/{n}"));
    }
    let r = check(request(dev, "addmedia", json!({"paths": rel}), 120)?, "addmedia")?;
    Ok(r["added"].as_f64().unwrap_or(0.0) as i64)
}

/// (Re)launches an app with its os_log to a file (log stream --app): the launch's answer
pub fn relaunch_with_oslog(dev: &Dev, bid: &str) -> Result<Value> {
    check(request_launch(dev, json!({"bundle": bid, "env": oslog_env(dev), "terminate": true}))?, "launch")
}

/// Follows the device's os_log until `stop()`. With `device`: the runtime's `log stream` for that query, as `simctl spawn
/// booted log stream` on a Mac (every process logs into logd and diagnosticd, as on Apple's simulator). Always: the files
/// libsimshim's formatter writes for apps launched with --oslog, whose os_log goes there and not to logd
/// (data/var/log/oslog.<prog>.<pid>.log: those written from now on, 2 s back; `proc`'s only when given; each line as
/// "<prog>.<pid>  <line>", lines without `matching` left out). Each line to `out`, the device `log`'s errors to `err`;
/// an error when the device's `log` could not start or ended by itself.
pub fn log_stream(
    dev: &Dev,
    proc_: Option<&str>,
    matching: Option<&str>,
    device: Option<&LogQuery>,
    out: &mut dyn FnMut(&str),
    err: &mut dyn FnMut(&str),
    stop: &dyn Fn() -> bool,
) -> Result<()> {
    if stop() {
        return Ok(());
    }
    let mut live = match device {
        Some(q) => {
            need_booted(dev)?;
            Some(InDevice::start(dev, &runtime_log(dev)?, &q.args(false), &Map::new(), true)?)
        }
        None => None,
    };
    // the device's output as it comes, passed on in whole lines
    let mut part: Vec<u8> = vec![];
    let d = dev.data().join("var/log");
    let t0 = std::time::SystemTime::now() - Duration::from_secs(2);
    let mut pos: std::collections::HashMap<PathBuf, u64> = Default::default();
    let want = format!("oslog.{}", proc_.map(|p| format!("{p}.")).unwrap_or_default());
    while !stop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let Some(tag) = n.strip_prefix("oslog.").and_then(|t| t.strip_suffix(".log")).filter(|_| n.starts_with(&want)) else { continue };
            let p = e.path();
            let Ok(m) = std::fs::metadata(&p) else { continue };
            let at = *pos.entry(p.clone()).or_insert(if m.modified().is_ok_and(|t| t >= t0) { 0 } else { m.len() });
            let Ok(mut f) = std::fs::File::open(&p) else { continue };
            let mut b = vec![];
            let _ = f.seek(SeekFrom::Start(at)).and_then(|_| f.read_to_end(&mut b));
            pos.insert(p, at + b.len() as u64);
            for l in String::from_utf8_lossy(&b).lines().filter(|l| matching.is_none_or(|m| l.contains(m))) {
                out(&format!("{tag}  {l}"));
            }
        }
        if let Some(p) = live.as_mut() {
            let ended = p.poll(&mut |b| part.extend_from_slice(b), err);
            whole_lines(&mut part, ended.is_some(), out);
            if let Some(st) = ended {
                anyhow::bail!("x86sim log stream: the device's log ended by itself (exit status {})", spawn_exit(Some(st)));
            }
        }
        sleep_unless(Duration::from_millis(250), stop);
    }
    if let Some(p) = live.as_mut() {
        p.interrupt(dev, Duration::from_secs(3), &mut |b| part.extend_from_slice(b), err);
        whole_lines(&mut part, true, out);
    }
    Ok(())
}

/// Passes the whole lines at the start of `part` to `out` (`all`: the rest too), without their newlines
fn whole_lines(part: &mut Vec<u8>, all: bool, out: &mut dyn FnMut(&str)) {
    while let Some(i) = part.iter().position(|&b| b == b'\n') {
        let l: Vec<u8> = part.drain(..=i).collect();
        out(&String::from_utf8_lossy(&l[..i]));
    }
    if all && !part.is_empty() {
        out(&String::from_utf8_lossy(part));
        part.clear();
    }
}

/// What `x86sim log stream|show` asks the runtime's `log` for (as `simctl spawn booted log stream|show` on a Mac)
#[derive(Debug, Clone, Default)]
pub struct LogQuery {
    /// a process name (`process ==`) or pid (`processID ==`)
    pub process: Option<String>,
    /// text the messages contain (`eventMessage CONTAINS`: the composed message, case as given)
    pub matching: Option<String>,
    /// the lowest message type shown: default, info or debug
    pub level: Option<String>,
    /// `log --style`: default, compact, json, ndjson or syslog
    pub style: Option<String>,
    /// show: how far back, as `log show --last` takes it (30s, 5m, 2h, 1d, boot); 10m when not given
    pub last: Option<String>,
}

impl LogQuery {
    /// The NSPredicate for `log --predicate`: the process and the text, both when both are given
    pub fn predicate(&self) -> Option<String> {
        let quoted = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        let mut p = vec![];
        if let Some(n) = self.process.as_deref().filter(|n| !n.is_empty()) {
            p.push(if n.bytes().all(|b| b.is_ascii_digit()) { format!("processID == {n}") } else { format!("process == {}", quoted(n)) });
        }
        if let Some(m) = self.matching.as_deref().filter(|m| !m.is_empty()) {
            p.push(format!("eventMessage CONTAINS {}", quoted(m)));
        }
        (!p.is_empty()).then(|| p.join(" AND "))
    }

    /// The runtime's `log stream` (`show`: `log show`) with this query's options
    pub fn args(&self, show: bool) -> Vec<String> {
        let mut a = vec![if show { "show" } else { "stream" }.to_string()];
        let level = self.level.as_deref().unwrap_or("default");
        if show {
            a.extend(["--last".into(), self.last.clone().unwrap_or_else(|| "10m".into())]);
            // log show takes the levels as switches
            if level != "default" {
                a.push("--info".into());
            }
            if level == "debug" {
                a.push("--debug".into());
            }
        } else if level != "default" {
            a.extend(["--level".into(), level.to_string()]);
        }
        if let Some(s) = &self.style {
            a.extend(["--style".into(), s.clone()]);
        }
        if let Some(p) = self.predicate() {
            a.extend(["--predicate".into(), p]);
        }
        a
    }
}

/// The runtime's `log` (its /usr/bin/log, as the device sees it)
fn runtime_log(dev: &Dev) -> Result<String> {
    let root = dev.sim_env("SIMULATOR_ROOT").unwrap_or_default();
    runtime_program(&root, "log").ok_or_else(|| fail(2, "x86sim log: the runtime has no /usr/bin/log"))
}

/// Runs the runtime's `log` in the device with `args` (LogQuery::args), as `simctl spawn booted log ...` on a Mac: Apple's
/// own reader of logd's store (show) and diagnosticd's live stream (stream) composes each message from its sender's
/// format string, with subsystem, category and privacy as the runtime has them. Its output to `out` as it comes, its
/// errors to `err`, until it ends or `stop()` (then SIGINT, as Ctrl-C). Its wait status; None when stopped.
pub fn device_log(dev: &Dev, args: &[String], out: &mut dyn FnMut(&[u8]), err: &mut dyn FnMut(&str), stop: &dyn Fn() -> bool) -> Result<Option<i32>> {
    need_booted(dev)?;
    let mut p = InDevice::start(dev, &runtime_log(dev)?, args, &Map::new(), true)?;
    loop {
        if let Some(st) = p.poll(out, err) {
            return Ok(Some(st));
        }
        if stop() {
            p.interrupt(dev, Duration::from_secs(3), out, err);
            return Ok(None);
        }
        sleep_unless(Duration::from_millis(200), stop);
    }
}

/// A program the device runs for us (host/openurl posix_spawns it; path: in the device, or relative to its data dir),
/// its stdout to a file in the data dir, its stderr to a file of its own (`own_err`) or with stdout, and its wait status
/// to "<stdout>.exit" once it ends. The files go with this.
pub struct InDevice {
    pub pid: i64,
    out: PathBuf,
    err: Option<PathBuf>,
    exit: PathBuf,
    pos: [u64; 2],
    errpart: Vec<u8>,
}

impl InDevice {
    pub fn start(dev: &Dev, path: &str, args: &[String], env: &Map<String, Value>, own_err: bool) -> Result<InDevice> {
        let o = format!("tmp/x86sim-spawn-{}", rand_hex(8));
        let (out, err) = (format!("{o}.out"), own_err.then(|| format!("{o}.err")));
        let mut q = json!({"path": path, "args": args, "env": env, "stdout": out});
        if let Some(e) = &err {
            q["stderr"] = json!(e);
        }
        let r = check(request(dev, "spawn", q, 60)?, "spawn")?;
        let data = dev.data();
        Ok(InDevice {
            pid: r["pid"].as_i64().unwrap_or(0),
            exit: data.join(format!("{out}.exit")),
            out: data.join(out),
            err: err.map(|e| data.join(e)),
            pos: [0, 0],
            errpart: vec![],
        })
    }

    /// Passes on what it wrote since the last call: stdout to `out`, stderr's whole lines to `err` but the translator's
    /// own ("arm64host: ...": a Mac's simulator prints nothing of the kind). Its wait status once it has ended and all
    /// it wrote has been passed on.
    pub fn poll(&mut self, out: &mut dyn FnMut(&[u8]), err: &mut dyn FnMut(&str)) -> Option<i32> {
        // looked at before reading: what it wrote before it ended is read below
        let ended = self.exit.exists();
        let b = read_on(&self.out, &mut self.pos[0]);
        if !b.is_empty() {
            out(&b);
        }
        if let Some(e) = &self.err {
            self.errpart.extend(read_on(e, &mut self.pos[1]));
        }
        if ended && !self.errpart.is_empty() && !self.errpart.ends_with(b"\n") {
            self.errpart.push(b'\n');
        }
        while let Some(i) = self.errpart.iter().position(|&b| b == b'\n') {
            let l: Vec<u8> = self.errpart.drain(..=i).collect();
            let l = String::from_utf8_lossy(&l[..i]);
            if !l.starts_with("arm64host: ") {
                err(&l);
            }
        }
        ended.then(|| std::fs::read_to_string(&self.exit).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0))
    }

    /// Ends it as Ctrl-C does (SIGINT), passing on what it still writes; SIGKILL when it is still there after `grace`.
    /// Its wait status, None when it had to be killed.
    pub fn interrupt(&mut self, dev: &Dev, grace: Duration, out: &mut dyn FnMut(&[u8]), err: &mut dyn FnMut(&str)) -> Option<i32> {
        let _ = request(dev, "kill", json!({"pid": self.pid, "signal": libc::SIGINT}), 10);
        let end = Instant::now() + grace;
        loop {
            if let Some(st) = self.poll(out, err) {
                return Some(st);
            }
            if Instant::now() > end {
                let _ = request(dev, "kill", json!({"pid": self.pid, "signal": libc::SIGKILL}), 10);
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for InDevice {
    fn drop(&mut self) {
        for p in [Some(&self.out), self.err.as_ref(), Some(&self.exit)].into_iter().flatten() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// What `p` has from `pos` on (nothing when it is not there yet); `pos` moves past it
fn read_on(p: &Path, pos: &mut u64) -> Vec<u8> {
    let mut b = vec![];
    if let Ok(mut f) = std::fs::File::open(p) {
        let _ = f.seek(SeekFrom::Start(*pos)).and_then(|_| f.read_to_end(&mut b));
        *pos += b.len() as u64;
    }
    b
}

/// Sleeps `d`, waking early when `stop()` turns true (checked every 50 ms)
pub fn sleep_unless(d: Duration, stop: &dyn Fn() -> bool) {
    let end = Instant::now() + d;
    while !stop() && Instant::now() < end {
        std::thread::sleep(end.saturating_duration_since(Instant::now()).min(Duration::from_millis(50)));
    }
}

/// The frame ring of this device: $SIMFB_RING_LINUX when set (cli/x86sim sets the named device's), else its sim.env
/// SIMFB_RING, else the main device's
pub fn device_ring(dev: &Dev) -> PathBuf {
    if let Some(r) = std::env::var_os("SIMFB_RING_LINUX").filter(|r| !r.is_empty()) {
        return PathBuf::from(r);
    }
    match dev.sim_env("SIMFB_RING") {
        Some(p) => PathBuf::from(p.trim().strip_prefix(DVIEW).filter(|r| r.starts_with('/')).unwrap_or(p.trim())),
        None => PathBuf::from("/dev/shm/x86sim-a64-simfb.ring"),
    }
}

/// The newest frame as an RGB PNG at `out` (simctl io screenshot)
pub fn screenshot(ring: &Path, out: &Path) -> Result<()> {
    let f = crate::ring::Ring::new(ring).latest().with_context(|| format!("x86sim io screenshot: no frames in {} (is the device booted?)", ring.display()))?;
    anyhow::ensure!(f.stride as usize >= f.w as usize * 4, "x86sim io screenshot: stride {} < width*4 {}", f.stride, f.w * 4);
    std::fs::write(out, f.png(0)?).with_context(|| format!("x86sim io screenshot: {}", out.display()))
}

/// io recordVideo's settings
#[derive(Debug, Clone)]
pub struct Record {
    pub codec: String,
    pub secs: Option<f64>,
    pub fps: u32,
}

impl Default for Record {
    fn default() -> Record {
        Record { codec: "h264".into(), secs: None, fps: 60 }
    }
}

/// An MP4 from the frame ring (simctl io recordVideo): constant frame rate, the newest frame repeated while nothing
/// changes; until `stop()` or `secs`. ffmpeg runs in a session of its own and finishes the file after its input
/// closes, whatever ends the recording. `say`: the progress lines. Answers the frames written. The caller ignores
/// SIGPIPE: an ffmpeg that gives up (an encoder that fails) closes its input, and the next frame must fail the write
/// rather than end the process before it can say the recording failed.
pub fn record(ring: &Path, out: &Path, o: &Record, stop: &dyn Fn() -> bool, say: &mut dyn FnMut(&str)) -> Result<u64> {
    let (sw, hw) = match o.codec.as_str() {
        "h264" => ("libx264", "h264_nvenc"),
        "hevc" => ("libx265", "hevc_nvenc"),
        c => anyhow::bail!("x86sim io recordVideo: codec {c:?}: h264 or hevc"),
    };
    let mut r = crate::ring::Ring::new(ring);
    let f = r.latest().context("x86sim io recordVideo: no frames (is the device booted?)")?;
    let (w, h, stride) = (f.w, f.h, f.stride);
    let ffmpeg = |args: &[&str]| std::process::Command::new("ffmpeg").args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
    let encoders = ffmpeg(&["-hide_banner", "-encoders"]).context("x86sim io recordVideo: ffmpeg")?;
    let (cw, ch) = (w - w % 2, h - h % 2);
    // a one-frame encode at the recording's size and pixel format: what the encoder must manage for this file
    let works = |enc: &str| {
        let size = format!("color=c=black:s={cw}x{ch}");
        let mut probe = std::process::Command::new("ffmpeg");
        probe.args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", &size, "-frames:v", "1", "-c:v", enc, "-pix_fmt", "yuv420p", "-f", "null", "-"]);
        crate::devlife::output_within(&mut probe, Duration::from_secs(10)).is_some_and(|o| o.status.success())
    };
    // X86SIM_RECORD_ENCODER (cli/lib/config.sh): ffmpeg's encoder, no probe
    let forced = crate::config::get("X86SIM_RECORD_ENCODER");
    let enc = forced.as_deref().unwrap_or_else(|| pick_encoder(&String::from_utf8_lossy(&encoders.stdout), hw, sw, &works));
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo", "-pix_fmt", "bgra", "-s", &format!("{}x{h}", stride / 4), "-r", &o.fps.to_string()])
        .args(["-i", "-", "-vf", &format!("crop={cw}:{ch}:0:0,setparams=color_primaries=bt709:color_trc=bt709:colorspace=smpte170m:range=tv"), "-c:v", enc, "-pix_fmt", "yuv420p", "-movflags", "+faststart"])
        .arg(out)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null());
    use std::os::unix::process::CommandExt;
    // its own session: a signal to our process group must not end ffmpeg before it wrote the moov atom
    // SAFETY: setsid is async-signal-safe
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut ff = cmd.spawn().context("x86sim io recordVideo: ffmpeg")?;
    say(&format!("x86sim: recording {} (Ctrl-C to stop)", out.display()));
    let mut stdin = ff.stdin.take();
    let (mut frame, mut seq, mut n) = (f.bgra, f.seq, 0u64);
    // ffmpeg closed its input (it gave up: an encoder that fails), as opposed to stop() before the first frame
    let mut refused = false;
    let period = Duration::from_secs_f64(1.0 / o.fps.max(1) as f64);
    let t0 = Instant::now();
    let mut next = t0;
    while !stop() && o.secs.is_none_or(|s| t0.elapsed().as_secs_f64() < s) {
        let s = r.seq();
        if s != 0 && s != seq {
            if let Some(g) = r.latest().filter(|g| g.stride == stride && g.h == h) {
                (frame, seq) = (g.bgra, g.seq);
            }
        }
        if stdin.as_mut().is_none_or(|i| i.write_all(&frame).is_err()) {
            refused = true;
            break;
        }
        n += 1;
        next += period;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            next = now;
        }
    }
    drop(stdin);
    let status = ff.wait().context("x86sim io recordVideo: ffmpeg")?;
    // a failed encode leaves an empty file: say so instead of "wrote" (#371)
    let size = std::fs::metadata(out).map(|m| m.len()).unwrap_or(0);
    anyhow::ensure!(n > 0 || refused, "x86sim io recordVideo: stopped before the first frame: nothing written to {}", out.display());
    anyhow::ensure!(
        status.success() && size > 0,
        "x86sim io recordVideo: ffmpeg ({enc}) wrote nothing to {} ({status}); X86SIM_RECORD_ENCODER={sw} takes the software encoder",
        out.display()
    );
    // record::stop reads the length from the last "(<n> frames, <s> s)" of this line (wrote_secs)
    say(&format!("x86sim: wrote {} with {enc} ({n} frames, {:.1} s)", out.display(), n as f64 / o.fps.max(1) as f64));
    Ok(n)
}

/// The encoder to record with: the hardware one when ffmpeg lists it and it `works` (encodes a frame), else the software
/// one. A listed encoder is not a usable one: distro ffmpeg builds list nvenc, qsv and vaapi encoders whether or not the
/// hardware is there, and h264_nvenc on a host without an NVIDIA GPU wrote a 0-byte MP4 (#371).
fn pick_encoder<'a>(listed: &str, hw: &'a str, sw: &'a str, works: &dyn Fn(&str) -> bool) -> &'a str {
    if listed.split_whitespace().any(|w| w == hw) && works(hw) { hw } else { sw }
}

/// simctl spawn's program in the simulator: a path in its root (a Darling /Volumes/SystemRoot path), or a name looked
/// up in its PATH; the device path, None when there is none
pub fn runtime_program(root: &str, prog: &str) -> Option<String> {
    let host = root.strip_prefix(DVIEW).filter(|r| r.starts_with('/'))?;
    let cands: Vec<String> = if prog.starts_with('/') { vec![prog.to_string()] } else { ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| format!("{d}/{prog}")).collect() };
    cands.into_iter().find(|c| !format!("{c}/").contains("/../") && Path::new(&format!("{host}{c}")).is_file()).map(|c| format!("{root}{c}"))
}

/// Runs a program in the device (InDevice), its stdout + stderr passed to `out` as they come. Its wait status; None
/// when it outlived `timeout` (a line on `err`; it is left running, as before).
pub fn run_in_device(dev: &Dev, path: &str, args: &[String], env: &Map<String, Value>, timeout: f64, out: &mut dyn FnMut(&[u8]), err: &mut dyn FnMut(&str)) -> Result<Option<i32>> {
    let mut p = InDevice::start(dev, path, args, env, false)?;
    let end = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
    loop {
        if let Some(st) = p.poll(out, err) {
            return Ok(Some(st));
        }
        if Instant::now() > end {
            err(&format!("x86sim spawn: still running after {} s (pid {})", timeout as i64, p.pid));
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The exit status a wait status gives (a signal: 128 + it); 1 for a program still running
pub fn spawn_exit(st: Option<i32>) -> i32 {
    match st {
        None => 1,
        Some(s) if s & 0x7f == 0 => (s >> 8) & 0xff,
        Some(s) => 128 + (s & 0x7f),
    }
}

/// simctl spawn: a program file here runs in place, through the phone's view of the host (`/Volumes/SystemRoot<path>`),
/// so the libraries next to it load as on a Mac (#445); otherwise `prog` is the runtime's (a path in its root, or a
/// name in its PATH, e.g. `spawn log stream`). An argument that is a host path (one here, not in the runtime) is
/// passed through that view too, as a Mac's simulator sees the Mac's files. Its wait status (run_in_device).
pub fn spawn(dev: &Dev, prog: &str, args: &[String], env: &Map<String, Value>, timeout: f64, out: &mut dyn FnMut(&[u8]), err: &mut dyn FnMut(&str)) -> Result<Option<i32>> {
    let root = dev.sim_env("SIMULATOR_ROOT").unwrap_or_default();
    let host = |a: &str| a.starts_with('/') && !a.starts_with(DVIEW) && Path::new(a).exists() && !Path::new(&format!("{}{a}", root.strip_prefix(DVIEW).unwrap_or(&root))).exists();
    let args: &[String] = &args.iter().map(|a| if host(a) { format!("{DVIEW}{a}") } else { a.clone() }).collect::<Vec<_>>();
    if !Path::new(prog).is_file() {
        let envf = dev.dir.join("sim.env");
        std::fs::metadata(&envf).with_context(|| format!("x86sim spawn: {}", envf.display()))?;
        let path = runtime_program(&root, prog).ok_or_else(|| fail(2, format!("x86sim spawn: no {prog} here or in the simulator")))?;
        return run_in_device(dev, &path, args, env, timeout, out, err);
    }
    let host = std::fs::canonicalize(prog).with_context(|| format!("x86sim spawn: {prog}"))?;
    run_in_device(dev, &format!("{DVIEW}{}", host.display()), args, env, timeout, out, err)
}

/// simctl's answer for a command that needs the device booted, when it is not: SimError 405, exit 149
pub fn need_booted(dev: &Dev) -> Result<()> {
    if crate::devlife::running(&crate::devlife::realpath(&dev.dir)) {
        return Ok(());
    }
    Err(sim_error("com.apple.CoreSimulator.SimError", 405, &["Unable to lookup in current state: Shutdown"], None))
}

/// A value as Foundation's -[NSDictionary description] prints it (simctl appinfo / listapps / monitor): old-style
/// plist, keys sorted, 4 spaces per level, a nested container's brace on its key's line after 4 spaces; strings
/// quoted unless only letters and digits.
pub fn nsdesc(v: &Value) -> String {
    nsdesc_at(v, 0)
}

fn nsdesc_at(v: &Value, level: usize) -> String {
    let (ind, inner) = ("    ".repeat(level), "    ".repeat(level + 1));
    let nested = |x: &Value| format!("{}{}", if x.is_object() || x.is_array() { inner.as_str() } else { "" }, nsdesc_at(x, level + 1));
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            format!("{{\n{}{ind}}}", keys.iter().map(|k| format!("{inner}{} = {};\n", nsdesc_str(k), nested(&m[*k]))).collect::<String>())
        }
        Value::Array(a) if a.is_empty() => format!("(\n{ind})"),
        Value::Array(a) => format!("(\n{}\n{ind})", a.iter().map(|e| format!("{inner}{}", nested(e))).collect::<Vec<_>>().join(",\n")),
        Value::Bool(b) => (*b as u8).to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => nsdesc_str("None"),
        Value::String(s) => nsdesc_str(s),
    }
}

fn nsdesc_str(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric()) {
        return s.to_string();
    }
    let body: String = s
        .chars()
        .map(|c| match c {
            '"' => "\\\"".into(),
            '\\' => "\\\\".into(),
            '\n' => "\\n".into(),
            '\t' => "\\t".into(),
            c if c.is_ascii() => c.to_string(),
            c => format!("\\U{:04x}", c as u32),
        })
        .collect();
    format!("\"{body}\"")
}

/// A directory as NSURL writes it: file:// + the percent-encoded path + "/"
pub fn file_url(path: &str) -> String {
    const SAFE: &[u8] = b"/-._~!$&'()*+,;=:@";
    let enc: String = path.trim_end_matches('/').bytes().map(|b| if b.is_ascii_alphanumeric() || SAFE.contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("file://{enc}/")
}

/// The app's English InfoPlist strings (InfoPlist~<device>.strings first, as the bundle loader picks them)
pub fn bundle_strings(app: &Path, suffix: &str) -> plist::Dictionary {
    let names = [format!("InfoPlist~{suffix}.strings"), "InfoPlist.strings".to_string()];
    ["en.lproj", "English.lproj", "Base.lproj"].iter().flat_map(|lp| names.iter().map(move |n| app.join(lp).join(n))).find_map(|p| crate::mksimdevice::read_dict(&p)).unwrap_or_default()
}

/// simctl appinfo's dictionary for an app, from host/openurl's LSApplicationProxy answer and the bundle's files
/// (CFBundleName, SBAppTags, App Clip). Paths are this computer's, as get_app_container prints them.
pub fn appinfo_dict(dev: &Dev, info: &Value) -> Value {
    let path = linux_path(info["Path"].as_str().unwrap_or(""));
    let plist = crate::mksimdevice::read_dict(&Path::new(&path).join("Info.plist")).unwrap_or_default();
    let suffix = dev.sim_env("SIMULATOR_LEGACY_ASSET_SUFFIX").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "iphone".into());
    let loc = bundle_strings(Path::new(&path), &suffix);
    let s = |d: &plist::Dictionary, k: &str| d.get(k).and_then(|v| v.as_string()).filter(|v| !v.is_empty()).map(String::from);
    let kind = info["ApplicationType"].as_str().unwrap_or("");
    let bid = info["CFBundleIdentifier"].as_str().unwrap_or("");
    let tags: Vec<&str> = plist.get("SBAppTags").and_then(|t| t.as_array()).into_iter().flatten().filter_map(|t| t.as_string()).collect();
    let name = s(&loc, "CFBundleName").or_else(|| s(&plist, "CFBundleName")).map(Value::from).or_else(|| info.get("CFBundleExecutable").cloned());
    let groups: Map<String, Value> = info["GroupContainers"].as_object().into_iter().flatten().map(|(g, p)| (g.clone(), json!(file_url(&linux_path(p.as_str().unwrap_or("")))))).collect();
    let user = kind == "User";
    let mut d = json!({
        "ApplicationType": kind, "Bundle": file_url(&path), "CFBundleIdentifier": bid, "GroupContainers": groups, "Path": path, "SBAppTags": tags,
        // Apple's values: an app installed by a developer (every User app in a simulator) is removable
        "IsAppClip": plist.get("NSAppClip").is_some_and(|v| v.as_dictionary().is_some()) as i64,
        "IsDeveloperApp": user as i64, "IsFirstParty": bid.starts_with("com.apple.") as i64, "IsHidden": tags.contains(&"hidden") as i64, "IsRemovable": user as i64,
    });
    for k in ["CFBundleDisplayName", "CFBundleExecutable", "CFBundleShortVersionString", "CFBundleVersion"] {
        if let Some(v) = info.get(k).filter(|v| !v.is_null()) {
            d[k] = v.clone();
        }
    }
    if let Some(n) = name.filter(|n| !n.is_null()) {
        d["CFBundleName"] = n;
    }
    if user {
        d["BundleContainer"] = json!(file_url(&Path::new(&path).parent().unwrap_or(Path::new("/")).to_string_lossy()));
    }
    if let Some(dc) = info["DataContainer"].as_str().filter(|s| !s.is_empty()) {
        d["DataContainer"] = json!(file_url(&linux_path(dc)));
    }
    d
}

/// simctl appinfo <device> <bundle id>: the installed app's information, as Foundation prints a dictionary
pub fn appinfo(dev: &Dev, bid: &str) -> Result<String> {
    need_booted(dev)?;
    let r = request(dev, "container", json!({"bundle": bid}), 60)?;
    if !ok(&r) {
        let first = format!("Simulator device failed to lookup application properties for {bid}.");
        let why = "No application record found for that bundle identifier";
        return Err(sim_error("NSPOSIXErrorDomain", 3, &[&first, why], Some(("NSPOSIXErrorDomain", 3, &["Application not found", why]))));
    }
    Ok(nsdesc(&appinfo_dict(dev, &r["app"])))
}

/// simctl install_app_data <device> <path.xcappdata>: the app's data container replaced by the package's AppData/ (the
/// app named by AppDataInfo.plist's CFBundleIdentifier, terminated first when it runs), with Apple's checks and
/// messages. (On Apple's iOS 27.2 simulator the replacement itself fails: containermanagerd error 55.)
pub fn install_app_data(dev: &Dev, pkg: &str) -> Result<()> {
    need_booted(dev)?;
    let pkg = std::path::absolute(pkg).unwrap_or_else(|_| PathBuf::from(pkg));
    let (infop, appdata) = (pkg.join("AppDataInfo.plist"), pkg.join("AppData"));
    let bad = |why: &str, hint: &str, under: &str| {
        let lines = ["Simulator device failed to install application data container.", why, hint];
        sim_error("NSPOSIXErrorDomain", 22, &lines, Some(("NSPOSIXErrorDomain", 22, &[under, why])))
    };
    if !(infop.is_file() && appdata.is_dir()) {
        let why = format!(
            "The data package was not valid. (AppDataInfo.plist exists = {}, AppData exists = {}, AppData is directory = {})",
            infop.exists() as i32,
            appdata.exists() as i32,
            appdata.is_dir() as i32
        );
        return Err(bad(&why, "Provide a path to a valid app data package.", "Failed to install the requested app data package"));
    }
    let bid = crate::mksimdevice::read_dict(&infop).and_then(|p| p.get("CFBundleIdentifier")?.as_string().map(String::from)).unwrap_or_default();
    let r = if bid.is_empty() { json!({}) } else { request(dev, "container", json!({"bundle": bid}), 60)? };
    if !ok(&r) {
        let why = "The app data package corresponds to an app that isn't currently installed.";
        return Err(bad(why, "Provide install the app first, then try again.", "Failed to install the requested application data container"));
    }
    let Some(dc) = r["app"]["DataContainer"].as_str().filter(|s| !s.is_empty()) else {
        return Err(sim_error(
            "com.apple.containermanager",
            55,
            &["Simulator device failed to install application data container.", "Could not get the existing data container location for the app."],
            None,
        ));
    };
    let dc = PathBuf::from(linux_path(dc));
    if pidof(dev, &bid, 0.0)?.is_some() {
        let _ = request(dev, "terminate", json!({"bundle": bid}), 60);
        let end = Instant::now() + Duration::from_secs(10);
        while pidof(dev, &bid, 0.0)?.is_some() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    let io = |e: std::io::Error| anyhow::anyhow!("x86sim install_app_data: {e}");
    // containermanagerd's record of the container stays
    for e in std::fs::read_dir(&dc).map_err(io)?.flatten().filter(|e| e.file_name() != ".com.apple.mobile_container_manager.metadata.plist") {
        let p = e.path();
        if p.is_dir() && !p.is_symlink() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) }.map_err(io)?;
    }
    for e in std::fs::read_dir(&appdata).map_err(io)?.flatten() {
        copy_tree(&e.path(), &dc.join(e.file_name())).map_err(io)?;
    }
    // the layout containermanagerd gives every app container, where the package leaves a folder out
    for sub in ["Documents", "Library", "Library/Caches", "Library/Preferences", "SystemData", "tmp"] {
        std::fs::create_dir_all(dc.join(sub)).map_err(io)?;
    }
    // cfprefsd keeps the preferences it read: the app's next start must read the package's
    if std::fs::read_dir(dc.join("Library/Preferences")).map_err(io)?.next().is_some() {
        restart_cfprefsd(dev);
    }
    Ok(())
}

/// A file, symlink (as a link) or directory copied with its mode and times
fn copy_tree(s: &Path, t: &Path) -> std::io::Result<()> {
    let m = std::fs::symlink_metadata(s)?;
    if m.file_type().is_symlink() {
        return std::os::unix::fs::symlink(std::fs::read_link(s)?, t);
    }
    if m.is_dir() {
        std::fs::create_dir(t)?;
        for e in std::fs::read_dir(s)? {
            let e = e?;
            copy_tree(&e.path(), &t.join(e.file_name()))?;
        }
    } else {
        std::fs::copy(s, t)?;
    }
    std::fs::set_permissions(t, m.permissions())?;
    std::fs::File::open(t)?.set_times(std::fs::FileTimes::new().set_accessed(m.accessed()?).set_modified(m.modified()?))
}

/// Ends the device's cfprefsd processes (TERM, by pid; launchd starts them on demand, clients reconnect)
fn restart_cfprefsd(dev: &Dev) {
    let mark = format!("{DVIEW}{}/data", crate::devlife::realpath(&dev.dir).display());
    for p in Proc::all().map(|p| p.0) {
        let comm = std::fs::read_to_string(format!("/proc/{p}/comm")).unwrap_or_default();
        let cl = std::fs::read(format!("/proc/{p}/cmdline")).unwrap_or_default();
        let env = std::fs::read(format!("/proc/{p}/environ")).unwrap_or_default();
        if matches!(comm.trim(), "cfprefsd" | "mldr") && cl.split(|c| *c == 0).next().is_some_and(|a| a.ends_with(b"/cfprefsd")) && env.windows(mark.len()).any(|w| w == mark.as_bytes()) {
            // SAFETY: plain libc call, by pid
            unsafe { libc::kill(p as i32, libc::SIGTERM) };
        }
    }
}

/// simctl icloud_sync <device>: a device nobody signed into iCloud answers BRCloudDocsErrorDomain 153, as Apple's
pub fn icloud_sync(dev: &Dev) -> Result<()> {
    need_booted(dev)?;
    let under: &[&str] = &["The operation couldn\u{2019}t be completed. (BRCloudDocsErrorDomain error 153.)"];
    Err(sim_error("BRCloudDocsErrorDomain", 153, &["Simulator device failed to trigger iCloud sync."], Some(("BRCloudDocsErrorDomain", 153, under))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_checks_guest_and_host_identity_and_falls_back_when_the_scope_misses() {
        let pid = std::process::id();
        let p = AppProcess::new(pid).unwrap();
        assert!(p.alive());
        assert!(!AppProcess { host: ProcId { start: p.host.start + 1, ..p.host }, ..p }.alive());
        let ns = std::fs::read_link("/proc/self/ns/pid").unwrap();
        let guest = Guest { ns, scope: Some("/dev/null".into()) };
        assert_eq!(guest.find(|d| (d == pid).then_some(d)), Some(pid));
        let wrong = Guest { ns: "other guest".into(), scope: None };
        assert!(wrong.find(|d| (d == pid).then_some(d)).is_none());
        let watch = AppWatch::default();
        watch.0.set(Some(p));
        assert!(watch.running(&Dev::new("/no-device"), "example").unwrap());
    }

    use crate::exit::code;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("simctl-test-{tag}-{}-{}", std::process::id(), rand_hex(6)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn record_takes_a_listed_hardware_encoder_only_when_it_encodes() {
        let listed = " V....D h264_nvenc           NVIDIA NVENC H.264 encoder (codec h264)\n V....D libx264              libx264 H.264 / AVC";
        // #371: listed by a distro ffmpeg on a host without the GPU, and failing a test encode: the software encoder
        assert_eq!(pick_encoder(listed, "h264_nvenc", "libx264", &|_| false), "libx264");
        assert_eq!(pick_encoder(listed, "h264_nvenc", "libx264", &|e| e == "h264_nvenc"), "h264_nvenc");
        // not listed: never probed
        assert_eq!(pick_encoder(" V....D libx264  libx264", "h264_nvenc", "libx264", &|_| panic!("probed an unlisted encoder")), "libx264");
        // a name that only contains it (h264_nvenc_x) is not it
        assert_eq!(pick_encoder(" V....D h264_nvenc_x  x", "h264_nvenc", "libx264", &|_| true), "libx264");
    }

    #[test]
    fn open_url_falls_back_for_an_older_helper() {
        assert!(older_helper(&json!({"ok": false, "error": "unknown cmd openurl"})));
        assert!(!older_helper(&json!({"ok": false, "error": "no CoreSimulatorBridge (look up: 1102)"})));
        assert!(!older_helper(&json!({"ok": true})));
        // a device whose host/openurl is from before the "openurl" request (booted before an update): it answers
        // "unknown cmd openurl", and the URL then goes as the plain line it took
        let d = tmp("openurl-old");
        std::fs::create_dir_all(d.join("data/tmp")).unwrap();
        std::fs::create_dir_all(d.join("data/var/log")).unwrap();
        let data = d.join("data");
        let helper = {
            let data = data.clone();
            std::thread::spawn(move || {
                let (q, log) = (crate::openurl::queue(&data), crate::openurl::log(&data));
                let mut lines = vec![];
                for _ in 0..500 {
                    if let Ok(t) = std::fs::read_to_string(&q) {
                        let _ = std::fs::remove_file(&q);
                        for l in t.lines() {
                            if let Some(rest) = l.strip_prefix("req ") {
                                let rid = rest.split(' ').next().unwrap();
                                std::fs::write(&log, format!("result {rid} {{\"ok\":false,\"error\":\"unknown cmd openurl\"}}\n")).unwrap();
                            } else {
                                lines.push(l.to_string());
                            }
                        }
                        if !lines.is_empty() {
                            return lines;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                lines
            })
        };
        open_url(&Dev::new(&d), "https://example.com/x").unwrap();
        assert_eq!(helper.join().unwrap(), vec!["https://example.com/x".to_string()]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn dyld_env_joins_the_device_insert_list() {
        let dev = "/s/libsimshim.dylib:/s/libsimaudio.dylib";
        let mut env = Map::new();
        env.insert("DYLD_INSERT_LIBRARIES".into(), json!("/u/my.dylib:/s/libsimshim.dylib::/u/two.dylib"));
        env.insert("DYLD_LIBRARY_PATH".into(), json!("/u/lib"));
        env.insert("FOO".into(), json!("bar"));
        dyld_env(&mut env, dev);
        let all = "/s/libsimshim.dylib:/s/libsimaudio.dylib:/u/my.dylib:/u/two.dylib";
        assert_eq!(env["DYLD_INSERT_LIBRARIES"], all);
        assert_eq!(env["X86SIM_A64_GENV_DYLD_INSERT_LIBRARIES"], all);
        assert_eq!(env["X86SIM_A64_GENV_DYLD_LIBRARY_PATH"], "/u/lib");
        assert_eq!((env["FOO"].as_str(), env.get("X86SIM_A64_GENV_FOO")), (Some("bar"), None));
        // no DYLD_* of the app's: nothing added (the device's list stays launchd_sim's)
        let mut env = Map::new();
        env.insert("FOO".into(), json!("bar"));
        dyld_env(&mut env, dev);
        assert_eq!(env.len(), 1);
    }

    #[test]
    fn nsdesc_websheet() {
        let d = json!({"ApplicationType": "System", "Bundle": "file:///r/iOS%2027.2.simruntime/RuntimeRoot/Applications/WebSheet.app/",
             "CFBundleDisplayName": "WebSheet", "CFBundleExecutable": "WebSheet", "CFBundleIdentifier": "com.apple.WebSheet",
             "CFBundleName": "WebSheet", "CFBundleShortVersionString": "1.0", "CFBundleVersion": "1.0", "GroupContainers": {},
             "IsAppClip": 0, "IsDeveloperApp": 0, "IsFirstParty": 1, "IsHidden": 1, "IsRemovable": 0,
             "Path": "/r/iOS 27.2.simruntime/RuntimeRoot/Applications/WebSheet.app", "SBAppTags": ["hidden"]});
        let want = "{\n    ApplicationType = System;\n    Bundle = \"file:///r/iOS%2027.2.simruntime/RuntimeRoot/Applications/WebSheet.app/\";\n    CFBundleDisplayName = WebSheet;\n    CFBundleExecutable = WebSheet;\n    CFBundleIdentifier = \"com.apple.WebSheet\";\n    CFBundleName = WebSheet;\n    CFBundleShortVersionString = \"1.0\";\n    CFBundleVersion = \"1.0\";\n    GroupContainers =     {\n    };\n    IsAppClip = 0;\n    IsDeveloperApp = 0;\n    IsFirstParty = 1;\n    IsHidden = 1;\n    IsRemovable = 0;\n    Path = \"/r/iOS 27.2.simruntime/RuntimeRoot/Applications/WebSheet.app\";\n    SBAppTags =     (\n        hidden\n    );\n}";
        assert_eq!(nsdesc(&d), want);
        // Apple's monitor lines: quoted keys with '_', numbers bare; an array of dictionaries
        assert_eq!(nsdesc(&json!({"new_state": 2, "notification": "device_state"})), "{\n    \"new_state\" = 2;\n    notification = \"device_state\";\n}");
        assert_eq!(nsdesc(&json!([{"a": 1}])), "(\n        {\n        a = 1;\n    }\n)");
        assert_eq!(nsdesc(&json!("café \"x\"")), "\"caf\\U00e9 \\\"x\\\"\"");
        assert_eq!(nsdesc(&json!([])), "(\n)");
        assert_eq!(nsdesc(&json!(true)), "1");
        assert_eq!(file_url("/a/iOS 27.2.simruntime/X.app"), "file:///a/iOS%2027.2.simruntime/X.app/");
        assert_eq!(file_url("/caf\u{e9}"), "file:///caf%C3%A9/");
    }

    #[test]
    fn errors() {
        let e = sim_error("com.apple.CoreSimulator.SimError", 405, &["Unable to lookup in current state: Shutdown"], None);
        assert_eq!(code(&e), 149);
        assert_eq!(e.to_string(), "An error was encountered processing the command (domain=com.apple.CoreSimulator.SimError, code=405):\nUnable to lookup in current state: Shutdown");
        let r = json!({"ok": false, "nserror": {"error_domain": "FBSOpenApplicationServiceErrorDomain", "error_code": 4, "description": "The request to open \"x\" failed.",
            "userInfo": {"NSLocalizedFailureReason": "why"}}});
        assert_eq!(shell_crashed(&r), None);
        let e = check_bridge(r, "launch", Some("x")).unwrap_err();
        assert_eq!(code(&e), 4);
        assert_eq!(e.to_string(), "An error was encountered processing the command (domain=FBSOpenApplicationServiceErrorDomain, code=4):\nSimulator device failed to launch x.\nwhy\nUnderlying error (domain=FBSOpenApplicationServiceErrorDomain, code=4):\n\tThe request to open \"x\" failed.\n\twhy");
        // FrontBoard's error 5, as the Bridge answers it and wrapped under another error
        let crashed = json!({"error_domain": "FBSOpenApplicationServiceErrorDomain", "error_code": 5, "description": "The system shell (SpringBoard:30672) probably crashed.",
            "userInfo": {"BSErrorCodeDescription": "InvalidResponse"}});
        assert_eq!(shell_crashed(&json!({"ok": false, "nserror": crashed})), Some(Some(30672)));
        let wrapped = json!({"ok": false, "nserror": {"error_domain": "NSPOSIXErrorDomain", "error_code": "3", "description": "x", "userInfo": {"NSUnderlyingError": crashed}}});
        assert_eq!(shell_crashed(&wrapped), Some(Some(30672)));
        assert_eq!(shell_crashed(&json!({"ok": false, "nserror": {"error_domain": "FBSOpenApplicationServiceErrorDomain", "error_code": "5", "description": "gone"}})), Some(None));
        assert_eq!(shell_crashed(&json!({"ok": true, "nserror": crashed})), None);
        assert_eq!(check(json!({"ok": false, "error": "nope"}), "privacy").unwrap_err().to_string(), "x86sim privacy: nope");
        assert_eq!(latlon(" 37.33, -122.03").unwrap(), [37.33, -122.03]);
        assert_eq!(code(&latlon("1,2,3").unwrap_err()), 2);
        assert_eq!((spawn_exit(Some(3 << 8)), spawn_exit(Some(6)), spawn_exit(None)), (3, 134, 1));
    }

    // spawn's program in the simulator: a name in the runtime's PATH, a path in its root; nothing for a missing one,
    // a ".." path or a root outside Darling's view
    #[test]
    fn spawn_runtime_program() {
        let r = tmp("spawnrt");
        for p in ["usr/bin/log", "bin/launchctl", "usr/libexec/testmanagerd"] {
            std::fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
            std::fs::write(r.join(p), "").unwrap();
        }
        let rs = r.to_string_lossy().into_owned();
        let root = format!("{DVIEW}{rs}");
        assert_eq!(runtime_program(&root, "log"), Some(format!("{root}/usr/bin/log")));
        assert_eq!(runtime_program(&root, "launchctl"), Some(format!("{root}/bin/launchctl")));
        assert_eq!(runtime_program(&root, "/usr/libexec/testmanagerd"), Some(format!("{root}/usr/libexec/testmanagerd")));
        assert_eq!(runtime_program(&root, "testmanagerd"), None);
        assert_eq!(runtime_program(&root, "/usr/bin/../libexec/testmanagerd"), None);
        assert_eq!(runtime_program(&rs, "log"), None);
        std::fs::remove_dir_all(r).unwrap();
    }

    // x86sim log stream|show: the runtime's `log` and its options, the predicate's strings quoted for NSPredicate
    #[test]
    fn log_query_args() {
        let q = LogQuery { process: Some("mobiletimerd".into()), matching: Some(r#"say "hi" \ there"#.into()), ..Default::default() };
        assert_eq!(q.predicate().as_deref(), Some(r#"process == "mobiletimerd" AND eventMessage CONTAINS "say \"hi\" \\ there""#));
        assert_eq!(q.args(false), ["stream", "--predicate", q.predicate().unwrap().as_str()]);
        // a pid, and nothing asked: no predicate
        assert_eq!(LogQuery { process: Some("412".into()), ..Default::default() }.predicate().as_deref(), Some("processID == 412"));
        assert_eq!(LogQuery::default().predicate(), None);
        assert_eq!(LogQuery::default().args(true), ["show", "--last", "10m"]);
        // levels: stream's --level, show's switches; the style as given
        let q = LogQuery { level: Some("debug".into()), style: Some("compact".into()), last: Some("boot".into()), ..Default::default() };
        assert_eq!(q.args(false), ["stream", "--level", "debug", "--style", "compact"]);
        assert_eq!(q.args(true), ["show", "--last", "boot", "--info", "--debug", "--style", "compact"]);
        let q = LogQuery { level: Some("info".into()), ..Default::default() };
        assert_eq!(q.args(true), ["show", "--last", "10m", "--info"]);
    }

    // a program the device runs: its stdout as it comes, stderr in whole lines without the translator's, the wait
    // status once the exit file is there (and only after what it wrote before it), its files gone with it
    #[test]
    fn in_device_output() {
        let d = tmp("indevice");
        let (out, err, exit) = (d.join("p.out"), d.join("p.err"), d.join("p.out.exit"));
        let mut p = InDevice { pid: 7, out: out.clone(), err: Some(err.clone()), exit: exit.clone(), pos: [0, 0], errpart: vec![] };
        let (mut o, mut e) = (Vec::<u8>::new(), Vec::<String>::new());
        assert_eq!(p.poll(&mut |b| o.extend_from_slice(b), &mut |l| e.push(l.into())), None);
        std::fs::write(&out, "line 1\nhalf").unwrap();
        std::fs::write(&err, "arm64host: jitcache: loaded\nlog: bad predicate\npart").unwrap();
        assert_eq!(p.poll(&mut |b| o.extend_from_slice(b), &mut |l| e.push(l.into())), None);
        assert_eq!((o.as_slice(), e.as_slice()), (b"line 1\nhalf".as_slice(), ["log: bad predicate".to_string()].as_slice()));
        std::fs::write(&out, "line 1\nhalf line\n").unwrap();
        std::fs::write(&exit, "256\n").unwrap();
        assert_eq!(p.poll(&mut |b| o.extend_from_slice(b), &mut |l| e.push(l.into())), Some(256));
        assert_eq!((o.as_slice(), e.last().map(String::as_str)), (b"line 1\nhalf line\n".as_slice(), Some("part")));
        assert_eq!(spawn_exit(Some(256)), 1);
        drop(p);
        assert!(!out.exists() && !err.exists() && !exit.exists());
        let mut got = vec![];
        let mut part = b"a\nb\nc".to_vec();
        whole_lines(&mut part, false, &mut |l| got.push(l.to_string()));
        assert_eq!((got.as_slice(), part.as_slice()), (["a".to_string(), "b".to_string()].as_slice(), b"c".as_slice()));
        whole_lines(&mut part, true, &mut |l| got.push(l.to_string()));
        assert_eq!((got.len(), part.is_empty()), (3, true));
        std::fs::remove_dir_all(d).unwrap();
    }

    // appinfo_dict: Apple's keys from host/openurl's answer + the bundle's files (CFBundleName from an XML
    // InfoPlist~iphone.strings, a binary Info.plist's SBAppTags and NSAppClip, a User app's BundleContainer)
    #[test]
    fn appinfo_from_bundle() {
        let d = tmp("appinfo");
        std::fs::write(d.join("sim.env"), "SIMULATOR_LEGACY_ASSET_SUFFIX=iphone\n").unwrap();
        let app = d.join("data/Containers/Bundle/Application/AAAA/Demo.app");
        std::fs::create_dir_all(app.join("en.lproj")).unwrap();
        let mut info = plist::Dictionary::new();
        info.insert("CFBundleName".into(), "Plain".into());
        info.insert("SBAppTags".into(), plist::Value::Array(vec!["hidden".into()]));
        info.insert("NSAppClip".into(), plist::Value::Dictionary(plist::Dictionary::new()));
        plist::Value::Dictionary(info).to_file_binary(app.join("Info.plist")).unwrap();
        std::fs::write(app.join("en.lproj/InfoPlist~iphone.strings"), "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleName</key><string>Demo Local</string></dict></plist>").unwrap();
        let dc = d.join("data/Containers/Data/Application/BBBB");
        let (a, c) = (app.to_string_lossy().into_owned(), dc.to_string_lossy().into_owned());
        let info = json!({"ApplicationType": "User", "CFBundleIdentifier": "com.example.demo", "CFBundleDisplayName": "Demo",
            "CFBundleExecutable": "Demo", "CFBundleVersion": "1", "Path": format!("{DVIEW}{a}"),
            "DataContainer": format!("{DVIEW}{c}"), "GroupContainers": {"group.example": "/Volumes/SystemRoot/g x"}});
        let r = appinfo_dict(&Dev::new(&d), &info);
        assert_eq!(r["CFBundleName"], "Demo Local");
        assert_eq!([&r["IsHidden"], &r["IsAppClip"], &r["IsDeveloperApp"], &r["IsFirstParty"], &r["IsRemovable"]], [&json!(1), &json!(1), &json!(1), &json!(0), &json!(1)]);
        assert_eq!((r["Path"].as_str(), r["Bundle"].clone()), (Some(a.as_str()), json!(format!("file://{a}/"))));
        assert_eq!(r["BundleContainer"], format!("file://{}/", app.parent().unwrap().display()));
        assert_eq!(r["DataContainer"], format!("file://{c}/"));
        assert_eq!(r["GroupContainers"], json!({"group.example": "file:///g%20x/"}));
        assert!(r.get("CFBundleShortVersionString").is_none());
        std::fs::remove_dir_all(d).unwrap();
    }
}

#[cfg(test)]
mod watchkit_tests {
    #[test]
    fn watchkit_extension_executables() {
        let app = std::env::temp_dir().join(format!("x86sim-wk-{}/W.app", std::process::id()));
        for (name, point) in [("W Extension", "com.apple.watchkit"), ("Widget", "com.apple.widgetkit-extension")] {
            let x = app.join(format!("PlugIns/{name}.appex"));
            std::fs::create_dir_all(&x).unwrap();
            let mut ext = plist::Dictionary::new();
            ext.insert("NSExtensionPointIdentifier".into(), point.into());
            let mut d = plist::Dictionary::new();
            d.insert("CFBundleExecutable".into(), name.into());
            d.insert("NSExtension".into(), plist::Value::Dictionary(ext));
            plist::Value::Dictionary(d).to_file_xml(x.join("Info.plist")).unwrap();
        }
        assert_eq!(super::watchkit_extension_exes(&app), ["/W Extension.appex/W Extension"]);
        std::fs::remove_dir_all(app.parent().unwrap()).unwrap();
    }
}
