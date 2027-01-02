use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Mutex, Notify, RwLock};

use crate::power_gate::PowerState;
use crate::reasons::translate_reason;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChargeConfig {
    pub show_on_battery: bool,
}

impl Default for ChargeConfig {
    fn default() -> Self {
        Self {
            show_on_battery: true,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct CellInfo {
    pub volts: Option<f64>,
    pub temp_c: Option<f64>,
    pub watts: Option<f64>,
    pub remaining_wh: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ChargeSnapshot {
    pub device: String,
    pub visible_in_panel: bool,
    pub show_on_battery: bool,
    pub online: bool,
    pub online_raw: i32,
    pub status: String,
    pub capacity: i32,
    pub power_w: f64,
    pub voltage_v: f64,
    pub temp_c: f64,
    pub input_v: Option<f64>,
    pub input_a: Option<f64>,
    pub input_w: Option<f64>,
    pub cells: Vec<CellInfo>,
    pub eta_min: Option<i64>,
    pub path: Option<String>,
    pub request_v: Option<f64>,
    pub request_a: Option<f64>,
    pub exits: Option<i64>,
    pub reason: Option<String>,
    pub reason_text: Option<String>,
    pub awake: Option<bool>,
    pub inhibit_supported: bool,
    pub inhibited: bool,
}

impl Default for ChargeSnapshot {
    fn default() -> Self {
        Self {
            device: "erhai".to_string(),
            visible_in_panel: false,
            show_on_battery: true,
            online: false,
            online_raw: 0,
            status: "Unknown".to_string(),
            capacity: 0,
            power_w: 0.0,
            voltage_v: 0.0,
            temp_c: 0.0,
            input_v: None,
            input_a: None,
            input_w: None,
            cells: Vec::new(),
            eta_min: None,
            path: None,
            request_v: None,
            request_a: None,
            exits: None,
            reason: None,
            reason_text: None,
            awake: None,
            inhibit_supported: false,
            inhibited: false,
        }
    }
}

struct ExitTracker {
    baseline: Option<i64>,
    previous_exits: Option<i64>,
    partner: Option<u64>,
    secondary: Option<String>,
    last_reason: Option<String>,
}

impl ExitTracker {
    fn new() -> Self {
        Self {
            baseline: None,
            previous_exits: None,
            partner: None,
            secondary: None,
            last_reason: None,
        }
    }

    fn update(
        &mut self,
        device: &str,
        online: bool,
        partner: Option<u64>,
        raw_exits: Option<i64>,
        raw_reason: Option<&str>,
        secondary: Option<&str>,
        serial: Option<(Option<i64>, Option<&str>)>,
    ) -> (Option<i64>, Option<String>) {
        let new_partner = match (self.partner, partner) {
            (Some(a), Some(b)) => a != b,
            _ => false,
        };
        if !online || new_partner {
            self.last_reason = None;
            self.previous_exits = None;
        }
        self.partner = partner;
        if new_partner {
            self.baseline = None;
        }
        if let Some((rehandshakes, sreason)) = serial {
            return (rehandshakes, sreason.map(|s| s.to_string()));
        }
        if online {
            if let Some(sec) = secondary {
                if sec != "none"
                    && (device == "piano" || self.secondary.is_some())
                    && self.secondary.as_deref() != Some(sec)
                {
                    self.last_reason = Some(sec.to_string());
                }
            }
        }
        self.secondary = secondary.map(|s| s.to_string());

        let mut count = raw_exits;
        if device == "erhai" {
            if !online {
                self.baseline = count;
            }
            if count == Some(0) {
                self.baseline = Some(0);
            }
            count = match (count, self.baseline) {
                (Some(c), Some(b)) if c >= b => Some(c - b),
                _ => None,
            };
        }
        if online {
            if let Some(c) = count {
                if c > 0 && Some(c) != self.previous_exits {
                    if let Some(r) = raw_reason {
                        if r != "none" {
                            self.last_reason = Some(r.to_string());
                        }
                    }
                }
            }
        }
        self.previous_exits = count;
        let out_reason = if raw_reason.is_some() || secondary.is_some() {
            self.last_reason.clone()
        } else {
            None
        };
        (count, out_reason)
    }
}

fn config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    base.join("erhai-kded").join("charge.json")
}

fn load_config() -> ChargeConfig {
    fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_config(cfg: &ChargeConfig) {
    let p = config_path();
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(p, json);
    }
}

fn read_str(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

fn read_i64(p: &Path) -> Option<i64> {
    read_str(p)?.parse::<i64>().ok()
}

fn is_chinese_locale() -> bool {
    for var in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            if !val.is_empty() {
                return val.to_ascii_lowercase().starts_with("zh");
            }
        }
    }
    false
}

/// Parse `key=val` pairs where values may contain spaces (equivalent to upstream regex `(\w+)=(.*?)(?=\s+\w+=|$)`).
fn parse_contract_fields(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let bytes = raw.as_bytes();
    let mut spans: Vec<(usize, usize, usize)> = Vec::new(); // (key_start, key_end, val_start)

    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'=' && i > 0 {
            let mut ks = i;
            while ks > 0 && (bytes[ks - 1].is_ascii_alphanumeric() || bytes[ks - 1] == b'_') {
                ks -= 1;
            }
            let valid_boundary = ks == 0 || bytes[ks - 1].is_ascii_whitespace();
            if valid_boundary && ks < i {
                spans.push((ks, i, i + 1));
            }
        }
        i += 1;
    }

    for idx in 0..spans.len() {
        let (ks, ke, vs) = spans[idx];
        let ve = if idx + 1 < spans.len() {
            spans[idx + 1].0
        } else {
            bytes.len()
        };
        let key = raw[ks..ke].to_string();
        let val = raw[vs..ve].trim().to_string();
        map.insert(key, val);
    }
    map
}

fn field_i64(fields: &HashMap<String, String>, key: &str) -> Option<i64> {
    fields.get(key)?.parse::<i64>().ok()
}

fn active_usb_type(usb: Option<&str>) -> Option<&str> {
    let u = usb?;
    if let (Some(l), Some(r)) = (u.find('['), u.find(']')) {
        if r > l + 1 {
            return Some(&u[l + 1..r]);
        }
    }
    Some(u)
}

fn path_details(
    device: &str,
    source: &Path,
    fields: &HashMap<String, String>,
    usb: Option<&str>,
) -> (Option<String>, Option<i64>, Option<i64>) {
    let mv = field_i64(fields, "request_mv");
    let ma = field_i64(fields, "request_ma");

    if device == "piano" {
        let kind = field_i64(fields, "type");
        if field_i64(fields, "cp") == Some(2) && matches!(field_i64(fields, "pump_type"), Some(10 | 11 | 12)) {
            let verified = read_i64(&source.join("xiaomi/pd_verifed"));
            let name = if verified == Some(1) { "MiPPS" } else { "PPS" };
            return (Some(name.to_string()), mv, ma);
        }
        if field_i64(fields, "cp") == Some(2) && matches!(field_i64(fields, "pump_type"), Some(7 | 8)) {
            return (Some("QC".to_string()), None, None);
        }
        if field_i64(fields, "hv") == Some(2) {
            if field_i64(fields, "hv_pps").unwrap_or(0) != 0 {
                return (Some("PPS".to_string()), Some(9000), None);
            }
            if matches!(kind, Some(5 | 6 | 7 | 8)) {
                return (Some("QC".to_string()), None, None);
            }
            return (Some("PD".to_string()), Some(9000), None);
        }
        if matches!(kind, Some(10 | 11 | 12)) {
            return (Some("PD".to_string()), None, None);
        }
    } else {
        if let Some(proto) = fields.get("protocol").map(|s| s.as_str()) {
            if proto == "supervooc" {
                let req_ma = if fields.contains_key("request_code") { ma } else { None };
                return (Some("SUPERVOOC".to_string()), None, req_ma);
            }
            if matches!(proto, "ufcs" | "pps")
                && matches!(
                    fields.get("state").map(|s| s.as_str()),
                    Some("ramp" | "charging" | "taper")
                )
            {
                return (Some(proto.to_ascii_uppercase()), mv, ma);
            }
        }
        if field_i64(fields, "qc_mv").unwrap_or(0) != 0 {
            return (Some("QC".to_string()), None, None);
        }
        if let Some(fixed) = field_i64(fields, "fixed_pd_mv") {
            if fixed != 0 {
                let limit_ma = field_i64(fields, "fixed_icl_ua").map(|ua| ua / 1000);
                let v = (fixed as f64) / 1000.0;
                let label = if (v - v.round()).abs() < 1e-6 {
                    format!("PD {} V", v.round() as i64)
                } else {
                    format!("PD {v:.1} V")
                };
                return (Some(label), Some(fixed), limit_ma);
            }
        }
    }

    if let Some(u) = active_usb_type(usb) {
        if matches!(u, "PD" | "PD_DRP" | "PD_PPS") {
            return (Some("PD".to_string()), None, None);
        }
        if matches!(u, "SDP" | "CDP" | "DCP" | "C" | "ACA" | "BrickID" | "USB_FLOAT") {
            return (Some("USB".to_string()), None, None);
        }
    }
    (None, None, None)
}

fn read_charge_behaviour(supplies: &Path) -> (bool, bool) {
    let Ok(entries) = fs::read_dir(supplies) else {
        return (false, false);
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if read_str(&p.join("type")).as_deref() != Some("Battery") {
            continue;
        }
        if let Some(raw) = read_str(&p.join("charge_behaviour")) {
            return (
                raw.contains("inhibit-charge"),
                raw.contains("[inhibit-charge]"),
            );
        }
    }
    (false, false)
}

fn read_wakeup_active(root: &Path, wake_name: &str) -> Option<bool> {
    let dir = root.join("class/wakeup");
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if read_str(&p.join("name")).as_deref() == Some(wake_name) {
            let active_ms = read_i64(&p.join("active_time_ms"))?;
            return Some(active_ms > 0);
        }
    }
    None
}

fn resolve_input_metrics(
    device: &str,
    online: bool,
    uv: Option<i64>,
    ua: Option<i64>,
    fields: &HashMap<String, String>,
) -> (Option<f64>, Option<f64>, Option<f64>) {
    if !online {
        return (None, None, None);
    }

    let primary_v = uv.filter(|&v| v > 0).map(|v| (v as f64) / 1e6);
    let input_v = if device == "erhai" {
        primary_v.or_else(|| {
            field_i64(fields, "vbus_mv")
                .filter(|&mv| mv > 0)
                .map(|mv| (mv as f64) / 1000.0)
        })
    } else {
        primary_v
    };

    let buck_ua = ua.filter(|&a| a >= 0);
    let effective_ua = if device == "erhai" && field_i64(fields, "pump") == Some(1) {
        match field_i64(fields, "pump_ibus_ma").filter(|&ma| ma > 0) {
            Some(pump_ma) => {
                let pump_ua = pump_ma.saturating_mul(1000);
                Some(buck_ua.map_or(pump_ua, |b| b.max(pump_ua)))
            }
            None => buck_ua,
        }
    } else {
        buck_ua
    };

    let input_a = effective_ua.map(|a| (a as f64) / 1e6);
    let input_w = match (input_v, input_a) {
        (Some(v), Some(a)) => Some((v * a * 100.0).round() / 100.0),
        _ => None,
    };

    (input_v, input_a, input_w)
}

fn sample_once(
    device: &str,
    show_on_battery: bool,
    chinese: bool,
    tracker: &mut ExitTracker,
) -> Option<ChargeSnapshot> {
    let root = Path::new("/sys");
    let supplies = root.join("class/power_supply");
    let source_name = if device == "piano" {
        "xiaomi-mca-usb"
    } else {
        "qcom-battmgr-usb"
    };
    let cell_names: &[&str] = if device == "piano" {
        &["bq27z561-0", "bq27z561-1"]
    } else {
        &["qcom-battmgr-bat"]
    };
    let source = supplies.join(source_name);

    let online_raw = read_i64(&source.join("online")).unwrap_or(0) as i32;
    let online = online_raw > 0;
    let (inhibit_supported, inhibited) = read_charge_behaviour(&supplies);

    let mut snap = ChargeSnapshot {
        device: device.to_string(),
        visible_in_panel: online || show_on_battery,
        show_on_battery,
        online,
        online_raw,
        inhibit_supported,
        inhibited,
        ..Default::default()
    };

    // Key energy optimization (matching upstream GNOME):
    // When on battery and show_on_battery is false, skip reading qcom-battmgr-bat
    // sysfs completely to avoid waking ADSP/PMIC GLINK.
    if !online && !show_on_battery {
        tracker.update(device, false, None, None, None, None, None);
        return Some(snap);
    }

    let usb_type = read_str(&source.join("usb_type"));
    let contract_path = source.join(if device == "piano" {
        "xiaomi/charge_profile"
    } else {
        "charge_contract"
    });
    let contract_raw = read_str(&contract_path).unwrap_or_default();
    let fields = parse_contract_fields(&contract_raw);

    let partner = fs::metadata(root.join("class/typec/port0-partner"))
        .ok()
        .map(|m| m.ino());

    let wake_name = if device == "piano" {
        "xiaomi-mca-charge"
    } else {
        "qcom-battmgr-charge"
    };
    snap.awake = read_wakeup_active(root, wake_name);

    if online {
        let uv = read_i64(&source.join("voltage_now"));
        let ua = read_i64(&source.join("current_now"));
        let (input_v, input_a, input_w) =
            resolve_input_metrics(device, online, uv, ua, &fields);
        snap.input_v = input_v;
        snap.input_a = input_a;
        snap.input_w = input_w;
    }

    let mut cells = Vec::with_capacity(cell_names.len());
    let mut total_watts = 0.0;
    let mut all_watts_ok = true;
    let mut total_rem_wh = 0.0;
    let mut all_rem_ok = true;

    for (idx, cname) in cell_names.iter().enumerate() {
        let node = supplies.join(cname);
        let v = read_i64(&node.join("voltage_now"));
        let i = read_i64(&node.join("current_now"));
        let t = read_i64(&node.join("temp"));
        let full = read_i64(&node.join("charge_full"));
        let soc = read_i64(&node.join("capacity"));

        if idx == 0 {
            snap.status = read_str(&node.join("status")).unwrap_or_else(|| "Unknown".to_string());
            snap.capacity = soc.unwrap_or(0) as i32;
            snap.voltage_v = v.filter(|&x| x > 0).map(|x| (x as f64) / 1e6).unwrap_or(0.0);
            snap.temp_c = t.map(|x| (x as f64) / 10.0).unwrap_or(0.0);
        }

        let volts = v.filter(|&x| x > 0).map(|x| (x as f64) / 1e6);
        let temp_c = t.map(|x| (x as f64) / 10.0);
        let watts = match (v.filter(|&x| x > 0), i) {
            (Some(vv), Some(ii)) => {
                let w = (vv as f64) * (ii as f64) / 1e12;
                total_watts += w;
                Some(w)
            }
            _ => {
                all_watts_ok = false;
                None
            }
        };
        let remaining_wh = match (v.filter(|&x| x > 0), full.filter(|&x| x > 0), soc.filter(|&x| (0..=100).contains(&x))) {
            (Some(vv), Some(ff), Some(ss)) => {
                let wh = (vv as f64) * (ff as f64) / 1e12 * (1.0 - (ss as f64) / 100.0);
                total_rem_wh += wh;
                Some(wh)
            }
            _ => {
                all_rem_ok = false;
                None
            }
        };
        cells.push(CellInfo {
            volts,
            temp_c,
            watts,
            remaining_wh,
        });
    }

    if all_watts_ok {
        snap.power_w = (total_watts * 100.0).round() / 100.0;
    }
    if online && all_watts_ok && total_watts > 0.0 && all_rem_ok {
        snap.eta_min = Some((60.0 * total_rem_wh / total_watts).round() as i64);
    }
    snap.cells = cells;

    let (path, mv, ma) = if online {
        path_details(device, &source, &fields, usb_type.as_deref())
    } else {
        (None, None, None)
    };
    let is_serial = path.as_deref() == Some("SUPERVOOC") && fields.contains_key("request_code");
    snap.path = path;
    snap.request_v = mv.filter(|&v| v > 0).map(|v| (v as f64) / 1000.0);
    snap.request_a = ma
        .filter(|&a| a > 0 || (is_serial && a == 0))
        .map(|a| (a as f64) / 1000.0);

    let serial_info = if is_serial {
        Some((
            field_i64(&fields, "rehandshakes"),
            fields
                .get("svooc_last_exit")
                .or_else(|| fields.get("last_exit"))
                .map(|s| s.as_str()),
        ))
    } else {
        None
    };

    let secondary_key = if device == "piano" { "hv_exit" } else { "fixed_exit" };
    let (exits, reason) = tracker.update(
        device,
        online,
        partner,
        field_i64(&fields, "exits"),
        fields.get("last_exit").map(|s| s.as_str()),
        fields.get(secondary_key).map(|s| s.as_str()),
        serial_info,
    );
    snap.exits = if online { exits } else { None };
    snap.reason = if online { reason.clone() } else { None };
    snap.reason_text = if online {
        reason
            .as_deref()
            .filter(|r| *r != "none")
            .map(|r| translate_reason(r, chinese))
    } else {
        None
    };

    // Atomic online consistency check (matches upstream tablet-charge-display):
    // discard torn snapshot if cable was plugged/unplugged mid-read.
    if read_i64(&source.join("online")).unwrap_or(-1) as i32 != online_raw {
        return None;
    }
    Some(snap)
}

#[derive(Clone)]
pub struct ChargeHandle {
    device: String,
    chinese: bool,
    config: Arc<RwLock<ChargeConfig>>,
    cache: Arc<RwLock<ChargeSnapshot>>,
    tracker: Arc<Mutex<ExitTracker>>,
    refresh_notify: Arc<Notify>,
}

impl ChargeHandle {
    pub async fn get(&self, force_refresh: bool) -> ChargeSnapshot {
        if force_refresh {
            let snap = self.refresh_now().await;
            self.refresh_notify.notify_waiters();
            snap
        } else {
            self.cache.read().await.clone()
        }
    }

    pub async fn set_show_on_battery(&self, show: bool) -> ChargeSnapshot {
        {
            let mut cfg = self.config.write().await;
            cfg.show_on_battery = show;
            save_config(&cfg);
        }
        let snap = self.refresh_now().await;
        self.refresh_notify.notify_waiters();
        snap
    }

    async fn refresh_now(&self) -> ChargeSnapshot {
        let show = self.config.read().await.show_on_battery;
        let mut tr = self.tracker.lock().await;
        let maybe = sample_once(&self.device, show, self.chinese, &mut tr);
        drop(tr);
        if let Some(snap) = maybe {
            *self.cache.write().await = snap.clone();
            snap
        } else {
            self.cache.read().await.clone()
        }
    }
}

pub fn spawn_charge(
    mut power_rx: watch::Receiver<PowerState>,
    power_event: Arc<Notify>,
) -> ChargeHandle {
    let device = read_str(Path::new("/usr/share/tablet-charge/device"))
        .filter(|d| matches!(d.as_str(), "erhai" | "piano" | "liuqin"))
        .unwrap_or_else(|| "erhai".to_string());
    let chinese = is_chinese_locale();
    let cfg = load_config();
    let mut init_tracker = ExitTracker::new();
    let init_snap = sample_once(&device, cfg.show_on_battery, chinese, &mut init_tracker).unwrap_or_default();

    let handle = ChargeHandle {
        device,
        chinese,
        config: Arc::new(RwLock::new(cfg)),
        cache: Arc::new(RwLock::new(init_snap)),
        tracker: Arc::new(Mutex::new(init_tracker)),
        refresh_notify: Arc::new(Notify::new()),
    };

    let worker = handle.clone();
    tokio::spawn(async move {
        loop {
            let pstate = *power_rx.borrow();
            let show = worker.config.read().await.show_on_battery;

            // Pause polling when screen is off/locked/sleeping.
            // When locked or sleeping, stay purely event-driven (0 Hz).
            // When unlocked but DPMS is off, re-check DPMS every 5s because bare DPMS wake
            // does not emit ScreenSaver/PrepareForSleep D-Bus signals.
            if pstate.should_pause() {
                if pstate.locked || pstate.sleeping {
                    tokio::select! {
                        _ = power_rx.changed() => {}
                        _ = power_event.notified() => {}
                        _ = worker.refresh_notify.notified() => {}
                    }
                } else {
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                        _ = power_rx.changed() => {}
                        _ = power_event.notified() => {}
                        _ = worker.refresh_notify.notified() => {}
                    }
                }
                continue;
            }

            let snap = worker.refresh_now().await;

            // Adaptive cadence matching upstream GNOME:
            // - Online (charging): 2s
            // - On battery + show_on_battery: 30s
            // - On battery + hidden: event-only (0 Hz!)
            if !snap.online && !show {
                tokio::select! {
                    _ = power_rx.changed() => {}
                    _ = power_event.notified() => {}
                    _ = worker.refresh_notify.notified() => {}
                }
            } else {
                let interval = if snap.online {
                    Duration::from_secs(2)
                } else {
                    Duration::from_secs(5)
                };
                tokio::select! {
                    _ = tokio::time::sleep(interval) => {}
                    _ = power_rx.changed() => {}
                    _ = power_event.notified() => {}
                    _ = worker.refresh_notify.notified() => {}
                }
            }
        }
    });

    handle
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(actual: Option<f64>, expected: f64) {
        let val = actual.expect("expected Some(f64)");
        assert!(
            (val - expected).abs() < 1e-6,
            "expected {expected}, got {val}"
        );
    }

    #[test]
    fn buck_normal_charging_uses_current_now() {
        let fields = parse_contract_fields("protocol=none state=idle pump=0 pump_ibus_ma=0");
        let (v, a, w) = resolve_input_metrics(
            "erhai",
            true,
            Some(9_000_000),
            Some(2_000_000),
            &fields,
        );
        approx_eq(v, 9.0);
        approx_eq(a, 2.0);
        approx_eq(w, 18.0);
    }

    #[test]
    fn buck_charging_ignores_stale_pump_ibus_when_pump_off() {
        let fields = parse_contract_fields("protocol=none state=idle pump=0 pump_ibus_ma=4000");
        let (v, a, w) = resolve_input_metrics(
            "erhai",
            true,
            Some(9_000_000),
            Some(1_500_000),
            &fields,
        );
        approx_eq(v, 9.0);
        approx_eq(a, 1.5);
        approx_eq(w, 13.5);
    }

    #[test]
    fn pps_pump_on_buck_zero_falls_back_to_pump_ibus_ma() {
        let fields = parse_contract_fields(
            "protocol=pps state=charging request_mv=9500 request_ma=4200 pump=1 pump_ibus_ma=4200",
        );
        let (v, a, w) = resolve_input_metrics(
            "erhai",
            true,
            Some(9_500_000),
            Some(0),
            &fields,
        );
        approx_eq(v, 9.5);
        approx_eq(a, 4.2);
        approx_eq(w, 39.9);
    }

    #[test]
    fn supervooc_pump_on_negative_ibus_falls_back_to_buck() {
        let fields = parse_contract_fields(
            "protocol=supervooc state=charging pump=1 pump_ibus_ma=-1 vbus_mv=10500",
        );
        let (v, a, w) = resolve_input_metrics(
            "erhai",
            true,
            Some(10_500_000),
            Some(0),
            &fields,
        );
        approx_eq(v, 10.5);
        approx_eq(a, 0.0);
        approx_eq(w, 0.0);
    }

    #[test]
    fn supervooc_vbus_mv_fallback_when_voltage_now_zero_or_missing() {
        let fields = parse_contract_fields(
            "protocol=supervooc state=charging pump=1 pump_ibus_ma=5500 vbus_mv=10200",
        );
        let (v1, a1, w1) = resolve_input_metrics("erhai", true, Some(0), Some(0), &fields);
        approx_eq(v1, 10.2);
        approx_eq(a1, 5.5);
        approx_eq(w1, 56.1);

        let (v2, a2, w2) = resolve_input_metrics("erhai", true, None, None, &fields);
        approx_eq(v2, 10.2);
        approx_eq(a2, 5.5);
        approx_eq(w2, 56.1);
    }

    #[test]
    fn future_kernel_aggregated_current_does_not_double_count() {
        let fields = parse_contract_fields(
            "protocol=pps state=charging pump=1 pump_ibus_ma=4200",
        );
        let (v, a, w) = resolve_input_metrics(
            "erhai",
            true,
            Some(9_000_000),
            Some(4_350_000),
            &fields,
        );
        approx_eq(v, 9.0);
        approx_eq(a, 4.35);
        approx_eq(w, 39.15);
    }

    #[test]
    fn unplugged_returns_none_even_with_stale_fields() {
        let fields = parse_contract_fields(
            "protocol=pps state=charging pump=1 pump_ibus_ma=3000 vbus_mv=9000",
        );
        let (v, a, w) = resolve_input_metrics(
            "erhai",
            false,
            Some(5_000_000),
            Some(500_000),
            &fields,
        );
        assert!(v.is_none());
        assert!(a.is_none());
        assert!(w.is_none());
    }

    #[test]
    fn non_erhai_device_does_not_apply_erhai_pump_fallback() {
        let fields = parse_contract_fields("pump=1 pump_ibus_ma=4200 vbus_mv=9000");
        let (v, a, w) = resolve_input_metrics(
            "piano",
            true,
            Some(9_000_000),
            Some(0),
            &fields,
        );
        approx_eq(v, 9.0);
        approx_eq(a, 0.0);
        approx_eq(w, 0.0);

        let (v_missing, a_missing, w_missing) =
            resolve_input_metrics("piano", true, None, Some(1_000_000), &fields);
        assert!(v_missing.is_none());
        approx_eq(a_missing, 1.0);
        assert!(w_missing.is_none());
    }
}
