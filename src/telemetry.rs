//! Sensor readings for the dashboard, sampled away from the drawing loop.
use crate::{alerts::Alert, render::temp};
use std::{
    ffi::{CStr, c_char, c_int, c_uint, c_ulonglong, c_void},
    fs,
    path::Path,
    time::Instant,
};

#[derive(Debug, Default, Clone)]
pub struct Gpu {
    pub name: String,
    pub pci: String,
    pub amd: bool,
    pub temperature: Option<f64>,
    pub used: Option<u64>,
    pub total: Option<u64>,
    pub load: Option<u64>,
    /// Close to the limit the driver reports for any of its sensors.
    pub hot: bool,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub cpu: Option<f64>,
    pub gpus: Vec<Gpu>,
    pub alerts: Vec<Alert>,
    pub taken: Instant,
}

fn number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn amd_gpus() -> Vec<Gpu> {
    let mut result = Vec::new();
    for entry in fs::read_dir("/sys/class/hwmon")
        .into_iter()
        .flatten()
        .flatten()
    {
        let h = entry.path();
        if !fs::read_to_string(h.join("name")).is_ok_and(|n| n.trim() == "amdgpu") {
            continue;
        }
        let d = h.join("device");
        let hot = (1..=3).any(|i| {
            let read = |kind| temp(Some(&h.join(format!("temp{i}_{kind}"))));
            matches!((read("input"), read("crit")), (Some(t), Some(crit)) if t >= crit - 8.0)
        });
        result.push(Gpu {
            name: fs::read_to_string(d.join("product_name"))
                .ok()
                .map(|n| n.trim().replace("AMD ", "").to_uppercase())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "AMD RADEON".into()),
            pci: d
                .canonicalize()
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_default(),
            amd: true,
            temperature: temp(Some(&h.join("temp1_input"))),
            used: number(&d.join("mem_info_vram_used")),
            total: number(&d.join("mem_info_vram_total")),
            load: number(&d.join("gpu_busy_percent")),
            hot,
        });
    }
    result.sort_by(|a, b| a.pci.cmp(&b.pci));
    result
}

type Handle = *mut c_void;
/// NVIDIA's management library: a reading takes microseconds, where starting
/// nvidia-smi every second cost more CPU than drawing the dashboard.
struct Nvml {
    count: unsafe extern "C" fn(*mut c_uint) -> c_int,
    handle: unsafe extern "C" fn(c_uint, *mut Handle) -> c_int,
    name: unsafe extern "C" fn(Handle, *mut c_char, c_uint) -> c_int,
    temperature: unsafe extern "C" fn(Handle, c_int, *mut c_uint) -> c_int,
    threshold: unsafe extern "C" fn(Handle, c_int, *mut c_uint) -> c_int,
    memory: unsafe extern "C" fn(Handle, *mut [c_ulonglong; 3]) -> c_int,
    utilization: unsafe extern "C" fn(Handle, *mut [c_uint; 2]) -> c_int,
}

impl Nvml {
    // The struct fields give every symbol its type.
    #[allow(clippy::missing_transmute_annotations)]
    fn load() -> Option<Self> {
        // SAFETY: documented, stable NVML C API; every symbol is checked for
        // null before it is given its documented signature.
        unsafe {
            let lib = libc::dlopen(c"libnvidia-ml.so.1".as_ptr(), libc::RTLD_NOW);
            if lib.is_null() {
                return None;
            }
            let symbol = |name: &CStr| {
                let p = libc::dlsym(lib, name.as_ptr());
                (!p.is_null()).then_some(p)
            };
            macro_rules! get {
                ($name:literal) => {
                    std::mem::transmute::<*mut c_void, _>(symbol($name)?)
                };
            }
            let init: unsafe extern "C" fn() -> c_int = get!(c"nvmlInit_v2");
            let api = Self {
                count: get!(c"nvmlDeviceGetCount_v2"),
                handle: get!(c"nvmlDeviceGetHandleByIndex_v2"),
                name: get!(c"nvmlDeviceGetName"),
                temperature: get!(c"nvmlDeviceGetTemperature"),
                threshold: get!(c"nvmlDeviceGetTemperatureThreshold"),
                memory: get!(c"nvmlDeviceGetMemoryInfo"),
                utilization: get!(c"nvmlDeviceGetUtilizationRates"),
            };
            (init() == 0).then_some(api)
        }
    }

    fn gpus(&self) -> Vec<Gpu> {
        let mut count = 0;
        // SAFETY: all out-pointers reference live values of the documented size.
        unsafe {
            if (self.count)(&mut count) != 0 {
                return Vec::new();
            }
            (0..count)
                .filter_map(|i| {
                    let mut handle = std::ptr::null_mut();
                    if (self.handle)(i, &mut handle) != 0 {
                        return None;
                    }
                    let mut name = [0 as c_char; 96];
                    let named = (self.name)(handle, name.as_mut_ptr(), 95) == 0;
                    let (mut celsius, mut slowdown) = (0, 0);
                    let temperature = ((self.temperature)(handle, 0, &mut celsius) == 0)
                        .then_some(f64::from(celsius));
                    let limit = if (self.threshold)(handle, 1, &mut slowdown) == 0 && slowdown > 50
                    {
                        f64::from(slowdown) - 5.0
                    } else {
                        90.0
                    };
                    let mut memory = [0; 3];
                    let has_memory = (self.memory)(handle, &mut memory) == 0;
                    let mut load = [0; 2];
                    let has_load = (self.utilization)(handle, &mut load) == 0;
                    Some(Gpu {
                        name: if named {
                            CStr::from_ptr(name.as_ptr())
                                .to_string_lossy()
                                .replace("NVIDIA ", "")
                                .replace("GeForce ", "")
                                .to_uppercase()
                        } else {
                            "NVIDIA".into()
                        },
                        temperature,
                        total: has_memory.then_some(memory[0]),
                        used: has_memory.then_some(memory[2]),
                        load: has_load.then_some(u64::from(load[0])),
                        hot: temperature.is_some_and(|t| t >= limit),
                        ..Gpu::default()
                    })
                })
                .collect()
        }
    }
}

#[derive(Default)]
pub struct Gpus {
    nvml: Option<Nvml>,
    tried: Option<Instant>,
}

impl Gpus {
    /// `amd_sensor` overrides the temperature of the first AMD GPU.
    pub fn read(&mut self, amd_sensor: Option<&Path>) -> Vec<Gpu> {
        // The driver may load after this service at boot.
        if self.nvml.is_none() && self.tried.is_none_or(|t| t.elapsed().as_secs() >= 60) {
            self.tried = Some(Instant::now());
            self.nvml = Nvml::load();
        }
        let mut gpus = amd_gpus();
        if let Some(path) = amd_sensor {
            if gpus.is_empty() {
                gpus.push(Gpu {
                    name: "GPU".into(),
                    amd: true,
                    ..Gpu::default()
                });
            }
            gpus[0].temperature = temp(Some(path));
        }
        gpus.extend(self.nvml.iter().flat_map(Nvml::gpus));
        gpus
    }
}

/// Illustrative readings (not measurements).
pub fn sample(alert: bool) -> Snapshot {
    const GIB: u64 = 1024 * 1024 * 1024;
    Snapshot {
        cpu: Some(67.0),
        gpus: vec![
            Gpu {
                name: "AMD RADEON".into(),
                amd: true,
                temperature: Some(52.0),
                used: Some(24 * GIB),
                total: Some(32 * GIB),
                load: Some(64),
                ..Gpu::default()
            },
            Gpu {
                name: "RTX 3060".into(),
                temperature: Some(40.0),
                used: Some(1587 * 1024 * 1024),
                total: Some(12 * GIB),
                load: Some(18),
                ..Gpu::default()
            },
        ],
        alerts: alert
            .then(|| Alert {
                title: "SERVICE FAILED",
                detail: "example-backup".into(),
                pulse: true,
            })
            .into_iter()
            .collect(),
        taken: Instant::now(),
    }
}
