// SPDX-License-Identifier: GPL-3.0-only
//! Where a call's sound goes and comes from: the phone's own sound service (PipeWire, through its
//! `pactl` tool). Lists the outputs there are (speaker, earpiece, wired, Bluetooth, USB), moves
//! the call's sound to the one picked, and puts the call's microphone and sound through the phone's
//! echo canceller when it has one ("ec_source"/"ec_sink"). Only the call's own streams are moved:
//! the phone's default output and every other app stay as they are; a port changed for the call
//! is put back when it ends. Without `pactl` there is no output button and nothing is touched.

use std::cell::RefCell;
use std::collections::HashSet;

use gtk::gio;
use serde_json::Value;

const EC_SINK: &str = "ec_sink";
const EC_SOURCE: &str = "ec_source";

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub sink: String,
    pub port: Option<String>,
    pub kind: Kind,
    /// The device's own name, for the kinds there can be several of.
    pub device: String,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Speaker,
    Earpiece,
    Wired,
    Bluetooth,
    Usb,
    Other,
}

impl Output {
    pub fn label(&self) -> String {
        use crate::i18n::t;
        let kind = match self.kind {
            Kind::Speaker => return t("Speaker").to_string(),
            Kind::Earpiece => return t("Earpiece").to_string(),
            Kind::Wired => return t("Wired headset").to_string(),
            Kind::Bluetooth => t("Bluetooth"),
            Kind::Usb => t("USB audio"),
            Kind::Other => return self.device.clone(),
        };
        if self.device.is_empty() { kind.to_string() } else { format!("{kind} - {}", self.device) }
    }

    pub fn icon(&self) -> &'static str {
        match self.kind {
            Kind::Speaker => "audio-speakers-symbolic",
            Kind::Earpiece => "call-start-symbolic",
            Kind::Wired | Kind::Usb => "audio-headphones-symbolic",
            Kind::Bluetooth => "bluetooth-active-symbolic",
            Kind::Other => "audio-card-symbolic",
        }
    }
}

/// Whether the sound service's tool is there (looked up once).
pub fn available() -> bool {
    static A: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *A.get_or_init(|| gtk::glib::find_program_in_path("pactl").is_some())
}

async fn pactl(args: &[&str]) -> Option<String> {
    if !available() {
        return None;
    }
    let argv: Vec<&std::ffi::OsStr> = std::iter::once("pactl").chain(args.iter().copied()).map(std::ffi::OsStr::new).collect();
    let p = gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE).ok()?;
    let (out, _) = p.communicate_utf8_future(None).await.ok()?;
    p.is_successful().then(|| out.map(|s| s.to_string()).unwrap_or_default())
}

async fn list(what: &str) -> Vec<Value> {
    let Some(out) = pactl(&["-f", "json", "list", what]).await else { return vec![] };
    serde_json::from_str::<Value>(&out).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(|s| s.as_str()).unwrap_or("")
}

/// The sinks a person would call an output: not the echo canceller's, the role loopbacks or
/// other virtual ones.
fn real_sink(s: &Value) -> bool {
    let name = str_of(s, "name");
    !(name == EC_SINK || name.starts_with("input.loopback.") || name.contains(".monitor") || name.starts_with("echo-cancel"))
}

fn kind_of(sink: &Value, port: Option<&Value>) -> Kind {
    let name = str_of(sink, "name");
    if name.starts_with("bluez") {
        return Kind::Bluetooth;
    }
    let ty = port.map(|p| str_of(p, "type")).unwrap_or("").to_lowercase();
    let pname = port.map(|p| str_of(p, "name")).unwrap_or("").to_lowercase();
    if ty == "earpiece" || pname.contains("earpiece") || ty == "handset" {
        Kind::Earpiece
    } else if ty == "speaker" || pname.contains("speaker") {
        Kind::Speaker
    } else if ty == "headphones" || ty == "headset" || pname.contains("headphone") || pname.contains("headset") {
        Kind::Wired
    } else if name.contains("usb") || ty == "usb" {
        Kind::Usb
    } else {
        Kind::Other
    }
}

/// The outputs in `sinks` (pactl's JSON), the one in use marked: `on` is the sink the call plays
/// on, or the default sink.
pub fn outputs_from(sinks: &[Value], on: &str) -> Vec<Output> {
    let mut out = vec![];
    for s in sinks.iter().filter(|s| real_sink(s)) {
        let name = str_of(s, "name").to_string();
        let device = str_of(s, "description").to_string();
        let active_port = str_of(s, "active_port");
        let ports: Vec<&Value> = s.get("ports").and_then(|p| p.as_array()).map(|a| a.iter().filter(|p| str_of(p, "availability") != "not available").collect()).unwrap_or_default();
        if ports.is_empty() {
            out.push(Output { kind: kind_of(s, None), sink: name.clone(), port: None, device, active: name == on });
            continue;
        }
        for p in ports {
            let pn = str_of(p, "name");
            out.push(Output { kind: kind_of(s, Some(p)), sink: name.clone(), port: Some(pn.to_string()), device: device.clone(), active: name == on && pn == active_port });
        }
    }
    let order = |k: Kind| match k {
        Kind::Bluetooth => 0,
        Kind::Wired => 1,
        Kind::Usb => 2,
        Kind::Speaker => 3,
        Kind::Earpiece => 4,
        Kind::Other => 5,
    };
    out.sort_by_key(|o| order(o.kind));
    out
}

/// This process and everything it started (the call page's processes).
fn our_pids() -> HashSet<u32> {
    let mut parent = std::collections::HashMap::new();
    if let Ok(dir) = std::fs::read_dir("/proc") {
        for e in dir.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
            let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else { continue };
            // "pid (name) state ppid …": the name may hold spaces and brackets.
            if let Some(pp) = stat.rsplit_once(") ").and_then(|(_, rest)| rest.split(' ').nth(1)).and_then(|s| s.parse::<u32>().ok()) {
                parent.insert(pid, pp);
            }
        }
    }
    let me = std::process::id();
    parent
        .keys()
        .copied()
        .filter(|&p| {
            let mut at = p;
            for _ in 0..32 {
                if at == me {
                    return true;
                }
                match parent.get(&at) {
                    Some(&pp) if pp != 0 => at = pp,
                    _ => return false,
                }
            }
            false
        })
        .collect()
}

/// The sound service's client numbers that are ours (it knows each client's real process).
fn our_clients(clients: &[Value], pids: &HashSet<u32>) -> HashSet<String> {
    clients
        .iter()
        .filter(|c| {
            let props = c.get("properties");
            ["pipewire.sec.pid", "application.process.id"].iter().any(|k| props.and_then(|p| p.get(*k)).and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.as_u64().map(|n| n.to_string()))).and_then(|s| s.parse::<u32>().ok()).is_some_and(|pid| pids.contains(&pid)))
        })
        .filter_map(|c| c.get("index").map(|i| i.to_string()))
        .collect()
}

fn ours<'a>(streams: &'a [Value], clients: &HashSet<String>) -> Vec<&'a Value> {
    streams.iter().filter(|s| s.get("client").map(|c| c.as_str().map(str::to_owned).unwrap_or_else(|| c.to_string())).is_some_and(|c| clients.contains(&c))).collect()
}

#[derive(Default)]
pub struct Router {
    /// What was picked in this call (sink, port).
    chosen: RefCell<Option<(String, Option<String>)>>,
    /// A port changed for the call, to put back: (sink, the port it had).
    restore: RefCell<Option<(String, String)>>,
}

impl Router {
    /// The outputs to offer, the one the call uses marked.
    pub async fn outputs(&self) -> Vec<Output> {
        let sinks = list("sinks").await;
        let on = match self.chosen.borrow().clone() {
            Some((s, _)) => s,
            None => pactl(&["get-default-sink"]).await.unwrap_or_default().trim().to_string(),
        };
        outputs_from(&sinks, &on)
    }

    /// Picked in the output sheet.
    pub async fn choose(&self, out: &Output) {
        if let Some(port) = &out.port {
            let sinks = list("sinks").await;
            let had = sinks.iter().find(|s| str_of(s, "name") == out.sink).map(|s| str_of(s, "active_port").to_string()).unwrap_or_default();
            if &had != port && pactl(&["set-sink-port", &out.sink, port]).await.is_some() && self.restore.borrow().is_none() && !had.is_empty() {
                self.restore.replace(Some((out.sink.clone(), had)));
            }
        }
        self.chosen.replace(Some((out.sink.clone(), out.port.clone())));
        self.apply().await;
    }

    /// Puts the call's streams where they belong: its sound on the output picked (through the
    /// echo canceller when that is the phone's own default output), its microphone on the echo
    /// canceller's. Called when the call has joined and when people join (new streams).
    pub async fn apply(&self) {
        if !available() {
            return;
        }
        let pids = our_pids();
        let clients = our_clients(&list("clients").await, &pids);
        if clients.is_empty() {
            return;
        }
        let sinks = list("sinks").await;
        let sources = list("sources").await;
        let has = |all: &[Value], n: &str| all.iter().any(|s| str_of(s, "name") == n);
        let default_sink = pactl(&["get-default-sink"]).await.unwrap_or_default().trim().to_string();
        let chosen = self.chosen.borrow().clone().map(|c| c.0);
        let target = match &chosen {
            Some(s) if *s != default_sink => Some(s.clone()),
            _ if has(&sinks, EC_SINK) => Some(EC_SINK.to_string()),
            Some(s) => Some(s.clone()),
            None => None,
        };
        if let Some(target) = target {
            let index_of = |n: &str| sinks.iter().find(|s| str_of(s, "name") == n).and_then(|s| s.get("index")).map(|i| i.to_string());
            let at = index_of(&target);
            for s in ours(&list("sink-inputs").await, &clients) {
                let (Some(id), sink) = (s.get("index").map(|i| i.to_string()), s.get("sink").map(|i| i.to_string())) else { continue };
                if sink != at {
                    let _ = pactl(&["move-sink-input", &id, &target]).await;
                }
            }
        }
        if has(&sources, EC_SOURCE) {
            let at = sources.iter().find(|s| str_of(s, "name") == EC_SOURCE).and_then(|s| s.get("index")).map(|i| i.to_string());
            for s in ours(&list("source-outputs").await, &clients) {
                let (Some(id), src) = (s.get("index").map(|i| i.to_string()), s.get("source").map(|i| i.to_string())) else { continue };
                if src != at {
                    let _ = pactl(&["move-source-output", &id, EC_SOURCE]).await;
                }
            }
        }
    }

    /// The call ended: a port changed for it goes back.
    pub fn finish(&self) {
        self.chosen.replace(None);
        if let Some((sink, port)) = self.restore.take() {
            gtk::glib::spawn_future_local(async move {
                let _ = pactl(&["set-sink-port", &sink, &port]).await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outputs_listed_and_marked() {
        let sinks: Vec<Value> = serde_json::from_str(
            r#"[
            {"index":37,"name":"ec_sink","description":"Echo-cancelled speakers","ports":[],"active_port":null},
            {"index":57,"name":"alsa_output.platform-sound.HiFi__Speaker__sink","description":"Built-in Audio","active_port":"[Out] Speaker",
             "ports":[{"name":"[Out] Speaker","description":"Speakers","type":"Speaker","availability":"availability unknown"},
                      {"name":"[Out] Earpiece","description":"Earpiece","type":"Earpiece","availability":"available"},
                      {"name":"[Out] Headphones","description":"Headphones","type":"Headphones","availability":"not available"}]},
            {"index":70,"name":"input.loopback.sink.role.phone","description":"x","ports":[]},
            {"index":90,"name":"bluez_output.AA_BB.1","description":"Buds","ports":[{"name":"headset-output","type":"Headset","availability":"available"}],"active_port":"headset-output"}
            ]"#,
        )
        .unwrap();
        let o = outputs_from(&sinks, "alsa_output.platform-sound.HiFi__Speaker__sink");
        let kinds: Vec<Kind> = o.iter().map(|x| x.kind).collect();
        assert_eq!(kinds, [Kind::Bluetooth, Kind::Speaker, Kind::Earpiece]);
        assert!(o[1].active && !o[2].active && !o[0].active);
        assert_eq!(o[0].device, "Buds");
        let o = outputs_from(&sinks, "bluez_output.AA_BB.1");
        assert!(o[0].active && !o[1].active);
    }

    #[test]
    fn only_our_streams() {
        let clients: Vec<Value> = serde_json::from_str(r#"[{"index":5,"properties":{"pipewire.sec.pid":"4242"}},{"index":6,"properties":{"pipewire.sec.pid":77}},{"index":7,"properties":{"application.process.id":"1"}}]"#).unwrap();
        let pids = HashSet::from([4242u32, 77]);
        let c = our_clients(&clients, &pids);
        assert_eq!(c, HashSet::from(["5".to_string(), "6".to_string()]));
        let streams: Vec<Value> = serde_json::from_str(r#"[{"index":1,"client":"5","sink":57},{"index":2,"client":"7","sink":57},{"index":3,"client":6,"sink":37}]"#).unwrap();
        let mine: Vec<String> = ours(&streams, &c).iter().map(|s| s["index"].to_string()).collect();
        assert_eq!(mine, ["1", "3"]);
    }
}
