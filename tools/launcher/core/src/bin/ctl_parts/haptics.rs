//! x86sim ctl haptics: `x86sim haptics`, the virtual haptics device (libsimshim, X86SIM_HAPTICS). An app started with
//! `x86sim haptics launch BUNDLEID` sees haptics hardware, as on an iPhone; what it would play lands in
//! <data>/tmp/x86sim-haptics.jsonl, one JSON line each: a Core Haptics pattern (its AHAP) when a player starts, a pattern
//! played from data or a URL, or UIKit's impact / notification / selection feedback. `log` prints it readably
//! (--follow keeps printing, --json prints the lines as written), `clear` empties it.
use anyhow::{bail, Result};
use serde_json::{json, Map, Value};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;
use x86sim_core::exit;
use x86sim_core::simctl::{self, Dev, Launch};

const USAGE: &str = "x86sim haptics launch BUNDLEID [ARGS] | log [--follow] [--json] | clear | path";

pub fn log_path(dev: &Dev) -> PathBuf {
    dev.data().join("tmp").join("x86sim-haptics.jsonl")
}

/// The same file as the phone's processes see it (the host's root is /Volumes/SystemRoot in the guest)
fn guest_path(p: &Path) -> String {
    format!("/Volumes/SystemRoot{}", p.display())
}

pub fn main(a: Vec<String>) -> Result<i32> {
    let dev = Dev::configured();
    let path = log_path(&dev);
    match a.first().map(String::as_str) {
        Some("launch") => {
            let Some(bundle) = a.get(1).cloned() else { bail!(exit::fail(2, USAGE)) };
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            let mut env = Map::new();
            env.insert("X86SIM_HAPTICS".into(), json!(guest_path(&path)));
            let l = Launch { bundle: bundle.clone(), args: a[2..].to_vec(), env, stdout: None, stderr: None, wait_for_debugger: false, terminate: true };
            let pid = simctl::launch(&dev, &l)?;
            println!("{bundle}: {pid} (virtual haptics; x86sim haptics log --follow)");
            Ok(0)
        }
        Some("clear") => {
            let _ = std::fs::remove_file(&path);
            Ok(0)
        }
        Some("path") => {
            println!("{}", path.display());
            Ok(0)
        }
        None | Some("log") => {
            let follow = a.iter().any(|x| x == "--follow" || x == "-f");
            let raw = a.iter().any(|x| x == "--json");
            print_log(&path, follow, raw)
        }
        Some(x) => bail!(exit::fail(2, format!("x86sim haptics: {x}? ({USAGE})"))),
    }
}

fn print_log(path: &Path, follow: bool, raw: bool) -> Result<i32> {
    let mut pos = 0u64;
    let mut t0: Option<f64> = None;
    loop {
        if let Ok(mut f) = std::fs::File::open(path) {
            if f.metadata().map(|m| m.len()).unwrap_or(0) < pos {
                pos = 0; // cleared
            }
            f.seek(SeekFrom::Start(pos))?;
            let mut r = BufReader::new(f);
            let mut line = String::new();
            while r.read_line(&mut line)? > 0 {
                if !line.ends_with('\n') {
                    break; // a line still being written
                }
                pos += line.len() as u64;
                if raw {
                    print!("{line}");
                } else if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    println!("{}", describe(&v, &mut t0));
                }
                line.clear();
            }
        } else if !follow {
            eprintln!("no haptics yet ({}): start the app with x86sim haptics launch BUNDLEID", path.display());
            return Ok(1);
        }
        if !follow {
            return Ok(0);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

/// "+12.345 HayLearn pattern 2 events, 0.08 s: tap i0.73 s0.67 @0.000 | tap i0.78 s0.77 @0.075"
pub fn describe(v: &Value, t0: &mut Option<f64>) -> String {
    let t = num(&v["t"]);
    let start = *t0.get_or_insert(t);
    let head = format!("+{:7.3} {}", t - start, v["proc"].as_str().unwrap_or("?"));
    let kind = v["kind"].as_str().unwrap_or("?");
    let body = match kind {
        "pattern" | "pattern_data" | "pattern_url" => {
            let evs: Vec<String> = v["pattern"]["Pattern"].as_array().map(|a| a.iter().filter_map(event).collect()).unwrap_or_default();
            let curves = v["pattern"]["Pattern"].as_array().map(|a| a.iter().filter(|e| e.get("ParameterCurve").is_some()).count()).unwrap_or(0);
            let end = v["pattern"]["Pattern"].as_array().map(|a| a.iter().filter_map(|e| e.get("Event")).map(|e| num(&e["Time"]) + num(&e["EventDuration"])).fold(0.0, f64::max)).unwrap_or(0.0);
            format!("pattern {} event{}, {:.2} s{}: {}", evs.len(), if evs.len() == 1 { "" } else { "s" }, end,
                if curves > 0 { format!(", {curves} curve(s)") } else { String::new() }, evs.join(" | "))
        }
        "impact" => {
            let style = ["light", "medium", "heavy", "soft", "rigid"].get(v["style"].as_i64().unwrap_or(-1) as usize).copied().unwrap_or("?");
            format!("impact {style} intensity {:.2}", num(&v["intensity"]))
        }
        "notification" => format!("notification {}", ["success", "warning", "error"].get(v["type"].as_i64().unwrap_or(9) as usize).copied().unwrap_or("?")),
        "selection" => "selection".into(),
        "engine" => "engine (virtual: no haptics server here)".into(),
        "device" => "haptics device ready".into(),
        k => k.to_string(),
    };
    format!("{head} {body}")
}

fn event(e: &Value) -> Option<String> {
    let e = e.get("Event")?;
    let p = |id: &str| e["EventParameters"].as_array().and_then(|a| a.iter().find(|x| x["ParameterID"] == id)).map(|x| num(&x["ParameterValue"]));
    let (i, s) = (p("HapticIntensity").unwrap_or(1.0), p("HapticSharpness").unwrap_or(0.5));
    Some(match e["EventType"].as_str().unwrap_or("") {
        "HapticTransient" => format!("tap i{i:.2} s{s:.2} @{:.3}", num(&e["Time"])),
        "HapticContinuous" => format!("buzz i{i:.2} s{s:.2} {:.2}s @{:.3}", num(&e["EventDuration"]), num(&e["Time"])),
        "AudioCustom" | "AudioContinuous" => format!("audio @{:.3}", num(&e["Time"])),
        t => format!("{t} @{:.3}", num(&e["Time"])),
    })
}
