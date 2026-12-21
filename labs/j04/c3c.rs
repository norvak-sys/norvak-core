//! C3C lab. One owner of the engine, one optional Game Scope worker.
use ferrum_core::{
    engine::{Engine, Sample, SamplingProfile as Profile},
    scope::session::{Recorder, Session},
};
use std::{
    io,
    sync::{
        mpsc::{self, RecvTimeoutError, SyncSender},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub const RENEW: Duration = Duration::from_secs(1);
const TTL: Duration = Duration::from_secs(6);
const PERIOD: Duration = Duration::from_millis(500);
const SLOTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Dashboard,
    Export,
    Headless,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    Active(Source),
    Recorder,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Token {
    slot: usize,
    generation: u64,
}
#[derive(Clone, Copy)]
struct Entry {
    owner: Owner,
    generation: u64,
    until: Instant,
}
#[derive(Default)]
struct Book {
    dashboard: Option<(Token, Instant)>,
    slots: [Option<Entry>; SLOTS],
    generation: u64,
    closed: bool,
    #[cfg(test)]
    waits: [usize; 2],
}
impl Book {
    fn expire(&mut self, now: Instant) {
        for slot in &mut self.slots {
            if slot.is_some_and(|e| e.until <= now) {
                *slot = None;
            }
        }
    }
    fn issue(&mut self, owner: Owner, prior: Option<Token>, now: Instant) -> Option<Token> {
        self.expire(now);
        if self.closed && !(owner == Owner::Recorder && prior.is_some()) {
            return None;
        }
        // Reserve the last slot for the sole recording owner.
        let slot = if let Some(token) = prior {
            let prev = self.slots[token.slot]?;
            if prev.generation != token.generation || prev.owner != owner {
                return None;
            }
            token.slot
        } else if owner == Owner::Recorder {
            if self.slots[SLOTS - 1].is_some() {
                return None;
            }
            SLOTS - 1
        } else {
            self.slots[..SLOTS - 1].iter().position(Option::is_none)?
        };
        let generation = self.generation.checked_add(1)?;
        let until = now.checked_add(TTL)?;
        self.generation = generation;
        self.slots[slot] = Some(Entry {
            owner,
            generation,
            until,
        });
        Some(Token { slot, generation })
    }
    fn release(&mut self, token: Token) {
        let slot = &mut self.slots[token.slot];
        if slot.is_some_and(|e| e.generation == token.generation) {
            *slot = None
        }
    }
    fn plan(&mut self, now: Instant) -> (Profile, Option<Instant>) {
        self.expire(now);
        let next = self.slots.iter().flatten().map(|e| e.until).min();
        let profile = if self.slots[SLOTS - 1].is_some() {
            Profile::Gaming
        } else if next.is_some() {
            Profile::Active
        } else {
            Profile::Eco
        };
        (profile, next)
    }
}
#[derive(Default)]
struct Shared {
    book: Mutex<Book>,
    wake: Condvar,
}
impl Shared {
    fn acquire(self: &Arc<Self>, owner: Owner) -> io::Result<Lease> {
        let mut book = self.book.lock().unwrap();
        let token = book
            .issue(owner, None, Instant::now())
            .ok_or_else(|| io::Error::other("demand unavailable"))?;
        self.wake.notify_one();
        Ok(Lease {
            shared: self.clone(),
            owner,
            token,
        })
    }
    fn run(&self, mut apply: impl FnMut(Profile)) {
        let mut applied = None;
        let mut book = self.book.lock().unwrap();
        loop {
            let now = Instant::now();
            if let Some((token, due)) = book.dashboard {
                if now >= due {
                    let owner = Owner::Active(Source::Dashboard);
                    book.dashboard = book
                        .issue(owner, Some(token), now)
                        .or_else(|| book.issue(owner, None, now))
                        .map(|t| (t, now + RENEW));
                }
            }
            let (profile, mut next) = book.plan(now);
            if let Some((_, due)) = book.dashboard {
                next = Some(next.map_or(due, |deadline| deadline.min(due)));
            }
            if book.closed && profile == Profile::Eco {
                drop(book);
                if applied != Some(Profile::Eco) {
                    apply(Profile::Eco)
                }
                return;
            }
            if applied != Some(profile) {
                drop(book);
                apply(profile);
                applied = Some(profile);
                book = self.book.lock().unwrap();
                continue;
            }
            #[cfg(test)]
            {
                book.waits[usize::from(next.is_some())] += 1;
            }
            book = match next {
                None => self.wake.wait(book).unwrap(),
                Some(at) => {
                    self.wake
                        .wait_timeout(book, at.saturating_duration_since(Instant::now()))
                        .unwrap()
                        .0
                }
            };
        }
    }
}
#[must_use = "retain the lease while demand exists; drop to release"]
pub struct Lease {
    shared: Arc<Shared>,
    owner: Owner,
    token: Token,
}
impl Lease {
    fn live(&self) -> bool {
        let book = self.shared.book.lock().unwrap();
        book.slots[self.token.slot].is_some_and(|entry| {
            entry.generation == self.token.generation && Instant::now() < entry.until
        })
    }
    pub fn renew(&mut self) -> bool {
        let mut book = self.shared.book.lock().unwrap();
        let Some(token) = book.issue(self.owner, Some(self.token), Instant::now()) else {
            return false;
        };
        self.token = token;
        self.shared.wake.notify_one();
        true
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.shared.book.lock().unwrap().release(self.token);
        self.shared.wake.notify_one();
    }
}

type Read = Arc<dyn Fn() -> Option<Arc<Sample>> + Send + Sync>;
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Stop,
    Limit,
    EngineStopped,
    SourceChanged,
    LeaseExpired,
    Fault,
}
pub struct Finished {
    pub session: Session,
    pub incident: Option<Session>,
    pub reason: End,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Delivery {
    Pending,
    Ready,
    Taken,
}
#[derive(Clone)]
pub struct Receipt(
    Arc<Mutex<(Delivery, Option<Finished>)>>,
    Arc<Mutex<Progress>>,
);
#[derive(Clone, Copy, Default)]
pub struct Progress {
    pub point: Option<ferrum_core::scope::energy::Point>,
    pub gaps: usize,
    pub marked: bool,
}
impl Receipt {
    pub fn progress(&self) -> Progress {
        *self.1.lock().unwrap()
    }
    pub fn status(&self) -> Delivery {
        self.0.lock().unwrap().0
    }
    pub fn take(&self) -> Option<Finished> {
        let mut state = self.0.lock().unwrap();
        let finished = state.1.take()?;
        state.0 = Delivery::Taken;
        Some(finished)
    }
}
struct Job {
    marker: Arc<Mutex<Option<SyncSender<()>>>>,
    thread: JoinHandle<()>,
    receipt: Receipt,
}

pub struct Controller {
    shared: Arc<Shared>,
    read: Read,
    worker: JoinHandle<()>,
    job: Option<Job>,
}
impl Controller {
    pub fn new(engine: Engine) -> io::Result<Self> {
        Self::from_shared(Arc::new(Mutex::new(engine)))
    }
    pub(crate) fn from_shared(engine: Arc<Mutex<Engine>>) -> io::Result<Self> {
        let reader = engine.lock().unwrap().reader();
        let owner = engine.clone();
        Self::spawn(
            move |p| owner.lock().unwrap().set_sampling_profile(p),
            Arc::new(move || {
                if reader.stopped() || engine.lock().unwrap().stopped() {
                    return None;
                }
                Some(reader.snapshot())
            }),
        )
    }
    pub(crate) fn spawn(
        apply: impl FnMut(Profile) + Send + 'static,
        read: Read,
    ) -> io::Result<Self> {
        let shared = Arc::new(Shared::default());
        let state = shared.clone();
        let worker = thread::Builder::new()
            .name("scope-demand".into())
            .spawn(move || state.run(apply))?;
        Ok(Self {
            shared,
            read,
            worker,
            job: None,
        })
    }
    pub fn request(&self, source: Source) -> io::Result<Lease> {
        self.shared.acquire(Owner::Active(source))
    }
    /// Visibility is a lifecycle event. Only the controller renews this lease.
    pub fn dashboard(&self, visible: bool) -> io::Result<()> {
        let mut book = self.shared.book.lock().unwrap();
        if book.closed || visible == book.dashboard.is_some() {
            return Ok(());
        }
        if visible {
            let now = Instant::now();
            let t = book
                .issue(Owner::Active(Source::Dashboard), None, now)
                .ok_or_else(|| io::Error::other("dashboard demand unavailable"))?;
            book.dashboard = Some((t, now + RENEW));
        } else if let Some((token, _)) = book.dashboard.take() {
            book.release(token)
        }
        self.shared.wake.notify_one();
        Ok(())
    }
    pub fn start(&mut self, note: String) -> io::Result<Receipt> {
        self.start_with_limit(note, ferrum_core::scope::session::MAX_POINTS)
    }
    fn start_with_limit(&mut self, note: String, points: usize) -> io::Result<Receipt> {
        if self.shared.book.lock().unwrap().closed {
            return Err(io::Error::other("controller closing"));
        }
        if self.job.is_some() {
            return Err(io::Error::other("finish previous recording first"));
        }
        let mut rec = Recorder::new(note)?;
        let mut lease = self.shared.acquire(Owner::Recorder)?;
        let read = self.read.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let marker = Arc::new(Mutex::new(Some(tx)));
        let gate = marker.clone();
        let receipt = Receipt(
            Arc::new(Mutex::new((Delivery::Pending, None))),
            Default::default(),
        );
        let out = receipt.clone();
        let thread = thread::Builder::new()
            .name("scope-record".into())
            .spawn(move || {
                let reason = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    record(&mut rec, &mut lease, read, &rx, &gate, points, &out)
                }))
                .unwrap_or(End::Fault);
                // Close admission before draining a marker concurrent with source failure.
                gate.lock().unwrap().take();
                if rx.try_recv().is_ok() {
                    rec.mark()
                }
                let finished = Finished {
                    session: rec.session,
                    incident: rec.incident,
                    reason,
                };
                drop(lease);
                *out.0.lock().unwrap() = (Delivery::Ready, Some(finished));
            })?;
        self.job = Some(Job {
            marker,
            thread,
            receipt: receipt.clone(),
        });
        Ok(receipt)
    }
    pub fn mark(&self) -> bool {
        self.job.as_ref().is_some_and(|job| {
            job.marker
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|tx| tx.try_send(()).is_ok())
        })
    }
    /// Disconnect once. An in-flight read can still produce a sample or an error.
    pub fn request_stop(&self) {
        if let Some(job) = &self.job {
            job.marker.lock().unwrap().take();
        }
    }
    /// Never join on the caller. A timeout is not evidence that the worker exited.
    pub fn try_finish(&mut self) -> Option<Receipt> {
        if !self.job.as_ref()?.thread.is_finished() {
            return None;
        }
        self.job.take().map(|job| job.receipt)
    }
    pub fn request_shutdown(&self) {
        self.request_stop();
        let mut book = self.shared.book.lock().unwrap();
        book.closed = true;
        book.dashboard = None;
        book.slots[..SLOTS - 1].fill(None);
        self.shared.wake.notify_one();
    }
    pub fn shutdown_finished(&self) -> bool {
        self.shared.book.lock().unwrap().closed
            && self.worker.is_finished()
            && self.job.as_ref().is_none_or(|job| job.thread.is_finished())
    }
    #[cfg(test)]
    pub(crate) fn waits(&self) -> [usize; 2] {
        self.shared.book.lock().unwrap().waits
    }
    #[cfg(test)]
    pub(crate) fn start_limited(&mut self, points: usize) -> io::Result<Receipt> {
        self.start_with_limit(String::new(), points)
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        // Detach only after closing admission. The worker retains its own receipt.
        self.request_shutdown();
    }
}

fn record(
    rec: &mut Recorder,
    lease: &mut Lease,
    read: Read,
    rx: &mpsc::Receiver<()>,
    admission: &Mutex<Option<SyncSender<()>>>,
    points: usize,
    receipt: &Receipt,
) -> End {
    let mut due = Instant::now();
    let limit = due + Duration::from_secs(7200);
    let mut renew = due + RENEW;
    let mut last = None;
    loop {
        let now = Instant::now();
        if now >= renew {
            if !lease.renew() {
                return End::LeaseExpired;
            }
            renew = now + RENEW;
        }
        if now >= due {
            // Reserve a read before stop can close admission. No lock spans the call.
            if admission.lock().unwrap().is_none() {
                return End::Stop;
            }
            if now >= limit || rec.session.rows.len() >= points {
                return End::Limit;
            }
            let Some(s) = read() else {
                return End::EngineStopped;
            };
            // The read itself may have outlasted the lease. Never backfill stale data.
            if !lease.live() {
                return End::LeaseExpired;
            }
            let key = (s.session, s.system.count, s.graphics.count, s.generation);
            if let Some((session, host, gpu, generation)) = last {
                if session != key.0 || host > key.1 || gpu > key.2 || generation > key.3 {
                    return End::SourceChanged;
                }
            }
            if last != Some(key) {
                if !rec.observe(&s) {
                    return End::Limit;
                }
                last = Some(key);
                *receipt.1.lock().unwrap() = Progress {
                    point: rec.session.rows.last().copied(),
                    gaps: rec.session.gaps,
                    marked: rec.incident.is_some(),
                };
            }
            if rec.session.rows.len() >= points {
                return End::Limit;
            }
            due = Instant::now() + PERIOD;
        }
        match rx.recv_timeout(due.min(renew).saturating_duration_since(Instant::now())) {
            Ok(()) => {
                rec.mark();
                receipt.1.lock().unwrap().marked = rec.incident.is_some();
            }
            Err(RecvTimeoutError::Disconnected) => return End::Stop,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn four_second_gap_then_expiry_and_stale_generation() {
        let mut b = Book::default();
        let t = Instant::now();
        let owner = Owner::Active(Source::Export);
        let old = b.issue(owner, None, t).unwrap();
        let current = b.issue(owner, Some(old), t + RENEW).unwrap();
        b.release(old);
        assert!(b.issue(owner, Some(old), t + RENEW).is_none());
        let expiry = t + RENEW + TTL;
        assert_eq!(
            b.plan(t + RENEW + Duration::from_secs(4)),
            (Profile::Active, Some(expiry))
        );
        assert_eq!(b.plan(expiry - Duration::from_millis(1)).0, Profile::Active);
        assert_eq!(b.plan(expiry), (Profile::Eco, None));
        assert!(b.issue(owner, Some(current), expiry).is_none());
        let new = b.issue(owner, None, expiry).unwrap();
        b.release(current);
        assert_eq!(b.plan(expiry).0, Profile::Active);
        b.release(new);
        assert_eq!(b.plan(expiry).0, Profile::Eco);
    }
    #[test]
    fn bounded_overlap_and_reserved_recorder() {
        let mut b = Book::default();
        let t = Instant::now();
        let owner = Owner::Active(Source::Dashboard);
        for _ in 1..SLOTS {
            b.issue(owner, None, t).unwrap();
        }
        assert!(b.issue(owner, None, t).is_none());
        let game = b.issue(Owner::Recorder, None, t + RENEW).unwrap();
        assert!(b.issue(Owner::Recorder, None, t + RENEW).is_none());
        assert_eq!(b.plan(t), (Profile::Gaming, Some(t + TTL)));
        assert_eq!(b.plan(t + TTL), (Profile::Gaming, Some(t + TTL + RENEW)));
        b.release(game);
        assert_eq!(b.plan(t + TTL).0, Profile::Eco);
    }
}
