//! Observe local fixed volumes and physical disk counters separately.
use std::{
    collections::BTreeMap,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::{Storage::FileSystem::*, System::Performance::*};
const LIMIT: usize = 32;
#[derive(Clone, Default)]
pub struct Storage {
    pub initializing: bool,
    pub volumes: Vec<(char, Option<(u64, u64)>)>,
    pub checked: Option<Instant>,
    pub disks: BTreeMap<u32, [Option<f64>; 5]>,
}
fn disk_id(name: &str) -> Option<u32> {
    name.split_ascii_whitespace().next()?.parse().ok()
}
fn volumes() -> Vec<(char, Option<(u64, u64)>)> {
    let mut rows = Vec::new();
    // SAFETY: drive roots are local, absolute, NUL-terminated. Outputs are stack values.
    unsafe {
        let mask = GetLogicalDrives();
        for i in 0..26 {
            if mask & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i) as char;
            let root = [letter as u16, 58, 92, 0];
            if GetDriveTypeW(root.as_ptr()) != 3 {
                continue;
            }
            let (mut free, mut total) = (0, 0);
            let ok = GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, null_mut()) != 0;
            rows.push((
                letter,
                (ok && total > 0 && free <= total).then_some((free, total)),
            ));
        }
    }
    rows
}
pub struct Monitor {
    query: PDH_HQUERY,
    counters: [PDH_HCOUNTER; 5],
    primed: bool,
    last: Storage,
}
impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: query owns all child counters on this worker.
        if !self.query.is_null() {
            unsafe {
                PdhCloseQuery(self.query);
            }
        }
    }
}
impl Monitor {
    pub fn open() -> Self {
        let mut m = Self {
            query: null_mut(),
            counters: [null_mut(); 5],
            primed: false,
            last: Storage::default(),
        };
        // SAFETY: local query, handles remain on this thread. PDH copies the counter paths.
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut m.query) == 0 {
                for (out, key) in m.counters.iter_mut().zip([
                    "Disk Read Bytes/sec",
                    "Disk Write Bytes/sec",
                    "% Idle Time",
                    "Avg. Disk sec/Read",
                    "Avg. Disk sec/Write",
                ]) {
                    let path: Vec<_> = format!(r"\PhysicalDisk(*)\{key}")
                        .encode_utf16()
                        .chain([0])
                        .collect();
                    if PdhAddEnglishCounterW(m.query, path.as_ptr(), 0, out) != 0 {
                        *out = null_mut();
                    }
                }
            }
        }
        m
    }
    pub fn sample(&mut self) -> Storage {
        if self
            .last
            .checked
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
        {
            self.last.checked = Some(Instant::now());
            self.last.volumes = volumes();
        }
        self.last.disks.clear();
        self.last.initializing = false;
        // SAFETY: PDH writes into aligned, fixed-capacity storage. On ERROR_MORE_DATA or
        // missing counters discard the column. Check instance names against this buffer.
        unsafe {
            if !self.query.is_null() && PdhCollectQueryData(self.query) == 0 {
                if !self.primed && self.counters.iter().any(|c| !c.is_null()) {
                    self.primed = true;
                    self.last.initializing = true;
                    return self.last.clone();
                }
                for (column, &counter) in self.counters.iter().enumerate() {
                    if counter.is_null() {
                        continue;
                    }
                    let mut buf = [0u64; 2048];
                    let mut size = size_of_val(&buf) as u32;
                    let mut n = 0;
                    let ptr = buf.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
                    if PdhGetFormattedCounterArrayW(counter, PDH_FMT_DOUBLE, &mut size, &mut n, ptr)
                        != 0
                        || n > 128
                    {
                        continue;
                    }
                    for row in std::slice::from_raw_parts(ptr, n as usize) {
                        let base = buf.as_ptr() as usize;
                        let p = row.szName as usize;
                        let end = base + size_of_val(&buf);
                        if p < base || p >= end || !p.is_multiple_of(2) || row.FmtValue.CStatus > 1
                        {
                            continue;
                        }
                        let units =
                            std::slice::from_raw_parts(row.szName, ((end - p) / 2).min(128));
                        let Some(len) = units.iter().position(|v| *v == 0) else {
                            continue;
                        };
                        let Some(id) = disk_id(&String::from_utf16_lossy(&units[..len])) else {
                            continue;
                        };
                        let v = row.FmtValue.Anonymous.doubleValue;
                        if !v.is_finite()
                            || v < 0.
                            || (self.last.disks.len() >= LIMIT
                                && !self.last.disks.contains_key(&id))
                        {
                            continue;
                        }
                        self.last.disks.entry(id).or_default()[column] =
                            Some(if column == 2 { 100. - v.min(100.) } else { v });
                    }
                }
            }
        }
        self.last.clone()
    }
}
#[test]
fn no_total_or_volume_duplication() {
    assert_eq!(disk_id("_Total"), None);
    assert_eq!(disk_id("0 C: D:"), Some(0));
    assert_eq!(disk_id("12"), Some(12));
    assert_eq!(disk_id("C:"), None);
}
