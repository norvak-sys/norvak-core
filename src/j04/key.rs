//! Current-user Software KSP. The lab API and explicit J04SIG2 provisioning
//! use separate names. The desktop opens the connection key read-only for signing.
use crate::j04::codec::{b64url, hex_groups};
use std::io;
use windows_sys::core::PCWSTR;
use windows_sys::Win32::Foundation::NTE_BAD_SIGNATURE;
use windows_sys::Win32::Security::Cryptography::*;

pub const PROVIDER: &str = "Microsoft Software Key Storage Provider";
pub const LAB_KEY: &str = "Ferrum J04 Lab Signing v1";

/// `0x30 0x59` … `BIT STRING` header of a P-256 SubjectPublicKeyInfo.
const P256_SPKI_HEAD: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01, 0x06, 0x08, 0x2A,
    0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
/// `ECCPRIVATEBLOB`, not exported by windows-sys 0.61.
const ECC_PRIVATE_BLOB: PCWSTR = windows_sys::core::w!("ECCPRIVATEBLOB");
const NTE_EXISTS: i32 = 0x8009_000F_u32 as i32;

pub struct Key {
    provider: NCRYPT_PROV_HANDLE,
    handle: NCRYPT_KEY_HANDLE,
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: both handles came from NCrypt and are released exactly once here.
        unsafe {
            if self.handle != 0 {
                NCryptFreeObject(self.handle);
            }
            if self.provider != 0 {
                NCryptFreeObject(self.provider);
            }
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn fail(what: &str, code: i32) -> io::Error {
    io::Error::other(format!("{what} failed with 0x{:08X}", code as u32))
}

fn check(code: i32, what: &str) -> io::Result<()> {
    if code < 0 {
        Err(fail(what, code))
    } else {
        Ok(())
    }
}

fn open_provider() -> io::Result<NCRYPT_PROV_HANDLE> {
    let mut provider: NCRYPT_PROV_HANDLE = 0;
    let name = wide(PROVIDER);
    // SAFETY: writable handle slot and a terminated provider name.
    let code = unsafe { NCryptOpenStorageProvider(&mut provider, name.as_ptr(), 0) };
    check(code, "NCryptOpenStorageProvider")?;
    Ok(provider)
}

fn open_key(provider: NCRYPT_PROV_HANDLE, name: &str) -> Result<NCRYPT_KEY_HANDLE, i32> {
    let mut key: NCRYPT_KEY_HANDLE = 0;
    let name = wide(name);
    // SAFETY: writable handle slot, terminated name, no legacy key spec, silent.
    let code = unsafe { NCryptOpenKey(provider, &mut key, name.as_ptr(), 0, NCRYPT_SILENT_FLAG) };
    if code < 0 {
        Err(code)
    } else {
        Ok(key)
    }
}

fn create_key(provider: NCRYPT_PROV_HANDLE, name: &str) -> Result<NCRYPT_KEY_HANDLE, i32> {
    let mut key: NCRYPT_KEY_HANDLE = 0;
    let name = wide(name);
    // SAFETY: writable handle slot, terminated name, default key spec, no flags.
    let mut code = unsafe {
        NCryptCreatePersistedKey(
            provider,
            &mut key,
            NCRYPT_ECDSA_P256_ALGORITHM,
            name.as_ptr(),
            0,
            0,
        )
    };
    if code < 0 {
        return Err(code);
    }
    let policy: u32 = 0;
    // SAFETY: the property is a DWORD of exactly four bytes.
    // 0 = no export flag and no plaintext export flag: the private key stays.
    code = unsafe {
        NCryptSetProperty(
            key,
            NCRYPT_EXPORT_POLICY_PROPERTY,
            &policy as *const u32 as *const u8,
            4,
            0,
        )
    };
    if code >= 0 && name == wide(CONNECTION_KEY) {
        let usage: u32 = NCRYPT_ALLOW_SIGNING_FLAG;
        // SAFETY: signing-only DWORD on our newly created, unfinalized handle.
        code = unsafe {
            NCryptSetProperty(
                key,
                NCRYPT_KEY_USAGE_PROPERTY,
                (&usage as *const u32).cast(),
                4,
                0,
            )
        };
    }
    if code >= 0 {
        // SAFETY: finalized once; NCRYPT_SILENT_FLAG prevents any UI.
        code = unsafe { NCryptFinalizeKey(key, NCRYPT_SILENT_FLAG) };
    }
    if code < 0 {
        // SAFETY: the key was created by this call and is removed unused.
        unsafe { NCryptDeleteKey(key, 0) };
        return Err(code);
    }
    Ok(key)
}

pub const CONNECTION_KEY: &str = "Ferrum Core J04SIG2 Signing v2";
impl Key {
    fn connection(create: bool) -> io::Result<Self> {
        let mut key = Self {
            provider: open_provider()?,
            handle: 0,
        };
        key.handle = if create {
            create_key(key.provider, CONNECTION_KEY)
                .map_err(|c| fail("NCryptCreatePersistedKey (no overwrite)", c))?
        } else {
            open_key(key.provider, CONNECTION_KEY)
                .map_err(|c| fail("J04-Schlüssel nicht verfügbar", c))?
        };
        key.check_shape()?;
        if key.get_u32(NCRYPT_KEY_USAGE_PROPERTY)? != NCRYPT_ALLOW_SIGNING_FLAG {
            return Err(io::Error::other("J04 key must be signing-only"));
        }
        // Verify ECDSA public-blob magic and curve width on this very handle.
        key.spki()?;
        Ok(key)
    }
    pub(crate) fn open_connection() -> io::Result<Self> {
        Self::connection(false)
    }
    pub(crate) fn provision_connection() -> io::Result<Self> {
        Self::connection(true)
    }
    pub(crate) fn retire_connection(expected: [u8; 32]) -> io::Result<()> {
        let mut key = Self::open_connection()?;
        if sha256(&key.spki()?)? != expected {
            return Err(io::Error::other("Fingerprint mismatch"));
        }
        // SAFETY: success releases the pinned key handle, failure leaves it owned.
        check(
            unsafe { NCryptDeleteKey(key.handle, NCRYPT_SILENT_FLAG) },
            "NCryptDeleteKey",
        )?;
        key.handle = 0;
        Ok(())
    }

    /// Opens the persisted key or creates it once. Never replaces a key.
    pub fn open_or_create(name: &str) -> io::Result<(Self, bool)> {
        if name.contains('\0') || name.eq_ignore_ascii_case(CONNECTION_KEY) {
            return Err(io::Error::other("Explicit provisioning required"));
        }
        let provider = open_provider()?;
        let owned = |handle| Self { provider, handle };
        match open_key(provider, name) {
            Ok(handle) => {
                let key = owned(handle);
                key.check_shape()?;
                Ok((key, false))
            }
            Err(_) => match create_key(provider, name) {
                Ok(handle) => {
                    let key = owned(handle);
                    key.check_shape()?;
                    Ok((key, true))
                }
                Err(code) if code == NTE_EXISTS => {
                    let handle = open_key(provider, name).map_err(|c| fail("NCryptOpenKey", c))?;
                    let key = owned(handle);
                    key.check_shape()?;
                    Ok((key, false))
                }
                Err(code) => {
                    // SAFETY: this provider handle is not owned by a Key yet.
                    unsafe { NCryptFreeObject(provider) };
                    Err(fail("NCryptCreatePersistedKey", code))
                }
            },
        }
    }

    fn get_u32(&self, property: PCWSTR) -> io::Result<u32> {
        let mut buf = [0u8; 4];
        let mut size = 0u32;
        // SAFETY: four writable bytes and a writable length output.
        let code = unsafe {
            NCryptGetProperty(
                self.handle,
                property,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut size,
                0,
            )
        };
        check(code, "NCryptGetProperty")?;
        if size != 4 {
            return Err(io::Error::other("unexpected key property length"));
        }
        Ok(u32::from_ne_bytes(buf))
    }

    /// P-256 and a zero export policy are both required.
    fn check_shape(&self) -> io::Result<()> {
        if self.get_u32(NCRYPT_LENGTH_PROPERTY)? != 256 {
            return Err(io::Error::other("persisted key is not a 256 bit curve key"));
        }
        if self.get_u32(NCRYPT_EXPORT_POLICY_PROPERTY)? != 0 {
            return Err(io::Error::other("persisted key is exportable"));
        }
        Ok(())
    }

    /// Export policy as stored in the key. Zero means no export at all.
    pub fn policy(&self) -> io::Result<u32> {
        self.get_u32(NCRYPT_EXPORT_POLICY_PROPERTY)
    }

    /// SPKI DER of the public key, built from the CNG ECC public blob.
    pub fn spki(&self) -> io::Result<Vec<u8>> {
        let mut size = 0u32;
        // SAFETY: size query with no output buffer.
        unsafe {
            NCryptExportKey(
                self.handle,
                0,
                BCRYPT_ECCPUBLIC_BLOB,
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                &mut size,
                0,
            );
        }
        if !(72..=256).contains(&size) {
            return Err(io::Error::other("public key blob size unavailable"));
        }
        let mut blob = vec![0u8; size as usize];
        // SAFETY: the buffer is exactly the size reported above.
        let code = unsafe {
            NCryptExportKey(
                self.handle,
                0,
                BCRYPT_ECCPUBLIC_BLOB,
                std::ptr::null(),
                blob.as_mut_ptr(),
                size,
                &mut size,
                0,
            )
        };
        check(code, "NCryptExportKey")?;
        blob.truncate(size as usize);
        if blob.len() != 72 {
            return Err(io::Error::other("unexpected P-256 public blob length"));
        }
        let magic = u32::from_ne_bytes(blob[0..4].try_into().unwrap_or_default());
        let width = u32::from_ne_bytes(blob[4..8].try_into().unwrap_or_default());
        if magic != BCRYPT_ECDSA_PUBLIC_P256_MAGIC || width != 32 {
            return Err(io::Error::other("public blob is not P-256"));
        }
        let mut spki = Vec::with_capacity(91);
        spki.extend_from_slice(&P256_SPKI_HEAD);
        spki.push(4);
        spki.extend_from_slice(&blob[8..72]);
        Ok(spki)
    }

    /// `kid` = Base64url(SHA-256(SPKI)), always 43 characters.
    pub fn kid(&self) -> io::Result<String> {
        Ok(b64url(&sha256(&self.spki()?)?))
    }

    /// Manual control value: SHA-256(SPKI) as hex in groups of four.
    pub fn fingerprint(&self) -> io::Result<String> {
        Ok(hex_groups(&sha256(&self.spki()?)?))
    }

    /// ECDSA P-256 over SHA-256, signature as IEEE P1363 r||s (64 bytes).
    pub fn sign(&self, message: &[u8]) -> io::Result<[u8; 64]> {
        let digest = sha256(message)?;
        let mut sig = [0u8; 64];
        let mut size = 0u32;
        // SAFETY: digest is 32 bytes, the output buffer is 64 bytes, no padding info.
        let code = unsafe {
            NCryptSignHash(
                self.handle,
                std::ptr::null(),
                digest.as_ptr(),
                32,
                sig.as_mut_ptr(),
                sig.len() as u32,
                &mut size,
                NCRYPT_SILENT_FLAG,
            )
        };
        check(code, "NCryptSignHash")?;
        if size != 64 {
            return Err(io::Error::other("signature is not 64 bytes"));
        }
        Ok(sig)
    }

    /// `Ok(false)` only for a signature this key did not produce over `message`.
    pub fn verify(&self, message: &[u8], signature: &[u8; 64]) -> io::Result<bool> {
        let digest = sha256(message)?;
        // SAFETY: fixed digest and signature buffers, no padding info.
        let code = unsafe {
            NCryptVerifySignature(
                self.handle,
                std::ptr::null(),
                digest.as_ptr(),
                32,
                signature.as_ptr(),
                signature.len() as u32,
                NCRYPT_SILENT_FLAG,
            )
        };
        if code == NTE_BAD_SIGNATURE {
            return Ok(false);
        }
        check(code, "NCryptVerifySignature")?;
        Ok(true)
    }

    /// Must always fail for this key. Returns the CNG status code.
    pub fn export_private(&self) -> Result<Vec<u8>, u32> {
        let mut last = 0u32;
        for blob in [NCRYPT_PKCS8_PRIVATE_KEY_BLOB, ECC_PRIVATE_BLOB] {
            let mut buf = vec![0u8; 4096];
            let mut size = 0u32;
            // SAFETY: the buffer is 4096 bytes; CNG writes at most that.
            let code = unsafe {
                NCryptExportKey(
                    self.handle,
                    0,
                    blob,
                    std::ptr::null(),
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut size,
                    0,
                )
            };
            if code >= 0 {
                buf.truncate(size as usize);
                return Ok(buf);
            }
            last = code as u32;
        }
        Err(last)
    }
}

pub fn sha256(data: &[u8]) -> io::Result<[u8; 32]> {
    let mut out = [0u8; 32];
    let mut algorithm: BCRYPT_ALG_HANDLE = std::ptr::null_mut();
    let mut hash: BCRYPT_HASH_HANDLE = std::ptr::null_mut();
    // SAFETY: writable handle slots, fixed algorithm id, no secret, no flags.
    let code = unsafe {
        BCryptOpenAlgorithmProvider(&mut algorithm, BCRYPT_SHA256_ALGORITHM, std::ptr::null(), 0)
    };
    if code < 0 {
        return Err(fail("BCryptOpenAlgorithmProvider", code));
    }
    // SAFETY: the provider handle is valid; no hash object buffer is needed.
    let code = unsafe {
        BCryptCreateHash(
            algorithm,
            &mut hash,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
            0,
            0,
        )
    };
    if code < 0 {
        // SAFETY: provider handle from the call above, owned here.
        unsafe { BCryptCloseAlgorithmProvider(algorithm, 0) };
        return Err(fail("BCryptCreateHash", code));
    }
    // SAFETY: hash handle is valid, the input slice stays alive for the call.
    let mut code = unsafe { BCryptHashData(hash, data.as_ptr(), data.len() as u32, 0) };
    if code >= 0 {
        // SAFETY: the output buffer is exactly the 32-byte SHA-256 digest size.
        code = unsafe { BCryptFinishHash(hash, out.as_mut_ptr(), out.len() as u32, 0) };
    }
    // SAFETY: both handles were created above and are released once.
    unsafe {
        BCryptDestroyHash(hash);
        BCryptCloseAlgorithmProvider(algorithm, 0);
    }
    check(code, "BCryptFinishHash")?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::j04::codec::b64url_decode;

    #[test]
    fn lab_key_is_p256_and_not_exportable() {
        let (key, _) = Key::open_or_create(LAB_KEY).unwrap();
        let spki = key.spki().unwrap();
        assert_eq!(spki.len(), 91);
        assert_eq!(spki[..26], P256_SPKI_HEAD);
        assert_eq!(spki[26], 4);
        assert_eq!(key.kid().unwrap().len(), 43);
        assert!(b64url_decode(&key.kid().unwrap()).is_some());
        assert_eq!(key.policy().unwrap(), 0);
        assert!(key.export_private().is_err());
        let fingerprint = key.fingerprint().unwrap();
        assert_eq!(fingerprint.len(), 16 * 5 - 1);
        assert!(fingerprint.split(' ').all(|g| g.len() == 4));
        assert_eq!(key.sign(b"lab").unwrap().len(), 64);
    }

    /// Unnamed CNG key: never persisted, gone with the handle.
    fn ephemeral() -> Key {
        let mut key = Key {
            provider: open_provider().unwrap(),
            handle: 0,
        };
        // SAFETY: a null name creates an ephemeral key owned by this handle.
        let code = unsafe {
            NCryptCreatePersistedKey(
                key.provider,
                &mut key.handle,
                NCRYPT_ECDSA_P256_ALGORITHM,
                std::ptr::null(),
                0,
                0,
            )
        };
        check(code, "create").unwrap();
        // SAFETY: valid, not yet finalized handle.
        check(unsafe { NCryptFinalizeKey(key.handle, 0) }, "finalize").unwrap();
        key
    }
    #[test]
    fn verify_accepts_only_its_own_signature_over_these_bytes() {
        let (a, b) = (ephemeral(), ephemeral());
        let signature = a.sign(b"frame").unwrap();
        assert!(a.verify(b"frame", &signature).unwrap());
        assert!(!a.verify(b"Frame", &signature).unwrap());
        assert!(!b.verify(b"frame", &signature).unwrap());
    }

    #[test]
    fn second_open_yields_the_same_key() {
        let (first, _) = Key::open_or_create(LAB_KEY).unwrap();
        let (second, _) = Key::open_or_create(LAB_KEY).unwrap();
        assert_eq!(first.kid().unwrap(), second.kid().unwrap());
    }
}
