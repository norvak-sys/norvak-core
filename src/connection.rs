//! RC2: explicit pairing, no key lookup on the disabled path.
//!
//! The optional wallpaper target directory is never built into the binary.
//! An operator selects it explicitly during pairing (`ferrum-pair bind PIN DIR`)
//! or names it for the path diagnostic (`ferrum-pair path DIR`). The directory
//! is stored in the signed settings file next to the executable together with
//! the directory identity captured at bind time. A changed directory never
//! inherits the old pairing: the pinned identity check rejects it.
use crate::{
    c3d::{self, BoundKey, ExistingOnly},
    j04::{
        codec::{b64, b64url, hex_groups},
        key::{sha256, Key, CONNECTION_KEY},
    },
};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

const CONFIG: &str = "ferrum-rc2.settings";
const VERSION: &str = "Ferrum-RC2-1";
const NO_DIRECTORY: &str = "-";
const DIRECTORY_LIMIT: usize = 1024;
fn invalid() -> io::Error {
    io::Error::other("Ungültige J04-Einstellungen oder falsche Bindung")
}
fn hex(b: &[u8]) -> String {
    hex_groups(b).replace(' ', "")
}
fn digest(s: &str) -> io::Result<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return Err(invalid());
    }
    let mut out = [0; 32];
    for (i, p) in out.iter_mut().enumerate() {
        *p = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| invalid())?;
    }
    if out == [0; 32] || hex(&out) != s {
        return Err(invalid());
    }
    Ok(out)
}
/// A target directory is a local absolute drive path with no relative steps.
/// Leading/trailing spaces, Unicode and spaces inside the path are allowed.
fn valid_directory_text(s: &str) -> bool {
    if s.is_empty() || s.len() > DIRECTORY_LIMIT || s.contains(['\n', '\r', '\0']) {
        return false;
    }
    let mut parts = Path::new(s).components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_)) {
        return false;
    }
    if !matches!(parts.next(), Some(Component::RootDir)) {
        return false;
    }
    let bytes = s.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
    {
        return false;
    }
    let mut segments = s.split(['\\', '/']);
    let _drive = segments.next();
    !segments.any(|part| {
        part == "."
            || part == ".."
            || part.contains([':', '\n', '\r', '\0'])
            || part.ends_with(' ')
            || part.ends_with('.')
    })
}
fn parse_directory(text: &str) -> io::Result<PathBuf> {
    if !valid_directory_text(text) {
        return Err(invalid());
    }
    Ok(PathBuf::from(text))
}
fn read_plain(path: &Path) -> io::Result<String> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let m = f.metadata()?;
    if !m.is_file() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || m.len() > 1024 {
        return Err(invalid());
    }
    let mut data = String::new();
    f.take(1025).read_to_string(&mut data)?;
    if data.len() > 1024 {
        return Err(invalid());
    }
    Ok(data)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pairing {
    pub fingerprint: [u8; 32],
    pub id: [u32; 3],
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Settings {
    pub keep: bool,
    pub enabled: bool,
    pub directory: Option<PathBuf>,
    pub pair: Option<Pairing>,
}
impl Settings {
    fn encode(&self) -> io::Result<String> {
        if self.enabled && (self.pair.is_none() || self.directory.is_none()) {
            return Err(invalid());
        }
        if self.pair.is_some() && self.directory.is_none() {
            return Err(invalid());
        }
        let directory = match &self.directory {
            Some(dir) => {
                let text = dir.to_str().ok_or_else(invalid)?;
                if !valid_directory_text(text) {
                    return Err(invalid());
                }
                text.to_owned()
            }
            None => NO_DIRECTORY.into(),
        };
        let pin = match self.pair {
            Some(p) => format!(
                "{} {} {} {}",
                hex(&p.fingerprint),
                p.id[0],
                p.id[1],
                p.id[2]
            ),
            None => "-".into(),
        };
        let body = format!(
            "{VERSION}\n{directory}\n{}\n{}\n{pin}\n",
            self.keep, self.enabled
        );
        Ok(format!("{body}{}\n", hex(&sha256(body.as_bytes())?)))
    }
    fn parse(text: &str) -> io::Result<Self> {
        let fields: Vec<_> = text.lines().collect();
        let [version, directory, keep, enabled, pin, _] = fields.as_slice() else {
            return Err(invalid());
        };
        if *version != VERSION {
            return Err(invalid());
        }
        let directory = if *directory == NO_DIRECTORY {
            None
        } else {
            Some(parse_directory(directory)?)
        };
        let pair = if *pin == "-" {
            None
        } else {
            let parts: Vec<_> = pin.split(' ').collect();
            let [fp, a, b, c] = parts.as_slice() else {
                return Err(invalid());
            };
            let number = |x: &str| x.parse::<u32>().map_err(|_| invalid());
            Some(Pairing {
                fingerprint: digest(fp)?,
                id: [number(a)?, number(b)?, number(c)?],
            })
        };
        let value = Self {
            keep: keep.parse().map_err(|_| invalid())?,
            enabled: enabled.parse().map_err(|_| invalid())?,
            directory,
            pair,
        };
        if value.encode()? != text {
            return Err(invalid());
        }
        Ok(value)
    }
    fn path() -> io::Result<PathBuf> {
        Ok(std::env::current_exe()?.with_file_name(CONFIG))
    }
    fn at(path: &Path) -> io::Result<Self> {
        match read_plain(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }
    pub fn load() -> io::Result<Self> {
        Self::checked(&Self::path()?)
    }
    fn checked(path: &Path) -> io::Result<Self> {
        match fs::symlink_metadata(path.with_extension("settings.new")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::at(path),
            _ => Err(io::Error::other(
                "ferrum-rc2.settings.new liegt vor: ein Speichern wurde unterbrochen. Die Datei \
                 bleibt unverändert: prüfen, selbst verschieben oder löschen, dann neu starten.",
            )),
        }
    }
    pub fn change(&mut self, new: Self) -> io::Result<()> {
        self.replace(&Self::path()?, new)
    }
    fn replace(&mut self, path: &Path, new: Self) -> io::Result<()> {
        let text = new.encode()?;
        let temp = path.with_extension("settings.new");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&temp)?;
        let result = (|| {
            if Self::at(path)? != *self {
                return Err(io::Error::other("Einstellungen extern geändert"));
            }
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result?;
        *self = new;
        Ok(())
    }
}
impl BoundKey for Key {
    fn fingerprint(&self) -> io::Result<[u8; 32]> {
        sha256(&self.spki()?)
    }
    fn sign(&self, data: &[u8]) -> io::Result<[u8; 64]> {
        Key::sign(self, data)
    }
    fn attest(&self, record: &[u8]) -> io::Result<Option<[u8; 64]>> {
        Key::sign(self, record).map(Some)
    }
    fn verifies(&self, data: &[u8], signature: &[u8; 64]) -> io::Result<bool> {
        Key::verify(self, data, signature)
    }
}
fn check_public(dir: &Path, der: &[u8]) -> io::Result<()> {
    let line = read_plain(&dir.join("j04-pubkey.b64"))?;
    if line
        .strip_suffix("\r\n")
        .or_else(|| line.strip_suffix('\n'))
        .unwrap_or(&line)
        != b64(der)
    {
        return Err(io::Error::other(
            "Öffentlicher J04-Schlüssel stimmt nicht überein",
        ));
    }
    Ok(())
}
/// Looks up the approved connection key and verifies that its public half is
/// published in the explicitly configured directory. No fallback directory.
pub(crate) struct Native {
    directory: PathBuf,
}
impl Native {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self { directory }
    }
}
impl ExistingOnly for Native {
    fn open_existing(&mut self, name: &str) -> io::Result<Box<dyn BoundKey>> {
        if name != CONNECTION_KEY {
            return Err(invalid());
        }
        let key = Key::open_connection()?;
        check_public(&self.directory, &key.spki()?)?;
        Ok(Box::new(key))
    }
}
fn show(key: Key) -> io::Result<()> {
    let der = key.spki()?;
    let hash = sha256(&der)?;
    println!(
        "SHA256={}\nkid={}\nSPKI={}",
        hex(&hash),
        b64url(&hash),
        b64(&der)
    );
    Ok(())
}
fn configured_directory() -> io::Result<PathBuf> {
    Settings::load()?.directory.ok_or_else(|| {
        io::Error::other(
            "Kein Wallpaper-Zielverzeichnis konfiguriert. Aufruf: ferrum-pair path <DIR>",
        )
    })
}
fn print_path(directory: &Path) -> io::Result<()> {
    println!(
        "{} {:?}",
        directory.display(),
        c3d::directory_id(directory)?
    );
    Ok(())
}
/// One-shot setup only, never called by the desktop app.
pub fn setup(args: &[String]) -> io::Result<()> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    // Never race an active desktop/headless engine in this Windows session.
    // The path-only diagnostic does not use or change keys or settings.
    let _lease = if matches!(args.as_slice(), ["path"] | ["path", _]) {
        None
    } else {
        Some(crate::lease::acquire()?)
    };
    match args.as_slice() {
        ["path"] => print_path(&configured_directory()?),
        ["path", directory] => print_path(&parse_directory(directory)?),
        ["inspect"] => show(Key::open_connection()?),
        ["create", "--confirm-new"] => {
            if Settings::load()?.pair.is_some() {
                return Err(invalid());
            }
            show(Key::provision_connection()?)
        }
        ["bind", pin, directory] => {
            let directory = parse_directory(directory)?;
            let mut s = Settings::load()?;
            if s.pair.is_some() || s.enabled {
                return Err(invalid());
            }
            let fingerprint = digest(pin)?;
            let id = c3d::directory_id(&directory)?;
            let key = Key::open_connection()?;
            if BoundKey::fingerprint(&key)? != fingerprint {
                return Err(invalid());
            }
            check_public(&directory, &key.spki()?)?;
            s.change(Settings {
                directory: Some(directory),
                pair: Some(Pairing { fingerprint, id }),
                ..s
            })
        }
        ["unbind", pin] => {
            let mut s = Settings::load()?;
            if s.pair.ok_or_else(invalid)?.fingerprint != digest(pin)? {
                return Err(invalid());
            }
            s.change(Settings {
                keep: s.keep,
                ..Settings::default()
            })
        }
        ["retire", "--confirm-delete", pin] => {
            if Settings::load()?.pair.is_some() {
                return Err(invalid());
            }
            Key::retire_connection(digest(pin)?)
        }
        _ => Err(io::Error::other(
            "Unbekannter Befehl. Siehe RC2-Einrichtung.",
        )),
    }
}

pub fn keep() -> bool {
    Settings::load().is_ok_and(|s| s.keep)
}
pub fn save_keep(value: bool) -> io::Result<()> {
    let mut s = Settings::load()?;
    let new = Settings {
        keep: value,
        ..s.clone()
    };
    s.change(new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::Arc,
        thread,
        time::{Duration, Instant},
    };
    const TEST_DIR: &str = r"C:\Wallpaper Engine\data";
    fn ready() -> Settings {
        Settings {
            keep: true,
            enabled: true,
            directory: Some(PathBuf::from(TEST_DIR)),
            pair: Some(Pairing {
                fingerprint: [9; 32],
                id: [1, 2, 3],
            }),
        }
    }
    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("norvak-gh02a-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
    #[test]
    fn exact_consent_only() {
        let text = ready().encode().unwrap();
        assert_eq!(Settings::parse(&text).unwrap(), ready());
        let off = Settings {
            enabled: false,
            ..ready()
        }
        .encode()
        .unwrap();
        for bad in [
            String::new(),
            text.replace(TEST_DIR, r"C:\other"),
            text.replace("1 2 3", "1 2 4"),
            text.replace("true", "TRUE"),
            off.replace("false", "true"),
            text[..text.len() - 1].into(),
            format!("{text}true\n"),
        ] {
            assert!(Settings::parse(&bad).is_err());
        }
        let forged = format!("Ferrum-RC2-1\n{TEST_DIR}\ntrue\ntrue\n-");
        assert!(Settings::parse(&format!(
            "{forged}\n{}\n",
            hex(&sha256(forged.as_bytes()).unwrap())
        ))
        .is_err());
        assert!(digest(&"00".repeat(32)).is_err());
    }
    #[test]
    fn a_pending_write_is_never_removed_and_is_named() {
        let dir = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("rc2-pending-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join(CONFIG);
        let temp = path.with_extension("settings.new");
        fs::write(&path, ready().encode().unwrap()).unwrap();
        for pending in [Vec::new(), vec![0u8; 120], b"foreign".to_vec()] {
            fs::write(&temp, &pending).unwrap();
            let why = Settings::checked(&path).err().unwrap().to_string();
            assert!(why.contains("ferrum-rc2.settings.new"), "{why}");
            assert_eq!(fs::read(&temp).unwrap(), pending);
        }
        fs::remove_dir_all(&dir).unwrap();
    }
    #[test]
    fn missing_corrupt_and_interrupted_are_off() {
        let dir = std::env::current_exe()
            .unwrap()
            .with_file_name(format!("rc2-settings-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join(CONFIG);
        let mut s = Settings::checked(&path).unwrap();
        assert_eq!(s, Settings::default());
        assert_eq!(s.directory, None);
        let bound = Settings {
            enabled: false,
            ..ready()
        };
        s.replace(&path, bound.clone()).unwrap();
        assert!(!Settings::checked(&path).unwrap().enabled);
        s.replace(&path, ready()).unwrap();
        assert_eq!(Settings::checked(&path).unwrap(), ready());
        let temp = path.with_extension("settings.new");
        fs::write(&temp, b"partial").unwrap();
        assert!(Settings::checked(&path).is_err());
        assert!(s.replace(&path, bound.clone()).is_err());
        assert_eq!(fs::read(&temp).unwrap(), b"partial");
        fs::remove_file(temp).unwrap();
        s.replace(&path, bound.clone()).unwrap();
        assert_eq!(Settings::checked(&path).unwrap(), bound);
        fs::write(&path, b"broken").unwrap();
        assert!(Settings::checked(&path).is_err());
        assert!(s.replace(&path, ready()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"broken");
        fs::remove_file(path).unwrap();
        let public = dir.join("j04-pubkey.b64");
        assert!(check_public(&dir, &[1; 91]).is_err());
        fs::write(&public, b64(&[1; 91])).unwrap();
        assert!(check_public(&dir, &[1; 91]).is_ok());
        assert!(check_public(&dir, &[2; 91]).is_err());
        fs::remove_file(public).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn wallpaper_directory_is_explicit_and_signed() {
        // No directory means the core runs without any wallpaper target.
        let plain = Settings {
            keep: true,
            ..Settings::default()
        };
        let text = plain.encode().unwrap();
        assert!(text.starts_with(&format!("{VERSION}\n{NO_DIRECTORY}\n")));
        assert_eq!(Settings::parse(&text).unwrap(), plain);
        // Any fixed drive, spaces and Unicode are accepted as configuration.
        for path in [
            r"Z:\Wallpaper Engine\projects\J04 data",
            r"D:\Fremde Platte\Wandbilder\Ümlaut 日本語\data",
            r"C:\a\b-c\d",
        ] {
            let s = Settings {
                directory: Some(PathBuf::from(path)),
                ..ready()
            };
            let text = s.encode().unwrap();
            assert_eq!(Settings::parse(&text).unwrap(), s);
        }
        // Unsafe or malformed directory forms are rejected.
        for path in [
            "",
            "-",
            "data",
            r"wallpaper\data",
            r"C:relative\data",
            r"\rooted\data",
            r"\\server\share\data",
            r"\\?\C:\data",
            r"C:\data\..\other",
            r"C:\data\.\other",
            r"C:\data\name.",
            r"C:\data\name ",
            r"C:\data\sub:stream",
            "C:\\data\nline",
            "C:\\data\rline",
            "C:\\data\u{0}name",
            "/tmp/data",
        ] {
            let s = Settings {
                directory: Some(PathBuf::from(path)),
                ..ready()
            };
            assert!(s.encode().is_err(), "accepted {path:?}");
        }
        let long = format!(r"C:\{}", "a".repeat(DIRECTORY_LIMIT));
        assert!(Settings {
            directory: Some(PathBuf::from(long)),
            ..ready()
        }
        .encode()
        .is_err());
        // Pairing or enabled export never exists without an explicit directory.
        let no_dir = Settings {
            directory: None,
            ..ready()
        };
        assert!(no_dir.encode().is_err());
        let plain_enabled = Settings {
            enabled: true,
            pair: None,
            directory: Some(PathBuf::from(TEST_DIR)),
            ..Settings::default()
        };
        assert!(plain_enabled.encode().is_err());
        // A directory line changed after signing breaks the signature.
        let signed = ready().encode().unwrap();
        let tampered = signed.replace(TEST_DIR, r"C:\Wallpaper Engine\other");
        assert!(Settings::parse(&tampered).is_err());
    }
    #[test]
    fn synthetic_pairing_config_binds_directory_identity() {
        let a = temp_dir("pair-a");
        let b = temp_dir("pair-b");
        let id_a = c3d::directory_id(&a).unwrap();
        let id_b = c3d::directory_id(&b).unwrap();
        assert_ne!(id_a, id_b);
        let path = a.join(CONFIG);
        let bound = Settings {
            keep: true,
            enabled: true,
            directory: Some(a.clone()),
            pair: Some(Pairing {
                fingerprint: [9; 32],
                id: id_a,
            }),
        };
        let mut current = Settings::default();
        current.replace(&path, bound.clone()).unwrap();
        assert_eq!(Settings::checked(&path).unwrap(), bound);
        // A directory that disappeared is an error, not a silent fallback.
        let gone = a.join("missing");
        assert!(c3d::directory_id(&gone).is_err());
        let removed = temp_dir("pair-removed");
        fs::remove_dir(&removed).unwrap();
        assert!(c3d::directory_id(&removed).is_err());
        // Pairing bound to directory A cannot be redirected to directory B.
        let approval = || c3d::Approval {
            name: CONNECTION_KEY.into(),
            fingerprint: [9; 32],
        };
        struct Fixed;
        impl BoundKey for Fixed {
            fn fingerprint(&self) -> io::Result<[u8; 32]> {
                Ok([9; 32])
            }
            fn sign(&self, _: &[u8]) -> io::Result<[u8; 64]> {
                Ok([0; 64])
            }
        }
        struct Provider;
        impl ExistingOnly for Provider {
            fn open_existing(&mut self, name: &str) -> io::Result<Box<dyn BoundKey>> {
                if name != CONNECTION_KEY {
                    return Err(invalid());
                }
                Ok(Box::new(Fixed))
            }
        }
        let source = || None::<Arc<crate::engine::Sample>>;
        let controller = crate::c3c::Controller::spawn(|_| {}, Arc::new(|| None)).unwrap();
        let mut refused = c3d::Export::paired(b.clone(), approval(), id_a).unwrap();
        refused.launch(&controller, source, Provider).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let report = loop {
            if let Some(report) = refused.try_finish() {
                break report;
            }
            assert!(Instant::now() < deadline, "export worker did not finish");
            thread::sleep(Duration::from_millis(20));
        };
        let failure = report.failure.expect("changed directory must fail");
        assert_eq!(report.writes, 0);
        assert_eq!(failure.to_string(), "output directory changed");
        controller.request_shutdown();
        drop(refused);
        drop(controller);
        let _ = fs::remove_dir_all(&a);
        let _ = fs::remove_dir_all(&b);
    }
    #[test]
    fn unreadable_or_locked_files_fail_closed() {
        let dir = temp_dir("denied");
        let public = dir.join("j04-pubkey.b64");
        fs::write(&public, b64(&[1; 91])).unwrap();
        assert!(check_public(&dir, &[1; 91]).is_ok());
        let locked = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&public)
            .unwrap();
        assert!(check_public(&dir, &[1; 91]).is_err());
        drop(locked);
        assert!(check_public(&dir, &[1; 91]).is_ok());
        let path = dir.join(CONFIG);
        let mut current = Settings::default();
        current.replace(&path, ready()).unwrap();
        assert_eq!(Settings::checked(&path).unwrap(), ready());
        let locked = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(Settings::checked(&path).is_err());
        drop(locked);
        assert_eq!(Settings::checked(&path).unwrap(), ready());
        // A directory path where the settings file belongs is not a fallback.
        let wrong = temp_dir("denied-dir");
        let wrong_path = wrong.join(CONFIG);
        fs::create_dir(&wrong_path).unwrap();
        assert!(Settings::checked(&wrong_path).is_err());
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&wrong);
    }
    #[test]
    fn wrong_key_name_blocked_before_provider() {
        let mut native = Native::new(PathBuf::from(TEST_DIR));
        assert!(native.open_existing("lab").is_err());
    }
}
