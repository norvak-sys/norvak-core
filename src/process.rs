//! Native counters for this process only. CPU values use total logical capacity.
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{GetActiveProcessorCount, GetCurrentProcess, GetProcessTimes},
    },
};

#[derive(Default, Clone, Copy)]
pub struct Resources {
    pub cpu_seconds: Option<f64>,
    pub cpu_percent: Option<f64>,
    pub private: Option<usize>,
    pub working: Option<usize>,
    pub peak: Option<usize>,
}
fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}
fn normalized(delta: f64, seconds: f64, cpus: u32) -> Option<f64> {
    (cpus > 0 && seconds > 0. && delta >= 0.).then(|| 100. * delta / seconds / f64::from(cpus))
}
#[derive(Default)]
pub struct Meter(Option<(Instant, f64)>);
impl Meter {
    pub fn read(&mut self) -> Resources {
        let mut result = Resources::default();
        let mut mem = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: pseudo-handle for this process, no close required. Each out pointer
        // refers to live, distinct storage. K32 accepts EX when cb is its full size.
        unsafe {
            let process = GetCurrentProcess();
            if K32GetProcessMemoryInfo(process, (&raw mut mem).cast(), mem.cb) != 0 {
                result.private = Some(mem.PrivateUsage);
                result.working = Some(mem.WorkingSetSize);
                result.peak = Some(mem.PeakWorkingSetSize);
            }
            if GetProcessTimes(process, &mut start, &mut end, &mut kernel, &mut user) != 0 {
                let now = Instant::now();
                let seconds = (ticks(kernel) + ticks(user)) as f64 / 10_000_000.;
                result.cpu_seconds = Some(seconds);
                if let Some((then, previous)) = self.0.replace((now, seconds)) {
                    result.cpu_percent = normalized(
                        seconds - previous,
                        now.duration_since(then).as_secs_f64(),
                        GetActiveProcessorCount(u16::MAX),
                    );
                }
            }
        }
        result
    }
}
#[test]
fn process_cpu_needs_two_samples() {
    let mut meter = Meter::default();
    let first = meter.read();
    assert!(first.cpu_percent.is_none());
    assert!(first.private.is_some_and(|p| p > 0));
    assert_eq!(normalized(1., 2., 4), Some(12.5));
    assert_eq!(normalized(0., 2., 4), Some(0.));
    assert_eq!(normalized(1., 0., 4), None);
    assert_eq!(normalized(1., 1., 0), None);
}
