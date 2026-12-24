use std::fs;
use std::path::Path;
use std::time::Duration;
use serde::Serialize;
use tokio::sync::{mpsc, oneshot};
use zbus::{proxy, Connection};

const LED_NAMES: [&str; 2] = ["white:flash-0", "white:flash-1"];
const FALLBACK_MAX_BRIGHTNESS: u32 = 255;
const MAX_LEVEL_FRACTION: f64 = 0.8; // 80% of driver max_brightness (204/255)
const DEFAULT_ON_FRACTION: f64 = 0.33;
const SETTLE_MS: u64 = 220; // Upstream slider settle wait to avoid strobe during drag
const PACE_MS: u64 = 90;    // Upstream min spacing between flash-LED controller writes
const PACE_MAX_TICKS: u32 = 45;

#[derive(Clone, Debug)]
struct LedInfo {
    name: &'static str,
    max_safe: u32,
}

#[derive(Clone, Debug, Serialize)]
pub struct TorchStatus {
    pub available: bool,
    pub level: u32,
    pub max: u32,
    pub on: bool,
    pub pct: u32,
}

fn find_leds() -> Vec<LedInfo> {
    let mut out = Vec::new();
    for &name in &LED_NAMES {
        let dir = format!("/sys/class/leds/{name}");
        if Path::new(&dir).exists() {
            let hw_max = fs::read_to_string(format!("{dir}/max_brightness"))
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .filter(|&v| v > 0)
                .unwrap_or(FALLBACK_MAX_BRIGHTNESS);
            let max_safe = ((hw_max as f64) * MAX_LEVEL_FRACTION).round().max(1.0) as u32;
            out.push(LedInfo { name, max_safe });
        }
    }
    out
}

fn read_led_brightness(name: &str) -> Option<u32> {
    fs::read_to_string(format!("/sys/class/leds/{name}/brightness"))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
}

pub fn read_status() -> TorchStatus {
    let leds = find_leds();
    if leds.is_empty() {
        return TorchStatus {
            available: false,
            level: 0,
            max: ((FALLBACK_MAX_BRIGHTNESS as f64) * MAX_LEVEL_FRACTION).round() as u32,
            on: false,
            pct: 0,
        };
    }
    let max_safe = leds.iter().map(|l| l.max_safe).min().unwrap_or(204);
    let raw = read_led_brightness(leds[0].name).unwrap_or(0);
    let clamped = raw.min(max_safe);
    let pct = ((clamped as f64) * 100.0 / (max_safe as f64)).round() as u32;
    TorchStatus {
        available: true,
        level: clamped,
        max: max_safe,
        on: raw > 0,
        pct,
    }
}

#[proxy(
    interface = "org.freedesktop.login1.Session",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1/session/auto"
)]
trait LoginSession {
    fn set_brightness(&self, subsystem: &str, name: &str, brightness: u32) -> zbus::Result<()>;
}

pub enum TorchRequest {
    Status(oneshot::Sender<TorchStatus>),
    Toggle(oneshot::Sender<TorchStatus>),
    Set {
        level: u32,
        immediate: bool,
        reply: oneshot::Sender<TorchStatus>,
    },
    ShutdownOff(oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct TorchHandle {
    tx: mpsc::Sender<TorchRequest>,
}

impl TorchHandle {
    pub async fn status(&self) -> TorchStatus {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send(TorchRequest::Status(tx)).await;
        rx.await.unwrap_or_else(|_| read_status())
    }

    pub async fn toggle(&self) -> TorchStatus {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send(TorchRequest::Toggle(tx)).await;
        rx.await.unwrap_or_else(|_| read_status())
    }

    pub async fn set(&self, level: u32, immediate: bool) -> TorchStatus {
        let (tx, rx) = oneshot::channel();
        let _ = self
            .tx
            .send(TorchRequest::Set {
                level,
                immediate,
                reply: tx,
            })
            .await;
        rx.await.unwrap_or_else(|_| read_status())
    }

    pub async fn shutdown_off(&self) {
        let (tx, rx) = oneshot::channel();
        if self.tx.send(TorchRequest::ShutdownOff(tx)).await.is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(2), rx).await;
        }
    }
}

/// Paced writer with readback verification (matches upstream erhai-torch@erhai.local):
/// Writes at most one LED per PACE_MS (90ms) tick and verifies every LED reads back
/// the requested level, preventing leds-qcom-flash current-budget races.
async fn pump_target(
    proxy: &LoginSessionProxy<'_>,
    target: u32,
    rx: &mut mpsc::Receiver<TorchRequest>,
) -> Option<TorchRequest> {
    let leds = find_leds();
    if leds.is_empty() {
        return None;
    }

    let mut ticks = 0u32;
    loop {
        let mut mismatch: Option<&LedInfo> = None;
        for led in &leds {
            let want = target.min(led.max_safe);
            let have = read_led_brightness(led.name).unwrap_or(u32::MAX);
            if have != want {
                mismatch = Some(led);
                break;
            }
        }

        let Some(led) = mismatch else {
            return None;
        };

        let want = target.min(led.max_safe);
        if let Err(e) = proxy.set_brightness("leds", led.name, want).await {
            eprintln!("[torch] set_brightness({}, {want}) failed: {e}", led.name);
            return None;
        }

        ticks += 1;
        if ticks >= PACE_MAX_TICKS {
            eprintln!("[torch] flash controller did not converge to {target} after {ticks} ticks");
            return None;
        }

        // Wait PACE_MS while still allowing newer requests to preempt
        match tokio::time::timeout(Duration::from_millis(PACE_MS), rx.recv()).await {
            Ok(Some(TorchRequest::Status(r))) => {
                let max_safe = leds.iter().map(|l| l.max_safe).min().unwrap_or(204);
                let lv = target.min(max_safe);
                let _ = r.send(TorchStatus {
                    available: true,
                    level: lv,
                    max: max_safe,
                    on: lv > 0,
                    pct: ((lv as f64) * 100.0 / (max_safe as f64)).round() as u32,
                });
            }
            Ok(Some(newer)) => return Some(newer),
            Ok(None) => return None,
            Err(_) => {} // tick elapsed, continue next LED / verify readback
        }
    }
}

pub fn spawn_torch(system: Connection) -> TorchHandle {
    let (tx, mut rx) = mpsc::channel::<TorchRequest>(32);
    tokio::spawn(async move {
        let proxy = match LoginSessionProxy::new(&system).await {
            Ok(p) => Some(p),
            Err(e) => {
                eprintln!("[torch] login1 session proxy failed: {e}");
                None
            }
        };

        let mut pending: Option<TorchRequest> = None;
        loop {
            let req = match pending.take() {
                Some(r) => r,
                None => match rx.recv().await {
                    Some(r) => r,
                    None => break,
                },
            };

            match req {
                TorchRequest::Status(reply) => {
                    let _ = reply.send(read_status());
                }
                TorchRequest::ShutdownOff(reply) => {
                    if let Some(p) = &proxy {
                        for led in find_leds() {
                            let _ = p.set_brightness("leds", led.name, 0).await;
                        }
                    }
                    let _ = reply.send(());
                    break;
                }
                TorchRequest::Toggle(reply) => {
                    let st = read_status();
                    let target = if st.on {
                        0
                    } else {
                        ((st.max as f64) * DEFAULT_ON_FRACTION).round().max(1.0) as u32
                    };
                    // Reply immediately with intended target so UI stays snappy
                    let _ = reply.send(TorchStatus {
                        available: st.available,
                        level: target,
                        max: st.max,
                        on: target > 0,
                        pct: ((target as f64) * 100.0 / (st.max as f64)).round() as u32,
                    });
                    if let Some(p) = &proxy {
                        pending = pump_target(p, target, &mut rx).await;
                    }
                }
                TorchRequest::Set {
                    level,
                    immediate,
                    reply,
                } => {
                    let st = read_status();
                    let mut target = level.min(st.max);
                    let mut replies = vec![reply];

                    if !immediate {
                        // Upstream SETTLE_MS (220ms) trailing debounce for slider drags
                        loop {
                            match tokio::time::timeout(Duration::from_millis(SETTLE_MS), rx.recv()).await {
                                Ok(Some(TorchRequest::Set {
                                    level: v,
                                    immediate: imm,
                                    reply: r,
                                })) => {
                                    target = v.min(st.max);
                                    replies.push(r);
                                    if imm {
                                        break;
                                    }
                                }
                                Ok(Some(TorchRequest::Status(r))) => {
                                    let _ = r.send(TorchStatus {
                                        available: st.available,
                                        level: target,
                                        max: st.max,
                                        on: target > 0,
                                        pct: ((target as f64) * 100.0 / (st.max as f64)).round() as u32,
                                    });
                                }
                                Ok(Some(other)) => {
                                    pending = Some(other);
                                    break;
                                }
                                Ok(None) | Err(_) => break,
                            }
                        }
                    }

                    let out = TorchStatus {
                        available: st.available,
                        level: target,
                        max: st.max,
                        on: target > 0,
                        pct: ((target as f64) * 100.0 / (st.max as f64)).round() as u32,
                    };
                    for r in replies {
                        let _ = r.send(out.clone());
                    }
                    if pending.is_none() {
                        if let Some(p) = &proxy {
                            pending = pump_target(p, target, &mut rx).await;
                        }
                    }
                }
            }
        }
    });
    TorchHandle { tx }
}
