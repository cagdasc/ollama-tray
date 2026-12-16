mod ollama;
mod telemetry;

use muda::{ContextMenu, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use ollama::{OllamaClient, OllamaSnapshot};
use resvg::tiny_skia;
use resvg::usvg;
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use gtk::prelude::GtkSettingsExt;
use telemetry::{SystemTelemetry, TelemetryCollector};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::WindowId;

const OLLAMA_SVG: &[u8] = include_bytes!("../assets/ollama.svg");

#[cfg(target_os = "linux")]
#[allow(dead_code)]
struct AppIndicatorTray {
    indicator: libappindicator::AppIndicator,
    _icon_dir: PathBuf,
    _icon_file: PathBuf,
    _menu: gtk::Menu,
}

#[cfg(target_os = "linux")]
#[allow(dead_code)]
enum TrayBackend {
    AppIndicator(AppIndicatorTray),
    Ksni(TrayIcon),
}

#[cfg(not(target_os = "linux"))]
type TrayBackend = TrayIcon;

enum AppEvent {
    SnapshotUpdated(OllamaSnapshot, SystemTelemetry),
    Wake,
    UnloadModel(String),
    RefreshNow,
    Quit,
}

struct App {
    tray: Option<TrayBackend>,
    status_item: Option<MenuItem>,
    ram_item: Option<MenuItem>,
    gpu_item: Option<MenuItem>,
    loaded_sub: Option<Submenu>,
    avail_sub: Option<Submenu>,
    loaded_items: Vec<MenuItem>,
    avail_items: Vec<MenuItem>,
    unload_ids: HashMap<String, String>,
    refresh_id: String,
    quit_id: String,
    tx: mpsc::Sender<AppEvent>,
    rx: mpsc::Receiver<AppEvent>,
    event_proxy: EventLoopProxy<AppEvent>,
}

impl App {
    fn new(event_proxy: EventLoopProxy<AppEvent>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tray: None,
            status_item: None,
            ram_item: None,
            gpu_item: None,
            loaded_sub: None,
            avail_sub: None,
            loaded_items: Vec::new(),
            avail_items: Vec::new(),
            unload_ids: HashMap::new(),
            refresh_id: String::new(),
            quit_id: String::new(),
            tx,
            rx,
            event_proxy,
        }
    }

    fn is_dark_theme() -> bool {
        #[cfg(target_os = "linux")]
        {
            if let Ok(theme) = std::env::var("GTK_THEME")
                && theme.to_lowercase().contains("dark")
            {
                return true;
            }

            if let Ok(home) = std::env::var("HOME") {
                let settings_path = std::path::PathBuf::from(home).join(".config/gtk-3.0/settings.ini");
                if let Ok(content) = std::fs::read_to_string(settings_path) {
                    for line in content.lines() {
                        let line = line.trim();
                        if let Some(val) = line.strip_prefix("gtk-application-prefer-dark-theme") {
                            let val = val.trim_start_matches(['=', ' ', '\t']).to_lowercase();
                            if val == "1" || val == "true" {
                                return true;
                            }
                            if val == "0" || val == "false" {
                                return false;
                            }
                        }
                    }
                }
            }

            if let Some(settings) = gtk::Settings::default() {
                return settings.is_gtk_application_prefer_dark_theme();
            }

            false
        }

        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("defaults")
                .args(["read", "-g", "AppleInterfaceStyle"])
                .output()
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().eq_ignore_ascii_case("Dark"))
                .unwrap_or(false)
        }

        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            false
        }
    }

    fn render_icon() -> (Icon, Vec<u8>) {
        let size = 64u32;
        let opts = usvg::Options::default();
        let tree = usvg::Tree::from_data(OLLAMA_SVG, &opts).expect("failed to parse ollama.svg");

        let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("failed to allocate pixmap");
        let svg_size = tree.size();
        let scale_x = size as f32 / svg_size.width();
        let scale_y = size as f32 / svg_size.height();
        let scale = scale_x.min(scale_y);

        let offset_x = (size as f32 - svg_size.width() * scale) * 0.5;
        let offset_y = (size as f32 - svg_size.height() * scale) * 0.5;
        let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(offset_x, offset_y);

        resvg::render(&tree, transform, &mut pixmap.as_mut());

        let (target_r, target_g, target_b) = if Self::is_dark_theme() {
            (0xFF_u8, 0xFF_u8, 0xFF_u8)
        } else {
            (0x00_u8, 0x00_u8, 0x00_u8)
        };

        let rgba = pixmap.data_mut();
        let (pixels, _) = rgba.as_chunks_mut::<4>();
        for pixel in pixels {
            let alpha = pixel[3];
            if alpha == 0 {
                pixel[0] = 0;
                pixel[1] = 0;
                pixel[2] = 0;
                continue;
            }

            pixel[0] = target_r;
            pixel[1] = target_g;
            pixel[2] = target_b;
            pixel[3] = alpha;
        }

        let icon_rgba = rgba.to_vec();
        let png = pixmap.encode_png().expect("failed to encode tray icon");
        let icon = Icon::from_rgba(icon_rgba, size, size).expect("failed to build tray icon");
        (icon, png)
    }

    #[cfg(target_os = "linux")]
    fn use_appindicator_backend() -> bool {
        ["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION"]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok())
            .flat_map(|value| {
                value
                    .split(':')
                    .map(str::to_ascii_lowercase)
                    .collect::<Vec<_>>()
            })
            .any(|desktop| desktop.contains("gnome") || desktop.contains("unity"))
    }

    #[cfg(target_os = "linux")]
    fn build_appindicator_tray(menu: Menu, png: &[u8]) -> Result<TrayBackend, String> {
        let icon_dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("ollama-tray");
        std::fs::create_dir_all(&icon_dir)
            .map_err(|err| format!("failed to create tray icon directory: {err}"))?;

        let icon_file = icon_dir.join("ollama-tray.png");
        std::fs::write(&icon_file, png)
            .map_err(|err| format!("failed to write tray icon: {err}"))?;

        let mut gtk_menu = menu.gtk_context_menu();
        let mut indicator = libappindicator::AppIndicator::with_path(
            "ollama-tray",
            "ollama-tray",
            &icon_dir.to_string_lossy(),
        );
        indicator.set_menu(&mut gtk_menu);
        indicator.set_status(libappindicator::AppIndicatorStatus::Active);

        Ok(TrayBackend::AppIndicator(AppIndicatorTray {
            indicator,
            _icon_dir: icon_dir,
            _icon_file: icon_file,
            _menu: gtk_menu,
        }))
    }

    #[cfg(target_os = "linux")]
    fn build_tray(menu: Menu, icon: Icon, png: &[u8]) -> Result<TrayBackend, String> {
        if Self::use_appindicator_backend() {
            Self::build_appindicator_tray(menu, png)
        } else {
            TrayIconBuilder::new()
                .with_tooltip("Ollama Tray")
                .with_icon(icon)
                .with_menu(Box::new(menu))
                .build()
                .map(TrayBackend::Ksni)
                .map_err(|err| format!("failed to create tray icon: {err}"))
        }
    }

    fn sync_submenu_items(
        sub: &Submenu,
        existing: &mut Vec<MenuItem>,
        desired: Vec<(String, bool)>,
    ) -> Vec<String> {
        let mut created_ids = Vec::new();

        let shared_len = existing.len().min(desired.len());
        for i in 0..shared_len {
            let (ref label, enabled) = desired[i];
            existing[i].set_text(label);
            existing[i].set_enabled(enabled);
            created_ids.push(existing[i].id().as_ref().to_string());
        }

        while existing.len() > desired.len() {
            if let Some(extra) = existing.pop() {
                let _ = sub.remove(&extra);
            }
        }

        for (label, enabled) in desired.into_iter().skip(shared_len) {
            let item = MenuItem::new(label, enabled, None);
            created_ids.push(item.id().as_ref().to_string());
            let _ = sub.append(&item);
            existing.push(item);
        }

        created_ids
    }

    fn build_initial_menu(&mut self, snap: &OllamaSnapshot, telem: &SystemTelemetry) -> Menu {
        let menu = Menu::new();

        let status_item = MenuItem::new("Ollama: Unreachable", false, None);
        let ram_item = MenuItem::new("RAM: -- / -- GiB", false, None);
        let gpu_item = MenuItem::new("GPU: Loading...", false, None);

        let loaded_sub = Submenu::new("Loaded Models", true);
        let avail_sub = Submenu::new("Available Models", true);

        let refresh_item = MenuItem::new("Refresh Now", true, None);
        self.refresh_id = refresh_item.id().as_ref().to_string();

        let quit_item = MenuItem::new("Quit", true, None);
        self.quit_id = quit_item.id().as_ref().to_string();

        let _ = menu.append(&status_item);
        let _ = menu.append(&ram_item);
        let _ = menu.append(&gpu_item);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&loaded_sub);
        let _ = menu.append(&avail_sub);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&refresh_item);
        let _ = menu.append(&quit_item);

        self.status_item = Some(status_item);
        self.ram_item = Some(ram_item);
        self.gpu_item = Some(gpu_item);
        self.loaded_sub = Some(loaded_sub);
        self.avail_sub = Some(avail_sub);

        self.update_menu(snap, telem);
        menu
    }

    fn update_menu(&mut self, snap: &OllamaSnapshot, telem: &SystemTelemetry) {
        self.unload_ids.clear();

        if let Some(status_item) = &self.status_item {
            let status_label = if snap.reachable {
                "Ollama: Connected (127.0.0.1:11434)"
            } else {
                "Ollama: Unreachable"
            };
            status_item.set_text(status_label);
        }

        if let Some(ram_item) = &self.ram_item {
            ram_item.set_text(format!(
                "RAM: {:.1} / {:.1} GiB",
                telem.ram_used_gb, telem.ram_total_gb
            ));
        }

        if let Some(gpu_item) = &self.gpu_item {
            let gpu_text = if let Some(temp) = telem.gpu_temperature_c {
                format!("{}  •  {}°C", telem.gpu_summary, temp)
            } else {
                telem.gpu_summary.clone()
            };
            gpu_item.set_text(&gpu_text);
        }

        if let Some(loaded_sub) = &self.loaded_sub {
            let mut desired: Vec<(String, bool)> = Vec::new();
            let mut unload_targets: Vec<Option<String>> = Vec::new();

            if snap.running.is_empty() {
                desired.push(("None loaded".to_string(), false));
                unload_targets.push(None);
            } else {
                for m in &snap.running {
                    let gib = 1024.0 * 1024.0 * 1024.0;
                    let total_gb = m.size as f64 / gib;
                    let vram_gb = m.size_vram as f64 / gib;
                    let cpu_gb = total_gb - vram_gb;
                    let gpu_pct = if m.size > 0 {
                        (m.size_vram as f64 / m.size as f64) * 100.0
                    } else {
                        0.0
                    };
                    let cpu_pct = 100.0 - gpu_pct;
                    let ctx_part = if m.context_length > 0 {
                        format!(", ctx {}", m.context_length)
                    } else {
                        String::new()
                    };
                    let offload_part = if m.size_vram > 0 && m.size_vram < m.size {
                        format!(", CPU/GPU: {:.0}%/{:.0}%", cpu_pct, gpu_pct)
                    } else if m.size_vram >= m.size && m.size > 0 {
                        ", CPU/GPU: 0%/100%".to_string()
                    } else {
                        ", CPU/GPU: 100%/0%".to_string()
                    };
                    desired.push((
                        format!(
                            "{} — {:.1} GiB ({:.1} GiB VRAM{}{}{ctx_part})",
                            m.name, total_gb, vram_gb, offload_part, if cpu_gb > 0.0 { format!(" + {:.1} GiB CPU", cpu_gb) } else { "".to_string() }
                        ),
                        false,
                    ));
                    unload_targets.push(None);

                    desired.push((format!("  ↳ Unload {}", m.name), true));
                    unload_targets.push(Some(m.name.clone()));
                }
            }

            let ids = Self::sync_submenu_items(loaded_sub, &mut self.loaded_items, desired);
            for (id, target) in ids.into_iter().zip(unload_targets) {
                if let Some(model_name) = target {
                    self.unload_ids.insert(id, model_name);
                }
            }
        }

        if let Some(avail_sub) = &self.avail_sub {
            let desired: Vec<(String, bool)> = if snap.available.is_empty() {
                vec![("No local models found".to_string(), false)]
            } else {
                snap.available
                    .iter()
                    .map(|m| {
                        let caps = if m.capabilities.is_empty() {
                            "standard".to_string()
                        } else {
                            m.capabilities.join(", ")
                        };
                        (format!("{} ({:.1} GiB) [{caps}]", m.name, m.size_gb), false)
                    })
                    .collect()
            };

            let _ = Self::sync_submenu_items(avail_sub, &mut self.avail_items, desired);
        }
    }

    fn spawn_poller(&self) {
        let tx = self.tx.clone();
        let event_proxy = self.event_proxy.clone();
        thread::spawn(move || {
            let client = OllamaClient::new();
            let mut collector = TelemetryCollector::new();

            loop {
                let snap = client.fetch_snapshot();
                let telem = collector.collect();
                if tx.send(AppEvent::SnapshotUpdated(snap, telem)).is_err() {
                    break;
                }
                let _ = event_proxy.send_event(AppEvent::Wake);
                thread::sleep(Duration::from_secs(4));
            }
        });
    }
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {
        if self.tray.is_some() {
            return;
        }

        let initial_snap = OllamaSnapshot {
            reachable: false,
            running: Vec::new(),
            available: Vec::new(),
        };
        let initial_telem = SystemTelemetry {
            ram_used_gb: 0.0,
            ram_total_gb: 0.0,
            gpu_summary: "Loading...".to_string(),
            gpu_temperature_c: None,
        };

        let menu = self.build_initial_menu(&initial_snap, &initial_telem);
        let (icon, png) = Self::render_icon();

        #[cfg(target_os = "linux")]
        let tray = Self::build_tray(menu, icon, &png).expect("failed to create tray icon");

        #[cfg(not(target_os = "linux"))]
        let tray = {
            let mut builder = TrayIconBuilder::new()
                .with_tooltip("Ollama Tray")
                .with_icon(icon)
                .with_menu(Box::new(menu));

            #[cfg(target_os = "macos")]
            {
                builder = builder.with_icon_as_template(true);
            }

            builder.build().expect("failed to create tray icon")
        };

        self.tray = Some(tray);
        self.spawn_poller();
    }

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _id: WindowId, _event: WindowEvent) {}

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "linux")]
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }

        while let Ok(menu_event) = MenuEvent::receiver().try_recv() {
            let id_str = menu_event.id().as_ref().to_string();
            if id_str == self.quit_id {
                let _ = self.tx.send(AppEvent::Quit);
            } else if id_str == self.refresh_id {
                let _ = self.tx.send(AppEvent::RefreshNow);
            } else if let Some(model_name) = self.unload_ids.get(&id_str).cloned() {
                let _ = self.tx.send(AppEvent::UnloadModel(model_name));
            }
        }

        while let Ok(app_event) = self.rx.try_recv() {
            match app_event {
                AppEvent::SnapshotUpdated(snap, telem) => {
                    self.update_menu(&snap, &telem);
                }
                AppEvent::Wake => {}
                AppEvent::UnloadModel(model_name) => {
                    let tx = self.tx.clone();
                    let event_proxy = self.event_proxy.clone();
                    thread::spawn(move || {
                        let client = OllamaClient::new();
                        let mut collector = TelemetryCollector::new();
                        if let Err(err) = client.unload_model(&model_name) {
                            eprintln!("{err}");
                        }
                        thread::sleep(Duration::from_millis(300));
                        let _ = tx.send(AppEvent::SnapshotUpdated(
                            client.fetch_snapshot(),
                            collector.collect(),
                        ));
                        let _ = event_proxy.send_event(AppEvent::Wake);
                    });
                }
                AppEvent::RefreshNow => {
                    let tx = self.tx.clone();
                    let event_proxy = self.event_proxy.clone();
                    thread::spawn(move || {
                        let client = OllamaClient::new();
                        let mut collector = TelemetryCollector::new();
                        let _ = tx.send(AppEvent::SnapshotUpdated(
                            client.fetch_snapshot(),
                            collector.collect(),
                        ));
                        let _ = event_proxy.send_event(AppEvent::Wake);
                    });
                }
                AppEvent::Quit => {
                    event_loop.exit();
                }
            }
        }

        event_loop.set_control_flow(ControlFlow::Wait);
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: AppEvent) {}
}

fn main() {
    #[cfg(target_os = "linux")]
    gtk::init().expect("failed to initialize GTK");

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("failed to build event loop");
    let mut app = App::new(event_loop.create_proxy());
    event_loop.run_app(&mut app).expect("event loop error");
}