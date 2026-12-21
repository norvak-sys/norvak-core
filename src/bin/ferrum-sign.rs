//! Manual J04-C2 lab tool. No autostart, no service, no sensor access.
//!
//! `ferrum-sign key DIR`
//!     create or open the lab key, write `DIR/j04-pubkey.b64`, print kid and
//!     fingerprint.
//! `ferrum-sign frames DIR [TTL] [SECONDS]`
//!     longest run: one signed frame per second, one session per start.
//!     TTL defaults to 5 s, 2 s stays available. SECONDS = 0 (default) runs
//!     until Ctrl+C. Stops cleanly with a summary line.
//! `ferrum-sign live DIR SOURCE [TTL] [SECONDS]`
//!     one signed frame per second from the opt-in Ferrum feed file SOURCE.
//!     No frame while the source is missing, broken or too old; no zeros.
//! `ferrum-sign frame DIR [TTL]`
//!     exactly one frame, then exit.
//! `ferrum-sign payload`
//!     print one synthetic telemetry payload without writing or signing.
//!
//! Frames carry the J03 projection of a synthetic snapshot: the same structure
//! the production path uses, with one timestamp per value.
#[path = "../../labs/j04/lab_source.rs"]
mod lab_source;
#[path = "../../labs/j04/projection.rs"]
mod projection;
#[path = "../../labs/j04/sourcefile.rs"]
mod sourcefile;

use ferrum_core::j04::{
    codec::b64,
    export::{publish_public, Exporter, Outcome, PUBLIC_KEY},
    key::{Key, LAB_KEY},
    signer::Signer,
};
use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT};

const DEFAULT_TTL: u32 = 5;
const TICK: Duration = Duration::from_secs(1);
const SLICE: Duration = Duration::from_millis(50);

static STOP: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn stop(code: u32) -> i32 {
    if matches!(code, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        STOP.store(true, Ordering::Release);
        1
    } else {
        0
    }
}

struct Lab {
    signer: Signer,
    exporter: Exporter,
    pubkey: PathBuf,
    projection: projection::Projection,
    session: u128,
    tick: u64,
}

/// One run against the opt-in feed file written by Ferrum Core.
struct Live {
    signer: Signer,
    exporter: Exporter,
    pubkey: PathBuf,
    projection: projection::Projection,
    session: u128,
}

fn open_live(dir: &Path, source: &Path, ttl: u32) -> io::Result<Live> {
    std::fs::create_dir_all(dir)?;
    let feed = sourcefile::read(source, lab_source::unix_ms())
        .map_err(|error| io::Error::other(format!("feed source: {error:?}")))?;
    let (key, _) = Key::open_or_create(LAB_KEY)?;
    let pubkey = ensure_pubkey(dir, &key)?;
    let signer = Signer::new(key, ttl)?;
    let exporter = Exporter::new(dir)?;
    let projection = projection::Projection::bind(feed.session)
        .map_err(|error| io::Error::other(format!("projection: {error:?}")))?;
    Ok(Live {
        signer,
        exporter,
        pubkey,
        projection,
        session: feed.session,
    })
}

fn banner_live(live: &Live, source: &Path) -> io::Result<()> {
    println!(
        "J04-LIVE kid={} fingerprint={} sid={} ttl={}s dir={} file={} pubkey={} source={}",
        live.signer.kid(),
        live.signer.key().fingerprint()?,
        live.signer.sid(),
        live.signer.ttl(),
        live.exporter.dir().display(),
        live.exporter.target().display(),
        live.pubkey.display(),
        source.display(),
    );
    Ok(())
}

/// One live frame per second, until Ctrl+C or SECONDS.
fn run_live(live: &mut Live, source: &Path, seconds: u64) -> io::Result<()> {
    banner_live(live, source)?;
    live.exporter.set_enabled(true);
    let start = Instant::now();
    let mut next = start;
    let mut frames = 0u64;
    while !STOP.load(Ordering::Acquire)
        && (seconds == 0 || start.elapsed() < Duration::from_secs(seconds))
    {
        if Instant::now() >= next {
            step_live(live, source, &mut frames);
            next = Instant::now() + TICK;
        }
        thread::sleep(SLICE);
    }
    summary(&live.signer, &live.exporter, frames, start.elapsed());
    Ok(())
}

/// Reads one feed snapshot and publishes at most one frame. Every stop reason is
/// printed and leaves the previous frame to expire on its own.
fn step_live(live: &mut Live, source: &Path, frames: &mut u64) {
    // Tell the feed that a reader is there. A failure only costs the fast profile.
    let _ = sourcefile::mark_reading(source);
    let now = lab_source::unix_ms();
    let feed = match sourcefile::read(source, now) {
        Ok(feed) => feed,
        Err(error) => {
            println!("J04-LIVE no frame: source {error:?}");
            return;
        }
    };
    if now.saturating_sub(feed.at) > sourcefile::MAX_AGE_MS {
        println!("J04-LIVE no frame: source age_ms={}", now - feed.at);
        return;
    }
    if feed.session != live.session {
        // New Ferrum session: new projection and a new signing session id.
        match projection::Projection::bind(feed.session) {
            Ok(projection) => live.projection = projection,
            Err(error) => {
                println!("J04-LIVE no frame: projection {error:?}");
                return;
            }
        }
        match Key::open_or_create(LAB_KEY).and_then(|(key, _)| Signer::new(key, live.signer.ttl()))
        {
            Ok(signer) => live.signer = signer,
            Err(error) => {
                println!("J04-LIVE no frame: signer {error}");
                return;
            }
        }
        live.session = feed.session;
        println!(
            "J04-LIVE source session={:032x} sid={}",
            feed.session,
            live.signer.sid()
        );
    }
    let payload = match live.projection.encode_from(
        feed.session,
        feed.system,
        feed.graphics,
        feed.eco,
        &feed.rows,
        now,
    ) {
        Ok(Some(payload)) => payload,
        Ok(None) => {
            println!("J04-LIVE no frame: no usable value in source");
            return;
        }
        Err(error) => {
            println!("J04-LIVE no frame: projection {error:?}");
            return;
        }
    };
    match live.exporter.publish(&mut live.signer, payload.as_bytes()) {
        Ok(Outcome::Written { bytes, attempts }) => {
            *frames += 1;
            println!(
                "J04-LIVE seq={} payload={} bytes={bytes} attempts={attempts} eco={} at={}",
                live.signer.seq(),
                payload.len(),
                u8::from(feed.eco),
                now / 1000
            );
        }
        Ok(other) => println!("J04-LIVE {other:?}"),
        Err(error) => println!("J04-LIVE error: {error}"),
    }
}

fn open(dir: &Path, ttl: u32) -> io::Result<Lab> {
    std::fs::create_dir_all(dir)?;
    let (key, _) = Key::open_or_create(LAB_KEY)?;
    let pubkey = ensure_pubkey(dir, &key)?;
    let signer = Signer::new(key, ttl)?;
    let exporter = Exporter::new(dir)?;
    let session = ferrum_core::data::identity()?;
    let projection = projection::Projection::new(&lab_source::sample(0, session))
        .map_err(|error| io::Error::other(format!("projection: {error:?}")))?;
    Ok(Lab {
        signer,
        exporter,
        pubkey,
        projection,
        session,
        tick: 0,
    })
}

/// Writes the public key once. A different existing key is a hard error: the
/// receiver must never compare against a silently replaced file.
fn ensure_pubkey(dir: &Path, key: &Key) -> io::Result<PathBuf> {
    let path = dir.join(PUBLIC_KEY);
    let expected = b64(&key.spki()?);
    if path.exists() {
        let found = std::fs::read_to_string(&path)?;
        if found.trim() != expected {
            return Err(io::Error::other(format!(
                "{} holds a different public key; move it away first",
                path.display()
            )));
        }
        return Ok(path);
    }
    Ok(publish_public(dir, key)?.path)
}

fn banner(lab: &Lab) -> io::Result<()> {
    println!(
        "J04-LAB kid={} fingerprint={} sid={} ttl={}s dir={} file={} pubkey={}",
        lab.signer.kid(),
        lab.signer.key().fingerprint()?,
        lab.signer.sid(),
        lab.signer.ttl(),
        lab.exporter.dir().display(),
        lab.exporter.target().display(),
        lab.pubkey.display(),
    );
    Ok(())
}

/// Next signed payload for one frame, taken from the synthetic snapshot.
fn payload(lab: &mut Lab) -> io::Result<Option<String>> {
    let sample = lab_source::sample(lab.tick, lab.session);
    lab.tick += 1;
    lab.projection
        .snapshot(&sample)
        .map_err(|error| io::Error::other(format!("projection: {error:?}")))
}

fn write(lab: &mut Lab) -> io::Result<(Outcome, usize)> {
    let Some(text) = payload(lab)? else {
        return Err(io::Error::other("projection produced no values"));
    };
    let size = text.len();
    let outcome = lab
        .exporter
        .publish(&mut lab.signer, text.as_bytes())
        .map_err(|error| io::Error::other(error.to_string()))?;
    Ok((outcome, size))
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: ferrum-sign key DIR | frames DIR [TTL] [SECONDS] | live DIR SOURCE [TTL] [SECONDS] | frame DIR [TTL] | payload",
        )
    };
    // SAFETY: first drop an inherited "ignore Ctrl+C" entry, then add a handler
    // that only sets an atomic.
    unsafe {
        SetConsoleCtrlHandler(None, 0);
    }
    if unsafe { SetConsoleCtrlHandler(Some(stop), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    match args.first().map(String::as_str) {
        Some("key") if args.len() == 2 => {
            let dir = Path::new(&args[1]);
            std::fs::create_dir_all(dir)?;
            let (key, created) = Key::open_or_create(LAB_KEY)?;
            let public = publish_public(dir, &key)?;
            println!(
                "J04-LAB kid={} fingerprint={} created={created} pubkey={} key={LAB_KEY}",
                public.kid,
                public.fingerprint,
                public.path.display()
            );
            println!("export_policy={}", key.policy()?);
            match key.export_private() {
                Ok(_) => println!("private_export=UNEXPECTED-SUCCESS"),
                Err(code) => println!("private_export=refused 0x{code:08X}"),
            }
            Ok(())
        }
        Some("payload") if args.len() == 1 => {
            let session = ferrum_core::data::identity()?;
            let sample = lab_source::sample(0, session);
            let mut projection = projection::Projection::new(&sample)
                .map_err(|error| io::Error::other(format!("projection: {error:?}")))?;
            let text = projection
                .snapshot(&sample)
                .map_err(|error| io::Error::other(format!("projection: {error:?}")))?
                .ok_or_else(|| io::Error::other("projection produced no values"))?;
            println!(
                "J04-LAB payload_bytes={} session={session:032x}",
                text.len()
            );
            println!("{text}");
            Ok(())
        }
        Some("frames") if (2..=4).contains(&args.len()) => {
            let dir = Path::new(&args[1]);
            let ttl = match args.get(2) {
                Some(value) => value.parse::<u32>().map_err(|_| usage())?,
                None => DEFAULT_TTL,
            };
            let seconds = match args.get(3) {
                Some(value) => value.parse::<u64>().map_err(|_| usage())?,
                None => 0,
            };
            let mut lab = open(dir, ttl)?;
            banner(&lab)?;
            lab.exporter.set_enabled(true);
            let start = Instant::now();
            let mut next = start;
            let mut frames = 0u64;
            while !STOP.load(Ordering::Acquire)
                && (seconds == 0 || start.elapsed() < Duration::from_secs(seconds))
            {
                if Instant::now() >= next {
                    match write(&mut lab) {
                        Ok((Outcome::Written { bytes, attempts }, payload)) => {
                            frames += 1;
                            println!(
                                "J04-LAB seq={} payload={payload} bytes={bytes} attempts={attempts} at={}",
                                lab.signer.seq(),
                                lab_source::unix_ms() / 1000
                            );
                        }
                        Ok((other, payload)) => {
                            println!("J04-LAB payload={payload} {other:?}")
                        }
                        Err(error) => println!("J04-LAB error: {error}"),
                    }
                    next = Instant::now() + TICK;
                }
                thread::sleep(SLICE);
            }
            summary(&lab.signer, &lab.exporter, frames, start.elapsed());
            Ok(())
        }
        Some("live") if (3..=5).contains(&args.len()) => {
            let dir = Path::new(&args[1]);
            let source = PathBuf::from(&args[2]);
            let ttl = match args.get(3) {
                Some(value) => value.parse::<u32>().map_err(|_| usage())?,
                None => DEFAULT_TTL,
            };
            let seconds = match args.get(4) {
                Some(value) => value.parse::<u64>().map_err(|_| usage())?,
                None => 0,
            };
            let mut live = open_live(dir, &source, ttl)?;
            run_live(&mut live, &source, seconds)
        }
        Some("frame") if (2..=3).contains(&args.len()) => {
            let dir = Path::new(&args[1]);
            let ttl = match args.get(2) {
                Some(value) => value.parse::<u32>().map_err(|_| usage())?,
                None => DEFAULT_TTL,
            };
            let mut lab = open(dir, ttl)?;
            banner(&lab)?;
            lab.exporter.set_enabled(true);
            match write(&mut lab)? {
                (Outcome::Written { bytes, attempts }, payload) => {
                    println!(
                        "J04-LAB one-frame seq={} payload={payload} bytes={bytes} attempts={attempts}",
                        lab.signer.seq()
                    );
                }
                (other, _) => {
                    return Err(io::Error::other(format!("no frame written: {other:?}")));
                }
            }
            Ok(())
        }
        _ => Err(usage()),
    }
}

fn summary(signer: &Signer, exporter: &Exporter, frames: u64, elapsed: Duration) {
    let counters = exporter.counters();
    println!(
        "J04-LAB stopped frames={frames} seconds={:.1} seq={} signs={} writes={} moves={} dropped={}",
        elapsed.as_secs_f64(),
        signer.seq(),
        counters.signs,
        counters.writes,
        counters.moves,
        counters.dropped
    );
}
