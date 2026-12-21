use super::{
    energy::{Energy, Point, COUNT},
    frame::{self, invalid, number, Frame, Stats},
};
use crate::engine::Sample;
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::Path,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
pub const MAX_POINTS: usize = 14400;
pub const PRE: f64 = 120.;
pub const POST: f64 = 30.;
pub const RING: usize = 320;
pub fn qpc() -> io::Result<(u64, u64)> {
    let (mut t, mut hz) = (0, 0);
    // SAFETY: separate writable LARGE_INTEGER outputs, no shared pointers.
    if unsafe { QueryPerformanceCounter(&mut t) == 0 || QueryPerformanceFrequency(&mut hz) == 0 }
        || t < 0
        || hz <= 0
    {
        return Err(invalid());
    }
    Ok((t as u64, hz as u64))
}
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub birth: u64,
}
#[derive(Default, Clone)]
pub struct Session {
    pub id: u128,
    pub utc: u64,
    pub anchor: u64,
    pub hz: u64,
    pub process: Process,
    pub chain: u64,
    pub source: String,
    pub app: String,
    pub driver: String,
    pub note: String,
    pub duration: f64,
    pub mark: Option<f64>,
    pub lost: Option<u64>,
    pub gaps: usize,
    pub frames: Vec<Frame>,
    pub rows: Vec<Point>,
}
fn text_ok(s: &str) -> bool {
    s.len() <= 160 && !s.contains(['|', '/', '\\']) && !s.chars().any(char::is_control)
}
fn parse<T: std::str::FromStr>(s: &str) -> io::Result<T> {
    s.parse().map_err(|_| invalid())
}
fn optional<T: std::str::FromStr>(s: &str) -> io::Result<Option<T>> {
    if s == "-" {
        Ok(None)
    } else {
        parse(s).map(Some)
    }
}
fn opt(s: &str) -> io::Result<Option<f64>> {
    if s == "-" {
        Ok(None)
    } else {
        number(s).map(Some)
    }
}
fn show<T: ToString>(v: Option<T>) -> String {
    v.map(|x| x.to_string()).unwrap_or_else(|| "-".into())
}
impl Session {
    /// Retain the source time origin and session-wide quality warnings.
    pub fn frame_incident(&self) -> Option<Self> {
        let m = self.frames.iter().max_by(|a, b| a.ms.total_cmp(&b.ms))?.end;
        let start = (m - PRE).max(0.);
        let end = (m + POST).min(self.duration);
        let mut window = Session {
            id: self.id,
            utc: self.utc,
            anchor: self.anchor,
            hz: self.hz,
            process: self.process,
            chain: self.chain,
            source: self.source.clone(),
            app: self.app.clone(),
            driver: self.driver.clone(),
            duration: end,
            mark: Some(m),
            lost: self.lost,
            gaps: self.gaps,
            ..Default::default()
        };
        let a = self.frames.partition_point(|f| f.end < start);
        let b = self.frames.partition_point(|f| f.end <= end);
        if b <= a || b - a > 30000 {
            return None;
        }
        window.frames.extend_from_slice(&self.frames[a..b]);
        window.rows.extend(
            self.rows
                .iter()
                .filter(|p| (start..=end).contains(&p.t))
                .copied(),
        );
        Some(window)
    }
    pub fn stats(&self) -> Option<Stats> {
        Stats::calculate(&self.frames)
    }
    pub fn energy(&self) -> Energy {
        Energy::integrate(&self.rows, &self.frames)
    }
    pub fn from_csv(reader: impl BufRead) -> io::Result<Self> {
        let c = frame::import(reader)?;
        let duration = c.frames.last().ok_or_else(invalid)?.end;
        Ok(Self {
            id: crate::data::identity()?,
            source: "PM-v1".into(),
            app: c.app,
            process: Process {
                pid: c.pid,
                birth: 0,
            },
            chain: c.chain,
            frames: c.frames,
            lost: c.lost,
            gaps: c.gaps,
            duration,
            ..Default::default()
        })
    }
    pub fn load(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > frame::MAX_FILE as u64 {
            return Err(invalid());
        }
        let reader = BufReader::new(file);
        if path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("csv"))
        {
            return Self::from_csv(reader);
        }
        Self::decode(reader)
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if !path
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("fcs"))
        {
            return Err(invalid());
        }
        let f = File::create_new(path)?;
        let mut writer = BufWriter::with_capacity(65536, f);
        self.encode(&mut writer)?;
        writer.flush()?;
        writer.get_ref().sync_all()
    }
    pub fn encode(&self, mut writer: impl Write) -> io::Result<()> {
        if self.frames.len() > frame::MAX_FRAMES
            || self.rows.len() > MAX_POINTS
            || ![&self.source, &self.app, &self.driver, &self.note]
                .iter()
                .all(|v| text_ok(v))
        {
            return Err(invalid());
        }
        let mut bytes = 0;
        let mut line = |s: String| -> io::Result<()> {
            bytes += s.len() + 1;
            if bytes > frame::MAX_FILE || s.len() > 4094 {
                return Err(invalid());
            }
            writeln!(writer, "{s}")
        };
        line(format!(
            "FCS1|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            env!("CARGO_PKG_VERSION"),
            self.id,
            self.utc,
            self.anchor,
            self.hz,
            self.process.pid,
            self.process.birth,
            self.chain,
            self.source,
            self.app,
            self.driver,
            self.note,
            self.duration,
            show(self.mark),
            show(self.lost),
            self.gaps
        ))?;
        for f in &self.frames {
            line(format!(
                "F|{}|{}|{}|{}",
                f.end,
                f.ms,
                show(f.dropped.map(u8::from)),
                show(f.qpc)
            ))?;
        }
        for p in &self.rows {
            let mut row = format!(
                "S|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
                p.t,
                show(p.gpu_t),
                show(p.disk_t),
                show(p.diag_t),
                p.seq,
                p.epoch,
                show(p.mj),
                p.state,
                show(p.pstate),
                show(p.limited.map(u8::from)),
                p.errors
            );
            for v in p.stage.into_iter().chain(p.data) {
                row.push('|');
                row.push_str(&show(v));
            }
            line(row)?;
        }
        line(format!("END|{}|{}", self.frames.len(), self.rows.len()))
    }
    pub fn decode(reader: impl BufRead) -> io::Result<Self> {
        let mut s = Self::default();
        let mut head = false;
        let mut done = false;
        fn flag(v: &str) -> io::Result<Option<bool>> {
            match v {
                "0" => Ok(Some(false)),
                "1" => Ok(Some(true)),
                "-" => Ok(None),
                _ => Err(invalid()),
            }
        }
        frame::lines(reader, |line| {
            if done {
                return Err(invalid());
            }
            let f: Vec<_> = line.split('|').take(33).collect();
            match f[0] {
                "FCS1" if !head && f.len() == 17 => {
                    if f[1] != env!("CARGO_PKG_VERSION")
                        || !matches!(f[9], "Telemetry" | "Blackbox" | "Pulse" | "PM-v1")
                        || !f[9..=12].iter().all(|t| text_ok(t))
                    {
                        return Err(invalid());
                    }
                    s.id = parse(f[2])?;
                    s.utc = parse(f[3])?;
                    s.anchor = parse(f[4])?;
                    s.hz = parse(f[5])?;
                    s.process = Process {
                        pid: parse(f[6])?,
                        birth: parse(f[7])?,
                    };
                    s.chain = parse(f[8])?;
                    s.source = f[9].into();
                    s.app = f[10].into();
                    s.driver = f[11].into();
                    s.note = f[12].into();
                    s.duration = number(f[13])?;
                    s.mark = opt(f[14])?;
                    s.lost = optional(f[15])?;
                    s.gaps = parse(f[16])?;
                    if s.duration > 86400. || s.mark.is_some_and(|v| v > s.duration) {
                        return Err(invalid());
                    }
                    head = true;
                }
                "F" if head
                    && s.rows.is_empty()
                    && f.len() == 5
                    && s.frames.len() < frame::MAX_FRAMES =>
                {
                    let end = number(f[1])?;
                    let ms = number(f[2])?;
                    if end > s.duration
                        || ms < 0.000001
                        || ms > 60000.
                        || s.frames.last().is_some_and(|v| v.end >= end)
                    {
                        return Err(invalid());
                    }
                    s.frames.push(Frame {
                        end,
                        ms,
                        dropped: flag(f[3])?,
                        qpc: optional(f[4])?,
                    });
                }
                "S" if head && f.len() == 15 + COUNT && s.rows.len() < MAX_POINTS => {
                    let mut p = Point {
                        t: number(f[1])?,
                        gpu_t: opt(f[2])?,
                        disk_t: opt(f[3])?,
                        diag_t: opt(f[4])?,
                        seq: parse(f[5])?,
                        epoch: parse(f[6])?,
                        mj: optional(f[7])?,
                        state: parse(f[8])?,
                        pstate: optional(f[9])?,
                        limited: flag(f[10])?,
                        errors: parse(f[11])?,
                        ..Default::default()
                    };
                    if p.state > 5
                        || p.t > s.duration
                        || [p.gpu_t, p.disk_t, p.diag_t]
                            .into_iter()
                            .flatten()
                            .any(|t| t > p.t)
                        || s.rows.last().is_some_and(|q| {
                            q.t >= p.t
                                || p.seq < q.seq
                                || p.epoch < q.epoch
                                || q.gpu_t.zip(p.gpu_t).is_some_and(|(a, b)| b < a)
                        })
                    {
                        return Err(invalid());
                    }
                    for (dst, field) in p.stage.iter_mut().chain(&mut p.data).zip(&f[12..]) {
                        *dst = opt(field)?;
                    }
                    for i in [0, 1, 2, 3, 4, 5, 9] {
                        if p.data[i].is_some_and(|x| x > 100.) {
                            return Err(invalid());
                        }
                    }
                    if p.pstate.is_some_and(|v| v > 15) || p.data[7].is_some_and(|v| v > 5000.) {
                        return Err(invalid());
                    }
                    s.rows.push(p);
                }
                "END"
                    if head
                        && f.len() == 3
                        && parse::<usize>(f[1])? == s.frames.len()
                        && parse::<usize>(f[2])? == s.rows.len() =>
                {
                    done = true
                }
                _ => return Err(invalid()),
            }
            Ok(())
        })?;
        if (s.source == "PM-v1" && (!s.rows.is_empty() || s.process.pid == 0))
            || (s.source == "Pulse"
                && (s.process.birth == 0 || s.process.pid == 0 || s.hz == 0 || s.frames.is_empty()))
            || (matches!(s.source.as_str(), "Telemetry" | "Blackbox") && !s.frames.is_empty())
            || (s.source == "Blackbox" && s.mark.is_none())
            || (s.source == "Telemetry" && s.mark.is_some())
        {
            return Err(invalid());
        }
        let mut prev = None;
        for r in &s.frames {
            if r.qpc.is_some() && r.qpc <= prev {
                return Err(invalid());
            }
            if s.source == "Pulse" {
                let tick = r
                    .qpc
                    .and_then(|v| v.checked_sub(s.anchor))
                    .ok_or_else(invalid)?;
                if (tick as f64 / s.hz as f64 - r.end).abs() > 1e-6 {
                    return Err(invalid());
                }
            }
            prev = r.qpc;
        }
        if !done || s.rows.is_empty() && s.frames.is_empty() {
            return Err(invalid());
        }
        Ok(s)
    }
}
pub struct Recorder {
    origin: Instant,
    pub session: Session,
    pub ring: VecDeque<Point>,
    pub incident: Option<Session>,
}
impl Recorder {
    pub fn new(note: String) -> io::Result<Self> {
        if !text_ok(&note) {
            return Err(invalid());
        }
        let (anchor, hz) = qpc()?;
        let origin = Instant::now();
        let utc = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| invalid())?
            .as_millis() as u64;
        let session = Session {
            id: crate::data::identity()?,
            utc,
            anchor,
            hz,
            note,
            source: "Telemetry".into(),
            ..Default::default()
        };
        Ok(Self {
            origin,
            session,
            ring: VecDeque::with_capacity(RING),
            incident: None,
        })
    }
    pub fn mark(&mut self) {
        if self.ring.is_empty() || self.incident.is_some() {
            return;
        }
        let mut b = Session {
            id: self.session.id,
            source: "Blackbox".into(),
            utc: self.session.utc,
            anchor: self.session.anchor,
            hz: self.session.hz,
            driver: self.session.driver.clone(),
            ..Default::default()
        };
        b.mark = Some(self.origin.elapsed().as_secs_f64());
        b.duration = b.mark.unwrap_or_default();
        b.rows.extend(
            self.ring
                .iter()
                .copied()
                .filter(|p| b.duration - p.t <= PRE),
        );
        b.gaps = b
            .rows
            .windows(2)
            .filter(|pair| {
                pair[1].t - pair[0].t > 1.5 || pair[1].seq.saturating_sub(pair[0].seq) > 1
            })
            .count();
        self.incident = Some(b);
    }
    pub fn observe(&mut self, s: &Sample) -> bool {
        let p = Point::capture(s, self.origin);
        if p.t >= 7200. || self.session.rows.len() >= MAX_POINTS {
            return false;
        }
        if let Some(q) = self.session.rows.last() {
            if p.t - q.t < 0.45 {
                return true;
            }
            if p.t - q.t > 1.5 || p.seq.saturating_sub(q.seq) > 1 {
                self.session.gaps += 1;
            }
        }
        if self.session.driver.is_empty() {
            if let Some(name) = s
                .adapters
                .as_ref()
                .and_then(|v| v.rows.iter().find(|r| r.primary))
                .and_then(|a| a.driver.as_ref())
            {
                self.session.driver = name.clone();
            }
        }
        self.push(p);
        true
    }
    pub fn push(&mut self, p: Point) {
        if self.session.rows.len() >= MAX_POINTS {
            return;
        }
        while self.ring.len() >= RING || self.ring.front().is_some_and(|q| p.t - q.t > PRE) {
            self.ring.pop_front();
        }
        self.ring.push_back(p);
        if let Some(b) = &mut self.incident {
            if b.mark.is_some_and(|m| p.t <= m + POST) && b.rows.len() < RING + 80 {
                if b.rows
                    .last()
                    .is_some_and(|q| p.t - q.t > 1.5 || p.seq.saturating_sub(q.seq) > 1)
                {
                    b.gaps += 1;
                }
                b.rows.push(p);
                b.duration = p.t;
            }
        }
        self.session.duration = p.t;
        self.session.rows.push(p);
    }
}
