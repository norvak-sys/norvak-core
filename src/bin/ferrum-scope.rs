use ferrum_core::{
    engine::{Engine, SamplingProfile},
    scope::{
        frame::{invalid, Stats},
        pulse,
        session::{Process, Recorder, Session},
    },
};
use std::{
    fs::File,
    io::{self, BufReader},
    path::Path,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME},
    System::Threading::*,
};
fn identify(pid: u32) -> io::Result<Process> {
    // SAFETY: limited query only. Close our single handle after copying FILETIME.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        let [mut c, mut x, mut k, mut u] = [FILETIME::default(); 4];
        let ok = GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u);
        CloseHandle(h);
        if ok == 0 {
            return Err(invalid());
        }
        Ok(Process {
            pid,
            birth: ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64,
        })
    }
}
fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("record") if (3..=4).contains(&args.len()) => {
            let secs = args[1]
                .parse::<u64>()
                .ok()
                .filter(|v| (2..=7200).contains(v))
                .ok_or_else(invalid)?;
            let id = args
                .get(3)
                .map(|p| identify(p.parse().map_err(|_| invalid())?))
                .transpose()?;
            let mut rec = Recorder::new(if id.is_some() {
                "WGL lab".into()
            } else {
                String::new()
            })?;
            rec.session.process = id.unwrap_or_default();
            let mut engine = Engine::with_details(true)?;
            engine.set_sampling_profile(SamplingProfile::Gaming);
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(secs) {
                if engine.stopped() {
                    return Err(io::Error::other("Engine stopped"));
                }
                if !rec.observe(&engine.snapshot()) {
                    break;
                }
                thread::sleep(Duration::from_millis(500));
            }
            rec.session.save(Path::new(&args[2]))?;
        }
        Some("pulse") if args.len() == 4 || args.len() == 6 => {
            let mut s = if args.len() == 6 {
                Session::load(Path::new(&args[4]))?
            } else {
                Session::default()
            };
            let t = pulse::join(BufReader::new(File::open(&args[1])?), &mut s)?;
            let a = t + args[2].parse::<u32>().map_err(|_| invalid())? as f64;
            let b = a + args[3].parse::<u32>().map_err(|_| invalid())? as f64;
            if s.duration < b || s.frames.last().is_none_or(|f| f.end < b) || a < 0. {
                return Err(invalid());
            }
            let v = Stats::calculate(
                &s.frames[s.frames.partition_point(|f| f.end <= a)
                    ..s.frames.partition_point(|f| f.end <= b)],
            )
            .ok_or_else(invalid)?;
            if args.len() == 6 {
                s.save(Path::new(&args[5]))?;
            }
            let e = s.energy();
            println!(
                "{},{},{},{},{},{},{},{},{},{}",
                v.fps,
                v.low1.ok_or_else(invalid)?,
                v.p99,
                v.count,
                v.spikes,
                s.gaps,
                e.seconds,
                e.joules,
                e.estimated_s,
                e.breaks
            );
        }
        _ => {
            return Err(io::Error::other(
                "record SECONDS NEW.fcs [PID] | pulse FILE WARM SECONDS [RECORD.fcs NEW.fcs]",
            ))
        }
    }
    Ok(())
}
