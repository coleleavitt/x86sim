//! x86sim ctl alarmkit: `x86sim alarmkit status | reset BUNDLEID`, the phone's AlarmKit permissions. AlarmKit (mobiletimerd's
//! AlarmKitCore) asks each app once and keeps the answer in Core Data: ZAKCDAUTHORIZATION in
//! <data>/Containers/Shared/SystemGroup/<id>/Library/local.sqlite. Like Apple's simulator, x86Sim refuses the prompt
//! unless SpringBoard runs with X86SIM_ALARMKIT=1 (X86SIM_JOBENV="com.apple.SpringBoard:X86SIM_ALARMKIT=1"), and an app
//! refused then keeps "denied": `reset BUNDLEID` forgets it so the next requestAuthorization() prompts again. The phone
//! must be off for reset (mobiletimerd keeps the store open and caches it).
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use x86sim_core::exit;
use x86sim_core::simctl::Dev;

const USAGE: &str = "x86sim alarmkit status | reset BUNDLEID";

/// mobiletimerd's store: the SystemGroup container whose Library/local.sqlite has the AlarmKit tables
fn store(dev: &Dev) -> Option<PathBuf> {
    let groups = dev.data().join("Containers/Shared/SystemGroup");
    std::fs::read_dir(groups).ok()?.flatten().map(|e| e.path().join("Library/local.sqlite")).find(|p| {
        p.exists()
            && rusqlite::Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .and_then(|c| c.query_row("SELECT count(*) FROM sqlite_master WHERE name = 'ZAKCDAUTHORIZATION'", [], |r| r.get::<_, i64>(0)))
                .map(|n| n > 0)
                .unwrap_or(false)
    })
}

fn state(n: i64) -> &'static str {
    match n {
        0 => "not determined",
        1 => "denied",
        2 => "authorized",
        _ => "?",
    }
}

pub fn main(a: Vec<String>) -> Result<i32> {
    let dev = Dev::configured();
    let Some(db) = store(&dev) else {
        println!("no AlarmKit store yet (mobiletimerd creates it at the first AlarmKit request)");
        return Ok(0);
    };
    match a.first().map(String::as_str) {
        None | Some("status") => {
            let c = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let mut q = c.prepare("SELECT ZBUNDLEID, ZSTATUS FROM ZAKCDAUTHORIZATION ORDER BY ZBUNDLEID")?;
            let rows: Vec<(String, i64)> = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
            let alarms: i64 = c.query_row("SELECT count(*) FROM ZAKCDALARM", [], |r| r.get(0)).unwrap_or(0);
            if rows.is_empty() {
                println!("no app has asked for AlarmKit yet");
            }
            for (b, s) in rows {
                println!("{b}: {}", state(s));
            }
            println!("{alarms} alarm(s) scheduled");
            Ok(0)
        }
        Some("reset") => {
            let Some(bundle) = a.get(1) else { bail!(exit::fail(2, USAGE)) };
            if x86sim_core::devlife::running(&dev.dir) {
                bail!(exit::fail(1, "x86sim alarmkit reset: stop the phone first (mobiletimerd keeps the store open)"));
            }
            reset(&db, bundle)
        }
        Some(x) => bail!(exit::fail(2, format!("x86sim alarmkit: {x}? ({USAGE})"))),
    }
}

fn reset(db: &Path, bundle: &str) -> Result<i32> {
    let c = rusqlite::Connection::open(db).with_context(|| db.display().to_string())?;
    let n = c.execute("DELETE FROM ZAKCDAUTHORIZATION WHERE ZBUNDLEID = ?1", [bundle])?;
    println!("{bundle}: {}", if n > 0 { "forgotten (AlarmKit asks again)" } else { "had no AlarmKit answer" });
    Ok(0)
}
