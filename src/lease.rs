use std::{
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS},
    System::Threading::CreateMutexW,
};

/// One telemetry instance per Windows session. Fixed, public contract.
const PRODUCTION: &str = r"Local\Ferrum.Core.Telemetry.v1";

fn acquire_named(name: &str) -> io::Result<OwnedHandle> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: terminated name, default non-inheritable security, no initial ownership.
    let raw = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    // SAFETY: called immediately on the same thread before any other Win32 call.
    let error = unsafe { GetLastError() };
    if raw.is_null() {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    // SAFETY: CreateMutexW returned an owned non-null kernel handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    if error == ERROR_ALREADY_EXISTS {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Ferrum telemetry already reserved in this Windows session. Close the other instance first.",
        ));
    }
    Ok(handle)
}

/// Lifetime follows both workers, even when a native call outlives Engine.
pub(crate) fn acquire() -> io::Result<OwnedHandle> {
    acquire_named(PRODUCTION)
}

/// Tests use their own mutex namespace so a running production instance never
/// blocks a test run. Each call gets a unique name for parallel test threads.
#[cfg(test)]
pub(crate) fn acquire_isolated() -> io::Result<(String, OwnedHandle)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = format!(
        r"Local\Ferrum.Core.Telemetry.test.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let handle = acquire_named(&name)?;
    Ok((name, handle))
}

/// Test helper to provoke a real collision on an isolated test mutex.
#[cfg(test)]
pub(crate) fn acquire_named_for_test(name: &str) -> io::Result<OwnedHandle> {
    acquire_named(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn production_mutex_name_is_unchanged() {
        assert_eq!(PRODUCTION, "Local\\Ferrum.Core.Telemetry.v1");
        assert_ne!(PRODUCTION, "Local\\Ferrum.Core.Telemetry.test");
    }
    #[test]
    fn isolated_mutexes_are_unique_and_detect_real_collision() {
        let (first_name, first) = acquire_isolated().unwrap();
        let (second_name, second) = acquire_isolated().unwrap();
        assert_ne!(first_name, second_name);
        let collision = acquire_named_for_test(&first_name).unwrap_err();
        assert_eq!(collision.kind(), io::ErrorKind::AlreadyExists);
        assert!(collision
            .to_string()
            .contains("already reserved in this Windows session"));
        drop(first);
        let again = acquire_named_for_test(&first_name).unwrap();
        drop(again);
        drop(second);
    }
}
