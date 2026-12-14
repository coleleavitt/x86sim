//! x86sim bgtask: an app's BGTaskScheduler tasks run now, or expired (x86sim_core::bgtask, host/simbg).
use crate::x86sim_parts::args::flag;
use anyhow::{bail, Result};
use x86sim_core::{bgtask, features, instance::Instance, simctl::Dev};

pub const USAGE: &str = "  bgtask BUNDLEID IDENTIFIER [--expire] | bgtask BUNDLEID";

/// Background tasks are the device feature "bgtask" (features-def.json; off: none, as in Apple's simulator). Turning it
/// on takes effect at the device's next start, as for motion and bluetooth.
fn enable(inst: &Instance) -> Result<()> {
    if !features::load(&inst.dir).enabled(bgtask::FEATURE) {
        features::set(&inst.dir, bgtask::FEATURE, true)?;
        println!("{}: background tasks are now on for this phone, from its next start (x86sim restart)", inst.name);
    }
    Ok(())
}

pub fn run(inst: &Instance, mut args: Vec<String>) -> Result<()> {
    let expire = flag(&mut args, "--expire");
    let dev = Dev::of(inst);
    match args.as_slice() {
        [bundle] if !expire => {
            if !features::load(&inst.dir).enabled(bgtask::FEATURE) {
                println!("{}: the phone's bgtask feature is off: apps' background tasks fail as in Apple's simulator (x86sim bgtask BUNDLEID IDENTIFIER turns it on)", inst.name);
            }
            print!("{}", bgtask::status(&dev, bundle));
        }
        [bundle, identifier] => {
            enable(inst)?;
            let r = bgtask::run(&dev, bundle, identifier, expire)?;
            if expire {
                println!("{bundle}: {identifier}: expiration handler called");
            } else {
                let state = if r["state"].as_i64() == Some(0) { "in the foreground" } else { "in the background" };
                println!("{bundle}: {identifier} started ({}, pid {}, {state})", r["class"].as_str().unwrap_or("task"), r["pid"]);
            }
        }
        _ => bail!("usage:\n{USAGE}"),
    }
    Ok(())
}
