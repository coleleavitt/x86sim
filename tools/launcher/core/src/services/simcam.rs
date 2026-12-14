//! The phone's camera frames on Linux: `x86sim ctl simcam SOCKET DEVICE`, which the boot starts with the device
//! feature "camera" (crate::camera; libsimcam, host/simcam, in the device's apps). Apple's simulator has no camera.
//! The source is the device's camera.json (`x86sim camera set FILE | webcam [DEV] | off`): an image, a video (looped)
//! or a V4L2 webcam, decoded by ffmpeg at the size, pixel format, frame rate, turn and mirroring the guest asks for.
//! With no source there is no camera (the guest lists no device), as in Apple's simulator; a source change applies to
//! running streams within a second, and with none a running stream gets black frames. The protocol (one connection per
//! request: `info`, or `stream` and then frames with the QR reader's results) is docs/protocols/CAMERA.md.
//! `simcam.status` beside the socket (JSON, crate::camera::Status) says what streams and why a source failed.
use crate::camera::{config_path, is_image, load, Config, Status, StreamStatus};
use anyhow::{Context, Result};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tracing::{info, warn};

struct Server {
    dev: PathBuf,
    status_file: PathBuf,
    status: Mutex<Status>,
    next: AtomicU64,
}

impl Server {
    fn save_status(&self) {
        let s = self.status.lock().unwrap();
        let tmp = self.status_file.with_extension("status.tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(&*s).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.status_file);
        }
    }
    fn update(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status.lock().unwrap());
        self.save_status();
    }
}

pub fn run(socket: &Path, dev: &Path) -> Result<()> {
    let _ = std::fs::remove_file(socket);
    let l = UnixListener::bind(socket).with_context(|| format!("bind {}", socket.display()))?;
    let srv = Arc::new(Server { dev: dev.to_path_buf(), status_file: socket.with_file_name("simcam.status"), status: Mutex::new(Status::default()), next: AtomicU64::new(1) });
    srv.save_status();
    info!("listening on {} for {}", socket.display(), dev.display());
    for c in l.incoming() {
        let Ok(c) = c else { continue };
        let srv = srv.clone();
        std::thread::spawn(move || {
            if let Err(e) = handle(&srv, c) {
                info!("{e:#}");
            }
        });
    }
    Ok(())
}

fn handle(srv: &Arc<Server>, s: UnixStream) -> Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line)?;
    s.set_read_timeout(None)?;
    let w: Vec<&str> = line.split_whitespace().collect();
    let mut out = &s;
    match w.as_slice() {
        ["x86C", "1", "info"] => {
            let a = match load(&srv.dev) {
                Some(c) => format!("on {}\n", c.describe()),
                None => "off\n".into(),
            };
            out.write_all(a.as_bytes())?;
        }
        ["x86C", "1", "stream", w, h, fcc, fps, facing, rest @ ..] => {
            let rot = rest.first().and_then(|r| r.parse::<u32>().ok()).unwrap_or(0) % 360 / 90 * 90;
            let mirror = rest.get(1) == Some(&"1");
            let (Ok(w), Ok(h), Ok(fps)) = (w.parse::<u32>(), h.parse::<u32>(), fps.parse::<u32>()) else {
                out.write_all(b"err bad request\n")?;
                return Ok(());
            };
            let fmt = match *fcc {
                "420f" | "420v" | "BGRA" => fcc.to_string(),
                _ => {
                    out.write_all(b"err formats: 420v 420f BGRA\n")?;
                    return Ok(());
                }
            };
            let (w, h, fps) = (w.clamp(16, 4096) & !1, h.clamp(16, 4096) & !1, fps.clamp(1, 60));
            let Some(cfg) = load(&srv.dev) else {
                out.write_all(b"off\n")?;
                return Ok(());
            };
            out.write_all(format!("ok {w} {h} {fmt} {fps}\n").as_bytes())?;
            stream(srv, s, Shape { w, h, fmt, fps, front: *facing == "front", rot, mirror }, cfg)?;
        }
        _ => out.write_all(b"err unknown request\n")?,
    }
    Ok(())
}

#[derive(Clone)]
struct Shape {
    w: u32,
    h: u32,
    fmt: String,
    fps: u32,
    front: bool,
    /// the buffers' turn from the sensor's, degrees clockwise (0, 90, 180, 270), and mirroring
    rot: u32,
    mirror: bool,
}

impl Shape {
    fn bytes(&self) -> usize {
        let (w, h) = (self.w as usize, self.h as usize);
        if self.fmt == "BGRA" { w * h * 4 } else { w * h * 3 / 2 }
    }
    fn black(&self) -> Vec<u8> {
        let n = (self.w * self.h) as usize;
        match self.fmt.as_str() {
            "BGRA" => [0u8, 0, 0, 255].repeat(n),
            f => {
                let mut v = vec![if f == "420f" { 0 } else { 16 }; n];
                v.resize(n * 3 / 2, 128);
                v
            }
        }
    }
}

/// The latest frame from the producer; the sender takes each new one (a slow guest skips frames, never slows ffmpeg)
#[derive(Default)]
struct Slot {
    seq: u64,
    frame: Option<Arc<Vec<u8>>>,
    /// the QR reader's result, bumped when it changes
    meta: Option<(u64, String)>,
}

struct Shared {
    slot: Mutex<Slot>,
    cv: Condvar,
    stop: AtomicBool,
    child: Mutex<Option<Child>>,
}

fn stream(srv: &Arc<Server>, s: UnixStream, shape: Shape, cfg: Config) -> Result<()> {
    let id = srv.next.fetch_add(1, Ordering::Relaxed);
    let started = crate::services::now();
    srv.update(|st| {
        st.streams.push(StreamStatus { id, width: shape.w, height: shape.h, format: shape.fmt.clone(), fps: shape.fps, facing: if shape.front { "front" } else { "back" }.into(), frames: 0, source: cfg.describe(), started })
    });
    info!(id, w = shape.w, h = shape.h, fmt = %shape.fmt, fps = shape.fps, rot = shape.rot, mirror = shape.mirror, "stream from {}", cfg.describe());
    let sh = Arc::new(Shared { slot: Mutex::new(Slot::default()), cv: Condvar::new(), stop: AtomicBool::new(false), child: Mutex::new(None) });
    let prod = {
        let (sh, srv, shape) = (sh.clone(), srv.clone(), shape.clone());
        std::thread::spawn(move || produce(&srv, &sh, &shape, id))
    };
    let reader = {
        let (sh, srv, shape) = (sh.clone(), srv.clone(), shape.clone());
        std::thread::spawn(move || read_codes(&srv, &sh, &shape))
    };
    let r = send(srv, &sh, s, id);
    sh.stop.store(true, Ordering::Relaxed);
    if let Some(c) = sh.child.lock().unwrap().as_mut() {
        let _ = c.kill();
    }
    sh.cv.notify_all();
    let _ = prod.join();
    let _ = reader.join();
    // the QR reader's codes go with the last stream: nothing is in view while no session runs
    srv.update(|st| {
        st.streams.retain(|x| x.id != id);
        if st.streams.is_empty() {
            st.codes.clear();
        }
    });
    info!(id, "stream ended");
    r
}

fn send(srv: &Server, sh: &Shared, mut s: UnixStream, id: u64) -> Result<()> {
    let (mut last, mut last_meta, mut frames) = (0u64, 0u64, 0u64);
    let mut noted = Instant::now();
    loop {
        let (seq, frame, meta) = {
            let mut g = sh.slot.lock().unwrap();
            while g.seq == last && !sh.stop.load(Ordering::Relaxed) {
                g = sh.cv.wait_timeout(g, Duration::from_secs(1)).unwrap().0;
            }
            if sh.stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let meta = g.meta.as_ref().filter(|(n, _)| *n != last_meta).cloned();
            (g.seq, g.frame.clone(), meta)
        };
        last = seq;
        let Some(frame) = frame else { continue };
        let m = meta.as_ref().map(|(n, j)| {
            last_meta = *n;
            j.as_bytes()
        });
        let ml = m.map_or(0, |m| m.len());
        let mut hdr = Vec::with_capacity(24 + ml);
        hdr.extend_from_slice(b"x86F");
        hdr.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        hdr.extend_from_slice(&(ml as u32).to_le_bytes());
        hdr.extend_from_slice(&0u32.to_le_bytes());
        hdr.extend_from_slice(&seq.to_le_bytes());
        if let Some(m) = m {
            hdr.extend_from_slice(m);
        }
        if s.write_all(&hdr).and_then(|_| s.write_all(&frame)).is_err() {
            return Ok(());
        }
        frames += 1;
        if noted.elapsed() > Duration::from_secs(1) {
            noted = Instant::now();
            srv.update(|st| {
                if let Some(x) = st.streams.iter_mut().find(|x| x.id == id) {
                    x.frames = frames;
                }
            });
        }
    }
}

fn publish(sh: &Shared, frame: Vec<u8>) {
    let mut g = sh.slot.lock().unwrap();
    g.seq += 1;
    g.frame = Some(Arc::new(frame));
    drop(g);
    sh.cv.notify_all();
}

fn mtime(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// The ffmpeg command for a source at this shape: scaled to fill a portrait frame of the scene, cropped, turned into
/// the landscape sensor frame, then as the connection asks (rot degrees clockwise, mirrored)
pub fn ffmpeg_args(cfg: &Config, w: u32, h: u32, fmt: &str, fps: u32, rot: u32, mirror: bool) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin"].map(String::from).to_vec();
    match cfg.source.as_str() {
        "webcam" => {
            a.extend(["-f", "v4l2"].map(String::from));
            if let Some(sz) = &cfg.size {
                a.extend(["-video_size".into(), sz.clone()]);
            }
            a.extend(["-i".into(), cfg.path.clone()]);
        }
        _ if is_image(Path::new(&cfg.path)) => a.extend(["-re".into(), "-loop".into(), "1".into(), "-framerate".into(), fps.to_string(), "-i".into(), cfg.path.clone()]),
        _ => a.extend(["-re".into(), "-stream_loop".into(), "-1".into(), "-i".into(), cfg.path.clone()]),
    }
    // the scene upright in a portrait frame (the sensor's height x width), then a quarter turn counterclockwise into the
    // sensor's landscape frame and the connection's turn on top: rot - 90 degrees clockwise in all
    let range = if fmt == "420f" { ":out_range=full" } else if fmt == "420v" { ":out_range=tv" } else { "" };
    let pix = if fmt == "BGRA" { "bgra" } else { "nv12" };
    let (pw, ph) = if rot % 180 == 0 { (h, w) } else { (w, h) };
    let turn = match (rot + 270) % 360 {
        90 => ",transpose=1",
        180 => ",hflip,vflip",
        270 => ",transpose=2",
        _ => "",
    };
    let flip = if mirror { ",hflip" } else { "" };
    a.extend([
        "-an".into(),
        "-vf".into(),
        if cfg.fits() {
            format!("fps={fps},scale={pw}:{ph}:force_original_aspect_ratio=decrease{range},pad={pw}:{ph}:(ow-iw)/2:(oh-ih)/2:color=black{turn}{flip},format={pix}")
        } else {
            format!("fps={fps},scale={pw}:{ph}:force_original_aspect_ratio=increase{range},crop={pw}:{ph}{turn}{flip},format={pix}")
        },
        "-pix_fmt".into(),
        pix.into(),
        "-f".into(),
        "rawvideo".into(),
        "pipe:1".into(),
    ]);
    a
}

/// Runs ffmpeg for the configured source and publishes its frames; restarts it when camera.json changes or it ends
/// (a video loops by itself; an exit is a failure: black frames while it is retried); black frames with no source
fn produce(srv: &Server, sh: &Shared, shape: &Shape, id: u64) {
    let cfgp = config_path(&srv.dev);
    let size = shape.bytes();
    while !sh.stop.load(Ordering::Relaxed) {
        let seen = mtime(&cfgp);
        let Some(cfg) = load(&srv.dev) else {
            // no source (camera off while streaming): a black frame until one is set
            srv.update(|st| {
                if let Some(x) = st.streams.iter_mut().find(|x| x.id == id) {
                    x.source = "nothing (camera off: black frames)".into();
                }
            });
            publish(sh, shape.black());
            while !sh.stop.load(Ordering::Relaxed) && mtime(&cfgp) == seen {
                std::thread::sleep(Duration::from_millis(250));
            }
            continue;
        };
        srv.update(|st| {
            if let Some(x) = st.streams.iter_mut().find(|x| x.id == id) {
                x.source = cfg.describe();
            }
        });
        let args = ffmpeg_args(&cfg, shape.w, shape.h, &shape.fmt, shape.fps, shape.rot, shape.mirror);
        let child = Command::new("ffmpeg").args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                srv.update(|st| st.error = Some(format!("ffmpeg: {e}")));
                publish(sh, shape.black());
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
        };
        let mut out = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let errlog = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = BufReader::new(err).take(64 << 10).read_to_string(&mut s);
            s
        });
        *sh.child.lock().unwrap() = Some(child);
        let ended = AtomicBool::new(false);
        let t0 = Instant::now();
        let mut n = 0u64;
        std::thread::scope(|scope| {
            // a watcher ends ffmpeg (a child not yet waited for: its pid is still its own) when the source changes;
            // the reads below then end
            scope.spawn(|| {
                while !ended.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(300));
                    if mtime(&cfgp) != seen {
                        if let Some(c) = sh.child.lock().unwrap().as_mut() {
                            let _ = c.kill();
                        }
                        return;
                    }
                }
            });
            loop {
                let mut f = vec![0u8; size];
                if out.read_exact(&mut f).is_err() {
                    break;
                }
                n += 1;
                publish(sh, f);
            }
            ended.store(true, Ordering::Relaxed);
        });
        let mut c = sh.child.lock().unwrap().take();
        if let Some(c) = c.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let tail = errlog.join().unwrap_or_default();
        if sh.stop.load(Ordering::Relaxed) {
            break;
        }
        if mtime(&cfgp) == seen {
            // ffmpeg ended by itself: a bad file, a busy webcam
            let msg = format!("{}: ffmpeg ended after {n} frames ({:.1} s): {}", cfg.describe(), t0.elapsed().as_secs_f64(), tail.trim().lines().last().unwrap_or(""));
            warn!("{msg}");
            srv.update(|st| st.error = Some(msg));
            publish(sh, shape.black());
            std::thread::sleep(Duration::from_secs(2));
        } else {
            srv.update(|st| st.error = None);
        }
    }
}

/// The QR reader: the latest frame's luma every 200 ms (rqrr), the result published when it changes
fn read_codes(srv: &Server, sh: &Shared, shape: &Shape) {
    let mut last_seq = 0u64;
    let mut last = String::new();
    let mut n = 0u64;
    while !sh.stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
        let (seq, frame) = {
            let g = sh.slot.lock().unwrap();
            (g.seq, g.frame.clone())
        };
        let Some(frame) = frame.filter(|_| seq != last_seq) else { continue };
        last_seq = seq;
        let codes = decode_qr(&frame, shape.w as usize, shape.h as usize, shape.fmt == "BGRA");
        let json = serde_json::json!({ "codes": codes }).to_string();
        if json != last {
            last = json.clone();
            n += 1;
            let texts: Vec<String> = codes.iter().filter_map(|c| c["text"].as_str().map(String::from)).collect();
            srv.update(|st| st.codes = texts);
            sh.slot.lock().unwrap().meta = Some((n, json));
        }
    }
}

/// QR codes in a frame (NV12's Y plane, or BGRA's luma), with corners in the frame's pixels. Frames wider than 1280
/// are read at half size (the codes a camera reads are large enough).
pub fn decode_qr(frame: &[u8], w: usize, h: usize, bgra: bool) -> Vec<serde_json::Value> {
    let step = if w > 1280 { 2 } else { 1 };
    let (sw, shh) = (w / step, h / step);
    if sw == 0 || shh == 0 || frame.len() < if bgra { w * h * 4 } else { w * h } {
        return vec![];
    }
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(sw, shh, |x, y| {
        let (x, y) = (x * step, y * step);
        if bgra {
            let p = &frame[(y * w + x) * 4..];
            ((p[2] as u32 * 77 + p[1] as u32 * 150 + p[0] as u32 * 29) >> 8) as u8
        } else {
            frame[y * w + x]
        }
    });
    let mut out = vec![];
    for g in img.detect_grids() {
        if let Ok((meta, text)) = g.decode() {
            let corners: Vec<[i32; 2]> = g.bounds.iter().map(|p| [p.x * step as i32, p.y * step as i32]).collect();
            out.push(serde_json::json!({ "type": "qr", "text": text, "version": meta.version.0, "ecc": meta.ecc_level, "mask": meta.mask, "corners": corners }));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_turns_the_scene_into_the_landscape_sensor() {
        let c = Config { source: "file".into(), path: "/x/clip.mp4".into(), size: None, fit: None };
        let a = ffmpeg_args(&c, 1920, 1080, "420f", 30, 0, false).join(" ");
        assert!(a.contains("-re -stream_loop -1 -i /x/clip.mp4"), "{a}");
        assert!(a.contains("fps=30,scale=1080:1920:force_original_aspect_ratio=increase:out_range=full,crop=1080:1920,transpose=2,format=nv12"), "{a}");
        // a portrait video data output (videoRotationAngle 90): the scene comes upright; mirrored: flipped across
        let p = ffmpeg_args(&c, 1080, 1920, "420v", 30, 90, true).join(" ");
        assert!(p.contains("crop=1080:1920,hflip,format=nv12"), "{p}");
        assert!(ffmpeg_args(&c, 1920, 1080, "BGRA", 30, 180, false).join(" ").contains("crop=1080:1920,transpose=1,format=bgra"));
        assert!(ffmpeg_args(&c, 1080, 1920, "BGRA", 30, 270, false).join(" ").contains("crop=1080:1920,hflip,vflip,format=bgra"));
        let i = Config { source: "file".into(), path: "/x/code.PNG".into(), size: None, fit: None };
        let ia = ffmpeg_args(&i, 640, 480, "BGRA", 15, 0, false).join(" ");
        assert!(ia.contains("-loop 1 -framerate 15 -i /x/code.PNG"), "{ia}");
        // an image is shown whole: letterboxed, not cropped
        assert!(ia.contains("force_original_aspect_ratio=decrease,pad=480:640:(ow-iw)/2:(oh-ih)/2:color=black,transpose=2"), "{ia}");
        let w = Config { source: "webcam".into(), path: "/dev/video0".into(), size: Some("1280x720".into()), fit: None };
        assert!(ffmpeg_args(&w, 640, 480, "420v", 30, 0, false).join(" ").contains("-f v4l2 -video_size 1280x720 -i /dev/video0"));
    }

    #[test]
    fn frame_sizes() {
        let s = Shape { w: 1920, h: 1080, fmt: "420v".into(), fps: 30, front: false, rot: 0, mirror: false };
        assert_eq!(s.bytes(), 1920 * 1080 * 3 / 2);
        assert_eq!(s.black().len(), s.bytes());
        assert_eq!(s.black()[0], 16);
        let b = Shape { fmt: "BGRA".into(), ..s };
        assert_eq!(b.black().len(), 1920 * 1080 * 4);
    }

    #[test]
    fn reads_a_qr_code() {
        // a code drawn by the qrcode crate (the hub's share QR), 4 pixels a module, on white
        let code = qrcode::QrCode::new(b"https://x86sim.example/camera").unwrap();
        let n = code.width();
        let (w, h) = (n * 4 + 64, n * 4 + 64);
        let mut y = vec![235u8; w * h * 3 / 2];
        for r in 0..n {
            for c in 0..n {
                if code[(c, r)] == qrcode::Color::Dark {
                    for dy in 0..4 {
                        for dx in 0..4 {
                            y[(32 + r * 4 + dy) * w + 32 + c * 4 + dx] = 16;
                        }
                    }
                }
            }
        }
        let codes = decode_qr(&y, w, h, false);
        assert_eq!(codes.len(), 1);
        assert_eq!(codes[0]["text"], "https://x86sim.example/camera");
        assert_eq!(codes[0]["corners"].as_array().unwrap().len(), 4);
    }
}
