use super::*;
use std::sync::mpsc;
#[test]
fn history_evicts_oldest_and_keeps_gaps() {
    let mut s = Sample::default();
    for i in 0..=CAPACITY {
        s.host.cpu_usage = (i != 1).then_some(i as f32);
        s.record(Instant::now());
    }
    assert_eq!(s.history.len(), CAPACITY);
    assert_eq!(s.history[0].1, None);
}
#[test]
fn scheduler_skips_missed_ticks() {
    let t = Instant::now();
    assert_eq!(next(t, t + SECOND * 5, SECOND), t + SECOND * 6);
    assert_eq!(next(t, t + SECOND / 2, SECOND), t + SECOND);
    assert_eq!(intervals(true), (SECOND * 5, SECOND * 5));
    assert!(intervals(false).0 >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
}
#[test]
fn zero_invalid_and_partial_failure() {
    let mut s = GpuSnapshot {
        usage: Some(0),
        memory_activity: Some(101),
        vram: Some((3, 2)),
        power_w: Some(f64::NAN),
        fan_speed: Some(0),
        ..Default::default()
    };
    s.issues[2] = Some(Fault::Unsupported);
    s.issues[3] = Some(Fault::Read);
    let v = s.validate().unwrap();
    assert_eq!(v.usage, Some(0));
    assert_eq!(v.fan_speed, Some(0));
    assert_eq!(v.vram, None);
    assert_eq!(v.memory_activity, None);
    assert_eq!(v.power_w, None);
    assert_eq!(v.issues[2], Some(Fault::Unsupported));
    assert_eq!(v.issues[3], Some(Fault::Read));
}
struct Fake {
    events: mpsc::Receiver<Result<Vec<GpuSnapshot>, Fault>>,
    entered: mpsc::Sender<()>,
}
impl Provider for Fake {
    fn sample(&mut self) -> Result<(Arc<str>, GpuSnapshot), Fault> {
        let _ = self.entered.send(());
        let list = self.events.recv().unwrap_or(Err(Fault::Unsupported))?;
        Ok((
            "Test device 0".into(),
            list.first().copied().ok_or(Fault::NoDevice)?,
        ))
    }
}
type Fixture = (
    Fake,
    mpsc::Sender<Result<Vec<GpuSnapshot>, Fault>>,
    mpsc::Receiver<()>,
);
fn fake() -> Fixture {
    let (sender, events) = mpsc::channel();
    let (entered, wait) = mpsc::channel();
    (Fake { events, entered }, sender, wait)
}
#[test]
fn blocked_gpu_does_not_stop_host_or_shutdown() {
    let (provider, gate, entered) = fake();
    let app = Engine::start(None, provider).unwrap();
    entered.recv_timeout(SECOND * 3).unwrap();
    let initial = app.snapshot();
    let limit = Instant::now() + SECOND * 5;
    while app.snapshot().system.count < initial.system.count + 2 {
        assert!(Instant::now() < limit);
        thread::sleep(SECOND / 20);
    }
    let later = app.snapshot();
    assert!(later.host.cpu_usage.is_some() && later.host.ram_total_bytes > 0);
    assert_eq!(later.graphics.count, 0);
    let start = Instant::now();
    drop(app);
    assert!(start.elapsed() < SECOND);
    drop(gate);
}
#[test]
fn retry_wait_is_distinct_from_a_delayed_call() {
    let mut s = Sample {
        state: State::TemporarilyUnavailable,
        ..Default::default()
    };
    assert_eq!(s.gpu_state(), State::TemporarilyUnavailable);
    s.retry_started = Some(Instant::now() - SECOND * 4);
    assert_eq!(s.gpu_state(), State::Stale);
    assert!(s.readings()[8].value.is_none());
}
#[test]
fn stale_deadlines() {
    let mut s = Sample {
        state: State::Available,
        gpu_time: Some(Instant::now() - SECOND * 4),
        ..Default::default()
    };
    assert_eq!(s.gpu_state(), State::Stale);
    s.eco = true;
    assert_eq!(s.gpu_state(), State::Available);
}
#[test]
fn retry_budget_and_terminal_errors() {
    for error in [Fault::Init, Fault::Lost, Fault::NoDevice, Fault::Read] {
        assert_eq!(
            [1, 2, 3, 4].map(|i| failure(error, i).1),
            [Some(SECOND * 2), Some(SECOND * 4), Some(SECOND * 8), None]
        );
    }
    for error in [Fault::Unsupported, Fault::MissingLibrary] {
        let (provider, gate, _) = fake();
        gate.send(Err(error)).unwrap();
        let shared = Shared::default();
        run_gpu(&shared, provider);
        let s = shared.latest.lock().unwrap();
        assert_eq!(s.graphics.count, 1);
        assert_eq!(s.gpu.usage, None);
        assert!(matches!(s.state, State::Unsupported | State::Failed));
    }
}
#[test]
fn disconnect_then_reconnect_selects_device_zero() {
    let (provider, gate, entered) = fake();
    gate.send(Err(Fault::Lost)).unwrap();
    let app = Engine::start(None, provider).unwrap();
    entered.recv_timeout(SECOND * 3).unwrap();
    entered.recv_timeout(SECOND * 5).unwrap();
    assert_eq!(app.snapshot().state, State::TemporarilyUnavailable);
    gate.send(Ok(vec![
        GpuSnapshot {
            usage: Some(0),
            ..Default::default()
        },
        GpuSnapshot {
            usage: Some(90),
            ..Default::default()
        },
    ]))
    .unwrap();
    let limit = Instant::now() + SECOND * 3;
    while app.snapshot().state != State::Available {
        assert!(Instant::now() < limit);
        thread::sleep(SECOND / 50);
    }
    assert_eq!(app.snapshot().gpu.usage, Some(0));
    assert_eq!(app.snapshot().graphics.errors, 1);
}
#[test]
fn missing_and_unusable_devices() {
    for error in [Fault::NoDevice, Fault::Init] {
        let (mut provider, gate, _) = fake();
        gate.send(if error == Fault::NoDevice {
            Ok(vec![])
        } else {
            Err(error)
        })
        .unwrap();
        assert_eq!(provider.sample().unwrap_err(), error);
    }
    let unsupported = GpuSnapshot {
        issues: [Some(Fault::Unsupported); 9],
        ..Default::default()
    };
    assert_eq!(unsupported.validate().unwrap_err(), Fault::Unsupported);
}

#[test]
fn restoration_wakes_parked_workers() {
    let (provider, gate, entered) = fake();
    gate.send(Ok(vec![GpuSnapshot::default()])).unwrap();
    let app = Engine::start(None, provider).unwrap();
    entered.recv_timeout(SECOND * 3).unwrap();
    let deadline = Instant::now() + SECOND * 3;
    while app.snapshot().graphics.count == 0 || app.snapshot().system.count == 0 {
        assert!(Instant::now() < deadline);
        thread::sleep(SECOND / 50);
    }
    let mut app = app;
    app.set_sampling_profile(SamplingProfile::Eco);
    assert!(entered.recv_timeout(SECOND + SECOND / 4).is_err());
    let before = app.snapshot().system.count;
    app.set_sampling_profile(SamplingProfile::Active);
    entered.recv_timeout(SECOND).unwrap();
    let deadline = Instant::now() + SECOND * 2;
    while app.snapshot().system.count <= before {
        assert!(Instant::now() < deadline);
        thread::sleep(SECOND / 50);
    }
    drop(app);
    drop(gate);
}

#[test]
fn manual_restart_only_after_exit() {
    let (provider, gate, _) = fake();
    gate.send(Err(Fault::MissingLibrary)).unwrap();
    let mut app = Engine::start(None, provider).unwrap();
    for _ in 0..3 {
        let deadline = Instant::now() + SECOND * 3;
        while !app.gpu_finished() {
            assert!(Instant::now() < deadline);
            thread::sleep(SECOND / 100);
        }
        assert_eq!(app.snapshot().state, State::Failed);
        let (next, tx, entered) = fake();
        app.replace_provider(next).unwrap();
        entered.recv_timeout(SECOND).unwrap();
        assert_eq!(
            app.reconnect().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        tx.send(Err(Fault::MissingLibrary)).unwrap();
    }
}
#[test]
fn history_breaks_after_long_gap() {
    let mut s = Sample::default();
    let t = Instant::now();
    s.host.cpu_usage = Some(0.);
    s.record(t);
    s.record(t + SECOND * 6);
    assert_eq!(s.history[1].1, None);
    assert_eq!(s.history[2].1, Some(0.));
}

#[test]
fn snapshots_never_change_schedule_or_session() {
    let (p, gate, _) = fake();
    let mut app = Engine::start(None, p).unwrap();
    let id = app.snapshot().session;
    app.set_sampling_profile(SamplingProfile::Eco);
    for _ in 0..1000 {
        assert_eq!(app.snapshot().session, id);
    }
    assert!(app.state.eco.load(Ordering::Acquire));
    drop(app);
    drop(gate);
    let (p, _gate, _) = fake();
    assert_ne!(Engine::start(None, p).unwrap().snapshot().session, id);
}
