//! Windows-only C3E.2A laboratory output policy. No fallback to a weaker path.
use super::*;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::ptr::null_mut;

const DRIVE_FIXED: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Identity(pub(super) u32, pub(super) u32, pub(super) u32);

fn directory(path: &Path) -> io::Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = f.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(error("not a plain directory"));
    }
    Ok(f)
}
fn identity(f: &File) -> io::Result<Identity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the live directory handle and output buffer cover this call.
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Identity(
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}
fn local_path(f: &File) -> io::Result<PathBuf> {
    let handle = f.as_raw_handle();
    let mut name = [0u16; 64];
    // SAFETY: omit all optional outputs except the fixed-size file system name.
    if unsafe {
        GetVolumeInformationByHandleW(
            handle,
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if !name.starts_with(&"NTFS\0".encode_utf16().collect::<Vec<_>>()) {
        return Err(error("NTFS required"));
    }
    // Avoid re-resolving a drive letter after approval. Reject SMB and other
    // providers which cannot return a local volume GUID.
    let mut buf = vec![0u16; 32768];
    // SAFETY: writable UTF-16 buffer, capacity in code units, valid handle.
    let n = unsafe {
        GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), buf.len() as u32, VOLUME_NAME_GUID)
    } as usize;
    if n == 0 || n >= buf.len() {
        return Err(error("volume GUID path unavailable"));
    }
    buf.truncate(n);
    let path = PathBuf::from(OsString::from_wide(&buf));
    let end = buf
        .iter()
        .position(|&x| x == u16::from(b'}'))
        .ok_or_else(|| error("volume root"))?;
    if !buf.starts_with(&r"\\?\Volume{".encode_utf16().collect::<Vec<_>>())
        || buf.get(end + 1) != Some(&u16::from(b'\\'))
    {
        return Err(error("local volume required"));
    }
    buf.truncate(end + 2);
    buf.push(0);
    // SAFETY: NUL-terminated volume root ending in a backslash. DRIVE_FIXED = 3.
    if unsafe { GetDriveTypeW(buf.as_ptr()) } != DRIVE_FIXED {
        return Err(error("fixed drive required"));
    }
    Ok(path)
}

pub(super) struct Pin {
    pub path: PathBuf,
    pub(super) id: Identity,
    _handles: Vec<File>,
}
impl Pin {
    pub fn bind(input: &Path, gate: &Gate, expected: &mut Option<Identity>) -> io::Result<Self> {
        Self::resolve(input, expected, || gate.admit().map(|_| ()))
    }
    pub(super) fn resolve(
        input: &Path,
        expected: &mut Option<Identity>,
        admit: impl Fn() -> io::Result<()>,
    ) -> io::Result<Self> {
        let Some(Component::Prefix(prefix)) = input.components().next() else {
            return Err(error("drive required"));
        };
        let Prefix::Disk(letter) = prefix.kind() else {
            return Err(error("drive required"));
        };
        let drive = [u16::from(letter), u16::from(b':'), u16::from(b'\\'), 0];
        admit()?;
        // SAFETY: NUL-terminated drive root, no access to the candidate directory yet.
        if unsafe { GetDriveTypeW(drive.as_ptr()) } != DRIVE_FIXED {
            return Err(error("fixed drive required"));
        }
        admit()?;
        let verified = validate_dir(input)?;
        let mut handles = Vec::new();
        // Pin from root down. A later rename of any pinned directory requires
        // delete sharing, deliberately excluded while this writer exists.
        for part in verified.ancestors().collect::<Vec<_>>().into_iter().rev() {
            admit()?;
            handles.push(directory(part)?);
        }
        let leaf = handles.last().ok_or_else(|| error("no target directory"))?;
        let id = identity(leaf)?;
        if expected.is_some_and(|prev| prev != id) {
            return Err(error("output directory changed"));
        }
        admit()?;
        let path = local_path(leaf)?;
        let pin = Self {
            path,
            id,
            _handles: handles,
        };
        admit()?;
        pin.check()?;
        *expected = Some(id);
        Ok(pin)
    }
    pub fn check(&self) -> io::Result<()> {
        if identity(&directory(&self.path)?)? != self.id {
            return Err(error("directory identity mismatch"));
        }
        Ok(())
    }
}
