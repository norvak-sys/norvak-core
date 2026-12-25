//! C3D: isolated, one owner per engine. Providers are supplied by the caller.
#[path = "c3e2a_path.rs"]
mod pinned;
use crate::{
    c3a::{preimage, Payload, Projection, VERSION},
    c3c::{Controller, Lease, Source, RENEW},
};
use ferrum_core::{
    engine::{Reader, Sample},
    j04::{
        codec::{b64url, b64url_decode},
        envelope::MAX_FILE,
        export::{validate_dir, PERIOD, TARGET},
    },
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    mem::{offset_of, size_of},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, GENERIC_READ,
        GENERIC_WRITE,
    },
    Storage::FileSystem::*,
};

fn error(s: &'static str) -> io::Error {
    io::Error::other(s)
}
fn utc() -> io::Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| error("clock"))?
        .as_secs())
}

// Trusted configuration, never supplied by a frame. SHA-256(SPKI) in raw bytes.
pub struct Approval {
    pub name: String,
    pub fingerprint: [u8; 32],
}
pub trait ExistingOnly: Send + 'static {
    // Adapter must only open this already approved name, never provision a key.
    fn open_existing(&mut self, approved_name: &str) -> io::Result<Box<dyn BoundKey>>;
}
pub trait BoundKey {
    fn fingerprint(&self) -> io::Result<[u8; 32]>;
    fn sign(&self, canonical: &[u8]) -> io::Result<[u8; 64]>;
    /// Did this key sign these bytes? Used only to recognise a remnant of an
    /// interrupted write. A key which cannot tell owns nothing.
    fn verifies(&self, _canonical: &[u8], _signature: &[u8; 64]) -> io::Result<bool> {
        Ok(false)
    }
    /// Signs the ownership record of the writer lock, so that a lock left by a
    /// power loss can later be proven ours. A key which does not attest leaves
    /// the lock without proof; it then has to be removed by hand.
    fn attest(&self, _record: &[u8]) -> io::Result<Option<[u8; 64]>> {
        Ok(None)
    }
}
#[cfg(test)]
pub(crate) type TemporaryKey = fn() -> io::Result<Box<dyn BoundKey>>;
enum Signing {
    Pinned(Arc<Approval>, Box<dyn ExistingOnly>),
    #[cfg(test)]
    Temporary(TemporaryKey),
}

#[derive(Debug)]
struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("export stopped")
    }
}
impl std::error::Error for Cancelled {}
struct Gate(Mutex<Option<(Lease, Instant)>>);
impl Gate {
    fn stop(&self) {
        self.0.lock().unwrap().take();
    }
    // Admission point for each stage. Never keep this lock across external calls.
    fn admit(&self) -> io::Result<Instant> {
        let mut guard = self.0.lock().unwrap();
        let (lease, next) = guard.as_mut().ok_or_else(|| io::Error::other(Cancelled))?;
        let now = Instant::now();
        if now >= *next {
            if !lease.renew() {
                *guard = None;
                return Err(error("lease expired"));
            }
            *next = now + RENEW;
        }
        Ok(*next)
    }
    fn wait(&self, until: Instant) -> io::Result<()> {
        loop {
            let renew = self.admit()?;
            let now = Instant::now();
            if now >= until {
                return Ok(());
            }
            thread::park_timeout(until.min(renew).saturating_duration_since(now));
        }
    }
}

struct Frame {
    bytes: Vec<u8>,
    expires: u64,
    started: Instant,
}
impl Frame {
    fn check(&self, gate: &Gate) -> io::Result<()> {
        gate.admit()?;
        let now = utc()?;
        if now >= self.expires
            || now < self.expires - 5
            || self.started.elapsed() >= Duration::from_secs(5)
        {
            return Err(error("expired"));
        }
        Ok(())
    }
}
struct State {
    directory: Option<pinned::Identity>,
    projection: Option<Projection>,
    sid: String,
    seq: u64,
    due: Option<Instant>,
    attempts: u64,
    writes: u64,
    recovered: u64,
}
impl State {
    fn frame(
        &mut self,
        body: Payload,
        approved: &Approval,
        key: &dyn BoundKey,
        gate: &Gate,
        iat: u64,
    ) -> io::Result<Frame> {
        let started = Instant::now();
        let kid = b64url(&approved.fingerprint);
        let sid = &self.sid;
        let seq = self.seq.checked_add(1).ok_or_else(|| error("sequence"))?;
        let exp = iat.checked_add(5).ok_or_else(|| error("clock"))?;
        let input = body
            .signing_input(VERSION, &kid, sid, seq, iat, exp)
            .map_err(|_| error("format"))?;
        gate.admit()?;
        self.seq = seq; // never recycle a reserved number, including uncertain failures
        let sig = b64url(&key.sign(&input)?);
        let payload = b64url(body.json().as_bytes());
        let bytes=format!(r#"{{"v":{VERSION},"alg":"ES256","kid":"{kid}","sid":"{sid}","seq":{seq},"iat":{iat},"exp":{exp},"payload":"{payload}","sig":"{sig}"}}"#).into_bytes();
        if bytes.len() > MAX_FILE {
            return Err(error("envelope size"));
        }
        Ok(Frame {
            bytes,
            expires: exp,
            started,
        })
    }
    fn attempt(
        &mut self,
        gate: &Gate,
        source: &dyn Fn() -> Option<Arc<Sample>>,
        key: &dyn BoundKey,
        approved: &Approval,
        out: &Output,
    ) -> io::Result<()> {
        gate.admit()?;
        let s = source().ok_or_else(|| error("engine stopped"))?;
        if self.projection.is_none() {
            self.projection = Some(Projection::new(&s).map_err(|_| error("session"))?)
        }
        let body = self
            .projection
            .as_mut()
            .unwrap()
            .snapshot(&s)
            .map_err(|_| error("projection or session changed"))?;
        drop(s);
        let Some(body) = body else { return Ok(()) };
        let frame = self.frame(body, approved, key, gate, utc()?)?;
        out.publish(gate, &frame)?;
        self.writes = self.writes.saturating_add(1);
        Ok(())
    }
    fn run(
        &mut self,
        gate: &Gate,
        dir: PathBuf,
        signing: Signing,
        source: impl Fn() -> Option<Arc<Sample>>,
    ) -> io::Result<()> {
        if let Some(due) = self.due {
            gate.wait(due)?
        }
        gate.admit()?;
        let mut output = Output::open(&dir, gate, &mut self.directory)?;
        gate.admit()?;
        let (approved, key) = match signing {
            Signing::Pinned(approved, mut provider) => {
                let key = provider.open_existing(&approved.name)?;
                gate.admit()?;
                if key.fingerprint()? != approved.fingerprint {
                    return Err(error("unapproved key"));
                }
                (approved, key)
            }
            #[cfg(test)]
            Signing::Temporary(make) => {
                let key = make()?;
                gate.admit()?;
                self.sid = b64url(&ferrum_core::data::identity()?.to_ne_bytes());
                (
                    Arc::new(Approval {
                        name: "RC1 volatile".into(),
                        fingerprint: key.fingerprint()?,
                    }),
                    key,
                )
            }
        };
        // Only now is the approved key open, so the origin of the lock can be proven.
        if output.claim(&approved, key.as_ref(), gate)? {
            self.recovered = self.recovered.saturating_add(1);
        }
        output.no_remnant(gate)?;
        output.attest(&approved, key.as_ref(), gate)?;
        loop {
            gate.admit()?;
            self.attempts = self.attempts.saturating_add(1);
            self.attempt(gate, &source, key.as_ref(), &approved, &output)?;
            // No backlog. Rate limit from completion, even after slow replacement.
            let due = Instant::now() + PERIOD;
            self.due = Some(due);
            gate.wait(due)?;
        }
    }
}
#[derive(Debug)]
pub struct Report {
    pub attempts: u64,
    pub writes: u64,
    pub seq: u64,
    /// Remnants of interrupted writes removed since this owner was created.
    pub recovered: u64,
    pub failure: Option<io::Error>,
}
struct Job {
    gate: Arc<Gate>,
    handle: JoinHandle<()>,
}
struct Returned {
    state: State,
    failure: Option<io::Error>,
}
pub struct Export {
    approved: Option<Arc<Approval>>,
    dir: PathBuf,
    returned: Arc<Mutex<Option<Returned>>>,
    job: Option<Job>,
}
/// Read-only preflight. The worker repeats the check with the approved identity.
pub fn directory_id(dir: &Path) -> io::Result<[u32; 3]> {
    let id = pinned::Pin::resolve(dir, &mut None, || Ok(()))?.id;
    Ok([id.0, id.1, id.2])
}
impl Export {
    pub(crate) fn paired(dir: PathBuf, approved: Approval, id: [u32; 3]) -> io::Result<Self> {
        let export = Self::new(dir, approved, ferrum_core::data::identity()?.to_ne_bytes())?;
        export
            .returned
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .state
            .directory = Some(pinned::Identity(id[0], id[1], id[2]));
        Ok(export)
    }
    pub fn new(dir: PathBuf, approved: Approval, session: [u8; 16]) -> io::Result<Self> {
        if approved.name.trim().is_empty() || approved.name.contains('\0') {
            return Err(error("approval missing"));
        }
        Ok(Self::build(dir, Some(Arc::new(approved)), b64url(&session)))
    }
    pub(crate) fn unpaired(dir: PathBuf) -> Self {
        Self::build(dir, None, String::new())
    }
    #[cfg(test)]
    pub(crate) fn temporary(dir: PathBuf) -> Self {
        Self::build(dir, None, String::new())
    }
    fn build(dir: PathBuf, approved: Option<Arc<Approval>>, sid: String) -> Self {
        let state = State {
            directory: None,
            projection: None,
            sid,
            seq: 0,
            due: None,
            attempts: 0,
            writes: 0,
            recovered: 0,
        };
        Self {
            approved,
            dir,
            returned: Arc::new(Mutex::new(Some(Returned {
                state,
                failure: None,
            }))),
            job: None,
        }
    }
    pub fn start(
        &mut self,
        controller: &Controller,
        reader: Reader,
        provider: impl ExistingOnly,
    ) -> io::Result<()> {
        self.launch(
            controller,
            move || (!reader.stopped()).then(|| reader.snapshot()),
            provider,
        )
    }
    pub(crate) fn launch(
        &mut self,
        controller: &Controller,
        source: impl Fn() -> Option<Arc<Sample>> + Send + 'static,
        provider: impl ExistingOnly,
    ) -> io::Result<()> {
        let approved = self
            .approved
            .clone()
            .ok_or_else(|| error("no pinned key configured"))?;
        self.spawn(
            controller,
            source,
            Signing::Pinned(approved, Box::new(provider)),
        )
    }
    #[cfg(test)]
    pub(crate) fn launch_temporary(
        &mut self,
        controller: &Controller,
        source: impl Fn() -> Option<Arc<Sample>> + Send + 'static,
        make: TemporaryKey,
    ) -> io::Result<()> {
        if self.approved.is_some() {
            return Err(error("pinned key required"));
        }
        self.spawn(controller, source, Signing::Temporary(make))
    }
    fn spawn(
        &mut self,
        controller: &Controller,
        source: impl Fn() -> Option<Arc<Sample>> + Send + 'static,
        signing: Signing,
    ) -> io::Result<()> {
        if self.job.is_some() || self.returned.lock().unwrap().is_none() {
            return Err(error("export busy or failed"));
        }
        let gate = Arc::new(Gate(Mutex::new(Some((
            controller.request(Source::Export)?,
            Instant::now() + RENEW,
        )))));
        let control = gate.clone();
        let returned = self.returned.clone();
        let dir = self.dir.clone();
        let handle = thread::Builder::new()
            .name("j04-export".into())
            .spawn(move || {
                let mut item = returned.lock().unwrap().take().unwrap();
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    item.state.run(&control, dir, signing, source)
                }));

                control.stop();
                item.failure = match result {
                    Err(_) => Some(error("worker fault")),
                    Ok(Err(e)) if e.get_ref().is_some_and(|inner| inner.is::<Cancelled>()) => None,
                    Ok(r) => r.err(),
                };
                // Carry cooldown across off/on, including setup and signature failures.
                let now = Instant::now();
                if item.state.due.is_none_or(|d| d <= now) {
                    item.state.due = Some(now + PERIOD)
                }
                *returned.lock().unwrap() = Some(item);
            })?;
        self.job = Some(Job { gate, handle });
        Ok(())
    }
    pub fn request_stop(&self) {
        if let Some(j) = &self.job {
            j.gate.stop();
            j.handle.thread().unpark()
        }
    }
    pub fn try_finish(&mut self) -> Option<Report> {
        if !self.job.as_ref()?.handle.is_finished() {
            return None;
        }
        self.job.take();
        let mut guard = self.returned.lock().unwrap();
        let item = guard.as_mut()?;
        Some(Report {
            attempts: item.state.attempts,
            writes: item.state.writes,
            seq: item.state.seq,
            recovered: item.state.recovered,
            failure: item.failure.take(),
        })
    }
}
impl Drop for Export {
    fn drop(&mut self) {
        self.request_stop()
    }
}

const LOCK: &str = ".j04-c3d.writer";
const TEMP: &str = ".j04-c3d.tmp";
const LOCK_MAX: usize = 256;
struct Output {
    lock: Option<Lock>,
    dir: pinned::Pin,
}
enum Lock {
    /// Created by this run.
    Held(File),
    /// Left behind, held exclusively until its origin is known.
    Found(File, Vec<u8>),
}
/// Nothing is removed on a guess; say which file blocks and what to do.
fn refused(name: &str, why: &str) -> io::Error {
    io::Error::other(format!(
        "Herkunft von {name} im Export-Ordner nicht nachweisbar ({why}). Die Datei bleibt \
         unverändert: prüfen, selbst verschieben oder löschen, dann den Export neu starten."
    ))
}
fn information(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: live handle and writable output for this one call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}
fn create(path: &Path, flags: u32) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .access_mode(GENERIC_WRITE | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | flags)
        .create_new(true)
        .open(path)
}
/// An existing file under one of our reserved names, held exclusively. `None`
/// if there is none. A live writer keeps it unshareable, so this fails closed.
fn abandoned(path: &Path, name: &str, max: usize) -> io::Result<Option<(File, Vec<u8>)>> {
    let foreign = || refused(name, "Verknüpfung, Schreibschutz oder unerwartete Größe");
    let mut file = match OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .read(true)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    let info = information(&file)?;
    if !meta.is_file()
        || meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_READONLY) != 0
        || info.nNumberOfLinks != 1
        || meta.len() > max as u64
    {
        return Err(foreign());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > max {
        return Err(foreign());
    }
    Ok(Some((file, bytes)))
}
/// Delete exactly the object behind this handle, or keep it again.
fn discard_on_close(file: &File, discard: bool) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO {
        DeleteFile: discard,
    };
    // SAFETY: handle opened with DELETE access, fixed-size input.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
/// What a lock says about itself. It names the key and exactly this file object,
/// so the signed record copied into another file proves nothing.
fn lock_record(approved: &Approval, file: &File) -> io::Result<String> {
    let info = information(file)?;
    Ok(format!(
        "J04LOCK1\n{}\n{}\n{}\n",
        b64url(&approved.fingerprint),
        info.dwVolumeSerialNumber,
        (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)
    ))
}
fn lock_is_ours(
    file: &File,
    bytes: &[u8],
    approved: &Approval,
    key: &dyn BoundKey,
) -> io::Result<bool> {
    let record = lock_record(approved, file)?;
    let signature = std::str::from_utf8(bytes)
        .ok()
        .and_then(|s| s.strip_prefix(&record))
        .and_then(b64url_decode)
        .and_then(|s| <[u8; 64]>::try_from(s).ok());
    match signature {
        Some(s) => key.verifies(record.as_bytes(), &s),
        None => Ok(false),
    }
}
fn target_ok(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m)
            if m.is_file()
                && m.file_attributes()
                    & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_READONLY)
                    == 0 =>
        {
            Ok(())
        }
        Ok(_) => Err(error("unsafe target")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
impl Output {
    fn open(path: &Path, gate: &Gate, expected: &mut Option<pinned::Identity>) -> io::Result<Self> {
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(error("local absolute directory required"));
        }
        gate.admit()?;
        let dir = pinned::Pin::bind(path, gate, expected)?;
        gate.admit()?;
        let path = dir.path.join(LOCK);
        let lock = match create(&path, FILE_FLAG_DELETE_ON_CLOSE) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                match abandoned(&path, LOCK, LOCK_MAX)? {
                    Some((file, bytes)) => Lock::Found(file, bytes),
                    None => Lock::Held(create(&path, FILE_FLAG_DELETE_ON_CLOSE)?),
                }
            }
            other => Lock::Held(other?),
        };
        Ok(Self {
            dir,
            lock: Some(lock),
        })
    }
    /// Replaces a lock left behind, but only one proven to be ours. Proof and
    /// removal use the same exclusive handle: nothing can be swapped in between.
    fn claim(&mut self, approved: &Approval, key: &dyn BoundKey, gate: &Gate) -> io::Result<bool> {
        let Some(Lock::Found(file, bytes)) = &self.lock else {
            return Ok(false);
        };
        if !lock_is_ours(file, bytes, approved, key)? {
            let why = if bytes.is_empty() {
                "leer"
            } else {
                "kein gültiger Eigentumsnachweis für diese Datei"
            };
            return Err(refused(LOCK, why));
        }
        gate.admit()?;
        discard_on_close(file, true)?;
        self.lock = None; // closing removes exactly that file
        gate.admit()?;
        let own = create(&self.dir.path.join(LOCK), FILE_FLAG_DELETE_ON_CLOSE)?;
        self.lock = Some(Lock::Held(own));
        Ok(true)
    }
    /// Writes the proof into our own lock and makes it durable.
    fn attest(&mut self, approved: &Approval, key: &dyn BoundKey, gate: &Gate) -> io::Result<()> {
        let Some(Lock::Held(file)) = &mut self.lock else {
            return Err(error("lock not held"));
        };
        let record = lock_record(approved, file)?;
        gate.admit()?;
        let Some(signature) = key.attest(record.as_bytes())? else {
            return Ok(());
        };
        file.write_all(format!("{record}{}", b64url(&signature)).as_bytes())?;
        file.sync_all()
    }
    /// A temporary file left by an interrupted write is never removed. Nothing
    /// Windows offers a normal user identifies one file object across
    /// generations: NTFS hands identical file IDs out again, and creation time
    /// and object ID travel with the name. It blocks and is left to the owner.
    fn no_remnant(&self, gate: &Gate) -> io::Result<()> {
        gate.admit()?;
        self.dir.check()?;
        match fs::symlink_metadata(self.dir.path.join(TEMP)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
            Ok(_) => Err(refused(
                TEMP,
                "ein liegen gebliebener Rest wird nie automatisch entfernt",
            )),
        }
    }
    fn publish(&self, gate: &Gate, frame: &Frame) -> io::Result<()> {
        frame.check(gate)?;
        self.dir.check()?;
        let target = self.dir.path.join(TARGET);
        frame.check(gate)?;
        target_ok(&target)?;
        frame.check(gate)?;
        let mut tmp = Temp {
            file: create(&self.dir.path.join(TEMP), 0)?,
            committed: false,
        };
        // A killed or crashed process now leaves nothing behind.
        discard_on_close(&tmp.file, true)?;
        frame.check(gate)?;
        tmp.file.write_all(&frame.bytes)?;
        frame.check(gate)?;
        tmp.file.sync_all()?;
        for delay in [0, 10, 20, 40, 80] {
            gate.wait(Instant::now() + Duration::from_millis(delay))?;
            self.dir.check()?;
            frame.check(gate)?;
            target_ok(&target)?;
            frame.check(gate)?;
            #[cfg(test)]
            ON_ADMITTED.with(|hook| {
                if let Some(wait) = hook.take() {
                    wait()
                }
            });
            // Kept only for the rename itself; an interruption exactly here
            // leaves a file which blocks until the owner moves it.
            discard_on_close(&tmp.file, false)?;
            #[cfg(test)]
            ON_RENAME.with(|hook| {
                if let Some(cut) = hook.take() {
                    cut()
                }
            });
            let renamed = tmp.replace(&target);
            if renamed.is_err() {
                discard_on_close(&tmp.file, true)?;
            }
            match renamed {
                Ok(()) => return Ok(()),
                Err(e)
                    if delay != 80
                        && matches!(
                            e.raw_os_error().map(|n| n as u32),
                            Some(
                                ERROR_ACCESS_DENIED
                                    | ERROR_SHARING_VIOLATION
                                    | ERROR_LOCK_VIOLATION
                            )
                        ) =>
                {
                    continue
                }
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }
}
// Test-only scheduling barrier between the last check and the native operation.
#[cfg(test)]
thread_local! {
    pub(crate) static ON_ADMITTED: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const {std::cell::Cell::new(None)};
    /// The one moment at which a complete temporary file can be left behind.
    pub(crate) static ON_RENAME: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const {std::cell::Cell::new(None)};
}
// The exclusive create-new handle remains open through rename or cleanup.
// A colliding filename never grants us permission to delete or truncate it.
struct Temp {
    file: File,
    committed: bool,
}
impl Temp {
    fn replace(&mut self, path: &Path) -> io::Result<()> {
        let name: Vec<u16> = path.as_os_str().encode_wide().collect();
        if name.len() > 32767 || name.contains(&0) {
            return Err(error("target name"));
        }
        let bytes = size_of::<FILE_RENAME_INFO>() + 2 * name.len();
        let mut buf = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let ptr = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
        // SAFETY: word-aligned, zeroed storage covers the native header and the
        // variable-length UTF-16 tail. Synchronous call borrows both live objects.
        let ok = unsafe {
            (*ptr).Anonymous.ReplaceIfExists = true;
            (*ptr).FileNameLength = (name.len() * 2) as u32;
            let dst = ptr
                .cast::<u8>()
                .add(offset_of!(FILE_RENAME_INFO, FileName))
                .cast::<u16>();
            std::ptr::copy_nonoverlapping(name.as_ptr(), dst, name.len());
            SetFileInformationByHandle(
                self.file.as_raw_handle(),
                FileRenameInfo,
                ptr.cast(),
                bytes as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        self.committed = true;
        Ok(())
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        if !self.committed {
            // Delete only the still-open object we exclusively created.
            // If denied, leave the collision in place, never unlink by name.
            let _ = discard_on_close(&self.file, true);
        }
    }
}

#[cfg(test)]
#[test]
fn canonical_worker_input_matches_c3a() {
    use ferrum_core::{data::Stamp, engine::State as Status};
    struct Check;
    impl BoundKey for Check {
        fn fingerprint(&self) -> io::Result<[u8; 32]> {
            Ok([0; 32])
        }
        fn sign(&self, data: &[u8]) -> io::Result<[u8; 64]> {
            assert_eq!(
                data,
                include_str!("../../tests/fixtures/j04-c3a-preimage.txt")
                    .trim()
                    .replace("\\n", "\n")
                    .as_bytes()
            );
            Ok([7; 64])
        }
    }
    let controller = Controller::spawn(|_| {}, Arc::new(|| None)).unwrap();
    let gate = Gate(Mutex::new(Some((
        controller.request(Source::Export).unwrap(),
        Instant::now() + RENEW,
    ))));
    let tick = Instant::now();
    let utc_ms = 1_800_000_000_000;
    let stamp = Stamp {
        start: tick,
        end: tick,
        published: tick,
        utc_ms,
    };
    let mut s = Sample {
        session: 0x112233445566778899aabbccddeeff,
        state: Status::Available,
        ..Default::default()
    };
    s.system.stamp = Some(stamp);
    s.graphics.stamp = Some(stamp);
    s.system.count = 1;
    s.graphics.count = 1;
    s.gpu_time = Some(tick);
    s.gpu.temperature = Some(55);
    s.gpu.vram = Some((2, 10));
    s.host.ram_used_bytes = 4;
    s.host.ram_total_bytes = 16;
    let body = Projection::new(&s)
        .unwrap()
        .encode_from(&s, tick + Duration::from_millis(100), utc_ms as u64 + 100)
        .unwrap()
        .unwrap();
    let approval = Approval {
        name: "test".into(),
        fingerprint: [0; 32],
    };
    let mut state = State {
        directory: None,
        projection: None,
        sid: b64url(&[0; 16]),
        seq: 0,
        due: None,
        attempts: 0,
        writes: 0,
        recovered: 0,
    };
    state
        .frame(body, &approval, &Check, &gate, 1_800_000_000)
        .unwrap();
}
