# ARKit world tracking from the device's motion

Apple's iOS simulator has no ARKit tracking. With the device feature `arkit` (off by default) x86Sim gives a device's
apps a minimal world-tracking session: `ARWorldTrackingConfiguration.isSupported` is true and a session delivers frames
whose camera turns with the device's attitude, so AR code that gates on support, runs a session, reads `ARFrame`s and
the camera transform (and renders from them) can run. Guest side `host/simshim/compat/simshim_arkit.c` (part of
libsimshim, no process of its own); the attitude is CoreMotion's device motion, which the device feature `motion` and
`x86sim motion` drive ([MOTION.md](MOTION.md)).

## What the runtime has

The iOS 27.2 runtime's ARKit (781.40.6, in the dyld_sim_shared_cache; 2816 functions where a device's has the tracking
engine) is a stub: `+[ARConfiguration isSupported]` returns NO and no configuration overrides it,
`+supportedVideoFormats` is empty, `-[ARSession runWithConfiguration:options:]` only calls `session:didFailWithError:`
with `ARErrorCodeUnsupportedConfiguration` (100). There is no ARKitCore, camera pipeline or visual-inertial odometry in
it. `ARFrame` and `ARCamera` are plain objects whose getters read ivars (`_camera`, `_capturedImage`, `_timestamp`;
`_transform`, `_trackingState`, `_intrinsics`, ...), which is what makes frames possible here.

## Loading

The feature is turned on with `x86sim aot features set arkit on` (`--device NAME`; MCP `feature_set`, the hub's
features) and applies from the device's next start: mksimdevice then sets `X86SIM_ARKIT=1` for the device's processes
(iOS only). libsimshim is in every process; with `X86SIM_ARKIT=1`, in a third-party app or extension (its executable
under `.../Containers/Bundle/Application/`), it changes ARKit once ARKit is loaded: at launch (an app that links it),
or right after the `dlopen` that brought it (the same interposed `dlopen` that loads libsimmotion late). System
processes that load ARKit (SpringBoard, Spotlight, sharingd, ...) keep Apple's simulator answers. Off, nothing changes.

## What libsimshim does

- world, orientation and positional tracking configurations report `isSupported`, with one video format, 1920x1440 at
  30 fps from the back wide camera (also a new configuration's `videoFormat`); face, body, image, object and geo stay
  unsupported (a run with one fails with 100, as before, and stops a run of ours);
- `runWithConfiguration:options:` with one of them keeps a copy of the configuration and starts frames at 30 fps on the
  delegate queue (`session:didUpdateFrame:`, `currentFrame`). The camera is `.limited(.initializing)` for the first
  0.5 s, then `.normal` (`session:cameraDidChangeTrackingState:`). `resetTracking` starts over; `pause` stops the
  frames; running again restarts them. A delegate queue that falls behind gets the newest frames, at most two waiting,
  not a backlog (a tracking change is always delivered);
- the camera transform is the device's attitude, `CMMotionManager` device motion in `xArbitraryZVertical`: from the
  device frame into ARKit's world frame (y up against gravity, x / z horizontal, as ARKit's gravity alignment; the
  heading is CoreMotion's arbitrary one, set when the app's first session started), with ARKit's camera axes (the
  sensor in landscape right: x = device -y, y = device x, looking out of the back along -z). With the `motion` feature
  off there is no device motion and the attitude is the identity: the phone face up, the camera looking down. The
  position stays at the origin: there is no camera image to track it from;
- `capturedImage` is a grey `420f` buffer of the format's size (one, shared by every frame); intrinsics are a
  1920x1440 camera's (fx = fy = 1440, centred), with the matching projection matrix and Euler angles.

## Not done

- Position (translation), planes, anchors, hit tests / raycasts, scene depth, light estimation, world maps.
- A camera image: frames carry a grey buffer.
- ARSCNView: the runtime's is a stub as well. It has no session of its own, keeps one an app gives it, but neither
  becomes its delegate nor moves its point of view with the frames, so SceneKit content is drawn from SceneKit's default
  camera (checked with a probe app). Apps that draw from `ARFrame`'s camera themselves follow the device's motion.
  RealityKit's `ARView` was not checked.
