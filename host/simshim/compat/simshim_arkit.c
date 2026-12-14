// x86Sim: ARKit world tracking for third-party apps, with the device feature "arkit" (off by default), the camera
// turned by the device's motion (docs/protocols/ARKIT.md).
//
// The iOS simulator's ARKit is a stub (iOS 27.2 runtime, ARKit 781.40.6 in the dyld_sim_shared_cache):
// +[ARConfiguration isSupported] returns NO for every configuration, +supportedVideoFormats is empty, and -[ARSession
// runWithConfiguration:options:] only calls session:didFailWithError: with ARErrorCodeUnsupportedConfiguration (100).
// There is no tracking engine behind it (no ARKitCore, no camera pipeline, no VIO). ARFrame and ARCamera are plain
// objects whose getters read their ivars, so frames can be made here.
//
// mksimdevice sets X86SIM_ARKIT=1 when the device feature "arkit" is on (iOS only). Then, in third-party apps and their
// extensions (executables under .../Containers/Bundle/Application/, as simnet and simmotion), once ARKit is loaded (at
// launch, or after the dlopen that brought it: shim_metal_dlopen in simshim.c calls shim_arkit_load):
//   - ARWorldTrackingConfiguration, AROrientationTrackingConfiguration and ARPositionalTrackingConfiguration report
//     isSupported, with one video format (1920x1440 at 30 fps, back wide camera), also as a new configuration's
//     videoFormat; face, body, image, object and geo tracking stay unsupported (a run still fails with 100);
//   - running a session with one of them starts frames at the format's rate on the delegate queue
//     (session:didUpdateFrame:, currentFrame): ARCamera tracking .limited(.initializing) for the first half second,
//     then .normal (session:cameraDidChangeTrackingState:). Its transform is the device's attitude from CoreMotion
//     (CMMotionManager device motion, xArbitraryZVertical), turned into ARKit's world frame (y up against gravity, the
//     camera looking out of the back of the phone along -z), at the origin: there is no camera image to track position
//     from. CMMotionManager is libsimmotion's with the device feature "motion" (x86sim motion drives it); without it
//     there is no device motion and the phone lies face up, the camera looking down. capturedImage is a grey 420f
//     buffer of the format's size; intrinsics and projection are a 1920x1440 camera's;
//   - pause stops the frames; running again restarts them.
// Without the feature nothing changes: as in Apple's simulator, nothing is supported and a run fails with 100.
#include <CoreFoundation/CoreFoundation.h>
#include <dispatch/dispatch.h>
#include <dlfcn.h>
#include <mach-o/dyld.h>
#include <mach/mach_time.h>
#include <math.h>
#include <objc/message.h>
#include <objc/runtime.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>

extern id objc_retain(id);
extern void objc_release(id);
extern id objc_loadWeakRetained(id* location);
extern id objc_storeWeak(id* location, id obj);
extern void objc_destroyWeak(id* location);
extern void* objc_autoreleasePoolPush(void);
extern void objc_autoreleasePoolPop(void*);
extern void objc_setProperty(id self, SEL _cmd, ptrdiff_t offset, id newValue, BOOL atomic, signed char shouldCopy);

#define AR_W 1920
#define AR_H 1440
#define AR_FPS 30
// frames handed to delegate queues and not yet delivered: a slow queue (a busy main thread) gets the latest frames,
// not a growing backlog, as ARKit drops frames an app doesn't take in time
#define AR_INFLIGHT 2

static IMP ar_run_o, ar_pause_o, ar_vf_o;
static dispatch_queue_t ar_q;
static char k_run;
static int ar_inflight;

// one run of a session: its timer's state, freed when the timer is cancelled (pause, a new run, the session gone)
typedef struct {
	id session;   // weak
	double t0;    // the run's start: tracking initializes for half a second
} ar_run_t;

#define SEL_(s) sel_registerName(s)
static id msg0(id o, const char* s) { return ((id (*)(id, SEL)) objc_msgSend)(o, SEL_(s)); }
static BOOL responds(id o, const char* s) { return ((BOOL (*)(id, SEL, SEL)) objc_msgSend)(o, SEL_("respondsToSelector:"), SEL_(s)); }
static Ivar ivar_of(id o, const char* name) { return o ? class_getInstanceVariable(object_getClass(o), name) : NULL; }
static void* ivar(id o, const char* name)
{
	Ivar iv = ivar_of(o, name);
	return iv ? (char*) (void*) o + ivar_getOffset(iv) : NULL;
}
// an object ivar set as an atomic property setter would (the getter may run on another thread)
static void set_ivar(id o, const char* name, id v)
{
	Ivar iv = ivar_of(o, name);
	if (iv)
		objc_setProperty(o, NULL, ivar_getOffset(iv), v, YES, 0);
}
static double now(void)
{
	static mach_timebase_info_data_t tb;
	if (!tb.denom)
		mach_timebase_info(&tb);
	return (double) mach_absolute_time() * tb.numer / tb.denom / 1e9;
}

// MARK: configurations

static BOOL ar_yes(id self, SEL s) { (void) self; (void) s; return YES; }

static void ar_format_make(void* out)
{
	id f = msg0((id) objc_getClass("ARVideoFormat"), "new");
	struct { double w, h; }* res = ivar(f, "_imageResolution");
	if (res)
		res->w = AR_W, res->h = AR_H;
	long long* fps = ivar(f, "_framesPerSecond");
	if (fps)
		*fps = AR_FPS;
	long long* pos = ivar(f, "_captureDevicePosition");
	if (pos)
		*pos = 1;   // AVCaptureDevicePositionBack
	set_ivar(f, "_captureDeviceType", (id) CFSTR("AVCaptureDeviceTypeBuiltInWideAngleCamera"));
	*(id*) out = f;
}
static id ar_format(void)
{
	static dispatch_once_t once;
	static id f;
	dispatch_once_f(&once, &f, ar_format_make);
	return f;
}
static id ar_formats(id self, SEL s)
{
	(void) self;
	(void) s;
	return ((id (*)(id, SEL, id)) objc_msgSend)((id) objc_getClass("NSArray"), SEL_("arrayWithObject:"), ar_format());
}
static id ar_videoformat(id self, SEL s)
{
	id v = ((id (*)(id, SEL)) ar_vf_o)(self, s);
	return v ? v : ar_format();
}
static bool ar_supported(id config)
{
	static const char* const names[] = { "ARWorldTrackingConfiguration", "AROrientationTrackingConfiguration", "ARPositionalTrackingConfiguration" };
	for (size_t i = 0; i < sizeof names / sizeof *names; i++) {
		Class c = objc_getClass(names[i]);
		if (c && config && ((BOOL (*)(id, SEL, Class)) objc_msgSend)(config, SEL_("isKindOfClass:"), c))
			return true;
	}
	return false;
}

// MARK: frames

typedef struct { double x, y, z, w; } quat;
typedef float m4[4][4];   // [column][row], as simd_float4x4

// The camera transform for a device attitude q (CMAttitude.quaternion: device frame -> reference frame, z up):
// world (ARKit, y up) <- reference: (x, z, -y); device <- camera (ARKit's camera axes are the sensor's in landscape
// right: x = device -y, y = device x, z = device z, out of the screen); so the back camera looks along camera -z.
static void ar_transform(quat q, m4 out)
{
	double x = q.x, y = q.y, z = q.z, w = q.w;
	double r[3][3] = {   // [row][col]
		{ 1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w) },
		{ 2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w) },
		{ 2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y) },
	};
	static const double W[3][3] = { { 1, 0, 0 }, { 0, 0, 1 }, { 0, -1, 0 } };
	static const double D[3][3] = { { 0, 1, 0 }, { -1, 0, 0 }, { 0, 0, 1 } };
	double wr[3][3] = { { 0 } }, m[3][3] = { { 0 } };
	for (int i = 0; i < 3; i++)
		for (int j = 0; j < 3; j++)
			for (int k = 0; k < 3; k++)
				wr[i][j] += W[i][k] * r[k][j];
	for (int i = 0; i < 3; i++)
		for (int j = 0; j < 3; j++)
			for (int k = 0; k < 3; k++)
				m[i][j] += wr[i][k] * D[k][j];
	memset(out, 0, sizeof(m4));
	for (int c = 0; c < 3; c++)
		for (int rw = 0; rw < 3; rw++)
			out[c][rw] = (float) m[rw][c];
	out[3][3] = 1;
}

// the app's CMMotionManager class, one manager for every session, pulling device motion
static void ar_motion_make(void* out)
{
	Class c = objc_getClass("CMMotionManager");
	if (!c)
		return;
	id mm = msg0((id) c, "new");
	((void (*)(id, SEL, double)) objc_msgSend)(mm, SEL_("setDeviceMotionUpdateInterval:"), 1.0 / AR_FPS);
	((void (*)(id, SEL, unsigned long)) objc_msgSend)(mm, SEL_("startDeviceMotionUpdatesUsingReferenceFrame:"), 1 /* xArbitraryZVertical */);
	*(id*) out = mm;
}
static id ar_motion(void)
{
	static dispatch_once_t once;
	static id mm;
	dispatch_once_f(&once, &mm, ar_motion_make);
	return mm;
}

static quat ar_attitude(void)
{
	quat q = { 0, 0, 0, 1 };
	id mm = ar_motion();
	id dm = mm ? msg0(mm, "deviceMotion") : nil;
	id att = dm ? msg0(dm, "attitude") : nil;
	if (att)
		q = ((quat (*)(id, SEL)) objc_msgSend)(att, SEL_("quaternion"));
	return q;
}

// the captured image, one for every frame (ARFrame doesn't release its _capturedImage); made on ar_q
static void* ar_image(void)
{
	static void* pixels;
	if (pixels)
		return pixels;
	// CoreVideo by name: libsimshim doesn't link it (it is loaded in any app with ARKit)
	int (*create)(CFAllocatorRef, size_t, size_t, uint32_t, CFDictionaryRef, void**) = dlsym(RTLD_DEFAULT, "CVPixelBufferCreate");
	int (*lock)(void*, uint64_t) = dlsym(RTLD_DEFAULT, "CVPixelBufferLockBaseAddress");
	int (*unlock)(void*, uint64_t) = dlsym(RTLD_DEFAULT, "CVPixelBufferUnlockBaseAddress");
	void* (*base)(void*, size_t) = dlsym(RTLD_DEFAULT, "CVPixelBufferGetBaseAddressOfPlane");
	size_t (*stride)(void*, size_t) = dlsym(RTLD_DEFAULT, "CVPixelBufferGetBytesPerRowOfPlane");
	if (!create || !lock || !unlock || !base || !stride)
		return NULL;
	const void* keys[] = { CFSTR("IOSurfaceProperties") };
	CFDictionaryRef empty = CFDictionaryCreate(NULL, NULL, NULL, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
	const void* vals[] = { empty };
	CFDictionaryRef attrs = CFDictionaryCreate(NULL, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
	void* pb = NULL;
	if (create(NULL, AR_W, AR_H, 0x34323066 /* '420f' */, attrs, &pb) != 0)
		create(NULL, AR_W, AR_H, 0x34323066, NULL, &pb);
	CFRelease(attrs);
	CFRelease(empty);
	if (pb && lock(pb, 0) == 0) {
		memset(base(pb, 0), 128, stride(pb, 0) * AR_H);       // mid grey
		memset(base(pb, 1), 128, stride(pb, 1) * AR_H / 2);   // no chroma
		unlock(pb, 0);
	}
	return pixels = pb;
}

static id ar_camera(m4 t, long state, long reason)
{
	id cam = msg0((id) objc_getClass("ARCamera"), "new");
	float* tr = ivar(cam, "_transform");
	if (tr)
		memcpy(tr, t, sizeof(m4));
	long long* st = ivar(cam, "_trackingState");
	if (st)
		*st = state;
	long long* rs = ivar(cam, "_trackingStateReason");
	if (rs)
		*rs = reason;
	struct { double w, h; }* res = ivar(cam, "_imageResolution");
	if (res)
		res->w = AR_W, res->h = AR_H;
	// a 1920x1440 wide camera: fx = fy = 1440, the principal point in the middle
	const float fx = 1440, fy = 1440, cx = AR_W / 2.0f, cy = AR_H / 2.0f;
	float* in = ivar(cam, "_intrinsics");   // simd_float3x3: 3 columns of 4 floats
	if (in) {
		float k[12] = { fx, 0, 0, 0, 0, fy, 0, 0, cx, cy, 1, 0 };
		memcpy(in, k, sizeof k);
	}
	float* pm = ivar(cam, "_projectionMatrix");
	if (pm) {
		const float n = 0.001f, f = 1000;
		float p[16] = { 2 * fx / AR_W, 0, 0, 0, 0, 2 * fy / AR_H, 0, 0, 1 - 2 * cx / AR_W, 2 * cy / AR_H - 1, -(f + n) / (f - n), -1, 0, 0, -2 * f * n / (f - n), 0 };
		memcpy(pm, p, sizeof p);
	}
	float* eu = ivar(cam, "_eulerAngles");   // (pitch, yaw, roll) of the camera
	if (eu) {
		eu[0] = asinf(fmaxf(-1, fminf(1, -t[2][1])));
		eu[1] = atan2f(t[2][0], t[2][2]);
		eu[2] = atan2f(t[0][1], t[1][1]);
	}
	return cam;   // +1
}

static void ar_tick(ar_run_t* run, id session)
{
	void* pool = objc_autoreleasePoolPush();
	double ts = now();
	long state = ts - run->t0 < 0.5 ? 1 : 2, reason = state == 1 ? 1 : 0;   // limited (initializing), then normal
	id prevFrame = msg0(session, "currentFrame");
	id prevCam = prevFrame ? msg0(prevFrame, "camera") : nil;
	bool changed = !prevCam || ((long (*)(id, SEL)) objc_msgSend)(prevCam, SEL_("trackingState")) != state;
	m4 t;
	ar_transform(ar_attitude(), t);
	id cam = ar_camera(t, state, reason);
	id frame = msg0((id) objc_getClass("ARFrame"), "new");
	double* tsp = ivar(frame, "_timestamp");
	if (tsp)
		*tsp = ts;
	void** img = ivar(frame, "_capturedImage");
	if (img)
		*img = ar_image();
	set_ivar(frame, "_camera", cam);
	set_ivar(frame, "_anchors", msg0((id) objc_getClass("NSArray"), "array"));
	long long* wm = ivar(frame, "_worldMappingStatus");
	if (wm)
		*wm = state == 2 ? 2 : 0;   // extending once tracking is normal
	set_ivar(session, "_currentFrame", frame);
	id* dp = ivar(session, "_delegate");
	id delegate = dp ? objc_loadWeakRetained(dp) : nil;
	dispatch_queue_t* dqp = ivar(session, "_delegateQueue");
	dispatch_queue_t dq = dqp && *dqp ? *dqp : dispatch_get_main_queue();
	// a tracking change is always delivered; frames only while the queue keeps up
	if (delegate && (changed || __atomic_load_n(&ar_inflight, __ATOMIC_RELAXED) < AR_INFLIGHT)) {
		__atomic_add_fetch(&ar_inflight, 1, __ATOMIC_RELAXED);
		objc_retain(session);
		objc_retain(frame);
		objc_retain(cam);
		dispatch_async(dq, ^{
			void* p2 = objc_autoreleasePoolPush();
			if (changed && responds(delegate, "session:cameraDidChangeTrackingState:"))
				((void (*)(id, SEL, id, id)) objc_msgSend)(delegate, SEL_("session:cameraDidChangeTrackingState:"), session, cam);
			if (responds(delegate, "session:didUpdateFrame:"))
				((void (*)(id, SEL, id, id)) objc_msgSend)(delegate, SEL_("session:didUpdateFrame:"), session, frame);
			objc_autoreleasePoolPop(p2);
			objc_release(delegate);
			objc_release(session);
			objc_release(frame);
			objc_release(cam);
			__atomic_sub_fetch(&ar_inflight, 1, __ATOMIC_RELAXED);
		});
	} else if (delegate) {
		objc_release(delegate);
	}
	objc_release(frame);
	objc_release(cam);
	objc_autoreleasePoolPop(pool);
}

static bool ar_stop(id session)
{
	id timer = objc_getAssociatedObject(session, &k_run);
	if (!timer)
		return false;
	dispatch_source_cancel((dispatch_source_t) timer);
	objc_setAssociatedObject(session, &k_run, nil, OBJC_ASSOCIATION_RETAIN);
	return true;
}

static void ar_run_f(id self, SEL sel, id config, unsigned long options)
{
	if (!ar_supported(config)) {   // face, body, image, geo, ...: no, as before (a run of ours stops)
		ar_stop(self);
		((void (*)(id, SEL, id, unsigned long)) ar_run_o)(self, sel, config, options);
		return;
	}
	ar_stop(self);
	// the session keeps its own copy, as ARKit's (an app may change its configuration object afterwards)
	id mine = msg0(config, "copy");
	set_ivar(self, "_configuration", mine ? mine : config);
	if (mine)
		objc_release(mine);
	unsigned long long* st = ivar(self, "_state");
	if (st)
		*st = 1;   // running
	if (options & 1)   // ARSessionRunOptionResetTracking: tracking starts over
		set_ivar(self, "_currentFrame", nil);
	ar_motion();
	ar_run_t* run = calloc(1, sizeof *run);
	objc_storeWeak(&run->session, self);
	run->t0 = now();
	dispatch_source_t timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, ar_q);
	dispatch_source_set_timer(timer, DISPATCH_TIME_NOW, NSEC_PER_SEC / AR_FPS, NSEC_PER_SEC / AR_FPS / 10);
	// the timer is the session's associated object and holds it weakly; a session freed while running stops it
	dispatch_source_set_event_handler(timer, ^{
		id s = objc_loadWeakRetained(&run->session);
		if (!s) {
			dispatch_source_cancel(timer);
			return;
		}
		ar_tick(run, s);
		objc_release(s);
	});
	dispatch_source_set_cancel_handler(timer, ^{
		objc_destroyWeak(&run->session);
		free(run);
	});
	objc_setAssociatedObject(self, &k_run, (id) timer, OBJC_ASSOCIATION_RETAIN);
	dispatch_resume(timer);
	dispatch_release(timer);
}

static void ar_pause_f(id self, SEL sel)
{
	if (!ar_stop(self)) {
		((void (*)(id, SEL)) ar_pause_o)(self, sel);
		return;
	}
	unsigned long long* st = ivar(self, "_state");
	if (st)
		*st = 2;   // paused
}

static IMP ar_swap(Class c, const char* sel, IMP imp)
{
	Method m = c ? class_getInstanceMethod(c, SEL_(sel)) : NULL;
	return m ? method_setImplementation(m, imp) : NULL;
}

static void ar_install(void)
{
	Class session = objc_getClass("ARSession");
	ar_q = dispatch_queue_create("x86sim.arkit", DISPATCH_QUEUE_SERIAL);
	const char* const supported[] = { "ARWorldTrackingConfiguration", "AROrientationTrackingConfiguration", "ARPositionalTrackingConfiguration" };
	for (size_t i = 0; i < sizeof supported / sizeof *supported; i++) {
		Class c = objc_getClass(supported[i]);
		if (!c)
			continue;
		Class meta = object_getClass((id) c);
		// the subclasses inherit +[ARConfiguration isSupported] (NO): their own answer YES
		if (!class_addMethod(meta, SEL_("isSupported"), (IMP) ar_yes, "B@:"))
			method_setImplementation(class_getClassMethod(c, SEL_("isSupported")), (IMP) ar_yes);
		if (!class_addMethod(meta, SEL_("supportedVideoFormats"), (IMP) ar_formats, "@@:"))
			method_setImplementation(class_getClassMethod(c, SEL_("supportedVideoFormats")), (IMP) ar_formats);
	}
	ar_vf_o = ar_swap(objc_getClass("ARConfiguration"), "videoFormat", (IMP) ar_videoformat);
	ar_pause_o = ar_swap(session, "pause", (IMP) ar_pause_f);
	ar_run_o = ar_swap(session, "runWithConfiguration:options:", (IMP) ar_run_f);
}

static int ar_wanted = -1, ar_loaded;

// at launch, and after every dlopen (shim_metal_dlopen): once ARKit is there, in a third-party app of a device whose
// "arkit" feature is on
__attribute__((visibility("hidden"))) void shim_arkit_load(void)
{
	if (ar_wanted < 0) {
		const char* on = getenv("X86SIM_ARKIT");
		char exe[1024];
		uint32_t exelen = sizeof exe;
		ar_wanted = on && !strcmp(on, "1") && _NSGetExecutablePath(exe, &exelen) == 0 && strstr(exe, "/Containers/Bundle/Application/");
	}
	if (!ar_wanted || __atomic_load_n(&ar_loaded, __ATOMIC_ACQUIRE) || !objc_lookUpClass("ARSession") ||
	    __atomic_exchange_n(&ar_loaded, 1, __ATOMIC_ACQ_REL))
		return;
	ar_install();
}

__attribute__((constructor)) static void shim_arkit_init(void)
{
	shim_arkit_load();
}
