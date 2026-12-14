# x86Sim for AI agents

How an agent reads a device's screen as text and acts on it, text read from pixels, screenshots with marks, an
app's network traffic, and the MCP server's tools.
[skills/x86sim/SKILL.md](../skills/x86sim/SKILL.md) is the skill file that teaches a coding agent the loop.

## Agents: reading the screen and acting on it

An agent drives a running phone through the screen as text. `snapshot` lists the accessibility elements on screen:
the app in front (UIKit and SwiftUI), web pages it shows (links, buttons, fields, headings and text from the DOM),
and SpringBoard (alerts and other system UI on top, the home screen, the status bar). Each element gets a ref, its
role, label, value, identifier, states, and the point to touch:

```
device ram2 · 402x874 pt · front com.apple.Preferences
app com.apple.Preferences:
@e17 button "General" id=com.apple.settings.general (201,319)
@e18 button "Accessibility" id=com.apple.settings.accessibility (201,371)
@e28 searchfield "Search" (201,822)
status bar: 2:23 AM | Cellular: No signal | 100% battery power: Not charging
```

- **Refs are stable.** An element keeps its ref for as long as it is on screen, across snapshots and CLI calls,
  so an agent can act on a ref it saw a few steps back. `snapshot diff=true` shows only what changed (`+` new,
  `-` gone, `~` a label, value or state changed).
- **JSON has a version and a change signature.** Every `--json` output and MCP structured result carries `"schema"`,
  its layout version ([JSON.md](JSON.md) documents each one); `snapshot` also carries `"rev"`, a 16-digit hash of what is on screen (each element's ref, role, label, value and
  frame rounded to whole points; the status bar and OCR text are left out). The same screen gives the same `rev`, so a
  caller can ask "did my tap change the screen" by comparing two short strings.
- **Compact JSON.** `snapshot --compact` (MCP: `compact=true`) is the JSON on one line, smaller: the most common `app`,
  `pid`, `window` and `layer` appear once at the top and only elements with another one keep theirs (an element's app
  is its own `app`, else the top-level one; the same for the others), elements drop `oid`, `key` and `more` (refs stand
  for the first two), frames are in whole points, and `"compact": true` marks it. `schema` and `rev` are the same as in the full JSON.
- **Actions answer with the result.** `tap`, `long_press`, `type`, `key`, `scroll`, `scroll_to`, `swipe`,
  `press`, `open_url`, `app_launch` and `app_terminate` wait until the screen has settled (no new frames and no
  transition still running) and answer with the next snapshot, or only the changes (`after: "diff"`), or nothing
  (`after: "none"`).
- **Targets**: a ref (`@e3`), an accessibility identifier (`id:com.apple.settings.general`), label text (exact,
  then prefix, then substring, with an alert over the app before the app beneath it), or `x`/`y` in points. An
  element the app has loaded but scrolled out of view is scrolled into view before it is tapped.
- **Typing** inserts text into the focused field as the software keyboard does, so any characters work (`clear`
  empties the field first, `submit` presses return). `keys=true` presses hardware keys instead.
- **Holding a key**: `key` presses a hardware key; `hold_ms` holds it that long, `action=down` holds it until
  `action=up` (a game that reads the keyboard's state, such as Unity's `Input.GetAxis`, moves while it is held).
- **`wait_for`** returns when a target appears (or, with `gone`, disappears). It checks again on every new
  frame rather than polling on a timer. **`wait`** only lets `seconds` pass (a game playing on between inputs, a pause
  between batch steps); it can be cancelled like other long calls.
- **`screenshot`** returns the screen as an image, one pixel per point by default, so its coordinates match the
  snapshot's. `marks=true` outlines every element with its ref, `target` crops to one element (below),
  `region=[x, y, width, height]` (points) to a part of the screen. `format=jpeg` (`quality`, default 80) is about an
  eighth of the PNG's size for a photo, a wallpaper or a 3D game. It is the newest frame: only right after an action
  (this session's, or any input on the device within 1.5 s) does it first wait up to 1.5 s for the screen to stand
  still (`settle=true` always waits, `settle=false` never). The caption gives the frame's number and age;
  `fresh=true` (or a number of ms, default 1000, at most 10000) waits for a frame published after the call if none came yet, and
  says whether one did (a still screen publishes none). On an iPhone 17 Pro a shot of a game that never stands
  still takes 15-30 ms (it took 1.5 s, the whole settle wait, before); a full-resolution 2622x1206 one about 55 ms
  as JPEG, 300 ms as PNG.
- **Forms and controls**: `fill` types a whole form in one call (each field scrolled into view, tapped, focused,
  emptied and typed; optionally a submit). `set_value` sets a slider, switch, stepper, segmented control, picker
  wheel or date picker as a touch would. `drag` presses, holds to lift, moves and drops.
- **Checks**: `expect` checks a target's label, value, state or count and answers PASS or FAIL with what is there
  instead; `wait_for` takes the same conditions. Numbers in a target match exactly.
- **`batch`** runs several of these tools in one call and answers one line per step and the final screen. Every
  step's tool and arguments (names, types, enum values, required ones) are checked before the first step runs, so a
  bad step fails the call with nothing run and says which step; a step that fails while running stops the batch, and
  the answer lists which steps ran.
- **Other UI kits**: Flutter apps show their semantics tree, SpriteKit and SceneKit scenes their named nodes, Unity
  games their objects (read through IL2CPP, also in stripped builds; closed panels left out); the screen-reader switch
  is turned on for Unity, Unreal and Godot apps. `ax_action activate` submits a Unity uGUI control as the game's
  EventSystem would (a game whose UI takes no touches, only gamepad / keyboard, is driven this way).

Each of these MCP tools takes `phone` (a name, a folder or a path). The same commands are on the command line:

```sh
x86sim --phone ram2 snapshot [--diff] [--all] [--json]
x86sim --phone ram2 tap @e17                 # or: tap "General", tap id:com.apple.settings.general
x86sim --phone ram2 type "hello@example.com" --submit
x86sim --phone ram2 scroll-to "Privacy & Security"
x86sim --phone ram2 wait-for "Wi-Fi" --timeout 10
x86sim --phone ram2 screenshot shot.png 3    # device pixels divided by 3: points on a 3x phone
x86sim --phone ram2 fill Email=me@example.com Password=s3cret --submit-tap "Sign In"
x86sim --phone ram2 set-value "Volume" 75%
x86sim --phone ram2 expect "Total" --contains "$42" --timeout 5
x86sim --phone ram2 snapshot --ocr            # also the text no element says, read from the pixels
x86sim --phone ram2 screenshot marked.png --marks actionable
```

On the command line, `tap X Y` and `swipe X1 Y1 X2 Y2` with plain numbers are device pixels, as before; targets
(refs, `id:`, text) are the way to use a snapshot's points. `find TARGET` shows what a target would match without
acting. [skills/x86sim/SKILL.md](../skills/x86sim/SKILL.md) puts it together for coding agents.

Snapshots come from host/simax, a reader loaded into every process that has UIKit
([docs/protocols/SIMAX.md](protocols/SIMAX.md)). On an iPhone 17, a snapshot that has settled takes about 10 ms in
Settings, about 15 ms on the home screen, and 25-35 ms for a long web page (about 130 elements).

**First snapshot.** A phone's first snapshot turns accessibility on, and SpringBoard then loads about 140
accessibility bundles before its icons have labels. That snapshot waits for them and comes complete in about
0.7-1.0 s on an iPhone 17 Pro. Later ones are warm, also after the phone has idled for minutes, and so is the first
snapshot of an app launched afterwards (about 0.1 s: it loads the bundles at launch). In Apple's simulator, turning
accessibility on in a fresh Settings takes about 0.4 s natively before its labels are there. `tests/ax/axfirst_e2e.py`
measures all of this on a phone of your own.

### Text in pixels (OCR)

A view that draws its own pixels (Metal, OpenGL, SpriteKit / SceneKit, a game engine, a web page's `<canvas>`) has no
accessibility elements. When such a view covers a quarter of the screen and has no elements inside, the snapshot
reads its text from the frame: each phrase comes as a `text` element tagged `[ocr]` (`"ocr": true` in JSON) with a ref
that stays, and an `ocr:` line says which view, which frame and how long it took (about 0.1-0.4 s once per frame,
then cached). `snapshot --ocr` (MCP `ocr=true`) reads the whole screen and adds any text no element says. `tap`,
`wait_for` and `find` look in the pixels by themselves when no element matches; one or two letters read wrong still
match, numbers must match exactly. The home screen's wallpaper is not read.

How: `tools/launcher/core/src/ocr.rs`, the `ocrs` engine on the `rten` runtime (pure Rust, no system library); a picture
larger than the detection model's input is read in tiles. Its two models (text detection and line recognition, about 12
MB) are downloaded once into `~/.cache/x86sim/ocr` and checked against their SHA-256; offline, the `ocr:` line says what
to fetch. Latin script. `X86SIM_OCR=0` turns it off. Which views count as pixel views comes from simax (a view drawing
through a Metal or GL sublayer; [protocols/SIMAX.md](protocols/SIMAX.md)).

### Screenshots with marks

For agents that work from images (`tools/launcher/core/src/marks.rs`): `screenshot --marks` (MCP `marks=true`) returns
the frame in points with every element of the snapshot outlined and its `@ref` in a tag beside it;
`--marks actionable` marks only what `tap` acts on (controls, links, fields, `[ocr]` text). `screenshot --target @e7`
crops the picture to one element with a margin. Tags are placed where they overlap no other tag and are drawn with a
built-in bitmap font. The MCP answer carries the marked image together with the snapshot's text, so a tag seen in
the image is the ref to pass to `tap`.

### An app's network traffic

`net_capture` turns recording on for one app (it starts at the app's next launch: `relaunch=true`), `net_log` lists its
requests (method, status, URL, duration, size; filters such as `status:5xx`, `method:POST`, `error`, `mock`),
`net_request` shows one with headers both ways, bodies and timings (DNS, connect, TLS, first byte), and `net_mock`
answers matching requests without a server: a status and body, a delay, or a failure (offline, timeout, dns, refused,
reset). On the command line it is `x86sim net [PHONE] capture|log|show|mock`.

There is no proxy and no certificate to install: the recorder is an `NSURLProtocol` loaded into the app's own process
(`host/simnet`), so HTTPS is seen in the clear. It sees URLSession requests; other network stacks show as connection
records (libsimshim), and background-session transfers are not seen. It applies to third-party apps only. Files,
formats and what capture changes for an app: [protocols/NET.md](protocols/NET.md).

### Devices, apps and GPUs

`phones_list` lists every device with its state, whether it reached the home screen, whether it hangs, and the GPU
it renders on (`gpu_name`). At the home screen it also gives `input` ("ready", or why touches can't arrive) and
`backboardd` (running or not); a device whose input socket is down or whose backboardd is gone is `unresponsive`,
with the reason in `hung_reason`. A device the kernel's OOM killer hit has `oom`: off, "lost at <time>: the host ran
out of memory: the kernel's OOM killer killed its darlingserver ..." (also the error of every tool that finds it off);
running, what was killed (an app's `app_state` last exit says so when it was that app). `sim_add_device` / `sim_delete` create and delete devices, `sim_gpu` lists the host's
GPUs and sets a device's, `sim_translator` a device's translator settings (per program; [DEBUGGING.md](DEBUGGING.md#translator-settings-per-device)). `app_state` says what an app is doing (running, pid, foreground / background / suspended / not responding,
memory, CPU, how its last run ended: on a pool phone, since its last reset), `app_launch` fails with the reason when the app did not start or died at once
(dyld's halts, abort reasons), and `app_terminate signal=kill` ends an app as a crash would.
`sim_record_video action=start|stop|status` records the screen in the background, and `sim_record_audio
action=start|stop|status` what the device plays, into a WAV: start, make the sound (`tap`, `app_launch`), stop answers
the file with its peak and RMS level and the stretches with sound ([audio-record](JSON.md#audio-record)); without
`action` it records `secs` seconds and answers when done.
`sim_env` sets a device's test environment in one call (appearance, text size, language, time zone, status bar,
location, permissions, keychain), `screen_compare` checks the screen against a baseline PNG (tolerance, threshold,
masks, a diff image), and `sim_saved` saves a device's state and makes devices from it ([TESTING.md](TESTING.md#test-setup-environment-screen-compare-saved-devices)).

Motion sensors have no MCP tool: `x86sim motion` ([USAGE.md](USAGE.md#motion-sensors)) holds a phone in an attitude or
plays a recording to its apps' `CMMotionManager`.

Background tasks have no MCP tool: `x86sim bgtask` ([USAGE.md](USAGE.md#background-tasks)) runs an app's
`BGTaskScheduler` task now or expires it; with the phone's `bgtask` feature on, `sim_push` with `aps.content-available`
also reaches the app delegate's fetch handler.

ARKit has no MCP tool of its own: `feature_set` turns on the device feature `arkit` ([USAGE.md](USAGE.md#arkit)), and
`x86sim motion` turns the camera of apps' AR sessions.

Bluetooth LE peripherals have no MCP tool: `x86sim bluetooth` ([USAGE.md](USAGE.md#bluetooth)) adds them, sends
notifications and logs what apps did as JSON lines.

The camera has no MCP tool: `x86sim camera` ([USAGE.md](USAGE.md#camera)) gives a phone's apps a back and a front
camera showing an image, a looped video or the host's webcam; `status` shows what streams and the QR codes in view.

NFC tags have no MCP tool: `x86sim nfc tap FILE` ([USAGE.md](USAGE.md#nfc)) holds a virtual tag to the phone, says which
app's reader session read it, and `x86sim nfc log` prints what apps did as JSON lines.

There is no MCP tool for the Apple Account sign-in: agents never get the user's credentials. `x86sim account` and the
hub's Settings do that ([BUILDING-APPS.md](BUILDING-APPS.md#apple-account)).

Per platform:

- **iPad**: windowed apps (Windowed Apps, Stage Manager) are reported where they are on the display; `front` lists
  the top window's app first, SpringBoard's window controls and the windows behind it are an "app windows" group,
  and an element under another app's window is marked `[covered]`. Landscape, the software keyboard's keys,
  `key cmd+a`-style shortcuts and `pointer` (the iPad's mouse) work as on a device.
- **Apple TV** has no touchscreen: the snapshot names what has the focus (`focus: @e13 button "General"`), and `tap`
  moves the focus onto its target with the remote's arrows, checking after each press, then presses select, as
  XCUIRemote does; `scroll` and `swipe` move the focus, `press menu` goes back, `press tv` home. `type` writes into
  tvOS's full-screen keyboard.
- **Apple Watch**: the watch face and the app grid are the home screen; a text field's input sheet (keyboard,
  Scribble, dictation) is listed and `type` writes into it; `crown` scrolls.
- **Apple Vision Pro**: windows float in a rendered room, so a snapshot's points are each app's own window points,
  not display positions. `tap` acts through accessibility (the element's activate, else a tap made inside the app at
  its activation point, as VoiceOver does); `scroll` / `swipe` move the front app's scroll view; `press home` (the
  Digital Crown) opens the Home View. `pointer` drives the system pointer by display position.

## MCP server

`x86sim mcp` is a [Model Context Protocol](https://modelcontextprotocol.io) server over stdio for AI agents and
other MCP clients.

```sh
claude mcp add x86sim -- /path/to/x86sim-*.AppImage mcp    # AppImage
claude mcp add x86sim -- /path/to/x86sim mcp               # built from source (tools/launcher/target/release)
```

Tools that act on a device take `phone` (a name, a folder or a path); without it they use the only running device,
else the configured one. Erase, clone and keychain reset need it.

Calls run at once: an agent's parallel calls don't wait for each other, except that calls on the same device take
turns. A call with a `progressToken` gets a progress note every 5 s; `notifications/cancelled` stops a call's waits
and the commands it started (a build, a test run). `initialize` answers how to use the tools (`instructions`), and every
tool says whether it only reads, destroys something or can be repeated safely (`annotations`), so a client can
approve the read-only ones by itself.

### From another machine (MCP over HTTP)

`x86sim serve` also answers MCP at `/mcp` ([Streamable HTTP](https://modelcontextprotocol.io/specification/2025-06-18/basic/transports#streamable-http)),
over the same ways in as the hub: Tailscale (`--tailscale`, `--funnel`), cloudflared or the LAN. Each MCP session is its
own `x86sim mcp` process, so every tool works the same, and `phone_take` leases end with the session.

```sh
x86sim serve --bg --tailscale
x86sim serve link --agent --ttl 1d             # prints the /mcp URLs, the token and the command below
claude mcp add --transport http x86sim https://box.tailnet.ts.net/mcp --header "Authorization: Bearer <token>"
```

**Which agents get in.** The tools act on the serving machine as its user: they build, install, and read and write its
files (`path` arguments are paths there). View and control links can't use them. These can:

| Who | How | What it may do |
|---|---|---|
| You | the owner token, this machine, your own tailnet (`--tailscale`), or Cloudflare Access (below) | everything |
| A full agent link | `serve link --agent`, MCP `share_link role=agent`, the hub's Share › Agent: everything | everything, as you |
| A devices-only agent link | `serve link --agent --devices [--phone NAME]`, `share_link role=agent-devices`, Share › Agent: devices | the device and app tools; no builds, lldb, sharing, host settings or host files; optionally one device (and its paired watch) |
| An MCP client that signs in | OAuth (below): you approve it in the hub | devices only or everything, as you pick |

A devices-only session sees only its tools; a path it passes must be one it uploaded (`file_upload_url`) or a tool
wrote for it, and its download links cover only those and its devices' own folders. Agent links last at most 30 days,
show in the hub's Share with their name, and are revoked there; revoking one ends its sessions at once. Give a full
link only to an agent you would let run commands as you. The token goes in `Authorization: Bearer`; the browser's
cookie is not taken, and a request from a web page on another site is refused.

**OAuth (claude.ai, Claude's apps, ChatGPT, any client that signs in).** Add `https://<your address>/mcp` as a custom
connector. `/mcp` points the client to this server's OAuth endpoints (MCP authorization: protected-resource and
authorization-server metadata, dynamic client registration, PKCE); the client opens the hub's **Connect** page in
your browser, which shows the client and where it returns to, and you pick devices only (optionally one device) or
everything and how long (1 day to 30 days), then Allow or Deny. A browser that isn't yours signs in with the owner
token first. The access token is an agent link like the others (no refresh token: when it expires the client asks
again). The address must be reachable by the client's servers: for claude.ai or ChatGPT that is a public one
(`--funnel`, `--cloudflared`).

**Files.** A tool's answer gets a download link for each file it names (`sim_record_video`'s MP4, `sim_record_audio`'s
WAV, `sim_screenshot`'s PNG, `profile_stop`'s profile, `sim_diagnose`'s archive, an `.xcresult` as `.tar.gz`): `curl -fsSLO <url>`, for an hour
while the session lives. Over HTTP `sim_screenshot`, `sim_record_video` and `sim_record_audio` don't need `path` (the
file goes to the scratch folder). The other way, `file_upload_url {name}` (HTTP only) answers a one-time upload URL and the path the file
will have: `curl -T MyApp.ipa '<url>'`, then pass the path to `app_install`, `sim_addmedia`, `sim_documents`,
`xctest_run`... The link itself is the key, so it needs no header; keep it to yourself. Uploads and outputs are
removed after a day.

**Sessions.** Answers come as SSE with event ids: a client that lost its connection (a tunnel's hiccup in the middle of
a 10-minute test run) asks again with `GET /mcp` and `Last-Event-ID` and gets the rest, for 10 minutes after the call
ended. A session ends on `DELETE`, when its token is revoked or expires, after 5 minutes without a request while it
holds no pool device and runs no call (clients that never say goodbye), and after 30 minutes in any case.

**Audit.** Every call over HTTP (who, which tool and device, ok or the error, how long; never the arguments) and every
session's start and end go to `~/.local/state/x86sim/mcp-audit.log`; the hub's Share shows the agents connected and
their recent calls.

**Without Tailscale or a tunnel.** `x86sim mcp` speaks stdio, so SSH carries it too:
`claude mcp add x86sim -- ssh you@host /path/to/x86sim-*.AppImage mcp`.

| Group | Tools |
|---|---|
| Devices | `phones_list` (`sim_status` is the same), `sim_devices`, `sim_add_device`, `sim_delete`, `sim_start`, `sim_stop`, `sim_restart`, `sim_pause` / `sim_resume` (freeze a running device: no CPU, its memory kept; resumes at once), `sim_limits` (host limits and a device's caps, docs/LIMITS.md), `sim_processes` (a device's processes, as `x86sim ps`), `host_check` (can devices run on this computer, as `x86sim check`), `runtime_delete`, `aot_status` |
| Feature sets | `features_list`, `feature_get`, `feature_set`, `features_preset` |
| Apps | `app_install` (simulator or device builds), `app_uninstall`, `app_launch` (with `args` and `env`), `app_terminate`, `app_list`, `app_state`, `app_logs` (crash report, abort reason, the translator log's tail of the newest run with `translator` lines and a `filter`, os_log) |
| Tests | `xctest_run` (XCTest / XCUITest: an `.xctestrun` or bundles; per-test results, see [Tests](TESTING.md#tests-xctest-xcuitest)) |
| Debugging | `debug_start`, `debug_command`, `debug_stop` (an lldb session on an app, see [Debugging (LLDB)](DEBUGGING.md#debugging-lldb)) |
| Profiling | `profile_start`, `profile_stop` (CPU profile of an app, see [Profiling (CPU)](DEBUGGING.md#profiling-cpu)) |
| Network | `net_capture`, `net_log`, `net_request`, `net_mock` (an app's requests with headers, bodies and timings, and mock answers; no proxy: [protocols/NET.md](protocols/NET.md)) |
| Screen as text and actions | `snapshot`, `tap`, `long_press`, `type`, `fill`, `set_value`, `drag`, `key`, `scroll`, `scroll_to`, `swipe`, `pinch`, `wait_for`, `expect`, `wait`, `batch`, `press`, `open_url`, `screenshot` |
| Accessibility Inspector | `ax_inspect`, `ax_audit`, `ax_action` |
| Hardware | `sim_button`, `sim_crown`, `sim_fold`, `sim_shake`, `sim_orientation`, `sim_biometric`, `sim_gamepad`, `sim_pointer`, `sim_system` (`lock` / `unlock`: checked against SpringBoard's own word; `phones_list`, `app_state` and `snapshot` say `locked`), `sim_keyboard`, `sim_memory_warning` |
| Device services (as simctl) | `sim_location`, `sim_privacy`, `sim_push`, `sim_addmedia`, `sim_appinfo`, `sim_getenv`, `sim_install_app_data` (an .xcappdata into the app's container), `sim_logverbose`, `sim_upgrade` (a newer OS version), `sim_diagnose` (an archive for a bug report) |
| Watch pairing (as simctl) | `sim_pair` (phone, watch: the pair's UUID; no watch: a new one made for the phone; booted devices restart to pair unless `apply=false`; `together`), `sim_unpair`, `sim_pair_activate` (pair: its UUID or a device of it), `sim_pair_set` (together: start / stop both, default on), `sim_pairs` (simctl list pairs, plus together and restart_pending) |
| Settings (as simctl) | `sim_ui`, `sim_status_bar`, `sim_pasteboard`, `sim_keychain_reset`, `sim_locale`, `sim_timezone`, `sim_fidelity`, `sim_gpu`, `sim_translator`, `sim_env` (a test setup in one call), `sim_saved` (saved device states), `sim_documents` (the Files app's On My iPhone), `sim_erase`, `sim_clone` |
| Capture | `sim_screenshot` (a PNG file), `sim_record_video`, `sim_record_audio` (what the device plays, as a WAV, with its levels and where there was sound), `screen_compare` (the screen against a baseline PNG), `sim_capture` (screen, last seconds of video, snapshot, app log and state in one folder; [Captures](TESTING.md#captures-on-failure)) |
| Pool | `pool_status`, `phone_take` (`paired_watch: true`: an iPhone and its paired watch, both booted; answers `watch`), `phone_release` (the watch goes back with its phone), `phone_park` (keep a device but let a waiter have its room meanwhile: [LIMITS.md](LIMITS.md#holders-and-the-queue)); `wait_s` and `priority` on `phone_take` / `sim_start` wait in the queue (`booted_only` on `phone_take`: never boot a member that is off for it) |
| Sharing | `share_start`, `share_stop`, `share_status`, `share_link` (they return the URLs) |
| Web content | `web_targets`, `web_eval`, `web_console`, `web_dom`, `web_network` (Safari's pages and inspectable WKWebViews, see [Web Inspector](DEBUGGING.md#web-inspector)) |
| Develop | `dev_status`, `dev_setup`, `dev_setup_cancel`, `dev_new`, `dev_projects`, `dev_build`, `dev_run`, `dev_test`, `dev_reload`, `dev_device`, `dev_ship`, `dev_convert` |

`dev_ship` makes App Store, TestFlight and notarized builds. Like the commands it runs, which ask at a terminal
and otherwise need `X86SIM_SHIP_ACCEPT_RISK=1`, it refuses one (store build, `upload`, `publish`, any
`ship_mac`; not `--device`, `--simulator` or `validate`) unless the call has `accept_risk: true`. Its description,
the server's instructions and the skill file tell agents to stop, warn the user about Apple's SDK terms and pass it
only if the user accepts the risk ([BUILDING-APPS.md](BUILDING-APPS.md#real-devices-and-publishing)).

Over 120 tools in all (over HTTP also `file_upload_url`). `tools/list` gives the exact list; to count them:
`echo '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | x86sim mcp | jq '.result.tools | length'`.

### A WatchConnectivity app end to end

```
phone_take {paired_watch: true}            -> {phone: "pool-1", watch: "pool-1-watch", ...}
app_install {phone: "pool-1", path: "MyApp.app"}   # the iPhone app with its watch app in Watch/
app_launch {phone: "pool-1", bundle_id: "com.example.myapp"}
app_launch {phone: "pool-1-watch", bundle_id: "com.example.myapp.watchkitapp"}
app_logs {phone: "pool-1", bundle_id: ...}  and  app_logs {phone: "pool-1-watch", bundle_id: ...}
phone_release {phone: "pool-1"}            # both are reset and free again
```

The watch app reaches the watch from the iPhone app (appconduitd), as on a paired Apple simulator. A pool without
watches gets one made for the phone taken (its iOS version's watchOS, the newest model; the first time boots the
pool's watch template once: minutes). Outside a pool: `sim_pair {phone}` makes and pairs a watch; starting either
device of a pair starts the other (`sim_pair_set together=false` to keep them apart).
