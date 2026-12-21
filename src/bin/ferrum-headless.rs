//! Console program. Does not create a window or install a background service.
use ferrum_core::engine::Engine;
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_C_EVENT};
static STOP: AtomicBool = AtomicBool::new(false);
unsafe extern "system" fn stop(code: u32) -> i32 {
    if matches!(code, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        STOP.store(true, Ordering::Release);
        1
    } else {
        0
    }
}
fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let (mut seconds, mut extended, mut retry) = (None, false, false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--seconds" if seconds.is_none() => {
                seconds = Some(
                    args.next()
                        .and_then(|s| s.parse::<u32>().ok())
                        .filter(|&n| n > 0)
                        .ok_or_else(usage)?,
                )
            }
            "--extended" if !extended => extended = true,
            "--retry-once" if !retry => retry = true,
            _ => return Err(usage()),
        }
    }
    // SAFETY: static function with the Windows handler ABI. It only sets an atomic.
    if unsafe { SetConsoleCtrlHandler(Some(stop), 1) } == 0 && seconds.is_none() {
        return Err(io::Error::last_os_error());
    }
    let start = Instant::now();
    let mut engine = Engine::with_details(extended)?;
    println!("Ferrum Headless · local sensors only · Ctrl+C to stop");
    let mut last = None;
    let mut first = true;
    // Optional J04 feed: the same published readings, written once per second.
    let mut feed = match std::env::var_os("FERRUM_J04_SOURCE") {
        Some(dir) if !dir.is_empty() => {
            let source = ferrum_core::j04::source::Source::new(std::path::Path::new(&dir))?;
            println!("j04_feed={}", source.path().display());
            Some(source)
        }
        _ => None,
    };
    while !STOP.load(Ordering::Acquire)
        && seconds.is_none_or(|n| start.elapsed().as_secs() < u64::from(n))
    {
        if engine.stopped() {
            return Err(io::Error::other("System worker stopped"));
        }
        let s = engine.snapshot();
        if let Some(source) = &mut feed {
            source.tick(&s)?;
        }
        if first && s.host.cpu_usage.is_some() {
            println!("cpu_ready_ms={}", start.elapsed().as_millis());
            first = false;
        }
        let state = s.gpu_state();
        if last != Some(state) {
            println!("GPU {state:?}");
            last = Some(state);
        }
        drop(s);
        if retry && engine.gpu_finished() {
            retry = false;
            println!("Attempting one local GPU restart");
            engine.reconnect()?;
        }
        thread::sleep(Duration::from_millis(if first { 50 } else { 500 }));
    }
    let s = engine.snapshot();
    println!(
        "samples={} history={} gpu_passes={} errors={}",
        s.system.count,
        s.history.len(),
        s.graphics.count,
        s.graphics.errors
    );
    for (name, t) in [
        ("host", &s.system),
        ("nvml", &s.graphics),
        ("diagnostic", &s.diagnostic),
        ("storage", &s.disk_stats),
    ] {
        if let Some(avg) = t.mean_ms() {
            println!(
                "{name} passes={} errors={} mean_ms={avg:.5} max_ms={:.4}",
                t.count,
                t.errors,
                t.max.as_secs_f64() * 1000.
            );
        }
    }
    if let Some(h) = &s.details {
        println!(
            "physical={} logical={} load={} frequency={} commit={}",
            h.layout.cores,
            h.layout.slots.len(),
            h.load.iter().flatten().count(),
            h.mhz.iter().flatten().count(),
            h.commit.is_some()
        );
        for class in &h.layout.classes {
            println!(
                "class={class} logical={}",
                h.layout.slots.iter().filter(|v| v.class == *class).count()
            );
        }
    }
    if let Some(inv) = &s.adapters {
        for a in &inv.rows {
            println!("adapter={} fans={} rpm={} pstate={} link={} threshold={} encoder={} decoder={} reasons={}",a.slot,a.fans.len(),a.fans.iter().filter(|v|v.1.is_some()).count(),a.pstate.is_some(),a.link.is_some(),a.slowdown.is_some(),a.encoder.is_some(),a.decoder.is_some(),a.reasons.is_some());
        }
    }
    if let Some(d) = &s.storage {
        println!(
            "volumes={} disks={} rate_fields={}",
            d.volumes.iter().filter(|v| v.1.is_some()).count(),
            d.disks.len(),
            d.disks.values().flatten().flatten().count()
        );
    }
    Ok(())
}
fn usage() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "Usage: ferrum-headless [--seconds N] [--extended] [--retry-once]",
    )
}
