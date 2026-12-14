// x86Sim: NFC tag reading (CoreNFC) with virtual tags, with the device feature "nfc" (x86sim nfc on | tap FILE).
//
// The simulator's CoreNFC is a stub: +[NFCReaderSession featureAvailable:] returns NO (readingAvailable false for
// every session class), -[NFCReaderSession initWithDelegate:sessionDelegateType:sessionType:pollConfig:queue:] logs
// "Platform not supported" and returns nil, -beginSessionWithConfig: invalidates at once and
// -invalidateSessionWithReason: does nothing; no nfcd runs (com.apple.nfcd.service.corenfc). What is real: the
// session subclasses' delivery (-[NFCNDEFReaderSession didDetectNDEFMessages:fromTags:connectedTagIndex:updateUICallback:]
// turns the messages into NFCNDEFMessages and calls readerSession:didDetectNDEFs:, or makes NFCNDEFTags for
// readerSession:didDetectTags:; -[NFCTagReaderSession didDetectTags:connectedTagIndex:] makes NFCMiFareTag /
// NFCISO7816Tag / NFCFeliCaTag / NFCISO15693Tag), the delegate callbacks, invalidation, and every tag operation, which
// goes to nfcd through the session's _proxy (connect:completion:, checkNdefSupportWithCompletion:,
// ndefReadWithCompletion:, ndefWrite:completion:, ...).
//
// With the device feature "nfc" (off by default; mksimdevice then sets X86SIM_NFC_DIR, <data>/x86sim-nfc as the guest
// sees it) libsimshim fills in the stubs in a third-party app or extension (its executable under
// .../Containers/Bundle/Application/, as simmotion) that has CoreNFC: at launch, or after the dlopen that brought it:
//   - featureAvailable: YES, so NFCNDEFReaderSession / NFCTagReaderSession.readingAvailable are true;
//   - the session init sets the session up (delegate, types, poll config, its queues and start group, a session id)
//     and gives it a stand-in for the nfcd connection (X86SimNFCD) that answers the tag operations from the tap;
//   - beginSessionWithConfig: makes it active (readerSessionDidBecomeActive:) and starts looking for a tap;
//     invalidateSessionWithReason: invalidates with that code (204 after the first read when asked);
//   - a tap (<data>/x86sim-nfc/tap.json, written by x86sim nfc tap, present for a few seconds) while a session is
//     active is delivered through the real delivery methods above with a stand-in tag (X86SimNFTag, the NFTag the
//     frameworks expect: type, technology, tagID). Connecting, the NDEF status and capacity, reading and writing its
//     NDEF message then work; what an app writes is kept as the tag's message and logged.
// Every session event goes to <data>/x86sim-nfc/log.jsonl (x86sim nfc log, at most 1 MB: then it starts over). System
// processes that load CoreNFC, and every process without the feature, keep Apple's simulator behaviour:
// readingAvailable is false and no session runs.
#include "simshim_real.h"
#include <CoreFoundation/CoreFoundation.h>
#include <dispatch/dispatch.h>
#include <fcntl.h>
#include <mach-o/dyld.h>
#include <objc/message.h>
#include <objc/runtime.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <unistd.h>

extern id objc_retain(id);
extern void objc_release(id);
extern id objc_autorelease(id);
extern id objc_storeWeak(id* location, id obj);
extern void* objc_autoreleasePoolPush(void);
extern void objc_autoreleasePoolPop(void*);

static int nfc_wanted = -1, nfc_hooked;
static char nfc_dir[1024];
static id nfc_active;                 // the session that is reading (one at a time, as on a phone)
static double nfc_began;              // ... since
static long nfc_seen;                 // the last tap seq handled
static dispatch_source_t nfc_timer;
static dispatch_queue_t nfc_q;
static id nfc_tap;                    // the tap being read: its JSON dictionary
static id nfc_message;                // ... its NDEF message (NFCNDEFMessage), replaced by a write
static Class nfc_tag_cls, nfc_proxy_cls;

#define SEL_(s) sel_registerName(s)
static id msg0(id o, const char* s) { return ((id (*)(id, SEL)) objc_msgSend)(o, SEL_(s)); }
static id msg1(id o, const char* s, id a) { return ((id (*)(id, SEL, id)) objc_msgSend)(o, SEL_(s), a); }
static id cls(const char* n) { return (id) objc_getClass(n); }
static id str(const char* s) { return (id) CFStringCreateWithCString(NULL, s, kCFStringEncodingUTF8); }   // +1
static double now(void)
{
	struct timeval tv;
	gettimeofday(&tv, NULL);
	return tv.tv_sec + tv.tv_usec / 1e6;
}
static void* ivar(id o, const char* name)
{
	Ivar iv = o ? class_getInstanceVariable(object_getClass(o), name) : NULL;
	return iv ? (char*) (void*) o + ivar_getOffset(iv) : NULL;
}
static void set_ivar(id o, const char* name, id v)   // a strong object ivar
{
	id* p = ivar(o, name);
	if (!p)
		return;
	id old = *p;
	*p = v ? objc_retain(v) : nil;
	if (old)
		objc_release(old);
}
static long* long_ivar(id o, const char* name)
{
	static long dummy;
	long* p = ivar(o, name);
	return p ? p : &dummy;
}

// s as the inside of a JSON string: quotes, backslashes and control characters escaped (a process name can hold any)
static const char* json_str(const char* s, char* out, size_t cap)
{
	size_t at = 0;
	for (; s && *s && at + 7 < cap; s++) {
		unsigned char ch = (unsigned char) *s;
		if (ch == '"' || ch == '\\') {
			out[at++] = '\\';
			out[at++] = (char) ch;
		} else if (ch < 0x20)
			at += (size_t) snprintf(out + at, cap - at, "\\u%04x", ch);
		else
			out[at++] = (char) ch;
	}
	out[at] = 0;
	return out;
}

#define NFC_LOG_MAX (1 << 20)   // past it the log starts over (x86sim nfc log --follow reads it from its start again)

static void nfc_log(const char* event, id session, const char* extra)
{
	char path[1100];
	snprintf(path, sizeof path, "%s/log.jsonl", nfc_dir);
	int fd = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0644);
	if (fd < 0)
		return;
	struct stat st;
	if (fstat(fd, &st) == 0 && st.st_size > NFC_LOG_MAX)
		ftruncate(fd, 0);
	char app[256], sess[256], line[4096];
	json_str(getprogname(), app, sizeof app);
	json_str(session ? object_getClassName(session) : NULL, sess, sizeof sess);
	int n = snprintf(line, sizeof line, "{\"t\":%.3f,\"pid\":%d,\"app\":\"%s\",\"event\":\"%s\"%s%s%s%s}\n", now(), getpid(), app, event,
		session ? ",\"session\":\"" : "", sess, session ? "\"" : "", extra ? extra : "");
	if (n > 0 && n < (int) sizeof line)
		write(fd, line, n);
	close(fd);
}

// hex <-> NSData (+1)
static id data_hex(id s)
{
	const char* h = s ? ((const char* (*)(id, SEL)) objc_msgSend)(s, SEL_("UTF8String")) : "";
	size_t n = strlen(h) / 2;
	unsigned char* b = malloc(n + 1);
	for (size_t i = 0; i < n; i++) {
		unsigned v = 0;
		sscanf(h + 2 * i, "%2x", &v);
		b[i] = v;
	}
	id d = (id) CFDataCreate(NULL, b, n);
	free(b);
	return d;
}
static void hex_of(id d, char* out, size_t cap)
{
	long n = d ? ((long (*)(id, SEL)) objc_msgSend)(d, SEL_("length")) : 0;
	const unsigned char* b = n ? ((const unsigned char* (*)(id, SEL)) objc_msgSend)(d, SEL_("bytes")) : NULL;
	size_t at = 0;
	for (long i = 0; i < n && at + 3 < cap; i++)
		at += snprintf(out + at, cap - at, "%02x", b[i]);
	out[at] = 0;
}
static id dget(id d, const char* k)
{
	id key = str(k);
	id v = d ? msg1(d, "objectForKey:", key) : nil;
	CFRelease((CFTypeRef) key);
	return v;
}
static long lget(id d, const char* k, long def)
{
	id v = dget(d, k);
	return v ? ((long (*)(id, SEL)) objc_msgSend)(v, SEL_("longValue")) : def;
}

// MARK: the stand-in tag (NFTag)

static char k_type, k_tech, k_id, k_avail, k_size;
static unsigned int tag_type(id self, SEL s) { (void) s; return (unsigned int) (long) objc_getAssociatedObject(self, &k_type); }
static unsigned int tag_tech(id self, SEL s) { (void) s; return (unsigned int) (long) objc_getAssociatedObject(self, &k_tech); }
static id tag_id(id self, SEL s) { (void) s; return objc_getAssociatedObject(self, &k_id); }
static id tag_nil(id self, SEL s) { (void) self; (void) s; return nil; }
static BOOL tag_equal(id self, SEL s, id other) { (void) s; return other == self; }
static id tag_desc(id self, SEL s) { (void) s; (void) self; return objc_autorelease(str("<X86SimNFTag>")); }
// the NDEF state CoreNFC keeps on the tag (-[NFCNDEFTag _updateNdefStatusWithSession:] sets it from nfcd's answer)
static void tag_set_avail(id self, SEL s, unsigned long v) { (void) s; objc_setAssociatedObject(self, &k_avail, (id) v, OBJC_ASSOCIATION_ASSIGN); }
static unsigned long tag_avail(id self, SEL s) { (void) s; return (unsigned long) objc_getAssociatedObject(self, &k_avail); }
static void tag_set_size(id self, SEL s, unsigned long v) { (void) s; objc_setAssociatedObject(self, &k_size, (id) v, OBJC_ASSOCIATION_ASSIGN); }
static unsigned long tag_size(id self, SEL s) { (void) s; return (unsigned long) objc_getAssociatedObject(self, &k_size); }
// anything else nfcd's NFTag answers (historicalBytes, systemCode, ...): nil / 0, logged once so a gap shows
static long tag_zero(id self, SEL s) { (void) self; (void) s; return 0; }
static BOOL tag_resolve(id cls_, SEL s, SEL sel)
{
	(void) s;
	char name[160], ex[200];
	snprintf(ex, sizeof ex, ",\"selector\":\"%s\"", json_str(sel_getName(sel), name, sizeof name));
	nfc_log("tag-selector", nil, ex);
	class_addMethod((Class) cls_, sel, (IMP) tag_zero, "q@:");
	return YES;
}

static Class tag_class(void)
{
	if (nfc_tag_cls)
		return nfc_tag_cls;
	Class c = objc_allocateClassPair(objc_getClass("NSObject"), "X86SimNFTag", 0);
	if (!c)
		return nfc_tag_cls = objc_getClass("X86SimNFTag");
	class_addMethod(c, SEL_("type"), (IMP) tag_type, "I@:");
	class_addMethod(c, SEL_("technology"), (IMP) tag_tech, "I@:");
	class_addMethod(c, SEL_("tagID"), (IMP) tag_id, "@@:");
	class_addMethod(c, SEL_("UID"), (IMP) tag_id, "@@:");
	class_addMethod(c, SEL_("tagA"), (IMP) tag_nil, "@@:");
	class_addMethod(c, SEL_("tagB"), (IMP) tag_nil, "@@:");
	class_addMethod(c, SEL_("tagF"), (IMP) tag_nil, "@@:");
	class_addMethod(c, SEL_("isEqualToNFTag:"), (IMP) tag_equal, "B@:@");
	class_addMethod(c, SEL_("description"), (IMP) tag_desc, "@@:");
	class_addMethod(c, SEL_("_setNDEFAvailability:"), (IMP) tag_set_avail, "v@:Q");
	class_addMethod(c, SEL_("ndefAvailability"), (IMP) tag_avail, "Q@:");
	class_addMethod(c, SEL_("_setNDEFContainerSize:"), (IMP) tag_set_size, "v@:Q");
	class_addMethod(c, SEL_("ndefContainerSize"), (IMP) tag_size, "Q@:");
	objc_registerClassPair(c);
	class_addMethod(object_getClass((id) c), SEL_("resolveInstanceMethod:"), (IMP) tag_resolve, "B@::");
	return nfc_tag_cls = c;
}

// MARK: the stand-in nfcd connection (the session's _proxy: synchronous and asynchronous proxies are itself)

typedef void (^blk_e)(id);
typedef void (^blk_te)(id, id);
typedef void (^blk_ndef)(long, unsigned long, id);
typedef void (^blk_eb)(id, BOOL);
typedef void (^blk_3)(id, id, id);
static id px_self(id self, SEL s, id handler) { (void) s; (void) handler; return self; }
static id px_self0(id self, SEL s) { (void) s; return self; }
static void px_done1(id self, SEL s, id a, blk_e done) { (void) self; (void) s; (void) a; if (done) done(nil); }
static void px_done0(id self, SEL s, blk_e done) { (void) self; (void) s; if (done) done(nil); }
static void px_end(id self, SEL s, unsigned int reason, blk_e done) { (void) self; (void) s; (void) reason; if (done) done(nil); }
static void px_ui(id self, SEL s, long state, blk_e done) { (void) self; (void) s; (void) state; if (done) done(nil); }
static void px_disconnect(id self, SEL s, BOOL removal, blk_e done) { (void) self; (void) s; (void) removal; if (done) done(nil); }
static void px_connect(id self, SEL s, id tag, blk_te done)
{
	(void) self;
	(void) s;
	nfc_log("connect", nfc_active, NULL);
	if (done)
		done(tag, nil);
}
static void px_presence(id self, SEL s, blk_eb done) { (void) self; (void) s; if (done) done(nil, nfc_tap != nil); }
static void px_ndef_status(id self, SEL s, blk_ndef done)
{
	(void) self;
	(void) s;
	id tag = dget(nfc_tap, "tag");
	long status = lget(tag, "ndef", 2), cap = lget(tag, "capacity", 868);
	char ex[96];
	snprintf(ex, sizeof ex, ",\"status\":%ld,\"capacity\":%ld", status, cap);
	nfc_log("ndef-status", nfc_active, ex);
	if (done)
		done(status, (unsigned long) cap, nil);
}
static void px_ndef_read(id self, SEL s, blk_te done)
{
	(void) self;
	(void) s;
	nfc_log("ndef-read", nfc_active, NULL);
	if (done)
		done(nil, nfc_message);
}
static void px_ndef_write(id self, SEL s, id message, blk_e done)
{
	(void) self;
	(void) s;
	// the message an app writes: an NFNdefMessage-like object (records with typeNameFormat / type / identifier / payload)
	char ex[3000];
	size_t at = (size_t) snprintf(ex, sizeof ex, ",\"records\":[");
	id records = message ? msg0(message, "records") : nil;
	long n = records ? ((long (*)(id, SEL)) objc_msgSend)(records, SEL_("count")) : 0;
	for (long i = 0; i < n && at < sizeof ex - 600; i++) {
		id r = ((id (*)(id, SEL, unsigned long)) objc_msgSend)(records, SEL_("objectAtIndex:"), (unsigned long) i);
		char ty[200], pl[400];
		hex_of(msg0(r, "type"), ty, sizeof ty);
		hex_of(msg0(r, "payload"), pl, sizeof pl);
		long tnf = ((long (*)(id, SEL)) objc_msgSend)(r, SEL_("typeNameFormat")) & 0xff;
		at += (size_t) snprintf(ex + at, sizeof ex - at, "%s{\"tnf\":%ld,\"type\":\"%s\",\"payload\":\"%s\"}", i ? "," : "", tnf, ty, pl);
	}
	snprintf(ex + at, sizeof ex - at, "]");
	nfc_log("ndef-write", nfc_active, ex);
	if (message) {   // what a later read gives
		id old = nfc_message;
		nfc_message = objc_retain(((id (*)(id, SEL, id)) objc_msgSend)(msg0(cls("NFCNDEFMessage"), "alloc"), SEL_("initWithNFNdefMessage:"), message));
		if (old)
			objc_release(old);
	}
	if (done)
		done(nil);
}
static void px_transceive(id self, SEL s, id data, blk_3 done)
{
	(void) self;
	(void) s;
	char h[400];
	hex_of(data, h, sizeof h);
	char ex[460];
	snprintf(ex, sizeof ex, ",\"data\":\"%s\"", h);
	nfc_log("transceive", nfc_active, ex);   // no tag memory or applets here: an empty answer
	if (done)
		done(nil, (id) CFAutorelease(CFDataCreate(NULL, NULL, 0)), nil);
}

static Class proxy_class(void)
{
	if (nfc_proxy_cls)
		return nfc_proxy_cls;
	Class c = objc_allocateClassPair(objc_getClass("NSObject"), "X86SimNFCD", 0);
	if (!c)
		return nfc_proxy_cls = objc_getClass("X86SimNFCD");
	class_addMethod(c, SEL_("synchronousRemoteObjectProxyWithErrorHandler:"), (IMP) px_self, "@@:@?");
	class_addMethod(c, SEL_("remoteObjectProxyWithErrorHandler:"), (IMP) px_self, "@@:@?");
	class_addMethod(c, SEL_("remoteObjectProxy"), (IMP) px_self0, "@@:");
	class_addMethod(c, SEL_("updateSharingUIScanText:completion:"), (IMP) px_done1, "v@:@@?");
	class_addMethod(c, SEL_("startPollingWithConfig:completion:"), (IMP) px_done1, "v@:@@?");
	class_addMethod(c, SEL_("restartPollingWithConfiguration:completion:"), (IMP) px_done1, "v@:@@?");
	class_addMethod(c, SEL_("stopPollingWithCompletion:"), (IMP) px_done0, "v@:@?");
	class_addMethod(c, SEL_("writeProtectNDEFTagWithCompletion:"), (IMP) px_done0, "v@:@?");
	class_addMethod(c, SEL_("endSessionWithReason:completion:"), (IMP) px_end, "v@:I@?");
	class_addMethod(c, SEL_("updateSharingUIStateOnInvalidation:completion:"), (IMP) px_ui, "v@:q@?");
	class_addMethod(c, SEL_("disconnectWithCardRemoval:completion:"), (IMP) px_disconnect, "v@:B@?");
	class_addMethod(c, SEL_("connect:completion:"), (IMP) px_connect, "v@:@@?");
	class_addMethod(c, SEL_("checkPresenceWithCompletion:"), (IMP) px_presence, "v@:@?");
	class_addMethod(c, SEL_("checkNdefSupportWithCompletion:"), (IMP) px_ndef_status, "v@:@?");
	class_addMethod(c, SEL_("ndefReadWithCompletion:"), (IMP) px_ndef_read, "v@:@?");
	class_addMethod(c, SEL_("ndefWrite:completion:"), (IMP) px_ndef_write, "v@:@@?");
	class_addMethod(c, SEL_("transceive:completion:"), (IMP) px_transceive, "v@:@@?");
	objc_registerClassPair(c);
	return nfc_proxy_cls = c;
}

// MARK: the session

static IMP nfc_begin_o, nfc_inval_o;

static BOOL nfc_feature(id self, SEL s, unsigned long feature) { (void) self; (void) s; (void) feature; return YES; }

static id nfc_init_f(id self, SEL sel, id delegate, long dtype, unsigned long stype, id poll, id queue)
{
	(void) sel;
	struct objc_super sup = { self, objc_getClass("NSObject") };
	self = ((id (*)(struct objc_super*, SEL)) objc_msgSendSuper)(&sup, SEL_("init"));
	if (!self)
		return nil;
	id* d = ivar(self, "_delegate");
	if (d)
		objc_storeWeak(d, delegate);
	set_ivar(self, "_pollConfig", poll);
	*long_ivar(self, "_delegateType") = dtype;
	*(unsigned long*) long_ivar(self, "_sessionType") = stype;
	dispatch_queue_t dq = queue ? (dispatch_queue_t) queue : dispatch_queue_create("com.apple.corenfc.readersession.delegate", DISPATCH_QUEUE_SERIAL);
	set_ivar(self, "_delegateQueue", (id) dq);
	if (!queue)
		dispatch_release(dq);
	dispatch_queue_t sq = dispatch_queue_create("com.apple.corenfc.readersession", DISPATCH_QUEUE_SERIAL);
	set_ivar(self, "_sessionQueue", (id) sq);
	dispatch_release(sq);
	// delegate blocks wait for the session to start (-_resumeDelegateQueue leaves the group)
	dispatch_group_t g = dispatch_group_create();
	dispatch_group_enter(g);
	set_ivar(self, "_sessionStartInProgress", (id) g);
	dispatch_release(g);
	bool* started = ivar(self, "_delegateQueueStarted");
	if (started)
		*started = false;
	*long_ivar(self, "_sessionState") = 0;
	// registered with the hardware manager under a random key, the session id: tags find their session by it
	// (-[NFCHardwareManager getReaderSessionWithKey:]); cleanupNFCHardwareManagerRegistration takes it out again
	id hw = msg0(cls("NFCHardwareManager"), "sharedHardwareManager");
	set_ivar(self, "_hardwareManager", hw);
	id sid = hw ? msg1(hw, "_queueSession:", self) : nil;
	set_ivar(self, "_sessionId", sid);
	id px = ((id (*)(id, SEL)) objc_msgSend)((id) proxy_class(), SEL_("new"));
	set_ivar(self, "_proxy", px);
	objc_release(px);
	char ex[64];
	snprintf(ex, sizeof ex, ",\"delegateType\":%ld", dtype);
	nfc_log("session-created", self, ex);
	return self;
}

static void nfc_poll(void);

static void nfc_begin_f(id self, SEL sel, id config)
{
	long st = *long_ivar(self, "_sessionState");
	if (st == 5 || st == 6) {   // invalidated: the original reports it
		((void (*)(id, SEL, id)) nfc_begin_o)(self, sel, config);
		return;
	}
	*long_ivar(self, "_sessionState") = 3;
	((void (*)(id, SEL)) objc_msgSend)(self, SEL_("_resumeDelegateQueue"));
	dispatch_sync(nfc_q, ^{
		if (nfc_active)
			objc_release(nfc_active);
		nfc_active = objc_retain(self);
		nfc_began = now();
		if (!nfc_timer) {   // look for a tap four times a second while a session reads
			nfc_timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, nfc_q);
			dispatch_source_set_timer(nfc_timer, DISPATCH_TIME_NOW, 250 * NSEC_PER_MSEC, 50 * NSEC_PER_MSEC);
			dispatch_source_set_event_handler(nfc_timer, ^{ nfc_poll(); });
			dispatch_resume(nfc_timer);
		}
	});
	nfc_log("session-active", self, NULL);
	((void (*)(id, SEL)) objc_msgSend)(self, SEL_("_callbackDidBecomeActive"));
}

static void nfc_reason_f(id self, SEL sel, long reason)
{
	(void) sel;
	((void (*)(id, SEL, long)) objc_msgSend)(self, SEL_("_invalidateSessionAndActivateCallbackWithCode:"), reason);
}

static void nfc_inval_f(id self, SEL sel, long code, id message, long ui, BOOL callback)
{
	((void (*)(id, SEL, long, id, long, BOOL)) nfc_inval_o)(self, sel, code, message, ui, callback);
	char ex[64];
	snprintf(ex, sizeof ex, ",\"code\":%ld", code);
	nfc_log("session-invalidated", self, ex);
	dispatch_async(nfc_q, ^{
		if (nfc_active != self)
			return;
		objc_release(nfc_active);
		nfc_active = nil;
		if (nfc_timer) {
			dispatch_source_cancel(nfc_timer);
			dispatch_release(nfc_timer);
			nfc_timer = NULL;
		}
	});
}

// MARK: taps

static id nfc_build_message(id tap)
{
	id records = dget(tap, "records");
	long n = records ? ((long (*)(id, SEL)) objc_msgSend)(records, SEL_("count")) : 0;
	id out = msg0(msg0(cls("NSMutableArray"), "alloc"), "init");
	for (long i = 0; i < n; i++) {
		id r = ((id (*)(id, SEL, unsigned long)) objc_msgSend)(records, SEL_("objectAtIndex:"), (unsigned long) i);
		id type = data_hex(dget(r, "type")), ident = data_hex(dget(r, "id")), payload = data_hex(dget(r, "payload"));
		id p = ((id (*)(id, SEL, unsigned char, id, id, id)) objc_msgSend)(msg0(cls("NFCNDEFPayload"), "alloc"),
			SEL_("initWithFormat:type:identifier:payload:"), (unsigned char) lget(r, "tnf", 1), type, ident, payload);
		if (p) {
			msg1(out, "addObject:", p);
			objc_release(p);
		}
		CFRelease((CFTypeRef) type);
		CFRelease((CFTypeRef) ident);
		CFRelease((CFTypeRef) payload);
	}
	id m = ((id (*)(id, SEL, id)) objc_msgSend)(msg0(cls("NFCNDEFMessage"), "alloc"), SEL_("initWithNDEFRecords:"), out);
	objc_release(out);
	return m;   // +1
}

static BOOL rec_chunked(id self, SEL s) { (void) self; (void) s; return NO; }

static void nfc_deliver(id session, id tap)
{
	id tagj = dget(tap, "tag");
	id tag = ((id (*)(id, SEL)) objc_msgSend)((id) tag_class(), SEL_("new"));
	objc_setAssociatedObject(tag, &k_type, (id) (long) lget(tagj, "type", 9), OBJC_ASSOCIATION_ASSIGN);
	objc_setAssociatedObject(tag, &k_tech, (id) (long) lget(tagj, "technology", 1), OBJC_ASSOCIATION_ASSIGN);
	id ident = data_hex(dget(tagj, "identifier"));
	objc_setAssociatedObject(tag, &k_id, ident, OBJC_ASSOCIATION_RETAIN);
	CFRelease((CFTypeRef) ident);
	// its NDEF state as nfcd reports it with the tag (queryNDEFStatus reads it from here): read-write / read-only, capacity
	tag_set_avail(tag, NULL, (unsigned long) lget(tagj, "ndef", 2));
	tag_set_size(tag, NULL, (unsigned long) lget(tagj, "capacity", 868));
	id m = nfc_build_message(tap);
	if (nfc_message)
		objc_release(nfc_message);
	nfc_message = objc_retain(m);
	long dtype = *long_ivar(session, "_delegateType");
	char ex[64];
	snprintf(ex, sizeof ex, ",\"delegateType\":%ld", dtype);
	nfc_log("tap", session, ex);
	id tags = ((id (*)(id, SEL, id)) objc_msgSend)(cls("NSArray"), SEL_("arrayWithObject:"), tag);
	if (dtype == 4 || dtype == 5) {   // NFCNDEFReaderSession: the messages (and, for didDetectTags:, NFCNDEFTags)
		id msgs = ((id (*)(id, SEL, id)) objc_msgSend)(cls("NSArray"), SEL_("arrayWithObject:"), m);
		void (^ui)(long) = ^(long x) { (void) x; };
		((void (*)(id, SEL, id, id, unsigned long, id)) objc_msgSend)(session, SEL_("didDetectNDEFMessages:fromTags:connectedTagIndex:updateUICallback:"),
			msgs, tags, 0, (id) ui);
	} else if (dtype == 2 || dtype == 3)   // NFCTagReaderSession: the tag, not connected yet
		((void (*)(id, SEL, id, unsigned long)) objc_msgSend)(session, SEL_("didDetectTags:connectedTagIndex:"), tags, 0x7fffffffffffffffUL);
	objc_release(m);
	objc_release(tag);
}

static void nfc_poll_in(void);
static void nfc_poll(void)
{
	void* pool = objc_autoreleasePoolPush();
	nfc_poll_in();
	objc_autoreleasePoolPop(pool);
}
static void nfc_poll_in(void)
{
	if (!nfc_active)
		return;
	char path[1100];
	snprintf(path, sizeof path, "%s/tap.json", nfc_dir);
	struct stat st;
	if (stat(path, &st) != 0)
		return;
	id p = str(path);
	id data = msg1(cls("NSData"), "dataWithContentsOfFile:", p);
	CFRelease((CFTypeRef) p);
	id tap = data ? ((id (*)(id, SEL, id, unsigned long, id*)) objc_msgSend)(cls("NSJSONSerialization"), SEL_("JSONObjectWithData:options:error:"), data, 0, NULL) : nil;
	long seq = lget(tap, "seq", 0);
	if (!tap || seq <= nfc_seen)
		return;
	nfc_seen = seq;
	double t = 0, until = 0;
	id tv = dget(tap, "t"), uv = dget(tap, "until");
	if (tv)
		t = ((double (*)(id, SEL)) objc_msgSend)(tv, SEL_("doubleValue"));
	if (uv)
		until = ((double (*)(id, SEL)) objc_msgSend)(uv, SEL_("doubleValue"));
	if (now() > until || t < nfc_began - 1)   // taken away already, or from before this session
		return;
	if (nfc_tap)
		objc_release(nfc_tap);
	nfc_tap = objc_retain(tap);
	id session = objc_retain(nfc_active);
	objc_retain(tap);
	// the session's own queue, as nfcd's callbacks arrive
	dispatch_queue_t sq = *(dispatch_queue_t*) ivar(session, "_sessionQueue");
	dispatch_async(sq, ^{
		void* pool = objc_autoreleasePoolPush();
		nfc_deliver(session, tap);
		objc_autoreleasePoolPop(pool);
		objc_release(session);
		objc_release(tap);
		char ack[1100];
		snprintf(ack, sizeof ack, "%s/tap.ack", nfc_dir);
		char app[256], sess[256];
		FILE* f = fopen(ack, "w");
		if (f) {
			fprintf(f, "{\"seq\":%ld,\"app\":\"%s\",\"pid\":%d,\"session\":\"%s\"}\n", seq, json_str(getprogname(), app, sizeof app), getpid(),
				json_str(object_getClassName(session), sess, sizeof sess));
			fclose(f);
		}
	});
}

static IMP nfc_swap(Class c, const char* sel, IMP imp)
{
	Method m = c ? class_getInstanceMethod(c, SEL_(sel)) : NULL;
	return m ? method_setImplementation(m, imp) : NULL;
}

// Called from libsimshim's constructor and after every dlopen (simshim.c's shim_metal_dlopen: dyld registers a
// dlopened image's classes only after its add-image callbacks): most apps link CoreNFC and have it at launch, one that
// loads it later gets the hooks once that dlopen returned. Once per process; nothing in a process that isn't wanted.
void shim_nfc_load(void)
{
	if (nfc_wanted < 0) {
		const char* d = getenv("X86SIM_NFC_DIR");
		char exe[1024];
		uint32_t exelen = sizeof exe;
		nfc_wanted = d && *d && strlen(d) < sizeof nfc_dir - 32 && _NSGetExecutablePath(exe, &exelen) == 0 && strstr(exe, "/Containers/Bundle/Application/");
		if (nfc_wanted)
			snprintf(nfc_dir, sizeof nfc_dir, "%s", d);
	}
	Class rs;
	if (!nfc_wanted || __atomic_load_n(&nfc_hooked, __ATOMIC_ACQUIRE) || !(rs = objc_getClass("NFCReaderSession")) ||
	    __atomic_exchange_n(&nfc_hooked, 1, __ATOMIC_ACQ_REL))
		return;
	nfc_q = dispatch_queue_create("x86sim.nfc", DISPATCH_QUEUE_SERIAL);
	Method fm = class_getClassMethod(rs, SEL_("featureAvailable:"));
	if (fm)
		method_setImplementation(fm, (IMP) nfc_feature);
	nfc_swap(rs, "initWithDelegate:sessionDelegateType:sessionType:pollConfig:queue:", (IMP) nfc_init_f);
	nfc_begin_o = nfc_swap(rs, "beginSessionWithConfig:", (IMP) nfc_begin_f);
	nfc_swap(rs, "invalidateSessionWithReason:", (IMP) nfc_reason_f);
	nfc_inval_o = nfc_swap(rs, "_invalidateSessionWithCode:message:finalUIState:activateCallback:", (IMP) nfc_inval_f);
	// the delivery reads each record's "chunked" (nfcd's records have it; NFCNDEFPayload doesn't)
	Class pl = objc_getClass("NFCNDEFPayload");
	if (pl && !class_respondsToSelector(pl, SEL_("chunked")))
		class_addMethod(pl, SEL_("chunked"), (IMP) rec_chunked, "B@:");
	nfc_log("ready", nil, NULL);
}

__attribute__((constructor)) static void shim_nfc_init(void)
{
	shim_nfc_load();
}
