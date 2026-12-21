pub mod host;
pub mod storage;
use sysinfo::{MemoryRefreshKind, System};

#[derive(Debug, Default, Clone, Copy)]
pub struct HardwareSnapshot {
    pub cpu_usage: Option<f32>,
    pub ram_used_bytes: u64,
    pub ram_total_bytes: u64,
}

pub struct HardwareMonitor {
    system: System,

    cpu_ready: bool,
}

impl HardwareMonitor {
    pub fn new() -> Self {
        let mut system = System::new();

        system.refresh_cpu_usage();
        system.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());

        Self {
            system,

            cpu_ready: false,
        }
    }

    pub fn update(&mut self) {
        self.system.refresh_cpu_usage();
        self.system
            .refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());

        self.cpu_ready = true;
    }

    pub fn snapshot(&self) -> HardwareSnapshot {
        HardwareSnapshot {
            cpu_usage: self.cpu_ready.then(|| self.system.global_cpu_usage()),
            ram_used_bytes: self.system.used_memory(),
            ram_total_bytes: self.system.total_memory(),
        }
    }
}
pub mod gpu;
impl Default for HardwareMonitor {
    fn default() -> Self {
        Self::new()
    }
}
