//! x86sim ctl simcam SOCKET DEVICE: the phone's camera frames (core services/simcam.rs; the boot starts it with the
//! device feature "camera")
use anyhow::{Context, Result};
use std::path::PathBuf;

#[derive(clap::Parser)]
struct Args {
    socket: PathBuf,
    device: PathBuf,
}

pub fn main(a: Vec<String>) -> Result<i32> {
    let a: Args = super::parse("x86sim ctl simcam", a);
    x86sim_core::services::simcam::run(&a.socket, &a.device).with_context(|| a.socket.display().to_string())?;
    Ok(0)
}
