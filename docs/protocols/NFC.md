# NFC with virtual tags

Apple's simulators have no NFC: `NFCNDEFReaderSession.readingAvailable` is false and a session can't begin. x86Sim can
give a device NFC reading with virtual tags, so an app's CoreNFC code (begin, didBecomeActive, didDetectNDEFs, or a tag
it connects to, asks the NDEF status of, reads and writes, invalidation) runs as on an iPhone. It is the device feature
`nfc`, off by default (`x86sim nfc on`, the hub's features or `x86sim aot features set nfc on`; from the device's next
start). Guest side `host/simshim/compat/simshim_nfc.c` (part of libsimshim); host side `x86sim nfc`
(`tools/launcher/core/src/nfc.rs`, the CLI in `bin/ctl_parts/nfc.rs`). iOS only (CoreNFC is iOS's).

## What the runtime has

The simulator's CoreNFC is a stub, as decompiled from the iOS 27.2 runtime (CoreNFC is not in its dyld cache):

- `+[NFCReaderSession featureAvailable:]` returns NO, so every `readingAvailable` is false;
- `-[NFCReaderSession initWithDelegate:sessionDelegateType:sessionType:pollConfig:queue:]` logs "Platform not supported"
  and returns nil (the Swift initializers that go through it get a nil session);
- `-beginSessionWithConfig:` invalidates at once, `-invalidateSessionWithReason:` does nothing;
- the Swift overlay's `NFCTagReaderSession.init(pollingOption:delegate:queue:)` logs "Platform not support" and returns
  nil without calling Objective-C;
- no nfcd (`com.apple.nfcd.service.corenfc`), and no scan sheet: NearFieldPrivateServices has no binary and its
  `XPCServices/NFUIService.xpc` is an empty directory.

The rest is real: the session subclasses' delivery (`-[NFCNDEFReaderSession
didDetectNDEFMessages:fromTags:connectedTagIndex:updateUICallback:]`, `-[NFCTagReaderSession
didDetectTags:connectedTagIndex:]`), the delegate callbacks, invalidation, the tag classes (NFCNDEFTag, NFCMiFareTag,
NFCISO7816Tag, NFCFeliCaTag, NFCISO15693Tag) and the tag operations, which go to nfcd through the session's `_proxy`.

## What libsimshim does

With the feature on, mksimdevice sets `X86SIM_NFC_DIR` (`<device>/data/x86sim-nfc` as the guest sees it) for the
device's processes. libsimshim acts only in a third-party app or extension (its executable under
`.../Containers/Bundle/Application/`, as simmotion and network capture) that has CoreNFC: at launch (an app that uses
CoreNFC links it), or right after the `dlopen` that brought it. System processes that load CoreNFC keep Apple's
simulator behaviour. Then:

- `featureAvailable:` answers YES;
- the session init sets the session up as a phone's: delegate (weak), delegate and session type, poll config, the
  delegate queue (the app's, or a serial one) behind a start group that `-_resumeDelegateQueue` opens, a session queue,
  registration with `NFCHardwareManager` (`_queueSession:`: the key is the session id tags find it by), and a stand-in
  for the nfcd connection (`X86SimNFCD`) as `_proxy`;
- `beginSessionWithConfig:` makes the session active (`readerSessionDidBecomeActive:`) and starts looking for a tap
  every 0.25 s; `invalidateSessionWithReason:` invalidates with that code (204 after the first read when asked);
- a tap is delivered on the session queue through the real delivery methods with a stand-in tag (`X86SimNFTag`: the
  type, technology, identifier and NDEF state nfcd's tags have). `X86SimNFCD` answers connect, NDEF status and
  capacity, read, write (the written message is what the next read gives, and is logged), presence, disconnect;
  `transceive` answers no data.

## Files

`<device>/data/x86sim-nfc/` (made by the boot when the feature is on):

```
tap.json     the tag being held to the phone (x86sim nfc tap): {seq, t, until, tag: {kind, type, technology, identifier,
             ndef, capacity}, records: [{tnf, type, id, payload} (hex)]}; written whole (a rename)
tap.ack      {seq, app, pid, session}: the app that read it
log.jsonl    {t, pid, app, event, session, ...}: ready, session-created, session-active, tap, connect, ndef-status,
             ndef-read, ndef-write (with the records), transceive (the command), tag-selector (an NFTag method the
             stand-in tag lacks, answered 0), session-invalidated (code). At most 1 MB: then it starts over
```

A tap is read by the session active when it is written, while `until` (default 3 s) has not passed: one tap, one read,
as holding a tag to a phone. `seq` is `t` in microseconds; a session reads each seq once.

## Tap files

JSON, `{"records": [...], "tag": {...}}` or just the records array. A record is `{"uri": "https://..."}` (an NFC Forum
URI record, prefix code chosen), `{"text": "...", "locale": "en"}`, `{"mime": "type/subtype", "payload": V}`,
`{"external": "domain:type", "payload": V}`, or raw `{"tnf": 0-6, "type": "U" | "typeHex": "55", "id": V, "payload": V}`;
V is hex, `{"text": ...}`, `{"hex": ...}` or `{"base64": ...}`. The tag: `type` `miFare` (default), `iso7816`,
`iso15693` or `feliCa`; `identifier` (hex); `readOnly`; `capacity` (868). A file that isn't JSON is a raw NDEF message
(bytes, or hex text; chunked records are joined). `x86sim nfc tap`'s `--tag`, `--uid` and `--read-only` override the
file's tag.

```json
{"records": [{"uri": "https://x86sim.dev/hello"}, {"text": "Hello from x86Sim", "locale": "en"},
             {"mime": "application/json", "payload": {"text": "{\"id\": 7}"}}],
 "tag": {"type": "miFare", "identifier": "04a1b2c3d4e5f6"}}
```

## Not done

- Swift's `NFCTagReaderSession(pollingOption:delegate:queue:)` (the overlay's initializer is a stub, above): Swift apps
  reach tags through `NFCNDEFReaderSession` and `readerSession(_:didDetect tags:)`; Objective-C apps'
  `NFCTagReaderSession` works (each of the four tag kinds).
- A scan sheet (the runtime has none to show).
- Tag memory and applets: `transceive` answers no data, so an ISO 7816 APDU ends in NFCError 102 ("Tag response
  error"), and MIFARE, FeliCa and ISO 15693 commands get empty answers.
- VAS, payment and card sessions.
