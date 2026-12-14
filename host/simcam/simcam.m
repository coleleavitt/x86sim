// x86Sim: the virtual camera (libsimcam.dylib). Apple's simulator has no camera: its CMCapture is a simulator build
// (CameraCapture_Sim) whose FigCaptureSourceManager hands out one stand-in source with no attributes (AVFCapture lists
// no device from it) and whose FigCaptureSession (captureSessionSimulator_*) never runs: StartRunning does nothing,
// SetConfiguration posts an error. There is no capture daemon to stand in for (no mediaserverd / cameracaptured in the
// runtime): AVFoundation's capture classes talk to these two in-process Fig objects only, through notifications on the
// local CMNotificationCenter. So this replaces the two at that boundary and leaves AVFoundation as Apple ships it:
//   - -[FigCaptureSourceManager copySourcesWithType:] returns a back and a front camera (Fig sources of our own class,
//     with FigCaptureSourceAttributes and FigCaptureSourceVideoFormats built from dictionaries as on a device);
//   - the simulator session's vtable (one object class, found through FigCaptureSessionCreate) gets our SetConfiguration,
//     StartRunning, StopRunning, still image and section property entries, which run a session whose configuration names
//     our sources (any other configuration still goes to Apple's), and post what AVFCapture waits for: configuration
//     committed / live, started / stopped, a FigLocalQueue per video data and metadata sink (frames as CMSampleBuffers),
//     a CAImageQueue per preview sink (AVCaptureVideoPreviewLayer shows it), the photo sink's capture notifications with
//     the photo's JPEG in an IOSurface.
// Frames come from the host: x86sim ctl simcam (core services/simcam.rs) decodes an image, a video (looped) or a V4L2
// webcam with ffmpeg and streams raw frames over X86SIM_CAMERA_SOCKET; with no source set (x86sim camera off) there is
// no camera, as in Apple's simulator. libsimshim dlopens this library into a third-party app that loads CMCapture
// (X86SIM_CAMERA_DYLIB and X86SIM_CAMERA_SOCKET, set by mksimdevice with the device feature "camera"; protocol:
// docs/protocols/CAMERA.md). X86SIM_CAMERA_LOG=1 (x86sim launch --env): what it does, on stderr.
#import <Foundation/Foundation.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <IOSurface/IOSurfaceRef.h>
#import <QuartzCore/QuartzCore.h>
#import <ImageIO/ImageIO.h>
#import <VideoToolbox/VideoToolbox.h>
#import <objc/runtime.h>
#import <objc/message.h>
#include <dlfcn.h>
#include <mach/mach.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <pthread.h>
#include <unistd.h>
#include <errno.h>

static int g_log;
#define LOG(...) do { if (g_log) { fprintf(stderr, "simcam: " __VA_ARGS__); fputc('\n', stderr); } } while (0)
#define WARN(...) do { fprintf(stderr, "simcam: " __VA_ARGS__); fputc('\n', stderr); } while (0)

// ---- Apple's private entry points and constants, looked up at run time (no SDK stubs for CMCapture / CMCaptureCore)

typedef OSStatus (*DerivedCreateFn)(CFAllocatorRef, const void*, const void*, CFTypeRef*);
static DerivedCreateFn pCMDerivedObjectCreate;
static void* (*pCMBaseObjectGetDerivedStorage)(CFTypeRef);
static const void* (*pCMBaseObjectGetVTable)(CFTypeRef);
static CFTypeRef (*pCMNotificationCenterGetDefaultLocalCenter)(void);
static OSStatus (*pCMNotificationCenterPostNotification)(CFTypeRef, CFStringRef, CFTypeRef, CFTypeRef, uint32_t);
static const void* (*pFigCaptureSourceGetClassID)(void);
static OSStatus (*pFigCaptureSessionCreate)(CFAllocatorRef, void*, void*, CFTypeRef*);
static OSStatus (*pFigLocalQueueCreate)(CFAllocatorRef, int, CFTypeRef*);
static OSStatus (*pFigLocalQueueEnqueue)(CFTypeRef, void*, void*);
static void* (*pFigCaptureGetTCCServer)(void);
static int (*pFigCaptureTCCAccessPreflight)(void*, CFStringRef);
static CFTypeRef (*pCAImageQueueCreate)(uint32_t, uint32_t, uint32_t);
static Boolean (*pCAImageQueueInsertImage)(CFTypeRef, int, uint64_t, uint32_t, void*, void*, double);
static Boolean (*pCAImageQueueInsertImageWithRotation)(CFTypeRef, int, uint64_t, uint32_t, uint32_t, void*, void*, double);
static void (*pCAImageQueueCollect)(CFTypeRef);

static void* sym(const char* name)
{
	void* p = dlsym(RTLD_DEFAULT, name);
	if (!p)
		WARN("missing %s", name);
	return p;
}
static CFStringRef K(const char* name)
{
	CFStringRef* p = (CFStringRef*) dlsym(RTLD_DEFAULT, name);
	if (!p || !*p) {
		WARN("missing constant %s", name);
		return CFSTR("x86sim-missing");
	}
	return *p;
}

// notification names and payload keys (CMCapture, CMCaptureCore, CMCaptureDevice, Quagga, TCC)
static CFStringRef kNConfigCommitted, kNConfigLive, kNDidStart, kNDidStop, kNLocalQueue, kNImageQueue, kNDidStartPreviewing,
	kNDidStopPreviewing, kNFirstPreviewFrame, kNPrepared, kNWillBegin, kNWillCapture, kNDidCapture, kNStillComplete, kNReady;
static CFStringRef kPConfigID, kPError, kPSection, kPSettings, kPSurface, kPSurfaceSize, kPCodec, kPFileType, kPMetadata,
	kPPTS, kPPreviewSurface, kPHostTime, kPLocalQueue, kPImageQueue, kPRotation, kPIQWidth, kPIQHeight, kPStillW, kPStillH,
	kPPreviewW, kPPreviewH, kPManifest;
static CFStringRef kSAttributes, kSFormats, kSLocked, kFMinRate, kFMaxRate, kFSensorW, kFSensorH, kTCCCamera;
static CFStringRef kBCount, kBArray, kBTimestamp, kBRect, kBCorners, kBDecode, kBType, kBRaw, kBQRVersion, kBQRECC, kBQRMask,
	kBarcodeTypeQR;

static int resolve(void)
{
	pCMDerivedObjectCreate = (DerivedCreateFn) sym("CMDerivedObjectCreate");
	pCMBaseObjectGetDerivedStorage = sym("CMBaseObjectGetDerivedStorage");
	pCMBaseObjectGetVTable = sym("CMBaseObjectGetVTable");
	pCMNotificationCenterGetDefaultLocalCenter = sym("CMNotificationCenterGetDefaultLocalCenter");
	pCMNotificationCenterPostNotification = sym("CMNotificationCenterPostNotification");
	pFigCaptureSourceGetClassID = sym("FigCaptureSourceGetClassID");
	pFigCaptureSessionCreate = sym("FigCaptureSessionCreate");
	pFigLocalQueueCreate = sym("FigLocalQueueCreate");
	pFigLocalQueueEnqueue = sym("FigLocalQueueEnqueue");
	pFigCaptureGetTCCServer = sym("FigCaptureGetTCCServer");
	pFigCaptureTCCAccessPreflight = sym("FigCaptureTCCAccessPreflight");
	pCAImageQueueCreate = sym("CAImageQueueCreate");
	pCAImageQueueInsertImage = sym("CAImageQueueInsertImage");
	pCAImageQueueInsertImageWithRotation = sym("CAImageQueueInsertImageWithRotation");
	pCAImageQueueCollect = sym("CAImageQueueCollect");
	if (!pCMDerivedObjectCreate || !pCMBaseObjectGetDerivedStorage || !pCMBaseObjectGetVTable || !pCMNotificationCenterPostNotification ||
		!pCMNotificationCenterGetDefaultLocalCenter || !pFigCaptureSourceGetClassID || !pFigCaptureSessionCreate || !pFigLocalQueueCreate ||
		!pFigLocalQueueEnqueue)
		return 0;
	kNConfigCommitted = K("kFigCaptureSessionNotification_ConfigurationCommitted");
	kNConfigLive = K("kFigCaptureSessionNotification_ConfigurationDidBecomeLive");
	kNDidStart = K("kFigCaptureSessionNotification_DidStartRunning");
	kNDidStop = K("kFigCaptureSessionNotification_DidStopRunning");
	kNLocalQueue = K("kFigCaptureSessionSinkNotification_LocalQueueUpdated");
	kNImageQueue = K("kFigCaptureSessionVideoPreviewSinkNotification_ImageQueueUpdated");
	kNDidStartPreviewing = K("kFigCaptureSessionPreviewSinkNotification_DidStartPreviewing");
	kNDidStopPreviewing = K("kFigCaptureSessionPreviewSinkNotification_DidStopPreviewing");
	kNFirstPreviewFrame = K("kFigCaptureSessionPreviewSinkNotification_DidDisplayFirstPreviewFrame");
	kNPrepared = K("kFigCaptureSessionIrisStillImageSinkNotification_PreparationComplete");
	kNWillBegin = K("kFigCaptureSessionIrisStillImageSinkNotification_WillBeginCapture");
	kNWillCapture = K("kFigCaptureSessionIrisStillImageSinkNotification_WillCaptureStillImage");
	kNDidCapture = K("kFigCaptureSessionIrisStillImageSinkNotification_DidCaptureStillImage");
	kNStillComplete = K("kFigCaptureSessionIrisStillImageSinkNotification_StillImageComplete");
	kNReady = K("kFigCaptureSessionIrisStillImageSinkNotification_ReadyForResponsiveRequest");
	kPConfigID = K("kFigCaptureSessionNotificationPayloadKey_ConfigurationID");
	kPError = K("kFigCaptureSessionNotificationPayloadKey_ErrorStatus");
	kPSection = K("kFigCaptureSessionNotificationPayloadKey_SectionID");
	kPSettings = K("kFigCaptureSessionNotificationPayloadKey_SettingsID");
	kPSurface = K("kFigCaptureSessionNotificationPayloadKey_Surface");
	kPSurfaceSize = K("kFigCaptureSessionNotificationPayloadKey_SurfaceSize");
	kPCodec = K("kFigCaptureSessionNotificationPayloadKey_PhotoCodec");
	kPFileType = K("kFigCaptureSessionNotificationPayloadKey_PhotoFileType");
	kPMetadata = K("kFigCaptureSessionNotificationPayloadKey_Metadata");
	kPPTS = K("kFigCaptureSessionNotificationPayloadKey_PresentationTimestamp");
	kPPreviewSurface = K("kFigCaptureSessionNotificationPayloadKey_PreviewSurface");
	kPHostTime = K("kFigCaptureSessionNotificationPayloadKey_HostTimeUs");
	kPLocalQueue = K("kFigCaptureSessionLocalQueueUpdatedNotificationPayloadKey_LocalQueue");
	kPImageQueue = K("kFigCaptureSessionImageQueueUpdatedNotificationPayloadKey_ImageQueue");
	kPRotation = K("kFigCaptureSessionImageQueueUpdatedNotificationPayloadKey_RotationDegrees");
	kPIQWidth = K("kFigCaptureSessionImageQueueUpdatedNotificationPayloadKey_ImageQueueWidth");
	kPIQHeight = K("kFigCaptureSessionImageQueueUpdatedNotificationPayloadKey_ImageQueueHeight");
	kPStillW = K("kFigCaptureSessionWillBeginCaptureNotificationPayloadKey_StillWidth");
	kPStillH = K("kFigCaptureSessionWillBeginCaptureNotificationPayloadKey_StillHeight");
	kPPreviewW = K("kFigCaptureSessionWillBeginCaptureNotificationPayloadKey_PreviewWidth");
	kPPreviewH = K("kFigCaptureSessionWillBeginCaptureNotificationPayloadKey_PreviewHeight");
	kPManifest = K("kFigCaptureSessionWillBeginCaptureNotificationPayloadKey_PhotoManifest");
	kSAttributes = K("kFigCaptureSourceProperty_Attributes");
	kSFormats = K("kFigCaptureSourceProperty_Formats");
	kSLocked = K("kFigCaptureSourceProperty_LockedForConfiguration");
	kFMinRate = K("kFigSupportedFormat_VideoMinFrameRate");
	kFMaxRate = K("kFigSupportedFormat_VideoMaxFrameRate");
	kFSensorW = K("kFigCaptureStreamVideoFormatKey_SensorWidth");
	kFSensorH = K("kFigCaptureStreamVideoFormatKey_SensorHeight");
	kTCCCamera = K("kTCCServiceCamera");
	kBCount = K("kFigCaptureSampleBufferAttachmentKey_BarcodeMetadataObjectsCount");
	kBArray = K("kFigCaptureSampleBufferAttachmentKey_BarcodeMetadataObjectsArray");
	kBTimestamp = K("kFigBarcodeScannerSampleBufferProcessorMetadata_Timestamp");
	kBRect = K("kFigBarcodeScannerSampleBufferProcessorMetadata_BarcodeRect");
	kBCorners = K("kFigBarcodeScannerSampleBufferProcessorMetadata_BarcodeCorners");
	kBDecode = K("kFigBarcodeScannerSampleBufferProcessorMetadata_BarcodeDecodeData");
	kBType = K("kFigBarcodeScannerSampleBufferProcessorMetadata_BarcodeType");
	kBRaw = K("kFigBarcodeScannerSampleBufferProcessorMetadata_BarcodeRawData");
	kBQRVersion = K("kFigBarcodeScannerSampleBufferProcessorMetadata_QRSymbolVersion");
	kBQRECC = K("kFigBarcodeScannerSampleBufferProcessorMetadata_QRErrorCorrectionLevel");
	kBQRMask = K("kFigBarcodeScannerSampleBufferProcessorMetadata_QRMASK");
	if (!dlsym(RTLD_DEFAULT, "kBarcodeTypeQR"))
		dlopen("/System/Library/PrivateFrameworks/Quagga.framework/Quagga", RTLD_NOW | RTLD_GLOBAL);
	kBarcodeTypeQR = K("kBarcodeTypeQR");
	return 1;
}

// ---- the host's frame server (x86sim ctl simcam). Requests are one line, "x86C 1 info" or
// "x86C 1 stream W H FOURCC FPS back|front ROT MIRROR" (the video data output connection's turn and mirroring, which the
// host applies as the capture server would); the answer is one line ("on DESC" / "off"; "ok W H FOURCC FPS" / "off" /
// "err MSG"), then for a stream frames: a 24-byte header (u32 'x86F', u32 payload bytes, u32 meta bytes, u32 flags,
// u64 sequence; little endian), the meta (JSON, the host's barcode reader: {"codes":[...]}) and the payload (NV12:
// the Y plane then the CbCr plane; BGRA: rows), both without row padding.

static const char* g_socket;

static int cam_connect(void)
{
	if (!g_socket || !*g_socket || strlen(g_socket) >= sizeof(((struct sockaddr_un*) 0)->sun_path))
		return -1;
	int s = socket(AF_UNIX, SOCK_STREAM, 0);
	if (s < 0)
		return -1;
	struct sockaddr_un a = {.sun_family = AF_UNIX};
	strlcpy(a.sun_path, g_socket, sizeof a.sun_path);
	if (connect(s, (struct sockaddr*) &a, sizeof a) < 0) {
		close(s);
		return -1;
	}
	int one = 1;
	setsockopt(s, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
	return s;
}

static int read_full(int s, void* p, size_t n)
{
	char* b = p;
	while (n) {
		ssize_t k = read(s, b, n);
		if (k < 0 && errno == EINTR)
			continue;
		if (k <= 0)
			return -1;
		b += k;
		n -= (size_t) k;
	}
	return 0;
}

static int read_line(int s, char* buf, size_t cap)
{
	size_t i = 0;
	while (i + 1 < cap) {
		char c;
		if (read_full(s, &c, 1) < 0)
			return -1;
		if (c == '\n')
			break;
		buf[i++] = c;
	}
	buf[i] = 0;
	return 0;
}

static int write_all(int s, const char* p)
{
	size_t n = strlen(p);
	while (n) {
		ssize_t k = write(s, p, n);
		if (k < 0 && errno == EINTR)
			continue;
		if (k <= 0)
			return -1;
		p += k;
		n -= (size_t) k;
	}
	return 0;
}

// Whether the host has a source set (x86sim camera set / webcam): without one there is no camera, as in Apple's
// simulator. Asked at each device discovery.
static BOOL cam_on(void)
{
	int s = cam_connect();
	if (s < 0)
		return NO;
	char line[512] = "";
	struct timeval tv = {.tv_sec = 2};
	setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
	BOOL on = write_all(s, "x86C 1 info\n") == 0 && read_line(s, line, sizeof line) == 0 && !strncmp(line, "on", 2);
	close(s);
	LOG("host camera: %s", line[0] ? line : "(no answer)");
	return on;
}

// ---- sources: AVCaptureDevices come from FigCaptureSource objects (CMBaseObject class FigCaptureSource) whose
// "Attributes" is a FigCaptureSourceAttributes and "Formats" an array of FigCaptureSourceVideoFormat, both made from
// the dictionaries a device's capture stack builds them from (-initWithAttributesDictionary:,
// -initWithFigCaptureStreamFormatDictionary:).

typedef struct {
	uintptr_t version;
	size_t derivedStorageSize;
	void* equal;
	OSStatus (*invalidate)(CFTypeRef);
	void (*finalize)(CFTypeRef);
	CFStringRef (*copyDebugDescription)(CFTypeRef);
	OSStatus (*copyProperty)(CFTypeRef, CFStringRef, CFAllocatorRef, void*);
	OSStatus (*setProperty)(CFTypeRef, CFStringRef, CFTypeRef);
	void* reserved[8];
} BaseClass;

typedef struct {
	uintptr_t version;
	OSStatus (*lockForConfiguration)(CFTypeRef);
	OSStatus (*unlockForConfiguration)(CFTypeRef);
	OSStatus (*checkTCCAccess)(CFTypeRef);
	void* reserved[16];
} SourceClass;

// FigCaptureSession's class (kFigCaptureSessionSimulator_FigCaptureSessionSimulatorClass in iOS 27.2's CMCapture)
typedef struct {
	uintptr_t version;
	OSStatus (*setSectionProperty)(CFTypeRef, CFStringRef, CFStringRef, CFTypeRef);
	OSStatus (*copySectionProperty)(CFTypeRef, CFStringRef, CFStringRef, CFAllocatorRef, void*);
	OSStatus (*setConfiguration)(CFTypeRef, id);
	OSStatus (*startRunning)(CFTypeRef);
	OSStatus (*stopRunning)(CFTypeRef);
	void* fileSink[4];
	OSStatus (*stillImageSinkCaptureImage)(CFTypeRef, CFStringRef, id);
	OSStatus (*stillImageSinkPrepareToCaptureBracket)(CFTypeRef, CFStringRef, id);
	OSStatus (*irisStillImageSinkCaptureImage)(CFTypeRef, CFStringRef, id);
	OSStatus (*irisStillImageSinkPrepareToCapture)(CFTypeRef, CFStringRef, id);
} SessionClass;

typedef struct {
	uintptr_t reserved;
	const BaseClass* base;
	const void* derived;
} VTable;

enum { kErrValueNotAvailable = -12783, kErrNotAuthorized = -12782 };

@interface X86SimCamSource : NSObject
@property(nonatomic) int position; // 1 back, 2 front (AVCaptureDevicePosition)
@property(nonatomic, copy) NSString* uniqueID;
@property(nonatomic, strong) id attributes;
@property(nonatomic, strong) NSArray* formats;
@property(nonatomic, strong) NSMutableDictionary* props;
@property(atomic) int locks; // LockForConfiguration nesting: AVCaptureFigVideoDevice -isLockedForConfiguration asks for it
@end
@implementation X86SimCamSource
@end

static X86SimCamSource* source_of(CFTypeRef obj)
{
	void** st = pCMBaseObjectGetDerivedStorage(obj);
	return st ? (__bridge X86SimCamSource*) *st : nil;
}

static OSStatus src_invalidate(CFTypeRef obj) { return 0; }
static void src_finalize(CFTypeRef obj)
{
	void** st = pCMBaseObjectGetDerivedStorage(obj);
	if (st && *st) {
		CFRelease(*st);
		*st = NULL;
	}
}
static CFStringRef src_desc(CFTypeRef obj)
{
	return CFStringCreateWithFormat(NULL, NULL, CFSTR("<x86Sim virtual camera %@>"), (__bridge CFStringRef) source_of(obj).uniqueID);
}
static OSStatus src_copyProperty(CFTypeRef obj, CFStringRef key, CFAllocatorRef a, void* out)
{
	X86SimCamSource* s = source_of(obj);
	id v = nil;
	if (CFEqual(key, kSAttributes))
		v = s.attributes;
	else if (CFEqual(key, kSLocked))
		v = @(s.locks > 0);
	else if (CFEqual(key, kSFormats))
		v = s.formats;
	else
		@synchronized(s) { v = s.props[(__bridge NSString*) key]; }
	if (g_log > 1)
		LOG("source %s copyProperty %s -> %s", s.uniqueID.UTF8String, [(__bridge NSString*) key UTF8String], v ? "value" : "none");
	*(CFTypeRef*) out = v ? CFBridgingRetain(v) : NULL;
	return v ? 0 : kErrValueNotAvailable;
}
static OSStatus src_setProperty(CFTypeRef obj, CFStringRef key, CFTypeRef value)
{
	X86SimCamSource* s = source_of(obj);
	LOG("source %s setProperty %s", s.uniqueID.UTF8String, [(__bridge NSString*) key UTF8String]);
	@synchronized(s) { s.props[(__bridge NSString*) key] = (__bridge id) value; }
	return 0;
}
static OSStatus src_lock(CFTypeRef obj)
{
	X86SimCamSource* s = source_of(obj);
	@synchronized(s) { s.locks++; }
	return 0;
}
static OSStatus src_unlock(CFTypeRef obj)
{
	X86SimCamSource* s = source_of(obj);
	@synchronized(s) {
		if (s.locks > 0)
			s.locks--;
	}
	return 0;
}
static OSStatus src_tcc(CFTypeRef obj)
{
	if (!pFigCaptureTCCAccessPreflight || !pFigCaptureGetTCCServer)
		return 0;
	return pFigCaptureTCCAccessPreflight(pFigCaptureGetTCCServer(), kTCCCamera) == 0 ? 0 : kErrNotAuthorized;
}

static const BaseClass kSrcBase = {2, sizeof(void*), NULL, src_invalidate, src_finalize, src_desc, src_copyProperty, src_setProperty};
static const SourceClass kSrcClass = {1, src_lock, src_unlock, src_tcc};
static const VTable kSrcVTable = {0, &kSrcBase, &kSrcClass};

// The formats: 4:3 and 16:9 at the sizes apps ask presets for, each as 420v and 420f, 1-30 fps. The sensor is mounted
// in landscape as on an iPhone: buffers are landscape and a portrait preview turns them by 90 degrees (the host renders
// the scene that way, so it shows upright in a portrait app).
static NSArray* make_formats(int position)
{
	struct { int w, h; NSArray* presets; BOOL def; } dims[] = {
		{640, 480, @[@"AVCaptureSessionPreset640x480", @"AVCaptureSessionPresetLow", @"AVCaptureSessionPresetMedium"], NO},
		{1280, 720, @[@"AVCaptureSessionPreset1280x720", @"AVCaptureSessionPresetiFrame960x540", @"AVCaptureSessionPresetiFrame1280x720"], NO},
		{1920, 1080, @[@"AVCaptureSessionPresetHigh", @"AVCaptureSessionPreset1920x1080", @"AVCaptureSessionPresetInputPriority"], NO},
		{1920, 1440, @[@"AVCaptureSessionPresetPhoto"], YES},
	};
	Class cls = objc_getClass("FigCaptureSourceVideoFormat");
	NSMutableArray* out = [NSMutableArray array];
	int index = 0;
	for (size_t i = 0; i < sizeof dims / sizeof dims[0]; i++) {
		for (int full = 0; full < 2; full++) {
			OSType pf = full ? kCVPixelFormatType_420YpCbCr8BiPlanarFullRange : kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
			NSMutableDictionary* d = [@{
				@"Name" : [NSString stringWithFormat:@"x86sim_%s_%dx%d", position == 2 ? "front" : "back", dims[i].w, dims[i].h],
				(__bridge NSString*) kCVPixelBufferPixelFormatTypeKey : @(pf),
				(__bridge NSString*) kCVPixelBufferWidthKey : @(dims[i].w),
				(__bridge NSString*) kCVPixelBufferHeightKey : @(dims[i].h),
				@"Index" : @(index++),
				(__bridge NSString*) kFMinRate : @1.0f,
				(__bridge NSString*) kFMaxRate : @30.0f,
				@"VideoDefaultMinFrameRate" : @30.0f,
				@"VideoDefaultMaxFrameRate" : @30.0f,
				(__bridge NSString*) kFSensorW : @4032,
				(__bridge NSString*) kFSensorH : @3024,
				// degrees; 0 / 180 would be a sensor mounted in portrait (AVCaptureIsSensorMountedInPortraitOrientation)
				@"SensorOrientation" : @90,
				@"AVCaptureSessionPresets" : dims[i].presets,
			} mutableCopy];
			if (dims[i].def && full)
				d[@"DefaultActiveFormat"] = @YES;
			id f = ((id (*)(id, SEL, id)) objc_msgSend)([cls alloc], sel_registerName("initWithFigCaptureStreamFormatDictionary:"), d);
			if (f)
				[out addObject:f];
		}
	}
	return out;
}

static NSArray* g_sources; // of CFTypeRef (bridged), the back and front cameras

static CFTypeRef make_source(int position)
{
	NSString* uid = [NSString stringWithFormat:@"com.apple.avfoundation.avcapturedevice.built-in_video:%d", position == 2 ? 1 : 0];
	NSDictionary* attrs = @{
		@"UniqueID" : uid,
		@"ModelID" : uid,
		@"Manufacturer" : @"Apple Inc.",
		@"LocalizedName" : position == 2 ? @"Front Camera" : @"Back Camera",
		@"NonLocalizedName" : position == 2 ? @"Front Camera" : @"Back Camera",
		@"Position" : @(position),
		@"DeviceType" : @2, // FigCaptureSourceDeviceType wide angle (AVCaptureDeviceTypeBuiltInWideAngleCamera)
		@"SourceType" : @1,
		@"FocalLength" : @6.86f,
		@"LensAperture" : @1.78f,
		@"AvailableNonObjectDetectionMetadataIdentifiers" : @[@"mdta/com.apple.quicktime.detected-machine-readable-code.QR"],
	};
	X86SimCamSource* s = [X86SimCamSource new];
	s.position = position;
	s.uniqueID = uid;
	s.attributes = ((id (*)(id, SEL, id)) objc_msgSend)([objc_getClass("FigCaptureSourceAttributes") alloc], sel_registerName("initWithAttributesDictionary:"), attrs);
	s.formats = make_formats(position);
	s.props = [NSMutableDictionary dictionary];
	CFTypeRef obj = NULL;
	OSStatus err = pCMDerivedObjectCreate(kCFAllocatorDefault, &kSrcVTable, pFigCaptureSourceGetClassID(), &obj);
	if (err || !obj) {
		WARN("CMDerivedObjectCreate (source): %d", (int) err);
		return NULL;
	}
	*(void**) pCMBaseObjectGetDerivedStorage(obj) = (void*) CFBridgingRetain(s);
	LOG("source %s: %lu formats", uid.UTF8String, (unsigned long) s.formats.count);
	return obj;
}

static X86SimCamSource* our_source(id src)
{
	for (id o in g_sources)
		if (o == src)
			return source_of((__bridge CFTypeRef) o);
	return nil;
}

typedef id (*CopySourcesFn)(id, SEL, int) NS_RETURNS_RETAINED;
static CopySourcesFn orig_copySources;
// copySourcesWithType: hands its caller a retained array (the copy family)
static id hook_copySources(id self, SEL sel, int type) NS_RETURNS_RETAINED;
static id hook_copySources(id self, SEL sel, int type)
{
	static dispatch_once_t once;
	if (type == 1 && cam_on()) {
		dispatch_once(&once, ^{
			NSMutableArray* a = [NSMutableArray array];
			for (int pos = 1; pos <= 2; pos++) {
				CFTypeRef s = make_source(pos);
				if (s)
					[a addObject:CFBridgingRelease(s)];
			}
			g_sources = a;
		});
		// copy: the caller owns the result
		return [g_sources copy];
	}
	return orig_copySources(self, sel, type);
}

// ---- frames from the host

@class X86SimCamSession;
static void session_deliver(X86SimCamSession* s, CVPixelBufferRef pb, NSDictionary* meta, CMTime pts);

@interface X86SimCamStream : NSObject
@property(nonatomic) int width, height, fps, position;
@property(nonatomic) int rotation; // what the video data output's connection asks: degrees clockwise from the sensor's
@property(nonatomic) BOOL mirrored;
@property(nonatomic) OSType format;
@property(nonatomic, weak) X86SimCamSession* session;
@property(atomic) BOOL stopped;
@property(atomic) int fd;
- (void)start;
- (void)stop;
@end

@implementation X86SimCamStream {
	CVPixelBufferPoolRef _pool;
}

- (void)dealloc
{
	if (_pool)
		CVPixelBufferPoolRelease(_pool);
}

static void fourcc_str(OSType f, char out[5])
{
	out[0] = (char) (f >> 24), out[1] = (char) (f >> 16), out[2] = (char) (f >> 8), out[3] = (char) f, out[4] = 0;
}

- (CVPixelBufferPoolRef)pool
{
	if (!_pool) {
		NSDictionary* a = @{
			(__bridge NSString*) kCVPixelBufferPixelFormatTypeKey : @(self.format),
			(__bridge NSString*) kCVPixelBufferWidthKey : @(self.width),
			(__bridge NSString*) kCVPixelBufferHeightKey : @(self.height),
			(__bridge NSString*) kCVPixelBufferIOSurfacePropertiesKey : @{},
		};
		CVReturn r = CVPixelBufferPoolCreate(NULL, (__bridge CFDictionaryRef) @{(__bridge NSString*) kCVPixelBufferPoolMinimumBufferCountKey : @4},
			(__bridge CFDictionaryRef) a, &_pool);
		if (r)
			WARN("CVPixelBufferPoolCreate: %d", r);
	}
	return _pool;
}

// one plane ("rows" rows of "rowBytes") from the socket into a buffer whose rows are "stride" apart
static int read_plane(int fd, uint8_t* dst, size_t stride, size_t rowBytes, size_t rows)
{
	if (stride == rowBytes)
		return read_full(fd, dst, rowBytes * rows);
	for (size_t y = 0; y < rows; y++)
		if (read_full(fd, dst + y * stride, rowBytes) < 0)
			return -1;
	return 0;
}

- (void)run
{
	char fcc[5];
	fourcc_str(self.format, fcc);
	int warned = 0;
	while (!self.stopped) {
		int fd = cam_connect();
		if (fd < 0) {
			if (!warned++)
				WARN("no frame server at %s", g_socket ?: "(unset)");
			usleep(500000);
			continue;
		}
		self.fd = fd;
		char req[160], line[512] = "";
		snprintf(req, sizeof req, "x86C 1 stream %d %d %s %d %s %d %d\n", self.width, self.height, fcc, self.fps, self.position == 2 ? "front" : "back",
			self.rotation, self.mirrored ? 1 : 0);
		int ow = 0, oh = 0;
		if (write_all(fd, req) < 0 || read_line(fd, line, sizeof line) < 0 || sscanf(line, "ok %d %d", &ow, &oh) != 2 ||
			ow != self.width || oh != self.height) {
			WARN("frame server: %s", line);
			close(fd);
			self.fd = -1;
			usleep(1000000);
			continue;
		}
		LOG("streaming %s", line);
		uint64_t frames = 0;
		// the size of each frame: NV12's two planes or BGRA, rows unpadded (anything else is a stream out of step)
		size_t expect = self.format == kCVPixelFormatType_32BGRA ? (size_t) self.width * self.height * 4 : (size_t) self.width * self.height * 3 / 2;
		while (!self.stopped) {
			struct {
				uint32_t magic, bytes, meta, flags;
				uint64_t seq;
			} h;
			if (read_full(fd, &h, sizeof h) < 0 || h.magic != 0x46363878 /* "x86F" */ || h.bytes != expect || h.meta > (1u << 20)) {
				if (!self.stopped)
					WARN("frame stream ended (%llu frames)", (unsigned long long) frames);
				break;
			}
			NSDictionary* meta = nil;
			if (h.meta) {
				NSMutableData* m = [NSMutableData dataWithLength:h.meta];
				if (read_full(fd, m.mutableBytes, h.meta) < 0)
					break;
				id j = [NSJSONSerialization JSONObjectWithData:m options:0 error:NULL];
				meta = [j isKindOfClass:[NSDictionary class]] ? j : nil;
			}
			CVPixelBufferRef pb = NULL;
			CVPixelBufferPoolRef pool = [self pool];
			if (!pool || CVPixelBufferPoolCreatePixelBuffer(NULL, pool, &pb) || !pb) {
				// no buffer: drain the frame
				static uint8_t sink[65536];
				for (uint32_t left = h.bytes; left;) {
					uint32_t n = left < sizeof sink ? left : (uint32_t) sizeof sink;
					if (read_full(fd, sink, n) < 0)
						break;
					left -= n;
				}
				continue;
			}
			CVPixelBufferLockBaseAddress(pb, 0);
			int bad = 0;
			size_t w = (size_t) self.width, hh = (size_t) self.height;
			if (CVPixelBufferIsPlanar(pb)) {
				bad |= read_plane(fd, CVPixelBufferGetBaseAddressOfPlane(pb, 0), CVPixelBufferGetBytesPerRowOfPlane(pb, 0), w, hh);
				bad |= read_plane(fd, CVPixelBufferGetBaseAddressOfPlane(pb, 1), CVPixelBufferGetBytesPerRowOfPlane(pb, 1), w, hh / 2);
			} else {
				bad |= read_plane(fd, CVPixelBufferGetBaseAddress(pb), CVPixelBufferGetBytesPerRow(pb), w * 4, hh);
			}
			CVPixelBufferUnlockBaseAddress(pb, 0);
			if (bad) {
				CVPixelBufferRelease(pb);
				break;
			}
			CVBufferSetAttachment(pb, kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
			CVBufferSetAttachment(pb, kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
			CVBufferSetAttachment(pb, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVAttachmentMode_ShouldPropagate);
			frames++;
			X86SimCamSession* s = self.session;
			if (s) {
				@autoreleasepool {
					session_deliver(s, pb, meta, CMClockGetTime(CMClockGetHostTimeClock()));
				}
			}
			CVPixelBufferRelease(pb);
		}
		close(fd);
		self.fd = -1;
	}
	LOG("stream stopped");
}

- (void)start
{
	self.fd = -1;
	[NSThread detachNewThreadSelector:@selector(run) toTarget:self withObject:nil];
}

- (void)stop
{
	self.stopped = YES;
	int fd = self.fd;
	if (fd >= 0)
		shutdown(fd, SHUT_RDWR);
}
@end

// ---- the session

enum { kSinkPreview = 1, kSinkStill = 3, kSinkVideoData = 6, kSinkMetadata = 8, kSinkIris = 10 };

#pragma pack(push, 4)
// a FigLocalQueue message (CMCapture's FigLocalQueueEnqueue copies 20 bytes; type 3 = a sample buffer at offset 4,
// which AVCaptureVideoDataOutput / AVCaptureMetadataOutput -_handleLocalQueueMessage: hand to -_processSampleBuffer:)
typedef struct {
	int32_t type;
	CFTypeRef object;
	int32_t reserved[2];
} LocalQueueMessage;
#pragma pack(pop)

@interface X86SimCamSink : NSObject
@property(nonatomic, copy) NSString* sinkID;
@property(nonatomic) int type;
@property(nonatomic, strong) id connection;
@property(nonatomic) CFTypeRef queue; // FigLocalQueue or CAImageQueue, retained
@property(atomic) BOOL shown;
@property(atomic) BOOL hadCodes;
@property(nonatomic) uint32_t flip; // a preview's CAImageQueue image flags: its mirroring against the stream's
@end
@implementation X86SimCamSink
- (void)dealloc
{
	if (_queue)
		CFRelease(_queue);
}
@end

@interface X86SimCamSession : NSObject
@property(nonatomic) CFTypeRef ref; // not retained: the FigCaptureSession that owns this
@property(nonatomic, strong) dispatch_queue_t notifyQueue, workQueue, photoQueue;
@property(nonatomic, strong) id config;
@property(atomic) BOOL running;
@property(atomic) BOOL dead; // its FigCaptureSession is invalidated or gone: nothing more is posted for it
@property(atomic, strong) NSArray<X86SimCamSink*>* sinks;
@property(nonatomic, strong) X86SimCamSource* source;
@property(nonatomic, strong) X86SimCamStream* stream;
@property(nonatomic) CVPixelBufferRef latest; // retained, under @synchronized
@property(nonatomic) CMTime latestPTS;
@end
@implementation X86SimCamSession
- (void)dealloc
{
	if (_latest)
		CVPixelBufferRelease(_latest);
}
@end

static CFMutableDictionaryRef g_sessions; // FigCaptureSession pointer (not retained) -> X86SimCamSession; under g_lock
static NSObject* g_lock;
static BaseClass g_origSessionBase;
static SessionClass g_origSession;

static X86SimCamSession* session_for(CFTypeRef ref)
{
	@synchronized(g_lock) { return (__bridge X86SimCamSession*) CFDictionaryGetValue(g_sessions, ref); }
}

static void post(X86SimCamSession* s, CFStringRef name, NSDictionary* payload)
{
	CFTypeRef ref = s.ref;
	if (s.dead)
		return;
	if (g_log > 1)
		LOG("post %s %s", [(__bridge NSString*) name UTF8String], payload.description.UTF8String);
	else
		LOG("post %s", [(__bridge NSString*) name UTF8String]);
	CFRetain(ref);
	dispatch_async(s.notifyQueue, ^{
		pCMNotificationCenterPostNotification(pCMNotificationCenterGetDefaultLocalCenter(), name, ref, (__bridge CFTypeRef) payload, 0);
		CFRelease(ref);
	});
}

static id msg(id o, const char* sel) { return o && [o respondsToSelector:sel_registerName(sel)] ? ((id (*)(id, SEL)) objc_msgSend)(o, sel_registerName(sel)) : nil; }
static long long msg_ll(id o, const char* sel) { return o && [o respondsToSelector:sel_registerName(sel)] ? ((long long (*)(id, SEL)) objc_msgSend)(o, sel_registerName(sel)) : 0; }
static int msg_i(id o, const char* sel) { return o && [o respondsToSelector:sel_registerName(sel)] ? ((int (*)(id, SEL)) objc_msgSend)(o, sel_registerName(sel)) : 0; }
static BOOL msg_b(id o, const char* sel) { return o && [o respondsToSelector:sel_registerName(sel)] ? ((BOOL (*)(id, SEL)) objc_msgSend)(o, sel_registerName(sel)) : NO; }

// the configuration's connections whose source is one of ours (nil: none, the session stays Apple's)
static NSArray* our_connections(id config, X86SimCamSource* __strong* src)
{
	NSMutableArray* out = [NSMutableArray array];
	for (id c in msg(config, "connectionConfigurations")) {
		X86SimCamSource* s = our_source(msg(msg(c, "sourceConfiguration"), "source"));
		if (!s)
			continue;
		if (src)
			*src = s;
		[out addObject:c];
	}
	return out.count ? out : nil;
}

static int sink_type(id connection) { return msg_i(msg(connection, "sinkConfiguration"), "sinkType"); }
static NSString* sink_id(id connection) { return msg(msg(connection, "sinkConfiguration"), "sinkID"); }

// What the frame stream must be: a video data output's size and pixel format when there is one (its connection's
// output size and format, as AVCaptureVideoDataOutput's videoSettings and the session preset resolve them), else the
// source format's size. The preview and photo sinks use the same frames.
static void stream_shape(NSArray* conns, int* w, int* h, OSType* fmt, int* rot, BOOL* mirror)
{
	*w = 1920, *h = 1080, *fmt = kCVPixelFormatType_32BGRA, *rot = 0, *mirror = NO;
	BOOL vdo = NO;
	for (id c in conns) {
		id req = msg(msg(c, "sourceConfiguration"), "requiredFormat");
		if (req && !vdo) {
			long long d = msg_ll(req, "dimensions");
			if ((int) d > 0 && (int) (d >> 32) > 0)
				*w = (int) d, *h = (int) (d >> 32);
		}
		if (sink_type(c) == kSinkVideoData) {
			int ow = msg_i(c, "outputWidth"), oh = msg_i(c, "outputHeight");
			OSType of = (OSType) msg_i(c, "outputFormat");
			if (ow > 0 && oh > 0)
				*w = ow, *h = oh;
			if (of)
				*fmt = of;
			// the connection's videoRotationAngle / isVideoMirrored: the capture server turns the buffers (iOS 17)
			*rot = ((msg_i(c, "rotationDegrees") % 360) + 360) % 360;
			*mirror = msg_b(c, "mirroringEnabled");
			vdo = YES;
		}
	}
	// the host's NV12 / BGRA: other formats come as the nearest of the two
	if (*fmt != kCVPixelFormatType_420YpCbCr8BiPlanarFullRange && *fmt != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange)
		*fmt = kCVPixelFormatType_32BGRA;
	*w &= ~1, *h &= ~1;
}

static void sinks_start(X86SimCamSession* s)
{
	for (X86SimCamSink* k in s.sinks) {
		if (k.type == kSinkVideoData || k.type == kSinkMetadata) {
			CFTypeRef q = NULL;
			OSStatus e = pFigLocalQueueCreate(kCFAllocatorDefault, 14, &q);
			if (e || !q) {
				WARN("FigLocalQueueCreate: %d", (int) e);
				continue;
			}
			k.queue = q;
			post(s, kNLocalQueue, @{(__bridge NSString*) kPSection : k.sinkID, (__bridge NSString*) kPLocalQueue : (__bridge id) q});
		} else if (k.type == kSinkPreview && pCAImageQueueCreate) {
			int w = s.stream.width, h = s.stream.height;
			CFTypeRef q = pCAImageQueueCreate((uint32_t) w, (uint32_t) h, 4);
			if (!q) {
				WARN("CAImageQueueCreate failed");
				continue;
			}
			k.queue = q;
			k.shown = NO;
			// a mirrored preview (the front camera's, by default) from frames that are not, or the other way round: the
			// image queue flips them: its flag 1 mirrors a landscape frame the layer turns upright left to right (2 would
			// turn it upside down), 2 a frame that comes upright
			BOOL mirror = msg_b(k.connection, "mirroringEnabled") != s.stream.mirrored;
			k.flip = mirror ? (s.stream.rotation % 180 ? 2 : 1) : 0;
			post(s, kNImageQueue, @{
				(__bridge NSString*) kPSection : k.sinkID,
				(__bridge NSString*) kPImageQueue : (__bridge id) q,
				// the frames are turned as the video data output's connection asks (the stream's); the layer turns them
				// the rest of the way to its own connection's angle
				(__bridge NSString*) kPRotation : @((float) s.stream.rotation),
				(__bridge NSString*) kPIQWidth : @((float) w),
				(__bridge NSString*) kPIQHeight : @((float) h),
			});
			post(s, kNDidStartPreviewing, @{(__bridge NSString*) kPSection : k.sinkID});
		}
	}
}

static void sinks_stop(X86SimCamSession* s)
{
	for (X86SimCamSink* k in s.sinks)
		if (k.type == kSinkPreview && k.queue)
			post(s, kNDidStopPreviewing, @{(__bridge NSString*) kPSection : k.sinkID});
}

// (re)build the sinks and the stream from the configuration; on the work queue
static void session_apply(X86SimCamSession* s)
{
	X86SimCamSource* src = nil;
	NSArray* conns = our_connections(s.config, &src);
	s.source = src;
	NSMutableArray* sinks = [NSMutableArray array];
	for (id c in conns) {
		if ([c respondsToSelector:sel_registerName("enabled")] && !msg_b(c, "enabled"))
			continue;
		X86SimCamSink* k = [X86SimCamSink new];
		k.sinkID = sink_id(c);
		k.type = sink_type(c);
		k.connection = c;
		if (k.sinkID)
			[sinks addObject:k];
		LOG("sink type %d: %dx%d %08x rotation %d%s", k.type, msg_i(c, "outputWidth"), msg_i(c, "outputHeight"), msg_i(c, "outputFormat"),
			msg_i(c, "rotationDegrees"), msg_b(c, "mirroringEnabled") ? " mirrored" : "");
		if (g_log > 1)
			LOG("%s", [c description].UTF8String);
	}
	int w, h, rot;
	BOOL mirror;
	OSType fmt;
	stream_shape(conns, &w, &h, &fmt, &rot, &mirror);
	X86SimCamStream* old = s.stream;
	if (old && (old.width != w || old.height != h || old.format != fmt || old.position != src.position || old.rotation != rot ||
				   old.mirrored != mirror || !s.running)) {
		[old stop];
		s.stream = nil;
	}
	s.sinks = sinks;
	if (!s.running)
		return;
	if (!s.stream) {
		X86SimCamStream* st = [X86SimCamStream new];
		st.width = w, st.height = h, st.format = fmt, st.fps = 30, st.position = src.position, st.rotation = rot, st.mirrored = mirror;
		st.session = s;
		s.stream = st;
		[st start];
	}
	sinks_start(s);
}

static void enqueue_sample(CFTypeRef q, CMSampleBufferRef sb)
{
	LocalQueueMessage m = {3, sb, {0, 0}};
	pFigLocalQueueEnqueue(q, &m, NULL);
}

static CMSampleBufferRef make_sample(CVPixelBufferRef pb, CMTime pts)
{
	CMVideoFormatDescriptionRef fd = NULL;
	if (CMVideoFormatDescriptionCreateForImageBuffer(NULL, pb, &fd))
		return NULL;
	CMSampleTimingInfo t = {.duration = CMTimeMake(1, 30), .presentationTimeStamp = pts, .decodeTimeStamp = kCMTimeInvalid};
	CMSampleBufferRef sb = NULL;
	CMSampleBufferCreateReadyWithImageBuffer(NULL, pb, fd, &t, &sb);
	CFRelease(fd);
	return sb;
}

// A turn of the sensor's image as a connection asks for it: clockwise by "rot" degrees, then mirrored left to right;
// as a 2x2 matrix on (x right, y down)
typedef struct {
	int a, b, c, d;
} Mat;
static Mat mat_mul(Mat p, Mat q) { return (Mat){p.a * q.a + p.b * q.c, p.a * q.b + p.b * q.d, p.c * q.a + p.d * q.c, p.c * q.b + p.d * q.d}; }
static Mat turn(int rot, BOOL mirror)
{
	Mat r = {1, 0, 0, 1};
	for (int k = ((rot % 360) + 360) % 360 / 90; k > 0; k--)
		r = mat_mul((Mat){0, -1, 1, 0}, r);
	return mirror ? mat_mul((Mat){-1, 0, 0, 1}, r) : r;
}
static Mat mat_inv(Mat m) { return (Mat){m.a, m.c, m.b, m.d}; } // orthogonal

static NSData* qr_raw(NSString* text, int version)
{
	// the QR data codewords for one byte-mode segment (mode 0100, an 8-bit count up to version 9, else 16 bits, the
	// bytes, terminator): what MRCDescriptorDecodePayload decodes AVMetadataMachineReadableCodeObject.stringValue from
	NSData* b = [text dataUsingEncoding:NSUTF8StringEncoding];
	NSMutableData* out = [NSMutableData data];
	uint32_t acc = 0;
	int nbits = 0;
	uint32_t vals[4] = {4, (uint32_t) b.length, 0, 0};
	int lens[4] = {4, version <= 9 ? 8 : 16, 0, 0};
	for (int part = 0; part < 4; part++) {
		NSUInteger count = part == 2 ? b.length : 1;
		for (NSUInteger i = 0; i < count; i++) {
			uint32_t v = part == 2 ? ((const uint8_t*) b.bytes)[i] : vals[part];
			int n = part == 2 ? 8 : (part == 3 ? 4 : lens[part]);
			for (int bit = n - 1; bit >= 0; bit--) {
				acc = acc << 1 | ((v >> bit) & 1);
				if (++nbits == 8) {
					uint8_t c = (uint8_t) acc;
					[out appendBytes:&c length:1];
					acc = 0, nbits = 0;
				}
			}
		}
	}
	if (nbits) {
		uint8_t c = (uint8_t) (acc << (8 - nbits));
		[out appendBytes:&c length:1];
	}
	return out;
}

// A point of the stream's frame (normalized) in the sensor's own frame, where AVMetadataObject bounds are
static CGPoint to_sensor(double x, double y, int rot, BOOL mirror)
{
	Mat m = mat_inv(turn(rot, mirror));
	double cx = x - 0.5, cy = y - 0.5;
	return CGPointMake(m.a * cx + m.b * cy + 0.5, m.c * cx + m.d * cy + 0.5);
}

static NSArray* barcode_objects(NSDictionary* meta, size_t w, size_t h, CMTime pts, int rot, BOOL mirror)
{
	NSMutableArray* out = [NSMutableArray array];
	NSDictionary* ts = CFBridgingRelease(CMTimeCopyAsDictionary(pts, NULL));
	for (NSDictionary* c in meta[@"codes"]) {
		NSArray* pts4 = c[@"corners"];
		if (pts4.count != 4 || ![c[@"text"] isKindOfClass:[NSString class]])
			continue;
		double minx = 1, miny = 1, maxx = 0, maxy = 0;
		NSMutableArray* corners = [NSMutableArray array];
		for (NSArray* p in pts4) {
			CGPoint q = to_sensor([p[0] doubleValue] / (double) w, [p[1] doubleValue] / (double) h, rot, mirror);
			minx = MIN(minx, q.x), miny = MIN(miny, q.y), maxx = MAX(maxx, q.x), maxy = MAX(maxy, q.y);
			[corners addObject:CFBridgingRelease(CGPointCreateDictionaryRepresentation(q))];
		}
		int version = [c[@"version"] intValue] ?: 1;
		NSDictionary* decode = @{
			(__bridge NSString*) kBType : (__bridge NSString*) kBarcodeTypeQR,
			(__bridge NSString*) kBRaw : qr_raw(c[@"text"], version),
			(__bridge NSString*) kBQRVersion : @(version),
			(__bridge NSString*) kBQRECC : @([c[@"ecc"] intValue]),
			(__bridge NSString*) kBQRMask : @([c[@"mask"] intValue]),
		};
		[out addObject:@{
			(__bridge NSString*) kBTimestamp : ts,
			(__bridge NSString*) kBRect : CFBridgingRelease(CGRectCreateDictionaryRepresentation(CGRectMake(minx, miny, maxx - minx, maxy - miny))),
			(__bridge NSString*) kBCorners : corners,
			(__bridge NSString*) kBDecode : decode,
			@"X86SimText" : c[@"text"],
		}];
	}
	return out;
}

// a frame from the stream thread: to every sink
static void session_deliver(X86SimCamSession* s, CVPixelBufferRef pb, NSDictionary* meta, CMTime pts)
{
	@synchronized(s) {
		if (s.latest)
			CVPixelBufferRelease(s.latest);
		s.latest = CVPixelBufferRetain(pb);
		s.latestPTS = pts;
	}
	if (!s.running || s.dead)
		return;
	CMSampleBufferRef sb = NULL;
	for (X86SimCamSink* k in s.sinks) {
		if (!k.queue)
			continue;
		if (k.type == kSinkVideoData) {
			if (!sb)
				sb = make_sample(pb, pts);
			if (sb)
				enqueue_sample(k.queue, sb);
		} else if (k.type == kSinkMetadata && meta) {
			NSArray* codes = barcode_objects(meta, CVPixelBufferGetWidth(pb), CVPixelBufferGetHeight(pb), pts, s.stream.rotation, s.stream.mirrored);
			if (!codes.count && !k.hadCodes)
				continue;
			k.hadCodes = codes.count != 0;
			if (!sb)
				sb = make_sample(pb, pts);
			CMSampleBufferRef m = NULL;
			if (sb && !CMSampleBufferCreateCopy(NULL, sb, &m) && m) {
				CMSetAttachment(m, kBCount, (__bridge CFTypeRef) @(codes.count), kCMAttachmentMode_ShouldNotPropagate);
				CMSetAttachment(m, kBArray, (__bridge CFTypeRef) codes, kCMAttachmentMode_ShouldNotPropagate);
				enqueue_sample(k.queue, m);
				CFRelease(m);
				LOG("metadata: %lu code(s)%s%s", (unsigned long) codes.count, codes.count ? " " : "",
					codes.count ? [codes[0][@"X86SimText"] UTF8String] : "");
			}
		} else if (k.type == kSinkPreview) {
			IOSurfaceRef surf = CVPixelBufferGetIOSurface(pb);
			if (!surf)
				continue;
			pCAImageQueueCollect(k.queue);
			Boolean in = k.flip && pCAImageQueueInsertImageWithRotation
				? pCAImageQueueInsertImageWithRotation(k.queue, 2, IOSurfaceGetID(surf), 0, k.flip, NULL, NULL, CACurrentMediaTime())
				: pCAImageQueueInsertImage(k.queue, 2, IOSurfaceGetID(surf), 0, NULL, NULL, CACurrentMediaTime());
			if (in && !k.shown) {
				k.shown = YES;
				post(s, kNFirstPreviewFrame, @{(__bridge NSString*) kPSection : k.sinkID});
			}
		}
	}
	if (sb)
		CFRelease(sb);
}

// ---- photos (AVCapturePhotoOutput's iris still image sink)

// The orientation tag of a photo whose pixels are the stream's frame (turned rs / ms) and which the photo settings want
// turned rp / mp: the photo shows upright as an iPhone's does, its pixels as they came (the tag turns them)
static int exif_orientation(int rs, BOOL ms, int rp, BOOL mp)
{
	static const Mat exif[9] = {{0}, {1, 0, 0, 1}, {-1, 0, 0, 1}, {-1, 0, 0, -1}, {1, 0, 0, -1}, {0, 1, 1, 0}, {0, -1, 1, 0}, {0, -1, -1, 0}, {0, 1, -1, 0}};
	Mat t = mat_mul(turn(rp, mp), mat_inv(turn(rs, ms)));
	for (int n = 1; n <= 8; n++)
		if (!memcmp(&exif[n], &t, sizeof t))
			return n;
	return 1;
}

static CGImageRef image_of(CVPixelBufferRef pb, int w, int h)
{
	CGImageRef img = NULL;
	if (VTCreateCGImageFromCVPixelBuffer(pb, NULL, &img) || !img)
		return NULL;
	if (w <= 0 || h <= 0 || ((size_t) w == CGImageGetWidth(img) && (size_t) h == CGImageGetHeight(img)))
		return img;
	// another size (the photo's dimensions): fill it, cropping the middle
	CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
	CGContextRef ctx = CGBitmapContextCreate(NULL, (size_t) w, (size_t) h, 8, 0, cs, kCGImageAlphaNoneSkipFirst | kCGBitmapByteOrder32Little);
	CGColorSpaceRelease(cs);
	if (!ctx)
		return img;
	double sx = (double) w / CGImageGetWidth(img), sy = (double) h / CGImageGetHeight(img), sc = MAX(sx, sy);
	double dw = CGImageGetWidth(img) * sc, dh = CGImageGetHeight(img) * sc;
	CGContextSetInterpolationQuality(ctx, kCGInterpolationHigh);
	CGContextDrawImage(ctx, CGRectMake((w - dw) / 2, (h - dh) / 2, dw, dh), img);
	CGImageRelease(img);
	img = CGBitmapContextCreateImage(ctx);
	CGContextRelease(ctx);
	return img;
}

static IOSurfaceRef blob_surface(NSData* d)
{
	IOSurfaceRef s = IOSurfaceCreate((__bridge CFDictionaryRef) @{
		(__bridge NSString*) kIOSurfaceWidth : @(d.length),
		(__bridge NSString*) kIOSurfaceHeight : @1,
		(__bridge NSString*) kIOSurfaceBytesPerElement : @1,
		(__bridge NSString*) kIOSurfaceBytesPerRow : @(d.length),
		(__bridge NSString*) kIOSurfaceAllocSize : @(d.length),
	});
	if (!s)
		return NULL;
	IOSurfaceLock(s, 0, NULL);
	memcpy(IOSurfaceGetBaseAddress(s), d.bytes, d.length);
	IOSurfaceUnlock(s, 0, NULL);
	return s;
}

static CVPixelBufferRef convert(CVPixelBufferRef src, OSType fmt, int w, int h)
{
	CVPixelBufferRef dst = NULL;
	if (CVPixelBufferCreate(NULL, (size_t) w, (size_t) h, fmt, (__bridge CFDictionaryRef) @{(__bridge NSString*) kCVPixelBufferIOSurfacePropertiesKey : @{}}, &dst))
		return NULL;
	VTPixelTransferSessionRef t = NULL;
	if (VTPixelTransferSessionCreate(NULL, &t) || VTPixelTransferSessionTransferImage(t, src, dst)) {
		CVPixelBufferRelease(dst);
		dst = NULL;
	}
	if (t) {
		VTPixelTransferSessionInvalidate(t);
		CFRelease(t);
	}
	return dst;
}

static void photo_capture(X86SimCamSession* s, NSString* sinkID, id settings)
{
	long long sid = msg_ll(settings, "settingsID");
	NSDictionary* ids = @{(__bridge NSString*) kPSection : sinkID, (__bridge NSString*) kPSettings : @(sid)};
	CVPixelBufferRef pb = NULL;
	CMTime pts = kCMTimeInvalid;
	for (int i = 0; i < 300 && !pb; i++) {
		@synchronized(s) {
			if (s.latest)
				pb = CVPixelBufferRetain(s.latest), pts = s.latestPTS;
		}
		if (!pb)
			usleep(10000);
	}
	int w = msg_i(settings, "outputWidth"), h = msg_i(settings, "outputHeight");
	OSType codec = (OSType) msg_i(settings, "outputFormat");
	int fileType = msg_i(settings, "outputFileType");
	int rotation = msg_i(settings, "outputRotationDegrees");
	BOOL mirrored = msg_b(settings, "outputMirroring");
	if (pb && (w <= 0 || h <= 0))
		w = (int) CVPixelBufferGetWidth(pb), h = (int) CVPixelBufferGetHeight(pb);
	LOG("photo %lld: %dx%d codec %08x file type %08x rotation %d%s", sid, w, h, codec, fileType, rotation, mirrored ? " mirrored" : "");
	NSMutableDictionary* begin = [ids mutableCopy];
	begin[(__bridge NSString*) kPStillW] = @(w);
	begin[(__bridge NSString*) kPStillH] = @(h);
	begin[(__bridge NSString*) kPManifest] = @[@0];
	if (!pb)
		begin[(__bridge NSString*) kPError] = @(-11800);
	post(s, kNWillBegin, begin);
	if (!pb) {
		post(s, kNReady, ids);
		return;
	}
	post(s, kNWillCapture, ids);
	post(s, kNDidCapture, ids);
	int orient = exif_orientation(s.stream.rotation, s.stream.mirrored, rotation, mirrored);
	// the photo's pixels are the stream's frame: turned a quarter from the sensor's (a portrait video data output), the
	// photo's size (the sensor's way round, as AVCaptureResolvedPhotoSettings has it) turns with them
	int pw = w, ph = h;
	if (s.stream.rotation % 180)
		pw = h, ph = w;
	NSDictionary* exif = @{
		(__bridge NSString*) kCGImagePropertyExifDictionary : @{
			(__bridge NSString*) kCGImagePropertyExifLensMake : @"Apple",
			(__bridge NSString*) kCGImagePropertyExifLensModel : s.source.position == 2 ? @"x86Sim virtual front camera" : @"x86Sim virtual back camera",
			(__bridge NSString*) kCGImagePropertyExifPixelXDimension : @(pw),
			(__bridge NSString*) kCGImagePropertyExifPixelYDimension : @(ph),
		},
		(__bridge NSString*) kCGImagePropertyTIFFDictionary : @{
			(__bridge NSString*) kCGImagePropertyTIFFMake : @"Apple",
			(__bridge NSString*) kCGImagePropertyTIFFModel : @"x86Sim",
			(__bridge NSString*) kCGImagePropertyTIFFOrientation : @(orient),
		},
		(__bridge NSString*) kCGImagePropertyOrientation : @(orient),
	};
	NSMutableDictionary* done = [ids mutableCopy];
	done[(__bridge NSString*) kPCodec] = @(codec);
	done[(__bridge NSString*) kPFileType] = @(fileType);
	done[(__bridge NSString*) kPMetadata] = exif;
	done[(__bridge NSString*) kPPTS] = CFBridgingRelease(CMTimeCopyAsDictionary(pts, NULL));
	IOSurfaceRef surface = NULL;
	size_t size = 0;
	if (codec == 'jpeg' || codec == 'hvc1' || codec == 'heic') {
		CGImageRef img = image_of(pb, pw, ph);
		NSMutableData* d = [NSMutableData data];
		CFStringRef type = codec == 'jpeg' ? CFSTR("public.jpeg") : CFSTR("public.heic");
		CGImageDestinationRef dst = img ? CGImageDestinationCreateWithData((__bridge CFMutableDataRef) d, type, 1, NULL) : NULL;
		if (dst) {
			NSMutableDictionary* p = [exif mutableCopy];
			p[(__bridge NSString*) kCGImageDestinationLossyCompressionQuality] = @0.9;
			CGImageDestinationAddImage(dst, img, (__bridge CFDictionaryRef) p);
			if (!CGImageDestinationFinalize(dst))
				d.length = 0;
			CFRelease(dst);
		}
		if (img)
			CGImageRelease(img);
		if (d.length) {
			surface = blob_surface(d);
			size = d.length;
		}
		LOG("photo %lld: %lu bytes of %s", sid, (unsigned long) d.length, codec == 'jpeg' ? "JPEG" : "HEIF");
	} else if (codec) {
		// uncompressed (the settings' pixel format): the buffer in that format and size
		CVPixelBufferRef out = convert(pb, codec, pw, ph);
		if (out) {
			surface = CVPixelBufferGetIOSurface(out);
			if (surface) {
				CFRetain(surface);
				size = IOSurfaceGetAllocSize(surface);
			}
			CVPixelBufferRelease(out);
		}
	}
	CVPixelBufferRelease(pb);
	if (surface) {
		done[(__bridge NSString*) kPSurface] = (__bridge id) surface;
		done[(__bridge NSString*) kPSurfaceSize] = @(size);
		done[(__bridge NSString*) kPError] = @0;
		CFRelease(surface);
	} else {
		done[(__bridge NSString*) kPError] = @(-11800);
	}
	post(s, kNStillComplete, done);
	// the request ends (didFinishCaptureForResolvedSettings) once the photo is delivered and the output may take the
	// next one: AVCapturePhotoOutput -_handleReadyForResponsiveRequestWithPayload:forRequest:
	post(s, kNReady, ids);
}

// ---- the session vtable entries (Apple's simulator session class, patched): ours when the configuration names one of
// our sources, else Apple's

static X86SimCamSession* session_new(CFTypeRef ref)
{
	X86SimCamSession* s = [X86SimCamSession new];
	s.ref = ref;
	// the session's own notification queue (its derived storage: an invalidated flag, then the queue), so our
	// notifications keep order with any Apple's code posts
	void** st = pCMBaseObjectGetDerivedStorage(ref);
	dispatch_queue_t q = st ? (__bridge dispatch_queue_t) st[1] : nil;
	s.notifyQueue = q ?: dispatch_queue_create("com.x86sim.camera.notify", DISPATCH_QUEUE_SERIAL);
	s.workQueue = dispatch_queue_create("com.x86sim.camera.session", DISPATCH_QUEUE_SERIAL);
	s.photoQueue = dispatch_queue_create("com.x86sim.camera.photo", DISPATCH_QUEUE_SERIAL);
	@synchronized(g_lock) { CFDictionarySetValue(g_sessions, ref, (__bridge void*) s); }
	return s;
}

static void session_drop(CFTypeRef ref)
{
	X86SimCamSession* s = session_for(ref);
	if (!s)
		return;
	s.dead = YES;
	s.running = NO;
	[s.stream stop];
	s.stream.session = nil;
	@synchronized(g_lock) { CFDictionaryRemoveValue(g_sessions, ref); }
}

static OSStatus ses_setConfiguration(CFTypeRef ref, id config)
{
	X86SimCamSession* s = session_for(ref);
	if (!our_connections(config, NULL)) {
		if (s) {
			dispatch_sync(s.workQueue, ^{
				[s.stream stop];
				s.stream = nil;
			});
			session_drop(ref);
		}
		return g_origSession.setConfiguration(ref, config);
	}
	if (!s)
		s = session_new(ref);
	long long cid = msg_ll(config, "configurationID");
	LOG("configuration %lld", cid);
	dispatch_sync(s.workQueue, ^{
		s.config = config;
		post(s, kNConfigCommitted, @{(__bridge NSString*) kPConfigID : @(cid), (__bridge NSString*) kPError : @0});
		if (s.running) {
			session_apply(s);
			post(s, kNConfigLive, @{(__bridge NSString*) kPConfigID : @(cid)});
		}
	});
	return 0;
}

static OSStatus ses_startRunning(CFTypeRef ref)
{
	X86SimCamSession* s = session_for(ref);
	if (!s)
		return g_origSession.startRunning(ref);
	LOG("start");
	dispatch_sync(s.workQueue, ^{
		s.running = YES;
		post(s, kNDidStart, @{(__bridge NSString*) kPError : @0, (__bridge NSString*) kPHostTime : @((long long) (CACurrentMediaTime() * 1e6))});
		post(s, kNConfigLive, @{(__bridge NSString*) kPConfigID : @(msg_ll(s.config, "configurationID"))});
		session_apply(s);
	});
	return 0;
}

static OSStatus ses_stopRunning(CFTypeRef ref)
{
	X86SimCamSession* s = session_for(ref);
	if (!s)
		return g_origSession.stopRunning(ref);
	LOG("stop");
	dispatch_sync(s.workQueue, ^{
		s.running = NO;
		[s.stream stop];
		s.stream = nil;
		sinks_stop(s);
		post(s, kNDidStop, @{(__bridge NSString*) kPError : @0});
	});
	return 0;
}

static OSStatus ses_irisCapture(CFTypeRef ref, CFStringRef sinkID, id settings)
{
	X86SimCamSession* s = session_for(ref);
	if (!s)
		return g_origSession.irisStillImageSinkCaptureImage(ref, sinkID, settings);
	NSString* sink = (__bridge NSString*) sinkID;
	dispatch_async(s.photoQueue, ^{
		@autoreleasepool {
			photo_capture(s, sink, settings);
		}
	});
	return 0;
}

static OSStatus ses_irisPrepare(CFTypeRef ref, CFStringRef sinkID, id prepared)
{
	X86SimCamSession* s = session_for(ref);
	if (!s)
		return g_origSession.irisStillImageSinkPrepareToCapture(ref, sinkID, prepared);
	post(s, kNPrepared, @{(__bridge NSString*) kPSection : (__bridge NSString*) sinkID, (__bridge NSString*) kPSettings : @(msg_ll(prepared, "settingsID")), (__bridge NSString*) kPError : @0});
	return 0;
}

static OSStatus ses_setSectionProperty(CFTypeRef ref, CFStringRef section, CFStringRef key, CFTypeRef value)
{
	if (!session_for(ref))
		return g_origSession.setSectionProperty(ref, section, key, value);
	LOG("section %s set %s", [(__bridge NSString*) section UTF8String], [(__bridge NSString*) key UTF8String]);
	return 0;
}

static OSStatus ses_copySectionProperty(CFTypeRef ref, CFStringRef section, CFStringRef key, CFAllocatorRef a, void* out)
{
	if (!session_for(ref))
		return g_origSession.copySectionProperty(ref, section, key, a, out);
	*(CFTypeRef*) out = NULL;
	return kErrValueNotAvailable;
}

static OSStatus ses_setProperty(CFTypeRef ref, CFStringRef key, CFTypeRef value)
{
	if (!session_for(ref))
		return g_origSessionBase.setProperty(ref, key, value);
	LOG("session set %s", [(__bridge NSString*) key UTF8String]);
	return 0;
}

static OSStatus ses_copyProperty(CFTypeRef ref, CFStringRef key, CFAllocatorRef a, void* out)
{
	if (!session_for(ref))
		return g_origSessionBase.copyProperty(ref, key, a, out);
	*(CFTypeRef*) out = NULL;
	return kErrValueNotAvailable;
}

static OSStatus ses_invalidate(CFTypeRef ref)
{
	session_drop(ref);
	return g_origSessionBase.invalidate ? g_origSessionBase.invalidate(ref) : 0;
}

static void ses_finalize(CFTypeRef ref)
{
	session_drop(ref);
	if (g_origSessionBase.finalize)
		g_origSessionBase.finalize(ref);
}

// one pointer in a read-only page of the dyld shared cache (CMCapture's __DATA_CONST)
static int patch(void* slot, void* value)
{
	vm_address_t page = (vm_address_t) slot & ~((vm_address_t) vm_page_size - 1);
	if (vm_protect(mach_task_self(), page, vm_page_size, FALSE, VM_PROT_READ | VM_PROT_WRITE | VM_PROT_COPY) != KERN_SUCCESS &&
		vm_protect(mach_task_self(), page, vm_page_size, FALSE, VM_PROT_READ | VM_PROT_WRITE) != KERN_SUCCESS &&
		mprotect((void*) page, vm_page_size, PROT_READ | PROT_WRITE) != 0)
		return -1;
	*(void**) slot = value;
	return 0;
}

static int patch_session_class(void)
{
	char token[32] = {0};
	CFTypeRef tmp = NULL;
	OSStatus e = pFigCaptureSessionCreate(kCFAllocatorDefault, token, NULL, &tmp);
	if (e || !tmp) {
		WARN("FigCaptureSessionCreate: %d", (int) e);
		return 0;
	}
	const VTable* vt = pCMBaseObjectGetVTable(tmp);
	BaseClass* base = (BaseClass*) vt->base;
	SessionClass* cls = (SessionClass*) vt->derived;
	if (!base || !cls || base->version < 2 || cls->version != 1 || !cls->setConfiguration || !cls->startRunning) {
		WARN("unexpected FigCaptureSession class (base v%lu, class v%lu): no virtual camera", base ? (unsigned long) base->version : 0UL, cls ? (unsigned long) cls->version : 0UL);
		CFRelease(tmp);
		return 0;
	}
	g_origSessionBase = *base;
	g_origSession = *cls;
	int bad = 0;
	bad |= patch(&base->invalidate, (void*) ses_invalidate);
	bad |= patch(&base->finalize, (void*) ses_finalize);
	bad |= patch(&base->copyProperty, (void*) ses_copyProperty);
	bad |= patch(&base->setProperty, (void*) ses_setProperty);
	bad |= patch(&cls->setSectionProperty, (void*) ses_setSectionProperty);
	bad |= patch(&cls->copySectionProperty, (void*) ses_copySectionProperty);
	bad |= patch(&cls->setConfiguration, (void*) ses_setConfiguration);
	bad |= patch(&cls->startRunning, (void*) ses_startRunning);
	bad |= patch(&cls->stopRunning, (void*) ses_stopRunning);
	bad |= patch(&cls->irisStillImageSinkCaptureImage, (void*) ses_irisCapture);
	bad |= patch(&cls->irisStillImageSinkPrepareToCapture, (void*) ses_irisPrepare);
	CFRelease(tmp);
	if (bad) {
		WARN("could not patch the FigCaptureSession class: %s", strerror(errno));
		return 0;
	}
	return 1;
}

// ---- AVFCapture's simulator build has no writer for compressed photos: -[AVCapturePhoto fileDataRepresentation]
// returns nil for a JPEG (only uncompressed and Sushi RAW photos have a path there). The photo's JPEG is ours, so
// its bytes are the file: the photo surface (AVCapturePhotoInternal +32) and its size (+40).

static NSData* photo_bytes(id photo)
{
	Ivar iv = class_getInstanceVariable(object_getClass(photo), "_internal");
	if (!iv)
		iv = class_getInstanceVariable(objc_getClass("AVCapturePhoto"), "_internal");
	char* internal = iv ? (__bridge void*) object_getIvar(photo, iv) : NULL;
	if (!internal)
		return nil;
	IOSurfaceRef surf = *(IOSurfaceRef*) (internal + 32);
	size_t size = *(size_t*) (internal + 40);
	if (!surf || !size || size > IOSurfaceGetAllocSize(surf))
		return nil;
	IOSurfaceLock(surf, kIOSurfaceLockReadOnly, NULL);
	const uint8_t* b = IOSurfaceGetBaseAddress(surf);
	// a JPEG (FF D8) or an HEIF (....ftyp) of ours, nothing else
	NSData* d = (b && size > 12 && ((b[0] == 0xFF && b[1] == 0xD8) || !memcmp(b + 4, "ftyp", 4))) ? [NSData dataWithBytes:b length:size] : nil;
	IOSurfaceUnlock(surf, kIOSurfaceLockReadOnly, NULL);
	return d;
}

static id (*orig_fileData)(id, SEL);
static id hook_fileData(id self, SEL sel)
{
	id d = orig_fileData(self, sel);
	return d ?: photo_bytes(self);
}

static id (*orig_fileDataCustom)(id, SEL, id);
static id hook_fileDataCustom(id self, SEL sel, id customizer)
{
	id d = orig_fileDataCustom(self, sel, customizer);
	return d ?: photo_bytes(self);
}

static CGImageRef (*orig_cgImage)(id, SEL);
static CGImageRef hook_cgImage(id self, SEL sel)
{
	CGImageRef r = orig_cgImage(self, sel);
	if (r)
		return r;
	NSData* d = photo_bytes(self);
	CGImageSourceRef src = d ? CGImageSourceCreateWithData((__bridge CFDataRef) d, NULL) : NULL;
	if (!src)
		return NULL;
	CGImageRef img = CGImageSourceCreateImageAtIndex(src, 0, NULL);
	CFRelease(src);
	return img ? (CGImageRef) CFAutorelease(img) : NULL;
}

// The machine-readable code object: its string is our reader's text (key X86SimText in the Fig dictionary), set
// decoded on the object (AVMetadataMachineReadableCodeObjectInternal), which stringValue returns as is
static id (*orig_mrc)(id, SEL, id, id);
static id hook_mrc(id cls, SEL sel, id dict, id input)
{
	id o = orig_mrc(cls, sel, dict, input);
	NSString* text = [dict isKindOfClass:[NSDictionary class]] ? dict[@"X86SimText"] : nil;
	Ivar iv = o && text ? class_getInstanceVariable(object_getClass(o), "_internal") : NULL;
	id internal = iv ? object_getIvar(o, iv) : nil;
	if (internal && [internal respondsToSelector:sel_registerName("setStringValue:")]) {
		((void (*)(id, SEL, id)) objc_msgSend)(internal, sel_registerName("setStringValue:"), text);
		if ([internal respondsToSelector:sel_registerName("setDecoded:")])
			((void (*)(id, SEL, BOOL)) objc_msgSend)(internal, sel_registerName("setDecoded:"), YES);
	}
	return o;
}

static IMP swizzle(Class c, const char* name, IMP imp, BOOL meta)
{
	Method m = meta ? class_getClassMethod(c, sel_registerName(name)) : class_getInstanceMethod(c, sel_registerName(name));
	if (!m) {
		WARN("no %c[%s %s]", meta ? '+' : '-', c ? class_getName(c) : "?", name);
		return NULL;
	}
	return method_setImplementation(m, imp);
}

__attribute__((constructor)) static void simcam_init(void)
{
	const char* l = getenv("X86SIM_CAMERA_LOG");
	g_log = l && *l ? atoi(l) ?: 1 : 0;
	g_socket = getenv("X86SIM_CAMERA_SOCKET");
	if (!g_socket || !*g_socket || !strcmp(g_socket, "none"))
		return;
	if (!resolve())
		return;
	g_lock = [NSObject new];
	g_sessions = CFDictionaryCreateMutable(NULL, 0, NULL, &kCFTypeDictionaryValueCallBacks);
	Class mgr = objc_getClass("FigCaptureSourceManager");
	if (!mgr || !patch_session_class())
		return;
	orig_copySources = (CopySourcesFn) swizzle(mgr, "copySourcesWithType:", (IMP) hook_copySources, NO);
	Class photo = objc_getClass("AVCapturePhoto");
	if (photo) {
		orig_fileData = (id (*)(id, SEL)) swizzle(photo, "fileDataRepresentation", (IMP) hook_fileData, NO);
		orig_fileDataCustom = (id (*)(id, SEL, id)) swizzle(photo, "fileDataRepresentationWithCustomizer:", (IMP) hook_fileDataCustom, NO);
		if (class_getInstanceMethod(photo, sel_registerName("CGImageRepresentation")))
			orig_cgImage = (CGImageRef (*)(id, SEL)) swizzle(photo, "CGImageRepresentation", (IMP) hook_cgImage, NO);
	}
	Class mrc = objc_getClass("AVMetadataMachineReadableCodeObject");
	if (mrc)
		orig_mrc = (id (*)(id, SEL, id, id)) swizzle(mrc, "machineReadableCodeObjectWithFigEmbeddedCaptureDeviceMachineReadableCodeDictionary:input:", (IMP) hook_mrc, YES);
	LOG("ready (frames from %s)", g_socket);
}
