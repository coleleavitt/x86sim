//! x86sim ctl camera: `x86sim camera`, the device's virtual camera (core camera.rs; the boot's frame server
//! services/simcam.rs; libsimcam, host/simcam, in its apps). Apple's simulator has none; with the device feature
//! "camera", which `set` and `webcam` turn on, apps see a back and a front camera while a source is set:
//!   set FILE [--fit|--fill]       an image (a still scene, shown whole) or a video (looped, filling the frame)
//!   webcam [/dev/videoN] [--size WxH]  the host's V4L2 webcam
//!   off                           no camera
//!   status                        the source, what streams to the phone now and the QR codes in view
use anyhow::{bail, Result};
use std::path::Path;
use x86sim_core::{camera, exit};

const USAGE: &str = "x86sim camera [PHONE] set FILE [--fit|--fill] | webcam [/dev/videoN] [--size WxH] [--fit|--fill] | off | status";

pub fn main(a: Vec<String>) -> Result<i32> {
    let inst = x86sim_core::instance::load(&x86sim_core::devlife::configured_device());
    // --fit / --fill (the last one given), else the source's default
    let fit = a.iter().rev().find_map(|x| match x.as_str() {
        "--fit" => Some(true),
        "--fill" => Some(false),
        _ => None,
    });
    let lines = match a.first().map(String::as_str) {
        Some("set") => {
            let Some(f) = a[1..].iter().find(|x| !x.starts_with("--")) else { bail!(exit::fail(2, USAGE)) };
            camera::set_file(&inst, Path::new(f), fit)?
        }
        Some("webcam") => {
            let (mut dev, mut size) = ("/dev/video0".to_string(), None);
            let mut it = a[1..].iter();
            while let Some(x) = it.next() {
                match x.as_str() {
                    "--size" => size = Some(it.next().cloned().ok_or_else(|| exit::fail(2, USAGE))?),
                    "--fit" | "--fill" => {}
                    o if !o.starts_with('-') => dev = o.to_string(),
                    o => bail!(exit::fail(2, format!("x86sim camera webcam: {o}? ({USAGE})"))),
                }
            }
            camera::set_webcam(&inst, &dev, size, fit)?
        }
        Some("off") => vec![camera::off(&inst)?],
        Some("status") | None => camera::status(&inst),
        _ => bail!(exit::fail(2, USAGE)),
    };
    for l in lines {
        println!("{l}");
    }
    Ok(0)
}
