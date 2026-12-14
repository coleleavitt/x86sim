//! The host-side services a phone's boot starts (the boot, `x86sim ctl <tool>`), each one long-running process
//! with threads and blocking sockets.
pub mod dns;
pub mod fmrelay;
pub mod jetsam;
pub mod mdns;
pub mod mdnsnet;
pub mod prefetch;
pub mod simaudio;
pub mod simcam;

use std::process::{Child, ExitStatus};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// seconds since the epoch
pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// the local time now as HH:MM:SS, for log lines
pub fn hms() -> String {
    crate::capture::local_time(now())[11..].to_string()
}

fn realpath(p: &str) -> String {
    crate::devlife::realpath(p.as_ref()).to_string_lossy().into_owned()
}

/// the child's exit status if it ends within `d`
pub fn wait_timeout(c: &mut Child, d: Duration) -> Option<ExitStatus> {
    let t0 = Instant::now();
    loop {
        match c.try_wait() {
            Ok(Some(s)) => return Some(s),
            Ok(None) if t0.elapsed() < d => std::thread::sleep(Duration::from_millis(10)),
            _ => return None,
        }
    }
}
