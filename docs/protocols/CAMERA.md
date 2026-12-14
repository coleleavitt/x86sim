# The virtual camera

What AVFoundation's capture classes see in a device's third-party apps with the device feature `camera`: a back and a
front camera (`AVCaptureDevice`, `DiscoverySession`, formats and presets as on a device), and capture sessions that
run: the preview layer, video data outputs, photos (JPEG) and QR codes through `AVCaptureMetadataOutput`. Their
frames are an image, a video or the host's webcam (`x86sim camera`). Apple's simulator has no camera.
Guest side `host/simcam/simcam.m` (`libsimcam.dylib`) and its loader in `host/simshim/compat/simshim.c`; host side
`tools/launcher/core/src/camera.rs` (the source and the status, used by `x86sim camera`, `bin/ctl_parts/camera.rs`)
and `tools/launcher/core/src/services/simcam.rs` (the frame server, `x86sim ctl simcam`). The design:
[ARCHITECTURE.md](../ARCHITECTURE.md#camera-simcam).

## Why a stand-in

The iOS 27.2 runtime has no capture daemon (no mediaserverd or cameracaptured) to stand in for. Its CMCapture is a
simulator build (`CameraCapture_Sim`): AVFCapture talks to two in-process Fig objects only, a
`FigCaptureSourceManager` that hands out one stand-in source without attributes (so no `AVCaptureDevice` is listed)
and a `FigCaptureSession` class (`captureSessionSimulator_*`) whose StartRunning does nothing. libsimcam replaces
both in the app's own process and leaves AVFoundation as Apple ships it.

## Loading

libsimshim is in every process. It does nothing for the camera unless `X86SIM_CAMERA_DYLIB` is set (mksimdevice sets
it with `X86SIM_CAMERA_SOCKET`, the frame server's socket, when the device feature `camera` is on: off by default,
`x86sim camera set` / `webcam` turn it on from the next start) and the executable is a third-party app or extension
(under `.../Containers/Bundle/Application/`). Then it dlopens the library once CMCapture is loaded: at launch (an app
that links AVFoundation's capture classes), or right after the `dlopen` that brought it. System processes keep Apple's
simulator behaviour. iOS only (iPhone and iPad).

With the feature on, the boot also starts the frame server, `x86sim ctl simcam SOCKET DEVICE` (`simcam.sock` in the
phone's sockets dir, `rundir::sockets`; its log `<state>/simcam.log`); it is idle until a capture session runs.
libsimcam checks the session class it patches (`FigCaptureSession`'s base class version 2 or later, its own version 1)
and leaves CMCapture alone, with a line on stderr, when the runtime's differs.

## The source

`<device>/camera.json`, replaced by rename (`x86sim camera set` / `webcam`; `off` removes it). Missing: no camera.

```
{"source": "file", "path": "/abs/clip.mp4", "fit": false}
{"source": "webcam", "path": "/dev/video0", "size": "1280x720"}
```

`fit`: the whole source in view (letterboxed) rather than filling the frame (cropped); missing, an image fits and a
video or a webcam fills. An image is one of png, jpg, jpeg, bmp, tif, tiff, webp, heic, heif, avif, ppm, pgm, jxl (by
its extension); anything else ffmpeg reads is a video, looped.

## The socket

One connection per request. The guest writes one line:

- `x86C 1 info`: the answer is `on DESCRIPTION` or `off`. libsimcam asks at each device discovery
  (`-[FigCaptureSourceManager copySourcesWithType:]`); `off` lists no camera. An app lists cameras once, so one started
  while the camera was off needs a relaunch.
- `x86C 1 stream W H FOURCC FPS back|front ROT MIRROR`: the answer is `ok W H FOURCC FPS`, `off` or `err MESSAGE`.
  FOURCC is `420v`, `420f` or `BGRA`; ROT the buffers' turn from the sensor's, degrees clockwise (the video data
  output connection's `videoRotationAngle`), MIRROR 0 or 1. W and H are made even and kept within 16-4096, FPS
  within 1-60.

After `ok` the server sends frames until either side closes the connection. Each is a 24-byte header (little endian:
u32 `x86F`, u32 payload bytes, u32 meta bytes, u32 flags (0), u64 sequence), the meta, then the payload: NV12 (the Y
plane, then the CbCr plane) or BGRA, rows unpadded. The meta is JSON from the QR reader, sent only when its result
changed: `{"codes": [{"type": "qr", "text": ..., "version": ..., "ecc": ..., "mask": ..., "corners": [[x, y] x 4]}]}`
with the corners in the frame's pixels. A guest that falls behind gets the newest frame (frames in between are
skipped, ffmpeg is never slowed). libsimcam ends a stream whose header is out of step (another magic, a payload not
the size W x H asks for, meta over 1 MiB) and connects again.

## Frames

ffmpeg reads the source (an image looped at the frame rate, a video with `-re -stream_loop -1`, a webcam with `-f
v4l2`), scales it to fill (or fit in) a portrait frame, turns it a quarter counterclockwise into the landscape sensor's
frame, then as the connection asks (ROT, MIRROR), and writes raw frames (`420f` full range, `420v` video range). So
the scene shows upright in a portrait preview, as a phone held upright sees it. The server looks at camera.json's
time every 300 ms: a new source restarts ffmpeg on running streams; with none they get black frames. An ffmpeg that
ends by itself (a file it cannot read, a busy webcam) gives black frames and is started again after 2 s. The QR reader
(rqrr) reads the newest frame's luma five times a second, at half size above 1280 pixels wide.

## Status

`simcam.status` beside the socket (JSON), which `x86sim camera status` prints: each stream's size, format, frame
rate, facing, frames sent, source and start time, the QR codes in view, and the last ffmpeg failure.

## Diagnostics

`X86SIM_CAMERA_LOG=1` in an app's environment (`x86sim launch --env X86SIM_CAMERA_LOG=1 BUNDLEID`): libsimcam logs
what it does (discovery, configurations, streams, photos) on the app's stderr.
