//! C3A lab only. Kept out of both the legacy signer and the sensor threads.
use crate::projection::{rows_of, select, Error, KEYS};
use ferrum_core::{
    engine::Sample,
    j04::{
        codec::{b64url, b64url_decode},
        envelope::{MAX_INPUT, MAX_PAYLOAD, TTLS},
    },
};
use std::{
    fmt::Write,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
const MAX_SAFE: u64 = (1 << 53) - 1;
const SKEW_MS: u64 = 250;
pub const VERSION: u64 = 2;
pub const DOMAIN: &str = "J04SIG2";

/// The exact J04SIG2 signing input, shared by the writer and crash recovery.
pub fn preimage(kid: &str, sid: &str, seq: u64, iat: u64, exp: u64, payload: &str) -> String {
    format!("{DOMAIN}\n{VERSION}\nES256\n{kid}\n{sid}\n{seq}\n{iat}\n{exp}\n{payload}")
}

// Only this projection can construct a v2 payload. No arbitrary JSON input.
#[derive(Debug, PartialEq)]
pub struct Payload(String);
impl Payload {
    pub fn json(&self) -> &str {
        &self.0
    }

    // Preimage only. No CNG calls, private keys or file output.
    pub fn signing_input(
        &self,
        v: u64,
        kid: &str,
        sid: &str,
        seq: u64,
        iat: u64,
        exp: u64,
    ) -> Result<Vec<u8>, Error> {
        if v != VERSION
            || kid.len() != 43
            || sid.len() != 22
            || b64url_decode(kid).is_none()
            || b64url_decode(sid).is_none()
            || !(1..=MAX_SAFE).contains(&seq)
            || iat == 0
            || exp > MAX_SAFE
            || !TTLS
                .iter()
                .any(|ttl| iat.checked_add(u64::from(*ttl)) == Some(exp))
        {
            return Err(Error::Encoding);
        }
        let input = preimage(kid, sid, seq, iat, exp, &b64url(self.json().as_bytes()));
        if input.len() > MAX_INPUT {
            return Err(Error::Encoding);
        }
        Ok(input.into_bytes())
    }
}
#[derive(Clone, Copy)]
struct Pass {
    seq: u64,
    start: Instant,
    utc: u64,
}
#[derive(Clone)]
pub struct Projection {
    session: u128,
    generation: u64,
    seq: u64,
    origin: Option<(Instant, u64)>,
    last_at: u64,
    last_tick: Option<Instant>,
    passes: [Option<Pass>; 2],
    changed: [Option<(u64, u64)>; 16],
}
impl Projection {
    pub fn new(s: &Sample) -> Result<Self, Error> {
        if s.session == 0 {
            return Err(Error::Session);
        }
        Ok(Self {
            session: s.session,
            generation: s.generation,
            seq: 0,
            origin: None,
            last_at: 0,
            last_tick: None,
            passes: [None; 2],
            changed: [None; 16],
        })
    }
    pub fn snapshot(&mut self, s: &Sample) -> Result<Option<Payload>, Error> {
        let tick = Instant::now();
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Clock)?
            .as_millis();
        self.encode_from(s, tick, at.try_into().map_err(|_| Error::Clock)?)
    }

    // Project a single immutable engine snapshot. Never infer freshness from the
    // output sequence. Use one monotonic projection instant for both RAM pairs.
    pub(crate) fn encode_from(
        &mut self,
        s: &Sample,
        tick: Instant,
        at: u64,
    ) -> Result<Option<Payload>, Error> {
        if self.session != s.session {
            return Err(Error::Session);
        }
        if s.generation < self.generation {
            return Err(Error::Sequence);
        }
        if at < self.last_at || at == 0 || at > MAX_SAFE || self.last_tick.is_some_and(|t| tick < t)
        {
            return Err(Error::Clock);
        }
        let mut next = self.clone();
        let (base, wall) = *next.origin.get_or_insert((tick, at));
        if (at - wall).abs_diff(elapsed(tick, base)?) > SKEW_MS {
            return Err(Error::Clock);
        }
        next.last_tick = Some(tick);
        next.last_at = at;
        if s.generation != self.generation {
            next.generation = s.generation;
            next.passes[1] = None;
            for (i, key) in KEYS.iter().enumerate() {
                if gpu(key) {
                    next.changed[i] = None;
                }
            }
        }
        let readings = s.readings();
        let mut rows = rows_of(&readings);
        for (index, stats) in [&s.system, &s.graphics].into_iter().enumerate() {
            let mut age = None;
            if let Some(t) = stats.stamp.filter(|_| stats.count > 0) {
                let utc = u64::try_from(t.utc_ms).map_err(|_| Error::Clock)?;
                let ms = elapsed(tick, t.start)?;
                if utc == 0
                    || utc > at
                    || t.start > t.end
                    || t.end > t.published
                    || t.published > tick
                    || (at - utc).abs_diff(ms) > SKEW_MS
                {
                    return Err(Error::Clock);
                }
                if let Some(old) = next.passes[index] {
                    if stats.count < old.seq
                        || t.start < old.start
                        || utc < old.utc
                        || (stats.count == old.seq && (t.start != old.start || utc != old.utc))
                    {
                        return Err(Error::Sequence);
                    }
                }
                next.passes[index] = Some(Pass {
                    seq: stats.count,
                    start: t.start,
                    utc,
                });
                // UTC checks consistency; elapsed time comes only from the monotonic clock.
                age = Some(ms);
            }
            for row in rows.iter_mut().filter(|r| usize::from(gpu(r.id)) == index) {
                row.age_ms = age;
            }
        }
        let values = select(s.system.count, s.graphics.count, s.eco, &rows);
        if values.iter().all(Option::is_none) {
            *self = next;
            return Ok(None);
        }
        let seq = self
            .seq
            .checked_add(1)
            .filter(|n| *n <= MAX_SAFE)
            .ok_or(Error::Sequence)?;
        let profile = if s.eco { "eco" } else { "normal" };
        let mut buf=format!("{{\"version\":{VERSION},\"session\":\"{:032x}\",\"seq\":{seq},\"at\":{at},\"profile\":\"{profile}\",\"values\":{{",self.session);
        for (i, (key, sample)) in KEYS.into_iter().zip(values).enumerate() {
            if i > 0 {
                buf.push(',')
            }
            write!(buf, "\"{key}\":").map_err(|_| Error::Encoding)?;
            let Some((v, u, age)) = sample else {
                buf.push_str("null");
                continue;
            };
            let pass = next.passes[usize::from(gpu(key))].ok_or(Error::Clock)?;
            let changed = match next.changed[i] {
                Some((bits, time)) if bits == v.to_bits() => time,
                _ => pass.utc,
            };
            next.changed[i] = Some((v.to_bits(), changed));
            let places = if matches!(u, "B" | "MHz") { 0 } else { 4 };
            write!(buf, "[{v:.places$},\"{u}\",{age},{changed}]").map_err(|_| Error::Encoding)?;
        }
        buf.push_str("}}");
        if buf.len() > MAX_PAYLOAD || !buf.is_ascii() {
            return Err(Error::Encoding);
        }
        next.seq = seq;
        *self = next;
        Ok(Some(Payload(buf)))
    }
}
fn elapsed(t: Instant, start: Instant) -> Result<u64, Error> {
    t.checked_duration_since(start)
        .ok_or(Error::Clock)?
        .as_millis()
        .try_into()
        .map_err(|_| Error::Clock)
}
fn gpu(id: &str) -> bool {
    id.starts_with("gpu") || id.starts_with("vram")
}
