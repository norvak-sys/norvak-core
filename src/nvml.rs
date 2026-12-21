use nvml_wrapper::Nvml;
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

pub fn system_library() -> std::io::Result<PathBuf> {
    let mut buf = [0u16; 32768];
    // SAFETY: buf is writable for exactly the reported number of UTF-16 units.
    let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if n >= buf.len() {
        return Err(std::io::Error::other("System directory too long"));
    }
    let path = PathBuf::from(OsString::from_wide(&buf[..n]));
    if !path.is_absolute() {
        return Err(std::io::Error::other("Invalid system directory"));
    }
    Ok(path.join("nvml.dll"))
}
pub fn open() -> Result<Nvml, Box<dyn std::error::Error>> {
    let path = system_library()?;
    Ok(Nvml::builder().lib_path(path.as_os_str()).init()?)
}
#[test]
fn only_absolute_system_path() {
    let p = system_library().unwrap();
    assert!(p.is_absolute());
    assert!(
        p.to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(r"\system32\nvml.dll"),
        "{p:?}"
    );
}
