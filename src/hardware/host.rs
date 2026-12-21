//! Windows CPU-set topology, sampled with the same system refresh as v1.
use super::HardwareMonitor;
use std::{collections::BTreeSet, mem::size_of, ptr::null_mut, sync::Arc};
use windows_sys::Win32::System::{
    ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION},
    SystemInformation::*,
};
pub const LIMIT: usize = 256;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Logical {
    pub group: u16,
    pub index: u8,
    pub core: u8,
    pub class: u8,
}
#[derive(Default, Clone)]
pub struct Topology {
    pub model: String,
    pub slots: Vec<Logical>,
    pub classes: Vec<u8>,
    pub cores: usize,
}
impl Topology {
    fn build(model: String, mut slots: Vec<Logical>) -> Self {
        slots.sort_by_key(|s| (s.group, s.index));
        if slots.len() > LIMIT
            || slots
                .windows(2)
                .any(|p| (p[0].group, p[0].index) == (p[1].group, p[1].index))
            || slots.iter().any(|a| {
                slots
                    .iter()
                    .any(|b| a.group == b.group && a.core == b.core && a.class != b.class)
            })
        {
            slots.clear();
        }
        let cores = slots
            .iter()
            .map(|s| (s.group, s.core))
            .collect::<BTreeSet<_>>()
            .len();
        let classes = slots
            .iter()
            .map(|s| s.class)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Self {
            model,
            slots,
            classes,
            cores,
        }
    }
    pub fn kind(&self, c: u8) -> String {
        match self.classes.as_slice() {
            [lo, hi] if c == *hi && hi > lo => "P · higher performance".into(),
            [lo, _] if c == *lo => "E · higher efficiency".into(),
            _ => format!("Class {c}"),
        }
    }
    fn aligned(&self, count: usize) -> bool {
        self.slots.len() == count
            && self
                .slots
                .iter()
                .enumerate()
                .all(|(i, s)| s.group == 0 && s.index as usize == i)
    }
}
fn sets() -> Option<Vec<Logical>> {
    let mut bytes = 0;
    // SAFETY: size query followed by a bounded aligned buffer. Check each variable-size record before copying.
    unsafe {
        GetSystemCpuSetInformation(null_mut(), 0, &mut bytes, null_mut(), 0);
        if bytes == 0 || bytes > 65536 {
            return None;
        }
        let mut buf = vec![0u64; (bytes as usize).div_ceil(8)];
        let cap = bytes;
        if GetSystemCpuSetInformation(buf.as_mut_ptr().cast(), cap, &mut bytes, null_mut(), 0) == 0
            || bytes > cap
        {
            return None;
        }
        let mut off = 0;
        let mut rows = Vec::new();
        while off < bytes as usize {
            let min = size_of::<SYSTEM_CPU_SET_INFORMATION>();
            if off + min > bytes as usize {
                return None;
            }
            let entry = buf
                .as_ptr()
                .cast::<u8>()
                .add(off)
                .cast::<SYSTEM_CPU_SET_INFORMATION>()
                .read_unaligned();
            let len = entry.Size as usize;
            if len < min || off + len > bytes as usize {
                return None;
            }
            if entry.Type == CpuSetInformation {
                let c = entry.Anonymous.CpuSet;
                rows.push(Logical {
                    group: c.Group,
                    index: c.LogicalProcessorIndex,
                    core: c.CoreIndex,
                    class: c.EfficiencyClass,
                });
            }
            off += len;
        }
        Some(rows)
    }
}
#[derive(Default, Clone)]
pub struct HostDetails {
    pub layout: Arc<Topology>,
    pub load: Vec<Option<f32>>,
    pub mhz: Vec<Option<u64>>,
    pub commit: Option<(u64, u64)>,
    pub available: Option<u64>,
}
impl HardwareMonitor {
    pub fn layout(&self) -> Arc<Topology> {
        let model = self
            .system
            .cpus()
            .first()
            .map(|c| c.brand())
            .unwrap_or("N/A")
            .to_owned();
        Arc::new(Topology::build(model, sets().unwrap_or_default()))
    }
    pub fn details(&mut self, layout: Arc<Topology>) -> HostDetails {
        self.system.refresh_cpu_frequency();
        let mut out = HostDetails {
            layout,
            ..Default::default()
        };
        if out.layout.aligned(self.system.cpus().len()) {
            for c in self.system.cpus() {
                let v = c.cpu_usage();
                out.load
                    .push((self.cpu_ready && (0.0..=100.0).contains(&v)).then_some(v));
                out.mhz.push((c.frequency() > 0).then_some(c.frequency()));
            }
        }
        let mut p = PERFORMANCE_INFORMATION::default();
        let size = size_of::<PERFORMANCE_INFORMATION>() as u32;
        // SAFETY: exact Windows structure and length, no process enumeration.
        if unsafe { GetPerformanceInfo(&mut p, size) } != 0 && p.PageSize > 0 {
            let bytes = |pages: usize| pages.checked_mul(p.PageSize).map(|v| v as u64);
            out.available = bytes(p.PhysicalAvailable);
            out.commit = bytes(p.CommitTotal)
                .zip(bytes(p.CommitLimit))
                .filter(|(_, l)| *l > 0);
        }
        out
    }
}
#[test]
fn topology_does_not_assume_numbering() {
    let a = Logical {
        group: 0,
        index: 1,
        core: 7,
        class: 0,
    };
    let b = Logical {
        index: 0,
        core: 9,
        class: 5,
        ..a
    };
    let t = Topology::build(String::new(), vec![a, b]);
    assert_eq!(t.cores, 2);
    assert!(t.aligned(2));
    assert!(t.kind(t.slots[0].class).starts_with('P'));
    assert!(Topology::build(String::new(), vec![a, a]).slots.is_empty());
    assert!(!Topology::build(String::new(), vec![a, Logical { group: 1, ..b }]).aligned(2));
    assert!(Topology::build(String::new(), vec![a])
        .kind(0)
        .starts_with("Class"));
    assert!(Topology::build(String::new(), vec![a; LIMIT + 1])
        .slots
        .is_empty());
}
