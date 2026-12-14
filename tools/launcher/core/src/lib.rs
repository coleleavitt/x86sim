//! x86Sim launcher core: the chunked AOT image (static discovery, incremental builds driven through libarm64jit's
//! builder), per-device feature toggles and sim control. Shared by the `x86sim aot` CLI, the `x86sim mcp` server and
//! hub (`x86sim serve`).
/// Bytes as lowercase hex
pub fn hex(b: &[u8]) -> String {
    use std::fmt::Write;
    b.iter().fold(String::with_capacity(b.len() * 2), |mut s, x| {
        let _ = write!(s, "{x:02x}");
        s
    })
}

pub mod aar;
pub mod account;
pub mod aot;
pub mod ax;
/// cancelling a call under way (MCP notifications/cancelled)
pub mod cachefw;
pub mod cancel;
pub mod axact;
/// Accessibility Inspector: properties, element at a point, accessibility actions; the audit
pub mod axaudit;
/// VoiceOver preferences left on by automation (XCUIDevice's voiceOverService), cleared at boot and on pool release
pub mod axreset;
pub mod axinspect;
pub mod boot;
pub mod bootwatch;
/// The virtual camera (host/simcam): its source (an image, a video, a webcam) and what streams to the phone
pub mod camera;
// ---- captures: a device's screen, last seconds, snapshot and logs in one folder (x86sim capture, sim_capture) ----
pub mod capture;
pub mod appcache;
pub mod apps;
pub mod appstate;
pub mod desktop;
/// Xcode's 3D device models (the iPhone Duo's), read from the user's own Xcode.xip
pub mod applesim;
pub mod devicemodel;
pub mod devicetypes;
/// x86sim debug: LLDB on an app in a phone (the stub in libarm64jit; the MCP session through lldb-dap)
pub mod debug;
pub mod dev;
pub mod devlife;
/// simctl's device settings and lifecycle (ui, status_bar, pasteboard, locale, erase, clone, app logs): x86sim ctl devctl
pub mod devctl;
pub mod devices;
pub mod devapp;
pub mod devdelete;
pub mod discover;
pub mod dyldcache;
/// a command's failure with its exit status (x86sim ctl)
pub mod exit;
pub mod features;
pub mod framecheck;
pub mod gpu;
pub mod health;
pub mod hid;
pub mod host;
pub mod hostcheck;
/// Screen compare: a device's screen or a PNG against a baseline, with tolerance, threshold and masks
pub mod compare;
/// the configuration cli/lib/config.sh settles
pub mod config;
pub mod hot;
pub mod instance;
pub mod jitconf;
pub mod json;
pub mod limits;
/// SpringBoard liveness: a phone whose shell stopped answering is "hung"
pub mod liveness;
pub mod documents;
pub mod key;
pub mod keymap;
/// simctl diagnose's archive
pub mod diagnose;
pub mod log;
pub mod logs;
/// Watch / iPhone pairs (simctl pair): together boots, pending changes, a new watch for a phone
pub mod pairs;
/// The AOT placement table of a device's apps (placeapp, mkplacement)
pub mod placement;
pub mod pool;
pub mod queue;
pub mod procs;
/// Permission prompts answered from the screen's text (x86sim dismiss)
pub mod prompts;
pub mod profile;
pub mod record;
pub mod macho;
/// Screenshots that point at elements: marks (outlines with refs), one element cropped
pub mod marks;
pub mod mksimdevice;
/// CoreMotion's sensors for apps (host/simmotion): constant samples and recordings apps read
pub mod motion;
/// Background work for apps (host/simbg): BGTaskScheduler tasks on demand, content-available pushes
pub mod bgtask;
/// Network capture of native apps (host/simnet): records, capture on / off, mocks
pub mod net;
/// NFC tag reading with virtual tags for apps (libsimshim's simshim_nfc.c): taps, NDEF records
pub mod nfc;
/// Text in pixels: OCR of frames (snapshot ocr=true, views with no elements)
pub mod ocr;
pub mod oom;
/// Pausing a running device: its scope's cgroup frozen (no CPU, memory kept), thawed to resume
pub mod pause;
/// host/openurl's queue: URLs to open, requests and their answers (simctl / devctl), os_log files
pub mod openurl;
pub mod ring;
/// Web Inspector: Safari and WKWebView pages over webinspectord (RWI)
pub mod rwi;
pub mod repath;
pub mod rtdelete;
pub mod runtimefetch;
pub mod rundir;
pub mod saved;
/// x86sim test: XCTest / XCUITest / Swift Testing runs in a device, as xcodebuild test-without-building; the .xcresult
pub mod xctest;
/// the services a phone's boot starts (jetsam, simaudio, mdnsresponder, fmrelay, prefetch): x86sim ctl <tool>
pub mod services;
pub mod setup;
pub mod simenv;
/// Share: phones in a browser (x86sim serve)
pub mod share;
pub mod sim;
/// simctl's developer commands for a device (x86sim ctl simctl): host/openurl requests, apps, the screen, spawn
pub mod simctl;
/// the Swift toolchain's lldb set up for x86sim debug
pub mod swiftlldb;
/// simctl getenv / logverbose / upgrade / monitor / darwinup for a device (x86sim ctl simdevice)
pub mod simdevice;
pub mod update;
pub mod xip;
