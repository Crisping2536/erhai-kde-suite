use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};
use futures_util::StreamExt;
use tokio::sync::watch;
use zbus::{proxy, Connection};

use crate::power_gate::PowerState;

const CURVE_PATH: &str = "/usr/share/gnome-settings-daemon/ambient-brightness-curve";

#[proxy(
    interface = "net.hadess.SensorProxy",
    default_service = "net.hadess.SensorProxy",
    default_path = "/net/hadess/SensorProxy"
)]
trait SensorProxy {
    fn claim_light(&self) -> zbus::Result<()>;
    fn release_light(&self) -> zbus::Result<()>;

    #[zbus(property)]
    fn has_ambient_light(&self) -> zbus::Result<bool>;

    #[zbus(property)]
    fn light_level(&self) -> zbus::Result<f64>;
}

#[proxy(
    interface = "org.kde.Solid.PowerManagement.Actions.BrightnessControl",
    default_service = "org.kde.Solid.PowerManagement",
    default_path = "/org/kde/Solid/PowerManagement/Actions/BrightnessControl"
)]
trait BrightnessControl {
    fn brightness(&self) -> zbus::Result<i32>;
    fn brightness_max(&self) -> zbus::Result<i32>;
    fn set_brightness_silent(&self, value: i32) -> zbus::Result<()>;
}

fn load_curve(path: &Path) -> Vec<(f64, f64)> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut pts: Vec<(f64, f64)> = raw
        .lines()
        .filter_map(|line| {
            let s = line.trim();
            if s.is_empty() || s.starts_with('#') {
                return None;
            }
            let mut it = s.split_whitespace();
            let x = it.next()?.parse::<f64>().ok()?;
            let y = it.next()?.parse::<f64>().ok()?;
            Some((x, y))
        })
        .collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts
}

fn interp_pct(curve: &[(f64, f64)], lux: f64) -> f64 {
    if curve.is_empty() {
        return 50.0;
    }
    if lux <= curve[0].0 {
        return curve[0].1;
    }
    if lux >= curve[curve.len() - 1].0 {
        return curve[curve.len() - 1].1;
    }
    for w in curve.windows(2) {
        let (x0, y0) = w[0];
        let (x1, y1) = w[1];
        if x0 <= lux && lux <= x1 {
            let t = if x1 > x0 { (lux - x0) / (x1 - x0) } else { 0.0 };
            return y0 + t * (y1 - y0);
        }
    }
    curve[curve.len() - 1].1
}

async fn try_sync_claim(
    sensor: &SensorProxyProxy<'_>,
    claimed: &mut bool,
    paused: bool,
) -> bool {
    if paused {
        if *claimed {
            let _ = sensor.release_light().await;
            *claimed = false;
            println!("[als] released ambient light sensor (screen off / sleep)");
        }
        return false;
    }
    if !*claimed {
        if sensor.has_ambient_light().await.unwrap_or(false) {
            if sensor.claim_light().await.is_ok() {
                *claimed = true;
                println!("[als] claimed ambient light sensor");
                return true;
            }
        }
    }
    false
}

pub fn spawn_als(
    session: Connection,
    system: Connection,
    mut power_rx: watch::Receiver<PowerState>,
) {
    let curve = load_curve(Path::new(CURVE_PATH));
    if curve.is_empty() {
        eprintln!("[als] curve missing/empty at {CURVE_PATH}, skipping M2");
        return;
    }

    tokio::spawn(async move {
        let Ok(sensor) = SensorProxyProxy::new(&system).await else {
            eprintln!("[als] failed to create SensorProxy proxy");
            return;
        };
        let pm = BrightnessControlProxy::new(&session).await.ok();

        let mut claimed = false;
        let mut last_lux: Option<f64> = None;
        let mut last_applied: Option<i32> = None;
        let mut manual_pause_until: Option<Instant> = None;
        let mut last_apply_at = Instant::now() - Duration::from_secs(10);

        let mut light_stream = sensor.receive_light_level_changed().await;
        let mut has_stream = sensor.receive_has_ambient_light_changed().await;

        let init_paused = power_rx.borrow().should_pause();
        if try_sync_claim(&sensor, &mut claimed, init_paused).await {
            if let Ok(lux) = sensor.light_level().await {
                apply_lux(
                    &curve,
                    pm.as_ref(),
                    lux,
                    &mut last_lux,
                    &mut last_applied,
                    &mut manual_pause_until,
                    &mut last_apply_at,
                )
                .await;
            }
        }

        loop {
            tokio::select! {
                res = power_rx.changed() => {
                    if res.is_err() {
                        break;
                    }
                    let paused = power_rx.borrow().should_pause();
                    if try_sync_claim(&sensor, &mut claimed, paused).await {
                        if let Ok(lux) = sensor.light_level().await {
                            apply_lux(
                                &curve,
                                pm.as_ref(),
                                lux,
                                &mut last_lux,
                                &mut last_applied,
                                &mut manual_pause_until,
                                &mut last_apply_at,
                            ).await;
                        }
                    }
                }
                Some(ev) = has_stream.next() => {
                    let has = ev.get().await.unwrap_or(false);
                    let paused = power_rx.borrow().should_pause();
                    if has && !paused {
                        if try_sync_claim(&sensor, &mut claimed, false).await {
                            if let Ok(lux) = sensor.light_level().await {
                                apply_lux(
                                    &curve,
                                    pm.as_ref(),
                                    lux,
                                    &mut last_lux,
                                    &mut last_applied,
                                    &mut manual_pause_until,
                                    &mut last_apply_at,
                                ).await;
                            }
                        }
                    } else if !has {
                        claimed = false;
                    }
                }
                Some(ev) = light_stream.next() => {
                    if !claimed || power_rx.borrow().should_pause() {
                        continue;
                    }
                    if let Ok(lux) = ev.get().await {
                        apply_lux(
                            &curve,
                            pm.as_ref(),
                            lux,
                            &mut last_lux,
                            &mut last_applied,
                            &mut manual_pause_until,
                            &mut last_apply_at,
                        ).await;
                    }
                }
            }
        }
    });
}

async fn apply_lux(
    curve: &[(f64, f64)],
    pm: Option<&BrightnessControlProxy<'_>>,
    lux: f64,
    last_lux: &mut Option<f64>,
    last_applied: &mut Option<i32>,
    manual_pause_until: &mut Option<Instant>,
    last_apply_at: &mut Instant,
) {
    let now = Instant::now();
    if let Some(until) = *manual_pause_until {
        if now < until {
            return;
        }
        *manual_pause_until = None;
    }
    if now.duration_since(*last_apply_at) < Duration::from_millis(300) {
        return;
    }
    if let Some(prev) = *last_lux {
        if (lux - prev).abs() < (prev * 0.15).max(2.0) {
            return;
        }
    }
    let Some(pm) = pm else {
        return;
    };
    let (Ok(max_b), Ok(cur_b)) = (pm.brightness_max().await, pm.brightness().await) else {
        return;
    };
    if let Some(prev_b) = *last_applied {
        let thresh = ((max_b as f64) * 0.04) as i32;
        if (cur_b - prev_b).abs() > thresh.max(10) {
            *manual_pause_until = Some(now + Duration::from_secs(600));
            *last_applied = None;
            return;
        }
    }
    let pct = interp_pct(curve, lux);
    let target = ((max_b as f64) * pct / 100.0).round() as i32;
    let target = target.clamp(1, max_b);
    let min_step = (((max_b as f64) * 0.02) as i32).max(8);
    if last_applied.is_none() || (target - cur_b).abs() >= min_step {
        if pm.set_brightness_silent(target).await.is_ok() {
            *last_applied = Some(target);
            *last_lux = Some(lux);
            *last_apply_at = now;
        }
    }
}
