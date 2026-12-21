//! Same-boot lab capture only. Never infer alignment from a CSV wall clock.
use super::{
    frame::{invalid, lines, Frame},
    session::{Process, Session},
};
use std::io::{self, BufRead};
pub fn join(reader: impl BufRead, session: &mut Session) -> io::Result<f64> {
    let mut stamps = Vec::<u64>::new();
    let mut head = None;
    let mut done = false;
    lines(reader, |s| {
        let f: Vec<_> = s.split_ascii_whitespace().take(5).collect();
        match f.as_slice() {
            ["PULSE1", p, b, h] if head.is_none() => {
                let id = Process {
                    pid: p.parse().map_err(|_| invalid())?,
                    birth: b.parse().map_err(|_| invalid())?,
                };
                let hz = h.parse::<u64>().map_err(|_| invalid())?;
                if hz == 0 || id.pid == 0 || id.birth == 0 {
                    return Err(invalid());
                }
                head = Some((id, hz));
            }
            [v] if !done && head.is_some() && stamps.len() < 15000 => {
                let t = v.parse().map_err(|_| invalid())?;
                if t == 0 || stamps.last().is_some_and(|p| *p >= t) {
                    return Err(invalid());
                }
                stamps.push(t);
            }
            ["END", n] if !done && n.parse::<usize>().ok() == Some(stamps.len()) => done = true,
            _ => return Err(invalid()),
        }
        Ok(())
    })?;
    let (id, hz) = head.ok_or_else(invalid)?;
    if !done || stamps.len() < 2 || !session.frames.is_empty() {
        return Err(invalid());
    }
    let first = stamps[0];
    let anchor = if session.rows.is_empty() {
        first
    } else {
        if session.process != id
            || session.hz != hz
            || session.anchor.abs_diff(first) > hz.saturating_mul(3)
        {
            return Err(invalid());
        }
        session.anchor
    };
    let rel = |t: u64| (i128::from(t) - i128::from(anchor)) as f64 / hz as f64;
    let rows: Vec<_> = stamps
        .windows(2)
        .filter(|w| w[0] >= anchor)
        .map(|w| Frame {
            end: rel(w[1]),
            ms: (w[1] - w[0]) as f64 * 1000. / hz as f64,
            dropped: None,
            qpc: Some(w[1]),
        })
        .collect();
    if rows.is_empty() || rows.iter().any(|r| r.ms > 60000. || r.end > 100.) {
        return Err(invalid());
    }
    session.duration = session.duration.max(rows.last().ok_or_else(invalid)?.end);
    session.anchor = anchor;
    session.hz = hz;
    session.process = id;
    session.frames = rows;
    session.source = "Pulse".into();
    session.app = "ferrum-pulse.exe".into();
    Ok(rel(first))
}
