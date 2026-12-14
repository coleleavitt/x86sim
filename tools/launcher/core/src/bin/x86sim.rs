//! x86sim: x86Sim's one program (cli/x86sim links here; `x86sim help`). Its device commands pick the device (--phone,
//! a leading device name, $X86SIM_DEVICE, else the configured one), take cli/lib/config.sh's settings into the
//! environment, and run in this process: the ctl tools, the agent commands (ax), pool, dev, account, devapp, the test
//! engine (core xctest/), the hub (serve). `x86sim ctl|aot|mcp` are the tools that were programs of their own; they
//! run as those did. make and repos.sh are exec'd.
#![recursion_limit = "512"]
#[path = "ax_parts/mod.rs"]
mod ax;
#[path = "ctl_parts/mod.rs"]
mod ctl;
#[path = "mcp_parts/mod.rs"]
mod mcp;
mod x86sim_parts;

use anyhow::{bail, Context, Result};
use clap::Parser;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};
use x86sim_core::{aot, config, devlife, exit, instance};
use x86sim_parts::{account, aot as aot_cmd, dev, devapp, pool, serve, update};

const HELP: &str = include_str!("x86sim_parts/help.txt");

/// x86sim [--phone NAME] COMMAND [ARGS]
#[derive(Parser)]
#[command(name = "x86sim", disable_help_flag = true, disable_version_flag = true, args_override_self = true)]
struct Cli {
    /// the device every command acts on: its name, folder, path or UDID
    #[arg(short, long, value_name = "NAME")]
    phone: Option<String>,
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

// simctl-style commands (x86sim ctl simctl) and the device settings (x86sim ctl devctl): a leading <device>
const SIMCTL: &[&str] = &["install", "uninstall", "launch", "terminate", "get_app_container", "listapps", "push", "location", "privacy", "addmedia", "log", "io", "pidof", "spawn"];
const SETTINGS: &[&str] = &["ui", "status_bar", "statusbar", "pbcopy", "pbpaste", "pbsync", "keychain", "locale", "timezone", "fidelity", "erase", "clone"];
// input through the SimulatorHID stand-in, in device pixels (x86sim ctl simtouch)
const SIMTOUCH: &[&str] = &["pinch", "pan2", "home", "lock", "crown", "openurl", "app", "dismiss", "raw", "button", "shake", "rotate", "orientation", "biometric", "gamepad", "memwarn", "pointer", "gesture", "appswitcher", "standby", "trackpad"];
// the agent commands, in points (ax)
const AX: &[&str] = &["snapshot", "snap", "find", "long-press", "scroll", "scroll-to", "wait-for", "press", "fill", "drag", "set-value", "expect", "app-state", "ps", "type", "keyboard", "gpu", "translator", "capture", "compare", "documents", "docs", "net", "record", "motion", "bgtask"];
/// Whether an `AppRun` fallback leading argument opens in the hub (`x86sim open [PAGE|DEVICE]`): a hub page, or the
/// name of a device that exists. Everything else (commands, flags, typos) goes to the `x86sim` CLI, which reports an
/// unknown command itself, so no list of commands is kept here.
fn opens_in_hub(arg: &str) -> bool {
    !arg.starts_with('-') && (serve::PAGES.contains(&arg) || x86sim_core::instance::find(arg).is_some())
}

/// Resolves an `AppRun` fallback invocation (`_apprun ...`): hub pages, device names and no argument rewrite to
/// `x86sim open ...` (`Err`); anything else strips `_apprun` and runs as a CLI command (`Ok`).
fn resolve_apprun(mut raw: Vec<std::ffi::OsString>) -> std::result::Result<Vec<std::ffi::OsString>, Vec<String>> {
    let rest = raw.split_off(2);
    if rest.first().is_some_and(|a| !opens_in_hub(&a.to_string_lossy())) {
        raw.truncate(1);
        raw.extend(rest);
        Ok(raw)
    } else {
        let mut open_args = vec!["open".to_string()];
        open_args.extend(rest.into_iter().map(|s| s.to_string_lossy().into_owned()));
        Err(open_args)
    }
}

fn main() -> ExitCode {
    // what this starts (a phone, a pool worker, a hub) must not hold this call's AppImage mount (#296)
    x86sim_core::setup::release_appimage_fds();
    if let Ok(e) = std::env::current_exe() {
        aot::set_bin(e);
    }
    let raw: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let raw = if raw.get(1).is_some_and(|a| a == "_apprun") {
        match resolve_apprun(raw) {
            Ok(cli) => cli,
            Err(open_args) => {
                // SAFETY: before any thread; `| head` ends quietly
                unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
                config::apply();
                x86sim_core::log::init("x86sim");
                serve::main(open_args);
                return ExitCode::from(0);
            }
        }
    } else {
        raw
    };
    dispatch(raw)
}

fn dispatch(raw: Vec<std::ffi::OsString>) -> ExitCode {
    // `x86sim tool NAME`: programs other programs run by name (xcrun runs thousands of times a build): before anything
    if raw.get(1).is_some_and(|a| a == "tool") {
        return x86sim_core::dev::tools::main(raw.into_iter().skip(2).collect());
    }
    let str_args: Vec<String> = raw.iter().map(|s| s.to_string_lossy().into_owned()).collect();
    // the tools that were programs of their own: their arguments, signals and environment as then
    let tool = str_args.get(1).filter(|t| ["ctl", "aot", "mcp"].contains(&t.as_str()));
    if let Some(t) = tool {
        name_process(t);
        let a = str_args[2..].to_vec();
        return match t.as_str() {
            "ctl" => ctl::main(a),
            "aot" => aot_cmd::main(a),
            _ => mcp::main(),
        };
    }
    // SAFETY: before any thread; `| head` ends quietly
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let ring_given = std::env::var_os("SIMFB_RING_LINUX").is_some();
    config::apply();
    let cli = Cli::parse_from(&raw);
    if let Some(p) = &cli.phone {
        let Some(i) = pick(p) else {
            eprintln!("x86sim: no device {p}");
            return ExitCode::from(2);
        };
        std::env::set_var("X86SIM_PHONE_GIVEN", "1");
        std::env::set_var("SIMHID_SOCKET", i.dir.join("data/simhid.sock"));
        use_device(&i, false);
    }
    let dev = devlife::configured_device();
    if !dev.join("sim.env").is_file() && dev != aot::repo_root().join("var/device-a64") {
        let why = instance::ambiguous_error(&dev.to_string_lossy()).unwrap_or_else(|| "no such device (x86sim device list)".into());
        eprintln!("x86sim: X86SIM_DEVICE={}: {why}", dev.display());
    }
    let mut a = cli.args;
    if a.is_empty() {
        print!("{HELP}");
        return ExitCode::from(2);
    }
    let c = a.remove(0);
    x86sim_core::log::init(if matches!(c.as_str(), "serve" | "share") { "serve" } else { "x86sim" });
    // a leading <device> (x86sim launch qa com.foo): that device for this command
    let mut picked = false;
    if leading(&c, &a) {
        if let Some(i) = pick(&a[0]) {
            a.remove(0);
            use_device(&i, ring_given);
            picked = true;
        }
    }
    match run(&c, a, picked, ring_given) {
        Ok(Done::Code(n)) => ExitCode::from(n as u8),
        Ok(Done::Exit(e)) => e,
        Err(e) => ExitCode::from(exit::report(Err(e)) as u8),
    }
}

/// The device named on the command line ("booted": the configured one)
fn pick(key: &str) -> Option<instance::Instance> {
    if key == "booted" {
        return Some(instance::load(&devlife::configured_device()));
    }
    // a name two devices share: never one of them silently (#454)
    if let Some(e) = instance::ambiguous_error(key) {
        eprintln!("x86sim: {e}");
        std::process::exit(2);
    }
    instance::pick(key)
}

/// The commands that follow act on `i`; its frame ring too unless the caller chose one (io screenshot / recordVideo
/// read another phone's)
fn use_device(i: &instance::Instance, keep_ring: bool) {
    std::env::set_var("X86SIM_DEVICE", &i.dir);
    if !keep_ring {
        std::env::set_var("SIMFB_RING_LINUX", &i.ring);
    }
}

/// May the first argument name the device? Not when it is one of the command's own words, and only with the
/// arguments the command needs after it
fn leading(c: &str, a: &[String]) -> bool {
    let Some(f) = a.first().map(String::as_str) else { return false };
    let n = a.len();
    let not = |w: &[&str]| !f.starts_with('-') && !w.contains(&f);
    match c {
        "logs" => n >= 2,
        "keyboard" => !["software", "sw", "hardware", "hw", "status"].contains(&f),
        "gpu" => not(&["list", "ls", "set"]),
        "translator" => not(&["show", "list", "ls", "set", "unset", "rm", "clear"]),
        "capture" => not(&["ring", "index"]),
        "record" => not(&["start", "stop", "status"]),
        "compare" => n >= 2 && not(&[]) && !f.ends_with(".png") && !f.ends_with(".PNG"),
        "documents" | "docs" => not(&["list", "ls", "add", "remove", "rm"]),
        "net" => not(&["capture", "log", "ls", "show", "request", "clear", "mock", "mocks"]),
        "motion" => not(&["set", "play", "stop", "status"]),
        "bgtask" => n >= 2 && not(&[]),
        "profile" | "debug" => n >= 2 && not(&[]),
        "bluetooth" => not(&["add", "remove", "rm", "list", "ls", "notify", "on", "off", "log", "clear"]),
        "audio" => not(&["record"]),
        "camera" => not(&["set", "webcam", "off", "status"]),
        "nfc" => not(&["on", "off", "tap", "log", "clear", "status"]),
        "haptics" => not(&["launch", "log", "clear", "path"]),
        "test" | "xctest" => n >= 2 && not(&["fetch-platform"]) && !f.ends_with(".xctestrun"),
        "start" | "stop" | "restart" | "pause" | "resume" => not(&[]),
        "wait" => not(&["home", "app"]) && f.parse::<f64>().is_err(),
        "screenshot" | "shot" => not(&[]) && !f.to_lowercase().ends_with(".png") && f.parse::<u32>().is_err(),
        "env" => not(&["show", "help"]),
        c if SIMCTL.contains(&c) => n >= 2 || c == "listapps",
        c if SETTINGS.contains(&c) => n >= 2 || ["erase", "keychain", "ui", "fidelity", "timezone", "locale", "pbpaste", "pbsync"].contains(&c),
        _ => false,
    }
}

/// The commands that answer --help themselves, with more than their help.txt entry
const OWN_HELP: &[&str] = &["pool", "dev", "account", "test", "xctest", "serve", "share", "inspect", "profile", "compare", "capture", "device", "runtime", "limits", "saved", "debug", "update", "env"];

/// help.txt's entries of command `c`: each one whose first word (or the first after a " | ") is `c`, with its
/// continuation lines
fn usage(c: &str) -> String {
    let mut take = false;
    let mut out = String::new();
    for l in HELP.lines() {
        if let Some(e) = l.strip_prefix("  ").filter(|e| !e.starts_with(' ')) {
            take = e.split(" | ").any(|s| s.split_whitespace().next() == Some(c));
        } else if !l.starts_with("   ") {
            take = false;
        }
        if take {
            out = out + l + "\n";
        }
    }
    out
}

enum Done {
    Code(i32),
    Exit(ExitCode),
}

fn run(c: &str, a: Vec<String>, picked: bool, ring_given: bool) -> Result<Done> {
    let ctl = |tool: fn(Vec<String>) -> Result<i32>, args: Vec<String>| Ok(Done::Code(exit::report(tool(args))));
    let with = |first: &str, mut rest: Vec<String>| {
        rest.insert(0, first.to_string());
        rest
    };
    let num = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.' || c == '-');
    let capture_options = a.iter().any(|x| x.starts_with("--marks") || x == "--target" || x == "--scale");
    // every command answers --help / -h with its usage (exit 0), here unless it has its own (#498, #521)
    if matches!(a.first().map(String::as_str), Some("--help" | "-h")) && !OWN_HELP.contains(&c) && !usage(c).is_empty() {
        print!("usage: x86sim {c} ...\n{}", usage(c));
        return Ok(Done::Code(0));
    }
    match c {
        "help" | "-h" | "--help" => {
            print!("{HELP}");
            Ok(Done::Code(0))
        }
        // AppRun answers `version` itself; here (a checkout, or `x86sim.AppImage --version`) the same first line
        "version" | "--version" | "-V" => {
            let darling = std::env::var("X86SIM_DARLING_ID").ok().map(|d| format!(" (Darling {}, {} mode)", d.trim(), std::env::var("X86SIM_DARLING_MODE").unwrap_or_else(|_| "system".into()))).unwrap_or_default();
            println!("x86Sim {}{darling}", x86sim_core::setup::version());
            Ok(Done::Code(0))
        }
        "update" => ctl(update::main, a),
        "wait" => ctl(ctl::framecheck::main, vec!["wait".into(), a.first().cloned().unwrap_or("home".into()), a.get(1).cloned().unwrap_or("300".into())]),
        "device" => ctl(ctl::device::main, a),
        "runtime" => ctl(ctl::runtime::main, a),
        "logs" => logs(a),
        "screenshot" | "shot" if capture_options => Ok(Done::Exit(ax::main(with("screenshot", a)))),
        "screenshot" | "shot" => screenshot(&a, ring_given),
        "tap" if a.len() >= 2 && num(&a[0]) && num(&a[1]) => ctl(ctl::simtouch::main, with("tap", a)),
        "swipe" if a.len() >= 4 && num(&a[0]) => ctl(ctl::simtouch::main, with("swipe", a)),
        "key" if a.len() == 1 && num(&a[0]) => ctl(ctl::simtouch::main, with("key", a)),
        "tap" | "swipe" | "key" => Ok(Done::Exit(ax::main(with(c, a)))),
        "ax-audit" if a.first().is_some_and(|f| !f.starts_with('-')) => {
            let mut v = vec!["--phone".to_string()];
            v.extend(a.iter().take(1).cloned());
            v.push("audit".into());
            v.extend(a.into_iter().skip(1));
            Ok(Done::Exit(ax::main(v)))
        }
        "ax-audit" | "ax-inspect" | "ax-action" => Ok(Done::Exit(ax::main(with(&c[3..], a)))),
        // open URL: on the device (a scheme:...); else the hub
        "open" if a.first().is_some_and(|u| u.contains(':')) => Ok(Done::Exit(ax::main(with("open", a)))),
        "open" | "gui" | "launcher" | "view" => {
            serve::main(with("open", a));
            Ok(Done::Code(0))
        }
        "serve" | "share" => {
            name_process("serve");
            serve::main(a);
            Ok(Done::Code(0))
        }
        "inspect" => Ok(Done::Code(x86sim_core::share::inspect::cli(&a))),
        "profile" => Ok(Done::Code(x86sim_core::profile::cli(&a))),
        "text" => ctl(ctl::simtouch::main, vec!["text".into(), a.join(" ")]),
        "fps" => ctl(ctl::fpsmeter::main, vec![a.first().cloned().unwrap_or("10".into())]),
        c if AX.contains(&c) => Ok(Done::Exit(ax::main(with(c, a)))),
        c if SIMTOUCH.contains(&c) => ctl(ctl::simtouch::main, with(c, a)),
        "check" | "host-check" => {
            let r = x86sim_core::hostcheck::run(!a.iter().any(|x| x == "--no-aot"));
            if a.iter().any(|x| x == "--json") {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                print!("{}", x86sim_core::hostcheck::text(&r));
            }
            Ok(Done::Code(i32::from(!r.ready)))
        }
        "test" | "xctest" => {
            // --from-saved NAME: on a fresh device made from a saved state, deleted afterwards (x86sim saved test)
            if let Some(i) = a.iter().position(|x| x == "--from-saved").filter(|i| i + 1 < a.len()) {
                let mut rest = a;
                let name = rest.remove(i + 1);
                rest.remove(i);
                let mut v = vec!["test".to_string(), name];
                v.extend(rest);
                return ctl(ctl::saved::main, v);
            }
            ctl(ctl::test::main, a)
        }
        "xcresulttool" => ctl(ctl::xcrt::main, a),
        "debug" => ctl(ctl::debug::main, a),
        "bluetooth" => ctl(ctl::bluetooth::main, a),
        "audio" => ctl(ctl::audiorec::main, a),
        "camera" => ctl(ctl::camera::main, a),
        "nfc" => ctl(ctl::nfc::main, a),
        "haptics" => ctl(ctl::haptics::main, a),
        c if SIMCTL.contains(&c) => ctl(ctl::simctl::main, with(c, a)),
        "limits" => match a.first().map(String::as_str) {
            Some("set" | "device" | "check" | "gate" | "release" | "status" | "park" | "unpark" | "keep" | "front" | "cancel") => ctl(ctl::limits::main, a),
            _ => ctl(ctl::limits::main, with("status", a)),
        },
        "start" | "stop" | "restart" | "pause" | "resume" => sim(c, &a, picked),
        "pool" => Ok(Done::Exit(pool::main(a))),
        c if SETTINGS.contains(&c) => {
            // erase / clone destroy or copy a whole device: only one named here, never the configured default
            if matches!(c, "erase" | "clone") && !picked {
                bail!(exit::fail(2, format!("x86sim {c}: no device {} (x86sim device list)", a.first().map_or("", String::as_str))));
            }
            ctl(ctl::devctl::main, with(if c == "statusbar" { "status_bar" } else { c }, a))
        }
        "env" => ctl(ctl::simenv::main, a),
        "saved" => ctl(ctl::saved::main, a),
        // simctl's <device> first, always (Apple's "Invalid device: X", exit 148, when it names none)
        "appinfo" | "install_app_data" | "icloud_sync" | "getenv" | "upgrade" => {
            let Some(i) = a.first().and_then(|d| pick(d)) else {
                bail!(exit::fail(148, format!("Invalid device: {}", a.first().map_or("", String::as_str))));
            };
            use_device(&i, ring_given);
            let rest = with(c, a[1..].to_vec());
            if matches!(c, "getenv" | "upgrade") {
                ctl(ctl::simdevice::main, rest)
            } else {
                ctl(ctl::simctl::main, rest)
            }
        }
        "logverbose" | "monitor" | "diagnose" | "darwinup" => ctl(ctl::simdevice::main, with(c, a)),
        "pair" | "unpair" | "pair_activate" | "pair_set" => ctl(ctl::pairs::main, with(c, a)),
        "list" if a.first().is_some_and(|w| w == "pairs") => ctl(ctl::pairs::main, with("list", a[1..].to_vec())),
        "list" => bail!(exit::fail(2, "x86sim list: only \"list pairs\" (devices: x86sim device list)")),
        "build" => exec({
            let mut m = Command::new("make");
            m.arg("-C").arg(aot::repo_root()).args(a);
            m
        }),
        "dev" => Ok(Done::Exit(dev::main(a))),
        "account" => Ok(Done::Exit(account::main(a))),
        "devapp" => Ok(Done::Exit(devapp::main(a))),
        "repos" | "upstream-sync" => exec({
            let mut r = Command::new(aot::repo_root().join("cli/libexec/repos.sh"));
            r.args(if c == "upstream-sync" { with(c, a) } else { a });
            r
        }),
        _ => {
            eprint!("x86sim: unknown command {c}\n{HELP}");
            Ok(Done::Code(2))
        }
    }
}

/// Replaces this process with `c`
fn exec(mut c: Command) -> Result<Done> {
    let e = c.exec();
    Err(e).with_context(|| format!("x86sim: {}", c.get_program().to_string_lossy()))
}

/// Names this process x86sim-TOOL (its comm: what ps shows and what finds a boot's services, a hub or an AOT run)
fn name_process(tool: &str) {
    let name = std::ffi::CString::new(format!("x86sim-{tool}")).unwrap_or_default();
    // SAFETY: plain libc call with a NUL-terminated name (the kernel keeps its first 15 bytes)
    unsafe { libc::prctl(libc::PR_SET_NAME, name.as_ptr()) };
}

/// start [--wait S] / stop / restart / pause / resume the device (core sim.rs, pause.rs; a boot obeys the host limits)
fn sim(c: &str, a: &[String], picked: bool) -> Result<Done> {
    let dev = devlife::configured_device();
    let mut wait = 0;
    let mut it = a.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--wait" if c == "start" => wait = it.next().and_then(|s| s.parse().ok()).context("--wait SECONDS")?,
            // a leading NAME that is a device was taken already (`leading`); stop also reaches a phone that runs on from
            // a folder that is no device (a half-made pool clone: nothing else could stop it, #293)
            x if !x.starts_with('-') && !picked => {
                if let Some(d) = instance::orphan(x, true).filter(|_| c == "stop") {
                    x86sim_core::sim::stop(&d)?;
                    println!("stopped (the phone of {}, which is no device)", d.display());
                    return Ok(Done::Code(0));
                }
                return Err(exit::fail(2, format!("x86sim {c}: no device {x} (x86sim device list)")));
            }
            x => bail!("x86sim {c}: unexpected argument {x:?} (x86sim {c} NAME)"),
        }
    }
    match c {
        // returns once the boot has started the phone (its launchd_sim runs), or failed (exit 1, why), not at home
        "start" => {
            let pid = x86sim_core::sim::start_wait(&dev, wait)?;
            instance::wait_launched(&instance::load(&dev), pid, 150)?;
            println!("booting (pid {pid})");
        }
        "stop" => {
            x86sim_core::sim::stop(&dev)?;
            println!("stopped");
        }
        "pause" => {
            let inst = instance::load(&dev);
            println!("{}", if x86sim_core::pause::pause(&inst)? { "paused" } else { "already paused" });
        }
        "resume" => {
            let inst = instance::load(&dev);
            println!("{}", if x86sim_core::pause::resume(&inst)? { "resumed" } else { "not paused" });
        }
        _ => println!("restarting (pid {})", x86sim_core::sim::restart(&dev)?),
    }
    Ok(Done::Code(0))
}

/// The device's newest frame as PNG (device pixels, DIV times smaller); prints the file. --fresh[=MS]: waits up to MS
/// (default 1000) for a frame published after the command started, if there is none yet; --json: prints the file, the
/// frame's number and publish time (and with --fresh whether it came after the start) as JSON
fn screenshot(a: &[String], ring_given: bool) -> Result<Done> {
    let stamp = || x86sim_core::capture::local_time(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())).replace(['-', ':'], "").replace(' ', "-");
    let json = a.iter().any(|x| x == "--json");
    let fresh = match a.iter().find_map(|x| x.strip_prefix("--fresh")) {
        None => None,
        Some("") => Some(1000),
        Some(ms) => Some(ms.strip_prefix('=').and_then(|v| v.parse::<u64>().ok()).with_context(|| format!("screenshot: --fresh=MS, milliseconds: --fresh{ms}"))?),
    };
    // `--fresh 500`: the 500 would be taken as the divisor, with the default wait
    if let Some(n) = a.iter().position(|x| x == "--fresh").and_then(|i| a.get(i + 1)).filter(|v| v.parse::<u64>().is_ok()) {
        anyhow::bail!("screenshot: --fresh=MS takes its milliseconds after '=' (--fresh={n}); a number after a space is the divisor");
    }
    if let Some(x) = a.iter().find(|x| x.starts_with("--") && *x != "--json" && !x.starts_with("--fresh")) {
        anyhow::bail!("screenshot: unknown option {x} (x86sim screenshot [OUT.png] [DIV] [--fresh[=MS]] [--json])");
    }
    let a: Vec<String> = a.iter().filter(|x| !x.starts_with("--")).cloned().collect();
    let out = a.first().cloned().unwrap_or_else(|| format!("./x86sim-{}.png", stamp()));
    let div = a.get(1).map_or(Ok(1), |d| d.parse().ok().filter(|n| *n >= 1).with_context(|| format!("screenshot: the divisor must be a whole number from 1: {d}")))?;
    // a two-screen phone open flat shows its inner panel: that one, upright as the hub shows it (unless the caller
    // chose a ring)
    let dev = instance::load(&devlife::configured_device());
    let (src, rot) = match dev.inner.as_ref().filter(|_| !ring_given && dev.inner_active()) {
        Some(d) => (d.ring.clone(), d.rotation),
        None => ("ring".into(), 0),
    };
    let shot = ctl::fb2png::shot(&src, std::path::Path::new(&out), div, rot, fresh.map(std::time::Duration::from_millis))?;
    if json {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
        let mut v = serde_json::json!({"path": out, "width": shot.w, "height": shot.h, "seq": shot.seq, "time_ns": shot.t_ns,
            "age_ms": (shot.t_ns != 0).then(|| now.saturating_sub(shot.t_ns) / 1_000_000)});
        if let Some(f) = shot.fresh {
            v["fresh"] = f.into();
        }
        println!("{v}");
    } else {
        println!("{out}");
    }
    Ok(Done::Code(0))
}

/// logs [LABEL]: the device's job logs, or one followed; logs BUNDLEID: an app's os_log and its last crash
fn logs(a: Vec<String>) -> Result<Done> {
    let d = devlife::configured_device().join("data/var/log");
    let Some(first) = a.first() else {
        let mut v: Vec<_> = std::fs::read_dir(&d).with_context(|| format!("x86sim logs: {}", d.display()))?.flatten().collect();
        v.sort_by_key(|e| std::cmp::Reverse(e.metadata().and_then(|m| m.modified()).ok()));
        v.iter().for_each(|e| println!("{}", e.file_name().to_string_lossy()));
        return Ok(Done::Code(0));
    };
    // --app BUNDLEID: always the app's log (MCP app_logs: never a job log that follows forever); a bundle id that is
    // no job's log: the app's
    if first == "--app" {
        let v = std::iter::once("applog".to_string()).chain(a.into_iter().skip(1)).collect();
        return Ok(Done::Code(exit::report(ctl::devctl::main(v))));
    }
    if !d.join(format!("{first}.log")).exists() && first.contains('.') {
        let v = std::iter::once("applog".to_string()).chain(a).collect();
        return Ok(Done::Code(exit::report(ctl::devctl::main(v))));
    }
    if first.contains('/') || first.starts_with("..") || first.starts_with('-') {
        bail!(exit::fail(2, format!("x86sim logs: {first} is not a job or app name")));
    }
    let lines = std::env::var("LINES").unwrap_or_else(|_| "50".into());
    exec({
        let mut t = Command::new("tail");
        t.args(["-n", &lines, "-F"]).arg(d.join(format!("{first}.log")));
        t
    })
}

#[cfg(test)]
mod tests {
    use super::{leading, opens_in_hub, resolve_apprun};

    #[test]
    fn leading_device() {
        let l = |c: &str, a: &[&str]| leading(c, &a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(l("launch", &["qa", "com.foo"]) && !l("launch", &["com.foo"]) && l("listapps", &["qa"]));
        assert!(l("gpu", &["qa"]) && !l("gpu", &["list"]) && !l("gpu", &["--json"]));
        assert!(l("bluetooth", &["qa", "list"]) && !l("bluetooth", &["list"]) && !l("bluetooth", &["notify", "HR", "2A37", "01"]) && !l("bluetooth", &[]));
        assert!(l("audio", &["qa", "record", "o.wav"]) && !l("audio", &["record", "o.wav"]));
        assert!(l("camera", &["qa", "set", "clip.mp4"]) && !l("camera", &["set", "clip.mp4"]) && !l("camera", &["status"]));
        assert!(l("nfc", &["qa", "tap", "t.json"]) && !l("nfc", &["tap", "t.json"]) && !l("nfc", &["on"]) && !l("nfc", &[]));
        assert!(l("haptics", &["qa", "log"]) && !l("haptics", &["log"]) && !l("haptics", &["launch", "com.foo"]));
        assert!(!l("compare", &["base.png", "--json"]) && l("compare", &["qa", "base.png"]));
        assert!(!l("test", &["a.xctestrun", "--json"]) && !l("test", &["--spm"]) && l("test", &["qa", "--spm"]));
        assert!(l("erase", &["qa"]) && !l("pbcopy", &["text"]) && !l("env", &["--dry-run"]) && !l("env", &["show"]));
        assert!(l("record", &["qa", "stop"]) && !l("record", &["start", "a.mp4"]));
        assert!(l("motion", &["qa", "set", "portrait"]) && !l("motion", &["set", "portrait"]) && !l("motion", &["--loop"]));
        assert!(l("bgtask", &["qa", "com.foo", "refresh"]) && !l("bgtask", &["com.foo"]) && !l("bgtask", &["--expire", "com.foo"]));
        assert!(!l("snapshot", &["qa"]) && !l("logs", &["job"]) && l("logs", &["qa", "job"]));
        assert!(super::usage("wait").starts_with("  wait ") && super::usage("stop").contains("start NAME") && super::usage("nope").is_empty());
        assert!(l("wait", &["qa", "home"]) && !l("wait", &["home", "60"]) && !l("wait", &["60"]));
        assert!(l("screenshot", &["qa", "o.png"]) && !l("screenshot", &["o.png", "2"]) && !l("shot", &["--json"]));
    }

    #[test]
    fn apprun_routing() {
        for cmd in ["pool", "check", "update", "test", "device", "runtime", "snapshot", "launch", "ui", "lock", "ctl", "tool", "view", "bogus-cmd", "--help", "-h", "--phone", "-p"] {
            assert!(!opens_in_hub(cmd), "{cmd} should route to CLI");
        }
        for page in ["devices", "versions", "ios", "pretranslate", "pre-translate", "settings", "setup", "develop", "add", "home"] {
            assert!(opens_in_hub(page), "{page} should route to open");
        }
        let os = |a: &[&str]| a.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        assert_eq!(resolve_apprun(os(&["x86sim", "_apprun", "--phone", "qa", "snapshot"])), Ok(os(&["x86sim", "--phone", "qa", "snapshot"])));
        assert_eq!(resolve_apprun(os(&["x86sim", "_apprun", "pool", "up", "1"])), Ok(os(&["x86sim", "pool", "up", "1"])));
        assert_eq!(resolve_apprun(os(&["x86sim", "_apprun", "setup"])), Err(vec!["open".into(), "setup".into()]));
        assert_eq!(resolve_apprun(os(&["x86sim", "_apprun", "home"])), Err(vec!["open".into(), "home".into()]));
        assert_eq!(resolve_apprun(os(&["x86sim", "_apprun"])), Err(vec!["open".into()]));
    }
}
