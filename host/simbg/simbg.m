// x86Sim: background work for apps, which Apple's simulator never does (x86sim bgtask, x86sim push; core bgtask.rs;
// docs/protocols/BGTASK.md):
//   - BGTaskScheduler tasks run on demand. In the iOS 27.2 runtime BackgroundTasks links no DuetActivityScheduler and
//     never reaches dasd: -[BGTaskScheduler _unsafe_submitTaskRequest:legacySubmission:completionHandler:] fails every
//     registered request with BGTaskSchedulerErrorDomain 1 ("BGTaskScheduler is not available on this platform."), and
//     -getPendingTaskRequestsWithCompletionHandler: answers nothing, so Xcode's LLDB command
//     (_simulateLaunchForTaskWithIdentifier:, which looks the request up there) only logs "No task request with
//     identifier ... has been scheduled" (past that check it would abort: its -[BGTaskScheduler _runTask:registration:]
//     asks the task for _activity, which the simulator's BGTask lacks). Here submissions are kept as dasd keeps them
//     (per app, across launches: <dir>/pending.json; at most one app refresh and ten processing requests, as on a
//     device), BGTask answers _activity with nil (a simulated task's), and a request from the host runs Apple's own
//     _simulateLaunchForTaskWithIdentifier: / _simulateExpirationForTaskWithIdentifier:.
//   - content-available pushes reach application:didReceiveRemoteNotification:fetchCompletionHandler:. The runtime's
//     usernotificationsd only logs "Content-available push notifications are only supported on-device"
//     (-[UNCRemoteNotificationServer _scheduleContentAvailablePushActivityForMessage:bundleIdentifier:]).
// libsimshim dlopens this into third-party apps with UIKit (X86SIM_BG_DYLIB, set by mksimdevice with X86SIM_BG_DIR when
// the device feature "bgtask" is on). The host writes <X86SIM_BG_DIR>/<bundle id>/request and posts the darwin
// notification com.x86sim.bg.<bundle id> (the runtime's notifyutil -p, run in the device); the answer is
// result.<nonce>. A task or push in the background holds a UIKit background task (RunningBoard's assertion) until it
// completes, as dasd's launch assertion holds a device's app.
#import <Foundation/Foundation.h>
#import <objc/message.h>
#import <objc/runtime.h>
#include <dlfcn.h>
#include <mach-o/dyld.h>
#include <notify.h>
#include <os/lock.h>
#include <unistd.h>

// what is used of BackgroundTasks and UIKit (looked up at run time: this library links neither)
@protocol X86BGScheduler <NSObject>
+ (id)sharedScheduler;
+ (BOOL)_isRunningInExtension;
- (NSMapTable*)_runningTasksMap;
- (NSMutableDictionary*)_registrations;
- (id)_unsafe_registrationForIdentifier:(NSString*)identifier;
- (void)_simulateLaunchForTaskWithIdentifier:(NSString*)identifier;
- (void)_simulateExpirationForTaskWithIdentifier:(NSString*)identifier;
@end
@protocol X86BGRequest <NSObject, NSCopying>
+ (Class)_correspondingTaskClass;
- (instancetype)initWithIdentifier:(NSString*)identifier;
- (id)copy;
@property (readonly, copy) NSString* identifier;
@property (copy) NSDate* earliestBeginDate;
@property BOOL requiresNetworkConnectivity;
@property BOOL requiresExternalPower;
@end
@protocol X86BGTask <NSObject>
@property (readonly, copy) NSString* identifier;
@property (copy) void (^expirationHandler)(void);
- (BOOL)_completed;
@end
@protocol X86App <NSObject>
+ (id)sharedApplication;
- (id)delegate;
- (NSInteger)applicationState;
- (NSUInteger)beginBackgroundTaskWithName:(NSString*)name expirationHandler:(void (^)(void))handler;
- (void)endBackgroundTask:(NSUInteger)identifier;
- (double)backgroundTimeRemaining;
@end

static NSString* g_dir;
static os_unfair_lock g_lock = OS_UNFAIR_LOCK_INIT;
static NSMutableArray* g_pending; // BGTaskRequest copies, as dasd holds them
static bool g_launched;
static NSDictionary* g_waiting; // a request that came before the app finished launching
static NSString* g_last_nonce;  // the request last handled (a notification can come twice)

// events.jsonl is kept under this size: past it, the file goes to events.old.jsonl and a new one starts
#define EVENTS_MAX (1 << 20)

static void event(NSDictionary* e)
{
	NSMutableDictionary* m = [e mutableCopy];
	m[@"t"] = @(NSDate.date.timeIntervalSince1970);
	m[@"pid"] = @(getpid());
	NSData* d = [NSJSONSerialization isValidJSONObject:m] ? [NSJSONSerialization dataWithJSONObject:m options:0 error:NULL] : nil;
	if (!d)
		return;
	NSString* p = [g_dir stringByAppendingPathComponent:@"events.jsonl"];
	NSFileManager* fm = NSFileManager.defaultManager;
	if ([[fm attributesOfItemAtPath:p error:NULL] fileSize] > EVENTS_MAX) {
		NSString* old = [g_dir stringByAppendingPathComponent:@"events.old.jsonl"];
		[fm removeItemAtPath:old error:NULL];
		[fm moveItemAtPath:p toPath:old error:NULL];
	}
	NSFileHandle* h = [NSFileHandle fileHandleForWritingAtPath:p];
	if (!h) {
		[NSData.data writeToFile:p atomically:NO];
		h = [NSFileHandle fileHandleForWritingAtPath:p];
	}
	[h seekToEndOfFile];
	[h writeData:d];
	[h writeData:[NSData dataWithBytes:"\n" length:1]];
	[h closeFile];
}

// one JSON file, replaced whole
static void put(NSString* name, id obj)
{
	NSData* d = [NSJSONSerialization dataWithJSONObject:obj options:0 error:NULL];
	[d writeToFile:[g_dir stringByAppendingPathComponent:name] atomically:YES];
}

// ---- pending requests

static Class cls(const char* n)
{
	return objc_getClass(n);
}

// objc_getClass without ARC: a Class ARC holds is retained, and retaining a class that has not run its +initialize
// sends it a message, which runs it (see own_method)
extern void* raw_class(const char* name) __asm__("_objc_getClass");

static id<X86BGScheduler> scheduler(void)
{
	return [(Class<X86BGScheduler>) cls("BGTaskScheduler") sharedScheduler];
}

static id<X86App> application(void)
{
	return [(Class<X86App>) cls("UIApplication") sharedApplication];
}

static NSDictionary* req_json(id<X86BGRequest> r)
{
	NSMutableDictionary* d = [@{ @"class": NSStringFromClass([r class]), @"identifier": [r identifier] } mutableCopy];
	NSDate* e = [r earliestBeginDate];
	if (e)
		d[@"earliestBeginDate"] = @(e.timeIntervalSince1970);
	if ([r isKindOfClass:cls("BGProcessingTaskRequest")]) {
		d[@"requiresNetworkConnectivity"] = @([r requiresNetworkConnectivity]);
		d[@"requiresExternalPower"] = @([r requiresExternalPower]);
	}
	return d;
}

static void pending_load(void)
{
	if (g_pending)
		return;
	g_pending = [NSMutableArray array];
	NSData* d = [NSData dataWithContentsOfFile:[g_dir stringByAppendingPathComponent:@"pending.json"]];
	NSArray* a = d ? [NSJSONSerialization JSONObjectWithData:d options:0 error:NULL] : nil;
	// (a file of the app's own data container: anything of the wrong type is skipped)
	for (NSDictionary* j in [a isKindOfClass:NSArray.class] ? a : @[]) {
		Class c = [j isKindOfClass:NSDictionary.class] && [j[@"class"] isKindOfClass:NSString.class] ? NSClassFromString(j[@"class"]) : Nil;
		if (![c isSubclassOfClass:cls("BGTaskRequest")] || ![j[@"identifier"] isKindOfClass:NSString.class])
			continue;
		id<X86BGRequest> r = [(id<X86BGRequest>)[c alloc] initWithIdentifier:j[@"identifier"]];
		if ([j[@"earliestBeginDate"] isKindOfClass:NSNumber.class])
			[r setEarliestBeginDate:[NSDate dateWithTimeIntervalSince1970:[j[@"earliestBeginDate"] doubleValue]]];
		if ([r isKindOfClass:cls("BGProcessingTaskRequest")]) {
			[r setRequiresNetworkConnectivity:[j[@"requiresNetworkConnectivity"] isKindOfClass:NSNumber.class] && [j[@"requiresNetworkConnectivity"] boolValue]];
			[r setRequiresExternalPower:[j[@"requiresExternalPower"] isKindOfClass:NSNumber.class] && [j[@"requiresExternalPower"] boolValue]];
		}
		if (r)
			[g_pending addObject:r];
	}
}

static void pending_save(void)
{
	NSMutableArray* a = [NSMutableArray array];
	for (id<X86BGRequest> r in g_pending)
		[a addObject:req_json(r)];
	put(@"pending.json", a);
}

static void pending_remove(NSString* ident)
{
	for (NSUInteger i = g_pending.count; i-- > 0;)
		if (!ident || [[(id<X86BGRequest>) g_pending[i] identifier] isEqual:ident])
			[g_pending removeObjectAtIndex:i];
}

static NSError* bg_error(NSInteger code, NSString* text)
{
	return [NSError errorWithDomain:@"BGTaskSchedulerErrorDomain" code:code userInfo:text ? @{ NSLocalizedDescriptionKey: text } : nil];
}

typedef void (*SubmitIMP)(id, SEL, id<X86BGRequest>, BOOL, void (^)(NSError*));
static SubmitIMP g_submit;

// -[BGTaskScheduler _unsafe_submitTaskRequest:legacySubmission:completionHandler:] (called with the scheduler's lock
// held): a request for a registered identifier is kept as dasd keeps it on a device; anything else (no task class, an
// extension, no registration, a continued-processing request, which a device starts at once in the foreground) goes
// to Apple's code as before
static void submit(id<X86BGScheduler> self, SEL _cmd, id<X86BGRequest> req, BOOL legacy, void (^done)(NSError*))
{
	NSString* ident = req.identifier;
	Class<X86BGRequest> rc = (Class<X86BGRequest>) [req class];
	bool ours = [rc respondsToSelector:@selector(_correspondingTaskClass)] && [rc _correspondingTaskClass] &&
		![(Class<X86BGScheduler>) [self class] _isRunningInExtension] && [self _unsafe_registrationForIdentifier:ident] &&
		([req isKindOfClass:cls("BGAppRefreshTaskRequest")] || [req isKindOfClass:cls("BGProcessingTaskRequest")]);
	if (!ours) {
		g_submit(self, _cmd, req, legacy, done);
		return;
	}
	NSError* err = nil;
	os_unfair_lock_lock(&g_lock);
	pending_load();
	pending_remove(ident);
	bool refresh = [req isKindOfClass:cls("BGAppRefreshTaskRequest")];
	NSUInteger same = 0;
	for (id<X86BGRequest> r in g_pending)
		same += [r isKindOfClass:cls("BGAppRefreshTaskRequest")] == refresh;
	// BGTaskSchedulerErrorCodeTooManyPendingTaskRequests: one app refresh and ten processing requests at a time
	if (same >= (refresh ? 1 : 10))
		err = bg_error(2, nil);
	else {
		[g_pending addObject:[req copy]];
		pending_save();
	}
	os_unfair_lock_unlock(&g_lock);
	event(err ? @{ @"event": @"submit-refused", @"identifier": ident, @"error": err.description }
		  : @{ @"event": @"submitted", @"identifier": ident, @"request": req_json(req) });
	done(err);
}

static void pending_get(id self, SEL _cmd, void (^handler)(NSArray*))
{
	os_unfair_lock_lock(&g_lock);
	pending_load();
	NSMutableArray* a = [NSMutableArray array];
	for (id<X86BGRequest> r in g_pending)
		[a addObject:[r copy]];
	os_unfair_lock_unlock(&g_lock);
	dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
		handler(a);
	});
}

typedef void (*CancelIMP)(id, SEL, NSString*);
static CancelIMP g_cancel;
static void cancel(id self, SEL _cmd, NSString* ident)
{
	os_unfair_lock_lock(&g_lock);
	pending_load();
	pending_remove(ident);
	pending_save();
	os_unfair_lock_unlock(&g_lock);
	g_cancel(self, _cmd, ident);
}

typedef void (*CancelAllIMP)(id, SEL);
static CancelAllIMP g_cancelAll;
static void cancel_all(id self, SEL _cmd)
{
	os_unfair_lock_lock(&g_lock);
	pending_load();
	pending_remove(nil);
	pending_save();
	os_unfair_lock_unlock(&g_lock);
	g_cancelAll(self, _cmd);
}

// -[BGTask _activity]: the task's dasd activity, nil for a simulated one. The simulator's BGTask has no such method
// (nothing there is backed by dasd), yet -[BGTaskScheduler _runTask:registration:] and
// _simulateExpirationForTaskWithIdentifier: ask every task for it: unrecognized selector, the app aborted
static id no_activity(id self, SEL _cmd)
{
	return nil;
}

// -[BGTask _setTaskCompletedWithSuccess:actionsIfNotAlreadyCompleted:], where every completion ends (BGAppRefreshTask
// overrides setTaskCompletedWithSuccess:): the first one, for x86sim bgtask BUNDLEID
typedef void (*DoneIMP)(id, SEL, BOOL, id);
static DoneIMP g_done;
static void task_done(id<X86BGTask> self, SEL _cmd, BOOL success, id actions)
{
	if (![self _completed])
		event(@{ @"event": @"completed", @"identifier": self.identifier ?: @"", @"success": @(success) });
	g_done(self, _cmd, success, actions);
}

// A class's own method, found without running its +initialize: class_getInstanceMethod would, and
// +[BGTaskScheduler initialize] asks RunningBoard for the current process (a dispatch_async_and_wait to RBS's queue).
// Here, inside dyld's initializers and add-image callbacks with its loader lock held, that queue was waiting for the
// same lock (os_log looks the caller's image up) and the app hung before its first frame.
static Method own_method(void* c, SEL sel)
{
	unsigned n = 0;
	Method* ms = c ? class_copyMethodList((__bridge Class) c, &n) : NULL, found = NULL;
	for (unsigned i = 0; i < n && !found; i++)
		if (method_getName(ms[i]) == sel)
			found = ms[i];
	free(ms);
	return found;
}

static void hook_scheduler(void)
{
	static bool done;
	void* s = raw_class("BGTaskScheduler"), *t = raw_class("BGTask");
	if (done || !s || !t)
		return;
	Method m1 = own_method(s, @selector(_unsafe_submitTaskRequest:legacySubmission:completionHandler:));
	Method m2 = own_method(s, @selector(getPendingTaskRequestsWithCompletionHandler:));
	Method m3 = own_method(s, @selector(cancelTaskRequestWithIdentifier:));
	Method m4 = own_method(s, @selector(cancelAllTaskRequests));
	Method m5 = own_method(t, @selector(_setTaskCompletedWithSuccess:actionsIfNotAlreadyCompleted:));
	if (!m1 || !m2 || !m3 || !m4 || !m5 || !own_method(s, @selector(_simulateLaunchForTaskWithIdentifier:))) {
		fprintf(stderr, "simbg: BGTaskScheduler is not as this build knows it: background tasks stay as Apple's simulator has them\n");
		done = true;
		return;
	}
	if (__atomic_exchange_n(&done, true, __ATOMIC_ACQ_REL))
		return;
	g_submit = (SubmitIMP) method_setImplementation(m1, (IMP) submit);
	method_setImplementation(m2, (IMP) pending_get);
	g_cancel = (CancelIMP) method_setImplementation(m3, (IMP) cancel);
	g_cancelAll = (CancelAllIMP) method_setImplementation(m4, (IMP) cancel_all);
	g_done = (DoneIMP) method_setImplementation(m5, (IMP) task_done);
	class_addMethod((__bridge Class) t, @selector(_activity), (IMP) no_activity, "@@:");
}

static NSDictionary* running_tasks(void)
{
	return [[scheduler() _runningTasksMap] dictionaryRepresentation] ?: @{};
}

// ---- background time: a UIKit background task while a task or a push handler runs with the app in the background

static NSUInteger g_bgtask; // UIBackgroundTaskIdentifier; 0 = UIBackgroundTaskInvalid
static void bg_end(void)
{
	if (g_bgtask) {
		[application() endBackgroundTask:g_bgtask];
		g_bgtask = 0;
	}
}

static void bg_begin(void)
{
	id<X86App> app = application();
	if (!app || g_bgtask)
		return;
	g_bgtask = [app beginBackgroundTaskWithName:@"x86sim background work" expirationHandler:^{
		// out of background time (UIKit's ~30 s): the running tasks expire, as dasd expires a device's task whose time
		// is up, and get a moment to complete before the app is suspended
		NSDictionary* running = running_tasks();
		event(@{ @"event": @"background-time-expired", @"running": running.allKeys });
		for (NSString* i in running)
			if ([(id<X86BGTask>) running[i] expirationHandler])
				[scheduler() _simulateExpirationForTaskWithIdentifier:i];
		dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
			bg_end();
		});
	}];
}

// ---- requests from the host

static void answer(NSDictionary* q, NSDictionary* r)
{
	NSMutableDictionary* m = [r mutableCopy];
	m[@"nonce"] = q[@"nonce"] ?: @"";
	m[@"pid"] = @(getpid());
	m[@"state"] = @([application() applicationState]);
	put([NSString stringWithFormat:@"result.%@", q[@"nonce"]], m);
}

static NSString* pending_ids(void)
{
	NSMutableArray* ids = [NSMutableArray array];
	os_unfair_lock_lock(&g_lock);
	pending_load();
	for (id<X86BGRequest> r in g_pending)
		[ids addObject:r.identifier];
	os_unfair_lock_unlock(&g_lock);
	return ids.count ? [ids componentsJoinedByString:@", "] : @"none";
}

// as Xcode's e -l objc -- (void)[[BGTaskScheduler sharedScheduler] _simulateLaunchForTaskWithIdentifier:@"ID"]: Apple's
// method takes the pending request, makes the task and runs the registered launch handler on its queue. Its checks are
// made here first, so the host hears what it would only log.
static void run_launch(NSDictionary* q, NSString* ident)
{
	id<X86BGScheduler> s = scheduler();
	bool pending = false;
	os_unfair_lock_lock(&g_lock);
	pending_load();
	for (id<X86BGRequest> r in g_pending)
		pending |= [r.identifier isEqual:ident];
	os_unfair_lock_unlock(&g_lock);
	NSDictionary* regs = [[s _registrations] copy];
	if (!regs[ident]) {
		answer(q, @{ @"ok": @NO, @"error": [NSString stringWithFormat:@"no launch handler registered for %@ (registered: %@)", ident,
						     regs.count ? [regs.allKeys componentsJoinedByString:@", "] : @"none"] });
		return;
	}
	if (!pending) {
		answer(q, @{ @"ok": @NO, @"error": [NSString stringWithFormat:@"no task request with identifier %@ has been scheduled (pending: %@)",
						     ident, pending_ids()] });
		return;
	}
	if (running_tasks()[ident]) {
		answer(q, @{ @"ok": @NO, @"error": [NSString stringWithFormat:@"the task %@ is already running", ident] });
		return;
	}
	bg_begin();
	__block id obs = nil;
	__block bool answered = false;
	void (^finish)(NSDictionary*) = ^(NSDictionary* r) {
		if (answered)
			return;
		answered = true;
		[NSNotificationCenter.defaultCenter removeObserver:obs];
		answer(q, r);
	};
	obs = [NSNotificationCenter.defaultCenter addObserverForName:@"_BGTaskSchedulerRunningTasksDidChangeNotification" object:nil
							      queue:NSOperationQueue.mainQueue usingBlock:^(NSNotification* n) {
		id task = running_tasks()[ident];
		if (task) {
			event(@{ @"event": @"run", @"identifier": ident, @"class": NSStringFromClass([task class]), @"backgroundTask": @(g_bgtask),
				@"backgroundTimeRemaining": @(MIN([application() backgroundTimeRemaining], 1e9)) });
			finish(@{ @"ok": @YES, @"identifier": ident, @"class": NSStringFromClass([task class]) });
		}
	}];
	dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
		finish(@{ @"ok": @NO, @"error": [NSString stringWithFormat:@"%@ did not start within 5 s", ident] });
	});
	[s _simulateLaunchForTaskWithIdentifier:ident];
}

// as Xcode's _simulateExpirationForTaskWithIdentifier:: the running task's expiration handler, on a global queue
static void run_expire(NSDictionary* q, NSString* ident)
{
	id<X86BGTask> task = running_tasks()[ident];
	if (!task) {
		NSArray* r = running_tasks().allKeys;
		answer(q, @{ @"ok": @NO, @"error": [NSString stringWithFormat:@"no task %@ is running (running: %@)", ident,
						     r.count ? [r componentsJoinedByString:@", "] : @"none"] });
		return;
	}
	if (!task.expirationHandler) {
		answer(q, @{ @"ok": @NO, @"error": [NSString stringWithFormat:@"the task %@ has no expiration handler", ident] });
		return;
	}
	event(@{ @"event": @"expire", @"identifier": ident });
	[scheduler() _simulateExpirationForTaskWithIdentifier:ident];
	answer(q, @{ @"ok": @YES, @"identifier": ident });
}

static NSString* fetch_name(NSUInteger r)
{
	return r == 0 ? @"newData" : r == 1 ? @"noData" : r == 2 ? @"failed" : [NSString stringWithFormat:@"%lu", (unsigned long) r];
}

// a content-available push, as UIKit hands one to the app delegate on a device
static void run_push(NSDictionary* q, NSDictionary* payload)
{
	id<X86App> app = application();
	id d = [app delegate];
	SEL fetch = @selector(application:didReceiveRemoteNotification:fetchCompletionHandler:);
	if (![d respondsToSelector:fetch]) {
		answer(q, @{ @"ok": @NO, @"error": @"the app delegate has no application:didReceiveRemoteNotification:fetchCompletionHandler:" });
		return;
	}
	bg_begin();
	event(@{ @"event": @"push", @"payload": payload });
	answer(q, @{ @"ok": @YES });
	__block bool called = false;
	// a heap block, as UIKit's: the app may keep it past this call
	void (^completion)(NSUInteger) = [^(NSUInteger result) {
		if (called)
			return;
		called = true;
		event(@{ @"event": @"push-completed", @"result": fetch_name(result) });
		if (running_tasks().count == 0)
			bg_end();
	} copy];
	((void (*)(id, SEL, id, id, void (^)(NSUInteger))) objc_msgSend)(d, fetch, app, payload, completion);
}

static void handle(NSDictionary* q)
{
	if (!g_launched) {
		g_waiting = q;
		return;
	}
	hook_scheduler();
	NSString* a = q[@"action"], *ident = q[@"identifier"];
	if ([a isEqual:@"push"] && [q[@"payload"] isKindOfClass:NSDictionary.class])
		run_push(q, q[@"payload"]);
	else if (![ident isKindOfClass:NSString.class] || !cls("BGTaskScheduler"))
		answer(q, @{ @"ok": @NO, @"error": cls("BGTaskScheduler") ? @"no identifier" : @"the app does not use BackgroundTasks" });
	else if ([a isEqual:@"launch"])
		run_launch(q, ident);
	else if ([a isEqual:@"expire"])
		run_expire(q, ident);
	else
		answer(q, @{ @"ok": @NO, @"error": [NSString stringWithFormat:@"unknown action %@", a] });
}

static void request(void)
{
	NSData* d = [NSData dataWithContentsOfFile:[g_dir stringByAppendingPathComponent:@"request"]];
	NSDictionary* q = d ? [NSJSONSerialization JSONObjectWithData:d options:0 error:NULL] : nil;
	if (![q isKindOfClass:NSDictionary.class] || ![q[@"nonce"] isKindOfClass:NSString.class] || [q[@"nonce"] isEqual:g_last_nonce])
		return;
	g_last_nonce = q[@"nonce"];
	handle(q);
}

static void launched(void)
{
	if (g_launched)
		return;
	g_launched = true;
	hook_scheduler();
	put(@"ready", @{ @"pid": @(getpid()), @"t": @(NSDate.date.timeIntervalSince1970) });
	if (g_waiting) {
		NSDictionary* q = g_waiting;
		g_waiting = nil;
		handle(q);
	}
}

static void added(const struct mach_header* mh, intptr_t slide)
{
	(void) mh;
	(void) slide;
	if (raw_class("BGTaskScheduler"))
		hook_scheduler();
}

__attribute__((constructor)) static void simbg_init(void)
{
	const char* dir = getenv("X86SIM_BG_DIR");
	NSString* bundle = NSBundle.mainBundle.bundleIdentifier;
	if (!dir || !*dir || !bundle.length || [bundle containsString:@"/"])
		return;
	g_dir = [@(dir) stringByAppendingPathComponent:bundle];
	[NSFileManager.defaultManager createDirectoryAtPath:g_dir withIntermediateDirectories:YES attributes:nil error:NULL];
	_dyld_register_func_for_add_image(added);
	// task runs and completions, for x86sim bgtask BUNDLEID (the completion's success: setTaskCompletedWithSuccess:)
	[NSNotificationCenter.defaultCenter addObserverForName:@"_BGTaskSchedulerRunningTasksDidChangeNotification" object:nil queue:nil
						    usingBlock:^(NSNotification* n) {
		if (running_tasks().count == 0)
			dispatch_async(dispatch_get_main_queue(), ^{
				bg_end();
			});
	}];
	int tok;
	notify_register_dispatch([NSString stringWithFormat:@"com.x86sim.bg.%@", bundle].UTF8String, &tok, dispatch_get_main_queue(), ^(int t) {
		request();
	});
	// BGTaskScheduler's own launch point: the app registers its handlers in application:didFinishLaunchingWithOptions:.
	// (Nothing of UIKit is called here: this runs inside libsimshim's initializer, before UIKit's own have run, and
	// +[UIApplication sharedApplication] there hung the app before its first frame.)
	[NSNotificationCenter.defaultCenter addObserverForName:@"UIApplicationDidFinishLaunchingNotification" object:nil queue:nil
						    usingBlock:^(NSNotification* n) {
		launched();
	}];
}
