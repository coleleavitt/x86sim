//! NFC tag reading with virtual tags for a device's apps (x86sim nfc; libsimshim's simshim_nfc.c,
//! docs/protocols/NFC.md). The simulator's CoreNFC is a stub that has no NFC; with the device feature "nfc" (off by
//! default, as Apple's simulators have none) libsimshim fills it in for third-party apps, and their reader sessions find
//! the tap written here: <device>/data/x86sim-nfc/tap.json, an NDEF message (records made from JSON, or raw NDEF
//! bytes) on a tag of a kind (MIFARE, ISO 7816, ISO 15693, FeliCa) with an identifier, writable or read-only, held to
//! the phone for a few seconds. The app that read it answers in tap.ack; what apps did is in log.jsonl.
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// NFC Forum URI record prefixes (RTD URI 1.0), by code
#[rustfmt::skip]
const URI_PREFIXES: [&str; 36] = [
    "", "http://www.", "https://www.", "http://", "https://", "tel:", "mailto:", "ftp://anonymous:anonymous@", "ftp://ftp.", "ftps://", "sftp://", "smb://",
    "nfs://", "ftp://", "dav://", "news:", "telnet://", "imap:", "rtsp://", "urn:", "pop:", "sip:", "sips:", "tftp:", "btspp://", "btl2cap://", "btgoep://",
    "tcpobex://", "irdaobex://", "file://", "urn:epc:id:", "urn:epc:tag:", "urn:epc:pat:", "urn:epc:raw:", "urn:epc:", "urn:nfc:",
];

/// The folder apps read (`X86SIM_NFC_DIR` inside the device)
pub fn dir(dev: &Path) -> PathBuf {
    dev.join("data/x86sim-nfc")
}

/// What apps did, one JSON object per line (written by libsimshim)
pub fn log(dev: &Path) -> PathBuf {
    dir(dev).join("log.jsonl")
}

/// Whether the device has NFC: its feature "nfc" (features-def.json), which mksimdevice applies at the next start
pub fn enabled(dev: &Path) -> bool {
    crate::features::load(dev).enabled("nfc")
}

/// Turns the feature on or off, from the device's next start; whether that changed it
pub fn set(dev: &Path, on: bool) -> Result<bool> {
    if enabled(dev) == on {
        return Ok(false);
    }
    crate::features::set(dev, "nfc", on)?;
    Ok(true)
}

/// One NDEF record: its type name format (0-6), type, identifier and payload
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub tnf: u8,
    pub ty: Vec<u8>,
    pub id: Vec<u8>,
    pub payload: Vec<u8>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s: String = s.trim_start_matches("0x").chars().filter(|c| !c.is_whitespace() && *c != ':').collect();
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len() / 2).map(|i| u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()).collect()
}

/// A payload value: hex, {"text": ...} (UTF-8), {"hex": ...}, {"base64": ...}
fn bytes(v: &Value) -> Result<Vec<u8>, String> {
    use base64::Engine;
    match v {
        Value::Null => Ok(vec![]),
        Value::String(s) => unhex(s).ok_or(format!("{s:?}: hex, or {{\"text\": ...}}")),
        Value::Object(o) if o.contains_key("text") => Ok(o["text"].as_str().unwrap_or_default().as_bytes().to_vec()),
        Value::Object(o) if o.contains_key("hex") => unhex(o["hex"].as_str().unwrap_or_default()).ok_or("bad hex".into()),
        Value::Object(o) if o.contains_key("base64") => base64::engine::general_purpose::STANDARD.decode(o["base64"].as_str().unwrap_or_default()).map_err(|e| e.to_string()),
        v => Err(format!("{v}: hex, or {{\"text\": ...}}")),
    }
}

/// One record of a tap file: {"uri"}, {"text", "locale"}, {"mime", "payload"}, {"external", "payload"}, or raw
/// {"tnf", "type" | "typeHex", "id", "payload"}
pub fn record(r: &Value) -> Result<Record, String> {
    let id = bytes(r.get("id").unwrap_or(&Value::Null))?;
    if let Some(u) = r["uri"].as_str() {
        // the longest prefix with a code; the rest of the URI follows it
        let (code, p) = URI_PREFIXES.iter().enumerate().skip(1).filter(|(_, p)| u.starts_with(*p)).max_by_key(|(_, p)| p.len()).map_or((0, ""), |(i, p)| (i, *p));
        let payload = [&[code as u8][..], &u.as_bytes()[p.len()..]].concat();
        return Ok(Record { tnf: 1, ty: b"U".to_vec(), id, payload });
    }
    if let Some(t) = r["text"].as_str() {
        let lang = r["locale"].as_str().unwrap_or("en");
        if lang.len() > 63 {
            return Err(format!("locale {lang:?}: at most 63 bytes"));
        }
        let payload = [&[lang.len() as u8][..], lang.as_bytes(), t.as_bytes()].concat();
        return Ok(Record { tnf: 1, ty: b"T".to_vec(), id, payload });
    }
    let payload = bytes(r.get("payload").unwrap_or(&Value::Null))?;
    if let Some(m) = r["mime"].as_str() {
        return Ok(Record { tnf: 2, ty: m.as_bytes().to_vec(), id, payload });
    }
    if let Some(x) = r["external"].as_str() {
        return Ok(Record { tnf: 4, ty: x.as_bytes().to_vec(), id, payload });
    }
    let tnf = r["tnf"].as_u64().filter(|t| *t <= 6).ok_or(format!("record {r}: uri, text, mime, external, or tnf (0-6) with type and payload"))? as u8;
    let ty = match (r["type"].as_str(), r["typeHex"].as_str()) {
        (Some(t), _) => t.as_bytes().to_vec(),
        (None, Some(h)) => unhex(h).ok_or("bad typeHex")?,
        _ => vec![],
    };
    Ok(Record { tnf, ty, id, payload })
}

/// A raw NDEF message's records (chunked records joined)
pub fn parse_ndef(b: &[u8]) -> Result<Vec<Record>, String> {
    let mut out: Vec<Record> = vec![];
    let (mut i, mut chunking) = (0usize, false);
    let take = |i: &mut usize, n: usize| -> Result<&[u8], String> {
        let v = b.get(*i..*i + n).ok_or("a record runs past the end")?;
        *i += n;
        Ok(v)
    };
    while i < b.len() {
        let h = b[i];
        i += 1;
        let (short, has_id, chunk, tnf) = (h & 0x10 != 0, h & 0x08 != 0, h & 0x20 != 0, h & 0x07);
        let type_len = take(&mut i, 1)?[0] as usize;
        let payload_len = if short { take(&mut i, 1)?[0] as usize } else { u32::from_be_bytes(take(&mut i, 4)?.try_into().unwrap_or_default()) as usize };
        let id_len = if has_id { take(&mut i, 1)?[0] as usize } else { 0 };
        let ty = take(&mut i, type_len)?.to_vec();
        let id = take(&mut i, id_len)?.to_vec();
        let payload = take(&mut i, payload_len)?;
        match out.last_mut() {
            Some(last) if chunking && tnf == 6 => last.payload.extend_from_slice(payload),
            _ => out.push(Record { tnf, ty, id, payload: payload.to_vec() }),
        }
        chunking = chunk;
        if h & 0x40 != 0 {
            break; // ME: the message's last record
        }
    }
    if out.is_empty() {
        return Err("no NDEF records".into());
    }
    Ok(out)
}

/// What the command line says about the tag, over the tap file's "tag"
#[derive(Debug, Default)]
pub struct TagArgs {
    pub kind: Option<String>,
    pub uid: Option<String>,
    pub read_only: bool,
}

/// The tap as the phone reads it (tap.json): `text` is a tap file (JSON, or an NDEF message as bytes or hex),
/// held to the phone from `t` (seconds since 1970) for `secs`
pub fn tap_json(text: &[u8], tag_args: &TagArgs, t: f64, secs: f64) -> Result<Value, String> {
    let s = std::str::from_utf8(text).unwrap_or("").trim();
    let (records, tag) = if s.starts_with('{') || s.starts_with('[') {
        let v: Value = serde_json::from_str(s).map_err(|e| e.to_string())?;
        let rs = if v.is_array() { &v } else { &v["records"] };
        let rs = rs.as_array().ok_or("no \"records\"")?.iter().map(record).collect::<Result<Vec<_>, _>>()?;
        (rs, v.get("tag").cloned().unwrap_or(Value::Null))
    } else if !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit() || c.is_whitespace()) {
        (parse_ndef(&unhex(s).ok_or("an odd number of hex digits")?)?, Value::Null)
    } else {
        (parse_ndef(text)?, Value::Null)
    };
    let kind = tag_args.kind.clone().or_else(|| tag["type"].as_str().map(str::to_string)).unwrap_or("miFare".into());
    // NFTag's type and technology as nfcd numbers them (-[NFCTagReaderSession didDetectTags:connectedTagIndex:] picks
    // the tag class by them)
    let (ty, tech) = match kind.as_str() {
        "miFare" | "mifare" => (9, 1),
        "iso7816" => (3, 1),
        "iso15693" => (8, 4),
        "feliCa" | "felica" => (7, 3),
        k => return Err(format!("tag {k}: miFare, iso7816, iso15693 or feliCa")),
    };
    // a 7-byte NXP-style UID (04 ...) unless one is given
    let uid = tag_args.uid.clone().or_else(|| tag["identifier"].as_str().map(str::to_string)).unwrap_or_else(|| format!("04{:012x}", (t * 1e6) as u64 & 0xffff_ffff_ffff));
    let uid = unhex(&uid).filter(|u| !u.is_empty()).ok_or(format!("identifier {uid}: hex"))?;
    let read_only = tag_args.read_only || tag["readOnly"] == true;
    Ok(json!({
        // microseconds: exact in a double, and in the guest's NSNumber
        "seq": (t * 1e6) as u64, "t": t, "until": t + secs,
        "tag": { "kind": kind, "type": ty, "technology": tech, "identifier": hex(&uid), "ndef": if read_only { 3 } else { 2 }, "capacity": tag["capacity"].as_u64().unwrap_or(868) },
        "records": records.iter().map(|r| json!({ "tnf": r.tnf, "type": hex(&r.ty), "id": hex(&r.id), "payload": hex(&r.payload) })).collect::<Vec<_>>(),
    }))
}

/// Holds a tap (tap_json) to the phone: tap.json, written whole (a rename), then up to its time for the app that read it
/// (tap.ack with its seq). That app's answer {seq, app, pid, session}, or None when no app's session was reading.
pub fn tap(dev: &Path, tap: &Value) -> Result<Option<Value>> {
    let d = dir(dev);
    std::fs::create_dir_all(&d).with_context(|| d.display().to_string())?;
    let _ = std::fs::remove_file(d.join("tap.ack"));
    let tmp = d.join("tap.json.new");
    std::fs::write(&tmp, serde_json::to_vec(tap)?).with_context(|| tmp.display().to_string())?;
    std::fs::rename(&tmp, d.join("tap.json"))?;
    let secs = (tap["until"].as_f64().unwrap_or(0.0) - tap["t"].as_f64().unwrap_or(0.0)).max(0.0);
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs_f64(secs) {
        let ack = std::fs::read(d.join("tap.ack")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if let Some(a) = ack.filter(|a| a["seq"] == tap["seq"]) {
            return Ok(Some(a));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(None)
}

/// The app that read the last tap, if one did
pub fn last_read(dev: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(dir(dev).join("tap.ack")).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(tnf: u8, ty: &[u8], payload: &[u8]) -> Record {
        Record { tnf, ty: ty.to_vec(), id: vec![], payload: payload.to_vec() }
    }

    #[test]
    fn records() {
        assert_eq!(record(&json!({ "uri": "https://example.com/a" })).unwrap(), rec(1, b"U", b"\x04example.com/a"));
        assert_eq!(record(&json!({ "uri": "https://www.x86sim.dev" })).unwrap().payload[0], 2);
        assert_eq!(record(&json!({ "uri": "geo:1,2" })).unwrap().payload, b"\x00geo:1,2");
        assert_eq!(record(&json!({ "text": "Hi", "locale": "en" })).unwrap().payload, b"\x02enHi");
        assert_eq!(record(&json!({ "mime": "text/plain", "payload": { "text": "x" } })).unwrap(), rec(2, b"text/plain", b"x"));
        assert_eq!(record(&json!({ "external": "x86sim.dev:t", "payload": { "base64": "AQI=" } })).unwrap(), rec(4, b"x86sim.dev:t", &[1, 2]));
        assert_eq!(record(&json!({ "tnf": 1, "typeHex": "55", "id": "01", "payload": "0061" })).unwrap().id, vec![1]);
        assert!(record(&json!({ "payload": "00" })).is_err());
        assert!(record(&json!({ "tnf": 7 })).is_err());
        assert!(record(&json!({ "mime": "a/b", "payload": "abc" })).is_err());
    }

    #[test]
    fn raw_ndef() {
        // one short URI record (MB|ME|SR, TNF 1), then a two-record message
        let one = unhex("d1010c55046578616d706c652e636f6d").unwrap();
        assert_eq!(parse_ndef(&one).unwrap(), vec![rec(1, b"U", b"\x04example.com")]);
        let two = unhex("91010655046162632e645101055402656e6869").unwrap();
        let r = parse_ndef(&two).unwrap();
        assert_eq!((r.len(), &r[1]), (2, &rec(1, b"T", b"\x02enhi")));
        // a chunked record: its payload in two chunks (CF, then TNF 6 "unchanged")
        let chunked = unhex("b20302612f6278795600027a77").unwrap();
        assert_eq!(parse_ndef(&chunked).unwrap(), vec![rec(2, b"a/b", b"xyzw")]);
        assert!(parse_ndef(&unhex("d1010c55").unwrap()).is_err());
        assert!(parse_ndef(&[]).is_err());
    }

    #[test]
    fn taps() {
        let t = tap_json(br#"{"records": [{"uri": "https://example.com"}], "tag": {"type": "iso7816", "identifier": "0102"}}"#, &TagArgs::default(), 100.0, 3.0).unwrap();
        assert_eq!((t["tag"]["type"].as_u64(), t["tag"]["identifier"].as_str(), t["until"].as_f64(), t["records"][0]["type"].as_str()), (Some(3), Some("0102"), Some(103.0), Some("55")));
        assert_eq!(t["seq"].as_u64(), Some(100_000_000));
        let args = TagArgs { kind: Some("feliCa".into()), uid: Some("AA:BB".into()), read_only: true };
        let t = tap_json(b"d1010c55046578616d706c652e636f6d", &args, 1.0, 3.0).unwrap();
        assert_eq!((t["tag"]["technology"].as_u64(), t["tag"]["identifier"].as_str(), t["tag"]["ndef"].as_u64()), (Some(3), Some("aabb"), Some(3)));
        assert!(tap_json(b"[]", &TagArgs { kind: Some("nfcB".into()), ..TagArgs::default() }, 1.0, 3.0).is_err());
        assert!(tap_json(b"{}", &TagArgs::default(), 1.0, 3.0).is_err());
    }
}
