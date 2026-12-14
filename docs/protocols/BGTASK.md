# Background work for apps

What a device's system does for an app in the background, which Apple's simulator does not:

- runs its registered `BGAppRefreshTask` / `BGProcessingTask` on demand (`x86sim bgtask BUNDLEID IDENTIFIER`), as
  Xcode's LLDB command `e -l objc -- (void)[[BGTaskScheduler sharedScheduler] _simulateLaunchForTaskWithIdentifier:@"ID"]`
  does on a device, and expires it (`--expire`, `_simulateExpirationForTaskWithIdentifier:`);
- hands a content-available push to `application(_:didReceiveRemoteNotification:fetchCompletionHandler:)`
  (`x86sim push`).

An app that is not running is launched in the background first, as dasd or a push launches it on a device. It is the
device feature `bgtask`, off by default: without it apps get Apple's simulator behaviour. `x86sim bgtask BUNDLEID
IDENTIFIER` turns it on, from the device's next start (`x86sim aot features set bgtask on|off`, the hub's features).
Guest side `host/simbg/simbg.m` (`libsimbg.dylib`) and its loader in `host/simshim/compat/simshim.c`
(`shim_applibs`); host side `tools/launcher/core/src/bgtask.rs` (`x86sim bgtask`, `bin/ax_parts/bgtask.rs`; and
`simctl.rs`'s `push`).

## Why

In the iOS 27.2 runtime, BackgroundTasks links no DuetActivityScheduler and never reaches dasd:

- `-[BGTaskScheduler _unsafe_submitTaskRequest:legacySubmission:completionHandler:]` fails every request for a
  registered identifier with `BGTaskSchedulerErrorDomain` 1, "BGTaskScheduler is not available on this platform.";
- `-getPendingTaskRequestsWithCompletionHandler:` always answers an empty list;
- so `_simulateLaunchForTaskWithIdentifier:` only logs "No task request with identifier ... has been scheduled". Past
  that check it would abort: `-[BGTaskScheduler _runTask:registration:]` (and `BGAppRefreshTask`'s
  `setTaskCompletedWithSuccess:`, and `_simulateExpirationForTaskWithIdentifier:`) ask the task for `_activity`,
  which the simulator's `BGTask` doesn't have.

The runtime's usernotificationsd delivers no content-available push:
`-[UNCRemoteNotificationServer _scheduleContentAvailablePushActivityForMessage:bundleIdentifier:]` only logs
"Content-available push notifications are only supported on-device". A payload with nothing to show is refused by
CoreSimulatorBridge's `send_push_notification` with `UNErrorDomain` 1401, "Notification has no user visible content".

dasd itself is not needed (nothing in the simulator's BackgroundTasks talks to it), so no job is added.

## In the app

libsimshim dlopens `X86SIM_BG_DYLIB` (mksimdevice sets it with `X86SIM_BG_DIR`, `<device>/data/x86sim-bg` as the guest
sees it, when the device feature `bgtask` is on) into third-party apps, not their extensions, once UIKit is loaded: at
launch, or right after the `dlopen` that brought it. libsimbg:

- keeps submissions as dasd would: `<dir>/<bundle id>/pending.json`, across launches, at most one app refresh and ten
  processing requests (`BGTaskSchedulerErrorDomain` 2 past that), a resubmission replacing the request. Requests for
  unregistered identifiers, from extensions and continued-processing requests go to Apple's code as before;
- answers `getPendingTaskRequestsWithCompletionHandler:`, `cancelTaskRequestWithIdentifier:` and
  `cancelAllTaskRequests` from that list;
- gives `BGTask` an `_activity` that answers nil (a simulated task's);
- writes `<dir>/<bundle id>/ready` (`{"pid": N}`) at `UIApplicationDidFinishLaunchingNotification`, after the app
  registered its launch handlers, and takes requests from then on;
- logs submissions, runs, completions (with their success), expirations and pushes in `<dir>/<bundle id>/events.jsonl`
  (past 1 MiB it becomes `events.old.jsonl` and a new one starts).

Nothing in it runs inside the initializers that load it beyond the method replacements: `+[BGTaskScheduler initialize]`
waits for RunningBoard's queue, which can be waiting for dyld's loader lock that the initializers hold, so the methods
are found with `class_copyMethodList` (no `+initialize`) and the classes are not retained there.

## Requests

The host writes `<dir>/<bundle id>/request` (by rename) and posts the darwin notification `com.x86sim.bg.<bundle id>`
in the device with the runtime's `notifyutil -p` (run there as `x86sim spawn` runs a program, as `xcrun simctl spawn
booted notifyutil -p` on a Mac). libsimbg reads the request on the main queue (once per nonce) and writes
`result.<nonce>`:

```
{"nonce": "...", "action": "launch", "identifier": "ID"}    Apple's _simulateLaunchForTaskWithIdentifier:, after its checks
{"nonce": "...", "action": "expire", "identifier": "ID"}    Apple's _simulateExpirationForTaskWithIdentifier:
{"nonce": "...", "action": "push", "payload": {...}}         the delegate's fetch method
{"nonce": "...", "ok": true|false, "error": "...", "pid": N, "state": UIApplicationState, ...}   the answer
```

A `launch` is answered once the task is in the scheduler's running tasks (its launch handler is then queued), or with
what Apple's method would only log:
- no launch handler registered;
- no such request pending (the pending ones are named);
- the task is already running.

A `push` is answered when the delegate has been called. Its completion handler's result (`newData`, `noData`,
`failed`) goes to the events.

## Background time

- **A running app:** the host posts and waits up to 5 s. A suspended app gets the notification once it runs again, so the
  host then makes a background launch, which resumes it, and waits 25 s more.
- **An app that is not running:** it is launched in the background (FrontBoard's activate-suspended open, as
  `x86sim push` makes for content-available), and the host waits for its `ready`.
- **While a task or a push runs in the background:** libsimbg holds a UIKit background task (RunningBoard's assertion,
  about 30 s). When that time runs out, the running tasks' expiration handlers are called (as dasd expires a device's
  task whose time is up), and the app is let go 2 s later.
- **Processing tasks:** a device may give them minutes; here they get the same 30 s.

## Pushes

`x86sim push` (MCP `sim_push`) with `aps.content-available` 1, on a device whose `bgtask` feature was on when it
started:
- with nothing to show, the payload goes only to the app;
- with an alert, sound or badge, the Bridge (Apple's, or x86Sim's own) posts the notification as before, and the app
  gets the background part also when the alert is refused (`UNErrorDomain` 2003 for an app that never asked to
  notify), as on a device.

Without the feature the push goes to the Bridge alone, as in Apple's simulator (nothing to show: `UNErrorDomain` 1401),
and `x86sim push` says on stderr that the app gets no content-available push.

The launch options of an app launched this way have no `remoteNotification` key.
