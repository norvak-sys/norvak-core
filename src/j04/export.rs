//! Bounded, atomic publication of signed frames into a checked data folder.
//!
//! No thread and no timer live here. The owner decides when to publish; the
//! exporter enforces at most one write per second and does nothing at all while
//! it is disabled.
use crate::j04::{
    codec::b64,
    key::Key,
    signer::{Error as SignerError, Signer},
};
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        GetLastError, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_LOCK_VIOLATION,
        ERROR_PATH_NOT_FOUND, ERROR_SHARING_VIOLATION, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{
        FlushFileBuffers, GetFileAttributesW, MoveFileExW, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_REPARSE_POINT, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    },
};

pub const TARGET: &str = "j04-snapshot.json";
pub const TEMP: &str = "j04-snapshot.json.tmp";
pub const PUBLIC_KEY: &str = "j04-pubkey.b64";
/// At most one export per second (contract §8).
pub const PERIOD: Duration = Duration::from_secs(1);
const PAUSES: [u64; 4] = [10, 20, 40, 80];
const MAX_ATTEMPTS: u8 = 5;

#[derive(Debug)]
pub enum Failure {
    Io(io::Error),
    /// Retries used up: the frame is discarded, not queued.
    Dropped { attempts: u8, code: u32 },
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Dropped { attempts, code } => write!(
                f,
                "frame discarded after {attempts} attempts (0x{code:08X})"
            ),
        }
    }
}

impl std::error::Error for Failure {}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<SignerError> for Failure {
    fn from(e: SignerError) -> Self {
        match e {
            SignerError::Io(e) => Self::Io(e),
            other => Self::Io(io::Error::other(other.to_string())),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Frames signed. Zero while the export is disabled.
    pub signs: u64,
    /// Temp files written.
    pub writes: u64,
    /// Successful atomic swaps.
    pub moves: u64,
    /// Frames discarded after all retries.
    pub dropped: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Written { bytes: usize, attempts: u8 },
    Disabled,
    Throttled,
    Dropped { attempts: u8 },
}

pub struct Exporter {
    dir: PathBuf,
    target: PathBuf,
    temp: PathBuf,
    enabled: bool,
    last: Option<Instant>,
    counters: Counters,
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn invalid(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, text)
}

fn attributes(path: &Path) -> io::Result<Option<u32>> {
    let name = wide(path);
    // SAFETY: terminated path, read-only query.
    let value = unsafe { GetFileAttributesW(name.as_ptr()) };
    if value == u32::MAX {
        // SAFETY: read immediately after the failed call on this thread.
        let code = unsafe { GetLastError() };
        if code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND {
            return Ok(None);
        }
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    Ok(Some(value))
}

/// Rejects reparse points on every component and requires a real directory.
pub fn validate_dir(dir: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(dir)?;
    let mut built = PathBuf::new();
    let mut directory = false;
    for part in absolute.components() {
        match part {
            Component::Prefix(p) => built.push(p.as_os_str()),
            Component::RootDir => built.push(std::path::MAIN_SEPARATOR_STR),
            Component::CurDir | Component::ParentDir => {
                return Err(invalid("data folder must not contain . or .."));
            }
            Component::Normal(name) => built.push(name),
        }
        if !built.is_absolute() {
            continue;
        }
        let Some(value) = attributes(&built)? else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("data folder component missing: {}", built.display()),
            ));
        };
        if value & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid("data folder contains a reparse point"));
        }
        directory = value & FILE_ATTRIBUTE_DIRECTORY != 0;
    }
    if !directory {
        return Err(invalid("data folder is not a directory"));
    }
    Ok(absolute)
}

fn reject_reparse(path: &Path) -> io::Result<()> {
    if attributes(path)?.is_some_and(|v| v & FILE_ATTRIBUTE_REPARSE_POINT != 0) {
        return Err(invalid("target file is a reparse point"));
    }
    Ok(())
}

struct Swap {
    attempts: u8,
    code: u32,
    retryable: bool,
}

fn retryable(code: u32) -> bool {
    matches!(
        code,
        ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION
    )
}

/// One `MoveFileExW` per attempt, at most five, with 10/20/40/80 ms pauses.
fn swap(temp: &Path, target: &Path) -> Result<u8, Swap> {
    let (from, to) = (wide(temp), wide(target));
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    let mut code = 0;
    for attempt in 1..=MAX_ATTEMPTS {
        if attempt > 1 {
            thread::sleep(Duration::from_millis(PAUSES[usize::from(attempt) - 2]));
        }
        // SAFETY: both names are terminated; the flags are fixed.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } != 0 {
            return Ok(attempt);
        }
        // SAFETY: read immediately after the failed call on this thread.
        code = unsafe { GetLastError() };
        if !retryable(code) {
            return Err(Swap {
                attempts: attempt,
                code,
                retryable: false,
            });
        }
    }
    Err(Swap {
        attempts: MAX_ATTEMPTS,
        code,
        retryable: true,
    })
}

fn write_temp(path: &Path, bytes: &[u8]) -> io::Result<()> {
    reject_reparse(path)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    // SAFETY: valid file handle owned by `file` for the whole call.
    if unsafe { FlushFileBuffers(file.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    file.sync_all()
}

/// Temp write, flush and one retried replace. Used by the export and by the
/// optional feed, so both share one atomic path.
pub(crate) fn publish_atomic(temp: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    write_temp(temp, bytes)?;
    match swap(temp, target) {
        Ok(_) => Ok(()),
        Err(failure) => {
            let _ = std::fs::remove_file(temp);
            Err(io::Error::from_raw_os_error(failure.code as i32))
        }
    }
}

/// Writes the public key file. One Base64 line of the SPKI DER.
pub struct Public {
    pub path: PathBuf,
    pub kid: String,
    pub fingerprint: String,
    pub spki_b64: String,
}

pub fn publish_public(dir: &Path, key: &Key) -> io::Result<Public> {
    let dir = validate_dir(dir)?;
    let spki = key.spki()?;
    let path = dir.join(PUBLIC_KEY);
    reject_reparse(&path)?;
    let text = b64(&spki);
    let mut file = File::create(&path)?;
    file.write_all(text.as_bytes())?;
    file.write_all(b"\n")?;
    // SAFETY: valid file handle owned by `file` for the whole call.
    if unsafe { FlushFileBuffers(file.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    file.sync_all()?;
    Ok(Public {
        path,
        kid: key.kid()?,
        fingerprint: key.fingerprint()?,
        spki_b64: text,
    })
}

impl Exporter {
    /// Validates the folder once. A new exporter starts disabled.
    pub fn new(dir: &Path) -> io::Result<Self> {
        let dir = validate_dir(dir)?;
        let target = dir.join(TARGET);
        let temp = dir.join(TEMP);
        reject_reparse(&target)?;
        reject_reparse(&temp)?;
        Ok(Self {
            dir,
            target,
            temp,
            enabled: false,
            last: None,
            counters: Counters::default(),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn target(&self) -> &Path {
        &self.target
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn counters(&self) -> Counters {
        self.counters
    }

    /// Enables or disables publication. Disabled means no signing and no I/O.
    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
        self.last = None;
    }

    pub fn publish(&mut self, signer: &mut Signer, payload: &[u8]) -> Result<Outcome, Failure> {
        if !self.enabled {
            return Ok(Outcome::Disabled);
        }
        if self
            .last
            .is_some_and(|last| last.elapsed() < PERIOD)
        {
            return Ok(Outcome::Throttled);
        }
        self.counters.signs += 1;
        let signed = signer.frame(payload)?;
        self.last = Some(Instant::now());
        self.counters.writes += 1;
        write_temp(&self.temp, &signed.bytes)?;
        match swap(&self.temp, &self.target) {
            Ok(attempts) => {
                self.counters.moves += 1;
                Ok(Outcome::Written {
                    bytes: signed.bytes.len(),
                    attempts,
                })
            }
            Err(failure) if failure.retryable => {
                let _ = std::fs::remove_file(&self.temp);
                self.counters.dropped += 1;
                Ok(Outcome::Dropped {
                    attempts: failure.attempts,
                })
            }
            Err(failure) => {
                let _ = std::fs::remove_file(&self.temp);
                Err(Failure::Io(io::Error::from_raw_os_error(
                    failure.code as i32,
                )))
            }
        }
    }
}

/// Keeps an open handle alive, used by the file lock tests.
pub fn open_reader(path: &Path) -> io::Result<OwnedHandle> {
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_SHARE_READ, OPEN_EXISTING,
    };
    let name = wide(path);
    // SAFETY: terminated path, read-only access, share mode without delete.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            FILE_GENERIC_READ,
            FILE_SHARE_READ,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateFileW returned an owned, non-null handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}
