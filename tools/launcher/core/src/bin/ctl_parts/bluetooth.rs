//! x86sim ctl bluetooth: `x86sim bluetooth`, Bluetooth LE with virtual peripherals. host/bluetoothsim (the phone's
//! com.x86sim.bluetoothsim job) stands in for bluetoothd's com.apple.server.bluetooth.le.att.xpc, which an app's
//! CBCentralManager talks to; the peripherals are JSON files in <data>/x86sim-bluetooth/peripherals
//! (docs/protocols/BLUETOOTH.md), which the job watches. `add FILE.json` puts one there (and turns on the device's
//! "bluetooth" feature, off by default as Apple's simulators have none: from the next start), `remove NAME` takes it away (an app connected to it sees
//! the peripheral disconnect), `notify NAME CHARACTERISTIC VALUE` sends a notification to every app subscribed to that
//! characteristic, `on` / `off` set CBManager.state (.poweredOn / .poweredOff), `list` shows the peripherals and what
//! apps do with them now, `log` what apps did (scan, connect, read, write, subscribe, notify, disconnect).
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use x86sim_core::exit;
use x86sim_core::simctl::Dev;

const USAGE: &str = "x86sim bluetooth add FILE.json | remove NAME | list | notify NAME CHARACTERISTIC VALUE [--text] | on | off | log [--follow] | clear";
const PROPERTIES: [&str; 8] = ["broadcast", "read", "writeWithoutResponse", "write", "notify", "indicate", "authenticatedSignedWrites", "extendedProperties"];

pub fn dir(dev: &Dev) -> PathBuf {
    dev.data().join("x86sim-bluetooth")
}

/// Bluetooth is the device feature "bluetooth" (features-def.json; off: no service, as in Apple's simulator). Turning it
/// on takes effect at the device's next start.
fn enable(dev: &Dev) -> Result<()> {
    if !x86sim_core::features::load(&dev.dir).enabled("bluetooth") {
        x86sim_core::features::set(&dev.dir, "bluetooth", true)?;
        println!("Bluetooth is now on for this phone, from its next start (x86sim restart)");
    }
    Ok(())
}

/// Writes a file the phone's job reads: it reacts to the rename (inotify), so it never sees half a file. The temporary
/// name doesn't end in .json, which the job skips.
fn put(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).with_context(|| tmp.display().to_string())?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// The file a peripheral is kept in: its name, with what a file name can't hold replaced
fn file_name(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || "-_. ".contains(c) { c } else { '_' }).collect()
}

fn hex(s: &str) -> bool {
    let s = s.trim_start_matches("0x").replace([' ', ':'], "");
    s.len() % 2 == 0 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// A UUID as CoreBluetooth takes it: 16-bit ("180D"), 32-bit, or 128-bit
fn uuid_ok(s: &str) -> bool {
    match s.len() {
        4 | 8 => s.chars().all(|c| c.is_ascii_hexdigit()),
        36 => s.char_indices().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() }),
        _ => false,
    }
}

fn value_ok(v: &Value) -> bool {
    match v {
        Value::String(s) => hex(s),
        Value::Number(n) => n.as_u64().is_some_and(|n| n < 256),
        Value::Object(o) => o.get("text").is_some_and(Value::is_string) || o.get("hex").and_then(Value::as_str).is_some_and(hex) || o.get("base64").is_some_and(Value::is_string),
        _ => false,
    }
}

/// Checks a peripheral description before it goes to the phone (the job would only log what it can't use); its name
pub fn check(v: &Value) -> Result<String, String> {
    let name = v["name"].as_str().filter(|s| !s.is_empty()).ok_or("no \"name\"")?.to_string();
    if let Some(id) = v.get("identifier") {
        id.as_str().filter(|s| s.len() == 36 && uuid_ok(s)).ok_or(format!("identifier {id}: a UUID"))?;
    }
    for (i, s) in v["services"].as_array().into_iter().flatten().enumerate() {
        let su = s["uuid"].as_str().unwrap_or_default();
        if !uuid_ok(su) {
            return Err(format!("services[{i}].uuid {:?}: 4 or 8 hex digits, or a 128-bit UUID", s["uuid"]));
        }
        for (k, c) in s["characteristics"].as_array().into_iter().flatten().enumerate() {
            let at = format!("service {su} characteristics[{k}]");
            let cu = c["uuid"].as_str().unwrap_or_default();
            if !uuid_ok(cu) {
                return Err(format!("{at}.uuid {:?}: 4 or 8 hex digits, or a 128-bit UUID", c["uuid"]));
            }
            for p in c["properties"].as_array().into_iter().flatten() {
                if !p.as_str().is_some_and(|p| PROPERTIES.contains(&p)) && !p.is_u64() {
                    return Err(format!("{at} ({cu}) property {p}: one of {}", PROPERTIES.join(", ")));
                }
            }
            if let Some(val) = c.get("value").filter(|x| !value_ok(x)) {
                return Err(format!("{at} ({cu}) value {val}: hex (\"0a1b\"), or {{\"text\": ...}}"));
            }
            if let Some(n) = c.get("notify") {
                if let Some(bad) = n["values"].as_array().into_iter().flatten().find(|x| !value_ok(x)) {
                    return Err(format!("{at} ({cu}) notify value {bad}: hex, or {{\"text\": ...}}"));
                }
            }
            for d in c["descriptors"].as_array().into_iter().flatten() {
                if !d["uuid"].as_str().is_some_and(uuid_ok) {
                    return Err(format!("{at} ({cu}) descriptor uuid {:?}", d["uuid"]));
                }
            }
        }
    }
    Ok(name)
}

pub fn main(a: Vec<String>) -> Result<i32> {
    let dev = Dev::configured();
    let d = dir(&dev);
    let pd = d.join("peripherals");
    match a.first().map(String::as_str) {
        Some("add") => {
            let Some(f) = a.get(1) else { bail!(exit::fail(2, USAGE)) };
            let text = std::fs::read_to_string(f).with_context(|| f.clone())?;
            let v: Value = serde_json::from_str(&text).map_err(|e| exit::fail(2, format!("{f}: {e}")))?;
            let name = check(&v).map_err(|e| exit::fail(2, format!("{f}: {e}")))?;
            std::fs::create_dir_all(&pd)?;
            std::fs::create_dir_all(d.join("commands"))?;
            put(&pd.join(format!("{}.json", file_name(&name))), text.as_bytes())?;
            let n = v["services"].as_array().map_or(0, Vec::len);
            println!("{name}: added ({n} service{})", if n == 1 { "" } else { "s" });
            enable(&dev)?;
            Ok(0)
        }
        Some("remove" | "rm") => {
            let Some(name) = a.get(1) else { bail!(exit::fail(2, USAGE)) };
            let f = pd.join(format!("{}.json", file_name(name)));
            if std::fs::remove_file(&f).is_err() {
                bail!(exit::fail(1, format!("no peripheral {name} (x86sim bluetooth list)")));
            }
            println!("{name}: removed");
            Ok(0)
        }
        Some(p @ ("on" | "off")) => {
            std::fs::create_dir_all(&pd)?;
            std::fs::create_dir_all(d.join("commands"))?;
            put(&d.join("power"), format!("{p}\n").as_bytes())?;
            if p == "on" {
                enable(&dev)?;
            }
            println!("bluetooth {p}");
            Ok(0)
        }
        Some("notify") => {
            let (Some(name), Some(ch), Some(val)) = (a.get(1), a.get(2), a.get(3)) else { bail!(exit::fail(2, USAGE)) };
            let value = if a.iter().any(|x| x == "--text") {
                json!({ "text": val })
            } else if hex(val) {
                json!(val)
            } else {
                bail!(exit::fail(2, format!("{val}: a hex value (0a1b), or --text")))
            };
            if !pd.join(format!("{}.json", file_name(name))).exists() {
                bail!(exit::fail(1, format!("no peripheral {name} (x86sim bluetooth list)")));
            }
            std::fs::create_dir_all(d.join("commands"))?;
            let t = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
            let cmd = json!({ "peripheral": name, "characteristic": ch, "value": value });
            put(&d.join("commands").join(format!("{t}.json")), cmd.to_string().as_bytes())?;
            Ok(0)
        }
        Some("log") => print_log(&d.join("log.jsonl"), a.iter().any(|x| x == "--follow" || x == "-f")),
        Some("clear") => {
            let _ = std::fs::remove_file(d.join("log.jsonl"));
            Ok(0)
        }
        None | Some("list" | "ls") => list(&dev, &d),
        Some(x) => bail!(exit::fail(2, format!("x86sim bluetooth: {x}? ({USAGE})"))),
    }
}

fn list(dev: &Dev, d: &Path) -> Result<i32> {
    let power = if !x86sim_core::features::load(&dev.dir).enabled("bluetooth") {
        "none: the phone's bluetooth feature is off (add or on turns it on)".into()
    } else {
        std::fs::read_to_string(d.join("power")).map_or("on".into(), |s| s.trim().to_string())
    };
    let status: Value = std::fs::read_to_string(d.join("status.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
    let mut files: Vec<PathBuf> = std::fs::read_dir(d.join("peripherals")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    files.sort();
    let ps: Vec<Value> = files.iter().filter_map(|f| serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()).collect();
    println!("power: {power}");
    if ps.is_empty() {
        println!("no peripherals (x86sim bluetooth add FILE.json)");
    }
    for p in &ps {
        let name = p["name"].as_str().unwrap_or("?");
        let svcs: Vec<String> = p["services"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| format!("{} ({})", s["uuid"].as_str().unwrap_or("?"), s["characteristics"].as_array().into_iter().flatten().filter_map(|c| c["uuid"].as_str()).collect::<Vec<_>>().join(" ")))
            .collect();
        let conns: Vec<String> = status["clients"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["connected"].as_array().is_some_and(|x| x.iter().any(|n| n == name)))
            .map(|c| format!("{} ({})", c["app"].as_str().unwrap_or("?"), c["pid"]))
            .collect();
        println!("{name}  rssi {}  {}{}", p["rssi"].as_i64().unwrap_or(-50), svcs.join(", "), if conns.is_empty() { String::new() } else { format!("  connected: {}", conns.join(", ")) });
    }
    for c in status["clients"].as_array().into_iter().flatten().filter(|c| c["scanning"] == true) {
        println!("scanning: {} ({})", c["app"].as_str().unwrap_or("?"), c["pid"]);
    }
    Ok(0)
}

/// The log as the job writes it: one JSON object per line (docs/protocols/BLUETOOTH.md)
fn print_log(path: &Path, follow: bool) -> Result<i32> {
    if !x86sim_core::logs::read_appended(path, follow, |lines| std::io::stdout().write_all(lines))? {
        eprintln!("no Bluetooth activity yet ({})", path.display());
        return Ok(1);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_peripherals() {
        let ok = json!({ "name": "HR", "services": [{ "uuid": "180D", "characteristics": [{ "uuid": "2A37", "properties": ["notify"], "value": "0048",
            "notify": { "values": ["0050", { "text": "x" }] } }] }] });
        assert_eq!(check(&ok), Ok("HR".into()));
        assert!(check(&json!({ "services": [] })).is_err());
        assert!(check(&json!({ "name": "x", "services": [{ "uuid": "18D" }] })).is_err());
        assert!(check(&json!({ "name": "x", "services": [{ "uuid": "180D", "characteristics": [{ "uuid": "2A37", "properties": ["listen"] }] }] })).is_err());
        assert!(check(&json!({ "name": "x", "services": [{ "uuid": "180D", "characteristics": [{ "uuid": "2A37", "value": "abc" }] }] })).is_err());
        assert!(uuid_ok("6E400001-B5A3-F393-E0A9-E50E24DCCA9E") && !uuid_ok("6E400001B5A3F393E0A9E50E24DCCA9E"));
        assert_eq!(file_name("Heart/Rate"), "Heart_Rate");
    }
}
