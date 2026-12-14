//! x86sim's agent commands (snapshot / tap / type / ...): read a phone's screen as text and act on its elements, in
//! points. Same core as the MCP server's tools (x86sim_core::ax).
use anyhow::{anyhow, bail, Result};
use std::time::Duration;
use x86sim_core::ax::{self, After, SnapOpts};
use x86sim_core::instance;
mod bgtask;
mod capture;
mod compare;
mod documents;
mod gpu;
mod motion;
mod net;
mod translator;

fn pick(phone: Option<&str>) -> Result<instance::Instance> {
    if let Some(k) = phone {
        if let Some(e) = instance::ambiguous_error(k) {
            bail!(e);
        }
        return instance::find(k).ok_or_else(|| anyhow!("no device {k:?} (devices: {})", instance::list().iter().map(|i| i.name.clone()).collect::<Vec<_>>().join(", ")));
    }
    if let Ok(d) = std::env::var("X86SIM_DEVICE") {
        if !d.is_empty() && std::path::Path::new(&d).join("sim.env").exists() {
            return Ok(instance::load(std::path::Path::new(&d)));
        }
    }
    let running: Vec<_> = instance::summaries_unprobed(0).into_iter().filter(|s| s.state != "off").collect();
    if running.len() == 1 {
        return instance::find(&running[0].id).ok_or_else(|| anyhow!("device vanished"));
    }
    bail!("say which device (--phone NAME)")
}

/// One agent command (`[--phone NAME] COMMAND ARGS`); errors on a phone whose SpringBoard is stuck say so
pub fn main(args: Vec<String>) -> std::process::ExitCode {
    let phone = args.iter().position(|x| x == "--phone" || x == "-p").and_then(|i| args.get(i + 1)).cloned().or_else(|| std::env::var("X86SIM_DEVICE").ok());
    match run(args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("x86sim: {e:#}");
            if let Some(h) = x86sim_core::liveness::unresponsive_hint(phone.as_deref(), &format!("{e:#}")) {
                eprintln!("x86sim: {h}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}

fn run(mut args: Vec<String>) -> Result<()> {
    // the commands with options of their own (x86sim net ...)
    let first = if matches!(args.first().map(String::as_str), Some("--phone" | "-p")) { 2 } else { 0 };
    if let Some(sub) = args.get(first).filter(|c| matches!(c.as_str(), "compare" | "net" | "documents" | "capture" | "translator" | "ps" | "gpu" | "motion" | "bgtask")).cloned() {
        let phone = (first == 2).then(|| args[1].clone());
        let rest = args.split_off(first + 1);
        let device = || pick(phone.as_deref());
        return match sub.as_str() {
            "compare" => compare::run(device, rest),
            "capture" => capture::run(device, rest),
            "net" => net::run(&device()?, rest),
            "motion" => motion::run(&device()?, rest),
            "bgtask" => bgtask::run(&device()?, rest),
            "documents" => documents::run(&device()?, rest),
            "translator" => translator::run(&device()?, rest),
            "ps" => x86sim_core::procs::cli(&device()?, rest),
            // a list needs no device: the one picked, if any
            _ => match device() {
                Ok(i) => gpu::run(Some(i), rest),
                Err(e) if phone.is_some() || rest.first().is_some_and(|c| c == "set") => Err(e),
                Err(_) => gpu::run(None, rest),
            },
        };
    }
    let mut flag = |name: &str| crate::x86sim_parts::args::flag(&mut args, name);
    let json = flag("--json");
    let all = flag("--all");
    let diff = flag("--diff");
    let gone = flag("--gone");
    let clear = flag("--clear");
    let submit = flag("--submit");
    let keys = flag("--keys");
    let append = flag("--append");
    let kill = flag("--kill");
    let tri = |on: bool, off: bool| {
        if on {
            Some(true)
        } else if off {
            Some(false)
        } else {
            None
        }
    };
    let (en, dis) = (flag("--enabled"), flag("--disabled"));
    let (sel, unsel) = (flag("--selected"), flag("--unselected"));
    let (foc, unfoc) = (flag("--focused"), flag("--unfocused"));
    let (enabled, selected, focused) = (tri(en, dis), tri(sel, unsel), tri(foc, unfoc));
    let dynamic_type = flag("--dynamic-type");
    let ocr = flag("--ocr");
    let compact = flag("--compact");
    let (kdown, kup) = (flag("--down"), flag("--up"));
    let mut opt = |name: &str| crate::x86sim_parts::args::opt(&mut args, name);
    let phone = opt("--phone").or_else(|| opt("-p"));
    let after_s = opt("--after");
    let ms = opt("--ms");
    let at = opt("--at");
    let dir = opt("--dir");
    let max = opt("--max");
    let timeout = opt("--timeout");
    let scale = opt("--scale");
    let rules = opt("--rules");
    let aname = opt("--name");
    let target_opt = opt("--target");
    let into = opt("--into");
    let submit_tap = opt("--submit-tap");
    let hold = opt("--hold");
    let (xlabel, xvalue, xcontains, xcount) = (opt("--label"), opt("--value"), opt("--contains"), opt("--count"));
    // --marks [actionable]: the value is optional (after every opt(): the closure borrows args)
    let marks = match args.iter().position(|a| a == "--marks") {
        Some(i) => {
            args.remove(i);
            if args.get(i).map(String::as_str) == Some("actionable") {
                args.remove(i);
                Some(x86sim_core::marks::Marks::Actionable)
            } else {
                Some(x86sim_core::marks::Marks::All)
            }
        }
        None => None,
    };
    anyhow::ensure!(!args.is_empty(), "a command (x86sim help)");
    let inst = pick(phone.as_deref())?;
    let after = After::parse(after_s.as_deref());
    let cmd = args.remove(0);
    let rest = args.join(" ");
    let need = |what: &str| -> Result<()> {
        if rest.is_empty() {
            bail!("{cmd}: {what} required");
        }
        Ok(())
    };
    let print = |o: ax::Outcome| {
        if json {
            println!("{}", serde_json::to_string_pretty(&o).unwrap_or_default());
        } else {
            print!("{}", o.text());
        }
    };
    match cmd.as_str() {
        "snapshot" | "snap" | "ss" => {
            let prev = ax::last(&inst);
            let s = ax::snapshot(&inst, SnapOpts { all, ocr, ..Default::default() })?;
            if compact {
                println!("{}", serde_json::to_string(&s.compact()?)?);
            } else if json {
                println!("{}", serde_json::to_string_pretty(&s)?);
            } else if diff {
                match prev {
                    Some(p) => print!("{}", s.diff(&p)),
                    None => print!("{}", s.text()),
                }
            } else {
                print!("{}", s.text());
            }
            if !json && !compact {
                eprintln!("({} elements, {} ms)", s.elements.len(), s.ms);
            }
        }
        "inspect" => {
            let s = x86sim_core::axinspect::inspect(&inst, all)?;
            let n: Vec<f64> = args.iter().filter_map(|a| a.parse().ok()).collect();
            let el = if n.len() == 2 && args.len() == 2 {
                Some(x86sim_core::axinspect::element_at(&s, n[0], n[1]).ok_or_else(|| anyhow!("no element at {} {}", n[0], n[1]))?)
            } else if !rest.is_empty() {
                Some(ax::find(&s, &rest)?)
            } else {
                None
            };
            match (el, json) {
                (Some(e), true) => x86sim_core::json::print(&x86sim_core::axinspect::inspected(e))?,
                (Some(e), false) => print!("{}", x86sim_core::axinspect::describe(e)),
                (None, true) => println!("{}", serde_json::to_string_pretty(&s)?),
                (None, false) => {
                    print!("{}", s.text());
                    for h in &s.hidden {
                        println!("not reachable by VoiceOver: {} {} {} {}", h["app"].as_str().unwrap_or(""), h["class"].as_str().unwrap_or(""), h["frame"], h["why"].as_str().unwrap_or(""));
                    }
                }
            }
        }
        "audit" => {
            let o = x86sim_core::axaudit::AuditOpts { dynamic_type, all, rules: rules.map(|r| r.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default() };
            let r = x86sim_core::axaudit::audit(&inst, &o)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                print!("{}", r.text());
            }
        }
        "action" => {
            let name = args.first().cloned().ok_or_else(|| anyhow!("action: {}", x86sim_core::axinspect::ACTIONS.join(" | ")))?;
            let target = args[1..].join(" ");
            let arg = dir.as_deref().or(aname.as_deref());
            print(x86sim_core::axinspect::action(&inst, (!target.is_empty()).then_some(target.as_str()), &name, arg, after)?)
        }
        "find" => {
            need("a target")?;
            let s = ax::snapshot(&inst, SnapOpts { all, ..Default::default() })?;
            let hits = ax::find_all(&s, &ax::parse_target(&rest));
            if hits.is_empty() {
                bail!("nothing matches {rest:?}");
            }
            if json {
                x86sim_core::json::print(&ax::Found { phone: inst.name.clone(), elements: hits.into_iter().cloned().collect(), ..Default::default() })?;
            } else {
                for e in hits {
                    println!("{}  [{} {}]", e.line(s.screen), e.layer, e.app);
                }
            }
        }
        "tap" => {
            need("a target")?;
            print(ax::tap(&inst, &rest, 80, after)?)
        }
        "long-press" | "longpress" => {
            need("a target")?;
            print(ax::tap(&inst, &rest, ms.and_then(|m| m.parse().ok()).unwrap_or(800), after)?)
        }
        "type" => print(x86sim_core::axact::type_into(&inst, into.as_deref(), &rest, clear, submit, keys, after)?),
        "fill" => {
            let fields: Vec<x86sim_core::axact::FillField> = args
                .iter()
                .map(|a| {
                    let (t, v) = a.split_once('=').ok_or_else(|| anyhow!("fill: TARGET=TEXT, not {a:?}"))?;
                    Ok(x86sim_core::axact::FillField { target: t.to_string(), text: v.to_string(), clear: Some(!append) })
                })
                .collect::<Result<_>>()?;
            let sub = match (submit, submit_tap) {
                (_, Some(t)) => x86sim_core::axact::Submit::Tap(t),
                (true, None) => x86sim_core::axact::Submit::Return,
                _ => x86sim_core::axact::Submit::None,
            };
            print(x86sim_core::axact::fill(&inst, &fields, &sub, after)?)
        }
        "drag" => {
            anyhow::ensure!(args.len() == 2, "drag FROM TO (each a target or \"X,Y\"; quote labels with spaces)");
            print(x86sim_core::axact::drag(&inst, &args[0], &args[1], hold.and_then(|h| h.parse().ok()).unwrap_or(600), ms.and_then(|m| m.parse().ok()).unwrap_or(600), after)?)
        }
        "set-value" | "setvalue" => {
            let t = args.first().cloned().ok_or_else(|| anyhow!("set-value TARGET VALUE"))?;
            if args.len() < 2 {
                let (e, s) = ax::resolve(&inst, &t)?;
                println!("{}\n{}", e.line(s.screen), serde_json::to_string_pretty(&x86sim_core::axact::control_info(&inst, &e)?)?);
            } else {
                print(x86sim_core::axact::set_value(&inst, &t, &serde_json::Value::String(args[1..].join(" ")), after)?)
            }
        }
        "key" => {
            need("a key")?;
            let act = ax::KeyAction::parse(Some(if kdown { "down" } else if kup { "up" } else { "press" }), ms.and_then(|m| m.parse().ok()))?;
            print(ax::key(&inst, &rest, act, after)?)
        }
        "scroll" => {
            let d = args.first().cloned().unwrap_or_else(|| "down".into());
            let amount = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(0.5);
            print(ax::scroll(&inst, &d, amount, at.as_deref(), after)?)
        }
        "swipe" => {
            let n: Vec<f64> = args.iter().filter_map(|a| a.parse().ok()).collect();
            if n.len() >= 4 {
                print(ax::swipe(&inst, (n[0], n[1]), (n[2], n[3]), n.get(4).map(|m| *m as u64).unwrap_or(250), after)?)
            } else {
                print(ax::swipe_dir(&inst, args.first().map(|s| s.as_str()).unwrap_or("up"), after)?)
            }
        }
        "scroll-to" | "scrollto" => {
            need("a target")?;
            print(ax::scroll_to(&inst, &rest, dir.as_deref().unwrap_or("down"), max.and_then(|m| m.parse().ok()).unwrap_or(10), after)?)
        }
        "expect" | "wait-for" | "waitfor"
            if cmd == "expect" || xlabel.is_some() || xvalue.is_some() || xcontains.is_some() || xcount.is_some() || enabled.is_some() || selected.is_some() || focused.is_some() =>
        {
            need("a target")?;
            let x =
                x86sim_core::axact::Expect { exists: gone.then_some(false), label: xlabel, value: xvalue, contains: xcontains, enabled, selected, focused, count: xcount.and_then(|c| c.parse().ok()) };
            let dflt = if cmd == "expect" { 0.0 } else { 20.0 };
            let t = Duration::from_secs_f64(timeout.and_then(|t| t.parse().ok()).unwrap_or(dflt));
            print(x86sim_core::axact::expect(&inst, &rest, &x, t)?)
        }
        "wait-for" | "waitfor" => {
            need("a target")?;
            let t = Duration::from_secs_f64(timeout.and_then(|t| t.parse().ok()).unwrap_or(20.0));
            print(ax::wait_for(&inst, &rest, gone, t)?)
        }
        "press" => {
            let b = args.first().cloned().ok_or_else(|| anyhow!("press: a button (home lock side ...)"))?;
            print(ax::press(&inst, &b, args.get(1).and_then(|m| m.parse().ok()).unwrap_or(100), after)?)
        }
        "keyboard" | "kb" => {
            let w = args.first().cloned().unwrap_or_else(|| "status".into());
            let h = args.get(1).cloned().unwrap_or_else(|| "toggle".into());
            print(ax::keyboard(&inst, &w, &h, after)?)
        }
        "open" => {
            need("a URL")?;
            print(ax::open_url(&inst, &rest, after)?)
        }
        "launch" => {
            let b = args.first().cloned().ok_or_else(|| anyhow!("launch: a bundle id"))?;
            print(ax::launch(&inst, &b, &args[1..], after)?)
        }
        "terminate" if kill => {
            need("a bundle id")?;
            let before = ax::last(&inst);
            let pids = x86sim_core::appstate::kill_app(&inst, &rest)?;
            print(ax::outcome(&inst, format!("killed {rest} (SIGKILL, pid {pids:?})"), before, after))
        }
        "terminate" => {
            need("a bundle id")?;
            print(ax::terminate(&inst, &rest, after)?)
        }
        "record" => {
            let v = match args.first().map(|s| s.as_str()) {
                Some("start") => x86sim_core::record::start(&inst, std::path::Path::new(args.get(1).map(|s| s.as_str()).unwrap_or("")), max.and_then(|m| m.parse().ok()).unwrap_or(300.0), "h264")?,
                Some("stop") => x86sim_core::record::stop(&inst)?,
                Some("status") | None => x86sim_core::record::status(&inst, x86sim_core::record::Kind::Video)?,
                Some(o) => bail!("record start OUT.mp4 [--max S] | stop | status, not {o}"),
            };
            x86sim_core::json::print(&v)?;
        }
        "app-state" | "appstate" => {
            let v = x86sim_core::appstate::states(&inst, args.first().map(|s| s.as_str()))?;
            if json {
                x86sim_core::json::print(&v)?;
            } else {
                println!("{}", v.text());
            }
        }
        "screenshot" | "shot" => {
            let div = scale.and_then(|s| s.parse().ok()).unwrap_or(inst.scale.round().max(1.0) as u32);
            let mut listing = String::new();
            let (png, w, h) = match (&target_opt, marks) {
                (Some(t), _) => {
                    let (p, w, h, e) = x86sim_core::marks::element_shot(&inst, t, div)?;
                    listing = format!("{}\n", e.line((w as f64, h as f64)));
                    (p, w, h)
                }
                (None, Some(m)) => {
                    let (p, w, h, n, snap) = x86sim_core::marks::marked(&inst, m, div, ocr)?;
                    listing = format!("{n} marks\n{}", snap.text());
                    (p, w, h)
                }
                (None, None) => ax::screenshot(&inst, div)?,
            };
            let out = args.first().cloned().unwrap_or_else(|| format!("x86sim-{}.png", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)));
            std::fs::write(&out, png)?;
            println!("{out} ({w}x{h})");
            print!("{listing}");
        }
        o => bail!("unknown command {o} (x86sim help)"),
    }
    Ok(())
}
