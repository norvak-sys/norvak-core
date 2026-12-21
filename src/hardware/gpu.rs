use nvml_wrapper::{
    enum_wrappers::device::{Clock, TemperatureSensor},
    error::NvmlError,
    Nvml,
};
use std::sync::Arc;
#[derive(Debug, Default, Clone, Copy)]
pub struct GpuSnapshot {
    pub energy_mj: Option<u64>,
    pub usage: Option<u32>,
    pub memory_activity: Option<u32>,
    pub temperature: Option<u32>,
    pub core_clock: Option<u32>,
    pub memory_clock: Option<u32>,
    pub fan_speed: Option<u32>,
    pub vram: Option<(u64, u64)>,
    pub power_w: Option<f64>,
    pub power_limit_w: Option<f64>,
    pub issues: [Option<Fault>; 9],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    MissingLibrary,
    NoDevice,
    Init,
    Unsupported,
    Read,
    Invalid,
    Lost,
}
pub const FIELDS: [&str; 9] = [
    "GPU",
    "Memory activity",
    "Temperature",
    "Core clock",
    "Memory clock",
    "Fan 1",
    "VRAM",
    "Power draw",
    "Power limit",
];
fn classify(e: NvmlError) -> Fault {
    match e {
        NvmlError::NotSupported
        | NvmlError::FunctionNotFound
        | NvmlError::FailedToLoadSymbol(_) => Fault::Unsupported,
        NvmlError::GpuLost
        | NvmlError::DriverNotLoaded
        | NvmlError::ResetRequired
        | NvmlError::Uninitialized => Fault::Lost,
        _ => Fault::Read,
    }
}
fn value<T>(res: Result<T, NvmlError>, issue: &mut Option<Fault>) -> Option<T> {
    res.map_err(|e| *issue = Some(classify(e))).ok()
}
impl GpuSnapshot {
    pub fn validate(mut self) -> Result<Self, Fault> {
        for (index, v) in [(0, &mut self.usage), (1, &mut self.memory_activity)] {
            if v.is_some_and(|x| x > 100) {
                *v = None;
                self.issues[index] = Some(Fault::Invalid);
            }
        }
        if self
            .vram
            .is_some_and(|(used, total)| total == 0 || used > total)
        {
            self.vram = None;
            self.issues[6] = Some(Fault::Invalid);
        }
        for (index, v) in [(7, &mut self.power_w), (8, &mut self.power_limit_w)] {
            if v.is_some_and(|x| !x.is_finite() || x < 0.) {
                *v = None;
                self.issues[index] = Some(Fault::Invalid);
            }
        }
        if self.issues.contains(&Some(Fault::Lost)) {
            return Err(Fault::Lost);
        }
        if self.issues.iter().all(|i| *i == Some(Fault::Unsupported)) {
            return Err(Fault::Unsupported);
        }
        if self.issues.iter().all(Option::is_some) {
            return Err(Fault::Read);
        }
        Ok(self)
    }
}

pub struct GpuMonitor {
    nvml: Nvml,
    pub name: Arc<str>,
    primary: Option<String>,
}
pub trait Provider: Send + 'static {
    fn energy(&self) -> Option<u64> {
        None
    }
    fn inventory(&mut self, _first: GpuSnapshot) -> Option<Arc<Inventory>> {
        None
    }
    fn sample(&mut self) -> Result<(Arc<str>, GpuSnapshot), Fault>;
}
#[derive(Default)]
pub struct Nvidia(Option<GpuMonitor>, Slots);
impl Provider for Nvidia {
    fn energy(&self) -> Option<u64> {
        let monitor = self.0.as_ref()?;
        let device = monitor
            .nvml
            .device_by_uuid(monitor.primary.as_deref()?)
            .ok()?;
        device.total_energy_consumption().ok()
    }
    fn inventory(&mut self, first: GpuSnapshot) -> Option<Arc<Inventory>> {
        self.0
            .as_ref()?
            .inventory(first, &mut self.1)
            .ok()
            .map(Arc::new)
    }
    fn sample(&mut self) -> Result<(Arc<str>, GpuSnapshot), Fault> {
        if self.0.is_none() {
            self.0 = Some(GpuMonitor::new()?);
        }
        let gpu = self.0.as_ref().ok_or(Fault::Init)?;
        let result = gpu.read().map(|s| (gpu.name.clone(), s));
        if result.is_err() {
            self.0 = None;
        }
        result
    }
}
impl GpuMonitor {
    pub fn new() -> Result<Self, Fault> {
        let path = crate::nvml::system_library().map_err(|_| Fault::Init)?;
        if !path.is_file() {
            return Err(Fault::MissingLibrary);
        }
        let nvml = crate::nvml::open().map_err(|_| Fault::Init)?;
        if nvml.device_count().map_err(|_| Fault::Init)? == 0 {
            return Err(Fault::NoDevice);
        }
        let device = nvml.device_by_index(0).map_err(classify)?;
        let primary = device.uuid().ok();
        let name = device
            .name()
            .unwrap_or_else(|_| "NVIDIA GPU 0".into())
            .into();
        Ok(Self {
            nvml,
            name,
            primary,
        })
    }
    pub fn read(&self) -> Result<GpuSnapshot, Fault> {
        let gpu = self.nvml.device_by_index(0).map_err(classify)?;
        if let Some(id) = &self.primary {
            if gpu.uuid().map_err(classify)? != *id {
                return Err(Fault::Lost);
            }
        }
        Self::read_device(&gpu)
    }
    fn read_device(gpu: &Device<'_>) -> Result<GpuSnapshot, Fault> {
        let mut issues = [None; 9];
        let utilization = value(gpu.utilization_rates(), &mut issues[0]);
        issues[1] = issues[0];
        GpuSnapshot {
            energy_mj: None,
            usage: utilization.as_ref().map(|u| u.gpu),
            memory_activity: utilization.as_ref().map(|u| u.memory),
            temperature: value(gpu.temperature(TemperatureSensor::Gpu), &mut issues[2]),
            core_clock: value(gpu.clock_info(Clock::Graphics), &mut issues[3]),
            memory_clock: value(gpu.clock_info(Clock::Memory), &mut issues[4]),
            fan_speed: value(gpu.fan_speed(0), &mut issues[5]),
            vram: value(gpu.memory_info(), &mut issues[6]).map(|m| (m.used, m.total)),
            power_w: value(gpu.power_usage(), &mut issues[7]).map(|v| v as f64 / 1000.),
            power_limit_w: value(gpu.enforced_power_limit(), &mut issues[8])
                .map(|v| v as f64 / 1000.),
            issues,
        }
        .validate()
    }
}
use nvml_wrapper::{device::Device, enum_wrappers::device::TemperatureThreshold};
use std::time::Instant;
const MAX_GPUS: usize = 8;
#[derive(Clone, Default)]
pub struct Adapter {
    pub primary: bool,
    pub power_limited: Option<bool>,
    pub slot: usize,
    pub model: String,
    pub snapshot: GpuSnapshot,
    pub failure: Option<Fault>,
    pub driver: Option<String>,
    pub fans: Vec<(Option<u32>, Option<u32>)>,
    pub pstate: Option<String>,
    pub slowdown: Option<u32>,
    pub shutdown: Option<u32>,
    pub link: Option<(u32, u32)>,
    pub maximum: Option<(u32, u32)>,
    pub encoder: Option<u32>,
    pub decoder: Option<u32>,
    pub reasons: Option<String>,
}
#[derive(Clone)]
pub struct Inventory {
    pub at: Instant,
    pub rows: Vec<Adapter>,
}
#[derive(Default)]
struct Slots(Vec<String>);
impl Slots {
    fn bind(&mut self, uuid: String) -> Option<usize> {
        if uuid.is_empty() {
            return None;
        }
        if let Some(i) = self.0.iter().position(|v| *v == uuid) {
            return Some(i);
        }
        if self.0.len() >= MAX_GPUS {
            return None;
        }
        self.0.push(uuid);
        Some(self.0.len() - 1)
    }
}
impl GpuMonitor {
    fn inventory(&self, first: GpuSnapshot, slots: &mut Slots) -> Result<Inventory, Fault> {
        let at = Instant::now();
        let driver = self.nvml.sys_driver_version().ok();
        let mut rows = Vec::new();
        for i in 0..self
            .nvml
            .device_count()
            .map_err(classify)?
            .min(MAX_GPUS as u32)
        {
            let Ok(device) = self.nvml.device_by_index(i) else {
                continue;
            };
            let Ok(uuid) = device.uuid() else { continue };
            if i == 0 && self.primary.as_ref() != Some(&uuid) {
                continue;
            }
            let Some(slot) = slots.bind(uuid) else {
                continue;
            };
            let mut row = Adapter {
                primary: i == 0,
                slot,
                model: device.name().unwrap_or_else(|_| "NVIDIA".into()),
                driver: driver.clone(),
                ..Default::default()
            };
            match if i == 0 {
                Ok(first)
            } else {
                Self::read_device(&device)
            } {
                Ok(v) => row.snapshot = v,
                Err(f) => {
                    row.failure = Some(f);
                    rows.push(row);
                    continue;
                }
            }
            row.pstate = device.performance_state().ok().and_then(|state| {
                use nvml_wrapper::enum_wrappers::device::PerformanceState::*;
                let index = match state {
                    Zero => 0,
                    One => 1,
                    Two => 2,
                    Three => 3,
                    Four => 4,
                    Five => 5,
                    Six => 6,
                    Seven => 7,
                    Eight => 8,
                    Nine => 9,
                    Ten => 10,
                    Eleven => 11,
                    Twelve => 12,
                    Thirteen => 13,
                    Fourteen => 14,
                    Fifteen => 15,
                    Unknown => return None,
                };
                Some(format!("P{index}"))
            });
            row.slowdown = device
                .temperature_threshold(TemperatureThreshold::Slowdown)
                .ok();
            row.shutdown = device
                .temperature_threshold(TemperatureThreshold::Shutdown)
                .ok();
            row.link = device
                .current_pcie_link_gen()
                .ok()
                .zip(device.current_pcie_link_width().ok());
            row.maximum = device
                .max_pcie_link_gen()
                .ok()
                .zip(device.max_pcie_link_width().ok());
            row.encoder = device
                .encoder_utilization()
                .ok()
                .map(|v| v.utilization)
                .filter(|v| *v <= 100);
            row.decoder = device
                .decoder_utilization()
                .ok()
                .map(|v| v.utilization)
                .filter(|v| *v <= 100);
            if let Ok(v) = device.current_throttle_reasons_strict() {
                use nvml_wrapper::bitmasks::device::ThrottleReasons;
                row.power_limited = Some(v.intersects(
                    ThrottleReasons::SW_POWER_CAP | ThrottleReasons::HW_POWER_BRAKE_SLOWDOWN,
                ));
                row.reasons = Some(format!("{v:?}"));
            }
            for fan in 0..device.num_fans().unwrap_or(1).min(8) {
                row.fans.push((
                    if fan == 0 {
                        row.snapshot.fan_speed
                    } else {
                        device.fan_speed(fan).ok()
                    },
                    device.fan_speed_rpm(fan).ok(),
                ));
            }
            rows.push(row);
        }
        Ok(Inventory { at, rows })
    }
}
#[test]
fn simulated_adapters_reorder_and_replacement() {
    let mut slots = Slots::default();
    let mut scan = |ids: &[&str]| {
        ids.iter()
            .map(|id| slots.bind((*id).into()))
            .collect::<Vec<_>>()
    };
    assert_eq!(scan(&["a", "b"]), [Some(0), Some(1)]);
    assert_eq!(scan(&["b", "a"]), [Some(1), Some(0)]);
    assert_eq!(scan(&["c", ""]), [Some(2), None]);
    assert_eq!(scan(&["d", "e", "f", "g", "h", "i"])[5], None);
}
