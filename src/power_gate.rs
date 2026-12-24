use std::fs;
use std::path::Path;
use std::sync::Arc;
use futures_util::StreamExt;
use tokio::sync::{watch, Notify};
use zbus::{proxy, Connection};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PowerState {
    pub locked: bool,
    pub sleeping: bool,
    pub on_battery: bool,
}

impl PowerState {
    pub fn should_pause(&self) -> bool {
        self.locked || self.sleeping || !is_drm_dpms_on()
    }
}

pub struct PowerGate {
    pub state_rx: watch::Receiver<PowerState>,
    pub power_event: Arc<Notify>,
}

/// Zero-IPC in-kernel DRM connector DPMS check (avoids waking ADSP/PMIC when display is off).
pub fn is_drm_dpms_on() -> bool {
    let drm = Path::new("/sys/class/drm");
    let Ok(entries) = fs::read_dir(drm) else {
        return true;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.contains("-DSI-") || name_str.contains("-eDP-") {
            let dpms = entry.path().join("dpms");
            if let Ok(val) = fs::read_to_string(dpms) {
                return val.trim().eq_ignore_ascii_case("On");
            }
        }
    }
    true
}

#[proxy(
    interface = "org.freedesktop.ScreenSaver",
    default_service = "org.freedesktop.ScreenSaver",
    default_path = "/ScreenSaver"
)]
trait ScreenSaver {
    #[zbus(signal)]
    fn active_changed(&self, active: bool) -> zbus::Result<()>;

    fn get_active(&self) -> zbus::Result<bool>;
}

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait LoginManager {
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

#[proxy(
    interface = "org.freedesktop.UPower",
    default_service = "org.freedesktop.UPower",
    default_path = "/org/freedesktop/UPower"
)]
trait UPower {
    #[zbus(property)]
    fn on_battery(&self) -> zbus::Result<bool>;
}

pub async fn start_power_gate(session: Connection, system: Connection) -> PowerGate {
    let init_locked = match ScreenSaverProxy::new(&session).await {
        Ok(p) => p.get_active().await.unwrap_or(false),
        Err(_) => false,
    };
    let init_on_battery = match UPowerProxy::new(&system).await {
        Ok(p) => p.on_battery().await.unwrap_or(true),
        Err(_) => true,
    };

    let (tx, rx) = watch::channel(PowerState {
        locked: init_locked,
        sleeping: false,
        on_battery: init_on_battery,
    });
    let power_event = Arc::new(Notify::new());

    // ScreenSaver watcher (session bus)
    {
        let tx = tx.clone();
        let ev = power_event.clone();
        tokio::spawn(async move {
            let Ok(proxy) = ScreenSaverProxy::new(&session).await else {
                return;
            };
            let Ok(mut stream) = proxy.receive_active_changed().await else {
                return;
            };
            while let Some(sig) = stream.next().await {
                if let Ok(args) = sig.args() {
                    let active = *args.active();
                    tx.send_modify(|s| s.locked = active);
                    ev.notify_waiters();
                }
            }
        });
    }

    // login1 PrepareForSleep watcher (system bus)
    {
        let tx = tx.clone();
        let ev = power_event.clone();
        let sys = system.clone();
        tokio::spawn(async move {
            let Ok(proxy) = LoginManagerProxy::new(&sys).await else {
                return;
            };
            let Ok(mut stream) = proxy.receive_prepare_for_sleep().await else {
                return;
            };
            while let Some(sig) = stream.next().await {
                if let Ok(args) = sig.args() {
                    let start = *args.start();
                    tx.send_modify(|s| s.sleeping = start);
                    ev.notify_waiters();
                }
            }
        });
    }

    // UPower OnBattery watcher (system bus)
    {
        let tx = tx.clone();
        let ev = power_event.clone();
        tokio::spawn(async move {
            let Ok(proxy) = UPowerProxy::new(&system).await else {
                return;
            };
            let mut stream = proxy.receive_on_battery_changed().await;
            while let Some(change) = stream.next().await {
                if let Ok(val) = change.get().await {
                    tx.send_modify(|s| s.on_battery = val);
                    ev.notify_waiters();
                }
            }
        });
    }

    PowerGate {
        state_rx: rx,
        power_event,
    }
}
