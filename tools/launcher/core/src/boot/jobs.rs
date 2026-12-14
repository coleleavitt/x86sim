//! The jobs a boot runs (launchd_sim's job list, which mksimdevice writes): the lists per platform and profile
//! (A64_JOBS=min|slim|std|full), our own host jobs, the device's feature toggles (features-def.json).
use std::path::Path;

const MIN: &str = "com.apple.cfprefsd.xpc.daemon com.apple.cfprefsd.xpc.daemon.system com.apple.notifyd com.apple.configd_sim
    com.apple.runningboardd com.apple.lsd com.apple.containermanagerd com.apple.containermanagerd.system
    com.apple.mobilegestalt.xpc com.apple.UserEventAgent-System com.apple.securityd com.apple.trustd
    com.apple.syslogd com.apple.mobile.installd com.apple.systemstatusd com.apple.distnoted.xpc.daemon
    com.apple.tccd com.apple.fontservicesd com.apple.iconservices.iconservicesagent com.apple.pluginkit.pkd
    com.apple.cloudd com.apple.diagnosticd com.apple.nsurlsessiond com.apple.appprotectiond com.apple.logd
    com.apple.logd_helper";
// x86Sim: lean UI set (every arm64 process costs 150-450 MB under the JIT). No chronod (widget extensions, +~0.8 GB);
// A64_JOBS=full adds it (A64_KEEP_WIDGETS=1 keeps the home widgets).
// A64_JOBS=slim drops usernotificationsd (~400-450 MB RSS under the JIT); home + one app does not need it. It keeps
// sleepd (~20-45 MB RSS measured 2026-11-25): without it SpringBoard retried its lookup without pause, ~0.6 core of
// SpringBoard + ~0.35 of darlingserver at rest on the home screen (with it: 0.02 + 0.01). A64_SLIM=1 (default)
// parks Spotlight / the widget renderers but WidgetRenderer_Activities before dyld (X86SIM_A64_SLIM_PARK).
// Without cloudd+diagnosticd in the job set, securityd busy-retries those Mach lookups (~1.9 cores idle). Those two
// stay runnable (not parked): a parked MachServices daemon accepts the lookup then hangs clients forever.
// nsurlsessiond: without it cloudd busy-retries getActiveSessionIdentifiers (~70% of a core + huge log).
// logd + logd_helper (on demand): the log store (data/var/db/diagnostics, uuidtext); diagnosticd: the live stream. Every
// process logs into its firehose buffer as on Apple's simulator (X86SIM_OS_LOG=off: only installed apps) and reads it
// back with OSLogStore (scope .currentProcessIdentifier: OSLog's OSLogService reads logd's store); `log stream` and
// testmanagerd's signpost listener (XCTApplicationLaunchMetric) stream it from diagnosticd. logd asks logd_helper to harvest each
// sender's UUID text (format strings; the dyld cache's at boot): without it every harvest failed ("Error connecting to
// logd_helper") and stored entries came back without their messages ("<compose failure [shared UUID]>"). ~15 MB each.
// appprotectiond (Speed 5): without it SpringBoard's ServerBackedClientPolicyStore retries com.apple.appprotectiond.read
// ~5x/s for the whole boot (on-demand, EnablePressuredExit: idle cost only once looked up).
// openurl: com.x86sim.openurl (arm64 build) so x86sim app / openurl (x86sim ctl simtouch) works on the a64 device.
// InputUI (Speed 12): the keyboard service (LaunchAngel, on demand: started at SpringBoard's first osservice request).
// Without the job SpringBoard's bootstrap of osservice<com.apple.InputUI> fails ~60 times per boot and text fields get no
// keyboard. assistantd (Apple's plist since Speed 26) serves dictation and settings: without them each failed dictation availability
// check posts "availability changed", the keyboard dock (mic key) re-checks, and the app's main thread spins at 100%
// from the first text field tap, so InputUI's keyboard arbiter times the app out and no keyboard appears.
// assetsd (on demand): the photo library; without it Photos throws in its library view's viewDidLoad.
// geod + navd (Speed 15, on demand): Maps' GeoServices and navigation services. Without them Maps retried both lookups
// without backoff (~85% CPU backgrounded); Speed 14 no-op patched the retry instead, which turned the features off.
// mapssyncd (on demand): Maps' synced places (com.apple.Maps.MapsSync.store, a Core Data store over XPC). Without it
// navd's store lookups failed every 3 s ("Connection init failed at lookup with error 3 - No such process").
// campo (Speed 16): the Siri UI (Campo.app LaunchAngel, launched by RunningBoard as osservice<com.apple.campo> on the
// Siri tap; mksimdevice puts angels where launchd_sim classifies them as angels, see there).
// PosterBoard (Speed 17, on-demand angel): the wallpaper. On a device without a poster store, SpringBoard asks for it and
// it builds the store and selects MercuryPoster for the lock/home screen, as a real sim's first boot does (checked
// against the Mac's iOS 27 devices). Once a poster is chosen SpringBoard hosts that one MercuryPoster extension itself
// (~167 MB PSS before Speed 17's AOT training). FULLUI adds chronod (widgets).
// financed + passd (Speed 20, feature "wallet"): Wallet's FinanceKit opens its Core Data store over XPC from financed;
// without it Wallet trapped ("Could not create CoreDataStore"). healthd/healthappd/finhealthd (feature "health"): on demand.
// medialibraryd (Speed 22, on demand): the music library (com.apple.medialibraryd.xpc), which creates and migrates
// Media/iTunes_Control/iTunes/MediaLibrary.sqlitedb. Without it the file stayed an empty database and Settings > General >
// About aborted counting Songs (ML3DatabaseException "no such table: _MLDatabaseProperties").
// StatusKitAgent (Speed 25, on demand): Focus/availability status. Without it opening a Messages conversation spun the
// main thread at 100% forever: IMCore asks StatusKit per chat item, each sync XPC call failed its lookup, and asked again.
// mobileassetd + assetsubscriptiond (Speed 26, on demand): Siri's UAF assets (Understanding, TTS, ASR: ~870 MB, as a Mac's
// iOS 27 simulator device downloads them). Without them assistantd finds no asset set and Siri says "Data for using Siri
// is downloading" forever; with them it downloads once into the device's data/private/var/MobileAsset.
// corespeechd, sirittsd, siriinferenced, siriknowledged, siriactionsd (Speed 26, on demand): Siri's speech capture,
// speech synthesis, inference, knowledge and actions services, which a Mac's simulator has on demand. Without corespeechd
// assistantd's recording failed at once ("Unable to prepareAudioProvider", kAFAssistantErrorDomain 221).
// searchd + corespotlightservice (Speed 26, on demand): the Spotlight index (com.apple.spotlight.SearchAgent / IndexAgent /
// IndexDelegateAgent) and Spotlight's resources (com.apple.MobileAsset.SpotlightResources). Without them Files' Recents
// showed "Content Unavailable ... unknown error" and apps' CoreSpotlight indexing failed its lookups.
// assistant_cdmd (Speed 27, on demand): Siri's dialog manager (com.apple.assistant.cdm), also the embedding service of
// Spotlight's query parser. Without it the parser's model load failed ("QU model load failed ... com.apple.assistant.cdm
// ... lookup"), its token stayed nil and Spotlight crashed on typing (SPSearchEntity / _CSSuggestionToken).
// nanoregistryd (Speed 27, on demand): the paired-device (Watch) registry, which a Mac's simulator runs. Without it
// NanoRegistry's sync query failed its lookup, NSXPCConnection ran the error handler inline and that dispatch_sync'd onto
// the queue the thread was on: a deadlock inside +[NRPairedDeviceRegistry sharedInstance]'s dispatch_once, which Maps'
// main thread waits on (GEO observer callback): Maps froze on a bare globe, no tiles, no input.
// installcoordinationd (apps feature, on demand): app installs (`x86sim install`, as simctl install: IXAppInstallCoordinator
// -> installcoordinationd -> installd -> LaunchServices). Without it every install failed at once ("Failed to create
// IXPlaceholder ... com.apple.installcoordinationd ... lookup error 3"). Idle cost none until an install looks it up.
// mobiletimerd (on demand): AlarmKit (com.apple.alarmkitservices) and the timer/alarm servers, which a Mac's simulator
// runs. Without it AlarmManager.requestAuthorization() never answered (Cadence's "Allow" did nothing).
// nanotimekitcompaniond (on demand: its Mach services start it) renders the Watch app's faces: without it Face Gallery's
// previews stayed empty (com.apple.nanotimekit.facesnapshotserver: no such process).
// CoreAuthentication.daemon, storekitd, quicklook.ThumbnailsAgent, midiserver-sim (sdkcov, on demand: no RunAtLoad /
// KeepAlive, so no idle cost): LocalAuthentication, StoreKit, QuickLook thumbnails and CoreMIDI, which a Mac's
// simulator serves. Without them LAContext.canEvaluatePolicy, Product.products(for:), QLThumbnailGenerator and
// MIDIClientCreate failed at once (lookup error 3 / serviceConnectionFailed / -10833), where Apple's simulator answers
// (tests/apps/sdkcov, checked against the Mac's iOS 27.2 24B8117). pasteboard.pasted, wcd, voiced and
// accessibility.axassetsd (on demand too): UIPasteboard (a string set was read back as nil), WatchConnectivity
// (WCSession.activate() never called back) and the speech voices (AVSpeechSynthesisVoice.speechVoices() was empty, so
// AVSpeechSynthesizer said nothing). locationd: feature "location" (SpringBoard looks it up at boot, ~94 MB); without it
// CMPedometer.isStepCountingAvailable() never returned. liveactivitiesd (on demand: com.apple.sessionservices): Live
// Activities; without it ActivityAuthorizationInfo().areActivitiesEnabled was false where Apple's simulator says true.
// sharingd + sharinguiservice: the share sheet. UIActivityViewController asks sharingd (com.apple.sharing.sharesheet) for
// the activities and shows them in SharingUIService's remote view (angel, on demand). Without them the sheet came up as an
// empty card (no header, app row or actions) where Apple's simulator shows the link, Reminders / More, Copy and Add to
// Reading List. sharingd is EAGER (mksimdevice): its extension cache must be primed before the first share.
// gamecontrollerd (on demand) on iOS and visionOS too (Inputs 2): Apple's iOS / visionOS SimulatorHID add the same
// virtual "Gamepad" as tvOS's, so GCController.controllers() lists it there as well. LocalAuthenticationUIService (angel,
// on demand): the Face ID / Optic ID sheet; without it LAContext.evaluatePolicy failed at once ("unable to establish
// connection to UI", -1000) where Apple's simulator waits for a (simulated) match. pointeruid (on demand): an iPad's
// pointer (simhid's mouse, pointer capture); without it the mouse moved nothing visible. DragUI.druid (on demand): drag
// and drop (com.apple.DragUI.druid.source / .destination); without it a long press on a UIDragInteraction view asked
// for its items and nothing lifted: no drag preview, no drop session reached any target (sdkcov func:UIKit.ipad-drag-drop).
// devicecheckd (all four platforms) and AuthenticationServicesAgent (iOS, visionOS; on demand, sdkcov P8): DCDevice /
// DCAppAttestService ask devicecheckd whether the client is supported; without it generateToken / generateKey failed
// with DCError 0 (unknownSystemFailure, "Failed to connect to daemon") where Apple's simulator answers featureUnsupported.
// ASAuthorizationController's requests go to AuthenticationServicesAgent (a Cryptex daemon); without it they failed at
// once with NSCocoaErrorDomain 4099, where Apple's shows its passkey UI / answers ASAuthorizationError 1004.
// contactsd, calaccessd, remindd (sdkcov P4, on demand on iOS / watchOS / visionOS: Apple ships contactsd and calaccessd
// on demand; remindd's RunAtLoad becomes on demand in mksimdevice): the Contacts, Calendar and Reminders stores, which a
// Mac's simulator serves. Without them CNContactStore.execute failed (CNErrorDomain 1 "Communication Error") and EventKit
// answered notDetermined despite a TCC grant, where Apple's simulator saves and fetches (tests/apps/sdkcov P4_People.swift).
// gamed (all four platforms; feature "gamecenter", off in lean, #308) and gamesaved (iOS, visionOS; on demand, sdkcov P2): Game Center and GameSave, which a Mac's
// simulator serves. Without gamed GKLocalPlayer's authenticateHandler failed at once (GKError 6) and the leaderboard /
// achievement loads with GKError 3 (communicationsFailure), where Apple's simulator never calls the handler back without
// an account and answers the loads with notAuthenticated (6) (tests/apps/sdkcov P2_Games.swift).
// homed (iOS, tvOS, visionOS, on demand, sdkcov P5; feature "homekit", off in lean, #308; the watch runtime has it only for Nano alt accounts): HomeKit's
// daemon. Without it HMHomeManager never reported its homes (no homeManagerDidUpdateHomes in 20 s); with it the answers
// are Apple's simulator's: 0 homes, addHome refused with HMError 2040 (tests/apps/sdkcov P5_Home.swift).
// linkd (all four platforms, on demand, sdkcov P7): App Intents' daemon. Without it IntentDonationManager.donate
// failed (NSCocoaErrorDomain 4099, no com.apple.linkd.transcript), where Apple's simulator takes the donation and
// deletes it by identifier.
// mediaanalysisd + mediaanalysisd.service (iOS, visionOS; on demand, sdkcov P7): VisionKit's ImageAnalyzer (Live Text)
// runs in it; without it analyze() failed 4099 (com.apple.mediaanalysisd.service.public), Apple's reads the text.
// siriactionsd on visionOS too (on demand, sdkcov P7): com.apple.siri.VoiceShortcuts.xpc; without it
// INVoiceShortcutCenter.getAllVoiceShortcuts answered IntentsErrorDomain 7001, Apple's visionOS simulator 0 shortcuts.
// translationd (iOS, on demand, sdkcov P7): LanguageAvailability / TranslationSession; without it supportedLanguages
// stayed empty for 15 s, Apple's lists 47.
// callservicesd (iOS, watchOS, visionOS), UsageTrackingAgent, ScreenTimeAgent (iOS; on demand, sdkcov P3): CallKit's
// call host and DeviceActivity's / ScreenTime's agents, all in Apple's simulators. Without them
// CXProvider.reportNewIncomingCall failed (com.apple.CallKit.error 0) and CXCallController requests 4099,
// DeviceActivityCenter.startMonitoring and STWebHistory.fetchAllHistory 4099, where Apple's iOS 27.2 simulator takes the
// calls, answers unauthorized and 0 URLs (P3_Services.swift, P3_Family.swift); on watchOS / visionOS callservicesd
// refuses both calls as Apple's does (incoming error 0, transaction unentitled 1).
// managedconfiguration.profiled (iOS, tvOS; on demand): ManagedConfiguration's restrictions. Without it ATTrackingManager's
// trackingAuthorizationStatus was restricted (1: MC's check-in with com.apple.managedconfiguration.profiled.public failed,
// "No XPC connection in Simulator"), where Apple's simulator answers notDetermined (0); on tvOS too (sdkcov P4 data:
// func:AppTrackingTransparency.not-determined-on-fresh-install, Apple's tvOS 27.2 simulator 0).
// videosubscriptionsd (iOS, tvOS, visionOS; on demand, sdkcov P9): VideoSubscriberAccount's daemon
// (com.apple.VideoSubscriberAccount.videosubscriptionsd), in Apple's simulators. Without it VSUserAccountManager's
// updateUserAccount failed at lookup (NSCocoaErrorDomain 4099), where Apple's simulator connects (4097).
// managedappdistributiond (iOS, on demand, sdkcov P9; feature "marketplace", off in lean, #308): MarketplaceKit's daemon (com.apple.managedappdistributiond.xpc).
// Without it AppDistributor.current failed at once (error Unknown) and eligibilityRegion was nil, where Apple's
// simulator never answers either for a simctl-installed app (P4_Commerce.swift func:MarketplaceKit). Once an app install
// (applicationRegistered) or a client wakes it, it exits 0 at once and launchd starts it again every ~10 s (~0.15 s CPU
// each), as in Apple's iOS 27.2 simulator (runs 3 after an install, 15 three minutes later). videosubscriptionsd starts
// at an install too and stays (Apple's as well).
// dmd (iOS, on demand): the device management daemon (com.apple.dmd), running in Apple's iOS 27.2 simulator. ScreenTimeAgent's
// Catalyst task client connects to it at start and retries at once on every failed connect: without dmd that loop
// kept ScreenTimeAgent at ~90% CPU for good ("Client did interrupt ... Transport could not connect", 4097 ~1500/s).
// shazamd (iOS, watchOS, visionOS; on demand, sdkcov P11): ShazamKit's library service (com.apple.shazamd). Without it
// SHLibrary.default.addItems failed at once (com.apple.ShazamKit.ShazamLibrary 301), where Apple's 27.2 simulators
// never answer it for a simctl-installed app.
// merchantd (iOS, on demand, sdkcov P27): ProximityReader's daemon (com.apple.merchantd.*: Tap to Pay, store and
// forward, mobile documents). Without it PaymentCardReader.fetchPaymentCardReaderStore() threw StoreError 0 and
// prepareStoreAndForward() serviceConnectionError, where Apple's 27.2 simulator answers StoreError 1 and notAllowed
// (no Tap to Pay entitlement) (P27_Data.swift func:ProximityReader.p27-requests-reader-answers).
// appstored (iOS, on demand, sdkcov P27): the App Store daemon, in Apple's simulator; storekitd asks its
// com.apple.storekitservice to sign in. Without it PaymentMethodBinding(id:) threw PaymentMethodBindingError at once
// (storekitd: lookup error 3), where Apple's iOS 27.2 simulator shows the "Sign in to Apple Account" alert and the call
// waits for it (P27_Data.swift func:StoreKit.p27-payments-overlay-answers).
// itunescloudd (iOS, visionOS, on demand, sdkcov P27): MusicKit's cloud library / token service. Without it
// MusicDeveloperTokenProvider answered MusicTokenRequestError.unknown and a library add never answered, where Apple's 27.2
// simulator answers .developerTokenRequestFailed and MPErrorDomain 2 (P27_Services.swift func:MusicKit.p27-requests).
// sensorkitd (iOS, on demand, sdkcov P27): SensorKit's reader/writer service. Without it SRSensorReader.fetchDevices failed
// NSCocoaErrorDomain 4099, where Apple answers SRErrorDomain 1 (no authorization) (func:SensorKit.p27-sensors-readers).
// biomed (iOS and visionOS, on demand, sdkcov P28): Biome's daemon, also CascadeSets' com.apple.cascade.SetChangeRelayService. Without it
// AppIntents' RelevantEntities.updateEntities failed com.apple.CascadeSets.Set 3, where Apple's 27.2 simulator takes them
// (P28_Intents.swift func:AppIntents.p28-shortcuts-schemas). Mach services only (no RunAtLoad / KeepAlive, pressured exit);
// idle it costs ~100 MB RSS (44 MB anonymous) and no CPU.
// webbookmarksd (iOS, on demand, sdkcov P27; on visionOS since r24, below): SafariServices asks it for a Safari
// extension's state. Without it SFSafariExtensionManager.stateOfExtension(withIdentifier:) never answered, where Apple's
// 27.2 simulator answers SFErrorDomain 1 (no such extension) (P27_Services.swift
// func:SafariServices.p27-blockers-extensions-config). Its notifyd launch events start it once SpringBoard is up
// (Apple's simulator runs it too); idle ~90 MB RSS (11 MB anonymous), no CPU, pressured exit.
// intelligencecontextd (iOS, on demand): holds com.apple.uiintelligencesupport.agent, a non-launching service UIKit
// looks up in every app. Without the job the lookup failed ("unable to create XPCSession for service
// com.apple.uiintelligencesupport.agent ... No such process" in every app's and hosted test's stderr), where Apple's
// 27.2 simulator has it loaded and not running (xcodebuild test of XCTestDemo, 2026-11-28). It does not start at boot.
// tvOS, watchOS and visionOS too (their runtimes have the same job and service): without it the line was in every
// app's, UI test runner's and hosted test's output there, where Apple's 27.2 simulators print nothing
// (tests/xctest-parity, 2026-11-30).
// systemsoundserver-simd (tvOS, on demand, pressured exit): AudioToolbox's system sound server, which tvOS's UIKit asks
// for in every app. Without it each app and test runner printed "[ssc] SSClientIPC.cpp:50 Couldn't connect to system
// sound server", where Apple's tvOS 27.2 simulator prints nothing (tests/xctest-parity, 2026-11-30).
// iOS too (the runtime's own job: on demand, pressured exit; it does not start at boot): every system sound plays there,
// from com.apple.audio.SystemSoundServer-Sim: AudioServicesPlaySystemSound / PlayAlertSound, SpringBoard's notification
// sounds (ToneLibrary's TLAlertSystemSoundController for a push's or a local notification's "default") and its lock sound.
// Without the job each call returned with nothing played: a push showed its banner in silence, AudioServicesPlaySystemSound
// (1007)'s completion came back after ~15 ms, and `x86sim audio record` saw no stream. ~14 MB PSS once a sound has played.
// akd (iOS, on demand: AuthKit's com.apple.ak.* Mach services): Sign in with Apple. ASAuthorizationAppleIDProvider's
// request asks it (com.apple.ak.authorizationservices.xpc); without it the request failed at once with
// ASAuthorizationError 1000 ("Connection init failed at lookup with error 3"), where Apple's 27.2 simulator shows its
// "Sign in to your Apple Account" alert on a device with no account (tests/apps/x86signin, tests/ax/everyday_e2e.py).
// tvOS, watchOS and visionOS too (the same Mach services; the job lists below): Apple's 27.2 simulators run akd and hold
// the request with "Sign in to your Apple Account" (tvOS, visionOS) or "Create Passcode to Continue" (watchOS); without
// akd tvOS answered ASAuthorizationError 1000 at once (tests/apps/x86signin-<platform>.app: same answers as Apple now).
// rapportd (iOS, tvOS, visionOS: on demand, pressured exit, as in Apple's 27.2 simulators): Rapport's
// com.apple.CompanionLink and the other com.apple.rapport.* services. Without it homed's ConfiguringStateController
// retried a CLinkClient every 2 min and each failed lookup scheduled two more: 2, 4, 8 ... ~1000 clients a round after
// 30 min, homed at ~1 core and ~680 MB until libxpc ran out of Mach port names ("kr" -> 3, KERN_NO_SPACE) and it
// aborted ~40 min after boot, every boot. Apple's simulator runs rapportd (homed ~15 MB, seconds of CPU a day); with
// rapportd booted out it does the same doubling. callservicesd, healthd, locationd, mediaremoted and sharingd look it
// up too.
// ShortcutsUI (iOS, visionOS; angel, on demand, as in Apple's 27.2 simulators; issue #233): the Shortcuts run UI, which
// holds com.apple.shortcuts.view-service. BackgroundShortcutRunner shows the running progress through it as each
// shortcut starts (WFUIPresenterLaunchAngelConnection), and without the job the endpoint was nil: the runner aborted
// ("This process cannot connect to the view service endpoint.") and an App Shortcut tapped in Shortcuts or Spotlight never
// ran its intent's perform() ("There was a problem running the shortcut", or nothing at all).
// ClockAngel (iOS; angel, on demand, as in Apple's simulator): the alarm and timer alert UI, which liveactivitiesd names
// as an alarm's content source. Without it an AlarmKit alarm reached "alerting" and its notification was delivered, but
// no alert appeared.
const UI: &str = "com.apple.installcoordinationd com.apple.mobiletimerd com.apple.backboardd com.apple.SpringBoard
    com.apple.sleepd com.apple.TextInput.kbd com.apple.FileCoordination com.apple.usernotificationsd
    com.apple.InputUI com.apple.assistantd com.apple.assetsd com.apple.geod com.apple.navd com.apple.Maps.mapssyncd
    com.apple.campo com.apple.FileProvider com.apple.DesktopServicesHelper com.apple.revisiond com.apple.PosterBoard
    com.apple.financed com.apple.passd com.apple.finhealthd com.apple.healthd com.apple.healthappd
    com.apple.medialibraryd com.apple.StatusKitAgent com.apple.mobileassetd com.apple.assetsubscriptiond
    com.apple.corespeechd com.apple.sirittsd com.apple.siriinferenced com.apple.siriknowledged
    com.apple.siriactionsd com.apple.searchd com.apple.corespotlightservice com.apple.assistant_cdmd
    com.apple.nanoregistryd com.apple.nanotimekitcompaniond com.apple.CoreAuthentication.daemon com.apple.storekitd
    com.apple.quicklook.ThumbnailsAgent com.apple.midiserver-sim com.apple.locationd com.apple.pasteboard.pasted
    com.apple.wcd com.apple.voiced com.apple.accessibility.axassetsd com.apple.liveactivitiesd com.apple.sharingd
    com.apple.sharinguiservice com.apple.GameController.gamecontrollerd com.apple.LocalAuthenticationUIService
    com.apple.PointerUI.pointeruid com.apple.DragUI.druid com.apple.ctkd com.apple.syncdefaultsd com.apple.accountsd
    com.apple.amsaccountsd com.apple.devicemanagementclient.managedappsd com.apple.devicecheckd
    com.apple.AuthenticationServicesCore.AuthenticationServicesAgent com.apple.contactsd com.apple.calaccessd
    com.apple.remindd com.apple.managedconfiguration.profiled com.apple.mediaremoted com.apple.gamed com.apple.rapportd
    com.apple.gamesaved com.apple.homed com.apple.linkd com.apple.mediaanalysisd com.apple.mediaanalysisd.service
    com.apple.translationd com.apple.telephonyutilities.callservicesd com.apple.UsageTrackingAgent
    com.apple.ScreenTimeAgent com.apple.dmd com.apple.videosubscriptionsd com.apple.managedappdistributiond
    com.apple.shazamd com.apple.backgroundassets.user com.apple.merchantd com.apple.itunescloudd
    com.apple.sensorkitd com.apple.biomed com.apple.WebBookmarks.webbookmarksd com.apple.intelligencecontextd
    com.apple.akd com.apple.appstored com.apple.eligibilityd com.apple.ShortcutsUI com.apple.ClockAngel
    com.apple.audio.systemsoundserver-simd";
// eligibilityd (iOS since xctest-parity, as visionOS below): runs at boot until it has written
// /var/db/eligibilityd/eligibility.plist (KeepAlive PathState), then exits, as in Apple's simulators. Without the file
// every app's (and hosted test's) os_eligibility read logged "[library] load_eligibility_plist: Failed to open
// .../eligibility.plist" on its console, which Apple's 27.2 simulator never prints (tests/xctest-parity demo-unit).
// slim: campo too (an on-demand angel: nothing runs until Siri is asked for). Without it the slim profile kept the "siri"
// feature's assistantd but neither the Siri app nor the Siri button brought up Siri (the feature only drops jobs).
// corespeechd too (Siri's speech capture, on demand + SpringBoard's finishedstartup): without it assistantd's recording
// failed at its lookup (kAFAssistantErrorDomain 221) and the Siri button's overlay closed itself ~0.5 s after it came up,
// often while the button was still held, so presses looked lost until one came up slowly enough to be seen. With it
// Siri listens (simaudio's input) until its end-of-speech timeout, as on a standard boot. ~30 MB (jetsam keeps it).
const UI_SLIM: &str = "com.apple.backboardd com.apple.SpringBoard com.apple.TextInput.kbd com.apple.FileCoordination com.apple.InputUI
    com.apple.assistantd com.apple.campo com.apple.corespeechd com.apple.sleepd com.apple.eligibilityd";
const FULL_UI: &str = "com.apple.chronod";
// FileProvider (Speed 16, on demand: started when Files opens): fileproviderd + the sim2host stand-in (host/fpsim2host) give Files its Browse locations (iCloud Drive, On My iPhone, Recently Deleted). Without them Files only
// showed Recents. DesktopServicesHelper (Speed 17, on demand): Files lists On My iPhone (the LocalStorage domain, no
// extension in iOS 27) through DesktopServices, whose com.apple.DesktopServicesHelper.FileService does the file
// operations. Without it the folder stayed "Loading" and New Folder did nothing. revisiond (GenerationalStorage, on
// demand: started when FileProviderResolver / GSLibrary resolves a "did=" bookmark): tracks document IDs -> file IDs;
// without it bookmark resolution for Files / UIDocumentPicker ("On My iPhone") fails FP -1005 / Resolver -1012.
// sdkcov P5: nisimhost (on demand: an NISession's first lookup) stands in for the Mac's CoreSimulator Nearby Interaction
// service (host/nisimhost): Apple's simulators have no nearbyd, an NISession checks its discovery token in with
// com.apple.CoreSimulator.NearbyInteraction on the host. Without it NISession.discoveryToken stayed nil where Apple's
// iOS / watchOS 27.2 simulators give one (P5_Sensors.swift func:NearbyInteraction). No NearbyInteraction on tvOS.
// fseventsd (on demand: the first FSEvents client's lookup) stands in for the Mac's fseventsd, com.apple.FSEvents
// (host/fseventsd), which Apple's simulators use: without it every FSEventStream failed and fileproviderd disabled a
// replicated FileProvider domain ("Unable to retrieve FSEvent stream UUID", POSIX 19). All four platforms.
// FoundationModels (iOS, visionOS), only with X86SIM_FM_RELAY (1: $X86SIM_MAC, or user@host): the system model runs on
// a Mac with Apple Intelligence, as Apple's simulators run it on theirs. modelmanagerd, modelcatalogd and
// generativeexperiencesd as in Apple's simulators; HostInferenceProviderService.appex (modelmanagerd's extension) asks
// com.apple.modelmanager.simulator, the Mac's service: mmhost (host/mmhost) serves it and x86sim ctl fmrelay relays
// it to the Mac. dasd: generativeexperiencesd learns that the host model is there only in its background system task
// AvailabilityUpdateTask.Boot, which dasd runs (Apple's simulator: ~1 min after boot); without it the model stayed
// modelNotReady. Without the relay none of these run (they start at boot, ~250 MB together, for a model that would only
// report modelNotReady, as Apple's simulator without its host service).
/// Our own jobs, host/<name>/<platform dir>/<name> (`fm`: X86SIM_FM_RELAY's, `hid`: the phone has a SimulatorHID)
fn ours(platform: &str, hostdir: &str, fm: bool, hid: bool) -> Vec<String> {
    let h = |n: &str| format!("host/{n}/{hostdir}/{n}");
    let mut v = vec![];
    if fm && matches!(platform, "ios" | "xros") {
        v.extend(["com.apple.modelmanagerd", "com.apple.modelcatalogd", "com.apple.generativeexperiencesd", "com.apple.dasd"].map(String::from));
        v.push(format!("com.x86sim.mmhost={}|mach:com.apple.modelmanager.simulator|env:X86SIM_FMRELAY_SOCK=/var/run/x86sim-fmrelay.sock", h("mmhost")));
    }
    v.push(format!("com.x86sim.openurl={}", h("openurl")));
    if matches!(platform, "ios" | "xros") {
        v.push(format!("com.x86sim.fpsim2host={}|mach:com.apple.FileProvider.sim2host", h("fpsim2host")));
    }
    if platform != "tvos" {
        v.push(format!("com.x86sim.nisimhost={}|mach:com.apple.CoreSimulator.NearbyInteraction", h("nisimhost")));
    }
    v.push(format!("com.x86sim.fseventsd={}|mach:com.apple.FSEvents", h("fseventsd")));
    // Bluetooth LE (iOS; on demand: a CBManager's first lookup): host/bluetoothsim answers bluetoothd's
    // com.apple.server.bluetooth.le.att.xpc with the virtual peripherals of `x86sim bluetooth`. MobileGestalt says the
    // phone has Bluetooth, so CoreBluetooth connects there; with no such service the connection was invalid at once and
    // every CBManager .unsupported, as in Apple's simulators. The device feature "bluetooth" (off by default; `x86sim
    // bluetooth add` turns it on) drops the job when off: rapportd, sharingd and locationd connect at boot, so it would
    // otherwise run on every phone.
    if platform == "ios" {
        v.push(format!("com.x86sim.bluetoothsim={}|mach:com.apple.server.bluetooth.le.att.xpc", h("bluetoothsim")));
    }
    // Input: backboardd's SimulatorHID (Apple's from the user's Xcode.xip, else x86Sim's own drop-in, host/simhid;
    // mksimdevice points backboardd at it) registers at IndigoHIDRegistrationPort, which host/indigohid holds (started by
    // that registration) as a Mac's SimulatorKit does; it turns <data>/simhid.sock's lines into Apple's Indigo messages
    // (docs/protocols/SIMHID.md). The same job for either SimulatorHID; none without one (X86SIM_HID=0).
    if hid {
        v.push(format!("com.x86sim.indigohid={}|mach:IndigoHIDRegistrationPort|mach:com.x86sim.indigohid.port", h("indigohid")));
    }
    v
}
// Platforms 1: tvOS. PineBoard is tvOS's SpringBoard (the home screen, "Top Shelf" and the app switcher); TVSystemUIService
// (angel) draws the system overlays (volume, Control Center). No sleepd, InputUI or nanoregistryd on tvOS.
// geod + mediaremoted (tvOS sdkcov round, on demand, both in Apple's tvOS simulator): without geod an app's MapKit
// retried com.apple.geod ~15000 times in one sdkcov run (and its SwiftUI Map built 19 views, Apple's 21); without
// mediaremoted NowPlaying's MediaSession.requestToBecomeApplicationPrimary() failed (internalFailure: no
// com.apple.mediaremoted.xpc). Both checked against Apple's tvOS 27.2 simulator (tests/apps/sdkcov/ref-mac.sh tvos).
// gamecontrollerd (on demand: an app's GameController looks it up): it turns host/indigohid's virtual gamepad (the
// simulator's "Gamepad", as Apple's tvOS SimulatorHID adds) into a GCController. Without it GCController.controllers()
// stayed empty where Apple's tvOS simulator lists that one controller.
// sdkcov P1: mediaremoted (on demand) on iOS, watchOS and visionOS too, as on tvOS above: NowPlaying's
// MediaSession.requestToBecomeApplicationPrimary() threw internalFailure without it, where Apple's iOS / watchOS / visionOS
// 27.2 simulators return (sdkcov func:NowPlaying.media-session-primary).
// sdkcov P5: healthd, geod and navd (on demand) on visionOS too, as on iOS / watchOS: HKHealthStore calls failed with
// NSCocoaErrorDomain 4099 (no com.apple.healthd.server) where Apple's visionOS 27.2 simulator answers HKError 5 / 4, and
// MapKit search / directions / geocoding / Look Around and CLGeocoder failed with GEOError -15 / kCLErrorDomain 2 (no geod)
// where Apple's answer (P5_Health.swift, P5_Location.swift).
// sdkcov P5: locationd (feature "location") on tvOS too, as on iOS / visionOS: CLLocationManager.locationServicesEnabled()
// was false and the app's authorization stayed notDetermined (x86sim privacy had no locationd to tell), where Apple's
// tvOS 27.2 simulator answers true / authorizedWhenInUse and delivers the simulated location (P5_Location.swift).
// sdkcov P1: assetsd (on demand, feature "photos") on tvOS and visionOS too, as in Apple's simulators: without it
// PHPhotoLibrary.performChanges failed with PHPhotosErrorDomain 3301 (operation interrupted) on tvOS, where Apple's
// tvOS 27.2 simulator creates and fetches the assets (sdkcov func:Photos.library-create-fetch-request).
// backgroundassets.user (on demand; tvOS since sdkcov P3, iOS and visionOS since r25: a diff of the runtimes' launchd
// jobs against these lists, by the Mach services public frameworks name): Background Assets' per-user daemon. With BAInitialDownloadRestrictions
// in the app (build.sh) BADownloadManager.fetchCurrentDownloads failed (Foundation._GenericObjCError 0) without it, where
// Apple's tvOS 27.2 simulator answers 0 downloads (More_tvOS.swift func:BackgroundAssets.asset-pack-manager-downloads).
// iOS / visionOS the same: fetchCurrentDownloads / scheduleDownload / cancel failed (_GenericObjCError 0, NSCocoaErrorDomain
// 4099) where Apple's iOS 27.2 simulator schedules, lists and cancels (P21_Gaps.swift download-manager-schedule-cancel).
const TV_UI: &str = "com.apple.installcoordinationd com.apple.backboardd com.apple.Pineboard com.apple.TextInput.kbd com.apple.homed
    com.apple.rapportd com.apple.locationd com.apple.FileCoordination com.apple.usernotificationsd com.apple.assistantd
    com.apple.TVSystemUIService com.apple.PosterBoard com.apple.campo com.apple.splashboardd com.apple.MediaRemoteUI
    com.apple.assetsubscriptiond com.apple.mobileassetd com.apple.tvremoted com.apple.CoreAuthentication.daemon
    com.apple.storekitd com.apple.voiced com.apple.accessibility.axassetsd com.apple.geod com.apple.mediaremoted
    com.apple.GameController.gamecontrollerd com.apple.assetsd com.apple.ctkd com.apple.syncdefaultsd
    com.apple.accountsd com.apple.amsaccountsd com.apple.devicecheckd com.apple.gamed com.apple.linkd
    com.apple.backgroundassets.user com.apple.videosubscriptionsd com.apple.managedconfiguration.profiled
    com.apple.akd com.apple.intelligencecontextd com.apple.audio.systemsoundserver-simd";
const TV_UI_SLIM: &str = "com.apple.backboardd com.apple.Pineboard com.apple.TextInput.kbd com.apple.FileCoordination";
// corespotlightd (watchOS, on demand, sdkcov P7): the watch's Spotlight index (com.apple.spotlight.IndexAgent; no
// searchd on watchOS). Intents keeps donated interactions there: without it INInteraction.delete(with:) /
// deleteAll failed (IntentsErrorDomain 1904 / 1902) and INRelevantShortcutStore.setRelevantShortcuts with
// CSIndexErrorDomain -1003, where Apple's watchOS 27.2 simulator deletes and stores them (P7 Intents checks).
// Inputs 2: watchgesturesd (on demand): the hand gestures (double tap, wrist flick) simhid's "gesture" hands to its
// WatchGesturesSimulatorServer, as Apple's watchOS SimulatorHID does; without it they did nothing.
// Platforms 1: watchOS. Carousel is watchOS's SpringBoard (the watch face, the app grid, notifications); the watch face
// itself comes from nanotimekitd. nanoregistryd (+ its launch helper) holds the pairing state, unpaired for a watch booted
// on its own. No PosterBoard on watchOS.
// Both: assetsubscriptiond (+ mobileassetd) as on iOS: it makes data/private/var/db/assetsubscriptiond, whose
// UAFAssetSubscriptions.db assistantd opened 100-400 times a boot without it (sqlite "unable to open database file").
// Watch: geod / navd / mapssyncd (on demand) as on iOS: without them the watch's Maps drew its empty grid, no tiles.
// All four platforms (iOS / tvOS since sdkcov P8, checked on Apple's iPad and tvOS 27.2 simulators; iOS also
// devicemanagementclient.managedappsd, as visionOS below): ctkd, syncdefaultsd, accountsd, amsaccountsd (on demand, ~20-50 MB each once looked up), all in
// Apple's simulator (ref-mac.sh watchos / xros, 27.2): without them TKTokenWatcher listed no tokens (Apple's: ctkd's
// com.apple.setoken + setoken:aks), NSUbiquitousKeyValueStore.synchronize() was false (com.apple.kvsd) and StoreKit's
// Storefront.current was nil (Apple's: USA 143441, from the simulator's local App Store sandbox account in accountsd).
// visionOS also: locationd (feature "location": CLLocationManager.locationServicesEnabled() was false, Apple's true),
// FileProvider (on demand: NSFileProviderManager answered NSCocoaErrorDomain 4099, no fileproviderd; Apple's
// NSFileProviderErrorDomain -2001) and devicemanagementclient.managedappsd (on demand: ManagedApp's configuration stream
// yielded nil at once for lack of it; Apple's yields nothing for an unmanaged app). With these ATTrackingManager's
// status read notDetermined (0) as on Apple's, not restricted (1).
// itunescloudd (on demand, pressured exit): watchOS MusicKit asks its cloud service status monitor
// (com.apple.itunescloudd.xpc) for the Apple Music privacy acknowledgement before anything else; without it
// MusicSubscription.current failed .permissionDenied (ICError -7010, no listener endpoint) where Apple's watchOS 27.2
// simulator answers .privacyAcknowledgementRequired (P1_Library.swift).
const WATCH_UI: &str = "com.apple.installcoordinationd com.apple.backboardd com.apple.Carousel com.apple.sleepd com.apple.TextInput.kbd
    com.apple.FileCoordination com.apple.usernotificationsd com.apple.assistantd com.apple.campo
    com.apple.splashboardd com.apple.nanoregistryd com.apple.nanoregistrylaunchd com.apple.nanotimekitd
    com.apple.carouselecomoded com.apple.assetsubscriptiond com.apple.mobileassetd com.apple.geod com.apple.navd
    com.apple.Maps.mapssyncd com.apple.CoreAuthentication.daemon com.apple.storekitd
    com.apple.quicklook.ThumbnailsAgent com.apple.voiced com.apple.accessibility.axassetsd com.apple.wcd
    com.apple.locationd com.apple.healthd com.apple.ctkd com.apple.syncdefaultsd com.apple.accountsd
    com.apple.amsaccountsd com.apple.watchgesturesd com.apple.devicecheckd com.apple.contactsd com.apple.calaccessd
    com.apple.remindd com.apple.mediaremoted com.apple.gamed com.apple.linkd
    com.apple.telephonyutilities.callservicesd com.apple.corespotlightd com.apple.itunescloudd com.apple.shazamd
    com.apple.akd com.apple.intelligencecontextd";
const WATCH_UI_SLIM: &str = "com.apple.backboardd com.apple.Carousel com.apple.TextInput.kbd com.apple.FileCoordination
    com.apple.nanoregistryd com.apple.nanotimekitd";
// Platforms 2: visionOS. SurfBoard is its SpringBoard; vhmdd (the simulator's virtual head-mounted display,
// com.apple.vhmdd-sim) and wakeboardd (the hmd presentable / post-process server) put the room on the screen;
// pointeruid is the look-and-pinch pointer. RealityEnvironment (a LaunchAngel) is the room itself and hosts
// com.apple.surfboard.environmentservice: without it SurfBoard aborted in -[SFBSEnvironmentService
// addEnvironmentsObserver:] ("Value for 'endpoint' was unexpectedly nil"). The rest as on iOS, including the on-demand
// services sdkcov needs (searchd + corespotlightservice, CoreAuthentication.daemon ... axassetsd, as above). chronod
// (WidgetCenter) stays the "widgets" feature as on iOS: on visionOS SurfBoard's RealityWidgets starts it at boot and it
// runs the room's widget extensions (Calendar, News, ...): ~350 MB.
// sdkcov gaps round: managedassetsd (on demand): visionOS locationd asks it for the app's in-use state
// (#MAIUA addInUseObserverWithAuditToken, Framework-InUseArbiter); without it every app stayed InUseLevel 0 and
// requestLocation / CLLocationUpdate.liveUpdates failed kCLErrorDenied although authorized when in use, where Apple's
// visionOS 27.2 simulator delivers the simulated location (P5_Location.swift). eligibilityd (runs at boot until it has
// written /var/db/eligibilityd/eligibility.plist, as in Apple's simulators: answers forced "Simulator"): without that file
// GMAvailabilityWrapper.isDeviceEligible was false, kbd's DataDeliveryServices skipped "prewarm-embedding-assets" (no
// UAF com.apple.linguisticdata subscription, no mBERT asset) and NLContextualEmbedding.hasAvailableAssets stayed false
// where Apple's visionOS simulator downloads the asset and answers true (P7_ML.swift).
// webbookmarksd (on demand): SSReadingList's WebBookmarksXPCConnection to com.apple.WebBookmarks.webbookmarksd was
// invalidated without it, and the invalidation handler clearing the connection raced -addReadingListItemWithURL:,
// which then built its message from a nil connection: libxpc "XPC API Misuse" killed the app in about half the runs
// (func:SafariServices.reading-list-add-xros; Apple's visionOS simulator runs the daemon).
// medialibraryd (on demand, as on iOS above): without it an app's MPMediaQuery opened the never-created music library
// database and died (ML3DatabaseException "no such table: _MLDatabaseProperties"; func:MediaPlayer.library-authorized-queries).
// biomed (on demand, as on iOS above): without it RelevantEntities.updateEntities failed com.apple.CascadeSets.Set 3 here
// too, where Apple's visionOS simulator takes them (idle ~115 MB RSS, 44 MB anonymous, no CPU).
// RAM 14: togetherd (visionOS only, on demand, as in Apple's simulator): SharePlay's daemon. Without it callservicesd's
// CopresenceUtilities XPCSession to com.apple.togetherd was cancelled at once and re-activated, forever: ~100% CPU and
// ~300 MB of file pages (a busy process never gets the idle file trim) on an idle Vision Pro. (FaceTimeSupportService,
// which callservicesd also asks for, ran the same loop on togetherd and leaked ~40 MB/s.)
const XR_UI: &str = "com.apple.togetherd com.apple.installcoordinationd com.apple.backboardd com.apple.SurfBoard com.apple.vhmdd
    com.apple.wakeboardd com.apple.homed com.apple.rapportd com.apple.healthd com.apple.geod com.apple.navd
    com.apple.RealityEnvironment com.apple.PointerUI.pointeruid com.apple.sleepd com.apple.TextInput.kbd
    com.apple.FileCoordination com.apple.usernotificationsd com.apple.assistantd com.apple.splashboardd
    com.apple.assetsubscriptiond com.apple.mobileassetd com.apple.searchd com.apple.corespotlightservice
    com.apple.CoreAuthentication.daemon com.apple.storekitd com.apple.quicklook.ThumbnailsAgent
    com.apple.midiserver-sim com.apple.pasteboard.pasted com.apple.wcd com.apple.voiced
    com.apple.accessibility.axassetsd com.apple.ctkd com.apple.syncdefaultsd com.apple.accountsd
    com.apple.amsaccountsd com.apple.locationd com.apple.FileProvider com.apple.revisiond
    com.apple.devicemanagementclient.managedappsd com.apple.GameController.gamecontrollerd
    com.apple.LocalAuthenticationUIService com.apple.devicecheckd
    com.apple.AuthenticationServicesCore.AuthenticationServicesAgent com.apple.contactsd com.apple.calaccessd
    com.apple.remindd com.apple.assetsd com.apple.mediaremoted com.apple.gamed com.apple.gamesaved com.apple.linkd
    com.apple.mediaanalysisd com.apple.mediaanalysisd.service com.apple.siriactionsd com.apple.managedassetsd
    com.apple.eligibilityd com.apple.telephonyutilities.callservicesd com.apple.videosubscriptionsd
    com.apple.shazamd com.apple.WebBookmarks.webbookmarksd com.apple.medialibraryd com.apple.backgroundassets.user
    com.apple.itunescloudd com.apple.biomed com.apple.akd com.apple.intelligencecontextd com.apple.ShortcutsUI";
const XR_UI_SLIM: &str = "com.apple.backboardd com.apple.SurfBoard com.apple.vhmdd com.apple.wakeboardd com.apple.RealityEnvironment
    com.apple.TextInput.kbd com.apple.FileCoordination";
// No fpsim2host on tvOS / watchOS: their FileProvider has no FPSimulatorSupportInterface (no Files app), so it exited 1
// at every boot. visionOS's has it, and fileproviderd needs the sim2host service there too: without it every sim2host
// call failed and an app's replicated FileProvider domain could not even be added ("cannotSetXattr" for its
// com.apple.file-provider-domain-id, POSIX 22; tests/apps/sdkcov func:FileProvider.replicated-extension-domain).

/// The job list of a profile (A64_JOBS) on a platform, our own jobs last
pub fn list(platform: &str, hostdir: &str, profile: &str, fm: bool, hid: bool) -> Vec<String> {
    let (ui, slim, full) = match platform {
        "tvos" => (TV_UI, TV_UI_SLIM, ""),
        "watchos" => (WATCH_UI, WATCH_UI_SLIM, ""),
        "xros" => (XR_UI, XR_UI_SLIM, ""),
        _ => (UI, UI_SLIM, FULL_UI),
    };
    let sets: &[&str] = match profile {
        "min" => &[MIN],
        "slim" => &[MIN, slim],
        "full" => &[MIN, ui, full],
        _ => &[MIN, ui],
    };
    sets.iter().flat_map(|s| s.split_whitespace().map(str::to_string)).chain(ours(platform, hostdir, fm, hid)).collect()
}

/// Leaves a job out, as a label or a label=program entry
pub fn drop(jobs: &mut Vec<String>, label: &str) {
    jobs.retain(|j| j != label && !j.strip_prefix(label).is_some_and(|r| r.starts_with('=')));
}

/// Platforms 1: the shared lists name iOS jobs a tvOS / watchOS / visionOS runtime doesn't ship (cfprefsd's system
/// daemon, containermanagerd.system, fontservicesd, appprotectiond, ...): those are left out there. Returns them.
pub fn keep_shipped(jobs: &mut Vec<String>, runtime: &Path) -> Vec<String> {
    const DIRS: [&str; 5] =
        ["System/Library/LaunchDaemons", "System/Library/LaunchAngels", "Developer/Library/LaunchDaemons", "System/Library/NanoLaunchDaemons", "System/Library/NanoLaunchDaemonsAltAccount"];
    let (keep, gone): (Vec<String>, Vec<String>) = jobs.drain(..).partition(|j| j.contains('=') || DIRS.iter().any(|d| runtime.join(d).join(format!("{j}.plist")).is_file()));
    *jobs = keep;
    gone
}

/// What the device's feature toggles (<device>/features.json over features-def.json's defaults) change in a boot. A
/// job is left out only when every feature listing it is off; boot-critical jobs are never listed. Applied at boot.
#[derive(Debug, Default, PartialEq)]
pub struct Features {
    pub drop: Vec<String>,
    pub add: Vec<String>,
    pub park: Vec<String>,
    pub unpark: Vec<String>,
    pub keep_widgets: bool,
    /// the features set otherwise than their defaults
    pub changed: Vec<String>,
    /// the wallpaper runs this boot although off (below)
    pub wallpaper_once: bool,
}

pub fn features(dev: &Path) -> Features {
    let defs = &crate::features::defs().features;
    let prof = crate::features::load(dev);
    let mut on: std::collections::HashMap<&str, bool> = defs.iter().map(|f| (f.id.as_str(), prof.enabled(&f.id))).collect();
    // RAM 15: with the wallpaper off SpringBoard shows the poster's saved snapshot (RuntimeSnapshot-<hardware id>-home),
    // which PosterKit keys by the screen. A phone made from another model's data (every new phone copies the main
    // phone's) has none for its own screen and its home was black. Such a boot runs the wallpaper's jobs once:
    // PosterBoard renders and saves this screen's snapshot, later boots find it and stay without.
    let once = on.get("wallpaper") == Some(&false) && !has_snapshot(dev);
    if once {
        on.insert("wallpaper", true);
    }
    let is = |f: &crate::features::Feature| on[f.id.as_str()];
    let all = |on_: bool, pick: fn(&crate::features::Feature) -> &Vec<String>| -> Vec<String> { defs.iter().filter(|f| is(f) == on_).flat_map(|f| pick(f).iter().cloned()).collect() };
    let keep = all(true, |f| &f.jobs);
    let mut drop: Vec<String> = all(false, |f| &f.jobs).into_iter().filter(|j| !keep.contains(j)).collect();
    drop.sort();
    drop.dedup();
    Features {
        drop,
        add: all(true, |f| &f.add_jobs),
        park: all(false, |f| &f.park),
        unpark: all(true, |f| &f.unpark),
        keep_widgets: defs.iter().any(|f| is(f) && f.keep_widgets),
        changed: defs.iter().filter(|f| is(f) != f.default && !(once && f.id == "wallpaper")).map(|f| f.id.clone()).collect(),
        wallpaper_once: once,
    }
}

/// The device has a home-screen poster snapshot for its own screen (either orientation), or its screen is unknown
fn has_snapshot(dev: &Path) -> bool {
    let env = std::fs::read_to_string(dev.join("sim.env")).unwrap_or_default();
    let px = |k: &str| env.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')?.trim().parse::<f64>().ok()).map(|v| v as i64);
    let (Some(w), Some(h)) = (px("SIMULATOR_MAINSCREEN_WIDTH"), px("SIMULATOR_MAINSCREEN_HEIGHT")) else { return true };
    // PRBPosterExtensionDataStore/*/Extensions/*/configurations/*/versions/*/RuntimeSnapshotMetadata-*-home.plist
    let mut dirs = vec![dev.join("data/Library/Application Support/PRBPosterExtensionDataStore")];
    for step in ["*", "Extensions", "*", "configurations", "*", "versions", "*"] {
        dirs = dirs.iter().flat_map(|d| if step == "*" { std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect() } else { vec![d.join(step)] }).collect();
    }
    dirs.iter().flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten()).any(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        if !(n.starts_with("RuntimeSnapshotMetadata-") && n.ends_with("-home.plist")) {
            return false;
        }
        let Some(md) = crate::mksimdevice::read_dict(&e.path()) else { return false };
        let size = md.get("PUIPosterSnapshotBundleInfoKeyAssetSize").and_then(plist::Value::as_string).unwrap_or("");
        let sc = md.get("PUIPosterSnapshotBundleInfoKeyScale").and_then(|v| v.as_real().or(v.as_signed_integer().map(|i| i as f64))).unwrap_or(1.0);
        let v: Vec<f64> = size.trim_matches(|c| c == '{' || c == '}').split(',').filter_map(|x| x.trim().parse().ok()).collect();
        let s = v.iter().map(|x| (x * sc).round() as i64).collect::<Vec<_>>();
        s == [w, h] || s == [h, w]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_drops() {
        let mut j = list("tvos", "arm64-tvos", "slim", false, true);
        assert!(MIN.split_whitespace().zip(&j).all(|(a, b)| a == b));
        assert!(j.contains(&"com.apple.Pineboard".into()) && !j.iter().any(|x| x.starts_with("com.x86sim.nisimhost")));
        assert_eq!(j.last().unwrap(), "com.x86sim.indigohid=host/indigohid/arm64-tvos/indigohid|mach:IndigoHIDRegistrationPort|mach:com.x86sim.indigohid.port");
        drop(&mut j, "com.x86sim.openurl");
        drop(&mut j, "com.apple.backboardd");
        assert!(!j.iter().any(|x| x.starts_with("com.x86sim.openurl") || x == "com.apple.backboardd"));
        let ios = list("ios", "arm64", "full", true, false);
        assert!(ios.contains(&"com.apple.chronod".into()) && ios.contains(&"com.apple.dasd".into()));
        assert!(ios.contains(&"com.x86sim.bluetoothsim=host/bluetoothsim/arm64/bluetoothsim|mach:com.apple.server.bluetooth.le.att.xpc".into()));
        assert!(!j.iter().any(|x| x.starts_with("com.x86sim.bluetoothsim")));
        // #233: BackgroundShortcutRunner's progress UI (com.apple.shortcuts.view-service), else a shortcut never runs
        for p in ["ios", "xros"] {
            assert!(list(p, "arm64", "std", false, false).contains(&"com.apple.ShortcutsUI".into()), "{p}");
        }
        assert!(!list("tvos", "arm64-tvos", "std", false, false).contains(&"com.apple.ShortcutsUI".into()));
        // system sounds, notification sounds: AudioToolbox's system sound server, on iOS as on tvOS
        for p in ["ios", "tvos"] {
            assert!(list(p, "arm64", "std", false, false).contains(&"com.apple.audio.systemsoundserver-simd".into()), "{p}");
        }
    }

    /// #308: what the lean feature set leaves out of a boot, and what it keeps on purpose
    #[test]
    fn lean_drops() {
        let dev = std::env::temp_dir().join(format!("x86sim-jobs-lean-{}", std::process::id()));
        std::fs::create_dir_all(&dev).unwrap();
        crate::features::apply_preset(&dev, "lean").unwrap();
        let f = features(&dev);
        for j in ["com.apple.homed", "com.apple.gamed", "com.apple.managedappdistributiond", "com.apple.PosterBoard", "com.apple.campo"] {
            assert!(f.drop.contains(&j.to_string()), "{j} {:?}", f.drop);
        }
        // assistantd: the keyboard's (dictation availability); searchd: Files' (still on); sharingd, iconservicesagent,
        // diagnosticd: no feature's
        for j in ["com.apple.assistantd", "com.apple.searchd", "com.apple.sharingd", "com.apple.iconservices.iconservicesagent", "com.apple.diagnosticd"] {
            assert!(!f.drop.contains(&j.to_string()), "{j}");
        }
        assert_eq!(crate::features::preset_of(&crate::features::load(&dev)).as_deref(), Some("lean"));
        // the defaults (full) keep all three
        crate::features::apply_preset(&dev, "full").unwrap();
        assert!(!features(&dev).drop.iter().any(|j| j == "com.apple.homed" || j == "com.apple.gamed" || j == "com.apple.managedappdistributiond"));
        std::fs::remove_dir_all(&dev).unwrap();
    }
}
