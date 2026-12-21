//! Opt-in feed: copies the newest published Ferrum readings into one text file.
//!
//! The measurement path stays untouched. The owner calls [`Source::tick`] from
//! outside the sensor workers; the writer copies values the engine has already
//! published and adds no sensor read, no thread and no timer of its own. Without
//! an owner call the file is never written.
//!
//! Layout, ASCII, LF, one row per reading:
//!
//! ```text
//! J04SOURCE 1
//! session <32 hex digits>
//! at <unix milliseconds>
//! system <count> graphics <count> eco <0|1>
//! <id> <value|-> <unit> <state> <seq> <utc_ms>
//! ```
//!
//! One column per field and no quoting, because ids and units are plain ASCII
//! words without spaces. The file is unsigned on purpose: it stays inside the
//! trust boundary of the signer account, and the signature covers the projected
//! J03 payload, not this file.
use crate::{engine::Sample, j04::export::publish_atomic};
use std::{
    fmt::Write,
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub const FEED: &str = "j04-source.txt";
pub const TEMP: &str = "j04-source.txt.tmp";
/// Marker a reader touches next to the feed while it works. The signer writes
/// it every second; the name also appears in `labs/j04/sourcefile.rs`.
pub const READER: &str = "j04-reader.txt";
/// A marker older than this means no reader, so the normal profile returns.
pub const READER_MAX_AGE: Duration = Duration::from_secs(3);
pub const VERSION: u8 = 1;
/// Upper bound for one feed file, the same as the envelope.
pub const LIMIT: usize = 16_384;
/// At most one write per second, like the signed export.
pub const PERIOD: Duration = Duration::from_secs(1);

pub struct Source {
    path: PathBuf,
    temp: PathBuf,
    reader: PathBuf,
    last: Option<Instant>,
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

/// Value as written to the file. `Display` for `f64` is the shortest text that
/// reads back to the same bits, so no precision is lost on the way.
fn value(out: &mut String, value: Option<f64>) {
    match value {
        Some(v) => {
            let _ = write!(out, "{v}");
        }
        None => out.push('-'),
    }
}

impl Source {
    /// Creates the folder if needed and checks it once. Writes nothing yet.
    pub fn new(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let dir = crate::j04::export::validate_dir(dir)?;
        Ok(Self {
            path: dir.join(FEED),
            temp: dir.join(TEMP),
            reader: dir.join(READER),
            last: None,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// True while a reader touched the marker next to the feed. A reader that
    /// stops leaves the marker alone, so it ages out after `READER_MAX_AGE`.
    /// Pure file check, no clock of its own.
    pub fn reading(&self) -> bool {
        std::fs::metadata(&self.reader)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age <= READER_MAX_AGE)
    }

    /// The whole file as text. Pure, so it can be tested without a disk.
    pub fn text(sample: &Sample) -> String {
        let mut out = String::with_capacity(2048);
        let _ = writeln!(out, "J04SOURCE {VERSION}");
        let _ = writeln!(out, "session {:032x}", sample.session);
        let _ = writeln!(out, "at {}", unix_ms());
        let _ = writeln!(
            out,
            "system {} graphics {} eco {}",
            sample.system.count,
            sample.graphics.count,
            u8::from(sample.eco)
        );
        for row in sample.readings() {
            out.push_str(row.id);
            out.push(' ');
            value(&mut out, row.value);
            let _ = writeln!(
                out,
                " {} {:?} {} {}",
                row.unit,
                row.state,
                row.seq,
                row.utc_ms.unwrap_or(0)
            );
        }
        out
    }

    /// Writes one snapshot, at most once per second. `Ok(false)` means the call
    /// was throttled, not that the file is fresh.
    pub fn tick(&mut self, sample: &Sample) -> io::Result<bool> {
        let now = Instant::now();
        if self
            .last
            .is_some_and(|last| now.duration_since(last) < PERIOD)
        {
            return Ok(false);
        }
        let text = Self::text(sample);
        if text.len() > LIMIT {
            return Err(io::Error::other("feed file would exceed 16384 bytes"));
        }
        publish_atomic(&self.temp, &self.path, text.as_bytes())?;
        self.last = Some(now);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Stamp;
    use crate::engine::State;

    fn sample() -> Sample {
        let t = Instant::now();
        let stamp = Stamp {
            start: t,
            end: t,
            published: t,
            utc_ms: 1_800_000_000_123,
        };
        let mut s = Sample {
            session: 0x112233445566778899aabbccddeeff,
            state: State::Available,
            ..Default::default()
        };
        s.system.stamp = Some(stamp);
        s.system.count = 7;
        s.graphics.stamp = Some(stamp);
        s.graphics.count = 4;
        s.gpu_time = Some(t);
        s.host.cpu_usage = Some(12.5);
        s.host.ram_used_bytes = 4_294_967_296;
        s.host.ram_total_bytes = 17_179_869_184;
        s.gpu.usage = Some(64);
        s.gpu.temperature = Some(55);
        s.gpu.power_w = Some(123.25);
        s.gpu.core_clock = Some(1770);
        s.gpu.vram = Some((2_147_483_648, 10_737_418_240));
        s
    }

    #[test]
    fn text_has_one_row_per_reading() {
        let text = Source::text(&sample());
        assert!(text.is_ascii());
        assert!(text.starts_with("J04SOURCE 1\n"));
        // The session is printed padded to 32 hex digits.
        assert!(text.contains("\nsession 00112233445566778899aabbccddeeff\n"));
        assert!(text.contains("\nsystem 7 graphics 4 eco 0\n"));
        // The row carries the sample counter of its worker: system 7, graphics 4.
        assert!(text.contains("\ncpu.load 12.5 % Available 7 1800000000123\n"));
        assert!(text.contains("\ngpu.temp 55 C Available 4 1800000000123\n"));
        assert!(text.contains("\nself.time - s "));
        assert_eq!(text.lines().count(), 4 + sample().readings().len());
        assert_eq!(
            text.lines().nth(4).unwrap().split(' ').next(),
            Some("cpu.load")
        );
    }

    #[test]
    fn missing_values_are_dashes_not_zero() {
        let mut s = sample();
        s.gpu.temperature = None;
        let text = Source::text(&s);
        assert!(text.contains("\ngpu.temp - C TemporarilyUnavailable "));
        assert!(!text.contains("gpu.temp 0 "));
    }

    #[test]
    fn values_round_trip_through_text() {
        for v in [
            0.,
            -0.5,
            12.5,
            123.25,
            34_359_738_368.,
            1e-7,
            f64::MIN_POSITIVE,
        ] {
            let mut text = String::new();
            value(&mut text, Some(v));
            assert_eq!(text.parse::<f64>().unwrap(), v);
        }
    }

    #[test]
    fn tick_writes_atomically_and_throttles() {
        let dir = std::env::temp_dir().join(format!("j04-source-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut source = Source::new(&dir).unwrap();
        assert!(source.tick(&sample()).unwrap());
        let first = std::fs::read_to_string(source.path()).unwrap();
        assert!(first.starts_with("J04SOURCE 1\n"));
        assert!(!source.tick(&sample()).unwrap());
        assert_eq!(std::fs::read_to_string(source.path()).unwrap(), first);
        assert!(!dir.join(TEMP).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reading_needs_a_fresh_marker() {
        let dir = std::env::temp_dir().join(format!("j04-reader-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let source = Source::new(&dir).unwrap();
        assert!(!source.reading());
        std::fs::write(dir.join(READER), b"1").unwrap();
        assert!(source.reading());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
