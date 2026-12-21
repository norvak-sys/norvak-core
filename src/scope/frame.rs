//! Strict, bounded single-stream PresentMon 2.6.1 v1 metrics.
use std::io::{self, BufRead, Read};
pub const MAX_FRAMES: usize = 500_000;
pub const MAX_FILE: usize = 64 * 1024 * 1024;
const CORE:&str="Application,ProcessID,SwapChainAddress,Runtime,SyncInterval,PresentFlags,Dropped,TimeInSeconds,msInPresentAPI,msBetweenPresents";
const DISPLAY:&str=",AllowsTearing,PresentMode,msUntilRenderComplete,msUntilDisplayed,msBetweenDisplayChange,msFlipDelay";
const ETW:&str=",EtwBufferFillPct,EtwBuffersInUse,EtwTotalBuffers,EtwEventsLost,EtwBuffersLost,OverflowedPresents";
pub fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Invalid, mixed or incomplete performance data",
    )
}
pub fn number(s: &str) -> io::Result<f64> {
    let v = s.parse::<f64>().map_err(|_| invalid())?;
    if !(0.0..=1e16).contains(&v) {
        return Err(invalid());
    }
    Ok(v)
}
pub fn lines(
    mut reader: impl BufRead,
    mut visit: impl FnMut(&str) -> io::Result<()>,
) -> io::Result<()> {
    let mut line = Vec::new();
    let mut size = 0;
    loop {
        line.clear();
        let n = reader.by_ref().take(4097).read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        size += n;
        if size > MAX_FILE || n > 4096 || !line.ends_with(b"\n") {
            return Err(invalid());
        }
        let s = std::str::from_utf8(&line[..n - 1]).map_err(|_| invalid())?;
        let s = s.strip_suffix('\r').unwrap_or(s);
        if s.is_empty() || s.contains(['\0', '\r']) {
            return Err(invalid());
        }
        visit(s)?;
    }
    if size == 0 {
        return Err(invalid());
    }
    Ok(())
}
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub end: f64,
    pub ms: f64,
    pub dropped: Option<bool>,
    pub qpc: Option<u64>,
}
#[derive(Default)]
pub struct Capture {
    pub app: String,
    pub pid: u32,
    pub chain: u64,
    pub frames: Vec<Frame>,
    pub lost: Option<u64>,
    pub gaps: usize,
}
fn header(s: &str) -> io::Result<(bool, bool, bool)> {
    let mut rest = s
        .trim_start_matches('\u{feff}')
        .strip_prefix(CORE)
        .ok_or_else(invalid)?;
    let display = rest.starts_with(DISPLAY);
    if display {
        rest = &rest[DISPLAY.len()..];
    }
    for suffix in [
        ",msUntilRenderStart,msGPUActive",
        ",msGPUVideoActive",
        ",msSinceInput",
    ] {
        if let Some(t) = rest.strip_prefix(suffix) {
            rest = t;
        }
    }
    let qpc = rest.starts_with(",QPCTime");
    if qpc {
        rest = &rest[8..];
    }
    if !rest.is_empty() && rest != ETW {
        return Err(invalid());
    }
    Ok((display, qpc, rest == ETW))
}
pub fn import(reader: impl BufRead) -> io::Result<Capture> {
    let mut out = Capture::default();
    let mut width = 0;
    let mut schema = (false, false, false);
    let mut prev = None;
    lines(reader, |s| {
        if width == 0 {
            schema = header(s)?;
            width = s.split(',').count();
            return Ok(());
        }
        let (display, qpc, status) = schema;
        let v: Vec<_> = s.split(',').take(33).collect();
        if v.len() != width
            || width > 32
            || v[0].is_empty()
            || v[0].len() > 160
            || v[0].contains(['|', '"', '/', '\\'])
            || v[0].chars().any(char::is_control)
        {
            return Err(invalid());
        }
        let pid = v[1].parse::<u32>().map_err(|_| invalid())?;
        let chain = u64::from_str_radix(v[2].strip_prefix("0x").ok_or_else(invalid)?, 16)
            .map_err(|_| invalid())?;
        if pid == 0 {
            return Err(invalid());
        }
        if out.pid == 0 {
            out.pid = pid;
            out.chain = chain;
            out.app = v[0].into();
        }
        if pid != out.pid || out.chain != chain || out.app != v[0] {
            return Err(io::Error::other(
                "Select one application, PID and swapchain per file",
            ));
        }
        for i in [4, 5] {
            v[i].parse::<i32>().map_err(|_| invalid())?;
        }
        let dropped = match v[6] {
            "0" => false,
            "1" => true,
            _ => return Err(invalid()),
        };
        let end = number(v[7])?;
        number(v[8])?;
        let ms = number(v[9])?;
        let stop = width - if status { 6 } else { 0 };
        for (i, &field) in v.iter().enumerate().take(stop - usize::from(qpc)).skip(10) {
            if display && i == 11 {
                continue;
            }
            if !field.parse::<f64>().is_ok_and(f64::is_finite) {
                return Err(invalid());
            }
        }
        let ticks = if qpc {
            Some(v[stop - 1].parse::<u64>().map_err(|_| invalid())?)
        } else {
            None
        };
        if status {
            for f in &v[stop..] {
                number(f)?;
            }
            let mut count = 0u64;
            for f in &v[stop + 3..] {
                count = count
                    .checked_add(f.parse::<u64>().map_err(|_| invalid())?)
                    .ok_or_else(invalid)?
            }
            out.lost = Some(out.lost.unwrap_or(0).max(count));
        }
        if (ms > 0. && ms < 0.000001)
            || end > 86400.
            || ms > 60000.
            || out.frames.len() >= MAX_FRAMES
        {
            return Err(invalid());
        }
        if let Some((t, last_qpc)) = prev {
            let delta: f64 = (end - t) * 1000.;
            if delta <= 0. || ms == 0. || ticks.is_some() && ticks <= last_qpc {
                return Err(invalid());
            }
            if (delta - ms).abs() > 0.05 {
                out.gaps += 1;
            }
        } else if ms == 0. {
            prev = Some((end, ticks));
            return Ok(());
        }
        prev = Some((end, ticks));
        out.frames.push(Frame {
            end,
            ms,
            dropped: display.then_some(dropped),
            qpc: ticks,
        });
        Ok(())
    })?;
    if out.frames.is_empty() {
        return Err(invalid());
    }
    Ok(out)
}
#[derive(Default, Clone, Debug)]
pub struct Stats {
    pub count: usize,
    pub seconds: f64,
    pub fps: f64,
    pub low1: Option<f64>,
    pub low01: Option<f64>,
    pub min: f64,
    pub median: f64,
    pub p95: f64,
    pub p99: f64,
    pub p999: Option<f64>,
    pub max: f64,
    pub stdev: f64,
    pub spikes: usize,
    pub dropped: Option<usize>,
    pub bins: [usize; 6],
    pub threshold: f64,
}
impl Stats {
    pub fn calculate(rows: &[Frame]) -> Option<Self> {
        if rows.is_empty() || rows.len() > MAX_FRAMES {
            return None;
        }
        let mut v = Vec::with_capacity(rows.len());
        let mut before = None;
        let mut bins = [0; 6];
        for f in rows {
            if !(0.0..=60000.).contains(&f.ms)
                || f.ms < 0.000001
                || !f.end.is_finite()
                || f.end < 0.
                || before.is_some_and(|t| f.end <= t)
            {
                return None;
            }
            v.push(f.ms);
            before = Some(f.end);
            bins[[8.33, 16.67, 25., 33.33, 50.].partition_point(|b| *b < f.ms)] += 1;
        }
        v.sort_unstable_by(f64::total_cmp);
        let count = v.len();
        let n = count as f64;
        let pct = |p: usize| v[(count * p).div_ceil(1000) - 1];
        let low = |d: usize| {
            (count >= d).then(|| {
                let k = count.div_ceil(d);
                1000. * k as f64 / v[count - k..].iter().sum::<f64>()
            })
        };
        let seconds = rows.last()?.end - rows[0].end + rows[0].ms / 1000.;
        let mean = v.iter().sum::<f64>() / n;
        let median = (v[(count - 1) / 2] + v[count / 2]) * 0.5;
        let threshold = (median * 2.).max(33.33);
        Some(Self {
            count,
            seconds,
            fps: n / seconds,
            low1: low(100),
            low01: low(1000),
            min: v[0],
            median,
            p95: pct(950),
            p99: pct(990),
            p999: (count >= 1000).then(|| pct(999)),
            max: v[count - 1],
            threshold,
            spikes: v.iter().filter(|x| **x > threshold).count(),
            bins,
            stdev: (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n).sqrt(),
            dropped: rows
                .iter()
                .all(|r| r.dropped.is_some())
                .then(|| rows.iter().filter(|f| f.dropped == Some(true)).count()),
        })
    }
}
pub fn peaks(values: &[Frame], limit: usize) -> Vec<f64> {
    if values.is_empty() || limit == 0 {
        return vec![];
    }
    values
        .chunks(values.len().div_ceil(limit))
        .map(|chunk| chunk.iter().map(|v| v.ms).fold(0., f64::max))
        .collect()
}
