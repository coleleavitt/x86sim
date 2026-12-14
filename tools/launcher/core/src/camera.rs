//! The virtual camera of a device (x86sim camera; host/simcam, docs/protocols/CAMERA.md). Apple's simulator has no
//! camera. With the device feature "camera" (off by default) libsimcam shows a third-party app a back and a front
//! camera while a source is set, and none (as Apple's simulator) while it is off. The source is `<device>/camera.json`:
//! an image (a still scene, shown whole), a video (looped, filling the frame) or a V4L2 webcam, which the boot's frame
//! server (services/simcam.rs) decodes with ffmpeg. It applies to the next capture session, and within a second to a
//! running one.
use crate::{exit, features, instance::Instance};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What `x86sim camera` set: <device>/camera.json
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// "file" (an image or a video) or "webcam" (a V4L2 device)
    pub source: String,
    pub path: String,
    /// a webcam's capture size (WxH), when not its default
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    /// the whole source in view (letterboxed) rather than filling the frame (cropped); default: an image fits, a video
    /// or a webcam fills
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<bool>,
}

impl Config {
    pub fn fits(&self) -> bool {
        self.fit.unwrap_or(self.source != "webcam" && is_image(Path::new(&self.path)))
    }
    pub fn describe(&self) -> String {
        match self.source.as_str() {
            "webcam" => format!("webcam {}", self.path),
            _ if is_image(Path::new(&self.path)) => format!("image {}", self.path),
            _ => format!("video {}", self.path),
        }
    }
}

pub fn config_path(dev: &Path) -> PathBuf {
    dev.join("camera.json")
}

/// The source set, None for none (no camera)
pub fn load(dev: &Path) -> Option<Config> {
    serde_json::from_slice(&std::fs::read(config_path(dev)).ok()?).ok()
}

/// Writes camera.json whole (a rename), so the frame server, which polls its time, never reads half of it
fn save(dev: &Path, c: &Config) -> Result<()> {
    let p = config_path(dev);
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(c)?).with_context(|| tmp.display().to_string())?;
    std::fs::rename(&tmp, &p)?;
    Ok(())
}

/// a still image (ffmpeg loops it at the frame rate) rather than a video (looped at its own rate)
pub fn is_image(p: &Path) -> bool {
    let e = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    ["png", "jpg", "jpeg", "bmp", "tif", "tiff", "webp", "heic", "heif", "avif", "ppm", "pgm", "jxl"].contains(&e.as_str())
}

/// The frame server's socket (the boot's `x86sim ctl simcam`; X86SIM_CAMERA_SOCKET in the device)
pub fn socket(state: &Path) -> PathBuf {
    crate::rundir::sockets(state).join("simcam.sock")
}

/// One stream as the status file shows it
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StreamStatus {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub fps: u32,
    pub facing: String,
    pub frames: u64,
    pub source: String,
    pub started: f64,
}

/// What the frame server does now: simcam.status beside its socket
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Status {
    pub streams: Vec<StreamStatus>,
    /// the last source that failed and ffmpeg's last words
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// the QR reader's last result
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub codes: Vec<String>,
}

pub fn status_path(state: &Path) -> PathBuf {
    socket(state).with_file_name("simcam.status")
}

/// The camera is the device feature "camera" (features-def.json; off: none, as in Apple's simulator), which a source
/// turns on: from the device's next start. A note saying so when it was off.
fn enable(inst: &Instance) -> Result<Option<String>> {
    if features::load(&inst.dir).enabled("camera") {
        return Ok(None);
    }
    features::set(&inst.dir, "camera", true)?;
    Ok(Some(format!("{}: the camera is now on for this phone, from its next start (x86sim restart)", inst.name)))
}

fn ios_only(inst: &Instance) -> Result<()> {
    if inst.platform != "ios" {
        bail!(exit::fail(1, format!("{}: the virtual camera is for iPhone and iPad only ({} has no build of it)", inst.name, inst.ios)));
    }
    Ok(())
}

/// `set FILE`: an image or a video ffmpeg reads; what it is, and the feature note
pub fn set_file(inst: &Instance, file: &Path, fit: Option<bool>) -> Result<Vec<String>> {
    ios_only(inst)?;
    let p = std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf());
    if !p.is_file() {
        bail!(exit::fail(1, format!("{}: no such file", p.display())));
    }
    let what = probe(&p)?;
    let c = Config { source: "file".into(), path: p.display().to_string(), size: None, fit };
    save(&inst.dir, &c)?;
    Ok([Some(format!("{}: camera is {} ({what})", inst.name, c.describe())), enable(inst)?].into_iter().flatten().collect())
}

/// `webcam [DEV] [--size WxH]`: a V4L2 device of the host
pub fn set_webcam(inst: &Instance, dev: &str, size: Option<String>, fit: Option<bool>) -> Result<Vec<String>> {
    ios_only(inst)?;
    if let Some(s) = &size {
        if s.split_once('x').and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))).is_none() {
            bail!(exit::fail(2, format!("--size {s}: WxH, e.g. 1280x720")));
        }
    }
    std::fs::File::open(dev).map_err(|e| exit::fail(1, format!("{dev}: {e}")))?;
    let c = Config { source: "webcam".into(), path: dev.to_string(), size, fit };
    save(&inst.dir, &c)?;
    Ok([Some(format!("{}: camera is {}", inst.name, c.describe())), enable(inst)?].into_iter().flatten().collect())
}

/// `off`: no source, so no camera (a running capture session gets black frames)
pub fn off(inst: &Instance) -> Result<String> {
    match std::fs::remove_file(config_path(&inst.dir)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    Ok(format!("{}: no camera (as in Apple's simulator)", inst.name))
}

/// `status`: the source, what streams to the phone now and the QR codes in view
pub fn status(inst: &Instance) -> Vec<String> {
    if !features::load(&inst.dir).enabled("camera") {
        return vec![format!("{}: the phone's camera feature is off: apps have no camera (set or webcam turns it on)", inst.name)];
    }
    let mut out = vec![match load(&inst.dir) {
        Some(c) => format!("{}: camera is {}", inst.name, c.describe()),
        None => format!("{}: no camera (x86sim camera set FILE | webcam)", inst.name),
    }];
    let st: Option<Status> = std::fs::read(status_path(&inst.state_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let Some(st) = st.filter(|_| socket(&inst.state_dir).exists()) else {
        out.push("frame server: not running (the phone is off, or started before the camera feature was on: x86sim restart)".into());
        return out;
    };
    if st.streams.is_empty() {
        out.push("streaming: nothing (no capture session runs)".into());
    }
    for s in &st.streams {
        let age = crate::services::now() - s.started;
        out.push(format!("streaming: {}x{} {} {} fps, {} camera, {} frames in {age:.0} s, from {}", s.width, s.height, s.format, s.fps, s.facing, s.frames, s.source));
    }
    if !st.codes.is_empty() {
        out.push(format!("QR codes in view: {}", st.codes.join(" | ")));
    }
    if let Some(e) = &st.error {
        out.push(format!("last error: {e}"));
    }
    out
}

/// What ffprobe makes of the file: its first video stream's codec and size, or why it is no image or video
fn probe(p: &Path) -> Result<String> {
    let o = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height,codec_name", "-of", "csv=p=0"])
        .arg(p)
        .output()
        .context("ffprobe (the camera needs ffmpeg installed)")?;
    let s = String::from_utf8_lossy(&o.stdout);
    let line = s.lines().next().unwrap_or("").trim().to_string();
    if !o.status.success() || line.is_empty() {
        bail!(exit::fail(1, format!("{}: not an image or a video ffmpeg reads: {}", p.display(), String::from_utf8_lossy(&o.stderr).trim())));
    }
    let f: Vec<&str> = line.split(',').collect();
    Ok(match f.as_slice() {
        [c, w, h, ..] => format!("{c} {w}x{h}"),
        _ => line,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_fits_a_video_fills() {
        let v = Config { source: "file".into(), path: "/x/clip.mp4".into(), size: None, fit: None };
        assert!(!v.fits() && v.describe() == "video /x/clip.mp4");
        let i = Config { path: "/x/code.PNG".into(), ..v.clone() };
        assert!(i.fits() && i.describe() == "image /x/code.PNG");
        assert!(!Config { fit: Some(false), ..i }.fits());
        let w = Config { source: "webcam".into(), path: "/dev/video0".into(), size: None, fit: None };
        assert!(!w.fits() && w.describe() == "webcam /dev/video0");
    }
}
