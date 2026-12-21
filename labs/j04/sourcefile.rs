//! Reader for the opt-in Ferrum feed file (`j04-source.txt`).
//!
//! Only `read` touches a file, and it never reads more than `LIMIT` bytes. A
//! missing or broken file yields an error and no rows. The caller must then stop
//! publishing instead of inventing zeros: the receiver shows "no data source"
//! when frames stop, and that is the truth.
//!
//! The age of each value is computed here, from the sensor timestamp and the
//! current clock, so a slow reader cannot make old values look fresh.
use super::projection::Row;
use std::path::Path;

/// Same bound as the feed writer and the envelope.
pub const LIMIT: usize = 16_384;
pub const HEADER: &str = "J04SOURCE 1";
/// A feed older than this is not used at all.
pub const MAX_AGE_MS: u64 = 5_000;
/// Marker written next to the feed so Ferrum knows a reader is present. The
/// same name is defined in `j04::source`; a test keeps both in step.
pub const HEARTBEAT: &str = "j04-reader.txt";

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Missing,
    TooLarge,
    Header,
    Session,
    Field,
    Clock,
}

/// id and unit pairs the J03 projection reads. Every other id is ignored.
const KNOWN: [(&str, &str); 9] = [
    ("cpu.load", "%"),
    ("gpu.load", "%"),
    ("gpu.temp", "C"),
    ("gpu.clock", "MHz"),
    ("gpu.power", "W"),
    ("ram.used", "B"),
    ("ram.total", "B"),
    ("vram.used", "B"),
    ("vram.total", "B"),
];

pub struct Feed {
    pub session: u128,
    pub at: u64,
    pub system: u64,
    pub graphics: u64,
    pub eco: bool,
    pub rows: Vec<Row<'static>>,
}

fn known(id: &str, unit: &str) -> Option<(&'static str, &'static str)> {
    KNOWN
        .into_iter()
        .find(|(known_id, known_unit)| *known_id == id && *known_unit == unit)
}

/// Reads and parses one feed file. `now` is Unix milliseconds.
pub fn read(path: &Path, now: u64) -> Result<Feed, Error> {
    let meta = std::fs::metadata(path).map_err(|_| Error::Missing)?;
    if meta.len() > LIMIT as u64 {
        return Err(Error::TooLarge);
    }
    let text = std::fs::read_to_string(path).map_err(|_| Error::Missing)?;
    parse(&text, now)
}

/// Touches the reader marker next to the feed file. The feed holds the fast
/// profile while the marker is fresh. An error is not fatal: signing can go on
/// without the faster profile.
pub fn mark_reading(path: &Path) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("feed file has no folder"))?;
    std::fs::write(dir.join(HEARTBEAT), b"1")
}

pub fn parse(text: &str, now: u64) -> Result<Feed, Error> {
    if text.len() > LIMIT {
        return Err(Error::TooLarge);
    }
    let mut lines = text.lines();
    if lines.next() != Some(HEADER) {
        return Err(Error::Header);
    }
    let session = lines
        .next()
        .and_then(|l| l.strip_prefix("session "))
        .ok_or(Error::Header)?;
    if session.len() != 32 {
        return Err(Error::Session);
    }
    let session = u128::from_str_radix(session, 16).map_err(|_| Error::Session)?;
    if session == 0 {
        return Err(Error::Session);
    }
    let at = lines
        .next()
        .and_then(|l| l.strip_prefix("at "))
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or(Error::Field)?;
    if at == 0 || at > now.saturating_add(2_000) {
        return Err(Error::Clock);
    }
    let mut counters = lines.next().ok_or(Error::Header)?.split(' ');
    let (
        Some("system"),
        Some(system),
        Some("graphics"),
        Some(graphics),
        Some("eco"),
        Some(eco),
        None,
    ) = (
        counters.next(),
        counters.next(),
        counters.next(),
        counters.next(),
        counters.next(),
        counters.next(),
        counters.next(),
    )
    else {
        return Err(Error::Header);
    };
    let system = system.parse::<u64>().map_err(|_| Error::Field)?;
    let graphics = graphics.parse::<u64>().map_err(|_| Error::Field)?;
    let eco = match eco {
        "0" => false,
        "1" => true,
        _ => return Err(Error::Field),
    };
    let mut rows = Vec::with_capacity(KNOWN.len());
    for line in lines {
        if line.len() > 128 {
            return Err(Error::Field);
        }
        let mut fields = line.split(' ');
        let (Some(id), Some(value), Some(unit), Some(state), Some(seq), Some(utc), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err(Error::Field);
        };
        let Some((id, unit)) = known(id, unit) else {
            continue;
        };
        let seq = seq.parse::<u64>().map_err(|_| Error::Field)?;
        let utc = utc.parse::<u64>().map_err(|_| Error::Field)?;
        if utc > now.saturating_add(2_000) {
            return Err(Error::Clock);
        }
        let value = match value {
            "-" => None,
            text => Some(text.parse::<f64>().map_err(|_| Error::Field)?),
        };
        // A row without a sample or a timestamp is not usable, but it is not a
        // broken file either: a fresh Ferrum start reports exactly that.
        if seq == 0 || utc == 0 {
            rows.push(Row {
                id,
                unit,
                value: None,
                available: false,
                seq,
                age_ms: None,
            });
            continue;
        }
        rows.push(Row {
            id,
            unit,
            value,
            available: state == "Available",
            seq,
            age_ms: Some(now.saturating_sub(utc)),
        });
    }
    if rows.is_empty() {
        return Err(Error::Field);
    }
    Ok(Feed {
        session,
        at,
        system,
        graphics,
        eco,
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "J04SOURCE 1\n\
session 00112233445566778899aabbccddeeff\n\
at 1800000001000\n\
system 7 graphics 4 eco 0\n\
cpu.load 12.5 % Available 7 1800000000900\n\
gpu.load 64 % Available 4 1800000000950\n\
gpu.temp 55 C Available 4 1800000000950\n\
gpu.clock 1770 MHz Available 4 1800000000950\n\
gpu.power 123.25 W Available 4 1800000000950\n\
ram.used 4294967296 B Available 7 1800000000900\n\
ram.total 17179869184 B Available 7 1800000000900\n\
vram.used 2147483648 B Available 4 1800000000950\n\
vram.total 10737418240 B Available 4 1800000000950\n\
self.time 12.5 s Available 7 1800000000900\n";

    #[test]
    fn reads_header_and_known_rows() {
        let feed = parse(SAMPLE, 1_800_000_001_100).unwrap();
        assert_eq!(feed.session, 0x112233445566778899aabbccddeeff);
        assert_eq!((feed.system, feed.graphics, feed.eco), (7, 4, false));
        assert_eq!(feed.rows.len(), 9);
        let cpu = feed.rows.iter().find(|r| r.id == "cpu.load").unwrap();
        assert_eq!(
            (cpu.value, cpu.unit, cpu.available),
            (Some(12.5), "%", true)
        );
        assert_eq!(cpu.age_ms, Some(200));
        assert_eq!(cpu.seq, 7);
        assert!(!feed.rows.iter().any(|r| r.id == "self.time"));
    }

    #[test]
    fn missing_values_stay_none() {
        let text = SAMPLE.replace("gpu.temp 55 C Available", "gpu.temp - C Initializing");
        let feed = parse(&text, 1_800_000_001_100).unwrap();
        let temp = feed.rows.iter().find(|r| r.id == "gpu.temp").unwrap();
        assert_eq!(temp.value, None);
        assert!(!temp.available);
    }

    #[test]
    fn broken_files_are_errors_not_zeros() {
        let now = 1_800_000_001_100;
        assert_eq!(parse("", now).err(), Some(Error::Header));
        assert_eq!(parse("J04SOURCE 2\n", now).err(), Some(Error::Header));
        assert_eq!(
            parse(&SAMPLE.replace("J04SOURCE 1", "J04SOURCE 1 "), now).err(),
            Some(Error::Header)
        );
        assert_eq!(
            parse(
                &SAMPLE.replace("00112233445566778899aabbccddeeff", "0"),
                now
            )
            .err(),
            Some(Error::Session)
        );
        assert_eq!(
            parse(&SAMPLE.replace("eco 0", "eco 2"), now).err(),
            Some(Error::Field)
        );
        assert_eq!(
            parse(&SAMPLE.replace("cpu.load 12.5", "cpu.load x"), now).err(),
            Some(Error::Field)
        );
        assert_eq!(
            parse(
                &SAMPLE.replace(
                    "cpu.load 12.5 % Available 7 1800000000900",
                    "cpu.load 12.5 % Available 7 1800000000900 extra"
                ),
                now
            )
            .err(),
            Some(Error::Field)
        );
        // A file from the future is a broken clock, not fresh data.
        assert_eq!(parse(SAMPLE, 1_799_999_990_000).err(), Some(Error::Clock));
    }

    #[test]
    fn unknown_ids_and_foreign_units_are_ignored() {
        let text = SAMPLE.replace("gpu.power 123.25 W", "gpu.power 123.25 MHz");
        let feed = parse(&text, 1_800_000_001_100).unwrap();
        assert!(!feed.rows.iter().any(|r| r.id == "gpu.power"));
        assert!(parse(&SAMPLE.replace("J04SOURCE 1\n", "J04SOURCE 1\nx y\n"), 1).is_err());
    }

    #[test]
    fn read_reports_missing_and_oversized_files() {
        let dir = std::env::temp_dir().join(format!("j04-feed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("j04-source.txt");
        assert_eq!(read(&path, 1).err(), Some(Error::Missing));
        std::fs::write(&path, SAMPLE).unwrap();
        assert!(read(&path, 1_800_000_001_100).is_ok());
        std::fs::write(&path, "x".repeat(LIMIT + 1)).unwrap();
        assert_eq!(read(&path, 1).err(), Some(Error::TooLarge));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
