# Developing x86Sim

Building from source, the repository layout and day-to-day use from the command line. For the
design, see [ARCHITECTURE.md](ARCHITECTURE.md), which also has the map of all documents; for using a built x86Sim,
[USAGE.md](USAGE.md).

## Requirements

- **Linux x86-64** with a recent kernel. Darling needs its usual setup: FUSE/overlayfs and a setuid-root `darling`
  binary (a source build; the AppImage also runs without root, [RELEASE.md](RELEASE.md)).
- **A Vulkan GPU**: NVIDIA (proprietary driver) or AMD (RADV), with `VK_EXT_external_memory_host`. On AMD also
  read-write access to `/dev/udmabuf` (the `udmabuf` module; RADV refuses host-pointer imports of Darling's memory,
  and without udmabuf every buffer is mirrored; [METAL.md](METAL.md#how-buffers-reach-the-gpu)). Development used an
  NVIDIA RTX 5090 and an AMD integrated GPU. Without a usable GPU, a device's GPU setting `cpu` renders on lavapipe and
  `X86SIM_METAL=0` falls back to CoreAnimation's software rendering (not for visionOS, which needs Metal).
- **Darling's build dependencies**: clang/LLVM, cmake, ninja, bison, flex, FUSE, libcap, Python 3, and the rest of
  Darling's [build list](https://docs.darlinghq.org/build-instructions.html); dynarmic also needs boost headers.
- **Rust** (stable, via rustup) for `linux/mtlvk` and metal2vulkan.
- **Python 3** with `PIL` (Pillow) for the build tools and the tests (phones, their setup and the CLI run no Python; `x86sim dev` builds still do). `x86sim io recordVideo` needs `ffmpeg`, and `x86sim dismiss` needs `tesseract`.
- **Apple's simulator runtimes**, not included: `x86sim runtime fetch` downloads them straight from Apple's catalogue
  (no Mac, no Apple ID). It needs [`ipsw`](https://github.com/blacktop/ipsw) and 7-Zip. An iOS 26.x runtime also needs
  `x86sim-dsc-builder` (`build/dsc-builder.sh`) to build its dyld shared cache; fetch looks for it in `bin/`,
  `linux/dsc-builder/target/` and `PATH`, or at the path in `X86SIM_DSC_BUILDER`.
- **No Mac.** Everything builds on Linux (AGENTS.md, [LINUX-BUILD.md](LINUX-BUILD.md)). The simulator-side binaries in
  `host/` and `tests/` are committed, and rebuilding them works here: `make sdks` sets up the SDKs without an Apple ID
  (see *Simulator-side binaries*), and Metal shaders compile with Apple's Metal toolchain, a public download, run
  under Darling. Only XCTest's frameworks and the Swift / UIKit parts need files from Xcode.xip (a free Apple ID),
  which is unpacked on Linux. A Mac (`$X86SIM_MAC`) is used only to compare results with Apple's simulator.

## Layout

```
cli/        x86sim front end (a link to the x86sim binary); cli/libexec: repos.sh (cli/libexec/arm64: the features
            list, placement tables and shipped pre-translate training); cli/lib: configuration and device types
host/       simulator-side code (Mach-O, run inside Darling): simhost (x86_64), arm64host, and arm64 builds under
            host/<name>/arm64 (iOS), arm64-tvos, arm64-watchos, arm64-xros of simfb, indigohid, simhid, simaudio, simax (the
            accessibility reader), simnet (network capture), iosurfaced, metalhostd (+ vkmtl), fpsim2host, fseventsd,
            netconfig, nisimhost, bluetoothsim, openurl, mmhost, pairsimhost, coremlc, ideagent (XCTest's IDE session), simswt
            (Swift Testing's events), xcrt, simshim/{compat,diag}
linux/      native Linux pieces: arm64jit (the JIT host library), mtlvk (Rust, Metal on Vulkan)
tests/      sample apps and sdkcov (tests/apps), arm64 JIT tests (tests/arm64), Metal (tests/metal: mtlprobe +
            shaders), end-to-end checks through MCP (tests/ax, tests/dev, tests/mcp, tests/share, tests/account),
            tests/lldb, tests/profile, tests/web/webcov, perf.py; the hub page in a browser (tests/hub-web: run.mjs,
            frames.mjs for every device type's bezel and screen; tests/hub-latency)
tools/      launcher/: the hub (web/: its page, Rust/Dioxus → WebAssembly; web/hubapi: the API types; core: the one program x86sim, whose subcommands
            include the hub (serve), ctl, aot, mcp and dev); dev/: the dev toolchain's non-Rust files and pins; debug/: core dumps, stacks, stuck processes, Darling install (dinstall.sh);
            count_round.py: the line count of a port round
build/      build scripts for the host/ and tests/ binaries, run on Linux (mac-build-*.sh keep their names;
            linux-env.sh, linux-swiftc.sh, linux-metal.sh, linux-bin/); sdk/: the SDKs; release/: the AppImage
docs/       ARCHITECTURE (with the map of all documents), protocols/, screens/
skills/     x86sim/SKILL.md: the skill file for coding agents
external/   git submodules: darling, dynarmic and metal2vulkan (x86sim branches of the x86sim forks)
```

## Setup

Pre-built: the AppImage from the GitHub releases sets itself up (host checks, Darling, iOS download, first
phone) from the hub's Setup page; see [docs/RELEASE.md](RELEASE.md). From source:

1. **Clone with submodules.** The submodules we change are named by SSH URLs (`git@github.com:`); without an SSH
   key on GitHub, fetch them over HTTPS as CI does. darling-icu's data is in Git LFS, so the LFS filter must be on
   first ([REPOS.md](REPOS.md)).
   ```sh
   git config --global url."https://github.com/".insteadOf "git@github.com:"   # only without an SSH key
   git lfs install
   git clone https://github.com/x86sim/x86sim.git && cd x86sim
   make submodules                       # what the build uses; `clone --recursive` also fetches ~270 MB it never reads
   cp x86sim.env.example x86sim.env      # then edit if needed: paths, GPU settings
   ```
2. **Build the command-line tools and the hub** (`cli/x86sim` links to the `x86sim` binary built here):
   ```sh
   (cd tools/launcher && cargo build --release)   # x86sim: the commands, the hub (x86sim serve), x86sim ctl / aot / mcp
   ```
   Then **get the iOS 27.2 runtime** straight from Apple (about 8 GB download, ~30 GB unpacked):
   ```sh
   cli/x86sim runtime list            # iOS 27.x runtimes in Apple's catalogue
   cli/x86sim runtime fetch 24B8117   # iOS 27.2 -> runtimes/ios-27.2-24B8117-arm64/
   echo ios-27.2-24B8117-arm64 > var/device-a64/runtime
   ```
   It decrypts Apple's archive (`ipsw`), unpacks the APFS image (`7z`), and remakes every symlink 7-Zip gets wrong
   from the image's own listing.
   Apple TV, Apple Watch and Vision Pro: `x86sim runtime list all`, then e.g. `fetch 24K150` (tvOS 27.2, about
   4 GB), `fetch 24S118` (watchOS 27.2) or `fetch 24N120` (visionOS 27.2) into `runtimes/tvos-...` /
   `runtimes/watchos-...` / `runtimes/xros-...`, and
   `x86sim device create --model "Apple TV 4K (3rd generation) (at 1080p)" tv` or `--model "Apple Watch Series 11 (46mm)"
   watch` (the newest runtime of the model's platform). Boot one with `A64_DEVICE=var/device-a64-tv` as usual.
3. **Build and install Darling** (bin/darling must be setuid root, so this asks for sudo):
   ```sh
   make darling-install                  # configures external/darling -> $X86SIM_PREFIX, builds, installs
   ```
4. **Build the Linux pieces:**
   ```sh
   make mtlvk                            # Metal on Vulkan
   linux/arm64jit/install.sh             # the arm64 JIT, installed into Darling
   ```
   In a git worktree without `external/darling` checked out, point the build at the main checkout's Darling build:
   `X86SIM_DARLING_BUILD=<main checkout>/external/darling/build linux/arm64jit/install.sh` (arm64host takes Darling's
   headers from the tree that build dir was configured from).
   The dev tools' wrappers (`~/.local/share/x86sim-dev/{bin,shims}`, the SDK bundle's, `xcode-select -p`'s) belong to
   the x86sim they run: an installed one, or the checkout they point at. Another checkout's x86sim (a worktree's)
   writes its own into `<checkout>/var/dev-wrappers` and leaves them alone (#456).
   **Testing a JIT build without touching the shared prefix:** install it into a copy of the prefix and boot through
   that copy in a user namespace of its own. The setuid launcher always loads from the prefix it was built for, so a
   copy needs `DARLING_ROOTLESS=1`:
   ```sh
   cp -a "$X86SIM_PREFIX" ~/scratch/jit/prefix
   X86SIM_PREFIX=~/scratch/jit/prefix ARM64JIT_BUILD=~/scratch/jit/build linux/arm64jit/install.sh
   X86SIM_PREFIX=~/scratch/jit/prefix DARLING_ROOTLESS=1 A64_DEVICE=var/device-a64-<test phone> A64_KEEP=1 x86sim ctl boot
   ```
   Stop it with `x86sim ctl boot --stop` (same environment) and remove the copy afterwards.
5. **Pre-translate** (optional, much faster boots and app opens):
   `tools/launcher/target/release/x86sim aot --device $PWD/var/device-a64 build --full`, or the hub's
   Pre-translate page.
6. **Boot:** from the hub (`cli/x86sim open`), or `A64_KEEP=1 tools/launcher/target/release/x86sim ctl boot` (see *Usage*). A boot without the
   pre-translated image works too: cold code starts in the translator's interpreter tier
   ([ARCHITECTURE.md](ARCHITECTURE.md#arm64-code-arm64host-and-libarm64jit)).

Commands that need root (installing Darling, killing the setuid `darling` launcher, cores) read the password from
`SUDO_PASS` in the environment or use sudo's prompt or cache. The password is never stored in a file.

## Usage

Phones are started from the hub, with `x86sim aot --device NAME sim start|stop|restart`, or by hand with
`x86sim ctl boot` (`A64_DEVICE=<dir>` for another device, `A64_KEEP=1` to keep it running; `x86sim ctl boot --stop`
stops it). [USAGE.md](USAGE.md) and [AGENT-TOOLS.md](AGENT-TOOLS.md) describe the commands; the
ones used most while developing, with a phone running:

```sh
x86sim open [DEVICE]            # the hub: the screen, mouse = touch, keyboard input
x86sim wait home                # wait for the home screen on the framebuffer
x86sim tap X Y                  # device pixels; also: swipe, pinch, pan2, key, type "text", home, lock
x86sim openurl https://example.com
x86sim app com.apple.Preferences
x86sim install MyApp.app        # an iOS-simulator build (arm64), as xcrun simctl install: icon on the home screen
x86sim launch com.example.myapp -arg value   # as simctl launch; also: x86sim uninstall com.example.myapp
x86sim launch --console --terminate-running-process com.example.myapp   # stdout/stderr here (--console-pty: a pty)
x86sim location set 48.8584,2.2945                 # simulated location; `location start|list|run|clear`
x86sim terminate com.example.myapp
x86sim get_app_container com.example.myapp data   # app | data | groups | <group id> (Linux paths)
x86sim listapps [--json]
x86sim push com.example.myapp payload.json   # simulated remote notification
x86sim addmedia photo.jpg clip.mov           # into the Photos library
x86sim log stream --process mobiletimerd    # any process's os_log, as the phone's own `log stream` prints it
x86sim log show --app com.example.myapp --last 5m   # what logd stored (--match TEXT, --level debug, --style ndjson)
x86sim log stream --app com.example.myapp    # the app's os_log (relaunched; libsimshim formats it into a file)
x86sim io recordVideo --secs 10 out.mp4      # also: x86sim io screenshot out.png
x86sim screenshot shot.png 3    # newest frame, scaled down 3x
x86sim logs [label] | fps 10
x86sim device models|list|create --model "iPhone 17 Pro" [name]
tests/perf.py all               # short performance run (idle CPU, launch times, frame times, touch latency)
```

Useful environment variables: `X86SIM_METAL=all|backboardd|0` (GPU for every process, the default / backboardd only /
software rendering), `MTLVK_DEVICE_ID=auto|cpu|<id>` (the GPU, [METAL.md](METAL.md#gpu-selection)),
`X86SIM_A64_INTERP=N` (the interpreter tier's threshold, 0 = off), `X86SIM_A64_JITCACHE=0` / `X86SIM_A64_AOT=0` (no
translation cache / no image), `A64_JOBS=min|slim|std|full`, `A64_DROP="label ..."`, `X86SIM_NODT=all,-<label>` (os_log
text for one job), `X86SIM_INSERT=host/simshim/diag/...` (diagnostic shims, built with `make mac-diag`),
`X86SIM_MDNS=0`, `X86SIM_JETSAM=0`, `X86SIM_MEM_MAX`. Debugging: `tools/debug/` (`lastcrash.sh`, `stuck.sh <process>`,
`allstacks.sh`, `sigctx.py`).

Experiments with a device's jobs, read by mksimdevice at each boot (core `mksimdevice.rs`):
`X86SIM_EAGER=1` (every job with Mach services starts at boot as Apple ships it, not at its first lookup),
`X86SIM_EAGER_JOBS=label,...` (these too; the boot always adds `com.apple.appconduitd`), `X86SIM_DELAY_SB=1`
(SpringBoard not at load), `X86SIM_FF_SKIP=label,...` (these jobs' plists keep their feature-flag conditions
unresolved), `X86SIM_ASSISTANTD=dictation` (the old slim assistantd: its launch events dropped, only the Mach services in
`X86SIM_ASSISTANTD_MACH`, default `com.apple.assistant.dictation`), `X86SIM_BOOTSTRAP_SYSTEM=1` (a job that runs
`launchctl bootstrap system` on the daemons dir), `X86SIM_ALWAYS_ON=1` (keeps the model's always-on display, which
x86Sim turns off: SimFramebuffer shows every frame as drawn, so the always-on flipbook showed clocks minutes ahead).

A job sees only the environment launchd_sim gives it, not the boot's: `X86SIM_JOBENV="label:K=V;label:K=V"` adds
variables to one of the runtime's jobs (e.g. `com.apple.SurfBoard:X86SIM_XR_BLANK=1`). The switches libsimshim reads
in system processes reach them this way:
- Workarounds (docs/WORKAROUNDS.md) kept as Apple's: `X86SIM_XR_PULSE=1`, `X86SIM_XR_RUN=0`, `X86SIM_XR_BLANK=1`,
  `X86SIM_XR_PRESENCE=0` (visionOS), `X86SIM_CHUIS_FAST=0` (watchOS face snapshots),
  `X86SIM_XCTEST_BUTTON_SENDER=0` (testmanagerd).
- Diagnostics (visionOS): `X86SIM_XR_ERRLOG` (wakeboardd logs compositor-layer errors with their userInfo, and Metal
  shared-texture calls), `X86SIM_XR_EVLOG` (shared event handles as they cross processes), `X86SIM_XR_INLOG` (what
  RealitySimulation's digitizer input gets), `X86SIM_XR_HOOKS="Class:sel,..."` (the first 40 calls of up to 8
  one-argument methods).
- `X86SIM_STATEDUMP=<guest dir>` keeps the job's state-capture handlers; creating `<dir>/req` writes them to
  `<dir>/<pid>.<n>` (simshim.c has the details).
- The diagnostic shims for `X86SIM_INSERT` (`host/simshim/diag`) pick their processes by name: `X86SIM_ATTRDIAG`
  (getattrlist calls; without it the names in the device's `data/oslog.filter`), `X86SIM_CACHEDIAG` (dyld shared-cache
  lookups by CFBundle's paths, default `com.apple.WebKit.WebContent`), `X86SIM_NILDICT` (dictionaries given a nil
  object, default `Spotlight`); logs in the device's `var/log/`.

### FoundationModels through a Mac

Apple's simulators run the system language model (FoundationModels, `SystemLanguageModel`) on the Mac they run on. To get
it on iOS / iPadOS and visionOS devices here, point `X86SIM_FM_RELAY` at a Mac with Apple Intelligence turned on
(`1`: `$X86SIM_MAC`, or `user@host`) in `x86sim.env` or the environment of the hub; the next boot uses it. The Mac
needs ssh key login (BatchMode) and the Command Line Tools (`clang`); nothing is installed or left running there:
the relay builds its Mac end into `~/Library/Caches/x86sim-fmrelay/` and runs it over ssh only while a device uses the
model. The Mac's `modelmanagerd` must offer `com.apple.modelmanager.simulator` (where Xcode's simulators get the model:
`launchctl print system/com.apple.modelmanagerd` lists it under endpoints); no SIP or security change is involved.

The device then runs `modelmanagerd`, `modelcatalogd`, `generativeexperiencesd` and `dasd` as Apple's simulator does,
and `host/mmhost` in place of the Mac's service, which hands each connection to `x86sim ctl fmrelay`; that one
replays it to the Mac's `modelmanagerd` message for message (`host/mmhost/xpcwire.h`). The model reads available about
a minute after boot (on Apple's simulator too: `generativeexperiencesd`'s boot task decides it). If the Mac can't be
reached the model stays `modelNotReady`, as on a Mac without the service. Off (the default), none of this runs.
`X86SIM_FMRELAY_TRACE=1` (the boot's environment) has the Mac end trace each relayed message; `2` also their contents.
visionOS: as on Apple's simulator the model reads available and generation is refused (ModelManagerError 1026).

## Simulator-side binaries

Everything builds on Linux (AGENTS.md); `docs/LINUX-BUILD.md` lists every committed binary and generated file, where
it was made and how it rebuilds here.

The Mach-O files in `host/` and `tests/` (`simhost`, `arm64host`, `SimFramebuffer.framework`, `SimulatorHID.framework`,
`libsimshim.dylib`, `libsimaudio.dylib`, `iosurfaced`, `metalhostd`, `fpsim2host`, `netconfig`, `openurl`, `mtlprobe`,
`iosprobe`, the probes, diagnostic shims and sample apps) are our own code and are committed, so nothing needs building
to run. To rebuild them on Linux, put the SDKs in `sdks/` (gitignored, never committed), then run the usual scripts,
e.g. `make mac` and `build/mac-build-arm64-shims.sh`: with `sdks/` present they build locally (`build/linux-env.sh`:
clang + ld64.lld, `build/linux-swiftc.sh`). Two ways to fill `sdks/`:

- **`make sdks`: no Mac, no Xcode, no Apple ID.** `build/sdk/macos-sdk.py` downloads `MacOSX.sdk` from Apple's public
  software-update CDN (the Command Line Tools SDK package `xcode-select --install` fetches; about 70 MB).
  `build/sdk/sim-sdk.py` then assembles a substitute `iPhoneSimulator.sdk`: link stubs (`.tbd`) generated from the
  `dyld_sim_shared_cache` of a runtime in `runtimes/` (which `x86sim runtime fetch` downloads), plus the macOS SDK's headers,
  which are the same for everything our C and Objective-C code includes (where iOS differs, a patched copy or a minimal
  header of our own). Against the 27.2 runtime and macOS 27.2 SDK it rebuilds every C / Objective-C binary in `host/`
  and `tests/` byte-identically to Xcode's SDK (apart from clang's random temp-object names). Not covered: Swift and
  UIKit (`tests/arm64/objcswift.swift`, `sleepprobe.swift`, `tests/apps`), which need Xcode's own SDK. Using these
  files means accepting Apple's SDK agreement.
- **From Xcode.xip** (a free Apple ID; `x86sim account download-xcode` fetches it, and it is unpacked on Linux, never
  copied from a Mac): Xcode's own `iPhoneSimulator.sdk` and `MacOSX.sdk` in `sdks/`, its watchOS and visionOS SDKs as
  `sdks/WatchSimulator-xcode.sdk` and `sdks/XRSimulator-xcode.sdk` (the test apps and simax build against those: the
  plain ones are the substitutes), plus for the Swift parts `sdks/swift-6.4.2/` (swift.org's Linux toolchain) and
  `sdks/swift-lib/` (the Darwin Swift resource dir of Xcode's toolchain); `build/linux-swiftc.sh` lists what it reads.

tvOS and watchOS builds of the same binaries (`host/<name>/arm64-tvos`, `arm64-watchos`) take
`X86SIM_PLATFORM=tvos|watchos build/mac-build-arm64-shims.sh ...` and their own SDK in `sdks/`: `AppleTVSimulator.sdk`
and `WatchSimulator.sdk`, from Xcode or made by `build/sdk/sim-sdk.py --runtime runtimes/<tvos-|watchos-...>` like
the iOS one. Xcode's WatchSimulator.sdk has no IOKit, IOSurface, Metal or SystemConfiguration (private on watchOS),
which our binaries need: use the substitute for watchOS.

`cargo install apple-codesign` for signing either way. Metal shaders (`xcrun metal` / `metallib`, the probe library and
sdkcov's Core Image kernels) compile with Apple's own Metal toolchain, a public download like the runtimes: `x86sim
dev setup metal` (or `build/metal-toolchain.py fetch`, which runs it: about 840 MB from Apple, resumed when
interrupted, 380 MB kept in `~/.local/share/omarchy-apple-dev/metal/metal-<build>/`; `path` prints it). It runs under
Darling as `x86sim tool metal|metallib` (core `dev/setup/metal.rs`, the same one app builds use); `build/linux-metal.sh`
is that command with this checkout's `sdks/` for `-sdk`, and `inspect` lists a metallib's functions. An install an
older `metal-toolchain.py` left in `sdks/metal-<build>/` is still found. The visionOS builds (`host/<name>/arm64-xros`) take `X86SIM_PLATFORM=xros` and
`XRSimulator.sdk` in the same way.

A committed binary can be checked against its source this way too: rebuild it and compare (the only differences
should be the LC_UUID, the code signature and clang's temp-object names in the debug map).

## Change-fit checks

`tests/ci/fit.sh` (CI's `fit` job on every pull request; a second or two, no phone, no SDK) checks that a change fits
the project; run it before pushing (`--base REV` to compare with something other than origin/main):

- **Settings documented** (`env_knobs.py`): every `X86SIM_*` / `MTLVK_*` variable the code reads is named in
  `docs/*.md`, `x86sim.env.example` or the CLI help: a setting where its feature is documented, a variable x86Sim
  sets for itself in [Internal variables](#internal-variables). `tests/ci/env-knobs.baseline` lists the ones that were
  not when the check came in; document one and drop its line, never add one.
- **Architecture rules** (`arch_lint.py`, `arch-rules.toml`): only the files listed there read cgroup membership, spell
  out the Darwin SDK path (`dev::darwin_bundle()`), stop processes by pattern (`pkill`/`killall`/`pgrep -f`; AGENTS.md)
  or put script files in `/tmp`. A new site is a review question: use the shared helper, or add the file with its reason.
- **Guest binaries with their sources** (`guest_binaries.py`, `guest-binaries.toml`): CI cannot rebuild the binaries
  above (their SDKs come from Xcode.xip), so it checks that a source change comes with a rebuild of every platform's
  binary, that a binary changes only with its source, that each is built for its directory's platform, that a changed
  one carries no home-directory path, and that the `*.src` hashes beside xcrt, simswt and coremlc are current. A
  deliberate exception (a comment-only change, a rebuild fixing an older build) is a line in the pull request's
  description or a commit message: `Guest-binaries: <group> <why>`.

## Internal variables

Read by the code but not settings: x86Sim sets them for its own child processes, or a build script, test or harness
does. Setting one by hand breaks what sets it or does nothing useful. User settings are documented with their feature.

- **Set by the AppImage's AppRun** (`build/release/AppRun`): `X86SIM_APP` (the payload copy; marks an AppImage run),
  `X86SIM_VERSION`, `X86SIM_DARLING_ID`, `X86SIM_DARLING_STAGE` (where setup copies Darling from).
- **Set at build time**: `X86SIM_GIT_VERSION` (core `build.rs`, compiled in; the environment's value is ignored).
- **Set by cli/lib/config.sh**: `X86SIM_ARCH` (always `arm64`; the boot and the pool set it too; only lengthens the
  in-device open timeout), `X86SIM_DARLING` (derived from `X86SIM_PREFIX`, which is the setting),
  `X86SIM_LIMITS_FROM_FILE` (which limits came from a file, so a long-lived parent drops them).
- **Set by the boot for what it starts**: `X86SIM_DPREFIX` (the phone's own Darling prefix), `X86SIM_AUDIO_PLAYBACK`
  (from `X86SIM_AUDIO`, for the simaudio service), `X86SIM_FMRELAY_SOCK` (mmhost's relay socket), `X86SIM_HOST_STORE`
  (netconfig's job), `X86SIM_RWI_SOCKET` (webinspectord's listener path, bound by libsimshim), `X86SIM_ARKIT`
  (mksimdevice, with the device feature `arkit`: libsimshim's ARKit tracking in third-party apps, protocols/ARKIT.md).
- **Set by the CLI for itself**: `X86SIM_PHONE_GIVEN` (`x86sim --phone` was given), `X86SIM_OSLOG_DIR`
  (`x86sim launch --oslog`).
- **Set by `x86sim test` in a test process or the app it drives**: `X86SIM_XCTEST_ATTACHMENTS`,
  `X86SIM_XCTEST_APP_OUTPUT`, `X86SIM_XCTEST_ENUMERATE`, `X86SIM_SWT_EVENTS`, `X86SIM_SWT_ISSUES`, `X86SIM_SWT_LIST`.
- **Set by the dev toolchain between Swift Build and its tools** (core `dev/xcodebuild/`, `dev/build/kmp.rs`):
  `X86SIM_SWBUILD_REAL`, `X86SIM_SWBUILD_EVENTS`, `X86SIM_SWBUILD_CONTINUE_AFTER_ERRORS` (xcodebuild's
  `-continueBuildingAfterErrors`), `X86SIM_PROVISIONING_REAL`, `X86SIM_SWEETPAD_LLVM` (from the user's
  `SWEETPAD_LLVM`), `X86SIM_SWIFT_EXEC_MANIFEST` (from the user's `SWIFT_EXEC_MANIFEST` / `SWIFT_EXEC`),
  `X86SIM_KMP_INIT`, `X86SIM_KMP_XCODE` (Gradle inside an Xcode build phase).
- **Overrides for x86Sim's developers** (a rebuilt or moved piece): `X86SIM_IDEAGENT` (the ideagent binary `x86sim
  test` uses for the IDE session), `X86SIM_DARLING_ROOT` (the Darling tree a prefix is healed from, default
  `darling-prefix/libexec/darling`), `X86SIM_SDKS` (the SDK dir `build/linux-swiftc.sh` and `host/simswt/build.sh`
  use), `X86SIM_WEB_TOOLS` (`build/web.sh`'s pinned Tailwind, default `~/.cache/x86sim/web-tools`).
- **Tests, harnesses and fixtures**: `X86SIM_BIN` (the x86sim the repo's tests run), `MTLVK_BIN`
  (`tests/metal/run-probe-a64.sh`'s own), `X86SIM_LIMITS_DIR`, `X86SIM_LIMITS_PROC`, `X86SIM_LIMITS_SCAN`,
  `X86SIM_LIMITS_STOP`, `X86SIM_LIMITS_LOAD`, `X86SIM_LIMITS_MEMAVAIL_MB` (limits tests: another state dir, /proc,
  stop command or readings), `X86SIM_RUN_USER_BASE` (another `/run/user`), `X86SIM_MCP_IDLE_FREE_S` (an MCP session's
  idle life, default 300), `X86SIM_MCP_TEST_PANIC` (`tests/mcp/panic.sh`), `X86SIM_ASC_API`, `X86SIM_ASC_POLL` (a fake
  App Store Connect, its poll interval), `X86SIM_TEST_RCODESIGN` (the ship tests' fake rcodesign),
  `X86SIM_DEVAPP_MAX_MB` (a lower `devapp convert` size cap, never a higher one), `X86SIM_AOT_DEBUG_FAIL` (pre-translate
  chunks left out as if their builder had died, to test the retry), `X86SIM_XCODEBUILD_NOTES` (the xcodebuild
  stand-in's own lines to a file, for the parity harness), `X86SIM_OPT` (`build/release/install-helper.sh` in tests),
  `X86SIM_DARWIN_SDK` (`tests/apps/build-ipa.sh`), `X86SIM_SDK` (`tests/metal/coverage`), `X86SIM_XIP`
  (`tests/account`), `X86SIM_PHONE_SLOTS` (`tests/dev`), `X86SIM_LAT_DUMP` (`tests/hub-latency`),
  `X86SIM_DESCRIBE_CORPUS`, `X86SIM_STRAY_PREFIX`, `X86SIM_TEST_SWIFT53`, `X86SIM_TEST_SWIFT53_EXPECT` (ignored or
  opt-in Rust tests).
- **Read where nothing passes them in** (x86Sim's own jobs get a fixed environment): `X86SIM_VKMTL_DUMP_DIR`,
  `X86SIM_VKMTL_KEEP_ON_LOSS` (metalhostd), `X86SIM_FP_HOSTVERSION` (fpsim2host), `X86SIM_FSE_DEBUG` (fseventsd; the
  file `$HOME/tmp/x86sim-fseventsd.debug` does the same), `X86SIM_FMRELAY_NO_SIM2HOST` (the relay's Mac end).

## Counting a port round

A port round reports the Rust it added against the Python and shell it replaced. `tools/count_round.py BASE` counts,
on the working tree against the round's base commit, the Rust added (code, comments and tests apart; `tests.rs`, files
under `tests/` and everything from `#[cfg(test)]` on are tests) and the Python and shell code removed (docstrings,
comments and test files left out), with the ratio. Code the diff cannot see, such as a submodule the round removed,
is counted from a checkout of it at the base: `--also DIR --only GLOB... --skip GLOB...`. `-v` lists the areas.

## Shipped pre-translate training

`cli/libexec/arm64/training-<build>.x86t` holds the code blocks each program ran (addresses and how many programs ran
them; no code or content) on the machine that made the release. The planner counts it with the install's own profiles,
so a new install's first image already holds what apps run. Refresh it after using the system apps on a dev build,
adding to what it holds (`--merge`: a block keeps the higher program count) and any other cache dirs (an AppImage
install's `~/.cache/x86sim/jc-<build>`; each dir adds every program's newest profile, a program's blocks counted once):

    T=cli/libexec/arm64/training-24B8117.x86t
    tools/launcher/target/release/x86sim aot --jc ~/scratch/x86sim/jc-24B8117 export-training \
        --out $T --merge $T ~/.cache/x86sim/jc-24B8117
