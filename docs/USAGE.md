# Using x86Sim

The hub (x86Sim's window), the `x86sim` command line, device builds, the device pool and sharing devices. For agents
see [AGENT-TOOLS.md](AGENT-TOOLS.md); for tests and accessibility [TESTING.md](TESTING.md); for LLDB, profiling and
Web Inspector [DEBUGGING.md](DEBUGGING.md); for building apps [BUILDING-APPS.md](BUILDING-APPS.md).

## The hub

The hub is x86Sim's window: a web page served by `x86sim serve` on this machine (127.0.0.1:7380), opened in an app
window of its own. The AppImage opens it (no command, or its app menu entry), and so does `x86sim open [PAGE|DEVICE]`
(PAGE: `versions`, `aot`, `settings`, `setup`, `develop`); either starts the server when it is not running. The app
window is a Chromium-family browser's (`--app`, a profile of its own in `~/.local/share/x86sim/app-window`; the first
of chromium, google-chrome, brave, edge, vivaldi, or `X86SIM_BROWSER`), so the browser keeps none of its shortcuts
there: Ctrl+W, Ctrl+T, F5, F11 and the like reach the device. Without one the page opens in the default browser.
The same page works from any browser (`http://127.0.0.1:7380`), over SSH port forwarding, and through a share link.
Its pages:

- **Devices**: search, device type and sort over every device, then one row per device in groups: each pool, Standalone
  (running, in no pool) and Offline (off, in no pool). A row has the device's state, model and OS, memory, CPU and GPU
  while it runs, Open, Start or Stop, and a ⋯ menu to restart, pause or resume, park or keep, open it in a window of
  its own, rename, clone, erase or remove it. Drop an .app, .ipa or .xcarchive on a running device's row to install
  it. **Running** keeps to the devices that are on; **Table** shows every device as one table instead of the groups
  (state, model, memory, CPU, OS and uptime as the width allows; a pool's member keeps to Open there, its pool's
  controls are in the list). Both are remembered in this browser. A device's page has its screen and buttons, its feature toggles, memory, CPU and processes, and its logs
  (copied or saved).
  Its Simulate section sets appearance, text size, Increase Contrast, fidelity and the hardware keyboard, and erases
  or clones the device. Location sets the simulated location (as `x86sim location`): a place (latitude, longitude, or a
  map link with it), one of Apple's scenarios, or a route between places at a speed. Further folds hold Share, Web
  Inspector, Network (an app's requests), Accessibility, a CPU profile, sound and the stream's quality; Advanced has
  the device's boot settings (graphics, background services, memory cap, GPU helper sharing, extra environment), its
  paths and ids, and app install. The overview says which
  GPU a running device renders on and whether its GPU buffers are shared or copied
  ([METAL.md](METAL.md#how-buffers-reach-the-gpu)). Screenshots and recordings are saved by the browser.
- **Screens**: a device is drawn with a plain bezel and the corner radius of its device type. An iPhone Duo shows
  both screens; its hinge button opens the hinge panel (a slider from closed to flat, and the poses). With Apple's 3D
  model of the Duo on this computer it is drawn in 3D, the hinge following the slider; the model comes from your own
  Xcode.xip (`x86sim account download-xcode` or `x86sim dev setup sdk --xip` put it in
  `~/.local/share/x86sim/devicemodels`) and is never shipped. Without it the Duo is shown flat: the screen in use
  (the outer one closed, the inner one open past 85°), the hinge panel and poses the same.
- **Versions**: the runtimes on this computer and those available from Apple, with each download's progress. Delete
  removes an installed version: only its files, or also its pre-translated code and caches. Devices that use it are
  listed, and a running one has to be stopped first.
- **Pre-translate**: build or update the ahead-of-time image for a runtime (picked from a list grouped by platform),
  and see what it takes on disk. While the hub is in use (a page of it open in the last 10 minutes) it keeps the
  images up to date by itself (Options > Automatic off: only when you press Start or Update). A chunk whose build
  failed because of the host (no socket, no disk space, Darling gone) is retried by the next update, and an update
  where many chunks failed keeps the previous image rather than a much smaller one. `x86sim aot status` and
  `x86sim check` warn when an image holds far fewer chunks than it should; a boot then updates it.
- **Settings**: appearance (System, Dark or Light), the Apple Account (Apple's SDK terms, then the sign-in; Develop's
  Download Xcode asks for both when needed)
  ([BUILDING-APPS.md](BUILDING-APPS.md#apple-account); in this machine's own browser only), updates (AppImage), GPU
  helpers and disk use.
- **Setup**: the first-run steps, which stay available afterwards as a check of the computer.
- **Develop**: the app toolchain (see [Building and shipping apps](BUILDING-APPS.md)): what is installed, and
  install / repair for each piece.

Each device pool (see [Device pool](#device-pool)) is a group of its own, with its actions; a filter that leaves a
group empty hides it. A watch-only or drive link shows Running and Offline.

The hub has no keyboard shortcuts of its own: the keyboard goes to the device's screen once you click it, and
otherwise to the browser (Tab, Enter, Esc in dialogs). Closing the window leaves running devices (and the hub)
running; `x86sim serve stop` stops the hub.

## Command line

`x86sim` follows `xcrun simctl` where there is an equivalent. From the AppImage it is
`./x86sim-*.AppImage <command>` (or `./x86sim-*.AppImage x86sim <command>`); in a checkout it is `cli/x86sim`. For a plain
`x86sim` on PATH, link the stable name the AppImage keeps pointed at itself, so updates do not break it:
`ln -s ~/.local/share/x86sim/x86sim.AppImage ~/.local/bin/x86sim`.

```sh
x86sim update --check --json                  # AppImage only: exit 3 when a newer release is available
x86sim update                                 # install it and list the phones to restart

x86sim device models                          # the models a device can be
x86sim device create --model "iPhone 17 Pro" work
x86sim runtime list all                       # runtimes in Apple's catalogue
x86sim runtime delete 24K150 --dry-run        # what deleting a version frees (--all: its caches too)
x86sim device delete work --stop              # the device's folder, state, prefix and frame ring
x86sim device prune --dry-run                 # LaunchAngels and work folders left by devices deleted by hand
x86sim gpu work list                          # the host's GPUs and the one this device renders on
x86sim gpu work set amd                       # auto | cpu | a GPU by name, id or list index; at the next start

x86sim install MyApp.app                      # an arm64 iOS-simulator build
x86sim install MyApp.ipa                      # or a device build: .ipa, .xcarchive, device .app
x86sim launch --console com.example.myapp -arg value
x86sim terminate com.example.myapp
x86sim listapps --json
x86sim get_app_container com.example.myapp data

x86sim openurl https://example.com
x86sim push com.example.myapp payload.json    # simulated remote notification
x86sim privacy grant alarmkit com.example.myapp   # as simctl privacy; alarmkit also (Apple's simctl has no such service)
x86sim location set 48.8584,2.2945            # also: routes and scenarios
x86sim addmedia photo.jpg clip.mov
x86sim camera set clip.mp4                    # the virtual camera (device feature "camera"): an image, a looped video
x86sim log stream --process mobiletimerd --match AlarmKit   # any process's os_log, live (the phone's own log stream)
x86sim log show --process SpringBoard --last 5m             # what logd stored; --app BUNDLEID, --level debug, --style
x86sim log stream --app com.example.myapp                   # the app relaunched with its os_log formatted into a file
x86sim logs com.example.myapp                 # its os_log and last crash report, symbolicated
x86sim logs com.example.myapp --translator 200 --grep suspend:   # and its translator log's matching lines
x86sim app-state com.example.myapp            # running? foreground / background / suspended, memory, last exit
x86sim net work capture com.example.myapp on --relaunch   # its network requests: net log, net show ID, net mock

x86sim ui appearance dark                     # also: content_size, increase_contrast, reduce_motion, ...
x86sim status_bar override --time 9:41 --batteryLevel 100 --batteryState charged --cellularBars 4 --wifiBars 3
x86sim pbcopy "text"                          # pbpaste; --host: the Linux clipboard; pbsync keeps both the same
x86sim locale --language fr-CA --locale fr_CA # also: timezone Europe/Paris, keychain reset
                                              # (a new language restarts SpringBoard, as Apple's: locale waits for it)
x86sim fidelity fast                          # 3x iPhone at 2x + reduced effects (high: native)
x86sim erase work                             # back to new; clone work work2 copies it (device off)
x86sim pair my-watch work                     # as simctl pair (prints the pair); unpair, pair_activate, list pairs
x86sim pair_set PAIR --together off           # start / stop the pair's devices apart (default: together)

x86sim tap 200 400                            # also: swipe, pinch, type, key, home, lock, crown
x86sim --phone work snapshot                  # the screen as text (AGENT-TOOLS.md); --phone on any command
x86sim screenshot shot.png
x86sim io recordVideo --secs 10 out.mp4       # NVENC if it works, else x264; X86SIM_RECORD_ENCODER=<encoder>
x86sim record start out.mp4                   # in the background; record stop finishes the file
x86sim audio record --secs 5 out.wav          # what the phone plays, as a WAV: peak, RMS, where there was sound
x86sim audio record start out.wav             # in the background; audio record stop finishes the WAV
x86sim bluetooth add heart.json               # a virtual Bluetooth LE peripheral apps can scan, connect to and read
x86sim bluetooth notify HeartSim 2A37 0050    # a notification to the apps subscribed to that characteristic
x86sim motion set landscapeleft               # what apps' CMMotionManager reads: held in an attitude, or play a recording
x86sim bgtask com.example.app com.example.app.refresh   # run an app's BGAppRefreshTask / BGProcessingTask now
x86sim nfc tap tag.json                       # a virtual NFC tag held to the phone: the app's reader session reads it
x86sim account status                         # the Apple Account sign-in (Xcode downloads, signing)
```

`x86sim help` lists every command; `--phone NAME` (a name, folder or path) before a command picks the device, and
most simctl-style commands also take it as their first argument. `x86sim aot`
(`./x86sim-*.AppImage aot`) starts and stops devices (`x86sim aot --device work sim start|stop|restart`, `sim status`
lists them), edits feature sets and builds the pre-translated image from a terminal.

A model can be created only on a runtime that takes it (the runtime's own profile says which, as in CoreSimulator):
`device create`, a boot and `clone` refuse the others, and such a device shows as unavailable.

### GPU per device

Each device renders on its own GPU setting: `auto` (a discrete GPU first), one GPU, or `cpu` (lavapipe, Mesa's CPU
Vulkan driver: no GPU is used). `cpu` is always there: x86Sim comes with its own lavapipe and needs no driver installed.
`x86sim gpu [PHONE] list` shows the host's GPUs, the setting and the GPU a running device uses; `x86sim gpu [PHONE]
set auto|cpu|NAME|ID` changes it for the next start (the hub: the device's GPU fold; MCP `sim_gpu`). Devices on the
same GPU share one GPU helper process (mtlvk). On an AMD GPU, give your user read-write access to `/dev/udmabuf`
(the Setup page checks it): without it every buffer is copied to the GPU and rendering is slower. How it works:
[METAL.md](METAL.md#gpu-selection).

### Sound

Every device has audio devices. `X86SIM_AUDIO=1` in `x86sim.env` (or the hub's environment) plays a device's
output on PipeWire and records the host's microphone; without it nothing is played on the host and inputs read
silence. The browser view plays a device's sound either way (below). How it works:
[ARCHITECTURE.md](ARCHITECTURE.md#audio-simaudio). With `X86SIM_AUDIO=1`, read at boot:

- `X86SIM_AUDIO_VOLUME`: gain on the host, `0`..`1` (default `0.5`).
- `X86SIM_AUDIO_MIC=0`: inputs read silence while output still plays (default: the host's default source).
- `X86SIM_AUDIO_PLAYER=pw-cat|pacat`: the player program (default: `pw-cat` when it has `--raw`, else `pacat`).

`X86SIM_AUDIO_LOG=1` (with or without `X86SIM_AUDIO`, at boot): the device's audio driver (libsimaudio) logs calls on its
objects and unknown properties to each process's stderr.

`x86sim audio [PHONE] record [--secs N] [--json] OUT.wav` records what a running device plays for N seconds (default
10, at most 3600; with or without `X86SIM_AUDIO`; Ctrl-C ends it early): every output stream of its apps and the system,
mixed into a 16-bit 48 kHz stereo WAV. It then prints the streams it heard, the peak and RMS level (dBFS) and the
stretches that had sound (`sound at: 0.4-1.2s` or `nothing (silent)`), so a test can check an app's sounds without
anyone listening. `--json` answers the [audio-record](JSON.md#audio-record) object, the same as MCP `sim_record_audio`.
To record while you make the sound, as `x86sim record` does for the screen: `x86sim audio record start OUT.wav [--max
S]` returns at once (it stops by itself after S seconds, default 300), then play the sound, then `x86sim audio record
stop` finishes the WAV and answers the same object (`audio record status`: is it recording, for how long). Apple's
simulator has no audio recording.

### Bluetooth

Apple's simulators have no Bluetooth (`CBCentralManager.state` is `.unsupported`), and neither has a device here until
its `bluetooth` feature is on (off by default; the hub's features, `x86sim aot features set bluetooth on`). `x86sim
bluetooth [PHONE] add FILE.json` turns it on (from the device's next start) and adds a virtual Bluetooth LE peripheral
described in JSON: apps' `CBCentralManager` scan, connect, discover, read, write and subscribe to it, and an app's
`CBPeripheralManager` advertises to the phone's other apps. `remove NAME` disconnects it, `notify NAME CHARACTERISTIC
VALUE [--text]` sends a notification, `on` / `off` set `.poweredOn` / `.poweredOff`, `list` shows the peripherals and
who is connected, `log [--follow]` what apps did (JSON lines), `clear` empties that log. iOS only. The peripheral format
and how it works: [protocols/BLUETOOTH.md](protocols/BLUETOOTH.md).

### Motion sensors

Apple's simulators give apps no accelerometer, gyro, magnetometer or device motion (`CMMotionManager`'s
`...Available` are false), and neither has a device here until its `motion` feature is on (off by default; the hub's
features, `x86sim aot features set motion on`). `x86sim motion [PHONE] set ORIENTATION | --attitude ROLL,PITCH,YAW |
--gravity X,Y,Z ...` turns it on (from the device's next start) and holds the device still in that attitude;
`play FILE.csv|FILE.json [--rate R] [--loop] [--wait]` plays a recording at its timestamps, `stop` goes back to lying
face up, `status` says what apps read. Third-party apps only (system processes keep Apple's behaviour); iOS only. The
recording format and how it works: [protocols/MOTION.md](protocols/MOTION.md).

### Background tasks

Apple's simulators never run an app's `BGTaskScheduler` tasks (`submit` fails with "BGTaskScheduler is not available
on this platform", and Xcode's `_simulateLaunchForTaskWithIdentifier:` LLDB command only works on a device) and hand it
no content-available push, and neither does a device here until its `bgtask` feature is on (off by default; the hub's
features, `x86sim aot features set bgtask on`). `x86sim bgtask [PHONE] BUNDLEID IDENTIFIER` turns it on (from the
device's next start) and runs the app's pending `BGAppRefreshTask` or `BGProcessingTask` now, as Xcode's command does on
a device: the app is launched in the background first when it is not running, and a suspended one is resumed. `--expire`
calls the running task's expiration handler; `x86sim bgtask BUNDLEID` lists the app's pending requests and its last
background events (submissions, runs, completions with their success, expirations, pushes). With the feature on,
`x86sim push` (and MCP `sim_push`) with `aps.content-available` 1 also calls the app delegate's
`application(_:didReceiveRemoteNotification:fetchCompletionHandler:)`, as a device does. Tasks run only when asked:
nothing schedules them by itself, and a task gets UIKit's 30 s of background time. Third-party apps only; iOS only. How
it works: [protocols/BGTASK.md](protocols/BGTASK.md).

### ARKit

Apple's simulators have no ARKit tracking (`ARWorldTrackingConfiguration.isSupported` is false and a session fails with
`ARError.unsupportedConfiguration`), and neither has a device here until its `arkit` feature is on (off by default;
`x86sim aot features set arkit on`, the hub's features, MCP `feature_set`; from the device's next start). Then
third-party apps get world, orientation and positional tracking: a session delivers 30 frames a second, its camera at
the origin turned with the device's attitude, which `x86sim motion set` / `play` drive (without the `motion` feature
the phone lies face up, the camera looking down). The camera image is grey; there is no position, planes, anchors or
raycasts, and the runtime's `ARSCNView` (a stub too) does not follow the camera: apps that draw from the frames
themselves do. iOS only. How it works: [protocols/ARKIT.md](protocols/ARKIT.md).

### Camera

Apple's simulator has no camera (no `AVCaptureDevice`), and neither has a device here until its `camera` feature is on
(off by default; the hub's features, `x86sim aot features set camera on`) and it has a source: `x86sim camera [PHONE]
set FILE` (an image, shown whole, or a video, looped and filling the frame; `--fit` / `--fill` choose) or `x86sim
camera webcam [/dev/videoN] [--size WxH]` (the host's V4L2 camera) turns the feature on (from the device's next start)
and sets the source. Third-party apps then see a back and a front camera with the source in view, as a phone held
upright sees it: preview layers, video data outputs, photos (JPEG) and QR codes (`AVCaptureMetadataOutput`) work as on
a phone, and the camera permission is the usual prompt (`x86sim privacy grant camera` skips it). `off` takes the
source away (no camera for apps that look after it; a running session gets black frames), `status` shows the source,
what streams to the phone and the QR codes in view. A new source applies to running capture sessions within a second;
apps list cameras once, so an app started while there was no source needs a relaunch. The frames come from ffmpeg on
the host (install it). `x86sim launch --env X86SIM_CAMERA_LOG=1 BUNDLEID` logs what the camera does in the app on its
stderr. iOS only. How it works: [protocols/CAMERA.md](protocols/CAMERA.md).

### NFC

Apple's simulators have no NFC (`NFCNDEFReaderSession.readingAvailable` and `NFCTagReaderSession.readingAvailable` are
false and a session never begins), and neither has a device here until its `nfc` feature is on (off by default; the
hub's features, `x86sim aot features set nfc on`). `x86sim nfc [PHONE] on` turns it on (from the device's next start):
apps' reader sessions then begin and become active. `tap FILE [--secs N] [--tag miFare|iso7816|iso15693|feliCa] [--uid
HEX] [--read-only]` holds a tag with FILE's NDEF message to the phone for N seconds (default 3): JSON records (`uri`,
`text`, `mime`, `external`, or raw `tnf` / `type` / `payload`) or a raw NDEF message. The app whose session is
reading gets `readerSession(_:didDetectNDEFs:)`, or a tag it connects to, asks the NDEF status of, reads and writes;
`tap` says which app read it, or exits 1 when none did. `log [--follow]` prints what apps did (JSON lines), `clear`
empties it, `off` turns the feature off, `status` says whether it is on. Third-party apps only (system processes keep
Apple's behaviour); no scan sheet; iOS only. The tap format and how it works: [protocols/NFC.md](protocols/NFC.md).

### Apple TV screen size

The 4K Apple TV models have a 3840x2160 screen at scale 2 (1920x1080 points, as tvOS lays out); the "(at 1080p)"
models a 1920x1080 screen at scale 1 and a quarter of the pixels to draw.

## Device builds

`x86sim install` (and the MCP tool `app_install`, and a drop on a device in the hub) also takes what you would install on an
iPhone: an `.ipa`, an `.xcarchive` or a device `.app`. The arm64 code is the same either way, so the conversion is
metadata, on a copy (the input is never changed):

- every Mach-O in the bundle (app, frameworks, app extensions, a watch app) is retagged to the simulator platform
  (`LC_BUILD_VERSION`, or an old `LC_VERSION_MIN_*` rewritten as one); a fat file keeps its arm64 slice;
- each bundle's `Info.plist` names the simulator (`CFBundleSupportedPlatforms`, `DTPlatformName`, `DTSDKName`);
- the app is re-signed ad hoc, each binary keeping the entitlements its signature had (rcodesign).

Metal libraries are not rewritten: a precompiled metallib keeps its device triple, and libsimshim gives it the
simulator's when the app loads it, so its pipelines build (`X86SIM_METAL_RETARGET=0` off; WORKAROUNDS.md).

App Store downloads are encrypted with FairPlay (`LC_ENCRYPTION_INFO` cryptid 1) for the device they were bought
on and are refused with a message saying so; export a development, ad-hoc or enterprise build instead. Binaries
without an arm64 slice (armv7, arm64e only, x86_64) are refused too. `x86sim devapp inspect X.ipa` shows what a
bundle holds; `tests/apps/build-ipa.sh` builds a small device `.ipa` (an embedded fat framework, entitlements) on
Linux as a fixture.

## Paired watch

A watch paired with an iPhone (`x86sim pair`, MCP `sim_pair`) shows beside it: in the hub, the iPhone's page has the watch's live screen at its left (touches, the wheel turns the Digital
Crown, crown and side buttons; its name opens its own page), and the watch's page has the iPhone at its right. Both
rows in the device list carry a pair badge.

- **Pairing from the hub**: the device page's Pair fold has Pair (on an iPhone a free watch, or New watch: made for
  the iPhone; on a watch an iPhone), Make active, Together and Unpair. They run the same code as `x86sim pair`
  (x86sim ctl pairs, core pairs.rs).
- **Together** (per pair, default on): starting either device of the iPhone's active pair starts the other (the watch
  shares the iPhone's GPU helper), stopping one stops the other. Everywhere: the hub, MCP, `x86sim aot sim`.
- **Applying a change**: the pairing is set when a device boots. The hub and MCP restart the booted
  devices a pair / unpair / make active changes; one changed another way shows Restart to apply (`restart_pending` in
  MCP `sim_pairs`).
- **Sharing**: a link made for one device of an active pair also shows its partner (the watch beside the phone).

## Device pool

For agents and CI, a pool keeps devices booted at their home screen; a caller takes one, uses it and gives it back.

```sh
x86sim pool up 3 --model "iPhone 17 Pro"      # pool-1..pool-3, booted one at a time while memory allows
x86sim pool up 1 --pool wc --watch           # wc-1 with a paired watch wc-1-watch (--watch-model M)
x86sim pool up 4 --pool ui --from logged-in  # copies of a saved device state (x86sim saved; docs/TESTING.md)
phone=$(x86sim pool take --ttl 900 --hold-parent)   # a free booted device, held by this shell, at most 15 min
x86sim install "$phone" MyApp.ipa && x86sim launch "$phone" com.example.myapp
x86sim pool release "$phone"                  # reset in the background, then free again
x86sim pool status                            # who holds what, memory per device, room for more
x86sim pool prune                             # drop members that are no device any more (missing, broken)
x86sim pool down --delete
```

`X86SIM_POOL` names the pool when `--pool` is not given (default `pool`), for the `x86sim pool` commands and the MCP
pool tools.

- **Leases** end at their TTL (`--ttl`, default 30 min; `pool renew`) or when the holder process exits (`--pid`,
  `--hold-parent`; the MCP server holds with its own process, so a session that ends frees its devices). Any pool
  command reaps them. Taking is atomic across processes (a lock around the pool's state in `var/pool/`).
- **Sharing a full pool** ([LIMITS.md](LIMITS.md#holders-and-the-queue)): a take that waits (`--wait S`, MCP
  `wait_s`) is in the pool's queue, served fairly between groups of agents. An MCP session's lease is renewed by its
  use of the device and, when it runs out, parks the device instead of resetting it; a holder also parks it itself
  (MCP `phone_park`, `x86sim limits park NAME`, the hub). A parked device stays its holder's until a take waits:
  then it is reset and handed over. A free member can be stopped for another device's boot when the host is at its
  device limit; the next take that waits boots it again.
- **Reset on release** (`--reset` at take or release): `apps` (default: uninstall the apps installed during the
  lease, with their data, then Home), `restart` (a fresh boot), `erase` (re-cloned from the template), `none`. Each
  also puts the device back in portrait and in the template's appearance (light unless it was made dark). A reset
  that fails says why in the member's note (`pool status`); one that left no device (a re-clone that failed) marks
  the member `broken`: it is never handed out, `pool prune` drops it and `pool up N` makes it again.
- **Taking**: a take hands out a free member at its home screen whose input and SpringBoard answer. With `--wait`
  (MCP `wait_s`) and none free, a member that is off is booted for it; `--booted-only` (MCP `booted_only`) never
  does, and waits for a booted one. `--json` also gives the member's folder (`id`) and `path`.
- **Polling**: `pool status` reads only its own members' processes, and a device process's memory (PSS) read in
  the last 12 s by any x86sim command is reused (longer on a host with many device processes: the hub and a long-running
  command keep their PSS reads under ~2% of a core, re-reading each process every 12 s to 2 min and following its
  resident size in between), so CI workers polling for a free device cost little; it answers an
  error after 60 s rather than hang. Installs return once installd has the app; its pre-translation runs in the
  background, one image per batch of installs ([ARCHITECTURE.md](ARCHITECTURE.md#pre-translation-toolslauncher-x86sim-aot),
  `X86SIM_APP_AOT`).
- **Hung devices**: a device whose SpringBoard stops answering (its simax reader, asked on SpringBoard's main
  thread, silent for 3 checks in a row over 10 s or more) shows `hung` in `pool status` and `"hung": true` in MCP
  `phones_list`; it is not handed out, and a free one is restarted (an `apps` reset of a hung device restarts it).
- **Input**: a device counts as booted only once its input answers too (host/indigohid's socket with backboardd's
  SimulatorHID registered, Apple's or x86Sim's own; `x86sim wait home` waits for it as well) and its app list
  (host/openurl's listapps) answers once: `x86sim wait home|app` and the pool's waits return only then. The boot
  watch restarts a device whose input has not come up 60 s after its home screen (`A64_INPUT_WAIT`), once per 10 minutes.
- **Fast creation**: members are clones of `<pool>-template`, a device of the pool's model booted once and stopped,
  copied with `cp --reflink=auto` (instant and sharing disk on btrfs / XFS) and given their own paths and UDID. A
  copy is made beside the device folders (`var/.device-a64-<member>.clone-*`) and moved into place whole, so one cut
  short never leaves a half-made device; a re-clone (erase, a clean reset) waits for the old phone to be all gone,
  swaps the new folder in, and has the member's Darling prefix set up anew at its next boot.
- **Growing and repairing**: `pool up N` makes the members that are missing (a half-made folder too: what still runs
  of it is stopped first) and boots those that are off; one whose boot fails is left off with why in its note, the
  next one is booted, and `pool up` exits 1 at the end. `--no-boot` makes them and boots none (a take that waits boots
  one). `pool prune [--dry-run] [--force]` drops the members that are no device any more, with what is left of them.
- **Memory**: `pool up` boots a device only while available memory stays above a reserve (3 GB, `--reserve-mb`)
  after the measured cost of one device; it stops short rather than risk the out-of-memory killer (`--force`).
- **KSM**: pool devices opt in to kernel same-page merging (`PR_SET_MEMORY_MERGE`, no root). KSM itself is off
  until root turns it on: `x86sim pool ksm` shows the two commands, `x86sim pool ksm on` runs them with sudo on a
  terminal, in the open. Once the devices are up, `x86sim pool ksm idle` slows ksmd's scan (100 pages instead of
  1000: far less CPU, merging goes on); `pool up` says when to ([LIMITS.md](LIMITS.md#many-devices-on-one-host)).
- **From a saved state**: `pool up --from NAME` makes the template from a saved device state (`x86sim saved save`),
  with its apps, data and settings.
- **Paired watches**: `pool up --watch` gives each member a paired watch (`<pool>-<n>-watch`, cloned from
  `<pool>-watch-template`: the phone's watchOS version, the newest model). `pool take --paired-watch` (MCP
  `phone_take paired_watch=true`) hands out a phone whose watch is booted too, and prints the watch on a second line;
  a pool without watches makes one for the phone taken. Release, reset and `down` act on both.
- **Feature sets** (`pool up --preset lean|minimal|full`): applied when the template is made, so an existing pool
  keeps its set (re-make it with `pool down --delete`; a device's set is also on its hub page, `Feature set`, and in
  MCP `features_preset`). Each set turns parts of iOS off at boot (`cli/libexec/arm64/features-def.json`):

  | Feature | full | lean | minimal | Off means |
  |---|---|---|---|---|
  | Wallpaper (PosterBoard, MercuryPoster) | off | off | off | a still snapshot of the wallpaper |
  | Widgets (chronod) | off | off | off | no widgets (home screen, Lock Screen, the gallery lists none of an app's) and no Live Activities (`Activity.request` succeeds, nothing draws it; AlarmKit's alerts still show); `x86sim install` says so for an app with a WidgetKit extension |
  | Search (the Spotlight UI; its index, searchd and corespotlightservice, stays while Files is on: off only in minimal) | on | off | off | search shows nothing |
  | Siri (Campo, Siri's daemons; not assistantd) | on | off | off | Siri doesn't open |
  | Home (homed) | on | off | off | HMHomeManager never reports its homes |
  | Game Center (gamed) | on | off | off | GKLocalPlayer sign-in fails at once (GKError 6) |
  | App marketplaces (managedappdistributiond) | on | off | off | AppDistributor fails at once |
  | Maps, Photos, Files, Location | on | on | off | those apps and services fail |

  Lean is meant for headless test pools: what it turns off is either UI a test of another app never sees, or a
  service only its own API asks for (HomeKit, Game Center, MarketplaceKit: Apple's simulator answers them, x86Sim
  without them answers an error or nothing). Kept on in every set, on purpose:
  - **assistantd**: the keyboard's (dictation availability). Without it the app's main thread spins at the first
    text field tap and no keyboard comes up, so UI tests that type would hang.
  - **sharingd**: the share sheet (UIActivityViewController's activities). Started at boot to prime its extension
    cache; without it the sheet is an empty card. Its idle cost is small (~41 MB, ~0.006 core a phone measured).
  - **iconservicesagent, diagnosticd**: part of the minimal job set every boot needs. Icons (SpringBoard, Settings,
    app icons) come from iconservicesagent; without diagnosticd (and cloudd) securityd busy-retries their lookups
    (~1.9 cores idle), and `log stream`, OSLogStore and XCTest's launch metrics read the live log from it (its CPU
    under XCUITest follows what streams from it, as on a Mac).
  - **MercuryPosterExtension** runs although the wallpaper is off on a boot that has no wallpaper snapshot for its
    screen (a phone made from another model's data): that boot renders and saves one, later boots don't run it
    (its boot log, `$X86SIM_SCRATCH/launcher-boot-<device>.log`, says "PosterBoard runs this boot to make one"). A
    pool's clones copy their template's snapshot. A lean phone that runs it at every boot is a bug to report with
    that log (issue #308 saw it on 5 of 22 phones); it is not stopped, as SpringBoard needs it at every wake and unlock
    while it hosts it.
  - **managedappdistributiond** with the feature on restarts every ~10 s after an app install, as in Apple's simulator
    (~0.15 s of CPU each time): lean turns it off for pools that install all day.
- `--pool NAME` keeps several pools (one model each). The hub's Devices page shows each pool and can release a
  device; the MCP tools are `pool_status`, `phone_take` and `phone_release`.

## The device screen, locally and shared

The hub (`x86sim serve`, above) is also how devices are shared: the same page in any browser, here or elsewhere.
A device's live screen comes with its controls. The screen streams as H.264 decoded by WebCodecs (JPEG where the browser
lacks it, e.g. plain HTTP on the LAN); resolution, quality and frame rate are picked on the page. The stream is the
size the window shows the screen at, so the browser shows it pixel for pixel (Resolution: Auto, the default),
or twice that, shown at half its size, for colour as fine as the display (Sharp: four times the pixels to encode and send).

- **Input**: click or drag to touch (edge swipes become Home, Control Center and Notification Center as on a
  device), real multi-touch from a touchscreen, Alt + drag to pinch or rotate, Shift + drag for a two-finger pan, the
  wheel scrolls (the Digital Crown on a watch, the remote's swipes on a TV), the hardware keyboard (Ctrl / Cmd is
  Command), Ctrl+V types the clipboard into the device, F1 to F4 Home, Lock and volume, Keyboard > Software / Hardware
  (Toggle Software Keyboard, Connect Hardware Keyboard).
- **Controls per platform**: iPhone / iPad buttons (Home, Lock, volume, Siri, Action, App Switcher), rotate, shake,
  the iPhone Duo's hinge slider and fold poses, drawn in 3D when Apple's model is there; an
  Apple TV's Siri Remote; an Apple Watch's crown, side button and hand gestures; a
  Vision Pro's crown, and the mouse as its system pointer (hover, click, drag; the wheel scrolls where it points).
- **Sound**: Sound on plays the device's audio in the page (Opus decoded by WebCodecs, 16-bit PCM where the browser
  lacks it), ~70 ms from the server to the speaker (a tap on a button that beeps is heard ~115 ms later), with a volume
  per viewer; browsers start audio only from a click, so it is off until then. Mic on (control links, HTTPS or this
  machine) sends the browser's microphone to the device's input instead of the host's.
- **On a phone's browser**: the screen fills the window, with Home, App Switcher, Type… and Sound under it and the
  other controls below; fingers touch, two fingers pinch, rotate and pan.
- **Capture**: a full-size PNG screenshot (also with element marks), and recording the stream to a video file.
- **Panels** (control links): Logs (copy and save), Network (an app's requests, picked from the device's apps),
  Accessibility (inspect and audit), Web Inspector, Profile 5 s, and the device's GPU.
- **Look**: light or dark as the system sets it, or as Settings › Appearance picks.
- **Links**: a control link (watch and drive) and a view-only link; more links with their own expiry, limited to
  one device or not, from the Share dialog (with a QR code) or `x86sim serve link`; revoke them there.

```sh
x86sim serve --open                 # http://127.0.0.1:7380, opened in the browser
x86sim serve --bg --tailscale       # also https://<machine>.<tailnet>.ts.net, tailnet only (tailscale serve)
x86sim serve --bg --funnel          # the same address, public (tailscale funnel)
x86sim serve --bg --cloudflared     # a public https://*.trycloudflare.com quick tunnel
x86sim serve --cloudflared --cf-tunnel NAME --cf-host phones.example.com   # a named tunnel you set up
x86sim serve --listen 0.0.0.0:7380  # the LAN, plain HTTP
x86sim serve status | stop | stop cloudflared
x86sim serve link --phone work --ttl 2h          # a view-only link; --control to drive
x86sim serve link --agent --ttl 1d               # MCP at <address>/mcp for an AI agent elsewhere (AGENT-TOOLS.md)
x86sim serve link --agent --devices --phone qa   # the same, the device tools only, one device
x86sim serve rotate                              # new main tokens (links stay)
```

It listens on loopback unless told otherwise and has no TLS of its own: remote access goes through Tailscale or
cloudflared, which bring HTTPS. Only a browser on this machine gets in without a token; everything else, tunnels
included, needs the token in the link. `--ttl` makes the printed links expire. Tokens and links are kept across
restarts of the server; `x86sim serve --bg` runs it as its own systemd user service. In the hub, Share (the header,
or the button beside a device's screen) makes links, turns tunnels on and off and revokes links. Signing in to the
Apple Account and installing Darling work only in this machine's own browser, whatever token a request carries. Tailscale must be logged in, with Serve (and Funnel) enabled for the tailnet; `x86sim serve` shows
the admin link when they are not.

**Signing in without a token.** On your own tailnet (`--tailscale`, not Funnel) you are the owner by your Tailscale
login: no token. Behind a named cloudflared tunnel you can put [Cloudflare Access](https://developers.cloudflare.com/cloudflare-one/applications/)
(Google, GitHub, one-time PIN ...) and tell the server who you are: `x86sim serve --cloudflared --cf-tunnel NAME
--cf-host phones.example.com --cf-access-team TEAM --cf-access-aud AUD --cf-access-email you@example.com`; it checks
Access's signed token on each request against your team's keys. Either way a request a web page on another site makes
from your browser is refused. Elsewhere, a page without a token asks for the owner token.

AI agents on other machines get the MCP tools at `/mcp` of the same addresses, with the owner token or an agent link
(`x86sim serve link --agent`) as `Authorization: Bearer`, or by signing in with OAuth (claude.ai, ChatGPT): see [MCP over HTTP](AGENT-TOOLS.md#from-another-machine-mcp-over-http).

## Windows (WSL 2)

x86Sim runs on Windows inside WSL 2, as on any other Linux. Two things differ:

- **Open the hub in a Windows browser.** The hub is a web page: start its server with `x86sim serve --bg` and open
  `http://127.0.0.1:7380` in Windows (WSL 2 passes localhost through).
- **Devices render on the CPU**, with the lavapipe that comes with x86Sim. The default GPU setting, `auto`, picks it
  by itself.

## NixOS and containers

**NixOS.** Run the AppImage with `appimage-run`.
- **Vulkan:** the drivers in `/run/opengl-driver` are found by themselves.
- **No-root mode** needs `/opt` to exist, and NixOS has none. Create it once with `sudo mkdir /opt`, or permanently
  with `systemd.tmpfiles.rules = [ "d /opt 0755 root root -" ];`. Without it, Setup offers the install that asks for
  your password.
- **Overlayfs** may be built as a module. That is fine: a mount loads it.
- **App toolchain** (`x86sim dev setup`): its build tools must be inside `appimage-run`'s environment, not just
  installed on the system:

```nix
# nix-build this file, then run the AppImage with result/bin/appimage-run
(import <nixpkgs> { }).appimage-run.override {
  extraPkgs = p: with p; [
    gcc gcc.cc glibc.dev          # swift.org clang wants /usr/lib/gcc/<triple>/<ver> (crtbeginS.o, libgcc) and libc headers
    git zip unzip pkg-config curl
    openssl openssl.dev
    libimobiledevice libimobiledevice.dev libimobiledevice-glue libimobiledevice-glue.dev
    libplist libplist.dev libusbmuxd usbmuxd libusb1.dev
    xz.dev zlib.dev bzip2.dev libxml2.dev sqlite.dev curl.dev linuxHeaders
    (python3.withPackages (ps: [ ps.pip ps.virtualenv ]))
    libxml2 sqlite ncurses libedit zlib libuuid stdenv.cc.cc.lib
  ];
}
```

usbmuxd is only for a physical iPhone. If the Swift toolchain reports a missing `libncurses.so.6` / `libtinfo.so.6`,
`x86sim dev setup` links them into the toolchain.

**Containers (podman, docker).** Inside a container, Darling runs in nonroot mode: no namespaces, and each device's
prefix is a copy of the system image. This also applies where the container allows user namespaces but masks parts of
`/proc`, which a new process namespace then cannot mount. The overlay in the prefix falls back to fuse-overlayfs or to
a copy by itself. Run x86Sim there as an ordinary user, as toolbox and distrobox do: as the container's root, Darling
takes its root mode instead, which needs the namespaces the container does not give.
