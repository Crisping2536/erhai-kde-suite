use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::sync::mpsc;

#[derive(Clone, Debug, Deserialize)]
pub struct SpeakerConfig {
    pub mixer_nodes: Vec<String>,
    pub routes: HashMap<String, Vec<usize>>,
    pub control_node: String,
}

struct WlOutputState {
    name: String,
    transform: u32,
}

fn pack_wl_str(text: &str) -> Vec<u8> {
    let raw = text.as_bytes();
    let slen = (raw.len() + 1) as u32;
    let pad = (4 - (slen as usize % 4)) % 4;
    let mut out = Vec::with_capacity(4 + slen as usize + pad);
    out.extend_from_slice(&slen.to_le_bytes());
    out.extend_from_slice(raw);
    out.push(0);
    out.resize(out.len() + pad, 0);
    out
}

fn unpack_wl_str(buf: &[u8], off: usize) -> Option<(String, usize)> {
    if off + 4 > buf.len() {
        return None;
    }
    let slen = u32::from_le_bytes(buf[off..off + 4].try_into().ok()?) as usize;
    let start = off + 4;
    let padded = (slen + 3) & !3;
    if start + padded > buf.len() {
        return None;
    }
    let end = start + slen.saturating_sub(1);
    let val = String::from_utf8_lossy(&buf[start..end]).into_owned();
    Some((val, start + padded))
}

async fn wl_send(stream: &mut UnixStream, obj_id: u32, opcode: u16, payload: &[u8]) -> std::io::Result<()> {
    let size = (8 + payload.len()) as u32;
    let word = (size << 16) | (opcode as u32);
    let mut pkt = Vec::with_capacity(size as usize);
    pkt.extend_from_slice(&obj_id.to_le_bytes());
    pkt.extend_from_slice(&word.to_le_bytes());
    pkt.extend_from_slice(payload);
    stream.write_all(&pkt).await
}

fn wayland_socket_path() -> PathBuf {
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".to_string());
    let p = PathBuf::from(&display);
    if p.is_absolute() {
        return p;
    }
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR")
        .unwrap_or_else(|_| format!("/run/user/{}", current_uid()));
    PathBuf::from(runtime_dir).join(display)
}

fn current_uid() -> u32 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u32>().ok())
        })
        .unwrap_or(1000)
}

enum SpeakerEvent {
    Transform(u32),
    PipewireNodeChanged,
}

async fn apply_rotation(
    cfg: &SpeakerConfig,
    transform: u32,
    force_check_node: bool,
    last_transform: &mut Option<u32>,
    last_node: &mut Option<(u64, u64)>,
) {
    if !force_check_node && *last_transform == Some(transform) && last_node.is_some() {
        return;
    }
    let deg = transform * 90;
    let Some(route) = cfg.routes.get(&deg.to_string()) else {
        return;
    };

    let mut params: Vec<serde_json::Value> = Vec::with_capacity(cfg.mixer_nodes.len() * 8);
    for (name, &source) in cfg.mixer_nodes.iter().zip(route.iter()) {
        for ch in 0..4usize {
            params.push(serde_json::Value::String(format!("{name}:Gain {}", ch + 1)));
            params.push(serde_json::json!(if source == ch { 1.0 } else { 0.0 }));
        }
    }

    let dump = match Command::new("pw-dump").output().await {
        Ok(o) if o.status.success() => o.stdout,
        Ok(o) => {
            eprintln!("[speaker] pw-dump exited {}", o.status);
            return;
        }
        Err(e) => {
            eprintln!("[speaker] pw-dump failed: {e}");
            return;
        }
    };

    let Ok(nodes) = serde_json::from_slice::<Vec<serde_json::Value>>(&dump) else {
        return;
    };
    let mut found: Option<(u64, u64)> = None;
    for obj in &nodes {
        let is_node = obj
            .get("type")
            .and_then(|v| v.as_str())
            .is_some_and(|t| t.ends_with(":Node"));
        if !is_node {
            continue;
        }
        let props = obj.get("info").and_then(|i| i.get("props"));
        let name = props
            .and_then(|p| p.get("node.name"))
            .and_then(|v| v.as_str());
        if name == Some(cfg.control_node.as_str()) {
            if let (Some(id), Some(serial)) = (
                obj.get("id").and_then(|v| v.as_u64()),
                props.and_then(|p| p.get("object.serial")).and_then(|v| v.as_u64()),
            ) {
                found = Some((id, serial));
                break;
            }
        }
    }

    let Some(identity) = found else {
        return;
    };
    if *last_node == Some(identity) && *last_transform == Some(transform) {
        return;
    }

    let payload = serde_json::json!({ "params": params }).to_string();
    match Command::new("pw-cli")
        .args(["set-param", &identity.0.to_string(), "Props", &payload])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
    {
        Ok(o) if o.status.success() => {
            println!("[speaker] applied transform={deg}deg on node={}", identity.0);
            *last_transform = Some(transform);
            *last_node = Some(identity);
        }
        Ok(o) => {
            eprintln!(
                "[speaker] pw-cli failed ({}): {}",
                o.status,
                String::from_utf8_lossy(&o.stderr).trim()
            );
        }
        Err(e) => {
            eprintln!("[speaker] pw-cli spawn error: {e}");
        }
    }
}

async fn wayland_loop(tx: mpsc::Sender<SpeakerEvent>) {
    loop {
        let sock_path = wayland_socket_path();
        let mut stream = match UnixStream::connect(&sock_path).await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[speaker] wayland connect {:?} failed: {e}, retrying in 2s", sock_path);
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
        };

        // wl_display(1).get_registry(opcode=1, new_id=2)
        if let Err(e) = wl_send(&mut stream, 1, 1, &2u32.to_le_bytes()).await {
            eprintln!("[speaker] wayland get_registry failed: {e}");
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        }

        let mut buf: Vec<u8> = Vec::with_capacity(8192);
        let mut tmp = [0u8; 4096];
        let mut next_id: u32 = 3;
        let mut outputs: HashMap<u32, WlOutputState> = HashMap::new();
        let mut global_to_id: HashMap<u32, u32> = HashMap::new();

        loop {
            match stream.read(&mut tmp).await {
                Ok(0) => {
                    eprintln!("[speaker] wayland EOF, reconnecting in 2s");
                    break;
                }
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(e) => {
                    eprintln!("[speaker] wayland read error: {e}, reconnecting in 2s");
                    break;
                }
            }

            let mut consumed = 0usize;
            while buf.len() - consumed >= 8 {
                let hdr = &buf[consumed..consumed + 8];
                let oid = u32::from_le_bytes(hdr[0..4].try_into().unwrap());
                let word = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
                let size = (word >> 16) as usize;
                let op = (word & 0xFFFF) as u16;
                if size < 8 || buf.len() - consumed < size {
                    break;
                }
                let payload = &buf[consumed + 8..consumed + size];
                consumed += size;

                if oid == 2 && op == 0 {
                    // wl_registry.global
                    if payload.len() >= 8 {
                        let gname = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        if let Some((iface, off)) = unpack_wl_str(payload, 4) {
                            if iface == "wl_output" && off + 4 <= payload.len() {
                                let ver = u32::from_le_bytes(payload[off..off + 4].try_into().unwrap());
                                let bind_ver = ver.min(4);
                                let bind_id = next_id;
                                next_id += 1;
                                outputs.insert(
                                    bind_id,
                                    WlOutputState {
                                        name: String::new(),
                                        transform: 0,
                                    },
                                );
                                global_to_id.insert(gname, bind_id);
                                let mut bind_payload = Vec::new();
                                bind_payload.extend_from_slice(&gname.to_le_bytes());
                                bind_payload.extend_from_slice(&pack_wl_str(&iface));
                                bind_payload.extend_from_slice(&bind_ver.to_le_bytes());
                                bind_payload.extend_from_slice(&bind_id.to_le_bytes());
                                let _ = wl_send(&mut stream, 2, 0, &bind_payload).await;
                            }
                        }
                    }
                } else if oid == 2 && op == 1 {
                    // wl_registry.global_remove
                    if payload.len() >= 4 {
                        let gname = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        if let Some(bid) = global_to_id.remove(&gname) {
                            outputs.remove(&bid);
                        }
                    }
                } else if let Some(out) = outputs.get_mut(&oid) {
                    if op == 0 && payload.len() >= 24 {
                        // wl_output.geometry
                        if let Some((_make, off1)) = unpack_wl_str(payload, 20) {
                            if let Some((model, off2)) = unpack_wl_str(payload, off1) {
                                if off2 + 4 <= payload.len() {
                                    let tf = i32::from_le_bytes(payload[off2..off2 + 4].try_into().unwrap());
                                    out.transform = (tf as u32) & 3;
                                    if out.name.is_empty() && (model.starts_with("DSI") || model.starts_with("eDP")) {
                                        out.name = model;
                                    }
                                }
                            }
                        }
                    } else if op == 4 {
                        // wl_output.name (v4)
                        if let Some((oname, _)) = unpack_wl_str(payload, 0) {
                            out.name = oname;
                        }
                    } else if op == 2 {
                        // wl_output.done
                        if out.name.starts_with("DSI") || out.name.starts_with("eDP") {
                            let _ = tx.send(SpeakerEvent::Transform(out.transform)).await;
                        }
                    }
                }
            }
            if consumed > 0 {
                buf.drain(..consumed);
            }
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn pipewire_monitor_loop(control_node: String, tx: mpsc::Sender<SpeakerEvent>) {
    let needle = format!("\"{control_node}\"");
    loop {
        let mut child = match Command::new("pw-dump")
            .arg("--monitor")
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[speaker] pw-dump --monitor spawn failed: {e}, retrying in 3s");
                tokio::time::sleep(Duration::from_secs(3)).await;
                continue;
            }
        };

        if let Some(stdout) = child.stdout.take() {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("\"node.name\":") {
                    if rest.trim().trim_end_matches(',') == needle {
                        let _ = tx.send(SpeakerEvent::PipewireNodeChanged).await;
                    }
                }
            }
        }
        let _ = child.wait().await;
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

pub fn spawn_speaker(config_path: PathBuf) {
    let Ok(raw) = fs::read_to_string(&config_path) else {
        eprintln!("[speaker] config not found: {:?}, skipping M1", config_path);
        return;
    };
    let Ok(cfg) = serde_json::from_str::<SpeakerConfig>(&raw) else {
        eprintln!("[speaker] invalid config JSON: {:?}", config_path);
        return;
    };

    let (tx, mut rx) = mpsc::channel::<SpeakerEvent>(32);
    tokio::spawn(wayland_loop(tx.clone()));
    tokio::spawn(pipewire_monitor_loop(cfg.control_node.clone(), tx));

    tokio::spawn(async move {
        let mut current_transform: u32 = 0;
        let mut last_transform: Option<u32> = None;
        let mut last_node: Option<(u64, u64)> = None;

        while let Some(ev) = rx.recv().await {
            match ev {
                SpeakerEvent::Transform(tf) => {
                    current_transform = tf;
                    apply_rotation(&cfg, current_transform, false, &mut last_transform, &mut last_node).await;
                }
                SpeakerEvent::PipewireNodeChanged => {
                    apply_rotation(&cfg, current_transform, true, &mut last_transform, &mut last_node).await;
                }
            }
        }
    });
}
