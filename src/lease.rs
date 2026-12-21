use std::{
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_ALREADY_EXISTS},
    System::Threading::CreateMutexW,
};

/// Lifetime follows both workers, even when a native call outlives Engine.
pub(crate) fn acquire() -> io::Result<OwnedHandle> {
    let name: Vec<u16> = r"Local\Ferrum.Core.Telemetry.v1"
        .encode_utf16()
        .chain([0])
        .collect();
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
        return Err(io::Error::new(io::ErrorKind::AlreadyExists,"Ferrum telemetry already reserved in this Windows session. Close the other instance first."));
    }
    Ok(handle)
}
