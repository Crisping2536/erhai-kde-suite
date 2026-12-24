mod als;
mod charge;
mod power_gate;
mod reasons;
mod speaker;
mod torch;

use std::fs;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::signal::unix::{signal, SignalKind};
use zbus::Connection;

const DEFAULT_SPEAKER_CFG: &str = "/usr/share/erhai-audio/speaker-rotation/config.json";

fn is_kde_session() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_ascii_uppercase()
        .contains("KDE")
}

fn socket_path() -> PathBuf {
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(runtime_dir).join("erhai-kded.sock")
}

async fn run_daemon() -> Result<(), Box<dyn std::error::Error>> {
    if !is_kde_session() {
        println!("[erhai-kded] non-KDE session detected, exiting cleanly");
        return Ok(());
    }

    let session = Connection::session().await?;
    let system = Connection::system().await?;

    let gate = power_gate::start_power_gate(session.clone(), system.clone()).await;
    let charge_handle = charge::spawn_charge(gate.state_rx.clone(), gate.power_event.clone());
    let torch_handle = torch::spawn_torch(system.clone());
    als::spawn_als(session.clone(), system.clone(), gate.state_rx.clone());
    speaker::spawn_speaker(PathBuf::from(DEFAULT_SPEAKER_CFG));

    let sock = socket_path();
    let _ = fs::remove_file(&sock);
    let listener = UnixListener::bind(&sock)?;
    println!("[erhai-kded] listening on {:?}", sock);

    let mut sigterm = signal(SignalKind::terminate())?;

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                break;
            }
            _ = sigterm.recv() => {
                break;
            }
            res = listener.accept() => {
                let Ok((stream, _)) = res else { continue };
                let ch = charge_handle.clone();
                let th = torch_handle.clone();
                tokio::spawn(async move {
                    handle_client(stream, ch, th).await;
                });
            }
        }
    }

    // Ensure rear flash LEDs are switched off on logout / service stop (matches upstream destroy())
    torch_handle.shutdown_off().await;
    let _ = fs::remove_file(&sock);
    Ok(())
}

async fn handle_client(
    stream: UnixStream,
    charge_handle: charge::ChargeHandle,
    torch_handle: torch::TorchHandle,
) {
    let (r, mut w) = stream.into_split();
    let mut reader = BufReader::new(r);
    let mut line = String::new();
    if reader.read_line(&mut line).await.is_err() {
        return;
    }
    let parts: Vec<&str> = line.trim().split_whitespace().collect();
    let resp = match parts.as_slice() {
        ["charge"] => serde_json::to_string(&charge_handle.get(false).await).unwrap_or_default(),
        ["charge", "--refresh"] | ["charge", "--once"] => {
            serde_json::to_string(&charge_handle.get(true).await).unwrap_or_default()
        }
        ["charge", "--show-on-battery", val] => {
            let show = matches!(*val, "1" | "true" | "on" | "yes");
            serde_json::to_string(&charge_handle.set_show_on_battery(show).await).unwrap_or_default()
        }
        ["torch"] | ["torch", "status"] => {
            serde_json::to_string(&torch_handle.status().await).unwrap_or_default()
        }
        ["torch", "toggle"] => {
            serde_json::to_string(&torch_handle.toggle().await).unwrap_or_default()
        }
        ["torch", "set", val] => {
            let v = val.parse::<u32>().unwrap_or(0);
            serde_json::to_string(&torch_handle.set(v, false).await).unwrap_or_default()
        }
        ["torch", "set-now", val] => {
            let v = val.parse::<u32>().unwrap_or(0);
            serde_json::to_string(&torch_handle.set(v, true).await).unwrap_or_default()
        }
        _ => "{\"error\":\"unknown command\"}".to_string(),
    };
    let _ = w.write_all(resp.as_bytes()).await;
    let _ = w.write_all(b"\n").await;
}

async fn run_ctl(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let sock = socket_path();
    let cmd = args.join(" ");
    match UnixStream::connect(&sock).await {
        Ok(mut stream) => {
            stream.write_all(cmd.as_bytes()).await?;
            stream.write_all(b"\n").await?;
            stream.shutdown().await?;
            let mut reader = BufReader::new(stream);
            let mut out = String::new();
            reader.read_line(&mut out).await?;
            print!("{out}");
            Ok(())
        }
        Err(e) => {
            if args.first().map(|s| s.as_str()) == Some("torch")
                && matches!(args.get(1).map(|s| s.as_str()), None | Some("status"))
            {
                let st = torch::read_status();
                println!("{}", serde_json::to_string(&st)?);
                return Ok(());
            }
            Err(format!("failed to connect to {:?}: {e}", sock).into())
        }
    }
}

fn run_speaker_compat(cfg: &str) -> Result<(), Box<dyn std::error::Error>> {
    if is_kde_session() {
        return Ok(());
    }
    let err = Command::new("/usr/libexec/erhai-speaker-rotation")
        .arg(cfg)
        .exec();
    Err(format!("execv /usr/libexec/erhai-speaker-rotation failed: {err}").into())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("speaker-compat") => {
            let cfg = args
                .get(1)
                .map(|s| s.as_str())
                .unwrap_or(DEFAULT_SPEAKER_CFG);
            run_speaker_compat(cfg)
        }
        Some("daemon") => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            rt.block_on(run_daemon())
        }
        Some("ctl") => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            rt.block_on(run_ctl(&args[1..]))
        }
        _ => {
            eprintln!("usage: erhai-kded <daemon | ctl <charge|torch ...> | speaker-compat [config.json]>");
            std::process::exit(2);
        }
    }
}
