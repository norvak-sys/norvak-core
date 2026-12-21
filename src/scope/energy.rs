use super::frame::{Frame, Stats};
use crate::engine::{Sample, State};
use std::time::Instant;
pub const COUNT: usize = 12;
pub const LABELS: [&str; COUNT] = [
    "CPU %",
    "Busiest logical %",
    "RAM %",
    "Commit %",
    "GPU %",
    "VRAM %",
    "GPU °C",
    "GPU W",
    "GPU MHz",
    "Disk busy %",
    "Power cap W",
    "VRAM MiB",
];
#[derive(Clone, Copy, Debug, Default)]
pub struct Point {
    pub t: f64,
    pub gpu_t: Option<f64>,
    pub disk_t: Option<f64>,
    pub diag_t: Option<f64>,
    pub seq: u64,
    pub epoch: u64,
    pub mj: Option<u64>,
    pub data: [Option<f64>; COUNT],
    pub stage: [Option<f64>; 3],
    pub state: u8,
    pub pstate: Option<u8>,
    pub limited: Option<bool>,
    pub errors: u64,
}
impl Point {
    pub fn capture(s: &Sample, origin: Instant) -> Self {
        let now = Instant::now();
        let at = |t: Instant| t.checked_duration_since(origin).map(|d| d.as_secs_f64());
        let mut p = Self {
            t: now.saturating_duration_since(origin).as_secs_f64(),
            seq: s.graphics.count,
            epoch: s.energy_epoch,
            state: match s.gpu_state() {
                State::Available => 1,
                State::Initializing => 0,
                State::Stale => 2,
                State::Failed => 3,
                State::Unsupported => 4,
                State::TemporarilyUnavailable => 5,
            },
            errors: s.system.errors + s.graphics.errors + s.disk_stats.errors + s.diagnostic.errors,
            ..Default::default()
        };
        let ratio = |n: u64, d: u64| (d > 0 && n <= d).then(|| 100. * n as f64 / d as f64);
        if !s.host_stale() {
            p.data[0] = s.host.cpu_usage.map(f64::from);
            p.data[2] = ratio(s.host.ram_used_bytes, s.host.ram_total_bytes);
            if let Some(h) = &s.details {
                p.data[1] = h
                    .load
                    .iter()
                    .flatten()
                    .copied()
                    .reduce(f32::max)
                    .map(f64::from);
                p.data[3] = h.commit.and_then(|(a, b)| ratio(a, b));
            }
            p.stage[0] = s
                .system
                .stamp
                .map(|t| now.saturating_duration_since(t.start).as_secs_f64());
        }
        if p.state == 1 {
            let g = s.gpu;
            if let Some(t) = s.graphics.stamp {
                p.gpu_t = at(t.start);
                p.stage[1] = Some((t.end - t.start).as_secs_f64());
                p.stage[2] = Some((t.published - t.end).as_secs_f64());
            }
            p.data[4] = g.usage.map(f64::from);
            p.data[5] = g.vram.and_then(|(a, b)| ratio(a, b));
            p.data[6] = g.temperature.map(f64::from);
            p.data[7] = g.power_w;
            p.data[8] = g.core_clock.map(f64::from);
            p.data[10] = g.power_limit_w;
            p.data[11] = g.vram.map(|(used, _)| used as f64 / 1048576.);
            p.mj = g.energy_mj;
            if let Some(inv) = s
                .adapters
                .as_ref()
                .filter(|v| v.at.elapsed().as_secs() < 10)
            {
                p.diag_t = at(inv.at);
                if let Some(a) = inv.rows.iter().find(|a| a.primary) {
                    p.pstate = a
                        .pstate
                        .as_ref()
                        .and_then(|v| v.strip_prefix('P')?.parse().ok());
                    p.limited = a.power_limited;
                }
            }
        }
        if let Some(t) = s
            .disk_stats
            .stamp
            .filter(|t| t.start.elapsed().as_secs() < 10)
        {
            p.disk_t = at(t.start);
            p.data[9] = s
                .storage
                .as_ref()
                .and_then(|d| d.disks.values().filter_map(|row| row[2]).reduce(f64::max));
        }
        p
    }
}
#[derive(Default, Debug, Clone)]
pub struct Energy {
    pub joules: f64,
    pub seconds: f64,
    pub estimated_s: f64,
    pub frame_joules: f64,
    pub covered_frames: usize,
    pub breaks: usize,
    pub peak: Option<f64>,
    pub samples: usize,
}
impl Energy {
    pub fn integrate(rows: &[Point], frames: &[Frame]) -> Self {
        let mut e = Self::default();
        let mut previous: Option<&Point> = None;
        for p in rows {
            let Some(t) = p.gpu_t.filter(|_| p.state == 1) else {
                if previous.take().is_some() {
                    e.breaks += 1
                }
                continue;
            };
            if previous.is_some_and(|q| q.seq == p.seq && p.epoch == q.epoch) {
                continue;
            }
            if let Some(w) = p.data[7].filter(|v| (0.0..=5000.).contains(v)) {
                e.peak = Some(e.peak.map_or(w, |m| m.max(w)));
            }
            e.samples += 1;
            let Some(q) = previous.replace(p) else {
                continue;
            };
            let start = q.gpu_t.unwrap_or(t);
            let dt = t - start;
            if p.epoch != q.epoch || q.seq.checked_add(1) != Some(p.seq) || dt <= 0. || dt > 2.5 {
                e.breaks += 1;
                continue;
            }
            let j = match (q.mj, p.mj) {
                (Some(a), Some(b)) if b >= a => (b - a) as f64 / 1000.,
                (None, None) => {
                    let Some((a, b)) = q.data[7].zip(p.data[7]) else {
                        e.breaks += 1;
                        continue;
                    };
                    if ![a, b].iter().all(|v| (0.0..=5000.).contains(v)) {
                        e.breaks += 1;
                        continue;
                    }
                    e.estimated_s += dt;
                    0.5 * (a + b) * dt
                }
                _ => {
                    e.breaks += 1;
                    continue;
                }
            };
            if j / dt > 5000. {
                e.breaks += 1;
                continue;
            }
            e.seconds += dt;
            e.joules += j;
            if frames
                .first()
                .zip(frames.last())
                .is_some_and(|(a, b)| a.end - a.ms / 1000. <= start && b.end >= t)
            {
                e.frame_joules += j;
                e.covered_frames += frames
                    .partition_point(|v| v.end <= t)
                    .saturating_sub(frames.partition_point(|v| v.end <= start));
            }
        }
        e
    }
    pub fn mean(&self) -> Option<f64> {
        (self.seconds > 0.).then(|| self.joules / self.seconds)
    }
    pub fn efficiency(&self) -> Option<f64> {
        (self.covered_frames > 0 && self.frame_joules > 0.)
            .then(|| self.covered_frames as f64 / self.frame_joules)
    }
}
pub fn correlations(rows: &[Point], frames: &[Frame], stats: &Stats) -> Vec<String> {
    let mut out = Vec::new();
    for f in frames.iter().filter(|f| f.ms > stats.threshold).take(64) {
        let Some(p) = rows.get(
            rows.partition_point(|p| p.t <= f.end)
                .checked_sub(1)
                .unwrap_or(usize::MAX),
        ) else {
            out.push(format!("{:.3}s · no preceding observation", f.end));
            continue;
        };
        let mut hits = Vec::new();
        for (i, limit) in [
            (0, 90.),
            (1, 95.),
            (2, 90.),
            (3, 90.),
            (4, 95.),
            (5, 90.),
            (6, 80.),
            (9, 80.),
        ] {
            let stamp = match i {
                9 => p.disk_t,
                4..=6 => p.gpu_t,
                _ => p.stage[0].map(|a| p.t - a),
            };
            if let Some((v, d)) = p.data[i]
                .zip(stamp)
                .map(|(v, t)| (v, f.end - t))
                .filter(|(v, d)| *v >= limit && *d >= 0. && *d <= if i == 9 { 4.5 } else { 1.5 })
            {
                hits.push(format!("{} {v:.1} (−{d:.2}s)", LABELS[i]));
            }
        }
        if p.limited == Some(true) && p.diag_t.is_some_and(|t| f.end - t <= 4.5) {
            hits.push("NVML power cap flag".into())
        }
        if p.state != 1 || f.end - p.t > 1.5 {
            hits.push("sensor gap".into())
        }
        if let Some(q) = rows.get(rows.partition_point(|v| v.t < p.t).saturating_sub(1)) {
            if p.errors > q.errors {
                hits.push(format!(
                    "+{} sensor errors in {:.2}s",
                    p.errors - q.errors,
                    p.t - q.t
                ));
            }
        }
        if let Some(t) = p.gpu_t.filter(|t| f.end - t <= 1.5) {
            let before = rows.partition_point(|v| v.t <= p.t && v.seq < p.seq);
            if let Some(q) = before.checked_sub(1).and_then(|i| rows.get(i)).filter(|q| {
                q.epoch == p.epoch && q.state == 1 && q.gpu_t.is_some_and(|prev| t - prev <= 1.5)
            }) {
                if let Some((x, y)) = q.data[8].zip(p.data[8]).filter(|(x, y)| x - y >= 300.) {
                    hits.push(format!("clock {x:.0} → {y:.0} MHz (−{:.2}s)", f.end - t));
                }
            }
        }
        if hits.is_empty() {
            hits.push("no matching threshold".into())
        }
        out.push(format!(
            "{:.3}–{:.3}s · {:.1} ms · {}",
            f.end - f.ms / 1000.,
            f.end,
            f.ms,
            hits.join(", ")
        ));
    }
    out
}
