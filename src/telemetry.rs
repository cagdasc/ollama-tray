use sysinfo::{MemoryRefreshKind, RefreshKind, System};

#[derive(Debug, Clone)]
pub struct SystemTelemetry {
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    pub gpu_summary: String,
    pub gpu_temperature_c: Option<u32>,
}

pub struct TelemetryCollector {
    sys: System,
    #[cfg(target_os = "linux")]
    nvml: Option<nvml_wrapper::Nvml>,
}

impl TelemetryCollector {
    pub fn new() -> Self {
        let mut sys = System::new_with_specifics(
            RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
        )
            .expect("failed to initialize sysinfo System");
        sys.refresh_memory();

        #[cfg(target_os = "linux")]
        let nvml = nvml_wrapper::Nvml::init().ok();

        Self {
            sys,
            #[cfg(target_os = "linux")]
            nvml,
        }
    }

    pub fn collect(&mut self) -> SystemTelemetry {
        self.sys.refresh_memory();

        let gib = 1024.0 * 1024.0 * 1024.0;
        let ram_used_gb = self.sys.used_memory() as f64 / gib;
        let ram_total_gb = self.sys.total_memory() as f64 / gib;

        let (gpu_summary, gpu_temperature_c) = self.collect_gpu_summary();

        SystemTelemetry {
            ram_used_gb,
            ram_total_gb,
            gpu_summary,
            gpu_temperature_c,
        }
    }

    #[cfg(target_os = "linux")]
    fn collect_gpu_summary(&self) -> (String, Option<u32>) {
        let mut temperature_c: Option<u32> = None;

        if let Some(nvml) = &self.nvml {
            if let Ok(device) = nvml.device_by_index(0) {
                if let Ok(mem) = device.memory_info() {
                    let gib = 1024.0 * 1024.0 * 1024.0;
                    let used = mem.used as f64 / gib;
                    let total = mem.total as f64 / gib;
                    let name = device.name().unwrap_or_else(|_| "NVIDIA GPU".to_string());

                    if let Ok(temp) = device.temperature(nvml_wrapper::enum_wrappers::device::TemperatureSensor::Gpu) {
                        temperature_c = Some(temp);
                    }

                    return (format!("{name}: {used:.1} / {total:.1} GiB VRAM"), temperature_c);
                }
            }
        }

        if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
            for entry in entries.flatten() {
                let used_path = entry.path().join("device/mem_info_vram_used");
                let total_path = entry.path().join("device/mem_info_vram_total");
                if let (Ok(u), Ok(t)) = (
                    std::fs::read_to_string(used_path),
                    std::fs::read_to_string(total_path),
                ) && let (Ok(used_b), Ok(total_b)) = (u.trim().parse::<u64>(), t.trim().parse::<u64>())
                    && total_b > 0
                {
                    let gib = 1024.0 * 1024.0 * 1024.0;
                    return (
                        format!(
                            "AMD GPU: {:.1} / {:.1} GiB VRAM",
                            used_b as f64 / gib,
                            total_b as f64 / gib
                        ),
                        None,
                    );
                }
            }
        }

        ("GPU: N/A (see loaded models VRAM)".to_string(), None)
    }

    #[cfg(target_os = "macos")]
    fn collect_gpu_summary(&self) -> (String, Option<u32>) {
        ("Apple Silicon: Unified Memory".to_string(), None)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn collect_gpu_summary(&self) -> (String, Option<u32>) {
        ("GPU: N/A".to_string(), None)
    }
}