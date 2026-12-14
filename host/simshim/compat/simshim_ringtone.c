// x86Sim simulator shim, part of libsimshim: ringtones the runtime does not have.
//
// ToneLibrary resolves a system ringtone ("system:Radial", the default tone of alarms and timers; "<default>",
// Reflection or Opening, for calls) to <root>/Library/Ringtones/<name>.m4r (-[TLToneManager
// _filePathForToneIdentifier:isValid:], with CPSystemRootDirectory() as the root). The simulator runtime has no
// Library/Ringtones (only a device's system volume carries the ringtones), so the file is missing and TLAlert gives up
// with TLAlertErrorDomain 0 "Failed to prepare tone asset for playback": an AlarmKit alarm with the default sound went
// off in silence (its alert showed, SpringBoard's queue player had nothing to play). A ringtone whose file is missing
// now resolves to a tone the runtime has, ToneLibrary's own AlertTones/Classic/Alert.m4r, which TLAlert loops as it
// would the ringtone. Tones that exist (ToneLibrary's alert tones, an app's own sounds) are left alone.
#include <dispatch/dispatch.h>
#include <mach-o/dyld.h>
#include <objc/message.h>
#include <objc/runtime.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

extern id objc_retain(id);

#define MSG(ret, ...) ((ret (*)(__VA_ARGS__)) objc_msgSend)

static id (*tl_path_orig)(id, SEL, id, BOOL*);

// The stand-in's path (an NSString), made at the first missing ringtone, not in the add-image callback: dyld's lock is
// held there and Foundation may not be set up yet (an NSBundle lookup there threw and took SpringBoard down). nil when
// the runtime has no such file.
static id tl_standin(void)
{
	static id standin;
	static dispatch_once_t once;
	dispatch_once(&once, ^{
		Class str = objc_getClass("NSString");
		id bundle = MSG(id, Class, SEL, Class)(objc_getClass("NSBundle"), sel_registerName("bundleForClass:"), objc_getClass("TLToneManager"));
		id res = bundle ? MSG(id, id, SEL)(bundle, sel_registerName("resourcePath")) : nil;
		id rel = MSG(id, Class, SEL, const char*)(str, sel_registerName("stringWithUTF8String:"), "AlertTones/Classic/Alert.m4r");
		id s = res ? MSG(id, id, SEL, id)(res, sel_registerName("stringByAppendingPathComponent:"), rel) : nil;
		const char* p = s ? MSG(const char*, id, SEL)(s, sel_registerName("UTF8String")) : NULL;
		if (p && access(p, R_OK) == 0)
			standin = objc_retain(s);
	});
	return standin;
}

static id tl_path(id self, SEL sel, id ident, BOOL* valid)
{
	BOOL ok = NO;
	id path = tl_path_orig(self, sel, ident, &ok);
	const char* p = path ? MSG(const char*, id, SEL)(path, sel_registerName("UTF8String")) : NULL;
	id standin;
	if (p && strstr(p, "/Library/Ringtones/") && access(p, F_OK) != 0 && (standin = tl_standin())) {
		static int n;
		if (n++ < 3) {
			const char* t = ident ? MSG(const char*, id, SEL)(ident, sel_registerName("UTF8String")) : NULL;
			char b[1024];
			int k = snprintf(b, sizeof b, "simshim: ringtone %s is not in the runtime (%s): playing %s\n", t ? t : "(nil)", p,
				MSG(const char*, id, SEL)(standin, sel_registerName("UTF8String")));
			write(2, b, k < (int) sizeof b ? k : (int) sizeof b - 1);
		}
		path = standin;
		ok = YES;
	}
	if (valid)
		*valid = ok;
	return path;
}

// The hook goes in once TLToneManager is there (ToneLibrary loaded), at most once: the flag is taken atomically, as
// a dlopen on another thread can race the callback (a second method_setImplementation would make the hook call itself).
static bool tl_done;
static void tl_added(const struct mach_header* mh, intptr_t slide)
{
	(void) mh; (void) slide;
	if (__atomic_load_n(&tl_done, __ATOMIC_ACQUIRE))
		return;
	Class c = objc_getClass("TLToneManager");
	Method m = c ? class_getInstanceMethod(c, sel_registerName("_filePathForToneIdentifier:isValid:")) : NULL;
	if (!m || __atomic_exchange_n(&tl_done, true, __ATOMIC_ACQ_REL))
		return;
	// the original first: once the hook is visible another thread may call it
	tl_path_orig = (id (*)(id, SEL, id, BOOL*)) method_getImplementation(m);
	method_setImplementation(m, (IMP) tl_path);
}

__attribute__((constructor)) static void tl_init(void)
{
	_dyld_register_func_for_add_image(tl_added);
}
