//! x86sim mcp: the device services simctl offers besides apps and the screen: simulated location, app permissions
//! (privacy), remote notifications (push) and the Photos library (addmedia). Kept apart from mcp.rs's own tools so
//! the two merge easily; mcp.rs adds `tools()` to its list and asks `call()` first.
//! Each calls x86sim_core::simctl, as the CLI's commands of the same names (x86sim ctl simctl) do.
use serde_json::{json, Value};
use x86sim_core::instance;
use x86sim_core::simctl::{self as sc, Dev, Location};

/// simctl privacy's services
pub const PRIVACY_SERVICES: &[&str] = sc::PRIVACY_SERVICES;

pub fn tools(phone: &Value) -> Vec<Value> {
    vec![
        json!({"name": "sim_location", "description": "The device's simulated location (as simctl location; Core Location apps such as Maps see it): set (lat, lon), clear (back to none), list (the built-in scenarios), scenario (run one by name, e.g. \"City Run\", \"Freeway Drive\"), route (move along waypoints [[lat, lon], ...] at speed m/s, default 20, updating every interval s or every distance m).",
               "inputSchema": {"type": "object", "properties": {"phone": phone, "action": {"type": "string", "enum": ["set", "clear", "list", "scenario", "route"]},
                   "lat": {"type": "number", "minimum": -90, "maximum": 90}, "lon": {"type": "number", "minimum": -180, "maximum": 180}, "name": {"type": "string", "description": "scenario name (action scenario)"},
                   "points": {"type": "array", "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}, "description": "waypoints [[lat, lon], ...] (action route, at least two)"},
                   "speed": {"type": "number"}, "interval": {"type": "number"}, "distance": {"type": "number"}}, "required": ["action"]}}),
        json!({"name": "sim_privacy", "description": "Grant, revoke or reset an app's permission without the system prompt (as simctl privacy): grant before the app asks and it never shows the alert. reset without bundle_id resets the service for every app.",
               "inputSchema": {"type": "object", "properties": {"phone": phone, "action": {"type": "string", "enum": ["grant", "revoke", "reset"]}, "service": {"type": "string", "enum": PRIVACY_SERVICES},
                   "bundle_id": {"type": "string"}}, "required": ["action", "service"]}}),
        json!({"name": "sim_push", "description": "Send a simulated remote notification to an app (as simctl push): payload is the APNs JSON object with an \"aps\" dictionary, e.g. {\"aps\": {\"alert\": {\"title\": \"Hi\", \"body\": \"Text\"}, \"badge\": 1}}. The banner shows when the app allows notifications (it asked and was allowed: sim_privacy cannot grant this one). bundle_id defaults to the payload's \"Simulator Target Bundle\". With aps.content-available 1 on a phone whose bgtask feature is on (x86sim bgtask), the app delegate's fetch handler is called too, as on a device (the app launched in the background when it is not running).",
               "inputSchema": {"type": "object", "properties": {"phone": phone, "bundle_id": {"type": "string"}, "payload": {"type": "object"}}, "required": ["payload"]}}),
        json!({"name": "sim_addmedia", "description": "Add photos and videos (files on this machine: jpg, png, heic, gif, mov, mp4, ...) to the device's Photos library (as simctl addmedia).",
               "inputSchema": {"type": "object", "properties": {"phone": phone, "paths": {"type": "array", "items": {"type": "string"}, "minItems": 1}}, "required": ["paths"]}}),
    ]
}

fn latlon(lat: Option<f64>, lon: Option<f64>) -> anyhow::Result<[f64; 2]> {
    let (Some(lat), Some(lon)) = (lat, lon) else { anyhow::bail!("lat and lon required") };
    anyhow::ensure!(lat.is_finite() && (-90.0..=90.0).contains(&lat), "lat {lat}: -90 .. 90");
    anyhow::ensure!(lon.is_finite() && (-180.0..=180.0).contains(&lon), "lon {lon}: -180 .. 180");
    Ok([lat, lon])
}

/// What a sim_location call does: list the scenarios (None), or set / clear / move the location
pub fn location_of(a: &Value) -> anyhow::Result<Option<Location>> {
    Ok(Some(match a["action"].as_str().unwrap_or("") {
        "set" => {
            let [lat, lon] = latlon(a["lat"].as_f64(), a["lon"].as_f64())?;
            Location::Set(lat, lon)
        }
        "clear" => Location::Clear,
        "list" => return Ok(None),
        "scenario" => {
            let n = a["name"].as_str().unwrap_or("").trim();
            anyhow::ensure!(!n.is_empty() && !n.starts_with('-') && !n.contains(','), "name: a scenario (action list shows them)");
            Location::Scenario(n.into())
        }
        "route" => {
            let pts = a["points"].as_array().cloned().unwrap_or_default();
            anyhow::ensure!(pts.len() >= 2, "points: at least two [lat, lon] waypoints");
            let mut opts = vec![];
            for k in ["speed", "interval", "distance"] {
                if let Some(x) = a[k].as_f64() {
                    anyhow::ensure!(x.is_finite() && x > 0.0, "{k} {x}: a positive number");
                    opts.push((k.to_string(), x));
                }
            }
            let points = pts.iter().map(|p| latlon(p[0].as_f64(), p[1].as_f64())).collect::<anyhow::Result<Vec<_>>>()?;
            Location::Route { points, opts }
        }
        o => anyhow::bail!("action {o:?}: set, clear, list, scenario or route"),
    }))
}

/// simctl privacy's arguments for a call
pub fn privacy_args(a: &Value) -> anyhow::Result<Vec<String>> {
    let act = a["action"].as_str().unwrap_or("");
    anyhow::ensure!(matches!(act, "grant" | "revoke" | "reset"), "action {act:?}: grant, revoke or reset");
    let svc = a["service"].as_str().unwrap_or("");
    anyhow::ensure!(PRIVACY_SERVICES.contains(&svc), "service {svc:?}: one of {}", PRIVACY_SERVICES.join(", "));
    let bid = a["bundle_id"].as_str().map(str::trim).filter(|b| !b.is_empty());
    anyhow::ensure!(act == "reset" || bid.is_some(), "{act} needs bundle_id");
    if let Some(b) = bid {
        anyhow::ensure!(super::mcp_simctl::valid_bundle_id(b), "bundle_id {b:?} is not a bundle id (com.example.App)");
    }
    let mut v = vec![act.to_string(), svc.to_string()];
    v.extend(bid.map(String::from));
    Ok(v)
}

/// The target app and the payload of a push
pub fn push_args(a: &Value) -> anyhow::Result<(String, Value)> {
    let p = &a["payload"];
    let p = match p.as_str() {
        // a client that sends the object as a JSON string
        Some(s) => serde_json::from_str::<Value>(s).map_err(|e| anyhow::anyhow!("payload: not JSON: {e}"))?,
        None => p.clone(),
    };
    anyhow::ensure!(p.is_object(), "payload: a JSON object with an \"aps\" dictionary");
    anyhow::ensure!(p["aps"].is_object(), "payload: no \"aps\" dictionary (e.g. {{\"aps\": {{\"alert\": \"Hello\"}}}})");
    let bid = a["bundle_id"].as_str().or(p["Simulator Target Bundle"].as_str()).map(str::trim).unwrap_or("");
    anyhow::ensure!(!bid.is_empty(), "bundle_id required (or \"Simulator Target Bundle\" in the payload)");
    anyhow::ensure!(super::mcp_simctl::valid_bundle_id(bid), "bundle_id {bid:?} is not a bundle id (com.example.App)");
    Ok((bid.to_string(), p))
}

fn is_ours(name: &str) -> bool {
    matches!(name, "sim_location" | "sim_privacy" | "sim_push" | "sim_addmedia")
}

/// Some(result) for the tools of this module, None for others.
pub fn call(name: &str, a: &Value, phone: &dyn Fn() -> anyhow::Result<instance::Instance>) -> Option<anyhow::Result<Value>> {
    if !is_ours(name) {
        return None;
    }
    Some((|| {
        let inst = phone()?;
        let d = Dev::of(&inst);
        Ok(match name {
            "sim_location" => match location_of(a)? {
                // the scenarios' names, as `x86sim location list` shows them
                None => json!({"phone": inst.name, "scenarios": sc::location_scenarios(&d)?.into_iter().map(|s| s.0).collect::<Vec<_>>()}),
                Some(l) => {
                    sc::location(&d, &l)?;
                    match l {
                        Location::Set(..) => json!({"phone": inst.name, "location": {"lat": a["lat"], "lon": a["lon"]}}),
                        Location::Clear => json!({"phone": inst.name, "location": null}),
                        _ => json!({"phone": inst.name, "moving": true, "answer": ""}),
                    }
                }
            },
            "sim_privacy" => {
                let v = privacy_args(a)?;
                sc::privacy(&d, &v[0], &v[1], v.get(2).map(String::as_str))?;
                json!({"phone": inst.name, "action": v[0], "service": v[1], "bundle_id": v.get(2)})
            }
            "sim_push" => {
                let (bid, payload) = push_args(a)?;
                let out = sc::push(&d, Some(&bid), &payload)?;
                json!({"phone": inst.name, "bundle_id": bid, "sent": true, "answer": out})
            }
            "sim_addmedia" => {
                let paths: Vec<String> = a["paths"].as_array().map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                anyhow::ensure!(!paths.is_empty(), "paths: at least one image or video file");
                for p in &paths {
                    let pb = std::path::Path::new(p);
                    anyhow::ensure!(pb.is_absolute(), "{p}: an absolute path on this machine");
                    anyhow::ensure!(pb.is_file(), "{p}: no such file");
                }
                let n = sc::addmedia(&d, &paths)?;
                json!({"phone": inst.name, "added": paths, "answer": format!("x86sim addmedia: added {n}")})
            }
            _ => unreachable!(),
        })
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location() {
        assert_eq!(location_of(&json!({"action": "set", "lat": 48.8584, "lon": 2.2945})).unwrap(), Some(Location::Set(48.8584, 2.2945)));
        assert!(location_of(&json!({"action": "set", "lat": 91, "lon": 0})).is_err());
        assert!(location_of(&json!({"action": "set", "lat": 1})).is_err());
        assert_eq!(location_of(&json!({"action": "clear"})).unwrap(), Some(Location::Clear));
        assert_eq!(location_of(&json!({"action": "list"})).unwrap(), None);
        assert_eq!(location_of(&json!({"action": "scenario", "name": "City Run"})).unwrap(), Some(Location::Scenario("City Run".into())));
        assert!(location_of(&json!({"action": "scenario", "name": "--x"})).is_err());
        assert_eq!(
            location_of(&json!({"action": "route", "points": [[1, 2], [3, 4]], "speed": 5})).unwrap(),
            Some(Location::Route { points: vec![[1.0, 2.0], [3.0, 4.0]], opts: vec![("speed".into(), 5.0)] })
        );
        assert!(location_of(&json!({"action": "route", "points": [[1, 2]]})).is_err());
        assert!(location_of(&json!({"action": "go"})).is_err());
    }

    #[test]
    fn privacy() {
        assert_eq!(privacy_args(&json!({"action": "grant", "service": "photos", "bundle_id": "com.a.b"})).unwrap(), ["grant", "photos", "com.a.b"]);
        assert_eq!(privacy_args(&json!({"action": "reset", "service": "all"})).unwrap(), ["reset", "all"]);
        assert!(privacy_args(&json!({"action": "grant", "service": "photos"})).is_err());
        assert!(privacy_args(&json!({"action": "grant", "service": "teleport", "bundle_id": "com.a.b"})).is_err());
        assert!(privacy_args(&json!({"action": "grant", "service": "photos", "bundle_id": "--x"})).is_err());
    }

    #[test]
    fn push() {
        let (b, p) = push_args(&json!({"bundle_id": "com.a.b", "payload": {"aps": {"alert": "hi"}}})).unwrap();
        assert_eq!(b, "com.a.b");
        assert_eq!(p["aps"]["alert"], "hi");
        assert_eq!(push_args(&json!({"payload": {"aps": {}, "Simulator Target Bundle": "com.x.y"}})).unwrap().0, "com.x.y");
        assert_eq!(push_args(&json!({"bundle_id": "com.a.b", "payload": "{\"aps\": {}}"})).unwrap().0, "com.a.b");
        assert!(push_args(&json!({"bundle_id": "com.a.b", "payload": {"alert": "hi"}})).is_err());
        assert!(push_args(&json!({"payload": {"aps": {}}})).is_err());
    }
}
