# ollama-tray

A lightweight Linux system tray monitor for [Ollama](https://ollama.com), built in Rust.

![ollama-tray screenshot](assets/screenshot.png)

## Features

* **Ollama Connection Status:** Shows whether `127.0.0.1:11434` is reachable.
* **System Telemetry:** Displays live RAM usage and GPU/VRAM usage (via NVML on Linux).
* **Loaded Models:** Lists active models with total size, VRAM allocation, and context length, plus one-click unloading (`keep_alive: 0`).
* **Available Models:** Lists locally installed models along with their size and reported capabilities.
* **Theme-Aware Tray Icon:** Renders an embedded SVG icon that adapts to dark and light desktop themes without collapsing open submenus on refresh.

## Building from Source

### Prerequisites

* **Rust** (stable toolchain, Edition 2024)
* **Linux:** GTK 3, AppIndicator/Ayatana headers, Pango, and `pkg-config`:
  ```bash
  sudo apt-get update
  sudo apt-get install -y libayatana-appindicator3-dev libgtk-3-dev libpango1.0-dev libclang-dev pkg-config
  ```

The app uses the StatusNotifierItem backend on COSMIC and other non-GNOME desktops,
and the AppIndicator backend on GNOME and Unity.

### Build & Run

```bash
cargo build --release
./target/release/ollama-tray
```

## Packaging & Installation (`.deb`)

Build a Debian package using [`cargo-deb`](https://github.com/kornelski/cargo-deb):

```bash
cargo install cargo-deb
cargo deb
sudo apt-get install -y ./target/debian/ollama-tray_0.2.1-1_amd64.deb
```

## Running in the Background

### Linux (`systemd` User Service)

Create `~/.config/systemd/user/ollama-tray.service`:

```ini
[Unit]
Description=Ollama System Tray Monitor
After=graphical-session.target

[Service]
Type=simple
ExecStart=/usr/bin/ollama-tray
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
```

Enable and start it:

```bash
systemctl --user daemon-reload
systemctl --user enable --now ollama-tray.service
systemctl --user status ollama-tray.service
```

### Quick Detach

* **Linux (one-off background):** `nohup ollama-tray >/dev/null 2>&1 &`

## License

Apache 2.0 — see [LICENSE](LICENSE).