use std::fs;
use std::time::Duration;
use serde::Serialize;
use tokio::sync::{mpsc, oneshot};
use zbus::{proxy, Connection};

const LEDS: [&str; 2] = ["white:flash-0", "white:flash-1"];
pub const MAX_SAFE: u32 = 204; // 80% of 255 safety ceiling
pub const DEFAULT_ON: u32 = 67; // ~33% of MAX_SAFE

#[derive(Clone, Debug, Serialize)]
pub struct TorchStatus {
    pub level: u32,
    pub max: u32,
    pub on: bool,
    pub pct: u32,
}

impl TorchStatus {
    pub fn from_level(level: u32) -> Self {
        let level = level.min(MAX_SAFE);
        let pct = ((level as f64) * 100.0 / (MAX_SAFE as f64)).round() as u32;
        Self {
            level,
            max: MAX_SAFE,
            on: level > 0,
            pct,
        }
    }
}

pub fn read_level() -> u32 {
    LEDS.iter()
        .filter_map(|name| {
            fs::read_to_string(format!("/sys/class/leds/{name}/brightness"))
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
        })
        .max()
        .unwrap_or(0)
        .min(MAX_SAFE)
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
    Set(u32, oneshot::Sender<TorchStatus>),
}

#[derive(Clone)]
pub struct TorchHandle {
    tx: mpsc::Sender<TorchRequest>,
}

impl TorchHandle {
    pub async fn status(&self) -> TorchStatus {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send(TorchRequest::Status(tx)).await;
        rx.await.unwrap_or_else(|_| TorchStatus::from_level(read_level()))
    }

    pub async fn toggle(&self) -> TorchStatus {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send(TorchRequest::Toggle(tx)).await;
        rx.await.unwrap_or_else(|_| TorchStatus::from_level(read_level()))
    }

    pub async fn set(&self, val: u32) -> TorchStatus {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send(TorchRequest::Set(val.min(MAX_SAFE), tx)).await;
        rx.await.unwrap_or_else(|_| TorchStatus::from_level(read_level()))
    }
}

async fn apply_leds(proxy: &LoginSessionProxy<'_>, val: u32) -> Result<(), zbus::Error> {
    let val = val.min(MAX_SAFE);
    for (i, name) in LEDS.iter().enumerate() {
        if i > 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        proxy.set_brightness("leds", name, val).await?;
    }
    Ok(())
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

        while let Some(req) = rx.recv().await {
            match req {
                TorchRequest::Status(reply) => {
                    let _ = reply.send(TorchStatus::from_level(read_level()));
                }
                TorchRequest::Toggle(reply) => {
                    let cur = read_level();
                    let target = if cur > 0 { 0 } else { DEFAULT_ON };
                    if let Some(p) = &proxy {
                        if let Err(e) = apply_leds(p, target).await {
                            eprintln!("[torch] toggle set_brightness({target}) failed: {e}");
                        }
                    }
                    let _ = reply.send(TorchStatus::from_level(read_level()));
                }
                TorchRequest::Set(mut target, reply) => {
                    // Coalesce rapid slider drags over a short window to avoid LED spam
                    let mut replies = vec![reply];
                    let deadline = tokio::time::Instant::now() + Duration::from_millis(60);
                    loop {
                        let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
                        if remain.is_zero() {
                            break;
                        }
                        match tokio::time::timeout(remain, rx.recv()).await {
                            Ok(Some(TorchRequest::Set(v, r))) => {
                                target = v;
                                replies.push(r);
                            }
                            Ok(Some(TorchRequest::Status(r))) => {
                                let _ = r.send(TorchStatus::from_level(target));
                            }
                            Ok(Some(TorchRequest::Toggle(r))) => {
                                target = if target > 0 { 0 } else { DEFAULT_ON };
                                replies.push(r);
                                break;
                            }
                            _ => break,
                        }
                    }
                    if let Some(p) = &proxy {
                        if let Err(e) = apply_leds(p, target).await {
                            eprintln!("[torch] set_brightness({target}) failed: {e}");
                        }
                    }
                    let st = TorchStatus::from_level(read_level());
                    for r in replies {
                        let _ = r.send(st.clone());
                    }
                }
            }
        }
    });
    TorchHandle { tx }
}
