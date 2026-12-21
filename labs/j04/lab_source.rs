//! Synthetic Ferrum sample for the J04 lab. No Engine, no sensor calls.
//!
//! The values are plausible and change once per second, so the receiver can
//! check both the number and its age. The structure is exactly the one the J03
//! projection reads from a real snapshot.
use ferrum_core::{
    data::Stamp,
    engine::{Sample, State},
};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// One snapshot for second `tick`. `session` must stay constant for a run.
pub fn sample(tick: u64, session: u128) -> Sample {
    let t = Instant::now();
    let stamp = Stamp {
        start: t,
        end: t,
        published: t,
        utc_ms: u128::from(unix_ms()),
    };
    let mut s = Sample {
        session,
        state: State::Available,
        ..Default::default()
    };
    s.system.stamp = Some(stamp);
    s.system.count = tick + 1;
    s.graphics.stamp = Some(stamp);
    s.graphics.count = tick + 1;
    s.gpu_time = Some(t);
    s.host.cpu_usage = Some(12. + (tick * 7 % 24) as f32);
    s.host.ram_total_bytes = 32u64 << 30;
    s.host.ram_used_bytes = (8u64 << 30) + (tick % 900) * (4u64 << 20);
    s.gpu.usage = Some(30 + (tick * 11 % 40) as u32);
    s.gpu.temperature = Some(55 + (tick % 8) as u32);
    s.gpu.power_w = Some(120.5 + (tick % 60) as f64 * 0.75);
    s.gpu.core_clock = Some(1900 + (tick % 50) as u32);
    s.gpu.vram = Some(((3u64 << 30) + (tick % 512) * (2u64 << 20), 10u64 << 30));
    s
}
