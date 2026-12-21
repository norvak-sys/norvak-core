//! Internal J04 lab projection. No transport, I/O, second Engine or sensor calls.
//! Use exactly one emitter for the lifetime of a bound source session.
use ferrum_core::{
    data::Reading,
    engine::{Sample, State},
};
use std::{
    fmt::Write,
    time::{SystemTime, UNIX_EPOCH},
};
const MAX_SAFE: u64 = (1 << 53) - 1;
const BYTES: f64 = (1u64 << 50) as f64;
pub(super) const KEYS: [&str; 16] = [
    "cpu",
    "gpu",
    "cpuTemp",
    "gpuTemp",
    "ram",
    "ramTotal",
    "vram",
    "vramTotal",
    "fan1",
    "fan2",
    "fan3",
    "fan4",
    "nvme",
    "gaming",
    "gpuPower",
    "gpuClock",
];
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Session,
    Sequence,
    Clock,
    Encoding,
}
/// One source value, independent of where it came from: a snapshot or a file.
pub struct Row<'a> {
    pub id: &'a str,
    pub unit: &'a str,
    pub value: Option<f64>,
    pub available: bool,
    pub seq: u64,
    pub age_ms: Option<u64>,
}
pub struct Projection {
    session: u128,
    seq: u64,
    at: u64,
    source: [u64; 2],
    /// Per value: last change time in Unix ms and the value bits at that time.
    changed: [Option<(u64, u64)>; 16],
}
/// Rows of a snapshot. Same narrowing as `data::Reading`: a value is only used
/// when the source calls it available and carries no fault.
pub(super) fn rows_of(rows: &[Reading]) -> Vec<Row<'_>> {
    rows.iter()
        .map(|r| Row {
            id: r.id,
            unit: r.unit,
            value: r.value,
            available: r.state == State::Available && r.error.is_none(),
            seq: r.seq,
            age_ms: r.age_ms.map(|v| v.min(u128::from(u64::MAX)) as u64),
        })
        .collect()
}
// Only availability, units, bounds and pair validation are shared across domains.
pub(super) fn select(
    system: u64,
    graphics: u64,
    eco: bool,
    rows: &[Row<'_>],
) -> [Option<(f64, &'static str, u128)>; 16] {
    let get = |id: &str, unit: &'static str, low: f64, high: f64| {
        let mut matched = rows.iter().filter(|r| r.id == id);
        let r = matched.next()?;
        let gpu = id.starts_with("gpu.") || id.starts_with("vram.");
        let expected = if gpu { graphics } else { system };
        let ttl = if eco {
            12000
        } else if gpu {
            3000
        } else {
            2000
        };
        let age = u128::from(r.age_ms?);
        let value = r.value?;
        if matched.next().is_some()
            || !r.available
            || r.unit != unit
            || r.seq == 0
            || r.seq != expected
            || age >= ttl
            || !(low..=high).contains(&value)
            || matches!(unit, "B" | "MHz") && value.fract() != 0.
        {
            return None;
        }
        Some((value, unit, age))
    };
    let mut values = [None; 16];
    values[0] = get("cpu.load", "%", 0., 100.);
    values[1] = get("gpu.load", "%", 0., 100.);
    values[3] = get("gpu.temp", "C", -30., 130.);
    values[14] = get("gpu.power", "W", 0., 2000.);
    values[15] = get("gpu.clock", "MHz", 0., 10000.);
    for (i, used, total) in [(4, "ram.used", "ram.total"), (6, "vram.used", "vram.total")] {
        if let (Some(a), Some(b)) = (get(used, "B", 0., BYTES), get(total, "B", 1., BYTES)) {
            if a.0 <= b.0 && a.2 == b.2 {
                values[i] = Some(a);
                values[i + 1] = Some(b)
            }
        }
    }
    // Unavailable CPU temperature, fans, NVMe and confirmed game state stay null.
    values
}
impl Projection {
    pub fn new(s: &Sample) -> Result<Self, Error> {
        Self::bind(s.session)
    }
    /// Binds one source session without a snapshot. Used for a feed file.
    pub fn bind(session: u128) -> Result<Self, Error> {
        if session == 0 {
            return Err(Error::Session);
        }
        Ok(Self {
            session,
            seq: 0,
            at: 0,
            source: [0; 2],
            changed: [None; 16],
        })
    }
    pub fn snapshot(&mut self, s: &Sample) -> Result<Option<String>, Error> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Clock)?
            .as_millis();
        self.encode(s, &s.readings(), now.try_into().map_err(|_| Error::Clock)?)
    }
    fn encode(&mut self, s: &Sample, rows: &[Reading], at: u64) -> Result<Option<String>, Error> {
        let rows = rows_of(rows);
        self.encode_from(
            s.session,
            s.system.count,
            s.graphics.count,
            s.eco,
            &rows,
            at,
        )
    }
    /// Same encoding, from rows that may come from a file instead of a snapshot.
    pub fn encode_from(
        &mut self,
        session: u128,
        system: u64,
        graphics: u64,
        eco: bool,
        rows: &[Row<'_>],
        at: u64,
    ) -> Result<Option<String>, Error> {
        if self.session != session {
            return Err(Error::Session);
        }
        if at < self.at || at > MAX_SAFE {
            return Err(Error::Clock);
        }
        let seq = self
            .seq
            .checked_add(1)
            .filter(|v| *v <= MAX_SAFE)
            .ok_or(Error::Sequence)?;
        if system < self.source[0] || graphics < self.source[1] {
            return Err(Error::Sequence);
        }
        let profile = if eco { "eco" } else { "normal" };
        // Frozen J04SIG1 only. C3A has its own typed projection and signature domain.
        let values = select(system, graphics, eco, rows);
        if values.iter().all(Option::is_none) {
            return Ok(None);
        }
        let mut buf=format!("{{\"version\":1,\"session\":\"{:032x}\",\"seq\":{seq},\"at\":{at},\"profile\":\"{profile}\",\"values\":{{",self.session);
        for (i, (key, sample)) in KEYS.into_iter().zip(values).enumerate() {
            if i > 0 {
                buf.push(',')
            }
            write!(buf, "\"{key}\":").map_err(|_| Error::Encoding)?;
            let Some((v, u, _read_age)) = sample else {
                self.changed[i] = None;
                buf.push_str("null");
                continue;
            };
            // One timestamp per value: the moment the value itself last changed.
            // A new frame does not reset it; a changed value gets a new one.
            let bits = v.to_bits();
            let changed = match self.changed[i] {
                Some((changed, last)) if last == bits => changed,
                _ => at,
            };
            let age = at.saturating_sub(changed);
            self.changed[i] = Some((changed, bits));
            // Fixed-point precision caps length even for very small subnormal values.
            if matches!(u, "B" | "MHz") {
                write!(buf, "[{v:.0},\"{u}\",{age},{changed}]")
            } else {
                write!(buf, "[{v:.4},\"{u}\",{age},{changed}]")
            }
            .map_err(|_| Error::Encoding)?;
        }
        buf.push_str("}}");
        if buf.len() > 4096 || !buf.is_ascii() {
            return Err(Error::Encoding);
        }
        self.seq = seq;
        self.at = at;
        self.source = [system, graphics];
        Ok(Some(buf))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_core::data::Stamp;
    fn source() -> Sample {
        let mut s = Sample {
            session: 0x112233445566778899aabbccddeeff,
            state: State::Available,
            ..Default::default()
        };
        let t = std::time::Instant::now();
        let stamp = Stamp {
            start: t,
            end: t,
            published: t,
            utc_ms: 1800000000000,
        };
        s.system.stamp = Some(stamp);
        s.graphics.stamp = Some(stamp);
        s.gpu_time = Some(t);
        s.system.count = 7;
        s.graphics.count = 4;
        s.host.cpu_usage = Some(0.);
        s.host.ram_used_bytes = 4294967296;
        s.host.ram_total_bytes = 17179869184;
        s.gpu.usage = Some(64);
        s.gpu.temperature = Some(55);
        s.gpu.power_w = Some(123.25);
        s.gpu.core_clock = Some(1770);
        s.gpu.fan_speed = Some(88);
        s.gpu.vram = Some((2147483648, 10737418240));
        s
    }
    fn synthetic(s: &Sample) -> Vec<Reading> {
        let mut rows = s.readings();
        for r in &mut rows {
            r.age_ms = Some(if r.provider == "NVML" { 320 } else { 125 })
        }
        rows
    }
    #[test]
    fn each_value_keeps_its_change_time() {
        let s = source();
        let mut p = Projection::new(&s).unwrap();
        let rows = synthetic(&s);
        let first = p.encode(&s, &rows, 1_800_000_000_000).unwrap().unwrap();
        assert!(first.contains("\"cpu\":[0.0000,\"%\",0,1800000000000]"));
        assert!(first.contains("\"ramTotal\":[17179869184,\"B\",0,1800000000000]"));
        // Same values one second later: the stamps stay, the ages grow.
        let second = p.encode(&s, &rows, 1_800_000_001_000).unwrap().unwrap();
        assert!(second.contains("\"cpu\":[0.0000,\"%\",1000,1800000000000]"));
        assert!(second.contains("\"gpuTemp\":[55.0000,\"C\",1000,1800000000000]"));
        // A changed value gets a new stamp and a zero age.
        let mut next = source();
        next.host.cpu_usage = Some(5.);
        let third = p
            .encode(&next, &synthetic(&next), 1_800_000_002_000)
            .unwrap()
            .unwrap();
        assert!(third.contains("\"cpu\":[5.0000,\"%\",0,1800000002000]"));
        assert!(third.contains("\"gpuTemp\":[55.0000,\"C\",2000,1800000000000]"));
        // A value that drops out loses its stamp and restarts when it returns.
        let mut missing = synthetic(&s);
        for r in &mut missing {
            if r.id == "gpu.load" {
                r.state = State::TemporarilyUnavailable;
            }
        }
        let fourth = p.encode(&s, &missing, 1_800_000_003_000).unwrap().unwrap();
        assert!(fourth.contains("\"gpu\":null"));
        let fifth = p.encode(&s, &rows, 1_800_000_004_000).unwrap().unwrap();
        assert!(fifth.contains("\"gpu\":[64.0000,\"%\",0,1800000004000]"));
    }

    #[test]
    fn golden_j03_ascii() {
        let s = source();
        let mut p = Projection::new(&s).unwrap();
        let text = p
            .encode(&s, &synthetic(&s), 1800000000000)
            .unwrap()
            .unwrap();
        assert_eq!(
            text,
            include_str!("../../tests/fixtures/j04-synthetic.json").trim()
        );
        assert_eq!(
            KEYS.into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            16
        );
        assert!(!text.contains("commit") && !text.contains("self.") && !text.contains('\\'));
    }
    #[test]
    fn repeated_snapshot_refreshes_envelope_only() {
        let mut s = source();
        let mut p = Projection::new(&s).unwrap();
        assert!(p.snapshot(&s).unwrap().unwrap().contains("\"seq\":1"));
        assert!(p.snapshot(&s).unwrap().unwrap().contains("\"seq\":2"));
        assert_eq!((s.system.count, s.graphics.count), (7, 4));
        let mut rows = synthetic(&s);
        for r in &mut rows {
            r.age_ms = Some(3000)
        }
        assert!(p.encode(&s, &rows, p.at).unwrap().is_none());
        s.eco = true;
        let text = p.encode(&s, &rows, p.at).unwrap().unwrap();
        assert!(text.contains("\"seq\":3") && text.contains("\"eco\""));
        assert!(text.contains("\"cpu\":[0.0000,\"%\","));
        assert!(text.contains("\"gpuTemp\":[55.0000,\"C\","));
        for r in &mut rows {
            r.age_ms = Some(12000)
        }
        assert!(p.encode(&s, &rows, p.at).unwrap().is_none());
    }
    #[test]
    fn reject_invalid_memory_timing_and_fields() {
        let s = source();
        let mut p = Projection::new(&s).unwrap();
        let mut rows = synthetic(&s);
        for r in &mut rows {
            match r.id {
                "ram.total" => r.age_ms = Some(126),
                "vram.used" => r.value = Some(99999999999.),
                "gpu.load" => r.value = Some(f64::NAN),
                "gpu.temp" => r.state = State::Failed,
                "gpu.power" => r.unit = "MHz",
                "gpu.clock" => r.value = Some(1.5),
                _ => {}
            }
        }
        let text = p.encode(&s, &rows, 5).unwrap().unwrap();
        assert!(text.contains("\"cpu\":[0.0000,"));
        assert_eq!(text.matches(":null").count(), 15);
        rows.iter_mut().find(|r| r.id == "cpu.load").unwrap().age_ms = Some(2000);
        assert_eq!(p.encode(&s, &rows, 6), Ok(None));
    }
    #[test]
    fn session_order_clock_and_exhaustion() {
        assert!(Projection::new(&Sample::default()).is_err());
        let mut s = source();
        let mut p = Projection::new(&s).unwrap();
        let rows = synthetic(&s);
        p.encode(&s, &rows, 5).unwrap();
        assert_eq!(p.encode(&s, &rows, 4), Err(Error::Clock));
        assert_eq!(p.encode(&s, &rows, MAX_SAFE + 1), Err(Error::Clock));
        s.session += 1;
        assert_eq!(p.snapshot(&s), Err(Error::Session));
        s.session -= 1;
        s.system.count -= 1;
        assert_eq!(p.snapshot(&s), Err(Error::Sequence));
        s.system.count += 1;
        p.seq = MAX_SAFE;
        assert_eq!(p.snapshot(&s), Err(Error::Sequence));
    }
}
