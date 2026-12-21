//! Versioned read-only projection. Instants never cross the process boundary.
use crate::{
    engine::{Sample, State, Stats},
    hardware::gpu::Fault,
};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Security::Cryptography::{
    BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
};
pub const VERSION: u8 = 1;
pub fn identity() -> std::io::Result<u128> {
    let mut id = [0; 16];
    // SAFETY: the OS RNG receives a writable 16-byte buffer and no algorithm handle.
    if unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            id.as_mut_ptr(),
            16,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } < 0
    {
        return Err(std::io::Error::other("Session identity unavailable"));
    }
    Ok(u128::from_le_bytes(id))
}
#[derive(Clone, Copy, Debug)]
pub struct Stamp {
    pub start: Instant,
    pub utc_ms: u128,
    pub end: Instant,
    pub published: Instant,
}
impl Stamp {
    pub(crate) fn begin() -> Self {
        let start = Instant::now();
        let utc_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        Self {
            start,
            utc_ms,
            end: start,
            published: start,
        }
    }
}
#[derive(Debug)]
pub struct Reading {
    pub id: &'static str,
    pub provider: &'static str,
    pub device: &'static str,
    pub value: Option<f64>,
    pub unit: &'static str,
    pub state: State,
    pub error: Option<Fault>,
    pub seq: u64,
    pub utc_ms: Option<u128>,
    pub age_ms: Option<u128>,
    pub duration_us: Option<u128>,
    pub publish_us: Option<u128>,
}
impl Sample {
    pub fn readings(&self) -> Vec<Reading> {
        let now = Instant::now();
        let h = self.host;
        let g = self.gpu;
        let r = self.resources;
        let mut rows = Vec::with_capacity(19);
        let mut add =
            |id, provider, device, value: Option<f64>, unit, mut state, error, stats: &Stats| {
                let time = stats.stamp;
                if state == State::Available {
                    state = match error {
                        Some(Fault::Unsupported) => State::Unsupported,
                        Some(Fault::Invalid) => State::Failed,
                        Some(_) => State::TemporarilyUnavailable,
                        None if value.is_none() => {
                            if stats.count < 2 {
                                State::Initializing
                            } else {
                                State::TemporarilyUnavailable
                            }
                        }
                        _ => State::Available,
                    };
                }
                rows.push(Reading {
                    id,
                    provider,
                    device,
                    value: if state == State::Available {
                        value
                    } else {
                        None
                    },
                    unit,
                    state,
                    error,
                    seq: stats.count,
                    utc_ms: time.map(|t| t.utc_ms),
                    age_ms: time.map(|t| now.saturating_duration_since(t.start).as_millis()),
                    duration_us: time.map(|t| (t.end - t.start).as_micros()),
                    publish_us: time.map(|t| (t.published - t.end).as_micros()),
                });
            };
        let host = if self.host_stale() {
            State::Stale
        } else if self.system.count == 0 {
            State::Initializing
        } else {
            State::Available
        };
        let ram_ok = h.ram_total_bytes != 0 && h.ram_used_bytes <= h.ram_total_bytes;
        add(
            "cpu.load",
            "sysinfo",
            "host",
            h.cpu_usage.map(f64::from),
            "%",
            host,
            None,
            &self.system,
        );
        for (id, v) in [
            ("ram.used", h.ram_used_bytes),
            ("ram.total", h.ram_total_bytes),
        ] {
            add(
                id,
                "sysinfo",
                "host",
                ram_ok.then_some(v as f64),
                "B",
                host,
                (!ram_ok && self.system.count > 0).then_some(Fault::Invalid),
                &self.system,
            );
        }
        for (id, v, unit) in [
            ("self.cpu", r.cpu_percent, "%"),
            ("self.time", r.cpu_seconds, "s"),
            ("self.private", r.private.map(|x| x as f64), "B"),
            ("self.ws", r.working.map(|x| x as f64), "B"),
            ("self.peak", r.peak.map(|x| x as f64), "B"),
        ] {
            add(id, "Win32", "process", v, unit, host, None, &self.system);
        }
        let state = self.gpu_state();
        for (id, v, unit, i) in [
            ("gpu.load", g.usage.map(f64::from), "%", 0),
            ("gpu.memory", g.memory_activity.map(f64::from), "%", 1),
            ("gpu.temp", g.temperature.map(f64::from), "C", 2),
            ("gpu.clock", g.core_clock.map(f64::from), "MHz", 3),
            ("gpu.memclock", g.memory_clock.map(f64::from), "MHz", 4),
            ("gpu.fan0", g.fan_speed.map(f64::from), "%", 5),
            ("vram.used", g.vram.map(|v| v.0 as f64), "B", 6),
            ("vram.total", g.vram.map(|v| v.1 as f64), "B", 6),
            ("gpu.power", g.power_w, "W", 7),
            ("gpu.limit", g.power_limit_w, "W", 8),
        ] {
            add(
                id,
                "NVML",
                "gpu0",
                v,
                unit,
                state,
                self.gpu_error.or(g.issues[i]),
                &self.graphics,
            );
        }
        rows
    }
}
#[test]
fn sessions_and_missing_values() {
    assert_ne!(identity().unwrap(), identity().unwrap());
    let mut s = Sample::default();
    let initial = s.readings();
    assert_eq!(initial.len(), 18);
    assert!(initial.iter().all(|r| r.value.is_none()));
    s.state = State::Available;
    s.gpu_time = Some(Instant::now());
    s.graphics.stamp = Some(Stamp::begin());
    s.graphics.count = 2;
    s.gpu.usage = Some(0);
    let rows = s.readings();
    assert_eq!(rows[8].value, Some(0.));
    assert_eq!(rows[9].value, None);
    assert_eq!(rows[9].state, State::TemporarilyUnavailable);
    s.gpu_time = Some(Instant::now() - std::time::Duration::from_secs(8));
    assert!(s.readings()[8].value.is_none());
}
