//! In-process numeric projection only. Never sent to a Connect v1 peer.
use crate::{
    engine::{Sample, SamplingProfile, State, Stats},
    hardware::gpu::Fault,
};
pub const SCHEMA: u8 = 2;
pub const MAX_ROWS: usize = 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Host,
    Logical(u16, u8),
    Adapter(u64, usize),
    Fan(u64, usize, usize),
    Disk(u32),
}
pub struct Point {
    pub device: Device,
    pub id: &'static str,
    pub provider: &'static str,
    pub unit: &'static str,
    pub value: Option<f64>,
    pub state: State,
    pub error: Option<Fault>,
    pub seq: u64,
    pub utc_ms: Option<u128>,
    pub age_ms: Option<u128>,
}
pub struct Batch {
    pub version: u8,
    pub session: u128,
    pub profile: SamplingProfile,
    pub points: Vec<Point>,
}
impl Sample {
    pub fn extended_readings(&self) -> Result<Batch, Fault> {
        let mut points = Vec::new();
        let mut add =
            |stats: &Stats, device: Device, id, unit, v: Option<f64>, fault: Option<Fault>| {
                if points.len() >= MAX_ROWS {
                    return Err(Fault::Invalid);
                }
                let (provider, stale) = if std::ptr::eq(stats, &self.system) {
                    ("Windows", self.host_stale())
                } else {
                    let late = stats.stamp.is_none_or(|t| {
                        t.start.elapsed().as_secs() >= if self.eco { 35 } else { 10 }
                    });
                    if std::ptr::eq(stats, &self.diagnostic) {
                        ("NVML", late || self.gpu_state() != State::Available)
                    } else {
                        ("PDH", late)
                    }
                };
                let error = if v.is_some_and(|x| !x.is_finite() || x < 0.) {
                    Some(Fault::Invalid)
                } else {
                    fault
                };
                let state = if stats.stamp.is_none() {
                    State::Initializing
                } else if stale {
                    State::Stale
                } else if error == Some(Fault::Invalid) {
                    State::Failed
                } else if error == Some(Fault::Unsupported) {
                    State::Unsupported
                } else if v.is_none() || error.is_some() {
                    State::TemporarilyUnavailable
                } else {
                    State::Available
                };
                points.push(Point {
                    device,
                    id,
                    provider,
                    unit,
                    value: v.filter(|_| state == State::Available),
                    state,
                    error,
                    seq: stats.count,
                    utc_ms: stats.stamp.map(|t| t.utc_ms),
                    age_ms: stats.stamp.map(|t| t.start.elapsed().as_millis()),
                });
                Ok(())
            };
        if let Some(h) = &self.details {
            if h.layout.slots.len() > 256 {
                return Err(Fault::Invalid);
            }
            for (i, c) in h.layout.slots.iter().enumerate() {
                let d = Device::Logical(c.group, c.index);
                add(
                    &self.system,
                    d,
                    "cpu.logical.load",
                    "%",
                    h.load.get(i).copied().flatten().map(f64::from),
                    None,
                )?;
                add(
                    &self.system,
                    d,
                    "cpu.logical.reported",
                    "MHz",
                    h.mhz.get(i).copied().flatten().map(|x| x as f64),
                    None,
                )?;
            }
            for (id, n) in [
                ("ram.available", h.available),
                ("commit.used", h.commit.map(|x| x.0)),
                ("commit.limit", h.commit.map(|x| x.1)),
            ] {
                add(
                    &self.system,
                    Device::Host,
                    id,
                    "B",
                    n.map(|x| x as f64),
                    None,
                )?;
            }
        }
        if let Some(g) = &self.adapters {
            if g.rows.len() > 8 {
                return Err(Fault::Invalid);
            }
            for a in &g.rows {
                if a.fans.len() > 8 {
                    return Err(Fault::Invalid);
                }
                let d = Device::Adapter(self.generation, a.slot);
                for (id, x) in [("adapter.encode", a.encoder), ("adapter.decode", a.decoder)] {
                    add(&self.diagnostic, d, id, "%", x.map(f64::from), a.failure)?;
                }
                for (i, (pct, rpm)) in a.fans.iter().enumerate() {
                    let f = Device::Fan(self.generation, a.slot, i);
                    add(
                        &self.diagnostic,
                        f,
                        "fan.speed",
                        "%",
                        pct.map(f64::from),
                        a.failure,
                    )?;
                    add(
                        &self.diagnostic,
                        f,
                        "fan.rpm",
                        "RPM",
                        rpm.map(f64::from),
                        a.failure,
                    )?;
                }
            }
        }
        if let Some(storage) = &self.storage {
            if storage.disks.len() > 32 {
                return Err(Fault::Invalid);
            }
            for (&disk, values) in &storage.disks {
                for ((id, unit), &v) in [
                    ("disk.read", "B/s"),
                    ("disk.write", "B/s"),
                    ("disk.busy", "%"),
                    ("disk.read_latency", "s"),
                    ("disk.write_latency", "s"),
                ]
                .into_iter()
                .zip(values)
                {
                    add(&self.disk_stats, Device::Disk(disk), id, unit, v, None)?;
                }
            }
        }
        Ok(Batch {
            version: SCHEMA,
            session: self.session,
            profile: if self.gaming {
                SamplingProfile::Gaming
            } else if self.eco {
                SamplingProfile::Eco
            } else {
                SamplingProfile::Active
            },
            points,
        })
    }
}
#[test]
fn disk_units_staleness_and_limits() {
    use crate::{data::Stamp, hardware::storage::Storage};
    let mut s = Sample::default();
    let mut d = Storage::default();
    d.disks.insert(0, [Some(0.); 5]);
    s.storage = Some(d.clone().into());
    s.disk_stats.stamp = Some(Stamp::begin());
    let batch = s.extended_readings().unwrap();
    assert_eq!(batch.points[0].unit, "B/s");
    assert_eq!(batch.points[0].value, Some(0.));
    s.disk_stats.stamp.as_mut().unwrap().start -= std::time::Duration::from_secs(60);
    assert!(s
        .extended_readings()
        .unwrap()
        .points
        .iter()
        .all(|v| v.state == State::Stale && v.value.is_none()));
    for i in 1..33 {
        d.disks.insert(i, [None; 5]);
    }
    s.storage = Some(d.into());
    assert!(s.extended_readings().is_err());
    assert_eq!(s.readings().len(), 18);
}
