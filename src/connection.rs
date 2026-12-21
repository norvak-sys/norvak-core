//! RC2: explicit pairing, no key lookup on the disabled path.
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
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

pub const DIR: &str =
    r"D:\SteamLibrary\steamapps\common\wallpaper_engine\projects\myprojects\Jarvis_Ferrum_J04\data";
const CONFIG: &str = "ferrum-rc2.settings";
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Settings {
    pub keep: bool,
    pub enabled: bool,
    pub pair: Option<Pairing>,
}
impl Settings {
    fn encode(self) -> io::Result<String> {
        if self.enabled && self.pair.is_none() {
            return Err(invalid());
        }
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
            "Ferrum-RC2-1\n{DIR}\n{}\n{}\n{pin}\n",
            self.keep, self.enabled
        );
        Ok(format!("{body}{}\n", hex(&sha256(body.as_bytes())?)))
    }
    fn parse(text: &str) -> io::Result<Self> {
        let fields: Vec<_> = text.lines().collect();
        let [_, _, keep, enabled, pin, _] = fields.as_slice() else {
            return Err(invalid());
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
            _ => Err(invalid()),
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
pub(crate) struct Native;
impl ExistingOnly for Native {
    fn open_existing(&mut self, name: &str) -> io::Result<Box<dyn BoundKey>> {
        if name != CONNECTION_KEY {
            return Err(invalid());
        }
        let key = Key::open_connection()?;
        check_public(Path::new(DIR), &key.spki()?)?;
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
/// One-shot setup only, never called by the desktop app.
pub fn setup(args: &[String]) -> io::Result<()> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    // Never race an active desktop/headless engine in this Windows session.
    // The path-only diagnostic does not use or change keys or settings.
    let _lease = if matches!(args.as_slice(), ["path"]) {
        None
    } else {
        Some(crate::lease::acquire()?)
    };
    match args.as_slice() {
        ["path"] => {
            println!("{} {:?}", DIR, c3d::directory_id(Path::new(DIR))?);
            Ok(())
        }
        ["inspect"] => show(Key::open_connection()?),
        ["create", "--confirm-new"] => {
            if Settings::load()?.pair.is_some() {
                return Err(invalid());
            }
            show(Key::provision_connection()?)
        }
        ["bind", pin] => {
            let mut s = Settings::load()?;
            if s.pair.is_some() || s.enabled {
                return Err(invalid());
            }
            let fingerprint = digest(pin)?;
            let id = c3d::directory_id(Path::new(DIR))?;
            let key = Key::open_connection()?;
            if BoundKey::fingerprint(&key)? != fingerprint {
                return Err(invalid());
            }
            check_public(Path::new(DIR), &key.spki()?)?;
            s.change(Settings {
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
    s.change(Settings { keep: value, ..s })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ready() -> Settings {
        Settings {
            keep: true,
            enabled: true,
            pair: Some(Pairing {
                fingerprint: [9; 32],
                id: [1, 2, 3],
            }),
        }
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
            text.replace(DIR, r"C:\other"),
            text.replace("1 2 3", "1 2 4"),
            text.replace("true", "TRUE"),
            off.replace("false", "true"),
            text[..text.len() - 1].into(),
            format!("{text}true\n"),
        ] {
            assert!(Settings::parse(&bad).is_err());
        }
        let forged = format!("Ferrum-RC2-1\n{DIR}\ntrue\ntrue\n-\n");
        assert!(Settings::parse(&format!(
            "{forged}{}\n",
            hex(&sha256(forged.as_bytes()).unwrap())
        ))
        .is_err());
        assert!(digest(&"00".repeat(32)).is_err());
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
        let bound = Settings {
            enabled: false,
            ..ready()
        };
        s.replace(&path, bound).unwrap();
        assert!(!Settings::checked(&path).unwrap().enabled);
        s.replace(&path, ready()).unwrap();
        assert_eq!(Settings::checked(&path).unwrap(), ready());
        let temp = path.with_extension("settings.new");
        fs::write(&temp, b"partial").unwrap();
        assert!(Settings::checked(&path).is_err());
        assert!(s.replace(&path, bound).is_err());
        assert_eq!(fs::read(&temp).unwrap(), b"partial");
        fs::remove_file(temp).unwrap();
        s.replace(&path, bound).unwrap();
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
    fn wrong_key_name_blocked_before_provider() {
        assert!(Native.open_existing("lab").is_err());
    }
}
