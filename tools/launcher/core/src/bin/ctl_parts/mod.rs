//! `x86sim ctl <tool> ARGS`: the device-driving commands that the boot, the tests and scripts run (x86sim's own
//! commands run most of them in-process), one module each, and what they share
pub mod applesim;
pub mod audiorec;
pub mod bluetooth;
pub mod boot;
pub mod camera;
pub mod debug;
pub mod device;
pub mod devctl;
pub mod fb2png;
pub mod fbring;
pub mod fmrelay;
pub mod fpsmeter;
pub mod framecheck;
pub mod haptics;
pub mod jetsam;
pub mod limits;
pub mod mdnsresponder;
pub mod mksimdevice;
pub mod nfc;
pub mod pairs;
pub mod placement;
pub mod prefetch;
pub mod runtime;
pub mod saved;
pub mod simaudio;
pub mod simcam;
pub mod simctl;
pub mod simdevice;
pub mod simenv;
pub mod simtouch;
pub mod test;
pub mod xcresult;
pub mod xcrt;
pub mod xip;

use std::io::Write;
use std::sync::atomic::{AtomicI32, Ordering};

const TOOLS: &str = "boot, debug, simctl, simdevice, devctl, simtouch, fbring, fb2png, framecheck, fpsmeter, limits, saved, pairs, simenv, jetsam, simaudio, simcam, mdnsresponder, fmrelay, prefetch, placeapp, mkplacement, mksimdevice, device, applesim, runtime, test, xcresult, xcrt, xip";

pub fn main(mut a: Vec<String>) -> std::process::ExitCode {
    let tool = if a.is_empty() { String::new() } else { a.remove(0) };
    x86sim_core::log::init(&tool);
    let r = match tool.as_str() {
        "boot" => boot::main(a),
        "debug" => debug::main(a),
        "simctl" => simctl::main(a),
        "simdevice" => simdevice::main(a),
        "devctl" => devctl::main(a),
        "simtouch" => simtouch::main(a),
        "fbring" => fbring::main(a),
        "fb2png" => fb2png::main(a),
        "framecheck" => framecheck::main(a),
        "fpsmeter" => fpsmeter::main(a),
        "limits" => limits::main(a),
        "saved" => saved::main(a),
        "pairs" => pairs::main(a),
        "simenv" => simenv::main(a),
        "jetsam" => jetsam::main(a),
        "simaudio" => simaudio::main(a),
        "simcam" => simcam::main(a),
        "mdnsresponder" => mdnsresponder::main(a),
        "fmrelay" => fmrelay::main(a),
        "prefetch" => prefetch::main(a),
        "placeapp" => placement::placeapp(a),
        "mkplacement" => placement::mkplacement(a),
        "mksimdevice" => mksimdevice::main(a),
        "device" => device::main(a),
        "applesim" => applesim::main(a),
        "runtime" => runtime::main(a),
        "test" => test::main(a),
        "xcresult" => xcresult::main(a),
        "xcrt" => xcrt::main(a),
        "xip" => xip::main(a),
        "-h" | "--help" | "help" => {
            println!("usage: x86sim ctl <tool> [args...]\ntools: {TOOLS}");
            Ok(0)
        }
        t => Err(x86sim_core::exit::fail(2, format!("usage: x86sim ctl <tool> [args...] (unknown tool {t:?}; tools: {TOOLS})"))),
    };
    let code = x86sim_core::exit::report(r);
    let _ = std::io::stdout().flush();
    std::process::ExitCode::from(code as u8)
}

static SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_signal(sig: libc::c_int) {
    SIGNAL.store(sig, Ordering::SeqCst);
}

/// These signals end a follow / recording / test run cleanly instead of killing us: [`stopped`] says when one came
pub fn catch(sigs: &[libc::c_int]) {
    for &s in sigs {
        // SAFETY: the handler only stores an atomic
        unsafe { libc::signal(s, on_signal as *const () as libc::sighandler_t) };
    }
}

/// The signal caught (see [`catch`]), 0 while none came
pub fn signal() -> i32 {
    SIGNAL.load(Ordering::SeqCst)
}

pub fn stopped() -> bool {
    signal() != 0
}

/// clap's parse of a tool's arguments, `prog` its name in usage text (a usage error exits 2, help 0)
pub fn parse<T: clap::Parser>(prog: &str, args: Vec<String>) -> T {
    T::parse_from(std::iter::once(prog.to_string()).chain(args))
}

/// KEY=VALUE arguments (spaces around each trimmed; a key given twice: the last value)
pub fn kv_pairs(a: &[String]) -> anyhow::Result<std::collections::BTreeMap<String, String>> {
    a.iter().map(|kv| kv.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).ok_or_else(|| x86sim_core::exit::fail(2, format!("{kv}: KEY=VALUE expected")))).collect()
}
