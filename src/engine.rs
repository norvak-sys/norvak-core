use crate::{
    hardware::{
        gpu::{Fault, GpuSnapshot, Nvidia, Provider},
        HardwareMonitor, HardwareSnapshot,
    },
    process::{Meter, Resources},
};
type Notify = Box<dyn Fn() + Send>;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub const CAPACITY: usize = 120;
const SECOND: Duration = Duration::from_secs(1);
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    #[default]
    Initializing,
    Available,
    Stale,
    TemporarilyUnavailable,
    Unsupported,
    Failed,
}
#[derive(Clone, Default)]
pub struct Stats {
    pub stamp: Option<crate::data::Stamp>,
    pub count: u64,
    pub errors: u64,
    pub total: Duration,
    pub max: Duration,
    pub last: Option<Instant>,
    recent: VecDeque<Instant>,
}
impl Stats {
    fn record(&mut self, mut stamp: crate::data::Stamp, errors: u64) {
        let now = Instant::now();
        stamp.published = now;
        let elapsed = stamp.end - stamp.start;
        self.stamp = Some(stamp);
        self.count += 1;
        self.errors += errors;
        self.total += elapsed;
        self.max = self.max.max(elapsed);
        self.last = Some(now);
        if self.recent.len() >= 128 {
            self.recent.pop_front();
        }
        self.recent.push_back(now);
    }
    pub fn minute(&self) -> usize {
        self.recent
            .iter()
            .rev()
            .take_while(|t| t.elapsed() < SECOND * 60)
            .count()
    }
    pub fn mean_ms(&self) -> Option<f64> {
        (self.count > 0).then(|| self.total.as_secs_f64() * 1000. / self.count as f64)
    }
}
#[derive(Clone)]
pub struct Sample {
    pub session: u128,
    pub gaming: bool,
    pub energy_epoch: u64,
    pub generation: u64,
    pub gpu_error: Option<Fault>,
    pub gpu_started: Instant,
    pub retry_started: Option<Instant>,
    pub host: HardwareSnapshot,
    pub extended: bool,
    pub details: Option<Arc<crate::hardware::host::HostDetails>>,
    pub ram_history: VecDeque<(Instant, Option<f32>)>,
    pub gpu: GpuSnapshot,
    pub adapters: Option<Arc<crate::hardware::gpu::Inventory>>,
    pub diagnostic: Stats,
    pub storage: Option<Arc<crate::hardware::storage::Storage>>,
    pub disk_stats: Stats,
    pub device: Option<Result<Arc<str>, Arc<str>>>,
    pub history: VecDeque<(Instant, Option<f32>)>,
    pub system: Stats,
    pub graphics: Stats,
    pub resources: Resources,

    pub eco: bool,
    pub repaints: u64,
    pub state: State,
    pub gpu_time: Option<Instant>,
    pub started: Instant,
}
impl Default for Sample {
    fn default() -> Self {
        Self {
            session: 0,
            gaming: false,
            energy_epoch: 0,
            generation: 0,
            gpu_error: None,
            gpu_started: Instant::now(),
            retry_started: None,
            host: Default::default(),
            extended: false,
            details: None,
            ram_history: VecDeque::new(),
            gpu: Default::default(),
            adapters: None,
            diagnostic: Default::default(),
            storage: None,
            disk_stats: Default::default(),
            device: None,
            history: VecDeque::with_capacity(CAPACITY),
            system: Default::default(),
            graphics: Default::default(),
            resources: Default::default(),

            eco: false,
            repaints: 0,
            state: State::Initializing,
            gpu_time: None,
            started: Instant::now(),
        }
    }
}
impl Sample {
    fn record(&mut self, now: Instant) {
        if self
            .history
            .back()
            .is_some_and(|(t, _)| now.duration_since(*t) > SECOND * if self.eco { 12 } else { 2 })
        {
            if self.history.len() >= CAPACITY {
                self.history.pop_front();
            }
            self.history.push_back((now, None));
        }
        if self.history.len() >= CAPACITY {
            self.history.pop_front();
        }
        self.history.push_back((now, self.host.cpu_usage));
    }
    pub fn gpu_state(&self) -> State {
        let limit = SECOND * if self.eco { 12 } else { 3 };
        if self.retry_started.is_some_and(|t| t.elapsed() > limit) {
            return State::Stale;
        }
        if matches!(self.state, State::Available | State::Initializing)
            && self.gpu_time.unwrap_or(self.gpu_started).elapsed()
                > SECOND * if self.eco { 12 } else { 3 }
        {
            State::Stale
        } else {
            self.state
        }
    }
    pub fn host_stale(&self) -> bool {
        self.system
            .stamp
            .map(|t| t.start)
            .or(self.system.last)
            .unwrap_or(self.started)
            .elapsed()
            > SECOND * if self.eco { 12 } else { 2 }
    }
}
#[derive(Default)]
struct Shared {
    extended: bool,
    _lease: Option<std::os::windows::io::OwnedHandle>,
    latest: Mutex<Arc<Sample>>,
    eco: AtomicBool,
    gaming: AtomicBool,
    stop: AtomicBool,
    /// Set by an optional side output while someone reads its file. The event
    /// loop turns it into `Active`; without a reader it stays false.
    demand: AtomicBool,
}
impl Shared {
    fn publish(&self, f: impl FnOnce(&mut Sample)) {
        let mut snapshot = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        f(Arc::make_mut(&mut snapshot));
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SamplingProfile {
    Gaming,
    Active,
    Eco,
}

pub struct Engine {
    state: Arc<Shared>,
    host: JoinHandle<()>,
    gpu: JoinHandle<()>,
    disk: Option<JoinHandle<()>>,
}
fn intervals(eco: bool) -> (Duration, Duration) {
    if eco {
        (SECOND * 5, SECOND * 5)
    } else {
        (
            Duration::from_millis(500).max(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL),
            SECOND,
        )
    }
}
// Anchor normal periods to the previous deadline. Drop missed periods instead of catching up.
fn next(deadline: Instant, now: Instant, period: Duration) -> Instant {
    let due = deadline + period;
    if due <= now {
        now + period
    } else {
        due
    }
}
fn schedule(shared: &Shared, gpu: bool, mut poll: impl FnMut(bool) -> Option<Duration>) {
    let mut due = Instant::now();
    let mut previous = shared.eco.load(Ordering::Acquire);
    let mut retry = false;
    while !shared.stop.load(Ordering::Acquire) {
        let eco = shared.eco.load(Ordering::Acquire);
        let (host_period, gpu_period) = intervals(eco);
        let period = if gpu { gpu_period } else { host_period };
        let now = Instant::now();
        if previous != eco && !retry {
            due = if eco {
                now + period
            } else if gpu {
                now
            } else {
                now + sysinfo::MINIMUM_CPU_UPDATE_INTERVAL
            };
        }
        previous = eco;
        if due > now {
            thread::park_timeout(due - now);
            continue;
        }
        let Some(delay) = poll(eco) else { return };
        retry = !delay.is_zero();
        due = if retry {
            Instant::now() + delay.max(period)
        } else {
            next(due, Instant::now(), period)
        };
    }
}
fn run_system(shared: &Shared, ctx: Option<Notify>) {
    let mut hardware = HardwareMonitor::new();
    let mut meter = Meter::default();
    let layout = shared.extended.then(|| hardware.layout());
    let mut first = true;
    schedule(shared, false, |eco| {
        let mut stamp = crate::data::Stamp::begin();
        if !first {
            hardware.update();
        }
        let mut h = hardware.snapshot();
        h.cpu_usage = h.cpu_usage.filter(|x| (0.0..=100.0).contains(x));
        let errors = u64::from(!first && h.cpu_usage.is_none())
            + u64::from(h.ram_total_bytes == 0 || h.ram_used_bytes > h.ram_total_bytes);
        first = false;
        let process = meter.read();
        let details = layout
            .as_ref()
            .map(|l| Arc::new(hardware.details(l.clone())));
        stamp.end = Instant::now();
        shared.publish(|s| {
            s.host = h;
            if details.is_some() {
                s.details = details;
                let value = (h.ram_total_bytes > 0 && h.ram_used_bytes <= h.ram_total_bytes)
                    .then(|| 100. * h.ram_used_bytes as f32 / h.ram_total_bytes as f32);
                if s.host_stale() {
                    s.ram_history.push_back((stamp.start, None));
                }
                s.ram_history.push_back((stamp.end, value));
                while s.ram_history.len() > CAPACITY {
                    s.ram_history.pop_front();
                }
            }
            s.resources = process;
            s.eco = eco;
            s.gaming = shared.gaming.load(Ordering::Acquire);
            s.system.record(stamp, errors);
            s.record(Instant::now());
            if !eco && ctx.is_some() {
                s.repaints += 1;
            }
        });
        if !eco {
            if let Some(ctx) = &ctx {
                ctx();
            }
        }
        Some(Duration::ZERO)
    });
}
fn failure(fault: Fault, attempt: u32) -> (State, Option<Duration>) {
    match fault {
        Fault::Unsupported => (State::Unsupported, None),
        Fault::MissingLibrary => (State::Failed, None),
        _ if attempt >= 4 => (State::Failed, None),
        _ => (State::TemporarilyUnavailable, Some(SECOND * (1 << attempt))),
    }
}
fn run_gpu(shared: &Shared, mut provider: impl Provider) {
    let mut attempts = 0;
    let mut due = Instant::now();
    schedule(shared, true, |eco| {
        let mut stamp = crate::data::Stamp::begin();
        if attempts > 0 {
            shared.publish(|s| s.retry_started = Some(stamp.start));
        }
        let mut result = provider
            .sample()
            .and_then(|(name, data)| Ok((name, data.validate()?)));
        if shared.gaming.load(Ordering::Acquire) {
            if let Ok((_, g)) = &mut result {
                g.energy_mj = provider.energy();
            }
        }
        let mut delay = Some(Duration::ZERO);
        stamp.end = Instant::now();
        shared.publish(|s| match result.clone() {
            Ok((name, snapshot)) => {
                attempts = 0;
                s.retry_started = None;
                s.state = State::Available;
                s.device = Some(Ok(name));
                s.gpu = snapshot;
                s.graphics.record(
                    stamp,
                    snapshot
                        .issues
                        .iter()
                        .flatten()
                        .filter(|e| **e != Fault::Unsupported)
                        .count() as u64,
                );
                s.gpu_error = None;
                s.gpu_time = Some(stamp.start);
            }
            Err(fault) => {
                attempts += 1;
                s.energy_epoch += 1;
                s.retry_started = None;
                (s.state, delay) = failure(fault, attempts);
                s.gpu = GpuSnapshot::default();
                s.device = Some(Err(format!("{fault:?}").into()));
                s.gpu_error = Some(fault);
                s.graphics.record(stamp, 1);
            }
        });
        if shared.extended && (stamp.end >= due || attempts > 0) {
            if let Ok((_, first)) = result {
                let mut timing = crate::data::Stamp::begin();
                let devices = provider.inventory(first);
                timing.end = Instant::now();
                shared.publish(|s| {
                    s.diagnostic.record(
                        timing,
                        u64::from(devices.as_ref().is_none_or(|d| d.rows.is_empty())),
                    );
                    s.adapters = devices;
                });
                due = Instant::now() + SECOND * if eco { 15 } else { 3 };
            } else {
                shared.publish(|s| s.adapters = None);
                due = Instant::now();
            }
        }
        delay
    });
}
impl Engine {
    pub fn spawn(ctx: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        Self::launch(
            true,
            Some(Box::new(ctx)),
            Nvidia::default(),
            Some(crate::lease::acquire()?),
        )
    }
    pub fn headless() -> std::io::Result<Self> {
        Self::with_details(false)
    }
    pub fn with_details(extended: bool) -> std::io::Result<Self> {
        Self::launch(
            extended,
            None,
            Nvidia::default(),
            Some(crate::lease::acquire()?),
        )
    }
    #[cfg(test)]
    fn start(ctx: Option<Notify>, provider: impl Provider) -> std::io::Result<Self> {
        Self::launch(false, ctx, provider, None)
    }
    /// Test-only entry that uses an isolated lease instead of the session mutex.
    #[cfg(test)]
    pub(crate) fn spawn_with_lease(
        ctx: impl Fn() + Send + 'static,
        lease: std::os::windows::io::OwnedHandle,
    ) -> std::io::Result<Self> {
        Self::launch(true, Some(Box::new(ctx)), Nvidia::default(), Some(lease))
    }
    fn launch(
        extended: bool,
        ctx: Option<Notify>,
        provider: impl Provider,
        lease: Option<std::os::windows::io::OwnedHandle>,
    ) -> std::io::Result<Self> {
        let state = Arc::new(Shared {
            latest: Mutex::new(Arc::new(Sample {
                extended,
                session: crate::data::identity()?,
                ..Default::default()
            })),
            extended,
            _lease: lease,
            ..Default::default()
        });
        let shared = state.clone();
        let host = thread::Builder::new()
            .name("ferrum-system".into())
            .spawn(move || run_system(&shared, ctx))?;
        let shared = state.clone();
        let gpu = thread::Builder::new()
            .name("ferrum-gpu".into())
            .spawn(move || run_gpu(&shared, provider))
            .inspect_err(|_| {
                state.stop.store(true, Ordering::Release);
                host.thread().unpark();
            })?;
        let disk = if extended {
            let shared = state.clone();
            Some(
                thread::Builder::new()
                    .name("ferrum-storage".into())
                    .spawn(move || {
                        let mut monitor = crate::hardware::storage::Monitor::open();
                        while !shared.stop.load(Ordering::Acquire) {
                            let mut t = crate::data::Stamp::begin();
                            let data = monitor.sample();
                            let errors = u64::from(!data.initializing && data.disks.is_empty())
                                + data.volumes.iter().filter(|v| v.1.is_none()).count() as u64;
                            t.end = Instant::now();
                            shared.publish(|s| {
                                s.disk_stats.record(t, errors);
                                s.storage = Some(Arc::new(data));
                            });
                            if !shared.stop.load(Ordering::Acquire) {
                                thread::park_timeout(
                                    SECOND
                                        * if shared.eco.load(Ordering::Acquire) {
                                            15
                                        } else {
                                            3
                                        },
                                )
                            }
                        }
                    })
                    .inspect_err(|_| {
                        state.stop.store(true, Ordering::Release);
                        host.thread().unpark();
                        gpu.thread().unpark();
                    })?,
            )
        } else {
            None
        };
        Ok(Self {
            state,
            host,
            gpu,
            disk,
        })
    }
    /// Only the owner can change cadence. Readers require no mutable access.
    pub fn set_sampling_profile(&mut self, profile: SamplingProfile) {
        self.state
            .gaming
            .store(profile == SamplingProfile::Gaming, Ordering::Release);
        let eco = profile == SamplingProfile::Eco;
        if self.state.eco.swap(eco, Ordering::AcqRel) != eco {
            self.host.thread().unpark();
            self.gpu.thread().unpark();
            if let Some(h) = &self.disk {
                h.thread().unpark();
            }
        }
    }
    pub fn snapshot(&self) -> Arc<Sample> {
        self.state
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn gpu_finished(&self) -> bool {
        self.gpu.is_finished()
    }
    pub fn reconnect(&mut self) -> std::io::Result<()> {
        self.replace_provider(Nvidia::default())
    }
    fn replace_provider(&mut self, provider: impl Provider) -> std::io::Result<()> {
        if !self.gpu.is_finished() || self.state.stop.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "GPU worker still running",
            ));
        }
        let shared = self.state.clone();
        shared.publish(|s| {
            s.state = State::Initializing;
            s.gpu_time = None;
            s.gpu = GpuSnapshot::default();
            s.device = None;
            s.graphics.stamp = None;
            s.gpu_error = None;
            s.gpu_started = Instant::now();
            s.generation += 1;
            s.energy_epoch += 1;
            s.adapters = None;
            s.retry_started = None;
        });
        self.gpu = thread::Builder::new()
            .name("ferrum-gpu".into())
            .spawn(move || run_gpu(&shared, provider))
            .inspect_err(|_| {
                self.state.publish(|s| {
                    s.state = State::Failed;
                    s.gpu_error = Some(Fault::Init);
                })
            })?;
        Ok(())
    }
    pub fn stopped(&self) -> bool {
        self.host.is_finished()
    }
    /// True while an optional side output reports a reader. The event loop asks
    /// this each frame and keeps `Active` only for as long as it is true.
    pub fn demand(&self) -> bool {
        self.state.demand.load(Ordering::Acquire)
    }
    /// Read-only handle for an optional side output. It owns no worker.
    pub fn reader(&self) -> Reader {
        Reader {
            state: self.state.clone(),
        }
    }
}
/// Read-only handle to the newest published snapshot. One short mutex lock per
/// call and no sensor access, so a side output can run outside the event loop
/// without touching the measurement path.
#[derive(Clone)]
pub struct Reader {
    state: Arc<Shared>,
}
impl Reader {
    pub fn snapshot(&self) -> Arc<Sample> {
        self.state
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn stopped(&self) -> bool {
        self.state.stop.load(Ordering::Acquire)
    }
    /// Reports whether a reader is present. It changes no cadence itself: the
    /// owner still decides, so a reader can never leave the profile switched.
    pub fn set_demand(&self, on: bool) {
        self.state.demand.store(on, Ordering::Release);
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Release);
        self.host.thread().unpark();
        self.gpu.thread().unpark();
        if let Some(h) = &self.disk {
            h.thread().unpark();
        }
        // No native cancellation. A hung driver must not hold up the event loop.
    }
}
#[cfg(test)]
mod tests;
