# erhai-kde-suite

Unified low-power ARM64 Rust daemon (`erhai-kded`) and KDE Plasma 6 QML plasmoids for OnePlus Pad 2 Pro (`OPD2413` / `erhai`, Snapdragon 8 Elite `SM8750`) running Ubuntu 26.04 LTS + KDE Plasma 6 alongside GNOME.

Replaces four local Python KDE migration adapters (M1, M2, M5, M6) with a single stripped ~1.4 MB Rust binary (~10 MB RSS vs ~64 MB RSS + periodic dual-Python forks), while remaining 100% compatible with GNOME co-existence mode.

## Modules

- **PowerGate (`src/power_gate.rs`)**: Shared event-driven gate listening to `org.freedesktop.ScreenSaver` (`ActiveChanged`), `org.freedesktop.login1.Manager` (`PrepareForSleep`), `org.freedesktop.UPower` (`OnBattery`), and zero-IPC DRM `DSI/eDP` DPMS state.
- **M1 Speaker Rotation (`src/speaker.rs`)**: Native pure-Rust Wayland socket (`wl_output.geometry`/`name`/`done`, filtered to `DSI*`/`eDP*`) + async `pw-dump --monitor` -> `pw-cli set-param`. Zero polling at idle. Includes `erhai-kded speaker-compat` which `execv`s upstream `/usr/libexec/erhai-speaker-rotation` when booted into GNOME.
- **M2 ALS Auto-Brightness (`src/als.rs`)**: Reads `/usr/share/gnome-settings-daemon/ambient-brightness-curve`, subscribes to `net.hadess.SensorProxy` via `zbus`, automatically calls `ReleaseLight()` when locked/screen-off/sleeping, with 300 ms debounce, 15% hysteresis, and 10-minute manual override pause via PowerDevil `setBrightnessSilent`.
- **M5 Rear Dual-LED Torch (`src/torch.rs`)**: Direct `zbus` calls to `org.freedesktop.login1.Session.SetBrightness` for `white:flash-0` and `white:flash-1` with 60 ms slider-drag coalescing, 50 ms dual-LED stagger, and hard `204/255` safety ceiling.
- **M6 Charge & Fast-Charge Diagnostics (`src/charge.rs`, `src/reasons.rs`)**: Native sysfs parser matching upstream GNOME `charge-indicator@tablet-linux` (charger input V/A/W, net battery power, per-cell voltage/temp, ETA, `SUPERVOOC`/`UFCS`/`PPS`/`QC`/`PD` path & requested V/A, `port0-partner` inode + `erhai` exit counter baseline, 41 bilingual exit reasons, `qcom-battmgr-charge` wakeup status, `show-on-battery` persistence, and `inhibit-charge` toggle). Adaptive cadence: 2s online, 30s on battery, 0 Hz when screen off or hidden on battery (avoids PMIC GLINK wakeups).

## Build (ARM64 Cross-Compile)

```bash
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
  cargo build --release --target aarch64-unknown-linux-gnu
```

## CLI Usage

```bash
erhai-kded daemon
erhai-kded speaker-compat /usr/share/erhai-audio/speaker-rotation/config.json
erhai-kded ctl charge [--refresh | --show-on-battery true|false]
erhai-kded ctl torch [status | toggle | set <0..204>]
```

## Deployment Files (`deploy/`)

- `deploy/erhai-kded.service`: User systemd service (`~/.config/systemd/user/erhai-kded.service`)
- `deploy/charge-main.qml`: KDE Plasma 6 plasmoid (`~/.local/share/plasma/plasmoids/org.erhai.charge/contents/ui/main.qml`)
- `deploy/torch-main.qml`: KDE Plasma 6 plasmoid (`~/.local/share/plasma/plasmoids/org.erhai.torch/contents/ui/main.qml`)
