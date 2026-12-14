//! x86sim ctl nfc: `x86sim nfc`, NFC tag reading with virtual tags (x86sim_core::nfc, docs/protocols/NFC.md). `on`
//! turns on the device feature "nfc" (off by default, as Apple's simulators have no NFC; from the next start), with
//! which libsimshim fills in the simulator's stub CoreNFC in third-party apps: readingAvailable is true and reader
//! sessions work. `tap FILE` holds a tag with FILE's NDEF message to the phone for a few seconds; the app whose session
//! is reading gets it (readerSession(_:didDetectNDEFs:), or a tag it connects to, reads and writes). `log` prints what
//! apps did (JSON lines).
use crate::x86sim_parts::args::{flag, need};
use anyhow::{bail, Context, Result};
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};
use x86sim_core::{exit, logs, nfc, simctl::Dev};

const USAGE: &str = "x86sim nfc on | off | tap FILE [--secs N] [--tag miFare|iso7816|iso15693|feliCa] [--uid HEX] [--read-only] | log [--follow] | clear | status";

pub fn main(mut a: Vec<String>) -> Result<i32> {
    let dev = Dev::configured();
    let sub = if a.is_empty() { "status".to_string() } else { a.remove(0) };
    match sub.as_str() {
        "on" => println!("{}", if nfc::set(&dev.dir, true)? { "NFC is now on for this phone, from its next start (x86sim restart)" } else { "NFC is on" }),
        "off" => println!("{}", if nfc::set(&dev.dir, false)? { "NFC is now off for this phone, from its next start (x86sim restart)" } else { "NFC is off" }),
        "tap" => {
            let secs = match need(&mut a, "--secs")? {
                Some(s) => s.parse::<f64>().ok().filter(|x| *x > 0.0 && *x <= 600.0).ok_or_else(|| exit::fail(2, format!("--secs {s}: above 0, at most 600")))?,
                None => 3.0,
            };
            let tag = nfc::TagArgs { kind: need(&mut a, "--tag")?, uid: need(&mut a, "--uid")?, read_only: flag(&mut a, "--read-only") };
            let [f] = a.as_slice() else { bail!(exit::fail(2, USAGE)) };
            if !nfc::enabled(&dev.dir) {
                bail!(exit::fail(1, "the phone's nfc feature is off: x86sim nfc on, then x86sim restart"));
            }
            let text = std::fs::read(f).with_context(|| f.clone())?;
            let t = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64();
            let tap = nfc::tap_json(&text, &tag, t, secs).map_err(|e| exit::fail(2, format!("{f}: {e}")))?;
            let n = tap["records"].as_array().map_or(0, Vec::len);
            let Some(ack) = nfc::tap(&dev.dir, &tap)? else {
                eprintln!("no app read the tag in {secs} s: none had an NFC reader session active (x86sim nfc log)");
                return Ok(1);
            };
            println!("{n} record(s) read by {} ({}, pid {})", ack["app"].as_str().unwrap_or("?"), ack["session"].as_str().unwrap_or("?"), ack["pid"]);
        }
        "log" => {
            let path = nfc::log(&dev.dir);
            if !logs::read_appended(&path, flag(&mut a, "--follow") || flag(&mut a, "-f"), |lines| std::io::stdout().write_all(lines))? {
                eprintln!("no NFC activity yet ({})", path.display());
                return Ok(1);
            }
        }
        "clear" => {
            let _ = std::fs::remove_file(nfc::log(&dev.dir));
        }
        "status" if !nfc::enabled(&dev.dir) => println!("NFC off: the phone's nfc feature is off (x86sim nfc on turns it on, from the phone's next start)"),
        "status" => match nfc::last_read(&dev.dir) {
            Some(ack) => println!("NFC on; the last tag was read by {} ({}, pid {})", ack["app"].as_str().unwrap_or("?"), ack["session"].as_str().unwrap_or("?"), ack["pid"]),
            None => println!("NFC on (apps started since the phone's start read tags: x86sim nfc tap FILE)"),
        },
        x => bail!(exit::fail(2, format!("x86sim nfc: {x}? ({USAGE})"))),
    }
    Ok(0)
}
